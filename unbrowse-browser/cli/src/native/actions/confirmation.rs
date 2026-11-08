//! Unbrowse fork: a yes is for the command it was asked about.
//!
//! The daemon makes each confirmation's id (`c_<hex>`) and `confirm` and `deny` must name it, so an approval can't reach
//! a later command that took the slot. A question lasts 60 s, as the help says.

use serde_json::{json, Value};

use super::{error_response, DaemonState, PendingConfirmation};

/// How long a question waits for its answer. A yes given later was given for a page that has moved on (the help says 60 s).
const CONFIRMATION_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

impl PendingConfirmation {
    fn new(action: &str, cmd: &Value, approved_actions: Vec<String>) -> Result<Self, String> {
        let mut bytes = [0u8; 4];
        getrandom::getrandom(&mut bytes).map_err(|e| format!("Failed to make a confirmation id: {e}"))?;
        let id = format!("c_{}", bytes.iter().map(|b| format!("{b:02x}")).collect::<String>());
        Ok(Self { id, asked_at: std::time::Instant::now(), action: action.to_string(), cmd: cmd.clone(), approved_actions })
    }

    /// Why `answer` doesn't settle this question, if it doesn't.
    fn refuses(&self, answer: Option<&str>, waited: std::time::Duration) -> Option<String> {
        if waited >= CONFIRMATION_WAIT {
            return Some(format!("The confirmation for '{}' expired after {} s: send the command again", self.action, CONFIRMATION_WAIT.as_secs()));
        }
        match answer {
            Some(id) if id == self.id => None,
            Some(id) => Some(format!("Confirmation {id} is no longer pending: a later command is waiting as {}. Send the command again", self.id)),
            None => Some(format!("Say which confirmation this answers: {} ('{}') is pending", self.id, self.action)),
        }
    }
}

/// Holds `cmd` until its owner answers, and asks them. A later question takes the place of one not yet answered, whose id
/// then answers nothing.
pub(super) fn ask_confirmation(action: &str, cmd: &Value, request_id: &str, state: &mut DaemonState) -> Value {
    let approved = state.confirmed_policy_actions.iter().cloned().collect();
    match PendingConfirmation::new(action, cmd, approved) {
        Ok(pending) => {
            let confirmation_id = pending.id.clone();
            state.pending_confirmation = Some(pending);
            json!({
                "id": request_id,
                "success": true,
                "data": {
                    "confirmation_required": true,
                    "confirmation_id": confirmation_id,
                    "action": action,
                },
            })
        }
        Err(e) => error_response(request_id, &e),
    }
}

/// The question `cmd` answers, taken from its slot. An answer that names another question leaves the waiting one alone;
/// one that came too late clears it.
pub(super) fn answered_confirmation(cmd: &Value, state: &mut DaemonState) -> Result<PendingConfirmation, String> {
    let pending = state.pending_confirmation.as_ref().ok_or("No pending confirmation")?;
    let waited = pending.asked_at.elapsed();
    if let Some(why) = pending.refuses(cmd.get("confirmationId").and_then(Value::as_str), waited) {
        if waited >= CONFIRMATION_WAIT {
            state.pending_confirmation = None;
        }
        return Err(why);
    }
    state.pending_confirmation.take().ok_or_else(|| "No pending confirmation".to_string())
}

#[cfg(test)]
mod tests {
    use super::super::{execute_command, ActionPolicy};
    use super::*;
    use std::fs;

    fn policy_state(policy: &str) -> (DaemonState, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("policy.json");
        fs::write(&path, policy).unwrap();
        let mut state = DaemonState::new();
        state.policy = Some(ActionPolicy::load(path.to_str().unwrap()).unwrap());
        (state, dir)
    }

    /// Two commands wait on the owner; the slot holds the later. A yes to the first must not run the second.
    #[tokio::test]
    async fn an_approval_runs_only_the_command_it_was_given_for() {
        let (mut state, _dir) = policy_state(r#"{"confirm":["session_info"]}"#);
        let first = execute_command(&json!({ "id": "a", "action": "session_info" }), &mut state).await;
        let second = execute_command(&json!({ "id": "b", "action": "session_info" }), &mut state).await;
        let (first, second) = (&first["data"]["confirmation_id"], &second["data"]["confirmation_id"]);
        assert_ne!(first, second);

        let late = execute_command(&json!({ "id": "y", "action": "confirm", "confirmationId": first }), &mut state).await;
        assert_eq!(late["success"], false, "{late}");
        assert_eq!(state.pending_confirmation.as_ref().unwrap().cmd["id"], "b", "the later question still waits");

        let bare = execute_command(&json!({ "id": "y", "action": "confirm" }), &mut state).await;
        assert_eq!(bare["success"], false, "an answer says what it answers: {bare}");
        let wrong = execute_command(&json!({ "id": "n", "action": "deny", "confirmationId": first }), &mut state).await;
        assert_eq!(wrong["success"], false, "a no to one question can't cancel another: {wrong}");

        let yes = execute_command(&json!({ "id": "y", "action": "confirm", "confirmationId": second }), &mut state).await;
        assert_eq!(yes["data"]["confirmed"], true, "{yes}");
        assert!(state.pending_confirmation.is_none());
    }

    /// A client's request id can repeat; a question's id doesn't.
    #[tokio::test]
    async fn a_questions_id_is_the_daemons_own() {
        let (mut state, _dir) = policy_state(r#"{"confirm":["session_info"]}"#);
        let first = execute_command(&json!({ "id": "same", "action": "session_info" }), &mut state).await;
        let second = execute_command(&json!({ "id": "same", "action": "session_info" }), &mut state).await;
        assert_ne!(first["data"]["confirmation_id"], "same");
        assert_ne!(first["data"]["confirmation_id"], second["data"]["confirmation_id"]);
    }

    /// The help promises a question goes away after 60 s. An answer after that runs nothing and clears the slot.
    #[tokio::test]
    async fn a_yes_after_the_wait_runs_nothing() {
        let (mut state, _dir) = policy_state(r#"{"confirm":["session_info"]}"#);
        let asked = execute_command(&json!({ "id": "a", "action": "session_info" }), &mut state).await;
        let pending = state.pending_confirmation.as_mut().unwrap();
        pending.asked_at = std::time::Instant::now().checked_sub(super::CONFIRMATION_WAIT).unwrap();

        let yes = json!({ "id": "y", "action": "confirm", "confirmationId": asked["data"]["confirmation_id"] });
        let late = execute_command(&yes, &mut state).await;
        assert_eq!(late["success"], false, "{late}");
        assert!(late["error"].as_str().unwrap().contains("expired"), "{late}");
        assert!(state.pending_confirmation.is_none());
    }

    /// With an allow list the answer isn't on it: the question used to be stuck, with neither yes nor no reaching it.
    #[tokio::test]
    async fn a_question_can_be_answered_under_an_allow_list() {
        let (mut state, _dir) = policy_state(r#"{"allow":["click"],"confirm":["session_info"]}"#);
        let asked = execute_command(&json!({ "id": "a", "action": "session_info" }), &mut state).await;
        assert_eq!(asked["data"]["confirmation_required"], true, "{asked}");
        let no = json!({ "id": "n", "action": "deny", "confirmationId": asked["data"]["confirmation_id"] });
        let no = execute_command(&no, &mut state).await;
        assert_eq!(no["data"]["denied"], true, "{no}");

        let asked = execute_command(&json!({ "id": "a", "action": "session_info" }), &mut state).await;
        let yes = json!({ "id": "y", "action": "confirm", "confirmationId": asked["data"]["confirmation_id"] });
        let yes = execute_command(&yes, &mut state).await;
        assert_eq!(yes["data"]["confirmed"], true, "{yes}");
    }

    /// The file breaks while a question waits: the yes reaches it, and the command it approved is denied as it runs.
    #[tokio::test]
    async fn a_policy_broken_at_runtime_stops_commands_and_what_was_approved() {
        let (mut state, dir) = policy_state(r#"{"confirm":["session_info"]}"#);
        let asked = execute_command(&json!({ "id": "a", "action": "session_info" }), &mut state).await;
        fs::write(dir.path().join("policy.json"), "{ not json").unwrap();

        let plain = execute_command(&json!({ "id": "p", "action": "session_info" }), &mut state).await;
        assert_eq!(plain["success"], false, "{plain}");
        assert!(plain["error"].as_str().unwrap().contains("can't be used"), "{plain}");

        let yes = json!({ "id": "y", "action": "confirm", "confirmationId": asked["data"]["confirmation_id"] });
        let yes = execute_command(&yes, &mut state).await;
        assert_eq!(yes["data"]["result"]["success"], false, "{yes}");
    }
}
