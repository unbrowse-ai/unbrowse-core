// What D1 keeps for reports (../schema.sql: `report_issues`, `report_limits`): each problem's issue and counts, and
// today's counters. Never a report's text, which lives only in the public issue, and never an install id: an install's
// count is kept under sha256(install_id:day), so it can't be followed from one day to the next.

import { sha256hex } from "./hash.js";

/** @typedef {import("./types.js").Database} Database */
/** @typedef {import("./types.js").Statement} Statement */
/** @typedef {import("./github.js").Issue} Issue */
/** A problem's counts: its reports so far, the day of its first, and the last day the relay went to GitHub for it (to
 *  open its issue, comment on it, or look for a claim's issue; -1: not yet). D1's column for that day is named
 *  last_comment_day, from before claims were looked for; renaming it needs a migration the schema doesn't have.
 *  @typedef {{ reports: number, first_day: number, last_github_day: number }} Counts */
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
// The takes are conditional, so of two reports racing for a problem, one gets it.
// A problem back from its issue (closed or gone), to open its next one: only while the row still names that issue.
const RECLAIM = `UPDATE report_issues SET issue_number = 0, issue_url = '', reports = 1, first_day = ?, last_comment_day = -1
  WHERE fingerprint = ? AND issue_number = ? RETURNING fingerprint`;
// An earlier day's claim, taken for today to ask GitHub for its issue: a later report today is then held.
const TAKE_CLAIM = `UPDATE report_issues SET last_comment_day = ?
  WHERE fingerprint = ? AND issue_number = 0 AND first_day < ? AND last_comment_day < ? RETURNING fingerprint`;
// An issue's comment for today, taken before it is made: a later report today is only counted.
const TAKE_COMMENT_DAY = `UPDATE report_issues SET last_comment_day = ?
  WHERE fingerprint = ? AND issue_number = ? AND last_comment_day < ? RETURNING fingerprint`;
const RELEASE = "DELETE FROM report_issues WHERE fingerprint = ? AND issue_number = 0";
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
 *  of a problem's report and the takes throw when D1 does. The bookkeeping (`forgetEarlierDays`, `record`, `release`)
 *  never throws: a write lost leaves a row the next report corrects (an earlier day's counters, deleted next time; an
 *  issue's number, found again by its fingerprint; a claim, let go or looked for again).
 *  @param {Database} db @param {number} day */
export function reportStore(db, day) {
  /** One more on today's counter `key`.
   *  @param {string} key @returns {Promise<number>} */
  async function bump(key) {
    return Number((await upserted(db.prepare(BUMP).bind(key, day))).count);
  }

  return {
    day,

    async forgetEarlierDays() {
      await runTwice(db.prepare(FORGET_BEFORE).bind(day));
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
     *  @param {string} fp @param {import("./report.js").Kind} kind @returns {Promise<Problem>} */
    async countProblemReport(fp, kind) {
      const row = await upserted(db.prepare(COUNT_PROBLEM).bind(fp, kind, day, day));
      const number = Number(row.issue_number);
      return {
        issue: number === 0 ? null : { number, html_url: String(row.issue_url) },
        reports: Number(row.reports),
        first_day: Number(row.first_day),
        last_github_day: Number(row.last_comment_day),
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
    async record(fp, issue, { reports, first_day, last_github_day }) {
      await runTwice(db.prepare(RECORD).bind(issue.number, issue.html_url, reports, first_day, last_github_day, fp));
    },

    /** Lets go of a claim whose issue was never opened.
     *  @param {string} fp */
    async release(fp) {
      await runTwice(db.prepare(RELEASE).bind(fp));
    },

    /** Takes today's comment on `issue`. False when today's is taken: another report made it, or is making it.
     *  @param {string} fp @param {Issue} issue @returns {Promise<boolean>} */
    takeCommentDay(fp, issue) {
      return matched(db.prepare(TAKE_COMMENT_DAY).bind(day, fp, issue.number, day));
    },
  };
}
