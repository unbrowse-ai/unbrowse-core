//! The proof: what the transport looks like. A plain reqwest client and a
//! Chrome-profiled one fetch a TLS-echo endpoint; the wall-facing fingerprint
//! (JA3/JA4, HTTP/2 settings) is what protection compares, and the profile
//! carries the browser's while the UA stays the node's own.

use unbrowse_learn::http::ChromeFetch;
use unbrowse_learn::replay::{Fetch, HttpFetch, Request};

fn req(url: &str) -> Request {
    Request {
        method: "GET".into(),
        url: url.parse().unwrap(),
        headers: vec![],
        body: None,
        exchange: 0,
    }
}

fn show(label: &str, body: &str) {
    let field = |k: &str| {
        for pat in [format!("\"{k}\":\""), format!("\"{k}\": \"")] {
            if let Some(at) = body.find(&pat) {
                let rest = &body[at + pat.len()..];
                if let Some(end) = rest.find('"') {
                    return rest[..end].to_string();
                }
            }
        }
        String::new()
    };
    println!("{label}: user_agent={:?}", field("user_agent"));
    println!("{label}: ja4={:?}", field("ja4"));
    println!("{label}: peetprint_hash={:?}", field("peetprint_hash"));
    if body.is_empty() || body.starts_with('<') {
        println!("{label}: (body {}) {:?}", body.len(), body.chars().take(80).collect::<String>());
    }
}

fn main() {
    let url = "https://tls.peet.ws/api/all";

    let mut plain = HttpFetch::new().unwrap();
    let r1 = plain.fetch(&req(url)).unwrap();
    show("plain  ", r1.response_body.as_deref().unwrap_or(""));

    let mut chrome = ChromeFetch::new().unwrap().with_identity(concat!("unbrowse-node/", env!("CARGO_PKG_VERSION")));
    let r2 = chrome.fetch(&req(url)).unwrap();
    let body = r2.response_body.as_deref().unwrap_or("");
    show("chrome ", body);
    // The extension diff against the browser: names, in order.
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        if let Some(exts) = v.pointer("/tls/extensions").and_then(|e| e.as_array()) {
            let names: Vec<String> = exts
                .iter()
                .map(|e| e.get("name").and_then(|n| n.as_str()).unwrap_or("?").to_string())
                .collect();
            println!("chrome extensions ({}): {}", names.len(), names.join(", "));
        }
    }

    // The wall that judges the transport: Carousell's dynamic block.
    let car = req("https://www.carousell.sg/macbook/q/");
    let r3 = plain.fetch(&car).unwrap();
    let r4 = chrome.fetch(&car).unwrap();
    let head = |e: &unbrowse_learn::trace::Exchange| {
        e.response_body.as_deref().unwrap_or("").chars().take(70).collect::<String>()
    };
    println!("carousell plain  -> {} {}", r3.status, head(&r3));
    println!("carousell chrome -> {} {}", r4.status, head(&r4));
}
