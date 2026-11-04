// GitHub's issues API for the reports repository, with the Worker's token. Every call answers a tagged result, so a
// caller names the cause of a failure instead of telling `undefined` from `null`:
//
//   { ok: true, value }                GitHub answered 2xx with what was asked for, and `value` is it
//   { ok: false, reason: "unknown" }   the call didn't complete, or its 2xx answer can't be read: it may have happened
//   { ok: false, reason: "refused" }   GitHub answered, but not 2xx: it didn't happen
//   { ok: false, reason: "gone" }      GitHub answered 404 or 410: what was asked about isn't there (or can't be seen)

import { isObject } from "./check.js";

const API = "https://api.github.com";

/** @typedef {{ number: number, html_url: string }} Issue */
/** @typedef {"open" | "closed"} IssueState */
/** @typedef {"unknown" | "refused" | "gone"} Failure */
/** @template T @typedef {{ ok: true, value: T } | { ok: false, reason: Failure }} Result */
/** @typedef {(url: string, init: RequestInit) => Promise<Response>} Fetch */

/** @param {Failure} reason @returns {{ ok: false, reason: Failure }} */
const fail = (reason) => ({ ok: false, reason });

/** An issue GitHub described, or undefined when what it said isn't one (a whole number and a URL).
 *  @param {unknown} v @returns {Issue | undefined} */
function asIssue(v) {
  if (!isObject(v) || !Number.isSafeInteger(v.number) || typeof v.html_url !== "string") return undefined;
  return { number: /** @type {number} */ (v.number), html_url: v.html_url };
}

/** The client for `repo` (`owner/name`), calling through `fetcher` with `token`.
 *  @param {{ token: string, repo: string, fetcher: Fetch }} options */
export function github({ token, repo, fetcher }) {
  const issues = `${API}/repos/${repo}/issues`;

  /** One call, answered 2xx.
   *  @param {"GET" | "POST"} method @param {string} url @param {unknown} [body] @returns {Promise<Result<Response>>} */
  async function call(method, url, body) {
    try {
      const res = await fetcher(url, {
        method,
        headers: {
          authorization: `Bearer ${token}`,
          accept: "application/vnd.github+json",
          "content-type": "application/json",
          "user-agent": "unbrowse-report-relay",
          "x-github-api-version": "2022-11-28",
        },
        ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      });
      if (res.ok) return { ok: true, value: res };
      return fail(res.status === 404 || res.status === 410 ? "gone" : "refused");
    } catch {
      return fail("unknown");
    }
  }

  /** One call's JSON, read by `as` into what was asked for; `unknown` when the 2xx answer isn't that (`as` answers
   *  undefined).
   *  @template T
   *  @param {"GET" | "POST"} method @param {string} url @param {unknown} body @param {(v: unknown) => T | undefined} as
   *  @returns {Promise<Result<T>>} */
  async function callFor(method, url, body, as) {
    const got = await call(method, url, body);
    if (!got.ok) return got;
    /** @type {T | undefined} */
    let value;
    try {
      value = as(await got.value.json());
    } catch {
      value = undefined;
    }
    return value === undefined ? fail("unknown") : { ok: true, value };
  }

  return {
    /** @param {number} number @returns {Promise<Result<IssueState>>} */
    state(number) {
      return callFor("GET", `${issues}/${number}`, undefined, (v) => {
        const state = isObject(v) ? v.state : undefined;
        return state === "open" || state === "closed" ? state : undefined;
      });
    },

    /** The open issue whose body holds `fingerprint`, or null when there is none: for a problem whose issue may have
     *  been opened without its number being kept. Closed issues of the problem hold it too, so only open ones count.
     *  @param {string} fingerprint @returns {Promise<Result<Issue | null>>} */
    find(fingerprint) {
      const q = encodeURIComponent(`repo:${repo} is:issue is:open in:body ${fingerprint}`);
      return callFor("GET", `${API}/search/issues?q=${q}`, undefined, (v) => {
        if (!isObject(v) || !Array.isArray(v.items)) return undefined;
        for (const item of /** @type {unknown[]} */ (v.items)) {
          const issue = asIssue(item);
          if (issue && isObject(item) && typeof item.body === "string" && item.body.includes(fingerprint)) return issue;
        }
        return null;
      });
    },

    /** @param {{ title: string, body: string, labels: string[] }} issue @returns {Promise<Result<Issue>>} */
    open(issue) {
      return callFor("POST", issues, issue, asIssue);
    },

    /** @param {number} number @param {string} body @returns {Promise<Result<true>>} */
    async comment(number, body) {
      const got = await call("POST", `${issues}/${number}/comments`, { body });
      return got.ok ? { ok: true, value: true } : got;
    },
  };
}
