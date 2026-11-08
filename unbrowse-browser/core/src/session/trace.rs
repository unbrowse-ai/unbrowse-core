//! Reading a walk's capture back: the HAR 1.2 entries route learning builds from, and the page the walk landed on.

use std::path::Path;

use super::{capture_path, read_capture};

/// The walk as HAR 1.2: the capture's request/response lines paired into
/// entries. This is the harness-level hand-off — a mint produces a trace that
/// route learning can build a graph from, with no CLI and no daemon involved.
pub fn walk_har(capture_dir: &Path, session: &str) -> serde_json::Value {
    let lines = read_capture(&capture_path(capture_dir, session));
    let mut pending: std::collections::HashMap<String, serde_json::Value> =
        std::collections::HashMap::new();
    let mut entries: Vec<serde_json::Value> = Vec::new();
    let main = main_frames(&lines);
    for v in lines {
        match v.get("type").and_then(|t| t.as_str()) {
            Some("request") => {
                let url = v.get("url").and_then(|u| u.as_str()).unwrap_or_default().to_string();
                if url.starts_with("data:") || url.starts_with("blob:") {
                    continue;
                }
                // Paired by Chrome's request ID when the log has one (a page often asks the same URL twice);
                // older logs pair by URL.
                let key = v.get("requestId").and_then(|r| r.as_str()).map(String::from).unwrap_or(url);
                pending.insert(key, v);
            }
            Some("response") => {
                let url = v.get("url").and_then(|u| u.as_str()).unwrap_or_default().to_string();
                let key = v.get("requestId").and_then(|r| r.as_str()).map(String::from).unwrap_or_else(|| url.clone());
                let Some(req) = pending.remove(&key).or_else(|| pending.remove(&url)) else { continue };
                let pairs = |o: Option<&serde_json::Value>| -> Vec<serde_json::Value> {
                    o.and_then(|h| h.as_object())
                        .map(|h| {
                            h.iter()
                                .map(|(k, val)| serde_json::json!({ "name": k, "value": val }))
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let mime = v.get("mimeType").and_then(|m| m.as_str()).unwrap_or("").to_string();
                // Chrome's own word for the request when the log has it; older logs guess from the answer.
                let recorded = req.get("resourceType").and_then(|t| t.as_str()).filter(|t| !t.is_empty());
                let resource_type = if let Some(t) = recorded {
                    t
                } else if mime.contains("html") {
                    "Document"
                } else if mime.contains("json") {
                    "XHR"
                } else if mime.contains("css") {
                    "Stylesheet"
                } else if mime.contains("javascript") {
                    "Script"
                } else {
                    "Other"
                };
                entries.push(serde_json::json!({
                    "_resourceType": resource_type,
                    "_mainFrame": in_main_frame(&req, &main),
                    "request": {
                        "method": req.get("method").cloned().unwrap_or_default(),
                        "url": url,
                        "headers": pairs(req.get("headers")),
                        "postData": req.get("postData").and_then(|p| p.as_str()).filter(|p| !p.is_empty()).map(|text| serde_json::json!({
                            "mimeType": req.pointer("/headers/Content-Type").or_else(|| req.pointer("/headers/content-type")).cloned().unwrap_or_default(),
                            "text": text,
                        })),
                    },
                    "response": {
                        "status": v.get("status").cloned().unwrap_or(serde_json::json!(200)),
                        "headers": pairs(v.get("headers")),
                        "content": { "mimeType": mime, "text": v.get("body").cloned().unwrap_or_default() },
                    },
                }));
            }
            _ => {}
        }
    }
    serde_json::json!({ "log": { "entries": entries } })
}

/// The walk's main frames: the frame of each browser's first document, the navigation the walk made in it. A walk
/// the site refused is tried again in another browser (see `next_after_refusal`), and each try starts with its own
/// `mint` line: its page is a new frame, and still the walk's page, not a frame inside it. A browser's own pages
/// (`chrome-untrusted://new-tab-page/…`, loading as it opens) are never the walk's navigation. Empty for logs that
/// predate frames.
fn main_frames(lines: &[serde_json::Value]) -> Vec<String> {
    let mut frames = Vec::new();
    let mut opened = true;
    for v in lines {
        match v.get("type").and_then(|t| t.as_str()) {
            Some("mint") => opened = true,
            Some("request")
                if opened
                    && v.get("resourceType").and_then(|t| t.as_str()) == Some("Document")
                    && v.get("url").and_then(|u| u.as_str()).is_some_and(|u| u.starts_with("http://") || u.starts_with("https://")) =>
            {
                if let Some(f) = v.get("frameId").and_then(|f| f.as_str()).filter(|f| !f.is_empty()) {
                    frames.push(f.to_string());
                }
                opened = false;
            }
            _ => {}
        }
    }
    frames
}

/// Whether a request was made by a main frame; `None` when the log does not say.
fn in_main_frame(request: &serde_json::Value, main: &[String]) -> Option<bool> {
    let frame = request.get("frameId").and_then(|f| f.as_str()).filter(|f| !f.is_empty())?;
    if main.is_empty() {
        return None;
    }
    Some(main.iter().any(|m| m == frame))
}

/// What the walk recorded for a URL: status, mime and body. The browser
/// fetched it during the mint, so a browserless call that a door refuses can
/// still be answered — with the page the browser itself received.
pub fn walk_response(
    capture_dir: &Path,
    session: &str,
    url: &str,
) -> Option<(u16, String, String)> {
    let lines = read_capture(&capture_path(capture_dir, session));
    let mut best: Option<(u16, String, String)> = None;
    for v in lines {
        if v.get("type").and_then(|t| t.as_str()) != Some("response") {
            continue;
        }
        let recorded = v.get("url").and_then(|u| u.as_str()).unwrap_or_default();
        // Exact URL first; a query-less match is the next best thing, since
        // sites append tracking parameters to the same page.
        let exact = recorded == url;
        let loose = recorded.split('?').next() == url.split('?').next();
        if !exact && !loose {
            continue;
        }
        let status = v.get("status").and_then(|s| s.as_u64()).unwrap_or(200) as u16;
        let mime = v.get("mimeType").and_then(|m| m.as_str()).unwrap_or("").to_string();
        let body = v.get("body").and_then(|b| b.as_str()).unwrap_or_default().to_string();
        if body.is_empty() {
            continue;
        }
        // Several responses can share a URL (a redirect chain, a re-render);
        // the largest is the page, not the stub.
        let better = match &best {
            Some((_, _, b)) => body.len() > b.len(),
            None => true,
        };
        if better || exact && best.is_none() {
            best = Some((status, mime, body));
        }
    }
    best
}

/// The page the walk ended on: the last http(s) document the main frame was
/// served. A redirect makes this the right fallback when the requested URL is
/// not what the browser ended up at; frames (a challenge widget, an ad, a
/// consent banner) load their own documents and are never the page.
pub fn walk_page(capture_dir: &Path, session: &str) -> Option<(u16, String, String)> {
    let lines = read_capture(&capture_path(capture_dir, session));
    let main = main_frames(&lines);
    let requests: std::collections::HashMap<&str, &serde_json::Value> = lines
        .iter()
        .filter(|v| v.get("type").and_then(|t| t.as_str()) == Some("request"))
        .filter_map(|v| Some((v.get("requestId")?.as_str()?, v)))
        .collect();
    let mut best: Option<(u16, String, String)> = None;
    for v in &lines {
        if v.get("type").and_then(|t| t.as_str()) != Some("response") {
            continue;
        }
        let url = v.get("url").and_then(|u| u.as_str()).unwrap_or_default();
        let Ok(parsed) = url::Url::parse(url) else { continue };
        if !matches!(parsed.scheme(), "http" | "https") {
            continue;
        }
        let request = v.get("requestId").and_then(|r| r.as_str()).and_then(|id| requests.get(id));
        if request.is_some_and(|r| in_main_frame(r, &main) == Some(false)) {
            continue;
        }
        let mime = v.get("mimeType").and_then(|m| m.as_str()).unwrap_or("");
        if !mime.starts_with("text/html") {
            continue;
        }
        let body = v.get("body").and_then(|b| b.as_str()).unwrap_or_default().to_string();
        if body.is_empty() {
            continue;
        }
        let status = v.get("status").and_then(|s| s.as_u64()).unwrap_or(200) as u16;
        // Later documents win: the browser navigates forward, and the last
        // page it settled on is the answer.
        best = Some((status, mime.to_string(), body));
    }
    best
}
