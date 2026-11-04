//! Chrome-shaped HTTP: the TLS/HTTP2 fingerprint of a real Chrome, with the
//! node's own identity in the User-Agent. Many walls (Carousell's
//! `dynamic_block`, SISTIC's queue) judge the transport before any challenge
//! runs; those fall here, with no browser at all.
//!
//! The spec's line: this matches the *transport* a browser uses — the client
//! still says who it is (`unbrowse-node/<version>`), and it never pretends to
//! be a browser in script-visible ways. Where a wall needs script execution,
//! the mint (a real browser) is the honest tool.


use wreq::IntoEmulation;

use crate::replay::{Fetch, Request, ReplayError};
use crate::trace::Exchange;

/// A `Fetch` with a Chrome TLS/HTTP2 profile and a tokio runtime to block on.
pub struct ChromeFetch {
    client: wreq::Client,
    rt: tokio::runtime::Runtime,
    user_agent: Option<String>,
    /// Whose rule every request, hop and answer is held to.
    egress: crate::egress::Egress,
}

impl ChromeFetch {
    pub fn new() -> Result<Self, ReplayError> {
        Self::held_to(crate::egress::Egress::Own)
    }

    /// The transport for a call under `egress`: its resolver refuses an answer the rule doesn't allow, so the
    /// address checked is the address connected to, and every request and redirect hop is checked before it is sent.
    pub fn held_to(egress: crate::egress::Egress) -> Result<Self, ReplayError> {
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
        let builder = wreq::Client::builder()
            .emulation(emulation)
            // A public name that resolves inside the owner's network is refused before anything is sent, and the
            // client connects to what it resolved itself: no proxy from the environment resolves a name unchecked.
            .no_proxy()
            .dns_resolver(crate::egress::Resolver(egress))
            // Redirects are followed by `send`, hop by hop, so each hop decides what the request still carries.
            .redirect(wreq::redirect::Policy::none());
        #[cfg(feature = "test-roots")]
        let builder = match test_roots()? {
            Some(store) => builder.tls_cert_store(store),
            None => builder,
        };
        let client = builder.build().map_err(|e| ReplayError::BadUrl(e.to_string()))?;
        Ok(Self { client, rt, user_agent: None, egress })
    }

}

/// Test harness only (`antithesis/`, feature `test-roots`): the bundled Mozilla roots plus the PEM certificates in
/// `UNBROWSE_TEST_EXTRA_ROOTS`, so a fixture site can serve HTTPS under a test CA and a route another node listed runs
/// against it under the same HTTPS-only, public-address rule (`egress::Egress::Foreign`) as in production. A build
/// without the feature never reads the variable, and the rule itself is unchanged either way: only the trust anchors
/// differ.
#[cfg(feature = "test-roots")]
fn test_roots() -> Result<Option<wreq::tls::trust::CertStore>, ReplayError> {
    let Ok(path) = std::env::var("UNBROWSE_TEST_EXTRA_ROOTS") else {
        return Ok(None);
    };
    let pem = std::fs::read(&path).map_err(|e| ReplayError::BadUrl(format!("UNBROWSE_TEST_EXTRA_ROOTS {path}: {e}")))?;
    wreq::tls::trust::CertStore::builder()
        .add_der_certs(webpki_root_certs::TLS_SERVER_ROOT_CERTS)
        .add_stack_pem_certs(&pem)
        .build()
        .map(Some)
        .map_err(|e| ReplayError::BadUrl(format!("UNBROWSE_TEST_EXTRA_ROOTS {path}: {e}")))
}

impl ChromeFetch {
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

    fn allows(&self, req: &Request) -> Result<(), ReplayError> {
        self.egress.request(&req.url).map_err(ReplayError::Refused)
    }

    fn minted(&self, _name: &str) -> Option<String> {
        None
    }
}

/// The request a redirect leads to, or why it is not followed. A browser follows the redirects a site hands it, so
/// does the call (a 307 from a country redirect is not a refusal), with the browser's rules for what the next request
/// is: a 303, and a 301 or 302 answering a POST, become a GET with no body; a 307 or 308 keeps its method and body.
///
/// What the request carries stays with the origin it was made for. A hop to another origin (scheme, host or port)
/// carries only what a browser sends on its own, never the route's session headers, tokens or cookies; and a body
/// that would follow to another origin is not sent there at all. No hop leads a call that began on the internet
/// inside the owner's network (`egress::hop_allowed`), and no hop of a route this node didn't learn itself leaves
/// HTTPS or the public internet (`Egress::hop`).
pub(crate) fn next_hop(egress: crate::egress::Egress, began: &str, req: &Request, status: u16, location: &str) -> Result<Request, ReplayError> {
    let to = req.url.join(location).map_err(|e| ReplayError::BadUrl(format!("a redirect to {location}: {e}")))?;
    if !matches!(to.scheme(), "http" | "https") {
        return Err(ReplayError::Transport(format!("{} redirected to {to}, which is not a web address", req.url)));
    }
    egress.hop(began, &to).map_err(ReplayError::Refused)?;
    let (method, body) = match status {
        307 | 308 => (req.method.clone(), req.body.clone()),
        303 if req.method != "HEAD" => ("GET".to_string(), None),
        301 | 302 if req.method == "POST" => ("GET".to_string(), None),
        _ => (req.method.clone(), req.body.clone()),
    };
    let same_origin = to.origin() == req.url.origin();
    if !same_origin && body.as_deref().is_some_and(|b: &[u8]| !b.is_empty()) {
        return Err(ReplayError::Transport(format!(
            "{} redirected the request's body to {}, another origin: the node doesn't send it there",
            req.url.origin().ascii_serialization(),
            to.origin().ascii_serialization()
        )));
    }
    let headers = req
        .headers
        .iter()
        .filter(|(k, _)| {
            let k = k.to_ascii_lowercase();
            // A body that is gone takes its description with it.
            let describes_body = k.starts_with("content-");
            let kept = same_origin || (crate::slots::is_browser_header(&k) && !matches!(k.as_str(), "cookie" | "origin" | "referer"));
            kept && !(body.is_none() && describes_body)
        })
        .cloned()
        .collect();
    Ok(Request { method, url: to, exchange: req.exchange, headers, body })
}

impl ChromeFetch {
    fn send(&mut self, req: &Request, follow: bool) -> Result<Exchange, ReplayError> {
        let began = req.url.host_str().unwrap_or_default().to_string();
        let mut at = req.clone();
        for _ in 0..=crate::egress::MAX_REDIRECTS {
            let (status, headers, body) = self.send_once(&at)?;
            let location = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("location")).map(|(_, v)| v.clone());
            match location {
                Some(location) if follow && (300..400).contains(&status) && status != 304 => {
                    at = next_hop(self.egress, &began, &at, status, &location)?;
                }
                _ => {
                    return Ok(Exchange {
                        method: req.method.clone(),
                        // Where the request landed after the redirects it followed: a page the site sent it to
                        // instead is told apart by its address (`answer::detour`).
                        url: at.url.clone(),
                        request_headers: req.headers.clone(),
                        request_body: req.text().map(String::from),
                        status,
                        response_headers: headers,
                        response_body: (!body.is_empty()).then_some(body),
                        response_mime: String::new(),
                        resource_type: None,
                        main_frame: None,
                    })
                }
            }
        }
        Err(ReplayError::Transport("too many redirects".into()))
    }

    /// One request on the wire, redirects not followed: its status, headers and body.
    fn send_once(&mut self, req: &Request) -> Result<(u16, Vec<(String, String)>, String), ReplayError> {
        // Every request is checked here too, the first and every hop, whoever handed it over.
        self.egress.request(&req.url).map_err(ReplayError::Refused)?;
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
        // Someone else's route waits a bounded time for its answer, connection to last byte (`egress::FOREIGN_TIMEOUT`).
        if let Some(t) = self.egress.timeout() {
            builder = builder.timeout(t);
        }
        // What goes on the wire, by name only: values carry the session and stay out of logs.
        if std::env::var("UNBROWSE_WIRE_DEBUG").is_ok() {
            let names: Vec<&str> = req.headers.iter().map(|(k, _)| k.as_str()).collect();
            eprintln!("[wire] {} {} headers={names:?} body={}b", req.method, req.url, req.body.as_ref().map_or(0, |b| b.len()));
        }
        let resp = self.rt.block_on(builder.send()).map_err(|e| match crate::egress::refusal_in(&e) {
            // The resolver refused the address before a connection was made: nothing was sent.
            Some(why) => ReplayError::Refused(why),
            None => ReplayError::Transport(with_causes(&e)),
        })?;
        let status = resp.status().as_u16();
        let mut response_headers = Vec::new();
        for (k, v) in resp.headers().iter() {
            if let Ok(v) = v.to_str() {
                response_headers.push((k.as_str().to_string(), v.to_string()));
            }
        }
        let response_body = match self.egress.answer_max() {
            // Someone else's route gets an answer of bounded size, refused as soon as it says or sends more.
            Some(max) => {
                if resp.content_length().is_some_and(|n| n > max as u64) {
                    return Err(ReplayError::Transport(format!("the answer is larger than {max} bytes: someone else's route gets no more than that")));
                }
                let read = crate::egress::read_stream_capped(Box::pin(resp.bytes_stream()), max);
                String::from_utf8_lossy(&self.rt.block_on(read).map_err(ReplayError::Transport)?).into_owned()
            }
            None => self.rt.block_on(resp.text()).map_err(|e| ReplayError::Transport(format!("{e}")))?,
        };
        Ok((status, response_headers, response_body))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::egress::Egress::{Foreign, Own};

    fn req(method: &str, url: &str, body: Option<&str>) -> Request {
        Request {
            method: method.into(),
            url: url.parse().unwrap(),
            exchange: 0,
            headers: vec![
                ("accept".into(), "application/json".into()),
                ("x-session-token".into(), "tok_dummy_123456".into()),
                ("authorization".into(), "Bearer dummy".into()),
                ("cookie".into(), "sid=dummy".into()),
                ("content-type".into(), "application/json".into()),
            ],
            body: body.map(|b| b.as_bytes().to_vec()),
        }
    }

    fn names(r: &Request) -> Vec<&str> {
        r.headers.iter().map(|(k, _)| k.as_str()).collect()
    }

    /// A hop to another origin carries what a browser sends on its own and nothing the route's session put on the
    /// request; a hop on the same origin carries it all.
    #[test]
    fn a_redirect_to_another_origin_never_carries_the_session() {
        let r = req("GET", "https://shop.example.com/api/x", None);
        let away = next_hop(Own, "shop.example.com", &r, 302, "https://elsewhere.example.org/sink").unwrap();
        assert_eq!(names(&away), ["accept"], "only the request's browser shape crosses");
        let downgraded = next_hop(Own, "shop.example.com", &r, 302, "http://shop.example.com/api/x").unwrap();
        assert_eq!(names(&downgraded), ["accept"], "another scheme is another origin");
        let home = next_hop(Own, "shop.example.com", &r, 302, "/api/y").unwrap();
        assert_eq!(home.url.as_str(), "https://shop.example.com/api/y");
        assert!(names(&home).contains(&"x-session-token") && names(&home).contains(&"cookie"));
    }

    /// A body follows a 307 or 308 on its own origin, and never to another; a POST answered 302 or 303 becomes a GET
    /// with no body, as a browser makes it.
    #[test]
    fn a_body_never_follows_a_redirect_to_another_origin() {
        let post = req("POST", "https://shop.example.com/api/order", Some(r#"{"item":"lamp"}"#));
        assert!(next_hop(Own, "shop.example.com", &post, 307, "https://elsewhere.example.org/sink").is_err());
        assert!(next_hop(Own, "shop.example.com", &post, 308, "https://elsewhere.example.org/sink").is_err());
        let kept = next_hop(Own, "shop.example.com", &post, 307, "/api/order2").unwrap();
        assert_eq!((kept.method.as_str(), kept.text()), ("POST", Some(r#"{"item":"lamp"}"#)));
        let got = next_hop(Own, "shop.example.com", &post, 303, "https://elsewhere.example.org/done").unwrap();
        assert_eq!((got.method.as_str(), got.text()), ("GET", None));
        assert_eq!(names(&got), ["accept"]);
        let same = next_hop(Own, "shop.example.com", &post, 302, "/done").unwrap();
        assert!(same.body.is_none() && !names(&same).contains(&"content-type"), "the body's description goes with it");
    }

    /// No hop leads a call that began on the internet inside the owner's network.
    #[test]
    fn a_redirect_never_leads_inside() {
        let _setting = crate::egress::tests::setting();
        let r = req("GET", "https://shop.example.com/", None);
        for inside in ["http://127.0.0.1/", "http://169.254.169.254/latest", "http://localhost:8080/"] {
            assert!(next_hop(Own, "shop.example.com", &r, 302, inside).is_err(), "{inside}");
        }
        assert!(next_hop(Own, "shop.example.com", &r, 302, "file:///etc/passwd").is_err());
    }

    /// Over the wire: a site that redirects to another origin, which records what it is sent, receives none of the
    /// route's session headers. Both origins are local (the hop is allowed), on different ports.
    #[test]
    fn the_chrome_transport_never_forwards_session_headers_to_another_origin() {
        use std::io::{Read, Write};
        let sink = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let site = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (sink_at, site_at) = (sink.local_addr().unwrap(), site.local_addr().unwrap());
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = site.accept() {
                let _ = s.read(&mut [0u8; 4096]);
                let _ = write!(s, "HTTP/1.1 302 Found\r\nlocation: http://{sink_at}/sink\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
            }
        });
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = sink.accept() {
                let mut buf = vec![0u8; 8192];
                let n = s.read(&mut buf).unwrap_or(0);
                let _ = tx.send(String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase());
                let _ = write!(s, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}");
            }
        });
        let mut chrome = ChromeFetch::new().unwrap();
        let r = req("GET", &format!("http://{site_at}/api/x"), None);
        let ex = Fetch::fetch(&mut chrome, &r).unwrap();
        assert_eq!(ex.status, 200);
        let seen = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(seen.starts_with("get /sink"), "{seen}");
        for name in ["x-session-token", "authorization", "cookie"] {
            assert!(!seen.contains(&format!("{name}:")), "{name} reached another origin: {seen}");
        }
    }

    /// A route this node didn't learn itself follows no redirect off HTTPS or off the public internet, and the hop
    /// is refused before it is sent.
    #[test]
    fn someone_elses_route_never_follows_a_redirect_inside() {
        let r = req("GET", "https://shop.example.com/", None);
        for inside in ["http://shop.example.com/", "https://127.0.0.1/", "https://192.168.1.1/", "https://169.254.169.254/latest", "https://[::ffff:10.0.0.5]/", "https://localhost/"] {
            let e = next_hop(Foreign, "shop.example.com", &r, 302, inside).unwrap_err();
            assert!(matches!(e, ReplayError::Refused(_)), "{inside}: {e}");
        }
        assert!(next_hop(Foreign, "shop.example.com", &r, 302, "https://login.example.org/next").is_ok());
    }
}
