//! Unbrowse fork: tests of what the fork changed in the manager: the console domain, reattach and shared runtime
//! browsers, and network-idle waits.

use super::*;

/// Connect against a fake browser that fails `Network.enable` — sent last,
/// so every command before it was recorded — and hand back what was sent.
async fn recorded_commands(capture: bool) -> Vec<Vec<String>> {
    let guard = crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_NO_CONSOLE"]);
    if capture {
        guard.remove("AGENT_BROWSER_NO_CONSOLE");
    } else {
        guard.set("AGENT_BROWSER_NO_CONSOLE", "1");
    }
    let (url, server) = initialization_server("Network.enable", false, 2, false).await;
    assert!(
        BrowserManager::connect_cdp_inner(&url, false, None).await.is_err(),
        "the first connection fails at Network.enable"
    );
    let mut manager = tokio::time::timeout(
        Duration::from_secs(4),
        BrowserManager::connect_cdp_inner(&url, false, None),
    )
    .await
    .expect("the retry connects in time")
    .unwrap();
    manager.close().await.unwrap();
    let observed = server.await.unwrap();
    drop(guard);
    observed
}

#[tokio::test]
async fn console_capture_sends_the_runtime_domain_by_default() {
    for methods in recorded_commands(true).await {
        assert!(
            methods.iter().any(|method| method == "Runtime.enable"),
            "capture is on by default: {methods:?}"
        );
    }
}

#[tokio::test]
async fn console_capture_switched_off_never_sends_the_runtime_domain() {
    for methods in recorded_commands(false).await {
        assert!(
            !methods.iter().any(|method| method == "Runtime.enable"),
            "--no-console must keep the domain dark: {methods:?}"
        );
    }
}

/// A browser any number of daemons can be connected to at once. It says it is the process named in `pid_file`,
/// writes down every command, and goes when told to close unless `ignores_close`.
#[cfg(unix)]
async fn shared_browser(
    pid_file: std::path::PathBuf,
    ignores_close: bool,
) -> (u16, Arc<std::sync::Mutex<Vec<String>>>) {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let commands = Arc::new(std::sync::Mutex::new(Vec::new()));
    let heard = commands.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (heard, pid_file) = (heard.clone(), pid_file.clone());
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else { return };
                while let Some(Ok(message)) = ws.next().await {
                    let Message::Text(text) = message else { continue };
                    let command: Value = serde_json::from_str(&text).unwrap();
                    let method = command["method"].as_str().unwrap().to_string();
                    heard.lock().unwrap().push(method.clone());
                    let pid: u32 = std::fs::read_to_string(&pid_file)
                        .ok()
                        .and_then(|pid| pid.trim().parse().ok())
                        .unwrap_or(0);
                    let result = match method.as_str() {
                        "SystemInfo.getProcessInfo" => {
                            json!({"processInfo": [{"type": "browser", "id": pid}]})
                        }
                        "Target.getTargets" => json!({"targetInfos": [{
                            "targetId": "page-1", "type": "page", "url": "about:blank",
                            "title": "", "attached": false
                        }]}),
                        "Target.attachToTarget" => json!({"sessionId": "session-1"}),
                        "Runtime.evaluate" => json!({"result": {"type": "number", "value": 1}}),
                        _ => json!({}),
                    };
                    let answer = json!({"id": command["id"], "result": result}).to_string();
                    let _ = ws.send(Message::Text(answer)).await;
                    if method == "Browser.close" && !ignores_close {
                        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
                        break;
                    }
                }
            });
        }
    });
    (port, commands)
}

/// A Chrome some earlier daemon left in the runtime dir, as a crash leaves it: nobody here launched it, and the
/// thread keeps it from lingering as a zombie once it goes.
#[cfg(unix)]
fn survivor_in(runtime: &std::path::Path, port: u16) -> u32 {
    use std::os::unix::process::CommandExt;
    let mut child = std::process::Command::new("/bin/sleep")
        .arg("60")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = child.id();
    std::thread::spawn(move || child.wait());
    std::fs::write(runtime.join("DevToolsActivePort"), format!("{port}\n/devtools/browser/test\n")).unwrap();
    std::fs::write(runtime.join("agent-browser-chrome.pid"), format!("{pid}\n")).unwrap();
    std::fs::write(runtime.join("pid"), format!("{pid}\n")).unwrap();
    pid
}

#[cfg(unix)]
fn gone_soon(pid: u32) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    while std::time::Instant::now() < deadline {
        if unsafe { libc::kill(pid as i32, 0) } != 0 {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// What `close` and the idle timer can do with a browser that outlived the daemon that launched it: it was the only
/// way out of one, and a daemon that reattached had none.
#[cfg(unix)]
#[tokio::test]
async fn a_reattached_browser_can_be_closed_and_its_daemon_idles_out() {
    let guard = crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_RUNTIME_DIR"]);
    let runtime = tempfile::tempdir().unwrap();
    guard.set("AGENT_BROWSER_RUNTIME_DIR", runtime.path().to_str().unwrap());
    let (port, commands) = shared_browser(runtime.path().join("pid"), false).await;
    let chrome = survivor_in(runtime.path(), port);

    let options = LaunchOptions { headless: true, ..Default::default() };
    let mut manager = BrowserManager::launch(options, None).await.unwrap();
    assert!(!manager.is_cdp_connection(), "a browser of ours is not somebody else's");
    assert!(!manager.blocks_default_idle_shutdown(), "a headless browser of ours keeps nothing awake");
    assert!(!manager.has_process_exited());

    manager.close().await.unwrap();
    assert!(commands.lock().unwrap().iter().any(|c| c == "Browser.close"), "it was left running");
    assert!(gone_soon(chrome));
}

/// Asked to close, a survivor that stays is put down like one this daemon launched.
#[cfg(unix)]
#[tokio::test]
async fn a_reattached_browser_that_ignores_close_is_still_closed() {
    let guard = crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_RUNTIME_DIR"]);
    let runtime = tempfile::tempdir().unwrap();
    guard.set("AGENT_BROWSER_RUNTIME_DIR", runtime.path().to_str().unwrap());
    let (port, _) = shared_browser(runtime.path().join("pid"), true).await;
    let chrome = survivor_in(runtime.path(), port);

    let options = LaunchOptions { headless: true, ..Default::default() };
    let mut manager = BrowserManager::launch(options, None).await.unwrap();
    manager.close().await.unwrap();
    assert!(gone_soon(chrome));
}

/// The process is the answer for a browser with no child of ours to ask.
#[cfg(unix)]
#[tokio::test]
async fn a_reattached_browser_that_dies_reads_as_gone() {
    let guard = crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_RUNTIME_DIR"]);
    let runtime = tempfile::tempdir().unwrap();
    guard.set("AGENT_BROWSER_RUNTIME_DIR", runtime.path().to_str().unwrap());
    let (port, _) = shared_browser(runtime.path().join("pid"), false).await;
    let chrome = survivor_in(runtime.path(), port);

    let options = LaunchOptions { headless: true, ..Default::default() };
    let mut manager = BrowserManager::launch(options, None).await.unwrap();
    unsafe { libc::kill(chrome as i32, libc::SIGKILL) };
    assert!(gone_soon(chrome));
    assert!(manager.has_process_exited());
    manager.close().await.unwrap();
}

/// A daemon that dies leaves its browser holding the profile. The next one finds it, where a launch could only be
/// told the profile is open, and until now nobody could get it back but a person killing the process.
#[cfg(unix)]
#[tokio::test]
async fn a_browser_left_in_a_profile_is_found_by_the_next_daemon() {
    let profile = tempfile::tempdir().unwrap();
    let (port, commands) = shared_browser(profile.path().join("pid"), false).await;
    let chrome = survivor_in(profile.path(), port);
    let options = LaunchOptions {
        headless: true,
        executable_path: Some("/usr/bin/false".to_string()),
        profile: Some(profile.path().to_string_lossy().into_owned()),
        ..Default::default()
    };

    let mut manager = BrowserManager::launch(options, None).await.unwrap();
    assert!(!manager.blocks_default_idle_shutdown());
    manager.close().await.unwrap();
    assert!(commands.lock().unwrap().iter().any(|c| c == "Browser.close"));
    assert!(gone_soon(chrome));
}

/// Only a browser a daemon recorded is reattached: the one in a profile may be a walk's, or a person's.
#[cfg(unix)]
#[tokio::test]
async fn a_browser_with_no_record_in_a_profile_is_left_alone() {
    let profile = tempfile::tempdir().unwrap();
    let (port, commands) = shared_browser(profile.path().join("pid"), false).await;
    let chrome = survivor_in(profile.path(), port);
    std::fs::remove_file(profile.path().join("agent-browser-chrome.pid")).unwrap();
    let options = LaunchOptions {
        headless: true,
        executable_path: Some("/usr/bin/false".to_string()),
        profile: Some(profile.path().to_string_lossy().into_owned()),
        ..Default::default()
    };

    assert!(BrowserManager::launch(options, None).await.is_err());
    assert!(commands.lock().unwrap().is_empty(), "nothing is said to a browser nobody here launched");
    unsafe { libc::kill(chrome as i32, libc::SIGKILL) };
}

/// What a launch in a profile leaves is what the next daemon needs, the mode with it: a window stays exempt from
/// the idle timer whatever the daemon that finds it was asked for.
#[cfg(unix)]
#[tokio::test]
async fn a_daemons_browser_in_a_profile_is_found_again_in_its_own_mode() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = tempfile::tempdir().unwrap();
    let profile = fixture.path().join("profile");
    std::fs::create_dir(&profile).unwrap();
    let pid_file = fixture.path().join("pid");
    let (port, _) = shared_browser(pid_file.clone(), false).await;
    let executable = fixture.path().join("chrome");
    std::fs::write(&executable, format!(
        "#!/bin/sh\nprintf '%s\\n' \"$$\" > '{}'\nprintf 'DevTools listening on ws://127.0.0.1:{port}/devtools/browser/test\\n' >&2\nexec sleep 60\n",
        pid_file.display()
    )).unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let options = LaunchOptions {
        headless: false,
        no_xvfb: true,
        executable_path: Some(executable.to_string_lossy().into_owned()),
        profile: Some(profile.to_string_lossy().into_owned()),
        ..Default::default()
    };

    let mut first = BrowserManager::launch(options.clone(), None).await.unwrap();
    let launched = std::fs::read_to_string(&pid_file).unwrap();
    let mut second = BrowserManager::launch(LaunchOptions { headless: true, ..options }, None).await.unwrap();
    assert_eq!(std::fs::read_to_string(&pid_file).unwrap(), launched, "a second browser was started");
    assert!(second.blocks_default_idle_shutdown(), "it has a window, whatever this daemon was asked for");

    first.close().await.unwrap();
    second.close().await.unwrap();
    assert!(gone_soon(launched.trim().parse().unwrap()));
}

/// Two daemons on one runtime browser: whichever leaves first leaves the other its browser, and the last one out
/// closes it, whichever of them launched it.
#[cfg(unix)]
#[tokio::test]
async fn a_shared_browser_stays_until_the_last_daemon_leaves() {
    use std::os::unix::fs::PermissionsExt;
    let guard = crate::test_utils::EnvGuard::new(&["AGENT_BROWSER_RUNTIME_DIR"]);
    let runtime = tempfile::tempdir().unwrap();
    guard.set("AGENT_BROWSER_RUNTIME_DIR", runtime.path().to_str().unwrap());
    let pid_file = runtime.path().join("pid");
    let (port, commands) = shared_browser(pid_file.clone(), false).await;
    let fixture = tempfile::tempdir().unwrap();
    let executable = fixture.path().join("chrome");
    std::fs::write(&executable, format!(
        "#!/bin/sh\nprintf '%s\\n' \"$$\" > '{}'\nprintf 'DevTools listening on ws://127.0.0.1:{port}/devtools/browser/test\\n' >&2\nexec sleep 60\n",
        pid_file.display()
    )).unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    let options = LaunchOptions {
        headless: true,
        executable_path: Some(executable.to_string_lossy().into_owned()),
        ..Default::default()
    };

    let mut first = BrowserManager::launch(options.clone(), None).await.unwrap();
    let mut second = BrowserManager::launch(options, None).await.unwrap();
    let chrome: u32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();

    first.close().await.unwrap();
    assert!(!commands.lock().unwrap().iter().any(|c| c == "Browser.close"), "the browser went from under another daemon");
    assert_eq!(unsafe { libc::kill(chrome as i32, 0) }, 0, "the browser went from under another daemon");
    assert!(second.is_connection_alive().await);

    second.close().await.unwrap();
    assert!(commands.lock().unwrap().iter().any(|c| c == "Browser.close"), "nobody closed it");
    assert!(gone_soon(chrome));
}

#[cfg(unix)]
#[test]
fn a_lightpanda_that_stopped_reads_as_stopped() {
    let child = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
    let pid = child.id() as i32;
    let mut process = BrowserProcess::Lightpanda(LightpandaProcess::for_test(child, String::new()));
    assert!(!process.has_exited());
    unsafe { libc::kill(pid, libc::SIGKILL) };
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !process.has_exited() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(process.has_exited());
}

/// A call sent before the wait began holds the wait as one sent during it does.
#[tokio::test]
async fn a_call_already_on_its_way_holds_off_idle() {
    let (tx, mut rx) = broadcast::channel::<CdpEvent>(16);
    tokio::spawn(async move {
        sleep(Duration::from_millis(1_500)).await;
        let _ = tx.send(cdp_event("Network.loadingFinished", "s1", json!({ "requestId": "r1" })));
        sleep(Duration::from_secs(3)).await;
    });
    let started = tokio::time::Instant::now();
    let on_their_way = HashSet::from(["r1".to_string()]);
    let result = poll_network_idle("s1", &mut rx, on_their_way, Duration::from_secs(4)).await;
    assert!(result.is_ok(), "{result:?}");
    assert!(started.elapsed() >= Duration::from_millis(1_500), "idle before the call answered");
}

/// A stream that closes means the browser went, and "the network is idle" would send the caller on to a page that
/// isn't there.
#[tokio::test]
async fn a_closed_stream_is_not_an_idle_network() {
    let (tx, mut rx) = broadcast::channel::<CdpEvent>(16);
    drop(tx);
    let result = poll_network_idle("s1", &mut rx, HashSet::new(), Duration::from_secs(5)).await;
    assert!(result.unwrap_err().contains("closed"));
}

/// Another tab's traffic comes through the same stream. It says nothing about this page, which has gone quiet.
#[tokio::test]
async fn another_tabs_traffic_does_not_hold_off_idle() {
    let (tx, mut rx) = broadcast::channel::<CdpEvent>(16);
    tokio::spawn(async move {
        for i in 0u64.. {
            let id = json!({ "requestId": format!("r{}", i) });
            if tx.send(cdp_event("Network.requestWillBeSent", "other-tab", id)).is_err() {
                break;
            }
            sleep(Duration::from_millis(100)).await;
        }
    });
    let result = poll_network_idle("s1", &mut rx, HashSet::new(), Duration::from_secs(4)).await;
    assert!(result.is_ok(), "{result:?}");
}

/// Events lost to a full stream may be the ends of what is pending. A request nobody can see finish must not hold
/// the wait until it times out.
#[tokio::test]
async fn events_lost_leave_no_request_pending_for_good() {
    let (tx, mut rx) = broadcast::channel::<CdpEvent>(2);
    tx.send(cdp_event("Network.requestWillBeSent", "s1", json!({ "requestId": "lost" }))).unwrap();
    let wait = tokio::spawn(async move { poll_network_idle("s1", &mut rx, HashSet::new(), Duration::from_secs(4)).await });
    sleep(Duration::from_millis(50)).await;
    for _ in 0..8 {
        let _ = tx.send(cdp_event("Network.dataReceived", "other-tab", json!({})));
    }
    let result = wait.await.unwrap();
    assert!(result.is_ok(), "{result:?}");
    drop(tx);
}
