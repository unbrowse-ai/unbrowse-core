// The owner's live events on their own: how one server-sent event reads, and an EventStream over a fetch that hands it
// streams to write to, so a test can cut, end and refuse them. owner.test.ts runs the same stream against the fake
// node's owner door.
import { mock, test } from "node:test";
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
  const signals: (AbortSignal | undefined)[] = [];
  const at: number[] = [];
  let connections = 0;
  const fetch = async (_url: string | URL | Request, init: RequestInit = {}) => {
    const n = connections++;
    signals.push(init.signal ?? undefined);
    at.push(Date.now());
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
    signals,
    at,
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

/** Lets the stream's promises run: what it does between two ticks of the mocked clock. */
const settle = async () => {
  for (let i = 0; i < 20; i++) await new Promise((r) => setImmediate(r));
};

/** Runs `body` with the clock mocked, so the waits between tries are ticked through, never slept. */
async function onMockClock(body: () => Promise<void>) {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    await body();
  } finally {
    mock.timers.reset();
  }
}

test("a refusal and a stream with no body are reported, and the stream keeps trying until it is closed", () =>
  onMockClock(async () => {
    const s = server((n) => (n === 0 ? new Response(JSON.stringify({ error: "the owner's token only" }), { status: 401 }) : n === 1 ? new Response(null, { status: 200 }) : undefined));
    const errors: UnbrowseError[] = [];
    const stream = new EventStream(s.transport, (e) => errors.push(e));
    let opened = 0;
    stream.on("open", () => opened++);
    await settle();
    mock.timers.tick(500);
    await settle();
    mock.timers.tick(1000);
    await settle();
    assert.equal(opened, 1);
    assert.deepEqual(errors.map((e) => [e.code, e.message]), [
      ["unauthorized", "the owner's token only"],
      ["bad_response", "the node's event stream had no body"],
    ]);
    stream.close();
    assert.equal(s.signals[s.signals.length - 1]?.aborted, true, "closing aborts the open connection");
    const after = s.connections;
    mock.timers.tick(60_000);
    await settle();
    assert.equal(s.connections, after, "a closed stream doesn't reconnect, however long");
  }));

test("a stream that opens and drops at once backs off, rather than retrying every half second", () =>
  onMockClock(async () => {
    const s = server((n) => (n < 3 ? new Response("", { status: 200 }) : undefined));
    const stream = new EventStream(s.transport, () => {});
    const triesAfter = async (ms: number) => {
      mock.timers.tick(ms);
      await settle();
      return s.connections;
    };
    await settle();
    assert.equal(s.connections, 1);
    assert.deepEqual([await triesAfter(499), await triesAfter(1)], [1, 2], "the first wait is half a second");
    assert.deepEqual([await triesAfter(999), await triesAfter(1)], [2, 3], "the next twice that, since nothing came");
    assert.deepEqual([await triesAfter(1999), await triesAfter(1)], [3, 4]);
    stream.close();
  }));

test("without onError, a failure is reported once while it repeats, not at every retry", () =>
  onMockClock(async () => {
    const s = server((n) => (n < 3 ? new Response(JSON.stringify({ error: "the owner's token only" }), { status: 401 }) : undefined));
    const reported: unknown[] = [];
    const logged = console.error;
    console.error = (e: unknown) => void reported.push(e);
    try {
      const stream = new EventStream(s.transport);
      let opened = false;
      stream.on("open", () => (opened = true));
      for (const ms of [0, 500, 1000, 2000]) {
        mock.timers.tick(ms);
        await settle();
      }
      assert.equal(opened, true);
      stream.close();
    } finally {
      console.error = logged;
    }
    assert.equal(reported.length, 1, "three refusals in a row, said once");
    assert.ok(reported[0] instanceof UnbrowseError && reported[0].code === "unauthorized");
  }));

test("a line end cut between its CR and its LF is one line end, not two", async () => {
  const s = server();
  const stream = new EventStream(s.transport);
  const got: unknown[] = [];
  let opened = false;
  stream.on("open", () => (opened = true));
  stream.on("call", (p) => got.push(p));
  await until(() => opened);
  s.write(0, "event: call\r");
  s.write(0, '\ndata: {"phase":"start"}\r');
  s.write(0, "\n\r");
  s.write(0, "\n");
  await until(() => got.length === 1);
  assert.deepEqual(got, [{ phase: "start" }], "the event keeps its name and its data");
  stream.close();
});

test("a line that carried events and then broke starts its wait over", () =>
  onMockClock(async () => {
    let connection = 0;
    const lines: ReadableStreamDefaultController<Uint8Array>[] = [];
    const fetch = async () => {
      connection++;
      return new Response(new ReadableStream<Uint8Array>({ start: (c) => void lines.push(c) }), { status: 200 });
    };
    const transport: Transport = { baseUrl: "http://127.0.0.1:7788", timeoutMs: 1000, fetch: fetch as typeof globalThis.fetch };
    const stream = new EventStream(transport, () => {});
    await settle();
    lines[0]?.error(new Error("connection reset"));
    await settle();
    mock.timers.tick(500);
    await settle();
    assert.equal(connection, 2, "an empty line that broke waits half a second");
    lines[1]?.enqueue(new TextEncoder().encode("event: activity\ndata: null\n\n"));
    await settle();
    lines[1]?.error(new Error("connection reset"));
    await settle();
    mock.timers.tick(500);
    await settle();
    assert.equal(connection, 3, "it carried an event, so the wait is half a second again, not a second");
    stream.close();
  }));
