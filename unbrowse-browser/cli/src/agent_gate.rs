//! Unbrowse fork: the gate an agent's argv passes before the CLI runs it on the owner's behalf, whether it comes from
//! the dashboard chat's model or an MCP tool call.
//!
//! The call is read the way the CLI will read it, by the CLI's own parser: global flags count wherever they sit in the
//! argv, and the session is the one the CLI will use. Nothing here records anything, so a refused call leaves no trace.

use crate::flags::{clean_args, load_config, parse_flags, Flags};

/// An agent's call, as the CLI will run it.
pub(crate) struct AgentCall {
    /// The argv to run.
    pub args: Vec<String>,
    /// The session it runs in.
    pub session: String,
    /// The command and its own arguments, every global flag taken out.
    pub command: Vec<String>,
    /// What the CLI's parser reads from `args`.
    pub flags: Flags,
}

/// Reads an agent's argv. The owner's safety settings (action policy, confirmation gate, file access, domain
/// allowlist) come from the caller's own environment and config, and the call must parse to those same settings; it may
/// only add a domain allowlist the owner left unset.
pub(crate) fn read_call(args: Vec<String>) -> Result<AgentCall, String> {
    // parse_flags exits on a config file it cannot load; refuse that here so a call never stops the server.
    load_config(&args)?;
    let owner = parse_flags(&[]);
    let flags = parse_flags(&args);
    if let Some(flag) = changed_owner_setting(&owner, &flags) {
        return Err(format!("{flag} is the owner's setting and cannot be changed by a tool call"));
    }
    Ok(AgentCall {
        session: flags.session.clone(),
        command: clean_args(&args),
        args,
        flags,
    })
}

fn changed_owner_setting(owner: &Flags, call: &Flags) -> Option<&'static str> {
    if call.action_policy != owner.action_policy {
        Some("--action-policy")
    } else if call.confirm_actions != owner.confirm_actions {
        Some("--confirm-actions")
    } else if call.confirm_interactive != owner.confirm_interactive {
        Some("--confirm-interactive")
    } else if call.allow_file_access != owner.allow_file_access {
        Some("--allow-file-access")
    } else if owner.allowed_domains.is_some() && call.allowed_domains != owner.allowed_domains {
        Some("--allowed-domains")
    } else {
        None
    }
}

/// Whether the CLI reads `word` as one of its global flags, wherever it sits: what its own argv cleaner takes out.
pub(crate) fn is_cli_global_flag(word: &str) -> bool {
    word.starts_with('-') && clean_args(&[word.to_string()]).is_empty()
}
