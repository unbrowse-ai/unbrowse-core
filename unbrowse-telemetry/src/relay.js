// POST /v1/reports: an agent's bug report becomes an issue in REPORTS_REPO (unbrowse-ai/unbrowse), filed with
// GITHUB_TOKEN, a Worker secret. Its text is scrubbed again (./report.js), whatever the node did.
//
// Reports of one problem (one fingerprint) share one issue: the first opens it, later ones bump its count and add a
// comment that says only the count, at most once a day per issue and at most COMMENTS_PER_DAY a day in all. A problem
// whose issue was closed opens a new one. D1 keeps the fingerprint, its issue and its counts, and a count of reports
// per install per day under a hash of the install id and the day (./store.js); never a report's text, which lives
// only in the public issue.
//
// The install id is the sender's own word, so the per-install limit only slows an honest node: the daily caps on new
// issues and comments hold whatever ids are sent, and a rate limit by IP at Cloudflare's edge (README) slows one
// sender, without the worker ever seeing the IP.

import { DEFAULT_REPO, github } from "./github.js";
import { answer, readJson } from "./http.js";
import { issueBody, seenAgainBody, title } from "./issue.js";
import { COMMENTS_PER_DAY, MAX_BODY_BYTES, NEW_ISSUES_PER_DAY, PER_INSTALL_PER_DAY, fingerprint, readReport, sha256hex } from "./report.js";
import { reportStore } from "./store.js";

/** @typedef {import("./report.js").Report} Report */
/** @typedef {import("./github.js").Issue} Issue */
/** @typedef {import("./github.js").Fetch} Fetch */
/** @typedef {ReturnType<typeof github>} GitHub */
/** @typedef {ReturnType<typeof reportStore>} Store */
/** The bindings reports need: wrangler.jsonc's `TELEMETRY_DB` and `REPORTS_REPO`, and the `GITHUB_TOKEN` secret.
 *  @typedef {{ TELEMETRY_DB?: import("./store.js").Database, GITHUB_TOKEN?: string, REPORTS_REPO?: string }} Env */
/** What became of a report, before it is an answer: `filed`, it opened an issue (201); `known`, its problem's issue
 *  counted it (200); `held`, its problem's issue is being opened (202); `limited`, a day's limit is reached (429);
 *  `unfiled`, GitHub didn't take it (502), and `mayExist` when the request that would have opened it didn't complete.
 *  @typedef {{ is: "filed" | "known", issue: Issue, reports: number }
 *          | { is: "held", reports: number }
 *          | { is: "limited", why: string }
 *          | { is: "unfiled", why: string, mayExist: boolean }} Outcome */

const DAY_MS = 86_400_000;
const LABEL = "agent-report";
const NO_GITHUB_SEARCH = "GitHub couldn't be asked; the node tries later";
const NO_GITHUB_ISSUE = "GitHub didn't take the issue; the node tries later";
const ISSUE_CAP = "the relay has opened as many issues as it opens in a day; the node tries tomorrow";

/** What filing one report works with.
 *  @typedef {{ store: Store, gh: GitHub, report: Report, fp: string, installKey: string, day: number }} Filing */

/** Opens the problem's issue, within the day's cap, and keeps its number with `counts`. `previous`: the closed issue
 *  it follows. An issue opened is the problem's whatever D1 does next: a failed write leaves a claim GitHub is asked
 *  about later, never a second issue.
 *  @param {Filing} f @param {number | null} previous @param {{ reports: number, first_day: number }} counts
 *  @returns {Promise<Outcome>} */
async function openIssue({ store, gh, report, fp, day }, previous, counts) {
  if ((await store.issueOpened()) > NEW_ISSUES_PER_DAY) return { is: "limited", why: ISSUE_CAP };
  const opened = await gh.open({ title: title(report), body: issueBody(report, fp, previous), labels: [LABEL, report.kind] });
  if (!opened.ok) return { is: "unfiled", why: NO_GITHUB_ISSUE, mayExist: opened.reason === "unreachable" };
  await store.record(fp, opened.value, { ...counts, last_comment_day: day }).catch(() => {});
  return { is: "filed", issue: opened.value, reports: counts.reports };
}

/** Opens the issue of a problem D1 holds no issue for. On failure its claim is let go, unless the request may have
 *  opened it: then the claim stays, for GitHub to be asked later.
 *  @param {Filing} f @param {{ reports: number, first_day: number }} counts */
async function openUnclaimed(f, counts) {
  const outcome = await openIssue(f, null, counts);
  if (outcome.is === "limited" || (outcome.is === "unfiled" && !outcome.mayExist)) await f.store.release(f.fp);
  return outcome;
}

/** Files one report: opens its problem's issue, counts it there, or holds it, within the day's limits.
 *  @param {Filing} f @returns {Promise<Outcome>} */
export async function fileReport(f) {
  const { store, gh, report, fp, installKey, day } = f;
  await store.forgetEarlierDays();
  if ((await store.reportsFrom(installKey)) > PER_INSTALL_PER_DAY) {
    return { is: "limited", why: `at most ${PER_INSTALL_PER_DAY} reports an install a day` };
  }

  let problem = await store.claim(fp, report.kind);
  if (problem.reports === 1) return openUnclaimed(f, { reports: 1, first_day: day });

  if (problem.issue_number === 0) {
    // Claimed today: its issue is being opened, or was, by the report that claimed it.
    if (problem.first_day >= day) return { is: "held", reports: problem.reports };
    // Claimed on an earlier day and never given its number: the issue may have been opened and its number lost, so
    // GitHub is asked before another is opened. One that was never opened keeps the problem's count.
    const found = await gh.find(fp);
    if (!found.ok) return { is: "unfiled", why: NO_GITHUB_SEARCH, mayExist: true };
    if (!found.value) return openUnclaimed(f, { reports: problem.reports, first_day: problem.first_day });
    await store.record(fp, found.value, problem);
    problem = { ...problem, issue_number: found.value.number, issue_url: found.value.html_url };
  }

  const issue = { number: problem.issue_number, html_url: problem.issue_url };
  if (problem.last_comment_day < day) {
    const state = await gh.state(issue.number);
    // Closed means fixed, or not a bug: the problem seen again is a new issue, pointing at the old one, never a
    // comment on it. If it can't be opened, the node is told so, and tries later.
    if (state.ok && state.value === "closed") return openIssue(f, issue.number, { reports: 1, first_day: day });
    if ((await store.commentMade()) <= COMMENTS_PER_DAY) {
      const commented = await gh.comment(issue.number, seenAgainBody(report, problem.reports));
      if (commented.ok) await store.commented(fp);
    }
  }
  return { is: "known", issue, reports: problem.reports };
}

/** The answer the node is given for what became of its report.
 *  @param {Outcome} outcome @param {string} fp */
function answerFor(outcome, fp) {
  switch (outcome.is) {
    case "filed":
      return answer(201, { issue: outcome.issue.html_url, number: outcome.issue.number, new: true, reports: outcome.reports, fingerprint: fp });
    case "known":
      return answer(200, { issue: outcome.issue.html_url, number: outcome.issue.number, new: false, reports: outcome.reports, fingerprint: fp });
    case "held":
      return answer(202, { issue: null, new: false, reports: outcome.reports, fingerprint: fp });
    case "limited":
      return answer(429, { error: outcome.why });
    case "unfiled":
      return answer(502, { error: outcome.why });
  }
}

/** Takes one report: 201, 200 or 202 when its problem's issue has it; 400, 413 or 415 when it is refused; 429 at a
 *  limit, 502 when GitHub didn't take it, 503 when reports aren't set up or D1 is down. The node keeps what it can
 *  send later.
 *  @param {Request} request @param {Env} env @param {number} now @param {Fetch} fetcher */
export async function relay(request, env, now, fetcher) {
  const read = await readJson(request, { limit: MAX_BODY_BYTES, post: "POST a report", per: "a report" });
  if (read.refused) return read.refused;
  const sent = readReport(read.body);
  if (sent.error !== undefined) return answer(400, { error: sent.error });
  if (!env.GITHUB_TOKEN || !env.TELEMETRY_DB) return answer(503, { error: "reports aren't taken yet; the node keeps it and tries later" });

  const { report, installId } = sent.value;
  const fp = await fingerprint(report);
  const day = Math.floor(now / DAY_MS);
  try {
    const outcome = await fileReport({
      store: reportStore(env.TELEMETRY_DB, day),
      gh: github({ token: env.GITHUB_TOKEN, repo: env.REPORTS_REPO || DEFAULT_REPO, fetcher }),
      report,
      fp,
      installKey: await sha256hex(`${installId}:${day}`),
      day,
    });
    return answerFor(outcome, fp);
  } catch {
    return answer(503, { error: "not kept; the node tries later" });
  }
}
