//! The links of a route, proposed and verified. A route is a chain of calls whose values are tied together by what
//! one walk showed: a value an earlier answer held and a later request sent is read from that answer from then on.
//! One walk cannot say which of those ties are real. A number an advert service answered with and the search also
//! sends, a tracing header the page writes, a request id a server stamps: each is kept as a link or as a value only
//! the page can make, and a route that carries them fails when any of them does.
//!
//! So the chain is laid out for a proposer, one row for every value that is not plainly fixed or the caller's: where
//! it sits, what it is now, what the walk sent there, and which step it is read from. The proposer says of each
//! whether to keep the tie, send the walked value as it was, or leave the value out. The engine applies that to the
//! same graph, drops the steps nothing reads any more, and asks the site: the route as walked, and for a second
//! word. It is kept only if both answer and the second answer is its own. Learn time only; nothing here is in the
//! call path, and a proposal the site does not bear out changes nothing.

use super::*;
use unbrowse_learn::{Class, Field, Graph, Loc, Step};

/// What a proposer is asked of a chain.
const LINKS: &str = "This is a chain of HTTP calls a website's page made, ending in the call that answers the goal (the last step). Each step lists the values it sends that are not plainly fixed: where the value sits (at), what the engine took it for (now: `from_step` it is read from an earlier step's answer, `page` only the page's own code can make it, `walked` it was seen once with no source, `session` the browser's session holds it), the value the walk sent, and for `from_step` the step it is read from. Many ties are chance: an unrelated service answered with the same number, a tracing or telemetry header, a request id. Say for each value what a plain replay should do: `keep` (the tie is real: the value changes from call to call and the later call needs the fresh one, such as an operation's signature, a token or an id read from the site's own page), `fixed` (send the walked value as it was: a setting, a version, a number of no consequence), or `drop` (a header the site does not need: tracing, telemetry, request ids; headers only), or `session` (a header whose value the page keeps in its own storage, shown as page_keeps_it_as: the browser's session holds it and it is sent from there), or `input:<name>` (the value is what the caller asked for, under the name of an input the route already takes, where the walked value is exactly that input's). A value that is a plain name or word (an operation's name, an app's name, a language, a version) is `fixed` even where an earlier answer happens to contain the same word: that tie is chance. Prefer the fewest steps: a step on another site, or a report or sensor post, is almost never needed for the answer. Reply with JSON only: {\"fields\":[{\"step\":<step>,\"at\":\"<at>\",\"is\":\"keep|fixed|drop|session|input:<name>\"}]}, listing only the values you would change from what they are now.";

/// How a place in a request is named to a proposer: `header:x-request-id`, `json:/variables/id`.
fn place(loc: &Loc) -> String {
    let v = serde_json::to_value(loc).unwrap_or_default();
    let key = match &v["key"] {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    };
    format!("{}:{key}", v["in"].as_str().unwrap_or_default())
}

/// The walk's own sighting of the call `step` stands for. Several calls may share its address (the operations of
/// one GraphQL endpoint): the sighting is the one that sends the most of what the step fixes, a query's text or an
/// operation's name among them.
fn sighting<'t>(walked: &'t Trace, step: &Step) -> Option<&'t Exchange> {
    let fixed: Vec<(&Loc, &String)> = step
        .fields
        .iter()
        .filter_map(|f| match &f.class {
            Class::Constant { value, .. } | Class::Unconfirmed { value } => Some((&f.loc, value)),
            _ => None,
        })
        .collect();
    walked
        .exchanges
        .iter()
        .filter(|e| (200..300).contains(&e.status) && same_call(step, &e.method, &e.url, e.request_body.as_deref()))
        .map(|e| {
            let sent = unbrowse_learn::slots::slots(e);
            (fixed.iter().filter(|(loc, value)| sent.iter().any(|s| s.loc == **loc && s.value == **value)).count(), e)
        })
        // The first of those that agree most: a later repeat of the call is its next page.
        .fold(None, |best: Option<(usize, &Exchange)>, (n, e)| if best.is_none_or(|(most, _)| n > most) { Some((n, e)) } else { best })
        .map(|(_, e)| e)
}

/// What the walk sent at `loc` on the call `step` stands for.
/// A value by its shape alone: `{session}`, its length, and what it is written in.
fn shape_of(value: &str) -> String {
    let all = |f: fn(char) -> bool| !value.is_empty() && value.chars().all(f);
    let written = if all(|c| c.is_ascii_digit()) {
        "digits"
    } else if all(|c| c.is_ascii_hexdigit() || c == '-') {
        "hex"
    } else if all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '=' | '+' | '/')) {
        "letters and digits"
    } else {
        "text"
    };
    format!("{{session}} ({} characters, {written})", value.chars().count())
}

pub(super) fn walked_at(walked: &Trace, step: &Step, loc: &Loc) -> Option<String> {
    unbrowse_learn::slots::slots(sighting(walked, step)?).into_iter().find(|s| s.loc == *loc).map(|s| s.value)
}

/// The chain as a proposer reads it.
/// The key the page keeps `value` under in its own storage, when it keeps it whole: the session's, wherever a
/// request then sends it.
fn stored_as(stored: &unbrowse_learn::sandbox::Storage, value: &str) -> Option<String> {
    if value.chars().count() < 8 {
        return None;
    }
    stored.local.iter().chain(stored.session.iter()).find(|(_, kept)| kept.as_str() == value || kept.trim_matches('"') == value).map(|(key, _)| key.clone())
}

/// Whether `text` is, carries, or is a piece of something the page keeps in its storage: kept whole inside a longer
/// value a request sends, or sent as one part of what is kept.
fn of_the_store(stored: &unbrowse_learn::sandbox::Storage, text: &str) -> bool {
    let kept: Vec<String> = stored.local.values().chain(stored.session.values()).map(|k| k.trim_matches('"').to_string()).filter(|k| k.chars().count() >= 8).collect();
    super::sitegraph::of_the_session(text, &kept) || (text.chars().count() >= 8 && kept.iter().any(|k| k.contains(text)))
}

pub(super) fn chain_of(graph: &Graph, walked: &Trace, stored: &unbrowse_learn::sandbox::Storage, goal: &str) -> serde_json::Value {
    let home = graph.steps.last().and_then(|s| unbrowse_learn::replay::step_host(&s.url)).unwrap_or_default();
    let step_of = |exchange: usize| graph.steps.iter().position(|s| s.exchange == exchange);
    // What the site gave the session to hold and hand back (a cookie's value, a token an answer delivered) is told to
    // a proposer by its shape, never shown: how long it is and what it is written in say whether it is a key, and
    // the key itself is the owner's.
    let held = unbrowse_learn::provenance::session_values(walked);
    let cut = |v: String| {
        // What the page keeps in its storage is the session's too, as an agent's script is shown it.
        if super::sitegraph::of_the_session(&v, &held) || of_the_store(stored, &v) || super::sitegraph::reads_as_a_key(&v) {
            return shape_of(&v);
        }
        if v.chars().count() > 60 { format!("{}…", v.chars().take(60).collect::<String>()) } else { v }
    };
    // The name the page keeps a value under is the page's to choose, so it is read by the same rule as a value: a
    // name that is itself what the session holds, what the page stores, or written as a key, is not shown.
    let named = |key: String| if super::sitegraph::of_the_session(&key, &held) || of_the_store(stored, &key) || super::sitegraph::reads_as_a_key(&key) { "{session}".to_string() } else { key };
    let steps: Vec<serde_json::Value> = graph
        .steps
        .iter()
        .enumerate()
        .map(|(n, step)| {
            let own = unbrowse_learn::replay::step_host(&step.url).is_some_and(|h| unbrowse_learn::identity::same_site(&h, &home));
            let mut rows: Vec<serde_json::Value> = Vec::new();
            for f in step.fields.iter().filter(|f| !matches!(f.loc, Loc::Cookie(_))) {
                let (now, from) = match &f.class {
                    Class::Derived { origin } => ("from_step", step_of(origin.exchange)),
                    Class::Unconfirmed { .. } => ("walked", None),
                    Class::Computed | Class::Script { .. } | Class::Generated { .. } | Class::Recipe { .. } => ("page", None),
                    Class::Minted { .. } => ("session", None),
                    _ => continue,
                };
                let value = match &f.class {
                    Class::Unconfirmed { value } => Some(value.clone()),
                    _ => walked_at(walked, step, &f.loc),
                };
                let kept = value.as_deref().and_then(|v| stored_as(stored, v));
                // The session's own value is named by its shape whatever the walk can trace of it.
                let value = if now == "session" { value.as_deref().map(shape_of) } else { value.map(cut) };
                rows.push(serde_json::json!({ "at": place(&f.loc), "now": now, "value": value, "from_step": from, "page_keeps_it_as": kept.map(named) }));
            }
            for p in step.page_producers.iter().filter(|p| !step.fields.iter().any(|f| f.loc == p.loc)) {
                let value = walked_at(walked, step, &p.loc);
                let kept = value.as_deref().and_then(|v| stored_as(stored, v));
                rows.push(serde_json::json!({ "at": place(&p.loc), "now": "page", "value": value.map(cut), "from_step": null, "page_keeps_it_as": kept.map(named) }));
            }
            rows.truncate(80);
            // The call's address is read by the same rule as its values: a piece of it the session holds, or the
            // page keeps in its storage, is named and never shown, whatever put it there.
            let call = super::sitegraph::path_shown(step.url.split('?').next().unwrap_or_default(), |piece| super::sitegraph::of_the_session(piece, &held) || of_the_store(stored, piece));
            serde_json::json!({ "step": n, "call": format!("{} {call}", step.method), "site": if own { "the page's own" } else { "another site" }, "values": rows })
        })
        .collect();
    serde_json::json!({ "goal": goal, "steps": steps })
}

/// One thing a proposer said of one value.
#[derive(Debug, PartialEq)]
pub(super) struct Said {
    step: usize,
    at: String,
    is: String,
}

/// What a proposer said, wherever the JSON sits in what it wrote. Anything not of the asked shape is left out.
pub(super) fn said_in(text: &str) -> Vec<Said> {
    let parsed: Option<serde_json::Value> = text.find('{').zip(text.rfind('}')).and_then(|(a, b)| serde_json::from_str(text.get(a..=b)?).ok());
    parsed
        .as_ref()
        .and_then(|v| v["fields"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|f| Some(Said { step: f["step"].as_u64()? as usize, at: f["at"].as_str()?.to_string(), is: f["is"].as_str()?.to_string() }))
        .filter(|s| matches!(s.is.as_str(), "keep" | "fixed" | "drop" | "session") || s.is.starts_with("input:"))
        .collect()
}

/// `graph` as a proposer would have it. A value is fixed only where the walk shows what was sent; only a header is
/// dropped; a step whose page-made values are all gone is a plain step; and a step nothing reads from any more,
/// other than the last, is left out (a cookie it set is the session's).
pub(super) fn applied(graph: &Graph, walked: &Trace, stored: &unbrowse_learn::sandbox::Storage, said: &[Said]) -> Graph {
    let mut g = graph.clone();
    // The caller's values as the route already takes them, by name: a value may be named an input only where the
    // walk sent exactly what one of them was. Nothing new is the caller's on a proposer's word alone.
    let inputs: Vec<(String, String)> = graph
        .steps
        .iter()
        .flat_map(|s| &s.fields)
        .filter_map(|f| match &f.class {
            Class::Input { name, default: Some(value), secret: false, .. } => Some((name.clone(), value.clone())),
            _ => None,
        })
        .collect();
    for s in said {
        let Some(step) = g.steps.get_mut(s.step) else { continue };
        let Some(loc) = step.fields.iter().map(|f| f.loc.clone()).chain(step.page_producers.iter().map(|p| p.loc.clone())).find(|l| place(l) == s.at) else { continue };
        match s.is.as_str() {
            "drop" if matches!(loc, Loc::Header(_)) => {
                step.fields.retain(|f| f.loc != loc);
                step.page_producers.retain(|p| p.loc != loc);
            }
            "fixed" => {
                let known = step.fields.iter().find(|f| f.loc == loc).and_then(|f| if let Class::Unconfirmed { value } = &f.class { Some(value.clone()) } else { None });
                let Some(value) = known.or_else(|| walked_at(walked, step, &loc)) else { continue };
                step.page_producers.retain(|p| p.loc != loc);
                match step.fields.iter_mut().find(|f| f.loc == loc) {
                    Some(f) => f.class = Class::Unconfirmed { value },
                    None => step.fields.push(Field { loc, class: Class::Unconfirmed { value } }),
                }
            }
            // The session's: only a header, and only where the page's own storage holds exactly what the walk sent.
            // It is then sent from the jar by the header's name, as a cookie is.
            "session" => {
                let Loc::Header(name) = &loc else { continue };
                let Some(value) = walked_at(walked, step, &loc) else { continue };
                if stored_as(stored, &value).is_none() {
                    continue;
                }
                let class = Class::Minted { name: name.to_ascii_lowercase() };
                step.page_producers.retain(|p| p.loc != loc);
                match step.fields.iter_mut().find(|f| f.loc == loc) {
                    Some(f) => f.class = class,
                    None => step.fields.push(Field { loc: loc.clone(), class }),
                }
            }
            named if named.starts_with("input:") => {
                let name = &named["input:".len()..];
                let sent = step.fields.iter().find(|f| f.loc == loc).and_then(|f| if let Class::Unconfirmed { value } | Class::Constant { value, .. } = &f.class { Some(value.clone()) } else { None }).or_else(|| walked_at(walked, step, &loc));
                let Some((_, value)) = inputs.iter().find(|(n, v)| n == name && sent.as_ref().is_some_and(|s| s.eq_ignore_ascii_case(v))) else { continue };
                let class = Class::Input { name: name.to_string(), secret: false, default: Some(value.clone()), optional: false };
                step.page_producers.retain(|p| p.loc != loc);
                match step.fields.iter_mut().find(|f| f.loc == loc) {
                    Some(f) => f.class = class,
                    None => step.fields.push(Field { loc, class }),
                }
            }
            _ => {}
        }
    }
    for step in g.steps.iter_mut() {
        let signed = !step.page_producers.is_empty() || step.fields.iter().any(|f| matches!(f.class, Class::Computed | Class::Script { .. }));
        step.page_signed = signed;
        step.needs_browser = signed;
    }
    let Some(target) = g.steps.last().map(|s| s.exchange) else { return g };
    let mut needed = vec![target];
    let mut at = 0;
    while at < needed.len() {
        // A step the page still makes takes the page's own request whole: nothing before it feeds it.
        if let Some(step) = g.steps.iter().find(|s| s.exchange == needed[at]).filter(|s| !s.is_page_signed()) {
            for f in step.fields.iter().filter(|f| !matches!(f.loc, Loc::Cookie(_))) {
                if let Class::Derived { origin } = &f.class {
                    if !needed.contains(&origin.exchange) && g.steps.iter().any(|s| s.exchange == origin.exchange) {
                        needed.push(origin.exchange);
                    }
                }
            }
        }
        at += 1;
    }
    g.steps.retain(|s| needed.contains(&s.exchange));
    // What a kept step read from one now left out: the walked value where the walk shows it (the step is found
    // among the page's calls by its address and its names), else not sent.
    for step in g.steps.iter_mut() {
        let own = step.clone();
        step.fields.retain_mut(|f| match (&f.loc, &f.class) {
            (Loc::Cookie(_), _) => true,
            (loc, Class::Derived { origin }) if !needed.contains(&origin.exchange) => match walked_at(walked, &own, loc) {
                Some(value) if !matches!(loc, Loc::Header(_)) => {
                    f.class = Class::Unconfirmed { value };
                    true
                }
                _ => false,
            },
            _ => true,
        });
    }
    for f in g.steps.iter_mut().flat_map(|s| s.fields.iter_mut()) {
        if let (Loc::Cookie(name), Class::Derived { origin }) = (&f.loc, &f.class) {
            if !needed.contains(&origin.exchange) {
                f.class = Class::Minted { name: name.clone() };
            }
        }
    }
    if !g.steps.iter().any(|s| s.is_page_signed()) {
        g.scripts.clear();
        g.api.clear();
    }
    g.provisional = g.steps.iter().flat_map(|s| &s.fields).any(|f| matches!(f.class, Class::Unconfirmed { .. }));
    g
}

/// `route` with the links a proposer named, when the site bears them out: the route as walked answers, and so does
/// a second `word` in place of each of `asked`, with an answer of its own. The route as it was, otherwise.
/// `propose` is the proposer and `answers` the site, as parameters: a test decides it without either.
pub(super) fn proposed(
    mut route: Route,
    walked: &Trace,
    stored: &unbrowse_learn::sandbox::Storage,
    goal: &str,
    asked: &[String],
    word: &str,
    propose: &mut impl FnMut(&serde_json::Value) -> Option<String>,
    answers: &mut impl FnMut(&Graph, &HashMap<String, String>) -> Option<serde_json::Value>,
) -> Route {
    if route.write || route.socket.is_some() || (route.graph.steps.len() < 2 && !route.graph.steps.iter().any(|s| s.is_page_signed())) {
        return route;
    }
    let ask = serde_json::json!({ "ask": "links", "instruction": LINKS, "chain": chain_of(&route.graph, walked, stored, goal) });
    let Some(said) = propose(&ask).map(|text| said_in(&text)).filter(|s| !s.is_empty()) else { return route };
    let graph = applied(&route.graph, walked, stored, &said);
    // What the proposal hands to the session goes into the jar before the site is asked: the trial sends it from there.
    let handed: Vec<(String, String)> = graph.steps.iter().zip(&route.graph.steps).flat_map(|(new, _)| new.fields.iter().map(move |f| (new, f))).filter_map(|(step, f)| match (&f.loc, &f.class) {
        (Loc::Header(_), Class::Minted { name }) if !route.graph.steps.iter().flat_map(|s| &s.fields).any(|o| o.loc == f.loc && matches!(o.class, Class::Minted { .. })) => walked_at(walked, step, &f.loc).map(|v| (name.clone(), v)),
        _ => None,
    }).collect();
    keep_for_the_session(&graph, &handed);
    if std::env::var_os("UNBROWSE_SIGN_DEBUG").is_some() {
        let count = |is: &str| said.iter().filter(|s| s.is == is).count();
        eprintln!("   [links] proposed: {} fixed, {} dropped, {} kept; the chain would be {} step(s) of {}, {}", count("fixed"), count("drop"), count("keep"), graph.steps.len(), route.graph.steps.len(), if graph.steps.iter().any(|s| s.is_page_signed()) { "the last still the page's to make" } else { "all plain" });
    }
    if graph.steps.iter().any(|s| s.is_page_signed()) && graph.steps.len() >= route.graph.steps.len() {
        eprintln!("   [links] the proposal leaves the chain as long and still the page's to make: not tried");
        return route;
    }
    match borne_out(&graph, &route, asked, word, answers) {
        Ok(()) => {
            eprintln!("   [links] {} step(s) where there were {}, {} value(s) changed as proposed: the site answers both words", graph.steps.len(), route.graph.steps.len(), said.len());
            let plain = !graph.steps.iter().any(|s| s.is_page_signed());
            route.steps = graph.steps.len();
            route.browser_assisted = !plain && route.browser_assisted;
            route.plain_trial = plain.then_some(true).or(route.plain_trial);
            route.graph = graph;
            route
        }
        Err(why) => {
            eprintln!("   [links] the proposal was not kept: {why}");
            route
        }
    }
}

/// Puts the values a proposal handed to the session into the site's jar, by name.
fn keep_for_the_session(graph: &Graph, handed: &[(String, String)]) {
    if handed.is_empty() || cfg!(test) {
        return;
    }
    let Some(name) = unbrowse_learn::client::jar_name(graph) else { return };
    let path = store::jar_path(&name);
    let mut jar: std::collections::BTreeMap<String, String> = store::read_json(&path, &unbrowse_files::JAR);
    if !added_to(&mut jar, handed) {
        return;
    }
    let _ = store::write_json(&path, &unbrowse_files::JAR, &jar);
}

/// Puts each handed value in the jar under its name, where the jar holds nothing by that name. A name the jar
/// already holds is a cookie or a value the site gave the session, and what a page keeps in its storage never
/// takes its place: a page's script cannot rewrite a cookie it is kept from, and it does not do so by this road.
/// Whether anything was added.
fn added_to(jar: &mut std::collections::BTreeMap<String, String>, handed: &[(String, String)]) -> bool {
    let mut added = false;
    for (name, value) in handed {
        if !jar.contains_key(name) {
            jar.insert(name.clone(), value.clone());
            added = true;
        }
    }
    added
}

/// Whether the site bears `graph` out as `route`'s chain: asked as walked it answers, and asked a second `word` in
/// place of each of `asked` it answers with an answer of its own. Why not, otherwise.
fn borne_out(graph: &Graph, route: &Route, asked: &[String], word: &str, answers: &mut impl FnMut(&Graph, &HashMap<String, String>) -> Option<serde_json::Value>) -> Result<(), &'static str> {
    let was: HashMap<String, String> = route.inputs.iter().filter_map(|i| i.default.clone().map(|d| (i.name.clone(), d))).collect();
    let mut moved = was.clone();
    let probed = words_asked(route, asked);
    if probed.is_empty() {
        return Err("no input of the route takes a word to move");
    }
    for i in &probed {
        moved.insert(i.name.clone(), word.to_string());
    }
    let walked_words: Vec<&str> = probed.iter().filter_map(|i| i.default.as_deref()).collect();
    let first = answers(graph, &was).ok_or("the site did not answer it as walked")?;
    let second = answers(graph, &moved).ok_or("the site did not answer it for a second word")?;
    let (a, b) = (said_lines(&first, &walked_words), said_lines(&second, &[word]));
    if b.len() < TOO_LITTLE_TO_TELL || nothing_of_its_own(&b, &a) {
        return Err("its answer to a second word is the first word's");
    }
    Ok(())
}

/// A plain route that does not hear its caller, on a page that does: the page works out what the call sends from
/// what it was asked (the region a city lies in, an id for a name), and no tie between answers carries that. The
/// call is then the page's to make: the route is its last step alone, made by the page opened for the caller's
/// value, and it is kept only if the site, asked that way for a second word, answers with an answer of its own.
/// The route as it was where it already hears, where the page-made call does not either, or where it writes.
pub(super) fn made_by_the_page(mut route: Route, walked: &Trace, asked: &[String], word: &str, answers: &mut impl FnMut(&Graph, &HashMap<String, String>) -> Option<serde_json::Value>) -> Route {
    if route.write || route.socket.is_some() || route.graph.page.is_none() {
        return route;
    }
    // A chain that still needs the page for its last step, behind steps of its own: the page makes that request
    // whole, so nothing before it feeds it, and it is tried alone. A lone step the page already makes is that.
    let needs_the_page = route.graph.steps.iter().any(|s| s.is_page_signed());
    if needs_the_page && route.graph.steps.len() < 2 {
        return route;
    }
    if !needs_the_page {
        match borne_out(&route.graph, &route, asked, word, answers) {
            Err("its answer to a second word is the first word's") => {}
            other => {
                if std::env::var_os("UNBROWSE_SIGN_DEBUG").is_some() {
                    eprintln!("   [links] the plain route, asked {word:?}: {}", other.err().unwrap_or("it hears its caller"));
                }
                return route;
            }
        }
    }
    let mut graph = route.graph.clone();
    let Some(mut target) = graph.steps.pop() else { return route };
    let own = target.clone();
    // Found among the page's calls by its address and its names: what it read from steps now gone goes as walked.
    target.fields.retain_mut(|f| match (&f.loc, &f.class) {
        (Loc::Cookie(_), _) => true,
        (loc, Class::Derived { .. }) => match walked_at(walked, &own, loc) {
            Some(value) if !matches!(loc, Loc::Header(_)) => {
                f.class = Class::Unconfirmed { value };
                true
            }
            _ => false,
        },
        _ => true,
    });
    target.page_signed = true;
    target.needs_browser = true;
    graph.steps = vec![target];
    match borne_out(&graph, &route, asked, word, answers) {
        Ok(()) => {
            eprintln!("   [links] made by the page alone, the call answers {word:?} with an answer of its own: the call is the page's to make");
            route.steps = 1;
            route.plain_trial = Some(false);
            route.graph = graph;
            route
        }
        Err(why) => {
            eprintln!("   [links] tried as the page's own call, alone: {why}");
            route
        }
    }
}

/// `proposed`, with the configured proposer and the site. The route as it was when no proposer is configured.
pub(super) fn with_proposed_links(route: Route, walked: &Trace, url: &str, goal: &str) -> Route {
    let Some(command) = std::env::var("UNBROWSE_PROPOSE_PROGRAM").ok().filter(|c| !c.trim().is_empty()) else { return route };
    let asked = asked_values(url, &path_inputs(url, goal, walked).0);
    let Some(word) = route.heard.said_back.clone().or_else(|| trial::proposed_word(url, goal, &asked, &[], &unbrowse_learn::provenance::session_values(walked))) else { return route };
    let mut propose = |ask: &serde_json::Value| unbrowse_learn::generated::run_agent(&command, &ask.to_string());
    // The site, asked as a call asks it: plain where the chain is plain, through the node's browser where a step is
    // still the page's. Under a name of its own, so nothing a trial does is kept against the route.
    let trial_of = route.clone();
    let mut answers = |g: &Graph, i: &HashMap<String, String>| {
        if !g.steps.iter().any(|s| s.is_page_signed()) {
            return trial::asks_the_site(g, i);
        }
        let mut tried = trial_of.clone();
        tried.id = format!("trial-{}", trial_of.id);
        tried.steps = g.steps.len();
        tried.graph = g.clone();
        let called = crate::run::call_watched(tried, &crate::vault::Filled { values: i.clone(), secrets: Vec::new(), held: Vec::new() }, "the node", None, &["*".to_string()], None).ok()?;
        called.data.filter(|_| called.ok)
    };
    let id = route.id.clone();
    let before = (route.graph.steps.len(), route.graph.steps.iter().any(|s| s.is_page_signed()));
    let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    let stored: unbrowse_learn::sandbox::Storage = store::read_json(&unbrowse_learn::client::storage_path(&store::jars_dir(), &host), &unbrowse_files::JAR);
    let route = proposed(route, walked, &stored, goal, &asked, &word, &mut propose, &mut answers);
    // A route no second word has yet been heard by is asked; one that already said a second word back is not.
    let route = if route.heard.said_back.is_none() { made_by_the_page(route, walked, &asked, &word, &mut answers) } else { route };
    if (route.graph.steps.len(), route.graph.steps.iter().any(|s| s.is_page_signed())) != before && route.id == id {
        let _ = store::save_route(&route);
    }
    route
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chain() -> Graph {
        serde_json::from_value(serde_json::json!({
            "provisional": false,
            "scripts": [{ "url": "https://www.stay.example/app.js", "body": "h['traceparent']=id()" }],
            "steps": [
                { "exchange": 0, "method": "GET", "status": 200, "url": "https://www.stay.example/search?dest={dest}", "needs_browser": false,
                  "fields": [{ "loc": { "in": "query", "key": "dest" }, "class": "input", "name": "dest", "secret": false, "default": "paris" }] },
                { "exchange": 1, "method": "POST", "status": 200, "url": "https://ads.example/deliver", "needs_browser": false, "fields": [] },
                { "exchange": 2, "method": "POST", "status": 200, "url": "https://www.stay.example/query/{path[1]}", "needs_browser": true, "page_signed": true,
                  "page_producers": [{ "loc": { "in": "header", "key": "traceparent" }, "producer": { "script": "https://www.stay.example/app.js", "at": 1 } }],
                  "body": { "kind": "json", "template": { "distance": null, "dest": null }, "types": { "/distance": "number", "/dest": "string" } },
                  "fields": [
                    { "loc": { "in": "path", "key": 1 }, "class": "derived", "origin": { "exchange": 0, "url": "https://www.stay.example/search", "at": { "from": "json", "pointer": "/props/signature" } } },
                    { "loc": { "in": "json", "key": "/dest" }, "class": "input", "name": "dest", "secret": false, "default": "paris" },
                    { "loc": { "in": "json", "key": "/distance" }, "class": "derived", "origin": { "exchange": 1, "url": "https://ads.example/deliver", "at": { "from": "json", "pointer": "/d" } } }
                  ] }
            ]
        }))
        .unwrap()
    }

    fn walk() -> Trace {
        let ex = |method: &str, url: &str, sent: Option<&str>, headers: &[(&str, &str)]| Exchange {
            method: method.into(),
            url: url::Url::parse(url).unwrap(),
            request_headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            request_body: sent.map(String::from),
            status: 200,
            response_headers: Vec::new(),
            response_body: Some("{}".into()),
            response_mime: "application/json".into(),
            resource_type: Some("XHR".into()),
            main_frame: Some(true),
        };
        Trace { exchanges: vec![ex("POST", "https://www.stay.example/query/abc123", Some(r#"{"distance":50,"dest":"paris"}"#), &[("traceparent", "00-aa-bb-01")])], inputs: Vec::new() }
    }

    /// What a page keeps in its storage never replaces what the jar already holds under a name: a cookie of that
    /// name stays as the site set it.
    #[test]
    fn a_stored_value_never_takes_the_place_of_what_the_jar_holds() {
        let mut jar = std::collections::BTreeMap::from([("sid".to_string(), "the-sites-own".to_string())]);
        assert!(added_to(&mut jar, &[("sid".into(), "from-storage".into()), ("x-visitor".into(), "v-1".into())]));
        assert_eq!(jar["sid"], "the-sites-own");
        assert_eq!(jar["x-visitor"], "v-1");
        assert!(!added_to(&mut jar, &[("sid".into(), "again".into())]));
    }

    /// A value the site gave the session to hand back (a token an earlier answer delivered, sent on in the call)
    /// is told to a proposer by its shape and never shown; a value the session does not hold is shown as it is.
    #[test]
    fn a_proposer_is_shown_the_shape_of_what_the_session_holds_never_the_value() {
        let token = "tok9f3aQ77zLm21xP";
        let ex = |method: &str, url: &str, sent: Option<&str>, answer: &str| Exchange {
            method: method.into(),
            url: url::Url::parse(url).unwrap(),
            request_headers: Vec::new(),
            request_body: sent.map(String::from),
            status: 200,
            response_headers: Vec::new(),
            response_body: Some(answer.into()),
            response_mime: "application/json".into(),
            resource_type: Some("XHR".into()),
            main_frame: Some(true),
        };
        let walked = Trace {
            exchanges: vec![
                ex("GET", "https://www.stay.example/search?dest=paris", None, &format!(r#"{{"props":{{"signature":"{token}"}}}}"#)),
                ex("POST", &format!("https://www.stay.example/query/{token}"), Some(r#"{"distance":50,"dest":"paris"}"#), r#"{"hotels":[]}"#),
            ],
            inputs: Vec::new(),
        };
        let shown = chain_of(&chain(), &walked, &Default::default(), "search stays").to_string();
        assert!(!shown.contains(token), "{shown}");
        assert!(shown.contains("{session} (17 characters, letters and digits)"), "{shown}");
        assert!(shown.contains(r#""value":"50""#), "a value the session does not hold is shown: {shown}");
        assert_eq!(shape_of("0123456789"), "{session} (10 characters, digits)");

        // A piece of the call's own address the page's script wrote there is no template hole: it is the session's
        // all the same, and so is one the page keeps in its storage.
        let kept = "st0red-Key-77aQ9zLm";
        let mut literal = chain();
        let last_of = |g: &mut Graph| g.steps.len() - 1;
        let n = last_of(&mut literal);
        literal.steps[n].url = format!("https://www.stay.example/query/{token}/{kept}?dest=paris");
        literal.steps[n].fields.retain(|f| !matches!(f.loc, Loc::Path(_)));
        let mut stored = unbrowse_learn::sandbox::Storage::default();
        stored.local.insert("auth".into(), format!("\"{kept}\""));
        let shown = chain_of(&literal, &walked, &stored, "search stays").to_string();
        assert!(!shown.contains(token) && !shown.contains(kept), "{shown}");
        assert!(shown.contains("/query/{session}/{session}"), "{shown}");

        // The name the page keeps it under is told only when it is a name: a token kept under itself is not.
        let mut under_itself = unbrowse_learn::sandbox::Storage::default();
        under_itself.local.insert(kept.into(), kept.into());
        under_itself.session.insert("visitor".into(), "v-55aa66bb77cc".into());
        let mut sends = chain();
        let n2 = sends.steps.len() - 1;
        sends.steps[n2].fields.push(unbrowse_learn::graph::Field { loc: Loc::Header("x-auth".into()), class: Class::Unconfirmed { value: kept.into() } });
        sends.steps[n2].fields.push(unbrowse_learn::graph::Field { loc: Loc::Header("x-visit".into()), class: Class::Unconfirmed { value: "v-55aa66bb77cc".into() } });
        let shown = chain_of(&sends, &walked, &under_itself, "search stays").to_string();
        assert!(!shown.contains(kept) && shown.contains(r#""page_keeps_it_as":"{session}""#) && shown.contains(r#""page_keeps_it_as":"visitor""#), "{shown}");

        // Carried inside a longer piece, or written over twice, it is the session's still.
        literal.steps[n].url = format!("https://www.stay.example/query/v2.{kept}.sig/{}", token.replace('9', "%2539"));
        let shown = chain_of(&literal, &walked, &stored, "search stays").to_string();
        assert!(!shown.contains(kept) && !shown.contains("%2539") && shown.contains("/query/{session}/{session}"), "{shown}");
    }

    /// The walk that exposed it: a hotel search tied by one walk to an advert service that answered with a number the
    /// search also sends, and to a tracing header the page writes. A proposer reads the chain and says the number is
    /// fixed and the header is not needed; applied, the advert step is gone, the step is plain, and the operation's
    /// signature is still read from the page. The site's two answers decide whether it is kept.
    #[test]
    fn a_proposed_chain_is_kept_only_when_the_site_answers_both_words() {
        let route = || {
            let mut r = Route::from_graph("r".into(), "search stays".into(), "https://www.stay.example/search?dest=paris".into(), chain()).unwrap();
            // Sent by the page as it loaded: a read, as the walked route is.
            r.write = false;
            r.inputs = vec![store::RouteInput { name: "dest".into(), secret: false, default: Some("paris".into()), file: false, optional: false, options: Vec::new() }];
            r
        };
        let rows = chain_of(&chain(), &walk(), &Default::default(), "search stays");
        assert_eq!(rows["steps"][1]["site"], "another site");
        let listed: Vec<String> = rows["steps"][2]["values"].as_array().unwrap().iter().map(|v| format!("{} {}", v["at"].as_str().unwrap(), v["now"].as_str().unwrap())).collect();
        assert_eq!(listed, ["path:1 from_step", "json:/distance from_step", "header:traceparent page"]);
        assert_eq!(rows["steps"][2]["values"][1]["value"], "50");

        let said = r#"Here: {"fields":[{"step":2,"at":"json:/distance","is":"fixed"},{"step":2,"at":"header:traceparent","is":"drop"},{"step":2,"at":"path:1","is":"keep"},{"step":9,"at":"x","is":"drop"},{"step":2,"at":"json:/dest","is":"delete"}]}"#;
        let g = applied(&chain(), &walk(), &Default::default(), &said_in(said));
        assert_eq!(g.steps.iter().map(|s| s.exchange).collect::<Vec<_>>(), [0, 2]);
        let target = g.steps.last().unwrap();
        assert!(!target.is_page_signed() && g.scripts.is_empty());
        assert!(target.fields.iter().any(|f| f.loc == Loc::Json("/distance".into()) && f.class == Class::Unconfirmed { value: "50".into() }));
        assert!(target.fields.iter().any(|f| f.loc == Loc::Path(1) && matches!(f.class, Class::Derived { .. })));

        // A value the walk sent that is exactly the caller's is named an input; one that is not stays as it was.
        let named = applied(&chain(), &walk(), &Default::default(), &said_in(r#"{"fields":[{"step":2,"at":"json:/distance","is":"input:dest"},{"step":2,"at":"header:traceparent","is":"input:dest"}]}"#));
        assert!(named.steps.last().unwrap().fields.iter().any(|f| f.loc == Loc::Json("/distance".into()) && !matches!(f.class, Class::Input { .. })), "50 is not paris");
        let mut same = walk();
        same.exchanges[0].request_headers = vec![("x-city".into(), "Paris".into())];
        let mut with_header = chain();
        with_header.steps[2].fields.push(Field { loc: Loc::Header("x-city".into()), class: Class::Unconfirmed { value: "Paris".into() } });
        let named = applied(&with_header, &same, &Default::default(), &said_in(r#"{"fields":[{"step":2,"at":"header:x-city","is":"input:dest"}]}"#));
        assert!(named.steps.last().unwrap().fields.iter().any(|f| f.loc == Loc::Header("x-city".into()) && matches!(&f.class, Class::Input { name, .. } if name == "dest")));

        // A header the page keeps in its storage is the session's; one it does not keep is not, whatever is said.
        let mut kept = unbrowse_learn::sandbox::Storage::default();
        kept.local.insert("visitor".into(), "\"00-aa-bb-01\"".into());
        let session = r#"{"fields":[{"step":2,"at":"header:traceparent","is":"session"}]}"#;
        let rows = chain_of(&chain(), &walk(), &kept, "search stays");
        assert_eq!(rows["steps"][2]["values"][2]["page_keeps_it_as"], "visitor");
        let g2 = applied(&chain(), &walk(), &kept, &said_in(session));
        assert!(g2.steps.last().unwrap().fields.iter().any(|f| f.class == Class::Minted { name: "traceparent".into() }) && !g2.steps.last().unwrap().is_page_signed());
        assert!(applied(&chain(), &walk(), &Default::default(), &said_in(session)).steps.last().unwrap().is_page_signed());

        let hotels = |city: &str| Some(serde_json::json!({ "hotels": (0..12).map(|n| format!("{city} house number {n}")).collect::<Vec<_>>() }));
        let asked = vec!["paris".to_string()];
        let mut propose = |_: &serde_json::Value| Some(said.to_string());
        let mut hears = |_: &Graph, i: &HashMap<String, String>| hotels(if i["dest"] == "paris" { "riverside" } else { "harbour" });
        let kept = proposed(route(), &walk(), &Default::default(), "search stays", &asked, "tokyo", &mut propose, &mut hears);
        assert_eq!((kept.graph.steps.len(), kept.steps, kept.plain_trial), (2, 2, Some(true)));
        let mut deaf = |_: &Graph, _: &HashMap<String, String>| hotels("riverside");
        assert_eq!(proposed(route(), &walk(), &Default::default(), "search stays", &asked, "tokyo", &mut propose, &mut deaf).graph.steps.len(), 3, "the same answer for both words");
        let mut refuses = |_: &Graph, _: &HashMap<String, String>| None;
        assert_eq!(proposed(route(), &walk(), &Default::default(), "search stays", &asked, "tokyo", &mut propose, &mut refuses).graph.steps.len(), 3);
        // A plain chain deaf to its caller, on a page that hears: the last step alone, made by the page.
        let mut plain = route();
        plain.graph = g.clone();
        plain.graph.page = Some("https://www.stay.example/search?dest={dest}".into());
        let mut by_page = |g: &Graph, i: &HashMap<String, String>| hotels(if g.steps.iter().any(|s| s.is_page_signed()) && i["dest"] != "paris" { "harbour" } else { "riverside" });
        let made = made_by_the_page(plain.clone(), &walk(), &asked, "tokyo", &mut by_page);
        assert!(made.graph.steps.len() == 1 && made.graph.steps[0].is_page_signed());
        assert!(made.graph.steps[0].fields.iter().any(|f| f.loc == Loc::Path(1) && f.class == Class::Unconfirmed { value: "abc123".into() }));
        assert_eq!(made_by_the_page(plain.clone(), &walk(), &asked, "tokyo", &mut hears).graph.steps.len(), 2, "it hears already");
        assert_eq!(made_by_the_page(plain, &walk(), &asked, "tokyo", &mut deaf).graph.steps.len(), 2, "the page's own call is deaf too");
        // A chain whose last step is still the page's, behind steps of its own: that step alone, made by the page.
        let mut chained = route();
        chained.graph.page = Some("https://www.stay.example/search?dest={dest}".into());
        let alone = made_by_the_page(chained, &walk(), &asked, "tokyo", &mut by_page);
        assert!(alone.graph.steps.len() == 1 && alone.graph.steps[0].is_page_signed() && alone.steps == 1);
        let mut silent = |_: &serde_json::Value| None;
        assert_eq!(proposed(route(), &walk(), &Default::default(), "search stays", &asked, "tokyo", &mut silent, &mut hears).graph.steps.len(), 3, "no proposer, no change");
    }
}
