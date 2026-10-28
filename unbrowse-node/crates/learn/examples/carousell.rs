//! The harness against a live walled site: Carousell's listings route, learned
//! from tonight's captures, called through RouteClient with the browser only
//! where the site insists.

use std::collections::HashMap;

use unbrowse_learn::{build, RouteClient, Session};

/// Walks the embedded state for the first array whose items carry a
/// `listingCard`, which is the search results.
fn find_results(v: &serde_json::Value) -> Option<Vec<serde_json::Value>> {
    if let Some(obj) = v.as_object() {
        for (_, val) in obj {
            if let Some(found) = find_results(val) {
                return Some(found);
            }
        }
    }
    if let Some(arr) = v.as_array() {
        if arr.iter().any(|x| x.get("listingCard").is_some()) {
            return Some(arr.clone());
        }
        for val in arr {
            if let Some(found) = find_results(val) {
                return Some(found);
            }
        }
    }
    None
}

fn main() {
    // A previously healed graph is loaded instead of re-parsing the captures
    // it came from (tens of seconds of CPU): the heal is paid for once.
    let store = std::path::Path::new("/tmp/unbrowse-jar");
    let g = match unbrowse_learn::RouteClient::load_graph(store, "www.carousell.sg") {
        Some(g) => {
            println!("== stored graph: {} steps", g.steps.len());
            g
        }
        None => {
            let s1 = std::fs::read_to_string("/tmp/carou-capture/c1.jsonl").expect("c1 capture");
            let s3 = std::fs::read_to_string("/tmp/carou-capture/c3.jsonl").expect("c3 capture");
            let t1 = Session::from_log(&s1).unwrap().trace;
            let t3 = Session::from_log(&s3).unwrap().trace;
            let g = build(&[t1, t3], |e| e.url.path().contains("/ds/filter/cf/4.0/search/")).unwrap();
            println!("{}", g.describe());
            g
        }
    };

    let mut client = RouteClient::new(g)
        .with_session_store("/tmp/unbrowse-jar")
        .with_browser(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../unbrowse-browser/cli/target/debug/agent-browser"))
        // If the site has drifted since the captures, the browser walks the root
        // again, the chain is recomputed from that sighting, and the call retries.
        .with_root(
            "https://www.carousell.sg/macbook/q/",
            "GET",
            "/q/",
        );

    let mut inputs = HashMap::new();
    for a in std::env::args().skip(1) {
        if let Some((k, v)) = a.split_once('=') {
            inputs.insert(k.to_string(), v.to_string());
        }
    }
    match client.call(&inputs) {
        Ok(v) => {
            // The SSR route's value is the page's embedded state; the results
            // array sits somewhere inside it, so walk for it.
            let items = find_results(&v).unwrap_or_default();
            println!("== harness works: {} listings", items.len());
            for it in items.iter().take(10) {
                let c = &it["listingCard"];
                println!("  - {}", c["title"].as_str().unwrap_or(""));
                println!("    {}", c["price"].as_str().unwrap_or(""));
            }
        }
        Err(e) => println!("== failed: {e}"),
    }
}
