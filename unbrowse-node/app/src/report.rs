//! Bug reports: an agent says what went wrong (`unbrowse_report`), or the node notices it itself (a panic, an internal
//! error, a route that still failed after its page was walked again), and the node sends a scrubbed report to the
//! report relay (`unbrowse-telemetry/`, `POST /v1/reports`). The relay files it as a public issue on
//! unbrowse-ai/unbrowse, or counts it on the issue its problem already has.
//!
//! What a report holds is fixed ([`FIELDS`], the relay's `schema.json` `reports`), and every value is scrubbed here
//! before it leaves, then again by the relay: a URL keeps its scheme, host and path (ids in the path masked), never its
//! query; emails, IP addresses, long numbers, hex, tokens and vault references become `[email]`, `[token]` and so on
//! ([`scrub`]); the owner's home folder, user name, machine name and vault account names become `[user]`, `[node]`
//! and `[account]`. A route is described by its shape only ([`shape`]): method, host, path template, input names, the
//! write flag and its step count, never an input's value, a cookie, a header or a body.
//!
//! Reports follow telemetry: off with telemetry, off in a dev build unless `UNBROWSE_REPORTS=1`, and off with
//! `unbrowse-node reports off` (kept in `reports.json`) or `UNBROWSE_REPORTS=0`. A report the relay can't take now is
//! kept in `reports-queue.json` and sent later. One problem (one [`fingerprint`]) is sent at most once a day.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::{store, telemetry, Node};

/// Where reports go, unless `UNBROWSE_REPORTS_URL` says otherwise.
pub const ENDPOINT: &str = "https://telemetry.unbrowse.ai/v1/reports";
/// Where they end up: the public repository whose issues the relay files.
pub const REPO: &str = "unbrowse-ai/unbrowse";

pub const FIELDS: &[&str] = &["kind", "summary", "expected", "got", "goal", "url", "tool", "error", "route", "last_error", "version", "os", "source", "install_id"];
const REQUIRED: &[&str] = &["kind", "summary", "version", "os", "source", "install_id"];
pub const KINDS: &[&str] = &["wrong_data", "false_success", "failed", "slow", "confusing", "other"];
const SOURCES: &[&str] = &["agent", "node"];
/// The agent tools a report may name: the primitives an agent calls about websites and its keys.
pub const TOOLS: &[&str] = &["unbrowse_search", "unbrowse_do", "unbrowse_browse", "unbrowse_logins", "unbrowse_call", "unbrowse_whoami"];
const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "WS"];
const ROUTE_FIELDS: &[&str] = &["method", "host", "path", "inputs", "write", "steps"];
const LAST_ERROR_FIELDS: &[&str] = &["tool", "class", "error"];
const MAX_CHARS: &[(&str, usize)] = &[
    ("summary", 140),
    ("expected", 600),
    ("got", 1500),
    ("goal", 200),
    ("url", 300),
    ("error", 600),
    ("host", 253),
    ("path", 300),
    ("input", 64),
    ("last_error", 300),
];
const MAX_INPUTS: usize = 30;
const MAX_STEPS: usize = 100;
/// Reports this node sends a day: an agent's, and its own.
const AGENT_PER_DAY: u32 = 20;
const NODE_PER_DAY: u32 = 5;
/// Reports kept to send later, at most; and for how long.
const QUEUE_MAX: usize = 50;
const QUEUE_DAYS: u64 = 7;
/// How recent an agent's last call must be for its report to be read as about it.
const LAST_CALL_S: u64 = 600;

fn max(k: &str) -> usize {
    MAX_CHARS.iter().find(|(f, _)| *f == k).map_or(0, |(_, n)| *n)
}

/// What each scrub took out, by kind: `{"query": 1, "email": 2}`.
pub type Counts = BTreeMap<String, u32>;

fn count(c: &mut Counts, k: &str) {
    *c.entry(k.to_string()).or_default() += 1;
}

// ---- scrubbing: the same rules as the relay's (unbrowse-telemetry/src/report.js) ----

fn is_separator(c: char) -> bool {
    c.is_whitespace() || "\"'<>()[]{},;`".contains(c)
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "_-+=.~%".contains(c)
}

fn is_ipv4(s: &str) -> bool {
    let bare = match s.rfind(':') {
        Some(i) if i + 1 < s.len() && s[i + 1..].bytes().all(|b| b.is_ascii_digit()) => &s[..i],
        _ => s,
    };
    let parts: Vec<&str> = bare.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| (1..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()))
}

/// A `.` followed by two letters or more, anywhere: what an email's domain ends with.
fn has_tld(s: &str) -> bool {
    let b = s.as_bytes();
    b.iter().enumerate().any(|(i, c)| *c == b'.' && b.len() > i + 2 && b[i + 1].is_ascii_alphabetic() && b[i + 2].is_ascii_alphabetic())
}

/// What a piece of text is, when it is something a report must not carry: `vault` (a vault reference), `email`,
/// `ip`, `number` (9 digits or more in text, 4 or more in a path), `hex` (16 hex digits or more, or 0x and 8), `token`
/// (24 characters or more mixing letters and digits, or 12 or more mixing upper and lower case and digits).
pub fn classify(s: &str, in_path: bool) -> Option<&'static str> {
    if s.is_empty() {
        return None;
    }
    if s.to_lowercase().contains("vault:") {
        return Some("vault");
    }
    if s.rfind('@').is_some_and(|at| has_tld(&s[at + 1..])) {
        return Some("email");
    }
    if is_ipv4(s) {
        return Some("ip");
    }
    if s.bytes().all(|b| b.is_ascii_digit()) && s.len() >= if in_path { 4 } else { 9 } {
        return Some("number");
    }
    let prefixed = s.starts_with("0x") || s.starts_with("0X");
    let h = if prefixed { &s[2..] } else { s };
    if h.len() >= if prefixed { 8 } else { 16 } && h.bytes().all(|b| b.is_ascii_hexdigit()) && h.bytes().any(|b| b.is_ascii_digit()) {
        return Some("hex");
    }
    if s.chars().all(is_token_char) {
        let (letter, digit) = (s.bytes().any(|b| b.is_ascii_alphabetic()), s.bytes().any(|b| b.is_ascii_digit()));
        let (upper, lower) = (s.bytes().any(|b| b.is_ascii_uppercase()), s.bytes().any(|b| b.is_ascii_lowercase()));
        if (s.len() >= 24 && letter && digit) || (s.len() >= 12 && upper && lower && digit) {
            return Some("token");
        }
    }
    None
}

/// A URL as a report keeps it: scheme, host and path, with ids in the path masked; never a query, fragment or login.
pub fn reduce_url(u: &str, c: &mut Counts) -> String {
    let Some((scheme, rest)) = u.split_once("://") else {
        count(c, "url");
        return "[url]".into();
    };
    let mut sc = scheme.chars();
    if !sc.next().is_some_and(|f| f.is_ascii_alphabetic()) || !sc.all(|ch| ch.is_ascii_alphanumeric() || "+.-".contains(ch)) {
        count(c, "url");
        return "[url]".into();
    }
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (mut auth, after) = rest.split_at(auth_end);
    let path_end = after.find(['?', '#']).unwrap_or(after.len());
    let (path, tail) = after.split_at(path_end);
    if let Some(at) = auth.rfind('@') {
        auth = &auth[at + 1..];
        count(c, "login");
    }
    let mut host = auth.to_lowercase();
    if is_ipv4(&host) {
        host = "[ip]".into();
        count(c, "ip");
    }
    let path: Vec<String> = path
        .split('/')
        .map(|seg| match classify(seg, true) {
            Some(k) => {
                count(c, k);
                format!("{{{k}}}")
            }
            None => seg.to_string(),
        })
        .collect();
    if !tail.is_empty() {
        count(c, "query");
    }
    format!("{}://{host}{}", scheme.to_lowercase(), path.join("/"))
}

fn scrub_piece(p: &str, c: &mut Counts) -> String {
    match classify(p, false) {
        Some(k) => {
            count(c, k);
            format!("[{k}]")
        }
        None => p.to_string(),
    }
}

fn scrub_word(w: &str, c: &mut Counts) -> String {
    if w.is_empty() {
        return String::new();
    }
    let core = w.trim_end_matches(['.', ',', ':', '!', '?']);
    let tail = &w[core.len()..];
    let lower = core.to_ascii_lowercase();
    let at = (0..lower.len()).filter(|i| lower.is_char_boundary(*i)).find(|i| ["http://", "https://", "ws://", "wss://"].iter().any(|s| lower[*i..].starts_with(s)));
    if let Some(at) = at {
        return format!("{}{}{tail}", scrub_word(&core[..at], c), reduce_url(&core[at..], c));
    }
    core.split('/').map(|p| scrub_piece(p, c)).collect::<Vec<_>>().join("/") + tail
}

/// Text as a report keeps it: every word checked by [`classify`], every URL cut to its scheme, host and path.
pub fn scrub(text: &str, c: &mut Counts) -> String {
    let (mut out, mut word) = (String::new(), String::new());
    for ch in text.chars() {
        if is_separator(ch) {
            out.push_str(&scrub_word(&word, c));
            word.clear();
            out.push(ch);
        } else {
            word.push(ch);
        }
    }
    out + &scrub_word(&word, c)
}

/// At most `max` characters, cut with an ellipsis.
pub fn cap(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    s.chars().take(max - 1).collect::<String>() + "…"
}

/// No control characters but newlines and tabs; one line when `one_line`.
fn clean(s: &str, one_line: bool) -> String {
    let kept: String = s.chars().filter(|c| !matches!(*c as u32, 0..=8 | 0x0b..=0x1f | 0x7f)).collect();
    if !one_line {
        return kept.trim().to_string();
    }
    let mut out = String::new();
    let mut gap = false;
    for ch in kept.chars() {
        if ch == '\n' || ch == '\t' {
            gap = true;
            continue;
        }
        if gap {
            out.push(' ');
            gap = false;
        }
        out.push(ch);
    }
    if gap {
        out.push(' ');
    }
    out.trim().to_string()
}

// ---- the fingerprint: which reports are the same problem ----

/// The first line, in lower case, with numbers as # and spaces collapsed, cut to 80 characters.
pub fn norm(s: &str) -> String {
    let first = s.split('\n').next().unwrap_or_default().to_lowercase();
    let (mut out, mut digits, mut space) = (String::new(), false, false);
    for ch in first.chars() {
        if ch.is_ascii_digit() {
            if !digits {
                out.push('#');
            }
            digits = true;
            space = false;
        } else if ch.is_whitespace() {
            if !space {
                out.push(' ');
            }
            space = true;
            digits = false;
        } else {
            out.push(ch);
            digits = false;
            space = false;
        }
    }
    out.trim().chars().take(80).collect()
}

/// Reports of one kind, from one tool, on one route shape, with one error (or, with neither route nor error, one
/// summary) are one problem: one issue. 16 hex digits of a SHA-256, as the relay makes it.
pub fn fingerprint(r: &Value) -> String {
    let s = |v: Option<&Value>| v.and_then(Value::as_str).unwrap_or_default().to_string();
    let route = r.get("route");
    let error = s(r.get("error"));
    let basis = if !error.is_empty() {
        error
    } else if route.is_some() {
        String::new()
    } else {
        s(r.get("summary"))
    };
    let text = [
        s(r.get("kind")),
        s(r.get("tool")),
        s(route.and_then(|t| t.get("method"))),
        s(route.and_then(|t| t.get("host"))),
        s(route.and_then(|t| t.get("path"))),
        norm(&basis),
    ]
    .join("\n");
    hex::encode(&Sha256::digest(text.as_bytes())[..8])
}

// ---- what this machine knows that a report must not carry ----

/// The owner's own words a generic rule can't know: the home folder, the user and machine names, the vault's account
/// names. Each is replaced where it stands as a whole word.
pub struct Known(Vec<(String, &'static str)>);

impl Known {
    #[cfg(test)]
    pub fn none() -> Self {
        Known(Vec::new())
    }

    /// This machine's: `node_name` is the name the node goes by (the machine's).
    pub fn here(node_name: &str) -> Self {
        let home = store::user_home();
        let mut k = vec![(home.to_string_lossy().to_string(), "~")];
        if let Some(user) = home.file_name().map(|u| u.to_string_lossy().to_string()) {
            k.push((user, "[user]"));
        }
        k.push((node_name.to_string(), "[node]"));
        for l in crate::vault::list() {
            k.push((l.account, "[account]"));
        }
        Known(k)
    }

    #[cfg(test)]
    pub fn of(words: &[(&str, &'static str)]) -> Self {
        Known(words.iter().map(|(w, r)| (w.to_string(), *r)).collect())
    }

    /// `text` with every known word replaced; the longest first, so a home folder goes before the user name in it.
    pub fn apply(&self, text: &str, c: &mut Counts) -> String {
        let mut words: Vec<&(String, &'static str)> = self.0.iter().filter(|(w, _)| w.chars().count() >= 4 && w != "/").collect();
        words.sort_by_key(|(w, _)| std::cmp::Reverse(w.len()));
        let mut out = text.to_string();
        for (w, with) in words {
            out = replace_word(&out, w, with, c);
        }
        out
    }
}

/// `text` with `needle` replaced where neither side of it continues a word (a path's own `/` is an edge).
fn replace_word(text: &str, needle: &str, with: &str, c: &mut Counts) -> String {
    let is_word = |ch: Option<char>| ch.is_some_and(|ch| ch.is_alphanumeric() || ch == '_');
    let (mut out, mut i) = (String::new(), 0);
    while let Some(j) = text[i..].find(needle) {
        let (at, end) = (i + j, i + j + needle.len());
        out.push_str(&text[i..at]);
        if (needle.starts_with('/') || !is_word(text[..at].chars().last())) && !is_word(text[end..].chars().next()) {
            out.push_str(with);
            count(c, "personal");
        } else {
            out.push_str(needle);
        }
        i = end;
    }
    out + &text[i..]
}

// ---- building a report ----

/// What an agent says, as `unbrowse_report` takes it.
#[derive(Default, Clone, Debug)]
pub struct Asked {
    pub kind: String,
    pub summary: String,
    pub expected: String,
    pub got: String,
    pub route_id: String,
    pub goal: String,
    pub url: String,
    pub tool: String,
    pub error: String,
}

/// An agent's last call, as the node saw it: the report it files next is probably about it.
#[derive(Clone, Debug)]
pub struct Last {
    pub at: u64,
    pub tool: &'static str,
    pub route_id: Option<String>,
    /// The agent's last call that failed, this one or an earlier one.
    pub failure: Option<Failure>,
}

/// A call that failed: when, which tool, the coarse class telemetry uses, and the error the agent was told.
#[derive(Clone, Debug)]
pub struct Failure {
    pub at: u64,
    pub tool: &'static str,
    pub class: &'static str,
    pub error: String,
}

/// A path as the relay takes it: only URL characters, percent-encoded otherwise, cut (never with an ellipsis, which
/// isn't one) to its length.
fn path_chars(p: &str) -> String {
    let mut out = String::new();
    for ch in p.chars() {
        if ch.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:%/{}[]".contains(ch) {
            out.push(ch);
        } else {
            let mut b = [0u8; 4];
            for byte in ch.encode_utf8(&mut b).bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    let out: String = out.chars().take(max("path")).collect();
    if out.starts_with('/') { out } else { format!("/{out}") }
}

fn host_ok(h: &str) -> bool {
    !h.is_empty() && h.len() <= max("host") && h.chars().all(|c| c.is_ascii_alphanumeric() || ".-[]:".contains(c))
}

/// A URL an agent gave, as a report keeps it, or nothing when it isn't a web address.
fn page(u: &str, c: &mut Counts) -> Option<String> {
    let reduced = reduce_url(u.trim(), c);
    let (scheme, rest) = reduced.split_once("://")?;
    if !["http", "https", "ws", "wss"].contains(&scheme) {
        return None;
    }
    let (host, path) = rest.find('/').map_or((rest, ""), |i| rest.split_at(i));
    if !host_ok(host) {
        return None;
    }
    let path = if path.is_empty() { String::new() } else { path_chars(path) };
    Some(format!("{scheme}://{host}{path}").chars().take(max("url")).collect())
}

/// A route's shape: its method, host, path template (ids masked), input names, write flag and step count. Never an
/// input's value or default, a cookie, a header or a body.
pub fn shape(r: &store::Route, c: &mut Counts) -> Option<Value> {
    let method = if r.socket.is_some() { "WS".to_string() } else { r.method.to_uppercase() };
    if !METHODS.contains(&method.as_str()) {
        return None;
    }
    // The route's address is its target's URL with each value as {name}; braces aren't URL characters, so it is read
    // by hand rather than parsed.
    let rest = r.path.split_once("://").map_or(r.path.as_str(), |(_, rest)| rest);
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (auth, after) = rest.split_at(auth_end);
    let auth = auth.rsplit('@').next().unwrap_or_default();
    let host = if is_ipv4(auth) { "[ip]".to_string() } else { auth.to_lowercase() };
    let host = if host.is_empty() { r.site.to_lowercase() } else { host };
    if !host_ok(&host) {
        return None;
    }
    let path = after.split(['?', '#']).next().unwrap_or_default();
    if after.len() > path.len() {
        count(c, "query");
    }
    let masked = reduce_url(&format!("x://h{path}"), c);
    let path = path_chars(&masked["x://h".len()..]);
    let inputs: Vec<String> = r
        .inputs
        .iter()
        .take(MAX_INPUTS)
        .map(|i| i.name.chars().map(|c| if c.is_ascii_alphanumeric() || "_.-[]".contains(c) { c } else { '_' }).take(max("input")).collect())
        .filter(|n: &String| !n.is_empty())
        .collect();
    let steps = if r.socket.is_some() { 1 } else { r.graph.steps.len() }.min(MAX_STEPS);
    Some(json!({ "method": method, "host": host, "path": path, "inputs": inputs, "write": r.write, "steps": steps }))
}

/// A tool as a report names it: an MCP tool's name, with or without its `unbrowse_`.
fn tool_name(t: &str) -> Option<&'static str> {
    let t = t.trim();
    TOOLS.iter().find(|n| **n == t || n.strip_prefix("unbrowse_") == Some(t)).copied()
}

/// Free text as a report keeps it: the owner's own words out, scrubbed, cleaned and capped.
fn text(s: &str, field: &str, known: &Known, c: &mut Counts) -> String {
    let one_line = field == "summary" || field == "goal";
    cap(&clean(&scrub(&known.apply(s, c), c), one_line), max(field))
}

/// Where a report comes from, and what the node adds to it.
pub struct Context<'a> {
    pub source: &'static str,
    pub version: &'a str,
    pub install_id: &'a str,
    pub known: &'a Known,
    pub last: Option<Last>,
    pub now: u64,
}

/// The report the relay will be sent, and what scrubbing took out of it. A route named by id (or the agent's last
/// call, when it was recent and the report names none) is described by its shape.
pub fn build(asked: &Asked, cx: &Context) -> (Value, Counts) {
    let mut c = Counts::new();
    let mut r = Map::new();
    r.insert("kind".into(), json!(asked.kind));
    for (k, v) in [("summary", &asked.summary), ("expected", &asked.expected), ("got", &asked.got), ("goal", &asked.goal), ("error", &asked.error)] {
        let t = text(v, k, cx.known, &mut c);
        if !t.is_empty() {
            r.insert(k.into(), json!(t));
        }
    }
    if let Some(u) = (!asked.url.trim().is_empty()).then(|| page(&asked.url, &mut c)).flatten() {
        r.insert("url".into(), json!(u));
    }
    let last = cx.last.clone().filter(|l| cx.now.saturating_sub(l.at) <= LAST_CALL_S);
    if let Some(t) = tool_name(&asked.tool).or(last.as_ref().map(|l| l.tool).filter(|t| TOOLS.contains(t))) {
        r.insert("tool".into(), json!(t));
    }
    let route_id = Some(asked.route_id.trim().to_string()).filter(|s| !s.is_empty()).or_else(|| last.as_ref().and_then(|l| l.route_id.clone()));
    if let Some(shape) = route_id.and_then(|id| store::load_route(&id)).and_then(|route| shape(&route, &mut c)) {
        r.insert("route".into(), shape);
    }
    let failure = cx.last.as_ref().and_then(|l| l.failure.clone()).filter(|f| cx.now.saturating_sub(f.at) <= LAST_CALL_S && TOOLS.contains(&f.tool));
    if let Some(f) = failure {
        let mut e = json!({ "tool": f.tool, "class": f.class });
        let t = cap(&clean(&scrub(&cx.known.apply(&f.error, &mut c), &mut c), false), max("last_error"));
        if !t.is_empty() {
            e["error"] = json!(t);
        }
        r.insert("last_error".into(), e);
    }
    r.insert("version".into(), json!(cx.version));
    r.insert("os".into(), json!(telemetry::os()));
    r.insert("source".into(), json!(cx.source));
    r.insert("install_id".into(), json!(cx.install_id));
    (Value::Object(r), c)
}

/// Checks a report as it will be sent, against the relay's own rules: a report this refuses would be refused there.
pub fn check(r: &Value) -> Result<(), String> {
    let o = r.as_object().ok_or("a report is an object")?;
    if let Some(k) = o.keys().find(|k| !FIELDS.contains(&k.as_str())) {
        return Err(format!("field not allowed: {k}"));
    }
    if let Some(k) = REQUIRED.iter().find(|k| !o.contains_key(**k)) {
        return Err(format!("missing field: {k}"));
    }
    let s = |k: &str| o.get(k).and_then(Value::as_str);
    if !s("kind").is_some_and(|k| KINDS.contains(&k)) {
        return Err(format!("kind is one of {}", KINDS.join(", ")));
    }
    if !s("source").is_some_and(|k| SOURCES.contains(&k)) {
        return Err("source is agent or node".into());
    }
    if s("summary").is_none_or(|t| t.trim().is_empty()) {
        return Err("summary says what went wrong".into());
    }
    for k in ["summary", "expected", "got", "goal", "error"] {
        if let Some(v) = o.get(k) {
            if v.as_str().is_none_or(|t| t.chars().count() > max(k)) {
                return Err(format!("{k} is at most {} characters", max(k)));
            }
        }
    }
    if o.get("tool").is_some_and(|t| !t.as_str().is_some_and(|t| TOOLS.contains(&t))) {
        return Err("tool is not an allowed value".into());
    }
    if let Some(u) = o.get("url") {
        let u = u.as_str().unwrap_or_default();
        if u.contains(['?', '#', '@']) || u.chars().any(char::is_whitespace) || u.len() > max("url") {
            return Err("url is a scheme, host and path only".into());
        }
    }
    if let Some(t) = o.get("route") {
        let t = t.as_object().ok_or("route is an object")?;
        if let Some(k) = t.keys().find(|k| !ROUTE_FIELDS.contains(&k.as_str())) {
            return Err(format!("route field not allowed: {k}"));
        }
    }
    if let Some(e) = o.get("last_error") {
        let e = e.as_object().ok_or("last_error is an object")?;
        if let Some(k) = e.keys().find(|k| !LAST_ERROR_FIELDS.contains(&k.as_str())) {
            return Err(format!("last_error field not allowed: {k}"));
        }
    }
    Ok(())
}

// ---- the owner's choice ----

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Saved {
    pub on: bool,
}

fn saved_path() -> std::path::PathBuf {
    store::home().join("reports.json")
}

fn load_saved() -> Saved {
    std::fs::read_to_string(saved_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Saved { on: true })
}

/// Whether to send: never while telemetry is off; else the environment's say, else the saved choice in a release
/// build. A dev build sends only when the environment asks.
pub fn decide(env: Option<bool>, saved_on: bool, telemetry_on: bool, dev: bool) -> bool {
    telemetry_on && env.unwrap_or(saved_on && !dev)
}

/// What a report holds, in one line, for `unbrowse-node reports` and the first-run notice.
pub const WHAT: &str = "what the agent says went wrong (scrubbed: no query strings, emails, tokens, vault references or your names), \
the route's shape (method, host, path, input names: never input values, cookies, headers or bodies), the agent's last error, \
the node's version and OS. It becomes a public GitHub issue on unbrowse-ai/unbrowse";
pub const HOW_TO_STOP: &str = "turn them off with `unbrowse-node reports off` or UNBROWSE_REPORTS=0 (telemetry off turns them off too)";

/// `unbrowse-node reports [on|off]`.
pub fn cli(args: &[String]) -> i32 {
    let mut saved = load_saved();
    match args.first().map(String::as_str) {
        None => {
            let env = telemetry::env_choice(std::env::var("UNBROWSE_REPORTS").ok().as_deref());
            let tel_env = telemetry::env_choice(std::env::var("UNBROWSE_TELEMETRY").ok().as_deref());
            let tel = telemetry::decide(tel_env, telemetry::saved_on(), cfg!(debug_assertions));
            let on = decide(env, saved.on, tel, cfg!(debug_assertions));
            println!("bug reports: {}{}", if on { "on" } else { "off" }, if !tel { " (telemetry is off)" } else if env.is_some() { " (set by UNBROWSE_REPORTS)" } else { "" });
            println!("a report holds: {WHAT}");
            println!("{}", if on { HOW_TO_STOP } else { "turn them on with `unbrowse-node reports on` (and telemetry on)" });
            0
        }
        Some(c @ ("on" | "off")) => {
            saved.on = c == "on";
            match store::write_json(&saved_path(), &saved) {
                Ok(()) => {
                    println!("bug reports {c}; a running node takes it at its next start");
                    0
                }
                Err(e) => {
                    eprintln!("saving the choice: {e}");
                    1
                }
            }
        }
        _ => {
            eprintln!("usage: unbrowse-node reports [on | off]");
            2
        }
    }
}

// ---- what was sent, and what waits ----

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Sent {
    day: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    issue: Option<String>,
}

/// `reports-state.json`: today's counts, and each problem's last day sent and its issue.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct State {
    day: u64,
    agent: u32,
    node: u32,
    #[serde(default)]
    sent: BTreeMap<String, Sent>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Queued {
    at: u64,
    report: Value,
}

/// One lock over the state and the queue: agents report at once, and the sender reads the queue meanwhile.
static FILES: Mutex<()> = Mutex::new(());

fn state_path() -> std::path::PathBuf {
    store::home().join("reports-state.json")
}

fn queue_path() -> std::path::PathBuf {
    store::home().join("reports-queue.json")
}

fn day_of(now: u64) -> u64 {
    now / 86_400
}

fn load_state(now: u64) -> State {
    let mut s: State = store::read_json(&state_path());
    if s.day != day_of(now) {
        s.day = day_of(now);
        s.agent = 0;
        s.node = 0;
        // A problem's issue is kept a month, so a report of it after a quiet spell still says where it is.
        s.sent.retain(|_, v| day_of(now).saturating_sub(v.day) <= 30);
    }
    s
}

fn enqueue(report: &Value, now: u64) {
    let mut q: Vec<Queued> = store::read_json(&queue_path());
    q.retain(|e| fingerprint(&e.report) != fingerprint(report));
    q.push(Queued { at: now, report: report.clone() });
    if q.len() > QUEUE_MAX {
        let drop = q.len() - QUEUE_MAX;
        q.drain(..drop);
    }
    let _ = store::write_json(&queue_path(), &q);
}

// ---- sending ----

#[derive(Clone)]
pub struct Config {
    pub on: bool,
    pub endpoint: String,
    pub timeout: Duration,
    pub version: String,
    pub install_id: String,
}

impl Config {
    pub fn off() -> Self {
        Config { on: false, endpoint: String::new(), timeout: Duration::from_secs(5), version: String::new(), install_id: String::new() }
    }
}

/// How a send went.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// The relay took it: the issue it is on, when it has one yet, and whether this report opened it.
    Sent { issue: Option<String>, new: bool, reports: Option<u64> },
    /// The relay is down, unreachable, or at its limit for now: kept to send later.
    Later(String),
    /// The relay refused it; sending it again wouldn't help.
    Refused(String),
}

/// Sends one report to the relay.
pub async fn send(cfg: &Config, report: &Value) -> Outcome {
    let Ok(client) = reqwest::Client::builder().timeout(cfg.timeout).connect_timeout(cfg.timeout).build() else {
        return Outcome::Later("couldn't make an HTTP client".into());
    };
    let res = match client.post(&cfg.endpoint).json(report).send().await {
        Ok(r) => r,
        Err(_) => return Outcome::Later("the relay didn't answer (offline?)".into()),
    };
    let status = res.status();
    let body: Value = res.json().await.unwrap_or(Value::Null);
    let why = body.get("error").and_then(Value::as_str).unwrap_or_default().to_string();
    match status.as_u16() {
        200..=299 => Outcome::Sent {
            issue: body.get("issue").and_then(Value::as_str).map(String::from),
            new: body.get("new").and_then(Value::as_bool).unwrap_or(false),
            reports: body.get("reports").and_then(Value::as_u64),
        },
        400 | 413 | 415 => Outcome::Refused(if why.is_empty() { format!("the relay answered {status}") } else { why }),
        _ => Outcome::Later(if why.is_empty() { format!("the relay answered {status}") } else { why }),
    }
}

/// Sends what waits in the queue: what goes, and what the relay refuses, leave it; what it can't take yet stays, for a
/// week. Returns how many went.
pub async fn flush(cfg: &Config, now: u64) -> usize {
    if !cfg.on {
        return 0;
    }
    let queued: Vec<Queued> = {
        let _g = FILES.lock().unwrap_or_else(|e| e.into_inner());
        store::read_json(&queue_path())
    };
    let (mut done, mut sent) = (Vec::new(), 0);
    for q in &queued {
        let fp = fingerprint(&q.report);
        if day_of(now).saturating_sub(day_of(q.at)) > QUEUE_DAYS {
            done.push(fp);
            continue;
        }
        match send(cfg, &q.report).await {
            Outcome::Sent { issue, .. } => {
                sent += 1;
                let _g = FILES.lock().unwrap_or_else(|e| e.into_inner());
                let mut s = load_state(now);
                s.sent.insert(fp.clone(), Sent { day: day_of(now), issue });
                let _ = store::write_json(&state_path(), &s);
                done.push(fp);
            }
            Outcome::Refused(_) => done.push(fp),
            Outcome::Later(_) => {}
        }
    }
    // Read again: what was queued while this ran stays.
    let _g = FILES.lock().unwrap_or_else(|e| e.into_inner());
    let mut q: Vec<Queued> = store::read_json(&queue_path());
    q.retain(|e| !done.contains(&fingerprint(&e.report)));
    let _ = store::write_json(&queue_path(), &q);
    sent
}

/// What the agent hears back, and the report as it was sent.
pub async fn file(cfg: &Config, report: Value, counts: Counts, source: &'static str, now: u64) -> Value {
    let fp = fingerprint(&report);
    let mut shown = report.clone();
    if let Some(o) = shown.as_object_mut() {
        o.remove("install_id");
    }
    let mut out = json!({
        "fingerprint": fp,
        "scrubbed": counts,
        "contents": shown,
        "public": format!("A report becomes a public issue on github.com/{REPO}: what it holds is above, as it would be filed."),
        "next": "Carry on with your task. Report each distinct problem once; the node and the relay count repeats.",
    });
    if let Err(e) = check(&report) {
        out["report"] = json!("refused");
        out["why"] = json!(e);
        return out;
    }
    if !cfg.on {
        out["report"] = json!("off");
        out["why"] = json!(format!("the owner has bug reports off; nothing was sent. {HOW_TO_STOP}"));
        return out;
    }
    {
        let _g = FILES.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = load_state(now);
        if let Some(seen) = s.sent.get(&fp).filter(|v| v.day == day_of(now)) {
            out["report"] = json!("already_sent");
            out["why"] = json!("this problem was reported from this node today; it is counted once a day");
            if let Some(i) = &seen.issue {
                out["issue"] = json!(i);
            }
            return out;
        }
        let (used, limit) = if source == "node" { (&mut s.node, NODE_PER_DAY) } else { (&mut s.agent, AGENT_PER_DAY) };
        if *used >= limit {
            out["report"] = json!("limited");
            out["why"] = json!(format!("this node sends at most {limit} reports a day; nothing was sent"));
            return out;
        }
        *used += 1;
        s.sent.insert(fp.clone(), Sent { day: day_of(now), issue: None });
        let _ = store::write_json(&state_path(), &s);
    }
    match send(cfg, &report).await {
        Outcome::Sent { issue, new, reports } => {
            let _g = FILES.lock().unwrap_or_else(|e| e.into_inner());
            let mut s = load_state(now);
            s.sent.insert(fp, Sent { day: day_of(now), issue: issue.clone() });
            let _ = store::write_json(&state_path(), &s);
            out["report"] = json!("sent");
            out["new_issue"] = json!(new);
            if let Some(i) = issue {
                out["issue"] = json!(i);
            }
            if let Some(n) = reports {
                out["reports"] = json!(n);
            }
        }
        Outcome::Later(why) => {
            let _g = FILES.lock().unwrap_or_else(|e| e.into_inner());
            enqueue(&report, now);
            out["report"] = json!("queued");
            out["why"] = json!(format!("{why}; the node keeps it and sends it later"));
        }
        Outcome::Refused(why) => {
            let _g = FILES.lock().unwrap_or_else(|e| e.into_inner());
            let mut s = load_state(now);
            s.sent.remove(&fp);
            let _ = store::write_json(&state_path(), &s);
            out["report"] = json!("refused");
            out["why"] = json!(why);
        }
    }
    out
}

// ---- the node's own reports ----

/// The node's reports go out in the background: queued, then sent by the sender.
static WAKE: OnceLock<Arc<tokio::sync::Notify>> = OnceLock::new();

/// A problem the node noticed itself, queued to send: at most once per problem a day, and a few a day in all.
pub fn by_node(kind: &str, summary: &str, tool: Option<&'static str>, route: Option<&store::Route>, error: &str) {
    let Some(g) = GLOBAL.get() else { return };
    if !g.cfg.on {
        return;
    }
    let mut c = Counts::new();
    let asked = Asked { kind: kind.into(), summary: summary.into(), error: error.into(), tool: tool.unwrap_or_default().into(), ..Asked::default() };
    let cx = Context { source: "node", version: &g.cfg.version, install_id: &g.cfg.install_id, known: &g.known, last: None, now: store::now() };
    let (mut report, _) = build(&asked, &cx);
    if let Some(shape) = route.and_then(|r| shape(r, &mut c)) {
        report["route"] = shape;
    }
    if check(&report).is_err() {
        return;
    }
    let now = store::now();
    let fp = fingerprint(&report);
    // A panic may come while this thread holds the lock: then the report is let go rather than waited for.
    let _g = match FILES.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => return,
    };
    let mut s = load_state(now);
    if s.sent.get(&fp).is_some_and(|v| v.day == day_of(now)) || s.node >= NODE_PER_DAY {
        return;
    }
    s.node += 1;
    s.sent.insert(fp, Sent { day: day_of(now), issue: None });
    let _ = store::write_json(&state_path(), &s);
    enqueue(&report, now);
    if let Some(w) = WAKE.get() {
        w.notify_one();
    }
}

/// A primitive the node answered with its own error (500), other than a panic, which the panic hook reports.
pub fn internal_error(tool: &'static str, route_id: Option<&str>, error: &str) {
    if error.contains("panicked") {
        return;
    }
    let route = route_id.and_then(store::load_route);
    by_node("failed", &format!("the node answered {tool} with an internal error"), Some(tool), route.as_ref(), error);
}

// ---- agents' last calls ----

static LAST: Mutex<Option<HashMap<String, Last>>> = Mutex::new(None);

/// Notes an agent's call as it ends: which tool, which route, and how it failed if it did. A report the agent files
/// soon after is read as about it.
pub fn observe(agent: &str, tool: &'static str, args: &Value, r: &Result<Value, (StatusCode, String)>) {
    let route_id = args
        .get("route_id")
        .and_then(Value::as_str)
        .map(String::from)
        .or_else(|| r.as_ref().ok().and_then(|v| v.pointer("/route/id").or_else(|| v.pointer("/route_failed/route_id"))).and_then(Value::as_str).map(String::from));
    let now = store::now();
    let failed = match r {
        Err((status, m)) => Some((telemetry::error_class(*status), m.clone())),
        Ok(v) if v.get("ok").or_else(|| v.pointer("/result/ok")).and_then(Value::as_bool) == Some(false) => {
            Some(("site", v.get("error").or_else(|| v.pointer("/result/error")).and_then(Value::as_str).unwrap_or_default().to_string()))
        }
        Ok(_) => None,
    };
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let map = last.get_or_insert_with(HashMap::new);
    let failure = failed.map(|(class, error)| Failure { at: now, tool, class, error }).or_else(|| map.get(agent).and_then(|l| l.failure.clone()));
    map.insert(agent.to_string(), Last { at: now, tool, route_id, failure });
}

fn last_of(agent: &str) -> Option<Last> {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(agent).cloned())
}

// ---- the primitive ----

/// `unbrowse_report`: an agent's report, scrubbed, enriched and filed.
pub async fn from_agent(node: &Arc<Node>, agent: &str, args: &Value) -> Result<Value, (StatusCode, String)> {
    let s = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let asked = Asked {
        kind: s("kind"),
        summary: s("summary"),
        expected: s("expected"),
        got: s("got"),
        route_id: s("route_id"),
        goal: s("goal"),
        url: s("url"),
        tool: s("tool"),
        error: s("error"),
    };
    if !KINDS.contains(&asked.kind.as_str()) {
        return Err((StatusCode::BAD_REQUEST, format!("kind is one of {}", KINDS.join(", "))));
    }
    let off = Config::off();
    let cfg = GLOBAL.get().map_or(&off, |g| &g.cfg);
    let known = Known::here(&node.info.name);
    let now = store::now();
    // A node with reports off has no install id to hand: the report is shown as it would go, and nothing goes.
    let install_id = if cfg.install_id.is_empty() { "0".repeat(32) } else { cfg.install_id.clone() };
    // The relay takes X.Y.Z; a build that says something else (a test's node) reports as 0.0.0.
    let version = if telemetry::is_version(&node.info.version) { node.info.version.as_str() } else { "0.0.0" };
    let cx = Context { source: "agent", version, install_id: &install_id, known: &known, last: last_of(agent), now };
    let (report, counts) = build(&asked, &cx);
    Ok(file(cfg, report, counts, "agent", now).await)
}

// ---- starting ----

struct Global {
    cfg: Config,
    known: Known,
}

static GLOBAL: OnceLock<Global> = OnceLock::new();

/// Starts reports from the owner's choice, once telemetry has started: the sender for what waits, and the panic hook
/// that queues a report of a panic. Says on stderr whether they're on.
pub fn start(version: &str, dev: bool, node_name: &str) {
    let env = telemetry::env_choice(std::env::var("UNBROWSE_REPORTS").ok().as_deref());
    let on = decide(env, load_saved().on, telemetry::on(), dev);
    let cfg = Config {
        on,
        endpoint: std::env::var("UNBROWSE_REPORTS_URL").ok().filter(|u| !u.trim().is_empty()).unwrap_or_else(|| ENDPOINT.into()),
        timeout: Duration::from_secs(5),
        version: version.into(),
        install_id: if on { telemetry::install_id() } else { String::new() },
    };
    let _ = GLOBAL.set(Global { cfg: cfg.clone(), known: Known::here(node_name) });
    if !on {
        eprintln!("bug reports: off");
        return;
    }
    eprintln!("bug reports: on: an agent can file a scrubbed report of what went wrong, as a public GitHub issue on {REPO} ({HOW_TO_STOP})");
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let at = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let msg = info.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| info.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        by_node("failed", &format!("the node panicked at {at}"), None, None, &format!("panicked at {at}: {msg}"));
        prev(info);
    }));
    let wake = Arc::new(tokio::sync::Notify::new());
    let _ = WAKE.set(wake.clone());
    tokio::spawn(async move {
        // Once the node is up, then on every report the node queues itself, and every quarter hour.
        tokio::time::sleep(Duration::from_secs(30)).await;
        loop {
            flush(&cfg, store::now()).await;
            let _ = tokio::time::timeout(Duration::from_secs(900), wake.notified()).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    fn shared() -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../unbrowse-telemetry/schema.json");
        serde_json::from_str::<Value>(&std::fs::read_to_string(path).unwrap()).unwrap()["reports"].clone()
    }

    #[test]
    fn the_scrub_and_fingerprint_are_the_relays() {
        let s = shared();
        for e in s["scrub_examples"].as_array().unwrap() {
            let mut c = Counts::new();
            assert_eq!(scrub(e["in"].as_str().unwrap(), &mut c), e["out"].as_str().unwrap());
            // Scrubbing twice is scrubbing once: the relay's second pass changes nothing the node scrubbed.
            assert_eq!(scrub(e["out"].as_str().unwrap(), &mut Counts::new()), e["out"].as_str().unwrap());
        }
        for e in s["fingerprint_examples"].as_array().unwrap() {
            assert_eq!(fingerprint(&e["report"]), e["fingerprint"].as_str().unwrap(), "{}", e["report"]);
        }
    }

    #[test]
    fn the_lists_are_the_relays_lists() {
        let s = shared();
        let list = |k: &str| s[k].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect::<Vec<_>>();
        let ours = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(list("fields"), ours(FIELDS));
        assert_eq!(list("required"), ours(REQUIRED));
        assert_eq!(list("kinds"), ours(KINDS));
        assert_eq!(list("sources"), ours(SOURCES));
        assert_eq!(list("tools"), ours(TOOLS));
        assert_eq!(list("methods"), ours(METHODS));
        assert_eq!(list("route_fields"), ours(ROUTE_FIELDS));
        assert_eq!(list("last_error_fields"), ours(LAST_ERROR_FIELDS));
        for (k, n) in MAX_CHARS {
            assert_eq!(s["max_chars"][k].as_u64(), Some(*n as u64), "{k}");
        }
        assert_eq!(s["max_chars"].as_object().unwrap().len(), MAX_CHARS.len());
        assert_eq!((s["max_inputs"].as_u64(), s["max_steps"].as_u64()), (Some(MAX_INPUTS as u64), Some(MAX_STEPS as u64)));
        assert_eq!(s["per_install_per_day"].as_u64(), Some(AGENT_PER_DAY as u64));
    }

    /// A route learned with live values in it: an input whose default is a search, a secret input, a query.
    fn route() -> store::Route {
        let mut r: store::Route = serde_json::from_value(json!({
            "id": "r1", "site": "api.github.com", "what": "repo stars", "method": "get",
            "path": "https://api.github.com/repos/firecrawl/firecrawl/issues/123456?per_page={limit}&q={q}&token=ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            "root": "https://github.com/firecrawl/firecrawl", "inputs": [], "steps": 1, "browser_assisted": false, "write": false,
            "provisional": false, "learned_at": 1, "graph": { "steps": [], "provisional": false }
        }))
        .unwrap();
        r.inputs = vec![
            store::RouteInput { name: "q".into(), secret: false, default: Some("lewis@unbrowse.ai".into()) },
            store::RouteInput { name: "password".into(), secret: true, default: Some("vault:github.com:lewis".into()) },
        ];
        r
    }

    #[test]
    fn a_route_is_sent_as_its_shape_never_its_values() {
        let mut c = Counts::new();
        let shape = shape(&route(), &mut c).unwrap();
        assert_eq!(shape, json!({ "method": "GET", "host": "api.github.com", "path": "/repos/firecrawl/firecrawl/issues/{number}", "inputs": ["q", "password"], "write": false, "steps": 0 }));
        let text = shape.to_string();
        for leak in ["lewis", "ghp_", "per_page", "vault:"] {
            assert!(!text.contains(leak), "{leak} in {text}");
        }
        assert_eq!((c.get("query"), c.get("number")), (Some(&1), Some(&1)));
    }

    fn cx<'a>(known: &'a Known, last: Option<Last>) -> Context<'a> {
        Context { source: "agent", version: "1.4.2", install_id: ID, known, last, now: 1_000_000 }
    }

    #[test]
    fn an_agents_report_is_scrubbed_before_it_leaves() {
        let home = store::scratch_home("report-scrub");
        store::save_route(&route()).unwrap();
        let known = Known::of(&[("/Users/lewistham", "~"), ("lewistham", "[user]"), ("lewis-mbp", "[node]"), ("lewis_gh", "[account]")]);
        let asked = Asked {
            kind: "wrong_data".into(),
            summary: "unbrowse_do for superdesigndev/treg\nreturned firecrawl/firecrawl".into(),
            expected: "treg's stars for lewistham".into(),
            got: "firecrawl's, from https://api.github.com/repos/firecrawl/firecrawl?access_token=ghp_abcdefghijklmnopqrstuvwxyz0123456789 on lewis-mbp, file /Users/lewistham/out.json, login lewis_gh, mail lewis@unbrowse.ai".into(),
            url: "https://github.com/superdesigndev/treg?tab=readme&utm=x#top".into(),
            route_id: "r1".into(),
            tool: "do".into(),
            goal: "x".repeat(300),
            ..Asked::default()
        };
        let (r, c) = build(&asked, &cx(&known, None));
        assert_eq!(check(&r), Ok(()));
        assert_eq!(r["summary"], "unbrowse_do for superdesigndev/treg returned firecrawl/firecrawl", "one line");
        assert_eq!(r["url"], "https://github.com/superdesigndev/treg");
        assert_eq!(r["tool"], "unbrowse_do");
        assert_eq!(r["route"]["path"], "/repos/firecrawl/firecrawl/issues/{number}");
        assert_eq!(r["got"], "firecrawl's, from https://api.github.com/repos/firecrawl/firecrawl on [node], file ~/out.json, login [account], mail [email]");
        assert_eq!(r["expected"], "treg's stars for [user]");
        assert_eq!(r["goal"].as_str().unwrap().chars().count(), 200, "capped");
        let all = r.to_string();
        for leak in ["lewistham", "lewis-mbp", "lewis_gh", "lewis@", "ghp_", "access_token", "utm", "#top"] {
            assert!(!all.contains(leak), "{leak} in {all}");
        }
        assert!(c["query"] >= 2 && c["personal"] >= 4 && c["email"] == 1, "{c:?}");
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn a_report_names_the_agents_last_call_when_it_names_none() {
        let home = store::scratch_home("report-last");
        store::save_route(&route()).unwrap();
        let known = Known::none();
        let failure = Failure { at: 1_000_000 - 30, tool: "unbrowse_call", class: "site", error: "the site answered 403: blocked for 203.0.113.9".into() };
        let last = Last { at: 1_000_000 - 30, tool: "unbrowse_call", route_id: Some("r1".into()), failure: Some(failure.clone()) };
        let asked = Asked { kind: "failed".into(), summary: "blocked".into(), ..Asked::default() };
        let (r, _) = build(&asked, &cx(&known, Some(last.clone())));
        assert_eq!((r["tool"].clone(), r["route"]["host"].clone()), (json!("unbrowse_call"), json!("api.github.com")));
        assert_eq!(r["last_error"], json!({ "tool": "unbrowse_call", "class": "site", "error": "the site answered 403: blocked for [ip]" }));
        let mut shown = r.clone();
        shown.as_object_mut().unwrap().remove("install_id");
        crate::apischema::check(&crate::apischema::r("ReportContents"), &shown, &crate::apischema::types()).unwrap_or_else(|e| panic!("{shown}: {e}"));
        // An hour later, the last call is someone else's story.
        let stale = Last { at: 1_000_000 - 3600, failure: Some(Failure { at: 1_000_000 - 3600, ..failure }), ..last };
        let (r, _) = build(&asked, &cx(&known, Some(stale)));
        assert!(r.get("route").is_none() && r.get("last_error").is_none() && r.get("tool").is_none(), "{r}");
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn reports_follow_telemetry_and_the_owners_choice() {
        assert!(!decide(Some(true), true, false, false), "telemetry off turns reports off");
        assert!(!decide(Some(false), true, true, false), "the environment's off wins over the file");
        assert!(!decide(None, false, true, false), "the file's off");
        assert!(!decide(None, true, true, true), "a dev build sends only when asked");
        assert!(decide(Some(true), false, true, true), "the environment's on, in a dev build with telemetry on");
        assert!(decide(None, true, true, false), "on by default in a release with telemetry on");
    }

    /// A relay standing in for the worker: answers each report with `status` and `body`, and keeps what it was sent.
    fn relay(status: u16, body: Value) -> (String, Arc<Mutex<Vec<Value>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1/reports", listener.local_addr().unwrap());
        let got = Arc::new(Mutex::new(Vec::new()));
        let kept = got.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 8192];
                loop {
                    let Ok(n) = stream.read(&mut chunk) else { break };
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_string();
                    let Some(end) = text.find("\r\n\r\n") else { continue };
                    let len: usize = text[..end].lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0))).unwrap_or(0);
                    if buf.len() >= end + 4 + len {
                        if let Ok(v) = serde_json::from_slice(&buf[end + 4..end + 4 + len]) {
                            kept.lock().unwrap().push(v);
                        }
                        let b = body.to_string();
                        let _ = stream.write_all(format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{b}", b.len()).as_bytes());
                        break;
                    }
                }
            }
        });
        (url, got)
    }

    fn cfg(endpoint: &str) -> Config {
        Config { on: true, endpoint: endpoint.into(), timeout: Duration::from_millis(800), version: "1.4.2".into(), install_id: ID.into() }
    }

    /// A reply as `agent-api.json` describes it (`ReportResult`), so the SDKs' types hold for it.
    fn typed(reply: &Value) {
        crate::apischema::check(&crate::apischema::r("ReportResult"), reply, &crate::apischema::types()).unwrap_or_else(|e| panic!("{reply}: {e}"));
    }

    fn wrong_data() -> (Value, Counts) {
        let asked = Asked { kind: "wrong_data".into(), summary: "returned another repo".into(), expected: "treg".into(), got: "firecrawl from https://x.com/a?q=secret".into(), ..Asked::default() };
        build(&asked, &cx(&Known::none(), None))
    }

    #[test]
    fn a_report_is_sent_once_a_day_and_the_reply_names_its_issue() {
        let home = store::scratch_home("report-send");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (url, got) = relay(201, json!({ "issue": "https://github.com/unbrowse-ai/unbrowse/issues/7", "number": 7, "new": true, "reports": 1 }));
        let (r, c) = wrong_data();
        let reply = rt.block_on(file(&cfg(&url), r.clone(), c.clone(), "agent", 1_000_000));
        assert_eq!((reply["report"].clone(), reply["issue"].clone(), reply["new_issue"].clone()), (json!("sent"), json!("https://github.com/unbrowse-ai/unbrowse/issues/7"), json!(true)), "{reply}");
        assert_eq!(reply["scrubbed"]["query"], 1);
        assert!(reply["contents"].get("install_id").is_none(), "the agent is shown what goes public");
        typed(&reply);
        assert_eq!(got.lock().unwrap()[0], r, "the relay is sent the report as built, install id and all");
        // The same problem again today: not sent, and the issue is named.
        let again = rt.block_on(file(&cfg(&url), r.clone(), c.clone(), "agent", 1_000_100));
        assert_eq!((again["report"].clone(), again["issue"].clone()), (json!("already_sent"), json!("https://github.com/unbrowse-ai/unbrowse/issues/7")));
        assert_eq!(got.lock().unwrap().len(), 1);
        typed(&again);
        // Tomorrow it counts again.
        let tomorrow = rt.block_on(file(&cfg(&url), r, c, "agent", 1_000_000 + 86_400));
        assert_eq!(tomorrow["report"], "sent");
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn a_report_waits_while_the_relay_is_away_and_goes_when_it_is_back() {
        let home = store::scratch_home("report-queue");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let closed = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}/v1/reports", l.local_addr().unwrap())
        };
        let (r, c) = wrong_data();
        let reply = rt.block_on(file(&cfg(&closed), r.clone(), c, "agent", 1_000_000));
        assert_eq!(reply["report"], "queued", "{reply}");
        assert!(reply["why"].as_str().unwrap().contains("sends it later"));
        assert_eq!(reply["scrubbed"]["query"], 1, "the reply shows what was scrubbed");
        typed(&reply);
        let queued: Vec<Queued> = store::read_json(&queue_path());
        assert_eq!(queued.len(), 1);
        // A relay that is down (503) keeps it queued; one that's back takes it and empties the queue.
        let (down, _) = relay(503, json!({ "error": "reports aren't taken yet" }));
        assert_eq!(rt.block_on(flush(&cfg(&down), 1_000_060)), 0);
        assert_eq!(store::read_json::<Vec<Queued>>(&queue_path()).len(), 1);
        let (up, got) = relay(201, json!({ "issue": "https://github.com/unbrowse-ai/unbrowse/issues/8", "new": true }));
        assert_eq!(rt.block_on(flush(&cfg(&up), 1_000_120)), 1);
        assert_eq!(got.lock().unwrap()[0], r);
        assert!(store::read_json::<Vec<Queued>>(&queue_path()).is_empty());
        // Off sends nothing, queued or not.
        let mut off = cfg(&up);
        off.on = false;
        let (r2, c2) = build(&Asked { kind: "slow".into(), summary: "took a minute".into(), ..Asked::default() }, &cx(&Known::none(), None));
        let reply = rt.block_on(file(&off, r2, c2, "agent", 1_000_200));
        assert_eq!(reply["report"], "off");
        typed(&reply);
        assert_eq!(got.lock().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn a_report_the_relay_refuses_is_dropped_not_queued() {
        let home = store::scratch_home("report-refused");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (url, _) = relay(400, json!({ "error": "tool is not an allowed value" }));
        let (r, c) = wrong_data();
        let reply = rt.block_on(file(&cfg(&url), r, c, "agent", 1_000_000));
        assert_eq!((reply["report"].clone(), reply["why"].clone()), (json!("refused"), json!("tool is not an allowed value")));
        typed(&reply);
        assert!(store::read_json::<Vec<Queued>>(&queue_path()).is_empty());
        let _ = std::fs::remove_dir_all(home);
    }

    #[test]
    fn a_report_with_a_field_off_the_list_never_leaves() {
        let (mut r, c) = wrong_data();
        r["cookie"] = json!("a=b");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let reply = rt.block_on(file(&cfg("http://127.0.0.1:9/v1/reports"), r, c, "agent", 1_000_000));
        assert_eq!((reply["report"].clone(), reply["why"].clone()), (json!("refused"), json!("field not allowed: cookie")));
    }
}
