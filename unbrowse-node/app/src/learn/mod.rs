//! Learning a route (PRD US-005): the node's browser walks a page once with capture on, the walk's own API calls
//! are listed for the owner, and the one they keep becomes a route: the dependency graph from the page to that
//! call, with every value traced to its source and the caller's values as inputs.
//!
//! Here: the walk and what it shows (`Walk`, `WalkView`, `Eye`). The parts: `walking` (the walk itself), `inputs`
//! (what a page takes), `keeping` (a call kept as a route), `pick` (which call answers a goal), `for_goal` (learning
//! with no human choosing), `browsing` (learning from an agent's browsing) and `over_socket` (what a page sends over
//! its socket).

use std::collections::HashMap;
use std::sync::Mutex;

use serde::Serialize;
use unbrowse_learn::trace::Trace;

mod walking;
mod inputs;
mod keeping;
mod pick;
mod for_goal;
mod browsing;
mod over_socket;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use walking::walk;
pub(crate) use walking::walk_as;
pub(crate) use inputs::{data_names, path_inputs, read_goal, subject_of, walk_inputs};
#[cfg(test)]
pub(crate) use keeping::keep;
pub(crate) use pick::named_things;
#[cfg(test)]
pub(crate) use for_goal::learn_goal;
pub(crate) use for_goal::{learn_goal_as, learn_plain, Plain};
pub(crate) use browsing::{doc_of, end_flow, learn_auto, learn_now, search};
pub(crate) use over_socket::{chosen_header, frame_carries, frame_kind, frame_word};
use walking::{answer_of, candidate, carries, is_candidate, reports_an_event, view_of, walk_id};
use inputs::{clef, pages_learned_for, with_other_pages};
use keeping::{keep_as, page_address, reports_the_page, route_of, save_learned, words};
use pick::{document_answer, fails_goal, landed, model_pick, names_it, page_shown, rule_pick, rule_scores, shows_nothing, wants_one};
use for_goal::{pass_over, rejected_calls};
use browsing::{kept_secret, OPENED_EARLIER};
use over_socket::{address_ids, frame_values, name_of, socket_route, Sent};

// Read only by the tests.
#[cfg(test)]
use walking::{empty_third_party_event, follow};
#[cfg(test)]
use keeping::first_of_repeats;
#[cfg(test)]
use pick::{answers_goal, holding_of, path_words};
#[cfg(test)]
use for_goal::{is_rejected, same_call};
#[cfg(test)]
use browsing::{browsed_session, learn_from_session, Outcome};

/// A walk the owner is choosing from.
pub struct Walk {
    pub url: String,
    pub trace: Trace,
}

/// The walks the owner is choosing from, and the last pictures of the walks (`frames`).
#[derive(Default)]
pub struct Walks(pub Mutex<HashMap<String, Walk>>, pub crate::web::frames::Frames);

/// One of the site's own calls the walk saw: a candidate route.
#[derive(Clone, Serialize)]
pub struct Candidate {
    pub index: usize,
    pub method: String,
    pub host: String,
    pub path: String,
    pub status: u16,
    pub bytes: usize,
    /// The top-level keys of the JSON answer, so the owner can tell calls apart.
    pub keys: Vec<String>,
    /// The walk's page itself, rather than a call the page made.
    pub page: bool,
}

#[derive(Clone, Serialize)]
pub struct WalkView {
    pub walk: String,
    pub url: String,
    pub site: String,
    pub exchanges: usize,
    pub cookies: usize,
    pub gates: Vec<String>,
    pub candidates: Vec<Candidate>,
}

/// What the node's browser sees while an agent's learn runs, as it happens, for the owner's window. Methods, hosts,
/// paths, statuses and sizes only: never a header, a cookie or a body.
#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Eye {
    Started { walk: String, url: String, goal: String, agent: String },
    Seen { walk: String, n: usize, method: String, host: String, path: String, status: u16, bytes: usize, sort: &'static str },
    Scored { walk: String, exchanges: usize, candidates: Vec<Scored> },
    Picked { walk: String, index: usize, method: String, host: String, path: String, by: &'static str, reasons: Vec<String> },
    Saved { walk: String, route: String, what: String, site: String, steps: usize, inputs: Vec<String> },
    Failed { walk: String, error: String },
    /// A new picture of the page is ready (`GET /owner/frame`): pixels only, fetched by the window.
    Frame(crate::web::frames::FrameNote),
}

#[derive(Clone, Serialize)]
pub struct Scored {
    pub index: usize,
    pub method: String,
    pub host: String,
    pub path: String,
    pub score: f64,
    pub noise: bool,
}

/// Where the eye's events go. The API hands in the window's emitter; tests hand in nothing.
pub type Sink<'a> = &'a (dyn Fn(Eye) + Sync);

#[cfg(test)]
pub fn no_eye(_: Eye) {}

/// A path without its query: the eye shows where a call went, not the values it carried.
fn bare(path: &str) -> String {
    path.split('?').next().unwrap_or_default().to_string()
}
