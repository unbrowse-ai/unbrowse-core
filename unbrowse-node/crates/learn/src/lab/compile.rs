//! A call, as the walks bear it out, written as a step of a body; and the steps its reads need before it.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use unbrowse_route as route;
use unbrowse_route::{Expr, Way};

use crate::body::{exchange_of, place_of, step_id};
use crate::lab::synth::{Hole, Kind, Lab};
use crate::slots::{body_kind, BodyKind, Loc};
use crate::trace::Exchange;

/// What a hole sends when the walks found no way to make it: what the first walk sent, marked open.
fn ways_of(hole: &Hole) -> (Vec<Way>, bool) {
    match (&hole.ways[..], hole.sent.first().and_then(|v| v.as_deref())) {
        ([], Some(walked)) => (vec![Way { rung: 0, expr: Expr::text(walked) }], true),
        (ways, _) => (ways.to_vec(), false),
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
    Some(route::Step {
        id: step_id(at),
        method: e.method.clone(),
        url: address(e, &made_pieces),
        holes: out,
        body,
        expect: e.status,
        script: (!page).then_some(route::Caller { origin: from }),
        page: false,
        // Until the walks say otherwise, a call that is not a plain read may change what the site holds.
        writes: !matches!(e.method.as_str(), "GET" | "HEAD"),
        lifetime: None,
    })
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
    Some(route::Route { v: route::VERSION, site: site.to_string(), slots, steps, answer: route::Answer { step: step_id(at), shape: None, page: false } })
}
