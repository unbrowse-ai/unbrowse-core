//! The node's own walk (`BrowserMint::sight`) run on one page through one browser, and what the walk ended on, read
//! with `refusal::read`. For comparing walk engines with the node's orchestration and any goal left out.
//!
//!   walk_fight <url> [--cdp <endpoint>]     one JSON line: the last document the page's own frame was answered with
//!
//! With `--cdp` the walk attaches to that browser and launches none; without it the engine launches its Chromium.
use unbrowse_learn::mint::BrowserMint;
use unbrowse_learn::refusal::{read, Answer};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let url = args.first().cloned().unwrap_or_default();
    let cdp = args.iter().position(|a| a == "--cdp").and_then(|i| args.get(i + 1)).cloned();
    let dump = args.iter().position(|a| a == "--dump").and_then(|i| args.get(i + 1)).cloned();
    let profile = args.iter().position(|a| a == "--profile").and_then(|i| args.get(i + 1)).cloned();
    // `--light <endpoint>`: the engine ladder, the light engine first and Chrome only when it cannot get past.
    let light = args.iter().position(|a| a == "--light").and_then(|i| args.get(i + 1)).cloned();
    let Ok(asked) = url::Url::parse(&url) else {
        eprintln!("usage: walk_fight <url> [--cdp <endpoint>]");
        std::process::exit(2);
    };
    let dir = std::env::temp_dir().join(format!("walk-fight-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let mut mint = BrowserMint {
        // With `--cdp` the walk must happen in that browser or not at all: the browser program is the fallback a
        // failed attach takes (`BrowserMint::sight` launches Chrome through it), so none is given, and a walk the
        // named engine could not make fails instead of being made by Chrome.
        browser: if cdp.is_some() { "/nonexistent/no-fallback".into() } else { std::env::var("UNBROWSE_BROWSER").unwrap_or_default() },
        session: format!("fight_{}", std::process::id()),
        capture_dir: dir.join("capture"),
        _host: asked.host_str().unwrap_or_default().to_string(),
        user_agent: None,
        cdp_endpoint: cdp,
        profile,
        try_controls: false,
        frames: None,
        seed: Vec::new(),
        light,
    };
    let started = std::time::Instant::now();
    let out = match mint.sight(&url) {
        Ok(sighting) => {
            if let Some(path) = &dump {
                // Every exchange the walk saw, in order: documents with their request headers and the response headers
                // that steer a browser (cookies set, redirects, cache), everything else by address and status.
                let lines: Vec<String> = sighting.trace.exchanges.iter().map(|e| {
                    let doc = e.resource_type.as_deref() == Some("Document");
                    let names = |h: &[(String, String)]| h.iter().map(|(k, _)| k.to_ascii_lowercase()).collect::<Vec<_>>();
                    let steer: Vec<String> = e.response_headers.iter().filter(|(k, _)| matches!(k.to_ascii_lowercase().as_str(), "set-cookie" | "location" | "refresh" | "retry-after")).map(|(k, v)| format!("{}: {}", k.to_ascii_lowercase(), v.split(';').next().unwrap_or_default().chars().take(60).collect::<String>())).collect();
                    serde_json::json!({ "m": e.method, "u": e.url.as_str().chars().take(160).collect::<String>(), "s": e.status, "t": e.resource_type, "main": e.main_frame,
                        "req": if doc { serde_json::json!(e.request_headers) } else { serde_json::json!(names(&e.request_headers)) },
                        "steer": steer, "len": e.response_body.as_ref().map_or(0, |b| b.len()) }).to_string()
                }).collect();
                let _ = std::fs::write(path, lines.join("\n"));
            }
            let site = unbrowse_learn::identity::site_of(asked.host_str().unwrap_or_default());
            let docs: Vec<_> = sighting
                .trace
                .exchanges
                .iter()
                .filter(|e| e.resource_type.as_deref() == Some("Document") && e.main_frame != Some(false))
                .filter(|e| e.url.host_str().is_some_and(|h| unbrowse_learn::identity::on_site(h, &site)))
                .collect();
            let statuses: Vec<u16> = docs.iter().map(|e| e.status).collect();
            match docs.last() {
                Some(last) => {
                    let body = last.response_body.as_deref().unwrap_or_default();
                    let wall = read(&Answer { status: last.status, body, url: &last.url, asked: Some(&asked) });
                    let page = unbrowse_learn::page::read(body, &last.url);
                    let text = page["text"].as_str().unwrap_or_default();
                    serde_json::json!({ "walkedBy": sighting.walked_by.engine, "climbed": sighting.walked_by.why, "ok": wall.is_none() && last.status < 400, "wall": wall, "status": last.status, "statuses": statuses, "final": last.url.as_str(),
                        "title": page["title"], "textLen": text.chars().count(), "links": page["links"].as_array().map_or(0, Vec::len), "bodyLen": body.len(),
                        "exchanges": sighting.trace.exchanges.len(), "cookies": sighting.session.cookies.len() })
                }
                None => serde_json::json!({ "ok": false, "error": "the walk saw no document of the site", "exchanges": sighting.trace.exchanges.len() }),
            }
        }
        Err(e) => serde_json::json!({ "ok": false, "error": e.to_string().chars().take(300).collect::<String>() }),
    };
    let _ = std::fs::remove_dir_all(&dir);
    let mut out = out;
    out["secs"] = serde_json::json!((started.elapsed().as_secs_f64() * 10.0).round() / 10.0);
    println!("{out}");
}
