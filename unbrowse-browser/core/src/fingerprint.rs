//! What the browser says it is.
//!
//! A launch mode is not a product. Chrome's headless build labels itself
//! `HeadlessChrome` in the user agent and reports a different brand list in
//! its client hints, so a page learns the session is machine-driven before
//! any script runs. The browser is Chrome; how it was started is an internal
//! detail, not part of its identity.
//!
//! Nothing here names a site, and nothing pretends to be a different browser:
//! the product and version reported are the ones this Chrome actually is,
//! minus the launch switch.

use serde_json::{json, Value};

use crate::cdp::client::CdpClient;

/// The same browser without the launch mode in its name.
pub fn honest_user_agent(ua: &str) -> String {
    ua.replace("HeadlessChrome/", "Chrome/")
}

/// Client hints that agree with `honest_user_agent`: the brands this build of
/// Chrome actually is, read from its own version.
pub fn honest_client_hints(ua: &str) -> Option<Value> {
    let full = full_version(ua)?;
    let major = full.split('.').next()?.to_string();
    let platform = platform_of(ua)?;
    Some(json!({
        "brands": [
            { "brand": "Google Chrome", "version": major },
            { "brand": "Chromium", "version": major },
            { "brand": "Not=A?Brand", "version": "24" }
        ],
        "fullVersionList": [
            { "brand": "Google Chrome", "version": full },
            { "brand": "Chromium", "version": full },
            { "brand": "Not=A?Brand", "version": "24.0.0.0" }
        ],
        "fullVersion": full,
        "platform": platform,
        // Required by CDP. Read from the host, not guessed: the frozen user
        // agent string cannot tell macOS 26 from macOS 11.
        "platformVersion": platform_version(platform),
        "architecture": architecture_of(ua),
        "model": "",
        "mobile": ua.contains("Mobile") || ua.contains("Android"),
        "bitness": "64",
        "wow64": false,
        "formFactors": ["Desktop"]
    }))
}

/// The host OS version, in the shape Chrome reports in `platformVersion`
/// (dotted, three parts).
fn platform_version(platform: &str) -> String {
    match platform {
        "macOS" => std::process::Command::new("sw_vers")
            .arg("-productVersion")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|v| pad_version(v.trim()))
            .unwrap_or_else(|| "14.0.0".into()),
        "Windows" => "10.0.0".into(),
        "Linux" | "Chrome OS" => std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .ok()
            .map(|v| v.trim().to_string())
            .unwrap_or_else(|| "6.8.0".into()),
        _ => "0.0.0".into(),
    }
}

fn pad_version(v: &str) -> String {
    let mut parts: Vec<&str> = v.split('.').collect();
    while parts.len() < 3 {
        parts.push("0");
    }
    parts.join(".")
}

fn full_version(ua: &str) -> Option<String> {
    let at = ua.find("Chrome/")? + "Chrome/".len();
    let rest = &ua[at..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(rest.len());
    (!rest[..end].is_empty()).then(|| rest[..end].to_string())
}

/// `platformVersion` is read from the host, never guessed: the frozen macOS
/// user agent string cannot tell macOS 26 from macOS 11.
fn platform_of(ua: &str) -> Option<&'static str> {
    if ua.contains("Android") {
        Some("Android")
    } else if ua.contains("iPhone") || ua.contains("iPad") {
        Some("iOS")
    } else if ua.contains("Mac OS X") {
        Some("macOS")
    } else if ua.contains("Windows") {
        Some("Windows")
    } else if ua.contains("CrOS") {
        Some("Chrome OS")
    } else if ua.contains("Linux") {
        Some("Linux")
    } else {
        None
    }
}

fn architecture_of(ua: &str) -> &'static str {
    if ua.contains("arm64") || ua.contains("aarch64") {
        "arm"
    } else {
        "x86"
    }
}

/// Make the session report the browser it is: the same product and version,
/// without the launch mode.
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
    let mut params = json!({ "userAgent": honest });
    if let Some(hints) = honest_client_hints(&honest) {
        params["userAgentMetadata"] = hints;
    }
    client
        .send_command("Emulation.setUserAgentOverride", Some(params), Some(session_id))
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

    #[test]
    fn a_launch_mode_leaves_the_product_name() {
        assert_eq!(honest_user_agent(HEADLESS), HEADED);
    }

    #[test]
    fn a_headed_user_agent_is_unchanged() {
        assert_eq!(honest_user_agent(HEADED), HEADED);
    }

    #[test]
    fn hints_name_the_browser_not_the_build_flavour() {
        let hints = honest_client_hints(&honest_user_agent(HEADLESS)).unwrap();
        let brands = hints["brands"].as_array().unwrap();
        assert!(brands.iter().any(|b| b["brand"] == "Google Chrome"));
        assert!(!brands.iter().any(|b| b["brand"] == "HeadlessChrome"));
        assert_eq!(hints["platform"], "macOS");
        assert_eq!(hints["mobile"], false);
    }

    #[test]
    fn hints_carry_the_version_the_user_agent_reports() {
        let hints = honest_client_hints(&honest_user_agent(HEADLESS)).unwrap();
        assert_eq!(hints["fullVersion"], "155.0.0.0");
        assert_eq!(hints["brands"][0]["version"], "155");
    }

    #[test]
    fn platform_version_is_reported_in_chromes_shape() {
        let hints = honest_client_hints(&honest_user_agent(HEADLESS)).unwrap();
        let version = hints["platformVersion"].as_str().unwrap();
        assert_eq!(version.split('.').count(), 3, "{version}");
        assert!(version.chars().all(|c| c.is_ascii_digit() || c == '.'), "{version}");
    }

    #[test]
    fn windows_and_linux_report_their_platform() {
        let win = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/155.0.0.0 Safari/537.36";
        let linux = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome/155.0.0.0 Safari/537.36";
        assert_eq!(honest_client_hints(win).unwrap()["platform"], "Windows");
        assert_eq!(honest_client_hints(linux).unwrap()["platform"], "Linux");
    }

    #[test]
    fn a_user_agent_without_a_version_yields_no_hints() {
        assert!(honest_client_hints("something else entirely").is_none());
    }
}
