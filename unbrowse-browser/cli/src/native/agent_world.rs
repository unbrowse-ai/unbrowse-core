//! Unbrowse fork: where a script the caller hands the daemon runs (`evaluate`, and `wait --fn`): an isolated world of
//! its own, [`WORLD`], never the page's main world. The world shares the page's DOM and none of its script, and
//! [`SCRIPT`] is installed in it before any of the caller's code: `document.cookie` and the page's storage answer with
//! every value said as `{session}`, what can't be answered that way (IndexedDB, the caches, workers, the Cookie Store
//! API) is taken away, and no way to hand code to the page's own world is left open. The page's own code keeps the real
//! values in its own world, so the site works as it did.
//!
//! The script is registered for every new document of the page in that world (`Page.addScriptToEvaluateOnNewDocument`
//! with `worldName`, `runImmediately` for the frames already there), so a frame's copy of the world has it before
//! anything can reach that frame's window; and it is run again, and checked, in the frame's world before each script.
//! A world that can't be made so refuses the script: nothing runs in a world the node can't vouch for.

use std::sync::Mutex;
use std::time::Duration;

use serde_json::{json, Value};

use super::cdp::client::CdpClient;

/// The isolated world a caller's script runs in.
pub const WORLD: &str = "unbrowse-agent";
/// What is installed in [`WORLD`] before a caller's script, in every frame.
pub const SCRIPT: &str = include_str!("agent_world.js");

/// The sessions (pages) [`SCRIPT`] is registered for.
static REGISTERED: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn refused(why: impl std::fmt::Display) -> String {
    format!("the script wasn't run: its world couldn't be made safe for the site's session ({why})")
}

async fn register(client: &CdpClient, session: &str) -> Result<(), String> {
    if REGISTERED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).iter().any(|s| s == session) {
        return Ok(());
    }
    client.send_command_no_params("Page.enable", Some(session)).await.map_err(refused)?;
    client
        .send_command(
            "Page.addScriptToEvaluateOnNewDocument",
            Some(json!({ "source": SCRIPT, "worldName": WORLD, "runImmediately": true })),
            Some(session),
        )
        .await
        .map_err(refused)?;
    REGISTERED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push(session.to_string());
    Ok(())
}

/// The execution context of [`WORLD`] in `frame` of `session`'s page (its main frame when `None`), with [`SCRIPT`]
/// installed there and checked: an error when it can't be.
pub async fn context(client: &CdpClient, session: &str, frame: Option<&str>) -> Result<i64, String> {
    register(client, session).await?;
    let frame = match frame {
        Some(f) => f.to_string(),
        None => {
            let tree = client.send_command_no_params("Page.getFrameTree", Some(session)).await.map_err(refused)?;
            tree["frameTree"]["frame"]["id"].as_str().ok_or_else(|| refused("the page has no frame"))?.to_string()
        }
    };
    let world = client
        .send_command("Page.createIsolatedWorld", Some(json!({ "frameId": frame, "worldName": WORLD })), Some(session))
        .await
        .map_err(refused)?;
    let context = world["executionContextId"].as_i64().ok_or_else(|| refused("no isolated world"))?;
    let installed = client
        .send_command(
            "Runtime.evaluate",
            Some(json!({ "expression": SCRIPT, "contextId": context, "returnByValue": true })),
            Some(session),
        )
        .await
        .map_err(refused)?;
    if installed["result"]["value"] != json!(true) {
        let said = installed["exceptionDetails"]["exception"]["description"].as_str().unwrap_or("it didn't say it was in place");
        return Err(refused(said));
    }
    Ok(context)
}

/// Runs `script` in [`WORLD`] of `session`'s main frame, waiting up to `within`, and answers its value.
pub async fn evaluate(client: &CdpClient, session: &str, script: &str, within: Duration) -> Result<Value, String> {
    evaluate_in(client, session, None, script, within).await
}

/// [`evaluate`] in `frame`.
pub async fn evaluate_in(client: &CdpClient, session: &str, frame: Option<&str>, script: &str, within: Duration) -> Result<Value, String> {
    let context = self::context(client, session, frame).await?;
    let said = client
        .send_command_within(
            "Runtime.evaluate",
            Some(json!({ "expression": script, "contextId": context, "returnByValue": true, "awaitPromise": true })),
            Some(session),
            within,
        )
        .await?;
    if let Some(details) = said.get("exceptionDetails") {
        let msg = details["exception"]["description"].as_str().or_else(|| details["text"].as_str()).unwrap_or("the script threw");
        return Err(format!("Evaluation error: {msg}"));
    }
    Ok(said["result"]["value"].clone())
}

/// Waits, up to `timeout_ms`, for `function` (an expression) to be truthy in [`WORLD`] of `frame` of `session`'s page.
pub async fn wait_for(client: &CdpClient, session: &str, frame: Option<&str>, function: &str, timeout_ms: u64) -> Result<(), String> {
    let started = std::time::Instant::now();
    let check = format!("!!({function})");
    loop {
        match evaluate_in(client, session, frame, &check, Duration::from_millis(timeout_ms.max(1))).await {
            Ok(Value::Bool(true)) => return Ok(()),
            Err(e) if e.starts_with("the script wasn't run") => return Err(e),
            _ => {}
        }
        if started.elapsed() >= Duration::from_millis(timeout_ms) {
            return Err(format!("Timeout after {timeout_ms}ms waiting for the function to be truthy"));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
