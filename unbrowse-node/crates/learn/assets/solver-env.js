// The challenge sandbox's environment: every probe answers with our identity.
// Loaded in Node/V8 before the orchestrate; the network layer captures
// instead of sending.
//
// Verifier: run the orchestrate against this and check the produced blob's
// shape — `$`-separated pairs of 24/22-char base64 segments (the captured
// wire format).
'use strict';

const identity = {
  userAgent: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/155.0.0.0 Safari/537.36',
  platform: 'MacIntel',
  languages: ['en-US', 'en'],
  hardwareConcurrency: 10,
  deviceMemory: 16,
  screen: { width: 2400, height: 1374, availWidth: 2400, availHeight: 1332, colorDepth: 30, pixelDepth: 30 },
  timezoneOffset: 480, // UTC+8 (Singapore), fixed per identity
};

const sent = [];
globalThis.__sent = sent;

// --- the capture layer: the encoder's requests become data, not traffic.
function FakeXHR() {
  this.readyState = 0;
  this.status = 0;
  this.responseText = '';
}
FakeXHR.prototype.open = function (m, u) { this.__m = m; this.__u = String(u); };
FakeXHR.prototype.setRequestHeader = function () {};
FakeXHR.prototype.send = function (body) {
  sent.push({ method: this.__m, url: this.__u, body: typeof body === 'string' ? body : String(body) });
  this.readyState = 4;
  this.status = 200;
  this.responseText = '{}';
  if (this.onreadystatechange) this.onreadystatechange();
  if (this.onload) this.onload();
};
globalThis.XMLHttpRequest = FakeXHR;

// --- the identity layer.
const nav = {
  userAgent: identity.userAgent,
  appVersion: identity.userAgent.slice(8),
  platform: identity.platform,
  languages: Object.freeze(identity.languages.slice()),
  language: identity.languages[0],
  cookieEnabled: true,
  hardwareConcurrency: identity.hardwareConcurrency,
  deviceMemory: identity.deviceMemory,
  maxTouchPoints: 0,
  webdriver: undefined,
  getBattery: () => Promise.resolve({ charging: true, chargingTime: 0, dischargingTime: Infinity, level: 1 }),
  permissions: { query: (d) => Promise.resolve({ state: d && d.name === 'notifications' ? 'default' : 'granted', status: d && d.name === 'notifications' ? 'default' : 'granted' }) },
  plugins: Object.freeze({ length: 5, item: () => ({}), namedItem: () => ({}) }),
  mimeTypes: Object.freeze({ length: 2, item: () => ({}), namedItem: () => ({}) }),
  getGamepads: () => [],
  connection: { effectiveType: '4g', rtt: 50, downlink: 10, saveData: false },
};
globalThis.navigator = nav;

const storage = (() => {
  const m = new Map();
  return {
    getItem: (k) => (m.has(k) ? m.get(k) : null),
    setItem: (k, v) => m.set(k, String(v)),
    removeItem: (k) => m.delete(k),
    clear: () => m.clear(),
    key: (i) => [...m.keys()][i] || null,
    get length() { return m.size; },
  };
})();
globalThis.localStorage = storage;
globalThis.sessionStorage = storage;

const doc = {
  cookie: '',
  referrer: 'https://queue.sistic.com.sg/',
  visibilityState: 'visible',
  hidden: false,
  documentElement: { style: {} },
  createElement: (tag) => makeElement(String(tag)),
  createElementNS: (_ns, tag) => makeElement(String(tag)),
  querySelector: () => null,
  querySelectorAll: () => [],
  addEventListener: () => {},
  removeEventListener: () => {},
};
function makeElement(tag) {
  return {
    tagName: tag.toUpperCase(),
    style: {},
    setAttribute() {},
    getAttribute: () => null,
    appendChild: (c) => c,
    remove: () => {},
    addEventListener: () => {},
    getContext: () => fakeContext(tag),
    toDataURL: () => 'data:image/png;base64,OURSTABLECANVAS',
    getBoundingClientRect: () => ({ x: 0, y: 0, width: 1, height: 1, top: 0, left: 0 }),
  };
}
function fakeContext(tag) {
  if (tag === 'canvas') {
    return {
      measureText: (t) => ({ width: String(t).length * 7.2 }),
      getImageData: (_x, _y, w, h) => ({ width: w, height: h, data: new Uint8ClampedArray(w * h * 4) }),
      fillText: () => {}, fillRect: () => {}, toDataURL: () => 'data:image/png;base64,OURSTABLECANVAS',
    };
  }
  return { fillStyle: '', fillRect: () => {}, readPixels: () => {}, getParameter: (p) => (p === 0x9245 ? 'Google Inc. (Apple)' : p === 0x9246 ? 'ANGLE (Apple, ANGLE Metal Renderer: Apple M5, Unspecified Version)' : 'stable'), getExtension: () => ({}) };
}
globalThis.document = doc;

// --- WebRTC: the SDP the live frame held.
globalThis.RTCPeerConnection = function () {
  this.localDescription = null;
  this.onicecandidate = null;
  this.createDataChannel = () => ({});
  this.createOffer = () => Promise.resolve({ type: 'offer', sdp: 'v=0\r\no=- 4155595161875218876 2 IN IP4 127.0.0.1\r\ns=-\r\nt=0 0\r\n' });
  this.setLocalDescription = () => Promise.resolve();
  this.addEventListener = () => {};
  this.close = () => {};
};

// --- timing/crypto, stable per identity.
const t0 = Date.now();
globalThis.performance = Object.assign(globalThis.performance || {}, {
  now: () => Date.now() - t0,
  timeOrigin: t0,
  getEntriesByType: () => [],
});
globalThis.PerformanceObserver = class { observe() {} disconnect() {} };
globalThis.crypto = globalThis.crypto || {
  getRandomValues: (a) => { for (let i = 0; i < a.length; i++) a[i] = (i * 1103515245 + 12345) & 0xff; return a; },
  randomUUID: () => '00000000-0000-4000-8000-000000000000',
};

globalThis.window = globalThis;
globalThis.self = globalThis;
globalThis.top = globalThis;
globalThis.parent = globalThis;
globalThis.origin = 'https://queue.sistic.com.sg';
globalThis.isSecureContext = true;
globalThis.Worker = class { postMessage() {} terminate() {} addEventListener() {} };

module.exports = { identity, sent };
