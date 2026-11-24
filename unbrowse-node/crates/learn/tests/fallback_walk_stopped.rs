//! Local browser regression (UNB-277): the walk through the browser program, the fallback for a machine where the
//! engine can't launch Chrome, ends when its ask gives up, and leaves no browser running.
//!
//! Windows 11, 22 Nov 2026 (staging c772f210): the engine never reached the system Chrome 157's debugger, the node
//! fell back to the browser program, the page never finished, and that Chrome ran on after the job was stopped. CI's
//! Windows job runs this against Google's current stable Chrome (`SYSTEM_CHROME`) and the built program.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use unbrowse_learn::mint::{self, BrowserMint};

/// A page that never finishes: its own script holds the parser, so the load the program waits for never comes.
const NEVER_LOADS: &str = "data:text/html,<title>Never</title><script>for(;;){}</script>";

#[test]
#[ignore = "requires installed Chrome and the built browser program"]
fn a_stopped_fallback_walk_ends_at_the_stop_and_leaves_no_browser() {
    let root = std::env::temp_dir().join(format!("fallback-stopped-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::env::set_var("UNBROWSE_HOME", root.join("home"));
    mint::set_chromium(std::env::var("SYSTEM_CHROME").ok().filter(|p| !p.is_empty()));
    let profile = root.join(format!("site-profile-{}", std::process::id()));
    let mut walk = BrowserMint {
        browser: common::agent::browser().to_string_lossy().into_owned(),
        session: format!("fallback-stopped-{}", std::process::id()),
        capture_dir: root.join("capture"),
        _host: "never.example".into(),
        user_agent: None,
        cdp_endpoint: None,
        profile: Some(profile.to_string_lossy().into_owned()),
        try_controls: false,
        frames: None,
        seed: Vec::new(),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let asked = Arc::new(std::sync::Mutex::new(None::<Instant>));
    let at = asked.clone();
    // Past the program's close and into the page that never loads, as the 22 Nov walk was when its job stopped.
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(12));
        *at.lock().unwrap() = Some(Instant::now());
        flag.store(true, Ordering::Relaxed);
    });
    let url = url::Url::parse(NEVER_LOADS).unwrap();
    let walked = mint::stops_with(stop, || walk.mint_by_program(&url));
    stopper.join().unwrap();
    let after = asked.lock().unwrap().expect("the stop was asked").elapsed();
    let said = walked.err().map(|e| format!("{e:?}")).unwrap_or_else(|| "a session".into());
    eprintln!("the walk ended {after:?} after its stop: {said}");
    assert!(said.contains(agent_browser_core::session::STOPPED), "the walk ended for another reason: {said}");
    // The stop ends the command at once, and the close the walk still owes ends the browser under the page that never
    // loaded: 30.07 s on staging 2f50a43c, the close queued behind the stuck command until the program's read gave up.
    assert!(after < Duration::from_secs(10), "the walk went on {after:?} after it was stopped");
    let name = profile.file_name().unwrap().to_string_lossy().into_owned();
    let mut left = running_with(&name);
    for _ in 0..20 {
        if left.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
        left = running_with(&name);
    }
    let _ = std::fs::remove_dir_all(&root);
    assert!(left.is_empty(), "the stopped walk's browser outlived it:\n{}", left.join("\n"));
}

/// The command lines of running processes that name `needle`, asked of the system itself: `ps` has no Windows
/// processes to list, so there it is Windows' own process table.
fn running_with(needle: &str) -> Vec<String> {
    #[cfg(windows)]
    let listed = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", "Get-CimInstance Win32_Process | ForEach-Object { $_.CommandLine }"])
        .output()
        .unwrap();
    #[cfg(not(windows))]
    let listed = std::process::Command::new("ps").args(["-A", "-o", "command="]).output().unwrap();
    assert!(listed.status.success(), "the process list: {}", String::from_utf8_lossy(&listed.stderr));
    String::from_utf8_lossy(&listed.stdout).lines().filter(|l| l.contains(needle) && !l.contains("Get-CimInstance")).map(str::to_string).collect()
}
