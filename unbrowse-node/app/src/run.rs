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
            paid_unb: None,
            at: store::now(),
            at_ms: now_ms(),
        }
    }

    /// The same call answered.
    pub fn end(&self, res: &CallResult, paid_unb: Option<f64>) -> Self {
        CallEvent { phase: "end", ok: Some(res.ok), ms: Some(res.ms), paid_unb, at: store::now(), at_ms: now_ms(), ..self.clone() }
    }

    /// The same call, failed before the site answered (no such route, a missing input, the node's own error).
    pub fn failed(&self) -> Self {
        let ms = now_ms().saturating_sub(self.at_ms);
        CallEvent { phase: "end", ok: Some(false), ms: Some(ms), paid_unb: None, at: store::now(), at_ms: now_ms(), ..self.clone() }
    }
}

/// `route` called with `inputs`, with a heal's re-walk (if the site has drifted) showing its pictures to `frames`.
/// The route runs as the caller was shown it and the vault was checked against: this record, not whatever is on
/// disk by the time it runs.
pub fn call_watched(route: store::Route, inputs: &crate::vault::Filled, who: &str, frames: Option<FrameSink>) -> Result<CallResult, String> {
    call_with(route, inputs, who, frames)
}

/// Calls route `id` with `inputs` for `who`. Blocking.
#[cfg(test)]
pub fn call(id: &str, inputs: &HashMap<String, String>, who: &str) -> Result<CallResult, String> {
    let route = store::load_route(id).ok_or_else(|| format!("no route {id}"))?;
    call_with(route, &crate::vault::Filled::plain(inputs.clone()), who, None)
}

/// A listed route, called for another node's agent (`who`). It runs in a session of its own (`served_session`), never
/// the owner's: not their jar for the site, the profile they browse it in or their open browser.
pub fn call_served(route: store::Route, filled: &crate::vault::Filled, who: &str) -> Result<CallResult, String> {
    run(route, filled, who, None, Some(served_session()))
}

/// Where calls served to other nodes keep their session: jars and browser profiles apart from the owner's, so what
/// the owner signed into, browsed or imported never goes with a call someone else pays for.
pub fn served_session() -> std::path::PathBuf {
    store::home().join("served")
}

fn call_with(route: store::Route, filled: &crate::vault::Filled, who: &str, frames: Option<FrameSink>) -> Result<CallResult, String> {
    run(route, filled, who, frames, None)
}

/// Calls the route; `served` names the session of a call served to another node, `None` the owner's own.
fn run(mut route: store::Route, filled: &crate::vault::Filled, who: &str, frames: Option<FrameSink>, served: Option<std::path::PathBuf>) -> Result<CallResult, String> {
    let socket_before = route.socket.as_ref().and_then(|s| serde_json::to_value(s).ok());
    // A host the owner excluded is one the node never learns from: no call goes there with its session, and no heal
    // walks it again, whoever calls and whenever the route was learned.
    if let Some(host) = store::excluded_host(&route, &store::load_settings().excluded) {
        return Err(format!("{host} is excluded in Settings: the node doesn't call it or walk it"));
    }
    let mut values: HashMap<String, String> = route.inputs.iter().filter_map(|i| Some((i.name.clone(), i.default.clone()?))).collect();
    values.extend(filled.values.iter().map(|(k, v)| (k.clone(), v.clone())));
    if let Some(missing) = route.inputs.iter().find(|i| !values.contains_key(&i.name)) {
        return Err(format!("the route needs a value for {}", missing.name));
    }
    // A login still named, not filled in, is a call nobody with the vault made (a remote caller): the reference
    // never goes to the site.
    if let Some(i) = route.inputs.iter().find(|i| values.get(&i.name).is_some_and(|v| crate::vault::Ref::parse(v).is_some())) {
        return Err(format!("{} is a login from this node's vault: only its owner or an agent of theirs can call with it", i.name));
    }
    let t0 = Instant::now();
    // A failure comes back twice: as the caller is told it, and whole, for the owner's log.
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
                (Err((e.clone(), e)), ledger)
            }
        }
    } else {
        let target = route.graph.steps.last().map(|s| (s.method.clone(), fragment(&s.url))).unwrap_or_default();
        let client = RouteClient::new(route.graph.clone()).with_chrome_transport();
        // A heal walks the route's root, in the root's own browser.
        let root_host = url::Url::parse(&route.root).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_else(|| route.site.clone());
        let mut client = match &served {
            None => client.with_session_store(store::home().join("jars")).with_browser("in-process").with_cdp(crate::browse::cdp_of(&root_host)),
            Some(dir) => client.with_session_store(dir.join("jars")).with_browser("in-process").with_profiles(dir.join("profiles")),
        }
        .with_root(&route.root, &target.0, &target.1);
        if let Some(sink) = frames {
            client = client.with_frames(sink);
        }
        let (answer, ledger) = client.call_with_ledger(&values);
        let steps = route.graph.steps.len();
        (answer.map_err(|e| (told(&e, steps), e.to_string())), ledger)
    };
    let ms = t0.elapsed().as_millis() as u64;

    let writes = writes(&route);
    let possible_commit = ledger.possible_commit();
    let retry = Some(ledger.retry(writes));
    // Nothing the call hands back, or keeps, says a secret the vault filled in: it says the reference.
    let scrub = Scrub(&filled.secrets);
    let (ok, data, error, whole) = match answer {
        Ok(v) => (true, Some(scrub.json(trim(v))), None, None),
        Err((told, whole)) => (false, None, Some(scrub.text(&told)), Some(scrub.text(&whole))),
    };
    record(&route, socket_before, ok, ms, whole.clone());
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
    Ok(CallResult { ok, ms, data, error, possible_commit, retry })
}

/// Whether a call of `route` may change the site: any step that writes makes it a write, as the client that runs it
/// counts it (`route.write` is the target's label alone). The retry advice is read from the ledger with this label,
/// so an earlier write that may have landed is never answered "run it again as it was".
fn writes(route: &store::Route) -> bool {
    route.write || unbrowse_learn::ledger::route_writes(&route.graph)
}

/// The call's mark on the route as it is on disk now, not as it was when the call began: its stats, and the socket
/// a heal found unless the record's socket changed meanwhile. A route deleted while the call ran stays deleted, and
/// a listing set or ended meanwhile stays as it was set.
fn record(route: &store::Route, socket_before: Option<serde_json::Value>, ok: bool, ms: u64, error: Option<String>) {
    let healed = route.socket.clone().filter(|s| serde_json::to_value(s).ok() != socket_before);
    let _ = store::update_route(&route.id, |now| {
        now.stats.calls += 1;
        if ok {
            now.stats.passed += 1;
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
}

/// What a failed call tells its caller: which step failed and how, and of what the site said only the target's own
/// answer (what a call that passed would have handed back), cut short. Never a request as it was sent: its address
/// carries the values the call filled in (session values, earlier answers, the caller's own secrets), and an earlier
/// step's answer is the route's working, not its answer. The whole error stays in the owner's log and the route's
/// stats.
fn told(e: &unbrowse_learn::ReplayError, steps: usize) -> String {
    use unbrowse_learn::ReplayError as E;
    match e {
        E::Failed { step, status, body, .. } if *step == steps => {
            let body: String = body.chars().filter(|c| !c.is_control() || *c == '\n').take(500).collect();
            format!("the site answered {status}: {body}")
        }
        E::Failed { step, status, .. } => format!("step {step} of {steps} answered {status}"),
        E::NeedsBrowser { step, .. } => format!("step {step} of {steps} needs a browser: the page computes a value it sends"),
        E::Unconfirmed { step, .. } => format!("step {step} of {steps} has a value seen only once; it needs a second sighting first"),
        E::MissingInput(name) => format!("no value given for input `{name}`"),
        E::MissingMinted(name) => format!("the node's session holds no `{name}`; the site's page must be walked again"),
        E::SourceMissing { step, .. } => format!("step {step} of {steps} takes a value from an earlier answer, and it wasn't there"),
        E::UnsupportedBody { step, .. } => format!("step {step} of {steps} has a body that can't be replayed yet"),
        E::BreaksBody { step, part, .. } => format!("step {step} of {steps}: the value for `{part}` would break the request's body, so it wasn't sent"),
        E::ShapeMismatch { .. } => "the target answered, but not in the recorded shape".into(),
        E::Http(_) | E::Transport(_) => "a request did not complete".into(),
        E::BadUrl(_) => "a request of the route couldn't be made".into(),
    }
}

/// Puts the reference back wherever a call's answer or error says a secret the vault filled in: as it was sent, or
/// as an address, a form or a JSON string carries it.
struct Scrub<'a>(&'a [(String, String)]);

impl Scrub<'_> {
    fn forms(secret: &str) -> Vec<String> {
        let mut forms = vec![
            secret.to_string(),
            percent_encoding::utf8_percent_encode(secret, percent_encoding::NON_ALPHANUMERIC).to_string(),
            url::form_urlencoded::byte_serialize(secret.as_bytes()).collect(),
            serde_json::to_string(secret).unwrap_or_default().trim_matches('"').to_string(),
        ];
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

/// Keeps an answer small enough to show and to hand to an agent: long arrays keep their first 25 items.
fn trim(v: serde_json::Value) -> serde_json::Value {
    match v {
        serde_json::Value::Array(a) if a.len() > 25 => serde_json::Value::Array(a.into_iter().take(25).map(trim).collect()),
        serde_json::Value::Array(a) => serde_json::Value::Array(a.into_iter().map(trim).collect()),
        serde_json::Value::Object(m) => serde_json::Value::Object(m.into_iter().map(|(k, v)| (k, trim(v))).collect()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route() -> store::Route {
        serde_json::from_value(serde_json::json!({
            "id": "r1", "site": "crates.io", "what": "search crates", "method": "GET", "path": "/api/v1/crates?q={q}",
            "root": "https://crates.io/", "inputs": [], "steps": 1, "browser_assisted": false, "write": false,
            "provisional": false, "learned_at": 1, "graph": { "steps": [], "provisional": false }
        }))
        .expect("a route")
    }

    /// Calls running at once each carry their own id, the same on `start` and `end`: a window pairs them by it.
    #[test]
    fn a_call_served_to_another_node_never_runs_in_the_owners_session() {
        let (served, home) = (served_session(), store::home());
        assert!(served.starts_with(&home));
        for owners in ["jars", "profiles"] {
            assert!(!served.join(owners).starts_with(home.join(owners)), "{owners}");
        }
    }

    #[test]
    fn a_call_ends_under_the_id_it_started_with() {
        let r = route();
        let a = CallEvent::start(&r, "Claude", Some(0));
        let b = CallEvent::start(&r, "Claude", Some(0));
        assert_ne!(a.id, b.id);
        let res = CallResult { ok: true, ms: 412, data: None, error: None, possible_commit: false, retry: Some(unbrowse_learn::Retry::AsIs) };
        let end = b.end(&res, None);
        assert_eq!((end.id, end.phase, end.ok, end.ms), (b.id, "end", Some(true), Some(412)));
        assert!(end.at_ms >= b.at_ms);
        let failed = a.failed();
        assert_eq!((failed.id, failed.ok), (a.id, Some(false)));
        let text = serde_json::to_string(&end).unwrap();
        assert!(text.contains(r#""id":"#) && text.contains(r#""at_ms":"#));
    }

    #[test]
    fn a_vault_secret_is_never_returned_in_a_call_reply() {
        let secrets = [("dummy pw&123".to_string(), "vault:example.com:me".to_string()), ("482913".to_string(), "vault:code:example.com:me".to_string())];
        let scrub = Scrub(&secrets);
        let data = serde_json::json!({ "echo": "you sent dummy pw&123", "code": 482913, "list": [{ "dummy pw&123": "k" }] });
        let out = scrub.json(data).to_string();
        assert!(!out.contains("dummy pw&123") && !out.contains("482913"), "{out}");
        assert!(out.contains("vault:example.com:me") && out.contains("vault:code:example.com:me"));
        // As an address or a form carries it, too.
        let error = "step 2 (https://example.com/login?pw=dummy%20pw%26123) answered 400: {\"pw\":\"dummy+pw%26123\"}";
        let told = scrub.text(error);
        assert!(!told.contains("dummy") && told.matches("vault:example.com:me").count() == 2, "{told}");
    }

    /// The caller is told which step failed and how; never the request as it was sent, nor an earlier step's answer.
    #[test]
    fn a_failed_call_never_tells_its_caller_the_request_it_sent() {
        use unbrowse_learn::ReplayError;
        let failed = |step| ReplayError::Failed { step, url: "https://example.com/api?session=DUMMY-TOKEN-1".into(), status: 400, body: "DUMMY-BODY-2".into() };
        let earlier = told(&failed(1), 2);
        assert!(!earlier.contains("DUMMY-TOKEN-1") && !earlier.contains("DUMMY-BODY-2"), "{earlier}");
        assert!(earlier.contains("step 1 of 2") && earlier.contains("400"));
        // The target's own answer is what a passing call hands back: it is said, cut short, without the address.
        let target = told(&failed(2), 2);
        assert!(target.contains("DUMMY-BODY-2") && !target.contains("DUMMY-TOKEN-1"), "{target}");
        let transport = told(&ReplayError::Transport("error sending request for url (https://example.com/?session=DUMMY-TOKEN-1)".into()), 2);
        assert!(!transport.contains("DUMMY-TOKEN-1"));
    }

    /// An earlier step that writes makes the call a write: the retry advice never says "as it was" once it may have
    /// landed, though the target only reads.
    #[test]
    fn a_route_whose_earlier_step_writes_is_retried_as_a_write() {
        let mut r = route();
        r.graph = serde_json::from_value(serde_json::json!({ "provisional": false, "steps": [
            { "exchange": 0, "method": "POST", "status": 201, "url": "https://example.com/api/items", "fields": [], "needs_browser": false, "sets_cookie": false },
            { "exchange": 1, "method": "GET", "status": 200, "url": "https://example.com/api/items/1", "fields": [], "needs_browser": false, "sets_cookie": false }
        ]}))
        .unwrap();
        r.write = false;
        let mut ledger = unbrowse_learn::Ledger::of(&r.graph);
        ledger.sending(1);
        assert!(ledger.possible_commit());
        assert_eq!(ledger.retry(writes(&r)), unbrowse_learn::Retry::CheckFirst);
        ledger.answered(1, 201);
        assert_eq!(ledger.retry(writes(&r)), unbrowse_learn::Retry::Never);
    }

    #[test]
    fn a_calls_stats_never_bring_back_a_route_deleted_or_delisted_meanwhile() {
        store::scratch_home("run-record");
        let mut r = route();
        r.listing = Some(store::Listing { entry_id: "0x1".into(), tx: "0x2".into(), listed_at: 1, live: true });
        store::save_route(&r).unwrap();
        // The call began with `r`; meanwhile the owner delisted it.
        store::update_route("r1", |now| now.listing.as_mut().unwrap().live = false).unwrap();
        record(&r, None, true, 10, None);
        let now = store::load_route("r1").unwrap();
        assert!(!now.listing.unwrap().live);
        assert_eq!(now.stats.calls, 1);
        store::delete_route("r1").unwrap();
        record(&r, None, true, 10, None);
        assert!(store::load_route("r1").is_none());
    }
}
