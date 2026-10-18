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
use unbrowse_learn::judge::{ExchangeRow, Judgment, Judge, TypesafeJudge};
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
    // "goal:<plain words>" replaces the target substring with a Jev judgment:
    // the exchange table goes to the local clef-flash, one Choice picks the
    // goal request. Passive learning with no specification left to give.
    let target = if let Some(goal) = target.strip_prefix("goal:") {
        let rows = judge_rows(&trace);
        let judge = TypesafeJudge::new(&std::env::var("TYPESAFE_API_KEY").unwrap_or_else(|_| "local".into()));
        match judge.ask(Judgment::GoalRequest { goal, candidates: &rows }) {
            Some(a) if a.trusted(0.7, 0.1) => {
                let row = rows
                    .iter()
                    .find(|r| r.index == a.picked.unwrap_or(0))
                    .cloned()
                    .unwrap_or_else(|| rows[0].clone());
                eprintln!(
                    "== jev picked #{} {} {} (p={:.2} c={:.2})",
                    row.index, row.method, row.path, a.probability, a.confidence
                );
                format!("goalidx:{}", row.index)
            }
            other => {
                eprintln!("== jev not trusted ({other:?}); pass a target substring");
                target
            }
        }
    } else {
        target
    };




    // 3. Graph for the target exchange.
    let t = target.as_str();
    let goal_idx: Option<usize> = t.strip_prefix("goalidx:").and_then(|n| n.parse().ok());
    let g = match build(std::slice::from_ref(&trace), |e| match goal_idx {
        Some(i) => idx_of(&trace, e) == Some(i),
        None => e.url.path().contains(t),
    }) {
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

/// The exchange table the judge sees: same-site, API-shaped rows — the
/// deterministic prefilter keeps the Choice small.
fn judge_rows(trace: &Trace) -> Vec<ExchangeRow> {
    let mut rows = Vec::new();
    for (i, e) in trace.exchanges.iter().enumerate() {
        if e.is_asset() {
            continue;
        }
        // Every non-asset host goes in: the goal request may live on a sibling
        // host (www.ticketmaster.sg vs ticketmaster.sg), and the judge's
        // criteria carry the host so it can discount analytics itself.
        let carries = e
            .url
            .query_pairs()
            .map(|(k, _)| k.to_string())
            .collect::<Vec<_>>();
        let answers = e
            .response_body
            .as_deref()
            .and_then(|b| serde_json::from_str::<serde_json::Value>(b).ok())
            .and_then(|v| {
                v.as_object().map(|o| o.keys().take(6).cloned().collect::<Vec<_>>())
            })
            .unwrap_or_default();
        rows.push(ExchangeRow {
            index: i,
            method: e.method.clone(),
            host: e.url.host_str().unwrap_or_default().to_string(),
            path: e.url.path().to_string(),
            mime: e.response_mime.split(';').next().unwrap_or_default().to_string(),
            resource_type: e.resource_type.clone().unwrap_or_default(),
            status: e.status,
            carries: carries.into_iter().take(6).collect(),
            answers,
        });
    }
    rows
}

/// The exchange's position in the trace (build() indexes exchanges the same way).
fn idx_of(trace: &Trace, e: &unbrowse_learn::trace::Exchange) -> Option<usize> {
    trace.exchanges.iter().position(|x| std::ptr::eq(x, e))
}
