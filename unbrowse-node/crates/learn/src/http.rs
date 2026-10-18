//! Chrome-shaped HTTP: the TLS/HTTP2 fingerprint of a real Chrome, with the
//! node's own identity in the User-Agent. Many walls (Carousell's
//! `dynamic_block`, SISTIC's queue) judge the transport before any challenge
//! runs; those fall here, with no browser at all.
//!
//! The spec's line: this matches the *transport* a browser uses — the client
//! still says who it is (`unbrowse-node/<version>`), and it never pretends to
//! be a browser in script-visible ways. Where a wall needs script execution,
//! the mint (a real browser) is the honest tool.

use std::collections::HashMap;

use crate::replay::{Fetch, Request, ReplayError};
use crate::trace::Exchange;

/// A `Fetch` with a Chrome TLS/HTTP2 profile and a tokio runtime to block on.
pub struct ChromeFetch {
    client: wreq::Client,
    rt: tokio::runtime::Runtime,
    user_agent: Option<String>,
}

impl ChromeFetch {
    pub fn new() -> Result<Self, ReplayError> {
        let rt = tokio::runtime::Runtime::new().map_err(|e| ReplayError::BadUrl(e.to_string()))?;
        let client = wreq::Client::builder()
            // The latest Chrome profile the crate ships: TLS extensions, ALPN,
            // HTTP/2 SETTINGS order and header casing all as Chrome sends them.
            .emulation(wreq_util::emulate::Emulation::Chrome149)
            .build()
            .map_err(|e| ReplayError::BadUrl(e.to_string()))?;
        Ok(Self { client, rt, user_agent: None })
    }

    /// The node's own identity, kept honest next to the Chrome-shaped transport.
    pub fn with_identity(mut self, ua: &str) -> Self {
        self.user_agent = Some(ua.to_string());
        self
    }
}

impl Fetch for ChromeFetch {
    fn fetch(&mut self, req: &Request) -> Result<Exchange, ReplayError> {
        let method = match req.method.as_str() {
            "GET" => wreq::Method::GET,
            "POST" => wreq::Method::POST,
            "PUT" => wreq::Method::PUT,
            "DELETE" => wreq::Method::DELETE,
            "PATCH" => wreq::Method::PATCH,
            other => wreq::Method::from_bytes(other.as_bytes()).map_err(|e| ReplayError::BadUrl(e.to_string()))?,
        };
        let mut builder = self.client.request(method, req.url.as_str());
        for (k, v) in &req.headers {
            if let (Ok(name), Ok(value)) = (
                wreq::header::HeaderName::from_bytes(k.as_bytes()),
                wreq::header::HeaderValue::from_str(v),
            ) {
                builder = builder.header(name, value);
            }
        }
        if let Some(ua) = &self.user_agent {
            builder = builder.header(wreq::header::USER_AGENT, ua.as_str());
        }
        if let Some(body) = &req.body {
            builder = builder.body(body.clone());
        }
        let resp = self
            .rt
            .block_on(builder.send())
            .map_err(|e| ReplayError::Transport(format!("{e}")))?;
        let status = resp.status().as_u16();
        let mut response_headers = Vec::new();
        for (k, v) in resp.headers().iter() {
            if let Ok(v) = v.to_str() {
                response_headers.push((k.as_str().to_string(), v.to_string()));
            }
        }
        let response_body = self
            .rt
            .block_on(resp.text())
            .map_err(|e| ReplayError::Transport(format!("{e}")))?;
        Ok(Exchange {
            method: req.method.clone(),
            url: req.url.clone(),
            request_headers: req.headers.clone(),
            request_body: req.body.clone(),
            status,
            response_headers,
            response_body: (!response_body.is_empty()).then_some(response_body),
            response_mime: String::new(),
            resource_type: None,
        })
    }
}
