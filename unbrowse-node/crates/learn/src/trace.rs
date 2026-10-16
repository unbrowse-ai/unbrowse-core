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
}

impl Exchange {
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

impl Trace {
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
            response_body: self.response.content.text.filter(|_| self.response.content.encoding.is_none()),
            response_mime: self.response.content.mime_type.unwrap_or_default(),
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
