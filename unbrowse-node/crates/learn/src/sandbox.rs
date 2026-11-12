//! The signing bridge's runtime: the page's own scripts, run again in a JS sandbox, signing the request.
//!
//! A route with a [`Class::Script`](crate::graph::Class::Script) field asks its transport for the value
//! ([`crate::replay::Fetch::sign_request`]). This is one bridge: it boots the captured scripts against the route's
//! page (with the caller's inputs in the URL, where the page reads what it was asked), lets the page's own code build
//! and sign its call, and reads back the request it would have sent. The headers it set are the answer.
//!
//! Nothing here knows a site. A bundle is scripts; a page is a URL; a signature is whatever the scripts write onto the
//! request they make. Sites whose code needs no more than the environment shimmed here work; one that needs more gets
//! it in the shim, never in a per-site branch.
//!
//! The runtime is a program, like the browser: `SIGNING_PROGRAM` (default `node`), run with the harness below and the
//! bundle on disk. A machine without one answers `None`, and the call goes to the browser as it always did.

use std::process::Command;

use crate::replay::Request;

/// How long the page's scripts get to boot and make their call, in milliseconds.
const SETTLE_MS: u64 = 2_000;

/// The scripts a walk captured, in the order the page loaded them: (url, body).
pub type Bundle = Vec<(String, String)>;

/// The JavaScript that boots a bundle and reports the request the page's code makes. It is the sandbox: the page sees
/// a window, a location, storage, timers, a fetch that records instead of sending, and an XHR that does the same.
const HARNESS: &str = r#"
const fs = require('fs');
const vm = require('vm');
const spec = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
const scripts = JSON.parse(fs.readFileSync(process.argv[3], 'utf8'));
const out = [];
const text = (v) => (typeof v === 'string' ? v : v == null ? '' : String(v));
const headersOf = (h) => {
  const o = {};
  if (!h) return o;
  if (typeof h.forEach === 'function' && !Array.isArray(h)) { h.forEach((v, k) => { o[k] = v; }); return o; }
  if (Array.isArray(h)) { for (const [k, v] of h) o[k] = v; return o; }
  for (const k of Object.keys(h)) o[k] = text(h[k]);
  return o;
};
const record = (url, init) => {
  init = init || {};
  out.push({ url: text(url), method: text(init.method || 'GET').toUpperCase(), headers: headersOf(init.headers), body: init.body == null ? null : text(init.body) });
};
const response = () => ({ ok: true, status: 200, headers: { get: () => null, forEach: () => {} }, text: async () => '{}', json: async () => ({}), clone() { return this; } });
class XHR {
  constructor() { this._h = {}; this._u = ''; this._m = 'GET'; this._b = null; this.readyState = 0; this.status = 200; this.responseText = '{}'; }
  open(m, u) { this._m = m; this._u = u; }
  setRequestHeader(k, v) { this._h[k] = v; }
  send(b) { this._b = b == null ? null : b; record(this._u, { method: this._m, headers: this._h, body: this._b }); this.readyState = 4; if (this.onreadystatechange) this.onreadystatechange(); if (this.onload) this.onload(); }
  getAllResponseHeaders() { return ''; }
  addEventListener() {}
}
const store = (seed) => {
  const m = new Map(Object.entries(seed || {}));
  return { getItem: (k) => (m.has(k) ? m.get(k) : null), setItem: (k, v) => void m.set(k, text(v)), removeItem: (k) => void m.delete(k), clear: () => m.clear(), key: (i) => Array.from(m.keys())[i] ?? null, get length() { return m.size; } };
};
const loc = (u) => { const x = new URL(u); return { href: x.href, origin: x.origin, protocol: x.protocol, host: x.host, hostname: x.hostname, port: x.port, pathname: x.pathname, search: x.search, hash: x.hash, toString() { return x.href; } }; };
const noop = () => {};
const el = () => ({ style: {}, dataset: {}, setAttribute: noop, getAttribute: () => null, appendChild: noop, removeChild: noop, addEventListener: noop, removeEventListener: noop, querySelector: () => null, querySelectorAll: () => [], insertBefore: noop, contains: () => false, getBoundingClientRect: () => ({ top: 0, left: 0, width: 0, height: 0, bottom: 0, right: 0 }) });
const g = {
  console: { log: noop, warn: noop, error: noop, info: noop, debug: noop },
  require, Buffer,
  setTimeout: (f, ms) => setTimeout(f, Math.min(Number(ms) || 0, spec.settleMs)), clearTimeout, setInterval: () => 0, clearInterval: noop, queueMicrotask,
  URL, URLSearchParams, TextEncoder, TextDecoder, atob, btoa, Buffer, process: { env: {}, nextTick: (f) => setTimeout(f, 0) },
  crypto: { getRandomValues: (a) => require('crypto').webcrypto.getRandomValues(a), randomUUID: () => require('crypto').randomUUID(), subtle: require('crypto').webcrypto.subtle },
  performance: { now: () => Date.now(), timeOrigin: Date.now() },
  location: loc(spec.pageUrl), document: { title: '', cookie: spec.cookies || '', referrer: '', readyState: 'complete', location: loc(spec.pageUrl), createElement: el, createTextNode: () => ({}), head: el(), body: el(), documentElement: el(), addEventListener: noop, removeEventListener: noop, querySelector: () => null, querySelectorAll: () => [], getElementById: () => null, getElementsByTagName: () => [], writes: [] },
  navigator: { userAgent: spec.userAgent || 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36', language: 'en-SG', languages: ['en-SG', 'en'], platform: 'MacIntel', vendor: 'Google Inc.', webdriver: false, cookieEnabled: true, hardwareConcurrency: 8, maxTouchPoints: 0 },
  localStorage: store(spec.localStorage), sessionStorage: store(spec.sessionStorage),
  fetch: async (input, init) => { record(typeof input === 'object' && input && input.url ? input.url : input, init || (typeof input === 'object' ? { method: input.method, headers: input.headers, body: null } : {})); return response(); },
  XMLHttpRequest: XHR,
  addEventListener: noop, removeEventListener: noop, dispatchEvent: () => true,
  requestAnimationFrame: (f) => setTimeout(() => f(Date.now()), 16), cancelAnimationFrame: noop,
  matchMedia: () => ({ matches: false, addListener: noop, removeListener: noop, addEventListener: noop, removeEventListener: noop }),
};
g.window = g; g.self = g; g.globalThis = g; g.top = g; g.parent = g; g.frames = g; g.document.defaultView = g;
vm.createContext(g);
let errors = 0;
for (const s of scripts) {
  try { vm.runInContext(s.body, g, { filename: s.url, timeout: spec.scriptMs }); }
  catch (e) { errors += 1; }
}
setTimeout(() => { process.stdout.write(JSON.stringify({ requests: out, errors })); process.exit(0); }, spec.settleMs);
"#;

fn runtime() -> Option<String> {
    std::env::var("SIGNING_PROGRAM").ok().filter(|p| !p.trim().is_empty()).or_else(|| {
        // The owner's own JS runtime, when it is on the path: the same arrangement as the browser program.
        let found = Command::new("sh").args(["-c", "command -v node"]).output().ok().filter(|o| o.status.success())?;
        let path = String::from_utf8_lossy(&found.stdout).trim().to_string();
        (!path.is_empty()).then_some(path)
    })
}

/// Whether this machine can run a bundle at all.
pub fn available() -> bool {
    runtime().is_some()
}

/// The request a page's own code would send: what a signing bridge answers with. Its URL, headers and body are the
/// page's, so a signature computed over its body travels with the request it signs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Signed {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    /// Which maker made it (`learn.rung`): the bundle booted here, or a page the browser kept open.
    pub by: crate::rung::Rung,
}

/// The request the page's scripts make when booted at `page_url`, read as the answer to `asked`: the call at the same
/// method and path. Its body is the page's own (a signature is bound to it, and the page's ids are in it), so the
/// whole request travels back, not just its headers. None when the runtime is missing or no such call is made.
pub fn sign(bundle: &Bundle, page_url: &str, asked: &Request, cookies: &str) -> Option<Signed> {
    sign_with(runtime().as_deref(), SETTLE_MS, bundle, page_url, asked, cookies)
}

/// The same, in a named runtime with the page's scripts given `settle_ms` to boot: the seam tests use it directly so
/// no test has to change the process's environment under another.
pub fn sign_with(program: Option<&str>, settle_ms: u64, bundle: &Bundle, page_url: &str, asked: &Request, cookies: &str) -> Option<Signed> {
    let program = program?;
    static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("unbrowse-sign-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let written = (|| -> Option<Signed> {
        let spec = serde_json::json!({
            "pageUrl": page_url,
            "cookies": cookies,
            "localStorage": {},
            "sessionStorage": {},
            "settleMs": settle_ms,
            "scriptMs": settle_ms,
        });
        let scripts: Vec<serde_json::Value> = bundle.iter().map(|(url, body)| serde_json::json!({ "url": url, "body": body })).collect();
        std::fs::write(dir.join("harness.js"), HARNESS).ok()?;
        std::fs::write(dir.join("spec.json"), spec.to_string()).ok()?;
        std::fs::write(dir.join("scripts.json"), serde_json::Value::Array(scripts).to_string()).ok()?;
        let out = Command::new(program)
            .arg(dir.join("harness.js"))
            .arg(dir.join("spec.json"))
            .arg(dir.join("scripts.json"))
            .current_dir(&dir)
            .output()
            .ok()?;
        let said: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
        let asked_path = asked.url.path();
        let made = said.get("requests")?.as_array()?.iter().find(|r| {
            let url = r.get("url").and_then(|u| u.as_str()).unwrap_or_default();
            let path = |u: &str| url::Url::parse(u).map(|x| x.path().to_string()).unwrap_or_else(|_| u.split('?').next().unwrap_or_default().to_string());
            let method = r.get("method").and_then(|m| m.as_str()).unwrap_or_default();
            path(url) == asked_path && method.eq_ignore_ascii_case(&asked.method)
        })?;
        let raw = made.get("url").and_then(|u| u.as_str()).unwrap_or_default();
        // A call the page made with an address of its own (`/api/search`) belongs to the page's origin.
        let url = url::Url::parse(raw).ok().or_else(|| url::Url::parse(page_url).ok().and_then(|base| base.join(raw).ok()))?;
        let headers = made.get("headers")?.as_object()?;
        Some(Signed {
            url: url.to_string(),
            headers: headers.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string())).collect(),
            body: made.get("body").and_then(|b| b.as_str()).map(|b| b.as_bytes().to_vec()),
            by: crate::rung::Rung::Bundle,
        })
    })();
    let _ = std::fs::remove_dir_all(&dir);
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(method: &str, url: &str, body: Option<&str>) -> Request {
        Request { method: method.into(), url: url.parse().unwrap(), exchange: 0, headers: vec![], body: body.map(|b| b.as_bytes().to_vec()) }
    }

    /// A page whose own code asks for what it was asked (its query in the URL), signs that call, and sends it: the
    /// sandbox reads the signed call back. Nothing here knows the site — this is the page's scripts and its URL.
    #[test]
    fn a_bundles_own_signed_call_is_read_back() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (function () {
                var q = new URLSearchParams(location.search).get('q') || '';
                var body = JSON.stringify({ q: q });
                var sig = 'sig-' + btoa(body) + '-7';
                fetch('/api/search', { method: 'POST', headers: { 'content-type': 'application/json', 'x-sig': sig }, body: body });
            })();
        "#.into())];
        let asked = request("POST", "https://shop.example/api/search", Some(r#"{"q":"kettle"}"#));
        let signed = sign_with(Some("node"), 200, &bundle, "https://shop.example/search?q=kettle", &asked, "").expect("the page's signed call");
        assert_eq!(signed.url, "https://shop.example/api/search");
        assert_eq!(signed.body.as_deref(), Some(&b"{\"q\":\"kettle\"}".to_vec()[..]));
        let sig = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-sig")).map(|(_, v)| v.as_str());
        assert_eq!(sig, Some("sig-eyJxIjoia2V0dGxlIn0=-7"), "{:?}", signed.headers);
        assert!(signed.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v == "application/json"));
    }

    /// A page that makes no call at the path asked for answers nothing: the call then goes to the browser, as it
    /// always has.
    #[test]
    fn a_page_that_makes_no_call_at_the_path_answers_nothing() {
        if !available() {
            eprintln!("no signing runtime: skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            fetch('/api/elsewhere', { method: 'POST', headers: { 'x-sig': 'other' }, body: '{}' });
        "#.into())];
        let asked = request("POST", "https://shop.example/api/search", Some(r#"{"q":"kettle"}"#));
        assert!(sign_with(Some("node"), 200, &bundle, "https://shop.example/search?q=kettle", &asked, "").is_none());
    }

    /// No runtime, no answer: the bridge says so rather than guessing, and the step keeps going to the browser.
    #[test]
    fn no_runtime_answers_nothing() {
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), "fetch('/api/search')".into())];
        let asked = request("GET", "https://shop.example/api/search", None);
        assert!(sign_with(None, 100, &bundle, "https://shop.example/", &asked, "").is_none());
        assert!(sign_with(Some("/nonexistent/signing-program"), 100, &bundle, "https://shop.example/", &asked, "").is_none());
    }
}
