// What an event may hold: the same lists the node checks against (unbrowse-node/app/src/telemetry.rs), kept in
// ../schema.json. Both sides' tests read that file, so neither list can drift from it. The lists and shapes events and
// reports share (the OS, the error class, the version, the install id) are defined here once; ./report.js imports them.
//
// Every module's checks speak the same way: `checkX(value)` returns the reason `value` is refused, or null; `readX(body)`
// returns `{ error }` or `{ value }`, the value ready to use.

/** One usage event, as the node sends it and D1 keeps it.
 *  @typedef {{ event: string, version: string, os: string, install_id: string, outcome: string,
 *              tool?: string, duration_ms?: number, error_class?: string }} Event */
/** @template T @typedef {{ error: string, value?: undefined } | { error?: undefined, value: T }} Read */

export const FIELDS = ["event", "version", "os", "install_id", "tool", "outcome", "duration_ms", "error_class"];
export const REQUIRED = ["event", "version", "os", "install_id", "outcome"];
export const EVENTS = ["node_start", "tool_call"];
export const EVENT_TOOLS = [
  "unbrowse_search",
  "unbrowse_do",
  "unbrowse_browse",
  "unbrowse_call",
  "/v1/routes",
  "/v1/do",
  "/v1/browse",
  "/v1/routes/{id}/call",
  "/v1/remote/call/{id}",
];
export const OUTCOMES = ["ok", "failed", "error"];
export const ERROR_CLASSES = [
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
];
export const OSES = ["macos", "linux", "windows", "other"];
export const MAX_DURATION_MS = 86_400_000;
export const MAX_EVENTS = 100;
export const MAX_BODY_BYTES = 65_536;

/** @type {Record<string, string[]>} */
const LISTS = { event: EVENTS, tool: EVENT_TOOLS, outcome: OUTCOMES, error_class: ERROR_CLASSES, os: OSES };

/** Whether a value is a JSON object: not null, not a list.
 *  @param {unknown} v @returns {v is Record<string, any>} */
export function isObject(v) {
  return v !== null && typeof v === "object" && !Array.isArray(v);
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

/** Whether a value looks like an address of any kind: a URL, a host, a host and port, an email or an IP address.
 *  @param {string} s */
export function urlLike(s) {
  if (/[:@?#\\\s]/.test(s)) return true;
  const labels = s.split(".");
  for (let i = 1; i < labels.length; i++) {
    if (/[A-Za-z0-9]$/.test(labels[i - 1]) && /^[A-Za-z]{2,}/.test(labels[i])) return true;
  }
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
  for (const k of Object.keys(e)) {
    if (!FIELDS.includes(k)) return `field not allowed: ${k}`;
  }
  for (const k of REQUIRED) {
    if (!(k in e)) return `missing field: ${k}`;
  }
  for (const [k, v] of Object.entries(e)) {
    if (k === "duration_ms") {
      if (!Number.isSafeInteger(v) || v < 0 || v > MAX_DURATION_MS) {
        return "duration_ms is a whole number of milliseconds up to a day";
      }
      continue;
    }
    if (typeof v !== "string") return `${k} is a string`;
    if (urlLike(v)) return `${k} looks like an address`;
    if (!fits(k, v)) return `${k} is not an allowed value`;
  }
  return null;
}

/** Reads a whole batch, `{"events": [...]}`: one bad event refuses the batch.
 *  @param {unknown} body @returns {Read<Event[]>} */
export function readBatch(body) {
  if (!isObject(body)) return { error: "the body is an object" };
  for (const k of Object.keys(body)) {
    if (k !== "events") return { error: `field not allowed: ${k}` };
  }
  const events = body.events;
  if (!Array.isArray(events) || events.length === 0) return { error: "events is a list of at least one event" };
  if (events.length > MAX_EVENTS) return { error: `at most ${MAX_EVENTS} events a batch` };
  for (let i = 0; i < events.length; i++) {
    const why = checkEvent(events[i]);
    if (why) return { error: `event ${i}: ${why}` };
  }
  return { value: events };
}
