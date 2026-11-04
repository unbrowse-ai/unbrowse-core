// The telemetry worker: takes batches of usage events from nodes and keeps them in D1 for aggregate queries
// (./ingest.js), and relays agents' bug reports to GitHub issues (./relay.js).
//
//   POST /v1/events   {"events": [{"event": "tool_call", "version": "1.4.2", "os": "macos", "install_id": "…",
//                                  "tool": "unbrowse_do", "outcome": "ok", "duration_ms": 120}]}
//   POST /v1/reports  {"kind": "wrong_data", "summary": "…", "expected": "…", "got": "…", "version": "1.4.2", …}
//
// Nothing about a request is kept but what its body says: not the caller's IP address, its headers, its country or
// the exact time.

import { answer } from "./http.js";
import { receiveEvents } from "./ingest.js";
import { relay } from "./relay.js";

/** @typedef {import("./types.js").Env} Env */

/** Answers one request. `now` and `fetcher` are the clock and the network, the global ones unless a caller (a test)
 *  supplies its own.
 *  @param {Request} request @param {Env} env
 *  @param {{ now?: number, fetcher?: import("./github.js").Fetch }} [world] */
export function handle(request, env, { now = Date.now(), fetcher = fetch } = {}) {
  const world = { now, fetcher };
  const { pathname } = new URL(request.url);
  if (pathname === "/v1/events") return receiveEvents(request, env, world);
  if (pathname === "/v1/reports") return relay(request, env, world);
  return Promise.resolve(answer(404, { error: "not found" }));
}

export default {
  /** @param {Request} request @param {Env} env */
  fetch(request, env) {
    return handle(request, env);
  },
};
