# Unbrowse telemetry worker

A Cloudflare Worker that takes nodes' anonymous usage events and keeps them in D1, so Unbrowse can count how the
network is used and see what breaks. The node's side is `unbrowse-node/app/src/telemetry.rs`; what it sends and how to
turn it off is in the [README](../README.md#usage-telemetry).

```
POST https://telemetry.unbrowse.ai/v1/events
{"events": [{"event": "tool_call", "version": "1.4.2", "os": "macos", "install_id": "<32 hex>",
             "tool": "unbrowse_do", "outcome": "ok", "duration_ms": 120}]}
→ 204, or 400 with the reason, and nothing kept
```

## What it accepts

Eight fields, and no others ([schema.json](schema.json), which the worker's and the node's tests both read):

| Field | Values |
|---|---|
| `event` | `node_start`, `tool_call` |
| `version` | the node's version, `X.Y.Z` |
| `os` | `macos`, `linux`, `windows`, `other` |
| `install_id` | 32 hex characters, drawn at random once per install and tied to nothing else |
| `tool` | an agent API tool (`unbrowse_search`, `unbrowse_do`, `unbrowse_browse`, `unbrowse_call`) or route template (`/v1/do`, `/v1/routes/{id}/call`, …); never a route's id |
| `outcome` | `ok`, `failed` (the site's call failed), `error` (the node refused the call) |
| `duration_ms` | a whole number, up to a day |
| `error_class` | `bad_request`, `unauthorized`, `payment_required`, `forbidden`, `not_found`, `conflict`, `unavailable`, `internal`, `site`, `other` |

A batch holds at most 100 events and 64 KiB. One event with a field off the list, a value off its list, or a value
that looks like an address (a URL, host, host and port, email or IP address) refuses the whole batch.

## What it keeps

One row per event in the `events` table ([schema.sql](schema.sql)): the event's fields and the hour it arrived. It
reads no header but the body's type and length, so it never sees the caller's IP address, user agent or country, and
it keeps no exact time. Invocation logs are off in [wrangler.jsonc](wrangler.jsonc), and the worker logs nothing.
Cloudflare's edge still sees the connection's IP address, as for any site it serves; the worker doesn't receive it.

Anyone can post a well-formed event, so the counts are what nodes say, not proof: read them as a trend.
[queries.sql](queries.sql) holds the aggregate questions: active installs a day, calls by tool and outcome, what
breaks, call times, versions in use.

## Test

```bash
cd unbrowse-telemetry && node --test test/*.test.mjs
```

No dependencies: the tests run the worker's handler with Node's `Request` and a stand-in for D1.

## Deploy

CI never deploys it. The first time, from this folder, with a Cloudflare account that holds `unbrowse.ai`:

```bash
npx wrangler d1 create unbrowse-telemetry            # put the id it prints in wrangler.jsonc
npx wrangler d1 execute unbrowse-telemetry --remote --file schema.sql
npx wrangler deploy                                   # serves telemetry.unbrowse.ai
```

Until it is deployed, nodes' sends fail and are dropped: the node works the same.
