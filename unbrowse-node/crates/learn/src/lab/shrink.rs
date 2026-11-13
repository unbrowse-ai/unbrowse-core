//! The smallest request a site accepts (`docs/REBUILD.md`, phase 4): what a body sends that the site does not need,
//! found by leaving it out one part at a time and letting the site say.
//!
//! A part stays out only if, with it out, the site still answers the walk's own value as the walk did and a second
//! value as itself — the same two of the site's tests ([`crate::lab::verify`]), read by the same readers. Candidates
//! are tried in a fixed order: a header the body sends as fixed text, then a cookie, then a step whose reply no later
//! step reads. Never a hole that carries the caller's value, never the answer step, never a step that writes.
//!
//! Each leave-out costs asks of the site. A budget bounds them: the parts are tried in order until it is spent, and
//! what was left untried is said. A body the site will not answer even whole (the walk's own request is refused) is
//! returned unchanged: there is nothing to shrink against.

use std::collections::HashMap;

use crate::lab::answer::{nothing_of_its_own, said_lines, TOO_LITTLE_TO_TELL};
use crate::lab::call::call;
use crate::lab::site::{Said, Site};
use crate::trace::Exchange;
use unbrowse_route as route;

/// A part of a body that may not be needed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    /// A header a step sends as fixed text, by step id and name.
    Header(String, String),
    /// A cookie a step sends, by step id and name.
    Cookie(String, String),
    /// A whole step whose reply no later step reads, by id.
    Step(String),
}

impl Part {
    pub fn say(&self) -> String {
        match self {
            Part::Header(step, name) => format!("the header {name} of step {step}"),
            Part::Cookie(step, name) => format!("the cookie {name} of step {step}"),
            Part::Step(step) => format!("step {step}, whose reply nothing reads"),
        }
    }
}

/// What became of a part tried.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fate {
    /// With it out, the site still answered: it is not in the shrunk body.
    LeftOut,
    /// With it out, the site answered otherwise: it is kept.
    Kept,
    /// The budget was spent before it was tried.
    NotTried,
}

/// The smallest request a site accepted, and the record of what was tried.
#[derive(Clone, Debug)]
pub struct Shrunk {
    /// The body less the parts left out: the same body when none was.
    pub body: route::Route,
    /// Each part, in the order tried, and its fate.
    pub tried: Vec<(Part, Fate)>,
    /// Asks of the site spent.
    pub asks: usize,
    /// Why nothing was tried, where the body could not be checked at all.
    pub unchecked: Option<String>,
}

/// A site that counts what it is asked, so a budget is held to the ask.
struct Counting<'a> {
    site: &'a mut dyn Site,
    asks: usize,
}
impl Site for Counting<'_> {
    fn ask(&mut self, step: &route::Step, built: &route::Built) -> Said {
        self.asks += 1;
        self.site.ask(step, built)
    }
}

/// Whether a hole sends a value of the caller's: a slot, or anything made over one. Such a hole is never a candidate.
fn carries_the_caller(hole: &route::Hole) -> bool {
    hole.ways.iter().flat_map(|w| w.expr.all()).any(|e| matches!(e, route::Expr::Slot { .. } | route::Expr::Given { .. } | route::Expr::File { .. }))
}

/// Whether a hole sends a fixed text and nothing else: no caller value, no read, no cookie, no reading of the clock.
fn is_fixed_text(hole: &route::Hole) -> bool {
    !hole.open && hole.ways.iter().all(|w| matches!(w.expr, route::Expr::Text { .. }))
}

/// The lines an answer says of its own, the asked words struck out.
fn lines(answer: &Exchange, struck: &[&str]) -> std::collections::BTreeSet<String> {
    said_lines(&crate::lab::answer::answer_of(answer).unwrap_or(serde_json::Value::Null), struck)
}

/// Whether `site` answers `body` for the walk's own value as the walk did and for the `second` value as itself: a
/// call for each, the second's answer with something of its own beside the first's. Where there is no second value,
/// the walk's own answering is all that is asked.
fn answers_both(body: &route::Route, walked: &HashMap<String, String>, second: Option<&HashMap<String, String>>, jar: &HashMap<String, String>, now: u64, site: &mut dyn Site) -> bool {
    let Ok(w) = call(body, walked, jar, now, site) else { return false };
    let Some(second) = second else { return true };
    let walked_words: Vec<&str> = walked.values().map(String::as_str).collect();
    let walked_lines = lines(&w.answer, &walked_words);
    if walked_lines.len() < TOO_LITTLE_TO_TELL {
        return false;
    }
    let Ok(s) = call(body, second, jar, now, site) else { return false };
    let second_words: Vec<&str> = second.values().map(String::as_str).collect();
    let second_lines = lines(&s.answer, &second_words);
    second_lines.len() >= TOO_LITTLE_TO_TELL && !nothing_of_its_own(&second_lines, &walked_lines)
}

/// The candidates of `body`, in the fixed order: each step's fixed-text headers, then each step's cookies, then the
/// steps whose reply no later step reads. Never a hole that carries the caller, never the answer step, never a step
/// that writes.
fn candidates(body: &route::Route) -> Vec<Part> {
    let mut headers = Vec::new();
    let mut cookies = Vec::new();
    for step in &body.steps {
        for hole in &step.holes {
            if carries_the_caller(hole) {
                continue;
            }
            match &hole.at {
                route::Place::Header(name) if is_fixed_text(hole) => headers.push(Part::Header(step.id.clone(), name.clone())),
                route::Place::Cookie(name) => cookies.push(Part::Cookie(step.id.clone(), name.clone())),
                _ => {}
            }
        }
    }
    let reads = |id: &str| body.steps.iter().flat_map(|s| &s.holes).flat_map(|h| &h.ways).any(|w| w.expr.reads().contains(&id));
    let steps: Vec<Part> = body
        .steps
        .iter()
        .filter(|s| s.id != body.answer.step && !s.writes && !reads(&s.id))
        .map(|s| Part::Step(s.id.clone()))
        .collect();
    headers.into_iter().chain(cookies).chain(steps).collect()
}

/// `body` with `part` left out: the hole gone from its step, or the whole step gone.
fn without(body: &route::Route, part: &Part) -> route::Route {
    let mut body = body.clone();
    match part {
        Part::Header(step, name) => drop_hole(&mut body, step, &route::Place::Header(name.clone())),
        Part::Cookie(step, name) => drop_hole(&mut body, step, &route::Place::Cookie(name.clone())),
        Part::Step(step) => body.steps.retain(|s| &s.id != step),
    }
    body
}

fn drop_hole(body: &mut route::Route, step: &str, at: &route::Place) {
    if let Some(s) = body.steps.iter_mut().find(|s| s.id == step) {
        s.holes.retain(|h| &h.at != at);
    }
}

/// The smallest request `site` accepts, from `body`: each candidate left out if the site still answers the walk's own
/// value and the `second` value with it gone, spending no more than `budget` asks.
pub fn shrink(body: &route::Route, walked: &HashMap<String, String>, second: Option<&HashMap<String, String>>, jar: &HashMap<String, String>, now: u64, budget: usize, site: &mut dyn Site) -> Shrunk {
    let mut counting = Counting { site, asks: 0 };
    // Nothing to shrink against: the site does not answer the body's own walk.
    if !answers_both(body, walked, second, jar, now, &mut counting) {
        return Shrunk { body: body.clone(), tried: Vec::new(), asks: counting.asks, unchecked: Some("the site did not answer the body's own walk; nothing to shrink against".into()) };
    }
    let mut shrunk = body.clone();
    let mut tried = Vec::new();
    let mut stopped = false;
    // The candidates are read from the body once: leaving a step out never adds a candidate, so the order is fixed.
    for part in candidates(body) {
        // A step left out takes its headers and cookies with it: a candidate on a step already gone is not tried.
        let gone = match &part {
            Part::Header(step, _) | Part::Cookie(step, _) | Part::Step(step) => !shrunk.steps.iter().any(|s| &s.id == step),
        };
        if gone {
            continue;
        }
        // A trial costs a call for the walk's value and one for the second, each of the body's steps: refuse to start
        // one the budget cannot cover, and leave it and the rest untried.
        let cost = shrunk.steps.len() * if second.is_some() { 2 } else { 1 };
        if stopped || counting.asks + cost > budget {
            stopped = true;
            tried.push((part, Fate::NotTried));
            continue;
        }
        let candidate = without(&shrunk, &part);
        if answers_both(&candidate, walked, second, jar, now, &mut counting) {
            shrunk = candidate;
            tried.push((part, Fate::LeftOut));
        } else {
            tried.push((part, Fate::Kept));
        }
    }
    Shrunk { body: shrunk, tried, asks: counting.asks, unchecked: None }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab::site::Said;
    use crate::trace::Exchange;

    fn reply(body: &str) -> Exchange {
        Exchange { method: "GET".into(), url: "https://shop.example/api/search".parse().unwrap(), request_headers: vec![], request_body: None, status: 200, response_headers: vec![], response_body: Some(body.into()), response_mime: "application/json".into(), resource_type: Some("XHR".into()), main_frame: None }
    }

    fn records(word: &str) -> Exchange {
        let name = match word {
            "lamp" => ["desk reading light 60w", "brass bedside glow", "floor standing arc", "clip on task bright", "vintage edison bulb", "dimmable ring halo"],
            _ => ["three seat couch grey", "foldaway bed settee", "chesterfield leather tan", "corner lounge modular", "two seat loveseat navy", "recliner powered cream"],
        };
        reply(&format!(r#"{{"items":[{}]}}"#, name.iter().map(|n| format!(r#"{{"name":"{n}"}}"#)).collect::<Vec<_>>().join(",")))
    }

    /// A token step whose reply the search reads, then the search: the search sends `q`, a fixed `x-api` header it
    /// needs, a fixed `x-trace` header it does not, a cookie it needs, and a cookie it does not. The token step's
    /// reply feeds the search's `x-token` header.
    fn chained_body() -> route::Route {
        use route::{Answer, At, Expr, Hole, Slot, Step, Way};
        let hole = |at: route::Place, expr: Expr| Hole { at, ways: vec![Way { rung: 0, expr }], over: false, open: false };
        let token = Step { id: "x0".into(), method: "GET".into(), url: "https://shop.example/api/token".into(), holes: vec![], body: None, expect: 200, script: None, page: false, writes: false, on_load: false, sets_cookie: false, lifetime: None, shape: None };
        let menu = Step { id: "x1".into(), method: "GET".into(), url: "https://shop.example/api/menu".into(), holes: vec![], body: None, expect: 200, script: None, page: false, writes: false, on_load: false, sets_cookie: false, lifetime: None, shape: None };
        let search = Step {
            id: "x2".into(),
            method: "GET".into(),
            url: "https://shop.example/api/search".into(),
            holes: vec![
                hole(route::Place::Query("q".into()), Expr::Slot { name: "q".into(), or: Some("lamp".into()), optional: false }),
                hole(route::Place::Header("x-api".into()), Expr::text("web-1")),
                hole(route::Place::Header("x-trace".into()), Expr::text("abcdef123456")),
                hole(route::Place::Header("x-token".into()), Expr::Read { step: "x0".into(), at: At::Json { pointer: "/token".into() } }),
                hole(route::Place::Cookie("sid".into()), Expr::Cookie { name: "sid".into(), here: false }),
                hole(route::Place::Cookie("ad".into()), Expr::Cookie { name: "ad".into(), here: false }),
            ],
            body: None,
            expect: 200,
            script: None,
            page: false,
            writes: false,
            on_load: false,
            sets_cookie: false,
            lifetime: None,
            shape: None,
        };
        route::Route { v: route::VERSION, site: "shop.example".into(), slots: vec![Slot { name: "q".into(), secret: false, example: Some("lamp".into()), choices: Vec::new() }], answer: Answer { step: "x2".into(), page: false }, steps: vec![token, menu, search] }
    }

    fn asked(word: &str) -> HashMap<String, String> {
        HashMap::from([("q".to_string(), word.to_string())])
    }

    /// A site that needs exactly the `x-api` header, the `sid` cookie and the token step: without any of them the
    /// search answers nothing; without anything else it answers as before, each word its own records, and a nonsense
    /// word an empty list.
    struct Needs {
        token: String,
    }
    impl Site for Needs {
        fn ask(&mut self, step: &route::Step, built: &route::Built) -> Said {
            let header = |name: &str| built.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.clone());
            let cookie = |name: &str| built.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("cookie")).map(|(_, v)| v.clone()).unwrap_or_default().split(';').any(|c| c.trim().starts_with(&format!("{name}=")));
            if step.id == "x0" {
                return Said::Reply { at: None, reply: reply(&format!(r#"{{"token":"{}"}}"#, self.token)) };
            }
            if step.id == "x1" {
                return Said::Reply { at: None, reply: reply(r#"{"items":["home","deals"]}"#) };
            }
            // The search needs x-api=web-1, the sid cookie, and the token the token step gave.
            if header("x-api").as_deref() != Some("web-1") || !cookie("sid") || header("x-token").as_deref() != Some(self.token.as_str()) {
                return Said::Reply { at: None, reply: Exchange { status: 403, ..reply(r#"{"error":"forbidden"}"#) } };
            }
            let word = built.url.query_pairs().find(|(k, _)| k == "q").map(|(_, v)| v.into_owned()).unwrap_or_default();
            if word.chars().any(|c| "aeiou".contains(c)) {
                Said::Reply { at: None, reply: records(&word) }
            } else {
                Said::Reply { at: None, reply: reply(r#"{"items":[]}"#) }
            }
        }
    }

    fn jar() -> HashMap<String, String> {
        HashMap::from([("sid".to_string(), "s-abc".to_string()), ("ad".to_string(), "a-xyz".to_string())])
    }

    fn fate<'a>(s: &'a Shrunk, part: &Part) -> &'a Fate {
        &s.tried.iter().find(|(p, _)| p == part).unwrap_or_else(|| panic!("{} was tried", part.say())).1
    }

    /// The site keeps what it needs and drops the rest: the `x-trace` header and the `ad` cookie go, the `x-api`
    /// header, the `sid` cookie and the token step (and the menu, which nothing reads) are tested and the needed ones
    /// kept. The shrunk body no longer sends what was left out.
    #[test]
    fn the_smallest_request_the_site_accepts_is_found() {
        let shrunk = shrink(&chained_body(), &asked("lamp"), Some(&asked("sofa")), &jar(), 1, 1000, &mut Needs { token: "tok-9f8e".into() });
        assert_eq!(shrunk.unchecked, None);
        assert_eq!(*fate(&shrunk, &Part::Header("x2".into(), "x-trace".into())), Fate::LeftOut);
        assert_eq!(*fate(&shrunk, &Part::Cookie("x2".into(), "ad".into())), Fate::LeftOut);
        assert_eq!(*fate(&shrunk, &Part::Header("x2".into(), "x-api".into())), Fate::Kept);
        assert_eq!(*fate(&shrunk, &Part::Cookie("x2".into(), "sid".into())), Fate::Kept);
        // The token step feeds the search's x-token header, so it is read and never a candidate: it is not tried.
        assert!(!shrunk.tried.iter().any(|(p, _)| *p == Part::Step("x0".into())), "a step a later step reads is never a candidate");
        assert!(shrunk.body.steps.iter().any(|s| s.id == "x0"), "and it stays in the body");
        assert_eq!(*fate(&shrunk, &Part::Step("x1".into())), Fate::LeftOut, "the menu's reply nothing reads");
        let search = shrunk.body.steps.iter().find(|s| s.id == "x2").expect("the search");
        assert!(!search.holes.iter().any(|h| h.at == route::Place::Header("x-trace".into())) && !search.holes.iter().any(|h| h.at == route::Place::Cookie("ad".into())));
        assert!(search.holes.iter().any(|h| h.at == route::Place::Header("x-api".into())));
        assert!(!shrunk.body.steps.iter().any(|s| s.id == "x1"), "the menu step is gone");
    }

    /// The caller's value and the answer step are never candidates: `q` is not tried, and the search step is not.
    #[test]
    fn the_callers_value_and_the_answer_step_are_never_tried() {
        let parts = candidates(&chained_body());
        assert!(!parts.iter().any(|p| matches!(p, Part::Header(_, _) if p.say().contains("q"))));
        assert!(!parts.iter().any(|p| *p == Part::Step("x2".into())), "the answer step is never a candidate");
        assert!(!parts.contains(&Part::Step("x2".into())));
    }

    /// The budget is held to the ask: with room for only the first trial, the rest are left untried, and the asks
    /// spent do not pass the budget.
    #[test]
    fn the_budget_is_respected_to_the_ask() {
        // The whole body answers in one check of 6 asks (3 steps, two values). A budget of 15 covers the first check
        // (6) and one trial (another 6 = 12), not a second (18 > 15).
        let shrunk = shrink(&chained_body(), &asked("lamp"), Some(&asked("sofa")), &jar(), 1, 15, &mut Needs { token: "tok-9f8e".into() });
        assert!(shrunk.asks <= 15, "spent {} of 15", shrunk.asks);
        assert!(shrunk.tried.iter().any(|(_, f)| *f == Fate::NotTried), "some parts were left untried");
        let tried = shrunk.tried.iter().filter(|(_, f)| *f != Fate::NotTried).count();
        assert!(tried >= 1 && tried < candidates(&chained_body()).len(), "some tried, not all: {tried}");
    }

    /// A body the site will not answer even whole is returned unchanged, with why.
    #[test]
    fn a_body_the_site_refuses_whole_is_returned_unchanged() {
        struct Down;
        impl Site for Down {
            fn ask(&mut self, _step: &route::Step, _built: &route::Built) -> Said {
                Said::Reply { at: None, reply: Exchange { status: 500, ..reply(r#"{"error":"down"}"#) } }
            }
        }
        let shrunk = shrink(&chained_body(), &asked("lamp"), Some(&asked("sofa")), &jar(), 1, 1000, &mut Down);
        assert!(shrunk.unchecked.is_some());
        assert!(shrunk.tried.is_empty());
        assert_eq!(serde_json::to_string(&shrunk.body).unwrap(), serde_json::to_string(&chained_body()).unwrap(), "the body is unchanged");
    }
}
