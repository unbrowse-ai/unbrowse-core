//! Learning a route from a walk: the harness-level pipeline.
//!
//! The browser walks once (in-process, `agent_browser_core::session::mint`),
//! the walk is a trace, and the trace is a route graph. This module is the
//! seam between those — no CLI, no daemon, no HAR files on disk.

use std::path::Path;

use crate::identity::site_of;
use crate::trace::Trace;

/// Where the walk actually landed: the site suffix of the last page the main
/// frame was let through to. The walk's first document is its own navigation,
/// so it names the site even when the door refused it; a log without frames
/// cannot tell the main frame's later pages from a widget's or an ad's, and
/// there the first document is all it has.
pub fn landed_site(trace: &Trace) -> Option<String> {
    let pages = || {
        trace
            .exchanges
            .iter()
            .filter(|e| matches!(e.url.scheme(), "http" | "https"))
            .filter(|e| e.is_main_document())
    };
    let framed = trace.exchanges.iter().any(|e| e.main_frame.is_some());
    let through = if framed { pages().rfind(|e| !e.is_refused()) } else { None };
    through.or_else(|| pages().next()).and_then(|e| e.url.host_str()).map(site_of)
}

/// The walk's trace, for callers that want to inspect it first.
pub fn trace_from_walk(capture_dir: &Path, session: &str) -> Option<Trace> {
    let har = agent_browser_core::session::walk_har(capture_dir, session);
    Trace::from_har(&har.to_string(), vec![]).ok()
}

/// What the browser saw the page's own code do, call by call. Two kinds of sighting, both read from the walk's log:
/// what the page built when it signed (`UNBROWSE_SIGN_PROBE=1`: each header the probe saw, its value, the call, and
/// the string the page's code hashed just before), and the stack that sent each of the page's own calls, which the
/// browser reports with the request (`sentBy`). A walk that probed nothing and predates stacks has none.
pub fn probes_from_walk(capture_dir: &Path, session: &str) -> Vec<crate::trace::Probe> {
    let Ok(text) = std::fs::read_to_string(capture_dir.join(format!("{session}.jsonl"))) else { return Vec::new() };
    probes_in(&text)
}

fn probes_in(log: &str) -> Vec<crate::trace::Probe> {
    let mut out = Vec::new();
    for line in log.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        match v.get("type").and_then(|t| t.as_str()) {
            Some("sign_probe") => {
                for p in v.get("probes").and_then(|p| p.as_array()).into_iter().flatten() {
                    let Some(a) = p.as_array() else { continue };
                    let at = |n: usize| a.get(n).and_then(|x| x.as_str()).unwrap_or_default().to_string();
                    let probe = crate::trace::Probe { header: at(0), value: at(1), url: at(2), input: at(3), pre: at(4), stack: Vec::new() };
                    if !probe.value.is_empty() && !probe.input.is_empty() && !probe.header.is_empty() {
                        out.push(probe);
                    }
                }
            }
            // A call the page's code made, with where it made it. An image or a stylesheet a script asks for has a
            // stack too and carries no value a route sends: only the page's calls are kept.
            Some("request") if matches!(v.get("resourceType").and_then(|t| t.as_str()), Some("XHR" | "Fetch")) => {
                let said = |f: &serde_json::Value, key: &str| f.get(key).and_then(|x| x.as_u64()).unwrap_or_default() as u32;
                let stack: Vec<crate::trace::Frame> = v
                    .get("sentBy")
                    .and_then(|s| s.as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|f| {
                        let script = f.get("url").and_then(|u| u.as_str()).filter(|u| !u.is_empty())?.to_string();
                        Some(crate::trace::Frame { script, line: said(f, "line"), column: said(f, "column"), function: f.get("function").and_then(|n| n.as_str()).unwrap_or_default().to_string() })
                    })
                    .collect();
                let url = v.get("url").and_then(|u| u.as_str()).unwrap_or_default();
                if !stack.is_empty() && !url.is_empty() {
                    out.push(crate::trace::Probe { url: url.to_string(), stack, ..Default::default() });
                }
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stack that sent a call is read from the walk's log beside what the page signed: one sighting a call the
    /// page's code made, with its frames in the browser's order. An image a script asked for is no call, and a call
    /// the log has no stack for says nothing.
    #[test]
    fn the_stack_that_sent_a_call_is_read_from_the_walk() {
        let log = [
            r#"{"type":"request","requestId":"1","method":"POST","url":"https://shop.example/api/search","resourceType":"Fetch","sentBy":[{"url":"https://cdn.example/http.js","line":0,"column":4812,"function":"send"},{"url":"https://cdn.example/app.js","line":12,"column":40,"function":"search"}]}"#,
            r#"{"type":"request","requestId":"2","method":"GET","url":"https://cdn.example/logo.png","resourceType":"Image","sentBy":[{"url":"https://cdn.example/app.js","line":1,"column":1,"function":"draw"}]}"#,
            r#"{"type":"request","requestId":"3","method":"GET","url":"https://shop.example/api/cart","resourceType":"XHR","sentBy":[]}"#,
            r#"{"type":"sign_probe","probes":[["x-sig","abc","/api/search","q=lamps",""]]}"#,
        ]
        .join("\n");
        let probes = probes_in(&log);
        assert_eq!(probes.len(), 2, "{probes:?}");
        let sent = probes.iter().find(|p| !p.stack.is_empty()).expect("the call's stack");
        assert_eq!((sent.url.as_str(), sent.header.as_str()), ("https://shop.example/api/search", ""));
        assert_eq!(sent.stack.iter().map(|f| (f.function.as_str(), f.line, f.column)).collect::<Vec<_>>(), vec![("send", 0, 4812), ("search", 12, 40)]);
        assert!(probes.iter().any(|p| p.header == "x-sig" && p.stack.is_empty()), "what the page signed is read as before");
    }
    use crate::trace::Exchange;

    fn ex(url: &str, kind: &str, status: u16, main_frame: Option<bool>) -> Exchange {
        Exchange {
            method: "GET".into(),
            url: url::Url::parse(url).unwrap(),
            request_headers: Vec::new(),
            request_body: None,
            status,
            response_headers: Vec::new(),
            response_body: None,
            response_mime: String::new(),
            resource_type: Some(kind.into()),
            main_frame,
        }
    }

    /// A challenge: the page is refused, the door's scripts and frame run, and the page is let through. The door
    /// is read from that order and those statuses; no host is named.
    #[test]
    fn the_door_is_read_from_the_walk() {
        let trace = Trace {
            exchanges: vec![
                ex("https://shop.example/", "Document", 403, Some(true)),
                ex("https://shop.example/door/probe", "XHR", 200, Some(true)),
                ex("https://widget.vendor.test/frame", "Document", 200, Some(false)),
                ex("https://widget.vendor.test/answer", "XHR", 200, Some(false)),
                ex("https://shop.example/", "Document", 200, Some(true)),
                ex("https://api.shop.example/items", "Fetch", 200, Some(true)),
            ],
            inputs: Vec::new(),
        };
        assert_eq!(trace.door("shop.example"), vec![0, 1, 2, 3]);
        assert_eq!(trace.gates("shop.example"), vec!["shop.example", "widget.vendor.test"]);
        assert_eq!(trace.without_door("shop.example").exchanges.len(), 2);
        assert_eq!(landed_site(&trace).as_deref(), Some("shop.example"));
    }

    /// A waiting room is another site's page in the main frame; the walk is through once the site's own answers.
    #[test]
    fn a_waiting_room_is_a_door() {
        let trace = Trace {
            exchanges: vec![
                ex("https://wait.room.test/?c=shop", "Document", 200, Some(true)),
                ex("https://wait.room.test/status", "XHR", 200, Some(true)),
                ex("https://shop.example/", "Document", 200, Some(true)),
            ],
            inputs: Vec::new(),
        };
        assert_eq!(trace.door("shop.example"), vec![0, 1]);
        assert_eq!(landed_site(&trace).as_deref(), Some("shop.example"));
    }

    /// Without frames, the refused first page still names the site, and the widget's page after it does not; the
    /// door runs from the refusal to the site's own page.
    #[test]
    fn without_frames_the_first_page_names_the_site() {
        let trace = Trace {
            exchanges: vec![
                ex("https://shop.example/", "Document", 403, None),
                ex("https://widget.vendor.test/frame", "Document", 200, None),
                ex("https://shop.example/door/probe", "XHR", 200, None),
                ex("https://shop.example/", "Document", 200, None),
                ex("https://shop.example/api/items", "XHR", 200, None),
            ],
            inputs: Vec::new(),
        };
        assert_eq!(landed_site(&trace).as_deref(), Some("shop.example"));
        assert_eq!(trace.door("shop.example"), vec![0, 1, 2]);
    }

    /// Without frames, another site's document may be an ad's frame: it opens no door.
    #[test]
    fn without_frames_another_sites_document_is_no_door() {
        let trace = Trace {
            exchanges: vec![
                ex("https://shop.example/", "Document", 200, None),
                ex("https://ads.test/frame", "Document", 200, None),
                ex("https://shop.example/api/items", "XHR", 200, None),
            ],
            inputs: Vec::new(),
        };
        assert!(trace.door("shop.example").is_empty());
        assert_eq!(landed_site(&trace).as_deref(), Some("shop.example"));
    }

    #[test]
    fn landed_site_names_the_page_the_walk_was_let_through_to() {
        let trace = Trace {
            exchanges: vec![
                ex("https://www.shop.example/", "Document", 200, Some(true)),
                ex("https://api.shop.example/items", "XHR", 200, Some(true)),
            ],
            inputs: Vec::new(),
        };
        assert_eq!(landed_site(&trace).as_deref(), Some("shop.example"));
    }
}
