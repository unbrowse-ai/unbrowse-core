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
///
/// Names alone mislead (`data, extensions` is every GraphQL answer, `ROOT_QUERY` every Apollo page), so the row also
/// says what the node read of the answer, as facts and never as its content: how big it is, how many records its
/// longest list holds, which of the goal's own field words it holds, and whether it says back what the page was asked
/// for. None of these carries a value the site sent.
#[derive(Clone, Debug, Default, Serialize)]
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
    /// The size of the answer's data, in bytes (a page's is its embedded state, not its markup).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bytes: usize,
    /// How many records the answer's longest list holds (1 for a single object, 0 for none).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub records: usize,
    /// The goal's own field words the answer's records hold (`price`, `name`): the goal's words, never the site's values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holds: Vec<String>,
    /// The answer says back the value the page was asked for (the search, the city).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub says_back: bool,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl ExchangeRow {
    /// The row in words, for a choice's option: what it is, what it answers with, and what the node read of that.
    fn said(&self) -> String {
        let mut s = format!("#{} {} {} on {} answers with {}", self.index, self.method, self.path, self.host, self.answers.join(", "));
        if self.bytes > 0 {
            s.push_str(&format!("; {} bytes of data", self.bytes));
        }
        if self.records > 0 {
            s.push_str(&format!("; {} records", self.records));
        }
        if !self.holds.is_empty() {
            s.push_str(&format!("; its records hold {}", self.holds.join(", ")));
        }
        if self.says_back {
            s.push_str("; it says back what the page was asked for");
        }
        s
    }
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
                .unwrap_or_else(|_| "https://gateway.codegraff.com".into()),
            model: std::env::var("TYPESAFE_MODEL").unwrap_or_else(|_| "clef".into()),
            api_key: Some(api_key.to_string()),
            client: crate::tls::blocking().build().expect("a client"),
            probability_bar: 0.7,
            confidence_bar: 0.5,
        }
    }
}

#[derive(Serialize)]
struct SystemOneRequest {
    model: String,
    state: serde_json::Value,
    questions: serde_json::Value,
}

#[derive(Deserialize)]
struct SystemOneResult {
    answers: HashMap<String, AnswerJson>,
}

#[derive(Deserialize)]
struct AnswerJson {
    /// Never read: the answer must carry it, so one without it doesn't parse.
    #[serde(rename = "type")]
    #[allow(dead_code)]
    kind: String,
    choice: Option<String>,
    probabilities: Option<HashMap<String, serde_json::Value>>,
    confidence: Option<f64>,
    noul: Option<f64>,
}

impl TypesafeJudge {
    /// A goal request among many candidates: probabilities spread thin over a
    /// wide Choice, so confidence reads low even when the pick is right. The
    /// two-stage pattern (skill-suggestion cookbook): one Noul fan-out asks
    /// each candidate "is this plausibly the goal?", the top eight go to a
    /// tight Choice whose confidence means something.
    fn ask_goal_two_stage(&self, goal: &str, candidates: &[ExchangeRow]) -> Option<Answer> {
        // The gateway refuses very wide fan-outs (a 130+ question request
        // 503s while 50 answers fine), so the noul stage runs in chunks of
        // fifty and the scores merge: three requests cover a full capture.
        let mut scored: Vec<(usize, f64)> = Vec::new();
        for chunk in candidates.chunks(50) {
            let state = serde_json::json!({ "exchanges": chunk, "goal": goal });
            let mut qmap = serde_json::Map::new();
            for c in chunk {
                qmap.insert(
                    format!("p{}", c.index),
                    serde_json::json!({
                        "type": "noul",
                        "instructions": format!("Could exchange #{} {} {} on {} be the goal request for: {}?", c.index, c.method, c.path, c.host, goal),
                    }),
                );
            }
            let req = SystemOneRequest {
                model: self.model.clone(),
                state,
                questions: serde_json::Value::Object(qmap),
            };
            let res = self.post(&req)?;
            for (id, a) in res.answers {
                if let Ok(idx) = id.trim_start_matches('p').parse::<usize>() {
                    scored.push((idx, a.noul.unwrap_or(0.0)));
                }
            }
        }
        // Rank by p(yes), keep the top eight for the re-check.
        scored.sort_by(|x, y| y.1.total_cmp(&x.1));
        let shortlist: Vec<&ExchangeRow> = scored
            .iter()
            .take(8)
            .filter_map(|(idx, _)| candidates.iter().find(|c| c.index == *idx))
            .collect();
        if shortlist.is_empty() {
            return None;
        }
        let criteria: serde_json::Map<String, serde_json::Value> = shortlist.iter().map(|c| (c.index.to_string(), serde_json::json!(c.said()))).collect();
        let req = SystemOneRequest {
            model: self.model.clone(),
            state: serde_json::json!({ "exchanges": shortlist, "goal": goal }),
            questions: serde_json::Value::Object(serde_json::Map::from_iter([(
                "goal".to_string(),
                serde_json::json!({
                    "type": "choice",
                    "instructions": format!("Which exchange is the goal request for: {goal}?"),
                    "criteria": criteria,
                }),
            )])),
        };
        let res = self.post(&req)?;
        let a = res.answers.get("goal")?;
        let picked = a.choice.as_ref()?;
        let picked_idx = picked.parse::<usize>().ok()?;
        // Only an exchange on the shortlist is an answer.
        if !shortlist.iter().any(|c| c.index == picked_idx) {
            return None;
        }
        // Duplicate sightings of the same route split the Choice's probability
        // mass (the same endpoint walked three times scores 0.34+0.29+0.16).
        // What "trusted" means is the mass on the picked route: sum every
        // shortlist entry that shares its method and path.
        let picked_route = shortlist
            .iter()
            .find(|c| c.index == picked_idx)
            .map(|c| (c.method.clone(), c.path.clone()));
        // The Choice's per-run probabilities jitter (the same route scored
        // 0.73 one run, 0.48 the next); the fan-out's per-exchange nouls are
        // the stable signal (the goal route's sightings score 0.8-0.95 every
        // run). Trust rides on the fan-out: the picked route's mean noul is
        // the probability, and its margin over the best other route's mean is
        // the confidence. The Choice's own answer stays as the argmax pick.
        let fanout: std::collections::HashMap<usize, f64> = scored.iter().cloned().collect();
        let route_mean = |route: &(String, String)| -> f64 {
            let hits: Vec<f64> = shortlist
                .iter()
                .filter(|c| &(c.method.clone(), c.path.clone()) == route)
                .filter_map(|c| fanout.get(&c.index).copied())
                .collect();
            if hits.is_empty() { 0.0 } else { hits.iter().sum::<f64>() / hits.len() as f64 }
        };
        let picked_mean = picked_route.as_ref().map(route_mean).unwrap_or(0.0) as f32;
        let best_other = shortlist
            .iter()
            .map(|c| (c.method.clone(), c.path.clone()))
            .filter(|r| picked_route.as_ref() != Some(r))
            .map(|r| route_mean(&r))
            .fold(0.0_f64, f64::max) as f32;
        Some(Answer {
            picked: Some(picked_idx),
            yes: None,
            probability: picked_mean,
            confidence: picked_mean - best_other,
        })
    }
}

impl TypesafeJudge {
    /// One request to the endpoint, and its answers. An answer that can't be read (the endpoint refused, or answered
    /// in another shape: an answer without its `type`) is no answer, and the rule decides; the node's log says why, so
    /// an endpoint that answers in another shape is found from the log, not from the source.
    fn post(&self, req: &SystemOneRequest) -> Option<SystemOneResult> {
        let mut builder = self.client.post(format!("{}/v1/systemone", self.api_base)).json(req);
        if let Some(key) = &self.api_key {
            builder = builder.bearer_auth(key);
        }
        let said = |why: String| eprintln!("judge: the decision model's answer was no answer, so the rule decides: {why}");
        let res = match builder.send().and_then(|r| r.error_for_status()) {
            Ok(r) => r,
            Err(e) => {
                said(e.to_string());
                return None;
            }
        };
        let text = match res.text() {
            Ok(t) => t,
            Err(e) => {
                said(e.to_string());
                return None;
            }
        };
        match serde_json::from_str::<SystemOneResult>(&text) {
            Ok(r) => Some(r),
            Err(e) => {
                said(format!("{e} (each answer is {{type, choice, probabilities, confidence, noul}})"));
                None
            }
        }
    }

    /// Which pieces of a walked URL are the caller's values (a search term in the path, an id) and which are the
    /// site's fixed route: one noul fan-out, a probability per piece. A string the caller would change to get a
    /// different answer for `goal` becomes an input; the rest stays constant.
    pub fn ask_inputs(&self, goal: &str, url: &str, pieces: &[String]) -> Option<Vec<f64>> {
        // No piece, no question.
        if pieces.is_empty() {
            return None;
        }
        // The pieces are the path's, and they are what is asked about; the query's values are not, and stay here.
        let url = names_only(url);
        let url = url.as_str();
        let mut qmap = serde_json::Map::new();
        for (i, p) in pieces.iter().enumerate() {
            qmap.insert(
                format!("p{i}"),
                serde_json::json!({
                    "type": "noul",
                    "instructions": format!("In the URL {url}, is the piece \"{p}\" a value the caller would change to get a different answer for: {goal}? (A search term, a name or an id is; the site's own words for its pages are not.)"),
                }),
            );
        }
        let req = SystemOneRequest {
            model: self.model.clone(),
            state: serde_json::json!({ "goal": goal, "url": url, "pieces": pieces }),
            questions: serde_json::Value::Object(qmap),
        };
        let res = self.post(&req)?;
        Some((0..pieces.len()).map(|i| res.answers.get(&format!("p{i}")).and_then(|a| a.noul).unwrap_or(0.0)).collect())
    }
}

/// A path or URL as the model may see it: its query's names, never their values. The values a page's calls send are
/// the session's (ids, signatures, tokens the site issued); the names say what the call carries, which is all a
/// judgment needs.
pub fn names_only(path: &str) -> String {
    let Some((head, query)) = path.split_once('?') else { return path.to_string() };
    let (query, _) = query.split_once('#').unwrap_or((query, ""));
    let names: Vec<String> = url::form_urlencoded::parse(query.as_bytes()).map(|(k, _)| k.into_owned()).collect();
    if names.is_empty() {
        return head.to_string();
    }
    format!("{head}?{}", names.join("&"))
}

/// The rows as the model sees them: each path with its query's names only.
fn without_values(rows: &[ExchangeRow]) -> Vec<ExchangeRow> {
    rows.iter().map(|r| ExchangeRow { path: names_only(&r.path), ..r.clone() }).collect()
}

impl Judge for TypesafeJudge {
    fn ask(&self, judgment: Judgment<'_>) -> Option<Answer> {
        // Nothing to choose from or judge is no question: it isn't sent.
        match &judgment {
            Judgment::GoalRequest { candidates: rows, .. } | Judgment::Relevant { rows } if rows.is_empty() => return None,
            Judgment::Origin { candidates: [], .. } => return None,
            _ => {}
        }
        // Nothing the walk's calls sent goes to the model but the names of what they carry.
        let clean: Vec<ExchangeRow>;
        let judgment = match judgment {
            Judgment::GoalRequest { goal, candidates } => {
                clean = without_values(candidates);
                Judgment::GoalRequest { goal, candidates: &clean }
            }
            Judgment::Relevant { rows } => {
                clean = without_values(rows);
                Judgment::Relevant { rows: &clean }
            }
            other => other,
        };
        // The Codegraff System One dialect: questions are a map keyed by id,
        // each {type, instructions, criteria}; the answer's `choice` names the
        // criteria key and `probabilities` carries one per option.
        if let Judgment::GoalRequest { goal, candidates } = &judgment {
            if candidates.len() > 12 {
                return self.ask_goal_two_stage(goal, candidates);
            }
        }
        let (state, questions) = match judgment {
            Judgment::GoalRequest { goal, candidates } => {
                let state = serde_json::json!({ "exchanges": candidates });
                let criteria: serde_json::Map<String, serde_json::Value> = candidates.iter().map(|c| (c.index.to_string(), serde_json::json!(c.said()))).collect();
                (
                    state,
                    vec![("goal".to_string(), serde_json::json!({
                        "type": "choice",
                        "instructions": format!("Which exchange is the goal request for: {goal}?"),
                        "criteria": criteria,
                    }))],
                )
            }
            Judgment::Relevant { rows } => {
                let state = serde_json::json!({ "exchanges": rows });
                let qs: Vec<(String, serde_json::Value)> = rows
                    .iter()
                    .map(|r| {
                        (
                            format!("rel-{}", r.index),
                            serde_json::json!({
                                "type": "noul",
                                "instructions": format!("Is exchange #{} {} {} part of the website's own route (not analytics, telemetry, consent, or an asset)?", r.index, r.method, r.path),
                            }),
                        )
                    })
                    .collect();
                (state, qs)
            }
            Judgment::Origin { value, candidates } => (
                serde_json::json!({ "value": value, "candidates": candidates }),
                vec![("origin".to_string(), serde_json::json!({
                    "type": "choice",
                    "instructions": "Which candidate response really produced this value?",
                    "criteria": candidates.iter().enumerate().map(|(i, c)| (i.to_string(), serde_json::json!(c))).collect::<serde_json::Map<String, serde_json::Value>>(),
                }))],
            ),
            Judgment::RealContent { status, body_head } => (
                serde_json::json!({ "status": status, "body_head": body_head }),
                vec![("real".to_string(), serde_json::json!({
                    "type": "noul",
                    "instructions": "Is this the site's real answer for the request (not a block, captcha, or error page)?",
                }))],
            ),
        };
        let offered: Vec<String> = questions
            .iter()
            .filter_map(|(_, q)| q.get("criteria").and_then(|c| c.as_object()))
            .flat_map(|c| c.keys().cloned())
            .collect();
        let mut qmap = serde_json::Map::new();
        for (id, q) in questions {
            qmap.insert(id, q);
        }
        let req = SystemOneRequest {
            model: self.model.clone(),
            state,
            questions: serde_json::Value::Object(qmap),
        };
        let res = self.post(&req)?;
        let (kind, a) = match judgment {
            Judgment::GoalRequest { .. } | Judgment::Origin { .. } => ("choice", res.answers.get("goal").or_else(|| res.answers.get("origin"))?),
            _ => ("noul", res.answers.values().next()?),
        };
        if kind == "choice" {
            let picked = a.choice.as_ref()?;
            // The answer names one of the options offered, or it is no answer: a choice outside them picks nothing.
            if !offered.contains(picked) {
                return None;
            }
            let probability = a
                .probabilities
                .as_ref()
                .and_then(|p| p.get(picked).and_then(|v| v.as_f64()))
                .unwrap_or(0.0) as f32;
            Some(Answer {
                picked: picked.parse::<usize>().ok(),
                yes: None,
                probability,
                confidence: a.confidence.unwrap_or(0.0) as f32,
            })
        } else {
            let p_yes = a.noul.unwrap_or(0.0) as f32;
            Some(Answer {
                picked: None,
                yes: Some(p_yes > 0.5),
                probability: p_yes,
                confidence: (p_yes - 0.5).abs() * 2.0,
            })
        }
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
                ..Default::default()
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
                ..Default::default()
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

    /// The model sees what a call carries by name, never the values the page sent.
    #[test]
    fn a_query_reaches_the_model_by_its_names_only() {
        assert_eq!(names_only("/api/items?q=dummy&sig=DUMMYSIG123"), "/api/items?q&sig");
        assert_eq!(names_only("https://shop.example/search?q=lamp#top"), "https://shop.example/search?q");
        assert_eq!(names_only("/api/items"), "/api/items");
        let rows = without_values(&[ExchangeRow { path: "/api/p/list?token=SECRET123".into(), ..rows()[1].clone() }]);
        assert!(!serde_json::to_string(&rows).unwrap().contains("SECRET123"));
    }

    /// A model answer naming an option it was not offered is no answer. A loopback stands in for the gateway.
    #[test]
    fn a_choice_outside_the_offered_options_picks_nothing() {
        use std::io::{Read, Write};
        let serve = |body: &'static str| {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let at = l.local_addr().unwrap();
            std::thread::spawn(move || {
                if let Ok((mut s, _)) = l.accept() {
                    let mut buf = vec![0u8; 65536];
                    let _ = s.read(&mut buf);
                    let _ = write!(s, "HTTP/1.1 200 OK
content-type: application/json
content-length: {}
connection: close

{body}", body.len());
                }
            });
            at
        };
        let judge = |at: std::net::SocketAddr| TypesafeJudge {
            api_base: format!("http://{at}"),
            model: "test".into(),
            api_key: None,
            client: crate::tls::blocking().build().unwrap(),
            probability_bar: 0.7,
            confidence_bar: 0.5,
        };
        let outside = serve(r#"{"answers":{"goal":{"type":"choice","choice":"9999","probabilities":{"9999":0.99},"confidence":0.99}}}"#);
        assert!(judge(outside).ask(Judgment::GoalRequest { goal: "list products", candidates: &rows() }).is_none());
        let offered = serve(r#"{"answers":{"goal":{"type":"choice","choice":"1","probabilities":{"1":0.9},"confidence":0.8}}}"#);
        let a = judge(offered).ask(Judgment::GoalRequest { goal: "list products", candidates: &rows() }).unwrap();
        assert_eq!(a.picked, Some(1));
    }

    /// A loopback gateway that answers each request with `body`, counting the requests it was sent.
    fn gateway(body: &'static str) -> (TypesafeJudge, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = l.local_addr().unwrap();
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = asked.clone();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut buf = vec![0u8; 65536];
                let _ = s.read(&mut buf);
                let _ = write!(s, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            }
        });
        let judge = TypesafeJudge {
            api_base: format!("http://{at}"),
            model: "test".into(),
            api_key: None,
            client: crate::tls::blocking().build().unwrap(),
            probability_bar: 0.7,
            confidence_bar: 0.5,
        };
        (judge, asked)
    }

    /// Nothing to choose from, or no piece to judge, is no question: nothing is sent to the model.
    #[test]
    fn an_empty_question_is_never_sent() {
        let (judge, asked) = gateway(r#"{"answers":{}}"#);
        assert!(judge.ask(Judgment::GoalRequest { goal: "search stays", candidates: &[] }).is_none());
        assert!(judge.ask(Judgment::Relevant { rows: &[] }).is_none());
        assert!(judge.ask(Judgment::Origin { value: "x", candidates: &[] }).is_none());
        assert!(judge.ask_inputs("search stays", "https://stay.example/s/homes", &[]).is_none());
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    /// An answer in another shape (one without its `type`) is no answer: the rule decides, as with no model at all.
    #[test]
    fn an_answer_without_its_type_is_no_answer() {
        let (judge, asked) = gateway(r#"{"answers":{"goal":{"choice":"1","probabilities":{"1":0.9},"confidence":0.9}}}"#);
        assert!(judge.ask(Judgment::GoalRequest { goal: "list products", candidates: &rows() }).is_none());
        assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// Names alone can't tell two `data, extensions` answers apart: the model is told what the node read of each, as
    /// facts (its size, its records, the goal's words they hold, whether it says back what was asked), never a value.
    #[test]
    fn the_model_is_told_what_each_answer_holds_never_its_values() {
        let hotels = ExchangeRow { index: 7, answers: vec!["data".into(), "extensions".into()], bytes: 48_000, records: 25, holds: vec!["price".into(), "name".into()], says_back: true, ..rows()[1].clone() };
        let menu = ExchangeRow { index: 8, answers: vec!["data".into(), "extensions".into()], bytes: 900, ..rows()[1].clone() };
        let said = hotels.said();
        assert!(said.contains("25 records") && said.contains("price, name") && said.contains("says back"), "{said}");
        assert!(!menu.said().contains("records") && !menu.said().contains("says back"), "{}", menu.said());
        let sent = serde_json::to_string(&without_values(&[hotels, menu])).unwrap();
        assert!(sent.contains("\"records\":25") && !sent.contains("\"says_back\":false"), "{sent}");
    }

    #[test]
    fn no_judge_is_none() {
        let j = FixedJudge(None);
        assert!(j.ask(Judgment::Relevant { rows: &rows() }).is_none());
    }
}
