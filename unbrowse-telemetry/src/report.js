// Agent bug reports: what a node may send to POST /v1/reports, how its text is scrubbed (again: the node scrubbed it
// first), and how it becomes a GitHub issue. The lists are ../schema.json's `reports`; the node's side is
// unbrowse-node/app/src/report.rs, and both sides' tests read the scrub and fingerprint examples kept there, so the
// two can't drift.

export const FIELDS = ["kind", "summary", "expected", "got", "goal", "url", "tool", "error", "route", "last_error", "version", "os", "source", "install_id"];
export const REQUIRED = ["kind", "summary", "version", "os", "source", "install_id"];
export const KINDS = ["wrong_data", "false_success", "failed", "slow", "confusing", "other"];
export const SOURCES = ["agent", "node"];
export const TOOLS = ["unbrowse_search", "unbrowse_do", "unbrowse_browse", "unbrowse_logins", "unbrowse_call", "unbrowse_whoami"];
export const METHODS = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "WS"];
export const ROUTE_FIELDS = ["method", "host", "path", "inputs", "write", "steps"];
export const LAST_ERROR_FIELDS = ["tool", "class", "error"];
export const MAX_CHARS = { summary: 140, expected: 600, got: 1500, goal: 200, url: 300, error: 600, host: 253, path: 300, input: 64, last_error: 300 };
export const MAX_INPUTS = 30;
export const MAX_STEPS = 100;
export const MAX_BODY_BYTES = 16_384;
export const PER_INSTALL_PER_DAY = 20;
export const NEW_ISSUES_PER_DAY = 30;

const OSES = ["macos", "linux", "windows", "other"];
const ERROR_CLASSES = ["bad_request", "unauthorized", "payment_required", "forbidden", "not_found", "conflict", "unavailable", "internal", "site", "other"];

// ---- scrubbing: the same rules as the node's `report::scrub` ----

const SEPARATORS = /([\s"'<>()[\]{},;`]+)/;
const TOKEN_CHARS = /^[A-Za-z0-9_\-+=.~%]+$/;

function isIpv4(s) {
  const bare = s.replace(/:[0-9]+$/, "");
  const parts = bare.split(".");
  return parts.length === 4 && parts.every((p) => /^[0-9]{1,3}$/.test(p));
}

/**
 * What a piece of text is, when it is something a report must not carry: `vault` (a vault reference), `email`, `ip`,
 * `number` (9 digits or more in text, 4 or more in a path), `hex` (16 hex digits or more, or 0x and 8), `token` (24
 * characters or more mixing letters and digits, or 12 or more mixing upper and lower case and digits). Null otherwise.
 */
export function classify(s, inPath = false) {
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

function count(counts, k) {
  counts[k] = (counts[k] || 0) + 1;
}

/** A URL as a report keeps it: scheme, host and path, with ids in the path masked; never a query, fragment or login. */
export function reduceUrl(u, counts = {}) {
  const m = /^([A-Za-z][A-Za-z0-9+.-]*):\/\/([^/?#]*)([^?#]*)(.*)$/s.exec(u);
  if (!m) {
    count(counts, "url");
    return "[url]";
  }
  let auth = m[2];
  const at = auth.lastIndexOf("@");
  if (at >= 0) {
    auth = auth.slice(at + 1);
    count(counts, "login");
  }
  let host = auth.toLowerCase();
  if (isIpv4(host)) {
    host = "[ip]";
    count(counts, "ip");
  }
  const path = m[3]
    .split("/")
    .map((seg) => {
      const k = classify(seg, true);
      if (!k) return seg;
      count(counts, k);
      return `{${k}}`;
    })
    .join("/");
  if (m[4]) count(counts, "query");
  return `${m[1].toLowerCase()}://${host}${path}`;
}

function scrubPiece(p, counts) {
  const k = classify(p);
  if (!k) return p;
  count(counts, k);
  return `[${k}]`;
}

function scrubWord(w, counts) {
  if (!w) return w;
  const [, core, tail] = /^(.*?)([.,:!?]*)$/s.exec(w);
  const at = core.search(/(?:https?|wss?):\/\//i);
  if (at >= 0) return scrubWord(core.slice(0, at), counts) + reduceUrl(core.slice(at), counts) + tail;
  return core.split("/").map((p) => scrubPiece(p, counts)).join("/") + tail;
}

/** Text as a report keeps it: every word checked by `classify`, every URL cut to its scheme, host and path. */
export function scrub(text, counts = {}) {
  return String(text)
    .split(SEPARATORS)
    .map((w, i) => (i % 2 === 1 ? w : scrubWord(w, counts)))
    .join("");
}

/** At most `max` characters, cut with an ellipsis. */
export function cap(s, max) {
  const chars = Array.from(s);
  return chars.length <= max ? s : chars.slice(0, max - 1).join("") + "…";
}

/** No control characters but newlines and tabs; one line when `oneLine`. */
function clean(s, oneLine) {
  let t = s.replace(/[\u0000-\u0008\u000b-\u001f\u007f]/g, "");
  if (oneLine) t = t.replace(/[\n\t]+/g, " ");
  return t.trim();
}

// ---- the fingerprint: which reports are the same problem ----

/** The first line, in lower case, with numbers as # and spaces collapsed, cut to 80 characters. */
export function norm(s) {
  const first = String(s || "").split("\n")[0].toLowerCase().replace(/[0-9]+/g, "#").replace(/\s+/g, " ").trim();
  return Array.from(first).slice(0, 80).join("");
}

/** Reports of one kind, from one tool, on one route shape, with one error (or, with neither route nor error, one
 *  summary) are one problem: one issue. 16 hex digits of a SHA-256. */
export async function fingerprint(r) {
  const route = r.route || {};
  const basis = r.error ? r.error : r.route ? "" : r.summary;
  const text = [r.kind, r.tool || "", route.method || "", route.host || "", route.path || "", norm(basis)].join("\n");
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("").slice(0, 16);
}

export async function sha256hex(text) {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
}

// ---- the check ----

function isObject(v) {
  return v !== null && typeof v === "object" && !Array.isArray(v);
}

const TEXTS = ["summary", "expected", "got", "goal", "error"];

/** Checks a report's shape: only the allowed fields, each of its type, from its list and within its length. Returns
 *  the reason it is refused, or null. Text is scrubbed afterwards, not refused for what it holds. */
export function check(r) {
  if (!isObject(r)) return "a report is an object";
  for (const k of Object.keys(r)) if (!FIELDS.includes(k)) return `field not allowed: ${k}`;
  for (const k of REQUIRED) if (!(k in r)) return `missing field: ${k}`;
  if (!KINDS.includes(r.kind)) return `kind is one of ${KINDS.join(", ")}`;
  if (!SOURCES.includes(r.source)) return "source is agent or node";
  if (!OSES.includes(r.os)) return "os is not an allowed value";
  if (typeof r.version !== "string" || r.version.length > 32 || !/^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$/.test(r.version)) return "version is X.Y.Z";
  if (typeof r.install_id !== "string" || !/^[0-9a-f]{32}$/.test(r.install_id)) return "install_id is 32 hex characters";
  for (const k of TEXTS) {
    if (!(k in r)) continue;
    if (typeof r[k] !== "string") return `${k} is a string`;
    if (Array.from(r[k]).length > MAX_CHARS[k]) return `${k} is at most ${MAX_CHARS[k]} characters`;
  }
  if (!r.summary.trim()) return "summary says what went wrong";
  if ("tool" in r && !TOOLS.includes(r.tool)) return "tool is not an allowed value";
  if ("url" in r) {
    if (typeof r.url !== "string" || r.url.length > MAX_CHARS.url) return `url is a string of at most ${MAX_CHARS.url} characters`;
    if (!/^(https?|wss?):\/\/[A-Za-z0-9.\-[\]:]+(\/[^?#\s@]*)?$/.test(r.url)) return "url is a scheme, host and path only";
  }
  if ("route" in r) {
    const t = r.route;
    if (!isObject(t)) return "route is an object";
    for (const k of Object.keys(t)) if (!ROUTE_FIELDS.includes(k)) return `route field not allowed: ${k}`;
    if (!METHODS.includes(t.method)) return "route.method is not an allowed value";
    if (typeof t.host !== "string" || t.host.length > MAX_CHARS.host || !/^[A-Za-z0-9.\-[\]:]+$/.test(t.host)) return "route.host is a host";
    if (typeof t.path !== "string" || t.path.length > MAX_CHARS.path || !/^\/[A-Za-z0-9\-._~!$&'()*+,;=:%/{}[\]]*$/.test(t.path)) return "route.path is a path";
    if (!Array.isArray(t.inputs) || t.inputs.length > MAX_INPUTS) return `route.inputs is a list of at most ${MAX_INPUTS} names`;
    for (const i of t.inputs) {
      if (typeof i !== "string" || i.length > MAX_CHARS.input || !/^[A-Za-z0-9_.\-[\]]+$/.test(i)) return "route.inputs holds names";
    }
    if (typeof t.write !== "boolean") return "route.write is true or false";
    if (!Number.isSafeInteger(t.steps) || t.steps < 0 || t.steps > MAX_STEPS) return `route.steps is a whole number up to ${MAX_STEPS}`;
  }
  if ("last_error" in r) {
    const e = r.last_error;
    if (!isObject(e)) return "last_error is an object";
    for (const k of Object.keys(e)) if (!LAST_ERROR_FIELDS.includes(k)) return `last_error field not allowed: ${k}`;
    if (!TOOLS.includes(e.tool)) return "last_error.tool is not an allowed value";
    if (!ERROR_CLASSES.includes(e.class)) return "last_error.class is not an allowed value";
    if ("error" in e && (typeof e.error !== "string" || Array.from(e.error).length > MAX_CHARS.last_error)) return `last_error.error is at most ${MAX_CHARS.last_error} characters`;
  }
  return null;
}

/** The report as it goes public: its text scrubbed again and capped, and the install id left out. */
export function publicReport(r) {
  const counts = {};
  const out = { kind: r.kind, source: r.source, version: r.version, os: r.os };
  for (const k of TEXTS) {
    if (typeof r[k] === "string" && r[k].trim()) out[k] = cap(clean(scrub(r[k], counts), k === "summary" || k === "goal"), MAX_CHARS[k]);
  }
  if (r.tool) out.tool = r.tool;
  if (r.url) out.url = reduceUrl(r.url, counts);
  if (r.route) {
    out.route = { ...r.route, host: isIpv4(r.route.host) ? "[ip]" : r.route.host.toLowerCase(), path: reduceUrl(`x://h${r.route.path}`, counts).slice("x://h".length) };
  }
  if (r.last_error) {
    out.last_error = { tool: r.last_error.tool, class: r.last_error.class };
    if (r.last_error.error) out.last_error.error = cap(clean(scrub(r.last_error.error, counts), false), MAX_CHARS.last_error);
  }
  return out;
}

// ---- the issue ----

/** Text in a fenced block whose fence no run of backticks inside can close: nothing in it renders, links or mentions. */
function fenced(text) {
  const longest = Math.max(0, ...Array.from(text.matchAll(/`+/g), (m) => m[0].length));
  const fence = "`".repeat(Math.max(3, longest + 1));
  return `${fence}text\n${text}\n${fence}`;
}

/** A title from the summary: no mention, no markdown that renders. */
export function title(r) {
  return cap(`${r.kind}: ${r.summary}`.replace(/@/g, "@\u200b").replace(/[`*[\]<>]/g, ""), 160);
}

const SOURCE_SAYS = { agent: "an agent using the node", node: "the node itself" };

/** The issue's body: a fixed template, every value the report carries in a block that renders as plain text. */
export function issueBody(r, fp) {
  const lines = [
    `Reported by ${SOURCE_SAYS[r.source]}${r.tool ? `, after \`${r.tool}\`` : ""}. Node ${r.version} on ${r.os}. Kind: \`${r.kind}\`.`,
    "",
    "### Summary",
    fenced(r.summary),
  ];
  for (const [k, head] of [["expected", "Expected"], ["got", "Got"], ["goal", "Goal"], ["error", "Error"]]) {
    if (r[k]) lines.push("", `### ${head}`, fenced(r[k]));
  }
  if (r.url) lines.push("", "### Page", fenced(r.url));
  if (r.route) {
    const t = r.route;
    lines.push(
      "",
      "### Route",
      fenced(`${t.method} ${t.host}${t.path}\ninputs: ${t.inputs.length ? t.inputs.join(", ") : "none"}\nwrite: ${t.write}\nsteps: ${t.steps}`),
    );
  }
  if (r.last_error) {
    lines.push("", "### The agent's last failed call", fenced(`${r.last_error.tool}: ${r.last_error.class}${r.last_error.error ? `\n${r.last_error.error}` : ""}`));
  }
  lines.push(
    "",
    "---",
    `Filed by the Unbrowse report relay. Scrubbed on the node and again by the relay: no query strings, input values, cookies, headers, bodies, emails or tokens. Reports of the same problem are counted here instead of opening new issues. Fingerprint \`${fp}\`.`,
  );
  return lines.join("\n");
}

/** The comment a known problem gets, at most once a day. */
export function seenAgainBody(r, reports) {
  const lines = [`Seen again: ${reports} reports so far. This one from ${SOURCE_SAYS[r.source]}, node ${r.version} on ${r.os}.`];
  if (r.got) lines.push("", "Got:", fenced(r.got));
  if (r.error) lines.push("", "Error:", fenced(r.error));
  return lines.join("\n");
}
