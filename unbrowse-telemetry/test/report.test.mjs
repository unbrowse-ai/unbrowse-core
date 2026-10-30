// The report relay, with D1 on Node's SQLite (./d1.mjs) and a stand-in for GitHub's issues API: no real issue is ever
// filed by these tests.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { handle } from "../src/index.js";
import * as report from "../src/report.js";
import { d1 } from "./d1.mjs";

const ID = "0123456789abcdef0123456789abcdef";
const TOKEN = "github_pat_stand_in";
const NOW = Date.UTC(2026, 9, 30, 9, 15);
const DAY = 86_400_000;
const shared = JSON.parse(readFileSync(new URL("../schema.json", import.meta.url), "utf8")).reports;

const wrongRepo = (over = {}) => ({
  kind: "wrong_data",
  summary: "unbrowse_do for superdesigndev/treg returned firecrawl/firecrawl",
  expected: "the treg repository's stars",
  got: "firecrawl/firecrawl's stars, with ok: true",
  goal: "read a GitHub repo's stars",
  url: "https://github.com/superdesigndev/treg",
  tool: "unbrowse_do",
  route: { method: "GET", host: "api.github.com", path: "/repos/firecrawl/firecrawl", inputs: [], write: false, steps: 1 },
  version: "1.4.2",
  os: "macos",
  source: "agent",
  install_id: ID,
  ...over,
});

/** GitHub's issues API, standing in: numbers issues from 101 and keeps every request it was sent. */
function fakeGithub({ fails = false } = {}) {
  const calls = [];
  let n = 100;
  const fetcher = async (url, init) => {
    calls.push({ url, headers: init.headers, body: JSON.parse(init.body) });
    if (fails) return new Response(JSON.stringify({ message: "Bad credentials" }), { status: 401 });
    if (url.endsWith("/issues")) {
      n += 1;
      return new Response(JSON.stringify({ number: n, html_url: `https://github.com/unbrowse-ai/unbrowse/issues/${n}` }), { status: 201 });
    }
    return new Response(JSON.stringify({ id: 1 }), { status: 201 });
  };
  return { calls, fetcher };
}

function post(body, path = "/v1/reports") {
  return new Request(`https://telemetry.unbrowse.ai${path}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: typeof body === "string" ? body : JSON.stringify(body),
  });
}

function setup(over = {}) {
  const db = d1(over.db);
  const gh = fakeGithub(over.github);
  const env = { TELEMETRY_DB: db, GITHUB_TOKEN: TOKEN, ...over.env };
  const send = (body, now = NOW) => handle(post(body), env, now, gh.fetcher);
  return { db, gh, env, send };
}

test("a report opens one issue in unbrowse-ai/unbrowse, labelled, from a fixed template", async () => {
  const { gh, send, db } = setup();
  const r = await send(wrongRepo());
  assert.equal(r.status, 201);
  const got = await r.json();
  assert.deepEqual(got, { issue: "https://github.com/unbrowse-ai/unbrowse/issues/101", number: 101, new: true, reports: 1, fingerprint: got.fingerprint });
  assert.match(got.fingerprint, /^[0-9a-f]{16}$/);
  assert.equal(gh.calls.length, 1);
  const [call] = gh.calls;
  assert.equal(call.url, "https://api.github.com/repos/unbrowse-ai/unbrowse/issues");
  assert.equal(call.headers.authorization, `Bearer ${TOKEN}`);
  assert.deepEqual(call.body.labels, ["agent-report", "wrong_data"]);
  assert.equal(call.body.title, "wrong_data: unbrowse_do for superdesigndev/treg returned firecrawl/firecrawl");
  for (const part of ["### Expected", "the treg repository's stars", "### Route", "GET api.github.com/repos/firecrawl/firecrawl", "inputs: none", "Node 1.4.2 on macos", got.fingerprint]) {
    assert.ok(call.body.body.includes(part), part);
  }
  assert.ok(!JSON.stringify(gh.calls).includes(ID), "the install id never reaches GitHub");
  // D1 keeps the problem's issue and counts, never the report's text or the install id.
  const kept = JSON.stringify([db.rows("SELECT * FROM report_issues"), db.rows("SELECT * FROM report_limits")]);
  assert.ok(!kept.includes(ID) && !kept.includes("treg") && !kept.includes("stars"), kept);
});

test("the same problem again bumps its count and comments at most once a day; another problem opens another issue", async () => {
  const { gh, send, db } = setup();
  assert.equal((await send(wrongRepo())).status, 201);
  // Another agent, same problem, same day: counted, no new issue, no comment (the issue was opened today).
  let r = await send(wrongRepo({ install_id: "f".repeat(32), got: "firecrawl again" }));
  assert.equal(r.status, 200);
  assert.deepEqual(await r.json(), { issue: "https://github.com/unbrowse-ai/unbrowse/issues/101", number: 101, new: false, reports: 2, fingerprint: db.rows("SELECT fingerprint FROM report_issues")[0].fingerprint });
  assert.equal(gh.calls.length, 1);
  // Tomorrow: one comment, then silence for the rest of that day.
  r = await send(wrongRepo({ got: "still firecrawl" }), NOW + DAY);
  assert.equal(r.status, 200);
  assert.equal((await r.json()).reports, 3);
  await send(wrongRepo(), NOW + DAY + 60_000);
  assert.equal(gh.calls.length, 2);
  assert.equal(gh.calls[1].url, "https://api.github.com/repos/unbrowse-ai/unbrowse/issues/101/comments");
  assert.ok(gh.calls[1].body.body.startsWith("Seen again: 3 reports so far."), gh.calls[1].body.body);
  assert.equal(db.rows("SELECT reports FROM report_issues")[0].reports, 4);
  // A different problem: its own issue.
  r = await send(wrongRepo({ kind: "false_success", summary: "a block page came back as ok:true", route: undefined, error: "the site answered 200: You've been blocked" }));
  assert.equal(r.status, 201);
  assert.equal((await r.json()).number, 102);
});

test("text is scrubbed again before it goes public, whatever the node sent", async () => {
  const { gh, send } = setup();
  const r = await send(
    wrongRepo({
      summary: "signed in as lewis@unbrowse.ai, @octocat said hi",
      got: "called https://api.example.com/v1/users/12345678?key=s3cret with token ghp_abcdefghijklmnopqrstuvwxyz0123456789 and vault:github.com:lewis",
      route: { method: "GET", host: "api.example.com", path: "/v1/users/12345678/orders", inputs: ["q"], write: false, steps: 2 },
    }),
  );
  assert.equal(r.status, 201);
  const sent = JSON.stringify(gh.calls);
  for (const secret of ["lewis@unbrowse.ai", "s3cret", "ghp_abcdefghijklmnopqrstuvwxyz0123456789", "vault:github.com", "12345678"]) {
    assert.ok(!sent.includes(secret), secret);
  }
  const { title, body } = gh.calls[0].body;
  assert.ok(!/@octocat/.test(title), "no mention in the title");
  assert.ok(body.includes("GET api.example.com/v1/users/{number}/orders") && body.includes("inputs: q"), body);
});

test("free text renders as text: no markdown, link or mention gets out of its block", async () => {
  const { gh, send } = setup();
  await send(wrongRepo({ got: "```\n</details>@octocat [x](https://evil.example/) ![i](https://evil.example/i.png)\n```" }));
  const { body } = gh.calls[0].body;
  const got = body.slice(body.indexOf("### Got"));
  assert.match(got, /^### Got\n````text\n```\n/, "a fence longer than any inside");
});

test("the scrub and the fingerprint are the node's: the shared examples hold here", async () => {
  for (const { in: text, out } of shared.scrub_examples) assert.equal(report.scrub(text), out, text);
  for (const { report: r, fingerprint } of shared.fingerprint_examples) assert.equal(await report.fingerprint(r), fingerprint, JSON.stringify(r));
  // Scrubbing twice is scrubbing once: the relay's second pass never changes what the node already scrubbed.
  for (const { out } of shared.scrub_examples) assert.equal(report.scrub(out), out);
});

test("a report off the schema is refused whole, and GitHub hears nothing", async () => {
  const bad = [
    [{ cookie: "a=b" }, "field not allowed: cookie"],
    [{ headers: {} }, "field not allowed: headers"],
    [{ kind: "feature_request" }, `kind is one of ${report.KINDS.join(", ")}`],
    [{ url: "https://github.com/a/b?tab=1" }, "url is a scheme, host and path only"],
    [{ url: "https://me:pw@github.com/a" }, "url is a scheme, host and path only"],
    [{ tool: "unbrowse_vault" }, "tool is not an allowed value"],
    [{ route: { method: "GET", host: "x.com", path: "/a", inputs: [], write: false, steps: 1, body: "{}" } }, "route field not allowed: body"],
    [{ route: { method: "GET", host: "x.com", path: "/a?q=1", inputs: [], write: false, steps: 1 } }, "route.path is a path"],
    [{ route: { method: "GET", host: "x.com", path: "/a", inputs: ["q=rust"], write: false, steps: 1 } }, "route.inputs holds names"],
    [{ summary: "x".repeat(141) }, "summary is at most 140 characters"],
    [{ summary: "  " }, "summary says what went wrong"],
    [{ install_id: "nope" }, "install_id is 32 hex characters"],
    [{ last_error: { tool: "unbrowse_do", class: "site", error: "x", body: "y" } }, "last_error field not allowed: body"],
  ];
  for (const [over, why] of bad) {
    const { gh, send } = setup();
    const r = await send(wrongRepo(over));
    assert.equal(r.status, 400, JSON.stringify(over));
    assert.equal((await r.json()).error, why);
    assert.equal(gh.calls.length, 0);
  }
  const { send } = setup();
  const missing = wrongRepo();
  delete missing.install_id;
  assert.equal((await send(missing)).status, 400);
  assert.equal((await send(" ".repeat(report.MAX_BODY_BYTES + 1))).status, 413);
  assert.equal((await send("{")).status, 400);
});

test("an install files at most its day's reports, and the relay opens at most its day's issues", async () => {
  const { send, gh } = setup();
  for (let i = 0; i < report.PER_INSTALL_PER_DAY; i++) {
    const r = await send(wrongRepo({ summary: `problem number ${"abcdefghijklmnopqrstuvwxyz"[i]}`, route: undefined }));
    assert.ok([200, 201].includes(r.status), String(r.status));
  }
  let r = await send(wrongRepo({ summary: "one too many", route: undefined }));
  assert.equal(r.status, 429);
  r = await send(wrongRepo({ summary: "one too many", route: undefined }), NOW + DAY);
  assert.equal(r.status, 201, "a new day, a new count");

  const relay = setup();
  for (let i = 0; i < report.NEW_ISSUES_PER_DAY; i++) {
    const id = i.toString(16).padStart(32, "0");
    // Letters, not numbers: numbers read as one (#) in a fingerprint.
    const name = "abcdefghijklmnopqrstuvwxyz"[i % 26] + "abcdefghijklmnopqrstuvwxyz"[Math.floor(i / 26)];
    assert.equal((await relay.send(wrongRepo({ install_id: id, summary: `distinct problem ${name}`, route: undefined }))).status, 201);
  }
  r = await relay.send(wrongRepo({ install_id: "e".repeat(32), summary: "the issue past the cap", route: undefined }));
  assert.equal(r.status, 429);
  assert.equal(relay.gh.calls.length, report.NEW_ISSUES_PER_DAY);
  r = await relay.send(wrongRepo({ install_id: "e".repeat(32), summary: "the issue past the cap", route: undefined }), NOW + DAY);
  assert.equal(r.status, 201, "the problem is filed the next day");
  assert.ok(gh.calls.length > 0);
});

test("without its token, or with GitHub refusing, nothing is kept and the node tries later", async () => {
  let s = setup({ env: { GITHUB_TOKEN: undefined } });
  let r = await s.send(wrongRepo());
  assert.equal(r.status, 503);
  assert.equal(s.gh.calls.length, 0);

  s = setup({ github: { fails: true } });
  r = await s.send(wrongRepo());
  assert.equal(r.status, 502);
  assert.equal(s.db.rows("SELECT * FROM report_issues").length, 0, "the claim on the issue is let go");
  // GitHub back: the same report opens its issue.
  const again = await handle(post(wrongRepo()), s.env, NOW, fakeGithub().fetcher);
  assert.equal(again.status, 201);

  s = setup({ db: { fails: true } });
  assert.equal((await s.send(wrongRepo())).status, 503);
});

test("only POST with JSON is answered", async () => {
  const { env, gh } = setup();
  assert.equal((await handle(new Request("https://telemetry.unbrowse.ai/v1/reports"), env, NOW, gh.fetcher)).status, 405);
  const text = new Request("https://telemetry.unbrowse.ai/v1/reports", { method: "POST", headers: { "content-type": "text/plain" }, body: "{}" });
  assert.equal((await handle(text, env, NOW, gh.fetcher)).status, 415);
});

test("the relay's lists are the shared schema's", () => {
  assert.deepEqual(report.FIELDS, shared.fields);
  assert.deepEqual(report.REQUIRED, shared.required);
  assert.deepEqual(report.KINDS, shared.kinds);
  assert.deepEqual(report.SOURCES, shared.sources);
  assert.deepEqual(report.TOOLS, shared.tools);
  assert.deepEqual(report.METHODS, shared.methods);
  assert.deepEqual(report.ROUTE_FIELDS, shared.route_fields);
  assert.deepEqual(report.LAST_ERROR_FIELDS, shared.last_error_fields);
  assert.deepEqual(report.MAX_CHARS, shared.max_chars);
  assert.equal(report.MAX_INPUTS, shared.max_inputs);
  assert.equal(report.MAX_STEPS, shared.max_steps);
  assert.equal(report.MAX_BODY_BYTES, shared.max_body_bytes);
  assert.equal(report.PER_INSTALL_PER_DAY, shared.per_install_per_day);
  assert.equal(report.NEW_ISSUES_PER_DAY, shared.new_issues_per_day);
});
