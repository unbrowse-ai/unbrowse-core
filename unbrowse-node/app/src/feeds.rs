//! Which routes feed which: a route whose answer lists the records another route of the site reads.
//!
//! A route's own graph says where each value of one call comes from, within that call. Between routes nothing did. A
//! detail route that takes a record's slug says nothing of where a caller finds slugs, and a search that lists them
//! says nothing of the route that reads one.
//!
//! An edge is read off an answer when it comes back. The answer is read as lists of records: an array of objects, an
//! object of records keyed by id, a list of plain values, and a table written as columns (sibling arrays of one length,
//! where the n-th of each is one record). A list feeds another route of the site when one of its records holds that
//! route's inputs:
//!
//! - **as values**: a field of the record holds an input's default, whole, with its separators dropped
//!   (`1234567890-12-345678` for `123456789012345678`), or as the same number (`0000123456` for `123456`). A value the
//!   call was itself asked with doesn't anchor a record: an answer that says back what it was asked is no list of what
//!   to ask next. A value found is evidence of where it came from only when what matched is long enough to trace (a
//!   number's digits after its leading zeros): a short value (`1`, `en`, the `42` in `0000000042`) that a record, the
//!   answer or the ask happens to hold says nothing. An input with a short default is filled only from a field that
//!   holds it on every record, and only for an answer whose records all still hold it there.
//! - **as an address**: a field holds a link to the route's own address, every piece of it that isn't an input the
//!   same. An address made only of inputs fixes nothing, so it never matches on shape alone.
//!
//! The record found is the anchor. Every input of the route that has a default must then be filled from where the
//! anchor's list holds it: a field of the record, a field of the answer outside any list, or a value the call was asked
//! with. An input left as it was learned would read the record it was learned on, whatever the list holds. And one of
//! them must be filled from a field whose value changes from record to record: a call filled only from what every
//! record shares reads the same thing for each, the record the route was learned on.
//!
//! A constant of the route is looked for the same way, whatever its shape, and by the same evidence. One the list holds
//! at a field that changes from record to record is one record's: the route reads that record alone, and the list
//! feeds it nothing. One the list holds the same on every record, or outside the list or in what the call was asked,
//! is the list's, and the edge keeps where it is held: it is offered only for an answer that holds it there too (a
//! store every record is in). A short constant is the list's only on every record; anywhere else it is no evidence of
//! anything. A constant is any value the call sends as learned, in its address or its body, whether the walk confirmed
//! it or saw it once.
//!
//! From one list the node can't tell a word of the site's address stored as a constant (`listing`, `best-of`) from a
//! value pinned to the record the route was learned on, so it doesn't guess: each route offered says every value its
//! call sends as learned, in every step and wherever it sits (`Next::keeps`), for the caller to judge. A value is
//! written out only where the node shows it to an agent anyway (`api::shows_value`); one seen once (a nonce, a token)
//! and one where a site's key can sit are said by their place alone.
//!
//! The edge is kept on the route it feeds (`store::Route::feeds`) and handed to the caller of the route that feeds it
//! (`Next`), once each answer in hand is checked against it. A route that writes is never fed: what a list feeds is a
//! read.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use unbrowse_learn::provenance::MIN_TRACEABLE;
use unbrowse_learn::{Class, Graph, Loc};

use crate::store::{self, Route};

/// Bounds on what one answer costs to read, none of them a judgement of the answer: the most records read from one list,
/// the most lists from one answer, how deep in it lists are looked for, how deep in a record its values are, and the
/// longest value read as a link.
const MOST_RECORDS: usize = 500;
const MOST_LISTS: usize = 64;
const DEEPEST_LIST: usize = 12;
const DEEPEST_VALUE: usize = 6;
const LONGEST_LINK: usize = 2048;

/// Another route whose answers list the records this route reads: where each of this route's values is in them. Fields
/// an older node kept on an edge (`shown`, `check`) are read past.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Feed {
    /// The route whose answer lists them.
    pub route: String,
    /// The list in that answer, by the path a caller names a field with (`results[]`, `filings.recent`).
    pub records: String,
    /// Where each of this route's values comes from in it: an input's, filled from there, and a constant's, held there.
    pub binds: Vec<Bind>,
}

/// A route file's edges, each read on its own: one this node can't read (an older shape, or a newer node's) is passed
/// over, and the route and its other edges read as they were. An edge is read again off the next answer anyway.
pub fn lenient<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Feed>, D::Error> {
    let raw = Value::deserialize(d)?;
    Ok(raw.as_array().into_iter().flatten().filter_map(|f| serde_json::from_value(f.clone()).ok()).collect())
}

/// One value of the route the feed fills: the field of step `step` at `at`, read from `from` as `fit` says.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bind {
    pub step: usize,
    pub at: Loc,
    pub from: Source,
    #[serde(default, skip_serializing_if = "Fit::is_same")]
    pub fit: Fit,
}

/// Where in the feeding route's answer a value is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "in", rename_all = "snake_case")]
pub enum Source {
    /// A field of each record, by its full path (`results[].slug`).
    Record { field: String },
    /// A field of the answer outside any list: the same for every record.
    Answer { field: String },
    /// A value the feeding route was called with.
    Asked { input: String },
}

/// How a field's value is written into the route's.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "fit", rename_all = "snake_case")]
pub enum Fit {
    #[default]
    Same,
    /// Its letters and digits only: `1234567890-12-345678` read as `123456789012345678`.
    Joined,
    /// The same number, written with `width` digits (0: as few as it takes).
    Number { width: usize },
    /// A link: the piece of it at `of`.
    Piece { of: Loc },
}

impl Fit {
    fn is_same(&self) -> bool {
        *self == Fit::Same
    }

    /// The value `v` gives, written as the route writes it; links are read against `base`.
    fn read(&self, v: &str, base: Option<&url::Url>) -> Option<String> {
        match self {
            Fit::Same => Some(v.to_string()),
            Fit::Joined => Some(v.chars().filter(|c| c.is_alphanumeric()).collect()),
            Fit::Number { width } => {
                if v.is_empty() || !v.chars().all(|c| c.is_ascii_digit()) {
                    return None;
                }
                let t = v.trim_start_matches('0');
                Some(format!("{:0>width$}", if t.is_empty() { "0" } else { t }, width = *width))
            }
            Fit::Piece { of } => piece(&link(base, v)?, of),
        }
    }

    /// How `field` holds `want`, if it does as a value: whole, with its separators dropped, or as the same number.
    fn of(field: &str, want: &str) -> Option<Fit> {
        if field == want {
            return Some(Fit::Same);
        }
        let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
        if digits(field) && digits(want) && field.trim_start_matches('0') == want.trim_start_matches('0') {
            return Some(Fit::Number { width: if want.starts_with('0') { want.len() } else { 0 } });
        }
        let joined: String = field.chars().filter(|c| c.is_alphanumeric()).collect();
        (want.chars().all(char::is_alphanumeric) && joined.len() < field.len() && joined == want && want.chars().count() >= MIN_TRACEABLE).then_some(Fit::Joined)
    }

    /// Whether `want`, found as this fit, says where it came from: what matched is long enough to trace. A number,
    /// matched whole or as a number, counts its digits after the leading zeros (`0000000042` is two of them, however it
    /// matched), and a link its address's shape, which a value's length has nothing to do with.
    fn traces(&self, want: &str) -> bool {
        let digits = !want.is_empty() && want.chars().all(|c| c.is_ascii_digit());
        let matched = match self {
            Fit::Piece { .. } => return true,
            _ if digits => want.trim_start_matches('0').chars().count().max(1),
            Fit::Number { .. } | Fit::Same | Fit::Joined => want.chars().count(),
        };
        matched >= MIN_TRACEABLE
    }
}

/// A route the answer just given feeds: each record of `records` is one call of `route`, with its inputs from where
/// `inputs` says, and `example` the first record's.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Next {
    pub route: String,
    pub what: String,
    /// The address a call of the route goes to, its last step's: each input's place named in braces (`{item}`), and
    /// every value the node shows an agent written out. Any other place in braces is one `keeps` lists, or one filled
    /// at call time from elsewhere (an earlier answer, the session).
    pub address: String,
    /// What a call of the route reads, said from the edge itself rather than the record it was learned on: one record
    /// of `records`, by the inputs it takes, and what `keeps` lists the same for each.
    pub reads: String,
    pub records: String,
    /// The inputs this edge fills, by name: where in this answer each one's value is.
    pub inputs: BTreeMap<String, Value>,
    pub example: BTreeMap<String, String>,
    /// Every value the call sends as it was learned, whichever record it reads: in any step, wherever it sits.
    pub keeps: Vec<Kept>,
}

/// A value a call sends as it was learned, the same whichever record it reads: at `at` of step `step`, and the value
/// itself when it is a constant the node shows an agent anyway (`api::shows_value`). One seen once (a nonce, a token),
/// and one at a place the node never shows (a query, a body, a header, a cookie), is said by its place alone.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Kept {
    pub step: usize,
    pub at: Loc,
    pub value: Option<String>,
    pub learned: Learned,
}

/// How the walk learned a value a call sends as it was learned.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Learned {
    /// A constant: a value the walk confirmed is the call's own.
    Constant,
    /// Seen once, with no source the walk shows: the site's, or one sighting's own (a nonce, a token).
    SeenOnce,
}

/// Reads `answer`, the answer `called` just gave a call asked with `asked`, for the records the site's other routes
/// read: keeps each edge found on the route it feeds, and returns the routes this answer feeds.
pub fn follow(called: &Route, answer: &Value, asked: &HashMap<String, String>) -> Vec<Next> {
    let read = read(answer);
    if read.lists.is_empty() {
        return Vec::new();
    }
    let site = unbrowse_learn::site_of(&called.site);
    let others: Vec<Route> = store::load_routes().into_iter().filter(|r| r.id != called.id && r.socket.is_none() && !writes(r) && unbrowse_learn::site_of(&r.site) == site).collect();
    let base = url::Url::parse(&called.root).ok();
    let mut next = Vec::new();
    for other in others {
        let mut route = other;
        if let Some(feed) = edge(called, &route, &read, base.as_ref(), asked) {
            if keeps_more(&route.feeds, &feed) {
                match store::update_route(&route.id, |now| keep(&mut now.feeds, feed.clone())) {
                    Ok(Some(now)) => route = now,
                    _ => continue,
                }
            }
        }
        if writes(&route) {
            continue;
        }
        for f in route.feeds.iter().filter(|f| f.route == called.id) {
            if let Some(n) = offer(&route, f, &read, base.as_ref(), asked) {
                if !next.contains(&n) {
                    next.push(n);
                }
            }
        }
    }
    next
}

/// Whether a call of `route` may change the site: its label, an agent's judgement, or any of its steps (as
/// `run::call_with` counts it, and as a body from the network is held to). A list never feeds it.
fn writes(route: &Route) -> bool {
    route.write || route.judged.writes || store::route_writes(route) || unbrowse_learn::ledger::route_writes(&route.graph)
}

/// One of a route's values the edge looks for: the field of step `step` at `at`, an input's (its name, and its default
/// if it has one) or a constant's (its value).
#[derive(Clone, Debug)]
struct Slot {
    step: usize,
    at: Loc,
    value: Option<String>,
    input: Option<String>,
}

/// The values of `route` an edge looks for: each input that isn't a secret, and each value the call sends as learned
/// (a constant, or one the walk saw once), in its address or its body.
fn slots(route: &Route) -> Vec<Slot> {
    let mut out = Vec::new();
    for (n, s) in route.graph.steps.iter().enumerate() {
        for f in &s.fields {
            match (&f.class, &f.loc) {
                (Class::Input { name, secret: false, default, .. }, Loc::Path(_) | Loc::Query(_) | Loc::Json(_) | Loc::Form(_)) => {
                    out.push(Slot { step: n, at: f.loc.clone(), value: default.clone().filter(|d| !d.is_empty()), input: Some(name.clone()) })
                }
                (Class::Constant { value, .. } | Class::Unconfirmed { value }, Loc::Path(_) | Loc::Query(_) | Loc::Json(_) | Loc::Form(_)) if !value.is_empty() => {
                    out.push(Slot { step: n, at: f.loc.clone(), value: Some(value.clone()), input: None })
                }
                _ => {}
            }
        }
    }
    out
}

/// Whether `binds` fill every input of `route` a call would otherwise send as it was learned: each input with a
/// default, wherever it is sent. A secret is the vault's to fill, never a record's.
fn fills_every_default(route: &Route, binds: &[Bind]) -> bool {
    route.graph.steps.iter().flat_map(|s| &s.fields).all(|f| match &f.class {
        Class::Input { name, secret: false, default: Some(d), .. } if !d.is_empty() => binds.iter().any(|b| input_at(&route.graph, b.step, &b.at).as_deref() == Some(name.as_str())),
        _ => true,
    })
}

/// Whether a call filled by `binds` reads one record of `list`: an input of `route` is filled from a field of the
/// record whose value is not the same on every record. A field every record holds alike is the list's (its store, its
/// kind), and a call filled from that alone reads the same for each record, whatever the list holds.
fn picks_a_record(route: &Route, binds: &[Bind], list: &List, read: &Read, base: Option<&url::Url>, asked: &HashMap<String, String>) -> bool {
    binds.iter().filter(|b| matches!(b.from, Source::Record { .. }) && input_at(&route.graph, b.step, &b.at).is_some()).any(|b| {
        let mut values = (0..list.records.len()).filter_map(|r| value_of(route, b, list, r, read, base, asked));
        let Some(first) = values.next() else { return false };
        values.any(|v| v != first)
    })
}

/// The edge from `called`'s answer to `other`: the list whose records fill the most of `other`'s inputs, and whose
/// anchor says which record a call reads. None when no list fills every input that has a default and one of them from
/// a field that changes from record to record, or when each that does holds one of `other`'s constants at such a
/// field.
fn edge(called: &Route, other: &Route, read: &Read, base: Option<&url::Url>, asked: &HashMap<String, String>) -> Option<Feed> {
    let slots = slots(other);
    if !slots.iter().any(|s| s.input.is_some()) {
        return None;
    }
    let shapes: Vec<(usize, Shape)> = other.graph.steps.iter().enumerate().filter_map(|(n, s)| Some((n, Shape::of(other, n, &s.url)?))).collect();
    let mut best: Option<(Feed, Option<usize>)> = None;
    for list in &read.lists {
        let Some(mut binds) = held(&slots, list, read, asked) else { continue };
        let (by_record, mut anchor) = by_value(&slots, list, read, asked);
        binds.extend(by_record);
        let by_address = shapes.iter().filter_map(|(n, shape)| by_link(*n, shape, list, base)).max_by_key(|(b, a)| (a.is_some(), b.len()));
        if let Some((link_binds, link_anchor)) = by_address {
            anchor = anchor.or(link_anchor);
            for b in link_binds {
                if !binds.iter().any(|x| x.step == b.step && x.at == b.at) {
                    binds.push(b);
                }
            }
        }
        if !picks_a_record(other, &binds, list, read, base, asked) {
            continue;
        }
        if !fills_every_default(other, &binds) {
            continue;
        }
        if best.as_ref().is_none_or(|(f, a)| (anchor.is_some(), binds.len()) > (a.is_some(), f.binds.len())) {
            best = Some((Feed { route: called.id.clone(), records: list.at.clone(), binds }, anchor));
        }
    }
    best.map(|(f, _)| f)
}

/// Where `list`'s answer holds each constant of the route it mentions: a field the same on every record, or, for a
/// value long enough to trace, a field of the answer outside the list or a value the call was asked with. None when
/// the list holds one, by a value long enough to trace, at a field that isn't the same on every record: that constant
/// is one record's, and the route reads that record alone. A short constant another field happens to hold says nothing.
fn held(slots: &[Slot], list: &List, read: &Read, asked: &HashMap<String, String>) -> Option<Vec<Bind>> {
    let mut binds = Vec::new();
    for s in slots.iter().filter(|s| s.input.is_none()) {
        let Some(want) = s.value.as_deref() else { continue };
        let mut fields: Vec<(String, Fit)> = Vec::new();
        for (rel, v) in list.records.iter().flatten() {
            if let Some(fit) = Fit::of(v, want) {
                if !fields.iter().any(|(r, _)| r == rel) {
                    fields.push((rel.clone(), fit));
                }
            }
        }
        let on_every = |rel: &str| on_every(list, rel, want);
        if fields.iter().any(|(rel, fit)| fit.traces(want) && !on_every(rel)) {
            return None;
        }
        let bind = fields
            .iter()
            .find(|(rel, _)| on_every(rel))
            .map(|(rel, fit)| (Source::Record { field: full(&list.at, rel) }, fit.clone()))
            .or_else(|| in_top(read, want))
            .or_else(|| in_asked(asked, want));
        if let Some((from, fit)) = bind {
            binds.push(Bind { step: s.step, at: s.at.clone(), from, fit });
        }
    }
    Some(binds)
}

/// Whether every record of `list` holds `want` at `rel`.
fn on_every(list: &List, rel: &str, want: &str) -> bool {
    list.records.iter().all(|r| r.iter().any(|(k, v)| k == rel && Fit::of(v, want).is_some()))
}

/// The field of the answer outside any list that holds `want` as evidence of it, the first in the answer's order.
fn in_top(read: &Read, want: &str) -> Option<(Source, Fit)> {
    read.top.iter().find_map(|(at, v)| Some((Source::Answer { field: at.clone() }, Fit::of(v, want).filter(|f| f.traces(want))?)))
}

/// The value the call was asked with that holds `want` as evidence of it, the first by the input's name: which one is
/// read never turns on the order a map happens to keep.
fn in_asked(asked: &HashMap<String, String>, want: &str) -> Option<(Source, Fit)> {
    let mut names: Vec<&String> = asked.keys().collect();
    names.sort_unstable();
    names.into_iter().find_map(|k| Some((Source::Asked { input: k.clone() }, Fit::of(&asked[k], want).filter(|f| f.traces(want))?)))
}

/// The binds the values of `list`'s records make to the route's inputs: the record holding the most of the inputs'
/// defaults whole, by values long enough to trace, is the anchor, and each input is found in it, in the answer outside
/// the list, or in what the call was asked. A value found is evidence of the input only when it is long enough to
/// trace; a short default (`page=1`) is found only at a field that holds it on every record. One a record, the answer
/// or the ask happens to hold (`page=1` beside a `rank` of 1, a list's own `page: 1`) is a coincidence, and the input
/// is left unfilled.
fn by_value(slots: &[Slot], list: &List, read: &Read, asked: &HashMap<String, String>) -> (Vec<Bind>, Option<usize>) {
    let inputs: Vec<&Slot> = slots.iter().filter(|s| s.input.is_some()).collect();
    let anchors_on = |s: &&Slot| s.value.clone().filter(|v| !asked.values().any(|a| a == v));
    let found = |r: usize, want: &str| list.records[r].iter().find_map(|(rel, v)| Some((rel.clone(), Fit::of(v, want).filter(|f| f.traces(want))?)));
    let wanted: Vec<String> = inputs.iter().filter_map(anchors_on).collect();
    let anchor = (0..list.records.len())
        .map(|r| (r, wanted.iter().filter(|w| found(r, w).is_some()).count()))
        .filter(|(_, n)| *n > 0)
        .max_by_key(|(r, n)| (*n, std::cmp::Reverse(*r)));
    let Some((anchor, _)) = anchor else { return (Vec::new(), None) };
    let mut binds = Vec::new();
    for s in inputs {
        let Some(want) = s.value.as_deref() else { continue };
        let in_record = list.records[anchor].iter().find_map(|(rel, v)| Fit::of(v, want).filter(|fit| fit.traces(want) || on_every(list, rel, want)).map(|fit| (rel.clone(), fit)));
        let bind = in_record.map(|(rel, fit)| (Source::Record { field: full(&list.at, &rel) }, fit)).or_else(|| in_top(read, want)).or_else(|| in_asked(asked, want));
        if let Some((from, fit)) = bind {
            binds.push(Bind { step: s.step, at: s.at.clone(), from, fit });
        }
    }
    (binds, Some(anchor))
}

/// The binds the links of `list`'s records make to step `step`'s address: for the field whose links take that shape,
/// each input's piece. The anchor is the record whose link is the step's own address.
fn by_link(step: usize, shape: &Shape, list: &List, base: Option<&url::Url>) -> Option<(Vec<Bind>, Option<usize>)> {
    let mut fields: Vec<&str> = list.records.iter().flat_map(|r| r.iter().map(|(k, _)| k.as_str())).collect();
    fields.sort_unstable();
    fields.dedup();
    let mut best: Option<(Vec<Bind>, Option<usize>)> = None;
    for rel in fields {
        let links: Vec<(usize, url::Url)> = list.records.iter().enumerate().filter_map(|(r, rec)| Some((r, link(base, &rec.iter().find(|(k, _)| k == rel)?.1)?))).collect();
        let fitting: Vec<(usize, Vec<String>)> = links.iter().filter_map(|(r, u)| Some((*r, shape.fits(u)?))).collect();
        if fitting.is_empty() {
            continue;
        }
        let anchor = fitting.iter().find(|(_, p)| shape.is_own(p)).map(|(r, _)| *r);
        let field = full(&list.at, rel);
        let binds: Vec<Bind> = shape
            .pieces
            .iter()
            .enumerate()
            .filter(|(_, p)| matches!(p, Piece::Input(_)))
            .map(|(k, _)| Bind { step, at: Loc::Path(k), from: Source::Record { field: field.clone() }, fit: Fit::Piece { of: Loc::Path(k) } })
            .collect();
        if !binds.is_empty() && best.as_ref().is_none_or(|(b, a)| (anchor.is_some(), binds.len()) > (a.is_some(), b.len())) {
            best = Some((binds, anchor));
        }
    }
    best
}

/// The value `b` takes from record `r` of `list`, for `route`. A link gives one only when it is an address of the
/// step's shape: a record's other links (a tag's page, a label's) say nothing of the record the route reads.
fn value_of(route: &Route, b: &Bind, list: &List, r: usize, read: &Read, base: Option<&url::Url>, asked: &HashMap<String, String>) -> Option<String> {
    let raw = match &b.from {
        Source::Record { field } => list.records.get(r)?.iter().find(|(k, _)| full(&list.at, k) == *field).map(|(_, v)| v.clone())?,
        Source::Answer { field } => read.top.iter().find(|(k, _)| k == field)?.1.clone(),
        Source::Asked { input } => asked.get(input)?.clone(),
    };
    if matches!(b.fit, Fit::Piece { .. }) {
        let shape = Shape::of(route, b.step, &route.graph.steps.get(b.step)?.url)?;
        shape.fits(&link(base, &raw)?)?;
    }
    b.fit.read(&raw, base).filter(|v| !v.is_empty())
}

/// The name of the input at step `step`'s `at` in `graph`, if a value there is the caller's.
fn input_at(graph: &Graph, step: usize, at: &Loc) -> Option<String> {
    graph.steps.get(step)?.fields.iter().find_map(|f| match &f.class {
        Class::Input { name, .. } if f.loc == *at => Some(name.clone()),
        _ => None,
    })
}

/// The value the call sends as learned at step `step`'s `at`: a constant's, or one the walk saw once.
fn constant_at(route: &Route, step: usize, at: &Loc) -> Option<String> {
    route.graph.steps.get(step)?.fields.iter().find_map(|f| match &f.class {
        Class::Constant { value, .. } | Class::Unconfirmed { value } if f.loc == *at => Some(value.clone()),
        _ => None,
    })
}

/// What a caller of the feeding route is told of edge `f`, read against the answer in hand rather than the one the edge
/// was learned on: offered only when it fills every input of `route` that has a default, when every constant it holds
/// is held the same in this answer (each record of the list, the answer outside it, or what this call was asked), when
/// an input whose default is too short to trace is still held as learned on every record, when this list holds none of
/// `route`'s constants at a field that changes from record to record, and when one of the inputs it fills changes from
/// record to record in this list. A list's records are never read through another list's store, company or record.
fn offer(route: &Route, f: &Feed, read: &Read, base: Option<&url::Url>, asked: &HashMap<String, String>) -> Option<Next> {
    if !fills_every_default(route, &f.binds) {
        return None;
    }
    let list = read.lists.iter().find(|l| l.at == f.records)?;
    held(&slots(route), list, read, asked)?;
    if !picks_a_record(route, &f.binds, list, read, base, asked) {
        return None;
    }
    let (inputs_of, constants): (Vec<&Bind>, Vec<&Bind>) = f.binds.iter().partition(|b| input_at(&route.graph, b.step, &b.at).is_some());
    // A short default is no evidence of where it came from: it is filled only from a field every record holds it at,
    // so it reads as learned, and the edge holds it there like a constant.
    for b in &inputs_of {
        let Some(want) = default_at(&route.graph, b.step, &b.at) else { continue };
        let every = |r: usize| value_of(route, b, list, r, read, base, asked).as_deref() == Some(want.as_str());
        if !b.fit.traces(&want) && !(matches!(b.from, Source::Record { .. }) && !list.records.is_empty() && (0..list.records.len()).all(every)) {
            return None;
        }
    }
    for b in constants {
        let want = constant_at(route, b.step, &b.at)?;
        let is_want = |r: usize| value_of(route, b, list, r, read, base, asked).as_deref() == Some(want.as_str());
        let holds = match b.from {
            Source::Record { .. } => !list.records.is_empty() && (0..list.records.len()).all(is_want),
            Source::Answer { .. } | Source::Asked { .. } => is_want(0),
        };
        if !holds {
            return None;
        }
    }
    let first = (0..list.records.len()).find(|r| inputs_of.iter().all(|b| value_of(route, b, list, *r, read, base, asked).is_some()))?;
    let mut inputs = BTreeMap::new();
    let mut example = BTreeMap::new();
    for b in inputs_of {
        let name = input_at(&route.graph, b.step, &b.at)?;
        let v = value_of(route, b, list, first, read, base, asked)?;
        let mut said = serde_json::to_value(&b.from).ok()?;
        if !b.fit.is_same() {
            said["fit"] = serde_json::to_value(&b.fit).ok()?;
        }
        inputs.insert(name.clone(), said);
        example.insert(name, v);
    }
    let names: Vec<&str> = inputs.keys().map(String::as_str).collect();
    let keeps = keeps(route);
    let mut reads = format!("one record of {}, by {}", f.records, names.join(", "));
    if !keeps.is_empty() {
        reads.push_str(", each call sending what keeps lists as it was learned");
    }
    (!inputs.is_empty()).then(|| Next { route: route.id.clone(), what: route.what.clone(), address: address(route), reads, records: f.records.clone(), inputs, example, keeps })
}

/// The default of the input at step `step`'s `at` in `graph`, when it has one.
fn default_at(graph: &Graph, step: usize, at: &Loc) -> Option<String> {
    graph.steps.get(step)?.fields.iter().find_map(|f| match &f.class {
        Class::Input { default: Some(d), .. } if f.loc == *at && !d.is_empty() => Some(d.clone()),
        _ => None,
    })
}

/// What a call of `route` sends as it was learned, whichever record it reads: each constant and each value the walk
/// saw once, in every step, wherever it sits. The browser's own shape and a body's content type are left out: they say
/// how a call is made, the same for every call of the site, never which record it reads. A value is written out only
/// for a constant at a place the node shows an agent anyway (`api::shows_value`).
fn keeps(route: &Route) -> Vec<Kept> {
    let how_it_is_made = |at: &Loc| matches!(at, Loc::Header(h) if h.eq_ignore_ascii_case("content-type") || unbrowse_learn::slots::is_carried_browser_header(&h.to_ascii_lowercase()));
    let mut out = Vec::new();
    for (n, s) in route.graph.steps.iter().enumerate() {
        for f in s.fields.iter().filter(|f| !how_it_is_made(&f.loc)) {
            let (value, learned) = match &f.class {
                Class::Constant { value, .. } => (crate::api::shows_value(route, n, &f.loc).then(|| value.clone()), Learned::Constant),
                Class::Unconfirmed { .. } => (None, Learned::SeenOnce),
                _ => continue,
            };
            out.push(Kept { step: n, at: f.loc.clone(), value, learned });
        }
    }
    out
}

/// The address a call of `route` goes to, its last step's: each input's place named in braces by the input's name, and
/// each value the call sends as learned written out where the node shows it to an agent anyway (`api::shows_value`): a
/// constant piece of the path. A query value that isn't an input's is never written out: it keeps the template's own
/// mark (`{key}`), as do a value the walk saw once (a nonce, a token) and a place filled at call time from elsewhere
/// (an earlier answer, the session). `Next::keeps` lists each one the call sends as learned.
fn address(route: &Route) -> String {
    let Some(step) = route.graph.steps.last() else { return String::new() };
    let said = |at: &Loc| {
        step.fields.iter().find(|f| f.loc == *at).and_then(|f| match &f.class {
            Class::Input { name, .. } => Some(format!("{{{name}}}")),
            _ => None,
        })
    };
    let (path, query) = step.url.split_once('?').map_or((step.url.as_str(), None), |(p, q)| (p, Some(q)));
    let mut out = path.to_string();
    for f in &step.fields {
        if let (Loc::Path(i), Some(to)) = (&f.loc, said(&f.loc)) {
            out = out.replace(&format!("{{path[{i}]}}"), &to);
        }
    }
    if let Some(query) = query {
        let pairs: Vec<String> = query
            .split('&')
            .map(|pair| {
                let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                let name: String = url::form_urlencoded::parse(key.as_bytes()).next().map(|(k, _)| k.into_owned()).unwrap_or_default();
                let at = Loc::Query(name.clone());
                match said(&at) {
                    Some(to) if value == format!("{{{name}}}") => format!("{key}={to}"),
                    _ if crate::api::shows_value(route, route.graph.steps.len().saturating_sub(1), &at) => pair.to_string(),
                    _ => format!("{key}={{{name}}}"),
                }
            })
            .collect();
        out.push('?');
        out.push_str(&pairs.join("&"));
    }
    out
}

/// Whether keeping `f` would change `feeds`: a new edge, or other binds.
fn keeps_more(feeds: &[Feed], f: &Feed) -> bool {
    let mut after = feeds.to_vec();
    keep(&mut after, f.clone());
    after != feeds
}

/// Keeps `f` among `feeds`, one edge per feeding route and list.
fn keep(feeds: &mut Vec<Feed>, f: Feed) {
    match feeds.iter_mut().find(|e| e.route == f.route && e.records == f.records) {
        Some(e) => *e = f,
        None => feeds.push(f),
    }
}

/// One piece of a step's address path: a fixed piece (a word, or any value the call sends as learned), an input's
/// place (its default), or a place the call fills at call time from elsewhere (an earlier answer, the session, the
/// page's code), which takes any value and is never a list's to fill.
#[derive(Clone, Debug)]
enum Piece {
    Fixed(String),
    Input(Option<String>),
    Elsewhere,
}

/// A step's address: its host, its path pieces, and its query's constants. Only an address with a fixed piece in it
/// has a shape to match.
struct Shape {
    host: String,
    pieces: Vec<Piece>,
    query: Vec<(String, String)>,
}

impl Shape {
    fn of(route: &Route, step: usize, template: &str) -> Option<Shape> {
        let u = url::Url::parse(&template.replace('{', "%7B").replace('}', "%7D")).ok()?;
        let fields = &route.graph.steps.get(step)?.fields;
        let pieces: Vec<Piece> = segments(&u)
            .into_iter()
            .enumerate()
            .map(|(k, p)| match fields.iter().find(|f| f.loc == Loc::Path(k)).map(|f| &f.class) {
                // A secret is the vault's to fill, never a link's.
                Some(Class::Input { secret: false, default, .. }) => Piece::Input(default.clone()),
                Some(Class::Input { .. }) => Piece::Elsewhere,
                Some(Class::Unconfirmed { value }) => Piece::Fixed(value.clone()),
                _ if p.starts_with('{') && p.ends_with('}') => Piece::Elsewhere,
                _ => Piece::Fixed(p),
            })
            .collect();
        let query = fields
            .iter()
            .filter_map(|f| match (&f.loc, &f.class) {
                (Loc::Query(k), Class::Constant { value, .. } | Class::Unconfirmed { value }) => Some((k.clone(), value.clone())),
                _ => None,
            })
            .collect();
        pieces.iter().any(|p| matches!(p, Piece::Fixed(w) if !w.is_empty())).then(|| Shape { host: u.host_str().unwrap_or_default().to_lowercase(), pieces, query })
    }

    /// The pieces of `u`, when it is an address of this shape: the same host, as many pieces, each fixed piece the same
    /// and each other piece filled, and no query constant of the step given another value.
    fn fits(&self, u: &url::Url) -> Option<Vec<String>> {
        if u.host_str()?.to_lowercase() != self.host {
            return None;
        }
        let got = segments(u);
        let same_path = got.len() == self.pieces.len() && got.iter().zip(&self.pieces).all(|(g, p)| !g.is_empty() && !matches!(p, Piece::Fixed(w) if w != g));
        let same_query = u.query_pairs().all(|(k, v)| self.query.iter().all(|(qk, qv)| *qk != k || *qv == v));
        (same_path && same_query).then_some(got)
    }

    /// Whether `got` is the step's own address: every input's default the same.
    fn is_own(&self, got: &[String]) -> bool {
        got.iter().zip(&self.pieces).all(|(g, p)| match p {
            Piece::Fixed(_) | Piece::Elsewhere => true,
            Piece::Input(d) => d.as_ref().is_some_and(|d| d == g),
        })
    }
}

/// The piece of `u` at `at`: a path piece, or a query value.
fn piece(u: &url::Url, at: &Loc) -> Option<String> {
    match at {
        Loc::Path(n) => segments(u).get(*n).cloned(),
        Loc::Query(k) => u.query_pairs().find(|(q, _)| q == k).map(|(_, v)| v.into_owned()),
        _ => None,
    }
}

/// The pieces of `u`'s path, decoded, without the empty one a trailing slash leaves.
fn segments(u: &url::Url) -> Vec<String> {
    let mut s: Vec<String> = u.path_segments().map(|s| s.map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy().into_owned()).collect()).unwrap_or_default();
    if s.last().is_some_and(String::is_empty) {
        s.pop();
    }
    s
}

/// `v` as an address, when it is one: whole, or a path on the answer's own site.
fn link(base: Option<&url::Url>, v: &str) -> Option<url::Url> {
    if v.len() > LONGEST_LINK || v.contains(char::is_whitespace) {
        return None;
    }
    if v.starts_with("https://") || v.starts_with("http://") {
        return url::Url::parse(v).ok();
    }
    (v.starts_with('/') && !v.starts_with("//")).then(|| base?.join(v).ok()).flatten()
}

/// An answer read as its lists of records and the values outside any list.
#[derive(Debug, Default)]
pub struct Read {
    pub lists: Vec<List>,
    /// Each value outside any list, by its path.
    pub top: Vec<(String, String)>,
}

/// A list of records: where it is, and each record's values by their path inside it (`.` for a list of plain values).
#[derive(Debug)]
pub struct List {
    pub at: String,
    pub records: Vec<Vec<(String, String)>>,
}

/// The lists `next` reads further, each by the path a caller names it with, for the reply to hold whole: the caller's
/// next step is to choose among their records, and which of a record's fields it chooses by is its own to judge.
/// A table written as columns is its path (`filings.recent`), a list of records its path without the brackets
/// (`results`), and a list that is the whole answer is the whole answer.
pub fn lists_read_further(next: &[Next]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for n in next {
        let path = n.records.trim_end_matches("[]").trim_end_matches("{}");
        let path = if path.is_empty() || path == "." { unbrowse_learn::fields::ALL.to_string() } else { path.to_string() };
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

/// `answer` as lists of records, by the paths a caller names fields with (`unbrowse_learn::fields::paths`): an array of
/// objects (`results[]`), an object of records keyed by id (`items{}`), a list of plain values (`tags`), and a table
/// written as columns, its sibling arrays of one length read across (`filings.recent`, the n-th of each a record).
pub fn read(answer: &Value) -> Read {
    let mut r = Read::default();
    walk(answer, "", false, 0, &mut r);
    r
}

fn walk(v: &Value, prefix: &str, in_list: bool, depth: usize, out: &mut Read) {
    if depth > DEEPEST_LIST || out.lists.len() >= MOST_LISTS {
        return;
    }
    match v {
        Value::Object(map) if unbrowse_learn::fields::keyed_records(map) => {
            let each = format!("{prefix}{{}}");
            let records = map.values().take(MOST_RECORDS).filter_map(Value::as_object).map(flatten).collect();
            out.lists.push(List { at: each.clone(), records });
            map.values().take(MOST_RECORDS).for_each(|x| walk(x, &each, true, depth + 1, out));
        }
        Value::Object(map) => {
            let columns = columns(map);
            if let Some((_, n)) = columns.first() {
                let records = (0..(*n).min(MOST_RECORDS)).map(|i| columns.iter().filter_map(|(k, _)| Some((k.to_string(), scalar(map[*k].as_array()?.get(i)?)?))).collect()).collect();
                out.lists.push(List { at: at(prefix), records });
            }
            for (k, x) in map.iter().filter(|(k, _)| !columns.iter().any(|(c, _)| c == k)) {
                walk(x, &join(prefix, k), in_list, depth + 1, out);
            }
        }
        Value::Array(items) if items.iter().any(|i| i.is_object() || i.is_array()) => {
            let each = format!("{prefix}[]");
            let records = items.iter().take(MOST_RECORDS).filter_map(Value::as_object).map(flatten).collect();
            out.lists.push(List { at: each.clone(), records });
            items.iter().take(MOST_RECORDS).for_each(|i| walk(i, &each, true, depth + 1, out));
        }
        Value::Array(items) if !items.is_empty() => {
            let records = items.iter().take(MOST_RECORDS).filter_map(scalar).map(|s| vec![(".".to_string(), s)]).collect();
            out.lists.push(List { at: at(prefix), records });
        }
        _ if !in_list => {
            if let Some(s) = scalar(v) {
                out.top.push((at(prefix), s));
            }
        }
        _ => {}
    }
}

/// The members of `map` that are columns of one table: arrays of plain values, two or more of them, of one length of
/// two or more (the largest such set). Each with that length.
fn columns(map: &serde_json::Map<String, Value>) -> Vec<(&String, usize)> {
    let mut by_len: BTreeMap<usize, Vec<&String>> = BTreeMap::new();
    for (k, v) in map {
        if let Some(a) = v.as_array().filter(|a| a.len() >= 2 && a.iter().all(|i| !i.is_object() && !i.is_array())) {
            by_len.entry(a.len()).or_default().push(k);
        }
    }
    by_len.into_iter().filter(|(_, ks)| ks.len() >= 2).max_by_key(|(n, ks)| (ks.len(), *n)).map(|(n, ks)| ks.into_iter().map(|k| (k, n)).collect()).unwrap_or_default()
}

/// A record's plain values, through its nested objects but not its lists, by their path inside it.
fn flatten(o: &serde_json::Map<String, Value>) -> Vec<(String, String)> {
    fn go(o: &serde_json::Map<String, Value>, prefix: &str, out: &mut Vec<(String, String)>, depth: usize) {
        for (k, v) in o {
            let path = join(prefix, k);
            match v {
                Value::Object(m) if depth < DEEPEST_VALUE => go(m, &path, out, depth + 1),
                _ => {
                    if let Some(s) = scalar(v) {
                        out.push((path, s));
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    go(o, "", &mut out, 0);
    out
}

fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn join(prefix: &str, key: &str) -> String {
    if prefix.is_empty() { key.to_string() } else { format!("{prefix}.{key}") }
}

fn at(prefix: &str) -> String {
    if prefix.is_empty() { ".".into() } else { prefix.into() }
}

/// A record's field by its full path: the list's path and the field's inside the record.
fn full(list: &str, rel: &str) -> String {
    match (list, rel) {
        (_, ".") => list.to_string(),
        (".", _) => rel.to_string(),
        _ => format!("{list}.{rel}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A route on `site` whose one step is `url`, with `fields` as its graph says them.
    fn route(id: &str, site: &str, url: &str, fields: Value, inputs: Value) -> Route {
        serde_json::from_value(json!({
            "id": id, "site": site, "what": format!("route {id}"), "method": "GET", "path": "/", "root": format!("https://{site}/"),
            "inputs": inputs, "steps": 1, "browser_assisted": false, "write": false, "provisional": false, "learned_at": 1,
            "graph": { "provisional": false, "steps": [{ "exchange": 0, "method": "GET", "status": 200, "url": url, "fields": fields, "needs_browser": false }] }
        }))
        .unwrap()
    }

    fn input(name: &str, default: &str) -> Value {
        json!({ "name": name, "secret": false, "default": default })
    }

    fn constant(k: usize, value: &str) -> Value {
        json!({ "loc": { "in": "path", "key": k }, "class": "constant", "value": value, "origin": null })
    }

    fn path_input(k: usize, name: &str, default: &str) -> Value {
        json!({ "loc": { "in": "path", "key": k }, "class": "input", "name": name, "secret": false, "default": default })
    }

    /// A page that reads one record by its slug, learned straight from that record's page.
    fn detail(site: &str) -> Route {
        route("detail", site, &format!("https://{site}/listing/{{path[1]}}/"), json!([constant(0, "listing"), path_input(1, "listing", "spruce-cafe")]), json!([input("listing", "spruce-cafe")]))
    }

    fn list(site: &str) -> Route {
        route("list", site, &format!("https://{site}/api/listings?page=1"), json!([]), json!([]))
    }

    fn none() -> HashMap<String, String> {
        HashMap::new()
    }

    /// `n` as the reply carries it is what the agent API says a `Next` is.
    fn fits_schema(n: &Next) {
        let value = serde_json::to_value(n).unwrap();
        crate::apischema::check(&crate::apischema::r("Next"), &value, &crate::apischema::types()).unwrap_or_else(|e| panic!("{e}: {value}"));
    }

    #[test]
    fn a_list_that_links_to_a_records_page_feeds_the_route_that_reads_it() {
        store::scratch_home("feeds-links");
        store::save_route(&detail("pets.example")).unwrap();
        let answer = json!({ "title": "Places", "links": [
            { "url": "https://pets.example/about/", "text": "About" },
            { "url": "/listing/maple-house/", "text": "Maple House" },
            { "url": "https://pets.example/listing/spruce-cafe/", "text": "Spruce" },
        ]});
        let next = follow(&list("pets.example"), &answer, &none());
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!(next[0].records, "links[]");
        assert_eq!(next[0].inputs["listing"], json!({ "in": "record", "field": "links[].url", "fit": { "fit": "piece", "of": { "in": "path", "key": 1 } } }));
        assert_eq!(next[0].example["listing"], "maple-house");
        assert_eq!(next[0].address, "https://pets.example/listing/{listing}/");
        assert_eq!(next[0].keeps, vec![Kept { step: 0, at: Loc::Path(0), value: Some("listing".into()), learned: Learned::Constant }], "the word the address keeps is the caller's to judge");
        assert_eq!(next[0].reads, "one record of links[], by listing, each call sending what keeps lists as it was learned");
        fits_schema(&next[0]);
    }

    #[test]
    fn a_list_holding_a_records_value_whole_feeds_the_route_that_reads_it() {
        store::scratch_home("feeds-whole");
        store::save_route(&detail("pets.example")).unwrap();
        let answer = json!({ "results": [{ "slug": "maple-house" }, { "slug": "spruce-cafe" }] });
        let next = follow(&list("pets.example"), &answer, &none());
        assert_eq!(next.iter().map(|n| (n.records.as_str(), n.inputs["listing"]["field"].as_str().unwrap())).collect::<Vec<_>>(), [("results[]", "results[].slug")]);
    }

    /// What a list feeds is a read: a route that changes the site, by an agent's judgement or by its request, is never
    /// fed, so no caller is told to send it once for each record.
    #[test]
    fn a_route_that_writes_is_never_fed() {
        let answer = json!({ "results": [{ "slug": "maple-house" }, { "slug": "spruce-cafe" }] });
        let mut judged = detail("pets.example");
        judged.judged.writes = true;
        let mut deletes = detail("pets.example");
        deletes.graph.steps[0].method = "DELETE".into();
        let mut puts = detail("pets.example");
        puts.graph.steps[0].method = "PUT".into();
        for (n, writes) in [judged, deletes, puts].into_iter().enumerate() {
            store::scratch_home(&format!("feeds-writes-{n}"));
            store::save_route(&writes).unwrap();
            assert!(follow(&list("pets.example"), &answer, &none()).is_empty(), "case {n}");
            assert!(store::load_route("detail").unwrap().feeds.is_empty(), "case {n}");
        }
    }

    /// An answer that names what it was asked (a search's own words, in a tracking record) lists nothing to ask next.
    #[test]
    fn an_answer_saying_back_its_ask_feeds_nothing() {
        store::scratch_home("feeds-echo");
        store::save_route(&detail("pets.example")).unwrap();
        let answer = json!({ "events": [{ "query": "spruce-cafe" }, { "query": "spruce-cafe" }] });
        let asked = HashMap::from([("q".to_string(), "spruce-cafe".to_string())]);
        assert!(follow(&list("pets.example"), &answer, &asked).is_empty());
        assert!(store::load_route("detail").unwrap().feeds.is_empty());
    }

    /// An address made only of values (`/{a}/{b}/{c}`) is the shape of nearly every link: it fixes nothing.
    #[test]
    fn an_address_of_values_alone_matches_no_link() {
        store::scratch_home("feeds-shapeless");
        let any = route(
            "any",
            "mag.example",
            "https://mag.example/{path[0]}/{path[1]}/{path[2]}",
            json!([path_input(0, "part0", "dining"), path_input(1, "part1", "guides"), path_input(2, "part2", "best-bars-2026")]),
            json!([input("part0", "dining"), input("part1", "guides"), input("part2", "best-bars-2026")]),
        );
        store::save_route(&any).unwrap();
        let answer = json!({ "links": [{ "url": "/style/fashion/autumn-coats" }, { "url": "/travel/asia/kyoto-inns" }] });
        assert!(follow(&list("mag.example"), &answer, &none()).is_empty());
    }

    #[test]
    fn another_sites_list_feeds_nothing() {
        store::scratch_home("feeds-other-site");
        store::save_route(&detail("pets.example")).unwrap();
        let answer = json!({ "results": [{ "slug": "spruce-cafe" }] });
        assert!(follow(&list("cafes.example"), &answer, &none()).is_empty());
    }

    #[test]
    fn an_answer_is_read_as_lists_of_records_and_tables_of_columns() {
        let v = json!({ "cik": "1477333", "data": { "results": [{ "listingCard": { "id": 1467119423, "title": "Kit" } }] }, "tags": ["a", "b"],
                        "filings": { "recent": { "accessionNumber": ["0001-26-1", "0001-26-2"], "form": ["10-Q", "8-K"], "note": "x" } } });
        let r = read(&v);
        let list = |at: &str| r.lists.iter().find(|l| l.at == at).unwrap_or_else(|| panic!("{at}: {r:?}"));
        assert_eq!(list("data.results[]").records[0], vec![("listingCard.id".to_string(), "1467119423".to_string()), ("listingCard.title".into(), "Kit".into())]);
        assert_eq!(list("tags").records.len(), 2);
        assert_eq!(list("filings.recent").records[1], vec![("accessionNumber".to_string(), "0001-26-2".to_string()), ("form".into(), "8-K".into())]);
        assert!(r.top.contains(&("cik".into(), "1477333".into())) && r.top.contains(&("filings.recent.note".into(), "x".into())), "{:?}", r.top);
    }

    /// A filings list (a table written as columns) and a document route learned from one filing, its company and filing
    /// numbers fixed in its address.
    fn filings() -> (Route, Route, Value) {
        let doc = route(
            "doc",
            "sec.example",
            "https://sec.example/Archives/edgar/data/1477333/000147733326000061/{path[5]}",
            json!([constant(0, "Archives"), constant(1, "edgar"), constant(2, "data"), constant(3, "1477333"), constant(4, "000147733326000061"), path_input(5, "doc", "cloud-20260930.htm")]),
            json!([input("doc", "cloud-20260930.htm")]),
        );
        let subs = route("subs", "sec.example", "https://sec.example/submissions/{path[1]}", json!([path_input(1, "submissions", "CIK0001477333.json")]), json!([input("submissions", "CIK0001477333.json")]));
        let answer = json!({ "cik": "1477333", "name": "Cloudflare", "filings": { "recent": {
            "accessionNumber": ["0001477333-26-000099", "0001477333-26-000061", "0001477333-26-000050"],
            "form": ["8-K", "10-Q", "10-Q"],
            "primaryDocument": ["net-8k.htm", "cloud-20260930.htm", "cloud-20260630.htm"] } } });
        (doc, subs, answer)
    }

    fn asked_for_cloudflare() -> HashMap<String, String> {
        HashMap::from([("submissions".to_string(), "CIK0001477333.json".to_string())])
    }

    /// A search of a company's filings by form, learned on another company's: the list fills the form, but the other
    /// company's number and the search's action stay as they were learned, and would answer for that company whatever
    /// the list holds.
    #[test]
    fn an_input_the_list_leaves_as_it_was_learned_means_no_edge() {
        store::scratch_home("feeds-another-id");
        let (_, subs, answer) = filings();
        let query = |key: &str, default: &str| json!({ "loc": { "in": "query", "key": key }, "class": "input", "name": key, "secret": false, "default": default });
        let search = route(
            "search",
            "sec.example",
            "https://sec.example/cgi-bin/browse-edgar?action={action}&CIK={CIK}&type={type}",
            json!([query("action", "getcompany"), query("CIK", "0001318605"), query("type", "10-Q")]),
            json!([input("action", "getcompany"), input("CIK", "0001318605"), input("type", "10-Q")]),
        );
        store::save_route(&search).unwrap();
        assert!(follow(&subs, &answer, &asked_for_cloudflare()).is_empty());
        assert!(store::load_route("search").unwrap().feeds.is_empty());
    }

    /// A shop's items read by shop and item, learned on one shop: a list of another shop's items fills the item and
    /// says nothing of the shop. A shop named in plain words is as much a record's as one with digits in it.
    #[test]
    fn an_input_with_a_word_default_the_list_leaves_unfilled_means_no_edge() {
        store::scratch_home("feeds-word-default");
        let item = route(
            "item",
            "shop.example",
            "https://shop.example/shops/{path[1]}/items/{path[3]}",
            json!([constant(0, "shops"), path_input(1, "shop", "maple-house"), constant(2, "items"), path_input(3, "item", "lamp-0042")]),
            json!([input("shop", "maple-house"), input("item", "lamp-0042")]),
        );
        store::save_route(&item).unwrap();
        let search = route("search", "shop.example", "https://shop.example/api/search", json!([]), json!([]));
        let answer = json!({ "items": [{ "sku": "lamp-0042", "title": "Lamp" }, { "sku": "desk-0007", "title": "Desk" }] });
        assert!(follow(&search, &answer, &none()).is_empty());
        assert!(store::load_route("item").unwrap().feeds.is_empty());
        let named = json!({ "items": [{ "shop": "maple-house", "sku": "lamp-0042" }, { "shop": "birch-hall", "sku": "desk-0007" }] });
        let next = follow(&search, &named, &none());
        assert_eq!(next.len(), 1, "a list that names each item's shop fills both: {next:?}");
        assert_eq!(next[0].example, BTreeMap::from([("item".into(), "lamp-0042".into()), ("shop".into(), "maple-house".into())]));
    }

    /// A route learned from one filing holds the filing's number as a constant, and the filings list holds it at a field
    /// that changes from filing to filing: the route reads that filing alone, and the list feeds it nothing.
    #[test]
    fn a_constant_the_list_holds_at_a_field_that_varies_means_no_edge() {
        store::scratch_home("feeds-filings-pinned");
        let (doc, subs, answer) = filings();
        store::save_route(&doc).unwrap();
        assert!(follow(&subs, &answer, &asked_for_cloudflare()).is_empty());
        assert!(store::load_route("doc").unwrap().feeds.is_empty());
        let one = route("one", "shop.example", "https://shop.example/api/listings/1468878166/{path[3]}", json!([constant(2, "1468878166"), path_input(3, "tab", "reviews-all")]), json!([input("tab", "reviews-all")]));
        store::save_route(&one).unwrap();
        let search = route("search", "shop.example", "https://shop.example/api/search", json!([]), json!([]));
        let answer = json!({ "results": [{ "id": 1468000001_u64, "tab": "reviews-all" }, { "id": 1468878166_u64, "tab": "reviews-all" }] });
        assert!(follow(&search, &answer, &none()).is_empty());
        assert!(store::load_route("one").unwrap().feeds.is_empty());
    }

    /// The lists `next` reads further come back whole, by the paths a caller names them with: whatever the caller
    /// picks a record by is in them, with nothing chosen for it.
    #[test]
    fn a_list_read_further_comes_back_whole() {
        let n = |records: &str| Next { route: "r".into(), what: String::new(), address: String::new(), reads: String::new(), records: records.into(), inputs: BTreeMap::new(), example: BTreeMap::new(), keeps: Vec::new() };
        assert_eq!(lists_read_further(&[n("filings.recent"), n("filings.recent")]), ["filings.recent"]);
        assert_eq!(lists_read_further(&[n("results[]"), n("data.items{}")]), ["results", "data.items"]);
        assert_eq!(lists_read_further(&[n("[]")]), [unbrowse_learn::fields::ALL]);
        assert!(lists_read_further(&[]).is_empty());
    }

    /// An archive's links include its labels' pages, as many pieces long as a post's. Only a post's own address says
    /// which post: a label's page never fills the post's input.
    #[test]
    fn a_link_of_another_shape_fills_nothing() {
        store::scratch_home("feeds-other-shape");
        let post = route("post", "blog.example", "https://blog.example/2021/04/{path[2]}", json!([constant(0, "2021"), constant(1, "04"), path_input(2, "post", "dog-cafes.html")]), json!([input("post", "dog-cafes.html")]));
        store::save_route(&post).unwrap();
        let archive = route("archive", "blog.example", "https://blog.example/2021/04/", json!([]), json!([]));
        let answer = json!({ "links": [{ "url": "https://blog.example/search/label/Europe%20with%20a%20Dog" }, { "url": "/2021/04/dog-cafes.html" }, { "url": "/2021/04/beach-days.html" }] });
        let next = follow(&archive, &answer, &none());
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!(next[0].example, BTreeMap::from([("post".into(), "dog-cafes.html".into())]));
    }

    /// Every constant piece of an address is fixed, whatever its shape (a word, `best-of`, or a number): a link fits
    /// the address only when each piece but the inputs is the same.
    #[test]
    fn a_link_fits_an_address_only_with_every_constant_piece_the_same() {
        store::scratch_home("feeds-fixed-pieces");
        let guide = route("guide", "dogs.example", "https://dogs.example/best-of/{path[1]}", json!([constant(0, "best-of"), path_input(1, "guide", "dog-parks-2026")]), json!([input("guide", "dog-parks-2026")]));
        store::save_route(&guide).unwrap();
        let index = route("index", "dogs.example", "https://dogs.example/best-of", json!([]), json!([]));
        let answer = json!({ "links": [{ "url": "https://dogs.example/worst-of/dog-runs-2026" }, { "url": "https://dogs.example/best-of/dog-cafes-2026" },
                                        { "url": "https://dogs.example/adopt" }, { "url": "https://dogs.example/best-of/dog-beaches-2026" }] });
        let next = follow(&index, &answer, &none());
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!(next[0].example, BTreeMap::from([("guide".into(), "dog-cafes-2026".into())]));
        let one = route("item", "shop.example", "https://shop.example/items/{path[1]}?store=7801", json!([constant(0, "items"), path_input(1, "item", "lamp-0042"), { "loc": { "in": "query", "key": "store" }, "class": "constant", "value": "7801", "origin": null }]), json!([input("item", "lamp-0042")]));
        let shape = Shape::of(&one, 0, &one.graph.steps[0].url).unwrap();
        let at = |u: &str| shape.fits(&url::Url::parse(u).unwrap()).is_some();
        assert!(at("https://shop.example/items/desk-0007?store=7801") && at("https://shop.example/items/desk-0007"));
        assert!(!at("https://shop.example/items/desk-0007?store=7802"), "a query constant given another value is another address");
    }

    /// The same value in every record is the list's, not a record's: the edge keeps where the list holds it.
    #[test]
    fn a_value_every_record_shares_is_held_by_the_edge() {
        store::scratch_home("feeds-shared-value");
        let one = route("one", "shop.example", "https://shop.example/api/stores/SG-778812/items/{path[4]}", json!([constant(2, "SG-778812"), path_input(4, "item", "lamp-0042")]), json!([input("item", "lamp-0042")]));
        store::save_route(&one).unwrap();
        let search = route("search", "shop.example", "https://shop.example/api/search", json!([]), json!([]));
        let answer = json!({ "items": [{ "store": "SG-778812", "sku": "lamp-0042" }, { "store": "SG-778812", "sku": "lamp-0043" }] });
        let next = follow(&search, &answer, &none());
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!(next[0].example, BTreeMap::from([("item".into(), "lamp-0042".into())]));
        assert_eq!(next[0].address, "https://shop.example/api/stores/SG-778812/items/{item}", "the store stays fixed, and the caller is told");
        let feed = &store::load_route("one").unwrap().feeds[0];
        assert!(feed.binds.contains(&Bind { step: 0, at: Loc::Path(2), from: Source::Record { field: "items[].store".into() }, fit: Fit::Same }), "{feed:?}");
    }

    /// An edge learned on one store's list, the store held on every record, is checked against each answer it is
    /// offered for: another store's list, read by the same search, is never read through the first store's route.
    #[test]
    fn an_edge_is_offered_only_for_an_answer_that_holds_what_it_holds() {
        store::scratch_home("feeds-two-stores");
        let one = route("one", "shop.example", "https://shop.example/api/stores/SG-778812/items/{path[4]}", json!([constant(2, "SG-778812"), path_input(4, "item", "lamp-0042")]), json!([input("item", "lamp-0042")]));
        store::save_route(&one).unwrap();
        let search = route("search", "shop.example", "https://shop.example/api/search", json!([]), json!([]));
        let store_a = json!({ "items": [{ "store": "SG-778812", "sku": "lamp-0042" }, { "store": "SG-778812", "sku": "lamp-0043" }] });
        let store_b = json!({ "items": [{ "store": "SG-999999", "sku": "desk-0007" }, { "store": "SG-999999", "sku": "desk-0008" }] });
        assert_eq!(follow(&search, &store_a, &none()).len(), 1);
        assert!(follow(&search, &store_b, &none()).is_empty(), "store B's items aren't read through store A's route");
        let mixed = json!({ "items": [{ "store": "SG-778812", "sku": "lamp-0042" }, { "store": "SG-999999", "sku": "desk-0007" }] });
        assert!(follow(&search, &mixed, &none()).is_empty(), "nor a list of both stores'");
        assert_eq!(follow(&search, &store_a, &none()).len(), 1, "store A's list still feeds it");
    }

    /// A route file an older node wrote kept, on each edge, how a second sighting went and what a public list showed:
    /// it reads as it was, without them.
    #[test]
    fn a_route_file_with_an_older_edges_fields_still_reads() {
        let mut v = serde_json::to_value(detail("pets.example")).unwrap();
        v["feeds"] = json!([{ "route": "list", "records": "results[]", "binds": [{ "step": 0, "at": { "in": "path", "key": 1 }, "from": { "in": "record", "field": "results[].slug" } }],
                               "shown": ["spruce-cafe"], "check": "passed" }]);
        store::scratch_home("feeds-old-file");
        std::fs::create_dir_all(store::routes_dir()).unwrap();
        std::fs::write(store::routes_dir().join("detail.json"), serde_json::to_vec(&v).unwrap()).unwrap();
        let read = store::load_route("detail").expect("reads");
        assert_eq!(read.feeds, vec![Feed { route: "list".into(), records: "results[]".into(), binds: vec![Bind { step: 0, at: Loc::Path(1), from: Source::Record { field: "results[].slug".into() }, fit: Fit::Same }] }]);
        let answer = json!({ "results": [{ "slug": "maple-house" }, { "slug": "spruce-cafe" }] });
        assert_eq!(follow(&list("pets.example"), &answer, &none()).len(), 1);
    }

    /// A listing's tabs read by tab, learned on one listing: a list whose records all share the tab, and whose ids
    /// never name that listing, fills the tab alone, and every record's call would read the listing the route was
    /// learned on. The same for a store's items read by store, the item fixed: the store is every record's.
    #[test]
    fn an_input_every_record_shares_picks_no_record() {
        store::scratch_home("feeds-shared-input");
        let one = route("one", "shop.example", "https://shop.example/api/listings/1468878166/{path[3]}", json!([constant(2, "1468878166"), path_input(3, "tab", "reviews-all")]), json!([input("tab", "reviews-all")]));
        store::save_route(&one).unwrap();
        let item = route("item", "shop.example", "https://shop.example/api/stores/{path[2]}/items/7801234", json!([path_input(2, "store", "SG-778812"), constant(4, "7801234")]), json!([input("store", "SG-778812")]));
        store::save_route(&item).unwrap();
        let search = route("search", "shop.example", "https://shop.example/api/search", json!([]), json!([]));
        let listings = json!({ "results": [{ "id": 1468000001_u64, "tab": "reviews-all" }, { "id": 1468000002_u64, "tab": "reviews-all" }] });
        assert!(follow(&search, &listings, &none()).is_empty());
        let items = json!({ "items": [{ "store": "SG-778812", "sku": "lamp-0042" }, { "store": "SG-778812", "sku": "desk-0007" }] });
        assert!(follow(&search, &items, &none()).is_empty());
        assert!(store::load_route("one").unwrap().feeds.is_empty() && store::load_route("item").unwrap().feeds.is_empty());
    }

    /// An edge learned from a list whose slugs differ is offered only for a list that picks a record too: a list that
    /// holds one slug, however often, reads the same record for each.
    #[test]
    fn an_edge_is_offered_only_for_a_list_whose_records_differ() {
        store::scratch_home("feeds-offered-differ");
        store::save_route(&detail("pets.example")).unwrap();
        assert_eq!(follow(&list("pets.example"), &json!({ "results": [{ "slug": "maple-house" }, { "slug": "spruce-cafe" }] }), &none()).len(), 1);
        assert_eq!(store::load_route("detail").unwrap().feeds.len(), 1);
        assert!(follow(&list("pets.example"), &json!({ "results": [{ "slug": "spruce-cafe" }, { "slug": "spruce-cafe" }] }), &none()).is_empty());
    }

    /// A guide's page read by slug and page number: a ranked list holds the slug, and its rank is 1 on the record the
    /// route was learned on. A value that short is no evidence of where the page number came from, so the list
    /// doesn't fill it, and there is no edge. A page number every record holds is the list's, and fills it.
    #[test]
    fn a_short_default_one_record_happens_to_hold_binds_nothing() {
        store::scratch_home("feeds-short-default");
        let page = json!({ "loc": { "in": "query", "key": "page" }, "class": "input", "name": "page", "secret": false, "default": "1" });
        let guide = route("guide", "dogs.example", "https://dogs.example/guides/{path[1]}?page={page}", json!([constant(0, "guides"), path_input(1, "slug", "dog-parks-2026"), page]), json!([input("slug", "dog-parks-2026"), input("page", "1")]));
        store::save_route(&guide).unwrap();
        let index = route("index", "dogs.example", "https://dogs.example/guides", json!([]), json!([]));
        let ranked = json!({ "guides": [{ "slug": "dog-parks-2026", "rank": 1 }, { "slug": "dog-cafes-2026", "rank": 2 }] });
        assert!(follow(&index, &ranked, &none()).is_empty(), "never page <- rank");
        assert!(store::load_route("guide").unwrap().feeds.is_empty());
        let paged = json!({ "guides": [{ "slug": "dog-parks-2026", "page": 1 }, { "slug": "dog-cafes-2026", "page": 1 }] });
        let next = follow(&index, &paged, &none());
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!(next[0].inputs["page"], json!({ "in": "record", "field": "guides[].page" }));
        assert_eq!(next[0].address, "https://dogs.example/guides/{slug}?page={page}");
        fits_schema(&next[0]);
    }

    /// A value a call sends as learned is one record's wherever it sits, in the address or a read's body, in any step,
    /// whether the walk confirmed it or saw it once: held at a field that changes from record to record, it means no
    /// edge. Left unmentioned, the edge is offered and `keeps` says each one: a constant piece of a path written out,
    /// a body's constant and a value seen once (a nonce or a token is seen once too) by their place alone.
    #[test]
    fn a_value_sent_as_learned_in_a_body_or_seen_once_is_held_like_a_constant() {
        let by_item = json!({ "loc": { "in": "query", "key": "item" }, "class": "input", "name": "item", "secret": false, "default": "lamp-0042" });
        let at = |loc: Value, class: &str| {
            let mut f = json!({ "loc": loc, "class": class, "value": "1468878166" });
            if class == "constant" {
                f["origin"] = Value::Null;
            }
            f
        };
        let cases = [
            ("https://shop.example/api/listings/reviews/search?item={item}", json!({ "in": "json", "key": "/listing" }), "constant", Loc::Json("/listing".into()), Learned::Constant),
            ("https://shop.example/api/listings/reviews/search?item={item}", json!({ "in": "form", "key": "listing" }), "constant", Loc::Form("listing".into()), Learned::Constant),
            ("https://shop.example/api/{path[1]}/reviews/search?item={item}", json!({ "in": "path", "key": 1 }), "unconfirmed", Loc::Path(1), Learned::SeenOnce),
            ("https://shop.example/api/listings/reviews/search?listing={listing}&item={item}", json!({ "in": "query", "key": "listing" }), "unconfirmed", Loc::Query("listing".into()), Learned::SeenOnce),
        ];
        let search = route("search", "shop.example", "https://shop.example/api/search", json!([]), json!([]));
        for (n, (url, loc, class, kept_at, learned)) in cases.into_iter().enumerate() {
            store::scratch_home(&format!("feeds-sent-as-learned-{n}"));
            let mut reviews = route("reviews", "shop.example", url, json!([at(loc, class), by_item]), json!([input("item", "lamp-0042")]));
            reviews.graph.steps[0].method = "POST".into();
            // The catalog the session opens first, in an earlier step: its name is sent as learned too.
            let opens = json!({ "exchange": 0, "method": "GET", "status": 200, "url": "https://shop.example/catalogs/spring-2026", "needs_browser": false,
                                "fields": [constant(0, "catalogs"), constant(1, "spring-2026")] });
            reviews.graph.steps.insert(0, serde_json::from_value(opens).unwrap());
            store::save_route(&reviews).unwrap();
            let pinned = json!({ "items": [{ "id": 1468878166_u64, "sku": "lamp-0042" }, { "id": 1468000001_u64, "sku": "desk-0007" }] });
            assert!(follow(&search, &pinned, &none()).is_empty(), "case {n}");
            assert!(store::load_route("reviews").unwrap().feeds.is_empty(), "case {n}");
            let unmentioned = json!({ "items": [{ "sku": "lamp-0042" }, { "sku": "desk-0007" }] });
            let next = follow(&search, &unmentioned, &none());
            assert_eq!(next.len(), 1, "case {n}: {next:?}");
            assert!(!next[0].address.contains("1468878166") && next[0].address.ends_with("item={item}"), "case {n}: {}", next[0].address);
            let keeps = &next[0].keeps;
            // An earlier plain read's address is never shown to an agent (it can carry a token): its place alone.
            assert!(keeps.contains(&Kept { step: 0, at: Loc::Path(1), value: None, learned: Learned::Constant }), "case {n}: {keeps:?}");
            assert!(keeps.contains(&Kept { step: 1, at: kept_at, value: None, learned }), "case {n}: {keeps:?}");
            assert!(!serde_json::to_string(keeps).unwrap().contains("1468878166"), "case {n}: {keeps:?}");
            fits_schema(&next[0]);
        }
    }

    /// A constant in an address's query is said by its place alone, there and in `keeps`: a step is shown by its
    /// path, never its query, where a site's key can sit.
    #[test]
    fn a_query_constant_is_kept_by_its_place_alone() {
        store::scratch_home("feeds-query-withheld");
        let store_at = json!({ "loc": { "in": "query", "key": "store" }, "class": "constant", "value": "7801", "origin": null });
        let item = route("item", "shop.example", "https://shop.example/items/{path[1]}?store=7801", json!([constant(0, "items"), path_input(1, "item", "lamp-0042"), store_at]), json!([input("item", "lamp-0042")]));
        store::save_route(&item).unwrap();
        let search = route("search", "shop.example", "https://shop.example/api/search", json!([]), json!([]));
        let next = follow(&search, &json!({ "items": [{ "sku": "lamp-0042" }, { "sku": "desk-0007" }] }), &none());
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!(next[0].address, "https://shop.example/items/{item}?store={store}");
        assert!(next[0].keeps.contains(&Kept { step: 0, at: Loc::Query("store".into()), value: None, learned: Learned::Constant }), "{:?}", next[0].keeps);
        assert!(!serde_json::to_string(&next[0]).unwrap().contains("7801"));
        fits_schema(&next[0]);
    }

    /// The guide route of `a_short_default_one_record_happens_to_hold_binds_nothing`: a guide read by slug and page
    /// number, the page 1 by default.
    fn guide() -> (Route, Route) {
        let page = json!({ "loc": { "in": "query", "key": "page" }, "class": "input", "name": "page", "secret": false, "default": "1" });
        let guide = route("guide", "dogs.example", "https://dogs.example/guides/{path[1]}?page={page}", json!([constant(0, "guides"), path_input(1, "slug", "dog-parks-2026"), page]), json!([input("slug", "dog-parks-2026"), input("page", "1")]));
        (guide, route("index", "dogs.example", "https://dogs.example/guides", json!([]), json!([])))
    }

    /// A paged index says its own page outside the list, and is asked for it: a page number that short is no evidence
    /// that the guide's page is the index's, so neither fills it, and with the guide's page left as learned there is
    /// no edge. Reading the index's page 3 never tells the caller to read each guide's page 3.
    #[test]
    fn a_short_value_the_answer_or_the_ask_happens_to_hold_fills_nothing() {
        store::scratch_home("feeds-short-top-asked");
        let (guide, index) = guide();
        store::save_route(&guide).unwrap();
        let guides = |page: u64| json!({ "page": page, "guides": [{ "slug": "dog-parks-2026" }, { "slug": "dog-cafes-2026" }] });
        assert!(follow(&index, &guides(1), &none()).is_empty(), "never page <- answer.page");
        assert!(follow(&index, &guides(2), &none()).is_empty());
        let unpaged = json!({ "guides": [{ "slug": "dog-parks-2026" }, { "slug": "dog-cafes-2026" }] });
        for page in ["1", "3"] {
            let asked = HashMap::from([("page".to_string(), page.to_string()), ("per".to_string(), page.to_string())]);
            assert!(follow(&index, &unpaged, &asked).is_empty(), "never page <- asked, page {page}");
        }
        assert!(store::load_route("guide").unwrap().feeds.is_empty());
    }

    /// A short default every record holds at one field is filled from there, and only while every record still holds
    /// it: a list where that field differs from record to record, or holds another value, says it was never the
    /// guide's page.
    #[test]
    fn a_short_value_every_record_shares_is_held_as_learned() {
        store::scratch_home("feeds-short-shared");
        let (guide, index) = guide();
        store::save_route(&guide).unwrap();
        let next = follow(&index, &json!({ "guides": [{ "slug": "dog-parks-2026", "status": 1 }, { "slug": "dog-cafes-2026", "status": 1 }] }), &none());
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!(next[0].example, BTreeMap::from([("page".into(), "1".into()), ("slug".into(), "dog-parks-2026".into())]));
        let differs = json!({ "guides": [{ "slug": "dog-runs-2026", "status": 2 }, { "slug": "dog-cafes-2026", "status": 1 }] });
        assert!(follow(&index, &differs, &none()).is_empty(), "page never differs from record to record");
        let other = json!({ "guides": [{ "slug": "dog-runs-2026", "status": 2 }, { "slug": "dog-cafes-2026", "status": 2 }] });
        assert!(follow(&index, &other, &none()).is_empty(), "nor takes another value");
    }

    /// A number matches on its digits after the leading zeros: a ten-digit id padded from `42` is two digits of
    /// evidence, and never anchors on a rank of 42. One padded from six digits traces.
    #[test]
    fn a_padded_default_is_measured_on_its_own_digits() {
        let filer = |default: &str| route("filer", "sec.example", "https://sec.example/filers/{path[1]}", json!([constant(0, "filers"), path_input(1, "id", default)]), json!([input("id", default)]));
        let list = route("list", "sec.example", "https://sec.example/api/filers", json!([]), json!([]));
        store::scratch_home("feeds-padded-short");
        store::save_route(&filer("0000000042")).unwrap();
        assert!(follow(&list, &json!({ "items": [{ "rank": 41 }, { "rank": 42 }] }), &none()).is_empty(), "never id <- rank");
        assert!(store::load_route("filer").unwrap().feeds.is_empty());
        // Matched whole, as the same padded text, it is still two digits.
        assert!(follow(&list, &json!({ "items": [{ "code": "0000000042" }, { "code": "0000000043" }] }), &none()).is_empty(), "never id <- code");
        store::scratch_home("feeds-padded-long");
        store::save_route(&filer("0000123456")).unwrap();
        let next = follow(&list, &json!({ "items": [{ "cik": 123456 }, { "cik": 654321 }] }), &none());
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!(next[0].example, BTreeMap::from([("id".into(), "0000123456".into())]));
    }

    /// A templated piece of an address that the call fills from elsewhere (the page's code, an earlier answer) takes
    /// any value in a link and is never a list's to fill: only an input's piece is.
    #[test]
    fn a_place_filled_from_elsewhere_is_never_a_lists_to_fill() {
        store::scratch_home("feeds-elsewhere");
        let signed = json!({ "loc": { "in": "path", "key": 2 }, "class": "computed" });
        let item = route("item", "shop.example", "https://shop.example/items/{path[1]}/{path[2]}", json!([constant(0, "items"), path_input(1, "item", "lamp-0042"), signed]), json!([input("item", "lamp-0042")]));
        store::save_route(&item).unwrap();
        let search = route("search", "shop.example", "https://shop.example/api/search", json!([]), json!([]));
        let next = follow(&search, &json!({ "links": [{ "url": "/items/lamp-0042/x91" }, { "url": "/items/desk-0007/k22" }] }), &none());
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!(next[0].example, BTreeMap::from([("item".into(), "lamp-0042".into())]));
        let feed = &store::load_route("item").unwrap().feeds[0];
        assert!(feed.binds.iter().all(|b| b.at == Loc::Path(1)), "{feed:?}");
    }

    /// A route file holding an edge this node can't read (an older shape, or a newer node's) still reads, with the
    /// edges it can: a bad edge never hides the route it sits on.
    #[test]
    fn a_feed_this_node_cannot_read_never_hides_its_route() {
        let mut v = serde_json::to_value(detail("pets.example")).unwrap();
        let good = json!({ "route": "list", "records": "results[]", "binds": [{ "step": 0, "at": { "in": "path", "key": 1 }, "from": { "in": "record", "field": "results[].slug" } }] });
        v["feeds"] = json!([{ "input": "listing", "route": "list", "at": "results[].slug", "part": null }, good,
                            { "route": "list", "records": "items[]", "binds": [{ "step": 0, "at": { "in": "path", "key": 1 }, "from": { "in": "elsewhere", "field": "x" } }] }]);
        store::scratch_home("feeds-bad-entry");
        std::fs::create_dir_all(store::routes_dir()).unwrap();
        std::fs::write(store::routes_dir().join("detail.json"), serde_json::to_vec(&v).unwrap()).unwrap();
        let read = store::load_route("detail").expect("reads");
        assert_eq!(read.feeds, vec![serde_json::from_value::<Feed>(good).unwrap()]);
        assert!(store::load_routes().iter().any(|r| r.id == "detail"));
    }
}
