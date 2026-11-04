// POST /v1/events: a batch of usage events, kept whole in D1 or refused whole (400). Every event must hold the allowed
// fields only, each value from its list or of its shape (./event.js). An event's row holds its own fields and the
// hour it arrived: no exact time, and nothing else about the request.

import { EVENT_FIELDS, MAX_BATCH_BYTES, readBatch } from "./event.js";
import { answer, readJson } from "./http.js";

// The row's columns are the event's fields, in schema order (../schema.sql `events`).
const INSERT = `INSERT INTO events (received_hour, ${EVENT_FIELDS.join(", ")}) VALUES (?, ${EVENT_FIELDS.map(() => "?").join(", ")})`;

/** The start of the hour `now` is in, in Unix seconds.
 *  @param {number} now milliseconds since the epoch */
export function hourOf(now) {
  return Math.floor(now / 3_600_000) * 3600;
}

/** Takes a batch of events: 204 when kept; 400, 405, 413 or 415 (and nothing kept) when it is refused, any event off
 *  the schema refusing the whole batch; 503 when D1 is down (the node drops the batch).
 *  @param {Request} request @param {import("./types.js").Env} env @param {{ now: number }} world */
export async function receiveEvents(request, env, { now }) {
  const read = await readJson(request, { limit: MAX_BATCH_BYTES, notPost: "POST a batch of events", unit: "a batch" });
  if (read.error !== undefined) return read.error;
  const batch = readBatch(read.value);
  if (batch.error !== undefined) return answer(400, { error: batch.error });
  const hour = hourOf(now);
  try {
    const insert = env.TELEMETRY_DB.prepare(INSERT);
    await env.TELEMETRY_DB.batch(batch.value.map((e) => insert.bind(hour, ...EVENT_FIELDS.map((c) => e[c] ?? null))));
  } catch {
    return answer(503, { error: "not kept; the node drops it" });
  }
  return answer(204);
}
