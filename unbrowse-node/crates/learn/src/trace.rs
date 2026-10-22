//! A recorded flow: the HTTP exchanges from a HAR file, plus what the agent typed.

use serde::Deserialize;
use url::Url;

#[derive(Debug, thiserror::Error)]
pub enum TraceError {
    #[error("not a HAR file: {0}")]
    Har(#[from] serde_json::Error),
}

#[derive(Clone, Debug)]
pub struct Exchange {
    pub method: String,
    pub url: Url,
    pub request_headers: Vec<(String, String)>,
    pub request_body: Option<String>,
    pub status: u16,
    pub response_headers: Vec<(String, String)>,
    pub response_body: Option<String>,
    pub response_mime: String,
    /// The HAR `_resourceType` (e.g. `Document`, `XHR`, `Stylesheet`), when recorded.
    pub resource_type: Option<String>,
    /// Whether the walk's main frame made the request, rather than a frame inside it (a challenge widget, an ad,
    /// a consent banner). `None` when the log predates frames.
    pub main_frame: Option<bool>,
}

impl Exchange {
    /// The response as JSON: the body itself when it is JSON, else the page's
    /// embedded state blob (`<script type="application/json">`). One stored
    /// body serves both text-marker extraction and structured reads.
    pub fn json_body(&self) -> Option<serde_json::Value> {
        let body = self.response_body.as_deref()?;
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
            return Some(v);
        }
        let embedded = embedded_json(body)?;
        serde_json::from_str(&embedded).ok()
    }

    pub fn request_header(&self, name: &str) -> Option<&str> {
        header(&self.request_headers, name)
    }

    pub fn response_header(&self, name: &str) -> Option<&str> {
        header(&self.response_headers, name)
    }

    /// Cookies the request sent, in order.
    pub fn cookies(&self) -> Vec<(String, String)> {
        self.request_headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("cookie"))
            .flat_map(|(_, v)| v.split(';'))
            .filter_map(|kv| {
                let (k, v) = kv.trim().split_once('=')?;
                Some((k.to_string(), v.to_string()))
            })
            .collect()
    }

    /// Whether this exchange is a static asset (stylesheet, script, font, image, media).
    /// Asset bodies carry incidental text, so they are not value origins; a `Document`
    /// (the page itself) and API responses (`XHR`/`Fetch`) are not assets.
    pub fn is_asset(&self) -> bool {
        if let Some(rt) = &self.resource_type {
            return matches!(
                rt.as_str(),
                "Stylesheet" | "Script" | "Font" | "Image" | "Media" | "Manifest" | "Prefetch" | "Ping"
            );
        }
        matches!(
            self.response_mime.split(';').next().unwrap_or_default().trim(),
            "text/css" | "application/javascript" | "text/javascript" | "image/svg+xml"
        ) || self.response_mime.starts_with("image/")
            || self.response_mime.starts_with("font/")
            || self.response_mime.starts_with("audio/")
            || self.response_mime.starts_with("video/")
    }

    /// Cookies the response set: the name and value of each `Set-Cookie`.
    pub fn set_cookies(&self) -> Vec<(String, String)> {
        self.response_headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie"))
            .filter_map(|(_, v)| {
                let first = v.split(';').next()?;
                let (k, v) = first.trim().split_once('=')?;
                Some((k.to_string(), v.to_string()))
            })
            .collect()
    }
}

/// Pulls the data out of a server-side-rendered page: many sites embed the
/// page's state as JSON inside `<script type="application/json">` tags (with
/// `/` escaped as `\u002F` so the blob stays script-safe). The largest such
/// blob is the page's data; a learned route's response is that JSON, not the
/// surrounding HTML.
pub fn embedded_json(body: &str) -> Option<String> {
    const OPEN: &str = r#"<script type="application/json">"#;
    let mut best: Option<String> = None;
    let mut from = 0;
    while let Some(start) = body[from..].find(OPEN) {
        let content_start = from + start + OPEN.len();
        let Some(rel_end) = body[content_start..].find("</script>") else { break };
        let candidate = &body[content_start..content_start + rel_end];
        if serde_json::from_str::<serde_json::Value>(candidate).is_ok()
            && best.as_deref().is_none_or(|b| candidate.len() > b.len())
        {
            best = Some(candidate.to_string());
        }
        from = content_start + rel_end;
    }
    best
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

/// Something the agent typed during the flow. Secrets, such as passwords, are never published;
/// they become parameters filled from the user's vault.
#[derive(Clone, Debug)]
pub struct Input {
    pub name: String,
    pub value: String,
    pub secret: bool,
}

impl Input {
    pub fn new(name: &str, value: &str) -> Self {
        Self { name: name.into(), value: value.into(), secret: false }
    }

    pub fn secret(name: &str, value: &str) -> Self {
        Self { name: name.into(), value: value.into(), secret: true }
    }
}

#[derive(Clone, Debug)]
pub struct Trace {
    pub exchanges: Vec<Exchange>,
    pub inputs: Vec<Input>,
}

impl Exchange {
    /// Whether this may be a page the main frame was served, rather than a call or a frame's own document.
    /// Without frames recorded, every document may be.
    pub fn is_main_document(&self) -> bool {
        self.main_frame != Some(false) && self.resource_type.as_deref() == Some("Document")
    }

    /// Whether the site answered with a refusal a door gives while it decides.
    pub fn is_refused(&self) -> bool {
        REFUSED.contains(&self.status)
    }
}

/// The statuses a door answers a page with while it decides: forbidden, too many requests, unavailable.
pub const REFUSED: [u16; 3] = [403, 429, 503];

impl Trace {
    /// The site's front door, read from the walk itself: from the first page the main frame was refused (or
    /// served by another site, as a waiting room is) to the page of the site's own that it was finally let
    /// through to. Everything in between is the door: the challenge, its scripts and probes, the vendor's
    /// frames. The browser passed it at mint time; a route never replays it, and its cookies come from the jar.
    pub fn door(&self, site: &str) -> Vec<usize> {
        let mut out = Vec::new();
        let mut inside = false;
        for (i, e) in self.exchanges.iter().enumerate() {
            if e.is_main_document() {
                let own = e.url.host_str().is_some_and(|h| h.ends_with(site));
                // Another site's document is a waiting room only when it is known to be the main frame's: in a log
                // without frames it may be an ad's or a widget's frame.
                if own || e.main_frame == Some(true) {
                    inside = !own || e.is_refused();
                }
            }
            if inside {
                out.push(i);
            }
        }
        out
    }

    /// The hosts the walk's door was made of: the gates it passed on the way to the site.
    pub fn gates(&self, site: &str) -> Vec<String> {
        let mut hosts: Vec<String> = self
            .door(site)
            .into_iter()
            .map(|i| &self.exchanges[i].url)
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .filter_map(|u| u.host_str().map(String::from))
            .collect();
        hosts.sort();
        hosts.dedup();
        hosts
    }

    /// The trace without its front door: what a route may contain.
    /// Indices shift, so this runs before anything else looks at exchanges.
    pub fn without_door(&self, site: &str) -> Trace {
        let door = self.door(site);
        Trace {
            exchanges: self.exchanges.iter().enumerate().filter(|(i, _)| !door.contains(i)).map(|(_, e)| e.clone()).collect(),
            inputs: self.inputs.clone(),
        }
    }

    pub fn from_har(har: &str, inputs: Vec<Input>) -> Result<Self, TraceError> {
        let har: Har = serde_json::from_str(har)?;
        let exchanges = har.log.entries.into_iter().filter_map(HarEntry::into_exchange).collect();
        Ok(Self { exchanges, inputs })
    }
}

impl HarEntry {
    pub(crate) fn into_exchange(self) -> Option<Exchange> {
        let url = Url::parse(&self.request.url).ok()?;
        Some(Exchange {
            method: self.request.method,
            url,
            request_headers: self.request.headers.into_iter().map(|h| (h.name, h.value)).collect(),
            request_body: self.request.post_data.and_then(|p| p.text),
            status: self.response.status,
            response_headers: self.response.headers.into_iter().map(|h| (h.name, h.value)).collect(),
            // The body stays exactly as recorded: text markers in a page need
            // the raw HTML (their escaped quotes only exist there), while JSON
            // readers fall back to the page's embedded state blob through
            // `json_body`.
            response_body: self.response.content.text.filter(|_| self.response.content.encoding.is_none()),
            response_mime: self.response.content.mime_type.unwrap_or_default(),
            resource_type: self.resource_type,
            main_frame: self.main_frame,
        })
    }
}

// HAR 1.2, only the fields route learning reads.

#[derive(Deserialize)]
struct Har {
    log: HarLog,
}

#[derive(Deserialize)]
struct HarLog {
    entries: Vec<HarEntry>,
}

#[derive(Deserialize)]
pub(crate) struct HarEntry {
    request: HarRequest,
    response: HarResponse,
    /// Chrome's `_resourceType`; `None` when the HAR omits it.
    #[serde(rename = "_resourceType", default)]
    resource_type: Option<String>,
    /// Whether the main frame made it; logs without frames say nothing.
    #[serde(rename = "_mainFrame", default)]
    main_frame: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HarRequest {
    method: String,
    url: String,
    #[serde(default)]
    headers: Vec<HarHeader>,
    post_data: Option<HarPostData>,
}

#[derive(Deserialize)]
struct HarPostData {
    text: Option<String>,
}

#[derive(Deserialize)]
struct HarResponse {
    status: u16,
    #[serde(default)]
    headers: Vec<HarHeader>,
    #[serde(default)]
    content: HarContent,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct HarContent {
    mime_type: Option<String>,
    text: Option<String>,
    encoding: Option<String>,
}

#[derive(Deserialize)]
struct HarHeader {
    name: String,
    value: String,
}
