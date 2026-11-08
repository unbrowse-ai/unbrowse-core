//! Unbrowse fork: a fixed Chrome runtime dir, and a daemon-crash reattach.
//!
//! A no-profile launch uses a fixed runtime dir instead of a random temp dir, so when a daemon dies without cleanup
//! the Chrome it launched survives with its pages, cookies and capture, and the next daemon reattaches through the
//! `DevToolsActivePort` file the runtime dir holds instead of launching a fresh Chrome on a blank page. FORK.md,
//! "Fixed runtime dir and daemon-crash reattach", says what follows from that.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{expand_tilde, is_chrome_profile_name, LaunchOptions};

/// The fixed Chrome runtime dir for a launch mode. One Chrome per mode
/// machine-wide: headed and headless cannot share a user-data-dir, and a
/// second launch while one is alive is prevented by reattach-first.
/// `AGENT_BROWSER_RUNTIME_DIR` isolates concurrent runs if ever needed.
pub fn runtime_dir_for_mode(headless: bool) -> PathBuf {
    if let Ok(dir) = std::env::var("AGENT_BROWSER_RUNTIME_DIR") {
        return PathBuf::from(dir);
    }
    let mode = if headless { "headless" } else { "headed" };
    dirs::home_dir()
        .map(|h| h.join(".agent-browser").join(format!("chrome-runtime-{mode}")))
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("agent-browser-chrome-runtime-{mode}"))
        })
}

/// The runtime dir's record of the Chrome launched into it: its process id,
/// written at launch, readable only by its owner.
const RUNTIME_PID_FILE: &str = "agent-browser-chrome.pid";

pub(super) fn write_runtime_pid(dir: &Path, pid: u32) {
    write_chrome_record(dir, &format!("{pid}\n"));
}

/// Records a browser a daemon launched in a profile, as a launch records one in the runtime dir. The daemon does this,
/// not the launch: a walk's browser in the same profile is the walk's to end, and with no record it is never reattached.
/// The mode goes with it because a profile, unlike a runtime dir, holds either.
pub fn remember_chrome(dir: &Path, pid: u32, headless: bool) {
    let mode = if headless { "headless" } else { "headed" };
    write_chrome_record(dir, &format!("{pid}\n{mode}\n"));
}

fn write_chrome_record(dir: &Path, record: &str) {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    if let Ok(mut file) = options.open(dir.join(RUNTIME_PID_FILE)) {
        use std::io::Write as _;
        let _ = file.write_all(record.as_bytes());
    }
}

/// The file whose locks say who is using the browser in a runtime dir.
const HOLDERS_FILE: &str = "agent-browser-chrome.holders";

/// One process's place among those using a browser that outlives any one of them. Several daemons can reach the Chrome
/// in a runtime dir, and each holds a shared lock on a file there for as long as it uses it. The system lets go of the
/// lock however a process ends, so a daemon that crashed never counts: the alternative, a list of who is attached,
/// would be wrong after every crash this machine exists to survive.
pub struct BrowserHold {
    lock: Option<std::fs::File>,
}

impl BrowserHold {
    /// Joins the users of the browser in `dir`, waiting while one closes it: that one holds the lock alone until its
    /// browser has gone, so what is found next is either gone or staying. A dir that can't hold a lock leaves this
    /// process acting alone, as it would with no lock at all.
    pub fn take(dir: &Path) -> Self {
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(HOLDERS_FILE))
            .ok()
            .filter(|lock| lock.lock_shared().is_ok());
        Self { lock }
    }

    /// Whether nobody else is using the browser. This gives up the place taken: the answer is for a process on its way
    /// out, and when it is yes the lock is held alone until this hold is dropped. Of two leaving at once, exactly one
    /// hears yes: a failed try holds nothing, so the other's try can't fail on it.
    pub fn last_out(&mut self) -> bool {
        let Some(lock) = self.lock.as_ref() else { return true };
        let _ = lock.unlock();
        !matches!(lock.try_lock(), Err(std::fs::TryLockError::WouldBlock))
    }
}

/// A Chrome this process reattached to: not its child, so what `ChromeProcess` asks of a child is asked of the system.
pub struct ReattachedChrome {
    pid: u32,
    hold: BrowserHold,
    /// The mode it was launched in, where that was recorded.
    headless: Option<bool>,
}

impl ReattachedChrome {
    pub fn headless(&self) -> Option<bool> {
        self.headless
    }

    pub fn others_remain(&mut self) -> bool {
        !self.hold.last_out()
    }

    pub fn has_exited(&self) -> bool {
        !runtime_pid_alive(self.pid)
    }

    /// Waits for a browser that answered `Browser.close` to go, and ends it if it doesn't. A browser that didn't answer
    /// isn't this: the pid is only proved by what answers, and a process that has it now may be anyone's.
    pub fn wait_or_kill(&self, timeout: Duration) {
        let start = std::time::Instant::now();
        while start.elapsed() < timeout {
            if self.has_exited() {
                return;
            }
            // Called from a blocking task (`BrowserProcess::wait_or_kill` runs in `spawn_blocking`), so it may sleep.
            std::thread::sleep(Duration::from_millis(50));
        }
        // Chrome leads its own process group (see `try_launch_chrome`), which holds its helpers too.
        // SAFETY: kill(2) takes plain integers and touches no memory of ours; this pid is the one the browser's own
        // endpoint named when it was reattached.
        #[cfg(unix)]
        unsafe {
            libc::kill(-(self.pid as i32), libc::SIGKILL);
        }
    }
}

/// Whether the process is alive and ours to signal. Elsewhere the endpoint's
/// own report of its browser process is the whole check.
pub(super) fn runtime_pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: kill(2) with signal 0 only asks whether the process exists and may be signalled; it touches no memory.
        i32::try_from(pid).is_ok_and(|pid| pid > 0 && unsafe { libc::kill(pid, 0) } == 0)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

/// Reattaches to a surviving runtime Chrome, if one is alive: reads the
/// `DevToolsActivePort` file the fixed runtime dir holds and checks that
/// what answers there is the Chrome this runtime dir launched. A port any
/// local process could bind once that Chrome exited proves nothing by
/// answering: the recorded Chrome must still be running, and the endpoint
/// must name that same process as its browser. None: no live Chrome of
/// ours, so the caller launches fresh.
pub async fn reattach_chrome(dir: &Path) -> Option<(String, ReattachedChrome)> {
    // The place is taken first, so a daemon closing this Chrome is either waited for or sees this one and leaves it.
    let hold = {
        let dir = dir.to_path_buf();
        tokio::task::spawn_blocking(move || BrowserHold::take(&dir)).await.ok()?
    };
    let (ws_url, pid) = reattach_runtime_dir(dir, Duration::from_secs(2)).await?;
    let record = std::fs::read_to_string(dir.join(RUNTIME_PID_FILE)).unwrap_or_default();
    let headless = record.lines().nth(1).map(|mode| mode != "headed");
    Some((ws_url, ReattachedChrome { pid, hold, headless }))
}

/// Where a Chrome these options would launch keeps the record that finds it again: the runtime dir, or a profile given
/// by path. A profile given by name runs in a temp copy that goes with its browser, so there is nothing to find.
pub fn reattachable_dir(options: &LaunchOptions) -> Option<PathBuf> {
    match options.profile.as_deref() {
        Some(profile) if is_chrome_profile_name(profile) => None,
        Some(profile) => Some(PathBuf::from(expand_tilde(profile))),
        None => Some(runtime_dir_for_mode(options.effectively_headless())),
    }
}

async fn reattach_runtime_dir(dir: &Path, timeout: Duration) -> Option<(String, u32)> {
    let content = std::fs::read_to_string(dir.join("DevToolsActivePort")).ok()?;
    let mut lines = content.lines();
    let port: u16 = lines.next()?.trim().parse().ok()?;
    let ws_path = lines.next().unwrap_or("").trim();
    let pid: u32 = std::fs::read_to_string(dir.join(RUNTIME_PID_FILE))
        .ok()?
        .lines()
        .next()?
        .trim()
        .parse()
        .ok()?;
    if !runtime_pid_alive(pid) {
        return None;
    }
    let ws_url = format!("ws://127.0.0.1:{port}{ws_path}");
    (ws_browser_pid(&ws_url, timeout).await? == pid).then_some((ws_url, pid))
}

/// The process id the endpoint reports for its browser process
/// (`SystemInfo.getProcessInfo`), if it answers as a browser.
async fn ws_browser_pid(ws_url: &str, timeout: Duration) -> Option<u32> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    tokio::time::timeout(timeout, async {
        let (mut ws, _) = tokio_tungstenite::connect_async(ws_url).await.ok()?;
        let cmd = r#"{"id":1,"method":"SystemInfo.getProcessInfo"}"#;
        ws.send(Message::Text(cmd.into())).await.ok()?;
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(text) = msg {
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
                if v.get("id").and_then(|id| id.as_u64()) != Some(1) {
                    continue;
                }
                let _ = ws.close(None).await;
                return v
                    .pointer("/result/processInfo")?
                    .as_array()?
                    .iter()
                    .find(|p| p.get("type").and_then(|t| t.as_str()) == Some("browser"))?
                    .get("id")?
                    .as_u64()
                    .and_then(|id| u32::try_from(id).ok());
            }
        }
        None
    })
    .await
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::*;

    /// A loopback WebSocket server that answers every command with `reply(id)`.
    async fn fake_endpoint(reply: fn(u64) -> serde_json::Value) -> u16 {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let Ok(mut ws) = tokio_tungstenite::accept_async(sock).await else { return };
                    while let Some(Ok(Message::Text(text))) = ws.next().await {
                        let id = serde_json::from_str::<serde_json::Value>(&text)
                            .ok()
                            .and_then(|v| v.get("id").and_then(|i| i.as_u64()))
                            .unwrap_or(0);
                        let _ = ws.send(Message::Text(reply(id).to_string().into())).await;
                    }
                });
            }
        });
        port
    }

    fn runtime_dir(port: u16, pid: Option<u32>) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("DevToolsActivePort"),
            format!("{port}\n/devtools/browser/x\n"),
        )
        .unwrap();
        if let Some(pid) = pid {
            write_runtime_pid(dir.path(), pid);
        }
        dir
    }

    #[tokio::test]
    async fn a_stale_devtools_port_is_never_reattached_to_whatever_answers() {
        // Answers every command, as any CDP-shaped server can.
        let port = fake_endpoint(|id| serde_json::json!({ "id": id, "result": {} })).await;
        let ours = std::process::id();
        let timeout = Duration::from_secs(2);
        assert_eq!(reattach_runtime_dir(runtime_dir(port, Some(ours)).path(), timeout).await, None);
        // No record of the Chrome launched here: nothing to reattach to.
        assert_eq!(reattach_runtime_dir(runtime_dir(port, None).path(), timeout).await, None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reattach_needs_the_recorded_chrome_alive_and_answering_as_itself() {
        let timeout = Duration::from_secs(2);
        let port = fake_endpoint(|id| {
            serde_json::json!({ "id": id, "result": { "processInfo": [
                { "type": "browser", "id": std::process::id() }
            ] } })
        })
        .await;
        let ours = std::process::id();
        let dir = runtime_dir(port, Some(ours));
        assert_eq!(
            reattach_runtime_dir(dir.path(), timeout).await,
            Some((format!("ws://127.0.0.1:{port}/devtools/browser/x"), ours))
        );
        // A recorded process that is gone is never reattached, whoever answers.
        let mut gone = std::process::Command::new("true").spawn().unwrap();
        let gone_pid = gone.id();
        gone.wait().unwrap();
        assert_eq!(reattach_runtime_dir(runtime_dir(port, Some(gone_pid)).path(), timeout).await, None);
    }

    /// A port file at another port is another launch's: this browser hasn't said where it listens, and may never.
    #[cfg(unix)]
    #[test]
    fn another_launchs_port_file_is_never_taken_for_this_browser() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("DevToolsActivePort"), "4100\n/devtools/browser/other\n").unwrap();
        let spawn = || {
            std::process::Command::new("/bin/sleep")
                .arg("5")
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        };
        let soon = || std::time::Instant::now() + Duration::from_millis(300);

        let mut child = spawn();
        let found = wait_for_devtools(&mut child, dir.path(), Some(4200), soon());
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(found, Err("Timeout waiting for Chrome DevTools URL".to_string()));

        let mut child = spawn();
        let found = wait_for_devtools(&mut child, dir.path(), Some(4100), soon());
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(found, Ok("ws://127.0.0.1:4100/devtools/browser/other".to_string()));
    }

    /// A profile given by name runs in a temp copy that goes with its browser: there is nothing to find again.
    #[test]
    fn a_profile_is_found_again_by_path_never_by_name() {
        let by_path = LaunchOptions { profile: Some("/p/shop.example".into()), ..Default::default() };
        assert_eq!(reattachable_dir(&by_path), Some(PathBuf::from("/p/shop.example")));
        let by_name = LaunchOptions { profile: Some("Default".into()), ..Default::default() };
        assert_eq!(reattachable_dir(&by_name), None, "a named profile runs in a temp copy");
    }

    /// The last process out is the one to close: however they leave, one of them hears it, and a place given up by a
    /// process that died counts for nothing.
    #[test]
    fn the_last_user_of_a_browser_is_the_only_one_told_it_is_last() {
        let dir = tempfile::tempdir().unwrap();
        let (mut first, mut second) = (BrowserHold::take(dir.path()), BrowserHold::take(dir.path()));
        assert!(!first.last_out(), "another process is on the browser");
        assert!(second.last_out());
        drop((first, second));

        let (mut leaving, crashed) = (BrowserHold::take(dir.path()), BrowserHold::take(dir.path()));
        drop(crashed);
        assert!(leaving.last_out(), "nobody else is left");
    }

    /// A dir that can't hold a lock says nothing about anyone else, and a process there acts as it would alone.
    #[test]
    fn a_dir_that_cannot_hold_a_lock_leaves_a_process_alone() {
        let dir = tempfile::tempdir().unwrap();
        assert!(BrowserHold::take(&dir.path().join("not-there")).last_out());
    }
}
