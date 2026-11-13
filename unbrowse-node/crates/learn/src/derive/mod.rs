//! Derivations (`learn.derivation`): what a made value is made from and how, with the recorded pairs that prove it.
//!
//! A page's code makes some of what it sends: a clock reading, a digest of the request. Seen once, such a value has
//! no source in any answer, and a route that sent the walk's own again would send a stale time and a signature of
//! another request. [`discover`] reads each such value off the walk: a reading of the clock taken as the request was
//! sent is made anew on every call, and a value shaped like a standard digest is searched for as that digest of what
//! the same request sends and the text the page's script holds near where it writes the value ([`search`]). A
//! derivation is kept only when it reproduces the walk's own value exactly, and it carries that pair with it, so a
//! route can check itself with no site to ask.

pub mod expr;
pub mod search;

use serde::{Deserialize, Serialize};

pub use expr::{Alg, Expr, Out, Part, Request};

use crate::graph::{Class, Graph};
use crate::slots::{slots, Loc};
use crate::trace::{Exchange, Trace};

/// How a value is made. One kind today: an expression of standard operations, which the node evaluates itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "by", rename_all = "snake_case")]
pub enum Derivation {
    Expr { expr: Expr },
}

impl Derivation {
    pub fn make(&self, request: &Request) -> Option<String> {
        match self {
            Derivation::Expr { expr } => expr.make(request),
        }
    }

    /// The rung a value made this way is made at (`learn.rung`).
    pub fn rung(&self) -> crate::rung::Rung {
        match self {
            Derivation::Expr { .. } => crate::rung::Rung::Expression,
        }
    }

    /// Whether it reproduces every recorded pair. One with no pair proves nothing, and holds nothing.
    pub fn holds(&self, vectors: &[Vector]) -> bool {
        !vectors.is_empty() && vectors.iter().all(|v| v.request(|r| self.make(r)).as_deref() == Some(v.output.as_str()))
    }
}

/// A recorded pair: a request as it was sent, and the value the page's code made for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Vector {
    pub method: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Every value the request sent but the made one, by where it sat.
    pub sent: Vec<(Loc, String)>,
    /// The value made for it.
    pub output: String,
}

impl Vector {
    /// The pair of a walked exchange and the value it sent at `loc`.
    pub fn of(ex: &Exchange, loc: &Loc, output: &str) -> Vector {
        Vector {
            method: ex.method.clone(),
            url: ex.url.to_string(),
            body: ex.request_body.clone(),
            sent: slots(ex).into_iter().filter(|s| &s.loc != loc).map(|s| (s.loc, s.value)).collect(),
            output: output.to_string(),
        }
    }

    /// Runs `with` on the request the pair recorded. None when its address no longer reads as one.
    pub fn request<T>(&self, with: impl FnOnce(&Request) -> Option<T>) -> Option<T> {
        let url: url::Url = self.url.parse().ok()?;
        with(&Request { method: &self.method, url: &url, body: self.body.as_deref(), sent: &self.sent })
    }
}

/// Reads the values a page's code made off the walk, for every value of the graph seen once with no source: a clock
/// reading becomes one made anew on each call, and a digest the search explains becomes a derivation with the walk's
/// own pair. `trace` is the one the graph was built from (its steps name its exchanges); `walked` is the whole walk,
/// scripts and all, where the text a page's code holds is read from. A value nothing explains is left as it was.
pub fn discover(graph: &mut Graph, trace: &Trace, walked: &Trace) {
    for step in &mut graph.steps {
        // The walk's exchange a value was seen in: the one of the step's method that sent that value there. A graph
        // numbers its steps' exchanges after setting some of the walk aside, so the value itself is what finds it.
        let seen_in = |loc: &Loc, value: &str| {
            trace.exchanges.iter().rposition(|e| e.method == step.method && slots(e).iter().any(|s| &s.loc == loc && s.value == value))
        };
        let mut found: Vec<(usize, Class)> = Vec::new();
        for (n, f) in step.fields.iter().enumerate().filter(|(_, f)| !matches!(f.loc, Loc::Cookie(_))) {
            let Class::Unconfirmed { value } = &f.class else { continue };
            let Some(i) = seen_in(&f.loc, value) else { continue };
            if let Some(clock) = crate::fresh::a_reading_at(trace, i, value) {
                found.push((n, Class::Fresh { value: value.clone(), id: value.clone(), clock }));
                continue;
            }
            if !matches!(f.loc, Loc::Header(_)) {
                continue;
            }
            let vector = Vector::of(&trace.exchanges[i], &f.loc, value);
            let Some(expr) = search::digest(&vector, &f.loc, walked) else { continue };
            let derivation = Derivation::Expr { expr };
            if derivation.holds(std::slice::from_ref(&vector)) {
                found.push((n, Class::Made { derivation, vectors: vec![vector] }));
            }
        }
        for (n, class) in found {
            step.fields[n].class = class;
        }
    }
}

/// Why a graph's derivations don't all hold on the pairs they carry, if any doesn't: checked with no site to ask.
pub fn check(graph: &Graph) -> Result<(), String> {
    for (n, step) in graph.steps.iter().enumerate() {
        for f in &step.fields {
            if let Class::Made { derivation, vectors } = &f.class {
                if !derivation.holds(vectors) {
                    return Err(format!("step {} of {}: the value at {} is no longer made the way the walk made it", n + 1, graph.steps.len(), f.loc));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;

    fn exchange(method: &str, url: &str, headers: &[(&str, &str)], kind: &str, mime: &str, body: &str) -> Exchange {
        Exchange { initiator: None,
            method: method.into(),
            url: url.parse().unwrap(),
            request_headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            request_body: None,
            status: 200,
            response_headers: vec![("date".into(), "Thu, 12 Nov 2026 15:00:00 GMT".into())],
            response_body: Some(body.into()),
            response_mime: mime.into(),
            resource_type: Some(kind.into()),
            main_frame: None,
        }
    }

    /// The walk of a page that signs its search: a clock reading in one header, and in another the SHA-256 of the
    /// reading, the caller's word and a key the page's script holds.
    fn signed_walk(ts: &str, q: &str) -> Trace {
        let page = r#"<html><body><script>
            var ts = String(Date.now());
            crypto.subtle.digest('SHA-256', new TextEncoder().encode(ts + ':' + q + ':shop-key')).then(function (buf) {
              return fetch('/api/search?q=' + encodeURIComponent(q), { headers: { 'x-ts': ts, 'x-sig': hex(buf) } });
            });
        </script></body></html>"#;
        let sig = hex::encode(sha2::Sha256::digest(format!("{ts}:{q}:shop-key").as_bytes()));
        Trace {
            exchanges: vec![
                exchange("GET", &format!("https://shop.example/search?q={q}"), &[], "Document", "text/html", page),
                exchange("GET", &format!("https://shop.example/api/search?q={q}"), &[("x-ts", ts), ("x-sig", &sig)], "Fetch", "application/json", r#"{"results":[{"title":"one"}]}"#),
            ],
            inputs: vec![],
        }
    }

    /// 2026-11-12 15:00:00 GMT, in milliseconds: the moment the walk's answers are dated.
    const WALKED_AT: &str = "1794495600000";

    fn graph_of(trace: &Trace) -> Graph {
        crate::graph::build(std::slice::from_ref(trace), |e| e.url.path() == "/api/search").unwrap()
    }

    fn class_at<'g>(g: &'g Graph, header: &str) -> &'g Class {
        &g.steps.last().unwrap().fields.iter().find(|f| f.loc == Loc::Header(header.into())).unwrap_or_else(|| panic!("no field for {header}: {}", g.describe())).class
    }

    /// A header hashed from the clock, the caller's word and a key in the script is read off one walk as what it is:
    /// the clock reading is made anew for each call, and the signature is that digest of them, with the walk's own
    /// request and value as the pair that proves it. Neither is taken for a session's token.
    #[test]
    fn a_header_hashed_from_the_clock_the_callers_word_and_a_key_in_the_script_is_found() {
        let walk = signed_walk(WALKED_AT, "kettle");
        let mut g = graph_of(&walk);
        assert!(matches!(class_at(&g, "x-sig"), Class::Unconfirmed { .. }), "seen once, it has no source: {}", g.describe());
        discover(&mut g, &walk, &walk);
        assert!(matches!(class_at(&g, "x-ts"), Class::Fresh { id, .. } if id == WALKED_AT), "{:?}", class_at(&g, "x-ts"));
        let Class::Made { derivation, vectors } = class_at(&g, "x-sig") else { panic!("the signature was not explained: {:?}", class_at(&g, "x-sig")) };
        assert_eq!(derivation.rung(), crate::rung::Rung::Expression);
        assert_eq!(vectors.len(), 1, "the walk's own pair");
        assert!(derivation.holds(vectors));
        assert_eq!(check(&g), Ok(()));
        // The same way makes the signature of another request: another word, at another time.
        let later = signed_walk("1794495999000", "teapot");
        let theirs = Vector::of(&later.exchanges[1], &Loc::Header("x-sig".into()), later.exchanges[1].request_headers.iter().find(|(k, _)| k == "x-sig").map(|(_, v)| v.as_str()).unwrap());
        assert!(derivation.holds(std::slice::from_ref(&theirs)), "{derivation:?}");
    }

    /// A route checks its own derivations with no site to ask: each is run on the pairs it carries. A route with none
    /// has nothing to fail, and one written to disk and read back checks the same.
    #[test]
    fn a_route_checks_its_own_derivations_offline() {
        let walk = signed_walk(WALKED_AT, "kettle");
        let mut g = graph_of(&walk);
        assert_eq!(check(&g), Ok(()), "a route with no derivation has none to fail");
        discover(&mut g, &walk, &walk);
        assert_eq!(check(&g), Ok(()));
        let read_back: Graph = serde_json::from_str(&serde_json::to_string(&g).unwrap()).unwrap();
        assert!(matches!(class_at(&read_back, "x-sig"), Class::Made { vectors, .. } if vectors.len() == 1), "the pair rides with the route");
        assert_eq!(check(&read_back), Ok(()));
    }

    /// A route written before derivations existed still loads, and runs as it did: a value with a producer in the
    /// page's script stays that, and nothing about it is a derivation.
    #[test]
    fn an_old_route_with_script_fields_still_loads() {
        let old: Graph = serde_json::from_value(serde_json::json!({
            "steps": [{
                "exchange": 0, "method": "POST", "status": 200, "url": "https://shop.example/api/search", "needs_browser": false,
                "fields": [
                    { "loc": { "in": "header", "key": "x-sig" }, "class": "script", "producer": { "script": "https://cdn.shop.example/app.js", "at": 42 } },
                    { "loc": { "in": "header", "key": "x-key" }, "class": "computed" },
                    { "loc": { "in": "header", "key": "content-type" }, "class": "constant", "value": "application/json" }
                ]
            }],
            "provisional": false
        }))
        .expect("an old route reads");
        assert!(matches!(class_at(&old, "x-sig"), Class::Script { .. }));
        assert!(matches!(class_at(&old, "x-key"), Class::Computed));
        assert_eq!(check(&old), Ok(()));
        let again = serde_json::to_value(&old).unwrap();
        assert!(!again.to_string().contains("derivation"), "writing it back adds nothing: {again}");
    }

    /// A derivation is kept only while it reproduces every pair it carries: one whose pair says another value fails
    /// the route's own check, with no site asked.
    #[test]
    fn a_route_whose_vector_no_longer_holds_fails_its_check() {
        let walk = signed_walk(WALKED_AT, "kettle");
        let mut g = graph_of(&walk);
        discover(&mut g, &walk, &walk);
        assert_eq!(check(&g), Ok(()));
        for f in g.steps.iter_mut().flat_map(|s| s.fields.iter_mut()) {
            if let Class::Made { vectors, .. } = &mut f.class {
                vectors[0].output = "0".repeat(64);
            }
        }
        let why = check(&g).unwrap_err();
        assert!(why.contains("header x-sig"), "{why}");
        // And a derivation with no pair at all proves nothing.
        let none = Derivation::Expr { expr: Expr::Text { text: "x".into() } };
        assert!(!none.holds(&[]));
    }

    /// A digest nothing the walk shows explains stays what it was: seen once, with no source. It is never guessed.
    #[test]
    fn a_digest_the_walk_does_not_explain_is_left_as_it_was() {
        let mut walk = signed_walk(WALKED_AT, "kettle");
        // The page's key is not in anything the walk fetched: the script that holds it never loaded.
        walk.exchanges[0].response_body = Some("<html><body><script src=\"/app.js\"></script></body></html>".into());
        let mut g = graph_of(&walk);
        discover(&mut g, &walk, &walk);
        assert!(matches!(class_at(&g, "x-sig"), Class::Unconfirmed { .. }), "{:?}", class_at(&g, "x-sig"));
        assert!(matches!(class_at(&g, "x-ts"), Class::Fresh { .. }), "the clock reading is still the clock's");
        // A token that is no digest is not searched at all.
        let v = Vector { method: "GET".into(), url: "https://shop.example/api".into(), body: None, sent: vec![], output: "tok_live_abcdefghijklmnop".into() };
        assert_eq!(search::digest(&v, &Loc::Header("x-token".into()), &walk), None);
    }

    /// A value that reads as the clock but was handed over by an earlier answer is the site's, not the page's clock.
    #[test]
    fn a_clock_reading_an_answer_carried_is_not_made_anew() {
        let mut walk = signed_walk(WALKED_AT, "kettle");
        walk.exchanges[0].response_body = Some(format!("<html><body><script>var issued = '{WALKED_AT}';</script></body></html>"));
        assert_eq!(crate::fresh::a_reading_at(&walk, 1, WALKED_AT), None);
        assert_eq!(crate::fresh::a_reading_at(&signed_walk(WALKED_AT, "kettle"), 1, WALKED_AT), Some(crate::fresh::Clock::Millis));
        assert_eq!(crate::fresh::a_reading_at(&signed_walk(WALKED_AT, "kettle"), 1, "1694495600000"), None, "a reading from another year is not this request's");
    }
}
