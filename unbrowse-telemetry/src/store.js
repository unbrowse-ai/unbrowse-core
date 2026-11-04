// What D1 keeps for reports (../schema.sql: `report_issues`, `report_limits`): each problem's issue and counts, and
// today's counters. Never a report's text, which lives only in the public issue, and never an install id, only a
// hash of it and the day.

/** A minimal D1 surface: the calls the worker makes.
 *  @typedef {{ bind(...values: unknown[]): Statement, first(): Promise<any>, run(): Promise<unknown> }} Statement
 *  @typedef {{ prepare(sql: string): Statement, batch(statements: Statement[]): Promise<unknown[]> }} Database */
/** A problem's row in `report_issues`, as a claim returns it. `issue_number` is 0 while its issue is being opened, or
 *  when the number was lost.
 *  @typedef {{ issue_number: number, issue_url: string, reports: number, first_day: number, last_comment_day: number }} Problem */

const BUMP = `INSERT INTO report_limits (key, day, count) VALUES (?, ?, 1)
  ON CONFLICT (key) DO UPDATE SET count = count + 1 RETURNING count`;
const CLAIM = `INSERT INTO report_issues (fingerprint, kind, issue_number, issue_url, reports, first_day, last_day, last_comment_day)
  VALUES (?, ?, 0, '', 1, ?, ?, -1)
  ON CONFLICT (fingerprint) DO UPDATE SET reports = reports + 1, last_day = excluded.last_day
  RETURNING issue_number, issue_url, reports, first_day, last_comment_day`;
const RECORD = "UPDATE report_issues SET issue_number = ?, issue_url = ?, reports = ?, first_day = ?, last_comment_day = ? WHERE fingerprint = ?";
const RELEASE = "DELETE FROM report_issues WHERE fingerprint = ? AND issue_number = 0";
const COMMENTED = "UPDATE report_issues SET last_comment_day = ? WHERE fingerprint = ?";
// By report_limits_by_day, not by reading the table.
const FORGET_BEFORE = "DELETE FROM report_limits WHERE day < ?";

/** Runs a statement, once more if it fails the first time.
 *  @param {Statement} stmt */
async function runTwice(stmt) {
  try {
    await stmt.run();
  } catch {
    await stmt.run();
  }
}

/** The reports' tables in `db`, for `day` (days since the epoch, UTC).
 *  @param {Database} db @param {number} day */
export function reportStore(db, day) {
  /** One more on today's counter `key`; answers the count so far.
   *  @param {string} key @returns {Promise<number>} */
  const bump = async (key) => (await db.prepare(BUMP).bind(key, day).first()).count;

  return {
    /** Drops the counters of days before today. */
    async forgetEarlierDays() {
      await db.prepare(FORGET_BEFORE).bind(day).run();
    },
    /** One more report today from the install whose id and day hash to `installKey`. */
    reportsFrom: (/** @type {string} */ installKey) => bump(installKey),
    /** One more issue opened today, by everyone. */
    issueOpened: () => bump(`issues:${day}`),
    /** One more comment made today, by everyone. */
    commentMade: () => bump(`comments:${day}`),

    /** One more report of the problem `fp`: its row, made for the first report of it.
     *  @param {string} fp @param {string} kind @returns {Promise<Problem>} */
    claim(fp, kind) {
      return db.prepare(CLAIM).bind(fp, kind, day, day).first();
    },
    /** Keeps the problem's issue and counts; tried twice, since the issue exists whatever D1 does.
     *  @param {string} fp @param {{ number: number, html_url: string }} issue
     *  @param {{ reports: number, first_day: number, last_comment_day: number }} counts */
    record(fp, issue, { reports, first_day, last_comment_day }) {
      return runTwice(db.prepare(RECORD).bind(issue.number, issue.html_url, reports, first_day, last_comment_day, fp));
    },
    /** Lets go of a claim whose issue was never opened.
     *  @param {string} fp */
    async release(fp) {
      await db.prepare(RELEASE).bind(fp).run();
    },
    /** Notes that the problem's issue got today's comment.
     *  @param {string} fp */
    async commented(fp) {
      await db.prepare(COMMENTED).bind(day, fp).run();
    },
  };
}
