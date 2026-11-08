use super::*;

/// A file that doesn't read may hold an owner's off: it never turns telemetry on, and it stays for them to see.
#[test]
fn a_damaged_choice_reads_as_off_and_is_left_alone() {
    let dir = store::scratch_home("telemetry-damaged");
    let path = dir.join("telemetry.json");
    std::fs::write(&path, "{ not json").unwrap();
    let (saved, made) = load_or_create(&path);
    assert!(!saved.on && !made, "off, and nothing made");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json", "not written over");
}
use crate::sync::Locked;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

const ID: &str = "0123456789abcdef0123456789abcdef";

fn event() -> Value {
    json!({ "event": "tool_call", "version": "1.4.2", "os": "macos", "install_id": ID, "tool": "unbrowse_do",
            "outcome": "ok", "duration_ms": 120 })
}

fn fast(endpoint: String) -> Config {
    Config { endpoint, every: Duration::from_millis(50), timeout: Duration::from_millis(500), may_send: || true }
}

/// A worker that takes every request and keeps its body.
fn worker() -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/events", listener.local_addr().unwrap());
    let got = Arc::new(Mutex::new(Vec::new()));
    let kept = got.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if let Some(body) = read_request(stream) {
                kept.locked().push(body);
            }
        }
    });
    (url, got)
}

fn read_request(mut stream: TcpStream) -> Option<Value> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = stream.read(&mut chunk).ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf).to_string();
        if let Some(end) = text.find("\r\n\r\n") {
            let len: usize = text[..end]
                .lines()
                .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0)))
                .unwrap_or(0);
            if buf.len() >= end + 4 + len {
                let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nconnection: close\r\n\r\n");
                return serde_json::from_slice(&buf[end + 4..end + 4 + len]).ok();
            }
        }
    }
}

/// A worker that takes the connection and never answers.
fn hung_worker() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/events", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for stream in listener.incoming().flatten() {
            held.push(stream);
        }
    });
    url
}

fn wait_for(got: &Arc<Mutex<Vec<Value>>>, n: usize) {
    let until = Instant::now() + Duration::from_secs(5);
    while got.locked().len() < n && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn an_event_holds_the_allowed_fields_only() {
    assert_eq!(check(&event()), Ok(()));
    for (field, value) in [("url", json!("x")), ("host", json!("x")), ("ip", json!("x")), ("name", json!("x")), ("body", json!({}))] {
        let mut e = event();
        e[field] = value;
        assert_eq!(check(&e), Err(format!("field not allowed: {field}")), "{field}");
    }
    let mut e = event();
    e.as_object_mut().unwrap().remove("install_id");
    assert!(check(&e).is_err());
    // What the node sends has exactly those fields.
    let sent = serde_json::to_value(Event {
        event: "tool_call",
        version: "1.0.0".into(),
        os: "linux",
        install_id: ID.into(),
        tool: Some("/v1/do"),
        outcome: "error",
        duration_ms: Some(3),
        error_class: Some("not_found"),
    })
    .unwrap();
    assert_eq!(check(&sent), Ok(()));
    let mut keys: Vec<&str> = sent.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort();
    let mut fields = FIELDS.to_vec();
    fields.sort();
    assert_eq!(keys, fields);
}

#[test]
fn a_value_that_looks_like_an_address_is_refused() {
    for s in [
        "https://hn.algolia.com/?q=rust",
        "hn.algolia.com",
        "www.example.co.uk",
        "localhost:7788",
        "10.0.0.1",
        "::1",
        "lewis@unbrowse.ai",
        "/v1/routes/abc?x=1",
        "a b",
    ] {
        assert!(url_like(s), "{s}");
        for field in ["tool", "event", "outcome", "error_class", "os", "version"] {
            let mut e = event();
            e[field] = json!(s);
            assert_eq!(check(&e), Err(format!("{field} looks like an address")), "{field}={s}");
        }
    }
    for s in ["1.4.2", "1.0.0-rc.1", "/v1/routes/{id}/call", "unbrowse_do", ID] {
        assert!(!url_like(s), "{s}");
    }
    // Off the list, even when it doesn't look like an address.
    let mut e = event();
    e["tool"] = json!("unbrowse_vault");
    assert!(check(&e).is_err());
    e = event();
    e["duration_ms"] = json!(-1);
    assert!(check(&e).is_err());
}

#[test]
fn the_lists_are_the_workers_lists() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../unbrowse-telemetry/schema.json");
    let schema: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let list = |k: &str| schema[k].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect::<Vec<_>>();
    let ours = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(list("fields"), ours(FIELDS));
    assert_eq!(list("required"), ours(REQUIRED));
    assert_eq!(list("events"), ours(EVENTS));
    assert_eq!(list("tools"), ours(TOOLS));
    assert_eq!(list("outcomes"), ours(OUTCOMES));
    assert_eq!(list("error_classes"), ours(ERROR_CLASSES));
    assert_eq!(list("oses"), ours(OSES));
    assert_eq!(schema["max_duration_ms"].as_u64(), Some(MAX_MS));
}

#[test]
fn turned_off_sends_nothing() {
    assert_eq!(env_choice(Some("0")), Some(false));
    assert_eq!(env_choice(Some("off")), Some(false));
    assert_eq!(env_choice(Some("1")), Some(true));
    assert_eq!(env_choice(Some("")), None);
    assert!(!decide(Some(false), true, false), "the environment's off wins over the file's on");
    assert!(!decide(None, false, false), "the file's off");
    assert!(!decide(None, true, true), "a dev build sends only when asked");
    assert!(decide(None, true, false), "on by default in a release");

    let (url, got) = worker();
    let off = Telemetry::new(decide(Some(false), true, false), ID, "1.4.2", fast(url.clone()));
    assert!(!off.on());
    for _ in 0..20 {
        off.tool_call("unbrowse_do", Duration::from_millis(5), &Ok(json!({ "ok": true })));
    }
    std::thread::sleep(Duration::from_millis(300));
    assert!(got.locked().is_empty(), "nothing reached the worker");

    // The same worker does hear from a node that's on, so the silence above is the choice's.
    let on = Telemetry::new(true, ID, "1.4.2", fast(url));
    on.tool_call("unbrowse_call", Duration::from_millis(5), &Ok(json!({ "ok": false, "data": { "secret": "x" } })));
    wait_for(&got, 1);
    let got = got.locked();
    let events = got[0]["events"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(check(&events[0]), Ok(()));
    assert_eq!(events[0]["outcome"], "failed");
    assert_eq!(events[0]["error_class"], "site");
    assert!(!got[0].to_string().contains("secret"), "nothing of the answer is sent");
}

#[test]
fn a_dead_or_hung_worker_never_holds_a_tool_call() {
    let closed = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}/v1/events", l.local_addr().unwrap())
    };
    let hung = hung_worker();
    for url in [hung.clone(), closed, "http://telemetry.invalid/v1/events".into()] {
        let t = Telemetry::new(true, ID, "1.4.2", fast(url.clone()));
        // Calls that waited for the sender would go at its pace behind a hung worker: one batch of 50 per 500 ms
        // timeout, about 100 s for these 10,000. Not waiting takes well under a second, and a busy test runner
        // can pause any thread for a few hundred ms, so the line is drawn far from both.
        let started = Instant::now();
        for _ in 0..10_000 {
            t.tool_call("unbrowse_do", Duration::from_millis(5), &Err((StatusCode::NOT_FOUND, "no route".into())));
        }
        assert!(started.elapsed() < Duration::from_secs(5), "{url}: recording took {:?}", started.elapsed());
        if url == hung {
            // The sender is stuck on its first batch: what couldn't be queued was dropped, not kept.
            assert!(t.dropped.load(Ordering::Relaxed) >= (10_000 - BUFFER - 2 * BATCH) as u64);
        }
    }
}

#[test]
fn the_install_id_is_random_and_kept() {
    let dir = std::env::temp_dir().join(format!("unbrowse-telemetry-{}", new_install_id()));
    let file = dir.join("telemetry.json");
    let (a, first) = load_or_create(&file);
    assert!(first && a.on && is_install_id(&a.install_id));
    let (b, again) = load_or_create(&file);
    assert!(!again);
    assert_eq!(a.install_id, b.install_id);
    store::write_json(&file, &unbrowse_files::TELEMETRY, &Saved { on: false, ..b }).unwrap();
    let (c, _) = load_or_create(&file);
    assert!(!c.on, "off stays off");
    assert_ne!(load_or_create(&dir.join("other.json")).0.install_id, a.install_id);
    let _ = std::fs::remove_dir_all(dir);
}

/// An owner's off holds from the moment it is saved, as `reports off` does, not from the next start: it stops the
/// sender's next batch, and every event that asks `on`. Only the environment speaks over it.
#[test]
fn a_saved_off_stops_a_running_node_at_once() {
    let _home = store::scratch_home("telemetry-off-now");
    let (saved, _) = load_or_create(&path());
    store::write_json(&path(), &unbrowse_files::TELEMETRY, &Saved { on: false, ..saved }).unwrap();
    assert!(!stands_now());
    assert!(!choice_stands(None, false) && choice_stands(None, true));
    assert!(choice_stands(Some(true), false) && !choice_stands(Some(false), true), "the environment set it");
}

/// A sender that may not send drops what it counted.
#[test]
fn a_sender_that_may_not_send_sends_nothing() {
    let (url, got) = worker();
    let t = Telemetry::new(true, ID, "1.0.0", Config { may_send: || false, ..fast(url) });
    t.record("node_start", None, "ok", None, None);
    drop(t);
    std::thread::sleep(Duration::from_millis(200));
    assert!(got.locked().is_empty());
}

/// Reading the choice makes the file, and that isn't telling the owner: the first start after any read still does,
/// and only that start does.
#[test]
fn an_earlier_read_doesnt_use_up_the_first_notice() {
    let dir = store::scratch_home("telemetry-notice");
    let file = dir.join("telemetry.json");
    let (saved, made) = load_or_create(&file);
    assert!(made && !saved.told, "a command read the choice first");
    let (saved, made) = load_or_create(&file);
    assert!(!made && !saved.told, "the start after it still owes the notice");
    store::write_json(&file, &unbrowse_files::TELEMETRY, &Saved { told: true, ..saved }).unwrap();
    assert!(load_or_create(&file).0.told);
}

#[test]
fn a_refused_call_says_only_its_class() {
    assert_eq!(outcome(&Err((StatusCode::SERVICE_UNAVAILABLE, "the node is paused by its owner".into()))), ("error", Some("unavailable")));
    assert_eq!(outcome(&Err((StatusCode::IM_A_TEAPOT, "x".into()))), ("error", Some("other")));
    assert_eq!(outcome(&Ok(json!({ "how": "called", "result": { "ok": false } }))), ("failed", Some("site")));
    assert_eq!(outcome(&Ok(json!({ "how": "browse" }))), ("ok", None));
    assert_eq!(tool("unbrowse_do"), Some("unbrowse_do"));
    assert_eq!(tool("https://example.com"), None);
}
