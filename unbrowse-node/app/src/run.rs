//! Running a route (PRD US-017, FR-8, FR-31): the graph replays over a Chrome-shaped transport with the node's
//! jar, the site's own page is walked again if the site has drifted, and every call is logged with its result.

use std::collections::HashMap;
use std::time::Instant;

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
}

/// A call as the window sees it: the light leaves the agent on `start` and the door answers on `end`.
#[derive(Clone, Serialize)]
pub struct CallEvent {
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
}

impl CallEvent {
    pub fn start(r: &store::Route, agent: &str, agent_index: Option<u32>) -> Self {
        CallEvent { phase: "start", route: r.id.clone(), site: r.site.clone(), what: r.what.clone(), agent: agent.to_string(), agent_index, ok: None, ms: None, paid_unb: None, at: store::now() }
    }
    pub fn end(r: &store::Route, agent: &str, agent_index: Option<u32>, res: &CallResult, paid_unb: Option<f64>) -> Self {
        CallEvent { phase: "end", ok: Some(res.ok), ms: Some(res.ms), paid_unb, ..Self::start(r, agent, agent_index) }
    }
}

/// Calls route `id` with `inputs` for `who`. Blocking.
pub fn call(id: &str, inputs: &HashMap<String, String>, who: &str) -> Result<CallResult, String> {
    let mut route = store::load_route(id).ok_or_else(|| format!("no route {id}"))?;
    let mut values: HashMap<String, String> = route.inputs.iter().filter_map(|i| Some((i.name.clone(), i.default.clone()?))).collect();
    values.extend(inputs.iter().map(|(k, v)| (k.clone(), v.clone())));
    if let Some(missing) = route.inputs.iter().find(|i| !values.contains_key(&i.name)) {
        return Err(format!("the route needs a value for {}", missing.name));
    }
    let target = route.graph.steps.last().map(|s| (s.method.clone(), fragment(&s.url))).unwrap_or_default();
    let mut client = RouteClient::new(route.graph.clone())
        .with_chrome_transport()
        .with_session_store(store::home().join("jars"))
        .with_browser("in-process")
        .with_root(&route.root, &target.0, &target.1);
    let t0 = Instant::now();
    let answer = client.call(&values);
    let ms = t0.elapsed().as_millis() as u64;

    let (ok, data, error) = match answer {
        Ok(v) => (true, Some(trim(v)), None),
        Err(e) => (false, None, Some(e.to_string())),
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
    Ok(CallResult { ok, ms, data, error })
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
