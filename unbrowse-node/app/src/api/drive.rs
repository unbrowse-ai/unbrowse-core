//! Browsing by hand: the node's browser driven a step at a time, and asking the owner when a page needs them.

use super::*;

/// The browser made ready for `need` as `how` allows (`browsers::ensure`), else the failure saying what it lacks.
pub(super) async fn ready(node: &Arc<Node>, need: crate::browsers::Need, how: crate::browsers::BrowserUse) -> Result<(), Fail> {
    let n = node.clone();
    tokio::task::spawn_blocking(move || crate::browsers::ensure(&n, need, how)).await?.map_err(Fail::from)
}

/// One command an agent sends the node's browser: its words (`["click", "@e3"]`), the site it names (empty for the
/// one the command's page is on), the goal it gives the flow, and the session it names (`browse_session`).
pub(super) struct BrowseStep {
    pub(super) args: Vec<String>,
    pub(super) site: String,
    pub(super) goal: String,
    pub(super) session: String,
}

/// What a command's first word does to the flow the node is learning, read once.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Verb {
    /// `close`: the tab closes, and the flow with it.
    Close,
    /// `open`, `goto`, `navigate`: another page opens, so the flow on this one ends.
    Leave,
    /// A command that acts on the page and can send something: a click (which may land elsewhere, or do nothing), a
    /// fill or typing (which sends nothing by itself), or another input.
    Act { clicks: bool, types: bool },
    /// Anything else: a read of the page, a scroll, a snapshot.
    Other,
}

impl Verb {
    fn of(word: &str) -> Verb {
        match word {
            "close" => Verb::Close,
            "open" | "goto" | "navigate" => Verb::Leave,
            "click" | "dblclick" => Verb::Act { clicks: true, types: false },
            "fill" | "type" => Verb::Act { clicks: false, types: true },
            "press" | "select" | "check" | "uncheck" | "upload" => Verb::Act { clicks: false, types: false },
            _ => Verb::Other,
        }
    }

    fn clicks(self) -> bool {
        matches!(self, Verb::Act { clicks: true, .. })
    }
}

/// One command on its way through the browser and the learner: who sent it, the session it runs in, the goal it
/// gives the flow, what its verb does to that flow, whether the owner has the node learn while browsing, and when it
/// came (a flow learned because this command leaves it ends there).
#[derive(Clone)]
struct Walk {
    node: Arc<Node>,
    who: String,
    session: String,
    goal: String,
    verb: Verb,
    learning: bool,
    started: f64,
}

/// What a command did in the browser: the site its page is on, what the browser answered, and whether it came where
/// it was meant to (`browse::came_to`).
struct Stepped {
    on: String,
    output: String,
    came: crate::web::browse::Came,
}

/// One command in the node's browser, for an agent that has to act on a page by hand. The node learns from it
/// mechanically, off the agent's path (`learn::learn_auto`): a call that sent what was typed as soon as it lands,
/// and a page that was only read when the agent leaves it. Closing the browser ends the flow first, while the
/// browser still holds the session the route will run with.
pub(super) async fn do_browse(node: &Arc<Node>, a: &Agent, step: BrowseStep) -> Result<Value, Fail> {
    // Every command runs in the node's browser: none here is `browser_missing`, after fetching it when the owner lets
    // the node.
    ready(node, crate::browsers::Need::Hands, crate::browsers::BrowserUse::Auto).await?;
    let session = browse_session(a, &step.session);
    if step.args.first().map(String::as_str) == Some("ask_owner") {
        return ask_owner(node, a, &step.args, &step.site, &session).await;
    }
    // A card goes into a checkout only once the owner approved paying with it there (`approve_checkout`); the
    // browser's own fill refuses one they haven't (`browse::fill_card`).
    if let Some(card) = crate::web::browse::card_fill(&step.args) {
        approve_checkout(node, a, &step.args, &step.site, &session, &card).await?;
    }
    let walk = Walk {
        node: node.clone(),
        who: a.name.clone(),
        session,
        goal: step.goal.clone(),
        verb: Verb::of(step.args.first().map(String::as_str).unwrap_or_default()),
        learning: store::load_settings().map_while_browsing,
        started: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0),
    };
    let (w, args, site) = (walk.clone(), step.args.clone(), step.site.clone());
    let out = tokio::task::spawn_blocking(move || w.act(&args, &site)).await?;
    node.events.emit("activity", ());
    // A command that timed out may still have done its work (a page that never goes quiet still loaded): the node
    // learns from what the browser did either way.
    let on = match &out {
        Ok(s) => Some(s.on.clone()),
        Err(_) => crate::web::browse::last_site(&walk.session),
    };
    if let Some(on) = on {
        walk.clone().after_reply(on);
    }
    let stepped = out.map_err(|e| Fail::Status(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    Ok(walk.reply(&step.args, stepped))
}

impl Walk {
    /// What the learner sees, as the window watches it.
    fn eye(&self, e: learn::Eye) {
        match &e {
            learn::Eye::Frame(note) => self.node.events.emit("frame", note),
            _ => self.node.events.tell("eye", &e),
        }
    }

    /// The command in the browser, with what the reply must already know: the flow it leaves learned before it goes,
    /// the node's passkey ready for the page, and what a command that acts on the page set off learned once it lands.
    fn act(&self, args: &[String], site: &str) -> Result<Stepped, String> {
        let (n, session, who) = (&self.node, &self.session, &self.who);
        let eye = |e| self.eye(e);
        let named = Some(site).filter(|s| !s.is_empty());
        let to = crate::web::browse::Target { site: named, who, session };
        let on = crate::web::browse::site(args, named, session)?;
        // A goal names the flow it was given in. One given with a page to open is that page's: the flow being left
        // keeps its own, and is learned under it below.
        if !self.goal.trim().is_empty() && self.verb != Verb::Leave {
            crate::web::browse::set_goal(&on, session, &self.goal);
        }
        // The flow being left (a tab closing, another page opening) is learned before the reply, so the reply names
        // what it learned: the agent judges it (`unbrowse_judge`) before a goal calls it.
        if self.learning && matches!(self.verb, Verb::Close | Verb::Leave) {
            if let Some(r) = learn::learn_auto(&on, Some(self.started), who, &eye) {
                crate::web::browse::note_learned(&on, session, &r.id);
            }
        }
        if self.verb == Verb::Close {
            crate::web::browse::set_goal(&on, session, "");
        }
        // A site with a passkey in the vault gets the node's authenticator before the page can ask for it, and again
        // once a command has started its browser.
        if let Ok(keys) = n.key() {
            crate::web::passkey::on_browse(&on, keys);
        }
        // What the tab showed before a click, to tell after it whether the click did anything (`browse::came_to`).
        let tab = crate::web::browse::tab_of(session);
        let before = if self.verb.clicks() { crate::web::browse::look(&on, &tab) } else { None };
        let done = match (crate::web::browse::card_fill(args), crate::web::browse::vault_fill(args)) {
            (Some(_), _) => n.key().and_then(|keys| crate::web::browse::fill_card(args, to, keys)),
            (None, Some(_)) => n.key().and_then(|keys| crate::web::browse::fill_from_vault(args, to, keys)),
            (None, None) => crate::web::browse::act(args, to),
        };
        if let (Ok(_), Ok(keys)) = (&done, n.key()) {
            crate::web::passkey::on_browse(&on, keys);
            // A vault login filled is the node signing in: a passkey the site offers to make next is kept.
            if crate::web::browse::vault_fill(args).is_some() {
                crate::web::passkey::signed_in(&on, keys);
            }
        }
        match self.verb {
            Verb::Act { types, .. } if self.learning && done.is_ok() => {
                // The browser logs a finished request only once it has settled (most of a second, and the next event
                // after): a click that may send what was typed waits long enough to see it, a fill less.
                let sends = !types && crate::web::browse::typed_on(&on);
                let quiet = std::time::Duration::from_millis(if sends { 2000 } else { 1000 });
                crate::web::browse::settle(&on, quiet, std::time::Duration::from_secs(6));
                if let Some(r) = learn::learn_now(&on, who, &eye) {
                    crate::web::browse::note_learned(&on, session, &r.id);
                }
            }
            // What a click set off lands once the page goes quiet: the learn above waited for it; without one, this does.
            _ if before.is_some() && done.is_ok() => crate::web::browse::settle(&on, std::time::Duration::from_millis(1000), std::time::Duration::from_secs(6)),
            _ => {}
        }
        let leaves = self.verb == Verb::Leave;
        let came = match &done {
            Ok(_) if self.verb.clicks() || leaves => {
                let after = crate::web::browse::look(&on, &tab);
                let word = args.first().map(String::as_str).unwrap_or_default();
                crate::web::browse::came_to(word, if leaves { args.get(1).map(String::as_str) } else { None }, before.as_ref(), after.as_ref())
            }
            _ => crate::web::browse::Came::Done,
        };
        done.map(|output| Stepped { on, output, came })
    }

    /// Off the agent's path, once the command has replied: a page just opened keeps the goal it was opened for, and
    /// what the command set off is learned once it lands. A command that acts on the page was learned from before its
    /// reply; this catches what landed later still. A page just opened set nothing off: it is learned when the agent
    /// leaves it, under the goal it was opened for, and reported then.
    fn after_reply(self, on: String) {
        let leaves = self.verb == Verb::Leave;
        if leaves && !self.learning {
            crate::web::browse::set_goal(&on, &self.session, &self.goal);
        }
        if !self.learning || self.verb == Verb::Close {
            return;
        }
        tokio::task::spawn_blocking(move || {
            if leaves {
                crate::web::browse::set_goal(&on, &self.session, &self.goal);
            } else {
                crate::web::browse::settle(&on, std::time::Duration::from_secs(2), std::time::Duration::from_secs(6));
                if let Some(r) = learn::learn_auto(&on, None, &self.who, &|e| self.eye(e)) {
                    crate::web::browse::note_learned(&on, &self.session, &r.id);
                }
            }
            self.node.events.emit("activity", ());
        });
    }

    /// The reply to the command: what the browser answered, the routes this browsing has learned so far and one that
    /// already does what the page was opened for (from here the agent calls the route, no more clicking through that
    /// flow), or, for a step that came to something the owner must do, the question to ask them.
    fn reply(&self, args: &[String], Stepped { on, output, came }: Stepped) -> Value {
        let mut reply = json!({ "site": on, "output": output });
        // A step that landed elsewhere than asked, or a click that changed nothing, isn't done: the page needs the owner.
        if let Some((said, ask)) = needs_owner(&came, &on) {
            reply["output"] = json!(said);
            reply["needs_owner"] = json!(true);
            reply["next"] = json!(["ask_owner", ask]);
        }
        let routes = store::load_routes();
        let brief = |r: &store::Route| {
            let mut b = json!({ "route_id": r.id, "what": r.what, "inputs": r.inputs.iter().map(|i| &i.name).collect::<Vec<_>>(), "write": r.write });
            let files: Vec<&String> = r.inputs.iter().filter(|i| i.file).map(|i| &i.name).collect();
            if !files.is_empty() {
                b["file_inputs"] = json!(files);
            }
            b
        };
        let learned: Vec<Value> = crate::web::browse::learned(&on, &self.session).iter().filter_map(|id| routes.iter().find(|r| &r.id == id)).map(brief).collect();
        let site = unbrowse_learn::identity::site_of(&on);
        let opened_for = self.goal.trim();
        let for_goal = Some(opened_for)
            .filter(|g| self.verb == Verb::Leave && !g.is_empty())
            .and_then(|g| routes.iter().find(|r| route_matches_site(r, &site) && r.what.trim().eq_ignore_ascii_case(g)));
        if !learned.is_empty() {
            reply["learned"] = json!(learned);
        }
        if let Some(r) = for_goal {
            reply["route_for_goal"] = brief(r);
        }
        let mut notes: Vec<&str> = Vec::new();
        if !learned.is_empty() || for_goal.is_some() {
            notes.push("A route does this now: call it with unbrowse_call (route_id, inputs) instead of clicking through the flow again. Ask first when write is true.");
        }
        if crate::web::browse::runs_script(args) {
            notes.push(EVAL_NOTE);
        }
        if !notes.is_empty() {
            reply["note"] = json!(notes.join(" "));
        }
        if self.verb == Verb::Close {
            crate::web::browse::forget_learned(&on, &self.session);
        }
        reply
    }
}

/// What an `eval`'s reply says: the requests the agent's own script makes are never learned, and what is.
pub(super) const EVAL_NOTE: &str = "The requests your script makes (a fetch or an XHR of your own) are never learned: a call you wrote isn't the site's own. Drive the page instead (click, fill, press, select) and the call the site's page sends becomes a route.";

/// What the reply says, and what to ask the owner, when a step came to something the owner must do (`browse::came_to`).
fn needs_owner(came: &crate::web::browse::Came, site: &str) -> Option<(String, String)> {
    match came {
        crate::web::browse::Came::Done => None,
        crate::web::browse::Came::Unchanged => Some((
            "The click changed nothing: the page is at the same address and shows the same as before. A control that does nothing usually needs a sign-in, so this page needs the owner: ask_owner, then take a snapshot and carry on. Don't click it again.".into(),
            format!("sign in to {site}: the page's controls do nothing signed out"),
        )),
        crate::web::browse::Came::Walled { at } => Some((
            format!("The site sent the page to {at} instead of the one asked for, naming it to come back to: a sign-in or a check. The page needs the owner: ask_owner, and the page is yours again once they are done."),
            format!("sign in to {site}: it sent the page to its sign-in"),
        )),
    }
}

/// The browsing session an agent's command belongs to: its key, and the session it runs in (`session`: the MCP
/// session its client opened, else one it names, e.g. one per SDK client). Each session has its own tab in a site's
/// browser (`browse::tab_of`), so agents browsing the same site at once each read and drive their own page, even two
/// sharing one key; a key's commands that name no session share one tab, as before sessions.
pub(super) fn browse_session(a: &Agent, named: &str) -> String {
    format!("{}:{}", a.index, named.trim())
}

/// Asks the owner to approve paying with a card from the vault, and waits for their answer: the window shows them
/// the card, the site it goes to and, for a page, the page itself live, where they read the amount. Ok once they
/// approve; the agent hears a refusal or a lapse as the call's error, never the card.
pub(super) async fn ask_to_pay(node: &Arc<Node>, a: &Agent, on: &str, session: Option<&str>, pay: crate::web::hands::Pay) -> Result<(), Fail> {
    if store::load_settings().paused {
        return Err(Fail::Status(StatusCode::SERVICE_UNAVAILABLE, "the node is paused by its owner".into()));
    }
    if crate::web::hands::asks().iter().any(|x| x.site == on) {
        return Err(Fail::Status(StatusCode::CONFLICT, format!("{on} is already waiting on the owner")));
    }
    let why = format!("approve paying with {} on {}", pay.card, pay.merchant);
    let (card, merchant) = (pay.card.clone(), pay.merchant.clone());
    store::log_activity(&store::Activity::new(a.name.clone(), on.to_string(), format!("Asked you to {why}"), "vault", "waiting"));
    let events = node.events.clone();
    // The window shows the checkout of the session asking, whichever session acts on the site meanwhile.
    let tab = session.map(crate::web::browse::tab_of);
    let answer = crate::web::hands::ask(on, tab.as_deref(), &why, &a.name, std::time::Duration::from_secs(crate::web::hands::ASK_WAIT), Some(pay), |ask| {
        events.tell("hands", &json!({ "kind": "ask", "site": ask.site, "ask": ask }));
        events.emit("activity", ());
    })
    .await;
    match answer {
        crate::web::hands::Answer::Done => Ok(()),
        crate::web::hands::Answer::Declined => Err(Fail::Status(StatusCode::FORBIDDEN, format!("the owner declined paying with {card} on {merchant}: don't try the card again for this, tell the user"))),
        crate::web::hands::Answer::NoAnswer => {
            node.events.emit("hands", json!({ "kind": "lapsed", "site": on }));
            Err(Fail::Status(StatusCode::REQUEST_TIMEOUT, format!("the owner didn't answer whether to pay with {card} on {merchant}, so nothing was filled: tell the user, and try again when they're there")))
        }
    }
}

/// A card goes into a checkout page only once the owner approved paying with it there. One approval covers the
/// checkout's fields (number, expiry, code, name) on that page's site, in the asking session's own tab, for
/// `browse::CARD_GRANT_SECS`; a later purchase, or another session's checkout, asks again.
async fn approve_checkout(node: &Arc<Node>, a: &Agent, args: &[String], site: &str, session: &str, card: &vault::CardRef) -> Result<(), Fail> {
    let (named, args2, session2) = (site.trim().to_string(), args.to_vec(), session.to_string());
    let (browser, on) = tokio::task::spawn_blocking(move || -> Result<(String, String), String> {
        let browser = crate::web::browse::site(&args2, Some(named.as_str()).filter(|s| !s.is_empty()), &session2)?;
        let (on, _) = crate::web::browse::checkout_site(&browser, &session2)?;
        // The owner's window shows the checkout of the session asking.
        crate::web::browse::to_front(&browser, &session2);
        Ok((browser, on))
    })
    .await?
    .map_err(|e| Fail::Status(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    if crate::web::browse::card_granted(&on, &card.label, session) {
        return Ok(());
    }
    let shown = card.shown().map_err(|e| Fail::Status(StatusCode::NOT_FOUND, e))?;
    ask_to_pay(node, a, &browser, Some(session), crate::web::hands::Pay { card: shown, merchant: on.clone(), route: None, inputs: Vec::new() }).await?;
    // The approval is for this session's checkout, the one the owner was shown: another session's on the same site
    // asks again.
    crate::web::browse::grant_card(&on, &card.label, session);
    Ok(())
}

/// `["ask_owner", what the agent needs]`: the page needs the owner (a sign-in the vault has no login for, a check only a
/// person can pass). The window shows them the site's page live, and they click and type on it themselves; the
/// agent's call waits until they give it back, or until its time is up. The agent hears how it went and where the
/// page is now, never what was typed. The session the owner earned stays in the site's profile.
pub(super) async fn ask_owner(node: &Arc<Node>, a: &Agent, args: &[String], site: &str, session: &str) -> Result<Value, Fail> {
    if store::load_settings().paused {
        return Err(Fail::Status(StatusCode::SERVICE_UNAVAILABLE, "the node is paused by its owner".into()));
    }
    let (why, wait) = crate::web::hands::parse_ask(args).map_err(|e| Fail::Status(StatusCode::BAD_REQUEST, e))?;
    let (named, session2) = (site.trim().to_string(), session.to_string());
    let on = tokio::task::spawn_blocking(move || -> Result<String, String> {
        let on = crate::web::browse::site(&["snapshot".to_string()], Some(named.as_str()).filter(|s| !s.is_empty()), &session2)?;
        crate::web::browse::cdp_of(&on).ok_or_else(|| format!("{on}'s browser isn't open: open the page that needs the owner first ([\"open\", \"https://…\"]), then ask_owner"))?;
        // The owner's window shows the page of the session asking, not whichever tab acted last.
        crate::web::browse::to_front(&on, &session2);
        Ok(on)
    })
    .await?
    .map_err(|e| Fail::Status(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    if crate::web::hands::asks().iter().any(|x| x.site == on) {
        return Err(Fail::Status(StatusCode::CONFLICT, format!("{on}'s page is already waiting on the owner")));
    }
    // The ask must reach the owner: a window watching the node shows it. With none, one is opened; when none comes,
    // the agent hears so now, not after a wait nobody can answer.
    let watching = node.events.clone();
    crate::web::hands::reach_owner(move || watching.watchers(), crate::web::hands::open_window, crate::web::hands::WINDOW_WAIT)
        .await
        .map_err(|e| Fail::Status(StatusCode::SERVICE_UNAVAILABLE, e))?;
    store::log_activity(&store::Activity::new(a.name.clone(), on.clone(), format!("Asked you to take over the page: {why}"), "hands", "waiting"));
    let events = node.events.clone();
    // The window shows the asking session's page while the ask waits, whichever session acts on the site meanwhile.
    let tab = crate::web::browse::tab_of(session);
    let answer = crate::web::hands::ask(&on, Some(&tab), &why, &a.name, wait, None, |ask| {
        events.tell("hands", &json!({ "kind": "ask", "site": ask.site, "ask": ask }));
        events.emit("activity", ());
    })
    .await;
    let (s2, tab) = (on.clone(), crate::web::browse::tab_of(session));
    let url = tokio::task::spawn_blocking(move || crate::web::browse::page_url(&s2, Some(&tab))).await.ok().flatten().unwrap_or_default();
    let (output, note) = match answer {
        crate::web::hands::Answer::Done => (
            "The owner did it on the page and gave it back.",
            "The page is yours again, in the same profile, signed in if the owner signed in. Take a snapshot (snapshot -i) and carry on. Nothing the owner typed is shown to you. If a login should be kept for next time, the owner can save it to the vault; then you sign in with its vault: reference.",
        ),
        crate::web::hands::Answer::Declined => ("The owner gave the page back without doing it.", "Don't ask again for the same thing straight away: tell the user what you needed."),
        crate::web::hands::Answer::NoAnswer => {
            node.events.emit("hands", json!({ "kind": "lapsed", "site": on }));
            ("The owner didn't answer in time.", "The page is as it was. Ask again later, or tell the user what you need them to do.")
        }
    };
    Ok(json!({ "site": on, "output": output, "owner": answer, "url": url, "waited_s": wait.as_secs(), "note": note }))
}
