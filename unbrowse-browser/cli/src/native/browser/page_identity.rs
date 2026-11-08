//! Unbrowse fork: what every page a session drives reads about the browser and its window.
//!
//! One identity end to end: the browser says the product it is, the session's user agent stays what the page reads,
//! and the window fits a screen, so a page can't tell from them that nobody is looking.

use serde_json::json;

use super::BrowserManager;

impl BrowserManager {
    /// Sets up the page session `session_id` to read as the focused, visible page of a browser that says what it is.
    pub(super) async fn apply_page_identity(&self, session_id: &str) {
        // A headless tab behind another reports itself hidden, and Chrome then
        // runs no animation frames in it: a page that waits on one to move to its
        // next screen (Google's sign-in sliding to "Verifying it's you") stalls
        // there for good, and WebAuthn answers only a focused page. Every page we
        // drive reads as the focused, visible one.
        let _ = self
            .client
            .send_command(
                "Emulation.setFocusEmulationEnabled",
                Some(json!({ "enabled": true })),
                Some(session_id),
            )
            .await;
        // The browser reports the product it is, not the switch it was started
        // with: a page that reads the launch mode knows the session is
        // machine-driven before any script runs.
        if let Err(e) =
            agent_browser_core::fingerprint::apply_browser_identity(&self.client, session_id).await
        {
            eprintln!("[identity] {e}");
        }
        // That is the browser's identity, and it replaces the session's: every tab switch comes through here, and of two
        // sessions on one target the last to speak wins. What the session set stays what the page reads.
        if let Some(ref user_agent) = self.session_user_agent {
            let params = json!({ "userAgent": user_agent });
            let _ = self.client.send_command("Emulation.setUserAgentOverride", Some(params), Some(session_id)).await;
        }
        // A window is never bigger than the screen it is on. Headless reports
        // the opposite, which no real display produces.
        if let Err(e) =
            agent_browser_core::fingerprint::apply_window_metrics(&self.client, session_id, (1280, 720))
                .await
        {
            eprintln!("[identity] {e}");
        }
    }
}
