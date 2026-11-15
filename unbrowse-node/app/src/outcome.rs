//! What a reply came to, as one word of a closed set. Every reply of `unbrowse_do`, `unbrowse_call`, `unbrowse_browse`
//! and `unbrowse_challenge`, answered or failed, says its `outcome`, the reader that decided it (`outcome_from`), and
//! the call to make next as given (`next`, `{tool, args}`), absent when there is none. The prose stays in `why` and
//! `error`, for people: an agent branches on the word, never on a sentence.
//!
//! A reply's outcome is read once, where the reply is made: a place that knows more than the reply's own fields (a door
//! that held, a page that is gone) says it there (`Said::put`, `Failed::said`); the rest is read from the reply itself
//! (`outcome_of`) or, for a failure, from its status (`of_failure`), when it leaves the node (`stamp`). Nothing here
//! reads a walk: a warm call's outcome is its own `ok` and what it carries.

use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The closed set: an agent can branch on every value, and nothing outside it is ever said.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    /// The site answered the ask.
    Answered,
    /// The site answered, and lists nothing for this value.
    AnsweredEmpty,
    /// Answered, with part of the answer left out (cut to the reply's size).
    AnsweredCut,
    /// The node answered before the work ended; the work goes on.
    StillWorking,
    /// Loading the page answers nothing: it needs clicks or typing.
    NeedsHands,
    /// A sign-in only the owner can give.
    NeedsPerson,
    /// A check for a person stood in the way.
    Challenge,
    /// The site's door refused this node.
    Refused,
    /// The page isn't there.
    Gone,
    /// The address can't be walked, or the call isn't this agent's to make.
    NotAllowed,
    /// Nothing kept does it, and nothing was learned.
    NoRoute,
    /// A route, or a step, was called and failed.
    CallFailed,
    /// The call ruled out the browser it needed.
    BrowserDeclined,
    /// The browser the node needs is absent or being fetched.
    BrowserMissing,
    /// The step needs the owner and none can be asked.
    OwnerUnavailable,
    /// A payment cap or a quota stopped it.
    BudgetSpent,
    /// The owner paused the node.
    Paused,
    /// The arguments are wrong.
    BadRequest,
    /// The agent gave up on the ask.
    Stopped,
}

impl Outcome {
    /// Every outcome, in the order the set is written.
    // Read by the manifest (`apischema`) and the tests.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) const ALL: [Outcome; 19] = [
        Outcome::Answered,
        Outcome::AnsweredEmpty,
        Outcome::AnsweredCut,
        Outcome::StillWorking,
        Outcome::NeedsHands,
        Outcome::NeedsPerson,
        Outcome::Challenge,
        Outcome::Refused,
        Outcome::Gone,
        Outcome::NotAllowed,
        Outcome::NoRoute,
        Outcome::CallFailed,
        Outcome::BrowserDeclined,
        Outcome::BrowserMissing,
        Outcome::OwnerUnavailable,
        Outcome::BudgetSpent,
        Outcome::Paused,
        Outcome::BadRequest,
        Outcome::Stopped,
    ];

    /// The word, as the wire says it.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Outcome::Answered => "answered",
            Outcome::AnsweredEmpty => "answered_empty",
            Outcome::AnsweredCut => "answered_cut",
            Outcome::StillWorking => "still_working",
            Outcome::NeedsHands => "needs_hands",
            Outcome::NeedsPerson => "needs_person",
            Outcome::Challenge => "challenge",
            Outcome::Refused => "refused",
            Outcome::Gone => "gone",
            Outcome::NotAllowed => "not_allowed",
            Outcome::NoRoute => "no_route",
            Outcome::CallFailed => "call_failed",
            Outcome::BrowserDeclined => "browser_declined",
            Outcome::BrowserMissing => "browser_missing",
            Outcome::OwnerUnavailable => "owner_unavailable",
            Outcome::BudgetSpent => "budget_spent",
            Outcome::Paused => "paused",
            Outcome::BadRequest => "bad_request",
            Outcome::Stopped => "stopped",
        }
    }

    /// The outcome a reply names, if it names one of the set.
    pub(crate) fn of(v: &Value) -> Option<Outcome> {
        serde_json::from_value(v.get("outcome")?.clone()).ok()
    }
}

/// The tools whose every reply names an outcome.
pub(crate) const TOOLS: &[&str] = &["unbrowse_do", "unbrowse_call", "unbrowse_browse", "unbrowse_challenge"];

/// An outcome, the reader that decided it, and the call to make next.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Said {
    pub(crate) outcome: Outcome,
    /// The reader: `status`, `call.ok`, `learn.gone`, `unread`, …
    pub(crate) from: &'static str,
    /// `{tool, args}`: a call the agent can make as given.
    pub(crate) next: Option<Value>,
}

impl Said {
    pub(crate) fn new(outcome: Outcome, from: &'static str) -> Said {
        Said { outcome, from, next: None }
    }

    /// The same, with the call to make next.
    pub(crate) fn then(mut self, tool: &str, args: Value) -> Said {
        self.next = Some(json!({ "tool": tool, "args": args }));
        self
    }

    /// Written into a reply: `outcome`, `outcome_from`, and `next` (removed where there is none, so `next` is never
    /// anything but a call).
    pub(crate) fn put(&self, v: &mut Value) {
        let Some(o) = v.as_object_mut() else { return };
        o.insert("outcome".into(), json!(self.outcome.word()));
        o.insert("outcome_from".into(), json!(self.from));
        match &self.next {
            Some(next) => o.insert("next".into(), next.clone()),
            None => o.remove("next"),
        };
    }
}

/// A primitive's failure as an agent hears it: the status (kept over HTTP), the words, and what it came to.
#[derive(Debug)]
pub(crate) struct Failed {
    pub(crate) status: StatusCode,
    pub(crate) error: String,
    /// Said where the failure was made; else read from the status as it leaves the node (`stamp`).
    pub(crate) said: Option<Said>,
    /// What stood in the way, where the failure's words are another's: an ask stopped while its walk met a check.
    pub(crate) why: Option<String>,
}

impl From<(StatusCode, String)> for Failed {
    fn from((status, error): (StatusCode, String)) -> Failed {
        Failed { status, error, said: None, why: None }
    }
}

impl Failed {
    pub(crate) fn new(status: StatusCode, error: impl Into<String>, said: Said) -> Failed {
        Failed { status, error: error.into(), said: Some(said), why: None }
    }

    /// The status and the words alone, for a caller that reads only those.
    #[cfg(test)]
    pub(crate) fn plain(self) -> (StatusCode, String) {
        (self.status, self.error)
    }

    /// A route's call that failed and ends what called it: what the call's status says, read as the call's.
    pub(crate) fn of_call((status, error): (StatusCode, String)) -> Failed {
        let said = Said { from: "call.status", ..of_failure("unbrowse_call", status) };
        Failed::new(status, error, said)
    }
}

/// What a failure's status says it came to, for a failure nothing said more of.
pub(crate) fn of_failure(tool: &str, status: StatusCode) -> Said {
    let browsing = matches!(tool, "unbrowse_browse" | "unbrowse_challenge");
    let outcome = match status.as_u16() {
        400 | 409 => Outcome::BadRequest,
        402 => Outcome::BudgetSpent,
        403 if browsing => Outcome::NeedsPerson,
        403 => Outcome::NotAllowed,
        404 if !browsing => Outcome::NoRoute,
        408 if browsing => Outcome::NeedsPerson,
        408 => Outcome::Stopped,
        410 => Outcome::Gone,
        424 => Outcome::BrowserMissing,
        503 => Outcome::Paused,
        _ => Outcome::CallFailed,
    };
    Said::new(outcome, "status")
}

/// What a reply says it came to, read from its own fields: a call's `ok` and whether it was cut, a do's `how` and its
/// call's result, a browse step's `needs_owner` and the owner's answer, a check's `asks`.
pub(crate) fn outcome_of(tool: &str, v: &Value) -> Said {
    match tool {
        "unbrowse_call" => of_call(v, "call.ok", "call.truncated"),
        "unbrowse_do" => match v["how"].as_str() {
            Some("browse") => Said::new(Outcome::NeedsHands, "unread"),
            Some("pages") => of_pages(v),
            _ => match Outcome::of(&v["result"]) {
                Some(outcome) => Said::new(outcome, "result.outcome"),
                None => of_call(&v["result"], "result.ok", "result.truncated"),
            },
        },
        "unbrowse_browse" => match (v["needs_owner"].as_bool(), v["owner"].as_str()) {
            (Some(true), _) => Said::new(Outcome::NeedsHands, "browse.needs_owner"),
            (_, Some("done")) => Said::new(Outcome::Answered, "owner"),
            (_, Some(_)) => Said::new(Outcome::NeedsPerson, "owner"),
            _ => Said::new(Outcome::Answered, "browse.ran"),
        },
        "unbrowse_challenge" => match v["asks"].as_bool() {
            Some(false) => Said::new(Outcome::Answered, "challenge.asks"),
            _ => Said::new(Outcome::Challenge, "challenge.asks").then("unbrowse_challenge", json!({ "action": "look", "site": v["site"] })),
        },
        _ => Said::new(Outcome::Answered, "unread"),
    }
}

/// A call's answer: `ok`, and cut where it says so.
fn of_call(v: &Value, ok: &'static str, cut: &'static str) -> Said {
    match v["ok"].as_bool() {
        Some(true) if !v["truncated"].is_null() => Said::new(Outcome::AnsweredCut, cut),
        Some(true) => Said::new(Outcome::Answered, ok),
        _ => Said::new(Outcome::CallFailed, ok),
    }
}

/// Several pages at once: still working while any is pending, answered when any page answered, else what the first
/// page came to.
pub(crate) fn of_pages(v: &Value) -> Said {
    let pages = v["pages"].as_array().map(Vec::as_slice).unwrap_or_default();
    let pending = v["pending"].as_array().is_some_and(|p| !p.is_empty());
    let answered = pages.iter().any(|p| matches!(Outcome::of(p), Some(Outcome::Answered | Outcome::AnsweredCut | Outcome::AnsweredEmpty)));
    match pages.first().and_then(Outcome::of) {
        _ if pending => Said::new(Outcome::StillWorking, "pages.pending"),
        _ if answered => Said::new(Outcome::Answered, "pages"),
        Some(first) => Said::new(first, "pages"),
        None => Said::new(Outcome::NoRoute, "pages"),
    }
}

/// A reply of one of `TOOLS` as it leaves the node: what it already says, else what its own fields say, or for a
/// failure its status.
pub(crate) fn stamp(tool: &str, r: &mut Result<Value, Failed>) {
    if !TOOLS.contains(&tool) {
        return;
    }
    match r {
        Ok(v) if v.get("outcome").is_none() => outcome_of(tool, v).put(v),
        Ok(_) => {}
        Err(f) => {
            if f.said.is_none() {
                f.said = Some(of_failure(tool, f.status));
            }
        }
    }
}

/// A failure's body, with what it came to beside its words, and what stood in the way where that is said apart.
pub(crate) fn failure_body(mut body: Value, f: &Failed) -> Value {
    if let Some(said) = &f.said {
        said.put(&mut body);
    }
    if let Some(why) = &f.why {
        body["why"] = json!(why);
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words are the wire's: serde's snake case, one each, nineteen.
    #[test]
    fn the_set_is_closed_and_said_as_the_wire_says_it() {
        let words: std::collections::BTreeSet<&str> = Outcome::ALL.iter().map(|o| o.word()).collect();
        assert_eq!(words.len(), 19);
        for o in Outcome::ALL {
            assert_eq!(json!(o), json!(o.word()));
            assert_eq!(serde_json::from_value::<Outcome>(json!(o.word())).unwrap(), o);
        }
        assert!(serde_json::from_value::<Outcome>(json!("timed_out")).is_err(), "nothing outside the set");
    }
}
