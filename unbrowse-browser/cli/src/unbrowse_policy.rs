//! Unbrowse fork: features this build refuses.
//!
//! The Unbrowse node keeps the user's sessions and traffic on their own machine, and drives the
//! browser as an agent, not as a person imitating one. Upstream features that conflict with either are refused here, at the points
//! where they would take effect, so the upstream code stays untouched and rebases stay small.

const REASON: &str = "is disabled in the Unbrowse build: the node identifies itself to websites \
and keeps browsing on this machine";

/// Remote browser providers (Browserbase, Browserless, Browser Use, Kernel, AgentCore, and
/// plugin providers) run the browser on someone else's machine; the build has none of their code.
/// iOS and Safari drive a device on this machine and are the providers it keeps.
pub fn check_provider(provider: &str) -> Result<(), String> {
    match provider.to_ascii_lowercase().as_str() {
        "ios" | "safari" => Ok(()),
        _ => Err(format!("Remote browser provider '{provider}' {REASON}.")),
    }
}

/// Plugins that rewrite browser launch options are how stealth and captcha plugins attach.
pub fn check_launch_mutator(plugin: &str) -> Result<(), String> {
    Err(format!("Plugin '{plugin}' changes how the browser launches, which {REASON}."))
}

/// "human" input mode moves the pointer along eased curves to look like a person.
pub fn check_input_mode(mode: Option<&str>) -> Result<(), String> {
    match mode {
        Some("human") => Err(format!("Human-like input mode {REASON}. Use instant or smooth.")),
        _ => Ok(()),
    }
}

/// Checks a daemon command's input mode fields before it runs.
pub fn check_command(cmd: &serde_json::Value) -> Result<(), String> {
    for key in ["inputMode", "defaultInputMode"] {
        check_input_mode(cmd.get(key).and_then(serde_json::Value::as_str))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn every_remote_provider_is_refused() {
        for p in ["browserbase", "browserless", "browser-use", "kernel", "agentcore", "my-plugin", ""] {
            assert!(check_provider(p).unwrap_err().contains(p));
        }
        for p in ["ios", "safari", "Safari"] {
            assert!(check_provider(p).is_ok(), "{p} is a device on this machine");
        }
    }

    #[test]
    fn launch_mutating_plugins_are_refused() {
        assert!(check_launch_mutator("agent-browser-plugin-captcha").is_err());
    }

    #[test]
    fn human_input_is_refused_in_either_field() {
        assert!(check_command(&json!({"action": "click", "inputMode": "human"})).is_err());
        assert!(check_command(&json!({"action": "launch", "defaultInputMode": "human"})).is_err());
        assert!(check_command(&json!({"action": "click", "inputMode": "smooth"})).is_ok());
        assert!(check_command(&json!({"action": "click"})).is_ok());
    }
}
