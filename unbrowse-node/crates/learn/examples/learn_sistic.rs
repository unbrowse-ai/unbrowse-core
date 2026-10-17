//! Mechanical route learning from a passive capture — no per-site code.
//!
//! Input: an UNBROWSE_CAPTURE_DIR JSON-lines log (each line's `entry` is a
//! HAR entry). Output: the learned route graph for the purchase chain, printed
//! with step classifications. This is the "browse once, then programmatic
//! forever" pipeline: capture -> trace -> graph.
//!
//! Usage: cargo run -p learn --example learn_sistic -- <capture.jsonl> [target-substr]

use unbrowse_learn::trace::Trace;
use unbrowse_learn::build;
use serde_json::json;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| "/tmp/sistic-buy/buy1.jsonl".to_string());
    let target = args
        .get(2)
        .cloned()
        .unwrap_or_else(|| "action/confirmorder".to_string());

    // 1. Capture JSONL -> HAR. Each line is {"entry": {<HAR entry>}, ...}.
    let raw = std::fs::read_to_string(&path).expect("read capture log");
    let mut entries = Vec::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
            if let Some(e) = v.get("entry") {
                entries.push(e.clone());
            }
        }
    }
    let har = json!({"log": {"entries": entries}});
    println!(
        "== capture: {} lines, {} exchanges ==",
        raw.lines().count(),
        entries.len()
    );

    // 2. Trace. No inputs specified: navigate-as-input derives URL path
    //    segments and query values; field identity comes from the capture.
    let trace = match Trace::from_har(&serde_json::to_string(&har).unwrap(), vec![]) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("trace error: {e:?}");
            return;
        }
    };
    println!("== trace parsed ==");

    // 3. Graph for the target exchange.
    let t = target.as_str();
    let g = match build(&[trace], |e| e.url.path().contains(t)) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("graph error: {e:?}");
            return;
        }
    };
    println!("== graph for '{}' ==", target);
    for (i, step) in g.steps.iter().enumerate() {
        println!(
            "{:>2}. {:<6} {:<50} browser={} fields={}",
            i,
            step.method,
            step.url,
            step.needs_browser,
            step.fields.len()
        );
        for f in &step.fields {
            println!("      {:?}", f.class);
        }
    }
    println!("provisional: {}", g.provisional);
}
