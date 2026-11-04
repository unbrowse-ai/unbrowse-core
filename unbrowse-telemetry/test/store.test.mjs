// What D1 keeps for reports (src/store.js), on node:sqlite with schema.sql: the day's counters, a problem's claim and
// its issue, and that bookkeeping writes never fail a report.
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

test("a problem is claimed once, counted after, and its issue kept, taken back or let go", async () => {
  const db = d1();
  const today = reportStore(db, 20);
  const first = await today.claim("fp", "failed");
  assert.deepEqual({ ...first }, { issue_number: 0, issue_url: "", reports: 1, first_day: 20, last_comment_day: -1 });
  const again = await reportStore(db, 22).claim("fp", "failed");
  assert.deepEqual([again.reports, again.first_day], [2, 20], "a later report counts, and keeps the first day");

  await today.record("fp", { number: 9, html_url: "u9" }, { reports: 2, first_day: 20, last_comment_day: 20 });
  await today.release("fp");
  assert.equal(db.rows("SELECT issue_number FROM report_issues")[0].issue_number, 9, "a claim with its issue is never let go");
  await reportStore(db, 23).markCommentedToday("fp");
  assert.equal(db.rows("SELECT last_comment_day FROM report_issues")[0].last_comment_day, 23);

  // Two reports race to take the problem back from issue 9: one gets it.
  const later = reportStore(db, 24);
  assert.deepEqual(await Promise.all([later.reclaim("fp", 9), later.reclaim("fp", 9)]), [true, false]);
  assert.deepEqual({ ...db.rows("SELECT issue_number, reports, first_day, last_comment_day FROM report_issues")[0] }, { issue_number: 0, reports: 1, first_day: 24, last_comment_day: -1 });
  assert.equal(await later.reclaim("fp", 9), false, "nor once it is a claim");
  await later.release("fp");
  assert.equal(db.rows("SELECT * FROM report_issues").length, 0, "a claim with no issue is let go");
});

test("bookkeeping is tried twice and never fails the report; a counter or a claim that D1 refuses does", async () => {
  let fails = 0;
  const flaky = d1({ failOn: (sql) => /^(UPDATE|DELETE) report_issues/.test(sql) && fails++ < 1 });
  const store = reportStore(flaky, 20);
  await store.claim("fp", "failed");
  await store.record("fp", { number: 3, html_url: "u3" }, { reports: 1, first_day: 20, last_comment_day: 20 });
  assert.equal(flaky.rows("SELECT issue_number FROM report_issues")[0].issue_number, 3, "the second try kept it");

  const down = reportStore(d1({ failOn: (sql) => sql.startsWith("UPDATE report_issues") }), 20);
  await down.record("fp", { number: 3, html_url: "u3" }, { reports: 1, first_day: 20, last_comment_day: 20 });
  await down.markCommentedToday("fp");
  await assert.rejects(reportStore(d1({ fails: true }), 20).countReport(ID));
  await assert.rejects(reportStore(d1({ fails: true }), 20).claim("fp", "failed"));
});
