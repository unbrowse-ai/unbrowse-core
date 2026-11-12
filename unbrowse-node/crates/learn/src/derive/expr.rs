//! An expression of standard operations (`learn.derivation`, the second rung of `learn.rung`): how a page's code made
//! a value from what the same request sends, written down so the node can make it again without the page.
//!
//! The operations are the web platform's, never a site's: fixed text, a value the request sends, a part of the
//! request, parts joined, a standard digest written as hex or base64. Evaluating one touches nothing: it reads the
//! request it is given and answers a text, so a recorded pair of request and value replays exactly.

use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::Digest;

use crate::slots::Loc;

/// A standard digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Alg {
    Md5,
    Sha1,
    Sha256,
    Sha512,
}

impl Alg {
    pub const ALL: [Alg; 4] = [Alg::Md5, Alg::Sha1, Alg::Sha256, Alg::Sha512];

    /// How many bytes the digest is.
    pub fn len(self) -> usize {
        match self {
            Alg::Md5 => 16,
            Alg::Sha1 => 20,
            Alg::Sha256 => 32,
            Alg::Sha512 => 64,
        }
    }

    pub fn digest(self, text: &[u8]) -> Vec<u8> {
        match self {
            Alg::Md5 => md5::Md5::digest(text).to_vec(),
            Alg::Sha1 => sha1::Sha1::digest(text).to_vec(),
            Alg::Sha256 => sha2::Sha256::digest(text).to_vec(),
            Alg::Sha512 => sha2::Sha512::digest(text).to_vec(),
        }
    }
}

/// How a digest's bytes are written into the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Out {
    Hex,
    HexUpper,
    Base64,
}

impl Out {
    pub const ALL: [Out; 3] = [Out::Hex, Out::HexUpper, Out::Base64];

    pub fn write(self, bytes: &[u8]) -> String {
        match self {
            Out::Hex => hex::encode(bytes),
            Out::HexUpper => hex::encode_upper(bytes),
            Out::Base64 => base64::engine::general_purpose::STANDARD.encode(bytes),
        }
    }
}

/// A part of the request itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    Method,
    /// The address's path.
    Path,
    /// The path with its query, as the request line carries it.
    PathAndQuery,
    /// The whole address.
    Url,
    Body,
}

impl Part {
    pub const ALL: [Part; 5] = [Part::Method, Part::Path, Part::PathAndQuery, Part::Url, Part::Body];
}

/// The request a value is made for: what it sends everywhere but in the made value itself.
pub struct Request<'a> {
    pub method: &'a str,
    pub url: &'a url::Url,
    pub body: Option<&'a str>,
    /// Every value it sends, by where it sits.
    pub sent: &'a [(Loc, String)],
}

impl Request<'_> {
    fn part(&self, part: Part) -> Option<String> {
        Some(match part {
            Part::Method => self.method.to_string(),
            Part::Path => self.url.path().to_string(),
            Part::PathAndQuery => match self.url.query() {
                Some(q) => format!("{}?{q}", self.url.path()),
                None => self.url.path().to_string(),
            },
            Part::Url => self.url.to_string(),
            Part::Body => self.body?.to_string(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Expr {
    /// Fixed text of the page's own: a separator, a key its script holds.
    Text { text: String },
    /// The value this same request sends at `loc`, as it stands on this call.
    Sent { loc: Loc },
    /// A part of the request.
    Request { part: Part },
    /// Its parts, one after another.
    Join { parts: Vec<Expr> },
    /// A standard digest of a text, written out.
    Digest { alg: Alg, of: Box<Expr>, out: Out },
}

impl Expr {
    /// The value for `request`. None when the request doesn't send something the expression reads: the value then
    /// can't be made this way, and is not guessed.
    pub fn make(&self, request: &Request) -> Option<String> {
        Some(match self {
            Expr::Text { text } => text.clone(),
            Expr::Sent { loc } => request.sent.iter().find(|(l, _)| l == loc).map(|(_, v)| v.clone())?,
            Expr::Request { part } => request.part(*part)?,
            Expr::Join { parts } => parts.iter().map(|p| p.make(request)).collect::<Option<Vec<String>>>()?.concat(),
            Expr::Digest { alg, of, out } => out.write(&alg.digest(of.make(request)?.as_bytes())),
        })
    }

    /// Where in the request the expression reads from: what must be settled before it can be made.
    pub fn reads(&self) -> Vec<&Loc> {
        match self {
            Expr::Sent { loc } => vec![loc],
            Expr::Join { parts } => parts.iter().flat_map(Expr::reads).collect(),
            Expr::Digest { of, .. } => of.reads(),
            Expr::Text { .. } | Expr::Request { .. } => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request<'a>(url: &'a url::Url, sent: &'a [(Loc, String)]) -> Request<'a> {
        Request { method: "POST", url, body: Some(r#"{"q":"kettle"}"#), sent }
    }

    /// Each operation, against values worked out by hand or by the standard's own published examples.
    #[test]
    fn an_expression_evaluates_each_standard_operation() {
        let url: url::Url = "https://shop.example/api/search?q=kettle&page=2".parse().unwrap();
        let sent = vec![(Loc::Header("x-ts".into()), "1794000000000".to_string()), (Loc::Query("q".into()), "kettle".to_string())];
        let r = request(&url, &sent);
        let text = |t: &str| Expr::Text { text: t.into() };
        assert_eq!(text(":key").make(&r).as_deref(), Some(":key"));
        assert_eq!(Expr::Sent { loc: Loc::Query("q".into()) }.make(&r).as_deref(), Some("kettle"));
        let parts: Vec<Option<String>> = Part::ALL.iter().map(|p| Expr::Request { part: *p }.make(&r)).collect();
        assert_eq!(parts, [Some("POST".into()), Some("/api/search".into()), Some("/api/search?q=kettle&page=2".into()), Some("https://shop.example/api/search?q=kettle&page=2".into()), Some(r#"{"q":"kettle"}"#.into())]);
        let joined = Expr::Join { parts: vec![Expr::Sent { loc: Loc::Header("x-ts".into()) }, text(":"), Expr::Sent { loc: Loc::Query("q".into()) }] };
        assert_eq!(joined.make(&r).as_deref(), Some("1794000000000:kettle"));
        // The digests of "abc", as each standard publishes them.
        let abc = |alg, out| Expr::Digest { alg, of: Box::new(text("abc")), out }.make(&r).unwrap();
        assert_eq!(abc(Alg::Md5, Out::Hex), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(abc(Alg::Sha1, Out::Hex), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(abc(Alg::Sha256, Out::Hex), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert!(abc(Alg::Sha512, Out::Hex).starts_with("ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a"));
        assert_eq!(abc(Alg::Md5, Out::HexUpper), "900150983CD24FB0D6963F7D28E17F72");
        assert_eq!(abc(Alg::Md5, Out::Base64), "kAFQmDzST7DWlj99KOF/cg==");
        for alg in Alg::ALL {
            assert_eq!(alg.digest(b"abc").len(), alg.len());
        }
    }

    /// An expression reads what the request sends, whatever put it there (the caller, an earlier answer, the jar), and
    /// answers nothing rather than guess when the request doesn't send it.
    #[test]
    fn an_expression_reads_what_the_request_sends_and_never_guesses() {
        let url: url::Url = "https://shop.example/api/search".parse().unwrap();
        let sent = vec![(Loc::Cookie("sid".into()), "s-1".to_string()), (Loc::Header("x-token".into()), "t-9".to_string())];
        let signed = Expr::Digest {
            alg: Alg::Sha256,
            of: Box::new(Expr::Join { parts: vec![Expr::Sent { loc: Loc::Cookie("sid".into()) }, Expr::Sent { loc: Loc::Header("x-token".into()) }] }),
            out: Out::Hex,
        };
        assert_eq!(signed.reads(), vec![&Loc::Cookie("sid".into()), &Loc::Header("x-token".into())]);
        let first = signed.make(&Request { method: "GET", url: &url, body: None, sent: &sent }).unwrap();
        assert_eq!(first, hex::encode(sha2::Sha256::digest(b"s-1t-9")));
        // The same request makes the same value: a recorded pair replays exactly.
        assert_eq!(signed.make(&Request { method: "GET", url: &url, body: None, sent: &sent }).unwrap(), first);
        // Without the cookie, or without a body it reads, there is no value.
        assert_eq!(signed.make(&Request { method: "GET", url: &url, body: None, sent: &sent[1..] }), None);
        assert_eq!(Expr::Request { part: Part::Body }.make(&Request { method: "GET", url: &url, body: None, sent: &sent }), None);
    }

    /// The evaluator reads its request and nothing else: this file names no file, clock, network or process.
    #[test]
    fn the_expression_evaluator_touches_no_io() {
        let source = include_str!("expr.rs");
        let code = source.split("#[cfg(test)]").next().unwrap();
        for reach in ["std::fs", "std::net", "std::process", "std::env", "SystemTime", "Instant", "reqwest", "tokio"] {
            assert!(!code.contains(reach), "the evaluator names {reach}");
        }
    }
}
