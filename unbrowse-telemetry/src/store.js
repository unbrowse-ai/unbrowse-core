// What D1 keeps for reports (../schema.sql: `report_issues`, `report_limits`): each problem's issue and counts, and
// today's counters. Never a report's text, which lives only in the public issue, and never an install id: an install's
// count is kept under sha256(install_id:day), so it can't be followed from one day to the next.

import { sha256hex } from "./hash.js";

/** @typedef {import("./types.js").Database} Database */
/** @typedef {import("./types.js").Statement} Statement */
/** A problem's row in `report_issues`, as a claim returns it. `issue_number` is 0 while its issue is being opened, or
 *  when the number was lost.
 *  @typedef {{ issue_number: number, issue_url: string, reports: number, first_day: number, last_comment_day: number }} Problem */
/** What a problem's row says of its issue: the counts kept with the issue's number.
 *  @typedef {Pick<Problem, "reports" | "first_day" | "last_comment_day">} Counts */

const BUMP = `INSERT INTO report_limits (key, day, count) VALUES (?, ?, 1)
  ON CONFLICT (key) DO UPDATE SET count = count + 1 RETURNING count`;
const CLAIM = `INSERT INTO report_issues (fingerprint, kind, issue_number, issue_url, reports, first_day, last_day, last_comment_day)
  VALUES (?, ?, 0, '', 1, ?, ?, -1)
  ON CONFLICT (fingerprint) DO UPDATE SET reports = reports + 1, last_day = excluded.last_day
  RETURNING issue_number, issue_url, reports, first_day, last_comment_day`;
const RECORD = "UPDATE report_issues SET issue_number = ?, issue_url = ?, reports = ?, first_day = ?, last_comment_day = ? WHERE fingerprint = ?";
// Takes a problem back from its issue, only if the row still names that issue: of two reports racing, one gets it.
const RECLAIM = `UPDATE report_issues SET issue_number = 0, issue_url = '', reports = 1, first_day = ?, last_comment_day = -1
  WHERE fingerprint = ? AND issue_number = ? RETURNING fingerprint`;
const RELEASE = "DELETE FROM report_issues WHERE fingerprint = ? AND issue_number = 0";
const COMMENTED = "UPDATE report_issues SET last_comment_day = ? WHERE fingerprint = ?";
// By report_limits_by_day, not by reading the table.
const FORGET_BEFORE = "DELETE FROM report_limits WHERE day < ?";

/** Runs a statement, once more if it fails the first time; true when it ran.
 *  @param {Statement} stmt */
async function runTwice(stmt) {
  for (let attempt = 0; attempt < 2; attempt++) {
    try {
      await stmt.run();
      return true;
    } catch {
      // tried again, then given up
    }
  }
  return false;
}

/** The first row a statement answers; a statement with RETURNING always answers one.
 *  @param {Statement} stmt */
async function row(stmt) {
  const got = await stmt.first();
  if (!got) throw new Error("D1 answered no row");
  return got;
}

/** The reports' tables in `db`, for `day` (days since the epoch, UTC).
 *
 *  The counters are taken before the work they count: a report, an issue the relay tries to open, a comment it tries
 *  to make. Each answers the count so far, this one included, for the caller to hold against its cap.
 *
 *  The writes after a report is counted are bookkeeping, and never fail the report: the issue exists (or doesn't)
 *  whatever D1 does, and a write lost leaves a row that the next report of the problem corrects.
 *  @param {Database} db @param {number} day */
export function reportStore(db, day) {
  /** One more on today's counter `key`.
   *  @param {string} key @returns {Promise<number>} */
  async function bump(key) {
    return Number((await row(db.prepare(BUMP).bind(key, day))).count);
  }

  return {
    /** Drops the counters of days before today. */
    async forgetEarlierDays() {
      await db.prepare(FORGET_BEFORE).bind(day).run();
    },

    /** Counts one more report today from the install `installId`.
     *  @param {string} installId @returns {Promise<number>} */
    async countReport(installId) {
      return bump(await sha256hex(`${installId}:${day}`));
    },

    /** Counts one more issue the relay tries to open today, by everyone.
     *  @returns {Promise<number>} */
    countIssueAttempt() {
      return bump(`issues:${day}`);
    },

    /** Counts one more comment the relay tries to make today, by everyone.
     *  @returns {Promise<number>} */
    countCommentAttempt() {
      return bump(`comments:${day}`);
    },

    /** One more report of the problem `fp`: its row, made for the first report of it.
     *  @param {string} fp @param {string} kind @returns {Promise<Problem>} */
    async claim(fp, kind) {
      return /** @type {Problem} */ (await row(db.prepare(CLAIM).bind(fp, kind, day, day)));
    },

    /** Takes the problem back from its issue `number`, as a claim of today, to open its next issue. False when the row
     *  no longer names that issue: another report took it first.
     *  @param {string} fp @param {number} number @returns {Promise<boolean>} */
    async reclaim(fp, number) {
      return (await db.prepare(RECLAIM).bind(day, fp, number).first()) !== null;
    },

    /** Keeps the problem's issue and counts (bookkeeping: tried twice, never thrown).
     *  @param {string} fp @param {{ number: number, html_url: string }} issue @param {Counts} counts */
    async record(fp, issue, { reports, first_day, last_comment_day }) {
      await runTwice(db.prepare(RECORD).bind(issue.number, issue.html_url, reports, first_day, last_comment_day, fp));
    },

    /** Lets go of a claim whose issue was never opened (bookkeeping).
     *  @param {string} fp */
    async release(fp) {
      await runTwice(db.prepare(RELEASE).bind(fp));
    },

    /** Marks that the problem's issue got today's comment (bookkeeping).
     *  @param {string} fp */
    async markCommentedToday(fp) {
      await runTwice(db.prepare(COMMENTED).bind(day, fp));
    },
  };
}
