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
