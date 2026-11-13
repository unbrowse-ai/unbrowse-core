//! What a route is made of: its slots, its steps, each step's holes, and the ways each hole is filled.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::expr::Expr;

/// The version of the body this crate writes and reads. A body of a later version is refused whole: a part of it
/// this evaluator does not know could change what the rest means.
pub const VERSION: u32 = 2;

/// A route: one thing a site does, as the calls that do it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    pub v: u32,
    /// The site the route calls, as its registrable domain.
    pub site: String,
    /// What a caller may write: every value of theirs the steps send.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<Slot>,
    /// The steps, in an order they can run in. The answer's step is among them.
    pub steps: Vec<Step>,
    pub answer: Answer,
}

/// A value the caller writes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    pub name: String,
    /// A secret is filled from the caller's own vault and never kept in a body (`credential.never`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub secret: bool,
    /// What the walk sent here, as an example of what to write. Never a secret's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub example: Option<String>,
    /// The values the page offered for it, where it offered any.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
}

/// One request of a route.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// The step's name in this body: what a later step's read names.
    pub id: String,
    pub method: String,
    /// The address as walked, without its query, and with `{path[i]}` where piece `i` of the path is a hole. The
    /// query is written from the holes that sit in it, in their order.
    pub url: String,
    /// The places of the request that are not fixed text, in the order the request carries them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holes: Vec<Hole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Form>,
    /// The status the site answered with when the step was learned: a step that was refused then is expected to be
    /// refused again.
    pub expect: u16,
    /// A page's script made this call, so it goes out as a script's call does, from that page. None for a page,
    /// which is asked for as a page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<Caller>,
    /// The page's own request is this step's request: no way of this body makes all of it, and the step is made at
    /// rung 3 or below (`learn.rung`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub page: bool,
    /// The step may change what the site holds. It is never sent to try something and never sent twice.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub writes: bool,
    /// The page sent this call by itself as it loaded, before anything was done on it, and was answered with data:
    /// every visit to the page sends it again. What the node's caller reads of a step beside its address: such a call
    /// only asks, and one that nothing after it reads need not be sent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_load: bool,
    /// The step's answer set a cookie when it was learned: the site's session bookkeeping, or its state kept in a
    /// cookie. What the node's caller reads of a step beside its address: a call the page sent as it loaded that set
    /// one may still change what the site holds, and a step that sets one is asked live, not read from a page kept.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sets_cookie: bool,
    /// Seconds the step's reply stays good for the same values (`learn.lifetime`). None: asked on every call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lifetime: Option<u64>,
    /// The shape of the step's reply when it was learned: its keys and the kinds of their values, with no value.
    /// The answer's is what a call's answer is held to; another step's says what it answered with. None when the
    /// reply held no JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<Value>,
}

/// The page a script's call goes out from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Caller {
    /// The page's origin (scheme and host). None: the call's own origin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// A place in a request whose value is made for each call, and the ways to make it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hole {
    pub at: Place,
    /// Cheapest first. The first way that is ready fills the hole.
    pub ways: Vec<Way>,
    /// The value is written over what the body's template holds there. Without it a value goes only where the
    /// template is empty, so a fixed leaf keeps its type.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub over: bool,
    /// Seen once, with nothing to say what it is: sent as walked until a second sighting settles it. A body with an
    /// open hole is not published.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
}

/// One way to fill a hole: an expression, and the rung of the maker it needs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Way {
    /// 0 the walk's own values, 1 an expression of standard operations, 2 a function run for the value.
    pub rung: u8,
    pub expr: Expr,
}

/// Where in a request a value sits.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "in", content = "key", rename_all = "snake_case")]
pub enum Place {
    /// A piece of the path, counted from zero.
    Path(usize),
    Query(String),
    Header(String),
    Cookie(String),
    /// A leaf of a JSON body, by pointer.
    Json(String),
    Form(String),
    /// A part of a multipart body by name, and a pointer into it when the part holds JSON (empty for its text).
    Part(String, String),
    /// The whole address, handed over by an earlier reply.
    Url,
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Place::Path(i) => write!(f, "path[{i}]"),
            Place::Query(k) => write!(f, "query {k}"),
            Place::Header(k) => write!(f, "header {k}"),
            Place::Cookie(k) => write!(f, "cookie {k}"),
            Place::Json(p) => write!(f, "body {p}"),
            Place::Form(k) => write!(f, "form {k}"),
            Place::Part(n, p) if p.is_empty() => write!(f, "part {n}"),
            Place::Part(n, p) => write!(f, "part {n} {p}"),
            Place::Url => write!(f, "the address"),
        }
    }
}

/// The body a step sends, as a template its holes are written into.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Form {
    /// JSON. A leaf that is a hole is `null` in the template, and `types` says what kind of leaf it was.
    Json {
        template: Value,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        types: BTreeMap<String, String>,
        /// Lists read off a list in an earlier reply, one element each: a reply with a shorter list leaves this one
        /// shorter, and its unfilled end is cut.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        follows: Vec<String>,
    },
    /// A form's fields in order, each with its text where that is fixed.
    Fields { fields: Vec<(String, Option<String>)> },
    /// A multipart form, sent on the boundary it was walked with.
    Multipart { boundary: String, parts: Vec<Part> },
    /// A file's bytes, read from the file the caller names in `slot`. How they are sent is the node's to say
    /// (`protocol` is its own record); this crate builds the request around them and never the bytes.
    Upload {
        slot: String,
        protocol: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_type: Option<String>,
    },
    /// A body that is none of these. A step with one cannot be built.
    Other,
}

/// One part of a multipart body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filename: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    /// The part's text, where it is fixed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// For a part holding JSON: its template, as a JSON body's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json: Option<Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub types: BTreeMap<String, String>,
}

/// Which step's reply is the route's answer, and how it is known to be one: the shape it is held to is that
/// step's ([`Step::shape`]).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub step: String,
    /// The answer is the page itself, read as a page.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub page: bool,
}

impl Route {
    /// The step named `id`.
    pub fn step(&self, id: &str) -> Option<&Step> {
        self.steps.iter().find(|s| s.id == id)
    }

    /// Why this body cannot be run as it stands, if it cannot: a later version, a read of a step that is not there
    /// or comes later, an answer that names no step, two steps of one name. An expression this crate does not know
    /// never gets this far: such a body does not read at all.
    pub fn refused(&self) -> Option<String> {
        if self.v != VERSION {
            return Some(format!("the body is version {}, and this node reads version {VERSION}", self.v));
        }
        let mut seen: Vec<&str> = Vec::new();
        for step in &self.steps {
            if seen.contains(&step.id.as_str()) {
                return Some(format!("two steps are named {}", step.id));
            }
            for hole in &step.holes {
                if hole.ways.is_empty() {
                    return Some(format!("step {}: {} has no way to fill it", step.id, hole.at));
                }
                for way in &hole.ways {
                    for read in way.expr.reads() {
                        if !seen.contains(&read) {
                            return Some(format!("step {}: {} reads step {read}, which does not come before it", step.id, hole.at));
                        }
                    }
                }
            }
            seen.push(&step.id);
        }
        if !seen.contains(&self.answer.step.as_str()) {
            return Some(format!("the answer names step {}, which the body does not have", self.answer.step));
        }
        None
    }

    /// The names of every value of the caller's the steps send, in the order they are first sent.
    pub fn asked(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for way in self.steps.iter().flat_map(|s| &s.holes).flat_map(|h| &h.ways) {
            for name in way.expr.slots() {
                if !out.contains(&name) {
                    out.push(name);
                }
            }
        }
        for step in &self.steps {
            if let Some(Form::Upload { slot, .. }) = &step.body {
                if !out.contains(&slot.as_str()) {
                    out.push(slot);
                }
            }
        }
        out
    }

    /// Whether the body holds anything that may not leave the node: a program written for a value is the route's
    /// private data and is never shared (`R2.7`).
    pub fn holds_code(&self) -> bool {
        self.steps.iter().flat_map(|s| &s.holes).flat_map(|h| &h.ways).any(|w| w.expr.holds_code())
    }
}
