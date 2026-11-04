// What GitHub is sent for a report, on its own: nothing a sender wrote can mention, link or render.
import { test } from "node:test";
import assert from "node:assert/strict";

import { issueBody, issueTitle, seenAgainBody } from "../src/issue.js";

const report = { kind: "failed", source: "agent", version: "1.4.2", os: "linux", summary: "x" };

test("a title can't mention anyone or render markdown, and is at most 160 characters", () => {
  const t = issueTitle({ ...report, summary: "@octocat **bold** [link](u) `code` <b>" });
  assert.ok(!t.includes("@octocat"), t);
  assert.ok(t.includes("@\u200boctocat"), "the name still reads, after a zero-width space");
  assert.ok(!/[`*[\]<>]/.test(t), t);
  assert.equal(Array.from(issueTitle({ ...report, summary: "y".repeat(300) })).length, 160);
});

test("a body points at the closed issue it follows only when there is one", () => {
  assert.ok(issueBody(report, "fp", 12).includes("Seen again after #12 was closed."));
  for (const previous of [null, undefined]) assert.ok(!issueBody(report, "fp", previous).includes("Seen again after"), String(previous));
  assert.ok(issueBody(report, "0123456789abcdef").endsWith("Fingerprint `0123456789abcdef`."));
});

test("a seen-again comment carries the count and nothing the report says", () => {
  const said = seenAgainBody({ ...report, summary: "@octocat buy my thing", got: "https://evil.example/" }, 4);
  assert.equal(said, "Seen again: 4 reports so far. The latest from an agent, node 1.4.2 on linux.");
  assert.equal(seenAgainBody({ ...report, source: "node" }, 2), "Seen again: 2 reports so far. The latest from a node, node 1.4.2 on linux.");
});
