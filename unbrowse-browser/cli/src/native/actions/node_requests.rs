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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::EnvGuard;

    /// The node's own question, with no browser open, is refused rather than launching one without the site's settings.
    #[test]
    fn a_node_request_never_launches_a_browser() {
        let mut state = DaemonState::new();
        let cmd = json!({ "id": "1", "action": "snapshot", "noLaunch": true });
        let answer = answer_first(&mut state, &cmd, "snapshot", "1").expect("answered before the command's own work");
        assert_eq!(answer["success"], false);
        assert_eq!(answer["error"], "Browser not launched");
        assert!(state.browser.is_none());
        // Without the mark, the command goes on to its own work.
        assert!(answer_first(&mut state, &json!({ "id": "2", "action": "snapshot" }), "snapshot", "2").is_none());
    }

    /// A forget names a value, and with no walk being recorded there is nothing to name it in.
    #[test]
    fn a_forget_needs_a_value_and_names_nothing_without_a_log() {
        let env = EnvGuard::new(&["UNBROWSE_CAPTURE_DIR"]);
        env.remove("UNBROWSE_CAPTURE_DIR");
        let mut state = DaemonState::new();
        let bare = json!({ "id": "1", "action": "capture_forget" });
        let refused = answer_first(&mut state, &bare, "capture_forget", "1").unwrap();
        assert_eq!(refused["error"], "capture_forget needs a value");
        let forget = json!({ "id": "2", "action": "capture_forget", "value": "123456", "noLaunch": true });
        let answered = answer_first(&mut state, &forget, "capture_forget", "2").unwrap();
        assert_eq!(answered["success"], true, "a forget is never refused for want of a browser: {answered}");
        assert!(answered["data"]["named"].is_null());
    }

    /// While a command holds the state, a forget is queued for the next one and the tab list is the last one seen.
    #[test]
    fn while_busy_queues_forgets_and_answers_from_what_it_last_saw() {
        let busy = WhileBusy::default();
        assert!(busy.answer(&json!({ "id": "1", "action": "tab_list" })).is_none(), "nothing seen yet");
        let queued = busy.answer(&json!({ "id": "2", "action": "capture_forget", "value": "s3cret" })).unwrap();
        assert_eq!(queued["data"]["queued"], true);
        assert_eq!(busy.take_forgets(), ["s3cret"]);
        assert!(busy.take_forgets().is_empty(), "taken once");
        busy.seen(Some((vec![json!({ "label": "ua" })], "ws://127.0.0.1:1/devtools/browser/x".into())));
        let tabs = busy.answer(&json!({ "id": "3", "action": "tab_list" })).unwrap();
        assert_eq!((tabs["data"]["busy"].clone(), tabs["data"]["tabs"][0]["label"].clone()), (json!(true), json!("ua")));
        assert!(busy.answer(&json!({ "id": "4", "action": "click" })).is_none(), "anything else waits its turn");
    }
}
