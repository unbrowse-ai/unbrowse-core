//! Unbrowse fork: a locator's mark is its own.
//!
//! `nth`, `getbyrole` and the `getby*` locators mark what they find with an attribute and act on what carries it.
//! Upstream's value was always `true`, so a mark left on a page picked the old element.

use super::{eval_body_in_active_frame, DaemonState};

/// How long taking a mark off may hold a command. The action it served may have left the page held by a dialog, and an
/// evaluate there gets no answer until the dialog goes, with the daemon's state lock held all that time. It still runs
/// then: giving up here only stops waiting for it.
const LOCATED_MARK_CLEANUP_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// A value for the element a locator found, its own to this use. A mark can outlive its command: a click that navigated
/// takes it off the next page, so the page keeps it, and the back-forward cache brings that page back. A fixed value
/// would then pick the old element instead of the one just found, and report success.
pub(super) fn located_mark() -> (String, String) {
    let id = uuid::Uuid::new_v4().simple().to_string();
    let mark = format!("'{id}'");
    (id, mark)
}

pub(super) fn located_selector(id: &str) -> String {
    format!("[data-agent-browser-located='{id}']")
}

/// Takes the mark off in the document a locator set it in.
pub(super) async fn clear_located_mark(state: &DaemonState, id: &str) {
    let Some(mgr) = state.browser.as_ref() else { return };
    let Ok(top_session) = mgr.active_session_id() else { return };
    let selector = located_selector(id);
    let body = format!(
        "(root) => {{ root.querySelector({})?.removeAttribute('data-agent-browser-located'); }}",
        serde_json::to_string(&selector).unwrap_or_default()
    );
    let clearing = eval_body_in_active_frame(
        mgr,
        state.active_frame_id.as_deref(),
        top_session,
        &state.iframe_sessions,
        &body,
    );
    let _ = tokio::time::timeout(LOCATED_MARK_CLEANUP_WAIT, clearing).await;
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Each use marks with a value of its own, so a mark a page kept from an earlier use never picks the old element.
    #[test]
    fn every_use_of_a_locator_marks_with_its_own_value() {
        let (first, first_mark) = located_mark();
        let (second, _) = located_mark();
        assert_ne!(first, second);
        assert_eq!(first_mark, format!("'{first}'"));
        assert_eq!(located_selector(&first), format!("[data-agent-browser-located='{first}']"));
    }
}
