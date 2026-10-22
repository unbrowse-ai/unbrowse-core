//! Learning a route (PRD US-005): the node's browser walks a page once with capture on, the walk's own API calls
//! are listed for the owner, and the one they keep becomes a route: the dependency graph from the page to that
//! call, with every value traced to its source and the caller's values as inputs.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use sha3::{Digest, Keccak256};
use unbrowse_learn::mint::{BrowserMint, Mint};
use unbrowse_learn::trace::{Exchange, Input, Trace};
use unbrowse_learn::walk::{site_suffix, trace_from_walk};

use crate::store::{self, Activity, Route};

/// A walk the owner is choosing from.
pub struct Walk {
    pub url: String,
    pub trace: Trace,
}

/// The walks the owner is choosing from, and the last pictures of the walks (`frames`).
#[derive(Default)]
pub struct Walks(pub Mutex<HashMap<String, Walk>>, pub crate::frames::Frames);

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

/// What the node's browser sees while an agent's learn runs, as it happens, for the owner's window. Methods, hosts,
/// paths, statuses and sizes only: never a header, a cookie or a body.
#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Eye {
    Started { walk: String, url: String, goal: String, agent: String },
    Seen { walk: String, n: usize, method: String, host: String, path: String, status: u16, bytes: usize, sort: &'static str },
    Scored { walk: String, exchanges: usize, candidates: Vec<Scored> },
    Picked { walk: String, index: usize, method: String, host: String, path: String, by: &'static str, reasons: Vec<String> },
    Saved { walk: String, route: String, what: String, site: String, steps: usize, inputs: Vec<String> },
    Failed { walk: String, error: String },
    /// A new picture of the page is ready (`GET /owner/frame`): pixels only, fetched by the window.
    Frame(crate::frames::FrameNote),
}

#[derive(Clone, Serialize)]
pub struct Scored {
    pub index: usize,
    pub method: String,
    pub host: String,
    pub path: String,
    pub score: f64,
    pub noise: bool,
}

/// Where the eye's events go. The API hands in the window's emitter; tests hand in nothing.
pub type Sink<'a> = &'a (dyn Fn(Eye) + Sync);

#[cfg(test)]
pub fn no_eye(_: Eye) {}

/// A path without its query: the eye shows where a call went, not the values it carried.
fn bare(path: &str) -> String {
    path.split('?').next().unwrap_or_default().to_string()
}

/// What kind of thing a response is, by where it came in the walk, its type and what it did: the window colours the
/// stream with it. A gate is the walk's door; noise reported the page or answered with nothing, the same calls the
/// rule never picks.
fn sort_of(gate: bool, mime: &str, status: u16, reports: bool) -> &'static str {
    if gate {
        "gate"
    } else if reports || status == 204 {
        "noise"
    } else if mime.contains("json") {
        "data"
    } else if mime.contains("html") {
        "page"
    } else {
        "asset"
    }
}

/// Follows the walk's capture log while the browser is still walking, and reports each response as it lands.
/// The log is the engine's own JSON lines; this reads only the fields the window may see.
fn follow(path: &Path, walk: &str, site: &str, page: Option<&str>, done: &AtomicBool, eye: Sink) {
    let mut methods: HashMap<String, String> = HashMap::new();
    let mut reporting: HashSet<String> = HashSet::new();
    // The door as it happens (`Trace::door`): the main frame's pages open and close it.
    let (mut main, mut pages, mut door) = (None::<String>, HashSet::<String>::new(), false);
    let mut pos = 0u64;
    let mut n = 0usize;
    let mut last = false;
    loop {
        if let Ok(mut f) = std::fs::File::open(path) {
            if f.seek(SeekFrom::Start(pos)).is_ok() {
                let mut r = BufReader::new(f);
                let mut line = String::new();
                while r.read_line(&mut line).unwrap_or(0) > 0 {
                    if !line.ends_with('\n') {
                        break; // half-written; read it whole next pass
                    }
                    pos += line.len() as u64;
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) {
                        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or_default().to_string();
                        match v.get("type").and_then(|t| t.as_str()) {
                            Some("request") => {
                                let body = v.get("postData").and_then(|b| b.as_str());
                                if let (Some(p), Ok(u)) = (page, url::Url::parse(&s("url"))) {
                                    if reports_the_page(&u, body, p) {
                                        reporting.insert(s("requestId"));
                                    }
                                }
                                if s("resourceType") == "Document" && !s("frameId").is_empty() {
                                    let frame = main.get_or_insert_with(|| s("frameId"));
                                    if *frame == s("frameId") {
                                        pages.insert(s("requestId"));
                                    }
                                }
                                methods.insert(s("requestId"), s("method"));
                            }
                            Some("response") => {
                                // The browser's own internals (chrome://, data:) are not the site.
                                if let Some(u) = url::Url::parse(&s("url")).ok().filter(|u| matches!(u.scheme(), "http" | "https")) {
                                    n += 1;
                                    let host = u.host_str().unwrap_or_default().to_string();
                                    let mime = s("mimeType");
                                    let status = v.get("status").and_then(|x| x.as_u64()).unwrap_or(0) as u16;
                                    if pages.contains(&s("requestId")) {
                                        door = !host.ends_with(site) || unbrowse_learn::trace::REFUSED.contains(&status);
                                    }
                                    eye(Eye::Seen {
                                        walk: walk.to_string(),
                                        n,
                                        method: methods.get(&s("requestId")).cloned().unwrap_or_else(|| "GET".into()),
                                        sort: sort_of(door, &mime, status, reporting.contains(&s("requestId"))),
                                        host,
                                        path: u.path().to_string(),
                                        status,
                                        bytes: v.get("body").and_then(|b| b.as_str()).map(|b| b.len()).unwrap_or(0),
                                    });
                                }
                            }
                            _ => {}
                        }
                    }
                    line.clear();
                }
            }
        }
        if last {
            return;
        }
        if done.load(Ordering::Relaxed) {
            last = true; // one more pass for what landed as the walk ended
            continue;
        }
        std::thread::sleep(Duration::from_millis(120));
    }
}

fn walk_id(url: &str) -> String {
    let h = Keccak256::digest(format!("{url}{}", store::now()).as_bytes());
    hex::encode(&h[..6])
}

/// Walks `url` in the node's own browser (a persistent profile per site, so a check passed once stays passed)
/// and returns the site's calls it saw. Blocking: run it off the UI thread.
#[cfg(test)]
pub fn walk(walks: &Walks, url: &str) -> Result<WalkView, String> {
    walk_as(walks, url, &walk_id(url), "You", &no_eye)
}

/// The walk, for `who`, reporting what the browser sees to `eye` as it goes.
pub fn walk_as(walks: &Walks, url: &str, id: &str, who: &str, eye: Sink) -> Result<WalkView, String> {
    let parsed: url::Url = url.trim().parse().map_err(|e| format!("not a URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("only http and https pages can be walked".into());
    }
    let host = parsed.host_str().ok_or("the URL has no host")?.to_string();
    let excluded = store::load_settings().excluded;
    if excluded.iter().any(|e| host == *e || host.ends_with(&format!(".{e}"))) {
        return Err(format!("{host} is excluded from mapping in Settings"));
    }
    let id = id.to_string();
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
        frames: None,
    };
    let log = capture_dir.join(format!("{session}.jsonl"));
    let done = AtomicBool::new(false);
    let page = page_address(url);
    // Pictures of the walk: the latest is kept per walk, and the window is told one is ready.
    let (frames, pictures) = std::sync::mpsc::channel();
    mint.frames = Some(frames);
    let jar = std::thread::scope(|scope| {
        scope.spawn(|| follow(&log, &id, &site_suffix(&host), page.as_deref(), &done, eye));
        scope.spawn(|| pictures.into_iter().for_each(|f| eye(Eye::Frame(walks.1.put(&id, f)))));
        let jar = mint.mint(&parsed);
        mint.frames = None; // the pictures end with the walk
        done.store(true, Ordering::Relaxed);
        jar
    })
    .map_err(|e| format!("the walk failed: {e:?}"))?;
    if !jar.cookies.is_empty() {
        // The jar holds the walk's session: its cookies and the tokens its calls carried in headers.
        let held: std::collections::BTreeMap<&String, &String> = jar.cookies.iter().chain(jar.tokens.iter()).collect();
        let _ = store::write_json(&store::home().join("jars").join(format!("{host}.json")), &held);
    }
    let trace = trace_from_walk(&capture_dir, &session).ok_or("the walk recorded nothing")?;
    let site = site_suffix(&host);
    let view = view_of(&id, url, &site, &trace, jar.cookies.len());
    store::log_activity(&Activity {
        at: store::now(),
        who: who.to_string(),
        site: host,
        what: format!("Walked {url}"),
        kind: "learn".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note: Some(format!("{} of the site's calls seen", view.candidates.len())),
    });
    walks.0.lock().unwrap().insert(id.clone(), Walk { url: url.to_string(), trace });
    Ok(view)
}

fn view_of(id: &str, url: &str, site: &str, trace: &Trace, cookies: usize) -> WalkView {
    let gates = trace.gates(site);
    let door = trace.door(site);
    let candidates = trace
        .exchanges
        .iter()
        .enumerate()
        .filter(|(i, e)| !door.contains(i) && is_candidate(e, site))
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
/// (many sites keep their API on another domain: hn.algolia.com searches through algolia.net). Never an asset or an
/// empty answer; the walk's door is left out before this.
fn is_candidate(e: &Exchange, site: &str) -> bool {
    let host = e.url.host_str().unwrap_or_default();
    if e.is_asset() || e.status >= 500 || e.status == 204 {
        return false;
    }
    let html = e.resource_type.as_deref() == Some("Document") || e.response_mime.contains("html");
    let document = html && host.ends_with(site);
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

/// Path words a search lives under: the segment after one of these is what was searched for.
const SEARCH_WORDS: &[&str] = &["search", "s", "q", "query", "find", "results", "tag", "tags", "keyword", "keywords"];

/// The caller's values that live in the URL's path rather than its query (`/search/iphone%2015/` searches for
/// "iphone 15"). Clef, the decision model, judges each piece when a key is configured; otherwise the rule: the
/// piece after a search word, or a piece with a space in it, which no site uses for its own route words.
pub fn path_inputs(url: &str, goal: &str) -> (Vec<(String, String)>, &'static str) {
    let Ok(u) = url::Url::parse(url) else { return (Vec::new(), "the rule") };
    let segs: Vec<String> = u
        .path_segments()
        .map(|s| s.map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy().into_owned()).collect())
        .unwrap_or_default();
    let named = |i: usize| -> String {
        match i.checked_sub(1).map(|j| segs[j].to_lowercase()) {
            Some(prev) if SEARCH_WORDS.contains(&prev.as_str()) => "q".into(),
            Some(prev) if !prev.is_empty() && prev.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') => prev.replace('-', "_"),
            _ => format!("part{i}"),
        }
    };
    let pieces: Vec<(usize, &String)> = segs.iter().enumerate().filter(|(_, s)| s.len() >= 2).collect();
    if let Some(judge) = clef() {
        let texts: Vec<String> = pieces.iter().map(|(_, s)| s.to_string()).collect();
        if let Some(scores) = judge.ask_inputs(goal, url, &texts) {
            let out = pieces.iter().zip(scores).filter(|(_, p)| *p >= 0.7).map(|((i, s), _)| (named(*i), s.to_string())).collect();
            return (out, "the decision model");
        }
    }
    let out = pieces
        .iter()
        .filter(|(i, s)| s.contains(' ') || i.checked_sub(1).is_some_and(|j| SEARCH_WORDS.contains(&segs[j].to_lowercase().as_str())))
        .map(|(i, s)| (named(*i), s.to_string()))
        .collect();
    (out, "the rule")
}

/// Clef, the decision model, when this machine has a key for it: `TYPESAFE_API_KEY`, else the Keychain item
/// `network.unbrowse.clef` / `api-key` (add it with `security add-generic-password -s network.unbrowse.clef -a api-key -w`).
fn clef() -> Option<unbrowse_learn::judge::TypesafeJudge> {
    let key = std::env::var("TYPESAFE_API_KEY")
        .ok()
        .or_else(|| keyring::Entry::new("network.unbrowse.clef", "api-key").ok()?.get_password().ok())?;
    Some(unbrowse_learn::judge::TypesafeJudge::new(key.trim()))
}

/// Keeps candidate `index` of a walk as a route named `what`.
#[cfg(test)]
pub fn keep(walks: &Walks, walk: &str, index: usize, what: &str, extra: &[(String, String)]) -> Result<Route, String> {
    keep_as(walks, walk, index, what, extra, "You")
}

fn keep_as(walks: &Walks, walk: &str, index: usize, what: &str, extra: &[(String, String)], who: &str) -> Result<Route, String> {
    let guard = walks.0.lock().unwrap();
    let w = guard.get(walk).ok_or("that walk has expired; walk the page again")?;
    let picked = w.trace.exchanges.get(index).ok_or("no such call in the walk")?.clone();
    let mut trace = w.trace.clone();
    trace.inputs = walk_inputs(&w.url, extra);
    let (target, cursors) = first_of_repeats(&trace, &picked);
    let mut graph = unbrowse_learn::build(std::slice::from_ref(&trace), |e| {
        e.method == target.method && e.url == target.url && e.request_body == target.request_body
    })
    .map_err(|e| format!("couldn't build the route: {e}"))?;
    if let Some(step) = graph.steps.last_mut() {
        drop_cursors(step, &cursors);
    }
    let id = {
        let h = Keccak256::digest(format!("{} {}", target.method, target.url).as_bytes());
        hex::encode(&h[..8])
    };
    let what = if what.trim().is_empty() { format!("{} {}", target.method, target.url.path()) } else { what.trim().to_string() };
    let route = Route::from_graph(id, what, w.url.clone(), graph).ok_or("the route has no target step")?;
    store::save_route(&route)?;
    store::log_activity(&Activity {
        at: store::now(),
        who: who.to_string(),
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

/// When the reader asked for more, the walk holds the same call several times, one per page. The route is the
/// first of them, and whatever changed between them while the caller's values stayed put is the paging cursor
/// (an offset, a page token): replayed, it would pin a new query to the old search's next page.
fn first_of_repeats(trace: &unbrowse_learn::Trace, picked: &unbrowse_learn::Exchange) -> (unbrowse_learn::Exchange, Vec<unbrowse_learn::Loc>) {
    use unbrowse_learn::slots::slots;
    let repeats: Vec<&unbrowse_learn::Exchange> = trace
        .exchanges
        .iter()
        .filter(|e| e.method == picked.method && e.url.host_str() == picked.url.host_str() && e.url.path() == picked.url.path())
        .collect();
    let first = repeats.first().map(|e| (*e).clone()).unwrap_or_else(|| picked.clone());
    if repeats.len() < 2 {
        return (first, Vec::new());
    }
    let asked: Vec<&str> = trace.inputs.iter().map(|i| i.value.as_str()).collect();
    let cursors = slots(&first)
        .into_iter()
        .filter(|s| !asked.contains(&s.value.as_str()))
        .filter(|s| repeats[1..].iter().any(|r| slots(r).iter().find(|o| o.loc == s.loc).is_some_and(|o| o.value != s.value)))
        .map(|s| s.loc)
        .collect();
    (first, cursors)
}

/// Leaves the paging cursors out of the step: out of its fields, and out of its JSON body, so the call asks for
/// the first page.
fn drop_cursors(step: &mut unbrowse_learn::Step, cursors: &[unbrowse_learn::Loc]) {
    use unbrowse_learn::{Body, Loc};
    step.fields.retain(|f| !cursors.contains(&f.loc));
    if let Some(Body::Json { template, types }) = step.body.as_mut() {
        for c in cursors {
            if let Loc::Json(pointer) = c {
                types.remove(pointer);
                let (parent, key) = pointer.rsplit_once('/').unwrap_or(("", pointer));
                if let Some(serde_json::Value::Object(o)) = template.pointer_mut(parent) {
                    o.remove(key);
                }
            }
        }
    }
}

fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3)
        .map(String::from)
        .collect()
}

/// The walked page's address, host and path, as a beacon would send it back: `www.sistic.com.sg/search-results`.
fn page_address(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    Some(format!("{}{}", u.host_str()?, u.path()).to_lowercase())
}

/// Whether a call sends the page's own address: an ad conversion, an analytics hit, a tag reporting where it fired.
/// The goal's words it carries are the page's, echoed back, not an answer to the goal.
fn reports_the_page(url: &url::Url, body: Option<&str>, page: &str) -> bool {
    let sends = |s: &str| s.to_lowercase().contains(page);
    url.query_pairs().any(|(_, v)| sends(&v))
        || body.is_some_and(|b| sends(b) || url::form_urlencoded::parse(b.as_bytes()).any(|(_, v)| sends(&v)))
}

/// The rule (FR-27b: answer by rule first where a rule is exact, a model otherwise): score each candidate by how
/// much of the goal it carries, in its path, its answer's keys and its answer's text, how much data it answers
/// with, and whether it is the site's own call; noise never wins. Every candidate, best first, with the reasons.
fn rule_scores(trace: &Trace, view: &WalkView, goal: &str, query_values: &[String]) -> Vec<(f64, usize, bool, Vec<String>)> {
    let goal_words = words(goal);
    let page = page_address(&view.url);
    let mut out = Vec::new();
    for c in &view.candidates {
        let e = &trace.exchanges[c.index];
        if !c.page && page.as_deref().is_some_and(|p| reports_the_page(&e.url, e.request_body.as_deref(), p)) {
            out.push((0.0, c.index, true, vec!["it reports the page it fired on, never the data".to_string()]));
            continue;
        }
        // The call's own name, not the values it carries: a query echoes whatever the page put in it.
        let path = bare(&c.path).to_lowercase();
        let body = e.response_body.as_deref().unwrap_or_default().to_lowercase();
        let keys = c.keys.join(" ").to_lowercase();
        let mut score = 0.0;
        let mut reasons = Vec::new();
        let (mut in_path, mut in_keys, mut in_body) = (Vec::new(), Vec::new(), 0);
        for w in &goal_words {
            if path.contains(w.as_str()) {
                score += 3.0;
                in_path.push(w.clone());
            }
            if keys.contains(w.as_str()) {
                score += 2.0;
                in_keys.push(w.clone());
            }
            if body.contains(w.as_str()) {
                score += 1.0;
                in_body += 1;
            }
        }
        if !in_path.is_empty() {
            reasons.push(format!("its path says {}", in_path.join(", ")));
        }
        if !in_keys.is_empty() {
            reasons.push(format!("its answer has {}", in_keys.join(", ")));
        }
        if in_body > 0 && in_path.is_empty() && in_keys.is_empty() {
            reasons.push(format!("its answer mentions {in_body} of the goal's words"));
        }
        // The value the owner asked the page for shows up in the call that answers it.
        for v in query_values {
            let v = v.to_lowercase();
            if e.url.as_str().to_lowercase().contains(&v) || e.request_body.as_deref().unwrap_or_default().to_lowercase().contains(&v) {
                score += 6.0;
                reasons.push(format!("it sends the page's \"{v}\""));
            }
        }
        if !c.page {
            score += 2.0; // a data call over the page's HTML
        }
        if c.host.ends_with(&view.site) {
            score += 1.0;
        }
        score += (c.bytes as f64 / 1024.0).ln_1p();
        reasons.push(format!("{} of data", if c.bytes >= 1024 { format!("{} KB", c.bytes / 1024) } else { format!("{} bytes", c.bytes) }));
        out.push((score, c.index, false, reasons));
    }
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    out
}

/// The decision model's pick (TypeSafe System One), when a key is configured and it is confident.
fn model_pick(trace: &Trace, view: &WalkView, goal: &str) -> Option<usize> {
    use unbrowse_learn::judge::{ExchangeRow, Judge, Judgment};
    let judge = clef()?;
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
    let a = judge.ask(Judgment::GoalRequest { goal, candidates: &rows })?;
    let picked = a.picked?;
    a.trusted(judge.probability_bar, judge.confidence_bar).then_some(picked)
}

/// What an agent asks for: walk `url`, find the call that answers `goal`, keep it as a route. No one picks by hand.
#[cfg(test)]
pub fn learn_goal(walks: &Walks, url: &str, goal: &str) -> Result<(Route, &'static str), String> {
    learn_goal_as(walks, url, goal, "You", &no_eye)
}

/// The same, for agent `who`, with the walk reported to `eye` as it happens.
pub fn learn_goal_as(walks: &Walks, url: &str, goal: &str, who: &str, eye: Sink) -> Result<(Route, &'static str), String> {
    let id = walk_id(url);
    eye(Eye::Started { walk: id.clone(), url: url.to_string(), goal: goal.to_string(), agent: who.to_string() });
    let r = pick_and_keep(walks, url, goal, who, &id, eye);
    if let Err(e) = &r {
        eye(Eye::Failed { walk: id, error: e.clone() });
    }
    r
}

fn pick_and_keep(walks: &Walks, url: &str, goal: &str, who: &str, id: &str, eye: Sink) -> Result<(Route, &'static str), String> {
    let view = walk_as(walks, url, id, who, eye)?;
    let guard = walks.0.lock().unwrap();
    let trace = &guard.get(&view.walk).ok_or("the walk vanished")?.trace;
    let (in_path, inputs_by) = path_inputs(url, goal);
    let query_values: Vec<String> = walk_inputs(url, &in_path).into_iter().map(|i| i.value).collect();
    let scores = rule_scores(trace, &view, goal, &query_values);
    let at = |i: usize| view.candidates.iter().find(|c| c.index == i);
    eye(Eye::Scored {
        walk: id.to_string(),
        exchanges: view.exchanges,
        candidates: scores
            .iter()
            .take(12)
            .filter_map(|(score, i, noise, _)| {
                let c = at(*i)?;
                Some(Scored { index: *i, method: c.method.clone(), host: c.host.clone(), path: bare(&c.path), score: (score * 10.0).round() / 10.0, noise: *noise })
            })
            .collect(),
    });
    let (index, by, reasons) = match model_pick(trace, &view, goal) {
        Some(i) => (i, "the decision model", vec!["the decision model was confident it answers the goal".to_string()]),
        None => {
            let (_, i, _, reasons) = scores.into_iter().find(|s| !s.2).ok_or("the page made no call that answers with data")?;
            (i, "the rule", reasons)
        }
    };
    drop(guard);
    if let Some(c) = at(index) {
        eye(Eye::Picked { walk: id.to_string(), index, method: c.method.clone(), host: c.host.clone(), path: bare(&c.path), by, reasons });
    }
    let route = keep_as(walks, &view.walk, index, goal, &in_path, who)?;
    if !in_path.is_empty() {
        eprintln!("learn: {} from the path, by {inputs_by}", in_path.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", "));
    }
    eye(Eye::Saved {
        walk: id.to_string(),
        route: route.id.clone(),
        what: route.what.clone(),
        site: route.site.clone(),
        steps: route.steps,
        inputs: route.inputs.iter().map(|i| i.name.clone()).collect(),
    });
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Without Clef the rule finds a search term in the path, and leaves the site's own words alone.
    #[test]
    fn a_search_in_the_path_is_an_input() {
        if std::env::var("TYPESAFE_API_KEY").is_ok() {
            return;
        }
        let (got, _) = path_inputs("https://www.carousell.sg/search/iphone%2015/", "search Carousell listings");
        assert_eq!(got, vec![("q".to_string(), "iphone 15".to_string())]);
        let (got, _) = path_inputs("https://example.com/categories/phones", "list phones");
        assert!(got.is_empty());
    }

    /// SISTIC's walk: an ad conversion carried the page's address and title, and outscored the site's own search.
    #[test]
    fn a_call_reporting_the_page_never_wins() {
        let page = "https://www.sistic.com.sg/search-results?query=concert";
        let call = |url: &str, body: &str| Exchange {
            method: "GET".into(),
            url: url::Url::parse(url).unwrap(),
            request_headers: Vec::new(),
            request_body: None,
            status: 200,
            response_headers: Vec::new(),
            response_body: Some(body.into()),
            response_mime: "application/json".into(),
            resource_type: Some("XHR".into()),
            main_frame: None,
        };
        let trace = Trace {
            exchanges: vec![
                call(
                    "https://www.googleadservices.com/pagead/conversion/919897038/?url=https%3A%2F%2Fwww.sistic.com.sg%2Fsearch-results%3Fquery%3Dconcert&tiba=SISTIC%20Events%20and%20Tickets%20search",
                    &format!(r#"{{"events":"tickets","sistic":"search","pad":"{}"}}"#, "x".repeat(4096)),
                ),
                call(
                    "https://cms.sistic.com.sg/sistic/docroot/api/get-solr-search-results?client=1&search=concert",
                    r#"{"first":0,"limit":20,"total_records":161,"data":[{"type":"event","title":"VIVA Concerti"}]}"#,
                ),
            ],
            inputs: Vec::new(),
        };
        let view = view_of("w", page, "sistic.com.sg", &trace, 0);
        let scores = rule_scores(&trace, &view, "search SISTIC events and tickets", &["concert".to_string()]);
        let (_, best, _, _) = scores.iter().find(|s| !s.2).unwrap();
        assert_eq!(*best, 1, "the site's own search answers the goal");
        assert!(scores.iter().any(|s| s.1 == 0 && s.2), "the conversion is noise");
    }

    #[test]
    fn the_eye_sees_paths_and_statuses_never_headers_or_bodies() {
        let dir = std::env::temp_dir().join(format!("eye-test-{}", store::now()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("w.jsonl");
        std::fs::write(
            &log,
            concat!(
                r#"{"type":"request","requestId":"1","method":"POST","url":"https://a.example/api/search?q=secret","headers":{"Cookie":"sid=hunter2"},"postData":"{}"}"#, "\n",
                r#"{"type":"response","requestId":"1","url":"https://a.example/api/search?q=secret","status":200,"mimeType":"application/json","headers":{"Set-Cookie":"sid=hunter2"},"body":"{\"hits\":[]}"}"#, "\n",
                r#"{"type":"response","requestId":"2","url":"https://a.example/collect","status":204,"mimeType":"application/json","headers":{},"body":""}"#, "\n",
                r#"{"type":"request","requestId":"5","method":"GET","url":"https://ads.example/conversion?url=https%3A%2F%2Fa.example%2Fsearch%3Fq%3Dsecret","headers":{}}"#, "\n",
                r#"{"type":"response","requestId":"5","url":"https://ads.example/conversion?url=https%3A%2F%2Fa.example%2Fsearch%3Fq%3Dsecret","status":200,"mimeType":"application/json","headers":{},"body":"{\"ok\":1}"}"#, "\n",
                r#"{"type":"response","requestId":"4","url":"chrome://theme/colors.css","status":200,"mimeType":"text/css","headers":{},"body":""}"#, "\n",
                r#"{"type":"response","requestId":"3","url":"https://cdn.example/half"#,
            ),
        )
        .unwrap();
        let seen = Mutex::new(Vec::new());
        let eye = |e: Eye| seen.lock().unwrap().push(e);
        follow(&log, "w", "a.example", page_address("https://a.example/search?q=secret").as_deref(), &AtomicBool::new(true), &eye);
        let seen = seen.into_inner().unwrap();
        assert_eq!(seen.len(), 3, "the browser's internals are skipped and the half-written line waits");
        let sorts: Vec<&str> = seen.iter().filter_map(|e| if let Eye::Seen { sort, .. } = e { Some(*sort) } else { None }).collect();
        assert_eq!(sorts, ["data", "noise", "noise"], "a call reporting the page is noise, like one that answered nothing");
        let text = serde_json::to_string(&seen).unwrap();
        assert!(!text.contains("hunter2") && !text.contains("secret") && !text.contains("hits"));
        assert!(text.contains(r#""method":"POST""#) && text.contains(r#""sort":"data""#) && text.contains(r#""sort":"noise""#));
    }
}
