// GitHub's issues API for the reports repository, with the Worker's token. Every call answers a tagged result, so a
// caller names the cause of a failure instead of telling `undefined` from `null`:
//
//   { ok: true, value }                    GitHub answered 2xx, and `value` is what it said
//   { ok: false, reason: "unreachable" }   the call didn't complete: it may have happened
//   { ok: false, reason: "refused" }       GitHub answered, but not 2xx or not what was asked for: it didn't happen

const API = "https://api.github.com";
/** Where reports go when wrangler.jsonc's `REPORTS_REPO` isn't set. */
export const DEFAULT_REPO = "unbrowse-ai/unbrowse";

/** @typedef {{ number: number, html_url: string }} Issue */
/** @typedef {"unreachable" | "refused"} Failure */
/** @template T @typedef {{ ok: true, value: T } | { ok: false, reason: Failure }} Result */
/** @typedef {(url: string, init: RequestInit) => Promise<Response>} Fetch */

/** @param {Failure} reason @returns {{ ok: false, reason: Failure }} */
const fail = (reason) => ({ ok: false, reason });

/** An issue GitHub described, or null when what it said isn't one.
 *  @param {any} v @returns {Issue | null} */
function asIssue(v) {
  return v && Number.isSafeInteger(v.number) ? { number: v.number, html_url: v.html_url } : null;
}

/** The client for `repo`, calling through `fetcher` with `token`.
 *  @param {{ token: string, repo: string, fetcher: Fetch }} options */
export function github({ token, repo, fetcher }) {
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
      return res.ok ? { ok: true, value: res } : fail("refused");
    } catch {
      return fail("unreachable");
    }
  }

  /** One call's JSON, when it answered 2xx with JSON.
   *  @param {"GET" | "POST"} method @param {string} url @param {unknown} [body] @returns {Promise<Result<any>>} */
  async function callJson(method, url, body) {
    const got = await call(method, url, body);
    if (!got.ok) return got;
    try {
      return { ok: true, value: await got.value.json() };
    } catch {
      return fail("refused");
    }
  }
  const issues = `${API}/repos/${repo}/issues`;

  return {
    /** An issue's state: `open` or `closed`.
     *  @param {number} number @returns {Promise<Result<string>>} */
    async state(number) {
      const got = await callJson("GET", `${issues}/${number}`);
      return got.ok ? { ok: true, value: String(got.value?.state) } : got;
    },

    /** The issue whose body holds `fingerprint`, or null when there is none: for a problem whose issue may have been
     *  opened without its number being kept.
     *  @param {string} fingerprint @returns {Promise<Result<Issue | null>>} */
    async find(fingerprint) {
      const q = encodeURIComponent(`repo:${repo} is:issue in:body ${fingerprint}`);
      const got = await callJson("GET", `${API}/search/issues?q=${q}`);
      if (!got.ok) return got;
      const hit = (got.value?.items || []).find((/** @type {any} */ i) => asIssue(i) && String(i.body || "").includes(fingerprint));
      return { ok: true, value: hit ? asIssue(hit) : null };
    },

    /** Opens an issue.
     *  @param {{ title: string, body: string, labels: string[] }} issue @returns {Promise<Result<Issue>>} */
    async open(issue) {
      const got = await callJson("POST", issues, issue);
      if (!got.ok) return got;
      const opened = asIssue(got.value);
      return opened ? { ok: true, value: opened } : fail("refused");
    },

    /** Comments on an issue.
     *  @param {number} number @param {string} body @returns {Promise<Result<Response>>} */
    comment(number, body) {
      return call("POST", `${issues}/${number}/comments`, { body });
    },
  };
}
