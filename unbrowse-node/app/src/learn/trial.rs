//! A route is kept on the site's word, for two values, not on one page load's.
//!
//! A walk shows what one page sent for one value. That is a proposal about the site, not the site's capability: a
//! page may show a special view for the word it was asked and never send the call that answers every word. So the
//! learner asks the site. It takes another word from the page itself, calls the kept route with it over plain HTTP,
//! and reads whether the answer says that word back. A route that does not answer it gives way to the call the page
//! makes for that word, when the site answers that call for this page's word too. Generation proposes (the word, the
//! other call); the engine applies; the site verifies. Reads only, at learn time, never in the call path.

use super::*;

/// Another word the page offers where it was asked `asked`, read from the walk. First, the page's own links to
/// itself with another value in the asked one's place (related searches, a "did you mean"): the address is the
/// site's own, so the word is one it answers. Then a longer wording of the asked word that an answer in the walk
/// offers (a suggestion, a completion). None when the walk offers neither.
pub(super) fn another_word(trace: &Trace, url: &str, asked: &[String]) -> Option<String> {
    let page = url::Url::parse(url).ok()?;
    let a_word = |w: &str| (2..=40).contains(&w.chars().count()) && w.chars().any(char::is_alphabetic) && !unbrowse_learn::slots::is_flag(w) && !w.contains(['/', '<', '>', '{', '"']);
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
    if let Some((word, _)) = linked.iter().max_by_key(|(_, n)| *n) {
        return Some(word.clone());
    }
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
    trace
        .exchanges
        .iter()
        .filter(|e| !e.is_main_document())
        .filter_map(|e| e.own_json())
        .flat_map(|v| unbrowse_learn::slots::json_leaves(&v).into_iter().map(|(_, leaf)| leaf).collect::<Vec<_>>())
        .find(|leaf| a_word(leaf) && longer(leaf))
}

/// What a proposer is asked for a second word: a search a person would plainly make on this site that has nothing to
/// do with the first, so the page it leads to is the site's ordinary one and not a view made for the first word.
const SECOND_WORD: &str = "A website was asked for one thing. Propose one other thing a person would plainly ask this same page for, from a different category altogether (not the same kind of product, place or topic), so the site's ordinary answer is seen and not a view special to the first word; the call the page answered the first word with is named, and its name may say what was special. Answer with JSON only: {\"second_word\": \"...\"}. One to three plain words, in the language of the first.";

/// A second word from the proposer the owner configured (`UNBROWSE_PROPOSE_PROGRAM`: a command that reads the ask as
/// JSON on stdin and answers JSON), when there is one. It is told the goal, the page, what the page was asked and
/// the words the site itself offers; it is told nothing the session holds. Generation proposes: the word is only
/// ever used to ask the site, and what the site answers decides.
fn proposed_word(url: &str, goal: &str, asked: &[String], offered: &[String], kept: &Route) -> Option<String> {
    let command = std::env::var("UNBROWSE_PROPOSE_PROGRAM").ok().filter(|c| !c.trim().is_empty())?;
    let page = url::Url::parse(url).ok().map(|u| format!("{}{}", u.host_str().unwrap_or_default(), u.path()))?;
    // What the page answered the first word with, by its call's own name: a proposer that sees a view special to
    // the first word (`certified-search`, `flights`) can name a word that leaves it.
    let ask = serde_json::json!({ "ask": "second_word", "instruction": SECOND_WORD, "goal": goal, "page": page, "asked": asked, "the_site_offers": offered,
        "the_page_answered_with": { "call": format!("{} {}", kept.method, kept.path.split('?').next().unwrap_or_default()), "said": kept.fields.iter().take(8).collect::<Vec<_>>() } });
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
/// With one piece, or when every replacement is gone or none is, nothing is concluded. `status_of` is the site's
/// status for an address, None when it did not answer.
pub(super) fn of_the_address(url: &str, in_path: &[(String, String)], status_of: &mut impl FnMut(&str) -> Option<u16>) -> Vec<String> {
    if in_path.len() < 2 {
        return Vec::new();
    }
    let gone: Vec<(String, Option<bool>)> = in_path
        .iter()
        .map(|(_, value)| {
            let there = experiment::for_another_word(url, std::slice::from_ref(value), NOBODYS_WORD).and_then(|other| status_of(&other));
            (value.clone(), there.map(|status| matches!(status, 404 | 410)))
        })
        .collect();
    let (is_gone, stays) = (gone.iter().any(|(_, g)| *g == Some(true)), gone.iter().any(|(_, g)| *g == Some(false)));
    if !(is_gone && stays) {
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
    let address = of_the_address(url, &in_path, &mut status_of);
    if address.is_empty() {
        return in_path;
    }
    eprintln!("   [trial] {} of the path {} the page's address, not the caller's: the site has no page without {}", address.join(", "), if address.len() == 1 { "is" } else { "are" }, if address.len() == 1 { "it" } else { "them" });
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
fn asks_the_site(graph: &unbrowse_learn::Graph, inputs: &HashMap<String, String>) -> Option<serde_json::Value> {
    let mut client = unbrowse_learn::RouteClient::new(graph.clone()).with_chrome_transport().with_session_store(store::jars_dir());
    client.call_with_ledger(inputs).0.ok()
}

/// `route`, just learned from walk `walk` of `url`, held to a second word. Answering it, the route is marked as
/// having said it back. Not answering it, the page is walked for that word; the call that walk picks is kept in
/// `route`'s place when the site answers it for this page's word too, and dropped when it does not. With no other
/// word on the page, or a route that cannot be asked, `route` stands as it was.
#[allow(clippy::too_many_arguments)]
pub(super) fn with_another_word(walks: &Walks, mut route: Route, walk: &str, url: &str, goal: &str, id: &str, who: &str, in_path: &[(String, String)]) -> Route {
    // Only the words are wanted here, not what the walk made of them: no exchanges are read.
    let asked: Vec<String> = walk_inputs(url, in_path, &[]).into_iter().map(|i| i.value).collect();
    let word = {
        let guard = walks.0.locked();
        let Some(w) = guard.get(walk) else { return route };
        // A proposer's word first, when one is configured: it can name a search of another kind, where the page's
        // own offers stay close to what it was asked. Else a word the page offers.
        let offered: Vec<String> = another_word(&w.trace, url, &asked).into_iter().collect();
        match proposed_word(url, goal, &asked, &offered, &route).or_else(|| offered.first().cloned()) {
            Some(word) => word,
            None => return route,
        }
    };
    match says_back(&route, &asked, &word, &mut asks_the_site) {
        None => route,
        Some(true) => {
            eprintln!("   [trial] {} {} answers \"{word}\" too", route.method, route.site);
            route.heard.said_back = Some(word);
            let _ = store::save_route(&route);
            route
        }
        Some(false) => {
            eprintln!("   [trial] {} {} does not answer \"{word}\": walking the page for it", route.method, route.site);
            match from_the_page_for(walks, &route, url, goal, id, who, &asked, &word) {
                Some(other) => {
                    if other.id != route.id {
                        let _ = store::delete_route(&route.id);
                    }
                    other
                }
                None => route,
            }
        }
    }
}

/// The call the page makes for `word`, kept as a route, when the site answers it for the first page's words too
/// (`asked`): a call found on one walk, verified on the other's value. None, with nothing kept, otherwise.
#[allow(clippy::too_many_arguments)]
fn from_the_page_for(walks: &Walks, first: &Route, url: &str, goal: &str, id: &str, who: &str, asked: &[String], word: &str) -> Option<Route> {
    let other_url = experiment::for_another_word(url, asked, word)?;
    let view = walk_as(walks, &other_url, &format!("{id}c"), who, &|_| {}).ok()?;
    let (index, in_path) = {
        let guard = walks.0.locked();
        let trace = &guard.get(&view.walk)?.trace;
        // What the caller's is, between two addresses of one page, is what they differ by: a word of the address is
        // in both.
        let (_, differs) = experiment::asked_apart(url, &other_url);
        let in_path: Vec<(String, String)> = path_inputs(&other_url, goal, trace).0.into_iter().filter(|(_, value)| differs.contains(value)).collect();
        let query_values = asked_values(&other_url, &in_path);
        let scores = rule_scores(trace, &view, goal, &query_values, &[]);
        let shown = page_shown(&trace.exchanges, &other_url, &[]);
        let passes = |i: usize| may_answer(trace, i, goal, &other_url, &query_values, &shown, &view.site);
        (walk_pick(trace, &view, goal, &query_values, scores, &passes, None)?.0, in_path)
    };
    let other = keep_as(walks, &view.walk, index, goal, &in_path, who, true).ok()?;
    // The same call again is no other call: the first route already did not answer this word.
    let same = other.method == first.method && other.site == first.site && other.path == first.path;
    let (was, now) = experiment::asked_apart(url, &other_url);
    let verified = !same && was.first().is_some_and(|first_word| says_back(&other, &now, first_word, &mut asks_the_site) == Some(true));
    if !verified {
        // A route is named for its call: the same call learned again took the first route's place in the store, so
        // the first is put back as it was; another call is dropped.
        let _ = if other.id == first.id { store::save_route(first).map(|_| ()) } else { store::delete_route(&other.id).map(|_| ()) };
        return None;
    }
    eprintln!("   [trial] {} {}{} answers both \"{word}\" and this page's word: kept in its place", other.method, other.site, other.path.chars().take(50).collect::<String>());
    let mut other = other;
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

    /// The site says which pieces of a path are its address: asked for with one piece replaced, the page is gone
    /// for the route word and still a page for the value. The value is then named for the word before it. A site
    /// that answers the same for both, or does not answer, says nothing.
    #[test]
    fn a_piece_whose_replacement_is_no_page_is_the_address() {
        let url = "https://shop.example/search/iphone%2015/";
        let in_path = vec![("part0".to_string(), "search".to_string()), ("part1".to_string(), "iphone 15".to_string())];
        let mut site = |address: &str| Some(if address.contains("/search/") { 200 } else { 404 });
        let address = of_the_address(url, &in_path, &mut site);
        assert_eq!(address, vec!["search".to_string()]);
        assert_eq!(renamed(url, in_path.clone(), &address), vec![("search".to_string(), "iphone 15".to_string())]);
        let mut all_gone = |_: &str| Some(404);
        assert!(of_the_address(url, &in_path, &mut all_gone).is_empty(), "every replacement gone says nothing");
        let mut refused = |_: &str| Some(403);
        assert!(of_the_address(url, &in_path, &mut refused).is_empty(), "a door says nothing");
        let mut silent = |_: &str| None;
        assert!(of_the_address(url, &in_path, &mut silent).is_empty());
        assert!(of_the_address(url, &in_path[1..], &mut site).is_empty(), "one piece has nothing to be told from");
    }

    /// A proposer's answer is read for its word wherever it sits in what it wrote, and nothing else of it is used.
    #[test]
    fn a_proposers_word_is_read_from_its_answer() {
        assert_eq!(word_in(r#"{"second_word": "macbook air"}"#).as_deref(), Some("macbook air"));
        assert_eq!(word_in("Here you go:\n```json\n{\"second_word\": \" sofa \"}\n```").as_deref(), Some("sofa"));
        assert_eq!(word_in("I would search for a sofa"), None);
        assert_eq!(word_in(r#"{"second_word": ""}"#), None);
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

    /// The second word came from the page as the owner's session saw it: an agent shown the route learns that there
    /// was one, not which, whether or not the route carries anything else of the session's.
    #[test]
    fn an_agent_is_never_shown_the_second_word() {
        let graph: unbrowse_learn::Graph = serde_json::from_value(serde_json::json!({
            "provisional": false,
            "steps": [{ "exchange": 0, "method": "GET", "status": 200, "url": "https://shop.example/api/search?q={q}", "needs_browser": false,
                "fields": [{ "loc": { "in": "query", "key": "q" }, "class": "input", "name": "q", "secret": false, "default": "lamp", "optional": false }] }]
        }))
        .unwrap();
        let mut route = Route::from_graph("r".into(), "search".into(), "https://shop.example/".into(), graph).unwrap();
        route.heard.said_back = Some("lamp for the flat on Elm Row".into());
        for session_gave in [false, true] {
            route.session_gave = session_gave;
            let shown = serde_json::to_string(&route.shown_to_an_agent()).unwrap();
            assert!(!shown.contains("Elm Row") && shown.contains("{word}"), "{shown}");
        }
        route.heard.said_back = None;
        assert_eq!(route.shown_to_an_agent().heard.said_back, None);
    }
}
