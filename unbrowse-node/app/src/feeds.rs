//! Which routes feed which: a route whose answer lists the records another route of the site reads.
//!
//! A route's own graph says where each value of one call comes from, within that call. Between routes nothing did. A
//! detail route learned straight from one record's page holds that record's ids as constants (a filing's number, a
//! listing's id) and its slug with no source: it reads one record, and its slug reads as the contributor's own.
//!
//! An edge is read off an answer when it comes back. The answer is read as lists of records: an array of objects, an
//! object of records keyed by id, a list of plain values, and a table written as columns (sibling arrays of one length,
//! where the n-th of each is one record). A list feeds another route of the site when one of its records holds that
//! route's own values:
//!
//! - **as values**: a field of the record holds one of the route's values, whole, with its separators dropped
//!   (`0001477333-26-000061` for `000147733326000061`), or as the same number (`0001477333` for `1477333`). The values
//!   looked for are the route's input defaults and its constants shaped like ids (with a digit in them: a piece made
//!   of words, `best-of`, says what the address is, not which record). A value the call was itself asked with doesn't anchor a record: an answer that says back what it was
//!   asked is no list of what to ask next.
//! - **as an address**: a field holds a link to the route's own address, with every fixed word of it the same. An
//!   address made only of values fixes nothing, so it never matches on shape alone.
//!
//! The record found is the anchor. Every value of the route is then bound to where the anchor's list holds it: a field
//! of the record, a field of the answer outside any list (the same for every record: a company's id over its filings),
//! or a value the call was asked with. A constant bound to a record's field is that record's id only if the field
//! changes from record to record; one that stays the same is the list's, and stays the route's.
//!
//! A constant that is a record's id is still the walk's guess. It becomes an input only after a second sighting: the
//! route, with its constants made inputs, is called once with the anchor's values and once with another record's, and
//! both must answer, alike in shape and different in what they say (`check`). A route that writes, needs a browser,
//! or is listed on the network is never checked: it stays as it is. Until then, and when the check fails, the edge
//! is offered to no caller: a list's other records would be read through one record's ids.
//!
//! The edge is kept on the route it feeds (`store::Route::feeds`) and handed to the caller of the route that feeds it
//! (`Next`). When the feeding route sends no session, the values its anchor showed are the site's to show anyone, not
//! the contributor's: `recipe::compile` doesn't take them for personal values.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use unbrowse_learn::provenance::{a_plain_word, MIN_TRACEABLE};
use unbrowse_learn::{Class, Graph, Loc};

use crate::store::{self, Route};

/// The most records read from one list, and the most lists from one answer.
const MOST_RECORDS: usize = 500;
const MOST_LISTS: usize = 64;

/// Another route whose answers list the records this route reads: where each of this route's values is in them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Feed {
    /// The route whose answer lists them.
    pub route: String,
    /// The list in that answer, by the path a caller names a field with (`results[]`, `filings.recent`).
    pub records: String,
    /// Where each of this route's values comes from in it.
    pub binds: Vec<Bind>,
    /// This route's own values as that route's answer showed them to a call that sent no session: the site's to show
    /// anyone, not the contributor's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shown: Vec<String>,
    /// How the second sighting went, for an edge that makes a constant of this route an input.
    #[serde(default, skip_serializing_if = "Check::is_none")]
    pub check: Check,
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
    /// Its letters and digits only: `0001477333-26-000061` read as `000147733326000061`.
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
}

/// Whether the second sighting of an edge's ids has been made, and how it went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    #[default]
    None,
    Passed,
    Failed,
}

impl Check {
    fn is_none(&self) -> bool {
        *self == Check::None
    }
}

/// A route the answer just given feeds: each record of `records` is one call of `route`, with its inputs from where
/// `inputs` says, and `example` the first record's.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Next {
    pub route: String,
    pub what: String,
    /// What a call of the route reads, said from the edge itself rather than the record it was learned on: one record
    /// of `records`, by the inputs it takes.
    pub reads: String,
    pub records: String,
    pub inputs: BTreeMap<String, Value>,
    pub example: BTreeMap<String, String>,
}

/// An edge whose ids want their second sighting: the route it feeds as it stood, the edge, and the values of two of
/// the list's records, by where each goes in the route.
#[derive(Clone, Debug)]
pub struct Pending {
    pub route: Route,
    pub feed: Feed,
    pub first: HashMap<(usize, Loc), String>,
    pub second: HashMap<(usize, Loc), String>,
}

impl Route {
    /// Whether `value`, one of this route's own, was shown by another route's answer to a call that sent no session.
    pub fn shown_publicly(&self, value: &str) -> bool {
        self.feeds.iter().any(|f| f.shown.iter().any(|s| s == value))
    }
}

/// Reads `answer`, the answer `called` just gave a call asked with `asked`, for the records the site's other routes
/// read: keeps each edge found on the route it feeds, and returns the routes this answer feeds and the edges whose ids
/// want a second sighting (`check`).
pub fn follow(called: &Route, answer: &Value, asked: &HashMap<String, String>) -> (Vec<Next>, Vec<Pending>) {
    let read = read(answer);
    if read.lists.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let site = unbrowse_learn::site_of(&called.site);
    let others: Vec<Route> = store::load_routes().into_iter().filter(|r| r.id != called.id && r.socket.is_none() && unbrowse_learn::site_of(&r.site) == site).collect();
    let base = url::Url::parse(&called.root).ok();
    let public = sends_no_session(called);
    let (mut next, mut pending) = (Vec::new(), Vec::new());
    for other in others {
        let found = edge(called, &other, &read, base.as_ref(), asked, public);
        let mut route = other;
        if let Some((feed, _, _)) = &found {
            if keeps_more(&route.feeds, feed) {
                match store::update_route(&route.id, |now| keep(&mut now.feeds, feed.clone())) {
                    Ok(Some(now)) => route = now,
                    _ => continue,
                }
            }
        }
        if let Some((feed, first, Some(second))) = found {
            let kept = route.feeds.iter().find(|f| f.route == feed.route && f.records == feed.records);
            if kept.is_some_and(|f| f.check == Check::None) && !constants_bound(&route, &feed).is_empty() && checkable(&route) {
                pending.push(Pending { route: route.clone(), feed, first, second });
            }
        }
        for f in route.feeds.iter().filter(|f| f.route == called.id) {
            if let Some(n) = offer(&route, f, &read, base.as_ref(), asked) {
                if !next.contains(&n) {
                    next.push(n);
                }
            }
        }
    }
    (next, pending)
}

/// One of a route's values the edge looks for: the field of step `step` at `at`, an input's (its name, and its default
/// if it has one) or a constant shaped like an id.
#[derive(Clone, Debug)]
struct Slot {
    step: usize,
    at: Loc,
    value: Option<String>,
    input: Option<String>,
}

fn slots(route: &Route) -> Vec<Slot> {
    let mut out = Vec::new();
    for (n, s) in route.graph.steps.iter().enumerate() {
        for f in &s.fields {
            match (&f.class, &f.loc) {
                (Class::Input { name, secret: false, default, .. }, Loc::Path(_) | Loc::Query(_) | Loc::Json(_) | Loc::Form(_)) => {
                    out.push(Slot { step: n, at: f.loc.clone(), value: default.clone().filter(|d| !d.is_empty()), input: Some(name.clone()) })
                }
                (Class::Constant { value, .. }, Loc::Path(_) | Loc::Query(_)) if id_like(value) => out.push(Slot { step: n, at: f.loc.clone(), value: Some(value.clone()), input: None }),
                _ => {}
            }
        }
    }
    out
}

/// A constant shaped like an id: three characters or more with a digit in them, no spaces, not an address. A piece of an
/// address made of words (`listing`, `best-of`, `Archives`) says what the address is, not which record.
fn id_like(v: &str) -> bool {
    let n = v.chars().count();
    (3..=128).contains(&n) && !v.contains(char::is_whitespace) && !v.contains("://") && !a_plain_word(v) && v.chars().any(|c| c.is_ascii_digit())
}

type Values = HashMap<(usize, Loc), String>;

/// The best edge from `called`'s answer to `other`: the list whose records fill the most of `other`'s values, with
/// the values of its anchor and, when the edge binds a record's id, of a second record that differs in it.
fn edge(called: &Route, other: &Route, read: &Read, base: Option<&url::Url>, asked: &HashMap<String, String>, public: bool) -> Option<(Feed, Values, Option<Values>)> {
    let slots = slots(other);
    if slots.is_empty() {
        return None;
    }
    let shapes: Vec<(usize, Shape)> = other.graph.steps.iter().enumerate().filter_map(|(n, s)| Some((n, Shape::of(other, n, &s.url)?))).collect();
    let mut best: Option<(Feed, Option<usize>)> = None;
    for list in &read.lists {
        let (mut binds, mut anchor) = by_value(&slots, list, read, asked);
        let by_address = shapes.iter().filter_map(|(n, shape)| by_link(*n, shape, list, base)).max_by_key(|(b, a)| (a.is_some(), b.len()));
        if let Some((link_binds, link_anchor)) = by_address {
            anchor = anchor.or(link_anchor);
            for b in link_binds {
                if !binds.iter().any(|x| x.step == b.step && x.at == b.at) {
                    binds.push(b);
                }
            }
        }
        if !binds.iter().any(|b| matches!(b.from, Source::Record { .. })) {
            continue;
        }
        // Every value that says which record the route reads is the list's to fill, or the list's own: a value its
        // record or its answer holds (a store every record is in, a year a post's link carries). One shaped like an id
        // that the list neither fills nor holds (a company's number learned on another company's page) would answer
        // for that other record whatever the list holds: such a route isn't what the list feeds.
        let holds = |want: &str| {
            let in_link = |v: &str| link(base, v).is_some_and(|u| segments(&u).iter().any(|p| p == want));
            let in_record = anchor.and_then(|r| list.records.get(r)).is_some_and(|rec| rec.iter().any(|(_, v)| Fit::of(v, want).is_some() || in_link(v)));
            in_record || read.top.iter().any(|(_, v)| Fit::of(v, want).is_some())
        };
        let unfilled = |sl: &Slot| !binds.iter().any(|b| b.step == sl.step && b.at == sl.at);
        if slots.iter().any(|sl| unfilled(sl) && sl.value.as_deref().is_some_and(|v| id_like(v) && !holds(v))) {
            continue;
        }
        if best.as_ref().is_none_or(|(f, a)| (anchor.is_some(), binds.len()) > (a.is_some(), f.binds.len())) {
            best = Some((Feed { route: called.id.clone(), records: list.at.clone(), binds, shown: Vec::new(), check: Check::None }, anchor));
        }
    }
    let (mut feed, anchor) = best?;
    let list = read.lists.iter().find(|l| l.at == feed.records)?;
    let bound = feed.clone();
    let values = |r: usize| -> Option<Values> { bound.binds.iter().map(|b| Some(((b.step, b.at.clone()), value_of(other, &bound, b, list, r, read, base, asked)?))).collect() };
    let Some(anchor) = anchor else { return Some((feed, Values::new(), None)) };
    let first = values(anchor).unwrap_or_default();
    if public {
        feed.shown = slots
            .iter()
            .filter_map(|s| {
                let v = s.value.as_ref()?;
                let b = feed.binds.iter().find(|b| b.step == s.step && b.at == s.at && !matches!(b.from, Source::Asked { .. }))?;
                (first.get(&(b.step, b.at.clone())) == Some(v)).then(|| v.clone())
            })
            .collect();
    }
    let ids = constants_bound(other, &bound);
    let differs = |v: &Values| ids.iter().any(|b| v.get(&(b.step, b.at.clone())) != first.get(&(b.step, b.at.clone())));
    let second = (!first.is_empty()).then(|| (0..list.records.len()).filter(|r| *r != anchor).filter_map(values).find(differs)).flatten();
    Some((feed, first, second))
}

/// The binds the values of `list`'s records make: the record holding the most of the route's values whole is the
/// anchor, and each value is found in it, in the answer outside the list, or in what the call was asked.
fn by_value(slots: &[Slot], list: &List, read: &Read, asked: &HashMap<String, String>) -> (Vec<Bind>, Option<usize>) {
    let anchors_on = |s: &Slot| s.value.clone().filter(|v| (v.chars().count() >= MIN_TRACEABLE || id_like(v)) && !asked.values().any(|a| a == v));
    let found = |r: usize, want: &str| list.records[r].iter().find_map(|(rel, v)| Some((rel.clone(), Fit::of(v, want)?)));
    let wanted: Vec<String> = slots.iter().filter_map(anchors_on).collect();
    let anchor = (0..list.records.len())
        .map(|r| (r, wanted.iter().filter(|w| found(r, w).is_some()).count()))
        .filter(|(_, n)| *n > 0)
        .max_by_key(|(r, n)| (*n, std::cmp::Reverse(*r)));
    let Some((anchor, _)) = anchor else { return (Vec::new(), None) };
    let varies = |rel: &str| {
        let mut seen = list.records.iter().filter_map(|r| r.iter().find(|(k, _)| k == rel).map(|(_, v)| v));
        let first = seen.next();
        seen.any(|v| Some(v) != first)
    };
    let mut binds = Vec::new();
    for s in slots {
        let Some(want) = s.value.as_deref() else { continue };
        let from_record = found(anchor, want).filter(|(rel, _)| s.input.is_some() || varies(rel));
        let bind = match from_record {
            Some((rel, fit)) => Some((Source::Record { field: full(&list.at, &rel) }, fit)),
            None if s.input.is_some() || id_like(want) => read
                .top
                .iter()
                .find_map(|(at, v)| Some((Source::Answer { field: at.clone() }, Fit::of(v, want)?)))
                .or_else(|| asked.iter().find_map(|(k, v)| Some((Source::Asked { input: k.clone() }, Fit::of(v, want)?)))),
            None => None,
        };
        if let Some((from, fit)) = bind {
            binds.push(Bind { step: s.step, at: s.at.clone(), from, fit });
        }
    }
    (binds, Some(anchor))
}

/// The binds the links of `list`'s records make to step `step`'s address: for the field whose links take that shape,
/// each input's piece, and each id's piece that changes from link to link once one link is the step's own address.
fn by_link(step: usize, shape: &Shape, list: &List, base: Option<&url::Url>) -> Option<(Vec<Bind>, Option<usize>)> {
    let mut fields: Vec<&str> = list.records.iter().flat_map(|r| r.iter().map(|(k, _)| k.as_str())).collect();
    fields.sort_unstable();
    fields.dedup();
    let mut best: Option<(Vec<Bind>, Option<usize>)> = None;
    for rel in fields {
        let links: Vec<(usize, url::Url)> = list.records.iter().enumerate().filter_map(|(r, rec)| Some((r, link(base, &rec.iter().find(|(k, _)| k == rel)?.1)?))).collect();
        let fitting: Vec<(usize, Vec<String>)> = links.iter().filter_map(|(r, u)| Some((*r, shape.fits(u)?))).collect();
        let anchor = fitting.iter().find(|(_, p)| shape.is_own(p)).map(|(r, _)| *r);
        // Without the step's own address among them, the links say nothing of its ids: only those with the same ids count.
        let fitting: Vec<&(usize, Vec<String>)> = fitting.iter().filter(|(_, p)| anchor.is_some() || shape.same_ids(p)).collect();
        let Some(first) = fitting.first() else { continue };
        let field = full(&list.at, rel);
        let binds: Vec<Bind> = shape
            .pieces
            .iter()
            .enumerate()
            .filter(|(k, p)| match p {
                Piece::Input(_) => true,
                Piece::Id(_) => anchor.is_some() && fitting.iter().any(|(_, got)| got[*k] != first.1[*k]),
                Piece::Fixed(_) => false,
            })
            .map(|(k, _)| Bind { step, at: Loc::Path(k), from: Source::Record { field: field.clone() }, fit: Fit::Piece { of: Loc::Path(k) } })
            .collect();
        if !binds.is_empty() && best.as_ref().is_none_or(|(b, a)| (anchor.is_some(), binds.len()) > (a.is_some(), b.len())) {
            best = Some((binds, anchor));
        }
    }
    best
}

/// The value `b` takes from record `r` of `list`, for `feed` into `route`. A link gives one only when it is an address
/// of the step's shape, its ids the step's own but for those the feed fills: a record's other links (a tag's page, a
/// label's) say nothing of the record the route reads.
#[allow(clippy::too_many_arguments)]
fn value_of(route: &Route, feed: &Feed, b: &Bind, list: &List, r: usize, read: &Read, base: Option<&url::Url>, asked: &HashMap<String, String>) -> Option<String> {
    let raw = match &b.from {
        Source::Record { field } => list.records.get(r)?.iter().find(|(k, _)| full(&list.at, k) == *field).map(|(_, v)| v.clone())?,
        Source::Answer { field } => read.top.iter().find(|(k, _)| k == field)?.1.clone(),
        Source::Asked { input } => asked.get(input)?.clone(),
    };
    if matches!(b.fit, Fit::Piece { .. }) {
        let shape = Shape::of(route, b.step, &route.graph.steps.get(b.step)?.url)?;
        let filled: Vec<usize> = feed.binds.iter().filter(|x| x.step == b.step).filter_map(|x| if let Loc::Path(k) = x.at { Some(k) } else { None }).collect();
        shape.fits(&link(base, &raw)?).filter(|got| shape.ids_but(got, &filled))?;
    }
    b.fit.read(&raw, base).filter(|v| !v.is_empty())
}

/// The binds of `feed` that fill a constant of `route`: the ids it would make inputs.
fn constants_bound<'f>(route: &Route, feed: &'f Feed) -> Vec<&'f Bind> {
    feed.binds.iter().filter(|b| input_at(&route.graph, b.step, &b.at).is_none()).collect()
}

/// The name of the input at step `step`'s `at` in `graph`, if a value there is the caller's.
fn input_at(graph: &Graph, step: usize, at: &Loc) -> Option<String> {
    graph.steps.get(step)?.fields.iter().find_map(|f| match &f.class {
        Class::Input { name, .. } if f.loc == *at => Some(name.clone()),
        _ => None,
    })
}

fn constant_at(route: &Route, step: usize, at: &Loc) -> Option<String> {
    route.graph.steps.get(step)?.fields.iter().find_map(|f| match &f.class {
        Class::Constant { value, .. } if f.loc == *at => Some(value.clone()),
        _ => None,
    })
}

/// What a caller of the feeding route is told of edge `f`: offered once each value it fills is one of `route`'s
/// inputs, or a constant this answer holds as it is. A list's other records are never read through one record's ids.
fn offer(route: &Route, f: &Feed, read: &Read, base: Option<&url::Url>, asked: &HashMap<String, String>) -> Option<Next> {
    let list = read.lists.iter().find(|l| l.at == f.records)?;
    let first = (0..list.records.len()).find(|r| f.binds.iter().all(|b| value_of(route, f, b, list, *r, read, base, asked).is_some()))?;
    let mut inputs = BTreeMap::new();
    let mut example = BTreeMap::new();
    for b in &f.binds {
        let v = value_of(route, f, b, list, first, read, base, asked)?;
        match input_at(&route.graph, b.step, &b.at) {
            Some(name) => {
                let mut said = serde_json::to_value(&b.from).ok()?;
                if !b.fit.is_same() {
                    said["fit"] = serde_json::to_value(&b.fit).ok()?;
                }
                inputs.insert(name.clone(), said);
                example.insert(name, v);
            }
            None => {
                let stays = matches!(b.from, Source::Answer { .. } | Source::Asked { .. }) && constant_at(route, b.step, &b.at).as_deref() == Some(v.as_str());
                if !stays {
                    return None;
                }
            }
        }
    }
    let names: Vec<&str> = inputs.keys().map(String::as_str).collect();
    let reads = format!("one record of {}, by {}", f.records, names.join(", "));
    (!inputs.is_empty()).then(|| Next { route: route.id.clone(), what: route.what.clone(), reads, records: f.records.clone(), inputs, example })
}

/// Whether keeping `f` would change `feeds`: a new edge, other binds, or values shown publicly for the first time.
fn keeps_more(feeds: &[Feed], f: &Feed) -> bool {
    let mut after = feeds.to_vec();
    keep(&mut after, f.clone());
    after != feeds
}

/// Keeps `f` among `feeds`, one edge per feeding route and list. What was once shown publicly stays shown, and a check
/// made stays made while the edge binds the same values.
fn keep(feeds: &mut Vec<Feed>, mut f: Feed) {
    match feeds.iter_mut().find(|e| e.route == f.route && e.records == f.records) {
        Some(e) => {
            for s in e.shown.drain(..) {
                if !f.shown.contains(&s) {
                    f.shown.push(s);
                }
            }
            let same_slots = e.binds.len() == f.binds.len() && e.binds.iter().all(|x| f.binds.iter().any(|y| y.step == x.step && y.at == x.at));
            if same_slots {
                f.check = e.check;
            }
            *e = f;
        }
        None => feeds.push(f),
    }
}

/// Whether a call of `route` sends nothing of anyone's session: no cookie the walk didn't see the site hand out, no
/// value the node minted, no header seen once with no source, no secret, and no credential. What it answers is what the
/// site shows anyone. A write is never counted: what it answers is what that one call made.
pub fn sends_no_session(route: &Route) -> bool {
    !route.write
        && !route.judged.writes
        && route.socket.is_none()
        && !route.inputs.iter().any(|i| i.secret)
        && route.graph.steps.iter().flat_map(|s| &s.fields).all(|f| match (&f.class, &f.loc) {
            (Class::Derived { .. }, _) => true,
            (Class::Minted { .. }, _) => false,
            (_, Loc::Cookie(_)) => false,
            (Class::Unconfirmed { .. }, Loc::Header(_)) => false,
            (_, loc) => !crate::recipe::credential_field(loc),
        })
}

/// Whether the node may call `route` on its own to check an edge: a read it learned itself, that runs without a
/// browser, and whose body isn't on the network (a listing names the body as it was published).
fn checkable(route: &Route) -> bool {
    route.listing.is_none() && route.fetched.is_none() && !route.write && !route.judged.writes && !store::route_writes(route) && !route.graph.steps.iter().any(|s| s.needs_browser)
}

/// The second sighting of `p`'s ids: the route, with the constants the edge binds made inputs, called with the
/// anchor's values and with the other record's. Both must answer, alike in shape and different in what they say, for
/// the route to take the ids from then on; either way the edge keeps how it went. Two calls, once per edge.
pub fn check(p: Pending) -> Check {
    // A host the owner excluded is one the node never calls, as for any call (`run::call_with`).
    if store::excluded_host(&p.route, &store::load_settings().excluded).is_some() {
        return Check::Failed;
    }
    let Some((graph, added, renamed)) = promoted(&p.route, &p.feed) else { return Check::Failed };
    let now_named = |old: &str| renamed.iter().find(|(o, _)| o == old).map(|(_, n)| n.clone()).unwrap_or_else(|| old.to_string());
    let named = |values: &Values| -> HashMap<String, String> {
        let mut out: HashMap<String, String> = p.route.inputs.iter().filter_map(|i| Some((now_named(&i.name), i.default.clone()?))).collect();
        out.extend(values.iter().filter_map(|((s, at), v)| Some((input_at(&graph, *s, at)?, v.clone()))));
        out
    };
    let call = |values: HashMap<String, String>| -> Option<Value> {
        let mut client = unbrowse_learn::RouteClient::new(graph.clone())
            .with_chrome_transport()
            .with_egress(crate::share::egress(&p.route))
            .with_session_store(store::jars_dir());
        client.call(&values).ok()
    };
    let passed = match (call(named(&p.first)), call(named(&p.second))) {
        (Some(a), Some(b)) => a != b && alike(&a, &b),
        _ => false,
    };
    let check = if passed { Check::Passed } else { Check::Failed };
    let before = serde_json::to_value(&p.route.graph).ok();
    let _ = store::update_route(&p.route.id, |now| {
        let same = serde_json::to_value(&now.graph).ok() == before;
        if passed && same {
            now.graph = graph.clone();
            now.path = path_of(&now.graph).unwrap_or_else(|| now.path.clone());
            for i in now.inputs.iter_mut() {
                i.name = now_named(&i.name);
            }
            now.inputs.extend(added.iter().cloned());
        }
        if let Some(f) = now.feeds.iter_mut().find(|f| f.route == p.feed.route && f.records == p.feed.records) {
            f.check = if same { check } else { Check::None };
        }
    });
    check
}

/// Two answers of one route for two records: the same fields, mostly.
fn alike(a: &Value, b: &Value) -> bool {
    let of = |v: &Value| unbrowse_learn::fields::paths(v).into_iter().map(|f| f.path).collect::<std::collections::BTreeSet<_>>();
    let (a, b) = (of(a), of(b));
    let shared = a.intersection(&b).count();
    shared > 0 && shared * 2 >= a.len().min(b.len())
}

/// `route`'s graph with each constant `feed` binds made an input, named for where its value comes from, and the
/// inputs that adds. None when a constant can't be taken out of its step's address.
fn promoted(route: &Route, feed: &Feed) -> Option<(Graph, Vec<store::RouteInput>, Vec<(String, String)>)> {
    let mut graph = route.graph.clone();
    let mut names: Vec<String> = route.inputs.iter().map(|i| i.name.clone()).collect();
    let mut added = Vec::new();
    // An input the walk named for a value beside it (`/{accession}/{000147733326000061}`) is named for the field the
    // list fills it from, once the list feeds it: a name with no letter in it says nothing of what it takes.
    let mut renamed = Vec::new();
    for b in feed.binds.iter().filter(|b| matches!(b.from, Source::Record { .. } | Source::Answer { .. })) {
        let Some(old) = input_at(&graph, b.step, &b.at) else { continue };
        if old.chars().any(|c| c.is_ascii_alphabetic()) {
            continue;
        }
        let stem = name_for(b, &graph.steps.get(b.step)?.url);
        if stem == "id" || stem.chars().all(|c| !c.is_ascii_alphabetic()) {
            continue;
        }
        let mut name = stem.clone();
        let mut n = 2;
        while names.contains(&name) {
            name = format!("{stem}_{n}");
            n += 1;
        }
        let field = graph.steps.get_mut(b.step)?.fields.iter_mut().find(|f| f.loc == b.at)?;
        if let Class::Input { name: n, .. } = &mut field.class {
            *n = name.clone();
        }
        if let Some(page) = graph.page.as_mut() {
            *page = page.replace(&format!("{{{old}}}"), &format!("{{{name}}}"));
        }
        names.push(name.clone());
        renamed.push((old, name));
    }
    for b in constants_bound(route, feed) {
        let step = graph.steps.get_mut(b.step)?;
        let mut name = name_for(b, &step.url);
        let stem = name.clone();
        let mut n = 2;
        while names.contains(&name) {
            name = format!("{stem}_{n}");
            n += 1;
        }
        let field = step.fields.iter_mut().find(|f| f.loc == b.at)?;
        let Class::Constant { value, .. } = &field.class else { return None };
        let value = value.clone();
        field.class = Class::Input { name: name.clone(), secret: false, default: Some(value.clone()), optional: false };
        let before = step.url.clone();
        crate::recipe::promote(&mut step.url, &mut step.body, &b.at, &value);
        if matches!(b.at, Loc::Path(_)) && step.url == before {
            return None;
        }
        names.push(name.clone());
        added.push(store::RouteInput { name, secret: false, default: Some(value), file: false, optional: false, options: Vec::new() });
    }
    Some((graph, added, renamed))
}

/// A name for the input a bound constant becomes: the field it comes from (`accessionNumber`), the query key it sits
/// under, or the word before it in the address (`/listings/{listing}`).
fn name_for(b: &Bind, url: &str) -> String {
    let clean = |s: &str| -> String { s.chars().filter(|c| c.is_alphanumeric() || *c == '_').collect() };
    let named = match (&b.from, &b.at) {
        (_, Loc::Query(k)) => clean(k),
        (Source::Record { field } | Source::Answer { field }, _) if !matches!(b.fit, Fit::Piece { .. }) => clean(field.rsplit(['.', '[', '{']).map(|p| p.trim_end_matches([']', '}'])).find(|p| !p.is_empty()).unwrap_or_default()),
        (Source::Asked { input }, _) => clean(input),
        (_, Loc::Path(i)) => {
            let segments: Vec<&str> = url.split(['?', '#']).next().unwrap_or_default().split('/').collect();
            segments.get(2 + i).map(|s| clean(s)).filter(|s| !s.is_empty() && !s.starts_with("path") && !s.chars().all(|c| c.is_ascii_digit())).unwrap_or_else(|| format!("part{i}"))
        }
        _ => String::new(),
    };
    if named.is_empty() { "id".into() } else { named }
}

/// The address `graph`'s target is called at, as a route record says it.
fn path_of(graph: &Graph) -> Option<String> {
    let url = &graph.steps.last()?.url;
    Some(url.splitn(4, '/').nth(3).map(|p| format!("/{p}")).unwrap_or_else(|| "/".into()))
}

/// One piece of a step's address path: a fixed word, a constant shaped like an id, or an input's place (its default).
#[derive(Clone, Debug)]
enum Piece {
    Fixed(String),
    Id(String),
    Input(Option<String>),
}

/// A step's address: its host and its path pieces. Only an address with a fixed word in it has a shape to match.
struct Shape {
    host: String,
    pieces: Vec<Piece>,
}

impl Shape {
    fn of(route: &Route, step: usize, template: &str) -> Option<Shape> {
        let u = url::Url::parse(&template.replace('{', "%7B").replace('}', "%7D")).ok()?;
        let fields = &route.graph.steps.get(step)?.fields;
        let pieces: Vec<Piece> = segments(&u)
            .into_iter()
            .enumerate()
            .map(|(k, p)| match fields.iter().find(|f| f.loc == Loc::Path(k)).map(|f| &f.class) {
                Some(Class::Input { default, .. }) => Piece::Input(default.clone()),
                _ if p.starts_with('{') && p.ends_with('}') => Piece::Input(None),
                Some(Class::Constant { value, .. }) if id_like(value) => Piece::Id(value.clone()),
                _ => Piece::Fixed(p),
            })
            .collect();
        pieces.iter().any(|p| matches!(p, Piece::Fixed(w) if !w.is_empty())).then(|| Shape { host: u.host_str().unwrap_or_default().to_lowercase(), pieces })
    }

    /// The pieces of `u`, when it is an address of this shape: the same host, as many pieces, each fixed word the same
    /// and each other piece filled.
    fn fits(&self, u: &url::Url) -> Option<Vec<String>> {
        if u.host_str()?.to_lowercase() != self.host {
            return None;
        }
        let got = segments(u);
        let fits = got.len() == self.pieces.len() && got.iter().zip(&self.pieces).all(|(g, p)| !g.is_empty() && !matches!(p, Piece::Fixed(w) if w != g));
        fits.then_some(got)
    }

    /// Whether `got` is the step's own address: every id and every input's default the same.
    fn is_own(&self, got: &[String]) -> bool {
        got.iter().zip(&self.pieces).all(|(g, p)| match p {
            Piece::Fixed(_) => true,
            Piece::Id(v) => g == v,
            Piece::Input(d) => d.as_ref().is_some_and(|d| d == g),
        })
    }

    fn same_ids(&self, got: &[String]) -> bool {
        self.ids_but(got, &[])
    }

    /// Whether `got` has the step's own ids at every piece but those at `filled`.
    fn ids_but(&self, got: &[String], filled: &[usize]) -> bool {
        got.iter().zip(&self.pieces).enumerate().all(|(k, (g, p))| filled.contains(&k) || !matches!(p, Piece::Id(v) if v != g))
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
    if v.len() > 2048 || v.contains(char::is_whitespace) {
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

/// The fields a list's records are told apart by, for each list `next` reads further: what kind each record is, so the
/// caller can pick which one to read (a filing's form, a listing's category). A field is one when most records hold it
/// as a short value, some of its values have letters in them, and its values repeat: fewer kinds than records, more
/// than one. An id, a date or a title differs from record to record, and a column of numbers or flags names no kind.
pub fn kinds(answer: &Value, next: &[Next]) -> Vec<String> {
    let read = read(answer);
    let mut out = Vec::new();
    for list in read.lists.iter().filter(|l| next.iter().any(|n| n.records == l.at)) {
        let mut by: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for record in &list.records {
            for (rel, v) in record {
                by.entry(rel.as_str()).or_default().push(v.as_str());
            }
        }
        for (rel, values) in by {
            let n = values.len();
            if n * 2 < list.records.len() || values.iter().any(|v| v.chars().count() > 32) {
                continue;
            }
            let worded = values.iter().any(|v| v.chars().any(char::is_alphabetic));
            let distinct: std::collections::BTreeSet<&str> = values.iter().copied().collect();
            if worded && distinct.len() >= 2 && distinct.len() < n && distinct.len() * 2 <= n.max(4) {
                out.push(full(&list.at, rel));
            }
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
    if depth > 12 || out.lists.len() >= MOST_LISTS {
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
                Value::Object(m) if depth < 6 => go(m, &path, out, depth + 1),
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

    #[test]
    fn a_list_that_links_to_a_records_page_feeds_the_route_that_reads_it() {
        store::scratch_home("feeds-links");
        store::save_route(&detail("pets.example")).unwrap();
        let answer = json!({ "title": "Places", "links": [
            { "url": "https://pets.example/about/", "text": "About" },
            { "url": "/listing/maple-house/", "text": "Maple House" },
            { "url": "https://pets.example/listing/spruce-cafe/", "text": "Spruce" },
        ]});
        let (next, pending) = follow(&list("pets.example"), &answer, &none());
        assert!(pending.is_empty(), "nothing to promote: the slug is already an input");
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!(next[0].records, "links[]");
        assert_eq!(next[0].inputs["listing"], json!({ "in": "record", "field": "links[].url", "fit": { "fit": "piece", "of": { "in": "path", "key": 1 } } }));
        assert_eq!(next[0].example["listing"], "maple-house");
        assert!(store::load_route("detail").unwrap().shown_publicly("spruce-cafe"), "the list showed the default's own page to a call with no session");
    }

    #[test]
    fn a_list_holding_a_records_value_whole_feeds_the_route_that_reads_it() {
        store::scratch_home("feeds-whole");
        store::save_route(&detail("pets.example")).unwrap();
        let answer = json!({ "results": [{ "slug": "maple-house" }, { "slug": "spruce-cafe" }] });
        let (next, _) = follow(&list("pets.example"), &answer, &none());
        assert_eq!(next.iter().map(|n| (n.records.as_str(), n.inputs["listing"]["field"].as_str().unwrap())).collect::<Vec<_>>(), [("results[]", "results[].slug")]);
        assert!(store::load_route("detail").unwrap().shown_publicly("spruce-cafe"));
    }

    /// An answer that names what it was asked (a search's own words, in a tracking record) lists nothing to ask next.
    #[test]
    fn an_answer_saying_back_its_ask_feeds_nothing() {
        store::scratch_home("feeds-echo");
        store::save_route(&detail("pets.example")).unwrap();
        let answer = json!({ "events": [{ "query": "spruce-cafe" }, { "query": "spruce-cafe" }] });
        let asked = HashMap::from([("q".to_string(), "spruce-cafe".to_string())]);
        assert!(follow(&list("pets.example"), &answer, &asked).0.is_empty());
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
        assert!(follow(&list("mag.example"), &answer, &none()).0.is_empty());
    }

    /// A list behind the owner's session links to records only they can see: the edge is kept, the default stays theirs.
    #[test]
    fn a_list_read_with_a_session_never_makes_a_default_public() {
        store::scratch_home("feeds-session");
        store::save_route(&detail("pets.example")).unwrap();
        let mine = route("mine", "pets.example", "https://pets.example/api/my/saved", json!([{ "loc": { "in": "cookie", "key": "sid" }, "class": "minted", "name": "sid" }]), json!([]));
        let answer = json!({ "saved": [{ "slug": "spruce-cafe" }] });
        assert_eq!(follow(&mine, &answer, &none()).0.len(), 1);
        let kept = store::load_route("detail").unwrap();
        assert_eq!(kept.feeds.len(), 1);
        assert!(!kept.shown_publicly("spruce-cafe"));
    }

    #[test]
    fn another_sites_list_feeds_nothing() {
        store::scratch_home("feeds-other-site");
        store::save_route(&detail("pets.example")).unwrap();
        let answer = json!({ "results": [{ "slug": "spruce-cafe" }] });
        assert!(follow(&list("cafes.example"), &answer, &none()).0.is_empty());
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
    /// numbers fixed in its address: on a local site, for the second sighting to reach.
    fn filings(port: u16) -> (Route, Route, Value) {
        let doc = route(
            "doc",
            "127.0.0.1",
            &format!("http://127.0.0.1:{port}/Archives/edgar/data/1477333/000147733326000061/{{path[5]}}"),
            json!([constant(0, "Archives"), constant(1, "edgar"), constant(2, "data"), constant(3, "1477333"), constant(4, "000147733326000061"), path_input(5, "doc", "cloud-20260930.htm")]),
            json!([input("doc", "cloud-20260930.htm")]),
        );
        let subs = route("subs", "127.0.0.1", &format!("http://127.0.0.1:{port}/submissions/{{path[1]}}"), json!([path_input(1, "submissions", "CIK0001477333.json")]), json!([input("submissions", "CIK0001477333.json")]));
        let answer = json!({ "cik": "1477333", "name": "Cloudflare", "filings": { "recent": {
            "accessionNumber": ["0001477333-26-000099", "0001477333-26-000061", "0001477333-26-000050"],
            "form": ["8-K", "10-Q", "10-Q"],
            "primaryDocument": ["net-8k.htm", "cloud-20260930.htm", "cloud-20260630.htm"] } } });
        (doc, subs, answer)
    }

    /// A search of a company's filings by form, learned on another company's: it takes the form a list's record holds,
    /// and keeps the other company's number.
    fn search_by_form(port: u16) -> Route {
        let query = |key: &str, name: &str, default: &str| json!({ "loc": { "in": "query", "key": key }, "class": "input", "name": name, "secret": false, "default": default });
        route(
            "search",
            "127.0.0.1",
            &format!("http://127.0.0.1:{port}/cgi-bin/browse-edgar?action={{action}}&CIK={{CIK}}&type={{type}}"),
            json!([query("action", "action", "getcompany"), query("CIK", "CIK", "0001318605"), query("type", "type", "10-Q")]),
            json!([input("action", "getcompany"), input("CIK", "0001318605"), input("type", "10-Q")]),
        )
    }

    /// A route that a list's record fills only in part, leaving a value shaped like an id as it was learned (another
    /// company's number), would answer for that other record whatever the list holds: the list doesn't feed it.
    #[test]
    fn a_route_left_holding_another_records_id_is_never_fed() {
        store::scratch_home("feeds-another-id");
        let (_, subs, answer) = filings(9);
        store::save_route(&search_by_form(9)).unwrap();
        let (next, pending) = follow(&subs, &answer, &asked_for_cloudflare());
        assert!(next.is_empty() && pending.is_empty(), "{next:?}");
        assert!(store::load_route("search").unwrap().feeds.is_empty());
    }

    fn asked_for_cloudflare() -> HashMap<String, String> {
        HashMap::from([("submissions".to_string(), "CIK0001477333.json".to_string())])
    }

    /// A route learned from one filing holds the filing's ids as constants. Offered to a list's every record, it read
    /// each one through that filing's numbers: no edge is offered until the ids are inputs.
    #[test]
    fn a_records_ids_bind_from_its_own_row_and_the_edge_waits_for_them() {
        store::scratch_home("feeds-filings-bind");
        let (doc, subs, answer) = filings(9);
        store::save_route(&doc).unwrap();
        let (next, pending) = follow(&subs, &answer, &asked_for_cloudflare());
        assert!(next.is_empty(), "a list's records can't be read through one filing's numbers: {next:?}");
        let feed = &store::load_route("doc").unwrap().feeds[0];
        assert_eq!(feed.records, "filings.recent");
        let bound = |k: usize| feed.binds.iter().find(|b| b.at == Loc::Path(k)).map(|b| (b.from.clone(), b.fit.clone()));
        assert_eq!(bound(3), Some((Source::Answer { field: "cik".into() }, Fit::Same)));
        assert_eq!(bound(4), Some((Source::Record { field: "filings.recent.accessionNumber".into() }, Fit::Joined)));
        assert_eq!(bound(5), Some((Source::Record { field: "filings.recent.primaryDocument".into() }, Fit::Same)));
        assert!(bound(2).is_none(), "a plain word is the address's, never a record's");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].second[&(0, Loc::Path(4))], "000147733326000099", "the second sighting reads another filing");
    }

    fn serve(pages: Vec<(&str, &str)>) -> u16 {
        crate::run::test_site(pages.into_iter().map(|(p, b)| (&*Box::leak(p.to_string().into_boxed_str()), 200, "application/json", b.to_string())).collect())
    }

    /// Two filings answer, each its own: the ids become inputs, and the list's every record is now one call.
    #[test]
    fn ids_a_second_record_answers_for_become_inputs() {
        store::scratch_home("feeds-filings-check");
        let port = serve(vec![
            ("/Archives/edgar/data/1477333/000147733326000061/cloud-20260930.htm", r#"{"title":"10-Q","period":"2026-09-30"}"#),
            ("/Archives/edgar/data/1477333/000147733326000099/net-8k.htm", r#"{"title":"8-K","period":"2026-10-02"}"#),
        ]);
        let (doc, subs, answer) = filings(port);
        store::save_route(&doc).unwrap();
        let (_, mut pending) = follow(&subs, &answer, &asked_for_cloudflare());
        assert_eq!(check(pending.remove(0)), Check::Passed);
        let now = store::load_route("doc").unwrap();
        assert_eq!(now.path, "/Archives/edgar/data/{path[3]}/{path[4]}/{path[5]}");
        assert_eq!(now.inputs.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["doc", "cik", "accessionNumber"]);
        let (next, pending) = follow(&subs, &answer, &asked_for_cloudflare());
        assert!(pending.is_empty(), "checked once");
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!(next[0].example, BTreeMap::from([("cik".into(), "1477333".into()), ("accessionNumber".into(), "000147733326000099".into()), ("doc".into(), "net-8k.htm".into())]));
        assert_eq!(next[0].inputs["accessionNumber"]["fit"], json!({ "fit": "joined" }));
    }

    /// The walk named the document's input for the filing number before it in the address, a name that says nothing.
    /// Once the list feeds it, it takes the name of the field it is filled from, and `next` says what a call reads.
    #[test]
    fn an_input_named_for_a_value_takes_its_fields_name() {
        store::scratch_home("feeds-rename");
        let port = serve(vec![
            ("/Archives/edgar/data/1477333/000147733326000061/cloud-20260930.htm", r#"{"title":"10-Q","period":"2026-09-30"}"#),
            ("/Archives/edgar/data/1477333/000147733326000099/net-8k.htm", r#"{"title":"8-K","period":"2026-10-02"}"#),
        ]);
        let (mut doc, subs, answer) = filings(port);
        let field = doc.graph.steps[0].fields.iter_mut().find(|f| f.loc == Loc::Path(5)).unwrap();
        if let Class::Input { name, .. } = &mut field.class {
            *name = "000147733326000061".into();
        }
        doc.inputs[0].name = "000147733326000061".into();
        store::save_route(&doc).unwrap();
        let (_, mut pending) = follow(&subs, &answer, &asked_for_cloudflare());
        assert_eq!(check(pending.remove(0)), Check::Passed);
        let now = store::load_route("doc").unwrap();
        assert_eq!(now.inputs.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["primaryDocument", "cik", "accessionNumber"]);
        let (next, _) = follow(&subs, &answer, &asked_for_cloudflare());
        assert_eq!(next[0].example["primaryDocument"], "net-8k.htm");
        assert_eq!(next[0].reads, "one record of filings.recent, by accessionNumber, cik, primaryDocument");
    }

    /// A list `next` reads further shows what kind each record is, for the caller to pick one by: a filing's form, which
    /// repeats, and never its number, its document or its date, which differ from filing to filing.
    #[test]
    fn a_fed_lists_records_show_what_kind_each_is() {
        let (_, _, answer) = filings(9);
        let next = vec![Next { route: "doc".into(), what: String::new(), reads: String::new(), records: "filings.recent".into(), inputs: BTreeMap::new(), example: BTreeMap::new() }];
        assert_eq!(kinds(&answer, &next), ["filings.recent.form"]);
        assert!(kinds(&answer, &[]).is_empty(), "a list nothing reads further shows only its defaults");
        let slugs = json!({ "results": [{ "slug": "maple-house", "kind": "cafe" }, { "slug": "spruce-cafe", "kind": "cafe" }, { "slug": "oak-bar", "kind": "bar" }] });
        let next = vec![Next { records: "results[]".into(), ..next[0].clone() }];
        assert_eq!(kinds(&slugs, &next), ["results[].kind"]);
        // Most of a company's filings are a form named by a number alone; its act is a column of numbers, no kind.
        let insider = json!({ "filings": { "recent": {
            "accessionNumber": ["a1", "a2", "a3", "a4", "a5", "a6"], "form": ["4", "4", "10-Q", "4", "8-K", "4"],
            "act": ["34", "34", "34", "", "34", "33"], "isXBRL": [0, 0, 1, 0, 1, 0] } } });
        let next = vec![Next { records: "filings.recent".into(), ..next[0].clone() }];
        assert_eq!(kinds(&insider, &next), ["filings.recent.form"]);
    }

    /// A second filing the site doesn't answer for says the numbers aren't the record's: the route stays as it is.
    #[test]
    fn ids_a_second_record_fails_for_stay_constants() {
        store::scratch_home("feeds-filings-fail");
        let port = serve(vec![("/Archives/edgar/data/1477333/000147733326000061/cloud-20260930.htm", r#"{"title":"10-Q"}"#)]);
        let (doc, subs, answer) = filings(port);
        store::save_route(&doc).unwrap();
        let (_, mut pending) = follow(&subs, &answer, &asked_for_cloudflare());
        assert_eq!(check(pending.remove(0)), Check::Failed);
        let now = store::load_route("doc").unwrap();
        assert_eq!(now.path, doc.path, "nothing promoted");
        assert_eq!(now.feeds[0].check, Check::Failed);
        let (next, pending) = follow(&subs, &answer, &asked_for_cloudflare());
        assert!(pending.is_empty() && next.is_empty(), "a failed check isn't made again, and offers nothing");
    }

    /// A detail route with no inputs at all: the record's id is in its address, and a search lists it by that id.
    #[test]
    fn a_route_with_no_inputs_is_anchored_by_its_id() {
        store::scratch_home("feeds-no-inputs");
        let one = route("one", "shop.example", "https://shop.example/api/listings/1468878166/detail", json!([constant(2, "1468878166")]), json!([]));
        store::save_route(&one).unwrap();
        let search = route("search", "shop.example", "https://shop.example/api/search", json!([]), json!([]));
        let answer = json!({ "data": { "results": [{ "card": { "id": 1468000001_u64, "title": "Lens" } }, { "card": { "id": 1468878166_u64, "title": "Kit" } }] } });
        let (next, pending) = follow(&search, &answer, &none());
        assert!(next.is_empty());
        let feed = &store::load_route("one").unwrap().feeds[0];
        assert_eq!(feed.binds, vec![Bind { step: 0, at: Loc::Path(2), from: Source::Record { field: "data.results[].card.id".into() }, fit: Fit::Same }]);
        assert_eq!(pending[0].second[&(0, Loc::Path(2))], "1468000001");
        assert_eq!(name_for(&feed.binds[0], &one.graph.steps[0].url), "id");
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
        let (next, _) = follow(&archive, &answer, &none());
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!(next[0].example, BTreeMap::from([("post".into(), "dog-cafes.html".into())]));
    }

    /// A hyphenated word in an address (`best-of`) is the address's own word, and the address keeps its shape.
    #[test]
    fn a_word_with_a_hyphen_is_no_id() {
        store::scratch_home("feeds-hyphen");
        let guide = route("guide", "dogs.example", "https://dogs.example/best-of/{path[1]}", json!([constant(0, "best-of"), path_input(1, "guide", "dog-parks-2026")]), json!([input("guide", "dog-parks-2026")]));
        store::save_route(&guide).unwrap();
        let index = route("index", "dogs.example", "https://dogs.example/best-of", json!([]), json!([]));
        let answer = json!({ "links": [{ "url": "https://dogs.example/best-of/dog-cafes-2026" }, { "url": "https://dogs.example/adopt" }] });
        let (next, _) = follow(&index, &answer, &none());
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!(next[0].example, BTreeMap::from([("guide".into(), "dog-cafes-2026".into())]));
        assert!(!id_like("best-of") && id_like("1477333") && id_like("0001477333-26-000061") && !id_like("04"));
    }

    /// The same value in every record is the list's, not a record's id: it stays the route's own.
    #[test]
    fn a_value_every_record_shares_is_no_records_id() {
        store::scratch_home("feeds-shared-value");
        let one = route("one", "shop.example", "https://shop.example/api/stores/SG-778812/items/{path[4]}", json!([constant(2, "SG-778812"), path_input(4, "item", "lamp-0042")]), json!([input("item", "lamp-0042")]));
        store::save_route(&one).unwrap();
        let search = route("search", "shop.example", "https://shop.example/api/search", json!([]), json!([]));
        let answer = json!({ "items": [{ "store": "SG-778812", "sku": "lamp-0042" }, { "store": "SG-778812", "sku": "lamp-0043" }] });
        let (next, pending) = follow(&search, &answer, &none());
        assert!(pending.is_empty(), "{pending:?}");
        assert_eq!(next.len(), 1, "{next:?}");
        assert_eq!(next[0].example, BTreeMap::from([("item".into(), "lamp-0042".into())]));
    }
}
