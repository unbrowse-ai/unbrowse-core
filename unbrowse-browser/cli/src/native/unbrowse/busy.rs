//! Unbrowse fork: what the daemon can answer while a command holds its state (a script given minutes, a
//! slow page). The node's own housekeeping must not wait behind an agent's command: a value it asks the
//! capture to forget is queued and named before anything else is written, and the tab list and DevTools
//! address are answered as they were after the last command.

use serde_json::{json, Value};

#[derive(Default)]
pub struct WhileBusy {
    seen: std::sync::Mutex<Option<(Vec<Value>, String)>>,
    forgets: std::sync::Mutex<Vec<String>>,
}

impl WhileBusy {
    /// Notes the tabs and DevTools address the browser has now (none when it isn't running).
    pub fn seen(&self, seen: Option<(Vec<Value>, String)>) {
        if let Ok(mut s) = self.seen.lock() {
            *s = seen;
        }
    }

    /// The answer to `cmd` while another command holds the state, when it has one without it.
    pub fn answer(&self, cmd: &Value) -> Option<Value> {
        let id = cmd.get("id").and_then(Value::as_str).unwrap_or_default();
        let ok = |data: Value| json!({ "id": id, "success": true, "data": data });
        match cmd.get("action").and_then(Value::as_str)? {
            "capture_forget" => {
                let Some(value) = cmd.get("value").and_then(Value::as_str) else {
                    return Some(json!({ "id": id, "success": false, "error": "capture_forget needs a value" }));
                };
                self.forgets.lock().ok()?.push(value.to_string());
                Some(ok(json!({ "named": null, "queued": true })))
            }
            "tab_list" => {
                let (tabs, _) = self.seen.lock().ok()?.clone()?;
                Some(ok(json!({ "tabs": tabs, "busy": true })))
            }
            "cdp_url" => {
                let (_, url) = self.seen.lock().ok()?.clone()?;
                Some(ok(json!({ "cdpUrl": url })))
            }
            _ => None,
        }
    }

    /// The values queued to forget, taken.
    pub fn take_forgets(&self) -> Vec<String> {
        self.forgets.lock().map(|mut f| std::mem::take(&mut *f)).unwrap_or_default()
    }
}

type State = std::sync::Arc<tokio::sync::Mutex<super::super::actions::DaemonState>>;

/// Each daemon state's handle, kept outside the lock so it can be read while the lock is held.
static HANDLES: std::sync::Mutex<Vec<(usize, std::sync::Arc<WhileBusy>)>> = std::sync::Mutex::new(Vec::new());

fn handle_of(state: &State) -> Option<std::sync::Arc<WhileBusy>> {
    let key = std::sync::Arc::as_ptr(state) as usize;
    HANDLES.lock().ok()?.iter().find(|(k, _)| *k == key).map(|(_, busy)| busy.clone())
}

/// The answer to `cmd` when another command holds `state` and the question is one that needn't wait.
pub fn while_held(state: &State, cmd: &Value) -> Option<Value> {
    let key = std::sync::Arc::as_ptr(state) as usize;
    match state.try_lock() {
        Ok(held) => {
            let mut handles = HANDLES.lock().ok()?;
            if !handles.iter().any(|(k, _)| *k == key) {
                handles.push((key, held.unbrowse.busy.clone()));
            }
            None
        }
        Err(_) => handle_of(state).and_then(|busy| busy.answer(cmd)),
    }
}

/// A `close` that arrives while another command holds the state closes the browser now, through the DevTools address
/// noted for it, rather than waiting behind that command. Windows, 22 Nov 2026 (UNB-277): a page that never finished
/// held the walk's `open`, the walk's `close` waited out the program's 30 s read behind it and gave up, and the browser
/// ran on after the walk had ended. With the browser gone the held command fails at once, and the close then runs as
/// any close does. Says whether it closed one.
pub async fn close_under(state: &State) -> bool {
    if state.try_lock().is_ok() {
        return false;
    }
    let Some(url) = handle_of(state).and_then(|busy| busy.seen.lock().ok()?.as_ref().map(|(_, url)| url.clone())) else {
        return false;
    };
    if url.is_empty() {
        return false;
    }
    let close = async {
        let client = super::super::cdp::client::CdpClient::connect(&url).await?;
        // The browser may go before it answers: what matters is that it goes.
        let _ = client.send_command("Browser.close", None, None).await;
        Ok::<(), String>(())
    };
    matches!(tokio::time::timeout(std::time::Duration::from_secs(5), close).await, Ok(Ok(())))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value to forget is taken at once and named later; the tab list and DevTools address are the last ones noted.
    /// UNB-277: a close that arrives while another command holds the state (a page that never finishes) tells the
    /// browser to close at once, through the address noted for it, instead of waiting behind that command.
    #[tokio::test]
    async fn a_close_while_a_command_holds_the_state_closes_the_browser_now() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let (told, mut heard) = tokio::sync::mpsc::unbounded_channel::<String>();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let told = told.clone();
                tokio::spawn(async move {
                    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else { return };
                    while let Some(Ok(Message::Text(text))) = ws.next().await {
                        let request: Value = serde_json::from_str(&text).unwrap();
                        let _ = told.send(request["method"].as_str().unwrap_or_default().to_string());
                        let _ = ws.send(Message::Text(json!({ "id": request["id"], "result": {} }).to_string().into())).await;
                    }
                });
            }
        });
        let state: State = std::sync::Arc::new(tokio::sync::Mutex::new(crate::native::actions::DaemonState::new()));
        // The daemon meets the state at its first command, as it does when it starts.
        assert!(while_held(&state, &json!({ "action": "tab_list" })).is_none());
        state.lock().await.unbrowse.busy.seen(Some((Vec::new(), url)));
        assert!(!close_under(&state).await, "with nothing holding the state, a close runs as any close does");
        let held = state.lock().await;
        let started = std::time::Instant::now();
        assert!(close_under(&state).await, "the browser was not told to close");
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "the close waited {:?}", started.elapsed());
        let closed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while let Some(method) = heard.recv().await {
                if method == "Browser.close" {
                    return true;
                }
            }
            false
        })
        .await;
        drop(held);
        assert_eq!(closed, Ok(true), "the browser never heard Browser.close");
    }

    #[test]
    fn the_nodes_questions_are_answered_while_a_command_runs() {
        let busy = WhileBusy::default();
        assert!(busy.answer(&json!({ "action": "tab_list" })).is_none(), "nothing noted yet");
        busy.seen(Some((vec![json!({ "label": "a" })], "ws://127.0.0.1:1/devtools".into())));
        assert_eq!(busy.answer(&json!({ "id": "1", "action": "tab_list" })).unwrap()["data"]["tabs"][0]["label"], "a");
        assert_eq!(busy.answer(&json!({ "action": "cdp_url" })).unwrap()["data"]["cdpUrl"], "ws://127.0.0.1:1/devtools");
        assert_eq!(busy.answer(&json!({ "action": "capture_forget", "value": "123456" })).unwrap()["data"]["queued"], true);
        assert_eq!(busy.take_forgets(), ["123456"]);
        assert!(busy.answer(&json!({ "action": "click" })).is_none(), "a page command waits its turn");
    }
}
