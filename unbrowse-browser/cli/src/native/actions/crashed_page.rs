//! Unbrowse fork: a crashed renderer (`Inspector.targetCrashed`) refuses the commands that need it with `tab_crashed`
//! until it loads again. A crashed tab stays listed and its session stays open, so without this the next command waited
//! 30 s and blamed the script.

use super::{skip_launch_action, DaemonState};

/// What still works on a page whose renderer crashed: loading it again, leaving it, and whatever touches no
/// page. Anything else waits out its whole timeout on a renderer that will never answer.
fn works_on_a_crashed_page(action: &str) -> bool {
    skip_launch_action(action)
        || matches!(
            action,
            "navigate" | "reload" | "tab_list" | "tab_new" | "tab_switch" | "tab_close" | "window_new"
        )
}

/// The answer to a command that needs a page that crashed, said at once instead of after a timeout.
pub(super) fn crashed_page_refusal(state: &DaemonState, action: &str) -> Option<String> {
    if works_on_a_crashed_page(action) {
        return None;
    }
    let session = state.browser.as_ref()?.active_session_id().ok()?;
    state.per_browser.crashed_pages.contains(session).then(|| {
        format!(
            "{} the renderer of the active tab crashed. `reload` or `open <url>` loads it again; `tab new` or `tab <ref>` leaves it",
            TAB_CRASHED_PREFIX
        )
    })
}

/// Prefix of the refusal above, and its machine-readable code.
pub(super) const TAB_CRASHED_PREFIX: &str = "tab_crashed:";

#[cfg(test)]
mod tests {
    /// A crashed renderer answers nothing, so a command that needs one is refused; loading the page again and leaving it
    /// are how an agent gets out.
    #[test]
    fn a_crashed_page_leaves_a_way_out_and_nothing_else() {
        for way_out in ["reload", "navigate", "tab_new", "tab_switch", "tab_close", "tab_list", "close"] {
            assert!(super::works_on_a_crashed_page(way_out), "{way_out} must work on a crashed page");
        }
        for needs_renderer in ["snapshot", "click", "evaluate", "fill", "url", "title", "screenshot"] {
            assert!(!super::works_on_a_crashed_page(needs_renderer), "{needs_renderer} would wait on a dead renderer");
        }
        let resp = super::super::error_response("1", &format!("{} x", super::TAB_CRASHED_PREFIX));
        assert_eq!(resp["code"], "tab_crashed");
    }
}
