// What D1 keeps for reports (src/store.js), on node:sqlite with schema.sql: the day's counters, a problem's count, claim
// and issue, the two takes that only one racing report wins, and that bookkeeping writes never fail a report.
import { test } from "node:test";
import assert from "node:assert/strict";

import { sha256hex } from "../src/hash.js";
import { reportStore } from "../src/store.js";
import { d1 } from "./d1.mjs";

const ID = "0123456789abcdef0123456789abcdef";

test("the counters count per key a day, an install only under a hash of its id and the day, and earlier days go", async () => {
  const db = d1();
  const today = reportStore(db, 20);
  assert.equal(await today.countReport(ID), 1);
  assert.equal(await today.countReport(ID), 2);
  assert.equal(await today.countIssueAttempt(), 1);
  assert.equal(await today.countCommentAttempt(), 1);
  assert.deepEqual(
    db.rows("SELECT key, day, count FROM report_limits ORDER BY key").map((r) => ({ ...r })),
    [
      { key: await sha256hex(`${ID}:20`), day: 20, count: 2 },
      { key: "comments:20", day: 20, count: 1 },
      { key: "issues:20", day: 20, count: 1 },
    ].sort((a, b) => a.key.localeCompare(b.key)),
  );
  assert.ok(!JSON.stringify(db.rows("SELECT * FROM report_limits")).includes(ID), "never the install id itself");
  await reportStore(db, 21).forgetEarlierDays();
  assert.equal(db.rows("SELECT * FROM report_limits").length, 0);
});

test("a problem's reports are counted, its issue kept, taken back or let go", async () => {
  const db = d1();
  const today = reportStore(db, 20);
  assert.equal(today.day, 20);
  assert.deepEqual(await today.countProblemReport("fp", "failed"), { issue: null, reports: 1, first_day: 20, last_github_day: -1 });
  const again = await reportStore(db, 22).countProblemReport("fp", "failed");
  assert.deepEqual([again.issue, again.reports, again.first_day], [null, 2, 20], "a later report counts, and keeps the first day");

  await today.record("fp", { number: 9, html_url: "u9" }, { reports: 2, first_day: 20, last_github_day: 20 });
  assert.deepEqual(await today.countProblemReport("fp", "failed"), { issue: { number: 9, html_url: "u9" }, reports: 3, first_day: 20, last_github_day: 20 });
  await today.release("fp");
  assert.equal(db.rows("SELECT issue_number FROM report_issues")[0].issue_number, 9, "a problem with its issue is never let go");
  // Today's comment on issue 9, taken by one of two racing reports; not taken again the same day, nor for another issue.
  const day23 = reportStore(db, 23);
  assert.deepEqual(await Promise.all([day23.takeCommentDay("fp", { number: 9, html_url: "u9" }), day23.takeCommentDay("fp", { number: 9, html_url: "u9" })]), [true, false]);
  assert.equal(db.rows("SELECT last_comment_day FROM report_issues")[0].last_comment_day, 23);
  assert.equal(await reportStore(db, 23).takeCommentDay("fp", { number: 8, html_url: "u8" }), false);

  // Two reports race to take the problem back from issue 9: one gets it.
  const later = reportStore(db, 24);
  const nine = { number: 9, html_url: "u9" };
  assert.deepEqual(await Promise.all([later.reclaim("fp", nine), later.reclaim("fp", nine)]), [true, false]);
  assert.deepEqual({ ...db.rows("SELECT issue_number, reports, first_day, last_comment_day FROM report_issues")[0] }, { issue_number: 0, reports: 1, first_day: 24, last_comment_day: -1 });
  assert.equal(await later.reclaim("fp", nine), false, "nor once it is a claim");
  await later.release("fp");
  assert.equal(db.rows("SELECT * FROM report_issues").length, 0, "a claim with no issue is let go");
});

test("an earlier day's claim is taken by one report a day, and keeps its first day", async () => {
  const db = d1();
  await reportStore(db, 20).countProblemReport("fp", "failed");
  assert.equal(await reportStore(db, 20).takeClaim("fp"), false, "not the day it was made");
  const later = reportStore(db, 22);
  assert.deepEqual(await Promise.all([later.takeClaim("fp"), later.takeClaim("fp")]), [true, false]);
  assert.deepEqual({ ...db.rows("SELECT first_day, last_comment_day FROM report_issues")[0] }, { first_day: 20, last_comment_day: 22 });
  assert.equal(await reportStore(db, 23).takeClaim("fp"), true, "the next day, again");
  await later.record("fp", { number: 4, html_url: "u4" }, { reports: 1, first_day: 20, last_github_day: -1 });
  assert.equal(await reportStore(db, 24).takeClaim("fp"), false, "never a problem with its issue");
});

test("yesterday's counts are dropped through an index on the day", () => {
  const db = d1();
  const plan = db.rows("EXPLAIN QUERY PLAN DELETE FROM report_limits WHERE day < 5").map((r) => r.detail).join(" ");
  assert.match(plan, /report_limits_by_day/, plan);
});

test("bookkeeping is tried twice and never fails the report; a counter or a claim that D1 refuses does", async () => {
  let tries = 0;
  const flaky = d1({ failOn: (sql) => /^(UPDATE|DELETE) report_issues/.test(sql) && tries++ < 1 });
  const store = reportStore(flaky, 20);
  await store.countProblemReport("fp", "failed");
  await store.record("fp", { number: 3, html_url: "u3" }, { reports: 1, first_day: 20, last_github_day: 20 });
  assert.equal(tries, 2, "the first try failed and the second ran");
  assert.equal(flaky.rows("SELECT issue_number FROM report_issues")[0].issue_number, 3, "the second try kept it");

  let refused = 0;
  const down = reportStore(d1({ failOn: (sql) => /^(UPDATE report_issues|DELETE)/.test(sql) && ++refused > 0 }), 20);
  await down.record("fp", { number: 3, html_url: "u3" }, { reports: 1, first_day: 20, last_github_day: 20 });
  await down.release("fp");
  await down.forgetEarlierDays();
  assert.equal(refused, 6, "each of the three was tried twice, and none threw");
  await assert.rejects(reportStore(d1({ fails: true }), 20).countReport(ID));
  await assert.rejects(reportStore(d1({ fails: true }), 20).countProblemReport("fp", "failed"));
});
