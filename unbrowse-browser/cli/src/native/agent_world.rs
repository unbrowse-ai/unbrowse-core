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

/// What an element would navigate to when activated: its own address or its link's (an HTML or SVG `a`, an `area`,
/// `href` or `xlink:href`), and for a submit button its `formaction` or its form's `action`; with `as_input`, the form
/// an input in it would submit (Enter). Read as the attributes say, before the browser resolves them.
const TARGETS: &str = r#"function (asInput) {
  const out = [];
  const XLINK = 'http://www.w3.org/1999/xlink';
  const say = (v) => { if (v !== null && v !== undefined) out.push(String(v)); };
  for (let n = this; n; n = n.parentElement || (n.parentNode && n.parentNode.host) || null) {
    if (n.nodeType === 1 && (n.localName === 'a' || n.localName === 'area')) {
      say(n.getAttribute('href'));
      say(n.getAttributeNS(XLINK, 'href'));
      break;
    }
  }
  const control = this.closest ? this.closest('button,input') : null;
  if (control && control.form && (control.type === 'submit' || control.type === 'image')) {
    say(control.getAttribute('formaction'));
    say(control.form.getAttribute('action'));
  }
  if (asInput && this.form) say(this.form.getAttribute('action'));
  return out;
}"#;

/// Whether `address` is one that runs script when navigated to: a `javascript:` address after the browser's own
/// reading (leading and trailing spaces and control characters dropped, a tab or newline anywhere dropped, the scheme in
/// any case), unless its code is a literal no-op (`javascript:void(0)`, `javascript:;`, `javascript:`), which runs
/// nothing and leaves the page's own handlers to act.
pub fn runs_script_address(address: &str) -> bool {
    let read: String = address
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect::<String>()
        .to_ascii_lowercase();
    let Some(code) = read.strip_prefix("javascript:") else { return read.starts_with("vbscript:") };
    let bare: String = percent_decoded(code).chars().filter(|c| !c.is_whitespace()).collect();
    !matches!(bare.as_str(), "" | ";" | "void(0)" | "void(0);" | "void0" | "void0;" | "undefined" | "undefined;")
}

/// `%xx` escapes undone, as a `javascript:` address's code is before it runs.
fn percent_decoded(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn refused_target(address: &str) -> String {
    let shown: String = address.chars().take(40).collect();
    format!("the element would run a script address ({shown}…) in the page's own world, which no agent's command activates: nothing was done")
}

/// Refuses, before anything is dispatched, a command that would activate `object_id` (in `session`) when what it
/// navigates to is a script address ([`runs_script_address`]). An element whose target can't be read is refused too.
pub async fn no_script_target(client: &CdpClient, session: &str, object_id: &str, as_input: bool) -> Result<(), String> {
    let said = client
        .send_command(
            "Runtime.callFunctionOn",
            Some(json!({ "objectId": object_id, "functionDeclaration": TARGETS, "arguments": [{ "value": as_input }], "returnByValue": true })),
            Some(session),
        )
        .await
        .map_err(|e| format!("what the element would navigate to couldn't be read ({e}): nothing was done"))?;
    let targets = said["result"]["value"].as_array().ok_or("what the element would navigate to couldn't be read: nothing was done")?;
    match targets.iter().filter_map(Value::as_str).find(|a| runs_script_address(a)) {
        Some(a) => Err(refused_target(a)),
        None => Ok(()),
    }
}

/// [`no_script_target`] for the element that has the focus, through open shadow roots, read as an input (Enter submits
/// its form).
pub async fn no_script_target_of_focus(client: &CdpClient, session: &str) -> Result<(), String> {
    let focus = client
        .send_command(
            "Runtime.evaluate",
            Some(json!({ "expression": "(() => { let e = document.activeElement; while (e && e.shadowRoot && e.shadowRoot.activeElement) e = e.shadowRoot.activeElement; return e || document.body; })()" })),
            Some(session),
        )
        .await
        .map_err(|e| format!("the focused element couldn't be read ({e}): nothing was done"))?;
    match focus["result"]["objectId"].as_str() {
        Some(id) => no_script_target(client, session, id, true).await,
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::runs_script_address;

    /// A script address is read as the browser reads it, and only a literal no-op of one is let through.
    #[test]
    fn a_script_address_is_read_as_the_browser_reads_it() {
        for runs in ["javascript:alert(1)", " \u{1}JavaScript:fetch('//x')", "java\tscript:x()", "jav\nascript:x", "JAVASCRIPT:void(document.cookie)", "javascript:%61lert(1)", "vbscript:x"] {
            assert!(runs_script_address(runs), "{runs:?}");
        }
        for nothing in ["javascript:void(0)", "javascript: void 0", "javascript:;", "javascript:", "JavaScript:void(0);", "https://shop.example/a", "/next", "#top", ""] {
            assert!(!runs_script_address(nothing), "{nothing:?}");
        }
    }
}
