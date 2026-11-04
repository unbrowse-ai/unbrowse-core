//! How the agent API fails: why a primitive failed (`Fail`), and the answer an agent gets for it.

use axum::http::StatusCode;
use axum::Json;
use serde_json::{json, Value};

use super::Reply;

/// Why a primitive failed, as an agent hears it.
#[derive(Debug)]
pub(crate) enum Fail {
    /// The HTTP status that says what kind of failure it is, and why.
    Status(StatusCode, String),
    /// What it needed was the browser (`browsers::Missing`): agents hear 422 with `"code": "browser_missing"`, what
    /// the browser lacked for that need and its state then (`answer`).
    BrowserMissing(crate::browsers::Missing),
}

impl Fail {
    /// The status an agent is answered with.
    pub(crate) fn status(&self) -> StatusCode {
        match self {
            Fail::Status(s, _) => *s,
            Fail::BrowserMissing(_) => StatusCode::UNPROCESSABLE_ENTITY,
        }
    }

    /// Why, in words.
    pub(crate) fn message(&self) -> &str {
        match self {
            Fail::Status(_, m) => m,
            Fail::BrowserMissing(m) => &m.message,
        }
    }

    /// Its status and why, as a test compares them.
    #[cfg(test)]
    pub(crate) fn into_parts(self) -> (StatusCode, String) {
        (self.status(), self.into_message())
    }

    pub(crate) fn into_message(self) -> String {
        match self {
            Fail::Status(_, m) => m,
            Fail::BrowserMissing(m) => m.message,
        }
    }

    /// What an agent is answered: `{"error": why}` with its status, and for the browser missing, 422 with its code
    /// and what it lacks, so a client from before the code reads it as the browser's 422 it always was.
    pub(crate) fn answer(&self) -> (StatusCode, Value) {
        match self {
            Fail::BrowserMissing(m) => (StatusCode::UNPROCESSABLE_ENTITY, m.body()),
            Fail::Status(s, m) => (*s, json!({ "error": m })),
        }
    }
}

/// A primitive's failure for a goal that needed the browser.
impl From<crate::browsers::Missing> for Fail {
    fn from(m: crate::browsers::Missing) -> Fail {
        Fail::BrowserMissing(m)
    }
}

/// A task the node spawned that panicked or was cancelled: the node's own failure, never the agent's.
impl From<tokio::task::JoinError> for Fail {
    fn from(e: tokio::task::JoinError) -> Fail {
        Fail::Status(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    }
}

/// The answer to a request refused with `status`.
pub(super) fn refuse(status: StatusCode, msg: &str) -> Reply {
    reply(Err(Fail::Status(status, msg.to_string())))
}

/// The answer to a primitive's run.
pub(super) fn reply(r: Result<Value, Fail>) -> Reply {
    match r {
        Ok(v) => (StatusCode::OK, Json(v)),
        Err(f) => {
            let (status, body) = f.answer();
            (status, Json(body))
        }
    }
}

/// Nothing that spends or acts runs while the owner has paused the node: every such primitive starts here.
pub(super) fn unpaused() -> Result<(), Fail> {
    if crate::store::load_settings().paused {
        return Err(Fail::Status(StatusCode::SERVICE_UNAVAILABLE, "the node is paused by its owner".into()));
    }
    Ok(())
}
