//! A site's graph, as a proposer reads it: every layer of two walks of one page, each node with its context.
//!
//! A walk is a sample of a site. Two walks of one page, for two values, are an experiment, and what a proposer needs
//! to decide anything about the site is both of them laid out as one graph: the page, the calls it made, what each
//! answered, what the session held, and what the experiment already settled. The engine writes down what it can
//! measure (what differs, where a value was seen before it was sent, whether that holds on the other walk); the
//! proposer is left what cannot be measured from traffic alone (which answer is the one a person came for, what a
//! value means). Nothing here holds a cookie's value or a header's: a session is named, never shown.

use super::*;
use serde_json::{json, Value};

/// How much of a value a proposer is shown.
const SHOWN: usize = 80;

fn shown(text: &str) -> String {
    let flat: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if flat.chars().count() > SHOWN { format!("{}…", flat.chars().take(SHOWN).collect::<String>()) } else { flat }
}

/// A request's parts, each with where it sits: query, path piece, body leaf, form field.
pub(super) fn parts(e: &Exchange) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = e.url.query_pairs().map(|(k, v)| (format!("query {k}"), v.into_owned())).collect();
    out.extend(e.url.path_segments().into_iter().flatten().enumerate().map(|(n, p)| (format!("path {n}"), percent_encoding::percent_decode_str(p).decode_utf8_lossy().into_owned())));
    if let Some(body) = e.request_body.as_deref() {
        match serde_json::from_str::<Value>(body) {
            Ok(v) => out.extend(unbrowse_learn::slots::json_leaves(&v).into_iter().map(|(k, v)| (format!("body {k}"), v))),
            Err(_) => out.extend(url::form_urlencoded::parse(body.as_bytes()).map(|(k, v)| (format!("form {k}"), v.into_owned()))),
        }
    }
    out
}

/// What a call answered, as data: its own JSON, or the state a page embeds.
fn data_of(e: &Exchange) -> Option<Value> {
    e.json_body()
}

/// Whether `leaf` is `value` as an answer would hold it: the same text, or the same number written to another
/// precision (`48.864062012071955` sent, `48.8640620120720` answered).
fn is_value(leaf: &str, value: &str) -> bool {
    if leaf == value {
        return true;
    }
    match (leaf.parse::<f64>(), value.parse::<f64>()) {
        (Ok(a), Ok(b)) => value.contains('.') && (a - b).abs() <= 1e-6 * b.abs().max(1.0),
        _ => false,
    }
}

/// Where `value` was seen in an answer before call `before` was sent: the call and the pointer, nearest first.
fn seen_before(trace: &Trace, before: usize, value: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    if value.chars().count() < 4 {
        return out;
    }
    for (n, e) in trace.exchanges[..before].iter().enumerate().rev() {
        let Some(v) = data_of(e) else { continue };
        if let Some((pointer, _)) = unbrowse_learn::slots::json_leaves(&v).into_iter().find(|(_, leaf)| is_value(leaf, value)) {
            out.push((n, pointer));
            if out.len() >= 3 {
                break;
            }
        }
    }
    out
}

fn place_of(e: &Exchange) -> String {
    format!("{} {}{}", e.method, e.url.host_str().unwrap_or_default(), e.url.path())
}

/// One walk's layer of the graph. `other` is the other walk of the page and what each was asked.
fn walk_layer(tag: &str, url: &str, trace: &Trace, asked: &[String], other: &Trace, other_asked: &[String]) -> Value {
    let host = url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_default();
    let view = view_of(tag, url, &walked_site(&trace.exchanges, &host), trace, 0);
    let says = |v: &Value| -> usize {
        let lines = said_lines(v, &[]);
        asked.iter().map(|a| a.to_lowercase()).map(|a| lines.iter().filter(|l| l.contains(&a)).count()).max().unwrap_or(0)
    };
    let page = trace.exchanges.iter().rev().find(|e| e.is_main_document() && (200..300).contains(&e.status));
    let page_text = page.and_then(|e| e.response_body.as_deref().map(|b| unbrowse_learn::page::read(b, &e.url)));
    let calls: Vec<Value> = view
        .candidates
        .iter()
        .map(|c| {
            let e = &trace.exchanges[c.index];
            let answer = data_of(e);
            let fields: Vec<String> = answer.as_ref().map(|v| unbrowse_learn::fields::paths(v).into_iter().map(|f| f.path).take(14).collect()).unwrap_or_default();
            let sends: Vec<Value> = parts(e)
                .into_iter()
                .filter(|(_, v)| !v.is_empty())
                .take(24)
                .map(|(at, v)| {
                    let relation = if asked.iter().any(|a| a.eq_ignore_ascii_case(&v)) {
                        "the asked value"
                    } else if asked.iter().any(|a| a.chars().count() >= 2 && v.to_lowercase().contains(&a.to_lowercase())) {
                        "holds the asked value"
                    } else {
                        ""
                    };
                    let mut part = json!({ "at": at, "value": shown(&v) });
                    if !relation.is_empty() {
                        part["is"] = json!(relation);
                    }
                    part
                })
                .collect();
            json!({
                "id": format!("{tag}:{}", c.index),
                "call": place_of(e),
                "is_the_page": c.page,
                "sends": sends,
                "answer": { "status": e.status, "bytes": c.bytes, "shape": c.shape, "fields": fields, "lines_saying_the_asked_value": answer.as_ref().map(says).unwrap_or(0) },
                "on_the_other_walk": format!("{:?}", experiment::told(trace, c.index, asked, other, other_asked)).to_lowercase(),
            })
        })
        .collect();
    // The session, by name: where each cookie the walk sent was set, and whether the other walk sent another value.
    let sent_cookies = |t: &Trace| -> std::collections::BTreeMap<String, String> { t.exchanges.iter().flat_map(|e| e.cookies()).collect() };
    let (mine, theirs) = (sent_cookies(trace), sent_cookies(other));
    let session: Vec<Value> = mine
        .iter()
        .take(40)
        .map(|(name, value)| {
            let set_by = trace.exchanges.iter().find(|e| e.response_headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("set-cookie") && v.starts_with(&format!("{name}="))));
            json!({ "cookie": name, "set_by": set_by.map(place_of).unwrap_or_else(|| "before the walk, or by the page's code".into()), "differs_on_the_other_walk": theirs.get(name).is_some_and(|v| v != value) })
        })
        .collect();
    json!({
        "walk": tag,
        "asked": asked,
        "page": {
            "address": url,
            "status": page.map(|e| e.status),
            "lines_saying_the_asked_value": page_text.as_ref().map(says).unwrap_or(0),
            "offers": trial::another_word(trace, url, asked),
        },
        "calls": calls,
        "session": session,
    })
}

/// The graph of one page walked for two values, with the engine's draft and what the experiment settled about the
/// drafted call: each part of its request that differs between the walks, what the draft made of it, and, where the
/// value was seen in an earlier answer on both walks at the same place, that place.
pub(super) fn of_two_walks(goal: &str, first: (&str, &Trace), second: (&str, &Trace)) -> Value {
    let (asked, other_asked) = experiment::asked_apart(first.0, second.0);
    let layers = [walk_layer("a", first.0, first.1, &asked, second.1, &other_asked), walk_layer("b", second.0, second.1, &other_asked, first.1, &asked)];
    let draft = corpus::read(first.0, goal, first.1.clone(), &[], None);
    let at = |t: &Trace| t.exchanges.iter().rposition(|e| place_of(e).eq_ignore_ascii_case(&draft.call));
    let mut settled = Vec::new();
    if let (Some(i), Some(j)) = (at(first.1), at(second.1)) {
        let (pa, pb) = (parts(&first.1.exchanges[i]), parts(&second.1.exchanges[j]));
        for (key, va) in &pa {
            let Some((_, vb)) = pb.iter().find(|(k, _)| k == key) else { continue };
            if va == vb || va.is_empty() || asked.iter().any(|a| a.eq_ignore_ascii_case(va)) {
                continue;
            }
            // Seen before it was sent, at the same place, on both walks: the experiment's own proof of an edge.
            let from = seen_before(first.1, i, va).into_iter().find_map(|(n, pointer)| {
                let there = place_of(&first.1.exchanges[n]);
                let on_other = second.1.exchanges[..j].iter().rev().filter(|e| place_of(e) == there).filter_map(data_of).any(|v| v.pointer(&pointer).is_some_and(|leaf| is_value(leaf.to_string().trim_matches('"'), vb)));
                on_other.then(|| json!({ "call": there, "pointer": pointer }))
            });
            settled.push(json!({ "at": key, "on_a": shown(va), "on_b": shown(vb), "comes_from": from }));
        }
    }
    json!({
        "goal": goal,
        "walks": layers,
        "draft": { "answer": draft.call, "picked_by": draft.by, "inputs": draft.inputs, "nothing_kept_because": draft.none },
        "differs_between_the_walks_in_the_drafted_call": settled,
    })
}

/// Writes each site's graph beside its walks: `UNBROWSE_CORPUS=<folder> UNBROWSE_GRAPH_SITES=a.com,b.com`.
#[test]
fn the_graph_of_a_site_walked_twice() {
    let (Some(corpus), Ok(sites)) = (std::env::var_os("UNBROWSE_CORPUS").map(std::path::PathBuf::from), std::env::var("UNBROWSE_GRAPH_SITES")) else { return };
    store::scratch_home("sitegraph");
    let mut by_site: std::collections::BTreeMap<String, Vec<(String, String, Trace)>> = Default::default();
    let mut dirs: Vec<std::path::PathBuf> = std::fs::read_dir(&corpus).expect("the corpus folder").flatten().map(|f| f.path()).filter(|p| p.join("case.json").exists()).collect();
    dirs.sort_by_key(|d| std::fs::metadata(d.join("case.json")).and_then(|m| m.modified()).ok());
    for dir in dirs {
        let Ok(case) = std::fs::read_to_string(dir.join("case.json")).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string())) else { continue };
        let said = |key: &str| case.get(key).and_then(|v| v.as_str()).unwrap_or_default().to_string();
        if !sites.split(',').any(|s| s.trim() == said("site")) {
            continue;
        }
        let Some(capture) = std::fs::read_dir(&dir).ok().and_then(|d| d.flatten().map(|f| f.path()).find(|p| p.extension().is_some_and(|x| x == "jsonl"))) else { continue };
        let Some(trace) = capture.file_stem().and_then(|s| s.to_str()).and_then(|s| trace_from_walk(&dir, s)) else { continue };
        by_site.entry(said("site")).or_default().push((said("url"), said("goal"), trace));
    }
    for (site, walks) in &by_site {
        let [(url, goal, first), (other_url, _, second)] = &walks[..] else { continue };
        let graph = of_two_walks(goal, (url, first), (other_url, second));
        let out = corpus.join(format!("{site}.graph.json"));
        std::fs::write(&out, serde_json::to_string_pretty(&graph).expect("a graph is JSON")).expect("the corpus takes its graphs");
        println!("{site}: {} bytes, {} differing parts, {} with a source on both walks", std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0), graph["differs_between_the_walks_in_the_drafted_call"].as_array().map_or(0, Vec::len), graph["differs_between_the_walks_in_the_drafted_call"].as_array().map_or(0, |a| a.iter().filter(|p| !p["comes_from"].is_null()).count()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A number is the same value at another precision; a word is itself.
    #[test]
    fn a_value_is_found_again_as_an_answer_writes_it() {
        assert!(is_value("48.8640620120720", "48.864062012071955"));
        assert!(!is_value("48.9", "48.864062012071955"));
        assert!(is_value("paris", "paris") && !is_value("Paris", "paris"));
        assert!(!is_value("2", "20"));
    }
}
