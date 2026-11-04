// The pieces under the two endpoints, on their own: reading a body (http.js), what D1 keeps for reports (store.js,
// on node:sqlite with schema.sql), and the filing decision (relay.js) with GitHub standing in.
import { test } from "node:test";
import assert from "node:assert/strict";

import { readJson } from "../src/http.js";
import { fileReport } from "../src/relay.js";
import { reportStore } from "../src/store.js";
import { d1 } from "./d1.mjs";

const RULES = { limit: 16, post: "POST it", per: "a thing" };
const req = (body, { method = "POST", type = "application/json", headers = {} } = {}) =>
  new Request("https://t.example/x", { method, headers: { "content-type": type, ...headers }, body, ...(body instanceof ReadableStream ? { duplex: "half" } : {}) });

test("readJson answers 405, 415, 413 or 400 for what it refuses, or the parsed body", async () => {
  const status = async (r) => (await readJson(r, RULES)).refused?.status;
  assert.equal(await status(new Request("https://t.example/x")), 405);
  assert.equal(await status(req("{}", { type: "text/plain" })), 415);
  assert.equal(await status(req("{}", { type: "Application/JSON; charset=utf-8" })), undefined, "the type is read case-blind, with parameters");
  assert.equal(await status(req("x".repeat(17))), 413);
  assert.equal(await status(req("{")), 400);
  assert.deepEqual((await readJson(req('{"a":1}'), RULES)).body, { a: 1 });
  const refused = (await readJson(req("x".repeat(17)), RULES)).refused;
  assert.deepEqual(await refused.json(), { error: "at most 16 bytes a thing" });
});

test("a body streamed past the limit with no length declared is cut off, not read whole", async () => {
  let pulled = 0;
  const stream = new ReadableStream({
    pull(c) {
      pulled += 1;
      if (pulled > 1000) return c.close();
      c.enqueue(new TextEncoder().encode("12345678"));
    },
  });
  const read = await readJson(req(stream), RULES);
  assert.equal(read.refused?.status, 413);
  assert.ok(pulled < 10, `read ${pulled} chunks of a 16-byte limit`);
});

test("the store counts per key a day, claims a problem once, and forgets earlier days by their day", async () => {
  const db = d1();
  const today = reportStore(db, 20);
  assert.equal(await today.reportsFrom("k"), 1);
  assert.equal(await today.reportsFrom("k"), 2);
  assert.equal(await today.issueOpened(), 1);
  assert.equal(await today.commentMade(), 1);
  assert.deepEqual(db.rows("SELECT key, day, count FROM report_limits ORDER BY key").map((r) => ({ ...r })), [
    { key: "comments:20", day: 20, count: 1 },
    { key: "issues:20", day: 20, count: 1 },
    { key: "k", day: 20, count: 2 },
  ]);
  await reportStore(db, 21).forgetEarlierDays();
  assert.equal(db.rows("SELECT * FROM report_limits").length, 0);

  const first = await today.claim("fp", "failed");
  assert.deepEqual({ ...first }, { issue_number: 0, issue_url: "", reports: 1, first_day: 20, last_comment_day: -1 });
  const again = await reportStore(db, 22).claim("fp", "failed");
  assert.deepEqual([again.reports, again.first_day], [2, 20], "a later report counts, and keeps the first day");
  await today.record("fp", { number: 9, html_url: "u9" }, { reports: 2, first_day: 20, last_comment_day: 20 });
  await today.release("fp");
  assert.equal(db.rows("SELECT issue_number FROM report_issues")[0].issue_number, 9, "a claim with its issue is never let go");
  await reportStore(db, 23).commented("fp");
  assert.equal(db.rows("SELECT last_comment_day FROM report_issues")[0].last_comment_day, 23);
});

/** The filing decision for one report on `day`, against `db` and a GitHub that answers `gh`. */
async function decide(db, day, gh) {
  const report = { kind: "failed", source: "agent", version: "1.4.2", os: "linux", summary: "x" };
  return fileReport({ store: reportStore(db, day), gh, report, fp: "fp", installKey: "k", day });
}
const ok = (value) => ({ ok: true, value });
const gone = { ok: false, reason: "unreachable" };

test("the filing decision names each outcome", async () => {
  const db = d1();
  const opens = { open: async () => ok({ number: 5, html_url: "u5" }), state: async () => ok("open"), comment: async () => ok(null), find: async () => ok(null) };
  assert.deepEqual(await decide(db, 1, opens), { is: "filed", issue: { number: 5, html_url: "u5" }, reports: 1 });
  assert.deepEqual(await decide(db, 1, opens), { is: "known", issue: { number: 5, html_url: "u5" }, reports: 2 });

  const lost = d1();
  assert.deepEqual(await decide(lost, 1, { open: async () => gone }), { is: "unfiled", why: "GitHub didn't take the issue; the node tries later", mayExist: true });
  assert.deepEqual(await decide(lost, 1, {}), { is: "held", reports: 2 });
  assert.deepEqual(await decide(lost, 2, { find: async () => gone }), { is: "unfiled", why: "GitHub couldn't be asked; the node tries later", mayExist: true });

  const refused = d1();
  const no = await decide(refused, 1, { open: async () => ({ ok: false, reason: "refused" }) });
  assert.deepEqual([no.is, no.mayExist], ["unfiled", false]);
  assert.equal(refused.rows("SELECT * FROM report_issues").length, 0, "a refused issue lets its claim go");
});
