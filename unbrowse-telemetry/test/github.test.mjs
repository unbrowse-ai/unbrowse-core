// The GitHub client on its own: every call answers `{ ok: true, value }` or `{ ok: false, reason }`, and the reason
// tells a call that may have happened (`unknown`) from one that didn't (`refused`), and a missing issue (`gone`).
import { test } from "node:test";
import assert from "node:assert/strict";

import { github } from "../src/github.js";

const json = (body, status = 200) => new Response(JSON.stringify(body), { status });

/** A client whose every call is answered by `answer(url, init)`, keeping what it was sent. */
function client(answer) {
  const sent = [];
  const gh = github({
    token: "t",
    repo: "o/r",
    fetcher: async (url, init) => {
      sent.push({ url, ...init });
      return answer(url, init);
    },
  });
  return { gh, sent };
}

test("each call says its verb and goes to the repository's API with the token", async () => {
  const { gh, sent } = client((url) => (url.includes("/search/") ? json({ items: [] }) : json({ number: 7, html_url: "u", state: "open" }, 201)));
  await gh.state(7);
  await gh.find("abcd");
  await gh.open({ title: "t", body: "b", labels: ["x"] });
  await gh.comment(7, "seen");
  assert.deepEqual(
    sent.map((c) => [c.method, c.url]),
    [
      ["GET", "https://api.github.com/repos/o/r/issues/7"],
      ["GET", `https://api.github.com/search/issues?q=${encodeURIComponent("repo:o/r is:issue is:open in:body abcd")}`],
      ["POST", "https://api.github.com/repos/o/r/issues"],
      ["POST", "https://api.github.com/repos/o/r/issues/7/comments"],
    ],
  );
  assert.ok(sent.every((c) => c.headers.authorization === "Bearer t"));
  assert.equal(sent[0].body, undefined, "a GET sends no body");
  assert.deepEqual(JSON.parse(sent[3].body), { body: "seen" });
});

test("a call that never came back, or whose answer can't be read, is unknown; one GitHub turned down is refused", async () => {
  const each = (gh) => Promise.all([gh.state(1), gh.find("f"), gh.open({ title: "", body: "", labels: [] }), gh.comment(1, "")]);
  for (const r of await each(client(() => Promise.reject(new Error("the connection dropped"))).gh)) {
    assert.deepEqual(r, { ok: false, reason: "unknown" });
  }
  for (const r of await each(client(() => json({ message: "Bad credentials" }, 401)).gh)) assert.deepEqual(r, { ok: false, reason: "refused" });
  for (const r of await each(client(() => json({ message: "Server Error" }, 502)).gh)) assert.deepEqual(r, { ok: false, reason: "refused" });
  for (const r of await each(client(() => json({ message: "Not Found" }, 404)).gh)) assert.deepEqual(r, { ok: false, reason: "gone" });
  assert.deepEqual(await client(() => json({}, 410)).gh.state(1), { ok: false, reason: "gone" });
  // A 2xx that isn't what was asked for: it happened, but what happened can't be told, so it may have.
  assert.deepEqual(await client(() => json({ id: 1 }, 201)).gh.open({ title: "", body: "", labels: [] }), { ok: false, reason: "unknown" });
  assert.deepEqual(await client(() => new Response("<html>", { status: 201 })).gh.open({ title: "", body: "", labels: [] }), { ok: false, reason: "unknown" });
  assert.deepEqual(await client(() => json({ number: 1 })).gh.state(1), { ok: false, reason: "unknown" }, "no state is no answer");
  assert.deepEqual(await client(() => json({ total_count: 0 })).gh.find("f"), { ok: false, reason: "unknown" }, "no items is no answer");
  // A comment's answer needs no reading: 2xx is enough.
  assert.deepEqual(await client(() => new Response("", { status: 201 })).gh.comment(1, "x"), { ok: true, value: true });
});

test("find answers the issue whose body holds the fingerprint, or null when none does", async () => {
  const items = [
    { number: 3, html_url: "u3", body: "another problem" },
    { number: "4", html_url: "u4", body: "fingerprint `abcd`" },
    { number: 5, html_url: "u5", body: "Fingerprint `abcd`." },
  ];
  const { gh } = client(() => json({ items }));
  assert.deepEqual(await gh.find("abcd"), { ok: true, value: { number: 5, html_url: "u5" } }, "an item without a whole number is skipped");
  assert.deepEqual(await gh.find("ffff"), { ok: true, value: null });
  assert.deepEqual(await client(() => json({ number: 9, html_url: "u9", state: "closed" })).gh.state(9), { ok: true, value: "closed" });
});
