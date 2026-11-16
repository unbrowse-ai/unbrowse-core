//! Every served request of a route as a sighting, by shape: the route's evidence, kept beside it so that what a call
//! met can be read back from the files (`docs/REBUILD.md` §5, "a sighting as shapes"). A warm call, and a confirming
//! browse with the route called beside it, each add a line to `sightings/<route>.jsonl` in the node's home: what was
//! asked, what the browser's walk sent for the route's call, how each answer held its records, which of the walk's
//! calls the route was held against and why, and how long after the site's last page load the call was made, and for
//! which value. Never a value: each one is its shape (`Shape::of`) and a mark, a digest under a key only this node
//! holds, so that two sightings can be read as the same value or another without either being kept. The node's own:
//! the folder is private, and a route that is shared carries none of it. Bounded: the latest [`KEPT`] lines a route.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use unbrowse_learn::trace::{Exchange, Trace};
use unbrowse_learn::route::body::{Chars, Shape};

/// How many sightings a route keeps: the latest.
pub const KEPT: usize = 64;

/// One served request of a route.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sighting {
    pub at_ms: u64,
    pub how: How,
    /// The caller's values, by input name.
    pub asked: Vec<Seen>,
    /// The browser's walk's own request of the route's call, each part (a confirming browse only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sent: Vec<Seen>,
    /// How the route's answer held its records; None where its call failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<Held>,
    /// How the browser's walk's answer to the call held its records (a confirming browse only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub walked: Option<Held>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compared: Option<Compared>,
    pub ok: bool,
    pub ms: u64,
    pub rung: u8,
    /// The site's last page load in a browser of this node before the call, where there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_load: Option<SinceLoad>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    /// The route called for the agent's ask.
    Call,
    /// The agent's ask served by the browser, the route called beside it and compared.
    Confirm,
}

/// One value, by where it was and what it looked like: never what it was.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    /// `query:<key>`, `header:<name>`, `cookie:<name>`, `input:<name>`.
    pub at: String,
    pub len: usize,
    pub of: Chars,
    /// The value's mark: the same value has the same mark on every sighting of this node, and no other does.
    pub mark: String,
}

/// How an answer held its records.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub bytes: usize,
    /// Where the route's records were seen (`Heard::records_at`), and how many this answer holds there; None where
    /// the route has no such place yet, or the answer lacks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub records_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub records: Option<usize>,
    /// How many of its own lines the answer said, as compared (`said_lines`).
    pub lines: usize,
    /// Those lines by mark (`marks_of`), never their text: what a later call is held against to say whether it is
    /// this answer again (`confirm::by_its_call`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<String>,
}

/// What a confirming browse held the route's answer against.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compared {
    /// The walk's request it was held against, and how many of the walk's requests were the route's call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<usize>,
    pub calls: usize,
    /// How many query keys that request sent which the route leaves empty: why it was chosen over the others.
    pub left_out: usize,
    /// Lines each answer said, and how many both said.
    pub ours: usize,
    pub theirs: usize,
    pub shared: usize,
    /// The verdict, as the log says it.
    pub verdict: String,
}

/// The site's last page load before the call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SinceLoad {
    pub ago_ms: u64,
    /// Whether that page was loaded for the value this call asks: each value asked was one the page's address held.
    pub same_value: bool,
}

/// The node's key for marks, made once and kept private in the sightings folder.
fn key() -> Vec<u8> {
    static KEY: Mutex<Option<Vec<u8>>> = Mutex::new(None);
    let mut held = KEY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = held.as_ref() {
        return k.clone();
    }
    let path = folder().join("key");
    let k = std::fs::read(&path).ok().filter(|k| k.len() == 32).unwrap_or_else(|| {
        let mut k = vec![0u8; 32];
        let _ = getrandom::fill(&mut k);
        let _ = unbrowse_files::private::dir_at(&folder());
        let _ = unbrowse_files::private::write(&path, &k);
        k
    });
    *held = Some(k.clone());
    k
}

/// A value's mark: the first 12 hex of SHA-256 over the node's key and the value.
pub fn mark(value: &str) -> String {
    mark_with(&key(), value)
}

fn mark_with(key: &[u8], value: &str) -> String {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    h.update(key);
    h.update([0u8]);
    h.update(value.as_bytes());
    hex::encode(&h.finalize()[..6])
}

pub fn seen(at: String, value: &str) -> Seen {
    let Shape { len, of } = Shape::of(value);
    Seen { at, len, of, mark: mark(value) }
}

/// Each part of a request: its query values, its headers but the cookie header, and its cookies by name.
pub fn parts(e: &Exchange) -> Vec<Seen> {
    let mut out: Vec<Seen> = e.url.query_pairs().map(|(k, v)| seen(format!("query:{k}"), &v)).collect();
    for (name, value) in &e.request_headers {
        let name = name.to_ascii_lowercase();
        if name != "cookie" && !name.starts_with(':') {
            out.push(seen(format!("header:{name}"), value));
        }
    }
    out.extend(e.cookies().into_iter().map(|(k, v)| seen(format!("cookie:{k}"), &v)));
    out
}

/// The caller's values, by input name, secrets left out.
pub fn asked(route: &crate::store::Route, given: &HashMap<String, String>) -> Vec<Seen> {
    let mut out: Vec<Seen> = route.inputs.iter().filter(|i| !i.secret).filter_map(|i| given.get(&i.name).or(i.default.as_ref()).map(|v| seen(format!("input:{}", i.name), v))).collect();
    out.sort_by(|a, b| a.at.cmp(&b.at));
    out
}

/// How `data`, an answer of `route`, held its records.
pub fn held(route: &crate::store::Route, data: &serde_json::Value) -> Held {
    let place = route.heard.records_at.clone();
    let records = place.as_deref().and_then(|p| super::confirm::count_at(data, p));
    Held { bytes: data.to_string().len(), records_at: place, records, lines: super::confirm::lines_of(data), marks: marks_of(data) }
}

/// How many of an answer's lines a sighting keeps by mark: enough for a page of records, bounded.
pub const MARKS: usize = 256;

/// An answer's own lines (`confirm::lines_said`) by mark, sorted, the first [`MARKS`].
pub fn marks_of(data: &serde_json::Value) -> Vec<String> {
    let mut out: Vec<String> = super::confirm::lines_said(data).iter().map(|l| mark(l)).collect();
    out.sort();
    out.dedup();
    out.truncate(MARKS);
    out
}

/// The marks of the answer the route's first sighting held: its latest call that answered for the values it was
/// learned on. None where no such call was kept.
pub fn first_answer(route: &crate::store::Route) -> Option<Vec<String>> {
    first_answer_in(&folder(), route)
}

fn first_answer_in(dir: &std::path::Path, route: &crate::store::Route) -> Option<Vec<String>> {
    let own = asked(route, &HashMap::new());
    let path = dir.join(format!("{}.jsonl", route.id.replace(['/', '\\', '.'], "_")));
    let text = std::fs::read_to_string(path).ok()?;
    text.lines().rev().filter_map(|l| serde_json::from_str::<Sighting>(l).ok()).find(|s| s.ok && s.asked == own && s.answer.as_ref().is_some_and(|a| !a.marks.is_empty())).and_then(|s| s.answer).map(|a| a.marks)
}

/// Each site's last page load in a browser of this node: when, and the marks of the values its address held.
static LOADS: Mutex<Vec<(String, u64, Vec<String>)>> = Mutex::new(Vec::new());

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn site_of(u: &url::Url) -> String {
    u.host_str().unwrap_or_default().trim_start_matches("www.").to_string()
}

/// A page of `url` was loaded in the browser now: the values its address held are its path's pieces and its query's
/// values, by mark.
pub fn page_loaded(url: &str) {
    let Ok(u) = url::Url::parse(url) else { return };
    let mut values: Vec<String> = u.query_pairs().map(|(_, v)| mark(&v)).collect();
    values.extend(u.path_segments().into_iter().flatten().filter(|p| !p.is_empty()).map(|p| mark(&percent_encoding::percent_decode_str(p).decode_utf8_lossy())));
    let mut loads = LOADS.lock().unwrap_or_else(|e| e.into_inner());
    let site = site_of(&u);
    loads.retain(|(s, _, _)| *s != site);
    loads.push((site, now_ms(), values));
}

/// How long before now the site of `root` was last loaded, and whether for the values `asked` marks.
pub fn since_load(root: &str, asked: &[Seen]) -> Option<SinceLoad> {
    let site = url::Url::parse(root).ok().map(|u| site_of(&u))?;
    let loads = LOADS.lock().unwrap_or_else(|e| e.into_inner());
    let (_, at, values) = loads.iter().find(|(s, _, _)| *s == site)?;
    let same_value = !asked.is_empty() && asked.iter().all(|a| values.contains(&a.mark));
    Some(SinceLoad { ago_ms: now_ms().saturating_sub(*at), same_value })
}

fn folder() -> std::path::PathBuf {
    crate::store::home().join("sightings")
}

/// Adds `s` to the route's sightings, keeping the latest [`KEPT`]. A line that can't be written costs the call nothing.
pub fn keep(route: &str, s: &Sighting) {
    keep_in(&folder(), route, s);
}

fn keep_in(dir: &std::path::Path, route: &str, s: &Sighting) {
    let _ = unbrowse_files::private::dir_at(dir);
    let path = dir.join(format!("{}.jsonl", route.replace(['/', '\\', '.'], "_")));
    let Ok(line) = serde_json::to_string(s) else { return };
    let mut lines: Vec<String> = std::fs::read_to_string(&path).map(|t| t.lines().map(str::to_string).collect()).unwrap_or_default();
    lines.push(line);
    let from = lines.len().saturating_sub(KEPT);
    let _ = unbrowse_files::private::write(&path, format!("{}\n", lines[from..].join("\n")).as_bytes());
}

/// The route's sightings in `dir`, oldest first.
#[cfg(test)]
fn of_route_in(dir: &std::path::Path, route: &str) -> Vec<Sighting> {
    let path = dir.join(format!("{}.jsonl", route.replace(['/', '\\', '.'], "_")));
    std::fs::read_to_string(path).map(|t| t.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()).unwrap_or_default()
}

/// A warm call of `route` for `given`, answered `data` (None: it failed).
pub fn called(route: &crate::store::Route, given: &HashMap<String, String>, data: Option<&serde_json::Value>, ok: bool, ms: u64, rung: u8) {
    let asked = asked(route, given);
    let since_load = since_load(&route.root, &asked);
    let s = Sighting { at_ms: now_ms(), how: How::Call, asked, sent: Vec::new(), answer: data.map(|d| held(route, d)), walked: None, compared: None, ok, ms, rung, since_load };
    keep(&route.id, &s);
}

/// The browser's walk `second` served the ask; `route` was called beside it and answered `answer`.
pub fn confirmed(route: &crate::store::Route, given: &HashMap<String, String>, second: &Trace, call: Option<usize>, walked: Option<&serde_json::Value>, answer: Option<&serde_json::Value>, compared: Compared) {
    let asked = asked(route, given);
    let sent = call.and_then(|j| second.exchanges.get(j)).map(parts).unwrap_or_default();
    let s = Sighting { at_ms: now_ms(), how: How::Confirm, asked, sent, answer: answer.map(|d| held(route, d)), walked: walked.map(|d| held(route, d)), ok: answer.is_some(), ms: 0, rung: 5, since_load: Some(SinceLoad { ago_ms: 0, same_value: true }), compared: Some(compared) };
    keep(&route.id, &s);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mark says whether two sightings sent one value, and never what it was: the same value marks alike, another
    /// value otherwise, and a mark holds no piece of the value.
    #[test]
    fn a_mark_tells_the_same_value_without_keeping_it() {
        let key = [7u8; 32];
        let (a, b) = (mark_with(&key, "4f9c2b7d0e1a83f6c5d2"), mark_with(&key, "4f9c2b7d0e1a83f6c5d3"));
        assert_eq!(a, mark_with(&key, "4f9c2b7d0e1a83f6c5d2"));
        assert_ne!(a, b);
        assert_eq!(a.len(), 12);
        assert!(!a.contains("4f9c2b"));
        assert_ne!(a, mark_with(&[8u8; 32], "4f9c2b7d0e1a83f6c5d2"), "another node's key marks otherwise");
    }

    /// A request's parts are read as places, with the cookie header read as its cookies, by name.
    #[test]
    fn a_requests_parts_are_its_query_its_headers_and_its_cookies() {
        let e = Exchange {
            method: "GET".into(),
            url: url::Url::parse("https://shop.example/find?q=lamps&page=2").unwrap(),
            request_headers: vec![("Cookie".into(), "sid=abc123; theme=dark".into()), ("x-trace".into(), "0a1b2c3d".into())],
            request_body: None,
            status: 200,
            response_headers: Vec::new(),
            response_body: None,
            response_mime: "text/html".into(),
            resource_type: Some("Document".into()),
            main_frame: Some(true),
        };
        let at: Vec<String> = parts(&e).into_iter().map(|s| s.at).collect();
        assert_eq!(at, ["query:q", "query:page", "header:x-trace", "cookie:sid", "cookie:theme"]);
        let x = parts(&e).into_iter().find(|s| s.at == "header:x-trace").unwrap();
        assert_eq!((x.len, x.of), (8, Chars::Hex));
    }

    /// The site's last page load is read for the value asked: a page loaded for that value is the same value, a page
    /// for another is not.
    #[test]
    fn a_call_says_how_long_after_a_page_load_and_for_which_value() {
        page_loaded("https://www.inn.example/results?ss=Lisbon");
        let lisbon = vec![seen("input:ss".into(), "Lisbon")];
        let tokyo = vec![seen("input:ss".into(), "Tokyo")];
        assert!(since_load("https://www.inn.example/results?ss={ss}", &lisbon).is_some_and(|l| l.same_value));
        assert!(since_load("https://inn.example/results", &tokyo).is_some_and(|l| !l.same_value));
        assert!(since_load("https://other.example/", &tokyo).is_none());
    }
    /// A route keeps its latest sightings and no more, oldest first.
    #[test]
    fn a_route_keeps_its_latest_sightings() {
        let dir = std::env::temp_dir().join(format!("sighted-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for n in 0..(KEPT as u64 + 5) {
            let s = Sighting { at_ms: n, how: How::Call, asked: Vec::new(), sent: Vec::new(), answer: None, walked: None, compared: None, ok: true, ms: n, rung: 0, since_load: None };
            keep_in(&dir, "r1", &s);
        }
        let kept = of_route_in(&dir, "r1");
        assert_eq!(kept.len(), KEPT);
        assert_eq!((kept[0].at_ms, kept[KEPT - 1].at_ms), (5, KEPT as u64 + 4));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

