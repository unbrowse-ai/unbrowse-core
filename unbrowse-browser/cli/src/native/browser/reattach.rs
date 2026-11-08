//! Unbrowse fork: a daemon reattaches to the Chrome an earlier daemon launched, instead of launching another
//! (`core/src/cdp/chrome/reattach.rs` finds it).

use std::collections::HashSet;
use std::sync::Arc;

use super::{BrowserManager, BrowserProcess, CdpClient, LaunchOptions, ReattachedChrome, FAILED_INITIALIZATION_CLOSE_TIMEOUT};

impl BrowserManager {
    /// Connects to the surviving runtime Chrome. A crash of this daemon still
    /// leaves it for the next one; a `close` or the idle timer closes it unless
    /// another daemon is on it. Discovery registers the existing pages.
    pub(super) async fn connect_runtime_chrome(
        ws: String,
        chrome: ReattachedChrome,
        options: &LaunchOptions,
        download_path: Option<String>,
        ignore_https_errors: bool,
    ) -> Result<Self, String> {
        let client = Arc::new(CdpClient::connect(&ws).await?);
        let headless = chrome.headless().unwrap_or(options.effectively_headless());
        let mut manager = Self {
            client,
            browser_process: Some(BrowserProcess::Reattached(chrome)),
            ws_url: ws,
            pages: Vec::new(),
            active_page_index: 0,
            default_timeout_ms: 25_000,
            download_path,
            ignore_https_errors,
            visited_origins: HashSet::new(),
            next_tab_id: 1,
            direct_page: false,
            pin_tab: false,
            bound_target_id: None,
            bound_target_gone: None,
            session_user_agent: None,
            headless,
        };
        if let Err(error) = manager.discover_and_attach_targets().await {
            let _ = manager
                .close_with_timeout(Some(FAILED_INITIALIZATION_CLOSE_TIMEOUT))
                .await;
            return Err(error);
        }
        manager.ensure_page().await?;
        Ok(manager)
    }
}
