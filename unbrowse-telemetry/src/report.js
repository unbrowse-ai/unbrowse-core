// Agent bug reports: what a node may send to POST /v1/reports, and the report as it goes public. The lists are
// ../schema.json's `reports`; the node's side is unbrowse-node/app/src/report.rs. Its text is scrubbed again by
// ./scrub.js (the node scrubbed it first); the issue it becomes is ./issue.js; filing it, within the day's limits, is
// ./relay.js.

import { ERROR_CLASSES, OSES, extraField, isCount, isInstallId, isObject, isOneOf, isVersion } from "./check.js";
import { sha256hex } from "./hash.js";
import { maskHost, splitUrl, templatePath } from "./mask.js";
import { cap, clean, scrub } from "./scrub.js";

/** @template T @template [E=string] @typedef {import("./types.js").Read<T, E>} Read */

export const REPORT_FIELDS = /** @type {const} */ (["kind", "summary", "expected", "got", "goal", "url", "tool", "error", "route", "last_error", "version", "os", "source", "install_id"]);
export const REPORT_REQUIRED = /** @type {const} */ (["kind", "summary", "version", "os", "source", "install_id"]);
export const KINDS = /** @type {const} */ (["wrong_data", "false_success", "failed", "slow", "confusing", "other"]);
export const SOURCES = /** @type {const} */ (["agent", "node"]);
export const REPORT_TOOLS = /** @type {const} */ (["unbrowse_search", "unbrowse_do", "unbrowse_browse", "unbrowse_logins", "unbrowse_call", "unbrowse_whoami"]);
export const METHODS = /** @type {const} */ (["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "WS"]);
export const ROUTE_FIELDS = /** @type {const} */ (["method", "host", "path", "inputs", "write", "steps"]);
export const LAST_ERROR_FIELDS = /** @type {const} */ (["tool", "class", "error"]);
export const MAX_CHARS = { summary: 140, expected: 600, got: 1500, goal: 200, url: 300, error: 600, host: 253, path: 300, input: 64, last_error: 300 };
export const MAX_INPUTS = 30;
export const MAX_STEPS = 100;
export const MAX_REPORT_BYTES = 16_384;

/** @typedef {(typeof KINDS)[number]} Kind */
/** @typedef {(typeof SOURCES)[number]} Source */
/** @typedef {(typeof REPORT_TOOLS)[number]} Tool */
/** A route as a report describes it: its shape, never its values.
 *  @typedef {{ method: (typeof METHODS)[number], host: string, path: string, inputs: string[], write: boolean, steps: number }} Route */
/** The agent's last failed call: the node's own words, never the site's.
 *  @typedef {{ tool: Tool, class: import("./check.js").ErrorClass, error?: string }} LastError */
/** A report as the node sends it, once `checkReport` has passed it.
 *  @typedef {{ kind: Kind, source: Source, version: string, os: import("./check.js").Os, install_id: string,
 *              summary: string, expected?: string, got?: string, goal?: string, error?: string, tool?: Tool,
 *              url?: string, route?: Route, last_error?: LastError }} SentReport */
/** A report as it goes public: scrubbed and capped, without the install id.
 *  @typedef {Omit<SentReport, "install_id">} Report */

/** The required fields that are one of a list, and what a value off it is told.
 *  @type {ReadonlyArray<[string, readonly string[], string]>} */
const LISTED = [
  ["kind", KINDS, `kind is one of ${KINDS.join(", ")}`],
  ["source", SOURCES, "source is agent or node"],
  ["os", OSES, "os is not an allowed value"],
];
/** The free-text fields, each capped at its `MAX_CHARS`. */
const TEXTS = /** @type {const} */ (["summary", "expected", "got", "goal", "error"]);
/** The free-text fields that go public on one line. */
const ONE_LINE = ["summary", "goal"];
const PAGE_URL = /^(https?|wss?):\/\/[A-Za-z0-9.\-[\]:*]+(\/[^?#\s@]*)?$/;
const HOST = /^[A-Za-z0-9.\-[\]:*]+$/;
const PATH = /^\/[A-Za-z0-9\-._~!$&'()*+,;=:%/{}[\]]*$/;
const INPUT_NAME = /^[A-Za-z0-9_.\-[\]]+$/;

/** A text's length in characters (code points, as the node counts them): every `MAX_CHARS` limit is in these.
 *  @param {string} s */
const length = (s) => Array.from(s).length;

/** Whether a value is a string of at most `max` characters that `shape` matches.
 *  @param {unknown} v @param {number} max @param {RegExp} shape @returns {v is string} */
const isShaped = (v, max, shape) => typeof v === "string" && length(v) <= max && shape.test(v);

/** Checks a report's route: its shape only. Returns the reason it is refused, or null.
 *  @param {unknown} route @returns {string | null} */
function checkRoute(route) {
  if (!isObject(route)) return "route is an object";
  const extra = extraField(route, ROUTE_FIELDS);
  if (extra) return `route field not allowed: ${extra}`;
  if (!isOneOf(METHODS, route.method)) return "route.method is not an allowed value";
  if (!isShaped(route.host, MAX_CHARS.host, HOST)) return "route.host is a host";
  if (!isShaped(route.path, MAX_CHARS.path, PATH)) return "route.path is a path";
  const inputs = route.inputs;
  if (!Array.isArray(inputs) || inputs.length > MAX_INPUTS) return `route.inputs is a list of at most ${MAX_INPUTS} names`;
  if (!inputs.every((i) => isShaped(i, MAX_CHARS.input, INPUT_NAME))) return "route.inputs holds names";
  if (typeof route.write !== "boolean") return "route.write is true or false";
  if (!isCount(route.steps, MAX_STEPS)) return `route.steps is a whole number up to ${MAX_STEPS}`;
  return null;
}

/** Checks a report's last failed call. Returns the reason it is refused, or null.
 *  @param {unknown} last @returns {string | null} */
function checkLastError(last) {
  if (!isObject(last)) return "last_error is an object";
  const extra = extraField(last, LAST_ERROR_FIELDS);
  if (extra) return `last_error field not allowed: ${extra}`;
  if (!isOneOf(REPORT_TOOLS, last.tool)) return "last_error.tool is not an allowed value";
  if (!isOneOf(ERROR_CLASSES, last.class)) return "last_error.class is not an allowed value";
  if ("error" in last && !(typeof last.error === "string" && length(last.error) <= MAX_CHARS.last_error)) return `last_error.error is at most ${MAX_CHARS.last_error} characters`;
  return null;
}

/** Checks a report's shape: only the allowed fields, each of its type, from its list and within its length. Returns
 *  the reason it is refused, or null. Text is scrubbed afterwards, not refused for what it holds.
 *  @param {unknown} r @returns {string | null} */
export function checkReport(r) {
  if (!isObject(r)) return "a report is an object";
  const extra = extraField(r, REPORT_FIELDS);
  if (extra) return `field not allowed: ${extra}`;
  for (const k of REPORT_REQUIRED) if (!(k in r)) return `missing field: ${k}`;
  for (const [k, list, why] of LISTED) if (!isOneOf(list, r[k])) return why;
  if (!isVersion(r.version)) return "version is X.Y.Z";
  if (!isInstallId(r.install_id)) return "install_id is 32 hex characters";
  for (const k of TEXTS) {
    if (!(k in r)) continue;
    const text = r[k];
    if (typeof text !== "string") return `${k} is a string`;
    if (length(text) > MAX_CHARS[k]) return `${k} is at most ${MAX_CHARS[k]} characters`;
  }
  if ("tool" in r && !isOneOf(REPORT_TOOLS, r.tool)) return "tool is not an allowed value";
  if ("url" in r) {
    if (typeof r.url !== "string" || length(r.url) > MAX_CHARS.url) return `url is a string of at most ${MAX_CHARS.url} characters`;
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

/** The report as it goes public: its text scrubbed again, cleaned and capped, and the install id left out.
 *  @param {SentReport} r @returns {Report} */
function publicReport(r) {
  /** @param {string} text @param {boolean} oneLine @param {number} max */
  const scrubbed = (text, oneLine, max) => cap(clean(scrub(text), oneLine), max);
  /** @type {Report} */
  const out = { kind: r.kind, source: r.source, version: r.version, os: r.os, summary: "" };
  for (const k of TEXTS) {
    const text = r[k];
    if (text && text.trim()) out[k] = scrubbed(text, ONE_LINE.includes(k), MAX_CHARS[k]);
  }
  if (r.tool) out.tool = r.tool;
  // checkReport passed the url as scheme://host/path, so it splits.
  const page = r.url ? splitUrl(r.url) : null;
  if (page) out.url = `${page.scheme.toLowerCase()}://${maskHost(page.host)}${templatePath(page.path)}`;
  if (r.route) out.route = { ...r.route, host: maskHost(r.route.host), path: templatePath(r.route.path) };
  if (r.last_error) {
    out.last_error = { tool: r.last_error.tool, class: r.last_error.class };
    if (r.last_error.error) out.last_error.error = scrubbed(r.last_error.error, false, MAX_CHARS.last_error);
  }
  return out;
}

/** Reads a report as the node sent it: checked, then in its public form, with the install id apart (it never goes
 *  public; the relay counts by a hash of it). A summary that is nothing once scrubbed and cleaned (only hidden
 *  characters) is refused like an empty one.
 *  @param {unknown} body @returns {Read<{ report: Report, installId: string }>} */
export function readReport(body) {
  const why = checkReport(body);
  if (why) return { error: why };
  const sent = /** @type {SentReport} */ (body);
  const report = publicReport(sent);
  if (!report.summary) return { error: "summary says what went wrong" };
  return { value: { report, installId: sent.install_id } };
}

// ---- the fingerprint: which reports are the same problem ----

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
    (r.url && splitUrl(r.url)?.host) || "",
    last.class || "",
    last.error || "",
    r.source === "node" ? r.error || "" : "",
  ].join("\n");
  return (await sha256hex(text)).slice(0, 16);
}
