//! Unbrowse fork: a session's files in the socket dir, and who may touch them (FORK.md, "A session belongs to the
//! process that holds it").
//!
//! A daemon holds an operating-system lock on `<session>.lock` from before it touches anything until it dies, however it
//! dies. That lock is the only proof of which process a session's daemon is: a `.pid` file outlives its process and the
//! number comes round again, and a socket answers for whoever bound it last.

use super::{daemon_ready, get_socket_dir, is_pid_alive, send_command, Response};
use crate::validation::{is_valid_session_name, session_name_error};
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

/// A file a session's daemon keeps in the socket dir, `<session>.<extension>`. The `.lock` is none of these: it stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionFile {
    Pid,
    Version,
    Config,
    Stream,
    StreamToken,
    Engine,
    Provider,
    Extensions,
    #[cfg(unix)]
    Socket,
    #[cfg(windows)]
    Port,
}

impl SessionFile {
    /// Every file a daemon writes for its session: what its exit, and a cleanup after one that died, remove.
    pub const ALL: &'static [SessionFile] = &[
        Self::Pid,
        Self::Version,
        Self::Config,
        Self::Stream,
        Self::StreamToken,
        Self::Engine,
        Self::Provider,
        Self::Extensions,
        #[cfg(unix)]
        Self::Socket,
        #[cfg(windows)]
        Self::Port,
    ];

    /// Where a CLI reaches the daemon: its socket, or on Windows the file naming its port.
    #[cfg(unix)]
    pub const ADDRESS: SessionFile = Self::Socket;
    #[cfg(windows)]
    pub const ADDRESS: SessionFile = Self::Port;

    pub fn extension(self) -> &'static str {
        match self {
            Self::Pid => "pid",
            Self::Version => "version",
            Self::Config => "config",
            Self::Stream => "stream",
            Self::StreamToken => "stream-token",
            Self::Engine => "engine",
            Self::Provider => "provider",
            Self::Extensions => "extensions",
            #[cfg(unix)]
            Self::Socket => "sock",
            #[cfg(windows)]
            Self::Port => "port",
        }
    }

    pub fn path(self, session: &str) -> PathBuf {
        get_socket_dir().join(format!("{session}.{}", self.extension()))
    }
}

/// The name the standalone dashboard holds, as a daemon holds its session. It is no session's name
/// (`check_session_name`), so the two can't be taken for each other.
pub const DASHBOARD_CLAIM: &str = "dashboard";

/// How a daemon or a dashboard that found its name already held exits, so the CLI that started it knows to use the one
/// that holds it. `EX_TEMPFAIL`: the same start, tried again once the holder has gone, works.
pub const SESSION_HELD_EXIT: i32 = 75;

/// A session name becomes a file name in the socket dir, so only a name that is one plain path component may reach those
/// paths.
pub fn check_session_name(session: &str) -> Result<(), String> {
    if session == DASHBOARD_CLAIM {
        return Err(format!("'{session}' is the name of the dashboard's own files: choose another session name"));
    }
    if is_valid_session_name(session) {
        Ok(())
    } else {
        Err(session_name_error(session))
    }
}

/// Removes what a session's daemon left, if no process holds the session.
pub fn cleanup_stale_files(session: &str) {
    if check_session_name(session).is_err() {
        return;
    }
    // Held for the removing too: a daemon starting now can't write a file for this to take away.
    if let Some(_nobody_else) = claim_session(session) {
        remove_session_files(session);
    }
}

/// Removes a session's files. Only for whoever holds the session: its daemon, or a process that has found it has none.
pub fn remove_session_files(session: &str) {
    for file in SessionFile::ALL {
        let _ = fs::remove_file(file.path(session));
    }
}

/// A session's ownership, for as long as this is held. The operating system lets go of it when the holder dies, however
/// it dies, so unlike any file's presence it can't outlive its process, and no pid can be reused behind it.
pub struct SessionClaim {
    _lock: Option<fs::File>,
}

/// The `.lock` file stays in the socket dir: removing it would let two processes hold two different files of one name.
fn session_lock(session: &str) -> std::io::Result<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(get_socket_dir().join(format!("{session}.lock")))
}

/// Claims a session, or None while another process holds it. A socket dir that can't hold a lock (no directory yet, a
/// filesystem without locks) says nobody holds it, and each process then acts as it would with no lock at all.
pub fn claim_session(session: &str) -> Option<SessionClaim> {
    let Ok(lock) = session_lock(session) else {
        return Some(SessionClaim { _lock: None });
    };
    match lock.try_lock() {
        Ok(()) => Some(SessionClaim { _lock: Some(lock) }),
        Err(fs::TryLockError::WouldBlock) => None,
        Err(fs::TryLockError::Error(_)) => Some(SessionClaim { _lock: None }),
    }
}

/// Claims a session, waiting for as long as another process holds it. The daemon's way in: whoever holds the session
/// may only be looking, or a last daemon leaving. A socket dir that can't hold a lock is taken as `claim_session` takes
/// it.
pub fn wait_for_claim(session: &str) -> SessionClaim {
    let Ok(lock) = session_lock(session) else {
        return SessionClaim { _lock: None };
    };
    match lock.lock() {
        Ok(()) => SessionClaim { _lock: Some(lock) },
        Err(_) => SessionClaim { _lock: None },
    }
}

/// Whether a live process holds the session: its daemon, starting, running or on its way out.
pub fn session_held(session: &str) -> bool {
    claim_session(session).is_none()
}

/// Whether the process `pid` is the dashboard. A dashboard just started takes its claim a moment after its pid file is
/// written, so a process that is there is given that moment.
pub fn is_dashboard(pid: u32) -> bool {
    let deadline = Instant::now() + Duration::from_secs(1);
    while is_pid_alive(pid) && Instant::now() < deadline {
        if session_held(DASHBOARD_CLAIM) {
            return true;
        }
        thread::sleep(Duration::from_millis(25));
    }
    session_held(DASHBOARD_CLAIM)
}

/// The pid a session's daemon wrote, while its `.pid` file is there. On its own it names whatever now has that number.
pub fn daemon_pid(session: &str) -> Option<u32> {
    fs::read_to_string(SessionFile::Pid.path(session)).ok()?.trim().parse().ok()
}

/// The pid of the process known to be this session's daemon. Only the daemon writes its `.pid` file, once it holds the
/// session, so while the session is held the file is the holder's.
pub fn daemon_of(session: &str) -> Option<u32> {
    session_held(session).then(|| daemon_pid(session)).flatten()
}

/// How long a daemon that answered `close` is given to be gone.
pub const CLOSE_WAIT: Duration = Duration::from_secs(5);

/// A daemon answers `close` before it exits: for a moment after the answer its socket still takes a connection it then
/// drops (the next command fails with no response, and a command that may have run is never retried), and its exit
/// removes the socket a new daemon for the session would have bound. So a close is done only once the daemon that
/// answered is gone: its socket refuses, its `.pid` file is removed, and the process `pid` has exited. Bounded by
/// `timeout`; false when it ran out.
pub fn wait_for_daemon_exit(session: &str, pid: Option<u32>, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        let gone = !daemon_ready(session)
            && !SessionFile::Pid.path(session).exists()
            && pid.is_none_or(|p| !is_pid_alive(p));
        if gone {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

impl Response {
    /// A close that shut the daemon's browser down (`{"closed": true}`), not one that only asked for confirmation.
    pub fn closed_the_browser(&self) -> bool {
        self.data.as_ref().and_then(|d| d.get("closed")).and_then(|v| v.as_bool()) == Some(true)
    }
}

/// How long a daemon gets to act on SIGTERM. It saves the session's state and closes its browser first, which can take
/// the time a close is allowed and then the save: past this it is stuck, not busy. Forced earlier, the autosave is lost
/// and its Chrome left running with nobody to close it.
pub const STOP_GRACE: Duration = Duration::from_secs(10);

/// What stopping a session's daemon came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped {
    /// The daemon signalled, when the session's lock proved one.
    pub pid: Option<u32>,
    /// No process holds the session any more.
    pub exited: bool,
    /// The daemon went on its own shutdown, which saves the session and closes its browser, rather than being forced.
    pub closed_browser: bool,
}

/// Stops a session's daemon: SIGTERM, then SIGKILL once it has had `STOP_GRACE` (on Windows, `taskkill /F`). Only a
/// process the session's lock proves to be its daemon is signalled (`daemon_of`). The files a stopped daemon left go
/// with it; a daemon that outlived all of this keeps its own.
pub fn kill_stale_daemon(session: &str) -> Stopped {
    let pid = daemon_of(session);
    let mut closed_browser = false;
    if let Some(pid) = pid {
        #[cfg(unix)]
        {
            unsafe {
                libc::kill(pid as i32, libc::SIGTERM);
            }
            closed_browser = wait_until_let_go(session, STOP_GRACE);
            // Still held is still the same process: a dead one holds nothing.
            if !closed_browser {
                unsafe {
                    libc::kill(pid as i32, libc::SIGKILL);
                }
                wait_until_let_go(session, Duration::from_secs(1));
            }
        }
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/F"])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
            wait_until_let_go(session, Duration::from_secs(1));
        }
    }
    cleanup_stale_files(session);
    Stopped {
        pid,
        exited: !session_held(session),
        closed_browser,
    }
}

fn wait_until_let_go(session: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while session_held(session) {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(50));
    }
    true
}

/// Closes a session as `close --all` does: by `close` when its daemon answers, and once it has answered, only when it
/// is gone. A daemon that can't be reached, lost the answer, or doesn't leave after closing is stopped. A close that
/// asked for a confirmation, or was refused, leaves the session as it was and says why.
pub fn close_session(session: &str, id: String) -> Result<(), String> {
    let pid = daemon_pid(session);
    let needs_stopping = match send_command(json!({ "id": id, "action": "close" }), session) {
        Ok(resp) if resp.success && resp.closed_the_browser() => !wait_for_daemon_exit(session, pid, CLOSE_WAIT),
        Ok(resp) if resp.success => {
            return Err("its close is waiting for a confirmation".to_string());
        }
        // The close reached the daemon, which is slow or on its way out: it gets the time a close takes.
        Ok(resp) if resp.code.as_deref() == Some("outcome_unknown") => !wait_for_daemon_exit(session, pid, CLOSE_WAIT),
        Ok(resp) => return Err(resp.error.unwrap_or_else(|| "Unknown error".to_string())),
        Err(_) => true,
    };
    if needs_stopping && !kill_stale_daemon(session).exited {
        return Err("its daemon would not stop".to_string());
    }
    Ok(())
}

/// How long a session held by a process that doesn't answer is given to answer: past the time `ensure_daemon` gives a
/// daemon it started, so a slow start another command is waiting on isn't taken for a dead one.
const HELD_SESSION_WAIT: Duration = Duration::from_secs(10);

/// A session held by a daemon nothing can reach yet: it is starting or leaving, and answers or lets go soon. One that
/// does neither has lost its socket and can't be reached by anyone, so it is stopped: nothing else would ever end it,
/// and no new daemon can start beside it.
pub(super) fn settle_held_session(session: &str) {
    let deadline = Instant::now() + HELD_SESSION_WAIT;
    while Instant::now() < deadline {
        if daemon_ready(session) || !session_held(session) {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    kill_stale_daemon(session);
}
