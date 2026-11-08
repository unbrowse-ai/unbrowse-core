//! Unbrowse fork: what the node itself asks the daemon, over its socket, beside an agent's commands.
//!
//! The node's housekeeping must never wait behind an agent's command, and never launch a browser of its own: one
//! launched for it would have none of the site's launch settings, its profile among them.

use serde_json::{json, Value};

use super::{error_response, success_response, DaemonState};

/// What the daemon can answer while a command holds its state lock (a script given
/// minutes, a slow page): the node's own housekeeping must not wait behind an agent's command. A
/// value the node asks the capture to forget is queued, and named before anything else is written
/// ([`super::super::capture::apply_queued`]); the tab list and DevTools address are answered as they were
/// after the last command.
#[derive(Default)]
pub struct WhileBusy {
    seen: std::sync::Mutex<Option<(Vec<Value>, String)>>,
    forgets: std::sync::Mutex<Vec<String>>,
}

impl WhileBusy {
    /// Notes what the browser has open now, for answering while busy.
    pub fn publish(&self, state: &DaemonState) {
        self.seen(state.browser.as_ref().map(|mgr| (mgr.tab_list(), mgr.get_cdp_url().to_string())));
    }

    /// Notes the tabs and DevTools address the browser has (none when it isn't running).
    pub(crate) fn seen(&self, seen: Option<(Vec<Value>, String)>) {
        if let Ok(mut s) = self.seen.lock() {
            *s = seen;
        }
    }

    /// The answer to `cmd` while another command holds the state, when it has one without it.
    pub fn answer(&self, cmd: &Value) -> Option<Value> {
        let id = cmd.get("id").and_then(Value::as_str).unwrap_or_default();
        match cmd.get("action").and_then(Value::as_str)? {
            "capture_forget" => {
                let Some(value) = cmd.get("value").and_then(Value::as_str) else {
                    return Some(error_response(id, "capture_forget needs a value"));
                };
                self.forgets.lock().ok()?.push(value.to_string());
                Some(success_response(id, json!({ "named": null, "queued": true })))
            }
            "tab_list" => {
                let (tabs, _) = self.seen.lock().ok()?.clone()?;
                Some(success_response(id, json!({ "tabs": tabs, "busy": true })))
            }
            "cdp_url" => {
                let (_, url) = self.seen.lock().ok()?.clone()?;
                Some(success_response(id, json!({ "cdpUrl": url })))
            }
            _ => None,
        }
    }

    /// The values queued to forget, taken.
    pub fn take_forgets(&self) -> Vec<String> {
        self.forgets.lock().map(|mut f| std::mem::take(&mut *f)).unwrap_or_default()
    }
}

/// The answer to a request of the node's that is settled before any of a command's own work, if `cmd` is one. What the
/// node asked to forget while another command ran is named first, whatever the command.
pub(super) fn answer_first(state: &mut DaemonState, cmd: &Value, action: &str, id: &str) -> Option<Value> {
    super::super::capture::apply_queued(state);

    // The node's own questions over the socket (`noLaunch`) never launch a browser.
    if cmd.get("noLaunch").and_then(Value::as_bool) == Some(true) && state.browser.is_none() && action != "capture_forget" {
        return Some(error_response(id, "Browser not launched"));
    }

    // The node names a value its learner found the site only checks (a code typed into a plain field), so the walk
    // record says the name, in what it already holds and from now on. Never launches anything.
    if action != "capture_forget" {
        return None;
    }
    super::super::capture::ensure(state);
    Some(match (cmd.get("value").and_then(Value::as_str), state.capture.as_mut()) {
        (Some(value), Some(log)) => success_response(id, json!({ "named": log.forget(value) })),
        (None, _) => error_response(id, "capture_forget needs a value"),
        (_, None) => success_response(id, json!({ "named": null })),
    })
}
