//! Learning a route from a walk: the harness-level pipeline.
//!
//! The browser walks once (in-process, `agent_browser_core::session::mint`),
//! the walk is a trace, and the trace is a route graph. This module is the
//! seam between those — no CLI, no daemon, no HAR files on disk.

use std::path::Path;

use crate::graph::{build, Graph, GraphError};
use crate::trace::{Exchange, Trace};

/// The site's registrable suffix from a host: `www.skyscanner.com.sg` ->
/// `skyscanner.com.sg`.
pub fn site_suffix(host: &str) -> String {
    let labels: Vec<&str> = host.split('.').collect();
    // A registrable domain is the last two labels, or three where the second
    // is a common second-level TLD (com.sg, co.uk, com.au...).
    let take = match labels.len() {
        0 | 1 => 1,
        2 => 2,
        n => {
            let second_last = labels[n - 2];
            if ["com", "co", "net", "org", "gov", "edu", "ac"].contains(&second_last) {
                3
            } else {
                2
            }
        }
    };
    let start = labels.len().saturating_sub(take);
    labels[start..].join(".")
}

/// The goal of a route: the site's own page. A document the main frame was
/// served by a host that belongs to the site, and not refused: never the
/// door's page, never a frame's.
pub fn site_page(site: &str) -> impl Fn(&Exchange) -> bool + '_ {
    move |e: &Exchange| {
        let host = e.url.host_str().unwrap_or_default();
        e.is_main_document() && host.ends_with(site) && !e.is_refused()
    }
}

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
    let through = if framed { pages().filter(|e| !e.is_refused()).last() } else { None };
    through.or_else(|| pages().next()).and_then(|e| e.url.host_str()).map(site_suffix)
}

/// Build the route graph a walk produced: the capture's trace, rooted at the
/// site's own page.
pub fn graph_from_walk(
    capture_dir: &Path,
    session: &str,
    is_target: impl Fn(&Exchange) -> bool,
) -> Result<Graph, GraphError> {
    let har = agent_browser_core::session::walk_har(capture_dir, session);
    let trace = Trace::from_har(&har.to_string(), vec![]).map_err(|_| GraphError::NoTrace)?;
    build(std::slice::from_ref(&trace), is_target)
}

/// The route as the browser walked it: every exchange, gate steps included.
pub fn graph_from_walk_full(
    capture_dir: &Path,
    session: &str,
    is_target: impl Fn(&Exchange) -> bool,
) -> Result<Graph, GraphError> {
    let har = agent_browser_core::session::walk_har(capture_dir, session);
    let trace = Trace::from_har(&har.to_string(), vec![]).map_err(|_| GraphError::NoTrace)?;
    crate::graph::build_full(std::slice::from_ref(&trace), is_target)
}

/// The walk's trace, for callers that want to inspect it first.
pub fn trace_from_walk(capture_dir: &Path, session: &str) -> Option<Trace> {
    let har = agent_browser_core::session::walk_har(capture_dir, session);
    Trace::from_har(&har.to_string(), vec![]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(!site_page("shop.example")(&trace.exchanges[0]) && site_page("shop.example")(&trace.exchanges[4]));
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
    fn site_suffixes_keep_the_registrable_domain() {
        assert_eq!(site_suffix("www.skyscanner.com.sg"), "skyscanner.com.sg");
        assert_eq!(site_suffix("www.carousell.sg"), "carousell.sg");
        assert_eq!(site_suffix("example.com"), "example.com");
    }
}
