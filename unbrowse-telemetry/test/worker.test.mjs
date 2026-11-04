import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";

import { hourOf } from "../src/events.js";
import worker, { handle } from "../src/index.js";
import * as schema from "../src/schema.js";
import { d1 } from "./d1.mjs";

const ID = "0123456789abcdef0123456789abcdef";
const event = (over = {}) => ({
  event: "tool_call",
  version: "1.4.2",
  os: "macos",
  install_id: ID,
  tool: "unbrowse_do",
  outcome: "ok",
  duration_ms: 120,
  ...over,
});

/** D1 on Node's SQLite, loaded with ../schema.sql. `rows` are the events kept, each as its columns in order (the
 *  hour, then the eight fields), so a test reads exactly what a query would. */
function store(over) {
  const db = d1(over);
  return { db, rows: () => db.rows(`SELECT received_hour, ${schema.FIELDS.join(", ")} FROM events ORDER BY id`).map((r) => Object.values(r)) };
}

function post(body, headers = {}) {
  return new Request("https://telemetry.unbrowse.ai/v1/events", {
    method: "POST",
    headers: { "content-type": "application/json", ...headers },
    body: typeof body === "string" ? body : JSON.stringify(body),
  });
}

test("a valid batch is kept, one row per event, with its fields and the hour", async () => {
  const { db, rows } = store();
  const now = Date.UTC(2026, 9, 29, 13, 47, 12);
  const r = await handle(post({ events: [event(), event({ event: "node_start", tool: undefined, duration_ms: undefined })] }), { TELEMETRY_DB: db }, { now });
  assert.equal(r.status, 204);
  assert.equal(rows().length, 2);
  assert.deepEqual(rows()[0], [hourOf(now), "tool_call", "1.4.2", "macos", ID, "unbrowse_do", "ok", 120, null]);
  assert.deepEqual(rows()[1], [hourOf(now), "node_start", "1.4.2", "macos", ID, null, "ok", null, null]);
  assert.equal(hourOf(now), Date.UTC(2026, 9, 29, 13) / 1000);
});

test("a field not on the list refuses the batch, and nothing is kept", async () => {
  for (const field of ["url", "host", "ip", "cookie", "body", "user", "name"]) {
    const { db, rows } = store();
    const r = await handle(post({ events: [event(), event({ [field]: "x" })] }), { TELEMETRY_DB: db });
    assert.equal(r.status, 400, field);
    assert.equal((await r.json()).error, `event 1: field not allowed: ${field}`);
    assert.equal(rows().length, 0, field);
  }
  const { db, rows } = store();
  const r = await handle(post({ events: [event()], ip: "1.2.3.4" }), { TELEMETRY_DB: db });
  assert.equal(r.status, 400);
  assert.equal(rows().length, 0);
});

test("a value that looks like an address is refused", async () => {
  for (const v of [
    "https://hn.algolia.com/?q=rust",
    "hn.algolia.com",
    "www.example.co.uk",
    "localhost:7788",
    "10.0.0.1",
    "::1",
    "lewis@unbrowse.ai",
    "/v1/routes/abc?x=1",
    "a b",
  ]) {
    assert.ok(schema.urlLike(v), v);
    for (const field of ["tool", "event", "outcome", "error_class", "os", "version", "install_id"]) {
      const { db, rows } = store();
      const r = await handle(post({ events: [event({ [field]: v })] }), { TELEMETRY_DB: db });
      assert.equal(r.status, 400, `${field}=${v}`);
      assert.equal((await r.json()).error, `event 0: ${field} looks like an address`);
      assert.equal(rows().length, 0);
    }
  }
  for (const v of ["1.4.2", "1.0.0-rc.1", "/v1/routes/{id}/call", "unbrowse_do", ID]) assert.ok(!schema.urlLike(v), v);
});

test("values off their lists, or of the wrong shape, are refused", () => {
  const bad = [
    { tool: "unbrowse_vault" },
    { event: "page_view" },
    { outcome: "maybe" },
    { error_class: "timeout_at_example" },
    { os: "ios" },
    { version: "latest" },
    { install_id: "not-hex" },
    { install_id: ID.toUpperCase() },
    { duration_ms: -1 },
    { duration_ms: 1.5 },
    { duration_ms: schema.MAX_DURATION_MS + 1 },
    { duration_ms: "120" },
    { tool: 7 },
  ];
  for (const over of bad) assert.ok(schema.checkEvent(event(over)), JSON.stringify(over));
  const missing = event();
  delete missing.install_id;
  assert.equal(schema.checkEvent(missing), "missing field: install_id");
  assert.equal(schema.checkEvent(event()), null);
});

test("a batch is bounded in events and in bytes", async () => {
  const { db, rows } = store();
  let r = await handle(post({ events: Array.from({ length: schema.MAX_EVENTS + 1 }, () => event()) }), { TELEMETRY_DB: db });
  assert.equal(r.status, 400);
  r = await handle(post({ events: [] }), { TELEMETRY_DB: db });
  assert.equal(r.status, 400);
  r = await handle(post(" ".repeat(schema.MAX_BODY_BYTES + 1)), { TELEMETRY_DB: db });
  assert.equal(r.status, 413);
  assert.equal(rows().length, 0);
});

test("the caller's address and headers are never kept", async () => {
  const { db } = store();
  const r = await handle(
    post({ events: [event()] }, { "cf-connecting-ip": "203.0.113.9", "x-forwarded-for": "203.0.113.9", "user-agent": "unbrowse-node/1.4.2 (lewis-mbp)" }),
    { TELEMETRY_DB: db },
  );
  assert.equal(r.status, 204);
  const kept = db.rows("SELECT * FROM events");
  assert.ok(!JSON.stringify(kept).includes("203.0.113.9"));
  assert.ok(!JSON.stringify(kept).includes("lewis-mbp"));
  assert.deepEqual(Object.keys(kept[0]), ["id", "received_hour", ...schema.FIELDS], "the hour and the eight fields, nothing more");
  // The worker reads no header but the body's type and length, in any of its modules.
  const dir = new URL("../src/", import.meta.url);
  const src = readdirSync(dir).map((f) => readFileSync(new URL(f, dir), "utf8")).join("\n");
  const read = [...src.matchAll(/headers\.get\("([^"]+)"\)/g)].map((m) => m[1]).sort();
  assert.deepEqual(read, ["content-length", "content-type"]);
  assert.ok(!/request\.headers\.(entries|forEach|keys|values)|cf-connecting-ip|request\.cf\b/.test(src), "no other way in to the headers");
});

test("only POST /v1/events with JSON is answered", async () => {
  const env = { TELEMETRY_DB: d1() };
  assert.equal((await worker.fetch(new Request("https://telemetry.unbrowse.ai/"), env)).status, 404);
  assert.equal((await handle(new Request("https://telemetry.unbrowse.ai/v1/events"), env)).status, 405);
  assert.equal((await handle(post("{", {}), env)).status, 400);
  assert.equal((await handle(post({ events: [event()] }, { "content-type": "text/plain" }), env)).status, 415);
});

test("a store that's down refuses the batch; the node drops it", async () => {
  const r = await handle(post({ events: [event()] }), { TELEMETRY_DB: d1({ fails: true }) });
  assert.equal(r.status, 503);
});

test("the worker's lists are the shared schema's", () => {
  const shared = JSON.parse(readFileSync(new URL("../schema.json", import.meta.url), "utf8"));
  assert.deepEqual(schema.FIELDS, shared.fields);
  assert.deepEqual(schema.REQUIRED, shared.required);
  assert.deepEqual(schema.EVENTS, shared.events);
  assert.deepEqual(schema.EVENT_TOOLS, shared.tools);
  assert.deepEqual(schema.OUTCOMES, shared.outcomes);
  assert.deepEqual(schema.ERROR_CLASSES, shared.error_classes);
  assert.deepEqual(schema.OSES, shared.oses);
  assert.equal(schema.MAX_DURATION_MS, shared.max_duration_ms);
  assert.equal(schema.MAX_EVENTS, shared.max_events);
  assert.equal(schema.MAX_BODY_BYTES, shared.max_body_bytes);
});
