//! Walking a page: the node's browser opens it once with capture on, and the walk's own calls are read back as the
//! candidates a route can be kept from.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha3::{Digest, Keccak256};
use unbrowse_learn::mint::{BrowserMint, Mint};
use unbrowse_learn::trace::{carries_text, Exchange, Trace};
use unbrowse_learn::identity::site_of;
use unbrowse_learn::walk::trace_from_walk;

use crate::store::{self, Activity};
use crate::sync::Locked;

use super::*;

/// What kind of thing a response is, by where it came in the walk, its type and what it did: the window colours the
/// stream with it. A gate is the walk's door; noise reported the page or answered with nothing, the same calls the
/// rule never picks.
pub(super) fn sort_of(gate: bool, mime: &str, status: u16, reports: bool) -> &'static str {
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
pub(super) fn follow(path: &Path, walk: &str, site: &str, page: Option<&str>, done: &AtomicBool, eye: Sink) {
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
                                        door = !unbrowse_learn::identity::same_site(&host, site) || unbrowse_learn::trace::REFUSED.contains(&status);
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

pub(super) fn walk_id(url: &str) -> String {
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
    if excluded.iter().any(|e| unbrowse_learn::identity::at_or_under(&host, e)) {
        return Err(format!("{host} is excluded from mapping in Settings"));
    }
    let id = id.to_string();
    let capture_dir = std::env::temp_dir().join("unbrowse-node-walks");
    let _ = std::fs::create_dir_all(&capture_dir);
    let session = format!("learn_{id}");
    // The site's profile opens in one browser at a time: a walk works in a browser already running in it, in a tab of
    // its own, else waits for another walk launched in it to end before launching its own.
    let profile = store::home().join("profiles").join(&host);
    let mut cdp_endpoint = std::env::var("UNBROWSE_CDP").ok().or_else(|| crate::web::browse::browser_in(&host, &profile));
    let _profile = cdp_endpoint.is_none().then(|| crate::web::browse::hold_profile(&profile));
    if _profile.is_some() {
        cdp_endpoint = crate::web::browse::browser_in(&host, &profile);
    }
    let mut mint = BrowserMint {
        // The walk runs in process; a step it falls back to the program for runs the node's own.
        browser: crate::web::browse::step_program().unwrap_or_else(|| "in-process".into()),
        session: session.clone(),
        capture_dir: capture_dir.clone(),
        profile: Some(profile.to_string_lossy().into_owned()),
        _host: host.clone(),
        user_agent: None,
        cdp_endpoint,
        frames: None,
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
    .map_err(|e| format!("the walk failed: {e:?}"))?;
    if !jar.cookies.is_empty() {
        // The jar holds the walk's session: its cookies and the tokens its calls carried in headers.
        let held: std::collections::BTreeMap<&String, &String> = jar.cookies.iter().chain(jar.tokens.iter()).collect();
        store::keep_json(&store::home().join("jars").join(format!("{host}.json")), &unbrowse_files::JAR, &held);
    }
    let trace = trace_from_walk(&capture_dir, &session).ok_or("the walk recorded nothing")?;
    let site = site_of(&host);
    let view = view_of(&id, url, &site, &trace, jar.cookies.len());
    store::log_activity(&Activity::new(who.to_string(), host, format!("Walked {url}"), "learn", "done")
        .note(format!("{} of the site's calls seen", view.candidates.len())));
    walks.0.locked().insert(id.clone(), Walk { url: url.to_string(), trace });
    Ok(view)
}

pub(super) fn view_of(id: &str, url: &str, site: &str, trace: &Trace, cookies: usize) -> WalkView {
    let gates = trace.gates(site);
    let door = trace.door(site);
    let mut candidates = trace
        .exchanges
        .iter()
        .enumerate()
        .filter(|(i, e)| !door.contains(i) && is_candidate(e, site))
        .map(|(index, e)| candidate(index, e))
        .collect::<Vec<Candidate>>();
    candidates.sort_by_key(|c| (!unbrowse_learn::identity::same_site(&c.host, site), std::cmp::Reverse(c.bytes)));
    WalkView { walk: id.to_string(), url: url.to_string(), site: site.to_string(), exchanges: trace.exchanges.len(), cookies, gates, candidates }
}

/// What a call answers with as data: a page's is the state embedded in it, never its markup and scripts (an app
/// shell is hundreds of KB of HTML that holds nothing the page shows).
pub(super) fn answer_of(e: &Exchange) -> std::borrow::Cow<'_, str> {
    let body = e.response_body.as_deref().unwrap_or_default();
    if e.resource_type.as_deref() == Some("Document") || e.response_mime.contains("html") {
        return unbrowse_learn::trace::embedded_json(body).map(Into::into).unwrap_or_default();
    }
    body.into()
}

pub(super) fn candidate(index: usize, e: &Exchange) -> Candidate {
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
pub(super) fn carries(e: &Exchange, typed: &[String]) -> bool {
    let body = e.request_body.as_deref().unwrap_or_default();
    typed.iter().any(|t| carries_text(e.url.as_str(), t) || carries_text(body, t))
}

/// A third-party, empty-answer POST at its root reports an event rather than
/// supplying data for the page. This also catches opaque text bodies that the
/// JSON telemetry detector cannot parse.
pub(super) fn empty_third_party_event(e: &Exchange, site: &str) -> bool {
    e.method == "POST"
        && e.url.path() == "/"
        && !unbrowse_learn::identity::same_site(e.url.host_str().unwrap_or_default(), site)
        && e.response_mime.starts_with("text/plain")
        && e.response_body.as_deref().is_none_or(|b| b.trim().is_empty())
}

pub(super) fn reports_an_event(e: &Exchange, site: &str) -> bool {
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
pub(super) fn is_candidate(e: &Exchange, site: &str) -> bool {
    let host = e.url.host_str().unwrap_or_default();
    // A refusal, a redirect, nothing, or an error said in the site's words answers nothing (`answer::not_an_answer`).
    if e.is_asset() || unbrowse_learn::answer::not_an_answer(e, false).is_some() {
        return false;
    }
    let html = e.resource_type.as_deref() == Some("Document") || e.response_mime.contains("html");
    let document = html && unbrowse_learn::identity::same_site(host, site);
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
    let json = e.response_mime.contains("json") || e.response_body.as_deref().is_some_and(|b| b.trim_start().starts_with(['{', '[']));
    document || (json && e.response_body.as_ref().is_some_and(|b| b.len() > 64))
}
