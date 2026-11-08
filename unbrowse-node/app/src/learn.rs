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
use unbrowse_learn::goal;
use unbrowse_learn::mint::{BrowserMint, Mint};
use unbrowse_learn::trace::{carries_text, Exchange, Input, Trace};
use unbrowse_learn::identity::site_of;
use unbrowse_learn::walk::trace_from_walk;

use crate::rank;
use crate::store::{self, Activity, Route};
use crate::sync::Locked;

mod flow;
mod session;
pub(crate) use flow::{end_flow, leaving};
use flow::{Marks, flow_of, from_log};
pub(crate) use session::{chosen_header, frame_carries, frame_kind, frame_word, refresh_jar};
use session::{Outcome, keep_browsed, kept_session, known, learn_from_session};
#[cfg(test)]
use flow::{Leaving, Unread, left_the_page, read_back};
#[cfg(test)]
use session::{address_ids, browsed_session};

/// A walk the owner is choosing from.
pub struct Walk {
    pub url: String,
    pub trace: Trace,
    /// When it was walked: the oldest go first (`keep_walk`).
    pub at: std::time::Instant,
}

/// How many walks are held for the owner to choose from: each is a whole trace, bodies and all, and nothing else lets one go.
const WALKS_KEPT: usize = 16;

/// Keeps `walk`, and only the newest `WALKS_KEPT`. A choice made from one let go says it has expired.
fn keep_walk(walks: &mut HashMap<String, Walk>, id: String, walk: Walk) {
    walks.insert(id, walk);
    while walks.len() > WALKS_KEPT {
        let Some(oldest) = walks.iter().min_by_key(|(_, w)| w.at).map(|(id, _)| id.clone()) else { return };
        walks.remove(&oldest);
    }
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
    // The door as it happens (`Trace::door`): the main frames' pages open and close it.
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
                            // A refused walk is tried again in another browser: its first page is a main frame too.
                            Some("mint") => main = None,
                            Some("request") => {
                                let body = v.get("postData").and_then(|b| b.as_str());
                                if let (Some(p), Ok(u)) = (page, url::Url::parse(&s("url"))) {
                                    if reports_the_page(&u, body, p) {
                                        reporting.insert(s("requestId"));
                                    }
                                }
                                if s("resourceType") == "Document" && !s("frameId").is_empty() && s("url").starts_with("http") {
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
                                        door = !unbrowse_learn::identity::on_site(&host, site) || unbrowse_learn::trace::REFUSED.contains(&status);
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
    if let Some(why) = unwalkable(url, &store::load_settings().excluded) {
        return Err(why);
    }
    let parsed: url::Url = url.trim().parse().map_err(|e| format!("not a URL: {e}"))?;
    let host = parsed.host_str().ok_or("the URL has no host")?.to_string();
    crate::browsers::apply();
    let id = id.to_string();
    let capture_dir = std::env::temp_dir().join("unbrowse-node-walks");
    let _ = std::fs::create_dir_all(&capture_dir);
    let session = format!("learn_{id}");
    // The site's profile opens in one browser at a time: a walk works in a browser already running in it, in a tab of
    // its own, else waits for another walk launched in it to end before launching its own.
    let profile = store::profile_dir(&host);
    let mut cdp_endpoint = std::env::var("UNBROWSE_CDP").ok().or_else(|| crate::browse::browser_in(&host, &profile));
    let profile_hold = cdp_endpoint.is_none().then(|| crate::browse::hold_profile(&profile));
    if profile_hold.is_some() {
        cdp_endpoint = crate::browse::browser_in(&host, &profile);
    }
    let mut mint = BrowserMint {
        try_controls: false,
        // The walk runs in process; a step it falls back to the program for runs the node's own.
        browser: crate::browse::step_program().unwrap_or_else(|| "in-process".into()),
        session: session.clone(),
        capture_dir: capture_dir.clone(),
        profile: Some(profile.to_string_lossy().into_owned()),
        _host: host.clone(),
        user_agent: None,
        cdp_endpoint,
        frames: None,
        // The session the node keeps for the site: what an agent signed in to by browsing, or the owner imported. A
        // session cookie dies with the browser that got it, and a walk often launches a new one (spec §104).
        seed: kept_session(&host),
    };
    let log = capture_dir.join(format!("{session}.jsonl"));
    let done = AtomicBool::new(false);
    let page = page_address(url);
    // Pictures of the walk: the latest is kept per walk, and the window is told one is ready.
    let (frames, pictures) = std::sync::mpsc::channel();
    mint.frames = Some(frames);
    let jar = std::thread::scope(|scope| {
        scope.spawn(|| follow(&log, &id, &site_of(&host), page.as_deref(), &done, eye));
        scope.spawn(|| pictures.into_iter().for_each(|f| eye(Eye::Frame(walks.1.put(&id, f)))));
        let jar = mint.mint(&parsed);
        mint.frames = None; // the pictures end with the walk
        done.store(true, Ordering::Relaxed);
        jar
    })
    .map_err(|e| format!("the walk failed: {e}"))?;
    if !jar.cookies.is_empty() {
        // The jar holds the walk's session: its cookies and the tokens its calls carried in headers.
        let held: std::collections::BTreeMap<&String, &String> = jar.cookies.iter().chain(jar.tokens.iter()).collect();
        let _ = store::write_json(&store::jar_path(&host), &unbrowse_files::JAR, &held);
        // And how far each cookie goes is rewritten beside it, whole, as the jar is: the `Domain` the walk saw the
        // site set a cookie for, so a route's steps on any host of the site send the clearance this walk earned
        // without opening a browser — and a walk that recorded no reach says so, rather than leaving the last one.
        let _ = store::write_json(&store::jar_scope_path(&host), &unbrowse_files::JAR, &jar.domains);
    }
    let trace = trace_from_walk(&capture_dir, &session).ok_or("the walk recorded nothing")?;
    let site = walked_site(&trace.exchanges, &host);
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
    keep_walk(&mut walks.0.locked(), id.clone(), Walk { url: url.to_string(), trace, at: std::time::Instant::now() });
    Ok(view)
}

/// Why `url` is never walked, whoever asks: nothing done on a page changes any of these.
fn unwalkable(url: &str, excluded: &[String]) -> Option<String> {
    let parsed: url::Url = match url.trim().parse() {
        Ok(u) => u,
        Err(e) => return Some(format!("not a URL: {e}")),
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return Some("only http and https pages can be walked".into());
    }
    let Some(host) = parsed.host_str() else { return Some("the URL has no host".into()) };
    excluded.iter().any(|e| unbrowse_learn::identity::at_or_under(host, e)).then(|| format!("{host} is excluded from mapping in Settings"))
}

fn view_of(id: &str, url: &str, site: &str, trace: &Trace, cookies: usize) -> WalkView {
    let gates = trace.gates(site);
    let door = trace.door(site);
    let mut candidates = trace
        .exchanges
        .iter()
        .enumerate()
        .filter(|(i, e)| !door.contains(i) && is_candidate(e, site))
        .map(|(index, e)| candidate(index, e))
        .collect::<Vec<Candidate>>();
    candidates.sort_by_key(|c| (!unbrowse_learn::identity::on_site(&c.host, site), std::cmp::Reverse(c.bytes)));
    WalkView { walk: id.to_string(), url: url.to_string(), site: site.to_string(), exchanges: trace.exchanges.len(), cookies, gates, candidates }
}

/// What a call answers with as data: a page's is the state embedded in it, never its markup and scripts (an app
/// shell is hundreds of KB of HTML that holds nothing the page shows).
fn answer_of(e: &Exchange) -> std::borrow::Cow<'_, str> {
    let body = e.response_body.as_deref().unwrap_or_default();
    if e.resource_type.as_deref() == Some("Document") || e.response_mime.contains("html") {
        return unbrowse_learn::trace::embedded_json(body).map(Into::into).unwrap_or_default();
    }
    body.into()
}

fn candidate(index: usize, e: &Exchange) -> Candidate {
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
        bytes: answer_of(e).len(),
        keys,
        page: e.resource_type.as_deref() == Some("Document"),
    }
}

/// Whether a call sends something the agent typed: the call that typing set off, however little it answers with.
fn carries(e: &Exchange, typed: &[String]) -> bool {
    let body = e.request_body.as_deref().unwrap_or_default();
    typed.iter().any(|t| carries_text(e.url.as_str(), t) || carries_text(body, t))
}

/// A third-party, empty-answer POST at its root reports an event rather than
/// supplying data for the page. This also catches opaque text bodies that the
/// JSON telemetry detector cannot parse.
fn empty_third_party_event(e: &Exchange, site: &str) -> bool {
    e.method == "POST"
        && e.url.path() == "/"
        && !unbrowse_learn::identity::on_site(e.url.host_str().unwrap_or_default(), site)
        && e.response_mime.starts_with("text/plain")
        && e.response_body.as_deref().is_none_or(|b| b.trim().is_empty())
}

fn reports_an_event(e: &Exchange, site: &str) -> bool {
    let request: Option<serde_json::Value> =
        e.request_body.as_deref().and_then(|b| serde_json::from_str(b).ok());
    empty_third_party_event(e, site)
        || unbrowse_learn::verify::telemetry_endpoint(&e.url, request.as_ref(), None)
}

/// The page's own data: the site's page itself, and every call that answered with data, wherever its backend lives
/// (many sites keep their API on another domain: hn.algolia.com searches through algolia.net). Never an asset or an
/// empty answer; the walk's door is left out before this.
///
/// A call that gates access (a puzzle, an interstitial) or that reports the page rather than answering it (an
/// analytics beacon, a consent check) is not the page's data however much it answers with: the first is what the
/// site asked the browser to solve, the second is about the page and not for the reader.
fn is_candidate(e: &Exchange, site: &str) -> bool {
    let host = e.url.host_str().unwrap_or_default();
    // A refusal, a redirect, nothing, or an error said in the site's words answers nothing (`answer::not_an_answer`).
    if e.is_asset() || unbrowse_learn::answer::not_an_answer(e, false).is_some() {
        return false;
    }
    let html = e.resource_type.as_deref() == Some("Document") || e.response_mime.contains("html");
    let document = html && unbrowse_learn::identity::on_site(host, site);
    if !document {
        if reports_an_event(e, site) {
            return false;
        }
        // A call that gates access is the puzzle the site set, and one that
        // reports the page rather than answering it is about the page, not for
        // the reader. Neither is the page's data.
        let answer = e.json_body().unwrap_or_default();
        if unbrowse_learn::verify::challenge_response(&e.url, &answer) {
            return false;
        }
    }
    // Data is data however it is sent: a search that streams its results as events of JSON (`text/event-stream`), or one
    // read back inside the name its own address gave it, answers with them as much as one that sends them at once.
    let json = e.response_mime.contains("json")
        || e.response_body.as_deref().is_some_and(|b| b.trim_start().starts_with(['{', '[']) || unbrowse_learn::trace::event_stream_json(b).is_some())
        || e.padded_json().is_some();
    // And it answers in a form the route's call can read back (`RouteClient`): JSON, events of it, a page's state, or text
    // the site serves as data. One read as none of them (chunks of markup joined by a separator) would answer every
    // call with nothing it can read, however big it was on the walk.
    let body = e.response_body.as_deref().unwrap_or_default();
    let readable = || e.json_body().is_some() || unbrowse_learn::answer::text_answer(e.response_header("content-type").unwrap_or(&e.response_mime), body).is_some();
    document || (json && body.len() > 64 && readable())
}

/// The values the owner asked the page for: the walked URL's query (`?q=rust` makes `q` an input), plus any the
/// owner names. Everything else the call sends is traced to its source, or kept as a constant.
///
/// However short: a guest count (`adults=2`) is asked for as much as a city is, and kept as a constant it would make
/// every other count a page the route can't do. A value that short binds only where a call sends it under the same
/// key (`slots::bound_by_key`), so another call's `version=2` is never taken for it.
pub fn walk_inputs(url: &str, extra: &[(String, String)]) -> Vec<Input> {
    let mut out: Vec<Input> = url::Url::parse(url)
        .map(|u| u.query_pairs().filter(|(k, v)| !k.is_empty() && !v.is_empty()).map(|(k, v)| Input::new(&k, &v)).collect())
        .unwrap_or_default();
    for (k, v) in extra {
        if !k.trim().is_empty() && !v.is_empty() && !out.iter().any(|i| i.name == *k) {
            out.push(Input::new(k.trim(), v));
        }
    }
    out
}

/// The values of `walk_inputs` a call can be judged by: what the page was asked for, less a value too short to say
/// anything by itself (`slots::bound_by_key`). Any call may send a `2` or a `true`; sending one says nothing of whether
/// it answers the page, though the route still binds it where a call sends it under its own key.
fn asked_values(url: &str, extra: &[(String, String)]) -> Vec<String> {
    walk_inputs(url, extra).into_iter().map(|i| i.value).filter(|v| !unbrowse_learn::slots::bound_by_key(v)).collect()
}

/// The caller's values that live in the URL's path rather than its query (`/search/iphone%2015/` searches for
/// "iphone 15"). Clef, the decision model, judges each piece when a key is configured; otherwise the walk does: the
/// page hands a value it was asked for on to its own calls as a value (`?query=iphone 15`, `{"keyword":"ipad"}`),
/// where the site's own route words stay route words, and a piece with a space in it is never a route word. Either
/// way, a piece the page hands on to a call whose answer says it back is the caller's (`said_back`). Each is named for
/// the path word before it, or for its place when that word is a caller's value too.
pub fn path_inputs(url: &str, goal: &str, trace: &Trace) -> (Vec<(String, String)>, &'static str) {
    let Ok(u) = url::Url::parse(url) else { return (Vec::new(), "the rule") };
    let mut segs: Vec<String> = u
        .path_segments()
        .map(|s| s.map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy().into_owned()).collect())
        .unwrap_or_default();
    let site = walked_site(&trace.exchanges, u.host_str().unwrap_or_default());
    let address = page_address(url).unwrap_or_default();
    // The calls that answer the page with data: an ack (`{}`), a beacon or a call reporting the page itself (its
    // address, and what the address holds, carried along) isn't the page asking its backend for what it was asked.
    let answering: Vec<&Exchange> =
        trace.exchanges.iter().filter(|e| is_candidate(e, &site) && !reports_the_page(&e.url, e.request_body.as_deref(), &address)).collect();
    // A piece written the way a form writes (`coffee+shops`) is what was asked, spaces and all, where a call the page
    // made sends it so (`q=coffee shops`): the caller's value is the spaced one, which the call sends.
    let sent_as_a_value = |v: &str| {
        answering.iter().any(|e| {
            unbrowse_learn::slots::slots(e)
                .iter()
                .any(|s| !matches!(s.loc, unbrowse_learn::Loc::Path(_) | unbrowse_learn::Loc::Header(_) | unbrowse_learn::Loc::Cookie(_)) && s.value.eq_ignore_ascii_case(v))
        })
    };
    for s in segs.iter_mut() {
        if let Some(spaced) = unbrowse_learn::slots::plus_spaced(s).filter(|p| sent_as_a_value(p)) {
            *s = spaced;
        }
    }
    let pieces: Vec<(usize, &String)> = segs.iter().enumerate().filter(|(_, s)| s.len() >= 2).collect();
    let said = said_back(&segs, &answering);
    let named = |at: &std::collections::BTreeSet<usize>| -> Vec<(String, String)> {
        at.iter()
            .map(|&i| {
                let name = match i.checked_sub(1).filter(|j| !at.contains(j)).map(|j| segs[j].to_lowercase()) {
                    Some(prev) if !prev.is_empty() && prev.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') => prev.replace('-', "_"),
                    _ => format!("part{i}"),
                };
                (name, segs[i].clone())
            })
            .collect()
    };
    if let Some(judge) = clef() {
        let texts: Vec<String> = pieces.iter().map(|(_, s)| s.to_string()).collect();
        if let Some(scores) = judge.ask_inputs(goal, url, &texts) {
            let mut at: std::collections::BTreeSet<usize> = pieces.iter().zip(scores).filter(|(_, p)| *p >= 0.7).map(|((i, _), _)| *i).collect();
            at.extend(&said);
            return (named(&at), "the decision model");
        }
    }
    let handed_on = |piece: &str| {
        answering.iter().any(|e| {
            unbrowse_learn::slots::slots(e)
                .iter()
                .any(|s| !matches!(s.loc, unbrowse_learn::Loc::Path(_) | unbrowse_learn::Loc::Header(_)) && s.value.eq_ignore_ascii_case(piece))
        })
    };
    let mut at: std::collections::BTreeSet<usize> = pieces.iter().filter(|(_, s)| s.contains(' ') || handed_on(s)).map(|(i, _)| *i).collect();
    at.extend(&said);
    // A goal for one thing, on a page that names it under a collection (`/prices/bitcoin`), is asked of every page
    // of the collection: the thing is an input, and a call that reads it from the page (`BTCUSD` in the bitcoin
    // page) reads it from each page in its place. A call that never depends on it ignores it.
    // Only for a page people read: an address that answers with data itself is the call, and its pieces are inputs
    // only where its answer says them back.
    let a_page = trace.exchanges.iter().any(|e| e.url.path() == u.path() && e.url.host_str() == u.host_str() && e.response_mime.contains("html"));
    if a_page && !goal.trim().is_empty() && wants_one(goal) && segs.iter().filter(|s| !s.is_empty()).count() >= 2 {
        if let Some((i, _)) = segs.iter().enumerate().rev().find(|(_, s)| !s.is_empty()) {
            at.insert(i);
        }
    }
    (named(&at), "the rule")
}

/// What a page names as its subject, for a goal for one thing (`learn::named_things`): checked against an answer
/// before a route learned on another page of the collection answers this one.
pub fn subject_of(page: &str, goal: &str) -> Vec<String> {
    named_things(page, goal).0
}

/// Whether a call's data names any of `subject`, at the start of a word.
pub fn data_names(data: &serde_json::Value, subject: &[String]) -> bool {
    let text = data.to_string().to_lowercase();
    subject.iter().any(|t| names_it(&text, t))
}

/// The pieces of a page's path that a call answering it carries, in any place, and whose answer says back as one of
/// its own values: what the page is about (a package, a repository's owner and name), which the next page of the
/// same kind asks about in its place. A site's own route words (`repos`, `downloads`, `api`) are carried too, but an
/// answer never says them back. A value said back whole may span pieces (`@scope/name`, `owner/repo`), and a piece may
/// join values said back one by one (`2024-01-01:2024-06-30`).
fn said_back(segs: &[String], answering: &[&Exchange]) -> std::collections::BTreeSet<usize> {
    let mut out = std::collections::BTreeSet::new();
    for e in answering {
        let Some(answer) = e.json_body() else { continue };
        let leaves: Vec<String> = unbrowse_learn::slots::json_leaves(&answer).into_iter().map(|(_, v)| v.to_lowercase()).filter(|v| v.len() >= 2).collect();
        if leaves.is_empty() {
            continue;
        }
        let sent: Vec<String> = unbrowse_learn::slots::slots(e).into_iter().filter(|s| !matches!(s.loc, unbrowse_learn::Loc::Header(_) | unbrowse_learn::Loc::Cookie(_))).map(|s| s.value.to_lowercase()).collect();
        // The page's whole path handed on as one value (`path=/search`, an ad slot naming where it shows) is the
        // page's address, not a value read off it: its pieces are carried only by values of their own.
        let address = segs.iter().filter(|s| !s.is_empty()).map(|s| s.to_lowercase()).collect::<Vec<_>>().join("/");
        let carried = |v: &str| sent.iter().filter(|s| !(s.contains('/') && s.trim_matches('/') == address)).any(|s| s == v || s.split('/').any(|p| p == v));
        let is_leaf = |v: &str| leaves.iter().any(|l| l == v);
        for (i, seg) in segs.iter().enumerate() {
            let piece = seg.to_lowercase();
            if piece.len() < 2 || !carried(&piece) {
                continue;
            }
            let whole = is_leaf(&piece);
            let joined = piece.contains([':', ',']) && piece.split([':', ',']).all(|p| p.len() >= 2 && is_leaf(p));
            let spans = (0..=i).any(|a| (i..segs.len()).any(|b| b > a && is_leaf(&segs[a..=b].join("/").to_lowercase())));
            if whole || joined || spans {
                out.insert(i);
            }
        }
    }
    out
}

/// The pages of `url`'s site where `goal` was learned before, other than `url` itself.
fn pages_learned_for(url: &str, goal: &str) -> Vec<String> {
    let said = unbrowse_learn::goal::words(goal);
    let site = url::Url::parse(url).ok().and_then(|u| u.host_str().map(site_of));
    store::load_routes()
        .into_iter()
        .filter(|r| !said.is_empty() && unbrowse_learn::goal::words(&r.what) == said && r.root != url)
        .filter(|r| url::Url::parse(&r.root).ok().and_then(|u| u.host_str().map(site_of)) == site)
        .map(|r| r.root)
        .collect()
}

/// The pieces of `url`'s path that are the caller's: those `found` holds, and those where the page differs from
/// `others`, pages on its host with as many pieces where the same goal was learned before. Two pages that do one goal
/// differ just where they were asked for different things (the item, its name) and agree on the site's own route
/// words. Each is named for the route word before it, or for its place when an input stands there.
pub fn with_other_pages(url: &str, found: Vec<(String, String)>, others: &[String]) -> Vec<(String, String)> {
    let Ok(u) = url::Url::parse(url) else { return found };
    let pieces = |u: &url::Url| -> Vec<String> {
        u.path_segments().map(|s| s.map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy().into_owned()).collect()).unwrap_or_default()
    };
    let segs = pieces(&u);
    let mut differ = std::collections::BTreeSet::new();
    for other in others.iter().filter_map(|o| url::Url::parse(o).ok()).filter(|o| o.host_str() == u.host_str()) {
        let theirs = pieces(&other);
        if theirs.len() == segs.len() {
            differ.extend((0..segs.len()).filter(|&i| segs[i].len() >= 2 && segs[i] != theirs[i]));
        }
    }
    let mut at: std::collections::BTreeSet<usize> = (0..segs.len()).filter(|&i| found.iter().any(|(_, v)| *v == segs[i] || unbrowse_learn::slots::piece_holds(&segs[i], v))).collect();
    if differ.is_subset(&at) {
        return found;
    }
    at.extend(differ);
    let named = |i: usize| match i.checked_sub(1).filter(|j| !at.contains(j)).map(|j| segs[j].to_lowercase()) {
        Some(word) if !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') => word.replace('-', "_"),
        _ => format!("part{i}"),
    };
    at.iter().map(|&i| (named(i), segs[i].clone())).collect()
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
    let guard = walks.0.locked();
    let w = guard.get(walk).ok_or("that walk has expired; walk the page again")?;
    let mut trace = w.trace.clone();
    trace.inputs = walk_inputs(&w.url, extra);
    // A walk only loads the page: every call in it the page sent by itself.
    let route = route_of(&trace, index, what, &w.url, true)?;
    if unbrowse_learn::goal::opens_with_a_read(what) && route.write {
        return Err("the page's candidate changes state, so it cannot answer a read-only goal".into());
    }
    drop(guard);
    save_learned(route, who)
}

/// Candidate `index` of a trace, as a route rooted at `root`: the dependency graph from the page to that call, with
/// the trace's inputs as the caller's values. `on_load` says the page sent every call in the trace by itself, as it
/// loaded, with nothing done on it (a walk). A call that is no answer (`answer::not_an_answer`), or a page the site
/// sent the browser to instead of `root`, naming `root` to come back to (a sign-in, a wall), is never kept.
fn route_of(trace: &Trace, index: usize, what: &str, root: &str, on_load: bool) -> Result<Route, String> {
    let picked = trace.exchanges.get(index).ok_or("no such call in the walk")?.clone();
    // The walk before its assets are set aside: a page's scripts are where the values its own code makes come from.
    let walked = trace;
    // An asset is never where a value comes from, and a page's scripts can run to megabytes: the graph is built
    // without them.
    let lean = Trace { exchanges: trace.exchanges.iter().filter(|e| !e.is_asset() || (e.method == picked.method && e.url == picked.url)).cloned().collect(), inputs: trace.inputs.clone() };
    let trace = &lean;
    let (target, readings) = first_of_repeats(trace, &picked);
    let mut graph = unbrowse_learn::build(std::slice::from_ref(trace), |e| {
        e.method == target.method && e.url == target.url && e.request_body == target.request_body
    })
    .map_err(|e| format!("couldn't build the route: {e}"))?;
    if let Some(step) = graph.steps.last_mut() {
        readings.iter().for_each(|r| unbrowse_learn::paging::apply(step, r));
        // Sent by the page as it loaded, answering with data of the server's own: every visit sends it again.
        // So do the calls before it in the chain: the page sent them too, with nothing done on it.
        step.on_load = on_load && (200..300).contains(&target.status) && target.response_body.as_deref().is_some_and(|b| !b.trim().is_empty()) && !target.echoes_its_request();
    }
    if on_load {
        let before = graph.steps.len().saturating_sub(1);
        graph.steps[..before].iter_mut().filter(|s| (200..300).contains(&s.status)).for_each(|s| s.on_load = true);
    }
    let write = graph.steps.last().is_some_and(unbrowse_learn::ledger::writes);
    if let Some(why) = unbrowse_learn::answer::not_an_answer(&target, write) {
        return Err(format!("that call is no answer, so no route was kept: {why}"));
    }
    if let Ok(asked) = url::Url::parse(root) {
        if target.is_main_document() && unbrowse_learn::answer::detour(&asked, &target.url) {
            return Err(format!("the site sent the page to {} instead, naming it to come back to (a sign-in or a wall), so no route was kept", target.url.path()));
        }
    }
    // The graph rides on the route to disk: a secret input keeps no value there either, only a vault login's or
    // card's name.
    for f in graph.steps.iter_mut().flat_map(|s| s.fields.iter_mut()) {
        if let unbrowse_learn::Class::Input { secret: true, default, .. } = &mut f.class {
            if default.as_deref().is_some_and(|d| !crate::vault::is_ref(d)) {
                *default = None;
            }
        }
    }
    // A header value seen once with no source (a bearer token the page held) is the session's: the jar keeps it,
    // beside the cookies, and the route on disk only names it.
    let held = unbrowse_learn::graph::session_headers(&mut graph);
    graph.page_origin = unbrowse_learn::graph::origin_of(root);
    let jar = unbrowse_learn::client::jar_name(&graph);
    // One address can answer many operations (a GraphQL endpoint): the body's values that name the operation are part
    // of which call it is, so two operations are two routes, never one that a judgment of either rewrites.
    let id = {
        let operation = graph.steps.last().map(operation_of).unwrap_or_default();
        let h = Keccak256::digest(format!("{} {}{operation}", target.method, target.url).as_bytes());
        hex::encode(&h[..8])
    };
    let what = if what.trim().is_empty() { format!("{} {}", target.method, target.url.path()) } else { what.trim().to_string() };
    let offered = offered_by(&target, &readings, &mut graph);
    let mut route = Route::from_graph(id, what, root.to_string(), graph).ok_or_else(|| "the route has no target step".to_string())?;
    route.paging = offered.paging;
    // A header the page's own code writes is a value with a producer the walk recorded, not one only a browser can
    // make: the walk's scripts name it, and replay asks the transport to run it (`Class::Script`).
    unbrowse_learn::signing::discover(&mut route.graph, walked);
    // The page a signing bridge boots the scripts against, with the caller's values as `{name}` where the walk's own
    // rode: the page then reads what this call asks, not what the walk asked. Only a query value is templated, and
    // only where it is the whole value: a value that is part of the path (`ow` in `showfarefirst`) stays the path.
    let mut page = root.to_string();
    if let Ok(mut u) = url::Url::parse(root) {
        let pairs: Vec<(String, String)> = u.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
        let mut changed = false;
        if !pairs.is_empty() {
            u.query_pairs_mut().clear();
            for (k, v) in pairs {
                let named = route.inputs.iter().find(|i| i.default.as_deref() == Some(v.as_str()) && !unbrowse_learn::slots::bound_by_key(&v)).map(|i| format!("{{{}}}", i.name));
                changed |= named.is_some();
                u.query_pairs_mut().append_pair(&k, named.as_deref().unwrap_or(&v));
            }
        }
        if changed {
            page = u.to_string().replace("%7B", "{").replace("%7D", "}");
        }
    }
    route.graph.page = Some(page);
    for i in &mut route.inputs {
        i.options = offered.keys.get(&i.name).cloned().unwrap_or_default();
    }
    // No session is kept for a host the owner excluded; the route itself is refused when it is kept.
    if let Some(name) = jar.filter(|_| !held.is_empty() && store::excluded_host(&route, &store::load_settings().excluded).is_none()) {
        let path = store::jar_path(&name);
        let mut jar: std::collections::BTreeMap<String, String> = store::read_json(&path, &unbrowse_files::JAR);
        jar.extend(held);
        store::write_json(&path, &unbrowse_files::JAR, &jar)?;
    }
    Ok(route)
}

/// What the target can do besides what the walk asked of it: what its repeats showed, and, when it is a page, what the
/// page offers in its own markup (`controls::read`), each query key of it an input the route now takes. A value the
/// call already sends stands as its default; an input of the caller's keeps its place and gains the choices.
fn offered_by(target: &Exchange, readings: &[unbrowse_learn::paging::Reading], graph: &mut unbrowse_learn::Graph) -> unbrowse_learn::controls::Controls {
    use unbrowse_learn::{controls::Choice, paging::Reading, slots::Loc, Class};
    let mut offered = unbrowse_learn::controls::Controls::default();
    for r in readings {
        match r {
            Reading::Paging { paging, .. } if offered.paging.is_none() => offered.paging = Some(paging.clone()),
            Reading::Choice { name, values, .. } => {
                offered.keys.insert(name.clone(), values.iter().map(|v| Choice { value: v.clone(), label: None }).collect());
            }
            _ => {}
        }
    }
    let Some(step) = graph.steps.last_mut() else { return offered };
    let page = target.response_body.as_deref().filter(|_| target.is_main_document() && target.method.eq_ignore_ascii_case("GET"));
    let Some(page) = page else { return offered };
    let read = unbrowse_learn::controls::read(page, &target.url);
    let mut bind = |key: &str, sample: Option<&str>| {
        let loc = Loc::Query(key.to_string());
        match step.fields.iter_mut().find(|f| f.loc == loc) {
            // The page's own value for it: a caller may set another, and a call that doesn't keeps this one.
            Some(f) => {
                if let Class::Constant { value, .. } | Class::Unconfirmed { value } = &f.class {
                    f.class = Class::Input { name: key.to_string(), secret: false, default: Some(value.clone()), optional: true };
                }
            }
            None => unbrowse_learn::paging::place_optional(step, &loc, key, sample),
        }
    };
    if offered.paging.is_none() {
        if let Some(p) = read.paging {
            bind(p.input(), None);
            offered.paging = Some(p);
        }
    }
    for (key, choices) in read.keys {
        if offered.paging.as_ref().is_some_and(|p| p.input() == key) {
            continue;
        }
        bind(&key, choices.first().map(|c| c.value.as_str()));
        let held = offered.keys.entry(key).or_default();
        for c in choices {
            match held.iter_mut().find(|h| h.value == c.value) {
                Some(h) => h.label = h.label.take().or(c.label),
                None => held.push(c),
            }
        }
    }
    offered
}

fn save_learned(route: Route, who: &str) -> Result<Route, String> {
    if let Some(host) = store::excluded_host(&route, &store::load_settings().excluded) {
        return Err(format!("{host} is excluded from mapping in Settings: a route that reaches it isn't kept"));
    }
    let (route, kept) = store::keep_learned(route)?;
    // The same call already held as a listed route or the owner's own stands as it is: say so, not that it was learned.
    if !kept {
        store::log_activity(&Activity {
            at: store::now(),
            who: who.to_string(),
            site: route.site.clone(),
            what: format!("Already knows {}", route.what),
            kind: "learn".into(),
            result: "skipped".into(),
            ms: None,
            unb: None,
            tx: None,
            note: Some(if route.listing.is_some() { "it is listed, so it stays as listed" } else { "it is the owner's own, so it stays theirs" }.into()),
        });
        return Ok(route);
    }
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

/// Whether two requests to one address are the same operation, as a repeat of a call for the next page or with a filter
/// set is: the same query keys, and the same value wherever both bodies hold, at their top, one that reads as a name
/// (letters, no digits: a GraphQL `operationName`), the caller's own values aside. A cursor, or a filter's choice (a
/// query's `sort=price`, a body's variables) may differ; another method at the same address (`method=photos.search`
/// with its own keys, beside `tags.getRelated`) is another call.
fn same_operation(a: &unbrowse_learn::Exchange, b: &unbrowse_learn::Exchange, asked: &[&str]) -> bool {
    let name = |v: &str| !v.is_empty() && v.chars().any(char::is_alphabetic) && !v.chars().any(|c| c.is_ascii_digit()) && !asked.contains(&v);
    let query = |e: &unbrowse_learn::Exchange| e.url.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect::<std::collections::BTreeMap<_, _>>();
    let (qa, qb) = (query(a), query(b));
    if qa.keys().ne(qb.keys()) {
        return false;
    }
    let json = |e: &unbrowse_learn::Exchange| e.request_body.as_deref().and_then(|b| serde_json::from_str::<serde_json::Value>(b).ok());
    match (json(a), json(b)) {
        (Some(serde_json::Value::Object(ja)), Some(serde_json::Value::Object(jb))) => {
            !ja.iter().any(|(k, va)| matches!((va, jb.get(k)), (serde_json::Value::String(x), Some(serde_json::Value::String(y))) if name(x) && name(y) && x != y))
        }
        _ => true,
    }
}

/// When the reader asked for more, or set a filter, the walk holds the same call several times. The route is the
/// first of them that sends what the caller asked for (the same call made before it, as the page opened with nothing
/// typed yet, asked for something else), and whatever changed between it and the ones after it while the caller's
/// values stayed put says what the call can do besides (`paging::read`): read on, or take a choice. Replayed as it
/// stood, such a value would pin a new query to the old search's next page, so the first call's value is the default.
/// A slot holding one of the caller's values is theirs.
fn first_of_repeats(trace: &unbrowse_learn::Trace, picked: &unbrowse_learn::Exchange) -> (unbrowse_learn::Exchange, Vec<unbrowse_learn::paging::Reading>) {
    use unbrowse_learn::slots::slots;
    // A repeat that answered with nothing (a challenge's first load of the page, an interstitial the page replaced at
    // once) isn't the call, whatever it sent: the copy that answered is.
    let answered = |e: &unbrowse_learn::Exchange| e.response_body.as_deref().is_some_and(|b| !b.trim().is_empty());
    let any_answered = answered(picked);
    // A value too short to say anything (`slots::bound_by_key`) never tells one repeat from another: `page=2` is the
    // reader's next page, whatever `adults=2` asked.
    let asked: Vec<&str> = trace.inputs.iter().map(|i| i.value.as_str()).filter(|v| !v.is_empty() && !unbrowse_learn::slots::bound_by_key(v)).collect();
    let repeats: Vec<&unbrowse_learn::Exchange> = trace
        .exchanges
        .iter()
        .filter(|e| e.method == picked.method && e.url.host_str() == picked.url.host_str() && e.url.path() == picked.url.path())
        .filter(|e| same_operation(e, picked, &asked))
        .filter(|e| !any_answered || answered(e))
        .collect();
    let sends_asked = |e: &unbrowse_learn::Exchange| slots(e).iter().any(|s| asked.contains(&s.value.as_str()));
    let from = repeats.iter().position(|e| sends_asked(e)).unwrap_or(0);
    let repeats = &repeats[from.min(repeats.len())..];
    let first = repeats.first().map(|e| (*e).clone()).unwrap_or_else(|| picked.clone());
    if repeats.len() < 2 {
        return (first, Vec::new());
    }
    let readings = unbrowse_learn::paging::read(&first, &repeats[1..], &asked);
    (first, readings)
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
    // As read, not as escaped: a beacon escapes the address its own way, and is read back to plain text to match.
    let path = percent_encoding::percent_decode_str(u.path()).decode_utf8_lossy().into_owned();
    Some(format!("{}{}", u.host_str()?, path).to_lowercase())
}

/// Whether a call sends the page's own address: an ad conversion, an analytics hit, a tag reporting where it fired.
/// The goal's words it carries are the page's, echoed back, not an answer to the goal.
fn reports_the_page(url: &url::Url, body: Option<&str>, page: &str) -> bool {
    carries_text(url.query().unwrap_or_default(), page) || body.is_some_and(|b| carries_text(b, page))
}

/// The rule (FR-27b: answer by rule first where a rule is exact, a model otherwise): score each candidate by how
/// much of the goal it carries, in its path, its answer's keys and its answer's text, how much data it answers
/// with, and whether it is the site's own call; noise never wins. Every candidate, best first, with the reasons.
fn rule_scores(trace: &Trace, view: &WalkView, goal: &str, query_values: &[String], read: &[String]) -> Vec<(f64, usize, bool, Vec<String>)> {
    let goal_words = words(goal);
    let read = read_words(read, &goal_words);
    let page = page_address(&view.url);
    let mut out = Vec::new();
    for c in &view.candidates {
        let e = &trace.exchanges[c.index];
        // A call naming the page's address reports it (a beacon, an ad bid), unless it is the site's own call, or one
        // that sends what was asked as a value of its own, and its answer says that back: a search API that passes the
        // page along (`client_url=`) answers the page, on the site's host or the search provider's.
        let answers_the_ask = (unbrowse_learn::identity::on_site(&c.host, &view.site) || query_values.iter().any(|v| sends_as_its_own(e, v)))
            && e.response_body.as_deref().is_some_and(|b| query_values.iter().any(|v| v.chars().count() >= 2 && carries_text(b, v)) && answer_of(e).len() > 2);
        if !c.page && !answers_the_ask && page.as_deref().is_some_and(|p| reports_the_page(&e.url, e.request_body.as_deref(), p)) {
            out.push((0.0, c.index, true, vec!["it reports the page it fired on, never the data".to_string()]));
            continue;
        }
        // The call's own name, not the values it carries: a query echoes whatever the page put in it. Read by its
        // words (`unread-message-count` is unread, message, count), never by letters inside one (`read` in `unread`).
        let path = path_words(&bare(&c.path));
        let body = answer_of(e).to_lowercase();
        let keys = c.keys.join(" ").to_lowercase();
        let mut score = 0.0;
        let mut reasons = Vec::new();
        let (mut in_path, mut in_keys, mut in_body) = (Vec::new(), Vec::new(), 0);
        for w in &goal_words {
            if path.iter().any(|p| p.starts_with(w.as_str())) {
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
            if sends_value(e, &v) {
                score += 6.0;
                reasons.push(format!("it sends the page's \"{v}\""));
            }
        }
        // What the agent read off the page is in the answer that filled it.
        if !read.is_empty() {
            let held = read.iter().filter(|w| body.contains(w.as_str())).count();
            let share = held as f64 / read.len() as f64;
            if share >= 0.2 {
                score += 12.0 * share;
                reasons.push(format!("its answer holds {}% of what was read off the page", (share * 100.0).round()));
            }
        }
        // A data call over the page's HTML. A call answering markup (more of the page's results, a fragment) is a
        // piece of a page, not data: it earns nothing over the page it belongs to.
        let markup = unbrowse_learn::page::is_markup(e.response_header("content-type").unwrap_or(&e.response_mime), e.response_body.as_deref().unwrap_or_default());
        if !c.page && !markup {
            score += 2.0;
        }
        if unbrowse_learn::identity::on_site(&c.host, &view.site) {
            score += 1.0;
        }
        score += (c.bytes as f64 / 1024.0).ln_1p();
        reasons.push(format!("{} of data", if c.bytes >= 1024 { format!("{} KB", c.bytes / 1024) } else { format!("{} bytes", c.bytes) }));
        out.push((score, c.index, false, reasons));
    }
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    out
}

/// Whether a call the page made as it loaded, with nothing typed, answers `goal`: it sends a value the url asked
/// for (`?q=rust`), or its own path or its answer's keys say one of the goal's words. Answering with the most data
/// is the page loading, not an answer: a goal that needs clicks or typing gets nothing from it. The goal's short
/// words are left out, since any path or key may hold them (`for` in `/forms`).
fn answers_goal(e: &Exchange, c: &Candidate, goal: &str, query_values: &[String]) -> bool {
    let sent = |v: &String| sends_value(e, v);
    let (path, keys) = (path_words(&bare(&c.path)), c.keys.iter().flat_map(|k| goal::key_words(k)).collect::<Vec<_>>());
    query_values.iter().any(sent) || words(goal).iter().filter(|w| w.chars().count() >= 4).any(|w| path.iter().chain(&keys).any(|p| p.starts_with(w.as_str())))
}

/// Whether a call sends `value` as a value of its own: a query's, a form's, or a JSON body's string, whole, or a string
/// of the JSON a query or a form value holds (`data={"options":{"query":"cats"}}`).
fn sends_as_its_own(e: &Exchange, value: &str) -> bool {
    let v = value.trim().to_lowercase();
    if v.chars().count() < 2 {
        return false;
    }
    let same = |s: &str| s.trim().to_lowercase() == v;
    fn walk<'a>(v: &'a serde_json::Value, out: &mut Vec<&'a str>) {
        match v {
            serde_json::Value::String(s) => out.push(s),
            serde_json::Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            serde_json::Value::Object(o) => o.values().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let holds = |text: &str| {
        let json = serde_json::from_str::<serde_json::Value>(text).unwrap_or(serde_json::Value::Null);
        let mut strings = Vec::new();
        walk(&json, &mut strings);
        strings.iter().any(|s| same(s))
    };
    let body = e.request_body.as_deref().unwrap_or_default();
    e.url.query_pairs().any(|(_, q)| same(&q) || holds(&q)) || url::form_urlencoded::parse(body.as_bytes()).any(|(_, b)| same(&b) || holds(&b)) || holds(body)
}

/// Whether a call carries the page's own path (`/search/cats/videos`) in its query or its body, as sent or form-encoded.
fn carries_the_path(e: &Exchange, path: &str) -> bool {
    let body = e.request_body.as_deref().unwrap_or_default();
    let lower = body.to_lowercase();
    e.url.query_pairs().any(|(_, q)| q.to_lowercase().contains(path))
        || lower.contains(path)
        || lower.contains(&path.replace('/', "\\/"))
        || url::form_urlencoded::parse(body.as_bytes()).any(|(_, b)| b.to_lowercase().contains(path))
}

/// Whether a call sends `value`, read as the site reads it: its address as sent and decoded (`apollo+11` and
/// `apollo%2011` are both "apollo 11"), and its body as sent and form-decoded.
fn sends_value(e: &Exchange, value: &str) -> bool {
    let v = value.trim().to_lowercase();
    if v.is_empty() {
        return false;
    }
    let has = |t: &str| t.to_lowercase().contains(&v);
    let body = e.request_body.as_deref().unwrap_or_default();
    has(e.url.as_str())
        || has(&percent_encoding::percent_decode_str(e.url.path()).decode_utf8_lossy())
        || e.url.query_pairs().any(|(_, q)| has(&q))
        || has(body)
        || url::form_urlencoded::parse(body.as_bytes()).any(|(k, b)| has(&k) || has(&b))
}

/// Whether a call asks for `value`: in its query, in its body, or as the last piece of its address.
fn asks_by_value(e: &Exchange, value: &str) -> bool {
    let v = value.trim().to_lowercase();
    if v.is_empty() {
        return false;
    }
    let has = |t: &str| t.to_lowercase().contains(&v);
    let body = e.request_body.as_deref().unwrap_or_default();
    let last = e.url.path_segments().and_then(|mut p| p.rfind(|s| !s.is_empty()).map(|s| percent_encoding::percent_decode_str(s).decode_utf8_lossy().to_lowercase()));
    last.as_deref() == Some(v.as_str()) || e.url.query_pairs().any(|(_, q)| has(&q)) || has(body) || url::form_urlencoded::parse(body.as_bytes()).any(|(_, b)| has(&b))
}

/// Whether a call's answer says `value` back.
fn says_back(e: &Exchange, value: &str) -> bool {
    let v = value.trim().to_lowercase();
    !v.is_empty() && e.response_body.as_deref().is_some_and(|b| b.to_lowercase().contains(&v))
}

/// Whether a call's answer says none of the words (three letters or more) of the values asked. Values with no such
/// word (a date, a number) say nothing either way, and when none has one, nothing is said.
fn never_says_a_word(e: &Exchange, asked: &[String]) -> bool {
    let words: Vec<String> = asked
        .iter()
        .flat_map(|v| v.split(|c: char| !c.is_alphanumeric()).map(str::to_lowercase).collect::<Vec<_>>())
        .filter(|w| w.chars().count() >= 3 && w.chars().all(char::is_alphabetic))
        .collect();
    let body = e.response_body.as_deref().unwrap_or_default().to_lowercase();
    !words.is_empty() && !body.is_empty() && !words.iter().any(|w| body.contains(w.as_str()))
}

/// The words of a call's path: each piece split at its punctuation and its case changes (`/api/v1/getMarket_v2` is
/// api, v1, get, market, v2).
fn path_words(path: &str) -> Vec<String> {
    path.split(|c: char| !c.is_alphanumeric() && c != '_').flat_map(goal::key_words).collect()
}

/// What an answer must name to be kept for a goal: for a goal for one thing, the thing the page names (the last piece
/// of its address, split at its dashes: `bitcoin-btc` is bitcoin and btc); and the names a goal spells in capitals
/// (`BTC ETH SOL`).
fn named_things(page: &str, goal: &str) -> (Vec<String>, Vec<String>) {
    let mut subject = Vec::new();
    // An item is named under a collection (`/prices/bitcoin`, `/crates/serde`); a page at the top (`/inbox`) is a
    // section of the site, not a thing its answer must name.
    let pieces: Vec<String> = url::Url::parse(page).ok().and_then(|u| u.path_segments().map(|s| s.filter(|p| !p.is_empty()).map(String::from).collect())).unwrap_or_default();
    if wants_one(goal) && pieces.len() >= 2 {
        if let Some(last) = pieces.last() {
            let last = percent_encoding::percent_decode_str(last).decode_utf8_lossy().to_lowercase();
            subject.extend(last.split(['-', '_', '.']).filter(|t| t.chars().count() >= 3 && t.chars().any(char::is_alphabetic)).map(String::from));
        }
    }
    let capitals: Vec<String> = goal
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| (2..=6).contains(&w.chars().count()) && w.chars().filter(|c| c.is_ascii_uppercase()).count() >= 2 && !w.chars().any(|c| c.is_lowercase()))
        .map(str::to_lowercase)
        .collect();
    (subject, capitals)
}

/// Whether `text` (lowercase) names `thing`: at the start of a word (`btc` in `BTCUSDT`, `ethereum` for `eth`), never
/// inside one (`eth` in `method`).
fn names_it(text: &str, thing: &str) -> bool {
    text.match_indices(thing).any(|(at, _)| at == 0 || !text[..at].chars().next_back().is_some_and(char::is_alphanumeric))
}

/// What the walked page `url` showed in `trace`: its own documents as the site served them (on its site, answered
/// 2xx), and `read`, what the agent read off it.
fn page_shown<'e>(pages: impl IntoIterator<Item = &'e Exchange>, url: &str, read: &[String]) -> unbrowse_learn::shown::Shown {
    let pages: Vec<&Exchange> = pages.into_iter().collect();
    let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    let site = walked_site(pages.iter().copied(), &host);
    let own = |e: &&Exchange| e.is_main_document() && (200..300).contains(&e.status) && unbrowse_learn::identity::on_site(e.url.host_str().unwrap_or_default(), &site);
    unbrowse_learn::shown::Shown::of(pages.into_iter().filter(own), read, url)
}

/// The site a walk of a page on `host` was let through to: the page's own site, unless the walk ended on a page of
/// another site that answered, and is a page rather than a door (`page::a_door`: a script that waits, linking nowhere)
/// and isn't a page sending the reader back (`answer::detour`): the site moved itself there (a country's own domain,
/// `airbnb.com` serving `airbnb.com.sg`), and the walk is judged on the site it is now. A waiting room on another
/// host is a door, so the asked site stays.
fn walked_site<'e>(exchanges: impl IntoIterator<Item = &'e Exchange>, host: &str) -> String {
    let asked = site_of(host);
    let landed = exchanges.into_iter().filter(|e| e.is_main_document() && matches!(e.url.scheme(), "http" | "https")).last();
    let Some(e) = landed.filter(|e| (200..300).contains(&e.status)) else { return asked };
    let there = e.url.host_str().unwrap_or_default();
    let body = e.response_body.as_deref().unwrap_or_default();
    let sends_back = url::Url::parse(&format!("https://{host}/")).is_ok_and(|a| unbrowse_learn::answer::detour(&a, &e.url));
    if unbrowse_learn::identity::on_site(there, &asked) || body.trim().is_empty() || unbrowse_learn::page::a_door(e.status, body, &e.url) || sends_back {
        return asked;
    }
    site_of(there)
}

/// Why a call isn't the page's answer by what the page showed (`unbrowse_learn::shown`), or None when it may be. A
/// call whose answer says none of what the page showed is no answer to it, however much it answers or however many
/// of the goal's words its settings happen to hold: a session recorder's config, a sign-in widget's status. And a call
/// to a host the page's site doesn't own, which the site's policy doesn't declare its own (R2.27 (b)), is the site's
/// answer only when it says what the page showed, even where the page shows too little to judge others by. A call
/// that sends what the page was asked for (a search, the coin a price page is for) asks for what the page shows, and
/// is never held to how its answer writes it; neither is the page's own document.
fn shows_nothing(e: &Exchange, shown: &unbrowse_learn::shown::Shown, site: &str, asked: &[String]) -> Option<String> {
    let host = e.url.host_str().unwrap_or_default();
    let own = unbrowse_learn::identity::on_site(host, site);
    if own && e.is_main_document() {
        return None;
    }
    // What the page was asked for, as the caller chose it: not a flag any call may send, nor two letters any address
    // holds by chance. A call that sends it is asking for what the page shows, however its answer writes it.
    let sends_asked = asked.iter().filter(|v| v.chars().count() >= 3 && !unbrowse_learn::slots::is_flag(v)).any(|v| {
        unbrowse_learn::trace::carries_whole(e.url.as_str(), v) || e.request_body.as_deref().is_some_and(|b| unbrowse_learn::trace::carries_whole(b, v))
    });
    // A call the page's own script spells (`Shown::asks_for`) is the page filling itself: what it showed as served is
    // its frame, not the answer.
    if sends_asked || shown.says(e) || (own && shown.asks_for(e)) {
        return None;
    }
    if shown.judges() {
        return Some("its answer says none of what the page showed".into());
    }
    if !own && !crate::sitepolicy::declares(site, &e.url) {
        return Some(format!("it goes to {host}, a host the page's site doesn't own or declare, and its answer says none of what the page showed"));
    }
    None
}

/// Why a call's answer doesn't answer `goal` on `page`, or None when it does. Every pick is held to this before it is
/// kept, whoever made it (the rule, the decision model, the page itself, a browsing): its answer holds every field
/// the goal asks for that has a look of its own (a price, a link, a day), and names what it is about, the thing the
/// page names for a goal for one thing, or every name a goal for a list spells in capitals. A call that fails is never
/// kept for the goal, or every later call for it would answer something else.
fn fails_goal(e: &Exchange, goal: &str, page: &str, asked: &[String], landed: &str, trace: &Trace) -> Option<String> {
    // A page that links nowhere and says nothing of what was asked is a check or a wall: read back, it fails the call
    // (`page::a_check_not_the_page`), so it is never kept as the route that answers. A page as served that says none of
    // it anywhere, for all it links to, is a shell whose script draws the answer: it answers every value the same.
    if e.is_main_document() {
        let body = e.response_body.as_deref().unwrap_or_default();
        let values: Vec<&str> = asked.iter().map(String::as_str).collect();
        let (read, is_read) = unbrowse_learn::page::answer_asked(body, &e.url, &values);
        if let Some(why) = is_read.then(|| unbrowse_learn::page::a_check_not_the_page(&read, &values)).flatten() {
            return Some(why);
        }
        if is_read && !unbrowse_learn::page::says_any(&read, &values) {
            return Some(format!("the page as served never says \"{}\": its script draws what was asked", asked.join("\" or \"")));
        }
    }
    // A page asked for something is answered by a call that asks the site for it. One that doesn't (a config, a set of
    // flags, an ad slot) answers the same whatever the page was asked, so it answers none of it, whatever words it
    // happens to hold: a route made of it could never send another value. A call fed by one that did ask (a search's
    // id, read back) asks too, if it says it back. The page itself is held to what it shows, above.
    // A list's call asks by a value of its own: a word in the middle of its address (`search` in `/api/product/search/`,
    // a locale) is the site's route, even where the page's address holds the same word.
    let list = !wants_one(goal);
    let sends = |v: &String| if list { asks_by_value(e, v) } else { sends_value(e, v) };
    if !asked.is_empty() && !e.is_main_document() && !asked.iter().any(sends) {
        // A goal for one thing may be answered by a list that holds it (every coin, for one coin's page): such a call
        // never sends what the page names, and says it back all the same.
        let says = asked.iter().any(|v| says_back(e, v));
        if !says || (list && !fed_by_the_ask(trace, e, asked)) {
            return Some(format!("it never sends \"{}\"", asked.join("\" or \"")));
        }
    }
    // Records the call sent are what the page reported, whatever they say of what was asked: the site found none of them.
    if !e.is_main_document() && e.records_are_what_it_sent() {
        return Some("its records are the ones it sent: it reports them, and answers nothing".into());
    }
    let fields = goal::fields(goal);
    let h = holding_of(e, &fields, asked);
    if !h.has_shapes() {
        let shaped: Vec<&str> = fields.iter().filter(|f| f.shape != goal::Shape::Plain).map(|f| f.word.as_str()).collect();
        return Some(format!("its answer holds no {}", shaped.join(" or ")));
    }
    // A search's answer is its results: a list, a call that asks for what was searched by itself, or what says it
    // back. One record from a call carrying the word only inside another value (the page's title), saying none of it
    // back, is about the page the search ran on (its ad slot, its settings).
    if !wants_one(goal) && !asked.is_empty() && h.records < 2 && !e.is_main_document() && asks_for_itself(e, asked) != Some(true) && !asked.iter().any(|v| says_back(e, v)) {
        return Some(format!("its answer is {} records and never says back \"{}\"", h.records, asked.join("\" or \"")));
    }
    // A list a search answers says something of what was searched, somewhere in it: its titles, the place it searched,
    // the words it matched. A list that says not one word of it (a strip of featured items, a banner's cards) answers
    // whatever was searched the same, and a route made of it would hand every search that strip.
    // A call that asks for it by itself is a search, whatever its answer echoes: the call-time check reads its answers.
    if !wants_one(goal) && !e.is_main_document() && asks_for_itself(e, asked) != Some(true) && never_says_a_word(e, asked) {
        return Some(format!("its answer never says a word of \"{}\"", asked.join("\" or \"")));
    }
    if short_for_a_list(&h, goal, asked) && !e.is_main_document() {
        return Some(format!("its answer is {} records, not a list", h.records));
    }
    let (mut subject, capitals) = named_things(page, goal);
    // A page the site sent elsewhere names its thing by the site's own word too (`/prices/ethereum` lands on
    // `/prices/ether`, whose calls say Ether).
    if !subject.is_empty() && !landed.is_empty() {
        subject.extend(named_things(landed, goal).0.into_iter().filter(|t| !subject.contains(t)).collect::<Vec<_>>());
    }
    if subject.is_empty() && capitals.is_empty() {
        return None;
    }
    let text = e.response_body.as_deref().unwrap_or_default().to_lowercase();
    // Several names in capitals are several things: an answer for them names every one.
    if capitals.len() >= 2 {
        let named = capitals.iter().filter(|t| names_it(&text, t)).count();
        return (named < capitals.len()).then(|| format!("its answer names {named} of {}", capitals.join(", ").to_uppercase()));
    }
    // A call that asks for the thing by name answers about it without saying it back, unless it answers with a list
    // of other things (a ranking that holds the coin on one page and not on the next).
    if !subject.is_empty() && !subject.iter().chain(&capitals).any(|t| names_it(&text, t)) && (asks_for_itself(e, &subject) != Some(true) || h.records >= 2) {
        return Some(format!("its answer never names {}", subject.join(" or ")));
    }
    // A list answers a page for one thing only when one of its records is that thing: a ranking of others that names
    // it elsewhere (a heading, a tag) is about something else.
    if !subject.is_empty() && h.records >= 2 && e.json_body().is_some_and(|v| lists_others(&v, &subject)) {
        return Some(format!("its records never name {}", subject.join(" or ")));
    }
    None
}

/// Whether a call sends a value an earlier call's answer gave, and that earlier call asked the site for what the page
/// was asked: a search that answers with an id, and the call that reads its results by that id.
fn fed_by_the_ask(trace: &Trace, e: &Exchange, asked: &[String]) -> bool {
    // An id in what the call asks, not a word (the words of a call's own address turn up in any page) nor a header (a
    // page hands its session's to every call).
    let id_like = |v: &str| v.len() >= 8 && v.chars().any(|c| c.is_ascii_digit()) && !v.contains(char::is_whitespace);
    let sent: Vec<String> = unbrowse_learn::slots::slots(e).into_iter().filter(|s| !matches!(s.loc, unbrowse_learn::Loc::Cookie(_) | unbrowse_learn::Loc::Header(_)) && id_like(&s.value)).map(|s| s.value).collect();
    let before = trace.exchanges.iter().take_while(|x| !std::ptr::eq(*x, e));
    before.filter(|x| !x.is_asset() && asked.iter().any(|v| sends_value(x, v))).any(|x| x.response_body.as_deref().is_some_and(|b| sent.iter().any(|v| b.contains(v.as_str()))))
}

/// Whether an answer's longest list of records has none that names any of `subject`.
fn lists_others(v: &serde_json::Value, subject: &[String]) -> bool {
    fn longest<'v>(v: &'v serde_json::Value, depth: usize, best: &mut Option<&'v Vec<serde_json::Value>>) {
        match v {
            serde_json::Value::Array(a) => {
                if a.iter().filter(|x| x.is_object()).count() >= 2 && best.is_none_or(|b| a.len() > b.len()) {
                    *best = Some(a);
                }
                if depth < 5 {
                    a.iter().take(50).for_each(|x| longest(x, depth + 1, best));
                }
            }
            serde_json::Value::Object(o) if depth < 5 => o.values().for_each(|x| longest(x, depth + 1, best)),
            _ => {}
        }
    }
    let mut best = None;
    longest(v, 0, &mut best);
    best.is_some_and(|records| !records.iter().any(|r| { let t = r.to_string().to_lowercase(); subject.iter().any(|s| names_it(&t, s)) }))
}

/// Why the walk never reached the page it was sent to, read from its main document: the site has no such page (404,
/// 410, and nothing after it), or sent the page to another that names it to come back to (a sign-in, a wall, a check).
/// Whatever that page loads is that page's, so no call of the walk answers the one asked for.
fn not_the_page(trace: &Trace, url: &str) -> Option<String> {
    page_gone(trace).or_else(|| page_detoured(trace, url))
}

/// The walk's main documents, as the browser loaded them: the redirects on the way are not pages.
fn main_pages(trace: &Trace) -> Vec<&Exchange> {
    trace.exchanges.iter().filter(|e| e.is_main_document() && matches!(e.url.scheme(), "http" | "https") && !(300..400).contains(&e.status)).collect()
}

/// What the site said when it answered that the page isn't there and never went on to serve one.
fn page_gone(trace: &Trace) -> Option<String> {
    let pages = main_pages(trace);
    let first = pages.first()?;
    if !matches!(first.status, 404 | 410) || pages.iter().any(|e| (200..300).contains(&e.status)) {
        return None;
    }
    let said = unbrowse_learn::answer::site_said(first.response_body.as_deref().unwrap_or_default());
    Some(if said.is_empty() { format!("the site answered {} for this page", first.status) } else { format!("the site answered {} for this page: {said}", first.status) })
}

/// Where the site sent the page instead, naming it to come back to. A site may answer the page first and move it on
/// from a script, so the page it ended on is the one that counts.
fn page_detoured(trace: &Trace, url: &str) -> Option<String> {
    let asked = url::Url::parse(url).ok()?;
    let pages = main_pages(trace);
    let last = pages.last()?;
    unbrowse_learn::answer::detour(&asked, &last.url).then(|| format!("the site sent the page to {} instead, naming it to come back to (a sign-in or a wall), so no route was kept", last.url.path()))
}

/// Why a walk didn't reach the page asked for, as what comes next: a page the site says isn't there has nothing to
/// drive, and a sign-in or a wall it was sent to is what hands are for.
fn page_unreached(trace: &Trace, url: &str) -> Option<Unlearned> {
    page_gone(trace).map(Unlearned::Gone).or_else(|| page_detoured(trace, url).map(Unlearned::Hands))
}

/// The page a walk landed on, when the site answered its address with another (a redirect): the first page it loaded.
fn landed(trace: &Trace) -> String {
    trace
        .exchanges
        .iter()
        .find(|e| e.is_main_document() && matches!(e.url.scheme(), "http" | "https") && (200..300).contains(&e.status))
        .map(|e| e.url.to_string())
        .unwrap_or_default()
}

/// Whether an answer is too short to be the list a goal asks for, with nothing searched, of things with a look of their
/// own (`list crypto prices`): fewer than five. A handful of settings with a price-named key is the page's config.
fn short_for_a_list(h: &goal::Holding, goal: &str, asked: &[String]) -> bool {
    !wants_one(goal) && asked.is_empty() && h.shaped_asked > 0 && h.records < goal::FEWEST
}

/// What a call's answer holds of the goal, read the way its route will answer (`RouteClient`): its JSON, or for a page
/// the state it embeds when that holds what the page shows, else the page as the replay reads it (its text and its
/// links: `page::answer`). A page whose state is a scrap of config answers with what it renders, not with that scrap.
fn holding_of(e: &Exchange, fields: &[goal::Field], asked: &[String]) -> goal::Holding {
    let body = e.response_body.as_deref().unwrap_or_default();
    let content_type = e.response_header("content-type").unwrap_or(&e.response_mime);
    if unbrowse_learn::page::is_markup(content_type, body) && serde_json::from_str::<serde_json::Value>(body).is_err() {
        let values: Vec<&str> = asked.iter().map(String::as_str).collect();
        return match unbrowse_learn::page::answer_asked(body, &e.url, &values) {
            (page, true) => goal::page_holding(&page, fields, asked),
            (state, false) => goal::holding(&state, fields, asked),
        };
    }
    if let Some(v) = e.json_body() {
        return goal::holding(&v, fields, asked);
    }
    goal::holding(&serde_json::Value::Null, fields, asked)
}

/// The rule's pick (`rule_scores` best first): of the calls whose answer holds the goal, the one whose records say
/// back what the url asked for, then the one holding most of the goal, then the best score. An answer holds the goal
/// when it carries every field the goal asks for that has a look of its own (a price, a link, a date), and either
/// some of the goal's fields or the goal's words in its own name. The rule always has a best call; one that holds
/// nothing of the goal is never kept for it, or it would be called for that goal from then on.
fn rule_pick(trace: &Trace, view: &WalkView, goal: &str, query_values: &[String], scores: Vec<(f64, usize, bool, Vec<String>)>) -> Result<(usize, Vec<String>), String> {
    let fields = goal::fields(goal);
    let shown = page_shown(&trace.exchanges, &view.url, &[]);
    let mut held: Vec<(goal::Holding, f64, usize, Vec<String>)> = Vec::new();
    for (score, i, noise, reasons) in scores {
        let (Some(c), false) = (view.candidates.iter().find(|c| c.index == i), noise) else { continue };
        let e = &trace.exchanges[i];
        let h = holding_of(e, &fields, query_values);
        if h.has_shapes()
            && (!h.covered.is_empty() || answers_goal(e, c, goal, query_values))
            && fails_goal(e, goal, &view.url, query_values, &landed(trace), trace).is_none()
            && shows_nothing(e, &shown, &view.site, query_values).is_none()
        {
            held.push((h, score, i, reasons));
        }
    }
    // A call that sends what the page was asked as a value of its own (`query: "cats"`) asks the site for it; one that
    // carries it only inside the page's own address (`uri: "/search/cats/videos"`) asks about the page. Where the walk
    // holds the first, the second answers nothing asked.
    if let Some(path) = url::Url::parse(&view.url).ok().map(|u| percent_encoding::percent_decode_str(u.path()).decode_utf8_lossy().to_lowercase()).filter(|p| p.matches('/').count() >= 2) {
        let own = |i: usize| query_values.iter().any(|v| sends_as_its_own(&trace.exchanges[i], v));
        if held.iter().any(|h| own(h.2)) {
            held.retain(|h| own(h.2) || !carries_the_path(&trace.exchanges[h.2], &path));
        }
    }
    // A goal for one thing on a page that names it (`/price/btc`, `/crates/serde`) is answered by the call that asks
    // for that thing by itself; a list that only mentions it, or a part of it, answers something else.
    // The thing the page names: what it was asked for, and the last piece of its own address (`/price/bitcoin`).
    let mut subject: Vec<String> = query_values.to_vec();
    if let Some(last) = url::Url::parse(&view.url).ok().and_then(|u| u.path_segments().and_then(|mut s| s.rfind(|p| !p.is_empty()).map(String::from))) {
        subject.push(last);
    }
    let one = wants_one(goal) && !subject.is_empty();
    // Of the calls that ask for it by itself, the site's data call over the page that renders it.
    // A call for a part of it (`/repos/react/react/pulls`) comes after one that doesn't name it at all.
    let markup = |e: &Exchange| unbrowse_learn::page::is_markup(e.response_header("content-type").unwrap_or(&e.response_mime), e.response_body.as_deref().unwrap_or_default());
    // A page's address asks for more than the search (a locale, a tab), and a site's header can mention any word. A data
    // call that asks for one of them as a value of its own and says it back is the page's own question and answer. A
    // locale at the head of an address, or the page's address carried along, asks nothing by itself.
    let answers = |i: usize| {
        let e = &trace.exchanges[i];
        let last = e.url.path_segments().and_then(|mut p| p.rfind(|s| !s.is_empty()).map(|s| percent_encoding::percent_decode_str(s).decode_utf8_lossy().into_owned()));
        let asks = |v: &String| {
            last.as_ref().is_some_and(|l| l.eq_ignore_ascii_case(v))
                || sends_as_its_own(e, v)
                || unbrowse_learn::slots::slots(e).iter().any(|s| !matches!(s.loc, unbrowse_learn::Loc::Path(_) | unbrowse_learn::Loc::Cookie(_) | unbrowse_learn::Loc::Header(_)) && s.value.eq_ignore_ascii_case(v))
        };
        !e.is_main_document() && !markup(e) && query_values.iter().any(|v| v.chars().count() >= 3 && asks(v) && says_back(e, v))
    };
    // Then the call that carries most of what the page was asked. The page carries all of it by being the page.
    let carried = |i: usize| {
        let e = &trace.exchanges[i];
        if e.is_main_document() || markup(e) { 0 } else { query_values.iter().filter(|v| sends_value(e, v)).count() }
    };
    let rank = |h: &goal::Holding, i: usize| -> (bool, bool, usize, bool, bool, bool, usize, usize) {
        let e = &trace.exchanges[i];
        let names = asks_for_itself(e, &subject);
        let itself = one && (names == Some(true) || says_its_name(e, &subject));
        if one {
            // Then, of the rest, a data call over the page: it holds the thing's figures, the page its words about it.
            (itself, itself && !e.is_main_document(), 0, names != Some(false), h.shaped > 0, !e.is_main_document(), h.covered.len(), h.echoes as usize)
        } else {
            (answers(i), h.echoes, carried(i), false, h.shaped > 0, false, h.shaped, h.covered.len())
        }
    };
    held.sort_by(|a, b| rank(&b.0, b.2).cmp(&rank(&a.0, a.2)).then(b.1.total_cmp(&a.1)));
    let (h, _, i, mut reasons) = held.into_iter().next().ok_or(NEEDS_HANDS)?;
    reasons.insert(0, h.said());
    Ok((i, reasons))
}

/// Whether a goal asks for one thing (`get the price of a coin`, `get a crate's details`) rather than a list (`search
/// stories`, `list open markets`): it never asks for a list or for all of something.
pub(crate) fn wants_one(goal: &str) -> bool {
    let words: Vec<String> = goal.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect();
    let lists = ["search", "list", "find", "browse", "compare", "show", "all", "every", "each"];
    !words.iter().any(|w| lists.contains(&w.as_str()))
}

/// Whether a call asks for the thing a page names by itself: a value the page was asked for is the last piece of the
/// call's path, or one of its query's values (`Some(true)`); or a piece of its path with more after it, asking for a
/// part of that thing (`Some(false)`, `/crates/serde/downloads`). None when the call doesn't name it.
fn asks_for_itself(e: &Exchange, values: &[String]) -> Option<bool> {
    let segs: Vec<String> = e.url.path_segments().map(|s| s.filter(|p| !p.is_empty()).map(|p| p.to_lowercase()).collect()).unwrap_or_default();
    let query: Vec<String> = e.url.query_pairs().map(|(_, v)| v.to_lowercase()).collect();
    let mut found = None;
    for v in values.iter().map(|v| v.to_lowercase()).filter(|v| v.chars().count() >= 2) {
        if segs.last() == Some(&v) || query.contains(&v) {
            return Some(true);
        }
        if segs.contains(&v) {
            found = Some(false);
        }
    }
    found
}

/// Whether a call answers with one thing that names the page's subject as one of its own values (`"toDisplayName":
/// "Bitcoin"` for `/prices/bitcoin`): the thing itself, asked for by another name (`/details/BTCUSD`). A list that
/// mentions it among others, or a text that does, is not.
fn says_its_name(e: &Exchange, subject: &[String]) -> bool {
    fn named(v: &serde_json::Value, subject: &[String], depth: usize) -> bool {
        if depth > 4 {
            return false;
        }
        match v {
            serde_json::Value::String(s) => subject.iter().any(|w| s.trim().eq_ignore_ascii_case(w)),
            serde_json::Value::Object(m) => m.values().any(|x| named(x, subject, depth + 1)),
            serde_json::Value::Array(a) if a.iter().filter(|i| i.is_object()).count() < 3 => a.iter().any(|x| named(x, subject, depth + 1)),
            _ => false,
        }
    }
    let subject: Vec<String> = subject.iter().filter(|w| w.chars().count() >= 3).cloned().collect();
    !e.is_main_document() && e.json_body().is_some_and(|v| v.is_object() && named(&v, &subject, 0))
}

/// The page's own document when it serves the answer in its content: the last main GET that returned substantial
/// HTML — many links or a long body — the way a server-rendered page (a news front page, a listing, an article)
/// does. A bare form or login page, with little content, is not kept: it needs interaction, which is browse, not a
/// route. This is the fallback when no call on the page answers the goal, since the agent pointed at this page.
fn document_answer(trace: &Trace) -> Option<usize> {
    (0..trace.exchanges.len()).rev().find(|&i| {
        let e = &trace.exchanges[i];
        if !(e.is_main_document() && e.method.eq_ignore_ascii_case("GET") && e.status < 400) || its_data_failed(trace, i) {
            return false;
        }
        let Some(body) = e.response_body.as_deref() else { return false };
        if !unbrowse_learn::page::is_html(body) {
            return false;
        }
        let page = unbrowse_learn::page::read(body, &e.url);
        let links = page["links"].as_array().map(|a| a.len()).unwrap_or(0);
        let text = page["text"].as_str().map(str::len).unwrap_or(0);
        links >= 5 || text >= 1000
    })
}

/// Whether the page at `i` sent its own site a call for data while it loaded and the call failed. Such a page, as
/// served, shows what it shows when its data doesn't come: an empty table, and the error it keeps hidden until then.
/// The walk that exposed it: a demo bank's accounts overview, walked signed out, whose accounts call failed, kept as a
/// route that read "An internal error has occurred" on every call. Loading such a page answers nothing; a person
/// signed in, or the call itself, does.
fn its_data_failed(trace: &Trace, i: usize) -> bool {
    let Some(host) = trace.exchanges[i].url.host_str() else { return false };
    trace.exchanges[i + 1..].iter().take_while(|x| !x.is_main_document()).any(|x| {
        matches!(x.resource_type.as_deref(), Some("XHR" | "Fetch"))
            && x.status >= 400
            && x.url.host_str().is_some_and(|h| unbrowse_learn::identity::same_site(h, host))
    })
}

/// The distinctive words of what the agent read: names, numbers, handles; not the goal's words, and not the short
/// words any page has.
fn read_words(read: &[String], goal: &[String]) -> Vec<String> {
    let mut out: Vec<String> = read
        .iter()
        .flat_map(|t| t.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ':' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '|')))
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase())
        .filter(|w| w.chars().count() >= 6 && w.chars().any(|c| c.is_alphabetic()) && !goal.contains(w))
        .collect();
    out.sort();
    out.dedup();
    out.truncate(400);
    out
}

/// The decision model's pick (TypeSafe System One), when a key is configured and it is confident.
fn model_pick(trace: &Trace, view: &WalkView, goal: &str, query_values: &[String]) -> Option<usize> {
    use unbrowse_learn::judge::{Judge, Judgment};
    // Nothing to choose from is no question.
    if view.candidates.is_empty() {
        return None;
    }
    let judge = clef()?;
    let rows = model_rows(trace, view, goal, query_values);
    let a = judge.ask(Judgment::GoalRequest { goal, candidates: &rows })?;
    let picked = a.picked?;
    // Only a candidate the model was shown can be its pick: any other index names no call of this walk's.
    let offered = view.candidates.iter().any(|c| c.index == picked && c.index < trace.exchanges.len());
    (offered && a.trusted(judge.probability_bar, judge.confidence_bar)).then_some(picked)
}

/// The walk's candidates as the decision model sees them: each call's names (`judge::ExchangeRow`), and what the node
/// read of its answer, said as facts: its size, its records, the goal's field words they hold, and whether it says back
/// what the page was asked for. Names alone can't tell a GraphQL call that lists hotels from one that lists menu links.
fn model_rows(trace: &Trace, view: &WalkView, goal: &str, query_values: &[String]) -> Vec<unbrowse_learn::judge::ExchangeRow> {
    let fields = goal::fields(goal);
    view.candidates
        .iter()
        .map(|c| {
            let e = &trace.exchanges[c.index];
            let h = holding_of(e, &fields, query_values);
            unbrowse_learn::judge::ExchangeRow {
                index: c.index,
                method: c.method.clone(),
                host: c.host.clone(),
                path: c.path.clone(),
                mime: e.response_mime.clone(),
                resource_type: e.resource_type.clone().unwrap_or_default(),
                status: c.status,
                carries: unbrowse_learn::judge::carried_names(e),
                shape: e.json_body().map(|v| unbrowse_learn::judge::shape_of(&v)).unwrap_or_default(),
                answers: c.keys.clone(),
                bytes: c.bytes,
                records: h.records,
                holds: h.covered,
                says_back: query_values.iter().any(|v| v.chars().count() >= 2 && says_back(e, v)),
            }
        })
        .collect()
}

/// What a plain request for the page an agent named says, before any browser opens.
#[derive(Debug)]
pub enum Plain {
    /// The page answers with data itself: its own route, kept.
    Route(Route),
    /// The site answered the page with data saying it can't: what it said. The browser could only show the same.
    Refused(String),
    /// A page for the browser to walk; with what the site said, when it refused the plain request (a browser may
    /// get past a check a plain request can't, so the walk still runs, and says this if it fails).
    Page(Option<String>),
}

/// A page that answers with data itself (JSON, XML, a feed, plain text, Markdown) is its own route, learned without
/// the browser: fetched once over the node's own transport, asked for the way a browser asks for a page, a 2xx answer
/// that is data rather than a page is kept as a one-step route whose inputs are the url's query and the pieces of
/// its path the caller chose. A page is the browser's to walk. A refusal is said in the site's words: one answered
/// with data the browser can't change (gone, too many requests, the site's own failure) ends here; any other is
/// left to the walk, which may pass what a plain request can't, and its words go with the walk's failure.
pub fn learn_plain(url: &str, goal: &str, who: &str) -> Plain {
    let Ok(parsed) = url::Url::parse(url.trim()) else { return Plain::Page(None) };
    let Some(host) = parsed.host_str().filter(|_| matches!(parsed.scheme(), "http" | "https")) else { return Plain::Page(None) };
    // The walk says why an excluded host is never walked.
    if store::load_settings().excluded.iter().any(|e| unbrowse_learn::identity::at_or_under(host, e)) {
        return Plain::Page(None);
    }
    let Ok(mut transport) = unbrowse_learn::http::ChromeFetch::new() else { return Plain::Page(None) };
    let req = unbrowse_learn::replay::Request { method: "GET".into(), url: parsed.clone(), exchange: 0, headers: Vec::new(), body: None };
    let Ok(got) = unbrowse_learn::replay::Fetch::fetch(&mut transport, &req) else { return Plain::Page(None) };
    let body = got.response_body.clone().unwrap_or_default();
    let content_type = got.response_header("content-type").unwrap_or_default().to_string();
    let page = unbrowse_learn::page::is_html(&body) || content_type.to_ascii_lowercase().contains("html");
    let data = !page && (serde_json::from_str::<serde_json::Value>(&body).is_ok() || unbrowse_learn::answer::text_answer(&content_type, &body).is_some());
    let said = unbrowse_learn::answer::site_said(&body);
    if got.status >= 400 {
        let told = if said.is_empty() { format!("the site answered {}", got.status) } else { format!("the site answered {}: {said}", got.status) };
        // Only a session may change a 401 or a 403, and the browser holds the site's: it walks.
        return if data && !matches!(got.status, 401 | 403) { Plain::Refused(told) } else { Plain::Page(Some(format!("{told} (to a plain request for the page)"))) };
    }
    if !data || !(200..300).contains(&got.status) {
        return Plain::Page(None);
    }
    let ex = Exchange {
        method: "GET".into(),
        // The route asks for the page as it was named; redirects are followed on every call, as here.
        url: parsed,
        request_headers: Vec::new(),
        request_body: None,
        status: got.status,
        response_headers: got.response_headers.clone(),
        response_body: Some(body),
        response_mime: content_type,
        resource_type: Some("Document".into()),
        main_frame: Some(true),
    };
    if let Some(why) = unbrowse_learn::answer::not_an_answer(&ex, false) {
        return Plain::Refused(why);
    }
    let mut trace = Trace { exchanges: vec![ex], inputs: Vec::new() };
    let (in_path, _) = path_inputs(url, goal, &trace);
    let in_path = with_other_pages(url, in_path, &pages_learned_for(url, goal));
    trace.inputs = walk_inputs(url, &in_path);
    match route_of(&trace, 0, goal, url, false).and_then(|r| save_learned(r, who)) {
        Ok(route) => Plain::Route(route),
        Err(e) => Plain::Page(Some(e)),
    }
}

/// Why a walk of a page kept no route, which says what comes next. Handing the page over is right only where someone
/// on the page could get further than loading it did: an address that can't be walked, or a page the site says isn't
/// there, has nothing to click.
#[derive(Debug, Clone, PartialEq)]
pub enum Unlearned {
    /// Loading the page sends no call that answers the goal: it is driven from here. The one kind a warm browser may
    /// still answer.
    Loading,
    /// Something stood between the walk and an answer (a wall, a sign-in, a browser the site kept challenging):
    /// someone on the page may pass it.
    Hands(String),
    /// The address is never walked, whoever asks: not a page, or the owner excluded it.
    Unwalkable(String),
    /// The site answered that the page isn't there, to a browser holding the site's session.
    Gone(String),
}

impl std::fmt::Display for Unlearned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Unlearned::Loading => NEEDS_HANDS,
            Unlearned::Hands(why) | Unlearned::Unwalkable(why) | Unlearned::Gone(why) => why,
        })
    }
}

impl From<String> for Unlearned {
    fn from(why: String) -> Self {
        Unlearned::Hands(why)
    }
}

impl From<&str> for Unlearned {
    fn from(why: &str) -> Self {
        Unlearned::Hands(why.to_string())
    }
}

/// What an agent asks for: walk `url`, find the call that answers `goal`, keep it as a route. No one picks by hand.
#[cfg(test)]
pub fn learn_goal(walks: &Walks, url: &str, goal: &str) -> Result<(Route, &'static str), Unlearned> {
    learn_goal_as(walks, url, goal, "You", &no_eye, None)
}

/// The same, for agent `who`, with the walk reported to `eye` as it happens.
/// `node` opens the vault, should the walk find the site asking for a sign-in the node knows.
pub fn learn_goal_as(walks: &Walks, url: &str, goal: &str, who: &str, eye: Sink, node: Option<&crate::node::Node>) -> Result<(Route, &'static str), Unlearned> {
    let id = walk_id(url);
    eye(Eye::Started { walk: id.clone(), url: url.to_string(), goal: goal.to_string(), agent: who.to_string() });
    let mut r = pick_and_keep(walks, url, goal, who, &id, eye, node);
    // A cold browser can end its walk before the page's script asks for anything. The page is walked once more, warm,
    // before it is handed over: what it asked for may have been a moment away.
    if matches!(r, Err(Unlearned::Loading)) && unbrowse_learn::goal::only_reads(goal) && !asked_values(url, &[]).is_empty() {
        r = pick_and_keep(walks, url, goal, who, &id, eye, node);
    }
    if let Err(e) = &r {
        eye(Eye::Failed { walk: id, error: e.to_string() });
    }
    r
}

/// The calls agents rejected for `page` (`unbrowse_judge`): the target call of each route judged wrong for the page, and,
/// for a stated `goal`, of each route an agent renamed to say it does something other than that goal. A learner passes
/// them over and keeps its next pick, so a page is never learned back into a call an agent said doesn't answer it.
fn rejected_calls(page: &str, goal: Option<&str>) -> Vec<unbrowse_learn::Step> {
    let said = goal.map(unbrowse_learn::goal::words);
    store::load_routes()
        .into_iter()
        .filter(|r| r.wrong_for(page).is_some() || (r.judged.named && said.as_ref().is_some_and(|w| unbrowse_learn::goal::words(&r.what) != *w)))
        .filter_map(|r| r.graph.steps.last().cloned())
        .collect()
}

/// Whether exchange `e` is one of the rejected calls (`same_call`).
fn is_rejected(rejected: &[unbrowse_learn::Step], e: &Exchange) -> bool {
    rejected.iter().any(|s| same_call(s, &e.method, &e.url, e.request_body.as_deref()))
}

/// The value a field fixes that names which call it is: a constant, or a value seen once that reads as a name (letters,
/// no digits), which a key or a token never does.
fn naming_value(class: &unbrowse_learn::graph::Class) -> Option<&String> {
    use unbrowse_learn::graph::Class;
    match class {
        Class::Constant { value, .. } => Some(value),
        Class::Unconfirmed { value } if value.chars().any(char::is_alphabetic) && !value.chars().any(|c| c.is_ascii_digit()) => Some(value),
        _ => None,
    }
}

/// What a step's body says of which operation it is: each body key it fixes to a naming value (`naming_value`), in
/// order. Empty for a body that fixes none, and for no body: such a call is told apart by its address alone.
fn operation_of(step: &unbrowse_learn::Step) -> String {
    use unbrowse_learn::slots::Loc;
    let mut named: Vec<String> = step
        .fields
        .iter()
        .filter(|f| matches!(f.loc, Loc::Json(_) | Loc::Form(_)))
        .filter_map(|f| naming_value(&f.class).map(|v| format!("{:?}={v}", f.loc)))
        .collect();
    named.sort();
    if named.is_empty() { String::new() } else { format!(" {}", named.join("&")) }
}

/// Whether a request names the operation `step` names, where the step's template can't say it: every value the step
/// fixes at a key of the query or the body (`method=flickr.photos.search`, a JSON body's `operationName`) is the same
/// in the request, where the request sends that key. A template writes a fixed query value as a placeholder too, and an
/// API that answers every operation at one address (`POST /graphql`) tells them apart only by these. A value seen once
/// counts when it reads as a name (letters, no digits): a key or a token seen once is still free to change.
fn names_the_same_operation(step: &unbrowse_learn::Step, u: &url::Url, body: Option<&str>) -> bool {
    use unbrowse_learn::slots::Loc;
    let json: Option<serde_json::Value> = body.and_then(|b| serde_json::from_str(b).ok());
    let form: Vec<(String, String)> = body.filter(|_| json.is_none()).map(|b| url::form_urlencoded::parse(b.as_bytes()).into_owned().collect()).unwrap_or_default();
    step.fields.iter().all(|f| {
        let Some(fixed) = naming_value(&f.class) else { return true };
        let sent = match &f.loc {
            Loc::Query(k) => u.query_pairs().find(|(q, _)| q == k).map(|(_, v)| v.into_owned()),
            Loc::Form(k) => form.iter().find(|(q, _)| q == k).map(|(_, v)| v.clone()),
            Loc::Json(p) => json.as_ref().and_then(|j| j.pointer(p)).map(|v| v.as_str().map(String::from).unwrap_or_else(|| v.to_string())),
            _ => return true,
        };
        sent.is_none_or(|v| &v == fixed)
    })
}

/// Whether a request is the call `step` makes, whatever values it sends: the same method and host, the same path with
/// any piece the step fills (an input, a session value, an earlier answer's) taking any value, and every query value
/// the step fixes the same where the request sends that key. A different fixed value (`type=suggest` against
/// `type=full`) is another call; a different search is the same one.
fn same_call(step: &unbrowse_learn::Step, method: &str, u: &url::Url, body: Option<&str>) -> bool {
    let Ok(at) = url::Url::parse(&step.url.replace('{', "%7B").replace('}', "%7D")) else { return false };
    if !step.method.eq_ignore_ascii_case(method) || at.host_str() != u.host_str() {
        return false;
    }
    let pieces = |x: &url::Url| -> Vec<String> {
        x.path_segments().map(|s| s.filter(|p| !p.is_empty()).map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy().into_owned()).collect()).unwrap_or_default()
    };
    let filled = |v: &str| v.starts_with('{') && v.ends_with('}');
    let (want, got) = (pieces(&at), pieces(u));
    want.len() == got.len()
        && want.iter().zip(&got).all(|(w, g)| filled(w) || w == g)
        && at.query_pairs().all(|(k, v)| filled(&v) || u.query_pairs().find(|(gk, _)| *gk == k).is_none_or(|(_, gv)| gv == v))
        && names_the_same_operation(step, u, body)
}

/// The walk's candidates without the rejected calls.
fn pass_over(view: &mut WalkView, trace: &Trace, rejected: &[unbrowse_learn::Step]) {
    view.candidates.retain(|c| trace.exchanges.get(c.index).is_none_or(|e| !is_rejected(rejected, e)));
}

/// The choice the site asked again on this walk, if its last page is a question the owner's browsing answered.
fn choice_asked(trace: &Trace, site: &str) -> Option<unbrowse_learn::setup::Setup> {
    let page = trace.exchanges.iter().rfind(|e| e.is_main_document() && e.status < 400)?;
    let read = unbrowse_learn::page::read(page.response_body.as_deref()?, &page.url);
    crate::setups::load(site).into_iter().find(|s| s.asked_by(&read))
}

/// The sign-in the node knows for `site`, when the walk of `url` was sent to the page it starts on.
fn sign_in_asked(trace: &Trace, url: &str, site: &str) -> Option<unbrowse_learn::setup::Setup> {
    let landed = trace.exchanges.iter().rfind(|e| e.is_main_document() && (200..300).contains(&e.status))?;
    let same = |a: &url::Url, b: &url::Url| a.host_str() == b.host_str() && a.path().trim_end_matches('/') == b.path().trim_end_matches('/');
    if url::Url::parse(url).ok().is_some_and(|asked| same(&asked, &landed.url)) {
        return None;
    }
    crate::setups::load(site).into_iter().find(|s| s.kind == unbrowse_learn::setup::Kind::SignIn && url::Url::parse(&s.page).ok().is_some_and(|p| same(&p, &landed.url)))
}

fn pick_and_keep(walks: &Walks, url: &str, goal: &str, who: &str, id: &str, eye: Sink, node: Option<&crate::node::Node>) -> Result<(Route, &'static str), Unlearned> {
    if let Some(why) = unwalkable(url, &store::load_settings().excluded) {
        return Err(Unlearned::Unwalkable(why));
    }
    let mut view = walk_as(walks, url, id, who, eye)?;
    if by_loading(goal).is_err() {
        return Err(Unlearned::Loading);
    }
    // The site asked what the owner's browsing already answered once: a question, or the sign-in its page was sent to.
    // It is answered the same way, in the browser the walk then runs in, so the walk reads what that leads to.
    let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    let site = site_of(&host);
    let asked = {
        let guard = walks.0.locked();
        guard.get(&view.walk).and_then(|w| choice_asked(&w.trace, &site).or_else(|| node.and_then(|_| sign_in_asked(&w.trace, url, &site))))
    };
    if let Some(setup) = asked {
        let done = crate::setups::run(&setup, &site, who, node);
        let again = done.is_ok().then(|| walk_as(walks, url, id, who, eye));
        crate::browse::heal_done(&site);
        if let Some(again) = again {
            view = again?;
            // Walked again, the site no longer asks: that took, as a call that passes would say.
            let guard = walks.0.locked();
            let asks = guard.get(&view.walk).is_none_or(|w| choice_asked(&w.trace, &site).is_some() || node.is_some() && sign_in_asked(&w.trace, url, &site).is_some());
            drop(guard);
            if !asks {
                crate::setups::took(&site);
            }
        }
    }
    let guard = walks.0.locked();
    let trace = &guard.get(&view.walk).ok_or("the walk vanished")?.trace;
    if let Some(why) = page_unreached(trace, url) {
        return Err(why);
    }
    // A call an agent rejected for this page, or renamed as something else, is no candidate (`rejected_calls`).
    let rejected = rejected_calls(url, Some(goal));
    pass_over(&mut view, trace, &rejected);
    let (in_path, inputs_by) = path_inputs(url, goal, trace);
    let in_path = with_other_pages(url, in_path, &pages_learned_for(url, goal));
    let query_values = asked_values(url, &in_path);
    let scores = rule_scores(trace, &view, goal, &query_values, &[]);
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
    // Whoever picks, the pick is kept only when its answer answers the goal (`fails_goal`).
    let shown = page_shown(&trace.exchanges, url, &[]);
    let passes = |i: usize| {
        !is_rejected(&rejected, &trace.exchanges[i])
            && !(trace.exchanges[i].is_main_document() && its_data_failed(trace, i))
            && fails_goal(&trace.exchanges[i], goal, url, &query_values, &landed(trace), trace).is_none()
            && shows_nothing(&trace.exchanges[i], &shown, &view.site, &query_values).is_none()
    };
    let (index, by, reasons) = match model_pick(trace, &view, goal, &query_values).filter(|&i| passes(i)) {
        Some(i) => (i, "the decision model", vec!["the decision model was confident it answers the goal".to_string()]),
        None => match rule_pick(trace, &view, goal, &query_values, scores) {
            Ok((i, reasons)) => (i, "the rule", reasons),
            // No call answers, but a page the agent opened that serves the answer in its own content is the answer
            // itself: for a server-rendered page the route is just the GET that returns the HTML.
            Err(_) => match document_answer(trace).filter(|&i| passes(i)) {
                Some(i) => (i, "the page itself", vec!["the page the agent opened serves the answer in its own content; no call is needed".to_string()]),
                None => return Err(Unlearned::Loading),
            },
        },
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
    try_the_page_later(&route);
    Ok((route, by))
}

/// Whether loading a page can do `goal`. A walk only loads the page, and loading changes nothing, so a goal that opens
/// by asking for a change (`goal::opens_with_a_change`: submit the order, register, log in) is done by a step taken on
/// the page, never by a call it sent by itself: its form page, or a call it fetched as it loaded, is no answer, and
/// keeping one would answer the change with a read from then on.
fn by_loading(goal: &str) -> Result<(), String> {
    match unbrowse_learn::goal::opens_with_a_change(goal) {
        true => Err(NEEDS_HANDS.into()),
        false => Ok(()),
    }
}

/// Why a walk kept no route: the page has to be driven.
const NEEDS_HANDS: &str = "loading the page sends no call that answers the goal: it needs clicks or typing";

/// How many tries of a route's page may fail before the node stops: each runs a browser, and a site that refuses an empty
/// profile would refuse it every time.
const PAGE_TRIES: u8 = 3;

/// How long after a try that read nothing the next may run, however often the route is called.
const PAGE_TRY_GAP: u64 = 6 * 3600;

/// Whether `route`'s page may be tried at `now`.
fn page_try_due(route: &Route, now: u64) -> bool {
    !route.write && !route.tried_page && route.socket.is_none() && route.fetched.is_none() && route.page_tries.failed < PAGE_TRIES && now >= route.page_tries.at.saturating_add(PAGE_TRY_GAP)
}

/// What a try of the page leaves on the route, which reads it (`trace`) or doesn't. What didn't read the page says nothing
/// of what it offers, so the route stays to be tried again, until `PAGE_TRIES` have failed.
fn page_tried(route: &mut Route, trace: Option<&Trace>, now: u64) {
    match trace {
        Some(t) => {
            route.tried_page = true;
            what_the_page_took(route, t);
        }
        None => {
            route.page_tries.failed = route.page_tries.failed.saturating_add(1);
            route.page_tries.at = now;
            route.tried_page = route.page_tries.failed >= PAGE_TRIES;
        }
    }
}

/// Tries the route's page in the background, so the reply isn't held for it: the next call has what it found.
fn try_the_page_later(route: &Route) {
    if !cfg!(test) && page_try_due(route, store::now()) {
        let id = route.id.clone();
        std::thread::spawn(move || try_the_page(&id));
    }
}

/// A call of `route` passed: a route in use whose page a try didn't read is worth trying again, within the same bounds. A
/// route no try has come up for yet (one from before tries) isn't: nothing failed, and a passed call is no reason to
/// start browsers for every old route at once.
pub(crate) fn try_the_page_again(route: &Route) {
    if route.page_tries.at > 0 {
        try_the_page_later(route);
    }
}

/// Finds what the route's page offers by trying it: its filters and sort, one at a time, and its next page. A click on a
/// page can change what an account holds, so this runs in a new, empty profile, thrown away after: nothing in it is signed
/// in, whatever the page does. A site that won't answer an empty profile simply shows nothing here.
fn try_the_page(id: &str) {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let Ok(_one) = ONE_AT_A_TIME.try_lock() else {
        // Another route's try has the one place: this one's comes up again on a call that passes.
        let _ = store::update_route(id, |r| r.page_tries.at = store::now());
        return;
    };
    let settings = store::load_settings();
    let Some(route) = store::load_route(id).filter(|r| !settings.paused && store::excluded_host(r, &settings.excluded).is_none()) else { return };
    let Some(host) = url::Url::parse(&route.root).ok().and_then(|u| u.host_str().map(String::from)) else { return };
    crate::browsers::apply();
    let dir = std::env::temp_dir().join("unbrowse-node-tries").join(id);
    let _ = std::fs::remove_dir_all(&dir);
    let session = format!("try_{id}");
    let mut mint = BrowserMint {
        try_controls: true,
        browser: crate::browse::step_program().unwrap_or_else(|| "in-process".into()),
        session: session.clone(),
        capture_dir: dir.clone(),
        profile: Some(dir.join("profile").to_string_lossy().into_owned()),
        _host: host,
        user_agent: None,
        cdp_endpoint: None,
        frames: None,
        seed: Vec::new(),
    };
    let walked = url::Url::parse(&route.root).ok().map(|u| mint.mint(&u));
    let trace = walked.filter(Result::is_ok).and_then(|_| trace_from_walk(&dir, &session));
    let _ = std::fs::remove_dir_all(&dir);
    let found = store::update_route(id, |r| page_tried(r, trace.as_ref(), store::now()));
    if let (Ok(Some(r)), true) = (found, trace.is_some()) {
        eprintln!("   [try] {}: takes {}", r.what, r.inputs.iter().filter(|i| i.optional).map(|i| i.name.as_str()).collect::<Vec<_>>().join(", "));
    }
}

/// Takes in what the page's own calls did when its controls were tried (`trace`): the values the route's target sent
/// differently, read as any repeats are (`paging::read`). A value the route holds another way (one from an earlier
/// answer, the session's) stays what it is, and nothing is taken from a call the route doesn't make.
fn what_the_page_took(route: &mut Route, trace: &Trace) {
    use unbrowse_learn::{controls::Choice, paging::Reading, Class};
    let Some(step) = route.graph.steps.last_mut() else { return };
    let Ok(at) = url::Url::parse(&step.url.replace('{', "%7B").replace('}', "%7D")) else { return };
    // A repeat is the route's own call made again: at its address, sending every key its query sends, and the same
    // name wherever its body names the operation (a GraphQL `operationName`), as `same_operation` reads two calls. The
    // page at that address (`/tag/airpods/?q=` beside its `?ajax=true&q=` data call) is another call, and read as the
    // first of them it would turn the data call's own keys into options nobody sends.
    let sends_its_keys = |e: &Exchange| at.query_pairs().all(|(k, _)| e.url.query_pairs().any(|(q, _)| q == k));
    let a_name = |v: &str| v.chars().any(char::is_alphabetic) && !v.chars().any(|c| c.is_ascii_digit());
    let same_operation = |e: &Exchange| {
        let body: Option<serde_json::Value> = e.request_body.as_deref().and_then(|b| serde_json::from_str(b).ok());
        step.fields.iter().all(|f| match (&f.loc, &f.class) {
            (unbrowse_learn::Loc::Json(p), Class::Constant { value, .. } | Class::Unconfirmed { value }) if a_name(value) => {
                body.as_ref().and_then(|b| b.pointer(p)).and_then(|v| v.as_str()).is_none_or(|v| v == value)
            }
            _ => true,
        })
    };
    // Its address with each piece the route fills (`{path[1]}`, the search) taking whatever the page sent there.
    let pieces = |u: &url::Url| -> Vec<String> { u.path_segments().map(|s| s.map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy().into_owned()).collect()).unwrap_or_default() };
    let want = pieces(&at);
    let at_its_address = |e: &Exchange| {
        let got = pieces(&e.url);
        e.url.host_str() == at.host_str() && got.len() == want.len() && want.iter().zip(&got).all(|(w, g)| (w.starts_with('{') && w.ends_with('}')) || w == g)
    };
    let repeats: Vec<&Exchange> = trace
        .exchanges
        .iter()
        .filter(|e| e.method == step.method && at_its_address(e))
        .filter(|e| (200..300).contains(&e.status) && sends_its_keys(e) && same_operation(e))
        .collect();
    let Some((first, rest)) = repeats.split_first() else { return };
    let asked: Vec<&str> = route.inputs.iter().filter(|i| !i.optional).filter_map(|i| i.default.as_deref()).filter(|v| !unbrowse_learn::slots::bound_by_key(v)).collect();
    let taken = |r: &Reading, loc: &unbrowse_learn::Loc, name: &str| {
        let open = step.fields.iter().find(|f| f.loc == *loc).is_none_or(|f| matches!(f.class, Class::Constant { .. } | Class::Unconfirmed { .. } | Class::Input { optional: true, .. }));
        let free = !route.inputs.iter().any(|i| i.name == name && !i.optional);
        (open && free).then(|| r.clone())
    };
    let readings: Vec<Reading> = unbrowse_learn::paging::read(first, rest, &asked)
        .iter()
        .filter_map(|r| match r {
            Reading::Paging { loc, paging, .. } => taken(r, loc, paging.input()),
            Reading::Choice { loc, name, .. } => taken(r, loc, name),
            Reading::Pinned { .. } => None,
        })
        .collect();
    readings.iter().for_each(|r| unbrowse_learn::paging::apply(step, r));
    let kept = std::mem::take(&mut route.inputs);
    let Some(fresh) = Route::from_graph(route.id.clone(), route.what.clone(), route.root.clone(), route.graph.clone()) else {
        route.inputs = kept;
        return;
    };
    route.inputs = fresh.inputs;
    for i in &mut route.inputs {
        let had = kept.iter().find(|k| k.name == i.name);
        i.options = had.map(|k| k.options.clone()).unwrap_or_default();
        i.default = i.default.take().or(had.and_then(|k| k.default.clone()));
    }
    for r in readings {
        match r {
            Reading::Paging { paging, .. } => route.paging = route.paging.take().or(Some(paging)),
            Reading::Choice { name, values, .. } => {
                if let Some(i) = route.inputs.iter_mut().find(|i| i.name == name) {
                    for value in values {
                        if !i.options.iter().any(|c| c.value == value) {
                            i.options.push(Choice { value, label: None });
                        }
                    }
                }
            }
            Reading::Pinned { .. } => {}
        }
    }
}

/// Reads what the site's browsing shows it needs done (`setups::note`), apart from any learning.
pub fn note_setups(site: &str) {
    let site = site_of(site);
    let _ = from_log(&site, Marks::read(&site).at, |session| {
        crate::setups::note(&site, session);
        Ok(())
    });
}

/// Learns as the agent browses, with nobody asking: run after every command in the node's browser. A call that
/// sent what was typed is learned as soon as it lands. When the agent leaves a page (`until`: the moment it opened
/// the next one, or closed the browser), the flow ends: a page that was only read is learned from the call that
/// answered with the page's own inputs, or that answers the goal the agent gave for it, and typing that left by no recorded call is noted. What the node already
/// knows isn't learned twice. One at a time; a learn already running leaves this one to the next command. With the
/// route comes the time the call it was learned from went out, so the node can tell whose step set it off.
pub fn learn_auto(site: &str, session: &str, until: Option<f64>, who: &str, eye: Sink) -> Option<(Route, f64)> {
    learn_with(site, session, until, who, eye, false)
}

/// Learns what the command just done sent, for the command's own reply: it waits its turn behind a learn already
/// running (a few seconds at most) instead of leaving it to the next one.
pub fn learn_now(site: &str, session: &str, who: &str, eye: Sink) -> Option<(Route, f64)> {
    learn_with(site, session, None, who, eye, true)
}

fn learn_with(site: &str, browsing: &str, until: Option<f64>, who: &str, eye: Sink, patient: bool) -> Option<(Route, f64)> {
    static RUNNING: Mutex<()> = Mutex::new(());
    let since = std::time::Instant::now();
    let _one = loop {
        match RUNNING.try_lock() {
            Ok(one) => break one,
            // A learn that failed partway holds nothing the next one needs: the lock only keeps them one at a time.
            Err(std::sync::TryLockError::Poisoned(p)) => break p.into_inner(),
            Err(_) if patient && since.elapsed() < std::time::Duration::from_secs(5) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(_) => {
                eprintln!("   [learn] {site}: another learn is running; this one is skipped");
                return None;
            }
        }
    };
    // Goals are kept under the site as the browsing named it.
    let goal = crate::browse::goal_of(site, browsing);
    let site = site_of(site);
    let marks = Marks::read(&site);
    let flow = marks.flow.max(flow_of(&site, browsing));
    let id = walk_id(&site);
    // The page the browsing is on, when the part of the log read starts after it was opened: kept beside the log.
    let known_page = std::fs::read_to_string(crate::browse::page_file(&site)).ok().filter(|p| !p.trim().is_empty());
    let outcome = from_log(&site, marks.at, |session| {
        crate::setups::note(&site, session);
        // Only this session's steps are its flow: the same browser may be serving another's (`browse::acting_at`).
        let own = session.only(|t| crate::browse::acting_at(&site, t).is_none_or(|w| w == browsing));
        learn_from_session(&own, &site, goal.as_deref(), flow, marks.sent, until.unwrap_or(f64::INFINITY), &id, &|_| {}, known_page.as_deref())
    });
    eprintln!("   [learn] {site} until={until:?}: {}", match &outcome { Ok(Outcome::Route { by, .. }) => format!("route by {by}"), Ok(Outcome::Unsent(w)) => format!("unsent: {w}"), Ok(Outcome::Nothing(w)) => format!("nothing: {w}"), Err(e) => format!("err: {e}") });
    let learned = match outcome {
        Ok(Outcome::Route { route, .. }) if goal.as_deref().is_some_and(unbrowse_learn::goal::opens_with_a_read) && route.write => None,
        // A page only read is kept when what answered it is plain: the call that carries the page's own inputs, or
        // the one the agent's stated goal for the page picks.
        Ok(Outcome::Route { route, by, at, carries_page, notes, secrets }) if by == "what was typed" || (until.is_some() && (carries_page || goal.is_some())) => {
            // A value the walk shows the site only checks leaves the record, now that it is known to be one.
            for value in &secrets {
                if let Err(why) = crate::browse::forget(&site, value) {
                    eprintln!("   [learn] {site}: a value the site only checks may still be in its walk record: {why}");
                }
            }
            let kept = match known(&route) {
                Some(old) => {
                    refresh_jar(&old.site, &site);
                    store::log_activity(&Activity {
                        at: store::now(),
                        who: who.to_string(),
                        site: old.site.clone(),
                        what: format!("Already knows {}", old.what),
                        kind: "learn".into(),
                        result: "skipped".into(),
                        ms: None,
                        unb: None,
                        tx: None,
                        note: None,
                    });
                    Some(old)
                }
                None => {
                    eye(Eye::Started { walk: id.clone(), url: site.clone(), goal: route.what.clone(), agent: who.to_string() });
                    let kept = keep_browsed(route, &site, who, &id, eye).ok();
                    // What the browser saw leave by no call it could record is the owner's to know: the route
                    // may not carry all of it.
                    if let (Some(r), false) = (&kept, notes.is_empty()) {
                        store::log_activity(&Activity {
                            at: store::now(),
                            who: who.to_string(),
                            site: r.site.clone(),
                            what: format!("Learned {}, with something it can't send", r.what),
                            kind: "learn".into(),
                            result: "done".into(),
                            ms: None,
                            unb: None,
                            tx: None,
                            note: Some(notes.join(" ")),
                        });
                    }
                    kept
                }
            };
            if by == "what was typed" {
                Marks { sent: at, ..marks }.write(&site);
            }
            kept.map(|r| (r, at))
        }
        Ok(Outcome::Unsent(why)) if until.is_some() => {
            store::log_activity(&Activity {
                at: store::now(),
                who: who.to_string(),
                site: site.clone(),
                what: "Nothing to learn from that page".into(),
                kind: "learn".into(),
                result: "skipped".into(),
                ms: None,
                unb: None,
                tx: None,
                note: Some(why),
            });
            None
        }
        _ => None,
    };
    learned
}

/// Whether a value typed at `after` is one the site only checks: a password, a code, a card's security number. Its
/// field's label says nothing the learner can rely on (sites word it every way, in every language), but the walk
/// does: a site says back what it was given to use (the search it ran, the message it posted, the price it set), in
/// the answer to the call that sent it or on the socket after, and never what it was given to check. A value nothing
/// says back whole is kept secret, so no default of it is kept; a field the page itself marks secret already is.
fn kept_secret(session: &unbrowse_learn::session::Session, value: &str, after: f64, until: f64) -> bool {
    use unbrowse_learn::trace::carries_whole;
    let sent_and_answered = (0..session.trace.exchanges.len()).any(|i| {
        let (e, t) = (&session.trace.exchanges[i], session.time_of(i));
        t >= after && t <= until && carries(e, &[value.to_string()]) && e.response_body.as_deref().is_some_and(|b| carries_whole(b, value))
    });
    let framed = session.sockets.iter().any(|f| f.kind == "received" && f.t >= after && f.t <= until && f.data.as_deref().is_some_and(|d| carries_whole(d, value)));
    !sent_and_answered && !framed
}

/// Routes that match an agent's words, best first (`rank`): by what they do, their site, their path and the fields their
/// answer holds. No words lists them all.
pub fn search(query: &str) -> Vec<Route> {
    rank::ranked(query, store::load_routes(), doc_of)
}

/// What a route is found by: what it does, its site and its path, and the names of the fields its recorded answer holds.
pub fn doc_of(r: &Route) -> rank::Doc {
    fn keys(v: &serde_json::Value, out: &mut Vec<String>) {
        match v {
            serde_json::Value::Object(m) => m.iter().for_each(|(k, v)| {
                out.push(k.clone());
                keys(v, out)
            }),
            serde_json::Value::Array(items) => items.iter().for_each(|v| keys(v, out)),
            _ => {}
        }
    }
    let mut fields = Vec::new();
    if let Some(shape) = r.graph.steps.last().and_then(|s| s.response_shape.as_ref()) {
        keys(shape, &mut fields);
    }
    rank::Doc::new(&format!("{} {} {}", r.what, r.site, r.path), fields)
}

#[cfg(test)]
mod tests;
