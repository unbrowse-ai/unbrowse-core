//! Two shapes, one site, same address: what a site answers a plain client and a Chrome-profiled one.
//!
//! The node's calls go out over the Chrome-profiled transport. A site that refuses that shape while letting a plain
//! client through is not refusing the request — it is distrusting the fingerprint. Measured, not inferred: the same
//! GET (and the same POST) from both transports, with the status and the first words of each answer.

use unbrowse_learn::http::ChromeFetch;
use unbrowse_learn::replay::{Fetch, HttpFetch, Request};

fn ask<F: Fetch>(label: &str, fetch: &mut F, method: &str, url: &str, body: Option<&str>) {
    let req = Request {
        method: method.into(),
        url: url.parse().unwrap(),
        headers: vec![
            ("accept".into(), "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8".into()),
            ("accept-language".into(), "en-US,en;q=0.9".into()),
            ("sec-fetch-dest".into(), "document".into()),
            ("sec-fetch-mode".into(), "navigate".into()),
            ("sec-fetch-site".into(), "none".into()),
            ("upgrade-insecure-requests".into(), "1".into()),
        ],
        body: body.map(|b| b.as_bytes().to_vec()),
        exchange: 0,
    };
    match fetch.fetch(&req) {
        Ok(ex) => {
            let text = ex.response_body.as_deref().unwrap_or("");
            let words: String = text.chars().filter(|c| !c.is_whitespace()).take(90).collect();
            println!("{label}: {} {} bytes {} :: {}", ex.status, method, text.len(), words);
        }
        Err(e) => println!("{label}: {method} failed: {e}"),
    }
}

fn main() {
    let ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36";
    let mut plain = HttpFetch::new().unwrap();
    let mut chrome = ChromeFetch::new().unwrap().with_identity(ua);
    for url in [
        "https://www.aljazeera.com/search/gaza",
        "https://www.loc.gov/search/?q=jazz",
        "https://www.ebay.de/sch/i.html?_nkw=fahrrad",
    ] {
        println!("== {url}");
        ask("  plain ", &mut plain, "GET", url, None);
        ask("  chrome", &mut chrome, "GET", url, None);
    }
    println!("== https://ieeexplore.ieee.org/rest/search");
    let body = r#"{"queryText":"antenna","highlight":true,"returnFacets":["ALL"],"returnType":"SEARCH","matchPubs":true,"rowsPerPage":"25"}"#;
    for (label, f) in [("  plain ", 0), ("  chrome", 1)] {
        match f {
            0 => ask(label, &mut plain, "POST", "https://ieeexplore.ieee.org/rest/search", Some(body)),
            _ => ask(label, &mut chrome, "POST", "https://ieeexplore.ieee.org/rest/search", Some(body)),
        }
    }
}
