//! Every value a request carries, and where in the request it sits.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::trace::Exchange;

/// Where a value sits in a request.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "in", content = "key", rename_all = "snake_case")]
pub enum Loc {
    /// A path segment, by position (0 is the first segment after the host).
    Path(usize),
    Query(String),
    /// A header, lower-cased.
    Header(String),
    Cookie(String),
    /// A leaf of a JSON body, as a JSON pointer such as `/items/0/id`.
    Json(String),
    Form(String),
}

impl std::fmt::Display for Loc {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Loc::Path(i) => write!(f, "path[{i}]"),
            Loc::Query(k) => write!(f, "query {k}"),
            Loc::Header(k) => write!(f, "header {k}"),
            Loc::Cookie(k) => write!(f, "cookie {k}"),
            Loc::Json(p) => write!(f, "body {p}"),
            Loc::Form(k) => write!(f, "form {k}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub loc: Loc,
    pub value: String,
}

/// Headers every browser sends on its own. They say nothing about the route, and replay
/// sets its own.
const BROWSER_HEADERS: &[&str] = &[
    "accept", "accept-encoding", "accept-language", "cache-control", "connection", "content-length",
    "cookie", "dnt", "host", "origin", "pragma", "priority", "referer", "upgrade-insecure-requests",
    "user-agent",
];

fn is_browser_header(name: &str) -> bool {
    BROWSER_HEADERS.contains(&name) || name.starts_with("sec-")
}

/// What a request body is, decided by its content: a site may label a JSON body
/// `application/x-www-form-urlencoded` (Algolia's client does) and its server
/// still parses the JSON, so the declared type alone can't be trusted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyKind {
    Json,
    Form,
    Other,
}

pub fn body_kind(ex: &Exchange) -> BodyKind {
    let Some(body) = &ex.request_body else { return BodyKind::Other };
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if v.is_object() || v.is_array() {
            return BodyKind::Json;
        }
    }
    if ex.request_header("content-type").is_some_and(|t| t.starts_with("application/x-www-form-urlencoded")) {
        return BodyKind::Form;
    }
    BodyKind::Other
}

pub fn slots(ex: &Exchange) -> Vec<Slot> {
    let mut out = Vec::new();
    if let Some(segments) = ex.url.path_segments() {
        for (i, seg) in segments.enumerate().filter(|(_, s)| !s.is_empty()) {
            let value = percent_encoding::percent_decode_str(seg).decode_utf8_lossy().into_owned();
            out.push(Slot { loc: Loc::Path(i), value });
        }
    }
    for (k, v) in ex.url.query_pairs() {
        out.push(Slot { loc: Loc::Query(k.into_owned()), value: v.into_owned() });
    }
    for (k, v) in &ex.request_headers {
        let k = k.to_ascii_lowercase();
        if !is_browser_header(&k) {
            out.push(Slot { loc: Loc::Header(k), value: v.clone() });
        }
    }
    for (k, v) in ex.cookies() {
        out.push(Slot { loc: Loc::Cookie(k), value: v });
    }
    if let Some(body) = &ex.request_body {
        match crate::slots::body_kind(ex) {
            crate::slots::BodyKind::Form => {
                for (k, v) in url::form_urlencoded::parse(body.as_bytes()) {
                    out.push(Slot { loc: Loc::Form(k.into_owned()), value: v.into_owned() });
                }
            }
            crate::slots::BodyKind::Json => {
                if let Ok(json) = serde_json::from_str::<Value>(body) {
                    for (pointer, value) in json_leaves(&json) {
                        out.push(Slot { loc: Loc::Json(pointer), value });
                    }
                }
            }
            crate::slots::BodyKind::Other => {}
        }
    }
    out
}

/// Every scalar in a JSON value, with its pointer, as text.
pub fn json_leaves(value: &Value) -> Vec<(String, String)> {
    fn walk(v: &Value, path: String, out: &mut Vec<(String, String)>) {
        match v {
            Value::Object(map) => {
                for (k, v) in map {
                    walk(v, format!("{path}/{}", k.replace('~', "~0").replace('/', "~1")), out);
                }
            }
            Value::Array(items) => {
                for (i, v) in items.iter().enumerate() {
                    walk(v, format!("{path}/{i}"), out);
                }
            }
            Value::String(s) => out.push((path, s.clone())),
            Value::Number(n) => out.push((path, n.to_string())),
            Value::Bool(b) => out.push((path, b.to_string())),
            Value::Null => {}
        }
    }
    let mut out = Vec::new();
    walk(value, String::new(), &mut out);
    out
}
