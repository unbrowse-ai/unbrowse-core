//! A call, as the walks bear it out, written as a step of a body; and the steps its reads need before it.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use unbrowse_route as route;
use unbrowse_route::{Expr, Way};

use crate::body::{exchange_of, place_of, step_id};
use crate::lab::answer::{settle, Unsettled};
use crate::graph::Graph;
use crate::lab::sighting::Walk;
use crate::ledger;
use crate::trace::Trace;
use crate::lab::synth::{Hole, Kind, Lab};
use crate::slots::{body_kind, BodyKind, Loc};
use crate::trace::Exchange;

/// What a hole sends when the walks found no way to make it: what the first walk sent, marked open. An open hole
/// that kept the first walk's own reading sends that, and is open still.
fn ways_of(hole: &Hole) -> (Vec<Way>, bool) {
    let open = hole.kind == Kind::Open;
    match (&hole.ways[..], hole.sent.first().and_then(|v| v.as_deref())) {
        ([], Some(walked)) => (vec![Way { rung: 0, expr: Expr::text(walked) }], true),
        (ways, _) => (ways.to_vec(), open),
    }
}

/// The call's address as a template: its origin and its path, with `{path[i]}` where piece `i` is made for each
/// call. The query is written from the holes that sit in it.
fn address(e: &Exchange, made: &BTreeSet<usize>) -> String {
    let origin = &e.url[..url::Position::BeforePath];
    let pieces: Vec<String> = e.url.path().split('/').skip(1).enumerate().map(|(i, piece)| if made.contains(&i) { format!("{{path[{i}]}}") } else { piece.to_string() }).collect();
    format!("{origin}/{}", pieces.join("/"))
}

/// The kind of leaf the walk sent at `pointer`, as a body's template records it.
fn leaf_kind(body: &Value, pointer: &str) -> &'static str {
    match body.pointer(pointer) {
        Some(Value::Number(_)) => "number",
        Some(Value::Bool(_)) => "bool",
        _ => "string",
    }
}

/// The texts a hole sends as its walk sent them and the route holds as its own: a fixed text, or the fixed pieces of
/// a join around the caller's word. A value the caller, the session or an earlier reply makes is none of the route's.
fn own_texts(hole: &route::Hole) -> Vec<&str> {
    match hole.ways.first().map(|w| &w.expr) {
        Some(Expr::Text { is }) => vec![is.as_str()],
        Some(Expr::Join { parts, .. }) => parts.iter().filter_map(|p| if let Expr::Text { is } = p { Some(is.as_str()) } else { None }).collect(),
        _ => Vec::new(),
    }
}

/// Whether the step may change what the site holds, asked of the one rule the ledger has ([`ledger::Call::writes`]):
/// the step as written (with what its walk's call answered: whether it set a cookie), and the route's own text in its
/// body and address. Whether the page sent the call by itself as it loaded is not read from a walk here, so the rule's
/// exception for such a call is never taken: a POST is a read only where its address or its own text says it asks.
pub fn writes(step: &route::Step) -> bool {
    use std::borrow::Cow;
    let mut body: Vec<(Loc, Cow<'_, str>)> = Vec::new();
    match &step.body {
        Some(route::Form::Json { template, .. }) => body.extend(crate::slots::json_leaves(template).into_iter().map(|(pointer, leaf)| (Loc::Json(pointer), Cow::Owned(leaf)))),
        Some(route::Form::Fields { fields }) => body.extend(fields.iter().filter_map(|(name, fixed)| Some((Loc::Form(name.clone()), Cow::Borrowed(fixed.as_deref()?))))),
        Some(route::Form::Multipart { parts, .. }) => {
            for p in parts {
                if let Some(json) = &p.json {
                    body.extend(crate::slots::json_leaves(json).into_iter().map(|(pointer, leaf)| (Loc::Part(p.name.clone(), pointer), Cow::Owned(leaf))));
                }
                if let Some(text) = &p.text {
                    body.push((Loc::Part(p.name.clone(), String::new()), Cow::Borrowed(text.as_str())));
                }
            }
        }
        Some(route::Form::Upload { .. } | route::Form::Other) | None => {}
    }
    let mut query: Vec<Cow<'_, str>> = Vec::new();
    for hole in &step.holes {
        let texts = own_texts(hole).into_iter().map(Cow::Borrowed);
        match &hole.at {
            route::Place::Json(pointer) => body.extend(texts.map(|t| (Loc::Json(pointer.clone()), t))),
            route::Place::Form(name) => body.extend(texts.map(|t| (Loc::Form(name.clone()), t))),
            route::Place::Part(name, pointer) => body.extend(texts.map(|t| (Loc::Part(name.clone(), pointer.clone()), t))),
            route::Place::Query(_) => query.extend(texts),
            _ => {}
        }
    }
    ledger::Call { method: &step.method, address: &step.url, status: step.expect, foreign: false, on_load: step.on_load, sets_cookie: step.sets_cookie, body, query }.writes()
}

/// The call the first walk made at `at`, as a step: each place the walks say is made for the call is a hole with
/// the ways they bear out, and the rest is the step's own text. None when the first walk made no such call.
pub fn step(lab: &Lab, at: usize) -> Option<route::Step> {
    let e = lab.walks.first()?.trace.exchanges.get(at)?;
    let holes = lab.holes(at);
    let fixed = |hole: &Hole| hole.kind == Kind::Fixed && matches!(hole.ways.as_slice(), [Way { expr: Expr::Text { .. }, .. }]);
    let made_pieces: BTreeSet<usize> = holes.iter().filter(|h| !fixed(h)).filter_map(|h| if let Loc::Path(i) = h.at { Some(i) } else { None }).collect();
    let json: Option<Value> = (body_kind(e) == BodyKind::Json).then(|| e.request_body.as_deref().and_then(|b| serde_json::from_str(b).ok())).flatten();
    let mut template = json.clone();
    let mut types: BTreeMap<String, String> = BTreeMap::new();
    let mut fields: Vec<(String, Option<String>)> = Vec::new();
    let mut out: Vec<route::Hole> = Vec::new();
    for hole in &holes {
        let (ways, open) = ways_of(hole);
        if ways.is_empty() {
            continue;
        }
        let body_hole = |ways: Vec<Way>| route::Hole { at: place_of(&hole.at), ways, over: false, open };
        match &hole.at {
            // A piece of the path that is fixed is the address's own text.
            Loc::Path(i) if !made_pieces.contains(i) => {}
            Loc::Json(pointer) => {
                // A fixed leaf stays in the template as the kind of leaf it is. A made one is emptied there, and the
                // hole writes it back as the kind the walk sent.
                if fixed(hole) && !open {
                    continue;
                }
                if let (Some(body), Some(walked)) = (template.as_mut(), json.as_ref()) {
                    types.insert(pointer.clone(), leaf_kind(walked, pointer).to_string());
                    if let Some(leaf) = body.pointer_mut(pointer) {
                        *leaf = Value::Null;
                    }
                }
                out.push(body_hole(ways));
            }
            Loc::Form(name) => {
                if fixed(hole) && !open {
                    fields.push((name.clone(), hole.sent.first().cloned().flatten()));
                } else {
                    fields.push((name.clone(), None));
                    out.push(body_hole(ways));
                }
            }
            _ => out.push(body_hole(ways)),
        }
    }
    let body = match body_kind(e) {
        _ if e.request_body.as_deref().is_none_or(str::is_empty) => None,
        BodyKind::Json => template.map(|template| route::Form::Json { template, types, follows: Vec::new() }),
        BodyKind::Form => Some(route::Form::Fields { fields }),
        // A multipart body, and one that is neither JSON nor a form, are not written by this learner yet.
        BodyKind::Multipart | BodyKind::Other => Some(route::Form::Other),
    };
    // A call a page's script made goes out from that page; a page is asked for as a page.
    let page = e.resource_type.as_deref() == Some("Document");
    let from = e.request_header("origin").map(String::from).or_else(|| e.request_header("referer").and_then(crate::graph::origin_of));
    let mut step = route::Step {
        id: step_id(at),
        method: e.method.clone(),
        url: address(e, &made_pieces),
        holes: out,
        body,
        expect: e.status,
        script: (!page).then_some(route::Caller { origin: from }),
        page: false,
        writes: true,
        // Whether the page sent it by itself as it loaded is not read from a walk here yet.
        on_load: false,
        sets_cookie: !e.set_cookies().is_empty(),
        lifetime: None,
        // The shape of its reply, as a graph's step keeps it (`graph::build`): one reader for both.
        shape: crate::graph::answer_shape(e, &inputs_of(&lab.walks[0])),
    };
    step.writes = writes(&step);
    Some(step)
}

/// A route for the call the first walk made at `at`: its step, and before it every step one of its reads needs,
/// and theirs, in the order the walk made them.
pub fn route(lab: &Lab, at: usize, site: &str) -> Option<route::Route> {
    let mut steps: BTreeMap<usize, route::Step> = BTreeMap::new();
    let mut wanted = vec![at];
    while let Some(next) = wanted.pop() {
        if steps.contains_key(&next) {
            continue;
        }
        let step = step(lab, next)?;
        // A reply is read only from a call made before the one that reads it: anything else is no source.
        wanted.extend(step.holes.iter().flat_map(|h| &h.ways).flat_map(|w| w.expr.reads()).filter_map(exchange_of).filter(|&source| source < next));
        steps.insert(next, step);
    }
    let steps: Vec<route::Step> = steps.into_values().collect();
    let mut slots: Vec<route::Slot> = Vec::new();
    for expr in steps.iter().flat_map(|s| &s.holes).flat_map(|h| &h.ways).flat_map(|w| w.expr.all()) {
        if let Expr::Slot { name, or, .. } = expr {
            if !slots.iter().any(|s| s.name == *name) {
                slots.push(route::Slot { name: name.clone(), secret: false, example: or.clone(), choices: Vec::new() });
            }
        }
    }
    // Whether the answer is the page read rather than a state it embeds, as a graph's step says it.
    let page = crate::graph::reads_page(lab.walks.first()?.trace.exchanges.get(at)?, &inputs_of(&lab.walks[0]));
    Some(route::Route { v: route::VERSION, site: site.to_string(), slots, steps, answer: route::Answer { step: step_id(at), page } })
}

/// Why a learn wrote no route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unlearned {
    /// The walks settle no answer, and none is guessed.
    Unsettled(Unsettled),
    /// The answer's call is not one the first walk made: its place there.
    Unwritten(usize),
}

impl std::fmt::Display for Unlearned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unlearned::Unsettled(why) => write!(f, "the walks settle no answer: {why}"),
            Unlearned::Unwritten(at) => write!(f, "call {at} of the first walk could not be written as a step"),
        }
    }
}

/// The route a learn's walks bear out, with nothing kept from another learn: which call is the answer, as the two
/// walks say it ([`crate::lab::answer`]), and that call with the steps its reads need, as [`route`] writes it. A
/// route whose answer is the page read, not a state it embeds, says so. Where the walks settle nothing, nothing is written and the
/// reason is said: what one walk would guess is no answer here.
pub fn learn(walks: &[Walk], site: &str) -> Result<route::Route, Unlearned> {
    let at = settle(walks).map_err(Unlearned::Unsettled)?;
    route(&Lab::new(walks), at, site).ok_or(Unlearned::Unwritten(at))
}

/// The graph the node's caller runs for the call a learn has chosen (the last call of `first` that `is_target`
/// says is it), learned by example from every walk of its page the node has in hand: `first`, asked what its inputs
/// say (never a secret), and each of `others`, another walk of the page, asked what its own address asks under those
/// names (`sighting::asked_again`, against `page`, the address `first` walked). Each walk's door is set aside as
/// `build` sets it aside, so no step is a door's. The call is the node's choice, not the lab's pick; the route is
/// that call and the steps its reads need (`route`), said as a graph (`body::to_graph`).
///
/// Every walk in hand is a sighting, and not only the newest: a walk for the same word says what does not move
/// with the time, and one for another word says what moves with the word, and a learn that has both should not
/// read as if it had one.
///
/// Err: why no graph was written, for the node to say beside the classifier's graph it keeps.
pub fn graph_by_example(first: &Trace, page: &str, others: &[&Trace], is_target: impl Fn(&Exchange) -> bool) -> Result<Graph, String> {
    let learned = body_by_example(first, page, others, is_target)?;
    learned.graph.map_err(|unsaid| format!("the body cannot be said as a graph: {unsaid}"))
}

/// What the learner by example writes for a call: the body, and the graph that says it where a graph can.
#[derive(Clone, Debug)]
pub struct ByExample {
    pub body: route::Route,
    /// The graph `body::to_graph` says the body as, or where and why it cannot.
    pub graph: Result<Graph, crate::body::Unsaid>,
}

/// [`graph_by_example`], handing back the body as well as what a graph makes of it, so the node keeps the body beside
/// whichever graph stands. Err: why no body was written.
pub fn body_by_example(first: &Trace, page: &str, others: &[&Trace], is_target: impl Fn(&Exchange) -> bool) -> Result<ByExample, String> {
    let first = crate::graph::without_its_door(first, &is_target);
    let at = first.exchanges.iter().rposition(&is_target).ok_or("the walk does not hold the call")?;
    let walked = url::Url::parse(page).map_err(|e| format!("the page's address does not read: {e}"))?;
    let asked: Vec<(String, String)> = first.inputs.iter().filter(|i| !i.secret).map(|i| (i.name.clone(), i.value.clone())).collect();
    // A walk with no page of its own was asked nothing that can be read, and is no sighting.
    let again: Vec<(Trace, Vec<(String, String)>)> = others
        .iter()
        .map(|other| crate::graph::without_its_door(other, &is_target))
        .filter_map(|other| {
            let page = other.exchanges.iter().find(|e| e.is_main_document())?.url.clone();
            let asked = crate::lab::sighting::asked_again(&walked, &asked, &page);
            Some((other, asked))
        })
        .collect();
    if again.is_empty() {
        return Err("no other walk of the page has a page of its own".into());
    }
    let mut walks = vec![Walk { trace: &first, asked, session: 1 }];
    walks.extend(again.iter().map(|(trace, asked)| Walk { trace, asked: asked.clone(), session: 1 }));
    let site = walked.host_str().map(crate::identity::site_of).unwrap_or_default();
    let body = route(&Lab::new(&walks), at, &site).ok_or("the lab wrote no step for the call")?;
    let graph = crate::body::to_graph(&body);
    Ok(ByExample { body, graph })
}

/// A body's size, as [`counted`] says a graph's: its steps, and the slots it asks a caller for.
pub fn counted_body(body: &route::Route) -> String {
    let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    format!("{}, {}", plural(body.steps.len(), "step"), plural(body.asked().len(), "input"))
}

/// A graph's size, as a person reads it beside another's: its steps, and the inputs it asks a caller for.
pub fn counted(graph: &Graph) -> String {
    let mut inputs: Vec<&str> = graph.steps.iter().flat_map(|s| &s.fields).filter_map(|f| if let crate::graph::Class::Input { name, .. } = &f.class { Some(name.as_str()) } else { None }).collect();
    inputs.sort_unstable();
    inputs.dedup();
    let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    format!("{}, {}", plural(graph.steps.len(), "step"), plural(inputs.len(), "input"))
}

/// What a walk was asked, as the engine's readers of a reply take it.
fn inputs_of(walk: &Walk) -> Vec<crate::trace::Input> {
    walk.asked.iter().map(|(name, value)| crate::trace::Input::new(name, value)).collect()
}
