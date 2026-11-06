//! Unbrowse fork: passive capture for route learning ("Map while browsing").
//!
//! When `UNBROWSE_CAPTURE_DIR` is set, each session appends a JSON-lines log to
//! `<dir>/<session>.jsonl` while the agent browses: one line per finished request (a HAR 1.2
//! entry, cookies included) and one per agent action, with the values it typed. Nothing has to
//! be started or stopped; the node reads the log.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use super::actions::{har_entry_to_json, DaemonState, HarContentMode};

// The engine's capture primitives live in agent-browser-core: the node links
// the same library instead of driving a daemon over a socket.
pub use agent_browser_core::capture::{now_secs, CaptureLog, CAPTURE_DIR_ENV, LOGGED_ACTIONS, SETTLE};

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

/// Names in the log every value the node asked it to forget while another command held the
/// daemon's state ([`super::actions::WhileBusy`]): in what it already holds, and from now on. Runs
/// before anything else is written.
pub fn apply_queued(state: &mut DaemonState) {
    let values = state.while_busy.take_forgets();
    if values.is_empty() {
        return;
    }
    ensure(state);
    if let Some(log) = state.capture.as_mut() {
        for value in values {
            log.forget(&value);
        }
    }
}

/// Writes finished requests that have settled, or all of them when `all` (the session is
/// closing). Written requests leave memory unless a HAR recording is also running.
pub fn flush(state: &mut DaemonState, all: bool) {
    apply_queued(state);
    let Some(log) = state.capture.as_mut() else { return };
    let due = if all { log.drain_pending() } else { log.settled() };
    for request_id in due {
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

/// Logs a page-driving action, stamped with the moment before it runs. For typed text, also
/// whether the field is a password or one-time code; such a value is written as its name
/// (`secret:<n>`, or the vault reference the node filled it from), never as typed. A value
/// is only typed once the typing finished: for `fill`, `type` and `select` the line is handed back
/// to be written when the command succeeds ([`log_done`]), so a fill aimed at a field that wasn't
/// there never reads as typed. Every other action is written at once.
pub async fn log_action(state: &mut DaemonState, action: &str, cmd: &Value) -> Option<Value> {
    if state.capture.is_none() || !LOGGED_ACTIONS.contains(&action) {
        return None;
    }
    let selector = cmd.get("selector").and_then(Value::as_str);
    let value = match action {
        "fill" => cmd.get("value").cloned(),
        "type" | "keyboard" => cmd.get("text").cloned(),
        // A select is logged by what it sends: the chosen options' values, which a page's label ("Savings") need
        // not say (`1`).
        "select" => match selector {
            Some(sel) => Some(option_values(state, sel, cmd.get("values").cloned().unwrap_or(Value::Null)).await),
            None => cmd.get("values").cloned(),
        },
        "press" => cmd.get("key").cloned(),
        "navigate" => cmd.get("url").cloned(),
        _ => None,
    };
    // A login the node fills from its vault comes with its reference (`as`), which the log says instead of the
    // password. Agents can't send one: it isn't a flag the CLI parses, only a field the node puts on the request.
    let named = cmd.get("as").and_then(Value::as_str).filter(|_| matches!(action, "fill" | "type"));
    let secret = match (action, selector) {
        _ if named.is_some() => true,
        ("fill" | "type", Some(sel)) => field_is_secret(state, sel).await,
        _ => false,
    };
    // From here on the log, and every request that sends it, carries the secret's name, never the secret.
    if secret {
        if let (Some(text), Some(log)) = (value.as_ref().and_then(Value::as_str), state.capture.as_mut()) {
            log.keep_secret(text, named);
        }
    }
    let t = now_secs();
    // The field's own name for the learner: its name attribute, id, aria-label,
    // label text or placeholder, so routes name inputs the way a person would
    // ("Search Wikipedia") instead of by CSS selector.
    let field = match (action, selector) {
        ("fill" | "type" | "select", Some(sel)) => field_name(state, sel).await,
        _ => None,
    };
    let line = json!({ "type": "action", "t": t, "action": action, "selector": selector, "field": field, "value": value, "secret": secret });
    if matches!(action, "fill" | "type" | "select") {
        return Some(line);
    }
    if let Some(log) = state.capture.as_mut() {
        log.write(line);
    }
    None
}

/// Writes a typed action [`log_action`] held back, once its command succeeded.
pub fn log_done(state: &mut DaemonState, line: Option<Value>) {
    if let (Some(line), Some(log)) = (line, state.capture.as_mut()) {
        log.write(line);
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

/// The values a select at `selector` sends for the options `chosen` names, each by its value or its text: a page's
/// form sends an option's value, which its label need not say. A choice no option matches stays as it was chosen.
async fn option_values(state: &DaemonState, selector: &str, chosen: Value) -> Value {
    let Some(mgr) = state.browser.as_ref() else { return chosen };
    let Ok(session_id) = mgr.active_session_id() else { return chosen };
    let Ok((object_id, sid)) = super::element::resolve_element_object_id(&mgr.client, session_id, &state.ref_map, selector, &state.iframe_sessions).await else {
        return chosen;
    };
    let map = "function(chosen) { const all = Array.isArray(chosen) ? chosen : [chosen]; \
        const opts = this.options ? Array.from(this.options) : []; \
        return all.map((c) => { const s = String(c); const o = opts.find((o) => o.value === s) || opts.find((o) => (o.text || '').trim() === s.trim() || o.label === s); return o ? o.value : s; }); }";
    mgr.client
        .send_command(
            "Runtime.callFunctionOn",
            Some(json!({ "objectId": object_id, "functionDeclaration": map, "arguments": [{ "value": chosen.clone() }], "returnByValue": true })),
            Some(&sid),
        )
        .await
        .ok()
        .and_then(|r| r.get("result")?.get("value").cloned())
        .filter(Value::is_array)
        .unwrap_or(chosen)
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

/// The most of a frame's payload kept in the log: a socket can stream large updates, and what an agent sends is small.
const FRAME_LIMIT: usize = 64 * 1024;

/// One of a page's socket events as a capture line: the socket's address when it opens, the headers it opened
/// with and was answered with, and each frame sent or received with its text (binary frames stay base64, as
/// Chrome reports them).
pub fn socket_line(method: &str, params: &Value) -> Option<Value> {
    let id = params.get("requestId").and_then(Value::as_str)?;
    let t = now_secs();
    let headers = |v: Option<&Value>| v.cloned().unwrap_or(Value::Null);
    let frame = |dir: &str| {
        let r = params.get("response")?;
        let opcode = r.get("opcode").and_then(Value::as_u64).unwrap_or(1);
        let data = r.get("payloadData").and_then(Value::as_str).unwrap_or_default();
        let data: String = data.chars().take(FRAME_LIMIT).collect();
        Some(json!({ "type": "socket", "t": t, "id": id, "event": dir, "opcode": opcode, "data": data }))
    };
    match method {
        "Network.webSocketCreated" => {
            Some(json!({ "type": "socket", "t": t, "id": id, "event": "open", "url": params.get("url").cloned().unwrap_or(Value::Null) }))
        }
        "Network.webSocketWillSendHandshakeRequest" => Some(
            json!({ "type": "socket", "t": t, "id": id, "event": "handshake", "headers": headers(params.pointer("/request/headers")) }),
        ),
        "Network.webSocketHandshakeResponseReceived" => Some(json!({
            "type": "socket", "t": t, "id": id, "event": "accepted",
            "status": params.pointer("/response/status").cloned().unwrap_or(Value::Null),
            "headers": headers(params.pointer("/response/headers")),
        })),
        "Network.webSocketFrameSent" => frame("sent"),
        "Network.webSocketFrameReceived" => frame("received"),
        "Network.webSocketClosed" => Some(json!({ "type": "socket", "t": t, "id": id, "event": "closed" })),
        _ => None,
    }
}
