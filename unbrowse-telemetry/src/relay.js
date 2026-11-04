// POST /v1/reports: an agent's bug report becomes an issue in REPORTS_REPO (unbrowse-ai/unbrowse), filed with
// GITHUB_TOKEN, a Worker secret. Its text is scrubbed again (./report.js), whatever the node did.
//
// Reports of one problem (one fingerprint) share one issue: the first opens it, later ones bump its count and add a
// comment that says only the count, at most once a day per issue and at most COMMENTS_PER_DAY a day in all. A problem
// whose issue was closed, or is gone, opens its next one. D1 keeps the fingerprint, its issue and its counts, and a
// count of reports per install per day under a hash of the install id and the day (./store.js); never a report's
// text, which lives only in the public issue.
//
// The install id is the sender's own word, so the per-install limit only slows an honest node: the daily caps on the
// issues and comments the relay tries hold whatever ids are sent, and a rate limit by IP at Cloudflare's edge (README)
// slows one sender, without the worker ever seeing the IP.

import { github } from "./github.js";
import { answer, readJson } from "./http.js";
import { issueBody, issueTitle, seenAgainBody } from "./issue.js";
import { MAX_REPORT_BYTES, fingerprint, readReport } from "./report.js";
import { reportStore } from "./store.js";

/** @typedef {import("./report.js").Report} Report */
/** @typedef {import("./github.js").Issue} Issue */
/** @typedef {import("./github.js").Fetch} Fetch */
/** @typedef {import("./store.js").Problem} Problem */
/** @typedef {import("./store.js").Counts} Counts */
/** The counts an issue is opened with; its comment day is the day it opens.
 *  @typedef {Omit<Counts, "last_comment_day">} OpenCounts */
/** @typedef {ReturnType<typeof github>} GitHub */
/** @typedef {ReturnType<typeof reportStore>} Store */
/** What became of a report, before it is an answer: `filed`, it opened an issue (201); `known`, its problem's issue
 *  counted it (200); `held`, its problem's issue is being opened (202); `limited`, a day's limit is reached (429);
 *  `unfiled`, GitHub didn't take it (502), and `mayExist` when it may have, so the claim stays for GitHub to be asked;
 *  `unkept`, D1 couldn't count the try (503).
 *  @typedef {{ is: "filed" | "known", issue: Issue, reports: number }
 *          | { is: "held", reports: number }
 *          | { is: "limited" | "unkept", why: string }
 *          | { is: "unfiled", why: string, mayExist: boolean }} Outcome */
/** What filing one report works with; the store says the day.
 *  @typedef {{ store: Store, gh: GitHub, report: Report, fp: string, installId: string }} Filing */

export const PER_INSTALL_PER_DAY = 20;
export const NEW_ISSUES_PER_DAY = 30;
export const COMMENTS_PER_DAY = 100;

const DAY_MS = 86_400_000;
const LABEL = "agent-report";
const NO_GITHUB_SEARCH = "GitHub couldn't be asked; the node tries later";
const NO_GITHUB_ISSUE = "GitHub didn't take the issue; the node tries later";
const ISSUE_CAP = "the relay has tried to open as many issues as it does in a day; the node tries tomorrow";
const NO_D1 = "D1 failed; the node tries later";

/** Whether an outcome means no issue was opened, for certain: the claim behind it can go.
 *  @param {Outcome} outcome */
const surelyUnopened = (outcome) => outcome.is === "limited" || outcome.is === "unkept" || (outcome.is === "unfiled" && !outcome.mayExist);

/** Opens the problem's issue, within the day's cap, and keeps its number with `counts`. `previous`: the closed issue
 *  it follows.
 *  @param {Filing} f @param {number | null} previous @param {OpenCounts} counts @returns {Promise<Outcome>} */
async function openIssue({ store, gh, report, fp }, previous, counts) {
  let tried;
  try {
    tried = await store.countIssueAttempt();
  } catch {
    return { is: "unkept", why: NO_D1 };
  }
  if (tried > NEW_ISSUES_PER_DAY) return { is: "limited", why: ISSUE_CAP };
  const opened = await gh.open({ title: issueTitle(report), body: issueBody(report, fp, previous), labels: [LABEL, report.kind] });
  if (!opened.ok) return { is: "unfiled", why: NO_GITHUB_ISSUE, mayExist: opened.reason === "unknown" };
  await store.record(fp, opened.value, { ...counts, last_comment_day: store.day });
  return { is: "filed", issue: opened.value, reports: counts.reports };
}

/** Opens the issue of a problem that is only a claim. If it surely wasn't opened, the claim goes; if it may have
 *  been, the claim stays, and GitHub is asked for it on a later day before another is opened.
 *  @param {Filing} f @param {OpenCounts} counts */
async function openForClaim(f, counts) {
  const outcome = await openIssue(f, null, counts);
  if (surelyUnopened(outcome)) await f.store.release(f.fp);
  return outcome;
}

/** Opens the next issue of a problem whose issue was closed (`previous`, the issue it follows) or is gone (null). The
 *  problem goes back to a claim first, so a report racing this one is held, and an issue that may have been opened
 *  is looked for later like any other claim's. If it surely wasn't opened, the problem keeps its old issue.
 *  @param {Filing} f @param {Problem & { issue: Issue }} problem @param {number | null} previous
 *  @returns {Promise<Outcome>} */
async function openNextIssue(f, problem, previous) {
  if (!(await f.store.reclaim(f.fp, problem.issue))) return { is: "held", reports: problem.reports };
  const outcome = await openIssue(f, previous, { reports: 1, first_day: f.store.day });
  if (surelyUnopened(outcome)) await f.store.record(f.fp, problem.issue, problem);
  return outcome;
}

/** The issue of a problem that is only a claim of an earlier day (its number lost, or its opening unanswered): GitHub
 *  is asked for it before another is opened, by one report a day; one never opened is opened with the problem's
 *  count. Answers the issue, or what became of the report if there is none to count it on.
 *  @param {Filing} f @param {Problem} problem @returns {Promise<{ issue: Issue } | { outcome: Outcome }>} */
async function issueOfClaim(f, problem) {
  const { store, gh, fp } = f;
  const held = { outcome: /** @type {Outcome} */ ({ is: "held", reports: problem.reports }) };
  // Claimed today, or asked about today: its issue is being opened, or looked for, by another report.
  if (problem.first_day >= store.day || !(await store.takeClaim(fp))) return held;
  const found = await gh.find(fp);
  if (!found.ok) return { outcome: { is: "unfiled", why: NO_GITHUB_SEARCH, mayExist: true } };
  if (!found.value) return { outcome: await openForClaim(f, { reports: problem.reports, first_day: problem.first_day }) };
  await store.record(fp, found.value, problem);
  return { issue: found.value };
}

/** Counts a report on its problem's issue: a comment, at most once a day and within the day's cap; or, if the issue
 *  was closed (fixed, or not a bug) or is gone (deleted or moved), the problem's next issue, never a comment on the
 *  old one. A state GitHub didn't give for another reason is read as open.
 *  @param {Filing} f @param {Problem & { issue: Issue }} problem @returns {Promise<Outcome>} */
async function countOnIssue(f, problem) {
  const { store, gh, report, fp } = f;
  const { issue } = problem;
  if (problem.last_comment_day < store.day) {
    const state = await gh.state(issue.number);
    if (state.ok && state.value === "closed") return openNextIssue(f, problem, issue.number);
    if (!state.ok && state.reason === "gone") return openNextIssue(f, problem, null);
    // A comment D1 couldn't count is not made: the report is counted on the issue either way.
    const tried = await store.countCommentAttempt().catch(() => Infinity);
    if (tried <= COMMENTS_PER_DAY) {
      const comment = await gh.comment(issue.number, seenAgainBody(report, problem.reports));
      if (comment.ok) await store.markCommentedToday(fp);
    }
  }
  return { is: "known", issue, reports: problem.reports };
}

/** Files one report: within the install's daily limit, counts it on its problem, then opens the problem's issue,
 *  counts it there, or holds it.
 *  @param {Filing} f @returns {Promise<Outcome>} */
export async function fileReport(f) {
  const { store, report, fp, installId } = f;
  await store.forgetEarlierDays();
  if ((await store.countReport(installId)) > PER_INSTALL_PER_DAY) {
    return { is: "limited", why: `at most ${PER_INSTALL_PER_DAY} reports an install a day` };
  }
  const problem = await store.countProblemReport(fp, report.kind);
  if (problem.reports === 1) return openForClaim(f, { reports: 1, first_day: store.day });
  const got = problem.issue ? { issue: problem.issue } : await issueOfClaim(f, problem);
  if ("outcome" in got) return got.outcome;
  return countOnIssue(f, { ...problem, issue: got.issue });
}

/** The answer the node is given for what became of its report.
 *  @param {Outcome} outcome @param {string} fp */
function answerFor(outcome, fp) {
  switch (outcome.is) {
    case "filed":
    case "known": {
      const isNew = outcome.is === "filed";
      return answer(isNew ? 201 : 200, { issue: outcome.issue.html_url, number: outcome.issue.number, new: isNew, reports: outcome.reports, fingerprint: fp });
    }
    case "held":
      return answer(202, { issue: null, number: null, new: false, reports: outcome.reports, fingerprint: fp });
    case "limited":
      return answer(429, { error: outcome.why });
    case "unfiled":
      return answer(502, { error: outcome.why });
    case "unkept":
      return answer(503, { error: outcome.why });
  }
}

/** Takes one report: 201, 200 or 202 when its problem's issue has it; 400, 405, 413 or 415 when it is refused; 429 at
 *  a limit, 502 when GitHub didn't take it, 503 when reports aren't set up or D1 failed. The node keeps what it can
 *  send later.
 *  @param {Request} request @param {import("./types.js").Env} env
 *  @param {{ now: number, fetcher: Fetch }} world */
export async function relay(request, env, { now, fetcher }) {
  const read = await readJson(request, { limit: MAX_REPORT_BYTES, post: "POST a report", per: "a report" });
  if (read.error !== undefined) return read.error;
  const sent = readReport(read.value);
  if (sent.error !== undefined) return answer(400, { error: sent.error });
  if (!env.GITHUB_TOKEN || !env.REPORTS_REPO) return answer(503, { error: "reports aren't taken yet; the node keeps it and tries later" });

  const { report, installId } = sent.value;
  const fp = await fingerprint(report);
  try {
    const outcome = await fileReport({
      store: reportStore(env.TELEMETRY_DB, Math.floor(now / DAY_MS)),
      gh: github({ token: env.GITHUB_TOKEN, repo: env.REPORTS_REPO, fetcher }),
      report,
      fp,
      installId,
    });
    return answerFor(outcome, fp);
  } catch {
    // D1 failed a read, a count or a take (the worker logs nothing, by design). Anything already counted for this
    // report is counted again when the node retries.
    return answer(503, { error: NO_D1 });
  }
}
