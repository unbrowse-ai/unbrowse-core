//! One walk of a page, timed and counted: how long the in-process walk took and what its capture holds. For measuring
//! a change to the walk against a live page before and after.
//!
//!   cargo run -p unbrowse-learn --example walk_probe -- <url>
//!
//! The browser's profile and the capture are in a scratch folder of the probe's own, never the node's home.

use std::collections::BTreeMap;

use unbrowse_learn::mint::{BrowserMint, Mint};

fn main() {
    let url = std::env::args().nth(1).expect("usage: walk_probe <url>");
    let dir = std::env::temp_dir().join(format!("unbrowse-walk-probe-{}", std::process::id()));
    let capture = dir.join("capture");
    std::fs::create_dir_all(&capture).expect("a scratch folder");
    let mut mint = BrowserMint {
        try_controls: false,
        frames: None,
        seed: Vec::new(),
        browser: "unused-in-process".into(),
        cdp_endpoint: None,
        user_agent: None,
        session: "walkprobe".into(),
        capture_dir: capture.clone(),
        profile: Some(dir.join("profile").to_string_lossy().into_owned()),
        _host: url.clone(),
    };
    let began = std::time::Instant::now();
    let walked = mint.mint(&url.parse().expect("a URL"));
    let took = began.elapsed().as_secs_f32();
    let log = std::fs::read_to_string(capture.join("walkprobe.jsonl")).unwrap_or_default();
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let (mut bodies, mut empty) = (0usize, 0usize);
    for line in log.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        let kind = v["type"].as_str().unwrap_or("?").to_string();
        if kind == "request" {
            *kinds.entry(format!("request:{}", v["resourceType"].as_str().unwrap_or("?"))).or_default() += 1;
        } else {
            *kinds.entry(kind.clone()).or_default() += 1;
        }
        if kind == "response" {
            match v["body"].as_str().unwrap_or_default().is_empty() {
                true => empty += 1,
                false => bodies += 1,
            }
        }
    }
    println!("walk: {} in {took:.1}s", if walked.is_ok() { "ok".to_string() } else { format!("failed ({})", walked.err().map(|e| e.to_string()).unwrap_or_default().chars().take(80).collect::<String>()) });
    println!("capture: {} lines, {} responses with a body, {} without", log.lines().count(), bodies, empty);
    println!("by kind: {kinds:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
