//! Unbrowse fork: passive capture for route learning ("Map while browsing").
//!
//! When `UNBROWSE_CAPTURE_DIR` is set, each session appends a JSON-lines log to
//! `<dir>/<session>.jsonl` while the agent browses: one line per finished request (a HAR 1.2
//! entry, cookies included) and one per agent action, with the values it typed. Nothing has to
//! be started or stopped; the node reads the log.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use super::actions::{har_entry_to_json, DaemonState, HarContentMode};

pub const CAPTURE_DIR_ENV: &str = "UNBROWSE_CAPTURE_DIR";

/// A finished request waits this long before it is written: Chrome can report the headers a
/// request sent (its cookies) after the response has already finished.
const SETTLE: Duration = Duration::from_millis(750);

/// Actions worth logging: the ones that drive a page.
const LOGGED_ACTIONS: &[&str] = &[
    "navigate", "click", "dblclick", "fill", "type", "press", "keyboard", "select", "check", "uncheck",
];

pub struct CaptureLog {
    file: File,
    /// Finished requests waiting to settle, by request ID.
    pending: Vec<(String, Instant)>,
}

impl CaptureLog {
    fn open(session: &str) -> Option<Self> {
        let dir = PathBuf::from(std::env::var_os(CAPTURE_DIR_ENV)?);
        std::fs::create_dir_all(&dir).ok()?;
        let name: String =
            session.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        let file = OpenOptions::new().create(true).append(true).open(dir.join(format!("{name}.jsonl"))).ok()?;
        Some(Self { file, pending: Vec::new() })
    }

    fn write(&mut self, line: Value) {
        let _ = writeln!(self.file, "{line}");
    }

    pub fn queue(&mut self, request_id: &str) {
        if !self.pending.iter().any(|(id, _)| id == request_id) {
            self.pending.push((request_id.to_string(), Instant::now()));
        }
    }
}

fn now_secs() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Opens the session's log on the first command when capture is configured, and keeps request
/// recording on, with text bodies, for as long as it is.
pub fn ensure(state: &mut DaemonState) {
    if state.capture.is_none() {
        state.capture = CaptureLog::open(&state.session_id);
        if state.capture.is_some() && !state.har_recording {
            state.har_content_mode = HarContentMode::Text;
        }
    }
    if state.capture.is_some() {
        state.har_recording = true;
    }
}

/// Writes finished requests that have settled, or all of them when `all` (the session is
/// closing). Written requests leave memory unless a HAR recording is also running.
pub fn flush(state: &mut DaemonState, all: bool) {
    let Some(log) = state.capture.as_mut() else { return };
    let now = Instant::now();
    let (due, waiting): (Vec<_>, Vec<_>) =
        log.pending.drain(..).partition(|(_, at)| all || now.duration_since(*at) >= SETTLE);
    log.pending = waiting;
    for (request_id, _) in due {
        let Some(pos) = state.har_entries.iter().rposition(|e| e.request_id == request_id) else { continue };
        let entry = if state.har_explicit {
            state.har_entries[pos].clone()
        } else {
            let entry = state.har_entries.remove(pos);
            let body = entry.response_body.as_ref().map_or(0, String::len);
            state.har_body_total_bytes = state.har_body_total_bytes.saturating_sub(body);
            entry
        };
        let t = entry.seen_at;
        let resource_type = entry.resource_type.clone();
        if let Some(log) = state.capture.as_mut() {
            log.write(json!({ "type": "exchange", "t": t, "resourceType": resource_type, "entry": har_entry_to_json(entry) }));
        }
    }
}

/// Logs a page-driving action before it runs. For typed text, also whether the field is a
/// password or one-time code, so the node keeps that value secret.
pub async fn log_action(state: &mut DaemonState, action: &str, cmd: &Value) {
    if state.capture.is_none() || !LOGGED_ACTIONS.contains(&action) {
        return;
    }
    let selector = cmd.get("selector").and_then(Value::as_str);
    let value = match action {
        "fill" => cmd.get("value").cloned(),
        "type" | "keyboard" => cmd.get("text").cloned(),
        "select" => cmd.get("values").cloned(),
        "press" => cmd.get("key").cloned(),
        "navigate" => cmd.get("url").cloned(),
        _ => None,
    };
    let secret = match (action, selector) {
        ("fill" | "type", Some(sel)) => field_is_secret(state, sel).await,
        _ => false,
    };
    let t = now_secs();
    // The field's own name for the learner: its name attribute, id, aria-label,
    // label text or placeholder, so routes name inputs the way a person would
    // ("Search Wikipedia") instead of by CSS selector.
    let field = match (action, selector) {
        ("fill" | "type", Some(sel)) => field_name(state, sel).await,
        _ => None,
    };
    if let Some(log) = state.capture.as_mut() {
        log.write(json!({ "type": "action", "t": t, "action": action, "selector": selector, "field": field, "value": value, "secret": secret }));
    }
}

/// The field's identity, in the order a person would read it: `name`, then `id`,
/// then `aria-label`, then its label's text, then its placeholder. None if the
/// element can't be resolved.
async fn field_name(state: &DaemonState, selector: &str) -> Option<String> {
    let mgr = state.browser.as_ref()?;
    let session_id = mgr.active_session_id().ok()?;
    let (object_id, sid) = super::element::resolve_element_object_id(
        &mgr.client,
        session_id,
        &state.ref_map,
        selector,
        &state.iframe_sessions,
    )
    .await
    .ok()?;
    let read = "function() { const read = (s) => (s || '').trim().slice(0, 80); \
        const label = (this.labels && this.labels[0]) ? this.labels[0].innerText : ''; \
        return read(this.name) || read(this.id) || read(this.getAttribute('aria-label')) || read(label) || read(this.placeholder); }";
    mgr.client
        .send_command(
            "Runtime.callFunctionOn",
            Some(json!({ "objectId": object_id, "functionDeclaration": read, "returnByValue": true })),
            Some(&sid),
        )
        .await
        .ok()
        .and_then(|r| r.get("result")?.get("value")?.as_str().map(String::from))
        .filter(|s| !s.is_empty())
}

async fn field_is_secret(state: &DaemonState, selector: &str) -> bool {
    let Some(mgr) = state.browser.as_ref() else { return false };
    let Ok(session_id) = mgr.active_session_id() else { return false };
    let Ok((object_id, sid)) = super::element::resolve_element_object_id(
        &mgr.client,
        session_id,
        &state.ref_map,
        selector,
        &state.iframe_sessions,
    )
    .await
    else {
        return false;
    };
    let check = "function() { const a = (this.autocomplete || '').toLowerCase(); \
        return this.type === 'password' || a.includes('password') || a === 'one-time-code' || a.startsWith('cc-'); }";
    mgr.client
        .send_command(
            "Runtime.callFunctionOn",
            Some(json!({ "objectId": object_id, "functionDeclaration": check, "returnByValue": true })),
            Some(&sid),
        )
        .await
        .ok()
        .and_then(|r| r.get("result")?.get("value")?.as_bool())
        .unwrap_or(false)
}
