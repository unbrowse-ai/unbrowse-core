//! Trace the root DAG, not a bare GET.
//!
//! The mint records the whole walk (requests and responses). From that trace a
//! route graph is built, rooted at the site's entry, and the browserless call
//! traces the graph in order — the same sequence a browser would make, with
//! the minted session — instead of firing one isolated request at the door.
//!
//!     dag_call <url>

use std::collections::HashMap;

use unbrowse_learn::mint::{BrowserMint, Mint};
use unbrowse_learn::trace::Trace;
use unbrowse_learn::{build, RouteClient};

fn main() {
    let url: url::Url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "https://www.skyscanner.net/".into())
        .parse()
        .expect("url");
    let host = url.host_str().unwrap_or_default().to_string();
    let session = host.replace('.', "_");
    let capture_dir = std::env::temp_dir().join("dag-call-capture");
    let _ = std::fs::remove_file(capture_dir.join(format!("{session}.jsonl")));

    let mut mint = BrowserMint {
        browser: "in-process".into(),
        session: session.clone(),
        capture_dir: capture_dir.clone(),
        profile: dirs::home_dir().map(|h| h.join(format!(".unbrowse/profiles/{host}")).to_string_lossy().into_owned()),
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

    // The walk's lines -> HAR entries -> the route graph.
    let raw = std::fs::read_to_string(capture_dir.join(format!("{session}.jsonl"))).unwrap_or_default();
    let mut pending: HashMap<String, serde_json::Value> = HashMap::new();
    let mut entries: Vec<serde_json::Value> = Vec::new();
    for line in raw.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        match v.get("type").and_then(|t| t.as_str()) {
            Some("request") => {
                let url = v.get("url").and_then(|u| u.as_str()).unwrap_or_default().to_string();
                if url.starts_with("data:") || url.starts_with("blob:") {
                    continue;
                }
                pending.insert(url, v);
            }
            Some("response") => {
                let url = v.get("url").and_then(|u| u.as_str()).unwrap_or_default().to_string();
                let Some(req) = pending.remove(&url) else { continue };
                let to_pairs = |o: Option<&serde_json::Value>| -> Vec<serde_json::Value> {
                    o.and_then(|h| h.as_object())
                        .map(|h| h.iter().map(|(k, val)| serde_json::json!({ "name": k, "value": val })).collect())
                        .unwrap_or_default()
                };
                let mime = v.get("mimeType").and_then(|m| m.as_str()).unwrap_or("").to_string();
                let resource_type = if mime.contains("html") { "Document" }
                    else if mime.contains("json") { "XHR" }
                    else if mime.contains("css") { "Stylesheet" }
                    else if mime.contains("javascript") { "Script" }
                    else { "Other" };
                entries.push(serde_json::json!({
                        "_resourceType": resource_type,
                        "request": {
                            "method": req.get("method").cloned().unwrap_or_default(),
                            "url": url,
                            "headers": to_pairs(req.get("headers")),
                        },
                        "response": {
                            "status": v.get("status").cloned().unwrap_or(serde_json::json!(200)),
                            "headers": to_pairs(v.get("headers")),
                        "content": { "mimeType": mime, "text": v.get("body").cloned().unwrap_or_default() },
                    },
                }));
            }
            _ => {}
        }
    }
    println!("== walk: {} exchanges in the trace", entries.len());
    let har = serde_json::json!({ "log": { "entries": entries } });
    let trace = match Trace::from_har(&har.to_string(), vec![]) {
        Ok(t) => t,
        Err(e) => {
            println!("== trace error: {e:?}");
            return;
        }
    };

    println!("== trace parsed: {} exchanges", trace.exchanges.len());
    for e in trace.exchanges.iter().take(4) {
        println!("   {} {} {}", e.method, e.status, e.url.as_str().chars().take(70).collect::<String>());
    }
    // Rooted at the site's entry: the target is the last document for the host.
    // The target is the site's own page: the last document whose host belongs
    // to the site we asked for (a redirect may land on a country domain), not
    // a challenge vendor's frame — the gate is a step on the way, not the goal.
    // Where the walk actually landed (a redirect may cross domains): the site
    // is whatever host served the last non-gatekeeper document.
    let site_suffix = trace
        .exchanges
        .iter()
        .filter(|e| e.resource_type.as_deref() == Some("Document"))
        .filter_map(|e| e.url.host_str().map(|h| h.to_string()))
        .filter(|h| {
            !["px-cloud.net", "perimeterx", "datadome", "kasada", "queue-it", "cloudflare",
              "akamai", "hcaptcha", "recaptcha", "cloudfront"]
                .iter()
                .any(|g| h.contains(g))
        })
        .next_back()
        .map(|h| {
            let parts: Vec<&str> = h.rsplitn(3, '.').collect();
            if parts.len() >= 2 { format!("{}.{}", parts[1], parts[0]) } else { h }
        })
        .unwrap_or_else(|| host.clone());
    println!("== site: {site_suffix}");
    let gatekeeper = |h: &str| {
        ["px-cloud.net", "perimeterx", "datadome", "kasada", "queue-it", "cloudflare",
         "akamai", "hcaptcha", "recaptcha", "cloudfront"]
            .iter()
            .any(|g| h.contains(g))
    };
    for e in trace.exchanges.iter().filter(|e| e.resource_type.as_deref() == Some("Document")).take(6) {
        println!("   doc: {} {}", e.url.host_str().unwrap_or("?"), e.url.as_str().chars().take(60).collect::<String>());
    }
    let g = match build(std::slice::from_ref(&trace), |e| {
        let h = e.url.host_str().unwrap_or_default();
        e.resource_type.as_deref() == Some("Document")
            && (h.ends_with(&site_suffix) || h.ends_with(host.as_str()))
            && !gatekeeper(h)
    }) {
        Ok(g) => g,
        Err(e) => {
            println!("== graph error: {e:?}");
            return;
        }
    };
    println!("== route: {} steps, target {}", g.steps.len(), g.steps.last().map(|s| s.url.clone()).unwrap_or_default());

    let store = std::env::temp_dir().join("dag-call-jar");
    let _ = std::fs::create_dir_all(&store);
    let _ = std::fs::write(store.join(format!("{host}.json")), serde_json::to_string(&jar).unwrap_or_default());

    let mut client = RouteClient::new(g)
        .with_chrome_transport()
        .with_session_store(&store);
    match client.call(&HashMap::new()) {
        Ok(v) => {
            let s = serde_json::to_string(&v).unwrap_or_default();
            println!("== traced call answered: {} bytes", s.len());
            println!("   {}", s.chars().take(200).collect::<String>());
        }
        Err(e) => println!("== traced call failed: {e:?}"),
    }
}
