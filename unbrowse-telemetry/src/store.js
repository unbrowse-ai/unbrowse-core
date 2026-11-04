// What D1 keeps for reports (../schema.sql: `report_issues`, `report_limits`): each problem's issue and counts, and
// today's counters. Never a report's text, which lives only in the public issue, and never an install id: an install's
// count is kept under sha256(install_id:day), so it can't be followed from one day to the next.

import { sha256hex } from "./hash.js";

/** @typedef {import("./types.js").Database} Database */
/** @typedef {import("./types.js").Statement} Statement */
/** @typedef {import("./github.js").Issue} Issue */
/** A problem's counts: its reports so far, the day of its first, and the last day its issue got a comment (-1: none;
 *  for a claim, the last day GitHub was asked for its issue).
 *  @typedef {{ reports: number, first_day: number, last_comment_day: number }} Counts */
/** A problem as D1 holds it: its counts, and its issue, or null while the issue is being opened (or its number was
 *  lost). D1 writes that null as issue number 0; nothing outside this module sees the 0.
 *  @typedef {Counts & { issue: Issue | null }} Problem */

const BUMP = `INSERT INTO report_limits (key, day, count) VALUES (?, ?, 1)
  ON CONFLICT (key) DO UPDATE SET count = count + 1 RETURNING count`;
const COUNT_PROBLEM = `INSERT INTO report_issues (fingerprint, kind, issue_number, issue_url, reports, first_day, last_day, last_comment_day)
  VALUES (?, ?, 0, '', 1, ?, ?, -1)
  ON CONFLICT (fingerprint) DO UPDATE SET reports = reports + 1, last_day = excluded.last_day
  RETURNING issue_number, issue_url, reports, first_day, last_comment_day`;
const RECORD = "UPDATE report_issues SET issue_number = ?, issue_url = ?, reports = ?, first_day = ?, last_comment_day = ? WHERE fingerprint = ?";
// The two takes are conditional, so of two reports racing for a problem, one gets it.
// A problem back from its issue (closed or gone), to open its next one: only while the row still names that issue.
const RECLAIM = `UPDATE report_issues SET issue_number = 0, issue_url = '', reports = 1, first_day = ?, last_comment_day = -1
  WHERE fingerprint = ? AND issue_number = ? RETURNING fingerprint`;
// An earlier day's claim, taken for today to ask GitHub for its issue: a later report today is then held. A claim has
// no issue to comment on, so its last_comment_day holds the last day GitHub was asked instead (-1: never).
const TAKE_CLAIM = `UPDATE report_issues SET last_comment_day = ?
  WHERE fingerprint = ? AND issue_number = 0 AND first_day < ? AND last_comment_day < ? RETURNING fingerprint`;
const RELEASE = "DELETE FROM report_issues WHERE fingerprint = ? AND issue_number = 0";
const COMMENTED = "UPDATE report_issues SET last_comment_day = ? WHERE fingerprint = ?";
// By report_limits_by_day, not by reading the table.
const FORGET_BEFORE = "DELETE FROM report_limits WHERE day < ?";

/** Runs a statement, once more if the first try fails; never throws.
 *  @param {Statement} stmt */
async function runTwice(stmt) {
  const ran = () => stmt.run().then(() => true, () => false);
  if (!(await ran())) await ran();
}

/** The row an upsert answers: `INSERT … ON CONFLICT … RETURNING` (BUMP, COUNT_PROBLEM) always answers one.
 *  @param {Statement} stmt */
async function upserted(stmt) {
  const got = await stmt.first();
  if (!got) throw new Error("D1 answered no row");
  return got;
}

/** Whether a conditional statement with RETURNING matched its row.
 *  @param {Statement} stmt */
async function matched(stmt) {
  return (await stmt.first()) !== null;
}

/** The reports' tables in `db`, for `day` (days since the epoch, UTC).
 *
 *  The counters are taken before the work they count: a report, an issue the relay tries to open, a comment it tries
 *  to make. Each answers the count so far, this one included, for the caller to hold against its cap. They, the count
 *  of a problem's report and the two takes throw when D1 does. The bookkeeping after them (`record`, `release`,
 *  `markCommentedToday`) never throws: the issue exists (or doesn't) whatever D1 does, and a write lost leaves a row
 *  the next report of the problem corrects.
 *  @param {Database} db @param {number} day */
export function reportStore(db, day) {
  /** One more on today's counter `key`.
   *  @param {string} key @returns {Promise<number>} */
  async function bump(key) {
    return Number((await upserted(db.prepare(BUMP).bind(key, day))).count);
  }

  return {
    /** The day this store counts in. */
    day,

    async forgetEarlierDays() {
      await db.prepare(FORGET_BEFORE).bind(day).run();
    },

    /** One more report today from the install `installId`.
     *  @param {string} installId @returns {Promise<number>} */
    async countReport(installId) {
      return bump(await sha256hex(`${installId}:${day}`));
    },

    /** One more issue the relay tries to open today, by everyone.
     *  @returns {Promise<number>} */
    countIssueAttempt() {
      return bump(`issues:${day}`);
    },

    /** One more comment the relay tries to make today, by everyone.
     *  @returns {Promise<number>} */
    countCommentAttempt() {
      return bump(`comments:${day}`);
    },

    /** One more report of the problem `fp`, its row made for the first: the problem as it stands now.
     *  @param {string} fp @param {string} kind @returns {Promise<Problem>} */
    async countProblemReport(fp, kind) {
      const row = await upserted(db.prepare(COUNT_PROBLEM).bind(fp, kind, day, day));
      const number = Number(row.issue_number);
      return {
        issue: number === 0 ? null : { number, html_url: String(row.issue_url) },
        reports: Number(row.reports),
        first_day: Number(row.first_day),
        last_comment_day: Number(row.last_comment_day),
      };
    },

    /** Takes the problem back from `issue`, as a claim of today, to open its next issue. False when the row no longer
     *  names that issue: another report took it first.
     *  @param {string} fp @param {Issue} issue @returns {Promise<boolean>} */
    reclaim(fp, issue) {
      return matched(db.prepare(RECLAIM).bind(day, fp, issue.number));
    },

    /** Takes an earlier day's claim for today, to ask GitHub for its issue. False when it is no longer an earlier
     *  day's claim: another report took it first.
     *  @param {string} fp @returns {Promise<boolean>} */
    takeClaim(fp) {
      return matched(db.prepare(TAKE_CLAIM).bind(day, fp, day, day));
    },

    /** Keeps the problem's issue with its counts.
     *  @param {string} fp @param {Issue} issue @param {Counts} counts */
    async record(fp, issue, { reports, first_day, last_comment_day }) {
      await runTwice(db.prepare(RECORD).bind(issue.number, issue.html_url, reports, first_day, last_comment_day, fp));
    },

    /** Lets go of a claim whose issue was never opened.
     *  @param {string} fp */
    async release(fp) {
      await runTwice(db.prepare(RELEASE).bind(fp));
    },

    /** @param {string} fp */
    async markCommentedToday(fp) {
      await runTwice(db.prepare(COMMENTED).bind(day, fp));
    },
  };
}
