//! Unbrowse fork: `eval --timeout <ms> <script>` gives a script longer than a page command's 30 s.
//!
//! The script is started without waiting for it, and what it gave (a promise, for a script that waits)
//! is asked after in turns shorter than a DevTools command may take, until it settles or its time is up.
//! Upstream's `eval` with no `--timeout` is untouched.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::super::actions::DaemonState;

/// The longest a script may be given.
pub const MOST_MS: u64 = 300_000;

/// How long one turn waits in the page before answering "not yet": well inside a DevTools command's 30 s.
const TURN_MS: u64 = 15_000;

/// Takes `--timeout <ms>` off the front of `eval`'s arguments. Err when it isn't a number of milliseconds.
pub fn timeout_flag<'a>(rest: &[&'a str]) -> Result<(Option<u64>, Vec<&'a str>), ()> {
    if rest.first() != Some(&"--timeout") {
        return Ok((None, rest.to_vec()));
    }
    let ms = rest.get(1).and_then(|v| v.parse::<u64>().ok()).filter(|ms| *ms > 0).ok_or(())?;
    Ok((Some(ms), rest[2..].to_vec()))
}

/// Whether `cmd` is an eval that names its own time.
pub fn is_timed(cmd: &Value) -> bool {
    cmd.get("timeout").and_then(Value::as_u64).is_some()
}

/// Runs the script, waiting up to the command's `timeout` for what it gives.
pub async fn timed(cmd: &Value, state: &DaemonState) -> Result<Value, String> {
    let mgr = state.browser.as_ref().ok_or("Browser not launched")?;
    let script = cmd.get("script").and_then(Value::as_str).ok_or("Missing 'script' parameter")?;
    let within = Duration::from_millis(cmd.get("timeout").and_then(Value::as_u64).unwrap_or(MOST_MS).clamp(1, MOST_MS));
    let session = mgr.active_session_id()?.to_string();
    let until = Instant::now() + within;
    let thrown = |said: &Value| {
        let details = said.get("exceptionDetails")?;
        let text = details.pointer("/exception/description").or_else(|| details.get("text")).and_then(Value::as_str).unwrap_or("the script threw");
        Some(format!("Evaluation error: {text}"))
    };
    let started = mgr
        .client
        .send_command("Runtime.evaluate", Some(json!({ "expression": script, "awaitPromise": false, "returnByValue": false, "objectGroup": "unbrowse-eval" })), Some(&session))
        .await?;
    if let Some(error) = thrown(&started) {
        return Err(error);
    }
    let origin = mgr.get_url().await.unwrap_or_default();
    // A plain value is the answer; anything held by reference (a promise, an object) is asked after.
    let Some(object) = started.pointer("/result/objectId").and_then(Value::as_str) else {
        return Ok(json!({ "result": started.pointer("/result/value").cloned().unwrap_or(Value::Null), "origin": origin }));
    };
    let turn = format!(
        "function() {{ return Promise.race([Promise.resolve(this).then((value) => ({{ done: true, value }})), \
         new Promise((r) => setTimeout(() => r({{ done: false }}), {TURN_MS}))]); }}"
    );
    loop {
        let params = json!({ "objectId": object, "functionDeclaration": turn, "awaitPromise": true, "returnByValue": true });
        let said = mgr.client.send_command("Runtime.callFunctionOn", Some(params), Some(&session)).await?;
        if let Some(error) = thrown(&said) {
            return Err(error);
        }
        let value = said.pointer("/result/value").cloned().unwrap_or(Value::Null);
        if value["done"].as_bool() != Some(false) {
            return Ok(json!({ "result": value.get("value").cloned().unwrap_or(Value::Null), "origin": origin }));
        }
        if Instant::now() >= until {
            return Err(format!(
                "the script was given {} s and hadn't answered, so its answer was given up on (it may still be running in the page): return sooner, or give eval --timeout <ms> (up to {MOST_MS})",
                within.as_secs()
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `--timeout` is read only at the front, where the node puts it; a script may hold the word itself.
    #[test]
    fn eval_takes_its_time_from_the_front_of_its_arguments() {
        assert_eq!(timeout_flag(&["--timeout", "120000", "document.title"]), Ok((Some(120_000), vec!["document.title"])));
        assert_eq!(timeout_flag(&["document.title", "--timeout", "5"]), Ok((None, vec!["document.title", "--timeout", "5"])));
        assert!(timeout_flag(&["--timeout", "soon", "document.title"]).is_err());
        assert!(timeout_flag(&["--timeout", "0", "1"]).is_err());
    }
}
