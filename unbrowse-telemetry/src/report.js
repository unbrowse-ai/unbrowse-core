// Agent bug reports: what a node may send to POST /v1/reports, and the report as it goes public. The lists are
// ../schema.json's `reports`; the node's side is unbrowse-node/app/src/report.rs. Its text is scrubbed again by
// ./scrub.js (the node scrubbed it first); the issue it becomes is ./issue.js; filing it is ./relay.js.

import { cap, clean, maskHost, scrub, templatePath } from "./scrub.js";
import { ERROR_CLASSES, OSES, isInstallId, isObject, isVersion } from "./schema.js";

/** A route as a report describes it: its shape, never its values.
 *  @typedef {{ method: string, host: string, path: string, inputs: string[], write: boolean, steps: number }} Route */
/** The agent's last failed call: the node's own words, never the site's.
 *  @typedef {{ tool: string, class: string, error?: string }} LastError */
/** A report as it goes public: checked, scrubbed and capped, without the install id.
 *  @typedef {{ kind: string, source: string, version: string, os: string, summary: string, expected?: string,
 *              got?: string, goal?: string, error?: string, tool?: string, url?: string, route?: Route,
 *              last_error?: LastError }} Report */
/** @template T @typedef {import("./schema.js").Read<T>} Read */

export const FIELDS = ["kind", "summary", "expected", "got", "goal", "url", "tool", "error", "route", "last_error", "version", "os", "source", "install_id"];
export const REQUIRED = ["kind", "summary", "version", "os", "source", "install_id"];
export const KINDS = ["wrong_data", "false_success", "failed", "slow", "confusing", "other"];
export const SOURCES = ["agent", "node"];
export const REPORT_TOOLS = ["unbrowse_search", "unbrowse_do", "unbrowse_browse", "unbrowse_logins", "unbrowse_call", "unbrowse_whoami"];
export const METHODS = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "WS"];
export const ROUTE_FIELDS = ["method", "host", "path", "inputs", "write", "steps"];
export const LAST_ERROR_FIELDS = ["tool", "class", "error"];
export const MAX_CHARS = { summary: 140, expected: 600, got: 1500, goal: 200, url: 300, error: 600, host: 253, path: 300, input: 64, last_error: 300 };
export const MAX_INPUTS = 30;
export const MAX_STEPS = 100;
export const MAX_BODY_BYTES = 16_384;
export const PER_INSTALL_PER_DAY = 20;
export const NEW_ISSUES_PER_DAY = 30;
export const COMMENTS_PER_DAY = 100;

/** The free-text fields, each capped at its `MAX_CHARS`. */
const TEXTS = /** @type {const} */ (["summary", "expected", "got", "goal", "error"]);
/** The free-text fields that go public on one line. */
const ONE_LINE = ["summary", "goal"];
const PAGE_URL = /^(https?|wss?):\/\/[A-Za-z0-9.\-[\]:*]+(\/[^?#\s@]*)?$/;
const HOST = /^[A-Za-z0-9.\-[\]:*]+$/;
const PATH = /^\/[A-Za-z0-9\-._~!$&'()*+,;=:%/{}[\]]*$/;
const INPUT_NAME = /^[A-Za-z0-9_.\-[\]]+$/;

/** @param {string} s */
const length = (s) => Array.from(s).length;

/** Checks a report's route: its shape only. Returns the reason it is refused, or null.
 *  @param {unknown} t @returns {string | null} */
function checkRoute(t) {
  if (!isObject(t)) return "route is an object";
  for (const k of Object.keys(t)) if (!ROUTE_FIELDS.includes(k)) return `route field not allowed: ${k}`;
  if (!METHODS.includes(t.method)) return "route.method is not an allowed value";
  if (typeof t.host !== "string" || t.host.length > MAX_CHARS.host || !HOST.test(t.host)) return "route.host is a host";
  if (typeof t.path !== "string" || t.path.length > MAX_CHARS.path || !PATH.test(t.path)) return "route.path is a path";
  if (!Array.isArray(t.inputs) || t.inputs.length > MAX_INPUTS) return `route.inputs is a list of at most ${MAX_INPUTS} names`;
  for (const i of t.inputs) {
    if (typeof i !== "string" || i.length > MAX_CHARS.input || !INPUT_NAME.test(i)) return "route.inputs holds names";
  }
  if (typeof t.write !== "boolean") return "route.write is true or false";
  if (!Number.isSafeInteger(t.steps) || t.steps < 0 || t.steps > MAX_STEPS) return `route.steps is a whole number up to ${MAX_STEPS}`;
  return null;
}

/** Checks a report's last failed call. Returns the reason it is refused, or null.
 *  @param {unknown} e @returns {string | null} */
function checkLastError(e) {
  if (!isObject(e)) return "last_error is an object";
  for (const k of Object.keys(e)) if (!LAST_ERROR_FIELDS.includes(k)) return `last_error field not allowed: ${k}`;
  if (!REPORT_TOOLS.includes(e.tool)) return "last_error.tool is not an allowed value";
  if (!ERROR_CLASSES.includes(e.class)) return "last_error.class is not an allowed value";
  if ("error" in e && (typeof e.error !== "string" || length(e.error) > MAX_CHARS.last_error)) return `last_error.error is at most ${MAX_CHARS.last_error} characters`;
  return null;
}

/** Checks a report's shape: only the allowed fields, each of its type, from its list and within its length. Returns
 *  the reason it is refused, or null. Text is scrubbed afterwards, not refused for what it holds.
 *  @param {unknown} r @returns {string | null} */
export function checkReport(r) {
  if (!isObject(r)) return "a report is an object";
  for (const k of Object.keys(r)) if (!FIELDS.includes(k)) return `field not allowed: ${k}`;
  for (const k of REQUIRED) if (!(k in r)) return `missing field: ${k}`;
  if (!KINDS.includes(r.kind)) return `kind is one of ${KINDS.join(", ")}`;
  if (!SOURCES.includes(r.source)) return "source is agent or node";
  if (!OSES.includes(r.os)) return "os is not an allowed value";
  if (!isVersion(r.version)) return "version is X.Y.Z";
  if (!isInstallId(r.install_id)) return "install_id is 32 hex characters";
  for (const k of TEXTS) {
    if (!(k in r)) continue;
    if (typeof r[k] !== "string") return `${k} is a string`;
    if (length(r[k]) > MAX_CHARS[k]) return `${k} is at most ${MAX_CHARS[k]} characters`;
  }
  if (!r.summary.trim()) return "summary says what went wrong";
  if ("tool" in r && !REPORT_TOOLS.includes(r.tool)) return "tool is not an allowed value";
  if ("url" in r) {
    if (typeof r.url !== "string" || r.url.length > MAX_CHARS.url) return `url is a string of at most ${MAX_CHARS.url} characters`;
    if (!PAGE_URL.test(r.url)) return "url is a scheme, host and path only";
  }
  if ("route" in r) {
    const why = checkRoute(r.route);
    if (why) return why;
  }
  if ("last_error" in r) {
    const why = checkLastError(r.last_error);
    if (why) return why;
  }
  return null;
}

/** The report as it goes public: its text scrubbed again and capped, and the install id left out. Only for a report
 *  `checkReport` passed: `readReport` is the way in.
 *  @param {Record<string, any>} r @returns {Report} */
function publicReport(r) {
  /** @type {import("./scrub.js").Tally} */
  const tally = {};
  /** @type {Report} */
  const out = { kind: r.kind, source: r.source, version: r.version, os: r.os, summary: "" };
  for (const k of TEXTS) {
    if (typeof r[k] === "string" && r[k].trim()) out[k] = cap(clean(scrub(r[k], tally), ONE_LINE.includes(k)), MAX_CHARS[k]);
  }
  if (r.tool) out.tool = r.tool;
  if (r.url) {
    const [, scheme, host, path] = /** @type {RegExpExecArray} */ (/^([a-z]+):\/\/([^/]*)(.*)$/is.exec(r.url));
    out.url = `${scheme.toLowerCase()}://${maskHost(host, tally)}${templatePath(path, tally)}`;
  }
  if (r.route) out.route = { ...r.route, host: maskHost(r.route.host, tally), path: templatePath(r.route.path, tally) };
  if (r.last_error) {
    out.last_error = { tool: r.last_error.tool, class: r.last_error.class };
    if (r.last_error.error) out.last_error.error = cap(clean(scrub(r.last_error.error, tally), false), MAX_CHARS.last_error);
  }
  return out;
}

/** Reads a report as the node sent it: checked, then in its public form, with the install id apart (it never goes
 *  public; the relay counts by a hash of it).
 *  @param {unknown} body @returns {Read<{ report: Report, installId: string }>} */
export function readReport(body) {
  const why = checkReport(body);
  if (why) return { error: why };
  const r = /** @type {Record<string, any>} */ (body);
  return { value: { report: publicReport(r), installId: r.install_id } };
}

// ---- the fingerprint: which reports are the same problem ----

/** The host of a report's page, or "".
 *  @param {string | undefined} url */
function pageHost(url) {
  const m = /^[A-Za-z][A-Za-z0-9+.-]*:\/\/([^/?#]*)/.exec(url || "");
  return m ? m[1] : "";
}

/** The SHA-256 of `text`, in hex.
 *  @param {string} text */
export async function sha256hex(text) {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
}

/** Reports are one problem, one issue, when they share what the node, not the writer, says about them: the kind, the
 *  tool, the route's shape, the page's host, and the class and error of the last failed call; and, for the node's
 *  own report, its error, which the node makes from the error's variant and status alone. Never the free text an
 *  agent wrote: it differs for one problem, and anyone can vary it. 16 hex digits of a SHA-256.
 *  @param {Partial<Report>} r */
export async function fingerprint(r) {
  const route = r.route || /** @type {Partial<Route>} */ ({});
  const last = r.last_error || /** @type {Partial<LastError>} */ ({});
  const text = [
    r.kind,
    r.tool || "",
    route.method || "",
    route.host || "",
    route.path || "",
    pageHost(r.url),
    last.class || "",
    last.error || "",
    r.source === "node" ? r.error || "" : "",
  ].join("\n");
  return (await sha256hex(text)).slice(0, 16);
}
