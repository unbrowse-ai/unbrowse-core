// The owner's live events on their own: how one server-sent event reads, and an EventStream over a fetch that hands it
// streams to write to, so a test can cut, end and refuse them. owner.test.ts runs the same stream against the fake
// node's owner door.
import { test } from "node:test";
import assert from "node:assert/strict";
import { EventStream, parseEvent } from "../src/events.js";
import { UnbrowseError } from "../src/errors.js";
import type { Transport } from "../src/http.js";

test("an event reads its name and its data, as JSON when it is JSON", () => {
  assert.deepEqual(parseEvent('event: call\ndata: {"phase":"start"}'), { name: "call", payload: { phase: "start" } });
  assert.deepEqual(parseEvent("data: plain words"), { name: "message", payload: "plain words" }, "unnamed, and not JSON");
  assert.deepEqual(parseEvent("event: note\ndata: one\ndata: two"), { name: "note", payload: "one\ntwo" }, "lines of data join");
  assert.deepEqual(parseEvent("event:tight\ndata:null"), { name: "tight", payload: null }, "no space after the colon");
  assert.deepEqual(parseEvent("event: x\ndata:  two spaces"), { name: "x", payload: " two spaces" }, "only one space is the field's");
  assert.deepEqual(parseEvent("data"), { name: "message", payload: "" }, "a field with no colon has no value");
  assert.deepEqual(parseEvent("id: 7\nretry: 100\ndata: 1"), { name: "message", payload: 1 }, "other fields are passed over");
});

test("a block with no data is no event: a comment, a keep-alive, a name alone", () => {
  assert.equal(parseEvent(": keep-alive"), undefined);
  assert.equal(parseEvent("event: activity"), undefined);
  assert.equal(parseEvent(""), undefined);
});

/** A fetch that answers each connection with a stream the test writes to, or with the answer `refuse` gives. */
function server(refuse?: (n: number) => Response | undefined) {
  const lines: ReadableStreamDefaultController<Uint8Array>[] = [];
  let connections = 0;
  const fetch = async (_url: string | URL | Request, init: RequestInit = {}) => {
    const n = connections++;
    const refused = refuse?.(n);
    if (refused) return refused;
    const body = new ReadableStream<Uint8Array>({ start: (c) => void lines.push(c) });
    init.signal?.addEventListener("abort", () => lines[n]?.error(init.signal?.reason));
    return new Response(body, { status: 200, headers: { "content-type": "text/event-stream" } });
  };
  const transport: Transport = { baseUrl: "http://127.0.0.1:7788", token: "t", timeoutMs: 1000, fetch: fetch as typeof globalThis.fetch };
  const encoder = new TextEncoder();
  return {
    transport,
    get connections() {
      return connections;
    },
    write: (n: number, text: string) => lines[n]?.enqueue(encoder.encode(text)),
    end: (n: number) => lines[n]?.close(),
  };
}

const until = async (check: () => boolean, ms = 3000) => {
  const end = Date.now() + ms;
  while (!check()) {
    if (Date.now() > end) throw new Error("timed out waiting");
    await new Promise((r) => setTimeout(r, 5));
  }
};

test("a stream fires open, then each event to its listeners, however the bytes are cut", async () => {
  const s = server();
  const stream = new EventStream(s.transport);
  const got: unknown[] = [];
  let opened = 0;
  stream.on("open", () => opened++);
  stream.on("call", (p) => got.push(p));
  const off = stream.on("call", () => got.push("second listener"));
  await until(() => opened === 1);
  s.write(0, 'event: call\r\ndata: {"phase":"st');
  s.write(0, 'art"}\r\n\r\n');
  await until(() => got.length === 2);
  off();
  s.write(0, 'event: call\ndata: {"phase":"end"}\n\n');
  await until(() => got.length === 3);
  assert.deepEqual(got, [{ phase: "start" }, "second listener", { phase: "end" }]);
  stream.close();
  assert.equal(stream.closed, true);
});

test("a stream the node ends comes back by itself, and fires open again", async () => {
  const s = server();
  const errors: UnbrowseError[] = [];
  const stream = new EventStream(s.transport, (e) => errors.push(e));
  let opened = 0;
  stream.on("open", () => opened++);
  await until(() => opened === 1);
  s.end(0);
  await until(() => opened === 2 && s.connections === 2);
  assert.deepEqual(errors, [], "a stream that ended cleanly isn't an error");
  stream.close();
});

test("a refusal and a stream with no body are reported, and the stream keeps trying until it is closed", async () => {
  const s = server((n) => (n === 0 ? new Response(JSON.stringify({ error: "the owner's token only" }), { status: 401 }) : n === 1 ? new Response(null, { status: 200 }) : undefined));
  const errors: UnbrowseError[] = [];
  const stream = new EventStream(s.transport, (e) => errors.push(e));
  let opened = 0;
  stream.on("open", () => opened++);
  await until(() => opened === 1, 5000);
  assert.deepEqual(errors.map((e) => [e.code, e.message]), [
    ["unauthorized", "the owner's token only"],
    ["unreachable", "the node's event stream had no body"],
  ]);
  stream.close();
  const after = s.connections;
  await new Promise((r) => setTimeout(r, 50));
  assert.equal(s.connections, after, "a closed stream doesn't reconnect");
});
