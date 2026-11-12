//! Two walks of one page, for two values: what the second says of the first's calls.
//!
//! One walk cannot tell a call that answers the caller from one that merely carries the page's query: both send the
//! value, and both answer something. A second walk of the same page for another value is the experiment. A call the
//! page makes both times, whose answer has nothing of its own beside the other's, does not hear the caller, whatever
//! it is named and whatever it carries; one whose answer changes does. Nothing here asks a site: both walks are read.

use super::*;

/// What a second walk says of one call of the first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Told {
    /// The page made the call both times and its answer changed with the value.
    Hears,
    /// The page made the call both times and it answered the same.
    Deaf,
    /// The second walk has no such call, or its answers say too little to tell apart: nothing is learned of it.
    Unseen,
}

/// What two addresses of one page were each asked: the values they differ by, in the query (and a fragment written as
/// one) under the same key, and in the path at the same place. The experiment chose both values, so it need not work
/// out which parts of an address are the caller's: whatever differs is.
pub(super) fn asked_apart(first: &str, second: &str) -> (Vec<String>, Vec<String>) {
    let (Ok(a), Ok(b)) = (url::Url::parse(first), url::Url::parse(second)) else { return Default::default() };
    let segments = |u: &url::Url| -> Vec<String> { u.path_segments().map(|s| s.map(|p| percent_encoding::percent_decode_str(p).decode_utf8_lossy().into_owned()).collect()).unwrap_or_default() };
    let (pa, pb) = (segments(&a), segments(&b));
    let mut out: (Vec<String>, Vec<String>) = Default::default();
    let mut differ = |x: &str, y: &str| {
        if x != y && !x.is_empty() && !y.is_empty() {
            out.0.push(x.to_string());
            out.1.push(y.to_string());
        }
    };
    if pa.len() == pb.len() {
        pa.iter().zip(&pb).for_each(|(x, y)| differ(x, y));
    }
    let asked_b = unbrowse_learn::trace::asked_pairs(&b);
    for (k, x) in unbrowse_learn::trace::asked_pairs(&a) {
        if let Some((_, y)) = asked_b.iter().find(|(key, _)| *key == k) {
            differ(&x, y);
        }
    }
    out
}

/// A call's address with the value the page was asked struck out of its path, so the same call made for another
/// value (`/search/chicken-`, `/search/pasta-`) is found again.
fn place(e: &Exchange, asked: &[String]) -> String {
    let path = percent_encoding::percent_decode_str(e.url.path()).decode_utf8_lossy().to_lowercase();
    let path = asked.iter().filter(|v| v.chars().count() >= 2).fold(path, |p, v| p.replace(&v.to_lowercase(), "\u{a7}"));
    format!("{} {}{}", e.method, e.url.host_str().unwrap_or_default(), path)
}

/// What a call answered, as something two answers are compared by: its data, or the page it rendered.
fn answer_of(e: &Exchange) -> Option<serde_json::Value> {
    if let Some(v) = e.own_json() {
        return Some(v);
    }
    let body = e.response_body.as_deref().filter(|b| unbrowse_learn::page::is_markup(&e.response_mime, b))?;
    Some(unbrowse_learn::page::read(body, &e.url))
}

/// What `second`, a walk of the same page asked for `other`, says of call `i` of `first`, which was asked for `asked`.
/// Where the page made the call more than once, the answer nearest the first's is the one it is held against.
pub(super) fn told(first: &Trace, i: usize, asked: &[String], second: &Trace, other: &[String]) -> Told {
    let e = &first.exchanges[i];
    let Some(was) = answer_of(e) else { return Told::Unseen };
    fn words(v: &[String]) -> Vec<&str> {
        v.iter().map(String::as_str).collect()
    }
    let was = said_lines(&was, &words(asked));
    if was.len() < TOO_LITTLE_TO_TELL {
        return Told::Unseen;
    }
    let at = place(e, asked);
    let nearest = second
        .exchanges
        .iter()
        .filter(|o| (200..300).contains(&o.status) && place(o, other) == at)
        .filter_map(answer_of)
        .map(|v| said_lines(&v, &words(other)))
        .max_by_key(|now| was.intersection(now).count());
    match nearest {
        None => Told::Unseen,
        Some(now) if nothing_of_its_own(&was, &now) => Told::Deaf,
        Some(_) => Told::Hears,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(method: &str, url: &str, body: &str) -> Exchange {
        Exchange {
            method: method.into(),
            url: url::Url::parse(url).unwrap(),
            request_headers: Vec::new(),
            request_body: None,
            status: 200,
            response_headers: Vec::new(),
            response_body: Some(body.into()),
            response_mime: "application/json".into(),
            resource_type: Some("XHR".into()),
            main_frame: Some(true),
        }
    }

    fn records(word: &str) -> String {
        // What a search finds is other things for another word, not the same names with the word swapped.
        let kinds = if word == "brass" { ["table lamp", "door knocker", "candle holder", "picture frame"] } else { ["mixing bowl", "storage jar", "flower vase", "water carafe"] };
        let rows: Vec<String> = (0..12).map(|n| format!(r#"{{"id":{n},"title":"{word} {} number {n}"}}"#, kinds[n % 4])).collect();
        format!(r#"{{"query":"{word}","results":[{}]}}"#, rows.join(","))
    }

    /// The search call answers each value with its own records; the recommendations strip carries the page's query
    /// like every call of the page and answers the same; a call the second walk never made says nothing.
    #[test]
    fn a_second_walk_says_which_calls_hear_the_caller() {
        let strip = r#"{"title":"You may also like","items":[{"name":"Garden chair"},{"name":"Desk fan"},{"name":"Wall clock"},{"name":"Door mat"},{"name":"Coat rack"}]}"#;
        let walk = |word: &str, extra: bool| Trace {
            exchanges: [
                Some(call("GET", &format!("https://shop.example/api/search?q={word}"), &records(word))),
                Some(call("GET", &format!("https://shop.example/api/strip?q={word}"), strip)),
                extra.then(|| call("GET", &format!("https://shop.example/api/once?q={word}"), &records(word))),
            ]
            .into_iter()
            .flatten()
            .collect(),
            inputs: Vec::new(),
        };
        let (first, second) = (walk("brass", true), walk("glass", false));
        let (a, b) = (vec!["brass".to_string()], vec!["glass".to_string()]);
        assert_eq!(told(&first, 0, &a, &second, &b), Told::Hears);
        assert_eq!(told(&first, 1, &a, &second, &b), Told::Deaf);
        assert_eq!(told(&first, 2, &a, &second, &b), Told::Unseen);
    }

    /// What two addresses were asked is what they differ by, wherever it sits: a query value, a piece of the path,
    /// a fragment written as a query. What they share (a guest count, a route word) was not varied.
    #[test]
    fn what_two_addresses_differ_by_is_what_was_asked() {
        assert_eq!(asked_apart("https://a.example/s?q=brass&adults=2", "https://a.example/s?q=glass&adults=2"), (vec!["brass".to_string()], vec!["glass".to_string()]));
        assert_eq!(asked_apart("https://a.example/search/iphone%2015/", "https://a.example/search/macbook%20air/"), (vec!["iphone 15".to_string()], vec!["macbook air".to_string()]));
        assert_eq!(asked_apart("https://a.example/find#q=brass", "https://a.example/find#q=glass").0, vec!["brass".to_string()]);
        assert_eq!(asked_apart("https://a.example/s?q=brass", "https://a.example/s?q=brass"), (vec![], vec![]));
    }

    /// An answer that only says the ask back changes with the value and still has nothing of its own: the value is
    /// struck out before two answers are compared. And a call whose path carries the value is the same call.
    #[test]
    fn an_echo_is_deaf_and_a_value_in_the_path_is_the_same_call() {
        let echo = |word: &str| format!(r#"{{"query":"{word}","tracking":"search for {word} logged","shelf":"popular this week","hint":"try another word","note":"results may vary","zone":"header banner"}}"#);
        let first = Trace { exchanges: vec![call("POST", "https://shop.example/log?q=brass", &echo("brass")), call("GET", "https://shop.example/find/brass/list", &records("brass"))], inputs: Vec::new() };
        let second = Trace { exchanges: vec![call("POST", "https://shop.example/log?q=glass", &echo("glass")), call("GET", "https://shop.example/find/glass/list", &records("glass"))], inputs: Vec::new() };
        let (a, b) = (vec!["brass".to_string()], vec!["glass".to_string()]);
        assert_eq!(told(&first, 0, &a, &second, &b), Told::Deaf);
        assert_eq!(told(&first, 1, &a, &second, &b), Told::Hears);
    }
}
