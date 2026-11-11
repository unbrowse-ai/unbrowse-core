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

/// Every address the walk's browser was at, fragment and all, in order: each navigation of the page and each move within
/// it (a hash change, a history push), as the capture recorded them (`agent_browser_core::session::page_address`). None
/// when the capture doesn't record addresses (a capture from before it did, or one made another way): such a walk can't
/// say it was never at an address with a fragment.
pub fn addresses_from_walk(capture_dir: &Path, session: &str) -> Option<Vec<String>> {
    let text = std::fs::read_to_string(capture_dir.join(format!("{session}.jsonl"))).ok()?;
    let mut recorded = false;
    let mut out = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        match v.get("type").and_then(|t| t.as_str()) {
            Some("addresses") => recorded |= v.get("recorded").and_then(|r| r.as_bool()).unwrap_or(false),
            Some("address") => out.extend(v.get("url").and_then(|u| u.as_str()).map(String::from)),
            _ => {}
        }
    }
    recorded.then_some(out)
}

#[cfg(test)]
mod addresses_tests {
    /// A walk's capture records every address its browser was at, fragment and all: a navigation of any frame (its
    /// fragment reported apart), the page's own and one inside it, and a move within a document. A capture that doesn't record
    /// addresses says nothing, which is not the same as a walk that was at none with a fragment.
    #[test]
    fn a_walk_records_every_address_its_page_was_at() {
        use agent_browser_core::session::page_address;
        let nav = serde_json::json!({ "params": { "frame": { "id": "F1", "url": "https://bank.example.com/callback", "urlFragment": "#code=7391" } } });
        assert_eq!(page_address("Page.frameNavigated", &nav).as_deref(), Some("https://bank.example.com/callback#code=7391"));
        let child = serde_json::json!({ "params": { "frame": { "id": "F2", "parentId": "F1", "url": "https://login.example.net/frame", "urlFragment": "#t=ab12" } } });
        assert_eq!(page_address("Page.frameNavigated", &child).as_deref(), Some("https://login.example.net/frame#t=ab12"), "a frame inside the page is an address too");
        let hash = serde_json::json!({ "params": { "frameId": "F1", "url": "https://bank.example.com/app#/reset/ab12" } });
        assert_eq!(page_address("Page.navigatedWithinDocument", &hash).as_deref(), Some("https://bank.example.com/app#/reset/ab12"));
        assert_eq!(page_address("Network.requestWillBeSent", &hash), None);
        let dir = std::env::temp_dir().join(format!("unbrowse-addresses-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("w.jsonl"), "{\"type\":\"addresses\",\"recorded\":true}\n{\"type\":\"address\",\"url\":\"https://a.example/#x\"}\n").unwrap();
        std::fs::write(dir.join("old.jsonl"), "{\"type\":\"mint\",\"url\":\"https://a.example/\"}\n").unwrap();
        assert_eq!(super::addresses_from_walk(&dir, "w"), Some(vec!["https://a.example/#x".to_string()]));
        assert_eq!(super::addresses_from_walk(&dir, "old"), None, "a capture that doesn't record addresses can't say");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// What the page's own code built when it signed (`UNBROWSE_SIGN_PROBE=1`): each header the probe saw, its value, the
/// call, and the string the page's code hashed just before. Empty when the walk didn't probe.
pub fn probes_from_walk(capture_dir: &Path, session: &str) -> Vec<crate::trace::Probe> {
    let Ok(text) = std::fs::read_to_string(capture_dir.join(format!("{session}.jsonl"))) else { return Vec::new() };
    let mut out = Vec::new();
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        if v.get("type").and_then(|t| t.as_str()) != Some("sign_probe") {
            continue;
        }
        for p in v.get("probes").and_then(|p| p.as_array()).into_iter().flatten() {
            let Some(a) = p.as_array() else { continue };
            let at = |n: usize| a.get(n).and_then(|x| x.as_str()).unwrap_or_default().to_string();
            let probe = crate::trace::Probe { header: at(0), value: at(1), url: at(2), input: at(3), pre: at(4) };
            if !probe.value.is_empty() && !probe.input.is_empty() && !probe.header.is_empty() {
                out.push(probe);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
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
