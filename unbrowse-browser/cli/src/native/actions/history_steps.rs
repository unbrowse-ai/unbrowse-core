//! Unbrowse fork: `back`, `forward` and `reload` wait for the page to get there instead of a fixed pause, and a step
//! that replaced the document drops the refs numbered in it.

use serde_json::{json, Value};
use tokio::sync::broadcast;

use super::{forget_document, CdpEvent, DaemonState};

/// Whether there is a history entry `step` away from `index`, of `entries`: with none, nothing will happen to wait for.
pub(super) fn history_has_step(index: i64, entries: usize, step: i64) -> bool {
    (0..entries as i64).contains(&(index + step))
}

/// How long a history step or reload is given to finish. Past this the command answers with the page as it stands.
const PAGE_SETTLE_TIMEOUT: tokio::time::Duration = tokio::time::Duration::from_secs(10);

/// Takes the active page `step` through its history, waits for it to get there, and answers where it is. A fixed pause
/// outlasted a page from cache and not one from the network: the command answered with the old address and the next one
/// landed mid-navigation.
pub(super) async fn step_through_history(state: &mut DaemonState, step: i64) -> Result<Value, String> {
    let mgr = state.browser.as_ref().ok_or("Browser not launched")?;
    let session_id = mgr.active_session_id()?.to_string();
    let history = mgr.client.send_command_no_params("Page.getNavigationHistory", Some(&session_id)).await?;
    let entries = history["entries"].as_array().map_or(0, Vec::len);
    let index = history["currentIndex"].as_i64().unwrap_or_default();
    if !history_has_step(index, entries, step) {
        let url = mgr.get_url().await.unwrap_or_default();
        return Ok(json!({ "url": url }));
    }
    let mut rx = mgr.client.subscribe();
    let script = if step < 0 { "history.back()" } else { "history.forward()" };
    mgr.evaluate(script, None).await?;
    let replaced = wait_for_page_to_settle(&mut rx, &session_id).await;
    let url = mgr.get_url().await.unwrap_or_default();
    if replaced {
        forget_document(state, Some(&session_id));
        state.refresh_active_iframe_sessions().await;
    }
    Ok(json!({ "url": url }))
}

/// Waits until a page has gone where it was sent: a load, or a move inside the document. True when the document was
/// replaced, false when it stayed (its refs still hold) or nothing came in time.
pub(super) async fn wait_for_page_to_settle(rx: &mut broadcast::Receiver<CdpEvent>, session_id: &str) -> bool {
    let mut replaced = false;
    let _ = tokio::time::timeout(PAGE_SETTLE_TIMEOUT, async {
        loop {
            match rx.recv().await {
                Ok(event) if event.session_id.as_deref() == Some(session_id) => match event.method.as_str() {
                    "Page.navigatedWithinDocument" if !replaced => return,
                    "Page.frameNavigated" if event.params["frame"].get("parentId").is_none() => replaced = true,
                    "Page.loadEventFired" if replaced => return,
                    _ => {}
                },
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => return,
            }
        }
    })
    .await;
    replaced
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With nowhere to go a history step changes nothing, so a command that waited for it would only run out its time.
    #[test]
    fn a_history_step_past_either_end_is_nothing_to_wait_for() {
        assert!(history_has_step(1, 2, -1));
        assert!(!history_has_step(0, 2, -1));
        assert!(history_has_step(0, 2, 1));
        assert!(!history_has_step(1, 2, 1));
        assert!(!history_has_step(0, 0, 1));
    }
}
