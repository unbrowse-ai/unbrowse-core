//! Unbrowse fork: a page a page opens has the session's identity for its first document.
//!
//! The background task that resumes an auto-attached target is the one that readies it, so a popup or a frame has the
//! session's user agent, time zone, locale, geolocation, headers and init scripts before its first load; upstream
//! resumed it first and left that to a later tick.

use super::{send_session_setup, CdpClient, DaemonState, SessionSetup, TargetInfo};
use super::super::browser::should_track_target;

/// Whether a target starts running on its own, with no command of ours to prepare it first: a page a page opened, and a
/// document inside one. A worker has no document, and a tab this daemon opened, or a person did, has no opener: the first
/// waits for [`apply_session_setup`] from the command that made it, and the second has no first load to protect.
pub(super) fn target_runs_before_any_command_reaches_it(target: &TargetInfo) -> bool {
    match target.target_type.as_str() {
        "iframe" | "other" => true,
        _ => should_track_target(target) && target.opener_id.as_deref().is_some_and(|opener| !opener.is_empty()),
    }
}

/// Whether a CDP failure says the target itself has gone. Pages close at any moment, and one closed between attach and
/// setup can't have been reached by anything: it is no failure of the controls, and no reason to close a whole browser.
pub(super) fn target_went_away(error: &str) -> bool {
    ["Session with given id not found", "No target with given id", "Target closed", "Not attached to an active page"]
        .iter()
        .any(|gone| error.contains(gone))
}

/// Gives a paused target the session's setup, to be in place for its first document, and answers which init scripts it
/// took. Setup is per target session and needs the domains on; a target that refuses one still gets the rest.
pub(super) async fn ready_target_for_its_first_document(
    client: &CdpClient,
    session_id: &str,
    setup: &SessionSetup,
) -> Vec<(String, String, String)> {
    if setup.is_empty() {
        return Vec::new();
    }
    let _ = client.send_command_no_params("Page.enable", Some(session_id)).await;
    let _ = client.send_command_no_params("Network.enable", Some(session_id)).await;
    match send_session_setup(client, session_id, setup).await {
        Ok(scripts) => scripts
            .into_iter()
            .map(|(handle, identifier)| (handle, session_id.to_string(), identifier))
            .collect(),
        Err(error) => {
            if !target_went_away(&error) {
                eprintln!("Warning: failed to give a new target the session's setup: {error}");
            }
            Vec::new()
        }
    }
}

/// Keeps what the background task reads in step with the session, after each command. With anything to carry, pages a
/// page opens have to pause at birth for it, and only browser-level auto-attach does that.
pub(super) async fn publish_session_setup(state: &mut DaemonState) {
    *state.setup_for_new_targets.lock().unwrap_or_else(|e| e.into_inner()) = state.session_setup.clone();
    merge_init_script_copies(state);
    if let Some(mgr) = state.browser.as_mut() {
        mgr.session_user_agent = state.session_setup.user_agent.clone();
    }
    if state.session_setup.is_empty() || state.network_auto_attach_installed {
        return;
    }
    let Some(mgr) = state.browser.as_ref().filter(|mgr| !mgr.is_direct_page_connection()) else {
        return;
    };
    state.network_auto_attach_installed = mgr.enable_browser_auto_attach_pub().await.is_ok();
}

/// Takes in the copies of init scripts the background task made, so each can be removed from where it went.
pub(super) fn merge_init_script_copies(state: &mut DaemonState) {
    let copies = std::mem::take(&mut *state.init_script_copies.lock().unwrap_or_else(|e| e.into_inner()));
    for (handle, session, identifier) in copies {
        if let Some(script) = state.session_setup.init_scripts.iter_mut().find(|s| s.identifier == handle) {
            script.session_identifiers.insert(session, identifier);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A page that closes between attach and setup is not a failure of the controls: only a target still there can leak.
    #[test]
    fn a_target_that_went_away_is_no_failure_of_the_controls() {
        assert!(target_went_away("CDP error (Fetch.enable): Session with given id not found."));
        assert!(target_went_away("CDP error (Target.attachToTarget): No target with given id found"));
        assert!(!target_went_away("CDP error (Fetch.enable): Invalid parameters"));
        assert!(!target_went_away("Timeout waiting for Fetch.enable"));
    }

    /// Who has to prepare a target before it runs: nobody will come for a popup or a frame, and the command that opened
    /// a tab of ours does that itself, so one prepared twice would run every script twice.
    #[test]
    fn only_a_target_nothing_else_prepares_is_readied_when_it_attaches() {
        let target = |kind: &str, opener: Option<&str>| TargetInfo {
            target_id: "t".to_string(),
            target_type: kind.to_string(),
            title: String::new(),
            url: "https://example.test/".to_string(),
            attached: None,
            browser_context_id: None,
            opener_id: opener.map(str::to_string),
        };
        assert!(target_runs_before_any_command_reaches_it(&target("page", Some("opener"))));
        assert!(target_runs_before_any_command_reaches_it(&target("iframe", None)));
        assert!(target_runs_before_any_command_reaches_it(&target("other", None)));
        assert!(!target_runs_before_any_command_reaches_it(&target("page", None)));
        assert!(!target_runs_before_any_command_reaches_it(&target("page", Some(""))));
        assert!(!target_runs_before_any_command_reaches_it(&target("service_worker", None)));
    }
}
