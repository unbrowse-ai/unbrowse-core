//! Browsing by hand: the node's browser driven a step at a time, and asking the owner when a page needs them.

use super::*;

/// One command in the node's browser, for an agent that has to act on a page by hand. The node learns from it
/// mechanically, off the agent's path (`learn::learn_auto`): a call that sent what was typed as soon as it lands,
/// and a page that was only read when the agent leaves it. Closing the browser ends the flow first, while the
/// browser still holds the session the route will run with.
/// The browser made ready for `need` as `how` allows (`browsers::ensure`), else the failure saying what it lacks.
pub(super) async fn ready(node: &Arc<Node>, need: crate::browsers::Need, how: crate::browsers::Use) -> Result<(), Fail> {
    let n = node.clone();
    tokio::task::spawn_blocking(move || crate::browsers::ensure(&n, need, how)).await.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?.map_err(browser_missing)
}

/// The page as actions, not text: each interactive element the browser's own snapshot names, with its stable ref, role,
/// accessible name, state and the commands it takes. Nothing is clicked and nothing is paid; a page that isn't open is
/// the same browser_missing a browse command would give.
pub(super) async fn do_observe(node: &Arc<Node>, a: &Agent, site: String, session: String, goal: String) -> Result<Value, Fail> {
    let reply = do_browse(node, a, vec!["snapshot".into(), "-i".into()], site.clone(), goal, &session).await?;
    let text = reply.get("output").and_then(|o| o.as_str()).unwrap_or_default();
    Ok(json!({
        "site": reply.get("site").cloned().unwrap_or(json!(site)),
        "elements": parse_snapshot(text),
    }))
}

/// The interactive elements in a snapshot (`- button "Go" [disabled, ref=e2]`): the ref the browser hands out, the role,
/// the accessible name, its state and what it takes. A line without a ref is text, not an action.
pub(crate) fn parse_snapshot(text: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim_start().strip_prefix("- ").unwrap_or(line.trim_start());
        if line.is_empty() {
            continue;
        }
        let first = line.split_whitespace().next().unwrap_or("");
        let role = first.trim_end_matches(':');
        let name = {
            let after = line.find('"').map(|i| &line[i + 1..]).unwrap_or_default();
            after.find('"').map(|i| after[..i].replace("\\\"", "\"")).unwrap_or_default()
        };
        // The first bracket group is the element's own: a later one describes what it does (`clickable [cursor:pointer]`).
        let attrs = line.find('[').and_then(|open| line[open..].find(']').map(|close| &line[open + 1..open + close])).map(parse_attrs).unwrap_or_default();
        let Some(reference) = attrs.get("ref").cloned() else { continue };
        let mut v = json!({ "ref": reference, "role": role, "name": name, "actions": actions_for(role) });
        if let Some(value) = attrs.get("disabled") {
            v["disabled"] = json!(value != "false");
        }
        if let Some(value) = attrs.get("checked") {
            v["checked"] = json!(value != "false");
        }
        if let Some(value) = attrs.get("value") {
            v["value"] = json!(value);
        }
        out.push(v);
    }
    out
}

fn parse_attrs(body: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    for part in body.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (k, v) = part.split_once('=').unwrap_or((part, "true"));
        let v = v.trim().trim_matches('"').trim_matches('\'');
        out.insert(k.trim().to_ascii_lowercase(), v.to_string());
    }
    out
}

/// What a role takes: the commands an agent can send at its ref.
fn actions_for(role: &str) -> Vec<&'static str> {
    match role {
        "textbox" | "searchbox" | "combobox" | "spinbutton" => vec!["fill", "type"],
        "checkbox" | "radio" | "switch" => vec!["check", "uncheck"],
        "select" | "listbox" => vec!["select"],
        "file" | "button-file" => vec!["upload"],
        "button" | "link" | "menuitem" | "tab" | "option" | "treeitem" => vec!["click"],
        _ => vec!["click"],
    }
}

pub(super) async fn do_browse(node: &Arc<Node>, a: &Agent, args: Vec<String>, site: String, goal: String, named: &str) -> Result<Value, Fail> {
    // A command whose words came as one item is the agent's to resend, said before any browser starts.
    if let Some(said) = crate::browse::words_run_together(&args) {
        return Err((StatusCode::BAD_REQUEST, said));
    }
    // Every command runs in the node's browser: none here is `browser_missing`, after fetching it when the owner lets
    // the node.
    ready(node, crate::browsers::Need::Hands, crate::browsers::Use::Auto).await?;
    let session = browse_session(a, named);
    if args.first().map(String::as_str) == Some("ask_owner") {
        return ask_owner(node, a, &args, &site, &session).await;
    }
    // A card goes into a checkout only once the owner approved paying with it there (`approve_checkout`); the
    // browser's own fill refuses one they haven't (`browse::fill_card`).
    if let Some(card) = crate::browse::card_fill(&args) {
        approve_checkout(node, a, &args, &site, &session, &card).await?;
    }
    let who = a.name.clone();
    let started = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
    let verb = args.first().cloned().unwrap_or_default();
    let closes = verb == "close";
    let leaves = matches!(verb.as_str(), "open" | "goto" | "navigate");
    // A command that acts on the page can send something: the reply waits for what it set off and for the learn, so
    // a route it made is named in this very reply and the agent can call it from the next step.
    let acts = matches!(verb.as_str(), "click" | "dblclick" | "press" | "fill" | "type" | "select" | "check" | "uncheck" | "upload");
    let learning = store::load_settings().map_while_browsing;
    let eye = {
        let events = node.events.clone();
        move |e: learn::Eye| match &e {
            learn::Eye::Frame(note) => events.emit("frame", note),
            _ => events.tell("eye", &e),
        }
    };
    let (who2, eye2, goal2, verb2, session2) = (who.clone(), eye.clone(), goal.clone(), verb.clone(), session.clone());
    let args_said = args.clone();
    let opened_for = goal.trim().to_string();
    let n = node.clone();
    // The step ends on its ask's stop flag (`mint::stops_with`): a wait for the site's profile, a walk it starts.
    let stop = super::mcp::ask_stop();
    super::asks::phase("browse");
    let out = tokio::task::spawn_blocking(move || unbrowse_learn::mint::stops_with(stop, || {
        let (goal, session) = (goal2, session2);
        let named = Some(site.as_str()).filter(|s| !s.is_empty());
        let on = crate::browse::site(&args, named, &session)?;
        // A goal names the flow it was given in. One given with a page to open is that page's: the flow being left
        // keeps its own, and is learned under it below.
        if !goal.trim().is_empty() && !leaves {
            crate::browse::set_goal(&on, &session, &goal);
        }
        // The flow being left (a tab closing, another page opening) is learned before the reply, so the reply names
        // what it learned: the agent judges it (`unbrowse_judge`) before a goal calls it.
        let leaving = (learning && (closes || leaves)).then(|| learn::leaving(&on, &session, started));
        if learning && (closes || leaves) {
            if let Some((r, sent)) = learn::learn_auto(&on, &session, Some(started), &who2, &eye2) {
                crate::browse::credit_learned(&on, &session, &r.id, sent);
            }
        }
        if closes {
            crate::browse::set_goal(&on, &session, "");
        }
        // From here, a call the browser sends is this session's step's, until another session's command starts.
        crate::browse::note_acted(&on, &session, started);
        // A site with a passkey in the vault gets the node's authenticator before the page can ask for it, and again
        // once a command has started its browser.
        if let Ok(keys) = n.key() {
            crate::passkey::on_browse(&on, keys);
            // A page may show a vault password before any is filled: the reply hides it all the same.
            crate::browse::know_vault(&on, keys)?;
        }
        // What the tab showed before a click, to tell after it whether the click did anything (`browse::came_to`).
        let tab = crate::browse::tab_of(&session);
        let clicks = matches!(verb2.as_str(), "click" | "dblclick");
        let before = if clicks { crate::browse::look(&on, &tab) } else { None };
        // Where the browsing log ends before the step: the step's own lines (the page it landed on, what a script
        // sent) are the ones after.
        let mark = crate::browse::log_mark(&on);
        // Whether the tab takes a vault fill before the step: a script that runs in it ends that, and the reply says so
        // before the agent finds out by a refused fill.
        let scripted_before = crate::browse::script_may_have_run(&on, crate::browse::Scope::Tab(&tab));
        let done = match (crate::browse::card_fill(&args), crate::browse::vault_fill(&args)) {
            (Some(_), _) => n.key().and_then(|keys| crate::browse::fill_card(&args, named, &who2, &session, keys)),
            (None, Some(_)) => n.key().and_then(|keys| crate::browse::fill_from_vault(&args, named, &who2, &session, keys)),
            (None, None) => crate::browse::act(&args, named, &who2, &session),
        };
        if let Some(leaving) = leaving {
            leaving.over(done.is_ok());
        }
        if let (Ok(_), Ok(keys)) = (&done, n.key()) {
            crate::passkey::on_browse(&on, keys);
            // A vault login filled is an *agent's* sign-in, and a passkey one could make would be a credential
            // stronger than the agent's own key: this arms nothing (`passkey::SignIn`). The owner's own sign-in
            // (`ask_owner`) is what enrols one, and `passkey enrol <site>` arms it by hand.
            if crate::browse::vault_fill(&args).is_some() {
                crate::passkey::signed_in(crate::passkey::SignIn::Agent, &on, keys);
            }
        }
        // Closing writes the calls the page never read the answers of: what the browsing made is read once more with them.
        if learning && closes && done.is_ok() {
            learn::note_setups(&on);
        }
        if learning && acts && done.is_ok() {
            // The browser logs a finished request only once it has settled (most of a second, and the next event
            // after): a click that may send what was typed waits long enough to see it, a fill less.
            let sends = !matches!(verb2.as_str(), "fill" | "type") && crate::browse::typed_on(&on);
            let quiet = std::time::Duration::from_millis(if sends { 2000 } else { 1000 });
            crate::browse::settle(&on, quiet, std::time::Duration::from_secs(6));
            if let Some((r, sent)) = learn::learn_now(&on, &session, &who2, &eye2) {
                crate::browse::credit_learned(&on, &session, &r.id, sent);
            }
        } else if before.is_some() && done.is_ok() {
            // What a click set off lands once the page goes quiet: the learn above waited for it; without one, this does.
            crate::browse::settle(&on, std::time::Duration::from_millis(1000), std::time::Duration::from_secs(6));
        }
        // A navigation the browser never got the page for (no address, nothing listening) is a page that isn't there,
        // said as one, not a step that failed.
        let unreached = leaves && matches!(&done, Err(e) if crate::browse::never_reached(e));
        let mut passed: Option<String> = None;
        let came = match &done {
            Ok(_) if clicks || leaves => {
                let asked = if leaves { args.get(1).map(String::as_str) } else { None };
                // The document the tab shows, read from the step's lines; the page asked for when the tab shows none
                // of the site's (the browser's own page for a site it couldn't reach). A click that loaded no page
                // has none, and isn't waited on for one. A navigation is read until it lands on a page: past a door
                // that only waits on its own code, and once its document is written (`browse::landed_settled`).
                let read = || {
                    let after = crate::browse::look(&on, &tab);
                    let at = after.as_ref().map(|l| l.url.clone()).or_else(|| asked.map(String::from));
                    let landed = at.and_then(|at| match leaves {
                        true => crate::browse::landed_read(&on, mark, |lines| crate::browse::landed_in(lines, &at)),
                        false => crate::browse::landed_in(&crate::browse::lines_since(&on, mark), &at),
                    });
                    (after, landed)
                };
                let (after, landed, looks) = match leaves {
                    true => crate::browse::landed_settled(read, std::thread::sleep),
                    false => {
                        let (after, landed) = read();
                        (after, landed, 0)
                    }
                };
                // The program's words name the page it returned on: past a door, that was the door.
                if looks > 0 {
                    passed = landed.as_ref().map(crate::browse::landed_said);
                }
                crate::browse::came_to_page(&verb2, asked, before.as_ref(), after.as_ref(), landed.as_ref())
            }
            Err(_) if unreached => crate::browse::Came::Gone { status: 0 },
            _ => crate::browse::Came::Done,
        };
        let done = match done {
            Err(e) if unreached => Ok(e),
            Ok(_) if passed.is_some() => Ok(passed.unwrap_or_default()),
            other => other,
        };
        // An eval's note on the requests a script sends is for one that sent some: read from the step's lines, looked
        // for as long as the browser program takes to write a finished request (`browse::script_sent`).
        let sent = done.is_ok() && crate::browse::runs_script(&args) && crate::browse::script_sent(&on, &tab, mark);
        let unfillable = no_fill_note(&args, scripted_before, done.is_ok()).is_some();
        // A login made by vault:new: is kept once the site accepted the sign-up, read after every step on the site.
        let kept = match n.key() {
            Ok(keys) => crate::browse::sign_ups_accepted(&on, |tab| crate::browse::asks_a_password(&on, tab), |r, who| crate::vault::keep_new(&crate::vault_keep(Ok(keys))?, r, who)),
            Err(_) => Vec::new(),
        };
        let waiting = crate::browse::sign_ups_waiting(&on);
        done.map(|text| (on, text, came, sent, unfillable, kept, waiting))
    }))
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    node.events.emit("activity", ());
    // A command that timed out may still have done its work (a page that never goes quiet still loaded): the node
    // learns from what the browser did either way.
    let on = match &out {
        Ok((on, ..)) => Some(on.clone()),
        Err(_) => crate::browse::last_site(&session),
    };
    if let (true, Some(on)) = (leaves && !learning, &on) {
        crate::browse::set_goal(on, &session, &goal);
    }
    if let (true, false, Some(on)) = (learning, closes, on) {
        let (n, session) = (node.clone(), session.clone());
        tokio::task::spawn_blocking(move || {
            if leaves {
                crate::browse::set_goal(&on, &session, &goal);
            }
            // What the command set off lands in the log once it settles. A command that acts on the page was learned
            // from before its reply; this catches what landed later still. A page just opened set nothing off: it is
            // learned when the agent leaves it, under the goal it was opened for, and reported then.
            if !leaves {
                std::thread::sleep(std::time::Duration::from_secs(2));
                if let Some((r, sent)) = learn::learn_auto(&on, &session, None, &who, &eye) {
                    crate::browse::credit_learned(&on, &session, &r.id, sent);
                }
                // The browser is the truth for the session: what a step did to it (signed in, signed out, chose a
                // country) is what the site's routes run with from now on. A route that still read a members' page
                // after its browser had signed out was running on a copy the browser no longer held.
                let site = unbrowse_learn::identity::site_of(&on);
                let hosts: std::collections::BTreeSet<String> = store::load_routes().into_iter().map(|r| r.site).filter(|h| unbrowse_learn::identity::site_of(h) == site).collect();
                for host in hosts {
                    learn::refresh_jar(&host, &on);
                }
                // And what the node itself said of the site's routes before the step is said of a site that has
                // since been acted on: those routes get another try (`store::forget_node_verdicts`).
                store::forget_node_verdicts(&site);
            }
            n.events.emit("activity", ());
        });
    }
    // A step the owner's pause stopped is the pause, not a step that failed.
    let (on, output, came, sent, unfillable, kept, waiting) = out.map_err(|e| (if e == crate::outcome::PAUSED { StatusCode::SERVICE_UNAVAILABLE } else { StatusCode::UNPROCESSABLE_ENTITY }, e))?;
    let mut reply = json!({ "site": on, "output": output });
    // A step that landed elsewhere than asked, on a page that isn't there or asks for a person, or a click that
    // changed nothing, isn't done: the reply says where it landed, and what to do next.
    let owner = || crate::hands::owner_reach(node.events.watchers(), crate::browsers::headless_only()) != "off";
    if let Some(landed) = came_said(&came, &on, came != crate::browse::Came::Done && owner()) {
        reply["output"] = json!(landed.said);
        if landed.needs_owner {
            reply["needs_owner"] = json!(true);
        }
        landed.outcome.put(&mut reply);
    }
    // What this browsing has learned so far, and a route that already does what the page was opened for: from here the
    // agent calls the route, no more clicking through that flow.
    let routes = store::load_routes();
    let brief = |r: &store::Route| {
        let mut b = json!({ "route_id": r.id, "what": r.what, "inputs": r.inputs.iter().map(|i| &i.name).collect::<Vec<_>>(), "write": r.write });
        let files: Vec<&String> = r.inputs.iter().filter(|i| i.file).map(|i| &i.name).collect();
        if !files.is_empty() {
            b["file_inputs"] = json!(files);
        }
        b
    };
    // A route judged wrong for a page (by an agent, or by the node when the site showed it deaf to what was asked) is
    // never handed over as what the browsing learned or as the route for its goal.
    let routes: Vec<store::Route> = routes.into_iter().filter(|r| r.judged.wrong.is_empty()).collect();
    let learned: Vec<Value> = crate::browse::learned(&on, &session).iter().filter_map(|id| routes.iter().find(|r| &r.id == id)).map(brief).collect();
    let site = unbrowse_learn::identity::site_of(&on);
    let for_goal = Some(opened_for.as_str())
        .filter(|g| leaves && !g.is_empty())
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
    if let Some(note) = eval_note(&args_said, sent) {
        notes.push(note);
    }
    if unfillable {
        notes.push(NO_FILL_AFTER_A_SCRIPT);
    }
    if matches!(came, crate::browse::Came::CarriesCheck { .. }) {
        notes.push(CARRIES_A_CHECK);
    }
    let sign_up = sign_up_note(&kept, &waiting);
    if let Some(said) = &sign_up {
        notes.push(said.as_str());
    }
    // A page that needs a person may be one the agent can see and finish itself: say so before it asks the owner.
    if reply.get("needs_owner").and_then(|v| v.as_bool()) == Some(true) {
        notes.push("Before ask_owner, try unbrowse_challenge: it shows you the page's check as a picture and takes your clicks one step at a time (look, click, drag, type, press, done). What the picture can't settle (a sign-in, a code only a person has) is the owner's.");
    }
    if !notes.is_empty() {
        reply["note"] = json!(notes.join(" "));
    }
    if closes {
        crate::browse::forget_learned(&on, &session);
    }
    Ok(reply)
}

/// What an open of a page that carries a check for a person among its own content says: it is the page, and the check
/// is met when it stands in the way, with unbrowse_challenge.
pub(super) const CARRIES_A_CHECK: &str = "This page carries a check for a person (a widget among its own fields): it is the page asked for. Fill and click as usual; when the check stands in the way (a submit stays disabled, or the check opens), meet it with unbrowse_challenge (look, click, done) before ask_owner.";

/// What the reply to the first script in a tab says: the tab takes no vault fill from then on, and the order that keeps
/// one possible (`browse::no_secret_after_a_script`).
pub(super) const NO_FILL_AFTER_A_SCRIPT: &str = "Your script ran in this tab, so it takes no vault fill from now until it closes: what a script leaves on a page could hear what the node types. To fill a login, close this tab, open the page again and fill before any script; click, type and press run no code of yours, and so do unbrowse_challenge's steps for a human check, so the tab stays fillable.";

/// What a step on a site with a sign-up under way says of its new logins: the ones kept now the site accepted them,
/// and the ones not kept yet, so `unbrowse_logins` listing nothing for them is no surprise.
pub(super) fn sign_up_note(kept: &[String], waiting: &[String]) -> Option<String> {
    let mut said = Vec::new();
    if !kept.is_empty() {
        said.push(format!("The site accepted the sign-up: the vault keeps {} now.", kept.join(", ")));
    }
    if !waiting.is_empty() {
        said.push(format!("{} is kept once the site accepts the sign-up (a request that sent the password answered with success, and the page asks for no password), not before: until then vault:new: fills the same password again.", waiting.join(", ")));
    }
    (!said.is_empty()).then(|| said.join(" "))
}

/// The note on a step that ended the tab's fills: a script that ran (`ran`) in a tab no script had run in.
pub(super) fn no_fill_note(args: &[String], scripted_before: bool, ran: bool) -> Option<&'static str> {
    (crate::browse::runs_script(args) && !scripted_before && ran).then_some(NO_FILL_AFTER_A_SCRIPT)
}

/// What an `eval`'s reply says: the requests the agent's own script makes are never learned, and what is.
pub(super) const EVAL_NOTE: &str = "The requests your script makes (a fetch or an XHR of your own) are never learned: a call you wrote isn't the site's own. Drive the page instead (click, fill, press, select) and the call the site's page sends becomes a route.";

/// The note an eval's reply carries: that the requests its script sent are never learned, for a script that sent one
/// (`sent`, read from the step's lines of the browsing log). A script that sent nothing hears nothing of it.
pub(super) fn eval_note(args: &[String], sent: bool) -> Option<&'static str> {
    (crate::browse::runs_script(args) && sent).then_some(EVAL_NOTE)
}

/// What a step that didn't come to what it asked says: the words in place of the browser's, what it came to with the
/// call to make next, and whether the page needs the owner.
pub(super) struct Landed {
    pub(super) said: String,
    pub(super) outcome: crate::outcome::Said,
    pub(super) needs_owner: bool,
}

/// What the reply says when a step came to something other than done (`browse::came_to_page`): a page that isn't there
/// is gone, with nothing to do on it; a check for a person is the agent's to try (`unbrowse_challenge`); a sign-in, a
/// wall or a click that changed nothing needs the owner (`ask_owner`), where the owner can be asked (`can_ask`, as
/// `unbrowse_whoami`'s owner says it). Where they can't, no next names ask_owner: a sign-in or a wall is
/// `owner_unavailable`, and the words say to tell the user what the page needs.
pub(super) fn came_said(came: &crate::browse::Came, site: &str, can_ask: bool) -> Option<Landed> {
    use crate::browse::Came;
    use crate::outcome::{Outcome, Said};
    const NO_OWNER: &str = " The owner keeps windows off this node, so ask_owner is refused: tell the user what the page needs instead.";
    let owner = |said: String, outcome: Outcome, from: &'static str, ask: String| match can_ask {
        true => Landed { said, outcome: Said::new(outcome, from).then("unbrowse_browse", json!({ "do": ["ask_owner", ask], "site": site })), needs_owner: true },
        false => Landed {
            said: said + NO_OWNER,
            outcome: Said::new(if outcome == Outcome::NeedsPerson { Outcome::OwnerUnavailable } else { outcome }, "owner.reach"),
            needs_owner: true,
        },
    };
    Some(match came {
        Came::Done | Came::CarriesCheck { .. } => return None,
        // A click that changed nothing needs hands the agent hasn't got; a page sent to a sign-in or a check, a person.
        Came::Unchanged => owner(
            "The click changed nothing: the page is at the same address and shows the same as before. A control that does nothing usually needs a sign-in, so this page needs the owner: ask_owner, then take a snapshot and carry on. Don't click it again.".into(),
            Outcome::NeedsHands,
            "browse.came_to",
            format!("sign in to {site}: the page's controls do nothing signed out"),
        ),
        Came::Walled { at } => owner(
            format!("The site sent the page to {at} instead of the one asked for, naming it to come back to: a sign-in or a check. The page needs the owner: ask_owner, and the page is yours again once they are done."),
            Outcome::NeedsPerson,
            "browse.came_to",
            format!("sign in to {site}: it sent the page to its sign-in"),
        ),
        Came::SignIn { at } => owner(
            format!("The page landed on {at} instead of the one asked for, and it asks for a password: a sign-in. Fill it from the vault when unbrowse_logins lists a login for {site}; else the page needs the owner: ask_owner, and the page is yours again once they are done."),
            Outcome::NeedsPerson,
            "browse.landed.sign_in",
            format!("sign in to {site}: it sent the page to its sign-in"),
        ),
        Came::Check { at } => Landed {
            said: format!("The page landed on {at}, a check that asks for a person, not the page asked for. Try it yourself with unbrowse_challenge (look, then click, drag, type, press, done); what the picture can't settle is the owner's: ask_owner."),
            outcome: Said::new(Outcome::Challenge, "browse.landed.check").then("unbrowse_challenge", json!({ "action": "look", "site": site })),
            needs_owner: false,
        },
        Came::Gone { status: 0 } => Landed {
            said: "The page didn't load: the browser got no answer from the site (offline, or an address that doesn't resolve), and shows its own error page. There is nothing on it to drive.".into(),
            outcome: Said::new(Outcome::Gone, "browse.landed.status"),
            needs_owner: false,
        },
        Came::Gone { status } => Landed {
            said: format!("The page answered {status}: the site's error page, not the page asked for. There is nothing on it to drive; check the address."),
            outcome: Said::new(Outcome::Gone, "browse.landed.status"),
            needs_owner: false,
        },
    })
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
pub(super) async fn ask_to_pay(node: &Arc<Node>, a: &Agent, on: &str, session: Option<&str>, pay: crate::hands::Pay) -> Result<(), Fail> {
    if store::load_settings().paused {
        return Err((StatusCode::SERVICE_UNAVAILABLE, crate::outcome::PAUSED.into()));
    }
    if crate::hands::asks().iter().any(|x| x.site == on) {
        return Err((StatusCode::CONFLICT, format!("{on} is already waiting on the owner")));
    }
    let why = format!("approve paying with {} on {}", pay.card, pay.merchant);
    let (card, merchant) = (pay.card.clone(), pay.merchant.clone());
    store::log_activity(&store::Activity {
        at: store::now(),
        who: a.name.clone(),
        site: on.to_string(),
        what: format!("Asked you to {why}"),
        kind: "vault".into(),
        result: "waiting".into(),
        ms: None,
        unb: None,
        tx: None,
        note: None,
    });
    let events = node.events.clone();
    // The window shows the checkout of the session asking, whichever session acts on the site meanwhile.
    let tab = session.map(crate::browse::tab_of);
    let answer = crate::hands::ask(on, tab.as_deref(), &why, &a.name, std::time::Duration::from_secs(crate::hands::ASK_WAIT), Some(pay), |ask| {
        events.tell("hands", &json!({ "kind": "ask", "site": ask.site, "ask": ask }));
        events.emit("activity", ());
    })
    .await;
    match answer {
        crate::hands::Answer::Done => Ok(()),
        crate::hands::Answer::Declined => Err((StatusCode::FORBIDDEN, format!("the owner declined paying with {card} on {merchant}: don't try the card again for this, tell the user"))),
        crate::hands::Answer::NoAnswer => {
            node.events.emit("hands", json!({ "kind": "lapsed", "site": on }));
            Err((StatusCode::REQUEST_TIMEOUT, format!("the owner didn't answer whether to pay with {card} on {merchant}, so nothing was filled: tell the user, and try again when they're there")))
        }
    }
}

/// A card payment that went without asking, in the activity the owner reads: nothing about it is silent.
pub(super) fn paid_within_limit(node: &Arc<Node>, a: &Agent, card: &str, site: &str, amount: Option<f64>) {
    store::log_activity(&store::Activity {
        at: store::now(),
        who: a.name.clone(),
        site: site.to_string(),
        what: format!("Paid {} with {card} on {site}, within your limit", amount.map(|x| x.to_string()).unwrap_or_default()),
        kind: "vault".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note: None,
    });
    node.events.emit("activity", ());
}

/// A card goes into a checkout page only once the owner approved paying with it there. One approval covers the
/// checkout's fields (number, expiry, code, name) on that page's site, in the asking session's own tab, for
/// `browse::CARD_GRANT_SECS`; a later purchase, or another session's checkout, asks again.
async fn approve_checkout(node: &Arc<Node>, a: &Agent, args: &[String], site: &str, session: &str, card: &vault::CardRef) -> Result<(), Fail> {
    let (named, args2, session2) = (site.trim().to_string(), args.to_vec(), session.to_string());
    let (browser, on) = tokio::task::spawn_blocking(move || -> Result<(String, String), String> {
        let browser = crate::browse::site(&args2, Some(named.as_str()).filter(|s| !s.is_empty()), &session2)?;
        let (on, _) = crate::browse::checkout_site(&browser, &session2)?;
        // The owner's window shows the checkout of the session asking.
        crate::browse::to_front(&browser, &session2);
        Ok((browser, on))
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::UNPROCESSABLE_ENTITY, e))?;
    if crate::browse::card_granted(&on, &card.label, session) {
        return Ok(());
    }
    let shown = card.shown().map_err(|e| (StatusCode::NOT_FOUND, e))?;
    // Within the owner's limit nothing asks (spec §103): the amount the agent states has to be on the page, so an agent
    // can't state one the page never shows. Anything else asks, and says why.
    let amount = crate::browse::card_amount(args);
    let shows = match amount {
        Some(x) => {
            let (b, s) = (browser.clone(), session.to_string());
            tokio::task::spawn_blocking(move || crate::browse::checkout_shows(&b, &s, x)).await.unwrap_or(false)
        }
        None => false,
    };
    let keys = node.key().map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, e))?;
    let keep = crate::vault_keep(Ok(keys as &dyn unbrowse_core::KeyStore)).map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, e))?;
    let over = match amount.filter(|_| !shows) {
        Some(x) if vault::card_limits(&keep).iter().any(|l| l.card == card.label && l.site == on) => Err(Some(format!("the agent says this costs {x}, and the page doesn't show that"))),
        _ => vault::take_from_limit(&keep, &card.label, &on, amount, store::now()),
    };
    let over = match over {
        Ok(()) => {
            paid_within_limit(node, a, &shown, &on, amount);
            crate::browse::grant_card(&on, &card.label, session);
            return Ok(());
        }
        Err(why) => why,
    };
    ask_to_pay(node, a, &browser, Some(session), crate::hands::Pay { card: shown, merchant: on.clone(), route: None, inputs: Vec::new(), over, amount }).await?;
    // The approval is for this session's checkout, the one the owner was shown: another session's on the same site
    // asks again.
    crate::browse::grant_card(&on, &card.label, session);
    Ok(())
}

/// `["ask_owner", what the agent needs]`: the page needs the owner (a sign-in the vault has no login for, a check only a
/// person can pass). The window shows them the site's page live, and they click and type on it themselves; the
/// agent's call waits until they give it back, or until its time is up. The agent hears how it went and where the
/// page is now, never what was typed. The session the owner earned stays in the site's profile.
pub(super) async fn ask_owner(node: &Arc<Node>, a: &Agent, args: &[String], site: &str, session: &str) -> Result<Value, Fail> {
    if store::load_settings().paused {
        return Err((StatusCode::SERVICE_UNAVAILABLE, crate::outcome::PAUSED.into()));
    }
    let (why, wait) = crate::hands::parse_ask(args).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let (named, session2) = (site.trim().to_string(), session.to_string());
    let on = tokio::task::spawn_blocking(move || -> Result<String, String> {
        let on = crate::browse::site(&["snapshot".to_string()], Some(named.as_str()).filter(|s| !s.is_empty()), &session2)?;
        crate::browse::cdp_of(&on).ok_or_else(|| format!("{on}'s browser isn't open: open the page that needs the owner first ([\"open\", \"https://…\"]), then ask_owner"))?;
        // A script the agent ran there could hear what the owner types: such a page never goes to the owner.
        if crate::browse::script_may_have_run(&on, crate::browse::Scope::Tab(&crate::browse::tab_of(&session2))) {
            return Err(crate::browse::SCRIPTED_FOR_THE_OWNER.to_string());
        }
        // The owner's window shows the page of the session asking, not whichever tab acted last.
        crate::browse::to_front(&on, &session2);
        Ok(on)
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
    .map_err(|e| (StatusCode::UNPROCESSABLE_ENTITY, e))?;
    if crate::hands::asks().iter().any(|x| x.site == on) {
        return Err((StatusCode::CONFLICT, format!("{on}'s page is already waiting on the owner")));
    }
    // The ask must reach the owner: a window watching the node shows it. With none, one is opened; when none comes,
    // the agent hears so now, not after a wait nobody can answer.
    let watching = node.events.clone();
    crate::hands::reach_owner(move || watching.watchers(), crate::hands::open_window, crate::hands::WINDOW_WAIT)
        .await
        .map_err(|e| (StatusCode::SERVICE_UNAVAILABLE, e))?;
    store::log_activity(&store::Activity {
        at: store::now(),
        who: a.name.clone(),
        site: on.clone(),
        what: format!("Asked you to take over the page: {why}"),
        kind: "hands".into(),
        result: "waiting".into(),
        ms: None,
        unb: None,
        tx: None,
        note: None,
    });
    let events = node.events.clone();
    // The window shows the asking session's page while the ask waits, whichever session acts on the site meanwhile.
    let tab = crate::browse::tab_of(session);
    let answer = crate::hands::ask_alone(&on, Some(&tab), &why, &a.name, wait, |ask| {
        events.tell("hands", &json!({ "kind": "ask", "site": ask.site, "ask": ask }));
        events.emit("activity", ());
    })
    .await
    .ok_or((StatusCode::CONFLICT, format!("{on}'s page is already waiting on the owner")))?;
    let (s2, tab) = (on.clone(), crate::browse::tab_of(session));
    let url = tokio::task::spawn_blocking(move || crate::browse::page_url(&s2, Some(&tab))).await.ok().flatten().unwrap_or_default();
    // The owner just signed in by hand, on the page itself: a passkey the site offers to make next is theirs to keep.
    // This is the one place an enrolment arms itself, because it is the one sign-in that is the owner's own act. A
    // vault login an *agent* filled arms nothing (`passkey::signed_in`): a passkey signs in as the owner with no
    // password and no second factor, so an agent that could make one would hold a credential stronger than its key.
    if answer == crate::hands::Answer::Done {
        if let Ok(keys) = node.key() {
            crate::passkey::signed_in(crate::passkey::SignIn::Owner, &on, keys);
        }
    }
    let (output, note) = match answer {
        crate::hands::Answer::Done => (
            "The owner did it on the page and gave it back.",
            "The page is yours again, in the same profile, signed in if the owner signed in. Take a snapshot (snapshot -i) and carry on. Nothing the owner typed is shown to you. If a login should be kept for next time, the owner can save it to the vault; then you sign in with its vault: reference.",
        ),
        crate::hands::Answer::Declined => ("The owner gave the page back without doing it.", "Don't ask again for the same thing straight away: tell the user what you needed."),
        crate::hands::Answer::NoAnswer => {
            node.events.emit("hands", json!({ "kind": "lapsed", "site": on }));
            ("The owner didn't answer in time.", "The page is as it was. Ask again later, or tell the user what you need them to do.")
        }
    };
    Ok(json!({ "site": on, "output": output, "owner": answer, "url": url, "waited_s": wait.as_secs(), "note": note }))
}


/// Shows a page that asks for a person and takes one step on it, as the agent says: the picture and the page's own
/// answer come back every time, so the agent sees what its step did. `look` only shows the page; a page given as `url`
/// is opened in the session first.
#[allow(clippy::too_many_arguments)]
pub(super) async fn do_challenge(
    node: &Arc<Node>,
    a: &Agent,
    action: String,
    site: String,
    session: String,
    url: String,
    x: Option<f64>,
    y: Option<f64>,
    to_x: Option<f64>,
    to_y: Option<f64>,
    text: Option<String>,
    key: Option<String>,
    ms: Option<u64>,
) -> Result<Value, Fail> {
    ready(node, crate::browsers::Need::Hands, crate::browsers::Use::Auto).await?;
    let session = browse_session(a, &session);
    let who = a.name.clone();
    let (action, site, url) = (action.trim().to_string(), site.trim().to_string(), url.trim().to_string());
    // What the agent asked for, read before the browser: a step that names no point reaches no one.
    let act = if action == "look" {
        None
    } else {
        Some(unbrowse_learn::challenge::Act::of(&action, x, y, to_x, to_y, text.as_deref(), key.as_deref(), ms).map_err(|e| (StatusCode::BAD_REQUEST, e))?)
    };
    let (sess, what) = (session.clone(), action.clone());
    let out = tokio::task::spawn_blocking(move || match act {
        None => crate::challenge::look(&who, &site, &sess, &url),
        Some(act) => crate::challenge::act(&who, &site, &sess, act),
    })
    .await
    .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let out = out.map_err(|e| (StatusCode::UNPROCESSABLE_ENTITY, e))?;
    let asks = out.get("asks").and_then(|v| v.as_bool()).unwrap_or(true);
    let said_site = out
        .get("url")
        .and_then(|u| u.as_str())
        .and_then(|u| url::Url::parse(u).ok())
        .and_then(|u| u.host_str().map(unbrowse_learn::identity::site_of))
        .unwrap_or_default();
    node.events.emit("activity", ());
    store::log_activity(&store::Activity {
        at: store::now(),
        who: a.name.clone(),
        site: said_site,
        what: if action == "look" { "Showed a page that asks for a person".to_string() } else { format!("Took a step on a page that asks for a person: {what}") },
        kind: "challenge".into(),
        result: if asks { "waiting" } else { "done" }.into(),
        ms: None,
        unb: None,
        tx: None,
        note: None,
    });
    Ok(out)
}

#[cfg(test)]
mod observe_tests {
    use super::*;

    /// A snapshot line is an action: its ref, role, name, state and what it takes. A line with no ref is text.
    #[test]
    fn an_observed_page_is_actions_not_text() {
        let text = "- textbox \"Search\" [required, ref=e1]\n- button \"Go\" [disabled, ref=e2]\n- checkbox \"Remember\" [checked=true, ref=e3]\n- heading \"Flights\"";
        let els = parse_snapshot(text);
        assert_eq!(els.len(), 3, "{els:?}");
        assert_eq!(els[0]["ref"], "e1");
        assert_eq!(els[0]["role"], "textbox");
        assert_eq!(els[0]["name"], "Search");
        assert_eq!(els[0]["actions"], json!(["fill", "type"]));
        assert_eq!(els[1]["disabled"], true);
        assert_eq!(els[1]["actions"], json!(["click"]));
        assert_eq!(els[2]["checked"], true);
        assert_eq!(els[2]["actions"], json!(["check", "uncheck"]));
        let nested = parse_snapshot("- LabelText \"Stories\" [ref=e4] clickable [cursor:pointer, onclick]");
        assert_eq!(nested[0]["ref"], "e4", "{nested:?}");
        assert_eq!(nested[0]["role"], "LabelText");
        assert_eq!(nested[0]["name"], "Stories");
    }
}
