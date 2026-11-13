//! A route's graph as a body of holes and ways (`unbrowse_route`), and the world a call fills that body in.
//!
//! The rebuild (`docs/REBUILD.md`) learns to one body and calls from it. Until the learner writes that body itself,
//! every route the node holds is a [`Graph`], and [`from_graph`] says the same thing in the body's words: each way a
//! value is made today (`graph::Class`, a caller's value held in a longer one, a signature's recipe) is an
//! expression, and each place replay quietly sent nothing or fell back to the jar is a second way of the same hole.
//!
//! [`shadow`] holds the two to each other. While a replay runs, the body made from its graph is filled for the same
//! call, and the request it builds must be the request replay built, byte for byte. Nothing is sent twice: the body
//! is filled from the replies replay already has. In this crate's own tests a difference fails the test, so every
//! test of replay is a test of the filler; in a running node it is a line in the log, and only when
//! `UNBROWSE_FILL_SHADOW` is set.

use std::collections::HashMap;

use unbrowse_route as route;
use unbrowse_route::{Expr, Place, Way};

use crate::graph::{Body, Class, Graph, Held, Step, Wrap, Written};
use crate::provenance::At;
use crate::replay::{Fetch, ReplayError, Request};
use crate::signing::{Algo, Part, Recipe};
use crate::slots::Loc;
use crate::trace::Exchange;

/// A step's name in the body made from a graph: the exchange its replies are kept under.
pub fn step_id(exchange: usize) -> String {
    format!("x{exchange}")
}

pub(crate) fn exchange_of(step: &str) -> Option<usize> {
    step.strip_prefix('x')?.parse().ok()
}

pub fn place_of(loc: &Loc) -> Place {
    match loc {
        Loc::Path(i) => Place::Path(*i),
        Loc::Query(k) => Place::Query(k.clone()),
        Loc::Header(k) => Place::Header(k.clone()),
        Loc::Cookie(k) => Place::Cookie(k.clone()),
        Loc::Json(p) => Place::Json(p.clone()),
        Loc::Form(k) => Place::Form(k.clone()),
        Loc::Part(n, p) => Place::Part(n.clone(), p.clone()),
        Loc::Url => Place::Url,
    }
}

pub(crate) fn at_of(at: &At) -> route::At {
    match at {
        At::Json { pointer } => route::At::Json { pointer: pointer.clone() },
        At::Header { name } => route::At::Header { name: name.clone() },
        At::SetCookie { name } => route::At::SetCookie { name: name.clone() },
        At::Text { before, after, nth } => route::At::Text { before: before.clone(), after: after.clone(), nth: *nth },
    }
}

pub(crate) fn at_back(at: &route::At) -> At {
    match at {
        route::At::Json { pointer } => At::Json { pointer: pointer.clone() },
        route::At::Header { name } => At::Header { name: name.clone() },
        route::At::SetCookie { name } => At::SetCookie { name: name.clone() },
        route::At::Text { before, after, nth } => At::Text { before: before.clone(), after: after.clone(), nth: *nth },
    }
}

fn how_of(written: Written) -> route::How {
    match written {
        Written::Plain => route::How::Plain,
        Written::Json => route::How::Json,
        Written::Percent => route::How::Percent,
        Written::Plus => route::How::Plus,
        Written::Upper => route::How::Upper,
        Written::Lower => route::How::Lower,
        Written::Dashed => route::How::Dashed,
    }
}

fn wrap_of(wrap: Wrap) -> route::Wrap {
    match wrap {
        Wrap::Base64 => route::Wrap::Base64,
        Wrap::Base64NoPad => route::Wrap::Base64NoPad,
        Wrap::Base64Url => route::Wrap::Base64Url,
        Wrap::Base64UrlNoPad => route::Wrap::Base64UrlNoPad,
    }
}

fn algo_of(algo: Algo) -> route::Algo {
    match algo {
        Algo::Md5 => route::Algo::Md5,
        Algo::Sha1 => route::Algo::Sha1,
        Algo::Sha256 => route::Algo::Sha256,
    }
}

/// A recipe as what it is: a digest over parts of the request and the session, joined.
pub fn recipe_expr(recipe: &Recipe) -> Expr {
    let sent = |part: route::Sent| Expr::Sent { part };
    let parts = recipe
        .parts
        .iter()
        .map(|part| match part {
            Part::Path => sent(route::Sent::Path),
            Part::Method => sent(route::Sent::Method),
            Part::Body => sent(route::Sent::Body),
            Part::Cookie { name } => sent(route::Sent::Cookie(name.clone())),
            Part::Constant { value } => Expr::text(value.as_str()),
            Part::Fresh { template } => Expr::Stamp { form: template.clone() },
            Part::Query { key } => sent(route::Sent::Query(key.clone())),
            Part::CookiePiece { name, separator, index } => Expr::Piece { of: Box::new(sent(route::Sent::Cookie(name.clone()))), split: separator.clone(), index: *index },
        })
        .collect();
    Expr::Hash { algo: algo_of(recipe.algo), of: Box::new(Expr::Join { parts, with: recipe.separator.clone() }) }
}

/// The ways one field of a step is made, cheapest first.
fn ways_of(graph: &Graph, step: &Step, loc: &Loc, class: &Class, open: &mut bool) -> Vec<Way> {
    let way = |rung: u8, expr: Expr| Way { rung, expr };
    let nothing = |after: Option<usize>| Way { rung: 0, expr: Expr::Nothing { after: after.map(step_id) } };
    match class {
        Class::Input { name, default, optional, .. } => vec![way(0, Expr::Slot { name: name.clone(), or: default.clone(), optional: *optional })],
        // A cookie another node's body names is the owner's only where the jar's cookies go.
        Class::Minted { name } => vec![way(0, Expr::Cookie { name: name.clone(), here: step.foreign && matches!(loc, Loc::Cookie(_)) })],
        Class::Constant { value, .. } => vec![way(0, Expr::text(value.as_str()))],
        Class::Unconfirmed { value } => {
            *open = true;
            vec![way(0, Expr::text(value.as_str()))]
        }
        Class::Derived { origin } => {
            let read = Expr::Read { step: step_id(origin.exchange), at: at_of(&origin.at) };
            let read = match &origin.wrap {
                Some((before, after)) => Expr::Join { parts: vec![Expr::text(before.as_str()), read, Expr::text(after.as_str())], with: String::new() },
                None => read,
            };
            let mut ways = vec![way(0, read)];
            // What a call does when the reply does not hold the value, each a way of its own. A cookie is the
            // session's, and the jar's copy stands in. A step the page makes takes the page's request whole. A leaf
            // the request's own template leaves empty is sent empty. A list read off a shorter list is shorter. A
            // header a reply's header filled is left out when that step was answered another way.
            match loc {
                Loc::Cookie(name) => ways.push(way(0, Expr::Cookie { name: name.clone(), here: true })),
                _ if graph.page.is_some() && step.is_page_signed() => ways.push(nothing(None)),
                _ if crate::replay::template_is_null(step, loc) => ways.push(nothing(None)),
                _ if crate::replay::follows_a_list(step, loc, origin.exchange) => ways.push(nothing(Some(origin.exchange))),
                Loc::Header(_) if matches!(origin.at, At::Header { .. }) => ways.push(nothing(Some(origin.exchange))),
                _ => {}
            }
            ways
        }
        // The page's own code makes it, and the step's request is the page's (rung 3 and below): nothing of this
        // body's is sent in its place.
        Class::Computed | Class::Script { .. } => vec![Way { rung: 3, expr: Expr::Nothing { after: None } }],
        Class::Piece { input, from, len } => vec![way(0, Expr::Slice { of: Box::new(Expr::Given { name: input.clone() }), from: *from, len: *len })],
        Class::Recipe { recipe } => vec![way(1, recipe_expr(recipe))],
        Class::Generated { program, evidence } => vec![way(2, Expr::Program { source: program.clone(), evidence: serde_json::to_value(evidence).ok() })],
        Class::Fresh { value, id, clock } => {
            let clock = match clock {
                crate::fresh::Clock::Millis => route::Clock::Millis,
                crate::fresh::Clock::Seconds => route::Clock::Seconds,
            };
            if id.is_empty() {
                return vec![way(0, Expr::text(value.as_str()))];
            }
            // The walked value with a new reading wherever the walk's id stood.
            let mut parts = Vec::new();
            for (n, piece) in value.split(id.as_str()).enumerate() {
                if n > 0 {
                    parts.push(Expr::Fresh { id: id.clone(), clock });
                }
                if !piece.is_empty() {
                    parts.push(Expr::text(piece));
                }
            }
            vec![way(0, Expr::Join { parts, with: String::new() })]
        }
        Class::File { name, of } => {
            let fact = match of {
                crate::upload::FileFact::Size => route::FileFact::Size,
                crate::upload::FileFact::Name => route::FileFact::Name,
            };
            vec![way(0, Expr::File { slot: name.clone(), fact })]
        }
    }
}

/// `expr` with what the caller gives now written where the walk's own value stood inside it.
fn held_in(expr: Expr, held: &Held) -> Expr {
    Expr::Swap {
        within: Box::new(expr),
        was: held.sits.clone(),
        now: Box::new(Expr::Written { of: Box::new(Expr::Given { name: held.input.clone() }), how: how_of(held.written) }),
        inside: held.inside.map(wrap_of),
    }
}

fn form_of(step: &Step, body: &Body) -> route::Form {
    match body {
        Body::Json { template, types } => route::Form::Json { template: template.clone(), types: types.clone(), follows: crate::replay::followed_lists(step) },
        Body::Form { fields } => route::Form::Fields { fields: fields.clone() },
        Body::Multipart { boundary, parts } => route::Form::Multipart {
            boundary: boundary.clone(),
            parts: parts
                .iter()
                .map(|p| route::Part { name: p.name.clone(), filename: p.filename.clone(), content_type: p.content_type.clone(), text: p.text.clone(), json: p.json.clone(), types: p.types.clone() })
                .collect(),
        },
        Body::Other => route::Form::Other,
        Body::Upload { input, protocol, content_type } => route::Form::Upload { slot: input.clone(), protocol: serde_json::to_value(protocol).unwrap_or_default(), content_type: content_type.clone() },
    }
}

/// One step of a graph as a step of a body.
pub fn step_of(graph: &Graph, step: &Step) -> route::Step {
    let holes = step
        .fields
        .iter()
        .map(|f| {
            let mut open = false;
            let mut ways = ways_of(graph, step, &f.loc, &f.class, &mut open);
            let held: Vec<&Held> = step.held.iter().filter(|h| h.loc == f.loc).collect();
            for way in ways.iter_mut().filter(|w| !w.expr.reads_the_request()) {
                for h in &held {
                    way.expr = held_in(std::mem::replace(&mut way.expr, Expr::Nothing { after: None }), h);
                }
            }
            route::Hole { at: place_of(&f.loc), ways, over: !held.is_empty(), open }
        })
        .collect();
    route::Step {
        id: step_id(step.exchange),
        method: step.method.clone(),
        url: step.url.clone(),
        holes,
        body: step.body.as_ref().map(|b| form_of(step, b)),
        expect: step.status,
        // A page is asked for as a page; a call a page's script made goes out from that page.
        script: (!step.reads_page && step.response_shape.is_some()).then(|| route::Caller { origin: graph.page_origin.clone() }),
        page: step.is_page_signed(),
        writes: crate::ledger::writes(step),
        lifetime: None,
    }
}

/// A graph as a body: the same route, in holes and ways.
pub fn from_graph(graph: &Graph, site: &str) -> route::Route {
    let mut slots: Vec<route::Slot> = Vec::new();
    for field in graph.steps.iter().flat_map(|s| &s.fields) {
        if let Class::Input { name, secret, default, .. } = &field.class {
            match slots.iter_mut().find(|s| s.name == *name) {
                Some(slot) => {
                    slot.secret |= *secret;
                    if slot.example.is_none() {
                        slot.example = default.clone();
                    }
                }
                None => slots.push(route::Slot { name: name.clone(), secret: *secret, example: default.clone(), choices: Vec::new() }),
            }
        }
    }
    // A secret's value is the caller's vault's, and is in no body.
    for slot in slots.iter_mut().filter(|s| s.secret) {
        slot.example = None;
    }
    let last = graph.steps.last();
    route::Route {
        v: route::VERSION,
        site: site.to_string(),
        slots,
        steps: graph.steps.iter().map(|s| step_of(graph, s)).collect(),
        answer: route::Answer { step: last.map(|s| step_id(s.exchange)).unwrap_or_default(), shape: last.and_then(|s| s.response_shape.clone()), page: last.is_some_and(|s| s.reads_page) },
    }
}

/// The world of one replay: the caller's values, the transport's session, and the replies the call has had so far.
pub struct Replaying<'a, F: Fetch + ?Sized> {
    pub graph: &'a Graph,
    pub inputs: &'a HashMap<String, String>,
    pub fetch: &'a F,
    pub responses: &'a HashMap<usize, Exchange>,
    /// A new reading for each id the walk's page made up, the same in every step of the call.
    pub fresh: &'a HashMap<String, String>,
}

static DRAWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

impl<F: Fetch + ?Sized> route::World for Replaying<'_, F> {
    fn slot(&self, name: &str) -> Option<String> {
        self.inputs.get(name).cloned()
    }

    fn cookie(&self, name: &str) -> Option<String> {
        self.fetch.minted(name)
    }

    fn cookie_for(&self, name: &str, host: Option<&str>) -> Option<String> {
        self.fetch.minted_cookie(name, host)
    }

    fn read(&self, step: &str, at: &route::At) -> Option<String> {
        let source = self.responses.get(&exchange_of(step)?)?;
        crate::provenance::extract(source, &crate::replay::rekeyed(&at_back(at), self.graph, self.inputs, source.response_body.as_deref()))
    }

    fn answered(&self, step: &str) -> bool {
        exchange_of(step).is_some_and(|e| self.responses.contains_key(&e))
    }

    fn fresh(&mut self, id: &str, _clock: route::Clock) -> String {
        self.fresh.get(id).cloned().unwrap_or_else(|| id.to_string())
    }

    fn now_ms(&self) -> u64 {
        crate::fresh::now_millis() as u64
    }

    fn digits(&mut self, n: usize) -> String {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0)
            ^ (std::process::id() as u64) << 32
            ^ DRAWS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut state = seed | 1;
        (0..n)
            .map(|_| {
                state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                char::from(b'0' + ((state >> 33) % 10) as u8)
            })
            .collect()
    }

    fn file(&self, named: &str, fact: route::FileFact) -> Result<String, String> {
        let opened = crate::files::open_in(named, &self.fetch.file_root())?;
        Ok(match fact {
            route::FileFact::Size => opened.size.to_string(),
            route::FileFact::Name => opened.name,
        })
    }

    fn same_site(&self, a: &str, b: &str) -> bool {
        let site = |origin: &str| url::Url::parse(origin).ok().and_then(|u| u.host_str().map(crate::identity::site_of));
        site(a).is_some() && site(a) == site(b)
    }

    fn program(&mut self, source: &str, sent: &route::Built) -> Option<String> {
        let request = Request { method: sent.method.clone(), url: sent.url.clone(), exchange: 0, headers: sent.headers.clone(), body: sent.body.clone().map(String::into_bytes) };
        crate::generated::compute(source, &request, &sent.cookies(), &self.fetch.environment())
    }
}

/// Whether a replay also fills the body made from its graph and compares the two.
fn shadowing() -> bool {
    cfg!(test) || std::env::var_os("UNBROWSE_FILL_SHADOW").is_some()
}

/// What the body made from `graph` builds for `step` on this call, up to the values made over the request itself.
/// None when no comparison is being made.
pub(crate) fn shadow<F: Fetch + ?Sized>(
    graph: &Graph,
    step: &Step,
    inputs: &HashMap<String, String>,
    fetch: &F,
    responses: &HashMap<usize, Exchange>,
    fresh: &HashMap<String, String>,
) -> Option<Result<route::Built, route::Stuck>> {
    if !shadowing() {
        return None;
    }
    let body = step_of(graph, step);
    let mut world = Replaying { graph, inputs, fetch, responses, fresh };
    Some(route::start(&body, &mut world).map(|draft| draft.built))
}

#[cfg(test)]
thread_local! {
    /// How many requests, and how many refusals, this thread's replays were held to the filler on: a test reads it
    /// to say the comparison ran.
    pub(crate) static HELD: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
}

/// Says a difference between replay and the filler: a failed test in this crate, a line in the log elsewhere.
fn differs(step: &Step, what: String) {
    let said = format!("the body's filler and replay differ at {} {}: {what}", step.method, step.url);
    if cfg!(test) {
        panic!("{said}");
    }
    eprintln!("   [fill] {said}");
}

/// Holds the filler to the request replay built for a step.
pub(crate) fn same_request(shadow: &Option<Result<route::Built, route::Stuck>>, step: &Step, req: &Request) {
    let Some(shadow) = shadow else { return };
    #[cfg(test)]
    HELD.with(|held| held.set((held.get().0 + 1, held.get().1)));
    let built = match shadow {
        Ok(built) => built,
        Err(stuck) => return differs(step, format!("replay built a request, and the filler stopped ({stuck})")),
    };
    if built.method != req.method {
        differs(step, format!("the method: {} against {}", built.method, req.method));
    }
    if built.url != req.url {
        differs(step, format!("the address: {} against {}", built.url, req.url));
    }
    if built.headers != req.headers {
        differs(step, format!("the headers: {:?} against {:?}", built.headers, req.headers));
    }
    if built.body.as_deref().map(str::as_bytes) != req.body.as_deref() {
        differs(step, format!("the body: {:?} against {:?}", built.body, req.text()));
    }
}

/// Holds the filler to replay's refusal to build a step: both stop, at the same place, for the same kind of reason.
pub(crate) fn same_refusal(shadow: &Option<Result<route::Built, route::Stuck>>, step: &Step, refusal: &ReplayError) {
    let Some(shadow) = shadow else { return };
    #[cfg(test)]
    HELD.with(|held| held.set((held.get().0, held.get().1 + 1)));
    let stuck = match shadow {
        Err(stuck) => stuck,
        Ok(_) => return differs(step, format!("replay stopped ({refusal}), and the filler built a request")),
    };
    let same = match (refusal, &stuck.why) {
        (ReplayError::MissingInput(name), route::Why::Slot(slot)) => name == slot,
        (ReplayError::SourceMissing { loc, .. }, route::Why::Source { .. } | route::Why::Short | route::Why::Gap) => stuck.at.as_ref() == Some(&place_of(loc)),
        (ReplayError::File { input, .. }, route::Why::File { slot, .. }) => input == slot,
        _ => false,
    };
    if !same {
        differs(step, format!("replay stopped ({refusal}), and the filler stopped for another reason ({stuck})"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signing::compute_with;

    /// A world with a fixed clock and fixed chance, so a signature made twice is the same signature.
    struct Still;
    impl route::World for Still {
        fn slot(&self, _: &str) -> Option<String> {
            None
        }
        fn cookie(&self, _: &str) -> Option<String> {
            None
        }
        fn read(&self, _: &str, _: &route::At) -> Option<String> {
            None
        }
        fn answered(&self, _: &str) -> bool {
            false
        }
        fn fresh(&mut self, id: &str, _: route::Clock) -> String {
            id.to_string()
        }
        fn now_ms(&self) -> u64 {
            1_794_198_118_858
        }
        fn digits(&mut self, n: usize) -> String {
            "4".repeat(n)
        }
        fn file(&self, _: &str, _: route::FileFact) -> Result<String, String> {
            Err("no files".into())
        }
        fn same_site(&self, a: &str, b: &str) -> bool {
            a == b
        }
    }

    /// Every part a recipe may hold, as an expression: the digest the body makes over a request is the digest the
    /// recipe makes over it.
    #[test]
    fn a_recipe_as_an_expression_makes_the_recipes_own_value() {
        let request = Request {
            method: "post".into(),
            url: "https://air.example/api/search?from=sin&t=1794198116912".parse().unwrap(),
            exchange: 0,
            headers: vec![("cookie".into(), "GUID=0903410231; token=abc_1800; other=x".into())],
            body: Some(br#"{"to":"tyo"}"#.to_vec()),
        };
        let cookies = vec![("GUID".to_string(), "0903410231".to_string()), ("token".to_string(), "abc_1800".to_string()), ("other".to_string(), "x".to_string())];
        let built = route::Built { method: request.method.clone(), url: request.url.clone(), headers: request.headers.clone(), body: request.text().map(String::from), made: vec![] };
        for algo in [Algo::Md5, Algo::Sha1, Algo::Sha256] {
            for separator in [";", "&", ""] {
                let recipe = Recipe {
                    algo,
                    separator: separator.into(),
                    parts: vec![
                        Part::Path,
                        Part::Method,
                        Part::Body,
                        Part::Cookie { name: "GUID".into() },
                        Part::Constant { value: String::new() },
                        Part::Fresh { template: "-{ms}-{d7}-{s}".into() },
                        Part::Query { key: "t".into() },
                        Part::CookiePiece { name: "token".into(), separator: "_".into(), index: 0 },
                    ],
                };
                let theirs = compute_with(&recipe, &request, request.text(), &cookies, 1_794_198_118_858, |n| "4".repeat(n));
                let ours = recipe_expr(&recipe).eval(&mut route::expr::Cx { world: &mut Still, host: None, sent: Some(&built) });
                assert_eq!(ours.ok(), theirs.map(route::Outcome::Is), "{algo:?} joined by {separator:?}");
            }
        }
        // A part the request does not carry makes no value, for the recipe and for the expression alike.
        let recipe = Recipe { algo: Algo::Md5, separator: ";".into(), parts: vec![Part::Path, Part::Cookie { name: "absent".into() }] };
        assert_eq!(compute_with(&recipe, &request, None, &cookies, 0, |n| "4".repeat(n)), None);
        assert!(recipe_expr(&recipe).eval(&mut route::expr::Cx { world: &mut Still, host: None, sent: Some(&built) }).is_err());
    }

    /// What a value is written as is the same text from either side: the body's own writers are not a second
    /// reading of how a place writes a value.
    #[test]
    fn a_value_is_written_the_same_by_the_graph_and_by_the_body() {
        let values = ["desk lamp", "a\"b\\c", "été & co/über", "Tokyo", "", "x+y=z", "ｆｕｌｌ width"];
        for written in [Written::Plain, Written::Json, Written::Percent, Written::Plus, Written::Upper, Written::Lower, Written::Dashed] {
            for value in values {
                assert_eq!(how_of(written).write(value), written.write(value), "{written:?} of {value:?}");
            }
        }
        for wrap in [Wrap::Base64, Wrap::Base64NoPad, Wrap::Base64Url, Wrap::Base64UrlNoPad] {
            for value in values {
                let closed = wrap.close(value);
                assert_eq!(wrap_of(wrap).close(value), closed);
                assert_eq!(wrap_of(wrap).open(&closed), wrap.open(&closed));
            }
        }
        for (value, part, now) in [("the lamp and lamps", "lamp", "desk"), ("address dress", "dress", "coat"), ("t:lamp", "lamp", "x"), ("nothing here", "lamp", "x"), ("a.lamp.lamp", "lamp", "y")] {
            assert_eq!(route::expr::swapped(value, part, now), crate::graph::swapped(value, part, now), "{part} in {value}");
        }
    }

    /// A transport that answers every request with an empty reply, and holds a cookie for every name when `jar`.
    struct Empty {
        jar: bool,
    }
    impl Fetch for Empty {
        fn fetch(&mut self, req: &Request) -> Result<Exchange, ReplayError> {
            Ok(Exchange {
                method: req.method.clone(),
                url: req.url.clone(),
                request_headers: vec![],
                request_body: None,
                status: 200,
                response_headers: vec![],
                response_body: Some("{}".into()),
                response_mime: "application/json".into(),
                resource_type: Some("XHR".into()),
                main_frame: None,
            })
        }
        fn minted(&self, name: &str) -> Option<String> {
            self.jar.then(|| format!("held-{name}"))
        }
    }

    fn one_call() -> Graph {
        let search = Exchange {
            method: "GET".into(),
            url: "https://shop.example/api/search?q=lamp&n=10".parse().unwrap(),
            request_headers: vec![("x-client".into(), "web".into())],
            request_body: None,
            status: 200,
            response_headers: vec![],
            response_body: Some(r#"{"items":[{"name":"lamp"}]}"#.into()),
            response_mime: "application/json".into(),
            resource_type: Some("XHR".into()),
            main_frame: None,
        };
        crate::graph::build(&[crate::trace::Trace { exchanges: vec![search], inputs: vec![crate::trace::Input::new("q", "lamp")] }], |_| true).unwrap()
    }

    /// The comparison is live in this crate's tests: a replay here is a request the filler was held to.
    #[test]
    fn a_replay_in_this_crates_tests_is_held_to_the_filler() {
        let graph = one_call();
        let before = HELD.with(|held| held.get());
        let inputs = HashMap::from([("q".to_string(), "desk".to_string())]);
        let _ = crate::replay::replay(&graph, &inputs, &mut Empty { jar: false });
        assert_eq!(HELD.with(|held| held.get()).0, before.0 + 1);
    }

    /// And a difference fails the test it shows in.
    #[test]
    #[should_panic(expected = "differ at GET")]
    fn a_request_the_filler_builds_otherwise_fails_the_test() {
        let graph = one_call();
        let step = &graph.steps[0];
        let theirs = Request { method: "GET".into(), url: "https://shop.example/api/search?q=desk&n=10".parse().unwrap(), exchange: 0, headers: vec![], body: None };
        let ours = route::Built { method: "GET".into(), url: "https://shop.example/api/search?q=lamp&n=10".parse().unwrap(), headers: vec![], body: None, made: vec![] };
        same_request(&Some(Ok(ours)), step, &theirs);
    }

    /// A graph said as a body and read back is the same body, and names what the graph names.
    #[test]
    fn a_graph_as_a_body_asks_for_what_the_graph_asks_for() {
        let body = from_graph(&one_call(), "shop.example");
        assert_eq!(body.refused(), None);
        assert_eq!(body.asked(), ["q"]);
        assert_eq!(body.slots[0].example.as_deref(), Some("lamp"));
        assert_eq!(body.answer.step, body.steps[0].id);
        let written = serde_json::to_string(&body).unwrap();
        assert_eq!(serde_json::from_str::<route::Route>(&written).unwrap(), body);
    }

    /// Every route a node holds, read from its own folder: each is said as a body, and replayed against a transport
    /// that answers everything with an empty reply, with nothing given and with every slot written anew, with a jar
    /// and without. Each request replay builds, and each step it cannot build, is one the filler is held to.
    ///
    /// `UNBROWSE_ROUTES=<a node's routes folder> cargo test -p unbrowse-learn the_routes_a_node_holds -- --nocapture`.
    /// The routes are the owner's and live outside the repository; with no folder named there is nothing to read.
    #[test]
    fn the_routes_a_node_holds_fill_as_replay_builds_them() {
        let Some(dir) = std::env::var_os("UNBROWSE_ROUTES") else { return };
        let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir).expect("the routes folder").filter_map(|e| Some(e.ok()?.path())).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
        files.sort();
        let (mut read, mut unread, mut refused) = (0usize, 0usize, 0usize);
        let mut differing: Vec<String> = Vec::new();
        let before = HELD.with(|held| held.get());
        for file in &files {
            let graph = std::fs::read_to_string(file).ok().and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok()).and_then(|v| serde_json::from_value::<Graph>(v.get("graph")?.clone()).ok());
            let Some(graph) = graph.filter(|g| !g.steps.is_empty()) else {
                unread += 1;
                continue;
            };
            read += 1;
            let body = from_graph(&graph, "site.example");
            let written = serde_json::to_string(&body).expect("a body is written");
            assert_eq!(serde_json::from_str::<route::Route>(&written).expect("a body written is read"), body, "{}", file.display());
            refused += usize::from(body.refused().is_some());
            let anew: HashMap<String, String> = body.asked().into_iter().map(|name| (name.to_string(), format!("another {name}"))).collect();
            for inputs in [HashMap::new(), anew] {
                for jar in [false, true] {
                    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let _ = crate::replay::replay(&graph, &inputs, &mut Empty { jar });
                    }));
                    if run.is_err() {
                        differing.push(file.file_name().unwrap_or_default().to_string_lossy().into_owned());
                    }
                }
            }
        }
        differing.sort();
        differing.dedup();
        let held = HELD.with(|held| held.get());
        eprintln!(
            "{read} routes read ({unread} files hold no graph this build reads); {} requests and {} refusals held to replay; {refused} bodies read a step that is not before them; {} routes differ",
            held.0 - before.0,
            held.1 - before.1,
            differing.len()
        );
        assert!(differing.is_empty(), "the filler differs from replay on {} of {read} routes: {differing:?}", differing.len());
    }
}
