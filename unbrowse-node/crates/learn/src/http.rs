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

use wreq::IntoEmulation;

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
        // The latest Chrome profile the crate ships, then aligned with the
        // browser actually minting our sessions: measured against the minting
        // Chrome 155 (tls.peet.ws, in-browser), its ClientHello carries 18
        // counted extensions against the profile's 16 — the two it adds are
        // ECH GREASE and ALPS. A clearance is bound to the client that earned
        // it, so the set has to match, not merely resemble.
        let mut emulation = wreq_util::emulate::Emulation::Chrome149.into_emulation();
        if std::env::var("UNBROWSE_TLS_DEBUG").is_ok() {
            eprintln!("[tls] tls_options present: {}", emulation.tls_options.is_some());
        }
        if let Some(mut tls) = emulation.tls_options.take() {
            tls.enable_ech_grease = true;
            // Chrome sends both ALPS codepoints while the new one rolls out;
            // the profile defaults to one, which leaves it an extension short.
            tls.alps_use_new_codepoint = std::env::var("UNBROWSE_ALPS_OLD").is_err();
            if tls.alps_protocols.is_none() {
                tls.alps_protocols = Some(std::borrow::Cow::Borrowed(&[
                    wreq::tls::AlpsProtocol::HTTP2,
                ]));
            }
            if std::env::var("UNBROWSE_TLS_DEBUG").is_ok() {
                eprintln!("[tls] ech_grease={} alps={}", tls.enable_ech_grease, tls.alps_protocols.is_some());
            }
            emulation.tls_options = Some(tls);
        }
        let client = wreq::Client::builder()
            .emulation(emulation)
            // A public name that resolves inside the owner's network is refused before anything is sent.
            .dns_resolver(crate::egress::Resolver)
            // A browser follows the redirects a site hands it; so does the
            // call, or a 307 from a country redirect looks like a refusal.
            // None leads a call that began on the internet inside the network.
            .redirect(crate::egress::wreq_redirects())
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
        self.send(req, true)
    }

    /// A check that asks where a page lands: the answer is the redirect itself, not the page after it.
    fn fetch_unredirected(&mut self, req: &Request) -> Result<Exchange, ReplayError> {
        self.send(req, false)
    }

    fn minted(&self, _name: &str) -> Option<String> {
        None
    }
}

impl ChromeFetch {
    fn send(&mut self, req: &Request, follow: bool) -> Result<Exchange, ReplayError> {
        let method = match req.method.as_str() {
            "GET" => wreq::Method::GET,
            "POST" => wreq::Method::POST,
            "PUT" => wreq::Method::PUT,
            "DELETE" => wreq::Method::DELETE,
            "PATCH" => wreq::Method::PATCH,
            other => wreq::Method::from_bytes(other.as_bytes()).map_err(|e| ReplayError::BadUrl(e.to_string()))?,
        };
        let mut builder = self.client.request(method, req.url.as_str());
        if !follow {
            builder = builder.redirect(wreq::redirect::Policy::none());
        }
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
        // What goes on the wire, by name only: values carry the session and stay out of logs.
        if std::env::var("UNBROWSE_WIRE_DEBUG").is_ok() {
            let names: Vec<&str> = req.headers.iter().map(|(k, _)| k.as_str()).collect();
            eprintln!("[wire] {} {} headers={names:?} body={}b", req.method, req.url, req.body.as_ref().map_or(0, |b| b.len()));
        }
        let resp = self
            .rt
            .block_on(builder.send())
            .map_err(|e| ReplayError::Transport(with_causes(&e)))?;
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
            main_frame: None,
        })
    }
}

/// An error with what caused it, down the chain: a failed connect says why it failed (a refused name, a bad
/// certificate), not only that it did.
fn with_causes(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut cause = e.source();
    while let Some(c) = cause {
        let said = c.to_string();
        if !out.contains(&said) {
            out.push_str(": ");
            out.push_str(&said);
        }
        cause = c.source();
    }
    out
}
