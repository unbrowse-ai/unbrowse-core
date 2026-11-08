import { beforeAll, expect, test } from "bun:test";
import { bridgeFetch, type Nanoui, type Reply } from "./bridge";

beforeAll(() => {
  // The page's own address, which a relative /owner/… is read against.
  (globalThis as { location?: unknown }).location ??= { href: "http://app.local/" };
});

/** A fake of the app's bridge: records what the page sends, and lets the test say what the app answers. */
function fakeBridge(connected = false) {
  const handlers = new Map<string, (p: any) => void>();
  const sent: unknown[][] = [];
  const bridge: Nanoui = {
    call: async (method, ...args) => {
      if (method === "Owner.connected") return connected;
      sent.push(args);
      return null;
    },
    on: (event, fn) => {
      handlers.set(event, fn);
      return () => handlers.delete(event);
    },
  };
  const emit = (event: string, payload: unknown) => handlers.get(event)?.(payload);
  return { fetch: bridgeFetch(bridge), sent, reply: (r: Reply) => emit("owner_reply", r), event: (name: string, data = "") => emit("owner_event", { name, data }) };
}

const tick = () => new Promise((r) => setTimeout(r, 0));

test("each answer reaches the request that asked, whatever order they come back in", async () => {
  const app = fakeBridge();
  const a = app.fetch("/owner/wallet", { method: "POST", body: "{}" });
  const b = app.fetch("/owner/money", { method: "POST", body: "{}" });
  await tick();
  expect(app.sent.map((s) => s[2])).toEqual(["/owner/wallet", "/owner/money"]);
  const [idA, idB] = app.sent.map((s) => s[0] as number);
  app.reply({ id: idB, status: 200, body: '"money"', base64: false });
  app.reply({ id: idA, status: 200, body: '"wallet"', base64: false });
  expect(await (await a).json()).toBe("wallet");
  expect(await (await b).json()).toBe("money");
});

test("status 0 is the app failing to reach the node: a network error, as fetch gives", async () => {
  const app = fakeBridge();
  const r = app.fetch("/owner/wallet", { method: "POST" });
  await tick();
  app.reply({ id: app.sent[0][0] as number, status: 0, body: "", base64: false });
  await expect(r).rejects.toThrow(TypeError);
});

test("an aborted request stops waiting, and a late answer to it goes nowhere", async () => {
  const app = fakeBridge();
  const stop = new AbortController();
  const r = app.fetch("/owner/wallet", { method: "POST", signal: stop.signal });
  await tick();
  stop.abort();
  await expect(r).rejects.toThrow("aborted");
  app.reply({ id: app.sent[0][0] as number, status: 200, body: "{}", base64: false });
});

test("the events stream waits for the line, frames each line of data, and ends when the line drops", async () => {
  const app = fakeBridge();
  let opened = false;
  const res = app.fetch("/owner/events").then((r) => ((opened = true), r));
  await tick();
  expect(opened).toBe(false);
  app.event("open");
  const reader = (await res).body!.getReader();
  app.event("activity", "one\ntwo");
  const chunk = new TextDecoder().decode((await reader.read()).value);
  expect(chunk).toBe("event: activity\ndata: one\ndata: two\n\n");
  app.event("closed");
  expect((await reader.read()).done).toBe(true);
});

test("a page loaded after the line came up opens the stream at once", async () => {
  const app = fakeBridge(true);
  await tick();
  const res = await app.fetch("/owner/events");
  expect(res.headers.get("content-type")).toBe("text/event-stream");
});
