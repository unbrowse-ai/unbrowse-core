//! Which call of a walk is the answer, from two walks of one page for two values (`docs/REBUILD.md`, section 6.4).
//!
//! One walk cannot tell a call that answers the caller from one that only carries the page's query: both send the
//! value, and both answer something. A second walk of the same page for another value is the experiment. A call the
//! page makes both times whose reply has nothing of its own beside the other's does not hear the caller, whatever it
//! is named and whatever it carries; one whose reply changes does, and the answer is the one of those that says its
//! own walk's value back on the most lines. The page itself is a candidate like any call.
//!
//! The properties are the node's two-walk experiment's (`told`, `says_back`, `speaks_against`, `answer_of_two` in the
//! node's `learn/experiment.rs`), asked of the engine's readers: a reply's JSON is [`Exchange::own_json`], a page is
//! [`crate::page::read`], and a call made again on the second walk is found by the lab's own [`place`] and
//! [`same_operation`], so another operation at a shared address is never held against it. Nothing here asks a site.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::lab::sighting::{place, same_operation, Walk};
use crate::trace::{Exchange, Trace};

/// An answer with fewer lines than this says too little to tell two answers apart.
pub const TOO_LITTLE_TO_TELL: usize = 5;

/// What an answer says, line by line, with the words it was asked struck out wherever they stand: an answer that only
/// says the ask back (in a title, in its own address) then reads the same for any word, and one whose every record
/// names the word still reads as its records. A line says something when it has four letters or more.
///
/// The learn crate's reader of the lines of an answer. The node's `learn.rs` holds the same reading (`said_lines`,
/// with `nothing_of_its_own` and `TOO_LITTLE_TO_TELL`), which the engine cannot call from here; that copy is the one
/// to retire by asking this one.
pub fn said_lines(v: &Value, words: &[&str]) -> BTreeSet<String> {
    crate::slots::json_leaves(v)
        .into_iter()
        .flat_map(|(_, leaf)| leaf.lines().map(|l| l.trim().to_lowercase()).collect::<Vec<_>>())
        .map(|l| words.iter().filter(|w| !w.is_empty()).fold(l, |l, w| l.replace(&w.to_lowercase(), "\u{a7}")))
        .filter(|l| l.chars().filter(|c| c.is_alphabetic()).count() >= 4)
        .collect()
}

/// Whether `was` has nothing of its own beside `now`: a line or two may differ by a clock or an id, never the
/// records. A share of what the two have in common says little, since a results page is mostly its filters and its
/// menus whatever was asked.
pub fn nothing_of_its_own(was: &BTreeSet<String>, now: &BTreeSet<String>) -> bool {
    was.len() - was.intersection(now).count() <= (was.len() / 50).max(2)
}

/// What a second walk says of one call of the first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Told {
    /// The page made the call both times and its reply changed with the value.
    Hears,
    /// The page made the call both times and it answered the same.
    Deaf,
    /// The second walk has no such call, or the replies say too little to tell apart: nothing is learned of it.
    Unseen,
}

/// What a call answered, as two answers are compared: its data, or the page it rendered.
pub fn answer_of(e: &Exchange) -> Option<Value> {
    if let Some(v) = e.own_json() {
        return Some(v);
    }
    let body = e.response_body.as_deref().filter(|b| crate::page::is_markup(&e.response_mime, b))?;
    Some(crate::page::read(body, &e.url))
}

/// What each of two walks was asked that the other was not: the values they differ by under the same name. The
/// experiment chose both, so whatever differs is the caller's; a value both were asked (a guest count) was not
/// varied and is not struck out of anything.
pub fn apart(first: &Walk, second: &Walk) -> (Vec<String>, Vec<String>) {
    let mut out: (Vec<String>, Vec<String>) = Default::default();
    for (name, x) in &first.asked {
        if let Some((_, y)) = second.asked.iter().find(|(n, _)| n == name) {
            if x != y && !x.is_empty() && !y.is_empty() {
                out.0.push(x.clone());
                out.1.push(y.clone());
            }
        }
    }
    out
}

fn words(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

/// Call `i` of `first` made again on `second`: the lines of the first's reply, the words its page was asked struck
/// out, and the reply of the second walk's call of the same operation at the same place whose lines, struck the same
/// way, share the most with them. None for a call with no reply to compare; no reply of the second's when it made no
/// such call.
fn again(first: &Trace, i: usize, asked: &[String], second: &Trace, other: &[String]) -> Option<(BTreeSet<String>, Option<(BTreeSet<String>, Value)>)> {
    let e = &first.exchanges[i];
    let was = said_lines(&answer_of(e)?, &words(asked));
    let both: Vec<&str> = words(asked).into_iter().chain(words(other)).collect();
    let at = place(e, &words(asked));
    let nearest = second
        .exchanges
        .iter()
        .filter(|o| (200..300).contains(&o.status) && place(o, &words(other)) == at && same_operation(e, o, &both))
        .filter_map(answer_of)
        .map(|v| (said_lines(&v, &words(other)), v))
        .max_by_key(|(now, _)| was.intersection(now).count());
    Some((was, nearest))
}

/// What `second`, a walk of the same page asked `other`, says of call `i` of `first`, which was asked `asked`. Where
/// the page made the call more than once, the reply nearest the first's is the one it is held against.
pub fn told(first: &Trace, i: usize, asked: &[String], second: &Trace, other: &[String]) -> Told {
    match again(first, i, asked, second, other) {
        None => Told::Unseen,
        Some((was, _)) if was.len() < TOO_LITTLE_TO_TELL => Told::Unseen,
        Some((_, None)) => Told::Unseen,
        Some((was, Some((now, _)))) if nothing_of_its_own(&was, &now) => Told::Deaf,
        Some(_) => Told::Hears,
    }
}

/// How many lines of what call `i` answered say back what its page was asked.
pub fn says_back(trace: &Trace, i: usize, asked: &[String]) -> usize {
    let Some(answer) = answer_of(&trace.exchanges[i]) else { return 0 };
    saying(&said_lines(&answer, &[]), asked)
}

/// How many of `lines` say one value of `asked`, for the value said most. One character is a word in a script that
/// writes words so (`傘`); one Latin letter is not.
fn saying<'l>(lines: impl IntoIterator<Item = &'l String> + Clone, asked: &[String]) -> usize {
    let a_word = |a: &&String| a.chars().count() >= 2 || a.chars().any(|c| !c.is_ascii() && c.is_alphabetic());
    asked.iter().filter(a_word).map(|a| a.to_lowercase()).map(|a| lines.clone().into_iter().filter(|l| l.contains(&a)).count()).max().unwrap_or(0)
}

/// Of the lines that say back what call `i`'s page was asked ([`says_back`]), how many are the reply's own: the
/// second walk's reply to the same call does not hold them. A list of results says another word's results the
/// second time, where a menu or a map that lists the word as one of its own entries says that line on both walks,
/// whatever the second was asked, and changed between them for another reason if it changed at all. What the pick
/// reads ([`answer_of_two`]).
pub fn own_lines_back(first: &Trace, i: usize, asked: &[String], second: &Trace, other: &[String]) -> usize {
    let Some((_, Some((_, now)))) = again(first, i, asked, second, other) else { return 0 };
    let Some(answer) = answer_of(&first.exchanges[i]) else { return 0 };
    let theirs = said_lines(&now, &[]);
    let own: Vec<String> = said_lines(&answer, &[]).into_iter().filter(|l| !theirs.contains(l)).collect();
    saying(&own, asked)
}

/// Whether two walks speak against call `i` of the first as an answer: the second walk made it too, and either it
/// answered the same for both values, or its reply changed and still says nothing of its own of what its page was
/// asked (a map beside the results changes with the city and names no hotel; a menu that lists the word names it on
/// both walks). A call the second walk never made is not spoken against: the experiment says nothing of it.
pub fn speaks_against(first: &Trace, i: usize, asked: &[String], second: &Trace, other: &[String]) -> bool {
    match told(first, i, asked, second, other) {
        Told::Deaf => true,
        Told::Hears => own_lines_back(first, i, asked, second, other) < 2,
        Told::Unseen => false,
    }
}

/// The answer two walks agree on, of the first walk's `candidates` (each with whether it is the page itself): the one
/// the second walk also made, whose reply changed with the value, and which says back what its own page was asked
/// on the most lines of its own ([`own_lines_back`]): a line the other walk's reply also holds is no evidence that
/// the reply answered the value. A data call that says it back at least half as often as the best is taken before
/// the page (the same answer without the page around it), and of those one that reads (a GET) before one that sends
/// a body (a page often posts what it showed to a call that records it). None when no candidate both hears and says
/// its value back on two lines of its own or more: then two walks settled nothing.
pub fn answer_of_two(first: &Trace, candidates: &[(usize, bool)], asked: &[String], second: &Trace, other: &[String]) -> Option<usize> {
    settle_of_two(first, candidates, asked, second, other).ok()
}

/// Why two walks settle no answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unsettled {
    /// Fewer than two walks: one cannot tell a call that answers the caller from one that carries the page's query.
    OneWalk,
    /// The two walks were asked the same: nothing differed for a reply to change with.
    AskedAlike,
    /// No call of the first walk's reply changed with the value: `deaf` answered the same on both walks, and the
    /// second walk never made the rest, or their replies say too little to tell apart.
    NoneHeard { deaf: usize },
    /// `heard` calls' replies changed with the value, and none says it back on two lines of its own: the most any
    /// said was `most`.
    NoneSaysItBack { heard: usize, most: usize },
}

impl std::fmt::Display for Unsettled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unsettled::OneWalk => write!(f, "one walk cannot say which call answers the caller"),
            Unsettled::AskedAlike => write!(f, "the two walks were asked the same, so no reply could change with the value"),
            Unsettled::NoneHeard { deaf } => write!(f, "no reply changed with the value ({deaf} answered the same on both walks; the second walk never made the rest, or they say too little)"),
            Unsettled::NoneSaysItBack { heard, most } => write!(f, "{heard} replies changed with the value, and none says it back on two lines of its own (the most was {most})"),
        }
    }
}

/// [`answer_of_two`], saying why when the two walks settle nothing.
pub fn settle_of_two(first: &Trace, candidates: &[(usize, bool)], asked: &[String], second: &Trace, other: &[String]) -> Result<usize, Unsettled> {
    if asked.is_empty() {
        return Err(Unsettled::AskedAlike);
    }
    let told: Vec<(usize, bool, Told)> = candidates.iter().map(|(i, page)| (*i, *page, told(first, *i, asked, second, other))).collect();
    let deaf = told.iter().filter(|(_, _, t)| *t == Told::Deaf).count();
    let lines: Vec<(usize, bool, usize)> = told.iter().filter(|(_, _, t)| *t == Told::Hears).map(|(i, page, _)| (*i, *page, own_lines_back(first, *i, asked, second, other))).collect();
    if lines.is_empty() {
        return Err(Unsettled::NoneHeard { deaf });
    }
    let heard: Vec<(usize, bool, usize)> = lines.iter().copied().filter(|(_, _, lines)| *lines >= 2).collect();
    let Some(most) = heard.iter().map(|(_, _, lines)| *lines).max() else {
        return Err(Unsettled::NoneSaysItBack { heard: lines.len(), most: lines.iter().map(|(_, _, n)| *n).max().unwrap_or(0) });
    };
    let reads = |i: usize| first.exchanges[i].method.eq_ignore_ascii_case("GET");
    let call = heard.iter().filter(|(_, page, lines)| !page && lines * 2 >= most).max_by_key(|(i, _, lines)| (reads(*i), *lines));
    let (i, _, _) = call.or_else(|| heard.iter().max_by_key(|(_, _, lines)| *lines)).expect("a call heard and said it back");
    Ok(*i)
}

/// Every call of a walk that may be its answer, each with whether it is the page itself: whatever answered, the
/// main frame's own documents among them.
pub fn candidates(trace: &Trace) -> Vec<(usize, bool)> {
    trace.exchanges.iter().enumerate().filter(|(_, e)| (200..300).contains(&e.status)).map(|(i, e)| (i, e.is_main_document())).collect()
}

/// Which call of the first walk is the answer, with the second as the experiment: [`answer_of_two`] over every call
/// of the first ([`candidates`]). None with fewer than two walks, or when the two settle nothing.
pub fn answer(walks: &[Walk]) -> Option<usize> {
    settle(walks).ok()
}

/// [`answer`], saying why when the walks settle nothing.
pub fn settle(walks: &[Walk]) -> Result<usize, Unsettled> {
    let [first, second, ..] = walks else { return Err(Unsettled::OneWalk) };
    let (asked, other) = apart(first, second);
    settle_of_two(first.trace, &candidates(first.trace), &asked, second.trace, &other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lab::sighting::tests::{call, trace, walk};

    fn records(word: &str) -> String {
        // What a search finds is other things for another word, not the same names with the word swapped.
        let kinds = if word == "brass" { ["table lamp", "door knocker", "candle holder", "picture frame"] } else { ["mixing bowl", "storage jar", "flower vase", "water carafe"] };
        let rows: Vec<String> = (0..12).map(|n| format!(r#"{{"id":{n},"title":"{word} {} number {n}"}}"#, kinds[n % 4])).collect();
        format!(r#"{{"query":"{word}","results":[{}]}}"#, rows.join(","))
    }

    const STRIP: &str = r#"{"title":"You may also like","items":[{"name":"Garden chair"},{"name":"Desk fan"},{"name":"Wall clock"},{"name":"Door mat"},{"name":"Coat rack"}]}"#;

    fn get(url: &str, reply: &str) -> Exchange {
        call("GET", url, &[], None, reply)
    }

    /// The page itself, as the main frame loaded it: the records as a list of links, `rows` of them.
    fn page(word: &str, rows: usize) -> Exchange {
        let kinds = if word == "brass" { ["table lamp", "door knocker", "candle holder", "picture frame"] } else { ["mixing bowl", "storage jar", "flower vase", "water carafe"] };
        let body: String = (0..rows).map(|n| format!("<li><a href='/p/{word}{n}'>{word} {} number {n}</a></li>", kinds[n % 4])).collect();
        let mut e = get(&format!("https://shop.example/s?q={word}"), &format!("<html><body><main><h1>Results</h1><ul>{body}</ul></main></body></html>"));
        e.response_mime = "text/html".into();
        e.resource_type = Some("Document".into());
        e.main_frame = Some(true);
        e
    }

    fn of(word: &str) -> Vec<String> {
        vec![word.to_string()]
    }

    /// The search call answers each value with its own records; the recommendations strip carries the page's query
    /// like every call of the page and answers the same; a call the second walk never made says nothing.
    #[test]
    fn a_second_walk_says_which_calls_hear_the_caller() {
        let walked = |word: &str, extra: bool| {
            let mut calls = vec![get(&format!("https://shop.example/api/search?q={word}"), &records(word)), get(&format!("https://shop.example/api/strip?q={word}"), STRIP)];
            if extra {
                calls.push(get(&format!("https://shop.example/api/once?q={word}"), &records(word)));
            }
            trace(calls)
        };
        let (first, second) = (walked("brass", true), walked("glass", false));
        assert_eq!(told(&first, 0, &of("brass"), &second, &of("glass")), Told::Hears);
        assert_eq!(told(&first, 1, &of("brass"), &second, &of("glass")), Told::Deaf);
        assert_eq!(told(&first, 2, &of("brass"), &second, &of("glass")), Told::Unseen);
    }

    /// The answer is the call both walks make whose reply changes with the value and says its own walk's value back:
    /// the search, over the page that holds the same records around a shell, and over a strip that answers the same
    /// for both. The page itself is a candidate, and is the answer when no call holds the records; with nothing
    /// that hears, nothing is settled.
    #[test]
    fn two_walks_agree_on_the_call_that_answers_and_the_page_is_one_of_the_calls() {
        let walked = |word: &str, search: bool, rows: usize| {
            let mut calls = vec![page(word, rows)];
            if search {
                calls.push(get(&format!("https://shop.example/api/search?q={word}"), &records(word)));
            }
            calls.push(get(&format!("https://shop.example/api/strip?q={word}"), STRIP));
            trace(calls)
        };
        let answer_of_walks = |first: &Trace, second: &Trace| answer(&[walk(first, &[("q", "brass")]), walk(second, &[("q", "glass")])]);
        assert_eq!(answer_of_walks(&walked("brass", true, 12), &walked("glass", true, 12)), Some(1), "the call, over the page around it");
        assert_eq!(answer_of_walks(&walked("brass", false, 12), &walked("glass", false, 12)), Some(0), "the page, when it alone holds the records");
        assert_eq!(answer_of_walks(&walked("brass", false, 0), &walked("glass", false, 0)), None, "nothing hears: nothing is settled");
        assert_eq!(candidates(&walked("brass", true, 12)), [(0, true), (1, false), (2, false)], "the main frame's document is the page");

        // What the second walk speaks against: the strip that answers the same for both, never the search it bears
        // out, and never a call it did not make.
        let (one, two) = (walked("brass", true, 12), walked("glass", true, 12));
        assert!(speaks_against(&one, 2, &of("brass"), &two, &of("glass")) && !speaks_against(&one, 1, &of("brass"), &two, &of("glass")));
        assert!(!speaks_against(&one, 1, &of("brass"), &walked("glass", false, 12), &of("glass")), "a call the second walk never made is not spoken against");
    }

    /// A call that posts what the page showed says the value back as often as the search that read it: the call that
    /// reads is the answer.
    #[test]
    fn of_two_calls_that_say_as_much_the_one_that_reads_is_the_answer() {
        let walked = |word: &str| {
            trace(vec![
                get(&format!("https://shop.example/api/search?q={word}"), &records(word)),
                call("POST", "https://shop.example/api/seen/create", &[], Some(&format!(r#"{{"shown":"{word}"}}"#)), &records(word)),
            ])
        };
        let (first, second) = (walked("brass"), walked("glass"));
        assert_eq!(answer(&[walk(&first, &[("q", "brass")]), walk(&second, &[("q", "glass")])]), Some(0));
    }

    /// An answer that only says the ask back changes with the value and still has nothing of its own: the value is
    /// struck out before two replies are compared. And a call whose path carries the value is the same call.
    #[test]
    fn an_echo_is_deaf_and_a_value_in_the_path_is_the_same_call() {
        let echo = |word: &str| format!(r#"{{"query":"{word}","tracking":"search for {word} logged","shelf":"popular this week","hint":"try another word","note":"results may vary","zone":"header banner"}}"#);
        let walked = |word: &str| trace(vec![call("POST", &format!("https://shop.example/log?q={word}"), &[], None, &echo(word)), get(&format!("https://shop.example/find/{word}/list"), &records(word))]);
        let (first, second) = (walked("brass"), walked("glass"));
        assert_eq!(told(&first, 0, &of("brass"), &second, &of("glass")), Told::Deaf);
        assert_eq!(told(&first, 1, &of("brass"), &second, &of("glass")), Told::Hears);
    }

    /// At an address that answers every operation, the second walk's call of another operation is not the first's
    /// call made again: a menu that changed is not a search that heard.
    #[test]
    fn another_operation_at_the_same_address_is_not_the_call_made_again() {
        let gql = |op: &str, word: &str, reply: &str| call("POST", "https://shop.example/graphql", &[], Some(&format!(r#"{{"operationName":"{op}","variables":{{"q":"{word}"}}}}"#)), reply);
        let menu = |season: &str| format!(r#"{{"menu":["{season} garden chairs","{season} desk fans","{season} wall clocks","{season} door mats","{season} coat racks"]}}"#);
        let first = trace(vec![gql("Search", "brass", &records("brass"))]);
        let second = trace(vec![gql("Menu", "glass", &menu("winter"))]);
        assert_eq!(told(&first, 0, &of("brass"), &second, &of("glass")), Told::Unseen, "the second walk made no search");
        let second = trace(vec![gql("Menu", "glass", &menu("winter")), gql("Search", "glass", &records("glass"))]);
        assert_eq!(told(&first, 0, &of("brass"), &second, &of("glass")), Told::Hears);
    }

    /// A menu that lists the word among its own entries says it back on both walks, whatever the second was asked:
    /// none of those lines is its own. A list of results says the first word's results only the first time.
    #[test]
    fn a_line_both_walks_reply_with_is_not_a_line_of_its_own() {
        let menu = |season: &str| format!(r#"{{"menu":["{season} offers","brass fittings","glass shelves","garden chairs","desk fans","wall clocks"]}}"#);
        let walked = |word: &str, season: &str| trace(vec![get(&format!("https://shop.example/api/search?q={word}"), &records(word)), get(&format!("https://shop.example/api/menu?q={word}"), &menu(season))]);
        let (first, second) = (walked("brass", "summer"), walked("glass", "winter"));
        assert_eq!(told(&first, 1, &of("brass"), &second, &of("glass")), Told::Hears, "the menu changed with the season");
        assert_eq!((says_back(&first, 1, &of("brass")), own_lines_back(&first, 1, &of("brass"), &second, &of("glass"))), (1, 0));
        assert_eq!((says_back(&first, 0, &of("brass")), own_lines_back(&first, 0, &of("brass"), &second, &of("glass"))), (13, 13), "every line that says the word is the first walk's own");
    }

    /// A site's menu changed between the walks for another reason (the season) and lists the asked word among its
    /// entries on more lines than the results say it: it hears, by the letter, and says the word back more often.
    /// None of those lines is its own, and the results are the answer.
    #[test]
    fn a_reply_that_changed_for_another_reason_does_not_win_for_the_lines_it_shares() {
        let menu = |season: &str| {
            let entries: Vec<String> = (0..30).map(|n| format!(r#""brass and glass fittings, aisle {n}""#)).collect();
            format!(r#"{{"season":"{season} offers","menu":[{}]}}"#, entries.join(","))
        };
        let walked = |word: &str, season: &str| trace(vec![get(&format!("https://shop.example/api/menu?q={word}"), &menu(season)), get(&format!("https://shop.example/api/search?q={word}"), &records(word))]);
        let (first, second) = (walked("brass", "summer"), walked("glass", "winter"));
        assert_eq!(told(&first, 0, &of("brass"), &second, &of("glass")), Told::Hears, "the menu changed");
        assert!(says_back(&first, 0, &of("brass")) > says_back(&first, 1, &of("brass")), "and says the word on more lines than the results");
        assert_eq!(answer(&[walk(&first, &[("q", "brass")]), walk(&second, &[("q", "glass")])]), Some(1));
        assert!(speaks_against(&first, 0, &of("brass"), &second, &of("glass")));
        // The menu alone settles nothing: no reply says the word on lines of its own.
        let alone = |word: &str, season: &str| trace(vec![get(&format!("https://shop.example/api/menu?q={word}"), &menu(season))]);
        assert_eq!(answer(&[walk(&alone("brass", "summer"), &[("q", "brass")]), walk(&alone("glass", "winter"), &[("q", "glass")])]), None);
    }

    /// Where two walks settle nothing they say why: one walk, two walks asked alike, no reply that changed, or
    /// replies that changed and say the value on no line of their own.
    #[test]
    fn two_walks_that_settle_nothing_say_why() {
        let walked = |word: &str, reply: &str| trace(vec![get(&format!("https://shop.example/api/strip?q={word}"), reply)]);
        let (first, second) = (walked("brass", STRIP), walked("glass", STRIP));
        assert_eq!(settle(&[walk(&first, &[("q", "brass")])]), Err(Unsettled::OneWalk));
        assert_eq!(settle(&[walk(&first, &[("q", "brass")]), walk(&second, &[("q", "brass")])]), Err(Unsettled::AskedAlike));
        assert_eq!(settle(&[walk(&first, &[("q", "brass")]), walk(&second, &[("q", "glass")])]), Err(Unsettled::NoneHeard { deaf: 1 }));
        let changed = |n: usize| format!(r#"{{"items":["garden chair {n}","desk fan {n}","wall clock {n}","door mat {n}","coat rack {n}"]}}"#);
        let (first, second) = (walked("brass", &changed(1)), walked("glass", &changed(2)));
        assert_eq!(settle(&[walk(&first, &[("q", "brass")]), walk(&second, &[("q", "glass")])]), Err(Unsettled::NoneSaysItBack { heard: 1, most: 0 }));
    }

    /// What two walks were asked apart is what differs between them under one name; what both were asked is not.
    #[test]
    fn what_two_walks_were_asked_apart_is_what_differs_under_one_name() {
        let t = trace(vec![]);
        let (a, b) = (walk(&t, &[("q", "brass"), ("adults", "2")]), walk(&t, &[("q", "glass"), ("adults", "2")]));
        assert_eq!(apart(&a, &b), (of("brass"), of("glass")));
    }

    /// The lines of an answer are its leaves' lines in small letters, the words it was asked struck out, and only
    /// those that say something: four letters or more.
    #[test]
    fn the_lines_of_an_answer_strike_the_words_it_was_asked() {
        let lines = said_lines(&serde_json::json!({"title": "Brass lamps\nfor the hall", "n": 12, "tag": "ok", "who": "brass"}), &["brass"]);
        assert_eq!(lines.into_iter().collect::<Vec<_>>(), ["for the hall", "\u{a7} lamps"]);
    }
}
