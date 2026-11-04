//! Learning for a goal with no human choosing: a plain request first, else a walk whose call the node picks and keeps,
//! passing over the calls an agent judged wrong for the page.

use unbrowse_learn::trace::{Exchange, Trace};

use crate::store::{self, Route};
use crate::sync::Locked;

use super::*;

/// What a plain request for the page an agent named says, before any browser opens.
#[derive(Debug)]
pub enum Plain {
    /// The page answers with data itself: its own route, kept.
    Route(Route),
    /// The site answered the page with data saying it can't: what it said. The browser could only show the same.
    Refused(String),
    /// A page for the browser to walk; with what the site said, when it refused the plain request (a browser may
    /// get past a check a plain request can't, so the walk still runs, and says this if it fails).
    Page(Option<String>),
}

/// A page that answers with data itself (JSON, XML, a feed, plain text, Markdown) is its own route, learned without
/// the browser: fetched once over the node's own transport, asked for the way a browser asks for a page, a 2xx answer
/// that is data rather than a page is kept as a one-step route whose inputs are the url's query and the pieces of
/// its path the caller chose. A page is the browser's to walk. A refusal is said in the site's words: one answered
/// with data the browser can't change (gone, too many requests, the site's own failure) ends here; any other is
/// left to the walk, which may pass what a plain request can't, and its words go with the walk's failure.
pub fn learn_plain(url: &str, goal: &str, who: &str) -> Plain {
    let Ok(parsed) = url::Url::parse(url.trim()) else { return Plain::Page(None) };
    let Some(host) = parsed.host_str().filter(|_| matches!(parsed.scheme(), "http" | "https")) else { return Plain::Page(None) };
    // The walk says why an excluded host is never walked.
    if store::load_settings().excluded.iter().any(|e| unbrowse_learn::identity::at_or_under(host, e)) {
        return Plain::Page(None);
    }
    let Ok(mut transport) = unbrowse_learn::http::ChromeFetch::new() else { return Plain::Page(None) };
    let req = unbrowse_learn::replay::Request { method: "GET".into(), url: parsed.clone(), exchange: 0, headers: Vec::new(), body: None };
    let Ok(got) = unbrowse_learn::replay::Fetch::fetch(&mut transport, &req) else { return Plain::Page(None) };
    let body = got.response_body.clone().unwrap_or_default();
    let content_type = got.response_header("content-type").unwrap_or_default().to_string();
    let page = unbrowse_learn::page::is_html(&body) || content_type.to_ascii_lowercase().contains("html");
    let data = !page && (serde_json::from_str::<serde_json::Value>(&body).is_ok() || unbrowse_learn::answer::text_answer(&content_type, &body).is_some());
    let said = unbrowse_learn::answer::site_said(&body);
    if got.status >= 400 {
        let told = if said.is_empty() { format!("the site answered {}", got.status) } else { format!("the site answered {}: {said}", got.status) };
        // Only a session may change a 401 or a 403, and the browser holds the site's: it walks.
        return if data && !matches!(got.status, 401 | 403) { Plain::Refused(told) } else { Plain::Page(Some(format!("{told} (to a plain request for the page)"))) };
    }
    if !data || !(200..300).contains(&got.status) {
        return Plain::Page(None);
    }
    let ex = Exchange {
        method: "GET".into(),
        // The route asks for the page as it was named; redirects are followed on every call, as here.
        url: parsed,
        request_headers: Vec::new(),
        request_body: None,
        status: got.status,
        response_headers: got.response_headers.clone(),
        response_body: Some(body),
        response_mime: content_type,
        resource_type: Some("Document".into()),
        main_frame: Some(true),
    };
    if let Some(why) = unbrowse_learn::answer::not_an_answer(&ex, false) {
        return Plain::Refused(why);
    }
    let mut trace = Trace { exchanges: vec![ex], inputs: Vec::new() };
    let (in_path, _) = path_inputs(url, goal, &trace);
    let in_path = with_other_pages(url, in_path, &pages_learned_for(url, goal));
    trace.inputs = walk_inputs(url, &in_path);
    match route_of(&trace, 0, goal, url, false).and_then(|r| save_learned(r, who)) {
        Ok(route) => Plain::Route(route),
        Err(e) => Plain::Page(Some(e)),
    }
}

/// What an agent asks for: walk `url`, find the call that answers `goal`, keep it as a route. No one picks by hand.
#[cfg(test)]
pub fn learn_goal(walks: &Walks, url: &str, goal: &str) -> Result<(Route, &'static str), String> {
    learn_goal_as(walks, url, goal, "You", &no_eye)
}

/// The same, for agent `who`, with the walk reported to `eye` as it happens.
pub fn learn_goal_as(walks: &Walks, url: &str, goal: &str, who: &str, eye: Sink) -> Result<(Route, &'static str), String> {
    let id = walk_id(url);
    eye(Eye::Started { walk: id.clone(), url: url.to_string(), goal: goal.to_string(), agent: who.to_string() });
    let r = pick_and_keep(walks, url, goal, who, &id, eye);
    if let Err(e) = &r {
        eye(Eye::Failed { walk: id, error: e.clone() });
    }
    r
}

/// The calls agents rejected for `page` (`unbrowse_judge`): the target call of each route judged wrong for the page, and,
/// for a stated `goal`, of each route an agent renamed to say it does something other than that goal. A learner passes
/// them over and keeps its next pick, so a page is never learned back into a call an agent said doesn't answer it.
pub(super) fn rejected_calls(page: &str, goal: Option<&str>) -> Vec<unbrowse_learn::Step> {
    let said = goal.map(crate::api::goal_words);
    store::load_routes()
        .into_iter()
        .filter(|r| r.judged.wrong_for(page).is_some() || (r.judged.named && said.as_ref().is_some_and(|w| crate::api::goal_words(&r.what) != *w)))
        .filter_map(|r| r.graph.steps.last().cloned())
        .collect()
}

/// Whether exchange `e` is one of the rejected calls (`same_call`).
pub(super) fn is_rejected(rejected: &[unbrowse_learn::Step], e: &Exchange) -> bool {
    rejected.iter().any(|s| same_call(s, &e.method, &e.url))
}

/// Whether a request is the call `step` makes, whatever values it sends: the same method and host, the same path with
/// any piece the step fills (an input, a session value, an earlier answer's) taking any value, and every query value
/// the step fixes the same where the request sends that key. A different fixed value (`type=suggest` against
/// `type=full`) is another call; a different search is the same one.
pub(super) fn same_call(step: &unbrowse_learn::Step, method: &str, u: &url::Url) -> bool {
    let Ok(at) = url::Url::parse(&step.url.replace('{', "%7B").replace('}', "%7D")) else { return false };
    if !step.method.eq_ignore_ascii_case(method) || at.host_str() != u.host_str() {
        return false;
    }
    let pieces = |x: &url::Url| -> Vec<String> {
        x.path_segments().map(|s| s.filter(|p| !p.is_empty()).map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy().into_owned()).collect()).unwrap_or_default()
    };
    let filled = |v: &str| v.starts_with('{') && v.ends_with('}');
    let (want, got) = (pieces(&at), pieces(u));
    want.len() == got.len()
        && want.iter().zip(&got).all(|(w, g)| filled(w) || w == g)
        && at.query_pairs().all(|(k, v)| filled(&v) || u.query_pairs().find(|(gk, _)| *gk == k).is_none_or(|(_, gv)| gv == v))
}

/// The walk's candidates without the rejected calls.
pub(super) fn pass_over(view: &mut WalkView, trace: &Trace, rejected: &[unbrowse_learn::Step]) {
    view.candidates.retain(|c| trace.exchanges.get(c.index).is_none_or(|e| !is_rejected(rejected, e)));
}

pub(super) fn pick_and_keep(walks: &Walks, url: &str, goal: &str, who: &str, id: &str, eye: Sink) -> Result<(Route, &'static str), String> {
    let mut view = walk_as(walks, url, id, who, eye)?;
    let guard = walks.0.locked();
    let trace = &guard.get(&view.walk).ok_or("the walk vanished")?.trace;
    // A call an agent rejected for this page, or renamed as something else, is no candidate (`rejected_calls`).
    let rejected = rejected_calls(url, Some(goal));
    pass_over(&mut view, trace, &rejected);
    let (in_path, inputs_by) = path_inputs(url, goal, trace);
    let in_path = with_other_pages(url, in_path, &pages_learned_for(url, goal));
    let query_values: Vec<String> = walk_inputs(url, &in_path).into_iter().map(|i| i.value).collect();
    let scores = rule_scores(trace, &view, goal, &query_values, &[]);
    let at = |i: usize| view.candidates.iter().find(|c| c.index == i);
    eye(Eye::Scored {
        walk: id.to_string(),
        exchanges: view.exchanges,
        candidates: scores
            .iter()
            .take(12)
            .filter_map(|(score, i, noise, _)| {
                let c = at(*i)?;
                Some(Scored { index: *i, method: c.method.clone(), host: c.host.clone(), path: bare(&c.path), score: (score * 10.0).round() / 10.0, noise: *noise })
            })
            .collect(),
    });
    // Whoever picks, the pick is kept only when its answer answers the goal (`fails_goal`).
    let shown = page_shown(&trace.exchanges, url, &[]);
    let passes = |i: usize| {
        !is_rejected(&rejected, &trace.exchanges[i])
            && fails_goal(&trace.exchanges[i], goal, url, &query_values, &landed(trace)).is_none()
            && shows_nothing(&trace.exchanges[i], &shown, &view.site, &query_values).is_none()
    };
    let (index, by, reasons) = match model_pick(trace, &view, goal).filter(|&i| passes(i)) {
        Some(i) => (i, "the decision model", vec!["the decision model was confident it answers the goal".to_string()]),
        None => match rule_pick(trace, &view, goal, &query_values, scores) {
            Ok((i, reasons)) => (i, "the rule", reasons),
            // No call answers, but a page the agent opened that serves the answer in its own content is the answer
            // itself: for a server-rendered page the route is just the GET that returns the HTML.
            Err(e) => match document_answer(trace).filter(|&i| passes(i)) {
                Some(i) => (i, "the page itself", vec!["the page the agent opened serves the answer in its own content; no call is needed".to_string()]),
                None => return Err(e),
            },
        },
    };
    drop(guard);
    if let Some(c) = at(index) {
        eye(Eye::Picked { walk: id.to_string(), index, method: c.method.clone(), host: c.host.clone(), path: bare(&c.path), by, reasons });
    }
    let route = keep_as(walks, &view.walk, index, goal, &in_path, who)?;
    if !in_path.is_empty() {
        eprintln!("learn: {} from the path, by {inputs_by}", in_path.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", "));
    }
    eye(Eye::Saved {
        walk: id.to_string(),
        route: route.id.clone(),
        what: route.what.clone(),
        site: route.site.clone(),
        steps: route.steps,
        inputs: route.inputs.iter().map(|i| i.name.clone()).collect(),
    });
    Ok((route, by))
}
