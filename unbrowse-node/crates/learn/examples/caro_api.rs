//! Which part of a script's call does the site's API check? Replays the walk's own recorded request through the
//! Chrome-shaped transport, then takes pieces away, printing each status.
//!
//!     caro_api <capture.jsonl> <url-fragment> [new query]

use std::collections::HashMap;

use unbrowse_learn::http::ChromeFetch;
use unbrowse_learn::replay::{Fetch, Request};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (capture, frag) = (&args[0], &args[1]);
    let query = args.get(2).cloned().unwrap_or_else(|| "herman miller".into());
    let lines: Vec<serde_json::Value> =
        std::fs::read_to_string(capture).unwrap().lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    let rec = lines
        .iter()
        .find(|v| v["type"] == "request" && v["url"].as_str().is_some_and(|u| u.contains(frag.as_str())))
        .expect("a recorded request");
    let url: url::Url = rec["url"].as_str().unwrap().parse().unwrap();
    let host = url.host_str().unwrap().to_string();
    let jar: HashMap<String, String> = std::fs::read_to_string(dirs::home_dir().unwrap().join(format!(".unbrowse/jars/{host}.json")))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let cookies = jar.iter().filter(|(k, _)| !k.contains("csrf-token")).map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ");
    let recorded: Vec<(String, String)> = rec["headers"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.as_str().unwrap_or_default().to_string()))
        .collect();
    let body: serde_json::Value = serde_json::from_str(rec["postData"].as_str().unwrap_or("{}")).unwrap_or_default();
    let mut asked = body.clone();
    asked["query"] = serde_json::json!(query);
    let mut no_session = asked.clone();
    if let Some(o) = no_session.as_object_mut() {
        o.remove("session");
    }
    let origin = url.origin().ascii_serialization();
    let script = vec![
        ("accept".to_string(), "application/json, text/plain, */*".to_string()),
        ("origin".into(), origin.clone()),
        ("sec-fetch-dest".into(), "empty".into()),
        ("sec-fetch-mode".into(), "cors".into()),
        ("sec-fetch-site".into(), "same-origin".into()),
    ];
    let with = |base: &[(String, String)], extra: &[(String, String)], drop: &[&str]| -> Vec<(String, String)> {
        let mut h: Vec<(String, String)> = base.iter().filter(|(k, _)| !drop.contains(&k.as_str())).cloned().collect();
        for (k, v) in extra {
            if !h.iter().any(|(hk, _)| hk == k) {
                h.push((k.clone(), v.clone()));
            }
        }
        h.push(("cookie".into(), cookies.clone()));
        h
    };
    let all = with(&recorded, &script, &[]);
    let cases: Vec<(&str, Vec<(String, String)>, &serde_json::Value)> = vec![
        ("recorded, as is", all.clone(), &body),
        ("recorded, new query", all.clone(), &asked),
        ("recorded, new query, no session", all.clone(), &no_session),
        ("no sec-ch-*", with(&recorded, &script, &["sec-ch-ua", "sec-ch-ua-arch", "sec-ch-ua-bitness", "sec-ch-ua-full-version", "sec-ch-ua-full-version-list", "sec-ch-ua-mobile", "sec-ch-ua-model", "sec-ch-ua-platform", "sec-ch-ua-platform-version"]), &asked),
        ("no referer", with(&recorded, &script, &["referer"]), &asked),
        ("no user-agent", with(&recorded, &script, &["user-agent"]), &asked),
        ("no y-x-request-id", with(&recorded, &script, &["y-x-request-id"]), &asked),
        ("no csrf-token", with(&recorded, &script, &["csrf-token"]), &asked),
        ("no script shape", with(&recorded, &[], &[]), &asked),
    ];
    let mut chrome = ChromeFetch::new().unwrap();
    for (name, headers, body) in cases {
        let req = Request { method: "POST".into(), url: url.clone(), exchange: 0, headers, body: Some(body.to_string().into_bytes()) };
        match chrome.fetch(&req) {
            Ok(e) => {
                let b = e.response_body.unwrap_or_default();
                let total = serde_json::from_str::<serde_json::Value>(&b).ok().and_then(|v| v.pointer("/data/formattedTotal").cloned());
                println!("{name:<34} {} {:>7}b total={:?} {}", e.status, b.len(), total, if e.status >= 400 { b.chars().take(160).collect::<String>() } else { String::new() });
            }
            Err(e) => println!("{name:<34} error {e:?}"),
        }
    }
}
