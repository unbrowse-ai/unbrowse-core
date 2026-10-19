//! Learning a route from a walk: the harness-level pipeline.
//!
//! The browser walks once (in-process, `agent_browser_core::session::mint`),
//! the walk is a trace, and the trace is a route graph. This module is the
//! seam between those — no CLI, no daemon, no HAR files on disk.

use std::path::Path;

use crate::graph::{build, Graph, GraphError};
use crate::trace::{Exchange, Trace};

/// Hosts that are challenge vendors, not the site: a route's goal is never
/// one of these, and their steps are the gate to satisfy on the way.
pub const GATEKEEPER_HOSTS: &[&str] = &[
    "px-cloud.net",
    "perimeterx",
    "datadome",
    "kasada",
    "queue-it",
    "cloudflare",
    "akamai",
    "awswaf",
    "hcaptcha",
    "recaptcha",
    "cloudfront",
    "turnstile",
];

/// Is this host a challenge vendor rather than the site itself?
pub fn is_gatekeeper(host: &str) -> bool {
    GATEKEEPER_HOSTS.iter().any(|g| host.contains(g))
}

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

/// The goal of a route: the site's own page. The last document served by a
/// host that belongs to the site (any redirects followed), never a gate.
pub fn site_page(site: &str) -> impl Fn(&Exchange) -> bool + '_ {
    move |e: &Exchange| {
        let host = e.url.host_str().unwrap_or_default();
        e.resource_type.as_deref() == Some("Document")
            && host.ends_with(site)
            && !is_gatekeeper(host)
    }
}

/// Where the walk actually landed: the site suffix of the last document that
/// is not a gatekeeper's.
pub fn landed_site(trace: &Trace) -> Option<String> {
    // The FIRST document is the navigation the walk performed (after any
    // redirect). Later documents are third-party iframes — ads, consent
    // frames — which are not where the walk landed.
    trace
        .exchanges
        .iter()
        .filter(|e| matches!(e.url.scheme(), "http" | "https"))
        .filter(|e| e.resource_type.as_deref() == Some("Document"))
        .filter_map(|e| e.url.host_str().map(|h| h.to_string()))
        .filter(|h| !is_gatekeeper(h))
        .next()
        .map(|h| site_suffix(&h))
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

    #[test]
    fn gatekeepers_are_recognised() {
        assert!(is_gatekeeper("js.px-cloud.net"));
        assert!(is_gatekeeper("challenges.cloudflare.com"));
        assert!(is_gatekeeper("c4e6f7a0ab3e.captcha.awswaf.com"));
        assert!(!is_gatekeeper("www.skyscanner.net"));
        assert!(!is_gatekeeper("www.carousell.sg"));
    }

    #[test]
    fn site_suffixes_keep_the_registrable_domain() {
        assert_eq!(site_suffix("www.skyscanner.com.sg"), "skyscanner.com.sg");
        assert_eq!(site_suffix("www.carousell.sg"), "carousell.sg");
        assert_eq!(site_suffix("example.com"), "example.com");
    }
}
