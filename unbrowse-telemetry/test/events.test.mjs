// POST /v1/events end to end through handle() (src/index.js, ingest.js, event.js), with D1 on Node's SQLite
// (./d1.mjs): what a batch may hold, what is kept of it, and that nothing about the caller is.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

import { hourOf } from "../src/ingest.js";
import worker, { handle } from "../src/index.js";
import * as check from "../src/check.js";
import * as event from "../src/event.js";
import { d1 } from "./d1.mjs";

const ID = "0123456789abcdef0123456789abcdef";
const anEvent = (over = {}) => ({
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
  return { db, rows: () => db.rows(`SELECT received_hour, ${event.EVENT_FIELDS.join(", ")} FROM events ORDER BY id`).map((r) => Object.values(r)) };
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
  const r = await handle(post({ events: [anEvent(), anEvent({ event: "node_start", tool: undefined, duration_ms: undefined })] }), { TELEMETRY_DB: db }, { now });
  assert.equal(r.status, 204);
  assert.equal(rows().length, 2);
  assert.deepEqual(rows()[0], [hourOf(now), "tool_call", "1.4.2", "macos", ID, "unbrowse_do", "ok", 120, null]);
  assert.deepEqual(rows()[1], [hourOf(now), "node_start", "1.4.2", "macos", ID, null, "ok", null, null]);
  assert.equal(hourOf(now), Date.UTC(2026, 9, 29, 13) / 1000);
});

test("a field not on the list refuses the batch, and nothing is kept", async () => {
  for (const field of ["url", "host", "ip", "cookie", "body", "user", "name"]) {
    const { db, rows } = store();
    const r = await handle(post({ events: [anEvent(), anEvent({ [field]: "x" })] }), { TELEMETRY_DB: db });
    assert.equal(r.status, 400, field);
    assert.equal((await r.json()).error, `event 1: field not allowed: ${field}`);
    assert.equal(rows().length, 0, field);
  }
  const { db, rows } = store();
  const r = await handle(post({ events: [anEvent()], ip: "1.2.3.4" }), { TELEMETRY_DB: db });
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
    assert.ok(event.isAddressLike(v), v);
    for (const field of ["tool", "event", "outcome", "error_class", "os", "version", "install_id"]) {
      const { db, rows } = store();
      const r = await handle(post({ events: [anEvent({ [field]: v })] }), { TELEMETRY_DB: db });
      assert.equal(r.status, 400, `${field}=${v}`);
      assert.equal((await r.json()).error, `event 0: ${field} looks like an address`);
      assert.equal(rows().length, 0);
    }
  }
  for (const v of ["1.4.2", "1.0.0-rc.1", "/v1/routes/{id}/call", "unbrowse_do", ID]) assert.ok(!event.isAddressLike(v), v);
  // A version's pre-release is a shape, not a list: it could spell a host, and the address rule keeps that out.
  const { db, rows } = store();
  const r = await handle(post({ events: [anEvent({ version: "1.0.0-evil.com" })] }), { TELEMETRY_DB: db });
  assert.equal((await r.json()).error, "event 0: version looks like an address");
  assert.equal(rows().length, 0);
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
    { duration_ms: event.MAX_DURATION_MS + 1 },
    { duration_ms: "120" },
    { tool: 7 },
  ];
  for (const over of bad) assert.ok(event.checkEvent(anEvent(over)), JSON.stringify(over));
  const missing = anEvent();
  delete missing.install_id;
  assert.equal(event.checkEvent(missing), "missing field: install_id");
  assert.equal(event.checkEvent(anEvent()), null);
});

test("a batch is bounded in events and in bytes", async () => {
  const { db, rows } = store();
  let r = await handle(post({ events: Array.from({ length: event.MAX_EVENTS + 1 }, () => anEvent()) }), { TELEMETRY_DB: db });
  assert.equal(r.status, 400);
  r = await handle(post({ events: [] }), { TELEMETRY_DB: db });
  assert.equal(r.status, 400);
  r = await handle(post(" ".repeat(event.MAX_BATCH_BYTES + 1)), { TELEMETRY_DB: db });
  assert.equal(r.status, 413);
  assert.equal(rows().length, 0);
});

test("the caller's address and headers are never kept", async () => {
  const { db } = store();
  const r = await handle(
    post({ events: [anEvent()] }, { "cf-connecting-ip": "203.0.113.9", "x-forwarded-for": "203.0.113.9", "user-agent": "unbrowse-node/1.4.2 (lewis-mbp)" }),
    { TELEMETRY_DB: db },
  );
  assert.equal(r.status, 204);
  const kept = db.rows("SELECT * FROM events");
  assert.ok(!JSON.stringify(kept).includes("203.0.113.9"));
  assert.ok(!JSON.stringify(kept).includes("lewis-mbp"));
  assert.deepEqual(Object.keys(kept[0]), ["id", "received_hour", ...event.EVENT_FIELDS], "the hour and the eight fields, nothing more");
});

/** A request whose headers note every name read from them, however they are read. */
function watched(request) {
  const read = new Set();
  const headers = new Proxy(request.headers, {
    get(target, key) {
      const value = Reflect.get(target, key, target);
      if (typeof value !== "function") return value;
      return (...args) => {
        if (key === "get" || key === "has") read.add(String(args[0]).toLowerCase());
        else read.add(`<${String(key)}>`);
        return value.apply(target, args);
      };
    },
  });
  const proxied = new Proxy(request, {
    get(target, key) {
      if (key === "headers") return headers;
      if (key === "cf") read.add("<cf>");
      const value = Reflect.get(target, key, target);
      return typeof value === "function" ? value.bind(target) : value;
    },
  });
  return { request: proxied, read };
}

test("the worker reads no header but the body's type and length, on either endpoint", async () => {
  const spy = { "cf-connecting-ip": "203.0.113.9", "user-agent": "unbrowse-node/1.4.2 (lewis-mbp)" };
  const events = watched(post({ events: [anEvent()] }, spy));
  assert.equal((await handle(events.request, { TELEMETRY_DB: d1() })).status, 204);
  const report = watched(
    new Request("https://telemetry.unbrowse.ai/v1/reports", {
      method: "POST",
      headers: { "content-type": "application/json", ...spy },
      body: JSON.stringify({ kind: "other", summary: "s", version: "1.4.2", os: "linux", source: "agent", install_id: ID }),
    }),
  );
  const env = { TELEMETRY_DB: d1(), GITHUB_TOKEN: "t", REPORTS_REPO: "o/r" };
  const fetcher = async () => new Response(JSON.stringify({ number: 1, html_url: "u" }), { status: 201 });
  assert.equal((await handle(report.request, env, { fetcher })).status, 201);
  for (const { read } of [events, report]) assert.deepEqual([...read].sort(), ["content-length", "content-type"]);
});

test("only POST /v1/events with JSON is answered", async () => {
  const env = { TELEMETRY_DB: d1() };
  assert.equal((await worker.fetch(new Request("https://telemetry.unbrowse.ai/"), env)).status, 404);
  assert.equal((await handle(new Request("https://telemetry.unbrowse.ai/v1/events"), env)).status, 405);
  assert.equal((await handle(post("{", {}), env)).status, 400);
  assert.equal((await handle(post({ events: [anEvent()] }, { "content-type": "text/plain" }), env)).status, 415);
});

test("a batch D1 fails partway through is kept not at all: one transaction, whole or nothing", async () => {
  let inserts = 0;
  const db = d1({ failOn: (sql) => sql.startsWith("INSERT INTO events") && ++inserts === 2 });
  const r = await handle(post({ events: [anEvent(), anEvent({ event: "node_start" })] }), { TELEMETRY_DB: db });
  assert.equal(r.status, 503);
  assert.equal(db.rows("SELECT * FROM events").length, 0, "the first insert was rolled back with the batch");
});

test("a store that's down refuses the batch; the node drops it", async () => {
  const r = await handle(post({ events: [anEvent()] }), { TELEMETRY_DB: d1({ fails: true }) });
  assert.equal(r.status, 503);
});

test("the worker's lists are the shared schema's", () => {
  const shared = JSON.parse(readFileSync(new URL("../schema.json", import.meta.url), "utf8"));
  assert.deepEqual(event.EVENT_FIELDS, shared.fields);
  assert.deepEqual(event.EVENT_REQUIRED, shared.required);
  assert.deepEqual(event.EVENTS, shared.events);
  assert.deepEqual(event.EVENT_TOOLS, shared.tools);
  assert.deepEqual(event.OUTCOMES, shared.outcomes);
  assert.deepEqual(check.ERROR_CLASSES, shared.error_classes);
  assert.deepEqual(check.OSES, shared.oses);
  assert.equal(event.MAX_DURATION_MS, shared.max_duration_ms);
  assert.equal(event.MAX_EVENTS, shared.max_events);
  assert.equal(event.MAX_BATCH_BYTES, shared.max_body_bytes);
});
