//! Local browser regression: a page cannot tell a recorded walk from an unrecorded one (`learn.record`, C9).
//!
//! The fixture page checks itself before any other script of its own runs, and again once it has loaded: are its
//! natives still the browser's, does its window hold anything a pristine realm of the same browser doesn't, and does a
//! `debugger` statement stop it. It posts what it found. A recorded walk (the engine's `mint`, with its capture on,
//! reading scripts, stacks and storage over DevTools) must draw the same report as a bare navigation that reads
//! nothing, and that report must be clean. The control: the same page, with a script put on each new document the way
//! a tap would be, says it was touched; otherwise a clean report proves nothing.
use agent_browser_core::cdp::chrome::{launch_chrome, LaunchOptions};
use agent_browser_core::cdp::client::CdpClient;
use agent_browser_core::session::{mint, MintOptions};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Duration;
use unbrowse_learn::recording::Recording;

const PAGE: &str = include_str!("fixtures/passive/self-check.html");

/// A tap of the kind the lab puts on a page it re-runs (`learn.lab`): it wraps the page's fetch and keeps what it saw.
/// It runs in every realm the page makes, the pristine one it checks against too, so a plain value it leaves there
/// (`__seen`) looks like the browser's own; what it wraps and the function it leaves do not.
const TAP: &str = "window.__seen = []; window.__tap = function (u) { window.__seen.push(String(u)); }; const f = window.fetch; window.fetch = function (...a) { window.__tap(a[0]); return f.apply(this, a); };";

struct Site {
    address: SocketAddr,
    reports: Arc<Mutex<Vec<Value>>>,
    stopped: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Site {
    /// The fixture site: the page, its data call, and the place it posts its report.
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stopped = Arc::new(AtomicBool::new(false));
        let reports: Arc<Mutex<Vec<Value>>> = Arc::default();
        let (stop, kept) = (stopped.clone(), reports.clone());
        let handle = std::thread::spawn(move || {
            let mut workers = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                let (mut stream, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(_) => {
                        std::thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                };
                let kept = kept.clone();
                workers.push(std::thread::spawn(move || {
                    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                    let mut request = Vec::new();
                    let mut chunk = [0; 8192];
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => request.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else { return };
                    let head = String::from_utf8_lossy(&request[..end]).to_string();
                    let line = head.lines().next().unwrap_or_default().to_string();
                    if line.starts_with("POST /report") {
                        let length: usize = head
                            .lines()
                            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0)))
                            .unwrap_or(0);
                        let mut body = request[end + 4..].to_vec();
                        while body.len() < length {
                            match stream.read(&mut chunk) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => body.extend_from_slice(&chunk[..n]),
                            }
                        }
                        if let Ok(report) = serde_json::from_slice::<Value>(&body) {
                            kept.lock().unwrap().push(report);
                        }
                    }
                    let (kind, body) = if line.starts_with("GET / ") {
                        ("text/html", PAGE.to_string())
                    } else if line.starts_with("GET /api/items") {
                        ("application/json", r#"{"items":["a lamp","a chair"]}"#.to_string())
                    } else {
                        ("text/plain", String::new())
                    };
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                }));
            }
            for worker in workers {
                let _ = worker.join();
            }
        });
        Self { address, reports, stopped, handle: Some(handle) }
    }

    fn url(&self) -> String {
        format!("http://{}/", self.address)
    }

    /// The next report the page posts, waited for.
    async fn report(&self, after: usize) -> Value {
        for _ in 0..150 {
            if let Some(r) = self.reports.lock().unwrap().get(after) {
                return r.clone();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the page never reported what it found");
    }

    fn reported(&self) -> usize {
        self.reports.lock().unwrap().len()
    }
}

impl Drop for Site {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.address);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn chrome() -> (agent_browser_core::cdp::chrome::ChromeProcess, tempfile_free::Dir) {
    let profile = tempfile_free::Dir::new("passive-profile");
    let mut options = LaunchOptions::default();
    options.headless = true;
    options.profile = Some(profile.0.to_string_lossy().into_owned());
    (launch_chrome(&options).unwrap(), profile)
}

/// Opens `url` in a tab of its own and reads nothing from it: no domain is turned on. With `added`, that script is put
/// on each new document first, as a tap would be.
async fn bare_visit(ws: &str, url: &str, added: Option<&str>) {
    let client = CdpClient::connect(ws).await.unwrap();
    let created = client.send_command("Target.createTarget", Some(json!({ "url": "about:blank" })), None).await.unwrap();
    let target = created["targetId"].as_str().unwrap().to_string();
    let attached = client
        .send_command("Target.attachToTarget", Some(json!({ "targetId": target, "flatten": true })), None)
        .await
        .unwrap();
    let session = attached["sessionId"].as_str().unwrap().to_string();
    if let Some(source) = added {
        // Only the control does this: a script is put on each new document once the page domain is on.
        client.send_command("Page.enable", Some(json!({})), Some(&session)).await.unwrap();
        client
            .send_command("Page.addScriptToEvaluateOnNewDocument", Some(json!({ "source": source })), Some(&session))
            .await
            .unwrap();
    }
    client.send_command("Page.navigate", Some(json!({ "url": url })), Some(&session)).await.unwrap();
}

fn touched(report: &Value) -> Vec<String> {
    let mut all: Vec<String> = ["first", "load"]
        .iter()
        .flat_map(|when| report[when]["touched"].as_array().cloned().unwrap_or_default())
        .filter_map(|t| t.as_str().map(String::from))
        .collect();
    all.sort();
    all.dedup();
    all
}

/// Each look's own account, without the counts that grow as the page runs.
fn looks(report: &Value) -> Vec<(Value, Value)> {
    ["first", "load"].iter().map(|w| (report[w]["touched"].clone(), report[w]["natives"].clone())).collect()
}

#[tokio::test]
#[ignore = "requires installed Chrome"]
async fn a_recorded_walk_leaves_the_page_as_it_found_it() {
    let site = Site::start();
    let (mut browser, _profile) = chrome();

    // A visit that reads nothing: what the page says of a browser nobody is reading.
    bare_visit(&browser.ws_url, &site.url(), None).await;
    let bare = site.report(0).await;
    assert!(bare["first"]["natives"].as_u64().unwrap_or(0) > 30, "the page looked at its natives: {bare}");
    assert_eq!(touched(&bare), Vec::<String>::new(), "a page nobody reads is clean: {bare}");

    // The recorded walk: the engine's own, capture on, reading scripts, stacks and storage.
    let dir = tempfile_free::Dir::new("passive-capture");
    let before = site.reported();
    let walked = mint(MintOptions {
        url: site.url(),
        session: "passive".into(),
        capture_dir: Some(dir.0.clone()),
        cdp_endpoint: Some(browser.ws_url.clone()),
        settle_ms: 3_000,
        ..Default::default()
    })
    .await;
    assert!(walked.is_ok(), "{walked:?}");
    let recorded = site.report(before).await;
    browser.kill();

    assert_eq!(touched(&recorded), Vec::<String>::new(), "a recorded walk put something on the page: {recorded}");
    assert_eq!(looks(&recorded), looks(&bare), "the page tells a recorded walk from an unrecorded one");

    // And the walk was recorded: the page's check is listed as a script with its body, its data call carries the stack
    // that sent it, and its storage was read.
    let recording = Recording::read(&dir.0, "passive").expect("the walk's recording reads");
    let check = recording
        .scripts
        .iter()
        .find(|s| s.sha256.as_deref().and_then(|h| recording.body(h)).is_some_and(|b| String::from_utf8_lossy(b).contains("__selfCheck")))
        .expect("the page's own check is among the scripts the walk listed");
    assert_eq!(check.url, site.url());
    let call = recording.trace.exchanges.iter().find(|e| e.url.path() == "/api/items").expect("the page's data call");
    assert_eq!(recording.sent_by(call).map(|(s, _)| s.url.as_str()), Some(site.url().as_str()));
    assert!(recording.storage_at("end", site.url().trim_end_matches('/')).is_some(), "{:?}", recording.storage);
}

#[tokio::test]
#[ignore = "requires installed Chrome"]
async fn a_page_that_was_touched_says_so() {
    let site = Site::start();
    let (mut browser, _profile) = chrome();
    bare_visit(&browser.ws_url, &site.url(), Some(TAP)).await;
    let report = site.report(0).await;
    browser.kill();
    let found = touched(&report);
    assert!(found.contains(&"native:fetch".to_string()), "the page sees its fetch was wrapped: {report}");
    assert!(found.contains(&"global:fetch".to_string()), "the page sees its fetch is a script's function: {report}");
    assert!(found.contains(&"global:__tap".to_string()), "the page sees the function the tap left: {report}");
    // It saw it at once, before its own code ran, not only later.
    let first: Vec<&str> = report["first"]["touched"].as_array().unwrap().iter().filter_map(|t| t.as_str()).collect();
    assert!(first.contains(&"native:fetch"), "{report}");
}

/// A scratch directory, gone when it drops (this crate takes no temp-dir dependency).
mod tempfile_free {
    pub struct Dir(pub std::path::PathBuf);
    impl Dir {
        pub fn new(name: &str) -> Self {
            let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
            let dir = std::env::temp_dir().join(format!("{name}-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
