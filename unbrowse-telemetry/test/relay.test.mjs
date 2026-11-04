// The filing decision (src/relay.js fileReport) on its own, against D1 on node:sqlite and a GitHub whose every answer
// a test gives: each outcome named, and each way GitHub can fail on a problem that already has its issue.
import { test } from "node:test";
import assert from "node:assert/strict";

import { fileReport } from "../src/relay.js";
import { reportStore } from "../src/store.js";
import { d1 } from "./d1.mjs";

const report = { kind: "failed", source: "agent", version: "1.4.2", os: "linux", summary: "x" };
const ok = (value) => ({ ok: true, value });
const unknown = { ok: false, reason: "unknown" };
const refused = { ok: false, reason: "refused" };
const gone = { ok: false, reason: "gone" };
const issue = (n) => ({ number: n, html_url: `u${n}` });

/** A GitHub that answers as `over` says, and opens issues from 5 otherwise; `calls` keeps what it was asked. */
function github(over = {}) {
  const calls = [];
  let n = 4;
  const gh = {
    calls,
    open: async () => ok(issue(++n)),
    state: async () => ok("open"),
    comment: async () => ok(true),
    find: async () => ok(null),
    ...over,
  };
  for (const k of ["open", "state", "comment", "find"]) {
    const f = gh[k];
    gh[k] = (...args) => (calls.push(k), f(...args));
  }
  return gh;
}

/** The decision for one report on `day`. */
const decide = (db, day, gh) => fileReport({ store: reportStore(db, day), gh, report, fp: "fp", installId: "0".repeat(32) });
const row = (db) => ({ ...db.rows("SELECT issue_number, reports, first_day, last_comment_day FROM report_issues")[0] });

test("the filing decision names each outcome", async () => {
  const db = d1();
  assert.deepEqual(await decide(db, 1, github()), { is: "filed", issue: issue(5), reports: 1 });
  assert.deepEqual(await decide(db, 1, github()), { is: "known", issue: issue(5), reports: 2 });

  const lost = d1();
  assert.deepEqual(await decide(lost, 1, github({ open: async () => unknown })), { is: "unfiled", why: "GitHub didn't take the issue; the node tries later", mayExist: true });
  assert.deepEqual(await decide(lost, 1, github()), { is: "held", reports: 2 });
  assert.deepEqual(await decide(lost, 2, github({ find: async () => unknown })), { is: "unfiled", why: "GitHub couldn't be asked; the node tries later", mayExist: true });

  for (const no of [refused, gone]) {
    const db2 = d1();
    const out = await decide(db2, 1, github({ open: async () => no }));
    assert.deepEqual([out.is, out.mayExist], ["unfiled", false]);
    assert.equal(db2.rows("SELECT * FROM report_issues").length, 0, "an issue surely not opened lets its claim go");
  }
});

test("a known problem's issue whose state GitHub won't give is commented on; a comment that fails is tried again", async () => {
  const db = d1();
  await decide(db, 1, github());
  // Day 2: the state can't be had (a 5xx, or no answer): read as open, so the issue gets its comment.
  for (const state of [refused, unknown]) {
    const gh = github({ state: async () => state, comment: async () => refused });
    assert.deepEqual(await decide(db, 2, gh), { is: "known", issue: issue(5), reports: db.rows("SELECT reports FROM report_issues")[0].reports });
    assert.deepEqual(gh.calls, ["state", "comment"], "never a new issue for a state it didn't get");
  }
  assert.equal(row(db).last_comment_day, 1, "a failed comment isn't marked, so the next report tries again");
  const gh = github();
  await decide(db, 2, gh);
  assert.deepEqual(gh.calls, ["state", "comment"]);
  assert.equal(row(db).last_comment_day, 2);
});

test("an issue that is gone, like one closed, is followed by a new one; if it surely can't be, the problem keeps its issue", async () => {
  const db = d1();
  await decide(db, 1, github());
  assert.deepEqual(await decide(db, 2, github({ state: async () => gone })), { is: "filed", issue: issue(5), reports: 1 });
  assert.equal(row(db).issue_number, 5);

  const kept = d1();
  await decide(kept, 1, github());
  const before = row(kept);
  const out = await decide(kept, 2, github({ state: async () => ok("closed"), open: async () => refused }));
  assert.deepEqual([out.is, out.mayExist], ["unfiled", false]);
  assert.deepEqual(row(kept), { ...before, reports: before.reports + 1 }, "its old issue and counts, this report counted");
});

test("a closed problem whose new issue may have been opened looks for it before opening another", async () => {
  const db = d1();
  await decide(db, 1, github());
  const lost = await decide(db, 2, github({ state: async () => ok("closed"), open: async () => unknown }));
  assert.deepEqual([lost.is, lost.mayExist], ["unfiled", true]);
  assert.deepEqual(row(db), { issue_number: 0, reports: 1, first_day: 2, last_comment_day: -1 }, "a claim again, of the day");
  assert.deepEqual(await decide(db, 2, github()), { is: "held", reports: 2 }, "the same day: held, not opened twice");
  // The next day GitHub has the issue the lost request opened: it is the problem's, and nothing else is opened.
  const gh = github({ find: async () => ok(issue(77)) });
  assert.deepEqual(await decide(db, 3, gh), { is: "known", issue: issue(77), reports: 3 });
  assert.ok(!gh.calls.includes("open"));
});

test("a try D1 can't count opens nothing and leaves nothing held: the claim goes, or the old issue stays", async () => {
  // The first report of a problem: the issue counter fails, so no issue is tried and the claim is let go.
  const counters = d1();
  const failing = (store, counter) => ({ ...store, [counter]: async () => Promise.reject(new Error("D1 is down")) });
  const flaky = failing(reportStore(counters, 1), "countIssueAttempt");
  const gh = github();
  const first = await fileReport({ store: flaky, gh, report, fp: "fp", installId: "0".repeat(32) });
  assert.deepEqual(first, { is: "unkept", why: "D1 failed; the node tries later" });
  assert.equal(counters.rows("SELECT * FROM report_issues").length, 0, "the claim is let go");
  assert.deepEqual(gh.calls, [], "GitHub hears nothing");
  assert.deepEqual(await decide(counters, 1, github()), { is: "filed", issue: issue(5), reports: 1 }, "the retry opens it, not held");

  // A closed problem: its next issue can't be counted, so the problem keeps its old issue.
  const closed = failing(reportStore(counters, 2), "countIssueAttempt");
  const out = await fileReport({ store: closed, gh: github({ state: async () => ok("closed") }), report, fp: "fp", installId: "0".repeat(32) });
  assert.equal(out.is, "unkept");
  assert.equal(row(counters).issue_number, 5);

  // A comment D1 can't count isn't made, and the report is still counted on the issue.
  const quiet = failing(reportStore(counters, 3), "countCommentAttempt");
  const ghq = github();
  const known = await fileReport({ store: quiet, gh: ghq, report, fp: "fp", installId: "0".repeat(32) });
  assert.equal(known.is, "known");
  assert.deepEqual(ghq.calls, ["state"]);
});

test("of two reports of an earlier day's claim, one asks GitHub and the other is held", async () => {
  const db = d1();
  await decide(db, 1, github({ open: async () => unknown }));
  let release;
  const slow = github({ find: () => new Promise((r) => (release = () => r(ok(null)))) });
  const first = decide(db, 2, slow);
  await new Promise((r) => setTimeout(r, 0));
  const fast = github();
  assert.deepEqual(await decide(db, 2, fast), { is: "held", reports: 3 });
  assert.deepEqual(fast.calls, [], "the held report asked GitHub nothing");
  release();
  assert.deepEqual(await first, { is: "filed", issue: issue(5), reports: 2 });
  assert.deepEqual(row(db), { issue_number: 5, reports: 2, first_day: 1, last_comment_day: 2 }, "its first day is kept");
});
