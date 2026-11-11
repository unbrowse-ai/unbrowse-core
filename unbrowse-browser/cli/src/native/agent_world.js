// Unbrowse fork: the world an agent's script runs in (`agent_world.rs`). An isolated world shares the page's DOM and
// none of its script, so what is installed here is seen only by code that runs here: the page's own code keeps the
// real `document.cookie` and storage, and the site works as it did. Installed before any agent code runs in the world
// (by `Page.addScriptToEvaluateOnNewDocument` for every frame's copy of the world, and again before each script), it:
// - answers `document.cookie` with every value said as `{session}`, names kept, and refuses writes to it;
// - answers `localStorage` and `sessionStorage` with every value said as `{session}`, keys kept, and refuses writes;
// - takes away what can't be answered that way: IndexedDB, the Cache API, the Cookie Store API, the origin's file
//   system, workers and service workers (a worker could read IndexedDB or the caches), and opening a window;
// - refuses every way a script here could hand code to the page's own world, where the real values are: a `script`
//   element, an `on…` handler attribute, a `javascript:` address in any attribute or address property, HTML parsed from
//   a string (`innerHTML` and its kin, `document.write`, `createContextualFragment`, `DOMParser`, `srcdoc`), XSLT,
//   `execCommand` and a `blob:` address of its own making;
// - and hands out a frame's window or document only when that frame's copy of this world has all of the above.
// Every built-in it uses is taken before any agent code can change one, and called through `Reflect.apply` as taken, so
// replacing a prototype's method later reaches nothing here. Nothing is configurable once set.
(() => {
  'use strict';
  const g = globalThis;
  const MARK = 'unbrowseSessionCookie';
  const O = Object, R = Reflect;
  const desc = O.getOwnPropertyDescriptor, define = O.defineProperty, getProto = O.getPrototypeOf;
  const apply = R.apply, ownKeys = R.ownKeys;
  const TE = g.TypeError, Px = g.Proxy;
  const split = g.String.prototype.split, indexOf = g.String.prototype.indexOf, slice = g.String.prototype.slice;
  const toLower = g.String.prototype.toLowerCase, replace = g.String.prototype.replace, startsWith = g.String.prototype.startsWith;
  const join = g.Array.prototype.join, push = g.Array.prototype.push;
  const SAID = '{session}';
  const refuse = (what) => { throw new TE(what + " isn't open to an agent's script: the site's session stays in the page"); };

  const Doc = g.Document && g.Document.prototype;
  if (!Doc) return false;
  const already = desc(Doc, 'cookie');
  if (already && already.get && already.get.name === MARK && already.configurable === false) return true;

  // Each property is made non-configurable, so nothing after this can put the original back.
  const lock = (on, name, d) => { if (on) define(on, name, { ...d, configurable: false }); };
  const getter = (on, name, get) => {
    const was = on && desc(on, name);
    if (!on || !was) return;
    lock(on, name, { get, set: was.set ? function () { refuse(name); } : undefined, enumerable: was.enumerable });
  };
  const method = (on, name, fn) => { if (on && desc(on, name)) lock(on, name, { value: fn, writable: false, enumerable: false }); };
  const none = (on, name) => { if (on && desc(on, name)) lock(on, name, { get: function () { refuse(name); }, set: undefined, enumerable: false }); };

  // document.cookie: names kept, every value said as the session.
  const realCookie = already.get;
  const cookie = {
    [MARK]() {
      const all = apply(split, apply(realCookie, this, []), ['; ']);
      const out = [];
      for (let i = 0; i < all.length; i++) {
        const p = all[i];
        if (p === '') continue;
        const at = apply(indexOf, p, ['=']);
        apply(push, out, [at < 0 ? SAID : apply(slice, p, [0, at]) + '=' + SAID]);
      }
      return apply(join, out, ['; ']);
    },
  }[MARK];
  lock(Doc, 'cookie', { get: cookie, set: function () { refuse('setting document.cookie'); }, enumerable: true });

  // Storage: a stand-in that says every value as the session, keys kept, writes refused.
  const St = g.Storage && g.Storage.prototype;
  const realKey = St && St.key, realLength = St && desc(St, 'length').get, realGetItem = St && St.getItem;
  const keysOf = (s) => {
    const n = apply(realLength, s, []);
    const out = [];
    for (let i = 0; i < n; i++) apply(push, out, [apply(realKey, s, [i])]);
    return out;
  };
  const has = (s, k) => apply(realGetItem, s, [k]) !== null;
  if (St) {
    method(St, 'getItem', function getItem(k) { return has(this, '' + k) ? SAID : null; });
    method(St, 'setItem', function setItem() { refuse('writing storage'); });
    method(St, 'removeItem', function removeItem() { refuse('writing storage'); });
    method(St, 'clear', function clear() { refuse('writing storage'); });
  }
  const standIn = (real) => new Px({}, {
    get(_, k) {
      if (k === 'length') return apply(realLength, real, []);
      if (k === 'getItem') return function getItem(key) { return has(real, '' + key) ? SAID : null; };
      if (k === 'key') return function key(i) { return apply(realKey, real, [i]); };
      if (k === 'setItem' || k === 'removeItem' || k === 'clear') return function () { refuse('writing storage'); };
      return typeof k === 'string' && has(real, k) ? SAID : undefined;
    },
    set() { refuse('writing storage'); },
    defineProperty() { refuse('writing storage'); },
    deleteProperty() { refuse('writing storage'); },
    has(_, k) { return typeof k === 'string' && has(real, k); },
    ownKeys() { return keysOf(real); },
    getOwnPropertyDescriptor(_, k) { return typeof k === 'string' && has(real, k) ? { value: SAID, writable: false, enumerable: true, configurable: true } : undefined; },
    getPrototypeOf() { return null; },
    setPrototypeOf() { return false; },
    preventExtensions() { return false; },
  });
  for (const name of ['localStorage', 'sessionStorage']) {
    const at = desc(g, name) ? g : desc(getProto(g), name) ? getProto(g) : null;
    const real = at && desc(at, name).get;
    if (real) lock(g, name, { get: function () { return standIn(apply(real, g, [])); }, set: undefined, enumerable: true });
  }
  const SE = g.StorageEvent && g.StorageEvent.prototype;
  getter(SE, 'newValue', function () { return SAID; });
  getter(SE, 'oldValue', function () { return SAID; });
  getter(SE, 'storageArea', function () { return null; });

  // What can't be answered as a stand-in is taken away.
  for (const name of ['indexedDB', 'caches', 'cookieStore', 'Worker', 'SharedWorker', 'open', 'opener']) {
    const at = desc(g, name) ? g : desc(getProto(g), name) ? getProto(g) : null;
    if (at) lock(g, name, { get: function () { refuse(name); }, set: undefined, enumerable: false });
  }
  const N = g.Navigator && g.Navigator.prototype;
  none(N, 'serviceWorker');
  none(N, 'storage');
  none(N, 'storageBuckets');

  // No code handed to the page's own world.
  const lower = (s) => apply(toLower, '' + s, []);
  const bare = (s) => apply(replace, lower(s), [/[\u0000- \u007f- ]/g, '']);
  const runsCode = (name, value) => {
    const n = lower(name);
    const local = apply(indexOf, n, [':']) >= 0 ? apply(slice, n, [apply(indexOf, n, [':']) + 1]) : n;
    return apply(startsWith, local, ['on']) || local === 'srcdoc' || apply(startsWith, bare(value), ['javascript:']) || apply(startsWith, bare(value), ['vbscript:']);
  };
  const E = g.Element && g.Element.prototype;
  if (E) {
    const realSet = E.setAttribute, realSetNS = E.setAttributeNS, realToggle = E.toggleAttribute;
    method(E, 'setAttribute', function setAttribute(name, value) {
      if (runsCode(name, value)) refuse('an attribute that runs code');
      return apply(realSet, this, [name, value]);
    });
    method(E, 'setAttributeNS', function setAttributeNS(ns, name, value) {
      if (runsCode(name, value)) refuse('an attribute that runs code');
      return apply(realSetNS, this, [ns, name, value]);
    });
    method(E, 'toggleAttribute', function toggleAttribute(name, force) {
      if (runsCode(name, '')) refuse('an attribute that runs code');
      return apply(realToggle, this, force === undefined ? [name] : [name, force]);
    });
    method(E, 'setAttributeNode', function setAttributeNode() { refuse('setting an attribute node'); });
    method(E, 'setAttributeNodeNS', function setAttributeNodeNS() { refuse('setting an attribute node'); });
    method(E, 'insertAdjacentHTML', function insertAdjacentHTML() { refuse('HTML from a string'); });
    method(E, 'setHTMLUnsafe', function setHTMLUnsafe() { refuse('HTML from a string'); });
    for (const name of ['innerHTML', 'outerHTML']) {
      const was = desc(E, name);
      if (was) lock(E, name, { get: was.get, set: function () { refuse('HTML from a string'); }, enumerable: was.enumerable });
    }
  }
  const SR = g.ShadowRoot && g.ShadowRoot.prototype;
  if (SR) {
    const was = desc(SR, 'innerHTML');
    if (was) lock(SR, 'innerHTML', { get: was.get, set: function () { refuse('HTML from a string'); }, enumerable: was.enumerable });
    method(SR, 'setHTMLUnsafe', function setHTMLUnsafe() { refuse('HTML from a string'); });
  }
  const A = g.Attr && g.Attr.prototype;
  if (A) {
    const realName = desc(A, 'name').get;
    for (const name of ['value']) {
      const was = desc(A, name);
      if (was) lock(A, name, { get: was.get, set: function (v) { if (runsCode(apply(realName, this, []), v)) refuse('an attribute that runs code'); apply(was.set, this, [v]); }, enumerable: was.enumerable });
    }
  }
  const Nd = g.Node && g.Node.prototype;
  if (Nd && A) {
    const realName = desc(A, 'name').get, realType = desc(Nd, 'nodeType').get;
    for (const name of ['nodeValue', 'textContent']) {
      const was = desc(Nd, name);
      if (was) lock(Nd, name, { get: was.get, set: function (v) { if (apply(realType, this, []) === 2 && runsCode(apply(realName, this, []), v)) refuse('an attribute that runs code'); apply(was.set, this, [v]); }, enumerable: was.enumerable });
    }
  }
  const NNM = g.NamedNodeMap && g.NamedNodeMap.prototype;
  method(NNM, 'setNamedItem', function setNamedItem() { refuse('setting an attribute node'); });
  method(NNM, 'setNamedItemNS', function setNamedItemNS() { refuse('setting an attribute node'); });
  const realCreate = Doc.createElement, realCreateNS = Doc.createElementNS;
  const isScript = (name) => { const n = lower(name); const at = apply(indexOf, n, [':']); return (at >= 0 ? apply(slice, n, [at + 1]) : n) === 'script'; };
  method(Doc, 'createElement', function createElement(name, options) {
    if (isScript(name)) refuse('a script element');
    return apply(realCreate, this, options === undefined ? [name] : [name, options]);
  });
  method(Doc, 'createElementNS', function createElementNS(ns, name, options) {
    if (isScript(name)) refuse('a script element');
    return apply(realCreateNS, this, options === undefined ? [ns, name] : [ns, name, options]);
  });
  method(Doc, 'write', function write() { refuse('document.write'); });
  method(Doc, 'writeln', function writeln() { refuse('document.write'); });
  method(Doc, 'execCommand', function execCommand() { refuse('execCommand'); });
  const Dc = g.Document;
  if (Dc && desc(Dc, 'parseHTMLUnsafe')) lock(Dc, 'parseHTMLUnsafe', { value: function parseHTMLUnsafe() { refuse('HTML from a string'); }, writable: false, enumerable: false });
  method(g.Range && g.Range.prototype, 'createContextualFragment', function createContextualFragment() { refuse('HTML from a string'); });
  method(g.DOMParser && g.DOMParser.prototype, 'parseFromString', function parseFromString() { refuse('HTML from a string'); });
  // A `blob:` address the script makes has the page's own origin: a page made of it would run the script's markup in
  // the page's own world.
  if (g.URL && desc(g.URL, 'createObjectURL')) lock(g.URL, 'createObjectURL', { value: function createObjectURL() { refuse('URL.createObjectURL'); }, writable: false, enumerable: false });
  for (const name of ['XSLTProcessor']) {
    if (desc(g, name)) lock(g, name, { get: function () { refuse(name); }, set: undefined, enumerable: false });
  }
  // Address properties that would take a `javascript:` address.
  const urlProps = [
    ['HTMLAnchorElement', 'href'], ['HTMLAreaElement', 'href'], ['HTMLIFrameElement', 'src'], ['HTMLFrameElement', 'src'],
    ['HTMLFormElement', 'action'], ['HTMLButtonElement', 'formAction'], ['HTMLInputElement', 'formAction'],
    ['HTMLObjectElement', 'data'], ['HTMLEmbedElement', 'src'], ['HTMLBaseElement', 'href'], ['HTMLIFrameElement', 'srcdoc'],
  ];
  for (const [type, name] of urlProps) {
    const p = g[type] && g[type].prototype;
    const was = p && desc(p, name);
    if (!was || !was.set) continue;
    lock(p, name, { get: was.get, set: function (v) { if (runsCode(name, v)) refuse('an address that runs code'); apply(was.set, this, [v]); }, enumerable: was.enumerable });
  }

  // A frame's window or document only when that frame's copy of this world has all of the above.
  const ready = (w) => {
    try {
      const d = w && w.Document && desc(w.Document.prototype, 'cookie');
      return !!(d && d.get && d.get.name === MARK && d.configurable === false);
    } catch (_) {
      return false;
    }
  };
  for (const type of ['HTMLIFrameElement', 'HTMLFrameElement', 'HTMLObjectElement', 'HTMLEmbedElement']) {
    const p = g[type] && g[type].prototype;
    if (!p) continue;
    for (const name of ['contentWindow', 'contentDocument']) {
      const was = desc(p, name);
      if (!was || !was.get) continue;
      lock(p, name, {
        get: function () {
          const got = apply(was.get, this, []);
          if (got === null) return null;
          const w = name === 'contentWindow' ? got : got.defaultView;
          return w === null || ready(w) ? got : null;
        },
        set: undefined,
        enumerable: was.enumerable,
      });
    }
    if (desc(p, 'getSVGDocument')) method(p, 'getSVGDocument', function getSVGDocument() { return null; });
  }
  return true;
})()
