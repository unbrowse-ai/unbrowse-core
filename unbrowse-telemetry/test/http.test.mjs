// Reading a request's body (src/http.js) on its own: what is refused, with which answer, and a body too long is cut
// off rather than read whole.
import { test } from "node:test";
import assert from "node:assert/strict";

import { readJson } from "../src/http.js";

const RULES = { limit: 16, notPost: "POST it", unit: "a thing" };
const req = (body, { method = "POST", type = "application/json", headers = {} } = {}) =>
  new Request("https://t.example/x", { method, headers: { "content-type": type, ...headers }, body, ...(body instanceof ReadableStream ? { duplex: "half" } : {}) });

test("readJson answers 405, 415, 413 or 400 for what it refuses, or the parsed body", async () => {
  const status = async (r) => (await readJson(r, RULES)).error?.status;
  assert.equal(await status(new Request("https://t.example/x")), 405);
  assert.equal(await status(req("{}", { type: "text/plain" })), 415);
  assert.equal(await status(req("{}", { type: "Application/JSON; charset=utf-8" })), undefined, "the type is read case-blind, with parameters");
  assert.equal(await status(req("x".repeat(17))), 413);
  assert.equal(await status(req("{")), 400);
  assert.deepEqual((await readJson(req('{"a":1}'), RULES)).value, { a: 1 });
  const refused = /** @type {Response} */ ((await readJson(req("x".repeat(17)), RULES)).error);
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
  assert.equal(read.error?.status, 413);
  assert.ok(pulled < 10, `read ${pulled} chunks of a 16-byte limit`);
});

test("a body that breaks off as it is read is refused with an answer, never thrown", async () => {
  let sent = 0;
  const stream = new ReadableStream({
    pull(c) {
      if (sent++ === 0) return c.enqueue(new TextEncoder().encode("{"));
      c.error(new Error("the client went away"));
    },
  });
  const read = await readJson(req(stream), { ...RULES, limit: 1000 });
  assert.equal(read.error?.status, 400);
  assert.deepEqual(await /** @type {Response} */ (read.error).json(), { error: "the body couldn't be read" });
});
