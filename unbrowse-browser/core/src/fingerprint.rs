//! What the browser says it is.
//!
//! A launch mode is not a product. Chrome's headless build labels itself
//! `HeadlessChrome` in the user agent, so a page learns the session is
//! machine-driven before any script runs. The browser is Chrome; how it was
//! started is an internal detail, not part of its identity.
//!
//! Nothing here names a site, and nothing pretends to be a different browser:
//! the product, brands and version reported are the ones this browser reports
//! about itself, minus the launch switch. An identity worked out from the user
//! agent string is a guess at what the browser is, and a guess that names a
//! product the browser is not (a branded build it isn't, a brand list it never
//! sends) is a browser no real one matches.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Value};

use crate::cdp::client::CdpClient;

/// The same browser without the launch mode in its name.
pub fn honest_user_agent(ua: &str) -> String {
    ua.replace("HeadlessChrome/", "Chrome/")
}

/// The browser's own account of itself, as a page of its own reads it: the
/// brands, versions and platform it sends as client hints.
const OWN_REPORT: &str = r#"(async () => {
  const d = navigator.userAgentData;
  if (!d) return null;
  const h = await d.getHighEntropyValues(
    ['architecture', 'bitness', 'formFactors', 'fullVersionList', 'model', 'platformVersion', 'wow64']);
  return { brands: d.brands, mobile: d.mobile, platform: d.platform, ...h };
})()"#;

/// Client hints for the override, taken from what the browser reported about
/// itself. Every field is the browser's own; none is filled in.
pub fn hints_from_report(report: &Value) -> Option<Value> {
    let brands = report.get("brands")?.as_array()?;
    if brands.is_empty() {
        return None;
    }
    let mut hints = json!({
        "brands": brands,
        "platform": report.get("platform")?.as_str()?,
        "mobile": report.get("mobile")?.as_bool()?,
    });
    for key in [
        "fullVersionList",
        "platformVersion",
        "architecture",
        "model",
        "bitness",
        "wow64",
        "formFactors",
    ] {
        if let Some(value) = report.get(key) {
            hints[key] = value.clone();
        }
    }
    // CDP requires these three; a browser that reported none of them has said
    // too little to be repeated faithfully.
    for key in ["platformVersion", "architecture", "model"] {
        hints.get(key)?;
    }
    Some(hints)
}

/// What each browser build said about itself, keyed by the build. `None` while
/// it is being asked: the page the browser is asked on is itself a new target,
/// and a caller that prepares every new target must not ask again for it.
fn reports() -> &'static Mutex<HashMap<String, Option<Value>>> {
    static REPORTS: OnceLock<Mutex<HashMap<String, Option<Value>>>> = OnceLock::new();
    REPORTS.get_or_init(Default::default)
}

/// Ask the browser what it is, on a page of its own. Client hints are only
/// offered to secure documents, and the walked tab is not one yet; the
/// browser's own `chrome://version` is, opens without the network, and is a
/// browser page, not a tab anyone is driving.
pub async fn own_identity(client: &CdpClient) -> Result<Value, String> {
    let created = client
        .send_command(
            "Target.createTarget",
            Some(json!({ "url": "chrome://version", "background": true })),
            None,
        )
        .await?;
    let target = created
        .get("targetId")
        .and_then(Value::as_str)
        .ok_or("Target.createTarget returned no targetId")?
        .to_string();
    let read = async {
        let attached = client
            .send_command(
                "Target.attachToTarget",
                Some(json!({ "targetId": target, "flatten": true })),
                None,
            )
            .await?;
        let session = attached
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or("Target.attachToTarget returned no sessionId")?;
        // A browser that holds new targets for its debugger holds this one too.
        let _ = client
            .send_command("Runtime.runIfWaitingForDebugger", None, Some(session))
            .await;
        for _ in 0..40 {
            let evaluated = client
                .send_command(
                    "Runtime.evaluate",
                    Some(json!({ "expression": OWN_REPORT, "awaitPromise": true, "returnByValue": true })),
                    Some(session),
                )
                .await?;
            if let Some(report) = evaluated.pointer("/result/value").filter(|v| v.is_object()) {
                return Ok(report.clone());
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        Err("the browser did not report its own identity".to_string())
    }
    .await;
    let _ = client
        .send_command("Target.closeTarget", Some(json!({ "targetId": target })), None)
        .await;
    read
}

/// Make the session report the browser it is, without the launch mode.
///
/// A browser with a window already reports itself, and is left alone. A
/// headless one is given its own report back with the switch taken out of the
/// name; when it cannot say what it is, it is left as it is rather than made
/// into something it is not.
pub async fn apply_browser_identity(client: &CdpClient, session_id: &str) -> Result<(), String> {
    let version = client
        .send_command_no_params("Browser.getVersion", None)
        .await
        .map_err(|e| format!("Browser.getVersion: {e}"))?;
    let ua = version
        .get("userAgent")
        .and_then(Value::as_str)
        .ok_or("Browser.getVersion returned no userAgent")?;
    let honest = honest_user_agent(ua);
    if honest == ua {
        return Ok(());
    }
    let build = format!(
        "{} {} {ua}",
        version.get("product").and_then(Value::as_str).unwrap_or_default(),
        version.get("revision").and_then(Value::as_str).unwrap_or_default(),
    );
    let known = {
        let mut reports = reports().lock().unwrap_or_else(|e| e.into_inner());
        match reports.get(&build) {
            Some(known) => Some(known.clone()),
            None => {
                reports.insert(build.clone(), None);
                None
            }
        }
    };
    let report = match known {
        Some(Some(report)) => report,
        // Being asked right now: this is the page it is being asked on.
        Some(None) => return Ok(()),
        None => {
            let asked = own_identity(client).await;
            let mut reports = reports().lock().unwrap_or_else(|e| e.into_inner());
            match asked {
                Ok(report) => {
                    reports.insert(build, Some(report.clone()));
                    report
                }
                Err(e) => {
                    reports.remove(&build);
                    return Err(e);
                }
            }
        }
    };
    let hints = hints_from_report(&report)
        .ok_or_else(|| format!("the browser's own report is incomplete: {report}"))?;
    client
        .send_command(
            "Emulation.setUserAgentOverride",
            Some(json!({ "userAgent": honest, "userAgentMetadata": hints })),
            Some(session_id),
        )
        .await
        .map_err(|e| format!("Emulation.setUserAgentOverride: {e}"))?;
    Ok(())
}

/// The window a browser shows: bigger than its page (the tab strip and the
/// address bar are not page) and never bigger than the screen it is on.
/// Headless Chrome reports a page as tall as its window and a screen smaller
/// than both, which no real display produces.
pub async fn apply_window_metrics(
    client: &CdpClient,
    session_id: &str,
    window: (u32, u32),
) -> Result<(), String> {
    let (window_w, window_h) = window;
    // Chrome's own furniture around the page, at the default zoom.
    let furniture = 88u32;
    let page_h = window_h.saturating_sub(furniture);
    let screen_w = window_w.max(1920);
    let screen_h = (window_h + furniture).max(1080);
    client
        .send_command(
            "Emulation.setDeviceMetricsOverride",
            Some(json!({
                "width": window_w,
                "height": page_h,
                "deviceScaleFactor": 1,
                "mobile": false,
                "screenWidth": screen_w,
                "screenHeight": screen_h,
                "screenOrientation": { "type": "landscapePrimary", "angle": 90 },
                "positionX": 0,
                "positionY": 0,
                "dontSetVisibleSize": true
            })),
            Some(session_id),
        )
        .await
        .map_err(|e| format!("Emulation.setDeviceMetricsOverride: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADLESS: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/155.0.0.0 Safari/537.36";
    const HEADED: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36";

    /// What an unbranded Chrome build reported about itself on its own page.
    fn report() -> Value {
        json!({
            "brands": [{ "brand": "Chromium", "version": "155" }, { "brand": "Not(A:Brand", "version": "24" }],
            "mobile": false,
            "platform": "macOS",
            "architecture": "arm",
            "bitness": "64",
            "formFactors": ["Desktop"],
            "fullVersionList": [{ "brand": "Chromium", "version": "155.0.8059.79" }, { "brand": "Not(A:Brand", "version": "24.0.0.0" }],
            "model": "",
            "platformVersion": "26.3.1",
            "wow64": false
        })
    }

    #[test]
    fn a_launch_mode_leaves_the_product_name() {
        assert_eq!(honest_user_agent(HEADLESS), HEADED);
    }

    #[test]
    fn a_headed_user_agent_is_unchanged() {
        assert_eq!(honest_user_agent(HEADED), HEADED);
    }

    #[test]
    fn hints_are_the_brands_the_browser_reported_and_no_others() {
        let hints = hints_from_report(&report()).unwrap();
        assert_eq!(hints["brands"], report()["brands"]);
        assert_eq!(hints["fullVersionList"], report()["fullVersionList"]);
    }

    #[test]
    fn hints_carry_the_platform_the_browser_reported() {
        let hints = hints_from_report(&report()).unwrap();
        for key in ["platform", "platformVersion", "architecture", "bitness", "model", "mobile", "wow64", "formFactors"] {
            assert_eq!(hints[key], report()[key], "{key}");
        }
    }

    #[test]
    fn a_report_without_brands_yields_no_hints() {
        let mut silent = report();
        silent["brands"] = json!([]);
        assert!(hints_from_report(&silent).is_none());
        assert!(hints_from_report(&json!({})).is_none());
    }

    #[test]
    fn a_report_missing_what_cdp_requires_yields_no_hints() {
        let mut partial = report();
        partial.as_object_mut().unwrap().remove("platformVersion");
        assert!(hints_from_report(&partial).is_none());
    }
}
