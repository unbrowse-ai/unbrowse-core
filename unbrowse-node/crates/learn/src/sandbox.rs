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

use std::collections::HashMap;
use std::process::Command;

use crate::replay::Request;

/// What the page had in front of it when it signed: the two storages, carried on the session ([`crate::mint`] reads
/// them at mint time). A bundle that keeps its signing key or a nonce there reads it here, where it is put back.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Storage {
    #[serde(default)]
    pub local: HashMap<String, String>,
    #[serde(default)]
    pub session: HashMap<String, String>,
}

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
const F = spec.fingerprint || {};
const store = (seed) => {
  const m = new Map(Object.entries(seed || {}));
  return { getItem: (k) => (m.has(k) ? m.get(k) : null), setItem: (k, v) => void m.set(k, text(v)), removeItem: (k) => void m.delete(k), clear: () => m.clear(), key: (i) => Array.from(m.keys())[i] ?? null, get length() { return m.size; } };
};
const loc = (u) => { const x = new URL(u); return { href: x.href, origin: x.origin, protocol: x.protocol, host: x.host, hostname: x.hostname, port: x.port, pathname: x.pathname, search: x.search, hash: x.hash, toString() { return x.href; } }; };
const noop = () => {};
// The page's own cookie jar: what it was sent, and whatever it writes back (a nonce a bundle keeps there).
const jar = new Map();
String(spec.cookies || '').split(';').forEach((p) => { const i = p.indexOf('='); if (i > 0) jar.set(p.slice(0, i).trim(), p.slice(i + 1).trim()); });
const cookieOf = (d) => ({
  get cookie() { return Array.from(jar.entries()).map(([k, v]) => k + '=' + v).join('; '); },
  set cookie(v) { const s = String(v).split(';')[0]; const i = s.indexOf('='); if (i > 0) jar.set(s.slice(0, i).trim(), s.slice(i + 1).trim()); },
});
const nudge = (d) => Object.defineProperty(d, 'cookie', { configurable: true, get: () => cookieOf(d).cookie, set: (v) => { cookieOf(d).cookie = v; } });
// The page as the walk saw it: enough of a DOM for a bundle that reads a `<meta>` token, a config `<script>`, or an
// input's value to find what the page had. Tags and attributes only; nothing renders. A selector names a tag, an id,
// or an attribute — the shapes a page's own signing code uses to fetch what it signs with.
const tags = [];
const parseTags = (src) => {
  let i = 0;
  const lower = src.toLowerCase();
  while (i < src.length) {
    const at = src.indexOf('<', i);
    if (at < 0) break;
    if (src.startsWith('<!--', at)) { const e = src.indexOf('-->', at); i = e < 0 ? src.length : e + 3; continue; }
    const c = src[at + 1] || '';
    if (c === '!' || c === '?' || c === '/') { const e = src.indexOf('>', at); i = e < 0 ? src.length : e + 1; continue; }
    const e = src.indexOf('>', at);
    if (e < 0) break;
    const inner = src.slice(at + 1, e);
    const m = inner.match(/^([a-zA-Z][-a-zA-Z0-9]*)/);
    if (!m) { i = e + 1; continue; }
    const tag = m[1].toLowerCase();
    const attrs = {};
    const re = /([a-zA-Z_:][-a-zA-Z0-9_:.]*)\s*=\s*("([^"]*)"|'([^']*)'|([^\s"'>]+))/g;
    let a;
    while ((a = re.exec(inner))) attrs[a[1].toLowerCase()] = a[3] !== undefined ? a[3] : a[4] !== undefined ? a[4] : a[5];
    if (tag === 'script' || tag === 'style') {
      const close = lower.indexOf('</' + tag, e + 1);
      tags.push({ tag, attrs, end: e + 1, close: close < 0 ? src.length : close });
      i = close < 0 ? src.length : close;
      continue;
    }
    tags.push({ tag, attrs, end: e + 1, close: -1 });
    i = e + 1;
  }
};
parseTags(spec.html || '');
const matches = (el, sel) => {
  sel = String(sel || '').trim();
  let m = sel.match(/^([a-zA-Z][-a-zA-Z0-9]*)$/);
  if (m) return el.tag === m[1].toLowerCase();
  m = sel.match(/^#([\w-]+)$/);
  if (m) return el.attrs.id === m[1];
  m = sel.match(/^(?:([a-zA-Z][-a-zA-Z0-9]*))?\[([\w:-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\]\s]*))\]$/);
  if (!m) return false;
  const want = m[3] !== undefined ? m[3] : m[4] !== undefined ? m[4] : m[5];
  return (!m[1] || el.tag === m[1].toLowerCase()) && el.attrs[m[2].toLowerCase()] === want;
};
const elementOf = (el) => {
  const src = spec.html || '';
  const out = { tagName: el.tag.toUpperCase(), id: el.attrs.id || '', attributes: el.attrs, getAttribute: (k) => (String(k).toLowerCase() in el.attrs ? el.attrs[String(k).toLowerCase()] : null), hasAttribute: (k) => String(k).toLowerCase() in el.attrs };
  for (const k of Object.keys(el.attrs)) out[k] = el.attrs[k];
  if ('value' in el.attrs) out.value = el.attrs.value;
  if ('content' in el.attrs) out.content = el.attrs.content;
  const close = el.close < 0 ? src.toLowerCase().indexOf('</' + el.tag, el.end) : el.close;
  out.textContent = close < 0 ? '' : src.slice(el.end, close).replace(/<[^>]*>/g, '');
  out.innerText = out.textContent;
  out.innerHTML = close < 0 ? '' : src.slice(el.end, close);
  return out;
};
const q = (sel) => { const el = tags.find((t) => matches(t, sel)); return el ? elementOf(el) : null; };
const qa = (sel) => tags.filter((t) => matches(t, sel)).map(elementOf);
const el = () => ({ style: {}, dataset: {}, setAttribute: noop, getAttribute: () => null, appendChild: noop, removeChild: noop, addEventListener: noop, removeEventListener: noop, querySelector: (s) => q(s), querySelectorAll: (s) => qa(s), insertBefore: noop, contains: () => false, getBoundingClientRect: () => ({ top: 0, left: 0, width: 0, height: 0, bottom: 0, right: 0 }) });
// A canvas is what the page's own code saw it draw: its output is the strings the walk's probe recorded, and a WebGL
// parameter answers what the browser answered. A producer that hashes the drawing gets the browser's hash back.
const webglOf = () => ({
  getParameter: (n) => (F.webgl && F.webgl[String(n)] !== undefined ? F.webgl[String(n)] : null),
  getExtension: () => null,
  getSupportedExtensions: () => [],
  getShaderPrecisionFormat: () => ({ precision: 23, rangeMin: 127, rangeMax: 127 }),
});
const ctx2d = () => ({
  fillRect: noop, fillText: noop, strokeText: noop, clearRect: noop, beginPath: noop, moveTo: noop, lineTo: noop, stroke: noop, fill: noop, arc: noop,
  measureText: (t) => ({ width: text(t).length * 7 }),
  getImageData: () => ({ data: new Uint8ClampedArray(F.pixels || []), width: (F.pixelsAt && F.pixelsAt[0]) || 0, height: (F.pixelsAt && F.pixelsAt[1]) || 0 }),
  createImageData: (w, h) => ({ data: new Uint8ClampedArray(w * h * 4), width: w, height: h }),
});
const canvasEl = () => {
  const c = el();
  c.width = 300; c.height = 150;
  c.getContext = (k) => (String(k).toLowerCase().indexOf('webgl') === 0 ? webglOf() : ctx2d());
  c.toDataURL = () => (F.canvas && F.canvas[0]) || 'data:,';
  c.toBlob = (f) => { try { f(null); } catch (_) {} };
  return c;
};
const create = (tag) => (String(tag).toLowerCase() === 'canvas' ? canvasEl() : el());
const g = {
  console: { log: noop, warn: noop, error: noop, info: noop, debug: noop },
  require, Buffer,
  setTimeout: (f, ms) => setTimeout(f, Math.min(Number(ms) || 0, spec.settleMs)), clearTimeout, setInterval: () => 0, clearInterval: noop, queueMicrotask,
  URL, URLSearchParams, TextEncoder, TextDecoder, atob, btoa, Buffer, process: { env: {}, nextTick: (f) => setTimeout(f, 0) },
  crypto: { getRandomValues: (a) => require('crypto').webcrypto.getRandomValues(a), randomUUID: () => require('crypto').randomUUID(), subtle: require('crypto').webcrypto.subtle },
  performance: { now: () => Date.now(), timeOrigin: Date.now() },
  location: loc(spec.pageUrl), document: { title: '', referrer: '', readyState: 'complete', location: loc(spec.pageUrl), createElement: create, createTextNode: () => ({}), head: el(), body: el(), documentElement: el(), addEventListener: noop, removeEventListener: noop, querySelector: q, querySelectorAll: qa, getElementById: (id) => q('#' + id), getElementsByTagName: (t) => qa(t), getElementsByName: (n) => qa('[name="' + n + '"]'), writes: [] },
  navigator: { userAgent: F.ua || spec.userAgent || 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36', language: F.lang || 'en-SG', languages: F.langs || ['en-SG', 'en'], platform: F.platform || 'MacIntel', vendor: F.vendor || 'Google Inc.', webdriver: false, cookieEnabled: true, hardwareConcurrency: F.cores || 8, maxTouchPoints: F.touch || 0, plugins: [], mimeTypes: [], connection: { effectiveType: '4g', rtt: 50, downlink: 10 } },
  screen: { width: (F.screen && F.screen.width) || 1920, height: (F.screen && F.screen.height) || 1080, availWidth: (F.screen && F.screen.availWidth) || 1920, availHeight: (F.screen && F.screen.availHeight) || 1055, colorDepth: (F.screen && F.screen.colorDepth) || 24, pixelDepth: (F.screen && F.screen.pixelDepth) || 24 },
  innerWidth: 1280, innerHeight: 720, outerWidth: 1280, outerHeight: 800, devicePixelRatio: F.dpr || 2, screenX: 0, screenY: 0,
  chrome: { runtime: {}, loadTimes: noop, csi: noop, app: { isInstalled: false } },
  history: { length: 1, state: null, pushState: noop, replaceState: noop, back: noop, forward: noop, go: noop },
  localStorage: store(spec.localStorage), sessionStorage: store(spec.sessionStorage),
  fetch: async (input, init) => { record(typeof input === 'object' && input && input.url ? input.url : input, init || (typeof input === 'object' ? { method: input.method, headers: input.headers, body: null } : {})); return response(); },
  XMLHttpRequest: XHR,
  addEventListener: noop, removeEventListener: noop, dispatchEvent: () => true,
  requestAnimationFrame: (f) => setTimeout(() => f(Date.now()), 16), cancelAnimationFrame: noop,
  matchMedia: () => ({ matches: false, addListener: noop, removeListener: noop, addEventListener: noop, removeEventListener: noop }),
};
g.window = g; g.self = g; g.globalThis = g; g.top = g; g.parent = g; g.frames = g; g.document.defaultView = g;
nudge(g.document);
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
}

/// The request the page's scripts make when booted at `page_url`, read as the answer to `asked`: the call at the same
/// method and path. Its body is the page's own (a signature is bound to it, and the page's ids are in it), so the
/// whole request travels back, not just its headers. None when the runtime is missing or no such call is made.
/// `storage` is what the page had in front of it when it signed (its `localStorage` and `sessionStorage`, carried on
/// the session): a bundle that keeps its key or a nonce there reads it back here.
#[allow(clippy::too_many_arguments)]
pub fn sign(bundle: &Bundle, page_url: &str, asked: &Request, cookies: &str, storage: &Storage, html: &str, fingerprint: &serde_json::Value) -> Option<Signed> {
    sign_with(runtime().as_deref(), SETTLE_MS, bundle, page_url, asked, cookies, storage, html, fingerprint)
}

/// The same, in a named runtime with the page's scripts given `settle_ms` to boot: the seam tests use it directly so
/// no test has to change the process's environment under another.
#[allow(clippy::too_many_arguments)]
pub fn sign_with(program: Option<&str>, settle_ms: u64, bundle: &Bundle, page_url: &str, asked: &Request, cookies: &str, storage: &Storage, html: &str, fingerprint: &serde_json::Value) -> Option<Signed> {
    let program = program?;
    static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("unbrowse-sign-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let written = (|| -> Option<Signed> {
        let spec = serde_json::json!({
            "pageUrl": page_url,
            "cookies": cookies,
            "localStorage": storage.local,
            "sessionStorage": storage.session,
            "html": html,
            "fingerprint": fingerprint,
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
        let signed = sign_with(Some("node"), 200, &bundle, "https://shop.example/search?q=kettle", &asked, "", &Storage::default(), "", &serde_json::Value::Null).expect("the page's signed call");
        assert_eq!(signed.url, "https://shop.example/api/search");
        assert_eq!(signed.body.as_deref(), Some(&b"{\"q\":\"kettle\"}".to_vec()[..]));
        let sig = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-sig")).map(|(_, v)| v.as_str());
        assert_eq!(sig, Some("sig-eyJxIjoia2V0dGxlIn0=-7"), "{:?}", signed.headers);
        assert!(signed.headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v == "application/json"));
    }

    /// A bundle that reads what the page had in front of it — a key in `localStorage`, a nonce in the cookie — signs
    /// with them: the bridge puts the session's storage and the jar back before the page's code runs, because a
    /// signature over state the page never saw is a signature for another page.
    #[test]
    fn the_pages_own_storage_and_cookies_are_in_front_of_it_when_it_signs() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (function () {
                var key = localStorage.getItem('sign_key') || 'missing';
                var nonce = (document.cookie.split('; ').find(function (c) { return c.indexOf('nid=') === 0; }) || 'nid=none').slice(4);
                document.cookie = 'seen=1';
                fetch('/api/search', { method: 'POST', headers: { 'x-sig': key + ':' + nonce + ':' + document.cookie.indexOf('seen=1') }, body: '{}' });
            })();
        "#.into())];
        let storage = Storage { local: [("sign_key".to_string(), "k-9".to_string())].into(), session: Default::default() };
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let signed = sign_with(Some("node"), 200, &bundle, "https://shop.example/search", &asked, "sid=1; nid=n-7", &storage, "", &serde_json::Value::Null).expect("the page's signed call");
        let sig = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-sig")).map(|(_, v)| v.as_str()).unwrap_or_default();
        // The key and the nonce are what the page had in front of it; the last part says the page wrote a cookie of
        // its own and could read it back (an offset into the jar, never -1).
        let at = sig.strip_prefix("k-9:n-7:").unwrap_or_else(|| panic!("{sig}: {:?}", signed.headers));
        assert!(at.parse::<i64>().is_ok_and(|i| i >= 0), "the page's own cookie is writable: {sig}");
    }

    /// A bundle that reads the page itself (a `<meta>` token, a config `<script>` the page carried) signs with what it
    /// finds: the bridge gives the page's scripts the page the walk saw, not an empty document.
    #[test]
    fn the_page_the_walk_saw_is_in_front_of_the_scripts_when_they_sign() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (function () {
                var meta = document.querySelector('meta[name="csrf-token"]');
                var cfg = document.getElementById('cfg');
                var token = meta ? meta.content : 'none';
                var build = cfg ? JSON.parse(cfg.textContent).build : 'none';
                fetch('/api/search', { method: 'POST', headers: { 'x-token': token, 'x-build': build }, body: '{}' });
            })();
        "#.into())];
        let html = r#"<html><head><meta name="csrf-token" content="m-1"></head><body><script id="cfg" type="application/json">{"build":"b-2"}</script></body></html>"#;
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let signed = sign_with(Some("node"), 200, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), html, &serde_json::Value::Null).expect("the page's signed call");
        let got = |name: &str| signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str());
        assert_eq!(got("x-token"), Some("m-1"));
        assert_eq!(got("x-build"), Some("b-2"));
    }


    /// The page's own code reported the browser: a producer that hashes a canvas drawing, reads a WebGL parameter or
    /// asks the screen and navigator gets the walk's browser back, not a generic shim's, so the token it signs is
    /// consistent with the client that presents it.
    #[test]
    fn the_browser_the_page_saw_is_in_front_of_its_scripts() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (function () {
                var c = document.createElement('canvas'); var u = c.toDataURL();
                var gl = c.getContext('webgl'); var vendor = gl.getParameter(37445) || '';
                fetch('/api/search', { method: 'POST', headers: { 'x-fp': u + '|' + vendor + '|' + screen.width + '|' + navigator.hardwareConcurrency }, body: '{}' });
            })();
        "#.into())];
        let fp = serde_json::json!({
            "canvas": ["data:image/png;base64,AAAA"],
            "webgl": {"37445": "Apple GPU"},
            "screen": {"width": 1440, "height": 900},
            "cores": 10
        });
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let signed = sign_with(Some("node"), 200, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &fp).expect("the page's signed call");
        let sig = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-fp")).map(|(_, v)| v.as_str()).unwrap_or_default();
        assert_eq!(sig, "data:image/png;base64,AAAA|Apple GPU|1440|10", "{:?}", signed.headers);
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
        assert!(sign_with(Some("node"), 200, &bundle, "https://shop.example/search?q=kettle", &asked, "", &Storage::default(), "", &serde_json::Value::Null).is_none());
    }

    /// No runtime, no answer: the bridge says so rather than guessing, and the step keeps going to the browser.
    #[test]
    fn no_runtime_answers_nothing() {
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), "fetch('/api/search')".into())];
        let asked = request("GET", "https://shop.example/api/search", None);
        assert!(sign_with(None, 100, &bundle, "https://shop.example/", &asked, "", &Storage::default(), "", &serde_json::Value::Null).is_none());
        assert!(sign_with(Some("/nonexistent/signing-program"), 100, &bundle, "https://shop.example/", &asked, "", &Storage::default(), "", &serde_json::Value::Null).is_none());
    }
}
