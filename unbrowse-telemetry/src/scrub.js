// A report's text as it may go public: the same rules as the node's `report::scrub`
// (unbrowse-node/app/src/report.rs), step for step. Both sides' tests read the scrub examples in ../schema.json
// `reports.scrub_examples`, so the two can't drift.
//
// 1. Characters that hide or reorder text (zero-width, bidi controls, BOM) go.
// 2. What is encoded is decoded, so it is judged as it reads: `\/`, `\uXXXX`, `&#NN;`, and percent-encoding.
// 3. A run of 9 digits or more is a number (a card, a phone, an id), even split by spaces, `-`, `.` or brackets.
// 4. Each word (text between spaces, quotes, brackets and `,;|`) loses its query or fragment, then is judged: a vault
//    reference, an address, a URL (scheme, host and path), a host, or pieces split at `/ : & = ?`, each classified,
//    and the value after a key whose name says it's secret (`password=`, `"api_key": "…"`) masked.
//
// The loops below keep the node's shape on purpose: a change to one is made to both.

/** What a scrub masked, by kind (`{ email: 1, query: 2 }`): the node's scrub counts it to say what it took out. The
 *  relay passes none (its pass is the second) and every function here makes its own when none is passed.
 *  @typedef {Record<string, number>} Tally */
/** What a word ends on: `key` (a secret key's name), `value` (a secret key and its `=` or `:`), or null.
 *  @typedef {"key" | "value" | null} WordEnd */

const SEPARATORS = new Set([..."\"'<>()[]{},;`|"]);
const PIECE_DELIMS = new Set([..."/:&=?|"]);
const TOKEN_CHARS = /^[A-Za-z0-9_\-+.~%]+$/;
// Rust's `char::is_whitespace`: JavaScript's \s and U+0085 (U+FEFF, which \s holds, is gone before this is asked).
const isSpace = (/** @type {string} */ c) => /\s/u.test(c) || c === "\u0085";
const isDigit = (/** @type {string} */ c) => c >= "0" && c <= "9";
const isAlnum = (/** @type {string} */ c) => /^[A-Za-z0-9]$/.test(c);
const isHex = (/** @type {string} */ c) => /^[0-9A-Fa-f]$/.test(c);
const isWordChar = (/** @type {string} */ c) => isAlnum(c) || c === "_";

/** Zero-width characters, bidi controls and the byte-order mark: they hide or reorder text.
 *  @param {number} cp */
function isInvisible(cp) {
  return (cp >= 0x200b && cp <= 0x200f) || (cp >= 0x202a && cp <= 0x202e) || (cp >= 0x2066 && cp <= 0x2069) || cp === 0xfeff;
}

/** @param {string} text */
function stripInvisible(text) {
  return Array.from(text)
    .filter((c) => !isInvisible(/** @type {number} */ (c.codePointAt(0))))
    .join("");
}

/** @param {number} cp */
function isValidCodePoint(cp) {
  return cp > 0 && cp <= 0x10ffff && !(cp >= 0xd800 && cp <= 0xdfff);
}

/** One pass of decoding: `\/`, `\uXXXX`, `&#NN;` / `&#xHH;`, then runs of `%XX` that make UTF-8.
 *  @param {string} t */
function decodeOnce(t) {
  t = t.replace(/\\\//g, "/");
  t = t.replace(/\\u([0-9A-Fa-f]{4})/g, (m, h) => {
    const cp = parseInt(h, 16);
    return isValidCodePoint(cp) ? String.fromCodePoint(cp) : m;
  });
  t = t.replace(/&#(?:([0-9]{1,7})|[xX]([0-9A-Fa-f]{1,6}));/g, (m, d, h) => {
    const cp = d !== undefined ? parseInt(d, 10) : parseInt(h, 16);
    return isValidCodePoint(cp) ? String.fromCodePoint(cp) : m;
  });
  t = t.replace(/(?:%[0-9A-Fa-f]{2})+/g, (m) => {
    const bytes = new Uint8Array(m.length / 3);
    for (let i = 0; i < bytes.length; i++) bytes[i] = parseInt(m.slice(i * 3 + 1, i * 3 + 3), 16);
    try {
      return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
    } catch {
      return m;
    }
  });
  return t;
}

/** Steps 1 and 2: text with nothing hidden and nothing encoded: invisible characters out, then decoded until it stops
 *  changing (at most three times), and anything the decoding revealed out again.
 *  @param {string} text */
function reveal(text) {
  let t = stripInvisible(text);
  for (let i = 0; i < 3; i++) {
    const next = decodeOnce(t);
    if (next === t) break;
    t = next;
  }
  return stripInvisible(t);
}

/** @param {Tally} tally @param {string} kind */
function countMask(tally, kind) {
  tally[kind] = (tally[kind] || 0) + 1;
}

/** @param {string} s */
function isIpv4(s) {
  const bare = s.replace(/:[0-9]+$/, "");
  const parts = bare.split(".");
  return parts.length === 4 && parts.every((p) => /^[0-9]{1,3}$/.test(p));
}

/** An IPv6 address: groups of 1 to 4 hex digits split by `:`, eight of them, or fewer with one `::`.
 *  @param {string} s */
function isIpv6(s) {
  const halves = s.split("::");
  if (halves.length > 2) return false;
  const groups = (/** @type {string} */ h) => (h === "" ? [] : h.split(":"));
  const all = halves.flatMap(groups);
  if (!all.every((g) => g.length >= 1 && g.length <= 4 && Array.from(g).every(isHex))) return false;
  return halves.length === 2 ? all.length < 8 : all.length === 8;
}

const SEP_IN_NUMBER = new Set([..." -()."]);

/** Step 3: every run of 9 digits or more (a card, phone or national id, written with spaces, dashes, dots or
 *  brackets between its groups) as `[number]`. A run that starts or ends inside a word, or right after a `/`, is the
 *  word's, and an IPv4 address is judged as one.
 *  @param {string} text @param {Tally} tally */
function maskDigitRuns(text, tally) {
  const c = Array.from(text);
  let out = "";
  let i = 0;
  while (i < c.length) {
    const prev = i > 0 ? c[i - 1] : "";
    const prev2 = i > 1 ? c[i - 2] : "";
    // A run is the word's when it follows a word character or a `/`, or a separator (not a space) glued to a word.
    const inWord = isWordChar(prev) || prev === "/";
    const gluedToWord = SEP_IN_NUMBER.has(prev) && prev !== " " && isWordChar(prev2);
    const starts = isDigit(c[i]) && !inWord && !gluedToWord;
    if (!starts) {
      out += c[i];
      i += 1;
      continue;
    }
    let k = i;
    let digits = 0;
    let end = i;
    for (;;) {
      while (k < c.length && isDigit(c[k])) {
        k += 1;
        digits += 1;
      }
      end = k;
      let s = k;
      while (s < c.length && s - k < 3 && SEP_IN_NUMBER.has(c[s])) s += 1;
      if (s > k && s < c.length && isDigit(c[s])) {
        k = s;
        continue;
      }
      break;
    }
    const run = c.slice(i, end).join("");
    const next = end < c.length ? c[end] : "";
    if (digits >= 9 && !isWordChar(next) && !isIpv4(run)) {
      out += "[number]";
      countMask(tally, "number");
    } else {
      out += run;
    }
    i = end;
  }
  return out;
}

/**
 * What a piece of text is, when it is something a report must not carry: `vault` (a vault reference), `email`, `ip`,
 * `number` (9 digits or more in text, 4 or more in a path), `hex` (16 hex digits or more, or 0x and 8), `token` (24
 * characters or more mixing letters and digits, or 12 or more mixing upper and lower case and digits). Null otherwise.
 * @param {string} s @param {boolean} [inPath]
 * @returns {string | null}
 */
function classify(s, inPath = false) {
  if (!s) return null;
  if (s.toLowerCase().includes("vault:")) return "vault";
  const at = s.lastIndexOf("@");
  if (at >= 0 && /\.[A-Za-z]{2,}/.test(s.slice(at + 1))) return "email";
  if (isIpv4(s)) return "ip";
  if (/^[0-9]+$/.test(s) && s.length >= (inPath ? 4 : 9)) return "number";
  const prefixed = /^0[xX]/.test(s);
  const h = prefixed ? s.slice(2) : s;
  if (h.length >= (prefixed ? 8 : 16) && /^[0-9A-Fa-f]+$/.test(h) && /[0-9]/.test(h)) return "hex";
  if (TOKEN_CHARS.test(s)) {
    const letter = /[A-Za-z]/.test(s);
    const digit = /[0-9]/.test(s);
    if (s.length >= 24 && letter && digit) return "token";
    if (s.length >= 12 && /[A-Z]/.test(s) && /[a-z]/.test(s) && digit) return "token";
  }
  return null;
}

// A key names a secret (or a person) when a word of its name says so: part of it (`access_token`, `x-api-key`,
// `jsessionid`), or the whole of one of its words (`code`, `pin`, `sig`). Stated as a rule of names, never of sites.
const SECRET_IN_NAME = ["token", "secret", "passw", "session", "sessid", "apikey", "auth", "cookie", "signature", "credential", "csrf", "xsrf", "bearer", "private"];
const SECRET_NAME_WORDS = ["key", "code", "pwd", "pass", "sig", "sid", "otp", "jwt", "pin", "ssn", "email", "phone", "nonce", "ticket"];

/** Whether a key's name says its value is a secret or a person's.
 *  @param {string} name */
function isSecretKey(name) {
  const k = name.replace(/^-+/, "");
  if (!k || k.length > 40 || !/^[A-Za-z0-9_.-]+$/.test(k)) return false;
  const lower = k.toLowerCase();
  if (SECRET_IN_NAME.some((w) => lower.includes(w))) return true;
  const words = k.split(/[-_.]/).flatMap((p) => p.replace(/([a-z0-9])([A-Z])/g, "$1 $2").split(" ")).map((w) => w.toLowerCase());
  return words.some((w) => SECRET_NAME_WORDS.includes(w));
}

/** A value no key makes secret: a number of three digits or fewer (a status, a count), true, false or null.
 *  @param {string} v */
function isPlainValue(v) {
  return /^[0-9]{1,3}$/.test(v) || ["true", "false", "null"].includes(v.toLowerCase());
}

/** A host as a report keeps it, read from the name alone: an address is `[ip]`; a single name, or a host on a port
 *  other than the web's (80, 443), is a machine's, `[internal]`; and the labels left of the site's own name (the
 *  last two, or three under a short second level such as co.uk) are `*`, since a company's or a person's name is
 *  what goes there. Masks are kept. `withPort`: whether a trailing `:digits` is read as a port (false when the caller
 *  has split the host from what follows it already).
 *  @param {string} host @param {Tally} [tally] @param {boolean} [withPort] */
export function maskHost(host, tally = {}, withPort = true) {
  let h = host.toLowerCase().replace(/\.$/, "");
  if (!h) return h;
  if (/^\[[a-z]+\]$/.test(h)) return h;
  if (h.startsWith("[")) {
    countMask(tally, "ip");
    return "[ip]";
  }
  let port = "";
  const m = withPort ? /^(.*):([0-9]+)$/.exec(h) : null;
  if (m) {
    h = m[1];
    port = m[2];
  }
  if (isIpv4(h) || isIpv6(h)) {
    countMask(tally, "ip");
    return "[ip]";
  }
  const labels = h.split(".");
  if (labels.length === 1 || labels.some((l) => !l) || (port && port !== "80" && port !== "443")) {
    countMask(tally, "internal");
    return "[internal]";
  }
  const keep = labels.length >= 3 && labels[labels.length - 2].length <= 3 ? 3 : 2;
  if (labels.length > keep) {
    if (labels[0] !== "*" || labels.length > keep + 1) countMask(tally, "subdomain");
    return `*.${labels.slice(-keep).join(".")}`;
  }
  return h;
}

/** A word's query and fragment: cut from the first `?` or `#` that follows something path- or host-like, or that
 *  starts something holding `=`.
 *  @param {string} core @param {Tally} tally */
function dropQuery(core, tally) {
  const c = Array.from(core);
  for (let i = 0; i < c.length; i++) {
    if (c[i] !== "?" && c[i] !== "#") continue;
    const before = c.slice(0, i).join("");
    const after = c.slice(i + 1).join("");
    if (before && after && (before.includes("/") || before.includes(".") || after.includes("="))) {
      countMask(tally, "query");
      return before;
    }
  }
  return core;
}

/** Pieces of a word, split at `/ : & = ? |`, each classified, the value after a secret key masked. Returns the text
 *  and what the word ends on.
 *  @param {string} core @param {Tally} tally @param {boolean} inPath
 *  @returns {[string, WordEnd]} */
function scrubPieces(core, tally, inPath) {
  const pieces = [""];
  /** @type {string[]} */
  const delims = [];
  for (const ch of core) {
    if (PIECE_DELIMS.has(ch)) {
      delims.push(ch);
      pieces.push("");
    } else pieces[pieces.length - 1] += ch;
  }
  const mask = (/** @type {string} */ k) => (inPath ? `{${k}}` : `[${k}]`);
  let out = "";
  /** @type {WordEnd} */
  let ends = null;
  let k = 0;
  while (k < pieces.length) {
    const p = pieces[k];
    const kind = classify(p, inPath);
    if (kind) countMask(tally, kind);
    out += kind ? mask(kind) : p;
    if (k === pieces.length - 1) {
      if (!kind && isSecretKey(p)) ends = "key";
      break;
    }
    const d = delims[k];
    out += d;
    if (!kind && isSecretKey(p) && (d === "=" || d === ":")) {
      let m = k + 1;
      let value = pieces[m];
      while (m < delims.length && delims[m] !== "&") {
        value += delims[m] + pieces[m + 1];
        m += 1;
      }
      if (!value && m === pieces.length - 1) {
        ends = "value";
        break;
      }
      if (value && !isPlainValue(value)) {
        countMask(tally, "secret");
        out += mask("secret");
        if (m >= delims.length) break;
        out += delims[m];
        k = m + 1;
        continue;
      }
    }
    k += 1;
  }
  return [out, ends];
}

/** A URL's parts: its scheme, its authority (login and host), its path, and the rest (query and fragment); null when
 *  it isn't `scheme://…`.
 *  @param {string} u @returns {{ scheme: string, host: string, path: string, rest: string } | null} */
export function splitUrl(u) {
  const m = /^([A-Za-z][A-Za-z0-9+.-]*):\/\/([^/?#]*)([^?#]*)(.*)$/s.exec(u);
  return m ? { scheme: m[1], host: m[2], path: m[3], rest: m[4] } : null;
}

/** A URL as a report keeps it: scheme, host and path, with ids in the path masked; never a query, fragment or login.
 *  @param {string} u @param {Tally} tally */
function reduceUrl(u, tally) {
  const parts = splitUrl(u);
  if (!parts) {
    countMask(tally, "url");
    return "[url]";
  }
  let auth = parts.host;
  const at = auth.lastIndexOf("@");
  if (at >= 0) {
    auth = auth.slice(at + 1);
    countMask(tally, "login");
  }
  const host = maskHost(auth, tally);
  const [path] = scrubPieces(parts.path, tally, true);
  if (parts.rest) countMask(tally, "query");
  return `${parts.scheme.toLowerCase()}://${host}${path}`;
}

const URL_START = /(?:https?|wss?):\/\//i;
const HOST_LIKE = /^(\*|[A-Za-z0-9-]+)(\.[A-Za-z0-9-]+)+$/;
const TRAILING_PUNCTUATION = /^(.*?)([.,:!?]*)$/s;

/** A word split from the punctuation that ends a sentence around it: `[core, tail]`.
 *  @param {string} w @returns {[string, string]} */
function splitTail(w) {
  const [, core, tail] = /** @type {RegExpExecArray} */ (TRAILING_PUNCTUATION.exec(w));
  return [core, tail];
}

/** One word, judged. Returns its text and what it ends on.
 *  @param {string} w @param {Tally} tally @returns {[string, WordEnd]} */
function scrubWord(w, tally) {
  if (!w) return [w, null];
  const [rawCore, tail] = splitTail(w);
  const core = dropQuery(rawCore, tally);
  if (!core) return [tail, null];
  if (core.toLowerCase().includes("vault:")) {
    countMask(tally, "vault");
    return ["[vault]" + tail, null];
  }
  if (isIpv4(core) || isIpv6(core)) {
    countMask(tally, "ip");
    return ["[ip]" + tail, null];
  }
  const at = core.search(URL_START);
  if (at >= 0) {
    const [before] = at > 0 ? scrubWord(core.slice(0, at), tally) : [""];
    return [before + reduceUrl(core.slice(at), tally) + tail, null];
  }
  const whole = classify(core);
  if (whole) {
    countMask(tally, whole);
    return [`[${whole}]` + tail, null];
  }
  const slash = core.indexOf("/");
  const head = slash >= 0 ? core.slice(0, slash) : core;
  let lead = "";
  let rest = core;
  if (HOST_LIKE.test(head) && head.split(".").length >= 3 && /^[A-Za-z]{2,}$/.test(head.slice(head.lastIndexOf(".") + 1))) {
    lead = maskHost(head, tally, false);
    rest = core.slice(head.length);
  }
  const [out, ends] = scrubPieces(rest, tally, false);
  const text = lead + out + tail;
  if (ends !== "key") return [text, ends];
  // A secret key's name: its value comes next if a `:` ends the word, or a word later if nothing does.
  if (tail.startsWith(":")) return [text, "value"];
  return [text, tail ? null : "key"];
}

/** Whether a separator keeps a key's value coming: spaces, tabs and quotes only.
 *  @param {string} sep */
function isValueCarrying(sep) {
  return Array.from(sep).every((ch) => ch === " " || ch === "\t" || ch === '"' || ch === "'" || ch === "`");
}

/** Text cut into words and the separators between them, in order: `[text, isSeparator]`.
 *  @param {string} text @returns {Array<[string, boolean]>} */
function splitWords(text) {
  /** @type {Array<[string, boolean]>} */
  const parts = [];
  let word = "";
  let sep = "";
  for (const ch of text) {
    if (isSpace(ch) || SEPARATORS.has(ch)) {
      if (word) {
        parts.push([word, false]);
        word = "";
      }
      sep += ch;
    } else {
      if (sep) {
        parts.push([sep, true]);
        sep = "";
      }
      word += ch;
    }
  }
  if (word) parts.push([word, false]);
  if (sep) parts.push([sep, true]);
  return parts;
}

/** Text as a report keeps it: steps 1 to 4 above. `tally` counts what was masked.
 *  @param {string} text @param {Tally} [tally] */
export function scrub(text, tally = {}) {
  let out = "";
  /** @type {WordEnd} */
  let state = null;
  for (const [p, isSep] of splitWords(maskDigitRuns(reveal(text), tally))) {
    if (isSep) {
      if (!isValueCarrying(p)) state = null;
      out += p;
      continue;
    }
    if (state === "value") {
      const [core, tail] = splitTail(p);
      state = null;
      if (core && !isPlainValue(core)) {
        countMask(tally, "secret");
        out += "[secret]" + tail;
        continue;
      }
    }
    if (state === "key" && (p[0] === ":" || p[0] === "=")) {
      state = null;
      const rest = p.slice(1);
      if (!rest) {
        out += p;
        state = "value";
        continue;
      }
      if (!isPlainValue(rest)) {
        countMask(tally, "secret");
        out += p[0] + "[secret]";
        continue;
      }
    }
    const [s, ends] = scrubWord(p, tally);
    out += s;
    state = ends;
  }
  return out;
}

const DICTIONARY_SEGMENT = /^[a-z]+(?:[-_.][a-z]+)*$/;

/** A path as a report keeps a route's or a page's: each segment kept only when it is a template (`{name}`), a mask,
 *  a version (`v2`) or plain lowercase words of 32 characters or fewer; else `{number}` or `{id}`. A handle, a
 *  name with digits, an id or a file named for someone never reads through.
 *  @param {string} path @param {Tally} [tally] */
export function templatePath(path, tally = {}) {
  return path
    .split("/")
    .map((seg) => {
      if (!seg || /^\{[A-Za-z0-9_.\-[\]]+\}$/.test(seg) || /^\[[a-z]+\]$/.test(seg) || /^v[0-9]{1,3}$/.test(seg)) return seg;
      if (seg.length <= 32 && DICTIONARY_SEGMENT.test(seg)) return seg;
      countMask(tally, "path");
      return /^[0-9]+$/.test(seg) ? "{number}" : "{id}";
    })
    .join("/");
}

/** At most `max` characters, cut with an ellipsis.
 *  @param {string} s @param {number} max */
export function cap(s, max) {
  const chars = Array.from(s);
  return chars.length <= max ? s : chars.slice(0, max - 1).join("") + "…";
}

/** No control characters but newlines and tabs, and nothing invisible; one line when `oneLine`.
 *  @param {string} s @param {boolean} oneLine */
export function clean(s, oneLine) {
  // eslint-disable-next-line no-control-regex -- control characters are what this removes
  let t = stripInvisible(s).replace(/[\u0000-\u0008\u000b-\u001f\u007f]/g, "");
  if (oneLine) t = t.replace(/[\n\t]+/g, " ");
  return t.trim();
}
