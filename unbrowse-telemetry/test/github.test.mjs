// The GitHub client on its own: every call answers `{ ok: true, value }` or `{ ok: false, reason }`, and the reason
// tells a call that may have happened (`unreachable`) from one that didn't (`refused`).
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
      ["GET", `https://api.github.com/search/issues?q=${encodeURIComponent("repo:o/r is:issue in:body abcd")}`],
      ["POST", "https://api.github.com/repos/o/r/issues"],
      ["POST", "https://api.github.com/repos/o/r/issues/7/comments"],
    ],
  );
  assert.ok(sent.every((c) => c.headers.authorization === "Bearer t"));
  assert.equal(sent[0].body, undefined, "a GET sends no body");
  assert.deepEqual(JSON.parse(sent[3].body), { body: "seen" });
});

test("a call that never came back is unreachable; one GitHub answered badly is refused", async () => {
  const down = client(() => Promise.reject(new Error("the connection dropped"))).gh;
  for (const r of [await down.state(1), await down.find("f"), await down.open({ title: "", body: "", labels: [] }), await down.comment(1, "")]) {
    assert.deepEqual(r, { ok: false, reason: "unreachable" });
  }
  const no = client(() => json({ message: "Bad credentials" }, 401)).gh;
  for (const r of [await no.state(1), await no.find("f"), await no.open({ title: "", body: "", labels: [] }), await no.comment(1, "")]) {
    assert.deepEqual(r, { ok: false, reason: "refused" });
  }
  // 2xx that isn't what was asked for: no issue number, or no JSON at all.
  assert.deepEqual(await client(() => json({ id: 1 }, 201)).gh.open({ title: "", body: "", labels: [] }), { ok: false, reason: "refused" });
  assert.deepEqual(await client(() => new Response("<html>", { status: 200 })).gh.state(1), { ok: false, reason: "refused" });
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
