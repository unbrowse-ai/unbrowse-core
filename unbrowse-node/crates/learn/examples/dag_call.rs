//! The harness-level pipeline, end to end: mint in-process, learn the route
//! from the walk, trace it browserlessly.
//!
//!     dag_call <url>

use std::collections::HashMap;

use unbrowse_learn::mint::{BrowserMint, Mint};
use unbrowse_learn::walk::{graph_from_walk, landed_site, site_page, trace_from_walk};
use unbrowse_learn::RouteClient;

fn main() {
    // --full: replay the walk's whole sequence, gate steps included.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let full = args.iter().any(|a| a == "--full");
    let url: url::Url = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .cloned()
        .unwrap_or_else(|| "https://www.carousell.sg/toys/q/".into())
        .parse()
        .expect("url");
    let host = url.host_str().unwrap_or_default().to_string();
    let session = host.replace('.', "_");
    let capture_dir = std::env::temp_dir().join("dag-call-capture");
    let _ = std::fs::remove_file(capture_dir.join(format!("{session}.jsonl")));

    let mut mint = BrowserMint {
        frames: None,
        browser: "in-process".into(),
        cdp_endpoint: None,
        user_agent: Some("unbrowse-node/0.1.0".to_string()),
        session: session.clone(),
        capture_dir: capture_dir.clone(),
        profile: dirs::home_dir()
            .map(|h| format!("{}/.unbrowse/profiles/{host}", h.display())),
        _host: host.clone(),
    };
    let jar = match mint.mint(&url) {
        Ok(s) => {
            println!("== mint {host}: {} cookies", s.cookies.len());
            s.cookies
        }
        Err(e) => {
            println!("== mint failed: {e:?}");
            return;
        }
    };

    // The harness API: the walk's trace, where it landed, and the route.
    let Some(trace) = trace_from_walk(&capture_dir, &session) else {
        println!("== no trace");
        return;
    };
    println!("== walk: {} exchanges", trace.exchanges.len());
    let site = landed_site(&trace).unwrap_or_else(|| host.clone());
    let gates: Vec<String> = trace
        .exchanges
        .iter()
        .filter_map(|e| e.url.host_str().map(|h| h.to_string()))
        .filter(|h| unbrowse_learn::walk::is_gatekeeper(h))
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    println!("== site: {site}");
    if !gates.is_empty() {
        println!("== gates on the way: {}", gates.join(", "));
    }

    // The goal is the page asked for; if the walk landed elsewhere (a redirect
    // or a country domain), the site's own last document is the goal.
    let asked_path = url.path().to_string();
    let is_goal = |e: &unbrowse_learn::trace::Exchange| {
        // The goal is the page asked for — its path AND the site's own host
        // (a gate's own / is not it) — or the site's page by default.
        let h = e.url.host_str().unwrap_or_default();
        (e.url.path() == asked_path && (h.ends_with(&site) || h == host.as_str()))
            || site_page(&site)(e)
    };
    let built = if full {
        unbrowse_learn::walk::graph_from_walk_full(&capture_dir, &session, is_goal)
    } else {
        graph_from_walk(&capture_dir, &session, is_goal)
    };
    let g = match built {
        Ok(g) => g,
        Err(e) => {
            println!("== graph error: {e:?}");
            return;
        }
    };
    println!(
        "== route: {} steps, target {}",
        g.steps.len(),
        g.steps.last().map(|s| s.url.clone()).unwrap_or_default()
    );

    // What the route will send: the walk's own headers, field by field.
    if let Some(step) = g.steps.last() {
        let mut shown = 0;
        for f in &step.fields {
            if let unbrowse_learn::Loc::Header(name) = &f.loc {
                if shown < 12 {
                    println!("   header {name}: {:?}", f.class);
                    shown += 1;
                }
            }
        }
        if shown == 0 {
            println!("   (no header fields on the target step)");
        }
    }
    let store = std::env::temp_dir().join("dag-call-jar");
    let _ = std::fs::create_dir_all(&store);
    let _ = std::fs::write(store.join(format!("{host}.json")), serde_json::to_string(&jar).unwrap_or_default());

    let mut client = RouteClient::new(g).with_chrome_transport().with_session_store(&store);
    match client.call(&HashMap::new()) {
        Ok(v) => {
            let s = serde_json::to_string(&v).unwrap_or_default();
            println!("== traced call answered: {} bytes", s.len());
        }
        Err(e) => println!("== traced call failed: {e:?}"),
    }
}
