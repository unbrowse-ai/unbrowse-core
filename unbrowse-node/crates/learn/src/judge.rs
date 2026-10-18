//! The judgment layer: TypeSafe Jev (System One) answers the learner's small
//! structured decisions, so passive learning needs no LLM tokens.
//!
//! The mechanical pipeline already classifies values (Constant / Derived /
//! Minted / Computed / Input) from the passive capture with zero judgment. The
//! decisions left are the ones that used to need either a caller's
//! specification or an LLM pass over a whole capture — tens of thousands of
//! tokens per judgment. Jev answers each in one small request with typed
//! output and calibrated probabilities:
//!
//! | Judgment | Primitive | Replaces |
//! |---|---|---|
//! | goal-request selection | Choice over the exchange table | the caller's target substring, or an LLM pass |
//! | exchange relevance (route or noise) | Noul fan-out, one request | heuristic filters and their misses |
//! | origin disambiguation | Choice over provenance candidates | text-marker misfires |
//! | real content or block page | Noul on the response shape | retry-vs-heal guessing |
//!
//! Confidence gates every judgment: a low-confidence answer falls back to the
//! deterministic rule (spec FR-27b: answer by rule first where a rule is
//! exact). The endpoint is configurable so a local Jev-family model (Jev, Clef,
//! Clef Flash) serves the calls when installed; the hosted endpoint otherwise.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// One judgment the learner needs. Each variant carries exactly the structured
/// state Jev decides over — never a raw capture dump.
#[derive(Clone, Debug)]
pub enum Judgment<'a> {
    /// Which exchange in the table is the goal request for `goal`.
    /// Candidates are pre-filtered (same-site, API-shaped) so the Choice is
    /// over a small set, and the answer's confidence gates the fallback.
    GoalRequest {
        goal: &'a str,
        candidates: &'a [ExchangeRow],
    },
    /// Is this exchange part of the route (or noise: analytics, telemetry,
    /// consent, assets)? Answered as a Noul fan-out: one request, every
    /// exchange judged at once.
    Relevant { rows: &'a [ExchangeRow] },
    /// Which candidate origin is the real source of a value?
    Origin { value: &'a str, candidates: &'a [String] },
    /// Is this response the site's real answer, or a block/error page?
    RealContent { status: u16, body_head: &'a str },
}

/// One exchange as the judge sees it: a compact table row, not a dump.
#[derive(Clone, Debug, Serialize)]
pub struct ExchangeRow {
    pub index: usize,
    pub method: String,
    pub host: String,
    pub path: String,
    pub mime: String,
    pub resource_type: String,
    pub status: u16,
    /// POST body keys or GET query keys, capped: what the request carries.
    pub carries: Vec<String>,
    /// Response top-level keys, capped: what it answers.
    pub answers: Vec<String>,
}

/// A judge's answer: the picked candidate (or yes/no), with Jev's calibrated
/// probability and confidence.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Answer {
    pub picked: Option<usize>,
    pub yes: Option<bool>,
    pub probability: f32,
    pub confidence: f32,
}

impl Answer {
    /// The judgment is trusted when both probability and confidence clear
    /// their bars; otherwise the caller keeps its deterministic rule.
    pub fn trusted(&self, probability_bar: f32, confidence_bar: f32) -> bool {
        self.probability >= probability_bar && self.confidence >= confidence_bar
    }
}

/// Answers judgments. The trait keeps the learner testable: a [`FixedJudge`]
/// for tests, a [`TypesafeJudge`] for live calls.
pub trait Judge {
    fn ask(&self, judgment: Judgment<'_>) -> Option<Answer>;
}

/// The deterministic fallback and test double: no model, fixed answers.
pub struct FixedJudge(pub Option<Answer>);

impl Judge for FixedJudge {
    fn ask(&self, _judgment: Judgment<'_>) -> Option<Answer> {
        self.0.clone()
    }
}

/// The TypeSafe (System One / Jev) endpoint. One HTTP request per judgment
/// batch; answers are typed, so the learner never parses generated prose.
pub struct TypesafeJudge {
    /// Base URL: `https://api.typesafe.ai` hosted, or a local Jev endpoint.
    pub api_base: String,
    /// Model name: `jev-1.13`, or a local family member (Clef, Clef Flash).
    pub model: String,
    pub api_key: Option<String>,
    pub client: reqwest::blocking::Client,
    /// Confidence bars: below these, the deterministic rule decides.
    pub probability_bar: f32,
    pub confidence_bar: f32,
}

impl TypesafeJudge {
    pub fn new(api_key: &str) -> Self {
        Self {
            api_base: std::env::var("TYPESAFE_API_BASE")
                .unwrap_or_else(|_| "https://api.typesafe.ai".into()),
            model: std::env::var("TYPESAFE_MODEL").unwrap_or_else(|_| "jev-1.13".into()),
            api_key: Some(api_key.to_string()),
            client: reqwest::blocking::Client::new(),
            probability_bar: 0.7,
            confidence_bar: 0.5,
        }
    }
}

#[derive(Serialize)]
struct SystemOneRequest {
    model: String,
    state: serde_json::Value,
    questions: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
struct SystemOneResult {
    answers: Vec<AnswerJson>,
}

#[derive(Deserialize)]
struct AnswerJson {
    #[serde(rename = "type")]
    kind: String,
    selected: Option<serde_json::Value>,
    probability: Option<f32>,
    probability_by_option: Option<HashMap<String, f32>>,
    confidence: Option<f32>,
}

impl Judge for TypesafeJudge {
    fn ask(&self, judgment: Judgment<'_>) -> Option<Answer> {
        let (state, questions) = match judgment {
            Judgment::GoalRequest { goal, candidates } => {
                let state = serde_json::json!({ "exchanges": candidates });
                let opts: Vec<String> =
                    candidates.iter().map(|c| format!("#{} {} {}", c.index, c.method, c.path)).collect();
                (
                    state,
                    vec![serde_json::json!({
                        "type": "choice",
                        "id": "goal",
                        "question": format!("Which exchange is the goal request for: {goal}?"),
                        "options": opts,
                    })],
                )
            }
            Judgment::Relevant { rows } => {
                let state = serde_json::json!({ "exchanges": rows });
                let qs: Vec<serde_json::Value> = rows
                    .iter()
                    .map(|r| {
                        serde_json::json!({
                            "type": "noul",
                            "id": format!("rel-{}", r.index),
                            "question": format!("Is exchange #{} {} {} part of the website's own route (not analytics, telemetry, consent, or an asset)?", r.index, r.method, r.path),
                        })
                    })
                    .collect();
                (state, qs)
            }
            Judgment::Origin { value, candidates } => (
                serde_json::json!({ "value": value, "candidates": candidates }),
                vec![serde_json::json!({
                    "type": "choice",
                    "id": "origin",
                    "question": "Which candidate response really produced this value?",
                    "options": candidates,
                })],
            ),
            Judgment::RealContent { status, body_head } => (
                serde_json::json!({ "status": status, "body_head": body_head }),
                vec![serde_json::json!({
                    "type": "noul",
                    "id": "real",
                    "question": "Is this the site's real answer for the request (not a block, captcha, or error page)?",
                })],
            ),
        };
        let req = SystemOneRequest {
            model: self.model.clone(),
            state,
            questions,
        };
        let mut builder = self
            .client
            .post(format!("{}/v1/evaluate", self.api_base))
            .json(&req);
        if let Some(key) = &self.api_key {
            builder = builder.bearer_auth(key);
        }
        let res: SystemOneResult = builder.send().ok()?.json().ok()?;
        let a = res.answers.first()?;
        Some(Answer {
            picked: match (&a.selected, &a.probability_by_option) {
                (Some(sel), _) => sel.as_u64().map(|u| u as usize),
                (None, Some(by_option)) => by_option
                    .iter()
                    .max_by(|x, y| x.1.total_cmp(y.1))
                    .and_then(|(k, _)| k.parse::<usize>().ok()),
                _ => None,
            },
            yes: if a.kind == "noul" { Some(a.probability.unwrap_or(0.0) > 0.5) } else { None },
            probability: a.probability.unwrap_or_else(|| a.confidence.unwrap_or(0.0)),
            confidence: a.confidence.unwrap_or(0.0),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<ExchangeRow> {
        vec![
            ExchangeRow {
                index: 0,
                method: "GET".into(),
                host: "shop.example".into(),
                path: "/app".into(),
                mime: "text/html".into(),
                resource_type: "Document".into(),
                status: 200,
                carries: vec![],
                answers: vec!["csrf".into()],
            },
            ExchangeRow {
                index: 1,
                method: "POST".into(),
                host: "shop.example".into(),
                path: "/api/p/list".into(),
                mime: "application/json".into(),
                resource_type: "XHR".into(),
                status: 200,
                carries: vec!["query".into()],
                answers: vec!["items".into()],
            },
        ]
    }

    #[test]
    fn fixed_judge_passes_through() {
        let j = FixedJudge(Some(Answer { picked: Some(1), yes: None, probability: 0.9, confidence: 0.8 }));
        let a = j.ask(Judgment::GoalRequest { goal: "list products", candidates: &rows() }).unwrap();
        assert_eq!(a.picked, Some(1));
        assert!(a.trusted(0.7, 0.5));
    }

    #[test]
    fn low_confidence_is_not_trusted() {
        let j = FixedJudge(Some(Answer { picked: Some(0), yes: None, probability: 0.6, confidence: 0.4 }));
        let a = j.ask(Judgment::GoalRequest { goal: "list products", candidates: &rows() }).unwrap();
        assert!(!a.trusted(0.7, 0.5), "below the bars the deterministic rule decides");
    }

    #[test]
    fn no_judge_is_none() {
        let j = FixedJudge(None);
        assert!(j.ask(Judgment::Relevant { rows: &rows() }).is_none());
    }
}
