// The telemetry worker: takes batches of usage events from nodes and keeps them in D1 for aggregate queries.
//
//   POST /v1/events   {"events": [{"event": "tool_call", "version": "1.4.2", "os": "macos", "install_id": "…",
//                                  "tool": "unbrowse_do", "outcome": "ok", "duration_ms": 120}]}
//
// A batch is kept whole or refused whole (400): every event must hold the allowed fields only, each value from its
// list or of its shape (./schema.js). Nothing else about the request is kept: not the caller's IP address, its
// headers, its country or the exact time. An event's row holds its own fields and the hour it arrived.

import { checkBatch, MAX_BODY_BYTES } from "./schema.js";

const COLUMNS = ["event", "version", "os", "install_id", "tool", "outcome", "duration_ms", "error_class"];
const INSERT = `INSERT INTO events (received_hour, ${COLUMNS.join(", ")}) VALUES (?, ${COLUMNS.map(() => "?").join(", ")})`;

function answer(status, body) {
  return new Response(body === undefined ? null : JSON.stringify(body), {
    status,
    headers: body === undefined ? {} : { "content-type": "application/json" },
  });
}

/** The request's body as text, or null when it is longer than `limit` bytes. */
async function readCapped(request, limit) {
  const declared = Number(request.headers.get("content-length"));
  if (Number.isFinite(declared) && declared > limit) return null;
  if (!request.body) return "";
  const reader = request.body.getReader();
  const chunks = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.byteLength;
    if (size > limit) {
      await reader.cancel();
      return null;
    }
    chunks.push(value);
  }
  const all = new Uint8Array(size);
  let at = 0;
  for (const c of chunks) {
    all.set(c, at);
    at += c.byteLength;
  }
  return new TextDecoder().decode(all);
}

/** The start of the hour `now` is in, in Unix seconds. */
export function hourOf(now) {
  return Math.floor(now / 3_600_000) * 3600;
}

export async function handle(request, env, now = Date.now()) {
  const { pathname } = new URL(request.url);
  if (pathname !== "/v1/events") return answer(404, { error: "not found" });
  if (request.method !== "POST") return answer(405, { error: "POST a batch of events" });
  if (!(request.headers.get("content-type") || "").toLowerCase().startsWith("application/json")) {
    return answer(415, { error: "send JSON" });
  }
  const text = await readCapped(request, MAX_BODY_BYTES);
  if (text === null) return answer(413, { error: `at most ${MAX_BODY_BYTES} bytes a batch` });
  let body;
  try {
    body = JSON.parse(text);
  } catch {
    return answer(400, { error: "not JSON" });
  }
  const { events, error } = checkBatch(body);
  if (error) return answer(400, { error });
  const hour = hourOf(now);
  const insert = env.TELEMETRY_DB.prepare(INSERT);
  try {
    await env.TELEMETRY_DB.batch(events.map((e) => insert.bind(hour, ...COLUMNS.map((c) => e[c] ?? null))));
  } catch {
    return answer(503, { error: "not kept; the node drops it" });
  }
  return answer(204);
}

export default {
  fetch(request, env) {
    return handle(request, env);
  },
};
