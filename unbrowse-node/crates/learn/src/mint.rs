//! Passing a site's front door so plain calls can carry the session it mints.
//!
//! A route runs browserless with minted session values ([`crate::graph::Class::Minted`]);
//! when the site turns stale or asks a challenge, [`Mint`] is the callable interface
//! that passes the door and hands back the session. Backends:
//!
//! - [`BrowserMint`]: the fork's browser loads the page, challenge included, and
//!   the jar that came out is the session. Honest (spec §12): a real browser,
//!   no stealth.
//! - [`SolverMint`]: a paid solver service passes a Turnstile widget for the page
//!   (spec §12 amended: allowed when no human is present).
//! - A human handoff (the PRD's approval pattern) is the third backend an app
//!   adds; it needs UI, so it lives above this crate.

use std::collections::HashMap;
use std::process::Command;

use serde_json::json;

#[derive(Debug, thiserror::Error)]
pub enum MintError {
    #[error("running the browser: {0}")]
    Browser(String),
    #[error("the solver service: {0}")]
    Solver(String),
    #[error("request failed: {0}")]
    Http(#[from] reqwest::Error),
}

/// A minted session: the cookie values a site's front door issued.
#[derive(Clone, Debug, Default)]
pub struct MintedSession {
    pub cookies: HashMap<String, String>,
}

/// Passes a site's front door, returning the session it mints.
pub trait Mint {
    fn mint(&mut self, url: &url::Url) -> Result<MintedSession, MintError>;
}

/// The fork's browser as the door-passer: it opens `url` (challenge included,
/// retrying if one is served), reads the cookie jar that came out, and hands it
/// back as the session. The browser must be given time; a challenge takes a few
/// seconds to clear.
pub struct BrowserMint {
    /// Path to the fork's `agent-browser` CLI.
    pub browser: String,
    /// The daemon session name to browse under.
    pub session: String,
    /// Where the sidecar writes its passive capture, which is how the jar is
    /// read back: `<dir>/<session>.jsonl` holds the exchanges.
    pub capture_dir: std::path::PathBuf,
}

impl Mint for BrowserMint {
    fn mint(&mut self, url: &url::Url) -> Result<MintedSession, MintError> {
        let _ = std::fs::remove_dir_all(&self.capture_dir);
        let ab = |args: &[&str]| -> Result<String, MintError> {
            let out = Command::new(&self.browser)
                .args(["--session", &self.session])
                .args(args)
                .env("UNBROWSE_CAPTURE_DIR", &self.capture_dir)
                .output()
                .map_err(|e| MintError::Browser(format!("{e}")))?;
            Ok(String::from_utf8_lossy(&out.stdout).to_string())
        };
        ab(&["close", "--all"])?;
        std::thread::sleep(std::time::Duration::from_secs(2));
        let mut landed = false;
        for attempt in 0..4 {
            // Headed first: a front door challenges headless clients far more readily.
            if attempt == 0 {
                ab(&["open", url.as_str(), "--headed"])?;
            } else {
                ab(&["open", url.as_str()])?;
            }
            std::thread::sleep(std::time::Duration::from_secs(6));
            if !ab(&["get", "url"])?.contains("captcha") {
                landed = true;
                break;
            }
        }
        if !landed {
            return Err(MintError::Browser("the site kept challenging the browser".into()));
        }
        // Let finished requests settle and flush to the capture log.
        std::thread::sleep(std::time::Duration::from_secs(2));
        ab(&["get", "url"])?;
        let raw = std::fs::read_to_string(self.capture_dir.join(format!("{}.jsonl", self.session)))
            .unwrap_or_default();
        let mut cookies = HashMap::new();
        for line in raw.lines() {
            let Ok(o) = serde_json::from_str::<serde_json::Value>(line) else { continue };
            if o.get("type").and_then(|t| t.as_str()) != Some("exchange") {
                continue;
            }
            for h in o.pointer("/entry/response/headers").and_then(|h| h.as_array()).into_iter().flatten() {
                if h.get("name").and_then(|n| n.as_str()).map(|n| n.eq_ignore_ascii_case("set-cookie")).unwrap_or(false) {
                    if let Some(value) = h.get("value").and_then(|v| v.as_str()) {
                        if let Some((name, val)) = value.split_once('=') {
                            if let Some(end) = val.find(';') {
                                cookies.insert(name.trim().to_string(), val[..end].to_string());
                            }
                        }
                    }
                }
            }
        }
        Ok(MintedSession { cookies })
    }
}

/// A paid solver service as the door-passer for Cloudflare Turnstile widgets
/// (spec §12 amended: allowed when no human is present). Solves the widget for
/// the page and returns its token as the session's `cf-turnstile-response` —
/// the form submission carries it.
pub struct SolverMint {
    /// CapSolver API key.
    pub api_key: String,
    /// The page's Turnstile sitekey (the `data-sitekey` of its widget).
    pub site_key: String,
    /// The service's base URL: `https://api.capsolver.com` in production.
    pub api_base: String,
    pub client: reqwest::blocking::Client,
}

impl SolverMint {
    pub fn new(api_key: &str, site_key: &str) -> Self {
        Self {
            api_key: api_key.to_string(),
            site_key: site_key.to_string(),
            api_base: "https://api.capsolver.com".into(),
            client: reqwest::blocking::Client::new(),
        }
    }
}

impl Mint for SolverMint {
    fn mint(&mut self, url: &url::Url) -> Result<MintedSession, MintError> {
        let created: serde_json::Value = self
            .client
            .post(format!("{}/createTask", self.api_base))
            .json(&json!({
                "clientKey": self.api_key,
                "task": { "type": "AntiTurnstileTaskProxyLess", "websiteURL": url.as_str(), "websiteKey": self.site_key }
            }))
            .send()?
            .error_for_status()?
            .json()?;
        let task_id = created
            .pointer("/taskId")
            .and_then(|t| t.as_u64())
            .ok_or_else(|| MintError::Solver(format!("no taskId: {created}")))?;
        for _ in 0..30 {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let result: serde_json::Value = self
                .client
                .post(format!("{}/getTaskResult", self.api_base))
                .json(&json!({ "clientKey": self.api_key, "taskId": task_id }))
                .send()?
                .error_for_status()?
                .json()?;
            match result.pointer("/status").and_then(|s| s.as_str()) {
                Some("ready") => {
                    let token = result
                        .pointer("/solution/token")
                        .and_then(|t| t.as_str())
                        .ok_or_else(|| MintError::Solver(format!("solved but no token: {result}")))?;
                    let mut cookies = HashMap::new();
                    cookies.insert("cf-turnstile-response".to_string(), token.to_string());
                    return Ok(MintedSession { cookies });
                }
                Some("failed") => return Err(MintError::Solver(format!("task failed: {result}"))),
                _ => {}
            }
        }
        Err(MintError::Solver("timed out waiting for the solution".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    /// A fake CapSolver: one task, ready on the second poll, whose token is the
    /// widget's answer.
    #[test]
    fn solver_mint_polls_until_the_token_is_ready() {
        let polls = Arc::new(AtomicUsize::new(0));
        let polls_get = polls.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async move {
                let app = axum::Router::new()
                    .route(
                        "/createTask",
                        axum::routing::post(|| async { axum::Json(json!({ "taskId": 42, "status": "processing" })) }),
                    )
                    .route(
                        "/getTaskResult",
                        axum::routing::post(move || {
                            let polls = polls_get.clone();
                            async move {
                                if polls.fetch_add(1, Ordering::SeqCst) == 0 {
                                    axum::Json(json!({ "status": "processing" }))
                                } else {
                                    axum::Json(json!({ "status": "ready", "solution": { "token": "tok_0123456789" } }))
                                }
                            }
                        }),
                    );
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                tx.send(addr).unwrap();
                axum::serve(listener, app).await.unwrap();
            });
        });
        let addr = rx.recv().unwrap();

        let mut mint = SolverMint::new("test-key", "site-key");
        mint.api_base = format!("http://{addr}");
        let url: url::Url = "https://www.example.com/checkout".parse().unwrap();
        let minted = mint.mint(&url).expect("the fake service solves it");
        assert_eq!(minted.cookies.get("cf-turnstile-response").map(String::as_str), Some("tok_0123456789"));
    }
}
