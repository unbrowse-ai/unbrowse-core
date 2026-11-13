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

/// How much of a page's scripts a route carries. A page's bundle runs to megabytes (Trip.com's is 17 MB); the ones a
/// producer is written in are far smaller, and a route stays small enough to list and share.
const SCRIPTS_CAP: usize = 4_000_000;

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
    graph.scripts.extend(kept);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{Field, Step};
    use crate::slots::Loc;
    use crate::trace::Exchange;

    fn script(body: &str) -> Exchange {
        Exchange { initiator: None,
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
}
