//! A page as an answer. When a route's target is the site's page rather than a data call (the site renders its
//! results into the HTML), the replay answers with what the page carries: its title, the state its own scripts were
//! handed (`__NEXT_DATA__`, `application/json` scripts, `window.__context__ = {…}`), its readable text and its links.
//! Nothing here knows any one site: it reads the shapes pages use to ship their data.

use scraper::{Html, Selector};
use serde_json::{json, Value};

/// How much readable text an answer carries; the state is the data, the text is for reading.
const TEXT_LIMIT: usize = 20_000;
const LINK_LIMIT: usize = 150;

/// Whether a body is an HTML page rather than data.
pub fn is_html(body: &str) -> bool {
    let head = body.trim_start().get(..512).unwrap_or(body.trim_start()).to_ascii_lowercase();
    head.starts_with("<!doctype html") || head.starts_with("<html") || head.contains("<head")
}

/// The page, read: `{ title, state, text, links }`. `state` is the largest JSON object the page embeds for its own
/// scripts, or null when it embeds none or the one it embeds doesn't hold what the page shows (`holds_the_page`):
/// then the page's answer is what it renders, its text and its links.
pub fn read(body: &str, base: &url::Url) -> Value {
    let doc = Html::parse_document(body);
    let sel = |s: &str| Selector::parse(s).expect("static selector");
    let title = doc.select(&sel("title")).next().map(|t| squash(&t.text().collect::<String>())).unwrap_or_default();

    let mut states: Vec<(usize, Value)> = Vec::new();
    for script in doc.select(&sel("script")) {
        let kind = script.value().attr("type").unwrap_or_default().to_ascii_lowercase();
        let src = script.text().collect::<String>();
        if kind.contains("json") {
            if let Ok(v) = serde_json::from_str::<Value>(src.trim()) {
                states.push((src.len(), v));
            }
        } else if kind.is_empty() || kind.contains("javascript") {
            states.extend(assigned_objects(&src));
        }
    }
    states.extend(attribute_states(&doc));
    let state = states.into_iter().filter(|(_, v)| v.is_object() || v.is_array()).max_by_key(|(n, _)| *n).map(|(_, v)| v);

    let skip = sel("script, style, noscript, template, svg");
    let skipped: std::collections::HashSet<_> = doc.select(&skip).flat_map(|e| e.descendants().map(|n| n.id())).collect();
    let mut text = String::new();
    if let Some(root) = doc.select(&sel("body")).next() {
        for node in root.descendants() {
            if skipped.contains(&node.id()) {
                continue;
            }
            if let Some(t) = node.value().as_text() {
                let t = squash(t);
                if !t.is_empty() {
                    text.push_str(&t);
                    text.push('\n');
                }
            }
            if text.len() > TEXT_LIMIT {
                break;
            }
        }
    }

    let mut links = Vec::new();
    for a in doc.select(&sel("a[href]")) {
        let label = squash(&a.text().collect::<String>());
        let Some(href) = a.value().attr("href").and_then(|h| base.join(h).ok()) else { continue };
        if label.is_empty() || !matches!(href.scheme(), "http" | "https") {
            continue;
        }
        links.push(json!({ "text": label, "url": href.as_str() }));
        if links.len() >= LINK_LIMIT {
            break;
        }
    }
    let text = text.trim_end();
    let state = state.filter(|v| holds_the_page(v, text));
    json!({ "title": title, "state": state, "text": text, "links": links })
}

/// The fewest words a page's text must have for its state to be judged against it: an app shell's text ("Loading…")
/// says nothing of what its scripts will show, and its state is all there is.
const JUDGED_WORDS: usize = 60;

/// Whether a page's embedded state holds what the page shows: at least half its readable text, line by line, by
/// length, is among the state's own values. A state that holds the page (a framework's page props) says the same
/// names, titles and figures the page renders; one that holds a phrasebook, flags and settings (an i18n bundle, a
/// navigation's config) shares only the labels around the content, never the content, and answering with it would
/// answer with everything but what the page shows. A page whose text is too short to judge keeps its state.
pub fn holds_the_page(state: &Value, text: &str) -> bool {
    if text.split_whitespace().count() < JUDGED_WORDS {
        return true;
    }
    let mut values = Vec::new();
    strings(state, &mut values, 0);
    let values: Vec<String> = values.into_iter().map(|v| v.to_lowercase()).collect();
    let whole: std::collections::HashSet<&str> = values.iter().map(String::as_str).collect();
    let joined = values.join("\n");
    let mut lines: Vec<String> = text.lines().map(|l| squash(l).to_lowercase()).filter(|l| l.chars().any(char::is_alphanumeric)).collect();
    lines.sort();
    lines.dedup();
    let all: usize = lines.iter().map(|l| l.len()).sum();
    // A line is held as a value of its own, or inside a longer one (a sentence of a description); a short line is
    // looked for whole only, since any text holds a number or a short word somewhere.
    let held: usize = lines.iter().filter(|l| whole.contains(l.as_str()) || (l.len() >= 8 && joined.contains(l.as_str()))).map(|l| l.len()).sum();
    held * 2 >= all
}

/// Every text and number in a JSON value, as text.
fn strings(v: &Value, out: &mut Vec<String>, depth: usize) {
    if depth > 64 {
        return;
    }
    match v {
        Value::Object(m) => m.values().for_each(|x| strings(x, out, depth + 1)),
        Value::Array(a) => a.iter().for_each(|x| strings(x, out, depth + 1)),
        Value::String(s) => out.push(squash(s)),
        Value::Number(n) => out.push(n.to_string()),
        _ => {}
    }
}

/// A page's answer, as a route that targets it answers: the JSON state it embeds in a `application/json` script
/// (`__NEXT_DATA__`) when that state holds what the page shows, else the page read (`read`). `true` beside it says
/// it is the page read.
pub fn answer(body: &str, base: &url::Url) -> (Value, bool) {
    answer_like(body, base, None)
}

/// The same, for a route that recorded its answer's shape (`like`): the state blob shaped like it, which stands as
/// the answer even when it holds little of the page (a search with no results is still that search's state).
pub fn answer_like(body: &str, base: &url::Url, like: Option<&Value>) -> (Value, bool) {
    let page = read(body, base);
    let shaped = like.filter(|l| l.as_object().is_some_and(|o| !o.is_empty()));
    let embedded = crate::trace::embedded_json_like(body, shaped).and_then(|s| serde_json::from_str::<Value>(&s).ok());
    let like_it = |state: &Value| shaped.is_some_and(|l| crate::trace::shares_top_keys(state, l));
    match embedded {
        Some(state) if like_it(&state) || holds_the_page(&state, page["text"].as_str().unwrap_or_default()) => (state, false),
        _ => (page, true),
    }
}

/// The fewest bytes a value must take to count as state a page handed its scripts, rather than a small setting.
const SMALLEST_STATE: usize = 64;

/// Values a script assigns whole, the way server-rendered pages hand their data to the client:
/// `window.__context__ = {…}`, `self.__STATE__=[…]`, `window["__STATE__"] = {…}`, and the same as a string the script
/// parses (`= JSON.parse("{…}")`). Each is parsed from its opening to its matching end.
fn assigned_objects(src: &str) -> Vec<(usize, Value)> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(eq) = rest.find('=') {
        let after = rest[eq + 1..].trim_start();
        let lhs = rest[..eq].trim_end();
        let named = lhs.ends_with(']') || !lhs.rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.' || c == '$')).next().unwrap_or_default().is_empty();
        if named && !lhs.ends_with(['=', '!', '<', '>']) {
            if after.starts_with(['{', '[']) {
                let mut stream = serde_json::Deserializer::from_str(after).into_iter::<Value>();
                if let Some(Ok(v)) = stream.next() {
                    let n = stream.byte_offset();
                    if n > SMALLEST_STATE {
                        out.push((n, v));
                    }
                    rest = &after[n..];
                    continue;
                }
            } else if let Some((text, n)) = after.strip_prefix("JSON.parse(").and_then(|a| string_literal(a.trim_start()).map(|(t, n)| (t, n + after.len() - a.len()))) {
                if let Some(v) = serde_json::from_str::<Value>(&text).ok().filter(|v| text.len() > SMALLEST_STATE && (v.is_object() || v.is_array())) {
                    out.push((text.len(), v));
                }
                rest = &after[n..];
                continue;
            }
        }
        rest = &rest[eq + 1..];
    }
    out
}

/// The next `n` characters as a hexadecimal number.
fn hex_digits(chars: &mut impl Iterator<Item = (usize, char)>, n: usize) -> Option<u32> {
    let digits: String = chars.take(n).map(|(_, d)| d).collect();
    (digits.len() == n).then(|| u32::from_str_radix(&digits, 16).ok()).flatten()
}

/// The JavaScript string literal `src` opens with, its escapes undone, and how many bytes of `src` it took.
fn string_literal(src: &str) -> Option<(String, usize)> {
    let quote = src.chars().next().filter(|c| matches!(c, '"' | '\'' | '`'))?;
    let mut out = String::new();
    // A `\uD83D` waiting for the `\uDE00` that completes its character.
    let mut high: Option<u32> = None;
    let mut chars = src.char_indices().skip(1).peekable();
    while let Some((at, c)) = chars.next() {
        if c == quote {
            return Some((out, at + c.len_utf8()));
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        let (_, e) = chars.next()?;
        let code = match e {
            'n' => '\n' as u32,
            't' => '\t' as u32,
            'r' => '\r' as u32,
            'b' => 8,
            'f' => 12,
            'v' => 11,
            '0' => 0,
            // A backslash before a line's end joins the lines.
            '\n' => continue,
            'x' => hex_digits(&mut chars, 2)?,
            'u' if chars.peek().is_some_and(|(_, d)| *d == '{') => {
                chars.next();
                let digits: String = chars.by_ref().map(|(_, d)| d).take_while(|d| *d != '}').collect();
                u32::from_str_radix(&digits, 16).ok()?
            }
            'u' => hex_digits(&mut chars, 4)?,
            other => other as u32,
        };
        match (high.take(), code) {
            (None, 0xD800..=0xDBFF) => high = Some(code),
            (Some(h), 0xDC00..=0xDFFF) => out.extend(char::from_u32(0x10000 + ((h - 0xD800) << 10) + (code - 0xDC00))),
            (_, code) => out.extend(char::from_u32(code)),
        }
    }
    None
}

/// JSON a page hands its scripts in an element's attribute (`<div id="app" data-page="{…}">`). Read from the
/// attribute's value alone, so no attribute is named: a value that opens as JSON and parses as it is state.
fn attribute_states(doc: &Html) -> Vec<(usize, Value)> {
    doc.root_element()
        .descendants()
        .filter_map(|n| n.value().as_element().map(|e| e.attrs().map(|(_, v)| v).collect::<Vec<_>>()))
        .flatten()
        .filter(|v| v.len() > SMALLEST_STATE && v.trim_start().starts_with(['{', '[']))
        .filter_map(|v| serde_json::from_str::<Value>(v).ok().map(|parsed| (v.len(), parsed)))
        .collect()
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_server_rendered_page() {
        let html = r#"<!DOCTYPE html><html><head><title> Search results </title></head><body>
            <nav><a href="/login">Sign in</a></nav>
            <main><h1>3 packages found</h1><p>playwright <b>1.56</b></p></main>
            <script>window.__context__ = {"context":{"objects":[{"package":{"name":"playwright","version":"1.56.0"}}],"total":3}}; var x = 1;</script>
            <script>console.log("a == b")</script>
            <style>.x{}</style></body></html>"#;
        let base = url::Url::parse("https://www.example.com/search?q=playwright").unwrap();
        assert!(is_html(html));
        let v = read(html, &base);
        assert_eq!(v["title"], "Search results");
        assert_eq!(v["state"]["context"]["total"], 3);
        assert_eq!(v["state"]["context"]["objects"][0]["package"]["name"], "playwright");
        assert!(v["text"].as_str().unwrap().contains("3 packages found"));
        assert!(!v["text"].as_str().unwrap().contains("console.log"));
        assert_eq!(v["links"][0]["url"], "https://www.example.com/login");
    }

    #[test]
    fn prefers_the_largest_embedded_state() {
        let html = r#"<html><head></head><body>
            <script type="application/ld+json">{"@type":"WebSite"}</script>
            <script id="__NEXT_DATA__" type="application/json">{"props":{"pageProps":{"items":[1,2,3,4,5,6,7,8,9,10,11,12]}}}</script>
            </body></html>"#;
        let v = read(html, &url::Url::parse("https://example.com/").unwrap());
        assert_eq!(v["state"]["props"]["pageProps"]["items"][11], 12);
    }

    /// A page cut from a walk (`tests/fixtures/pages`): structure and text only, its state scrubbed.
    fn fixture(name: &str) -> String {
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pages").join(name)).expect("the fixture")
    }

    /// The walk that exposed it: a review site's search results, signed out. The page renders the companies found,
    /// with their ratings and counts; the biggest object its scripts are handed is the site's phrasebook (`Write a
    /// review`, `Company reviews`). Its route answered with the title and the phrasebook, never a company. The answer
    /// is what the page renders, and that is what a call of it hands back by default.
    #[test]
    fn a_page_route_answers_with_what_the_page_shows() {
        let base = url::Url::parse("https://www.glassdoor.sg/Search/results.htm?keyword=Open%20Government%20Products").unwrap();
        let (answer, read) = answer(&fixture("search-results-signed-out.html"), &base);
        assert!(read, "the page read, not its state");
        assert!(answer["state"].is_null(), "a phrasebook isn't what the page shows");
        let text = answer["text"].as_str().unwrap();
        for shown in ["Open Government Partnership", "3.8", "80", "reviews", "Senior Software Engineer, Payment Products"] {
            assert!(text.contains(shown), "{shown}");
        }
        let defaults = crate::fields::defaults(&crate::fields::paths(&answer), "find a company's reviews and rating on Glassdoor", &["Open Government Products".to_string()]);
        assert!(defaults.iter().any(|f| f == "text"), "a call hands back the page's text by default: {defaults:?}");
    }

    /// The same property on other sites' walks: a code host's organisation page, whose embedded state is feature
    /// flags, answers with what it renders; a blog post whose embedded state is the post answers with that state.
    #[test]
    fn a_state_answers_for_the_page_only_when_it_holds_it() {
        let org = url::Url::parse("https://github.com/superdesigndev").unwrap();
        let (flags, read) = answer(&fixture("org-page-its-state-is-flags.html"), &org);
        assert!(read && flags["state"].is_null());
        assert!(flags["text"].as_str().unwrap().contains("superdesigndev"));
        let post = url::Url::parse("https://blog.ethereum.org/2014/08/08/ether-sale-a-statistical-overview").unwrap();
        let (state, read) = answer(&fixture("blog-post-its-state-holds.html"), &post);
        assert!(!read, "the state holds the post");
        assert!(state.to_string().contains("Ether Sale: A Statistical Overview"));
    }

    /// The shapes a page hands its scripts data in, each read as the page's state whatever the site calls it.
    #[test]
    fn a_page_hands_its_state_over_in_any_of_its_shapes() {
        let base = url::Url::parse("https://shop.example/search?q=lamp").unwrap();
        let items = r#"{"items":[{"title":"Brass lamp","price":120},{"title":"Paper lamp","price":45}],"total":2}"#;
        let quoted = items.replace('"', "\\\"");
        let attribute = items.replace('"', "&quot;");
        let list = r#"[{"title":"Brass lamp","price":120},{"title":"Paper lamp","price":45}]"#;
        for page in [
            format!(r#"<script>window.__APP__ = JSON.parse("{quoted}");</script>"#),
            format!("<script>self.__APP__ = JSON.parse('{items}');</script>"),
            format!(r#"<script>window["__APP__"] = {items};</script>"#),
            format!("<script>window.__APP__ = {list};</script>"),
            format!(r#"<div id="app" data-page="{attribute}"></div>"#),
        ] {
            let v = read(&format!("<html><body>{page}</body></html>"), &base);
            assert!(v["state"].to_string().contains("Brass lamp"), "{page}: {v}");
        }
    }

    /// A string's escapes are undone the way a script's engine undoes them, so the state holds what the page shows.
    #[test]
    fn a_parsed_string_says_what_the_script_would_read() {
        let (text, took) = string_literal(r#""a\"b\u00e9\x41\ud83d\ude00\u{1F600}\/" + 1"#).unwrap();
        assert_eq!(text, "a\"béA😀😀/");
        assert_eq!(&r#""a\"b\u00e9\x41\ud83d\ude00\u{1F600}\/" + 1"#[took..], " + 1");
        assert!(string_literal("no quote").is_none());
        assert!(string_literal(r#""never closes"#).is_none());
    }

    /// A small setting is no page's state, and neither is an attribute that only looks like JSON, or a comparison.
    #[test]
    fn a_setting_is_not_the_pages_state() {
        let base = url::Url::parse("https://shop.example/").unwrap();
        let v = read(
            r#"<html><body><div data-config="{&quot;theme&quot;:&quot;dark&quot;}" title="{not json at all, however long this attribute happens to run on for}"></div>
            <script>var flags = [1, 2]; if (a == {}) {}; var parsed = JSON.parse("{}");</script></body></html>"#,
            &base,
        );
        assert!(v["state"].is_null(), "{v}");
    }

    #[test]
    fn json_is_not_a_page() {
        assert!(!is_html(r#"{"hits":[]}"#));
    }
}
