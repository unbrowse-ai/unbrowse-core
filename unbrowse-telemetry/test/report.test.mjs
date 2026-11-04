// The report relay, with D1 on Node's SQLite (./d1.mjs) and a stand-in for GitHub's issues API: no real issue is ever
// filed by these tests.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { handle } from "../src/index.js";
import * as relay from "../src/relay.js";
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

/** GitHub's issues API, standing in: numbers issues from 101, answers an issue's state and a search of bodies, and
 *  keeps every request it was sent. `closed` holds the numbers of issues closed; GETs are kept apart in `reads`.
 *  `deleted` holds the numbers of issues gone (404). Setting `refuseIssues` makes it refuse to open issues (422), as a
 *  label or a token GitHub won't take, and `dropIssues` makes the request to open one never come back, after GitHub
 *  opened it. */
function fakeGithub({ fails = false, throws = false } = {}) {
  const calls = [];
  const reads = [];
  const issues = new Map();
  const closed = new Set();
  let n = 100;
  const gh = { calls, reads, closed, deleted: new Set(), refuseIssues: false };
  gh.fetcher = async (url, init) => {
    if (throws) throw new Error("the connection dropped");
    if (init.method === "GET") {
      reads.push(url);
      if (fails) return new Response(JSON.stringify({ message: "Bad credentials" }), { status: 401 });
      const search = /\/search\/issues\?q=(.*)$/.exec(url);
      if (search) {
        const words = decodeURIComponent(search[1]).split(" ");
        const open = words.includes("is:open");
        const items = [...issues.values()].filter((i) => (!open || !closed.has(i.number)) && words.every((w) => w.includes(":") || i.body.includes(w)));
        return new Response(JSON.stringify({ items }), { status: 200 });
      }
      const one = /\/issues\/([0-9]+)$/.exec(url);
      const issue = one && !gh.deleted.has(Number(one[1])) && issues.get(Number(one[1]));
      if (!issue) return new Response("{}", { status: 404 });
      return new Response(JSON.stringify({ ...issue, state: closed.has(issue.number) ? "closed" : "open" }), { status: 200 });
    }
    calls.push({ url, headers: init.headers, body: JSON.parse(init.body) });
    if (fails) return new Response(JSON.stringify({ message: "Bad credentials" }), { status: 401 });
    if (url.endsWith("/issues")) {
      if (gh.refuseIssues) return new Response(JSON.stringify({ message: "Validation Failed" }), { status: 422 });
      n += 1;
      if (gh.dropIssues) {
        issues.set(n, { number: n, html_url: `https://github.com/unbrowse-ai/unbrowse/issues/${n}`, body: JSON.parse(init.body).body });
        throw new Error("the connection dropped after GitHub took it");
      }
      const issue = { number: n, html_url: `https://github.com/unbrowse-ai/unbrowse/issues/${n}`, body: JSON.parse(init.body).body };
      issues.set(n, issue);
      return new Response(JSON.stringify(issue), { status: 201 });
    }
    return new Response(JSON.stringify({ id: 1 }), { status: 201 });
  };
  return gh;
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
  const env = { TELEMETRY_DB: db, GITHUB_TOKEN: TOKEN, REPORTS_REPO: "unbrowse-ai/unbrowse", ...over.env };
  const send = (body, now = NOW) => handle(post(body), env, { now, fetcher: gh.fetcher });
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
  for (const part of ["### Expected", "the treg repository's stars", "### Route", "GET *.github.com/repos/firecrawl/firecrawl", "inputs: none", "Node 1.4.2 on macos", got.fingerprint]) {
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
  r = await send(wrongRepo({ kind: "false_success", summary: "a block page came back as ok:true", route: undefined }));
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
  assert.ok(body.includes("GET *.example.com/v1/users/{number}/orders") && body.includes("inputs: q"), body);
});

test("every text goes public scrubbed, on one line where it must, without control characters and within its cap", async () => {
  const { gh, send } = setup();
  const r = await send(
    wrongRepo({
      summary: ("pin=ab ".repeat(20)).trim(),
      goal: "read\nthe\u0007 stars",
      last_error: { tool: "unbrowse_do", class: "site", error: "Failed with token ghp_abcdefghijklmnopqrstuvwxyz0123456789 for lewis@unbrowse.ai" },
    }),
  );
  assert.equal(r.status, 201);
  const { title, body } = gh.calls[0].body;
  for (const secret of ["ghp_abcdefghijklmnopqrstuvwxyz0123456789", "lewis@unbrowse.ai", "pin=ab"]) assert.ok(!body.includes(secret), secret);
  assert.ok(body.includes("unbrowse_do: site\nFailed with token [token] for [email]"), body);
  const block = (head) => body.slice(body.indexOf(`### ${head}\n`)).split("\n")[2];
  assert.equal(block("Goal"), "read the stars", "one line, no control character");
  // Masks lengthen text (pin=ab -> pin=[secret]): the cap is applied after the scrub.
  assert.equal(Array.from(block("Summary")).length, report.MAX_CHARS.summary);
  assert.ok(block("Summary").endsWith("…"));
  assert.ok(!Array.from(title + body).some((c) => c !== "\n" && c.charCodeAt(0) < 0x20), "no control character but newlines");
});

test("a summary that is nothing once hidden characters go is refused like an empty one", async () => {
  const { gh, send } = setup();
  for (const summary of ["\u200b", " \u200b\u2066 ", "\u202e"]) {
    const r = await send(wrongRepo({ summary }));
    assert.equal(r.status, 400, JSON.stringify(summary));
    assert.equal((await r.json()).error, "summary says what went wrong");
  }
  assert.equal(gh.calls.length, 0);
});

test("a route's or page's host and path go public without names: subdomains, machines, addresses and handles masked", async () => {
  const { gh, send } = setup();
  await send(
    wrongRepo({
      url: "https://acme-corp.atlassian.net/in/john-smith-1a2b3c",
      route: { method: "GET", host: "intranet.corp:8080", path: "/lewis-th4m/settings/{id}", inputs: [], write: false, steps: 1 },
    }),
  );
  const { body } = gh.calls[0].body;
  assert.ok(body.includes("https://*.atlassian.net/in/{id}"), body);
  assert.ok(body.includes("GET [internal]/{id}/settings/{id}"), body);
  for (const leak of ["acme-corp", "john-smith", "intranet", "8080", "lewis-th4m"]) assert.ok(!body.includes(leak), leak);
  const v6 = setup();
  await v6.send(wrongRepo({ route: { method: "GET", host: "[2001:db8::1]", path: "/a", inputs: [], write: false, steps: 1 } }));
  assert.ok(v6.gh.calls[0].body.body.includes("GET [ip]/a"), v6.gh.calls[0].body.body);
});

test("free text renders as text: no markdown, link or mention gets out of its block", async () => {
  const { gh, send } = setup();
  await send(wrongRepo({ got: "```\n</details>@octocat [x](https://evil.example/) ![i](https://evil.example/i.png)\n```" }));
  const { body } = gh.calls[0].body;
  const got = body.slice(body.indexOf("### Got"));
  assert.match(got, /^### Got\n````text\n```\n/, "a fence longer than any inside");
});

test("the fingerprint is the node's: the shared examples hold here", async () => {
  for (const { report: r, fingerprint } of shared.fingerprint_examples) assert.equal(await report.fingerprint(r), fingerprint, JSON.stringify(r));
});

test("one problem is one issue whatever words its reports use: the fingerprint reads what the node says, not free text", async () => {
  const one = { kind: "failed", tool: "unbrowse_call", route: { method: "GET", host: "*.github.com", path: "/repos/a/b", inputs: [], write: false, steps: 1 }, last_error: { tool: "unbrowse_call", class: "site", error: "Failed: step 1 of 1 answered 403" } };
  const a = await report.fingerprint({ ...one, source: "agent", summary: "blocked", error: "the site said: Hi John, you're blocked" });
  const b = await report.fingerprint({ ...one, source: "agent", summary: "a 403 from github", got: "nothing", error: "403!!" });
  assert.equal(a, b, "an agent's own words never split a problem");
  assert.notEqual(a, await report.fingerprint({ ...one, source: "agent", summary: "blocked", last_error: { ...one.last_error, error: "Failed: step 1 of 1 answered 429" } }), "another status is another problem");
  assert.notEqual(a, await report.fingerprint({ ...one, source: "agent", summary: "blocked", route: { ...one.route, path: "/repos/c/d" } }), "another route is another problem");
  // A sender can't open issue after issue by varying its words.
  const { send, gh } = setup();
  for (const words of ["first words", "other words", "more words"]) await send(wrongRepo({ summary: words, got: words, error: words }));
  assert.equal(gh.calls.filter((c) => c.url.endsWith("/issues")).length, 1);
});

test("a problem whose issue was closed opens a new issue that points at the old one, never a comment on it", async () => {
  const { send, gh } = setup();
  assert.equal((await send(wrongRepo())).status, 201);
  gh.closed.add(101);
  const r = await send(wrongRepo(), NOW + DAY);
  assert.equal(r.status, 201);
  const got = await r.json();
  assert.deepEqual([got.number, got.new, got.reports], [102, true, 1]);
  assert.ok(!gh.calls.some((c) => c.url.endsWith("/101/comments")), "no comment on the closed issue");
  assert.ok(gh.calls[1].body.body.includes("Seen again after #101 was closed."), gh.calls[1].body.body);
  // The new issue is the problem's from now on: tomorrow it gets the comment.
  await send(wrongRepo(), NOW + 2 * DAY);
  assert.equal(gh.calls[2].url, "https://api.github.com/repos/unbrowse-ai/unbrowse/issues/102/comments");
});

test("a closed problem that can't open its new issue tells the node so, never that the closed issue took it", async () => {
  // GitHub refusing the new issue: 502, and the next day it opens.
  const { send, gh, db } = setup();
  assert.equal((await send(wrongRepo())).status, 201);
  gh.closed.add(101);
  gh.refuseIssues = true;
  let r = await send(wrongRepo(), NOW + DAY);
  assert.equal(r.status, 502);
  assert.equal((await r.json()).error, "GitHub didn't take the issue; the node tries later");
  assert.ok(!gh.calls.some((c) => c.url.endsWith("/101/comments")), "no comment on the closed issue");
  assert.equal(db.rows("SELECT issue_number FROM report_issues")[0].issue_number, 101, "the problem keeps its old issue until a new one opens");
  gh.refuseIssues = false;
  r = await send(wrongRepo(), NOW + 2 * DAY);
  assert.equal(r.status, 201);
  assert.equal((await r.json()).number, 102);

  // The day's issues spent: 429, and nothing is opened or commented.
  const capped = setup();
  assert.equal((await capped.send(wrongRepo(), NOW - DAY)).status, 201);
  capped.gh.closed.add(101);
  const on = (i) => ({ install_id: i.toString(16).padStart(32, "0"), route: { method: "GET", host: "github.com", path: `/repos/n${"abcdefghijklmnopqrstuvwxyz"[i % 26]}${"abcdefghijklmnopqrstuvwxyz"[Math.floor(i / 26)]}`, inputs: [], write: false, steps: 1 } });
  for (let i = 0; i < relay.NEW_ISSUES_PER_DAY; i++) assert.equal((await capped.send(wrongRepo(on(i)))).status, 201);
  const before = capped.gh.calls.length;
  r = await capped.send(wrongRepo());
  assert.equal(r.status, 429);
  assert.equal((await r.json()).error, "the relay has tried to open as many issues as it does in a day; the node tries tomorrow");
  assert.equal(capped.gh.calls.length, before, "GitHub hears nothing");
});

test("a claim whose issue GitHub never opened keeps its count when it is opened on a later day", async () => {
  // The request to open it never came back: the claim stays.
  const { db, env } = setup();
  const down = fakeGithub({ throws: true });
  assert.equal((await handle(post(wrongRepo()), env, { now: NOW, fetcher: down.fetcher })).status, 502);
  assert.equal((await handle(post(wrongRepo()), env, { now: NOW + 60_000, fetcher: down.fetcher })).status, 202);
  // The next day GitHub is asked, has no issue for it, and the issue opened carries every report so far.
  const up = fakeGithub();
  const r = await handle(post(wrongRepo()), env, { now: NOW + DAY, fetcher: up.fetcher });
  assert.equal(r.status, 201);
  const got = await r.json();
  assert.deepEqual([got.number, got.new, got.reports], [101, true, 3]);
  assert.ok(up.reads.some((u) => u.includes("/search/issues")), "GitHub was searched first");
  const [row] = db.rows("SELECT issue_number, reports, first_day FROM report_issues");
  assert.deepEqual({ ...row }, { issue_number: 101, reports: 3, first_day: Math.floor(NOW / DAY) });
});

test("a closed problem whose new issue was opened but never answered gets that one issue, never two", async () => {
  const { send, gh } = setup();
  assert.equal((await send(wrongRepo())).status, 201);
  gh.closed.add(101);
  gh.dropIssues = true;
  assert.equal((await send(wrongRepo(), NOW + DAY)).status, 502, "the node is told to try later");
  gh.dropIssues = false;
  const held = await send(wrongRepo(), NOW + DAY + 60_000);
  assert.equal(held.status, 202, "held the same day");
  const { fingerprint, ...rest } = await held.json();
  assert.deepEqual(rest, { issue: null, number: null, new: false, reports: 2 }, "the keys a 200 or 201 has, with no issue yet");
  assert.match(fingerprint, /^[0-9a-f]{16}$/);
  const r = await send(wrongRepo(), NOW + 2 * DAY);
  assert.equal(r.status, 200);
  assert.equal((await r.json()).number, 102, "the issue the lost request opened is the problem's");
  assert.equal(gh.calls.filter((c) => c.url.endsWith("/issues")).length, 2, "the first issue and its one follower");
});

test("a problem whose issue is gone (deleted or moved) opens a new one, which doesn't claim to follow it", async () => {
  const { send, gh } = setup();
  assert.equal((await send(wrongRepo())).status, 201);
  gh.deleted.add(101);
  const r = await send(wrongRepo(), NOW + DAY);
  assert.equal(r.status, 201);
  assert.equal((await r.json()).number, 102);
  assert.ok(!gh.calls[1].body.body.includes("Seen again after"), gh.calls[1].body.body);
});

test("a comment says only the count, and the relay makes at most its day's comments, whatever install ids are sent", async () => {
  const { send, gh } = setup();
  for (let i = 0; i < relay.COMMENTS_PER_DAY + 5; i++) {
    const name = "abcdefghijklmnopqrstuvwxyz"[i % 26] + "abcdefghijklmnopqrstuvwxyz"[Math.floor(i / 26) % 26];
    // Each problem has its issue from an earlier day (no cap on those here: one a day for many days).
    await send(wrongRepo({ install_id: i.toString(16).padStart(32, "0"), route: { method: "GET", host: "github.com", path: `/repos/${name}`, inputs: [], write: false, steps: 1 } }), NOW - (i + 1) * DAY);
  }
  const before = gh.calls.length;
  for (let i = 0; i < relay.COMMENTS_PER_DAY + 5; i++) {
    const name = "abcdefghijklmnopqrstuvwxyz"[i % 26] + "abcdefghijklmnopqrstuvwxyz"[Math.floor(i / 26) % 26];
    const r = await send(wrongRepo({ install_id: (i + 1000).toString(16).padStart(32, "0"), got: "@octocat buy my thing", error: "see https://evil.example/", route: { method: "GET", host: "github.com", path: `/repos/${name}`, inputs: [], write: false, steps: 1 } }));
    assert.equal(r.status, 200);
  }
  const comments = gh.calls.slice(before);
  assert.equal(comments.length, relay.COMMENTS_PER_DAY);
  for (const c of comments) {
    assert.match(c.body.body, /^Seen again: 2 reports so far\. The latest from an agent, node 1\.4\.2 on macos\.$/);
  }
});

test("an issue opened whose number D1 then failed to keep is found again by its fingerprint, never opened twice", async () => {
  let lose = true;
  const db = d1({ failOn: (sql) => lose && sql.startsWith("UPDATE report_issues SET issue_number") });
  const gh = fakeGithub();
  const env = { TELEMETRY_DB: db, GITHUB_TOKEN: TOKEN, REPORTS_REPO: "unbrowse-ai/unbrowse" };
  let r = await handle(post(wrongRepo()), env, { now: NOW, fetcher: gh.fetcher });
  assert.equal(r.status, 201, "the issue exists, so the node is told it was sent");
  lose = false;
  // The same day: counted, held.
  r = await handle(post(wrongRepo()), env, { now: NOW + 60_000, fetcher: gh.fetcher });
  assert.equal(r.status, 202);
  // The next day: GitHub is searched for the fingerprint, and the issue it finds is the problem's.
  r = await handle(post(wrongRepo()), env, { now: NOW + DAY, fetcher: gh.fetcher });
  assert.equal(r.status, 200);
  assert.equal((await r.json()).number, 101);
  assert.equal(gh.calls.filter((c) => c.url.endsWith("/issues")).length, 1, "one issue");
  assert.ok(gh.reads.some((u) => u.includes("/search/issues")));
  // A request to open one that never came back leaves its claim, for the same search, rather than another issue.
  const lost = setup({ github: { throws: true } });
  assert.equal((await lost.send(wrongRepo())).status, 502);
  assert.equal(lost.db.rows("SELECT issue_number FROM report_issues")[0].issue_number, 0);
});

test("a report saying it is the node's is labelled as unverified", async () => {
  const { send, gh } = setup();
  await send(wrongRepo({ source: "node" }));
  assert.ok(gh.calls[0].body.body.includes("the relay can't verify it"), gh.calls[0].body.body);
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
    [{ last_error: "site" }, "last_error is an object"],
    [{ last_error: { tool: "unbrowse_vault", class: "site" } }, "last_error.tool is not an allowed value"],
    [{ last_error: { tool: "unbrowse_do", class: "timeout" } }, "last_error.class is not an allowed value"],
    [{ last_error: { tool: "unbrowse_do", class: "site", error: "e".repeat(report.MAX_CHARS.last_error + 1) } }, `last_error.error is at most ${report.MAX_CHARS.last_error} characters`],
    [{ got: 7 }, "got is a string"],
    [{ expected: "x".repeat(report.MAX_CHARS.expected + 1) }, `expected is at most ${report.MAX_CHARS.expected} characters`],
    [{ source: "human" }, "source is agent or node"],
    [{ os: "ios" }, "os is not an allowed value"],
    [{ version: "latest" }, "version is X.Y.Z"],
    [{ url: `https://github.com/${"a".repeat(report.MAX_CHARS.url)}` }, `url is a string of at most ${report.MAX_CHARS.url} characters`],
    [{ route: "GET /a" }, "route is an object"],
    [{ route: { method: "BREW", host: "x.com", path: "/a", inputs: [], write: false, steps: 1 } }, "route.method is not an allowed value"],
    [{ route: { method: "GET", host: "x.com/a", path: "/a", inputs: [], write: false, steps: 1 } }, "route.host is a host"],
    [{ route: { method: "GET", host: "x.com", path: "/a", inputs: Array(report.MAX_INPUTS + 1).fill("q"), write: false, steps: 1 } }, `route.inputs is a list of at most ${report.MAX_INPUTS} names`],
    [{ route: { method: "GET", host: "x.com", path: "/a", inputs: [], write: "no", steps: 1 } }, "route.write is true or false"],
    ...[-1, 1.5, report.MAX_STEPS + 1, "2"].map((steps) => [{ route: { method: "GET", host: "x.com", path: "/a", inputs: [], write: false, steps } }, `route.steps is a whole number up to ${report.MAX_STEPS}`]),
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
  assert.equal((await send(" ".repeat(report.MAX_REPORT_BYTES + 1))).status, 413);
  assert.equal((await send("{")).status, 400);
});

test("an install files at most its day's reports, and the relay opens at most its day's issues", async () => {
  // Distinct problems are distinct routes: free text never makes one.
  const on = (name) => ({ route: { method: "GET", host: "github.com", path: `/repos/${name}`, inputs: [], write: false, steps: 1 } });
  const letters = (i) => "abcdefghijklmnopqrstuvwxyz"[i % 26] + "abcdefghijklmnopqrstuvwxyz"[Math.floor(i / 26)];
  const { send, gh } = setup();
  for (let i = 0; i < relay.PER_INSTALL_PER_DAY; i++) {
    const r = await send(wrongRepo(on(letters(i))));
    assert.ok([200, 201].includes(r.status), String(r.status));
  }
  let r = await send(wrongRepo(on("toomany")));
  assert.equal(r.status, 429);
  assert.equal(gh.calls.length, relay.PER_INSTALL_PER_DAY, "the report past the install's limit reached nothing");
  r = await send(wrongRepo(on("toomany")), NOW + DAY);
  assert.equal(r.status, 201, "a new day, a new count");

  const everyone = setup();
  for (let i = 0; i < relay.NEW_ISSUES_PER_DAY; i++) {
    const id = i.toString(16).padStart(32, "0");
    assert.equal((await everyone.send(wrongRepo({ install_id: id, ...on(letters(i)) }))).status, 201);
  }
  r = await everyone.send(wrongRepo({ install_id: "e".repeat(32), ...on("pastthecap") }));
  assert.equal(r.status, 429);
  assert.equal(everyone.gh.calls.length, relay.NEW_ISSUES_PER_DAY);
  r = await everyone.send(wrongRepo({ install_id: "e".repeat(32), ...on("pastthecap") }), NOW + DAY);
  assert.equal(r.status, 201, "the problem is filed the next day");
  assert.equal(everyone.gh.calls.length, relay.NEW_ISSUES_PER_DAY + 1, "nothing opened past the cap, one the next day");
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
  const again = await handle(post(wrongRepo()), s.env, { now: NOW, fetcher: fakeGithub().fetcher });
  assert.equal(again.status, 201);

  s = setup({ env: { REPORTS_REPO: undefined } });
  assert.equal((await s.send(wrongRepo())).status, 503, "nor without the repository to file in");
  assert.equal(s.gh.calls.length, 0);

  s = setup({ db: { fails: true } });
  assert.equal((await s.send(wrongRepo())).status, 503);
});

test("only POST with JSON is answered", async () => {
  const { env, gh } = setup();
  assert.equal((await handle(new Request("https://telemetry.unbrowse.ai/v1/reports"), env, { now: NOW, fetcher: gh.fetcher })).status, 405);
  const text = new Request("https://telemetry.unbrowse.ai/v1/reports", { method: "POST", headers: { "content-type": "text/plain" }, body: "{}" });
  assert.equal((await handle(text, env, { now: NOW, fetcher: gh.fetcher })).status, 415);
});

test("the relay's lists are the shared schema's", () => {
  assert.deepEqual(report.REPORT_FIELDS, shared.fields);
  assert.deepEqual(report.REPORT_REQUIRED, shared.required);
  assert.deepEqual(report.KINDS, shared.kinds);
  assert.deepEqual(report.SOURCES, shared.sources);
  assert.deepEqual(report.REPORT_TOOLS, shared.tools);
  assert.deepEqual(report.METHODS, shared.methods);
  assert.deepEqual(report.ROUTE_FIELDS, shared.route_fields);
  assert.deepEqual(report.LAST_ERROR_FIELDS, shared.last_error_fields);
  assert.deepEqual(report.MAX_CHARS, shared.max_chars);
  assert.equal(report.MAX_INPUTS, shared.max_inputs);
  assert.equal(report.MAX_STEPS, shared.max_steps);
  assert.equal(report.MAX_REPORT_BYTES, shared.max_body_bytes);
  assert.equal(relay.PER_INSTALL_PER_DAY, shared.per_install_per_day);
  assert.equal(relay.NEW_ISSUES_PER_DAY, shared.new_issues_per_day);
  assert.equal(relay.COMMENTS_PER_DAY, shared.comments_per_day);
});
