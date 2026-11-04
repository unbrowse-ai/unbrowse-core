// POST /v1/events: a batch of usage events, kept whole in D1 or refused whole (400). Every event must hold the allowed
// fields only, each value from its list or of its shape (./schema.js). An event's row holds its own fields and the
// hour it arrived: no exact time, and nothing else about the request.

import { answer, readJson } from "./http.js";
import { FIELDS, MAX_BODY_BYTES, readBatch } from "./schema.js";

/** @typedef {import("./store.js").Database} Database */

// The row's columns are the event's fields, in schema order (../schema.sql `events`).
const INSERT = `INSERT INTO events (received_hour, ${FIELDS.join(", ")}) VALUES (?, ${FIELDS.map(() => "?").join(", ")})`;

/** The start of the hour `now` is in, in Unix seconds.
 *  @param {number} now milliseconds since the epoch */
export function hourOf(now) {
  return Math.floor(now / 3_600_000) * 3600;
}

/** Takes a batch of events: 204 when kept, 400 (and nothing kept) when any event is off the schema, 503 when D1 is
 *  down (the node drops the batch).
 *  @param {Request} request @param {{ TELEMETRY_DB: Database }} env @param {number} now */
export async function receiveEvents(request, env, now) {
  const read = await readJson(request, { limit: MAX_BODY_BYTES, post: "POST a batch of events", per: "a batch" });
  if (read.refused) return read.refused;
  const batch = readBatch(read.body);
  if (batch.error !== undefined) return answer(400, { error: batch.error });
  const hour = hourOf(now);
  const insert = env.TELEMETRY_DB.prepare(INSERT);
  try {
    await env.TELEMETRY_DB.batch(batch.value.map((e) => insert.bind(hour, ...FIELDS.map((c) => e[/** @type {keyof typeof e} */ (c)] ?? null))));
  } catch {
    return answer(503, { error: "not kept; the node drops it" });
  }
  return answer(204);
}
