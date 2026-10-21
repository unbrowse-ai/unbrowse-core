//! Learning a route (PRD US-005): the node's browser walks a page once with capture on, the walk's own API calls
//! are listed for the owner, and the one they keep becomes a route: the dependency graph from the page to that
//! call, with every value traced to its source and the caller's values as inputs.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::Serialize;
use sha3::{Digest, Keccak256};
use unbrowse_learn::mint::{BrowserMint, Mint};
use unbrowse_learn::trace::{Exchange, Input, Trace};
use unbrowse_learn::walk::{is_gatekeeper, site_suffix, trace_from_walk};

use crate::store::{self, Activity, Route};

/// A walk the owner is choosing from.
pub struct Walk {
    pub url: String,
    pub trace: Trace,
}

#[derive(Default)]
pub struct Walks(pub Mutex<HashMap<String, Walk>>);

/// One of the site's own calls the walk saw: a candidate route.
#[derive(Clone, Serialize)]
pub struct Candidate {
    pub index: usize,
    pub method: String,
    pub host: String,
    pub path: String,
    pub status: u16,
    pub bytes: usize,
    /// The top-level keys of the JSON answer, so the owner can tell calls apart.
    pub keys: Vec<String>,
    /// The walk's page itself, rather than a call the page made.
    pub page: bool,
}

#[derive(Clone, Serialize)]
pub struct WalkView {
    pub walk: String,
    pub url: String,
    pub site: String,
    pub exchanges: usize,
    pub cookies: usize,
    pub gates: Vec<String>,
    pub candidates: Vec<Candidate>,
}

fn walk_id(url: &str) -> String {
    let h = Keccak256::digest(format!("{url}{}", store::now()).as_bytes());
    hex::encode(&h[..6])
}

/// Walks `url` in the node's own browser (a persistent profile per site, so a check passed once stays passed)
/// and returns the site's calls it saw. Blocking: run it off the UI thread.
pub fn walk(walks: &Walks, url: &str) -> Result<WalkView, String> {
    let parsed: url::Url = url.trim().parse().map_err(|e| format!("not a URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("only http and https pages can be walked".into());
    }
    let host = parsed.host_str().ok_or("the URL has no host")?.to_string();
    let excluded = store::load_settings().excluded;
    if excluded.iter().any(|e| host == *e || host.ends_with(&format!(".{e}"))) {
        return Err(format!("{host} is excluded from mapping in Settings"));
    }
    let id = walk_id(url);
    let capture_dir = std::env::temp_dir().join("unbrowse-node-walks");
    let _ = std::fs::create_dir_all(&capture_dir);
    let session = format!("learn_{id}");
    let mut mint = BrowserMint {
        browser: "in-process".into(),
        session: session.clone(),
        capture_dir: capture_dir.clone(),
        profile: Some(store::home().join("profiles").join(&host).to_string_lossy().into_owned()),
        _host: host.clone(),
        user_agent: None,
        cdp_endpoint: std::env::var("UNBROWSE_CDP").ok(),
    };
    let jar = mint.mint(&parsed).map_err(|e| format!("the walk failed: {e:?}"))?;
    if !jar.cookies.is_empty() {
        let _ = store::write_json(&store::home().join("jars").join(format!("{host}.json")), &jar.cookies);
    }
    let trace = trace_from_walk(&capture_dir, &session).ok_or("the walk recorded nothing")?;
    let site = site_suffix(&host);
    let view = view_of(&id, url, &site, &trace, jar.cookies.len());
    store::log_activity(&Activity {
        at: store::now(),
        who: "You".into(),
        site: host,
        what: format!("Walked {url}"),
        kind: "learn".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note: Some(format!("{} of the site's calls seen", view.candidates.len())),
    });
    walks.0.lock().unwrap().insert(id, Walk { url: url.to_string(), trace });
    Ok(view)
}

fn view_of(id: &str, url: &str, site: &str, trace: &Trace, cookies: usize) -> WalkView {
    let gates: Vec<String> = {
        let mut g: Vec<String> = trace.exchanges.iter().filter_map(|e| e.url.host_str()).filter(|h| is_gatekeeper(h)).map(String::from).collect();
        g.sort();
        g.dedup();
        g
    };
    let candidates = trace
        .exchanges
        .iter()
        .enumerate()
        .filter(|(_, e)| is_candidate(e, site))
        .map(|(index, e)| {
            let keys = e
                .json_body()
                .map(|v| match v {
                    serde_json::Value::Object(m) => m.keys().take(8).cloned().collect(),
                    serde_json::Value::Array(a) => vec![format!("{} items", a.len())],
                    _ => Vec::new(),
                })
                .unwrap_or_default();
            Candidate {
                index,
                method: e.method.clone(),
                host: e.url.host_str().unwrap_or_default().to_string(),
                path: match e.url.query() {
                    Some(q) => format!("{}?{q}", e.url.path()),
                    None => e.url.path().to_string(),
                },
                status: e.status,
                bytes: e.response_body.as_ref().map(|b| b.len()).unwrap_or(0),
                keys,
                page: e.resource_type.as_deref() == Some("Document"),
            }
        })
        .collect::<Vec<Candidate>>();
    let mut candidates = candidates;
    candidates.sort_by_key(|c| (!c.host.ends_with(site), std::cmp::Reverse(c.bytes)));
    WalkView { walk: id.to_string(), url: url.to_string(), site: site.to_string(), exchanges: trace.exchanges.len(), cookies, gates, candidates }
}

/// The page's own data: the site's page itself, and every call that answered with data, wherever its backend lives
/// (many sites keep their API on another domain: hn.algolia.com searches through algolia.net). Never an asset, a
/// challenge vendor or a beacon.
fn is_candidate(e: &Exchange, site: &str) -> bool {
    let host = e.url.host_str().unwrap_or_default();
    if is_gatekeeper(host) || e.is_asset() || e.status >= 500 || e.status == 204 {
        return false;
    }
    let document = e.resource_type.as_deref() == Some("Document") && host.ends_with(site);
    let json = e.response_mime.contains("json") || e.response_body.as_deref().is_some_and(|b| b.trim_start().starts_with(['{', '[']));
    document || (json && e.response_body.as_ref().is_some_and(|b| b.len() > 64))
}

/// The values the owner asked the page for: the walked URL's query (`?q=rust` makes `q` an input), plus any the
/// owner names. Everything else the call sends is traced to its source, or kept as a constant.
pub fn walk_inputs(url: &str, extra: &[(String, String)]) -> Vec<Input> {
    let mut out: Vec<Input> = url::Url::parse(url)
        .map(|u| u.query_pairs().filter(|(k, v)| !k.is_empty() && v.len() >= 2).map(|(k, v)| Input::new(&k, &v)).collect())
        .unwrap_or_default();
    for (k, v) in extra {
        if !k.trim().is_empty() && !v.is_empty() && !out.iter().any(|i| i.name == *k) {
            out.push(Input::new(k.trim(), v));
        }
    }
    out
}

/// Keeps candidate `index` of a walk as a route named `what`.
pub fn keep(walks: &Walks, walk: &str, index: usize, what: &str, extra: &[(String, String)]) -> Result<Route, String> {
    let guard = walks.0.lock().unwrap();
    let w = guard.get(walk).ok_or("that walk has expired; walk the page again")?;
    let target = w.trace.exchanges.get(index).ok_or("no such call in the walk")?.clone();
    let mut trace = w.trace.clone();
    trace.inputs = walk_inputs(&w.url, extra);
    let graph = unbrowse_learn::build(std::slice::from_ref(&trace), |e| e.method == target.method && e.url == target.url)
        .map_err(|e| format!("couldn't build the route: {e}"))?;
    let id = {
        let h = Keccak256::digest(format!("{} {}", target.method, target.url).as_bytes());
        hex::encode(&h[..8])
    };
    let what = if what.trim().is_empty() { format!("{} {}", target.method, target.url.path()) } else { what.trim().to_string() };
    let route = Route::from_graph(id, what, w.url.clone(), graph).ok_or("the route has no target step")?;
    store::save_route(&route)?;
    store::log_activity(&Activity {
        at: store::now(),
        who: "You".into(),
        site: route.site.clone(),
        what: format!("Learned {}", route.what),
        kind: "learn".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note: Some(format!("{} steps, {} inputs{}", route.steps, route.inputs.len(), if route.provisional { ", one sighting so far" } else { "" })),
    });
    Ok(route)
}

/// Calls that are never the data a goal asks for: analytics, telemetry, session pings, manifests, health checks.
const NOISE: &[&str] = &[
    "collect", "/send", "/r/i", "telemetry", "analytics", "beacon", "track", "metrics", "/log", "pixel", "manifest",
    "isalive", "get-session", "/session", "heartbeat", "/ping", "consent", "/event", "sentry", "/rum",
];

fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3)
        .map(String::from)
        .collect()
}

/// The rule (FR-27b: answer by rule first where a rule is exact, a model otherwise): score each candidate by how
/// much of the goal it carries, in its path, its answer's keys and its answer's text, how much data it answers
/// with, and whether it is the site's own call; noise never wins.
fn rule_pick(trace: &Trace, view: &WalkView, goal: &str, query_values: &[String]) -> Option<usize> {
    let goal_words = words(goal);
    let mut best: Option<(f64, usize)> = None;
    for c in &view.candidates {
        let e = &trace.exchanges[c.index];
        let path = c.path.to_lowercase();
        if NOISE.iter().any(|n| path.contains(n) || c.host.contains(n)) {
            continue;
        }
        let body = e.response_body.as_deref().unwrap_or_default().to_lowercase();
        let keys = c.keys.join(" ").to_lowercase();
        let mut score = 0.0;
        for w in &goal_words {
            if path.contains(w.as_str()) {
                score += 3.0;
            }
            if keys.contains(w.as_str()) {
                score += 2.0;
            }
            if body.contains(w.as_str()) {
                score += 1.0;
            }
        }
        // The value the owner asked the page for shows up in the call that answers it.
        for v in query_values {
            let v = v.to_lowercase();
            if e.url.as_str().to_lowercase().contains(&v) || e.request_body.as_deref().unwrap_or_default().to_lowercase().contains(&v) {
                score += 6.0;
            }
        }
        if !c.page {
            score += 2.0; // a data call over the page's HTML
        }
        if c.host.ends_with(&view.site) {
            score += 1.0;
        }
        score += (c.bytes as f64 / 1024.0).ln_1p();
        if best.is_none_or(|(b, _)| score > b) {
            best = Some((score, c.index));
        }
    }
    best.map(|(_, i)| i)
}

/// The decision model's pick (TypeSafe System One), when a key is configured and it is confident.
fn model_pick(trace: &Trace, view: &WalkView, goal: &str) -> Option<usize> {
    use unbrowse_learn::judge::{ExchangeRow, Judge, Judgment, TypesafeJudge};
    let key = std::env::var("TYPESAFE_API_KEY").ok()?;
    let rows: Vec<ExchangeRow> = view
        .candidates
        .iter()
        .map(|c| {
            let e = &trace.exchanges[c.index];
            ExchangeRow {
                index: c.index,
                method: c.method.clone(),
                host: c.host.clone(),
                path: c.path.clone(),
                mime: e.response_mime.clone(),
                resource_type: e.resource_type.clone().unwrap_or_default(),
                status: c.status,
                carries: e.url.query_pairs().map(|(k, _)| k.to_string()).take(12).collect(),
                answers: c.keys.clone(),
            }
        })
        .collect();
    let judge = TypesafeJudge::new(&key);
    let a = judge.ask(Judgment::GoalRequest { goal, candidates: &rows })?;
    let picked = a.picked?;
    a.trusted(judge.probability_bar, judge.confidence_bar).then_some(picked)
}

/// What an agent asks for: walk `url`, find the call that answers `goal`, keep it as a route. No one picks by hand.
pub fn learn_goal(walks: &Walks, url: &str, goal: &str) -> Result<(Route, &'static str), String> {
    let view = walk(walks, url)?;
    let guard = walks.0.lock().unwrap();
    let trace = &guard.get(&view.walk).ok_or("the walk vanished")?.trace;
    let query_values: Vec<String> = walk_inputs(url, &[]).into_iter().map(|i| i.value).collect();
    let (index, by) = match model_pick(trace, &view, goal) {
        Some(i) => (i, "the decision model"),
        None => (rule_pick(trace, &view, goal, &query_values).ok_or("the page made no call that answers with data")?, "the rule"),
    };
    drop(guard);
    let route = keep(walks, &view.walk, index, goal, &[])?;
    Ok((route, by))
}

/// Routes that match an agent's words: by what they do, their site and their path.
pub fn search(query: &str) -> Vec<Route> {
    let q = words(query);
    let mut scored: Vec<(usize, Route)> = store::load_routes()
        .into_iter()
        .map(|r| {
            let hay = format!("{} {} {}", r.what, r.site, r.path).to_lowercase();
            (q.iter().filter(|w| hay.contains(w.as_str())).count(), r)
        })
        .filter(|(n, _)| q.is_empty() || *n > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    scored.into_iter().map(|(_, r)| r).collect()
}
