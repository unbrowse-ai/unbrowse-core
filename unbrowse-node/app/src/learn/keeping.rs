//! Keeping a route: a call picked from a walk becomes a route, with every value traced to its source, and is saved.

use sha3::{Digest, Keccak256};
use unbrowse_learn::trace::{carries_text, Trace};

use crate::store::{self, Activity, Route};
use crate::sync::Locked;

use super::*;

/// Keeps candidate `index` of a walk as a route named `what`.
#[cfg(test)]
pub fn keep(walks: &Walks, walk: &str, index: usize, what: &str, extra: &[(String, String)]) -> Result<Route, String> {
    keep_as(walks, walk, index, what, extra, "You")
}

pub(super) fn keep_as(walks: &Walks, walk: &str, index: usize, what: &str, extra: &[(String, String)], who: &str) -> Result<Route, String> {
    let guard = walks.0.locked();
    let w = guard.get(walk).ok_or("that walk has expired; walk the page again")?;
    let mut trace = w.trace.clone();
    trace.inputs = walk_inputs(&w.url, extra);
    // A walk only loads the page: every call in it the page sent by itself.
    let route = route_of(&trace, index, what, &w.url, true)?;
    if read_goal(what) && route.write {
        return Err("the page's candidate changes state, so it cannot answer a read-only goal".into());
    }
    drop(guard);
    save_learned(route, who)
}

/// Candidate `index` of a trace, as a route rooted at `root`: the dependency graph from the page to that call, with
/// the trace's inputs as the caller's values. `on_load` says the page sent every call in the trace by itself, as it
/// loaded, with nothing done on it (a walk). A call that is no answer (`answer::not_an_answer`), or a page the site
/// sent the browser to instead of `root`, naming `root` to come back to (a sign-in, a wall), is never kept.
pub(super) fn route_of(trace: &Trace, index: usize, what: &str, root: &str, on_load: bool) -> Result<Route, String> {
    let picked = trace.exchanges.get(index).ok_or("no such call in the walk")?.clone();
    // An asset is never where a value comes from, and a page's scripts can run to megabytes: the graph is built
    // without them.
    let lean = Trace { exchanges: trace.exchanges.iter().filter(|e| !e.is_asset() || (e.method == picked.method && e.url == picked.url)).cloned().collect(), inputs: trace.inputs.clone() };
    let trace = &lean;
    let (target, cursors) = first_of_repeats(trace, &picked);
    let mut graph = unbrowse_learn::build(std::slice::from_ref(trace), |e| {
        e.method == target.method && e.url == target.url && e.request_body == target.request_body
    })
    .map_err(|e| format!("couldn't build the route: {e}"))?;
    if let Some(step) = graph.steps.last_mut() {
        drop_cursors(step, &cursors, &target);
        // Sent by the page as it loaded, answering with data of the server's own: every visit sends it again.
        step.on_load = on_load && (200..300).contains(&target.status) && target.response_body.as_deref().is_some_and(|b| !b.trim().is_empty()) && !target.echoes_its_request();
    }
    let write = graph.steps.last().is_some_and(unbrowse_learn::ledger::writes);
    if let Some(why) = unbrowse_learn::answer::not_an_answer(&target, write) {
        return Err(format!("that call is no answer, so no route was kept: {why}"));
    }
    if let Ok(asked) = url::Url::parse(root) {
        if target.is_main_document() && unbrowse_learn::answer::detour(&asked, &target.url) {
            return Err(format!("the site sent the page to {} instead, naming it to come back to (a sign-in or a wall), so no route was kept", target.url.path()));
        }
    }
    // The graph rides on the route to disk: a secret input keeps no value there either, only a vault login's or
    // card's name.
    for f in graph.steps.iter_mut().flat_map(|s| s.fields.iter_mut()) {
        if let unbrowse_learn::Class::Input { secret: true, default, .. } = &mut f.class {
            if default.as_deref().is_some_and(|d| !crate::vault::is_ref(d)) {
                *default = None;
            }
        }
    }
    // A header value seen once with no source (a bearer token the page held) is the session's: the jar keeps it,
    // beside the cookies, and the route on disk only names it.
    let held = unbrowse_learn::graph::session_headers(&mut graph);
    let jar = unbrowse_learn::client::jar_name(&graph);
    let id = {
        let h = Keccak256::digest(format!("{} {}", target.method, target.url).as_bytes());
        hex::encode(&h[..8])
    };
    let what = if what.trim().is_empty() { format!("{} {}", target.method, target.url.path()) } else { what.trim().to_string() };
    let route = Route::from_graph(id, what, root.to_string(), graph).ok_or_else(|| "the route has no target step".to_string())?;
    // No session is kept for a host the owner excluded; the route itself is refused when it is kept.
    if let Some(name) = jar.filter(|_| !held.is_empty() && store::excluded_host(&route, &store::load_settings().excluded).is_none()) {
        let path = store::home().join("jars").join(format!("{name}.json"));
        let mut jar: std::collections::BTreeMap<String, String> = store::read_json(&path, &unbrowse_files::JAR);
        jar.extend(held);
        store::write_json(&path, &unbrowse_files::JAR, &jar)?;
    }
    Ok(route)
}

pub(super) fn save_learned(route: Route, who: &str) -> Result<Route, String> {
    if let Some(host) = store::excluded_host(&route, &store::load_settings().excluded) {
        return Err(format!("{host} is excluded from mapping in Settings: a route that reaches it isn't kept"));
    }
    let (route, kept) = store::keep_learned(route)?;
    // The same call already held as a listed route or the owner's own stands as it is: say so, not that it was learned.
    if !kept {
        store::log_activity(&Activity::new(who.to_string(), route.site.clone(), format!("Already knows {}", route.what), "learn", "skipped")
            .note(if route.listing.is_some() { "it is listed, so it stays as listed" } else { "it is the owner's own, so it stays theirs" }.to_string()));
        return Ok(route);
    }
    store::log_activity(&Activity::new(who.to_string(), route.site.clone(), format!("Learned {}", route.what), "learn", "done")
        .note(format!("{} steps, {} inputs{}", route.steps, route.inputs.len(), if route.provisional { ", one sighting so far" } else { "" })));
    Ok(route)
}

/// When the reader asked for more, the walk holds the same call several times, one per page. The route is the
/// first of them that sends what the caller asked for (the same call made before it, as the page opened with
/// nothing typed yet, asked for something else), and whatever changed between it and the ones after it while the
/// caller's values stayed put is the paging cursor (an offset, a page token): replayed, it would pin a new query to
/// the old search's next page. A slot holding one of the caller's values is theirs, never a cursor.
pub(super) fn first_of_repeats(trace: &unbrowse_learn::Trace, picked: &unbrowse_learn::Exchange) -> (unbrowse_learn::Exchange, Vec<unbrowse_learn::Loc>) {
    use unbrowse_learn::slots::slots;
    // A repeat that answered with nothing (a challenge's first load of the page, an interstitial the page replaced at
    // once) isn't the call, whatever it sent: the copy that answered is.
    let answered = |e: &unbrowse_learn::Exchange| e.response_body.as_deref().is_some_and(|b| !b.trim().is_empty());
    let any_answered = answered(picked);
    let repeats: Vec<&unbrowse_learn::Exchange> = trace
        .exchanges
        .iter()
        .filter(|e| e.method == picked.method && e.url.host_str() == picked.url.host_str() && e.url.path() == picked.url.path())
        .filter(|e| !any_answered || answered(e))
        .collect();
    let asked: Vec<&str> = trace.inputs.iter().map(|i| i.value.as_str()).filter(|v| !v.is_empty()).collect();
    let sends_asked = |e: &unbrowse_learn::Exchange| slots(e).iter().any(|s| asked.contains(&s.value.as_str()));
    let from = repeats.iter().position(|e| sends_asked(e)).unwrap_or(0);
    let repeats = &repeats[from.min(repeats.len())..];
    let first = repeats.first().map(|e| (*e).clone()).unwrap_or_else(|| picked.clone());
    if repeats.len() < 2 {
        return (first, Vec::new());
    }
    let cursors = slots(&first)
        .into_iter()
        .filter(|s| !asked.contains(&s.value.as_str()))
        .filter(|s| repeats[1..].iter().any(|r| slots(r).iter().find(|o| o.loc == s.loc).is_some_and(|o| o.value != s.value && !asked.contains(&o.value.as_str()))))
        .map(|s| s.loc)
        .collect();
    (first, cursors)
}

/// Keeps the paging cursors at the first call's values, so the call asks for the first page: a value the site
/// requires (a chart's `timeframe`, which changed as the page's tabs were clicked) is still sent. A cursor in a JSON
/// body is left out of it.
pub(super) fn drop_cursors(step: &mut unbrowse_learn::Step, cursors: &[unbrowse_learn::Loc], first: &unbrowse_learn::Exchange) {
    use unbrowse_learn::{Body, Loc};
    let firsts = unbrowse_learn::slots::slots(first);
    step.fields.retain(|f| !cursors.contains(&f.loc) || !matches!(f.loc, Loc::Json(_)));
    for f in step.fields.iter_mut().filter(|f| cursors.contains(&f.loc)) {
        if let Some(s) = firsts.iter().find(|s| s.loc == f.loc) {
            f.class = unbrowse_learn::graph::Class::Constant { value: s.value.clone(), origin: None };
        }
    }
    if let Some(Body::Json { template, types }) = step.body.as_mut() {
        for c in cursors {
            if let Loc::Json(pointer) = c {
                types.remove(pointer);
                let (parent, key) = pointer.rsplit_once('/').unwrap_or(("", pointer));
                if let Some(serde_json::Value::Object(o)) = template.pointer_mut(parent) {
                    o.remove(key);
                }
            }
        }
    }
}

pub(super) fn words(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3)
        .map(String::from)
        .collect()
}

/// The walked page's address, host and path, as a beacon would send it back: `www.sistic.com.sg/search-results`.
pub(super) fn page_address(url: &str) -> Option<String> {
    let u = url::Url::parse(url).ok()?;
    // As read, not as escaped: a beacon escapes the address its own way, and is read back to plain text to match.
    let path = percent_encoding::percent_decode_str(u.path()).decode_utf8_lossy().into_owned();
    Some(format!("{}{}", u.host_str()?, path).to_lowercase())
}

/// Whether a call sends the page's own address: an ad conversion, an analytics hit, a tag reporting where it fired.
/// The goal's words it carries are the page's, echoed back, not an answer to the goal.
pub(super) fn reports_the_page(url: &url::Url, body: Option<&str>, page: &str) -> bool {
    carries_text(url.query().unwrap_or_default(), page) || body.is_some_and(|b| carries_text(b, page))
}
