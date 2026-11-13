//! Every sighting of one call, across the walks of a learn.

use std::collections::BTreeMap;

use crate::trace::{Exchange, Trace};

/// One walk of a page, and what was true when it was made.
pub struct Walk<'a> {
    pub trace: &'a Trace,
    /// What the page was asked, by name: the same names on every walk of one page.
    pub asked: Vec<(String, String)>,
    /// Which session walked. Two walks of one learn share a session: they differ in what was asked and in the
    /// time, and a value that is the same on both may still be that session's alone.
    pub session: u32,
}

impl Walk<'_> {
    fn words(&self) -> Vec<&str> {
        self.asked.iter().map(|(_, v)| v.as_str()).collect()
    }
}

/// What a second walk of a page was asked, under the names the first walk was asked by (`asked`): the first walk's
/// page is at `first`, the second's at `second`. A name the second address asks by itself (`trace::asked_pairs`)
/// takes the value it asks there. A value that is a piece of the first address's path (`slots::piece_holds`: as it
/// is, or written the way a form writes it, or inside marks the site puts around it, `/search/chicken-`) takes the
/// piece at the same place in the second, read the same way. Anything else was asked the same on both.
pub fn asked_again(first: &url::Url, asked: &[(String, String)], second: &url::Url) -> Vec<(String, String)> {
    let theirs = crate::trace::asked_pairs(second);
    let pieces = |u: &url::Url| -> Vec<String> { u.path_segments().map(|s| s.map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy().into_owned()).collect()).unwrap_or_default() };
    let (ours, again) = (pieces(first), pieces(second));
    asked
        .iter()
        .map(|(name, value)| {
            if let Some((_, v)) = theirs.iter().find(|(k, _)| k == name) {
                return (name.clone(), v.clone());
            }
            let found = ours.iter().enumerate().find_map(|(at, piece)| piece_again(piece, value, again.get(at)?));
            (name.clone(), found.unwrap_or_else(|| value.clone()))
        })
        .collect()
}

/// Where `piece` of the first address holds `value`, the value its counterpart `there` holds in the same way: the
/// whole piece, the piece read the way a form writes a value (`slots::plus_spaced`), or what stands inside the same
/// marks the site put around it in the first. None when `piece` does not hold `value`.
fn piece_again(piece: &str, value: &str, there: &str) -> Option<String> {
    let read = |held: &str, there: &str| -> Option<String> {
        if held.eq_ignore_ascii_case(value) {
            Some(there.to_string())
        } else if crate::slots::piece_holds(held, value) {
            Some(crate::slots::plus_spaced(there).unwrap_or_else(|| there.to_string()))
        } else {
            None
        }
    };
    if let Some(found) = read(piece, there) {
        return Some(found);
    }
    // The site's marks around the word: what is not a letter or a digit at either end of the piece.
    let core = piece.trim_matches(|c: char| !c.is_alphanumeric());
    if core.is_empty() || core == piece {
        return None;
    }
    let (before, after) = piece.split_once(core).map(|(b, a)| (b.to_string(), a.to_string()))?;
    let inside = there.strip_prefix(before.as_str()).and_then(|t| t.strip_suffix(after.as_str())).unwrap_or_else(|| there.trim_matches(|c: char| !c.is_alphanumeric()));
    read(core, inside)
}

/// What differed between the walks a value was seen on. The time always did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Axes {
    /// What the page was asked.
    pub word: bool,
    /// The session that walked.
    pub session: bool,
}

/// What differed between `walks`, taken together.
pub fn axes(walks: &[Walk]) -> Axes {
    let Some(first) = walks.first() else { return Axes::default() };
    Axes { word: walks.iter().any(|w| w.asked != first.asked), session: walks.iter().any(|w| w.session != first.session) }
}

/// A call's method, host and path, with what its walk was asked struck out of the path: the same call made for
/// another value (`/search/chicken-`, `/search/pasta-`) has the same place.
pub fn place(e: &Exchange, asked: &[&str]) -> String {
    let path = percent_encoding::percent_decode_str(e.url.path()).decode_utf8_lossy().to_lowercase();
    let path = asked.iter().filter(|v| v.chars().count() >= 2).fold(path, |p, v| p.replace(&v.to_lowercase(), "\u{a7}"));
    format!("{} {}{}", e.method, e.url.host_str().unwrap_or_default(), path)
}

/// Whether two requests at one place are the same operation. An API that answers every operation at one address
/// tells them apart by a value that reads as a name (letters, no digits) under a key both send: where those
/// differ, the calls differ. What the walks were asked is struck out of a value first, so a value that holds the
/// word (the page's own address, sent along) is the same value on a walk for another word. A cursor or a filter's
/// choice may differ, and so may a key only one of them sends, when what it holds is no name.
pub fn same_operation(a: &Exchange, b: &Exchange, asked: &[&str]) -> bool {
    let struck = |v: &str| asked.iter().filter(|w| w.chars().count() >= 2).fold(v.to_lowercase(), |s, w| s.replace(&w.to_lowercase(), "\u{a7}"));
    let name = |v: &str| v.chars().any(char::is_alphabetic) && !v.chars().any(|c| c.is_ascii_digit());
    let another = |x: &str, y: &str| {
        let (x, y) = (struck(x), struck(y));
        x != y && name(&x) && name(&y)
    };
    let query = |e: &Exchange| e.url.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect::<BTreeMap<_, _>>();
    let (qa, qb) = (query(a), query(b));
    if qa.iter().any(|(k, v)| qb.get(k).is_some_and(|w| another(v, w))) {
        return false;
    }
    let only = |x: &BTreeMap<String, String>, y: &BTreeMap<String, String>| x.iter().filter(|(k, _)| !y.contains_key(*k)).all(|(_, v)| !name(&struck(v)));
    if !(only(&qa, &qb) && only(&qb, &qa)) {
        return false;
    }
    let json = |e: &Exchange| e.request_body.as_deref().and_then(|b| serde_json::from_str::<serde_json::Value>(b).ok());
    match (json(a), json(b)) {
        (Some(serde_json::Value::Object(ja)), Some(serde_json::Value::Object(jb))) => {
            !ja.iter().any(|(k, va)| matches!((va, jb.get(k)), (serde_json::Value::String(x), Some(serde_json::Value::String(y))) if another(x, y)))
        }
        _ => true,
    }
}

/// Where each walk made the call the first walk made at `at`: `at` itself for the first, and for each other walk
/// the answered call of the same operation that sends the most of what the first sent, the earliest of those that
/// tie (a later repeat of a call is its next page). None for a walk that never made it.
pub fn sightings(walks: &[Walk], at: usize) -> Vec<Option<usize>> {
    let Some(first) = walks.first() else { return Vec::new() };
    let Some(call) = first.trace.exchanges.get(at) else { return vec![None; walks.len()] };
    let here = place(call, &first.words());
    let sent = crate::slots::slots(call);
    let mut out = vec![Some(at)];
    for walk in &walks[1..] {
        let asked: Vec<&str> = first.words().into_iter().chain(walk.words()).collect();
        let mut best: Option<(usize, usize)> = None;
        for (i, e) in walk.trace.exchanges.iter().enumerate() {
            if !(200..300).contains(&e.status) || place(e, &walk.words()) != here || !same_operation(call, e, &asked) {
                continue;
            }
            let theirs = crate::slots::slots(e);
            let agree = sent.iter().filter(|s| theirs.iter().any(|t| t.loc == s.loc && t.value == s.value)).count();
            if best.is_none_or(|(most, _)| agree > most) {
                best = Some((agree, i));
            }
        }
        out.push(best.map(|(_, i)| i));
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn call(method: &str, url: &str, headers: &[(&str, &str)], body: Option<&str>, reply: &str) -> Exchange {
        Exchange {
            method: method.into(),
            url: url.parse().unwrap(),
            request_headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            request_body: body.map(String::from),
            status: 200,
            response_headers: vec![("date".into(), "Wed, 11 Nov 2026 12:00:00 GMT".into())],
            response_body: Some(reply.into()),
            response_mime: "application/json".into(),
            resource_type: Some("XHR".into()),
            main_frame: None,
        }
    }

    pub(crate) fn trace(exchanges: Vec<Exchange>) -> Trace {
        Trace { exchanges, inputs: vec![] }
    }

    pub(crate) fn walk<'a>(trace: &'a Trace, asked: &[(&str, &str)]) -> Walk<'a> {
        Walk { trace, asked: asked.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), session: 1 }
    }

    /// The same call is found again in a walk for another value, though its path holds the value and another
    /// operation shares its address.
    #[test]
    fn a_call_is_found_again_in_a_walk_for_another_word() {
        let gql = |op: &str, word: &str| call("POST", "https://shop.example/graphql", &[], Some(&format!(r#"{{"operationName":"{op}","variables":{{"q":"{word}"}}}}"#)), "{}");
        let first = trace(vec![gql("Menu", "x"), gql("Search", "lamp"), call("GET", "https://shop.example/find/lamp-/all", &[], None, "{}")]);
        let second = trace(vec![call("GET", "https://shop.example/find/desk-/all", &[], None, "{}"), gql("Search", "desk"), gql("Menu", "x")]);
        let walks = [walk(&first, &[("q", "lamp")]), walk(&second, &[("q", "desk")])];
        assert_eq!(sightings(&walks, 1), [Some(1), Some(1)], "the search, not the menu at the same address");
        assert_eq!(sightings(&walks, 2), [Some(2), Some(0)], "the word in the path is struck out of the place");
        assert_eq!(sightings(&walks, 0), [Some(0), Some(2)]);
        let alone = trace(vec![call("GET", "https://shop.example/other", &[], None, "{}")]);
        assert_eq!(sightings(&[walk(&first, &[("q", "lamp")]), walk(&alone, &[("q", "desk")])], 1), [Some(1), None]);
    }

    /// A value that holds what the page was asked (the page's own address, sent along with the call) is the same
    /// value on a walk for another word: it does not make the call another operation.
    #[test]
    fn a_value_that_holds_the_word_does_not_make_another_operation() {
        let resource = |word: &str| call("GET", &format!("https://pins.example/resource/get/?source_url=%2Fsearch%2Fpins%2F%3Fq%3D{word}%26rs%3Dtyped&kind=search"), &[], None, "{}");
        let (first, second) = (trace(vec![resource("garden")]), trace(vec![resource("coffee")]));
        assert_eq!(sightings(&[walk(&first, &[("q", "garden")]), walk(&second, &[("q", "coffee")])], 0), [Some(0), Some(0)]);
        let other = trace(vec![call("GET", "https://pins.example/resource/get/?source_url=%2Fsearch%2Fpins%2F%3Fq%3Dcoffee%26rs%3Dtyped&kind=related", &[], None, "{}")]);
        assert_eq!(sightings(&[walk(&first, &[("q", "garden")]), walk(&other, &[("q", "coffee")])], 0), [Some(0), None], "a name that differs is still another call");
    }

    /// Where a walk made the call more than once, the sighting is the one that sends the most of what the first
    /// walk sent, and the earliest of those: a later repeat is the next page.
    #[test]
    fn of_a_calls_repeats_the_one_most_like_the_first_walks_is_its_sighting() {
        let page = |word: &str, n: &str| call("GET", &format!("https://shop.example/api/search?q={word}&page={n}&size=20"), &[], None, "{}");
        let first = trace(vec![page("lamp", "1")]);
        let second = trace(vec![page("desk", "2"), page("desk", "1"), page("desk", "1")]);
        assert_eq!(sightings(&[walk(&first, &[("q", "lamp")]), walk(&second, &[("q", "desk")])], 0), [Some(0), Some(1)]);
    }

    fn url(u: &str) -> url::Url {
        u.parse().unwrap()
    }

    fn named(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// A name the second address asks by itself takes the value it asks there, in its query or in a fragment written
    /// as one, whatever the first walk was asked under it.
    #[test]
    fn a_name_the_second_address_asks_takes_its_value_there() {
        let asked = named(&[("q", "brass"), ("adults", "2")]);
        assert_eq!(asked_again(&url("https://a.example/s?q=brass&adults=2"), &asked, &url("https://a.example/s?q=glass&adults=3")), named(&[("q", "glass"), ("adults", "3")]));
        assert_eq!(asked_again(&url("https://a.example/find#q=brass"), &named(&[("q", "brass")]), &url("https://a.example/find#q=desk%20lamp")), named(&[("q", "desk lamp")]));
    }

    /// A word that is a piece of the first address's path takes the piece at the same place in the second, read the
    /// same way: as it is, or with a space for each plus where the first was written so.
    #[test]
    fn a_word_in_the_path_takes_the_piece_at_the_same_place_in_the_second() {
        let asked = named(&[("word", "iphone 15")]);
        assert_eq!(asked_again(&url("https://a.example/search/iphone%2015/"), &asked, &url("https://a.example/search/macbook%20air/")), named(&[("word", "macbook air")]));
        let asked = named(&[("word", "coffee shops")]);
        assert_eq!(asked_again(&url("https://maps.example/maps/search/coffee+shops/"), &asked, &url("https://maps.example/maps/search/tea+rooms/")), named(&[("word", "tea rooms")]));
    }

    /// A word inside marks the site puts around it in its path is read inside the same marks in the second address.
    #[test]
    fn a_word_inside_the_sites_marks_in_the_path_is_read_inside_the_same_marks() {
        let asked = named(&[("word", "chicken")]);
        assert_eq!(asked_again(&url("https://recipes.example/search/chicken-"), &asked, &url("https://recipes.example/search/pasta-")), named(&[("word", "pasta")]));
        let asked = named(&[("word", "lamp")]);
        assert_eq!(asked_again(&url("https://shop.example/c/-lamp-/all"), &asked, &url("https://shop.example/c/-desk%20fan-/all")), named(&[("word", "desk fan")]));
    }

    /// What the second address does not ask by name and does not hold where the first held it was asked the same.
    #[test]
    fn a_value_the_second_address_does_not_ask_was_asked_the_same() {
        let asked = named(&[("q", "brass"), ("currency", "SGD")]);
        assert_eq!(asked_again(&url("https://a.example/s?q=brass"), &asked, &url("https://a.example/s?q=glass")), named(&[("q", "glass"), ("currency", "SGD")]));
        // A path shorter than the first's holds no piece at the word's place.
        assert_eq!(asked_again(&url("https://a.example/search/brass"), &named(&[("word", "brass")]), &url("https://a.example/search")), named(&[("word", "brass")]));
    }

    #[test]
    fn what_differed_between_walks_is_said_and_never_assumed() {
        let t = trace(vec![]);
        let same = [walk(&t, &[("q", "lamp")]), walk(&t, &[("q", "lamp")])];
        assert_eq!(axes(&same), Axes { word: false, session: false });
        let words = [walk(&t, &[("q", "lamp")]), walk(&t, &[("q", "desk")])];
        assert_eq!(axes(&words), Axes { word: true, session: false }, "two walks of one learn share a session");
        let sessions = [walk(&t, &[("q", "lamp")]), Walk { session: 2, ..walk(&t, &[("q", "lamp")]) }];
        assert_eq!(axes(&sessions), Axes { word: false, session: true });
    }
}
