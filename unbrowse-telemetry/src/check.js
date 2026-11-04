// What both schemas check alike: the fields a node says of itself (its OS, its version, its install id, an error's
// class) and the small predicates every check is made of. ./event.js and ./report.js import them; neither owns them.

export const OSES = /** @type {const} */ (["macos", "linux", "windows", "other"]);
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

/** @typedef {(typeof OSES)[number]} Os */
/** @typedef {(typeof ERROR_CLASSES)[number]} ErrorClass */

/** Whether a value is a JSON object: not null, not a list.
 *  @param {unknown} v @returns {v is Record<string, unknown>} */
export function isObject(v) {
  return v !== null && typeof v === "object" && !Array.isArray(v);
}

/** Whether a value is one of `list`'s.
 *  @template {string} T @param {readonly T[]} list @param {unknown} v @returns {v is T} */
export function isOneOf(list, v) {
  return typeof v === "string" && /** @type {readonly string[]} */ (list).includes(v);
}

/** Whether a value is a whole number from 0 to `max`.
 *  @param {unknown} v @param {number} max @returns {v is number} */
export function isCount(v, max) {
  return Number.isSafeInteger(v) && /** @type {number} */ (v) >= 0 && /** @type {number} */ (v) <= max;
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
