//! Unbrowse fork: sessions share a browser, each in its own tab.
//!
//! The node runs one browser per site, and several agents may browse the same site at once. Each agent's commands
//! carry its tab's label (`AGENT_BROWSER_TAB`), and run in that tab, or in the newest page it opened, under the daemon's
//! state lock. What a session's last snapshot numbered (its `@e` refs) and the frame it was in are parked under its
//! label while another session's command runs, and come back with it.

use std::collections::HashMap;

use serde_json::{json, Value};

use super::{handle_tab_new, handle_tab_switch, DaemonState, RefMap};

/// what a labelled tab's session had numbered, parked while another session's command
/// runs: its `@e` refs, the frame it was in, and the page they were made on.
pub(super) struct Parked {
    refs: RefMap,
    frame: Option<String>,
    target: String,
}

/// the tab a command names for itself, when it acts on a page. Tab management, browser
/// lifecycle and commands that touch no page run where they always did.
pub(super) fn command_tab<'a>(cmd: &'a Value, action: &str, skip_launch: bool) -> Option<&'a str> {
    let label = cmd.get("tab").and_then(Value::as_str).filter(|l| !l.is_empty())?;
    let own_tab = matches!(action, "tab_list" | "tab_new" | "tab_switch" | "tab_close" | "window_new" | "capture_forget");
    (!skip_launch && !own_tab).then_some(label)
}

/// makes the page of the session whose tab is labelled `label` the active one: the
/// newest page its tab opened that is still open (a popup, a `target=_blank` page, a 3-D Secure
/// window, and what those opened), else the tab itself, else the browser's lone blank page, else a
/// new tab. What the session being left had snapshotted (its `@e` refs) and the frame it was in are
/// parked under its label and come back with it, on the page they were made on.
pub(super) async fn enter_tab(state: &mut DaemonState, label: &str) -> Result<(), String> {
    if !super::super::browser::is_valid_label(label) {
        return Err(format!("Invalid tab label `{}`", label));
    }
    state.tabs_by_session = true;
    let (active_tab, active_target) = {
        let mgr = state.browser.as_ref().ok_or("Browser not launched")?;
        (mgr.active_tab_id(), mgr.active_target_id().ok().map(String::from))
    };
    let want = session_page(state, label);
    let refs_on = state.refs_target.clone().or_else(|| active_target.clone());
    if want.is_some() && want == active_tab && refs_on == active_target {
        return Ok(());
    }
    // The refs being left are the session's whose page they were made on, while that page is open.
    let leaving = refs_on.as_deref().and_then(|t| session_of_page(state, t)).zip(refs_on.clone()).map(|(owner, target)| {
        (owner, Parked { refs: state.ref_map.clone(), frame: state.active_frame_id.clone(), target })
    });
    match want {
        Some(tab_id) if Some(tab_id) == active_tab => {}
        Some(tab_id) => {
            handle_tab_switch(&json!({ "tabId": super::super::browser::format_tab_id(tab_id) }), state).await?;
        }
        None => {
            // Only the blank page a browser starts with is taken, never a page a session opened.
            let adopted = state.browser.as_mut().is_some_and(|mgr| mgr.page_count() == 1 && mgr.adopt_blank_active(label));
            if !adopted {
                handle_tab_new(&json!({ "label": label }), state).await?;
            }
        }
    }
    if let Some((owner, parked)) = leaving {
        state.parked_tabs.insert(owner, parked);
    }
    let now = state.browser.as_ref().and_then(|mgr| mgr.active_target_id().ok().map(String::from));
    restore_parked(state, label, now);
    Ok(())
}

/// gives the active page `now`, a page of the session labelled `label`, the refs and
/// frame that session parked on it, else none; and drops what was parked for tabs that have closed.
fn restore_parked(state: &mut DaemonState, label: &str, now: Option<String>) {
    let back = state.parked_tabs.remove(label).filter(|p| Some(&p.target) == now.as_ref());
    let (mut refs, frame) = back.map_or_else(|| (RefMap::new(), None), |p| (p.refs, p.frame));
    // Numbers go on from wherever the browser has reached: a session's old `@e3` must never come to name a new element.
    refs.set_next_ref_num(refs.next_ref_num().max(state.ref_map.next_ref_num()));
    state.ref_map = refs;
    state.active_frame_id = frame;
    state.refs_target = now;
    super::super::element::set_active_frame(state.active_frame_id.as_deref());
    if let Some(mgr) = state.browser.as_ref() {
        state.per_browser.parked_tabs.retain(|l, p| mgr.has_label(l) && mgr.has_target(&p.target));
        state.per_browser.opened_from.retain(|t, _| mgr.has_target(t));
    }
}

/// the tab a session labelled `label` acts in: the newest still-open page its own tab
/// opened, or one of those opened, else its tab. None when it has no tab yet.
fn session_page(state: &DaemonState, label: &str) -> Option<u32> {
    let mgr = state.browser.as_ref()?;
    let pages = mgr.pages_list();
    let own = pages.iter().find(|p| p.label.as_deref() == Some(label))?;
    let opened = pages
        .iter()
        .filter(|p| p.label.is_none() && opened_by(&state.opened_from, &p.target_id, &own.target_id))
        .map(|p| p.tab_id)
        .max();
    Some(opened.unwrap_or(own.tab_id))
}

/// whether the page `target` was opened by the page `by`, or by a page `by` opened.
fn opened_by(opened_from: &HashMap<String, String>, target: &str, by: &str) -> bool {
    let mut at = target;
    for _ in 0..32 {
        match opened_from.get(at) {
            Some(opener) if opener == by => return true,
            Some(opener) => at = opener,
            None => return false,
        }
    }
    false
}

/// the label of the session whose page `target` is: its own tab's, or the tab's that
/// opened it. None for a page no session's tab opened, or one that has closed.
fn session_of_page(state: &DaemonState, target: &str) -> Option<String> {
    let mgr = state.browser.as_ref()?;
    let pages = mgr.pages_list();
    let mut at = target;
    for _ in 0..32 {
        let page = pages.iter().find(|p| p.target_id == at)?;
        if let Some(label) = &page.label {
            return Some(label.clone());
        }
        at = state.opened_from.get(at)?;
    }
    None
}

/// After a tab closed (`result` is the close's answer), the refs and frame go only when the page they were numbered on,
/// `refs_on`, is the one that closed. Closing another tab (another session's, in a browser sessions share) leaves them
/// as they are; the tab that is active once the refs' own page closed gets back what its session parked on it.
pub(super) async fn after_tab_close(state: &mut DaemonState, refs_on: Option<String>, result: &Value) -> Result<(), String> {
    let closed = result.get("targetId").and_then(Value::as_str).map(String::from);
    let (refs_gone, now) = {
        let mgr = state.browser.as_ref().ok_or("Browser not launched")?;
        let gone = refs_on.is_none() || closed == refs_on || refs_on.as_deref().is_some_and(|t| !mgr.has_target(t));
        (gone, mgr.active_target_id().ok().map(String::from))
    };
    if refs_gone {
        let owner = now.as_deref().and_then(|t| session_of_page(state, t));
        state.active_iframe_sessions.clear();
        match owner {
            Some(owner) => restore_parked(state, &owner, now),
            None => {
                state.ref_map.begin_snapshot();
                state.active_frame_id = None;
                state.refs_target = None;
                super::super::element::set_active_frame(None);
            }
        }
        state.refresh_active_iframe_sessions().await;
    } else if let Some(label) = result.get("label").and_then(Value::as_str) {
        state.parked_tabs.remove(label);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    /// A command that acts on a page runs in the tab it names; managing tabs, the
    /// browser's own lifecycle and commands that touch no page run where they always did.
    #[test]
    fn a_page_command_runs_in_the_tab_it_names() {
        let named = |action: &str| {
            super::command_tab(&json!({ "action": action, "tab": "ua" }), action, super::super::skip_launch_action(action)).map(String::from)
        };
        for action in ["navigate", "snapshot", "click", "evaluate", "url", "title", "gettext", "cookies_get"] {
            assert_eq!(named(action).as_deref(), Some("ua"), "{action}");
        }
        for action in ["tab_list", "tab_new", "tab_switch", "tab_close", "close", "launch", "capture_forget"] {
            assert_eq!(named(action), None, "{action}");
        }
        assert_eq!(super::command_tab(&json!({ "action": "click" }), "click", false), None);
        assert_eq!(super::command_tab(&json!({ "action": "click", "tab": "" }), "click", false), None);
    }
}
