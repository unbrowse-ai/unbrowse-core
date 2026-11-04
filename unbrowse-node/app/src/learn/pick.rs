//! Picking the call that answers a goal: the rule's scores, the decision model, and the checks a pick must pass (it
//! answers the goal, and says something the page showed).

use unbrowse_learn::goal;
use unbrowse_learn::trace::{carries_text, Exchange, Trace};
use unbrowse_learn::identity::site_of;

use super::*;

/// The rule (FR-27b: answer by rule first where a rule is exact, a model otherwise): score each candidate by how
/// much of the goal it carries, in its path, its answer's keys and its answer's text, how much data it answers
/// with, and whether it is the site's own call; noise never wins. Every candidate, best first, with the reasons.
pub(super) fn rule_scores(trace: &Trace, view: &WalkView, goal: &str, query_values: &[String], read: &[String]) -> Vec<(f64, usize, bool, Vec<String>)> {
    let goal_words = words(goal);
    let read = read_words(read, &goal_words);
    let page = page_address(&view.url);
    let mut out = Vec::new();
    for c in &view.candidates {
        let e = &trace.exchanges[c.index];
        // A call naming the page's address reports it (a beacon, an ad bid), unless it is the site's own call and its
        // answer says back what was asked: a search API that passes the page along (`client_url=`) answers the page.
        let answers_the_ask = unbrowse_learn::identity::same_site(&c.host, &view.site)
            && e.response_body.as_deref().is_some_and(|b| query_values.iter().any(|v| v.chars().count() >= 2 && carries_text(b, v)) && answer_of(e).len() > 2);
        if !c.page && !answers_the_ask && page.as_deref().is_some_and(|p| reports_the_page(&e.url, e.request_body.as_deref(), p)) {
            out.push((0.0, c.index, true, vec!["it reports the page it fired on, never the data".to_string()]));
            continue;
        }
        // The call's own name, not the values it carries: a query echoes whatever the page put in it. Read by its
        // words (`unread-message-count` is unread, message, count), never by letters inside one (`read` in `unread`).
        let path = path_words(&bare(&c.path));
        let body = answer_of(e).to_lowercase();
        let keys = c.keys.join(" ").to_lowercase();
        let mut score = 0.0;
        let mut reasons = Vec::new();
        let (mut in_path, mut in_keys, mut in_body) = (Vec::new(), Vec::new(), 0);
        for w in &goal_words {
            if path.iter().any(|p| p.starts_with(w.as_str())) {
                score += 3.0;
                in_path.push(w.clone());
            }
            if keys.contains(w.as_str()) {
                score += 2.0;
                in_keys.push(w.clone());
            }
            if body.contains(w.as_str()) {
                score += 1.0;
                in_body += 1;
            }
        }
        if !in_path.is_empty() {
            reasons.push(format!("its path says {}", in_path.join(", ")));
        }
        if !in_keys.is_empty() {
            reasons.push(format!("its answer has {}", in_keys.join(", ")));
        }
        if in_body > 0 && in_path.is_empty() && in_keys.is_empty() {
            reasons.push(format!("its answer mentions {in_body} of the goal's words"));
        }
        // The value the owner asked the page for shows up in the call that answers it.
        for v in query_values {
            let v = v.to_lowercase();
            if e.url.as_str().to_lowercase().contains(&v) || e.request_body.as_deref().unwrap_or_default().to_lowercase().contains(&v) {
                score += 6.0;
                reasons.push(format!("it sends the page's \"{v}\""));
            }
        }
        // What the agent read off the page is in the answer that filled it.
        if !read.is_empty() {
            let held = read.iter().filter(|w| body.contains(w.as_str())).count();
            let share = held as f64 / read.len() as f64;
            if share >= 0.2 {
                score += 12.0 * share;
                reasons.push(format!("its answer holds {}% of what was read off the page", (share * 100.0).round()));
            }
        }
        if !c.page {
            score += 2.0; // a data call over the page's HTML
        }
        if unbrowse_learn::identity::same_site(&c.host, &view.site) {
            score += 1.0;
        }
        score += (c.bytes as f64 / 1024.0).ln_1p();
        reasons.push(format!("{} of data", if c.bytes >= 1024 { format!("{} KB", c.bytes / 1024) } else { format!("{} bytes", c.bytes) }));
        out.push((score, c.index, false, reasons));
    }
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    out
}

/// Whether a call the page made as it loaded, with nothing typed, answers `goal`: it sends a value the url asked
/// for (`?q=rust`), or its own path or its answer's keys say one of the goal's words. Answering with the most data
/// is the page loading, not an answer: a goal that needs clicks or typing gets nothing from it. The goal's short
/// words are left out, since any path or key may hold them (`for` in `/forms`).
pub(super) fn answers_goal(e: &Exchange, c: &Candidate, goal: &str, query_values: &[String]) -> bool {
    let sent = |v: &String| {
        let v = v.to_lowercase();
        e.url.as_str().to_lowercase().contains(&v) || e.request_body.as_deref().unwrap_or_default().to_lowercase().contains(&v)
    };
    let (path, keys) = (path_words(&bare(&c.path)), c.keys.iter().flat_map(|k| goal::key_words(k)).collect::<Vec<_>>());
    query_values.iter().any(sent) || words(goal).iter().filter(|w| w.chars().count() >= 4).any(|w| path.iter().chain(&keys).any(|p| p.starts_with(w.as_str())))
}

/// The words of a call's path: each piece split at its punctuation and its case changes (`/api/v1/getMarket_v2` is
/// api, v1, get, market, v2).
pub(super) fn path_words(path: &str) -> Vec<String> {
    path.split(|c: char| !c.is_alphanumeric() && c != '_').flat_map(goal::key_words).collect()
}

/// What an answer must name to be kept for a goal: for a goal for one thing, the thing the page names (the last piece
/// of its address, split at its dashes: `bitcoin-btc` is bitcoin and btc); and the names a goal spells in capitals
/// (`BTC ETH SOL`).
pub(crate) fn named_things(page: &str, goal: &str) -> (Vec<String>, Vec<String>) {
    let mut subject = Vec::new();
    // An item is named under a collection (`/prices/bitcoin`, `/crates/serde`); a page at the top (`/inbox`) is a
    // section of the site, not a thing its answer must name.
    let pieces: Vec<String> = url::Url::parse(page).ok().and_then(|u| u.path_segments().map(|s| s.filter(|p| !p.is_empty()).map(String::from).collect())).unwrap_or_default();
    if wants_one(goal) && pieces.len() >= 2 {
        if let Some(last) = pieces.last() {
            let last = percent_encoding::percent_decode_str(last).decode_utf8_lossy().to_lowercase();
            subject.extend(last.split(['-', '_', '.']).filter(|t| t.chars().count() >= 3 && t.chars().any(char::is_alphabetic)).map(String::from));
        }
    }
    let capitals: Vec<String> = goal
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| (2..=6).contains(&w.chars().count()) && w.chars().filter(|c| c.is_ascii_uppercase()).count() >= 2 && !w.chars().any(|c| c.is_lowercase()))
        .map(str::to_lowercase)
        .collect();
    (subject, capitals)
}

/// Whether `text` (lowercase) names `thing`: at the start of a word (`btc` in `BTCUSDT`, `ethereum` for `eth`), never
/// inside one (`eth` in `method`).
pub(super) fn names_it(text: &str, thing: &str) -> bool {
    text.match_indices(thing).any(|(at, _)| at == 0 || !text[..at].chars().next_back().is_some_and(char::is_alphanumeric))
}

/// What the walked page `url` showed in `trace`: its own documents as the site served them (on its site, answered
/// 2xx), and `read`, what the agent read off it.
pub(super) fn page_shown<'e>(pages: impl IntoIterator<Item = &'e Exchange>, url: &str, read: &[String]) -> unbrowse_learn::shown::Shown {
    let site = url::Url::parse(url).ok().and_then(|u| u.host_str().map(site_of)).unwrap_or_default();
    let own = |e: &&Exchange| e.is_main_document() && (200..300).contains(&e.status) && unbrowse_learn::identity::same_site(e.url.host_str().unwrap_or_default(), &site);
    unbrowse_learn::shown::Shown::of(pages.into_iter().filter(own), read, url)
}

/// Why a call isn't the page's answer by what the page showed (`unbrowse_learn::shown`), or None when it may be. A
/// call whose answer says none of what the page showed is no answer to it, however much it answers or however many
/// of the goal's words its settings happen to hold: a session recorder's config, a sign-in widget's status. And a call
/// to a host the page's site doesn't own, which the site's policy doesn't declare its own (R2.27 (b)), is the site's
/// answer only when it says what the page showed, even where the page shows too little to judge others by. A call
/// that sends what the page was asked for (a search, the coin a price page is for) asks for what the page shows, and
/// is never held to how its answer writes it; neither is the page's own document.
pub(super) fn shows_nothing(e: &Exchange, shown: &unbrowse_learn::shown::Shown, site: &str, asked: &[String]) -> Option<String> {
    let host = e.url.host_str().unwrap_or_default();
    let own = unbrowse_learn::identity::same_site(host, site);
    if own && e.is_main_document() {
        return None;
    }
    // What the page was asked for, as the caller chose it: not a flag any call may send, nor two letters any address
    // holds by chance. A call that sends it is asking for what the page shows, however its answer writes it.
    let sends_asked = asked.iter().filter(|v| v.chars().count() >= 3 && !unbrowse_learn::slots::is_flag(v)).any(|v| {
        unbrowse_learn::trace::carries_whole(e.url.as_str(), v) || e.request_body.as_deref().is_some_and(|b| unbrowse_learn::trace::carries_whole(b, v))
    });
    if sends_asked || shown.says(e) {
        return None;
    }
    if shown.judges() {
        return Some("its answer says none of what the page showed".into());
    }
    if !own && !crate::sitepolicy::declares(site, &e.url) {
        return Some(format!("it goes to {host}, a host the page's site doesn't own or declare, and its answer says none of what the page showed"));
    }
    None
}

/// Why a call's answer doesn't answer `goal` on `page`, or None when it does. Every pick is held to this before it is
/// kept, whoever made it (the rule, the decision model, the page itself, a browsing): its answer holds every field
/// the goal asks for that has a look of its own (a price, a link, a day), and names what it is about, the thing the
/// page names for a goal for one thing, or every name a goal for a list spells in capitals. A call that fails is never
/// kept for the goal, or every later call for it would answer something else.
pub(super) fn fails_goal(e: &Exchange, goal: &str, page: &str, asked: &[String], landed: &str) -> Option<String> {
    let fields = goal::fields(goal);
    let h = holding_of(e, &fields, asked);
    if !h.has_shapes() {
        let shaped: Vec<&str> = fields.iter().filter(|f| f.shape != goal::Shape::Plain).map(|f| f.word.as_str()).collect();
        return Some(format!("its answer holds no {}", shaped.join(" or ")));
    }
    if short_for_a_list(&h, goal, asked) && !e.is_main_document() {
        return Some(format!("its answer is {} records, not a list", h.records));
    }
    let (mut subject, capitals) = named_things(page, goal);
    // A page the site sent elsewhere names its thing by the site's own word too (`/prices/ethereum` lands on
    // `/prices/ether`, whose calls say Ether).
    if !subject.is_empty() && !landed.is_empty() {
        subject.extend(named_things(landed, goal).0.into_iter().filter(|t| !subject.contains(t)).collect::<Vec<_>>());
    }
    if subject.is_empty() && capitals.is_empty() {
        return None;
    }
    let text = e.response_body.as_deref().unwrap_or_default().to_lowercase();
    // Several names in capitals are several things: an answer for them names every one.
    if capitals.len() >= 2 {
        let named = capitals.iter().filter(|t| names_it(&text, t)).count();
        return (named < capitals.len()).then(|| format!("its answer names {named} of {}", capitals.join(", ").to_uppercase()));
    }
    // A call that asks for the thing by name answers about it without saying it back, unless it answers with a list
    // of other things (a ranking that holds the coin on one page and not on the next).
    if !subject.is_empty() && !subject.iter().chain(&capitals).any(|t| names_it(&text, t)) && (asks_for_itself(e, &subject) != Some(true) || h.records >= 2) {
        return Some(format!("its answer never names {}", subject.join(" or ")));
    }
    // A list answers a page for one thing only when one of its records is that thing: a ranking of others that names
    // it elsewhere (a heading, a tag) is about something else.
    if !subject.is_empty() && h.records >= 2 && e.json_body().is_some_and(|v| lists_others(&v, &subject)) {
        return Some(format!("its records never name {}", subject.join(" or ")));
    }
    None
}

/// Whether an answer's longest list of records has none that names any of `subject`.
pub(super) fn lists_others(v: &serde_json::Value, subject: &[String]) -> bool {
    fn longest<'v>(v: &'v serde_json::Value, depth: usize, best: &mut Option<&'v Vec<serde_json::Value>>) {
        match v {
            serde_json::Value::Array(a) => {
                if a.iter().filter(|x| x.is_object()).count() >= 2 && best.is_none_or(|b| a.len() > b.len()) {
                    *best = Some(a);
                }
                if depth < 5 {
                    a.iter().take(50).for_each(|x| longest(x, depth + 1, best));
                }
            }
            serde_json::Value::Object(o) if depth < 5 => o.values().for_each(|x| longest(x, depth + 1, best)),
            _ => {}
        }
    }
    let mut best = None;
    longest(v, 0, &mut best);
    best.is_some_and(|records| !records.iter().any(|r| { let t = r.to_string().to_lowercase(); subject.iter().any(|s| names_it(&t, s)) }))
}

/// The page a walk landed on, when the site answered its address with another (a redirect): the first page it loaded.
pub(super) fn landed(trace: &Trace) -> String {
    trace
        .exchanges
        .iter()
        .find(|e| e.is_main_document() && matches!(e.url.scheme(), "http" | "https") && (200..300).contains(&e.status))
        .map(|e| e.url.to_string())
        .unwrap_or_default()
}

/// Whether an answer is too short to be the list a goal asks for, with nothing searched, of things with a look of their
/// own (`list crypto prices`): fewer than five. A handful of settings with a price-named key is the page's config.
pub(super) fn short_for_a_list(h: &goal::Holding, goal: &str, asked: &[String]) -> bool {
    !wants_one(goal) && asked.is_empty() && h.shaped_asked > 0 && h.records < goal::FEWEST
}

/// What a call's answer holds of the goal, read the way its route will answer (`RouteClient`): its JSON, or for a page
/// the state it embeds when that holds what the page shows, else the page as the replay reads it (its text and its
/// links: `page::answer`). A page whose state is a scrap of config answers with what it renders, not with that scrap.
pub(super) fn holding_of(e: &Exchange, fields: &[goal::Field], asked: &[String]) -> goal::Holding {
    let body = e.response_body.as_deref().unwrap_or_default();
    if unbrowse_learn::page::is_html(body) && serde_json::from_str::<serde_json::Value>(body).is_err() {
        return match unbrowse_learn::page::answer(body, &e.url) {
            (page, true) => goal::page_holding(&page, fields, asked),
            (state, false) => goal::holding(&state, fields, asked),
        };
    }
    if let Some(v) = e.json_body() {
        return goal::holding(&v, fields, asked);
    }
    goal::holding(&serde_json::Value::Null, fields, asked)
}

/// The rule's pick (`rule_scores` best first): of the calls whose answer holds the goal, the one whose records say
/// back what the url asked for, then the one holding most of the goal, then the best score. An answer holds the goal
/// when it carries every field the goal asks for that has a look of its own (a price, a link, a date), and either
/// some of the goal's fields or the goal's words in its own name. The rule always has a best call; one that holds
/// nothing of the goal is never kept for it, or it would be called for that goal from then on.
pub(super) fn rule_pick(trace: &Trace, view: &WalkView, goal: &str, query_values: &[String], scores: Vec<(f64, usize, bool, Vec<String>)>) -> Result<(usize, Vec<String>), String> {
    let fields = goal::fields(goal);
    let shown = page_shown(&trace.exchanges, &view.url, &[]);
    let mut held: Vec<(goal::Holding, f64, usize, Vec<String>)> = Vec::new();
    for (score, i, noise, reasons) in scores {
        let (Some(c), false) = (view.candidates.iter().find(|c| c.index == i), noise) else { continue };
        let e = &trace.exchanges[i];
        let h = holding_of(e, &fields, query_values);
        if h.has_shapes()
            && (!h.covered.is_empty() || answers_goal(e, c, goal, query_values))
            && fails_goal(e, goal, &view.url, query_values, &landed(trace)).is_none()
            && shows_nothing(e, &shown, &view.site, query_values).is_none()
        {
            held.push((h, score, i, reasons));
        }
    }
    // A goal for one thing on a page that names it (`/price/btc`, `/crates/serde`) is answered by the call that asks
    // for that thing by itself; a list that only mentions it, or a part of it, answers something else.
    // The thing the page names: what it was asked for, and the last piece of its own address (`/price/bitcoin`).
    let mut subject: Vec<String> = query_values.to_vec();
    if let Some(last) = url::Url::parse(&view.url).ok().and_then(|u| u.path_segments().and_then(|mut s| s.rfind(|p| !p.is_empty()).map(String::from))) {
        subject.push(last);
    }
    let one = wants_one(goal) && !subject.is_empty();
    // Of the calls that ask for it by itself, the site's data call over the page that renders it.
    // A call for a part of it (`/repos/react/react/pulls`) comes after one that doesn't name it at all.
    let rank = |h: &goal::Holding, i: usize| -> (bool, bool, bool, bool, bool, usize, usize) {
        let e = &trace.exchanges[i];
        let names = asks_for_itself(e, &subject);
        let itself = one && (names == Some(true) || says_its_name(e, &subject));
        if one {
            // Then, of the rest, a data call over the page: it holds the thing's figures, the page its words about it.
            (itself, itself && !e.is_main_document(), names != Some(false), h.shaped > 0, !e.is_main_document(), h.covered.len(), h.echoes as usize)
        } else {
            (h.echoes, false, false, h.shaped > 0, false, h.shaped, h.covered.len())
        }
    };
    held.sort_by(|a, b| rank(&b.0, b.2).cmp(&rank(&a.0, a.2)).then(b.1.total_cmp(&a.1)));
    let (h, _, i, mut reasons) = held.into_iter().next().ok_or("loading the page sends no call that answers the goal: it needs clicks or typing")?;
    reasons.insert(0, h.said());
    Ok((i, reasons))
}

/// Whether a goal asks for one thing (`get the price of a coin`, `get a crate's details`) rather than a list (`search
/// stories`, `list open markets`): it never asks for a list or for all of something.
pub(super) fn wants_one(goal: &str) -> bool {
    let words: Vec<String> = goal.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect();
    let lists = ["search", "list", "find", "browse", "compare", "show", "all", "every", "each"];
    !words.iter().any(|w| lists.contains(&w.as_str()))
}

/// Whether a call asks for the thing a page names by itself: a value the page was asked for is the last piece of the
/// call's path, or one of its query's values (`Some(true)`); or a piece of its path with more after it, asking for a
/// part of that thing (`Some(false)`, `/crates/serde/downloads`). None when the call doesn't name it.
pub(super) fn asks_for_itself(e: &Exchange, values: &[String]) -> Option<bool> {
    let segs: Vec<String> = e.url.path_segments().map(|s| s.filter(|p| !p.is_empty()).map(|p| p.to_lowercase()).collect()).unwrap_or_default();
    let query: Vec<String> = e.url.query_pairs().map(|(_, v)| v.to_lowercase()).collect();
    let mut found = None;
    for v in values.iter().map(|v| v.to_lowercase()).filter(|v| v.chars().count() >= 2) {
        if segs.last() == Some(&v) || query.contains(&v) {
            return Some(true);
        }
        if segs.contains(&v) {
            found = Some(false);
        }
    }
    found
}

/// Whether a call answers with one thing that names the page's subject as one of its own values (`"toDisplayName":
/// "Bitcoin"` for `/prices/bitcoin`): the thing itself, asked for by another name (`/details/BTCUSD`). A list that
/// mentions it among others, or a text that does, is not.
pub(super) fn says_its_name(e: &Exchange, subject: &[String]) -> bool {
    fn named(v: &serde_json::Value, subject: &[String], depth: usize) -> bool {
        if depth > 4 {
            return false;
        }
        match v {
            serde_json::Value::String(s) => subject.iter().any(|w| s.trim().eq_ignore_ascii_case(w)),
            serde_json::Value::Object(m) => m.values().any(|x| named(x, subject, depth + 1)),
            serde_json::Value::Array(a) if a.iter().filter(|i| i.is_object()).count() < 3 => a.iter().any(|x| named(x, subject, depth + 1)),
            _ => false,
        }
    }
    let subject: Vec<String> = subject.iter().filter(|w| w.chars().count() >= 3).cloned().collect();
    !e.is_main_document() && e.json_body().is_some_and(|v| v.is_object() && named(&v, &subject, 0))
}

/// The page's own document when it serves the answer in its content: the last main GET that returned substantial
/// HTML — many links or a long body — the way a server-rendered page (a news front page, a listing, an article)
/// does. A bare form or login page, with little content, is not kept: it needs interaction, which is browse, not a
/// route. This is the fallback when no call on the page answers the goal, since the agent pointed at this page.
pub(super) fn document_answer(trace: &Trace) -> Option<usize> {
    (0..trace.exchanges.len()).rev().find(|&i| {
        let e = &trace.exchanges[i];
        if !(e.is_main_document() && e.method.eq_ignore_ascii_case("GET") && e.status < 400) {
            return false;
        }
        let Some(body) = e.response_body.as_deref() else { return false };
        if !unbrowse_learn::page::is_html(body) {
            return false;
        }
        let page = unbrowse_learn::page::read(body, &e.url);
        let links = page["links"].as_array().map(|a| a.len()).unwrap_or(0);
        let text = page["text"].as_str().map(str::len).unwrap_or(0);
        links >= 5 || text >= 1000
    })
}

/// The distinctive words of what the agent read: names, numbers, handles; not the goal's words, and not the short
/// words any page has.
pub(super) fn read_words(read: &[String], goal: &[String]) -> Vec<String> {
    let mut out: Vec<String> = read
        .iter()
        .flat_map(|t| t.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ':' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '|')))
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase())
        .filter(|w| w.chars().count() >= 6 && w.chars().any(|c| c.is_alphabetic()) && !goal.contains(w))
        .collect();
    out.sort();
    out.dedup();
    out.truncate(400);
    out
}

/// The decision model's pick (TypeSafe System One), when a key is configured and it is confident.
pub(super) fn model_pick(trace: &Trace, view: &WalkView, goal: &str) -> Option<usize> {
    use unbrowse_learn::judge::{ExchangeRow, Judge, Judgment};
    let judge = clef()?;
    let rows: Vec<ExchangeRow> = view
        .candidates
        .iter()
        .map(|c| {
            let e = &trace.exchanges[c.index];
            ExchangeRow {
                index: c.index,
                method: c.method.clone(),
                host: c.host.clone(),
                path: c.path.clone(),
                mime: e.response_mime.clone(),
                resource_type: e.resource_type.clone().unwrap_or_default(),
                status: c.status,
                carries: e.url.query_pairs().map(|(k, _)| k.to_string()).take(12).collect(),
                answers: c.keys.clone(),
            }
        })
        .collect();
    let a = judge.ask(Judgment::GoalRequest { goal, candidates: &rows })?;
    let picked = a.picked?;
    // Only a candidate the model was shown can be its pick: any other index names no call of this walk's.
    let offered = view.candidates.iter().any(|c| c.index == picked && c.index < trace.exchanges.len());
    (offered && a.trusted(judge.probability_bar, judge.confidence_bar)).then_some(picked)
}
