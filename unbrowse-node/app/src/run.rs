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

/// `call`, with a heal's re-walk (if the site has drifted) showing its pictures to `frames`.
pub fn call_watched(id: &str, inputs: &HashMap<String, String>, who: &str, frames: Option<FrameSink>) -> Result<CallResult, String> {
    call_with(id, inputs, who, frames)
}

/// Calls route `id` with `inputs` for `who`. Blocking.
#[cfg(test)]
pub fn call(id: &str, inputs: &HashMap<String, String>, who: &str) -> Result<CallResult, String> {
    call_with(id, inputs, who, None)
}

/// A listed route, called for another node's agent (`who`). It runs in a session of its own (`served_session`), never
/// the owner's: not their jar for the site, the profile they browse it in or their open browser.
pub fn call_served(id: &str, inputs: &HashMap<String, String>, who: &str) -> Result<CallResult, String> {
    run(id, inputs, who, None, Some(served_session()))
}

/// Where calls served to other nodes keep their session: jars and browser profiles apart from the owner's, so what
/// the owner signed into, browsed or imported never goes with a call someone else pays for.
pub fn served_session() -> std::path::PathBuf {
    store::home().join("served")
}

fn call_with(id: &str, inputs: &HashMap<String, String>, who: &str, frames: Option<FrameSink>) -> Result<CallResult, String> {
    run(id, inputs, who, frames, None)
}

/// Calls the route; `served` names the session of a call served to another node, `None` the owner's own.
fn run(id: &str, inputs: &HashMap<String, String>, who: &str, frames: Option<FrameSink>, served: Option<std::path::PathBuf>) -> Result<CallResult, String> {
    let mut route = store::load_route(id).ok_or_else(|| format!("no route {id}"))?;
    let mut values: HashMap<String, String> = route.inputs.iter().filter_map(|i| Some((i.name.clone(), i.default.clone()?))).collect();
    values.extend(inputs.iter().map(|(k, v)| (k.clone(), v.clone())));
    if let Some(missing) = route.inputs.iter().find(|i| !values.contains_key(&i.name)) {
        return Err(format!("the route needs a value for {}", missing.name));
    }
    // A login still named, not filled in, is a call nobody with the vault made (a remote caller): the reference
    // never goes to the site.
    if let Some(i) = route.inputs.iter().find(|i| values.get(&i.name).is_some_and(|v| crate::vault::Ref::parse(v).is_some())) {
        return Err(format!("{} is a login from this node's vault: only its owner or an agent of theirs can call with it", i.name));
    }
    let t0 = Instant::now();
    let (answer, ledger): (Result<serde_json::Value, String>, unbrowse_learn::Ledger) = if route.socket.is_some() {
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
                (Err(e), ledger)
            }
        }
    } else {
        let target = route.graph.steps.last().map(|s| (s.method.clone(), fragment(&s.url))).unwrap_or_default();
        let client = RouteClient::new(route.graph.clone()).with_chrome_transport();
        let mut client = match &served {
            None => client.with_session_store(store::home().join("jars")).with_browser("in-process").with_cdp(crate::browse::cdp_of(&route.site)),
            Some(dir) => client.with_session_store(dir.join("jars")).with_browser("in-process").with_profiles(dir.join("profiles")),
        }
        .with_root(&route.root, &target.0, &target.1);
        if let Some(sink) = frames {
            client = client.with_frames(sink);
        }
        let (answer, ledger) = client.call_with_ledger(&values);
        (answer.map_err(|e| e.to_string()), ledger)
    };
    let ms = t0.elapsed().as_millis() as u64;

    let writes = route.write;
    let possible_commit = ledger.possible_commit();
    let retry = Some(ledger.retry(writes));
    let (ok, data, error) = match answer {
        Ok(v) => (true, Some(trim(v)), None),
        Err(e) => (false, None, Some(e)),
    };
    route.stats.calls += 1;
    if ok {
        route.stats.passed += 1;
    }
    route.stats.last_ms = Some(ms);
    route.stats.last_at = Some(store::now());
    route.stats.last_error = error.clone();
    let _ = store::save_route(&route);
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
        note: error.clone(),
    });
    Ok(CallResult { ok, ms, data, error, possible_commit, retry })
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
}
