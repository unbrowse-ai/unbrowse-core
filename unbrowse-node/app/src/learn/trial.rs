//! A route is kept on the site's word, for two values, not on one page load's.
//!
//! A walk shows what one page sent for one value. That is a proposal about the site, not the site's capability: a
//! page may show a special view for the word it was asked and never send the call that answers every word. So the
//! learner asks the site. It takes another word from the page itself, calls the kept route with it over plain HTTP,
//! and reads whether the answer says that word back. A route that does not answer it gives way to the call the page
//! makes for that word, when the site answers that call for this page's word too. Generation proposes (the word, the
//! other call); the engine applies; the site verifies. Reads only, at learn time, never in the call path.

use super::*;

/// The words of a value as a search reads them: its runs of letters and digits, in small letters. A symbol, an
/// emoji, a mark a name is decorated with, is no word.
fn words_in(value: &str) -> Vec<String> {
    value.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// The words the page offers where it was asked `asked`, read from the walk, in the order a trial asks them. First,
/// the page's own links to itself with another value in the asked one's place (related searches, a "did you mean"),
/// the one it links to most first: the address is the site's own, so the word is one it answers. Then each longer
/// wording of the asked word that an answer in the walk offers (a suggestion, a completion), as the answers list them.
/// Last, the words the answer's own records share beside the asked one (`lab::answer::shared_words`), the most-shared
/// first: a person types a word, and a site says back a word its records share, where a whole record's title is said
/// back by that record alone. Each word once.
///
/// A word is another value only if it holds a word of its own: read as its words, one the asked value does not
/// hold. A name the asked word is decorated with (`Linux ✅` beside `linux`, an account's display name; `Linux
/// :linux:`) reads as the asked word again: a search for it is a search for the first, so its answer can tell
/// nothing apart, and no person would type it to search for something else.
pub(super) fn offered_words(trace: &Trace, url: &str, asked: &[String]) -> Vec<String> {
    let mut out = offered_without_records(trace, url, asked);
    for word in unbrowse_learn::lab::answer::shared_words(trace, url, asked) {
        if !out.iter().any(|w| w.eq_ignore_ascii_case(&word)) {
            out.push(word);
        }
    }
    out
}

/// [`offered_words`]' first two sources: the page's own links and the answers' longer wordings, without the words the
/// records share.
pub(super) fn offered_without_records(trace: &Trace, url: &str, asked: &[String]) -> Vec<String> {
    let Ok(page) = url::Url::parse(url) else { return Vec::new() };
    let had: Vec<String> = asked.iter().flat_map(|a| words_in(a)).collect();
    let of_its_own = |w: &str| words_in(w).iter().any(|word| !had.contains(word));
    let a_word = |w: &str| (2..=40).contains(&w.chars().count()) && w.chars().any(char::is_alphabetic) && !unbrowse_learn::slots::is_flag(w) && !w.contains(['/', '<', '>', '{', '"']) && of_its_own(w);
    let other_than = |w: &str| !asked.iter().any(|a| a.eq_ignore_ascii_case(w));
    // Links, counted: the word the page links to most is the one it offers first.
    let mut linked: Vec<(String, usize)> = Vec::new();
    for doc in trace.exchanges.iter().filter(|e| e.is_main_document() && (200..300).contains(&e.status)) {
        let Some(body) = doc.response_body.as_deref() else { continue };
        for piece in body.split("href=\"").skip(1) {
            let Some(href) = piece.split('"').next().filter(|h| h.len() < 400) else { continue };
            let Ok(there) = page.join(&href.replace("&amp;", "&")) else { continue };
            let (was, now) = experiment::asked_apart(url, there.as_str());
            let ([was], [now]) = (&was[..], &now[..]) else { continue };
            if asked.iter().any(|a| a.eq_ignore_ascii_case(was)) && a_word(now) && other_than(now) {
                match linked.iter_mut().find(|(w, _)| w.eq_ignore_ascii_case(now)) {
                    Some(seen) => seen.1 += 1,
                    None => linked.push((now.clone(), 1)),
                }
            }
        }
    }
    let mut out: Vec<String> = Vec::new();
    if let Some((first, _)) = linked.iter().max_by_key(|(_, n)| *n) {
        out.push(first.clone());
    }
    let mut rest: Vec<&(String, usize)> = linked.iter().filter(|(w, _)| !out.contains(w)).collect();
    rest.sort_by_key(|a| std::cmp::Reverse(a.1));
    out.extend(rest.into_iter().map(|(w, _)| w.clone()));
    // A wording an answer offers beside the asked one: a longer one (`lamp shade` beside `lamp`), or one that opens
    // with the same word and goes on otherwise (`iphone 16` beside `iphone 15`). What a site offers beside a search
    // is a search it answers.
    let longer = |leaf: &str| {
        let leaf = leaf.to_lowercase();
        asked.iter().map(|a| a.to_lowercase()).any(|a| {
            let opens = a.split_whitespace().next().filter(|w| w.chars().count() >= 3 && a.contains(' '));
            a.chars().count() >= 2 && (leaf.starts_with(&format!("{a} ")) || opens.is_some_and(|w| leaf.starts_with(&format!("{w} "))))
        })
    };
    let wordings = trace
        .exchanges
        .iter()
        .filter(|e| !e.is_main_document())
        .filter_map(|e| e.own_json())
        .flat_map(|v| unbrowse_learn::slots::json_leaves(&v).into_iter().map(|(_, leaf)| leaf).collect::<Vec<_>>())
        .filter(|leaf| a_word(leaf) && longer(leaf));
    for leaf in wordings {
        if !out.iter().any(|w| w.eq_ignore_ascii_case(&leaf)) {
            out.push(leaf);
        }
    }
    out
}

/// Another word the page offers where it was asked `asked`: the first of [`offered_words`]. None when the walk offers
/// none.
pub(super) fn another_word(trace: &Trace, url: &str, asked: &[String]) -> Option<String> {
    offered_words(trace, url, asked).into_iter().next()
}

/// What a proposer is asked for a second word: a search a person would plainly make on this site that has nothing to
/// do with the first, so the page it leads to is the site's ordinary one and not a view made for the first word.
const SECOND_WORD: &str = "A page of a website was asked for one value (asked), for the goal given. Propose one other value a person would plainly put in the same place on this same site, and that this site certainly has many results for: for a place, another well-known place; for a product, a common product of an unrelated category; for a topic, another common topic. It must not be a variant, a model or a sibling of the first, so the site's ordinary answer is seen and not a view special to the first. Answer with JSON only: {\"second_word\": \"...\"}. One to three plain words, in the language of the first.";

/// A second word from the proposer the owner configured (`UNBROWSE_PROPOSE_PROGRAM`: a command that reads the ask as
/// JSON on stdin and answers JSON), when there is one. It is told the goal, the page, what the page was asked and
/// the words the site itself offers; it is told nothing the session holds. Generation proposes: the word is only
/// ever used to ask the site, and what the site answers decides.
pub(super) fn proposed_word(url: &str, goal: &str, asked: &[String], offered: &[String]) -> Option<String> {
    let command = std::env::var("UNBROWSE_PROPOSE_PROGRAM").ok().filter(|c| !c.trim().is_empty())?;
    let page = url::Url::parse(url).ok().map(|u| format!("{}{}", u.host_str().unwrap_or_default(), u.path()))?;
    let ask = serde_json::json!({ "ask": "second_word", "instruction": SECOND_WORD, "goal": goal, "page": page, "asked": asked, "the_site_offers": offered });
    let said = unbrowse_learn::generated::run_agent(&command, &ask.to_string())?;
    let word = word_in(&said)?;
    let fits = (2..=40).contains(&word.chars().count()) && word.chars().any(char::is_alphabetic) && !asked.iter().any(|a| a.eq_ignore_ascii_case(&word));
    eprintln!("   [trial] the proposer offers \"{word}\"{}", if fits { "" } else { ": not a word to ask" });
    fits.then_some(word)
}

/// The word in a proposer's answer: `{"second_word": "..."}`, wherever it sits in what it wrote.
fn word_in(said: &str) -> Option<String> {
    let from = said.find('{')?;
    let to = said.rfind('}')?;
    let v: serde_json::Value = serde_json::from_str(said.get(from..=to)?).ok()?;
    v.get("second_word").and_then(|w| w.as_str()).map(|w| w.trim().to_string()).filter(|w| !w.is_empty())
}

/// Of the pieces of a page's path taken for the caller's values (`in_path`: name and value), those the site says are
/// its address. One walk cannot tell `/search/lamps/` from `/lamps/search/`: a page hands both words on to its calls.
/// The site can: the page is asked for with one piece at a time replaced by a word nobody searches for, and a piece
/// whose replacement is no page at all (404, 410) while another's still is one is part of the address, not a value.
/// A lone piece is told from a word the page was asked in its query (`asked_in_query`): `/search/?q=lamps` is still
/// a page for another `q`, and no page at all without `search`. With nothing to tell a piece from, or when every
/// replacement is gone or none is, nothing is concluded. `status_of` is the site's status for an address, None when
/// it did not answer.
pub(super) fn of_the_address(url: &str, in_path: &[(String, String)], asked_in_query: &[String], status_of: &mut impl FnMut(&str) -> Option<u16>) -> Vec<String> {
    if in_path.is_empty() || in_path.len() + asked_in_query.len().min(1) < 2 {
        return Vec::new();
    }
    let mut gone_at = |value: &String| experiment::for_another_word(url, std::slice::from_ref(value), NOBODYS_WORD).and_then(|other| status_of(&other)).map(|status| matches!(status, 404 | 410));
    let gone: Vec<(String, Option<bool>)> = in_path.iter().map(|(_, value)| (value.clone(), gone_at(value))).collect();
    // The page for another value in its query, asked only when the path's own pieces do not already show one staying.
    let stays = gone.iter().any(|(_, g)| *g == Some(false)) || asked_in_query.first().is_some_and(|word| gone_at(word) == Some(false));
    if !(gone.iter().any(|(_, g)| *g == Some(true)) && stays) {
        return Vec::new();
    }
    gone.into_iter().filter(|(_, g)| *g == Some(true)).map(|(value, _)| value).collect()
}

/// `in_path` without the pieces the site says are its address (`of_the_address`), asked over plain HTTP. A value that
/// was named for its place (`part1`) because the word before it was taken for a value too is named for that word.
pub(super) fn callers_own(url: &str, in_path: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut status_of = |address: &str| -> Option<u16> {
        let mut transport = unbrowse_learn::http::ChromeFetch::new().ok()?;
        let req = unbrowse_learn::replay::Request { method: "GET".into(), url: address.parse().ok()?, exchange: 0, headers: Vec::new(), body: None };
        unbrowse_learn::replay::Fetch::fetch(&mut transport, &req).ok().map(|got| got.status)
    };
    // The words the page's query was asked, less any the path holds too.
    let in_query: Vec<String> = walk_inputs(url, &[]).into_iter().map(|i| i.value).filter(|v| v.chars().count() >= 2 && v.chars().any(char::is_alphabetic) && !unbrowse_learn::slots::is_flag(v) && !in_path.iter().any(|(_, p)| p == v)).collect();
    let address = of_the_address(url, &in_path, &in_query, &mut status_of);
    if address.is_empty() {
        return in_path;
    }
    eprintln!("   [trial] {} of the path {} the page's address, not the caller's: the site has no page without {}", address.join(", "), if address.len() == 1 { "is" } else { "are" }, if address.len() == 1 { "it" } else { "them" });
    // Every later reading of this site's addresses agrees with what it just said: the route builder reads the
    // page's path again, and would bind the word again.
    note_address(url, &address);
    renamed(url, in_path, &address)
}

fn renamed(url: &str, in_path: Vec<(String, String)>, address: &[String]) -> Vec<(String, String)> {
    let segments: Vec<String> = url::Url::parse(url).ok().and_then(|u| u.path_segments().map(|s| s.map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy().into_owned()).collect())).unwrap_or_default();
    in_path
        .into_iter()
        .filter(|(_, value)| !address.contains(value))
        .map(|(name, value)| {
            let before = segments.iter().position(|p| *p == value).and_then(|at| at.checked_sub(1)).map(|at| &segments[at]);
            match before {
                Some(word) if address.contains(word) && name.starts_with("part") => (word.clone(), value),
                _ => (name, value),
            }
        })
        .collect()
}

/// Whether `route`, called with `word` in place of each word the page was asked, answers it: the answer says the
/// word back on at least two of its lines. None when the route cannot be asked this way (it writes, a page signs its
/// call, none of its inputs is a word) or did not answer: nothing is concluded.
pub(super) fn says_back(route: &Route, asked: &[String], word: &str, answers: &mut impl FnMut(&unbrowse_learn::Graph, &HashMap<String, String>) -> Option<serde_json::Value>) -> Option<bool> {
    if route.write || route.socket.is_some() || route.browser_assisted || route.graph.steps.iter().any(|s| s.is_page_signed()) {
        return None;
    }
    let probed = words_asked(route, asked);
    if probed.is_empty() {
        return None;
    }
    let mut moved: HashMap<String, String> = route.inputs.iter().filter_map(|i| i.default.clone().map(|d| (i.name.clone(), d))).collect();
    for i in &probed {
        moved.insert(i.name.clone(), word.to_string());
    }
    let answer = answers(&route.graph, &moved)?;
    let said = word.to_lowercase();
    Some(said_lines(&answer, &[]).iter().filter(|line| line.contains(&said)).count() >= 2)
}

/// The site's answer to a route, over plain HTTP with the session the walk left.
pub(super) fn asks_the_site(graph: &unbrowse_learn::Graph, inputs: &HashMap<String, String>) -> Option<serde_json::Value> {
    let mut client = unbrowse_learn::RouteClient::new(graph.clone()).with_chrome_transport().with_session_store(store::jars_dir());
    client.call_with_ledger(inputs).0.ok()
}

/// The page walked a second time, for another word: the experiment a learn is judged by.
pub(super) struct Second {
    pub word: String,
    pub url: String,
    pub view: WalkView,
}

/// Walks the page of `url` for a second word: a proposer's when one is configured, else one the page offers. None
/// when there is no word to ask or the walk fails: then one walk is all there is.
pub(super) fn second_walk(walks: &Walks, first: &str, url: &str, goal: &str, id: &str, who: &str, in_path: &[(String, String)]) -> Option<Second> {
    let asked: Vec<String> = walk_inputs(url, in_path).into_iter().map(|i| i.value).collect();
    let offered: Vec<String> = another_word(&walks.0.locked().get(first)?.trace, url, &asked).into_iter().collect();
    let word = proposed_word(url, goal, &asked, &offered).or_else(|| offered.first().cloned())?;
    let other = experiment::for_another_word(url, &asked, &word)?;
    match walk_as(walks, &other, &format!("{id}c"), who, &|_| {}) {
        Ok(view) => Some(Second { word, url: other, view }),
        Err(why) => {
            eprintln!("   [trial] the page was not walked for \"{word}\": {why}");
            None
        }
    }
}

/// The answer the two walks agree on, as a candidate of the first (`experiment::answer_of_two`), among those that may
/// answer the goal at all.
pub(super) fn agreed(walks: &Walks, first: &WalkView, url: &str, goal: &str, second: &Second) -> Option<usize> {
    let guard = walks.0.locked();
    let (a, b) = (&guard.get(&first.walk)?.trace, &guard.get(&second.view.walk)?.trace);
    let (asked, other) = experiment::asked_apart(url, &second.url);
    let shown = page_shown(&a.exchanges, url, &[]);
    let candidates: Vec<(usize, bool)> = first.candidates.iter().filter(|c| may_answer(a, c.index, goal, url, &asked, &shown, &first.site)).map(|c| (c.index, c.page)).collect();
    experiment::answer_of_two(a, &candidates, &asked, b, &other)
}

/// What a proposer is asked for the answer.
const ANSWER: &str = "This is one page of a website walked twice in a browser, for two values (walks a and b), for the goal given. Each call lists what it sent, what it answered, how many lines of its answer say the asked value, and what the other walk says of it (hears: its answer changed with the value; deaf: it did not; unseen: the other walk has no such call). Name the one call of walk a that a person asking for the goal came for: the list of results itself, not suggestions, a completion, tracking, configuration, a side panel, or the details of one result. The page itself is a valid answer when it holds the results and no call does. Answer with JSON only: {\"answer\": \"<the id of the call in walk a, such as a:123>\", \"why\": \"<one sentence>\"}.";

/// The call a proposer names as the answer, as a candidate of the first walk, when a proposer is configured: it is
/// shown both walks of the page as one graph (`sitegraph`), with nothing the session holds. None when there is no
/// proposer, it names no call of the first walk's, or what it names is no candidate.
pub(super) fn proposed_answer(walks: &Walks, first: &WalkView, url: &str, goal: &str, second: &Second) -> Option<usize> {
    let command = std::env::var("UNBROWSE_PROPOSE_PROGRAM").ok().filter(|c| !c.trim().is_empty())?;
    let graph = {
        let guard = walks.0.locked();
        let (a, b) = (&guard.get(&first.walk)?.trace, &guard.get(&second.view.walk)?.trace);
        sitegraph::for_a_proposer(sitegraph::of_two_walks(goal, (url, a), (&second.url, b), None))
    };
    let ask = serde_json::json!({ "ask": "answer", "instruction": ANSWER, "graph": graph });
    let said = unbrowse_learn::generated::run_agent(&command, &ask.to_string())?;
    let index = answer_in(&said)?;
    let known = first.candidates.iter().any(|c| c.index == index);
    eprintln!("   [trial] the proposer names call {index} as the answer{}", if known { "" } else { ": no candidate of this walk" });
    known.then_some(index)
}

/// The call in a proposer's answer: `{"answer": "a:123"}`, wherever it sits in what it wrote. Only a call of the
/// first walk is one the learn can keep.
fn answer_in(said: &str) -> Option<usize> {
    let v: serde_json::Value = serde_json::from_str(said.get(said.find('{')?..=said.rfind('}')?)?).ok()?;
    v.get("answer")?.as_str()?.trim().strip_prefix("a:")?.parse().ok()
}

/// `route`, just learned from a walk of `url`, held to the second walk's word. Answering it, the route is marked as
/// having said it back. Not answering it, the call the page made for that word is kept in `route`'s place when the
/// site answers that call for this page's word too. Says, beside the route, whether the site answered a second
/// word for it: then it hears its caller, and no other probe need ask. With no second walk, or a route that cannot
/// be asked, `route` stands as it was and nothing is said.
#[allow(clippy::too_many_arguments)]
pub(super) fn with_another_word(walks: &Walks, mut route: Route, url: &str, goal: &str, who: &str, in_path: &[(String, String)], second: Option<&Second>, is_the_page: bool, agreed: bool) -> (Route, bool) {
    let asked: Vec<String> = walk_inputs(url, in_path).into_iter().map(|i| i.value).collect();
    let Some(second) = second else { return (route, false) };
    let word = second.word.clone();
    match says_back(&route, &asked, &word, &mut asks_the_site) {
        None => (route, false),
        Some(true) => {
            eprintln!("   [trial] {} {} answers \"{word}\" too", route.method, route.site);
            route.heard = store::Heard { probed: true, said_back: Some(word), ..Default::default() };
            let _ = store::save_route(&route);
            // The page answers both words. A data call the page made for the second word is the same answer
            // without the page around it, when the site answers that call for the first word too: the calls of
            // both walks are the site's, not only the first walk's.
            match is_the_page.then(|| from_the_page_for(walks, &route, url, goal, who, second, true)).flatten() {
                Some(call) => {
                    if call.id != route.id {
                        let _ = store::delete_route(&route.id);
                    }
                    (call, true)
                }
                None => (route, true),
            }
        }
        // The two walks agreed on this call: the page made it for this very word and it answered. A plain call that
        // says less is a call the route does not yet reproduce, not another call's turn.
        Some(false) if agreed => {
            eprintln!("   [trial] {} {} answered \"{word}\" on its walk and not to a plain call: the route stands, unverified", route.method, route.site);
            (route, false)
        }
        Some(false) => {
            eprintln!("   [trial] {} {} does not answer \"{word}\": looking at what the page sent for it", route.method, route.site);
            match from_the_page_for(walks, &route, url, goal, who, second, false) {
                Some(other) => {
                    if other.id != route.id {
                        let _ = store::delete_route(&route.id);
                    }
                    (other, true)
                }
                None => (route, false),
            }
        }
    }
}

/// The call the page makes for `word`, kept as a route, when the site answers it for the first page's words too
/// (`asked`): a call found on one walk, verified on the other's value. None, with nothing kept, otherwise.
fn from_the_page_for(walks: &Walks, first: &Route, url: &str, goal: &str, who: &str, second: &Second, calls_only: bool) -> Option<Route> {
    let (other_url, view, word) = (second.url.clone(), &second.view, &second.word);
    let (index, in_path) = {
        let guard = walks.0.locked();
        let trace = &guard.get(&view.walk)?.trace;
        // What the caller's is, between two addresses of one page, is what they differ by: a word of the address is
        // in both.
        let (_, differs) = experiment::asked_apart(url, &other_url);
        let in_path: Vec<(String, String)> = path_inputs(&other_url, goal, trace).0.into_iter().filter(|(_, value)| differs.contains(value)).collect();
        let query_values = asked_values(&other_url, &in_path);
        let scores = rule_scores(trace, view, goal, &query_values, &[]);
        let shown = page_shown(&trace.exchanges, &other_url, &[]);
        let passes = |i: usize| may_answer(trace, i, goal, &other_url, &query_values, &shown, &view.site);
        // `calls_only`: a data call or nothing. The page is what the first route already is.
        let scores: Vec<_> = scores.into_iter().filter(|(_, i, _, _)| !calls_only || !trace.exchanges[*i].is_main_document()).collect();
        let index = walk_pick(trace, view, goal, &query_values, scores, &passes, None)?.0;
        if calls_only && trace.exchanges[index].is_main_document() {
            return None;
        }
        (index, in_path)
    };
    let other = keep_as(walks, &view.walk, index, goal, &in_path, who, true).ok()?;
    // The same call again is no other call: the first route already did not answer this word.
    let same = other.method == first.method && other.site == first.site && other.path == first.path;
    let (was, now) = experiment::asked_apart(url, &other_url);
    // The site answers it for this page's word, and that answer is its own: beside the answer to the second word
    // it holds more than the word said back (a page that only echoes what it was asked reads the same for both).
    let verified = !same
        && was.first().is_some_and(|first_word| {
            let mut answers = Vec::new();
            let mut asks = |g: &unbrowse_learn::Graph, i: &HashMap<String, String>| {
                let got = asks_the_site(g, i);
                answers.extend(got.clone());
                got
            };
            says_back(&other, &now, first_word, &mut asks) == Some(true) && says_back(&other, &now, word, &mut asks).is_some() && {
                let [a, b] = &answers[..] else { return false };
                !nothing_of_its_own(&said_lines(a, &[first_word.as_str()]), &said_lines(b, &[word.as_str()]))
            }
        });
    if !verified {
        // A route is named for its call: the same call learned again took the first route's place in the store, so
        // the first is put back as it was; another call is dropped.
        let _ = if other.id == first.id { store::save_route(first).map(|_| ()) } else { store::delete_route(&other.id).map(|_| ()) };
        return None;
    }
    eprintln!("   [trial] {} {}{} answers both \"{word}\" and this page's word: kept in its place", other.method, other.site, other.path.chars().take(50).collect::<String>());
    let mut other = other;
    // The route is kept for the page that was asked: what it sends when the caller says nothing is that page's
    // word, not the word the experiment walked.
    if let Some(first_word) = was.first() {
        for input in other.inputs.iter_mut().filter(|i| i.default.as_deref().is_some_and(|d| d.eq_ignore_ascii_case(word))) {
            input.default = Some(first_word.clone());
        }
        for field in other.graph.steps.iter_mut().flat_map(|s| s.fields.iter_mut()) {
            if let unbrowse_learn::graph::Class::Input { default, .. } = &mut field.class {
                if default.as_deref().is_some_and(|d| d.eq_ignore_ascii_case(word)) {
                    *default = Some(first_word.clone());
                }
            }
        }
    }
    other.heard = store::Heard { probed: true, said_back: was.first().cloned(), ..Default::default() };
    let _ = store::save_route(&other);
    Some(other)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(method: &str, url: &str, body: &str, doc: bool) -> Exchange {
        Exchange {
            method: method.into(),
            url: url::Url::parse(url).unwrap(),
            request_headers: Vec::new(),
            request_body: None,
            status: 200,
            response_headers: Vec::new(),
            response_body: Some(body.into()),
            response_mime: if doc { "text/html".into() } else { "application/json".into() },
            resource_type: Some(if doc { "Document" } else { "XHR" }.into()),
            main_frame: Some(true),
        }
    }

    /// The second word is the page's own: a link to itself with another value where the asked one sits, the one it
    /// links to most. A link elsewhere, a link that changes something else, and the asked word itself are none.
    #[test]
    fn another_word_is_one_the_page_links_itself_with() {
        let url = "https://shop.example/search/iphone%2015/?sort=new";
        let page = r#"<a href="/search/iphone%2014/?sort=new">iphone 14</a><a href="/search/iphone%2014/?sort=new">again</a>
            <a href="/search/phone%20case/?sort=new">cases</a><a href="/search/iphone%2015/?sort=new">this</a>
            <a href="/search/iphone%2015/?sort=old">oldest</a><a href="/help/returns/?sort=new">help</a><a href="https://other.example/search/laptop/?sort=new">ad</a>"#;
        let trace = Trace { exchanges: vec![seen("GET", url, page, true)], inputs: Vec::new() };
        assert_eq!(another_word(&trace, url, &["iphone 15".to_string()]).as_deref(), Some("iphone 14"));
    }

    /// With no such link, a longer wording an answer in the walk offers; with neither, no word.
    #[test]
    fn another_word_may_be_a_longer_wording_an_answer_offers() {
        let url = "https://shop.example/s?q=lamp";
        let offers = seen("GET", "https://shop.example/api/complete?q=lamp", r#"{"suggestions":["lamp","lamp shade","lamp oil"]}"#, false);
        let trace = Trace { exchanges: vec![seen("GET", url, "<html></html>", true), offers], inputs: Vec::new() };
        assert_eq!(another_word(&trace, url, &["lamp".to_string()]).as_deref(), Some("lamp shade"));
        let siblings = seen("GET", "https://shop.example/api/expand?q=iphone+15", r#"{"query":[{"queryTerm":"iphone"},{"queryTerm":"iphone15"},{"queryTerm":"iphone 16"}]}"#, false);
        let page = "https://shop.example/s?q=iphone+15";
        let trace = Trace { exchanges: vec![seen("GET", page, "<html></html>", true), siblings], inputs: Vec::new() };
        assert_eq!(another_word(&trace, page, &["iphone 15".to_string()]).as_deref(), Some("iphone 16"), "a wording that opens the same and goes on otherwise");
        let bare = Trace { exchanges: vec![seen("GET", url, "<html></html>", true)], inputs: Vec::new() };
        assert_eq!(another_word(&bare, url, &["lamp".to_string()]), None);
    }

    /// The live run that exposed it: a social site's search for `linux` lists accounts whose display names decorate
    /// the word (`Linux ✅`, `Linux :linux:`), beside one that adds a word (`Linux Foundation`). A decorated name read
    /// as its words is the asked word again: it is not offered, and the trial no longer asks it. Asked, as the run did,
    /// the route's answer says it back on one line only (the account's own name, where the rest say `linux`), so the
    /// trial could never have heard it: no answer tells a search for `Linux ✅` from one for `linux`. The word that
    /// adds one of its own is offered.
    #[test]
    fn a_name_that_decorates_the_asked_word_is_not_another_word() {
        let url = "https://social.example/search?q=linux";
        let accounts = |names: &[&str]| serde_json::json!({
            "accounts": names.iter().enumerate().map(|(n, name)| serde_json::json!({ "display_name": name, "acct": format!("linux@host{n}.example"), "username": "linux" })).collect::<Vec<_>>(),
            "statuses": [{ "content": "<p>Linux kernel news</p>" }],
            "hashtags": [{ "name": "linux" }, { "name": "linuxmint" }],
        });
        let answer = accounts(&["Linux ✅", "Linux", "Linux :linux:", "Linux", "Asahi Linux", "Linux Foundation"]);
        let search = seen("GET", "https://social.example/api/v2/search?q=linux&limit=11", &answer.to_string(), false);
        let trace = Trace { exchanges: vec![seen("GET", url, "<html><body>a search</body></html>", true), search], inputs: Vec::new() };
        let asked = ["linux".to_string()];
        assert_eq!(offered_words(&trace, url, &asked), ["Linux Foundation"], "a decorated name is the asked word again");
        assert_eq!(another_word(&trace, url, &asked).as_deref(), Some("Linux Foundation"));
        // What the run asked, read by the trial's own reader: the route answered the same accounts, and the whole value
        // stands on one line of them, so it was never heard said back.
        let graph: unbrowse_learn::Graph = serde_json::from_value(serde_json::json!({ "provisional": false, "steps": [{ "exchange": 1, "method": "GET", "status": 200,
            "url": "https://social.example/api/v2/search?q={q}&limit=11", "needs_browser": false,
            "fields": [{ "loc": { "in": "query", "key": "q" }, "class": "input", "name": "q", "secret": false, "default": "linux" }] }] }))
        .unwrap();
        let route = Route::from_graph("r".into(), "search".into(), url.into(), graph).unwrap();
        let mut same = |_: &unbrowse_learn::Graph, _: &HashMap<String, String>| Some(answer.clone());
        assert_eq!(says_back(&route, &asked, "Linux ✅", &mut same), Some(false), "said back on one line only");
        // A word that adds one of its own, answered with records that say it, is said back.
        let mut its_own = |_: &unbrowse_learn::Graph, _: &HashMap<String, String>| Some(accounts(&["Linux Foundation", "Linux Foundation Events", "Linux Foundation Europe"]));
        assert_eq!(says_back(&route, &asked, "Linux Foundation", &mut its_own), Some(true));
    }

    /// What a walk a node kept offers as a second word, by source and in order: `UNBROWSE_WALK=<capture.jsonl>
    /// UNBROWSE_WALK_URL=<the page it walked> cargo test -p unbrowse-node-app what_a_kept_walk_offers -- --nocapture`.
    /// The capture is the owner's and stays outside the repository. Prints; it judges nothing.
    #[test]
    fn what_a_kept_walk_offers() {
        let (Some(capture), Some(url)) = (std::env::var_os("UNBROWSE_WALK").map(std::path::PathBuf::from), std::env::var("UNBROWSE_WALK_URL").ok()) else { return };
        let (dir, session) = (capture.parent().expect("a folder"), capture.file_stem().and_then(|s| s.to_str()).expect("a name"));
        let trace = trace_from_walk(dir, session).expect("the capture holds a walk");
        let asked: Vec<String> = walk_inputs(&url, &[]).into_iter().map(|i| i.value).collect();
        println!("asked {asked:?}");
        println!("the page's links and the answers' wordings: {:?}", offered_without_records(&trace, &url, &asked));
        println!("the words the answer's records share: {:?}", unbrowse_learn::lab::answer::shared_words(&trace, &url, &asked));
        println!("offered, in the order a trial asks them: {:?}", offered_words(&trace, &url, &asked));
    }

    /// The site says which pieces of a path are its address: asked for with one piece replaced, the page is gone
    /// for the route word and still a page for the value. The value is then named for the word before it. A site
    /// that answers the same for both, or does not answer, says nothing.
    #[test]
    fn a_piece_whose_replacement_is_no_page_is_the_address() {
        let url = "https://shop.example/search/iphone%2015/";
        let in_path = vec![("part0".to_string(), "search".to_string()), ("part1".to_string(), "iphone 15".to_string())];
        let mut site = |address: &str| Some(if address.contains("/search/") { 200 } else { 404 });
        let address = of_the_address(url, &in_path, &[], &mut site);
        assert_eq!(address, vec!["search".to_string()]);
        assert_eq!(renamed(url, in_path.clone(), &address), vec![("search".to_string(), "iphone 15".to_string())]);
        let mut all_gone = |_: &str| Some(404);
        assert!(of_the_address(url, &in_path, &[], &mut all_gone).is_empty(), "every replacement gone says nothing");
        let mut refused = |_: &str| Some(403);
        assert!(of_the_address(url, &in_path, &[], &mut refused).is_empty(), "a door says nothing");
        let mut silent = |_: &str| None;
        assert!(of_the_address(url, &in_path, &[], &mut silent).is_empty());
        assert!(of_the_address(url, &in_path[1..], &[], &mut site).is_empty(), "one piece has nothing to be told from");
        // A lone piece beside a value in the query: the page is still one for another query, and none without the piece.
        let page = "https://shop.example/search/?q=lamps";
        let lone = vec![("part0".to_string(), "search".to_string())];
        let mut by_query = |address: &str| Some(if address.contains("/search/") { 200 } else { 404 });
        assert_eq!(of_the_address(page, &lone, &["lamps".to_string()], &mut by_query), vec!["search".to_string()]);
        assert!(of_the_address(page, &lone, &[], &mut by_query).is_empty());
    }

    /// A proposer's answer is read for its word wherever it sits in what it wrote, and nothing else of it is used.
    #[test]
    fn a_proposers_word_is_read_from_its_answer() {
        assert_eq!(word_in(r#"{"second_word": "macbook air"}"#).as_deref(), Some("macbook air"));
        assert_eq!(word_in("Here you go:\n```json\n{\"second_word\": \" sofa \"}\n```").as_deref(), Some("sofa"));
        assert_eq!(word_in("I would search for a sofa"), None);
        assert_eq!(word_in(r#"{"second_word": ""}"#), None);
    }

    /// Once a site has said a word is its address, no reading of its paths takes that word for a value again: the
    /// page hands `search` on to its own call, and one walk would bind it.
    #[test]
    fn a_word_the_site_called_its_address_is_never_bound_again() {
        let url = "https://market.example/search/desk%20lamp/";
        let call = seen("POST", "https://market.example/api/find?kind=search&q=desk%20lamp", r#"{"kind":"search","results":[{"title":"desk lamp one"},{"title":"desk lamp two"}]}"#, false);
        let trace = Trace { exchanges: vec![seen("GET", url, "<html><body>desk lamp</body></html>", true), call], inputs: Vec::new() };
        let before = path_inputs(url, "search the market", &trace).0;
        assert!(before.iter().any(|(_, v)| v == "search"), "one walk takes the address word for a value: {before:?}");
        note_address(url, &["search".to_string()]);
        assert_eq!(path_inputs(url, "search the market", &trace).0, vec![("search".to_string(), "desk lamp".to_string())]);
    }

    /// A proposer's answer names a call of the first walk by its id; anything else names nothing.
    #[test]
    fn a_proposers_answer_names_a_call_of_the_first_walk() {
        assert_eq!(answer_in(r#"{"answer": "a:123", "why": "the list"}"#), Some(123));
        assert_eq!(answer_in("```json\n{\"answer\":\"a:7\"}\n```"), Some(7));
        assert_eq!(answer_in(r#"{"answer": "b:9"}"#), None, "a call of the second walk is not one the learn can keep");
        assert_eq!(answer_in(r#"{"answer": "GET shop.example/api"}"#), None);
        assert_eq!(answer_in("the search call"), None);
    }

    /// A route answers a word when its answer says the word back; a strip that answers the same for any word does
    /// not; and a route no word can be put into is not asked.
    #[test]
    fn a_route_answers_a_word_when_its_answer_says_it_back() {
        let graph: unbrowse_learn::Graph = serde_json::from_value(serde_json::json!({
            "provisional": false,
            "steps": [{ "exchange": 0, "method": "GET", "status": 200, "url": "https://shop.example/api/search?q={q}", "needs_browser": false,
                "fields": [{ "loc": { "in": "query", "key": "q" }, "class": "input", "name": "q", "secret": false, "default": "lamp", "optional": false }] }]
        }))
        .unwrap();
        let route = Route::from_graph("r".into(), "search".into(), "https://shop.example/".into(), graph).unwrap();
        let asked = vec!["lamp".to_string()];
        let mut hears = |_: &unbrowse_learn::Graph, i: &HashMap<String, String>| {
            let word = i.get("q").cloned().unwrap_or_default();
            Some(serde_json::json!({ "results": [{ "title": format!("Brass {word} one") }, { "title": format!("Glass {word} two") }, { "title": "Wall clock" }] }))
        };
        assert_eq!(says_back(&route, &asked, "kettle", &mut hears), Some(true));
        let mut strip = |_: &unbrowse_learn::Graph, _: &HashMap<String, String>| Some(serde_json::json!({ "items": [{ "name": "Garden chair" }, { "name": "Desk fan" }] }));
        assert_eq!(says_back(&route, &asked, "kettle", &mut strip), Some(false));
        let mut silent = |_: &unbrowse_learn::Graph, _: &HashMap<String, String>| None;
        assert_eq!(says_back(&route, &asked, "kettle", &mut silent), None);
        assert_eq!(says_back(&route, &["other".to_string()], "kettle", &mut hears), None, "no input holds a word the page was asked");
    }
}
