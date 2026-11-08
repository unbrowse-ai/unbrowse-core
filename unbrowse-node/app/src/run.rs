//! Running a route (PRD US-017, FR-8, FR-31): the graph replays over a Chrome-shaped transport with the node's
//! jar, the site's own page is walked again if the site has drifted, and every call is logged with its result.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use unbrowse_learn::screencast::FrameSink;

use serde::Serialize;
use unbrowse_learn::RouteClient;

use crate::store::{self, Activity};

#[derive(Serialize)]
pub struct CallResult {
    pub ok: bool,
    pub ms: u64,
    /// The route's answer: the target's JSON, cut down if it is large.
    pub data: Option<serde_json::Value>,
    pub error: Option<String>,
    /// Whether the site may now hold something this call wrote. A failed write that reached the site is never sent
    /// again by the node, so the agent must check before it retries.
    #[serde(default)]
    pub possible_commit: bool,
    /// What the caller may do next: `as_is` (retry as it was), `check_first` (ask the site what it holds), or
    /// `never` (the write landed).
    #[serde(default)]
    pub retry: Option<unbrowse_learn::Retry>,
    /// The rule the call ran under refused one of its requests before it was sent, or the redirect a request led to,
    /// and why (R2.28): the call never got where it was going, so it makes no line. Said to the caller in `error`;
    /// this is the node's own mark of it.
    #[serde(skip)]
    pub refused: Option<String>,
    /// When the answer was over the reply's size and was cut down: where, how much, and where the whole of it is.
    /// None when `data` is the whole answer.
    #[serde(default)]
    pub truncated: Option<Truncated>,
    /// Which of the answer's fields `data` carries, and every other one the caller can add by its path
    /// (`unbrowse_learn::fields`). None when the call failed.
    #[serde(default)]
    pub fields: Option<unbrowse_learn::fields::Shown>,
    /// The inputs that read on to the list's next page, by name: None when the route doesn't page, or the answer says
    /// the list ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub more: Option<HashMap<String, String>>,
}

/// How much answer a reply carries. An answer over it is cut down, never silently: the reply's `truncated` says
/// which lists and texts were cut, how many of each were kept, and where the whole answer was kept.
pub const REPLY_BUDGET: usize = 64 * 1024;

/// A list or a text the reply cut: at its JSON pointer in `data`, `kept` of its `total` items or characters.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Cut {
    pub at: String,
    pub kept: usize,
    pub total: usize,
    /// `items` for a list, `chars` for a text.
    pub unit: &'static str,
}

/// An answer the reply cut down to `REPLY_BUDGET`.
#[derive(Clone, Debug, Serialize)]
pub struct Truncated {
    /// The answer's size as the reply carries it, and whole, as JSON bytes.
    pub kept_bytes: usize,
    pub total_bytes: usize,
    /// The lists and texts cut, outermost first (the first 20).
    pub cuts: Vec<Cut>,
    /// The whole answer, as a file on the node's machine, when it could be kept.
    pub whole: Option<String>,
    pub note: String,
}

/// Numbers each call, so a window can pair a call's `end` with its `start` when many run at once.
static CALLS: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// A call as the window sees it: the light leaves the agent on `start` and the door answers on `end`.
#[derive(Clone, Serialize)]
pub struct CallEvent {
    /// The same on a call's `start` and its `end`.
    pub id: u64,
    pub phase: &'static str,
    pub route: String,
    pub site: String,
    pub what: String,
    pub agent: String,
    pub agent_index: Option<u32>,
    pub ok: Option<bool>,
    pub ms: Option<u64>,
    /// What the call paid, in USDC.
    pub paid_usdc: Option<f64>,
    /// The same as `paid_usdc`, under the name older windows and SDKs read.
    pub paid_unb: Option<f64>,
    pub at: u64,
    /// When, in milliseconds: a burst's wall time is read from these.
    pub at_ms: u64,
}

impl CallEvent {
    pub fn start(r: &store::Route, agent: &str, agent_index: Option<u32>) -> Self {
        CallEvent {
            id: CALLS.fetch_add(1, Ordering::Relaxed) + 1,
            phase: "start",
            route: r.id.clone(),
            site: r.site.clone(),
            what: r.what.clone(),
            agent: agent.to_string(),
            agent_index,
            ok: None,
            ms: None,
            paid_usdc: None,
            paid_unb: None,
            at: store::now(),
            at_ms: now_ms(),
        }
    }

    /// The same call answered.
    pub fn end(&self, res: &CallResult, paid: Option<f64>) -> Self {
        CallEvent { phase: "end", ok: Some(res.ok), ms: Some(res.ms), paid_usdc: paid, paid_unb: paid, at: store::now(), at_ms: now_ms(), ..self.clone() }
    }

    /// The same call, failed before the site answered (no such route, a missing input, the node's own error).
    pub fn failed(&self) -> Self {
        let ms = now_ms().saturating_sub(self.at_ms);
        CallEvent { phase: "end", ok: Some(false), ms: Some(ms), paid_usdc: None, paid_unb: None, at: store::now(), at_ms: now_ms(), ..self.clone() }
    }
}

/// `route` called with `filled`, with a heal's re-walk (if the site has drifted) showing its pictures to `frames`.
/// The route runs as the caller was shown it and the vault was checked against: this record, not whatever is on
/// disk by the time it runs.
/// `asked_for` are the answer's fields the caller adds to the route's defaults, by path, or `*` for the whole answer.
/// `node` opens the vault, should the site need signing in again.
///
/// It runs in the owner's own session: a node runs routes for its owner's agents only. Another contributor's route
/// runs here too, made from its body (`recipe::into_route`), under this owner's session for the site.
pub fn call_watched(mut route: store::Route, filled: &crate::vault::Filled, who: &str, frames: Option<FrameSink>, asked_for: &[String], node: Option<std::sync::Arc<crate::node::Node>>) -> Result<CallResult, String> {
    let socket_before = route.socket.as_ref().and_then(|s| serde_json::to_value(s).ok());
    // A host the owner excluded is one the node never learns from: no call goes there with its session, and no heal
    // walks it again, whoever calls and whenever the route was learned.
    if let Some(host) = store::excluded_host(&route, &store::load_settings().excluded) {
        return Err(format!("{host} is excluded in Settings: the node doesn't call it or walk it"));
    }
    // Whose rule every request of the call is held to: a route made from another contributor's body is someone else's.
    let egress = crate::share::egress(&route);
    if route.socket.is_some() && egress != unbrowse_learn::egress::Egress::Own {
        return Err("a route this node didn't learn itself never opens a socket: a body carries none".into());
    }
    // A file on this machine is the owner's: a route this node didn't learn itself never names one, so nothing in
    // the file root goes to a site on someone else's say.
    if let Some(i) = route.inputs.iter().find(|i| i.file).filter(|_| egress != unbrowse_learn::egress::Egress::Own) {
        return Err(format!("{} is a file on this node: a route that uploads one runs only if this node learned it", i.name));
    }
    let mut values: HashMap<String, String> = route.inputs.iter().filter_map(|i| Some((i.name.clone(), i.default.clone()?))).collect();
    values.extend(filled.values.iter().map(|(k, v)| (k.clone(), v.clone())));
    if let Some(missing) = route.inputs.iter().find(|i| !i.optional && !values.contains_key(&i.name)) {
        return Err(format!("the route needs a value for {}", missing.name));
    }
    // A login still named, not filled in, is a call nobody with the vault made (a remote caller): the reference
    // never goes to the site.
    if let Some(i) = route.inputs.iter().find(|i| values.get(&i.name).is_some_and(|v| crate::vault::Ref::parse(v).is_some())) {
        return Err(format!("{} is a login from this node's vault: only its owner or an agent of theirs can call with it", i.name));
    }
    let t0 = Instant::now();
    // Whether the call failed even after the node walked the route's page again and rebuilt its chain: the site
    // answered the walk, so the node, not the site, is the likelier fault, and it reports that itself.
    let mut rewalked = false;
    // A failure comes back twice: as the caller is told it, and whole, for the owner's log; and a third time as its
    // variant and status alone (`failure_variant`), the only words of it a bug report may carry.
    let mut refused = None;
    let mut variant = None;
    // The chain a heal found and a retry proved: the route from now on.
    let mut healed = None;
    let (answer, ledger): (Result<serde_json::Value, (String, String)>, unbrowse_learn::Ledger) = if route.socket.is_some() {
        let called = crate::socket::call(&mut route, &values, who);
        let socket_url = route.socket.as_ref().map(|s| s.url.clone()).unwrap_or_default();
        let mut ledger = unbrowse_learn::Ledger::frame(&socket_url, route.write);
        match called.answer {
            Ok(v) => {
                ledger.confirmed(1);
                (Ok(v), ledger)
            }
            Err(e) => {
                if called.possible_commit {
                    ledger.sending(1);
                }
                variant = Some("Socket: the socket call failed".to_string());
                (Err((e.clone(), e)), ledger)
            }
        }
    } else {
        let target = route.graph.steps.last().map(|s| (s.method.clone(), fragment(&s.url))).unwrap_or_default();
        // A route learned before graphs said their page goes out from the page it was learned on all the same.
        let mut graph = route.graph.clone();
        graph.page_origin = graph.page_origin.or_else(|| unbrowse_learn::graph::origin_of(&route.root));
        let client = RouteClient::new(graph).with_chrome_transport().with_egress(egress).with_judged_write(route.judged.writes).with_excluded(store::load_settings().excluded);
        // A heal walks the route's root, in the root's own browser.
        let root_host = url::Url::parse(&route.root).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_else(|| route.site.clone());
        let client = client.with_session_store(store::jars_dir());
        // A node with no Chromium calls the route as it is and answers what the site said: there is nothing to heal
        // it with, and the engine left to pick one would find a browser the owner kept the node off.
        crate::browsers::apply();
        let client = match (crate::browsers::current(), crate::browse::step_program()) {
            (Some(_), Some(program)) => client.with_browser(&program),
            (Some(_), None) => client.with_browser("in-process"),
            _ => client,
        };
        let mut client = client.with_cdp(crate::browse::cdp_of(&root_host)).with_root(&route.root, &target.0, &target.1);
        if let Some(sink) = frames {
            client = client.with_frames(sink);
        }
        // What the owner's browsing did on this site, when the route is the node's own to run in the browser.
        let site = unbrowse_learn::identity::site_of(&root_host);
        let own = egress == unbrowse_learn::egress::Egress::Own;
        // Whether the call went through a sign-in or a choice: its own answer is what says that took.
        let signed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut chose = false;
        let mut client = client.with_sign_in(if own { crate::setups::signing_in(site.clone(), root_host.clone(), who.to_string(), node.clone(), signed.clone()) } else { None });
        // A choice the route's calls depend on that the jar has lost is made again first: a store picked on the page asks
        // nothing back, so nothing later would show it had gone. A write's own steps are left as they were learned.
        if own && !route.write {
            let sends: Vec<&str> = route.graph.steps.iter().flat_map(|s| &s.fields).filter_map(|f| if let unbrowse_learn::Loc::Cookie(c) = &f.loc { Some(c.as_str()) } else { None }).collect();
            let jar: HashMap<String, String> = store::read_json(&store::jar_path(&root_host), &unbrowse_files::JAR);
            if let Some(choice) = crate::setups::load(&site).into_iter().find(|s| s.lost_from(&sends, &|c| jar.contains_key(c))) {
                if let Some(earned) = crate::setups::earn(&choice, &root_host, &site, who, None) {
                    client.absorb(earned);
                    chose = true;
                }
            }
        }
        let (mut answer, mut ledger) = client.call_with_ledger(&values);
        // The site answered with the page that asks what the owner already chose: it is chosen again, and asked again.
        if let Some(choice) = answer.as_ref().ok().filter(|_| own && !route.write).and_then(|v| crate::setups::load(&site).into_iter().find(|s| s.asked_by(v))) {
            if let Some(jar) = crate::setups::earn(&choice, &root_host, &site, who, None) {
                client.absorb(jar);
                chose = true;
                (answer, ledger) = client.call_with_ledger(&values);
            }
        }
        if chose || signed.load(std::sync::atomic::Ordering::Relaxed) {
            let asks_again = answer.as_ref().ok().is_some_and(|v| crate::setups::load(&site).iter().any(|s| s.asked_by(v)));
            crate::setups::judged_by_the_call(&site, who, answer.is_ok() && !asks_again);
        }
        rewalked = answer.is_err() && serde_json::to_value(client.graph()).ok() != serde_json::to_value(&route.graph).ok();
        healed = client.healed().cloned();
        if let Err(unbrowse_learn::ReplayError::Refused(why) | unbrowse_learn::ReplayError::RefusedHop(why)) = &answer {
            refused = Some(why.clone());
        }
        let steps = route.graph.steps.len();
        variant = answer.as_ref().err().map(|e| failure_variant(e, steps));
        (answer.map_err(|e| (told(&e, steps), e.to_string())), ledger)
    };
    let ms = t0.elapsed().as_millis() as u64;

    let writes = writes(&route);
    let possible_commit = ledger.possible_commit();
    let retry = Some(ledger.retry(writes));
    // Nothing the call hands back, or keeps, says a secret the vault filled in: it says the reference. Nor one the
    // node typed on the route's site, or the vault holds for it: a page that shows a password shows it in the answer
    // of the call that read it too.
    let mut secrets = filled.secrets.clone();
    secrets.extend(crate::browse::secrets_of(&unbrowse_learn::identity::site_of(&route.site)));
    let scrub = Scrub(&secrets);
    let mut truncated = None;
    let mut shown = None;
    // The fields a call of this route hands back by default, chosen once, from the first answer big enough to trim.
    let mut learned_fields = None;
    let mut more = None;
    let (ok, data, error, whole) = match answer {
        Ok(v) => {
            let v = scrub.json(v);
            more = route.paging.as_ref().and_then(|p| Some(HashMap::from([(p.input().to_string(), p.next(values.get(p.input()).map(String::as_str), &v)?)])));
            // Fields chosen from an answer of another shape than this one (the page's state, before the page answered
            // with what it renders) name nothing here: they are chosen again. One a value's answer happens to lack (a
            // search's category, for a word that has none) is no other shape, and what an agent is shown stays the same.
            let all = unbrowse_learn::fields::paths(&v);
            let held = route.fields.iter().filter(|p| all.iter().any(|f| &f.path == *p)).count() * 2 > route.fields.len();
            // Fields an agent said are the answer stay the defaults even on an answer that lacks them: a page that
            // came back without its records then reads as empty, for the agent to judge, never as other fields.
            // Defaults chosen before the rule could tell records from counts miss the records: they are chosen again.
            let stale = !held || unbrowse_learn::fields::misses_the_records(&route.fields, &all) || route.stats.fields_rule < unbrowse_learn::fields::DEFAULTS_RULE;
            let defaults = if !route.judged.fields && (route.fields.is_empty() || stale) {
                // What the caller asked for says which records answer it: a search's value is said back by them.
                let asked: Vec<String> = route.inputs.iter().filter(|i| !i.secret && !i.file).filter_map(|i| values.get(&i.name).cloned()).filter(|v| !unbrowse_learn::slots::bound_by_key(v)).collect();
                let d = unbrowse_learn::fields::defaults_on(&all, &route.what, &asked, &route.root);
                let d = unbrowse_learn::fields::page_defaults(&v, d, &asked);
                if !d.is_empty() && v.to_string().len() >= unbrowse_learn::fields::WHOLE_UNDER {
                    learned_fields = Some(d.clone());
                }
                d
            } else {
                route.fields.clone()
            };
            let (v, s) = unbrowse_learn::fields::shown(&v, &defaults, asked_for);
            let v = unbrowse_learn::fields::without_addresses(v, &route.what, asked_for);
            shown = Some(s);
            let (v, cut) = fit_reply(v, REPLY_BUDGET);
            truncated = cut.map(|(kept_bytes, total_bytes, cuts, all)| {
                let whole = keep_whole(&route.id, &all);
                let note = format!(
                    "The answer is {} KB, over the {} KB a reply carries: each list and text in cuts keeps only its first kept items or characters.{} Or ask the route for less: fewer fields, a smaller page or a narrower query.",
                    total_bytes / 1024,
                    REPLY_BUDGET / 1024,
                    whole.as_ref().map(|p| format!(" The whole answer is in {p} on the node's machine.")).unwrap_or_default()
                );
                Truncated { kept_bytes, total_bytes, cuts, whole, note }
            });
            (true, Some(v), None, None)
        }
        Err((told, whole)) => (false, None, Some(scrub.text(&told)), Some(scrub.text(&whole))),
    };
    record(&route, socket_before, ok, ms, whole.clone(), learned_fields, healed);
    if let Some(v) = variant.as_deref().filter(|_| !ok) {
        crate::report::note_failure(&route.id, v);
        if rewalked {
            crate::report::by_node("failed", "a route still failed after the node walked its page again", None, Some(&route), v);
        }
    }
    store::log_activity(&Activity {
        at: store::now(),
        who: who.to_string(),
        site: route.site.clone(),
        what: route.what.clone(),
        kind: "call".into(),
        result: if ok { "passed" } else { "failed" }.into(),
        ms: Some(ms),
        unb: None,
        tx: None,
        note: whole,
    });
    Ok(CallResult { ok, ms, data, error, possible_commit, retry, truncated, refused, fields: shown, more })
}

/// Calls route `id` with `inputs` for `who`. Blocking.
#[cfg(test)]
pub fn call(id: &str, inputs: &HashMap<String, String>, who: &str) -> Result<CallResult, String> {
    let route = store::load_route(id).ok_or_else(|| format!("no route {id}"))?;
    call_watched(route, &crate::vault::Filled::plain(inputs.clone()), who, None, &[], None)
}

/// Whether a call of `route` may change the site: any step that writes makes it a write, as the client that runs it
/// counts it (`route.write` is the target's label alone). The retry advice is read from the ledger with this label,
/// so an earlier write that may have landed is never answered "run it again as it was".
fn writes(route: &store::Route) -> bool {
    route.write || unbrowse_learn::ledger::route_writes(&route.graph)
}

/// The call's mark on the route as it is on disk now, not as it was when the call began: its stats, the socket a heal
/// found unless the record's socket changed meanwhile, and the chain a heal found (`chain`) on the same terms, so the
/// next call starts from it rather than walking again. That goes through this record, not `store::keep_learned`, so
/// a listed route or the owner's own is repaired too and keeps its place: a listing names a body already published,
/// which this leaves alone. A route deleted while the call ran stays deleted, and a listing set or ended meanwhile
/// stays as it was set.
fn record(route: &store::Route, socket_before: Option<serde_json::Value>, ok: bool, ms: u64, error: Option<String>, fields: Option<Vec<String>>, chain: Option<unbrowse_learn::Graph>) {
    let healed = route.socket.clone().filter(|s| serde_json::to_value(s).ok() != socket_before);
    let graph_before = serde_json::to_value(&route.graph).ok();
    let kept = store::update_route(&route.id, |now| {
        if let Some(g) = chain.filter(|_| serde_json::to_value(&now.graph).ok() == graph_before) {
            now.graph = g;
        }
        if let Some(f) = fields.filter(|_| !now.judged.fields && (now.fields.is_empty() || now.fields == route.fields)) {
            now.fields = f;
            now.stats.fields_rule = unbrowse_learn::fields::DEFAULTS_RULE;
        }
        now.stats.calls += 1;
        if ok {
            now.stats.passed_at(store::now());
            now.provisional &= !now.stats.sighted();
        }
        now.stats.last_ms = Some(ms);
        now.stats.last_at = Some(store::now());
        now.stats.last_error = error;
        if let Some(h) = healed {
            if now.socket.as_ref().and_then(|s| serde_json::to_value(s).ok()) == socket_before {
                now.socket = Some(h);
            }
        }
    });
    if let (true, Ok(Some(r))) = (ok, &kept) {
        crate::learn::try_the_page_again(r);
    }
}

/// What a failed call tells its caller: which step failed and how, and of what the site said only the target's own
/// answer (what a call that passed would have handed back), cut short. Never a request as it was sent: its address
/// carries the values the call filled in (session values, earlier answers, the caller's own secrets), and an earlier
/// step's answer is the route's working, not its answer. The whole error stays in the owner's log and the route's
/// stats.
fn told(e: &unbrowse_learn::ReplayError, steps: usize) -> String {
    use unbrowse_learn::ReplayError as E;
    match e {
        // What the site said, read: an error page's title and text ("No results for …"), a JSON error's message, so the
        // agent can tell a search with nothing to show from a broken call.
        E::Failed { step, status, body, .. } if *step == steps => {
            let said = unbrowse_learn::answer::site_said(body);
            if said.is_empty() { format!("the site answered {status}") } else { format!("the site answered {status}: {said}") }
        }
        E::Failed { step, status, url, body } if (200..300).contains(status) && url::Url::parse(url).is_ok_and(|u| unbrowse_learn::page::a_door(*status, body, &u)) => {
            format!("step {step} of {steps} answered {status} with the site's challenge for a person, not its page")
        }
        E::Failed { step, status, .. } => format!("step {step} of {steps} answered {status}"),
        E::NeedsBrowser { step, .. } => format!("step {step} of {steps} needs a browser: the page computes a value it sends"),
        E::MissingInput(name) => format!("no value given for input `{name}`"),
        E::MissingMinted(name) => format!("the node's session holds no `{name}`; the site's page must be walked again"),
        E::SourceMissing { step, .. } => format!("step {step} of {steps} takes a value from an earlier answer, and it wasn't there"),
        E::UnsupportedBody { step, .. } => format!("step {step} of {steps} has a body that can't be replayed yet"),
        E::BreaksBody { step, part, .. } => format!("step {step} of {steps}: the value for `{part}` would break the request's body, so it wasn't sent"),
        E::ShapeMismatch { .. } => "the target answered, but not in the recorded shape".into(),
        // What the site said is the target's own answer, as a passing call's would be: said, cut short.
        E::NotAnAnswer { why, .. } => why.clone(),
        E::Http(_) | E::Transport(_) => "a request did not complete".into(),
        E::BadUrl(_) => "a request of the route couldn't be made".into(),
        // The caller named the file, so where the node looked is theirs to see: never what the file holds.
        E::File { input, reason } => format!("file input `{input}`: {reason}"),
        E::Refused(why) => format!("the call wasn't made: {why}"),
        E::RefusedHop(why) => format!("the site answered, and where it sent the call was refused: {why}"),
    }
}

/// A failed call as a bug report may say it: the error's variant, the step and the status, and nothing the site
/// said or was sent. A body, a reason in the site's words, a URL, an input's or a cookie's name: none of them.
pub fn failure_variant(e: &unbrowse_learn::ReplayError, steps: usize) -> String {
    use unbrowse_learn::ReplayError as E;
    match e {
        E::Failed { step, status, .. } => format!("Failed: step {step} of {steps} answered {status}"),
        E::NotAnAnswer { status, .. } => format!("NotAnAnswer: the target answered {status}, not with an answer"),
        E::NeedsBrowser { step, .. } => format!("NeedsBrowser: step {step} of {steps}"),
        E::SourceMissing { step, .. } => format!("SourceMissing: step {step} of {steps}"),
        E::UnsupportedBody { step, .. } => format!("UnsupportedBody: step {step} of {steps}"),
        E::BreaksBody { step, .. } => format!("BreaksBody: step {step} of {steps}"),
        E::MissingInput(_) => "MissingInput".into(),
        E::MissingMinted(_) => "MissingMinted".into(),
        E::ShapeMismatch { .. } => "ShapeMismatch".into(),
        E::Http(_) => "Http".into(),
        E::Transport(_) => "Transport".into(),
        E::BadUrl(_) => "BadUrl".into(),
        E::Refused(_) => "Refused".into(),
        E::RefusedHop(_) => "RefusedHop".into(),
        E::File { .. } => "File".into(),
    }
}

/// Puts the reference back wherever a call's answer or error says a secret the vault filled in: as it was sent, or
/// as an address, a form or a JSON string carries it.
struct Scrub<'a>(&'a [(String, String)]);

impl Scrub<'_> {
    fn forms(secret: &str) -> Vec<String> {
        // Every way a browse reply hides it (markup, base64 and the rest), and the ways an address and a form carry it.
        let mut forms = crate::browse::said_forms(secret);
        forms.extend([
            secret.to_string(),
            percent_encoding::utf8_percent_encode(secret, percent_encoding::NON_ALPHANUMERIC).to_string(),
            url::form_urlencoded::byte_serialize(secret.as_bytes()).collect(),
            serde_json::to_string(secret).unwrap_or_default().trim_matches('"').to_string(),
        ]);
        forms.retain(|f| !f.is_empty());
        forms.sort_by_key(|f| std::cmp::Reverse(f.len()));
        forms.dedup();
        forms
    }

    fn text(&self, s: &str) -> String {
        let mut out = s.to_string();
        for (secret, name) in self.0 {
            for form in Self::forms(secret) {
                out = out.replace(&form, name);
            }
        }
        out
    }

    fn json(&self, v: serde_json::Value) -> serde_json::Value {
        use serde_json::Value;
        if self.0.is_empty() {
            return v;
        }
        match v {
            Value::String(s) => Value::String(self.text(&s)),
            Value::Number(n) if self.text(&n.to_string()) != n.to_string() => Value::String(self.text(&n.to_string())),
            Value::Array(a) => Value::Array(a.into_iter().map(|v| self.json(v)).collect()),
            Value::Object(m) => Value::Object(m.into_iter().map(|(k, v)| (self.text(&k), self.json(v))).collect()),
            other => other,
        }
    }
}

/// A path fragment distinctive enough to find the target again in a fresh walk: the longest constant segment.
fn fragment(url: &str) -> String {
    url.splitn(4, '/')
        .nth(3)
        .unwrap_or_default()
        .split(['/', '?'])
        .filter(|s| !s.contains('{') && !s.is_empty())
        .max_by_key(|s| s.len())
        .unwrap_or_default()
        .to_string()
}

/// An answer as a reply carries it: whole when it fits `budget`, else cut down to about it, with what was cut. The
/// cut answer, its size, the whole answer's size, the cuts, and the whole answer, when it was cut.
#[allow(clippy::type_complexity)]
fn fit_reply(v: serde_json::Value, budget: usize) -> (serde_json::Value, Option<(usize, usize, Vec<Cut>, serde_json::Value)>) {
    let total = size(&v);
    if total <= budget {
        return (v, None);
    }
    let mut cuts = Vec::new();
    let kept = fit(v.clone(), budget, "", &mut cuts);
    cuts.truncate(20);
    (kept.clone(), Some((size(&kept), total, cuts, v)))
}

fn size(v: &serde_json::Value) -> usize {
    serde_json::to_vec(v).map(|b| b.len()).unwrap_or(0)
}

/// A text shorter than this is never cut: it is a value, not a body.
const SHORT_TEXT: usize = 1000;

/// `v` cut to about `budget` bytes: a list keeps its first items that fit, an object gives each member a fair share
/// (members smaller than their share stay whole, and the rest split what is left), and a long text keeps its start.
/// Each list or text cut is noted in `cuts` at its JSON pointer.
fn fit(v: serde_json::Value, budget: usize, at: &str, cuts: &mut Vec<Cut>) -> serde_json::Value {
    use serde_json::Value;
    let whole = size(&v);
    if whole <= budget {
        return v;
    }
    match v {
        Value::Array(a) => {
            let total = a.len();
            let mut out = Vec::new();
            let mut used = 2;
            for (i, item) in a.into_iter().enumerate() {
                let s = size(&item) + 1;
                if used + s <= budget {
                    used += s;
                    out.push(item);
                    continue;
                }
                // The first item alone is over: it is cut down to fit, so the list still shows one.
                if out.is_empty() {
                    out.push(fit(item, budget.saturating_sub(used), &format!("{at}/{i}"), cuts));
                }
                break;
            }
            cuts.insert(cuts.iter().position(|c| c.at.starts_with(&format!("{at}/"))).unwrap_or(cuts.len()), Cut { at: at.to_string(), kept: out.len(), total, unit: "items" });
            Value::Array(out)
        }
        Value::Object(m) => {
            let members: Vec<(String, Value, usize)> = m.into_iter().map(|(k, v)| { let s = size(&v); (k, v, s) }).collect();
            let overhead = whole.saturating_sub(members.iter().map(|(_, _, s)| s).sum::<usize>());
            let mut room = budget.saturating_sub(overhead);
            // Max-min fair shares: the smallest members first, each kept whole while it fits its share.
            let mut order: Vec<usize> = (0..members.len()).collect();
            order.sort_by_key(|&i| members[i].2);
            let mut share = vec![0usize; members.len()];
            for (n, &i) in order.iter().enumerate() {
                let fair = room / (members.len() - n);
                share[i] = members[i].2.min(fair);
                room = room.saturating_sub(share[i]);
            }
            let mut out = serde_json::Map::new();
            for (i, (k, v, _)) in members.into_iter().enumerate() {
                let path = format!("{at}/{}", k.replace('~', "~0").replace('/', "~1"));
                out.insert(k, fit(v, share[i], &path, cuts));
            }
            Value::Object(out)
        }
        Value::String(s) if s.chars().count() > SHORT_TEXT => {
            let total = s.chars().count();
            let kept = budget.saturating_sub(2).max(SHORT_TEXT / 5).min(total);
            cuts.push(Cut { at: at.to_string(), kept, total, unit: "chars" });
            Value::String(s.chars().take(kept).collect())
        }
        other => other,
    }
}

/// Keeps a whole answer a reply was cut from, for its caller to read on the node's machine: the newest few only.
fn keep_whole(route: &str, v: &serde_json::Value) -> Option<String> {
    const KEPT: usize = 20;
    let dir = store::home().join("answers");
    unbrowse_files::private::dir_at(&dir).ok()?;
    let name: String = route.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(40).collect();
    let path = dir.join(format!("{}-{name}.json", now_ms()));
    unbrowse_files::private::write(&path, &serde_json::to_vec(v).ok()?).ok()?;
    let mut old: Vec<std::path::PathBuf> = std::fs::read_dir(&dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    old.sort();
    for p in old.iter().take(old.len().saturating_sub(KEPT)) {
        let _ = std::fs::remove_file(p);
    }
    Some(path.to_string_lossy().into_owned())
}

/// A site for tests: answers each path it knows with its status, type and body, on 127.0.0.1. Its port.
#[cfg(test)]
pub(crate) fn test_site(pages: Vec<(&'static str, u16, &'static str, String)>) -> u16 {
    use std::io::{BufRead, Write};
    let site = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = site.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in site.incoming().flatten() {
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut first = String::new();
            let _ = reader.read_line(&mut first);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
            }
            let path = first.split_whitespace().nth(1).unwrap_or("/").split('?').next().unwrap_or("/").to_string();
            let (status, kind, body) = pages.iter().find(|(p, ..)| *p == path).map(|(_, s, k, b)| (*s, *k, b.clone())).unwrap_or((404, "text/plain", "no such page".into()));
            let mut out = stream;
            let _ = write!(out, "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
        }
    });
    port
}

#[cfg(test)]
mod tests;
