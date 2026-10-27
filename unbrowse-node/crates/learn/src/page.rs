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
/// scripts, or null when it embeds none.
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
    json!({ "title": title, "state": state, "text": text.trim_end(), "links": links })
}

/// Objects a script assigns whole, the way server-rendered pages hand their data to the client:
/// `window.__context__ = {…}`, `self.__STATE__={…}`. Each is parsed from the brace to its matching end.
fn assigned_objects(src: &str) -> Vec<(usize, Value)> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(eq) = rest.find('=') {
        let after = rest[eq + 1..].trim_start();
        let lhs = rest[..eq].trim_end();
        let named = lhs.rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.' || c == '$')).next().unwrap_or_default();
        if after.starts_with('{') && !named.is_empty() && !lhs.ends_with(['=', '!', '<', '>']) {
            let mut stream = serde_json::Deserializer::from_str(after).into_iter::<Value>();
            if let Some(Ok(v)) = stream.next() {
                let n = stream.byte_offset();
                if n > 64 {
                    out.push((n, v));
                }
                rest = &after[n..];
                continue;
            }
        }
        rest = &rest[eq + 1..];
    }
    out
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

    #[test]
    fn json_is_not_a_page() {
        assert!(!is_html(r#"{"hits":[]}"#));
    }
}
