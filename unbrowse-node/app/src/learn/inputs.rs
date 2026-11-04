//! What a page takes: the values its address carries (query and path), what it is about, and the other pages of
//! the same kind a route learned on one of them answers.

use unbrowse_learn::trace::{Exchange, Input, Trace};
use unbrowse_learn::identity::site_of;

use crate::store;

use super::*;

/// The values the owner asked the page for: the walked URL's query (`?q=rust` makes `q` an input), plus any the
/// owner names. Everything else the call sends is traced to its source, or kept as a constant.
pub fn walk_inputs(url: &str, extra: &[(String, String)]) -> Vec<Input> {
    let mut out: Vec<Input> = url::Url::parse(url)
        .map(|u| u.query_pairs().filter(|(k, v)| !k.is_empty() && v.len() >= 2).map(|(k, v)| Input::new(&k, &v)).collect())
        .unwrap_or_default();
    for (k, v) in extra {
        if !k.trim().is_empty() && !v.is_empty() && !out.iter().any(|i| i.name == *k) {
            out.push(Input::new(k.trim(), v));
        }
    }
    out
}

/// The caller's values that live in the URL's path rather than its query (`/search/iphone%2015/` searches for
/// "iphone 15"). Clef, the decision model, judges each piece when a key is configured; otherwise the walk does: the
/// page hands a value it was asked for on to its own calls as a value (`?query=iphone 15`, `{"keyword":"ipad"}`),
/// where the site's own route words stay route words, and a piece with a space in it is never a route word. Either
/// way, a piece the page hands on to a call whose answer says it back is the caller's (`said_back`). Each is named for
/// the path word before it, or for its place when that word is a caller's value too.
pub fn path_inputs(url: &str, goal: &str, trace: &Trace) -> (Vec<(String, String)>, &'static str) {
    let Ok(u) = url::Url::parse(url) else { return (Vec::new(), "the rule") };
    let segs: Vec<String> = u
        .path_segments()
        .map(|s| s.map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy().into_owned()).collect())
        .unwrap_or_default();
    let pieces: Vec<(usize, &String)> = segs.iter().enumerate().filter(|(_, s)| s.len() >= 2).collect();
    let site = u.host_str().map(site_of).unwrap_or_default();
    let address = page_address(url).unwrap_or_default();
    // The calls that answer the page with data: an ack (`{}`), a beacon or a call reporting the page itself (its
    // address, and what the address holds, carried along) isn't the page asking its backend for what it was asked.
    let answering: Vec<&Exchange> =
        trace.exchanges.iter().filter(|e| is_candidate(e, &site) && !reports_the_page(&e.url, e.request_body.as_deref(), &address)).collect();
    let said = said_back(&segs, &answering);
    let named = |at: &std::collections::BTreeSet<usize>| -> Vec<(String, String)> {
        at.iter()
            .map(|&i| {
                let name = match i.checked_sub(1).filter(|j| !at.contains(j)).map(|j| segs[j].to_lowercase()) {
                    Some(prev) if !prev.is_empty() && prev.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') => prev.replace('-', "_"),
                    _ => format!("part{i}"),
                };
                (name, segs[i].clone())
            })
            .collect()
    };
    if let Some(judge) = clef() {
        let texts: Vec<String> = pieces.iter().map(|(_, s)| s.to_string()).collect();
        if let Some(scores) = judge.ask_inputs(goal, url, &texts) {
            let mut at: std::collections::BTreeSet<usize> = pieces.iter().zip(scores).filter(|(_, p)| *p >= 0.7).map(|((i, _), _)| *i).collect();
            at.extend(&said);
            return (named(&at), "the decision model");
        }
    }
    let handed_on = |piece: &str| {
        answering.iter().any(|e| {
            unbrowse_learn::slots::slots(e)
                .iter()
                .any(|s| !matches!(s.loc, unbrowse_learn::Loc::Path(_) | unbrowse_learn::Loc::Header(_)) && s.value.eq_ignore_ascii_case(piece))
        })
    };
    let mut at: std::collections::BTreeSet<usize> = pieces.iter().filter(|(_, s)| s.contains(' ') || handed_on(s)).map(|(i, _)| *i).collect();
    at.extend(&said);
    // A goal for one thing, on a page that names it under a collection (`/prices/bitcoin`), is asked of every page
    // of the collection: the thing is an input, and a call that reads it from the page (`BTCUSD` in the bitcoin
    // page) reads it from each page in its place. A call that never depends on it ignores it.
    // Only for a page people read: an address that answers with data itself is the call, and its pieces are inputs
    // only where its answer says them back.
    let a_page = trace.exchanges.iter().any(|e| e.url.path() == u.path() && e.url.host_str() == u.host_str() && e.response_mime.contains("html"));
    if a_page && wants_one(goal) && segs.iter().filter(|s| !s.is_empty()).count() >= 2 {
        if let Some((i, _)) = segs.iter().enumerate().rev().find(|(_, s)| !s.is_empty()) {
            at.insert(i);
        }
    }
    (named(&at), "the rule")
}

/// What a page names as its subject, for a goal for one thing (`learn::named_things`): checked against an answer
/// before a route learned on another page of the collection answers this one.
pub fn subject_of(page: &str, goal: &str) -> Vec<String> {
    named_things(page, goal).0
}

/// Whether a call's data names any of `subject`, at the start of a word.
pub fn data_names(data: &serde_json::Value, subject: &[String]) -> bool {
    let text = data.to_string().to_lowercase();
    subject.iter().any(|t| names_it(&text, t))
}

/// The pieces of a page's path that a call answering it carries, in any place, and whose answer says back as one of
/// its own values: what the page is about (a package, a repository's owner and name), which the next page of the
/// same kind asks about in its place. A site's own route words (`repos`, `downloads`, `api`) are carried too, but an
/// answer never says them back. A value said back whole may span pieces (`@scope/name`, `owner/repo`), and a piece may
/// join values said back one by one (`2024-01-01:2024-06-30`).
pub(super) fn said_back(segs: &[String], answering: &[&Exchange]) -> std::collections::BTreeSet<usize> {
    let mut out = std::collections::BTreeSet::new();
    for e in answering {
        let Some(answer) = e.json_body() else { continue };
        let leaves: Vec<String> = unbrowse_learn::slots::json_leaves(&answer).into_iter().map(|(_, v)| v.to_lowercase()).filter(|v| v.len() >= 2).collect();
        if leaves.is_empty() {
            continue;
        }
        let sent: Vec<String> = unbrowse_learn::slots::slots(e).into_iter().filter(|s| !matches!(s.loc, unbrowse_learn::Loc::Header(_) | unbrowse_learn::Loc::Cookie(_))).map(|s| s.value.to_lowercase()).collect();
        let carried = |v: &str| sent.iter().any(|s| s == v || s.split('/').any(|p| p == v));
        let is_leaf = |v: &str| leaves.iter().any(|l| l == v);
        for (i, seg) in segs.iter().enumerate() {
            let piece = seg.to_lowercase();
            if piece.len() < 2 || !carried(&piece) {
                continue;
            }
            let whole = is_leaf(&piece);
            let joined = piece.contains([':', ',']) && piece.split([':', ',']).all(|p| p.len() >= 2 && is_leaf(p));
            let spans = (0..=i).any(|a| (i..segs.len()).any(|b| b > a && is_leaf(&segs[a..=b].join("/").to_lowercase())));
            if whole || joined || spans {
                out.insert(i);
            }
        }
    }
    out
}

/// The pages of `url`'s site where `goal` was learned before, other than `url` itself.
pub(super) fn pages_learned_for(url: &str, goal: &str) -> Vec<String> {
    let said = crate::api::goal_words(goal);
    let site = url::Url::parse(url).ok().and_then(|u| u.host_str().map(site_of));
    store::load_routes()
        .into_iter()
        .filter(|r| !said.is_empty() && crate::api::goal_words(&r.what) == said && r.root != url)
        .filter(|r| url::Url::parse(&r.root).ok().and_then(|u| u.host_str().map(site_of)) == site)
        .map(|r| r.root)
        .collect()
}

/// The pieces of `url`'s path that are the caller's: those `found` holds, and those where the page differs from
/// `others`, pages on its host with as many pieces where the same goal was learned before. Two pages that do one goal
/// differ just where they were asked for different things (the item, its name) and agree on the site's own route
/// words. Each is named for the route word before it, or for its place when an input stands there.
pub fn with_other_pages(url: &str, found: Vec<(String, String)>, others: &[String]) -> Vec<(String, String)> {
    let Ok(u) = url::Url::parse(url) else { return found };
    let pieces = |u: &url::Url| -> Vec<String> {
        u.path_segments().map(|s| s.map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy().into_owned()).collect()).unwrap_or_default()
    };
    let segs = pieces(&u);
    let mut differ = std::collections::BTreeSet::new();
    for other in others.iter().filter_map(|o| url::Url::parse(o).ok()).filter(|o| o.host_str() == u.host_str()) {
        let theirs = pieces(&other);
        if theirs.len() == segs.len() {
            differ.extend((0..segs.len()).filter(|&i| segs[i].len() >= 2 && segs[i] != theirs[i]));
        }
    }
    let mut at: std::collections::BTreeSet<usize> = (0..segs.len()).filter(|&i| found.iter().any(|(_, v)| *v == segs[i])).collect();
    if differ.is_subset(&at) {
        return found;
    }
    at.extend(differ);
    let named = |i: usize| match i.checked_sub(1).filter(|j| !at.contains(j)).map(|j| segs[j].to_lowercase()) {
        Some(word) if !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') => word.replace('-', "_"),
        _ => format!("part{i}"),
    };
    at.iter().map(|&i| (named(i), segs[i].clone())).collect()
}

/// Clef, the decision model, when this machine has a key for it: `TYPESAFE_API_KEY`, else the Keychain item
/// `network.unbrowse.clef` / `api-key` (add it with `security add-generic-password -s network.unbrowse.clef -a api-key -w`).
pub(super) fn clef() -> Option<unbrowse_learn::judge::TypesafeJudge> {
    let key = std::env::var("TYPESAFE_API_KEY")
        .ok()
        .or_else(|| keyring::Entry::new("network.unbrowse.clef", "api-key").ok()?.get_password().ok())?;
    Some(unbrowse_learn::judge::TypesafeJudge::new(key.trim()))
}

/// A goal explicitly asking to inspect data. A candidate labelled as a
/// state-changing call cannot satisfy one of these goals.
pub fn read_goal(goal: &str) -> bool {
    let mut words = goal.split_whitespace();
    let first = words.next().unwrap_or_default().trim_matches(|c: char| !c.is_alphanumeric()).to_ascii_lowercase();
    let second = words.next().unwrap_or_default().to_ascii_lowercase();
    (first == "check" && second != "out")
        || matches!(first.as_str(), "read" | "list" | "search" | "find" | "show" | "view" | "look" | "get" | "fetch" | "inspect" | "browse")
}
