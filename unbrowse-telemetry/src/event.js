// What a usage event may hold: the same lists the node checks against (unbrowse-node/app/src/telemetry.rs), kept in
// ../schema.json. Both sides' tests read that file, so neither list can drift from it. The lists and shapes events and
// reports share (the OS, the error class, the version, the install id) and the checks' small helpers are defined here
// once; ./report.js imports them.
//
// Every module's checks speak the same way: `checkX(value)` returns the reason `value` is refused, or null; `readX(body)`
// returns `{ error }` or `{ value }` (./types.js `Read`), the value ready to use.

/** @template T @template [E=string] @typedef {import("./types.js").Read<T, E>} Read */

export const EVENT_FIELDS = /** @type {const} */ (["event", "version", "os", "install_id", "tool", "outcome", "duration_ms", "error_class"]);
export const EVENT_REQUIRED = /** @type {const} */ (["event", "version", "os", "install_id", "outcome"]);
export const EVENTS = /** @type {const} */ (["node_start", "tool_call"]);
export const EVENT_TOOLS = /** @type {const} */ ([
  "unbrowse_search",
  "unbrowse_do",
  "unbrowse_browse",
  "unbrowse_call",
  "/v1/routes",
  "/v1/do",
  "/v1/browse",
  "/v1/routes/{id}/call",
  "/v1/remote/call/{id}",
]);
export const OUTCOMES = /** @type {const} */ (["ok", "failed", "error"]);
export const ERROR_CLASSES = /** @type {const} */ ([
  "bad_request",
  "unauthorized",
  "payment_required",
  "forbidden",
  "not_found",
  "conflict",
  "unavailable",
  "internal",
  "site",
  "other",
]);
export const OSES = /** @type {const} */ (["macos", "linux", "windows", "other"]);
export const MAX_DURATION_MS = 86_400_000;
export const MAX_EVENTS = 100;
export const MAX_BATCH_BYTES = 65_536;

/** @typedef {(typeof OSES)[number]} Os */
/** @typedef {(typeof ERROR_CLASSES)[number]} ErrorClass */
/** One usage event, as the node sends it and D1 keeps it.
 *  @typedef {{ event: (typeof EVENTS)[number], version: string, os: Os, install_id: string,
 *              outcome: (typeof OUTCOMES)[number], tool?: (typeof EVENT_TOOLS)[number], duration_ms?: number,
 *              error_class?: ErrorClass }} Event */

/** @type {Record<string, readonly string[]>} */
const LISTS = { event: EVENTS, tool: EVENT_TOOLS, outcome: OUTCOMES, error_class: ERROR_CLASSES, os: OSES };

/** Whether a value is a JSON object: not null, not a list.
 *  @param {unknown} v @returns {v is Record<string, unknown>} */
export function isObject(v) {
  return v !== null && typeof v === "object" && !Array.isArray(v);
}

/** Whether a value is one of `list`'s.
 *  @template {string} T @param {readonly T[]} list @param {unknown} v @returns {v is T} */
export function oneOf(list, v) {
  return typeof v === "string" && /** @type {readonly string[]} */ (list).includes(v);
}

/** The first of an object's fields that isn't in `allowed`, or undefined when all are.
 *  @param {Record<string, unknown>} o @param {readonly string[]} allowed */
export function extraField(o, allowed) {
  return Object.keys(o).find((k) => !allowed.includes(k));
}

/** Whether a value is the node's version, `X.Y.Z` with an optional pre-release, at most 32 characters.
 *  @param {unknown} s @returns {s is string} */
export function isVersion(s) {
  return typeof s === "string" && s.length <= 32 && /^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$/.test(s);
}

/** Whether a value is an install id: 32 lowercase hex characters.
 *  @param {unknown} s @returns {s is string} */
export function isInstallId(s) {
  return typeof s === "string" && /^[0-9a-f]{32}$/.test(s);
}

/** Whether a value looks like an address of any kind: a URL, a host, a host and port, an email or an IP address. The
 *  node's `telemetry::url_like`, rule for rule. It is asked of every value, list or shape alike: a version's
 *  pre-release can spell a host (`1.0.0-evil.com`), so the shapes alone don't keep addresses out.
 *  @param {string} s */
export function isAddressLike(s) {
  if (/[:@?#\\\s]/.test(s)) return true;
  const labels = s.split(".");
  for (let i = 1; i < labels.length; i++) {
    if (/[A-Za-z0-9]$/.test(labels[i - 1]) && /^[A-Za-z]{2,}/.test(labels[i])) return true;
  }
  // Four numbers with dots. Not ./scrub.js's isIpv4 (1 to 3 digits, a port allowed): the node's rule is any digits.
  return labels.length === 4 && labels.every((l) => /^[0-9]+$/.test(l));
}

/** Whether a string field's value is allowed: from its list, or of its shape.
 *  @param {string} field @param {string} v */
function fits(field, v) {
  if (field in LISTS) return LISTS[field].includes(v);
  if (field === "version") return isVersion(v);
  if (field === "install_id") return isInstallId(v);
  return false;
}

/** Checks one event: only the allowed fields, every required one, each value from its list or of its shape. Returns
 *  the reason it is refused, or null.
 *  @param {unknown} e @returns {string | null} */
export function checkEvent(e) {
  if (!isObject(e)) return "an event is an object";
  const extra = extraField(e, EVENT_FIELDS);
  if (extra) return `field not allowed: ${extra}`;
  for (const k of EVENT_REQUIRED) {
    if (!(k in e)) return `missing field: ${k}`;
  }
  for (const [k, v] of Object.entries(e)) {
    if (k === "duration_ms") {
      if (typeof v !== "number" || !Number.isSafeInteger(v) || v < 0 || v > MAX_DURATION_MS) {
        return "duration_ms is a whole number of milliseconds up to a day";
      }
      continue;
    }
    if (typeof v !== "string") return `${k} is a string`;
    if (isAddressLike(v)) return `${k} looks like an address`;
    if (!fits(k, v)) return `${k} is not an allowed value`;
  }
  return null;
}

/** Reads a whole batch, `{"events": [...]}`: one bad event refuses the batch.
 *  @param {unknown} body @returns {Read<Event[]>} */
export function readBatch(body) {
  if (!isObject(body)) return { error: "the body is an object" };
  const extra = extraField(body, ["events"]);
  if (extra) return { error: `field not allowed: ${extra}` };
  const events = body.events;
  if (!Array.isArray(events) || events.length === 0) return { error: "events is a list of at least one event" };
  if (events.length > MAX_EVENTS) return { error: `at most ${MAX_EVENTS} events a batch` };
  for (let i = 0; i < events.length; i++) {
    const why = checkEvent(events[i]);
    if (why) return { error: `event ${i}: ${why}` };
  }
  // Every event passed checkEvent: each is an Event.
  return { value: /** @type {Event[]} */ (events) };
}
