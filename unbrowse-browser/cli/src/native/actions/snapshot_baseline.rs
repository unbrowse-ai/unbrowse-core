//! Unbrowse fork: what `diff snapshot` compares with.
//!
//! Upstream's help promises the last snapshot, but it kept none: with no `--baseline` it compared with nothing and every
//! line read as added. The daemon keeps each page session's last snapshot and what it was taken with.

use serde_json::{json, Value};

use super::{snapshot_options, DaemonState, SnapshotOptions};

/// The last snapshot taken of a page session, which `diff snapshot` compares with when it
/// names no baseline. `options` says what the tree holds: trees taken differently differ everywhere.
#[derive(Debug, Clone)]
pub(super) struct LastSnapshot {
    options: String,
    tree: String,
}

/// What `diff snapshot` compares with. A named baseline is a file, read as any file a command names is
/// (`file_root`), so a mistyped path is an error, never text to compare. With none named it is the session's last
/// snapshot. Upstream kept no such thing and compared with nothing, so every line read as added.
pub(super) fn snapshot_baseline(
    named: Option<&str>,
    last: Option<&LastSnapshot>,
    options: &str,
    root: &std::path::Path,
) -> Result<String, String> {
    let Some(named) = named else {
        let last = last.ok_or("No snapshot to compare with yet: take one with `snapshot`, or pass --baseline <file>")?;
        if last.options != options {
            return Err("The last snapshot was taken differently: take one with the same options as this diff, or pass --baseline <file>".to_string());
        }
        return Ok(last.tree.clone());
    };
    let path = super::super::file_root::input_path_in(named, root)?;
    let mut contents = std::fs::read_to_string(path).map_err(|e| format!("Failed to read baseline: {}", e))?;
    // Plain CLI output ends with one newline when redirected to a baseline file.
    if contents.ends_with('\n') {
        contents.pop();
        if contents.ends_with('\r') {
            contents.pop();
        }
    }
    Ok(contents)
}

/// What a snapshot was taken with, as a command would name it, so `snapshot_options` reads it back.
pub(super) fn snapshot_options_key(options: &SnapshotOptions) -> String {
    json!({
        "selector": options.selector,
        "interactive": options.interactive,
        "compact": options.compact,
        "maxDepth": options.depth,
        "urls": options.urls,
    })
    .to_string()
}

/// How `diff snapshot` takes its tree. Naming no options and no baseline, it is taken as the last snapshot was, so
/// `snapshot -i`, an action, `diff snapshot` compares like with like.
pub(super) fn diff_snapshot_options(cmd: &Value, last: Option<&LastSnapshot>) -> SnapshotOptions {
    let named = ["baseline", "selector", "maxDepth"].iter().any(|key| cmd.get(*key).is_some_and(|v| !v.is_null()))
        || cmd.get("compact").and_then(Value::as_bool).unwrap_or(false);
    match last {
        Some(last) if !named => snapshot_options(&serde_json::from_str(&last.options).unwrap_or_default()),
        _ => snapshot_options(cmd),
    }
}

/// Keeps a page session's last snapshot, for as many sessions as `snapshot_revisions` keeps.
pub(super) fn remember_snapshot(state: &mut DaemonState, session_id: String, options: String, tree: String) {
    if state.last_snapshots.len() >= 32 && !state.last_snapshots.contains_key(&session_id) {
        if let Some(any) = state.last_snapshots.keys().next().cloned() {
            state.last_snapshots.remove(&any);
        }
    }
    state.last_snapshots.insert(session_id, LastSnapshot { options, tree });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn last(options: &str, tree: &str) -> LastSnapshot {
        LastSnapshot { options: options.into(), tree: tree.into() }
    }

    #[test]
    fn a_diff_before_any_snapshot_says_so_rather_than_calling_everything_added() {
        let root = tempfile::tempdir().unwrap();
        let refused = snapshot_baseline(None, None, "plain", root.path()).unwrap_err();
        assert!(refused.contains("--baseline"), "{refused}");
    }

    #[test]
    fn a_diff_compares_with_the_last_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let taken = last("plain", "- button \"Save\"");
        assert_eq!(snapshot_baseline(None, Some(&taken), "plain", root.path()).unwrap(), taken.tree);
    }

    #[test]
    fn a_diff_taken_differently_from_the_last_snapshot_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let taken = last("interactive", "- button \"Save\"");
        let refused = snapshot_baseline(None, Some(&taken), "plain", root.path()).unwrap_err();
        assert!(refused.contains("same options"), "{refused}");
    }

    #[test]
    fn a_mistyped_baseline_is_an_error_not_the_text_to_compare() {
        let root = tempfile::tempdir().unwrap();
        assert!(snapshot_baseline(Some("befor.txt"), None, "plain", root.path()).is_err());
    }

    #[test]
    fn a_named_baseline_wins_over_the_last_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("before.txt");
        std::fs::write(&file, "- link \"Home\"").unwrap();
        let taken = last("plain", "- button \"Save\"");
        let got = snapshot_baseline(file.to_str(), Some(&taken), "plain", root.path()).unwrap();
        assert_eq!(got, "- link \"Home\"");
    }

    #[test]
    fn a_baseline_outside_the_file_root_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let file = elsewhere.path().join("secret.txt");
        std::fs::write(&file, "not the agent's to read").unwrap();
        assert!(snapshot_baseline(file.to_str(), None, "plain", root.path()).is_err());
    }

    #[test]
    fn a_diff_naming_nothing_is_taken_as_the_last_snapshot_was() {
        let key = snapshot_options_key(&snapshot_options(&json!({ "interactive": true, "selector": "#main", "maxDepth": 3 })));
        let taken = last(&key, "- button \"Save\"");
        let options = diff_snapshot_options(&json!({ "action": "diff_snapshot" }), Some(&taken));
        assert_eq!(snapshot_options_key(&options), key);
    }

    #[test]
    fn a_diff_naming_its_own_options_or_a_baseline_keeps_them() {
        let key = snapshot_options_key(&snapshot_options(&json!({ "interactive": true })));
        let taken = last(&key, "- button \"Save\"");
        let plain = snapshot_options_key(&snapshot_options(&json!({})));
        let with_file = diff_snapshot_options(&json!({ "baseline": "before.txt" }), Some(&taken));
        assert_eq!(snapshot_options_key(&with_file), plain);
        let compact = diff_snapshot_options(&json!({ "compact": true }), Some(&taken));
        assert!(compact.compact && !compact.interactive);
        let root = tempfile::tempdir().unwrap();
        let refused = snapshot_baseline(None, Some(&taken), &snapshot_options_key(&compact), root.path());
        assert!(refused.is_err(), "own options unlike the last snapshot's can't be compared with it");
    }

    #[test]
    fn a_snapshot_remembered_is_the_one_the_next_diff_compares_with() {
        let mut state = DaemonState::new();
        remember_snapshot(&mut state, "tab".into(), "plain".into(), "first".into());
        remember_snapshot(&mut state, "tab".into(), "plain".into(), "second".into());
        let root = tempfile::tempdir().unwrap();
        let got = snapshot_baseline(None, state.last_snapshots.get("tab"), "plain", root.path()).unwrap();
        assert_eq!(got, "second");
        assert!(state.last_snapshots.get("another tab").is_none(), "each page session has its own");
    }

    #[test]
    fn last_snapshots_stay_bounded_however_many_tabs_come_and_go() {
        let mut state = DaemonState::new();
        for tab in 0..100 {
            remember_snapshot(&mut state, format!("tab-{tab}"), "plain".into(), "tree".into());
        }
        assert_eq!(state.last_snapshots.len(), 32);
        assert!(state.last_snapshots.contains_key("tab-99"));
    }

    #[test]
    fn a_saved_baseline_loses_the_newline_a_redirect_added() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("before.txt");
        std::fs::write(&file, "- button \"Save\"\r\n").unwrap();
        let got = snapshot_baseline(file.to_str(), None, "plain", root.path()).unwrap();
        assert_eq!(got, "- button \"Save\"");
    }
}
