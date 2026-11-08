//! Values the page's own code makes: the producer a walk recorded, and the bridge that runs it again.
//!
//! A site's anti-bot headers are computed by its scripts from the request and the page's session — an MD5 over the
//! request and a trace id, a `w-payload-source` from the site's cSign module, a `x-ctx-fvpc` from its fingerprint
//! script. The graph classes those fields `Computed` ("made by the page's own code; only a browser can produce it"),
//! and a step with one is run in the browser.
//!
//! The producer is in the walk: its scripts are captured, and the header it writes is named in one of them. This
//! module finds, for every computed field, the script and the place that writes it, and makes the field a
//! [`Class::Script`] carrying that producer. Replay then asks the transport for the value
//! ([`crate::replay::Fetch::sign_request`]): a transport with a signing bridge runs the producer — a sandbox, a page
//! kept warm — for any site, with no per-site code. A transport with no bridge answers `None`, and the call falls
//! back to the browser exactly as it did before.
//!
//! Nothing here knows a site's shape: a producer is whatever the walk's own code names.

use serde::{Deserialize, Serialize};

use crate::graph::{Class, Graph};
use crate::trace::Trace;

/// Where a walk's own code writes a value: the script, and the place in it. Kept so a route can say what produces the
/// value, and so a stale producer is found again by re-walking the same page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Producer {
    /// The script the walk fetched.
    pub script: String,
    /// Where in that script the value's own key sits: the code around it writes the value.
    pub at: usize,
}

/// A script the page loaded, kept on the route so a signing bridge can run it: its address, and its source.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Script {
    pub url: String,
    pub body: String,
}

/// An answer the walk's page got from a host of its own, kept on the route so the page's scripts can ask for it again
/// without a network at all: the data layer the page read, not the markup it painted. A bundle that boots from its
/// config (`getAppConfig.json`) finds the config the walk saw, and goes on to make the call it makes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    pub url: String,
    pub status: u16,
    pub mime: String,
    pub body: String,
}

/// How many of the page's own answers a route carries, and how much of them: the page's boot reads its config first,
/// and a route stays small enough to list and share.
const ANSWERS: usize = 40;
const ANSWERS_CAP: usize = 512 * 1024;
/// An answer a bundle boots from is a document of data, not a page: nothing above this is a config a script reads.
const ANSWER_MAX: usize = 256 * 1024;

/// How much of a page's scripts a route carries: its document's own scripts, in load order. A page's boot set is
/// everything its document names, not only the fragments that name a signature. Measured on Trip.com's results page:
/// 21 scripts, **7.8 MB** — `vendor`, `biz-common`, `list-ssr-gateway` and `list-main` are its entry bundles, and a
/// 4 MB cap cut exactly those, leaving the sandbox with three start-up calls and no flight list (0 errors, no call).
/// A route is bigger for it, and signs without a page.
const SCRIPTS_CAP: usize = 8_000_000;

/// The scripts a walk fetched that could hold a producer: site code, not a stylesheet or an image.
fn scripts(trace: &Trace) -> impl Iterator<Item = (&str, &str)> {
    trace.exchanges.iter().filter_map(|e| {
        let body = e.response_body.as_deref().filter(|b| !b.is_empty())?;
        let script = e.resource_type.as_deref() == Some("Script") || e.response_mime.contains("javascript") || e.response_mime.contains("ecmascript");
        script.then(|| (e.url.as_str(), body))
    })
}

/// The name a computed field writes: a header's own name, or a query/body key. Only a header is a producer a script
/// names by itself (a site writes `headers["x-sig"]`); a body key is data the page shapes, not a signature.
fn named(loc: &crate::slots::Loc) -> Option<&str> {
    match loc {
        crate::slots::Loc::Header(name) => Some(name),
        _ => None,
    }
}

/// The page's document, as the walk saw it: the page's own account of which scripts it boots. The walk's last main
/// document on the page's origin is the page; a walk that met a wall first kept the page it was let through to.
fn page_document<'a>(trace: &'a Trace, origin: &str) -> Option<&'a str> {
    trace
        .exchanges
        .iter()
        .rev()
        .filter(|e| e.is_main_document() && (origin.is_empty() || e.url.origin().ascii_serialization() == origin))
        .next()
        .or_else(|| trace.exchanges.iter().rev().find(|e| e.is_main_document()))
        .and_then(|e| e.response_body.as_deref())
}

/// Whether the page's document names `url`: the script tag it wrote, or the path it wrote for its own bundle. A hash
/// in a bundle's name makes the path alone the page's own declaration, wherever a content host serves it from.
fn names(html: &str, url: &str) -> bool {
    if html.contains(url) {
        return true;
    }
    let path = url::Url::parse(url).ok().map(|u| u.path().to_string()).unwrap_or_default();
    path.len() > 8 && html.contains(path.as_str())
}

/// Every computed field the walk's scripts can produce, made a [`Class::Script`]. Returns how many were found.
///
/// A field is rewritten only when a script the page loaded names it: the producer is the code around that name. A
/// computed field no script names stays `Computed`, and its step keeps going to the browser.
pub fn discover(graph: &mut Graph, trace: &Trace) -> usize {
    let scripts: Vec<(&str, &str)> = scripts(trace).collect();
    if scripts.is_empty() {
        return 0;
    }
    let mut found = 0;
    let mut kept: Vec<Script> = Vec::new();
    for step in &mut graph.steps {
        for field in &mut step.fields {
            // A value the page's code makes is either what the graph knows is computed, or one it saw once with no
            // source of its own (`Unconfirmed`): a signature is exactly that — a value that changed every walk.
            if !matches!(field.class, Class::Computed | Class::Unconfirmed { .. }) {
                continue;
            }
            let Some(name) = named(&field.loc) else { continue };
            let producer = scripts.iter().find_map(|(url, body)| {
                // The name as the site's code writes it, in quotes: `"x-traceid"` is not `"x-trace-id"`.
                let at = body.find(name).filter(|&at| {
                    let before = body[..at].chars().next_back();
                    let after = body[at + name.len()..].chars().next();
                    before.is_some_and(|c| c == '"' || c == '\'') && after.is_some_and(|c| c == '"' || c == '\'')
                })?;
                Some(Producer { script: url.to_string(), at })
            });
            let Some(producer) = producer else { continue };
            // The script that writes the value is what a signing bridge runs, so it rides on the route.
            if !kept.iter().any(|s| s.url == producer.script) {
                if let Some((url, body)) = scripts.iter().find(|(url, _)| *url == producer.script) {
                    if kept.iter().map(|s| s.body.len()).sum::<usize>() + body.len() <= SCRIPTS_CAP {
                        kept.push(Script { url: url.to_string(), body: body.to_string() });
                    }
                }
            }
            field.class = Class::Script { producer };
            found += 1;
        }
        // A step with nothing left to compute is a step plain HTTP can send.
        step.needs_browser = step.fields.iter().any(|f| f.class == Class::Computed);
    }
    // The page's own start-up: the scripts its document named, in the order the page loaded them, not only the
    // fragments that name a header. The app code that makes the call is what a producer lives in; a fragment alone
    // signs nothing. The document is the page's account of its own code, so this keeps a bundle a content host serves
    // (a CDN is where the site's own code lives) and drops a third party's. A chunk the entry loads later arrives
    // through the sandbox's own loader, over the runner line.
    let needs = graph.steps.iter().flat_map(|s| &s.fields).any(|f| matches!(f.class, Class::Script { .. } | Class::Computed));
    if needs {
        let document = page_document(trace, graph.page_origin.as_deref().unwrap_or_default());
        let mut bytes: usize = kept.iter().map(|s| s.body.len()).sum();
        let mut boot: Vec<Script> = Vec::new();
        for (url, body) in &scripts {
            if kept.iter().any(|s| s.url == *url) || boot.iter().any(|s| s.url == *url) {
                continue;
            }
            if !document.is_some_and(|html| names(html, url)) || bytes + body.len() > SCRIPTS_CAP {
                continue;
            }
            bytes += body.len();
            boot.push(Script { url: url.to_string(), body: body.to_string() });
        }
        let order = |u: &str| scripts.iter().position(|(x, _)| *x == u).unwrap_or(usize::MAX);
        kept.extend(boot);
        kept.sort_by_key(|s| order(&s.url));
    }
    graph.scripts.extend(kept);
    found
}

/// The data the page read while the walk ran it: the answers to its own calls, from hosts of its own site, that are
/// data rather than markup. A signing bridge answers these from the route — no network, no page to paint — so the
/// bundle's own start-up (`getAppConfig`, a locale table, a session's bootstrap) runs on what it read, and goes on to
/// make the call the route asks for. HTML is the fallback; this is the layer the call lives in.
///
/// Only a route that carries scripts keeps them: a route with no producer signs nothing, and needs no answers.
pub fn record(graph: &mut Graph, trace: &Trace, site: &str) -> usize {
    if graph.scripts.is_empty() || !graph.api.is_empty() {
        return 0;
    }
    let mut total = 0;
    for e in &trace.exchanges {
        if graph.api.len() >= ANSWERS || total >= ANSWERS_CAP {
            break;
        }
        let Some(body) = e.response_body.as_deref().filter(|b| !b.is_empty()) else { continue };
        if body.len() > ANSWER_MAX || !(200..300).contains(&e.status) {
            continue;
        }
        // Data a page's code reads: a call it made, answered with JSON. A document, an image or a stylesheet is not
        // what a bundle boots from, and the page's markup is carried separately (`page_html`), as the fallback.
        let asked_by_code = matches!(e.resource_type.as_deref(), Some("XHR") | Some("Fetch"));
        let data = e.response_mime.contains("json") || body.trim_start().starts_with('{') || body.trim_start().starts_with('[');
        if !(asked_by_code || e.response_mime.contains("json")) || !data {
            continue;
        }
        if let Some(host) = e.url.host_str() {
            if !site.is_empty() && !crate::identity::same_site(host, site) {
                continue;
            }
        }
        let url = e.url.as_str().to_string();
        if graph.api.iter().any(|a| a.url == url) {
            continue;
        }
        if total + body.len() > ANSWERS_CAP {
            break;
        }
        total += body.len();
        graph.api.push(Answer { url, status: e.status, mime: e.response_mime.clone(), body: body.to_string() });
    }
    graph.api.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{Field, Step};
    use crate::slots::Loc;
    use crate::trace::Exchange;

    fn script(body: &str) -> Exchange {
        Exchange {
            method: "GET".into(),
            url: "https://cdn.example/app.js".parse().unwrap(),
            request_headers: vec![],
            request_body: None,
            status: 200,
            response_headers: vec![("content-type".into(), "application/javascript".into())],
            response_body: Some(body.into()),
            response_mime: "application/javascript".into(),
            resource_type: Some("Script".into()),
            main_frame: None,
        }
    }

    fn served(url: &str, body: &str) -> Exchange {
        Exchange { url: url.parse().unwrap(), ..script(body) }
    }

    fn document(url: &str, html: &str) -> Exchange {
        Exchange {
            method: "GET".into(),
            url: url.parse().unwrap(),
            request_headers: vec![],
            request_body: None,
            status: 200,
            response_headers: vec![("content-type".into(), "text/html".into())],
            response_body: Some(html.into()),
            response_mime: "text/html".into(),
            resource_type: Some("Document".into()),
            main_frame: Some(true),
        }
    }

    fn step_with(class: Class, name: &str) -> Step {
        Step {
            exchange: 0,
            method: "POST".into(),
            status: 200,
            url: "https://shop.example/api/search".into(),
            needs_browser: true,
            response_shape: None,
            sets_cookie: false,
            on_load: true,
            foreign: false,
            held: vec![],
            reads_page: false,
            fields: vec![Field { loc: Loc::Header(name.into()), class }],
            body: None,
        }
    }

    /// The walk's own code names the header: the producer is found and the field becomes a script, so the step no
    /// longer needs a browser — and nothing here knows the site.
    #[test]
    fn a_header_the_pages_code_names_is_a_script_producer() {
        let body = r#"function add(t){var r=(0,n.md5)(t.body);t.headers["x-sig"]=window.sign(r)}"#;
        let trace = Trace { exchanges: vec![script(body)], inputs: vec![] };
        let mut graph = Graph { steps: vec![step_with(Class::Computed, "x-sig")], provisional: false, page_origin: None, ..Graph::default() };
        assert_eq!(discover(&mut graph, &trace), 1);
        let class = &graph.steps[0].fields[0].class;
        assert!(matches!(class, Class::Script { producer } if producer.script == "https://cdn.example/app.js" && producer.at == body.find("x-sig").unwrap()), "{class:?}");
        assert!(!graph.steps[0].needs_browser);
        // The producer's own script rides on the route, so a signing bridge can run it without the walk.
        assert_eq!(graph.scripts.len(), 1);
        assert_eq!(graph.scripts[0].url, "https://cdn.example/app.js");
        assert!(graph.scripts[0].body.contains("x-sig"));
    }

    /// A name only inside a longer word (`x-sig` in `x-signature`) is no producer, and neither is a computed field no
    /// script names: both stay computed, and the step still goes to the browser.
    #[test]
    fn a_name_that_is_not_the_code_name_is_no_producer() {
        let body = r#"var a={["x-signed"]:1};headers["other"]=2"#;
        let trace = Trace { exchanges: vec![script(body)], inputs: vec![] };
        let mut graph = Graph { steps: vec![step_with(Class::Computed, "x-sig")], provisional: false, page_origin: None, ..Graph::default() };
        assert_eq!(discover(&mut graph, &trace), 0);
        assert_eq!(graph.steps[0].fields[0].class, Class::Computed);
        assert!(graph.steps[0].needs_browser);
    }

    /// A step whose only computed field is found becomes plain HTTP; one with another computed field still needs the
    /// browser. A script the walk never fetched produces nothing.
    #[test]
    fn only_a_step_with_nothing_left_to_compute_is_sent_plain() {
        let trace = Trace { exchanges: vec![script(r#"headers["x-sig"]="1";headers["x-other"]="2""#)], inputs: vec![] };
        let mut mixed = step_with(Class::Computed, "x-sig");
        mixed.fields.push(Field { loc: Loc::Header("x-other".into()), class: Class::Computed });
        let mut graph = Graph { steps: vec![mixed], provisional: false, page_origin: None, ..Graph::default() };
        assert_eq!(discover(&mut graph, &trace), 2, "both headers are named");
        assert!(!graph.steps[0].needs_browser);

        let none = Trace { exchanges: vec![], inputs: vec![] };
        let mut graph = Graph { steps: vec![step_with(Class::Computed, "x-sig")], provisional: false, page_origin: None, ..Graph::default() };
        assert_eq!(discover(&mut graph, &none), 0);
        assert!(graph.steps[0].needs_browser);
    }


    /// The data the page read rides on the route, beside its scripts, and the page's markup does not: a bundle boots
    /// from its own answers, so a call the page made for its config is kept and a document or an image is not.
    #[test]
    fn the_pages_own_data_answers_ride_on_the_route() {
        let json = Exchange {
            method: "POST".into(),
            url: "https://shop.example/restapi/getAppConfig.json".parse().unwrap(),
            request_headers: vec![],
            request_body: Some("{}".into()),
            status: 200,
            response_headers: vec![("content-type".into(), "application/json".into())],
            response_body: Some(r#"{"sig":"1"}"#.into()),
            response_mime: "application/json".into(),
            resource_type: Some("XHR".into()),
            main_frame: None,
        };
        let markup = Exchange {
            method: "GET".into(),
            url: "https://shop.example/chunk.html".parse().unwrap(),
            request_headers: vec![],
            request_body: None,
            status: 200,
            response_headers: vec![("content-type".into(), "text/html".into())],
            response_body: Some("<html><body>painted</body></html>".into()),
            response_mime: "text/html".into(),
            resource_type: Some("XHR".into()),
            main_frame: None,
        };
        let third = Exchange {
            method: "GET".into(),
            url: "https://ads.other.example/cfg.json".parse().unwrap(),
            request_headers: vec![],
            request_body: None,
            status: 200,
            response_headers: vec![("content-type".into(), "application/json".into())],
            response_body: Some(r#"{"ad":1}"#.into()),
            response_mime: "application/json".into(),
            resource_type: Some("XHR".into()),
            main_frame: None,
        };
        let trace = Trace { exchanges: vec![json, markup, third], inputs: vec![] };
        let mut graph = Graph {
            steps: vec![step_with(Class::Computed, "x-sig")],
            provisional: false,
            page_origin: Some("https://shop.example".into()),
            scripts: vec![Script { url: "https://cdn.shop.example/app.js".into(), body: "var a=1".into() }],
            ..Graph::default()
        };
        assert_eq!(record(&mut graph, &trace, "shop.example"), 1, "the page's own data, not markup, not a third party: {:?}", graph.api.iter().map(|a| &a.url).collect::<Vec<_>>());
        assert_eq!(graph.api[0].url, "https://shop.example/restapi/getAppConfig.json");
        assert_eq!(graph.api[0].body, r#"{"sig":"1"}"#);
    }

    /// The page's own document names the scripts it boots: those ride on the route in load order, wherever a content
    /// host serves them from, and a third party's do not. This is what a signing bridge runs to get the app's own
    /// start-up, which is the code that makes the call.
    #[test]
    fn the_pages_own_boot_scripts_ride_in_load_order_and_a_third_partys_do_not() {
        let html = r#"<html><head>
            <script src="https://cdn.shop-cdn.example/b.9f8e7d.js"></script>
            <script src="https://cdn.shop-cdn.example/a.1a2b3c.js"></script>
        </head></html>"#;
        let trace = Trace {
            exchanges: vec![
                document("https://shop.example/search", html),
                served("https://ads.tracker.example/t.js", "var ad=1"),
                served("https://cdn.shop-cdn.example/b.9f8e7d.js", "var b=1"),
                served("https://cdn.shop-cdn.example/a.1a2b3c.js", "var a=1"),
            ],
            inputs: vec![],
        };
        let mut graph = Graph {
            steps: vec![step_with(Class::Computed, "x-sig")],
            provisional: false,
            page_origin: Some("https://shop.example".into()),
            ..Graph::default()
        };
        discover(&mut graph, &trace);
        let kept: Vec<&str> = graph.scripts.iter().map(|s| s.url.as_str()).collect();
        assert_eq!(kept, vec!["https://cdn.shop-cdn.example/b.9f8e7d.js", "https://cdn.shop-cdn.example/a.1a2b3c.js"], "the document names both, in the order the page loaded them");
    }

    /// A page that names no script cannot say which are its own: the sandbox carries only the producer the walk found,
    /// rather than guessing at a host.
    #[test]
    fn a_document_that_names_no_script_carries_only_the_producer() {
        let trace = Trace {
            exchanges: vec![
                document("https://shop.example/search", "<html><body>app</body></html>"),
                served("https://cdn.other.example/t.js", "var t=1"),
            ],
            inputs: vec![],
        };
        let mut graph = Graph {
            steps: vec![step_with(Class::Computed, "x-sig")],
            provisional: false,
            page_origin: Some("https://shop.example".into()),
            ..Graph::default()
        };
        discover(&mut graph, &trace);
        assert!(graph.scripts.is_empty(), "{:?}", graph.scripts.iter().map(|s| &s.url).collect::<Vec<_>>());
    }

    /// A route carries a page's scripts up to its cap, in load order: the ones past it stay in the walk.
    #[test]
    fn the_boot_scripts_stop_at_the_routes_cap() {
        let big = "x".repeat(SCRIPTS_CAP / 2 + 9);
        let html = r#"<script src="/one.aaaaaaaa.js"></script><script src="/two.bbbbbbbb.js"></script>"#;
        let trace = Trace {
            exchanges: vec![
                document("https://shop.example/search", html),
                served("https://shop.example/one.aaaaaaaa.js", &big),
                served("https://shop.example/two.bbbbbbbb.js", &big),
            ],
            inputs: vec![],
        };
        let mut graph = Graph {
            steps: vec![step_with(Class::Computed, "x-sig")],
            provisional: false,
            page_origin: Some("https://shop.example".into()),
            ..Graph::default()
        };
        discover(&mut graph, &trace);
        assert_eq!(graph.scripts.len(), 1, "the second would pass the cap");
        assert_eq!(graph.scripts[0].url, "https://shop.example/one.aaaaaaaa.js");
    }
}
