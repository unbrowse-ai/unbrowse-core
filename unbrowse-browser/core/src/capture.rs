//! Passive capture: one JSON-lines file per session while the browser browses.
//!
//! When capture is configured, each finished request is written as a HAR 1.2
//! entry (cookies included) and each page-driving action with the values it
//! typed. Nothing has to be started or stopped; the node reads the log.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

pub const CAPTURE_DIR_ENV: &str = "UNBROWSE_CAPTURE_DIR";

/// A finished request waits this long before it is written: Chrome can report
/// the headers a request sent (its cookies) after the response has finished.
pub const SETTLE: Duration = Duration::from_millis(750);

/// Actions worth logging: the ones that drive a page.
pub const LOGGED_ACTIONS: &[&str] = &[
    "navigate", "click", "dblclick", "fill", "type", "press", "keyboard", "select", "check",
    "uncheck",
];

pub struct CaptureLog {
    file: File,
    /// Finished requests waiting to settle, by request ID.
    pending: Vec<(String, Instant)>,
}

impl CaptureLog {
    /// Opens (or appends to) the session's log inside `dir`.
    pub fn open_in(dir: &Path, session: &str) -> Option<Self> {
        std::fs::create_dir_all(dir).ok()?;
        let name: String = session
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(format!("{name}.jsonl")))
            .ok()?;
        Some(Self { file, pending: Vec::new() })
    }

    /// The session's log inside the configured capture directory
    /// (`UNBROWSE_CAPTURE_DIR`), if capture is on.
    pub fn open(session: &str) -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os(CAPTURE_DIR_ENV)?);
        Self::open_in(&dir, session)
    }

    /// The configured capture directory, if capture is on.
    pub fn configured_dir() -> Option<PathBuf> {
        std::env::var_os(CAPTURE_DIR_ENV).map(PathBuf::from)
    }

    pub fn write(&mut self, line: Value) {
        let _ = writeln!(self.file, "{line}");
    }

    /// A finished request: settle briefly (Chrome may report the request's
    /// cookies after the response finished), then write.
    pub fn queue(&mut self, request_id: &str) {
        if !self.pending.iter().any(|(id, _)| id == request_id) {
            self.pending.push((request_id.to_string(), Instant::now()));
        }
    }

    /// Request IDs ready to be written: settled since they were queued.
    pub fn settled(&mut self) -> Vec<String> {
        let now = Instant::now();
        let mut out = Vec::new();
        self.pending.retain(|(id, at)| {
            if now.duration_since(*at) >= SETTLE {
                out.push(id.clone());
                false
            } else {
                true
            }
        });
        out
    }

    /// Pending request IDs regardless of settle time (for a final flush).
    pub fn drain_pending(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending).into_iter().map(|(id, _)| id).collect()
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }
}

pub fn now_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}
