# Unbrowse telemetry worker

A Cloudflare Worker that takes nodes' anonymous usage events and keeps them in D1, so Unbrowse can count how the
network is used and see what breaks. The node's side is `unbrowse-node/app/src/telemetry.rs`; what it sends and how to
turn it off is in the [README](../README.md#usage-telemetry).

It is also the relay for agents' bug reports (`POST /v1/reports`, below): it files each as a public GitHub issue on
unbrowse-ai/unbrowse. The node's side is `unbrowse-node/app/src/report.rs`; what a report holds is in the
[README](../README.md#bug-reports).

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

## Bug reports

```
POST https://telemetry.unbrowse.ai/v1/reports
{"kind": "wrong_data", "summary": "unbrowse_do for superdesigndev/treg returned firecrawl/firecrawl",
 "expected": "…", "got": "…", "url": "https://github.com/superdesigndev/treg", "tool": "unbrowse_do",
 "route": {"method": "GET", "host": "api.github.com", "path": "/repos/firecrawl/firecrawl", "inputs": [], "write": false, "steps": 1},
 "version": "1.4.2", "os": "macos", "source": "agent", "install_id": "<32 hex>"}
→ 201 {"issue": "https://github.com/unbrowse-ai/unbrowse/issues/12", "number": 12, "new": true, "reports": 1, "fingerprint": "…"}
→ 200 the same, "new": false, for a problem that already has its issue
→ 400 with the reason, 413, 429 (a limit), 502 (GitHub didn't take it) or 503 (not set up, or D1 down): nothing filed
```

The fields, their lists and lengths are `reports` in [schema.json](schema.json), which the node's tests read too, with
examples of the scrub and the fingerprint that both sides must produce. A report with any other field, a URL with a
query, or a route with anything but its shape is refused whole. The text is scrubbed again here ([src/report.js](src/report.js)),
whatever the node did: query strings, logins in URLs, emails, IP addresses, long numbers, hex, tokens and vault
references.

- **One problem, one issue.** The fingerprint is a hash of the kind, the tool, the route's method, host and path, and
  the error's first line (numbers as `#`), or the summary when there is neither route nor error. The first report of a
  fingerprint opens an issue, labelled `agent-report` and the kind, with the summary as its title and the rest in a
  fixed template where every value sits in a code block (no markdown, link or mention renders). Later reports bump
  its count and add a "seen again" comment at most once a day.
- **Limits.** 20 reports an install a day, and 30 new issues a day from everyone, so a flood can't bury the
  repository. The install id is only read for the first: D1 keeps today's count under `sha256(install_id:day)`.
- **What D1 keeps** (`report_issues`, `report_limits` in [schema.sql](schema.sql)): each fingerprint's issue, kind,
  count and days, and today's counts. Never a report's text, which lives only in the public issue; never the install
  id itself, the caller's IP address or a header.

## Test

```bash
cd unbrowse-telemetry && node --test test/*.test.mjs
```

No dependencies: the tests run the worker's handler with Node's `Request`, a stand-in for D1 (the events tests), D1's
SQL on Node's own SQLite loaded with `schema.sql` (the report tests, `test/d1.mjs`), and a stand-in for GitHub's issues
API. No test reaches GitHub.

## Deploy

CI never deploys it. The first time, from this folder, with a Cloudflare account that holds `unbrowse.ai`:

```bash
npx wrangler d1 create unbrowse-telemetry            # put the id it prints in wrangler.jsonc
npx wrangler d1 execute unbrowse-telemetry --remote --file schema.sql
npx wrangler deploy                                   # serves telemetry.unbrowse.ai
```

Until it is deployed, nodes' sends fail and are dropped: the node works the same.

### Turning on bug reports

The relay answers 503 (and nodes keep their reports queued, for up to a week) until it has a token. Once:

1. **The label.** In unbrowse-ai/unbrowse, create the label `agent-report` (and, if you want them coloured, one per
   kind: `wrong_data`, `false_success`, `failed`, `slow`, `confusing`, `other`; GitHub makes any that are missing).
2. **A token that can only file issues there.** A fine-grained personal access token (or a GitHub App's installation
   token) with access to **only** unbrowse-ai/unbrowse and the single permission **Issues: read and write**. Nothing
   else: not contents, not other repositories. A token from a bot account keeps the issues from appearing as a
   person's.
3. **The tables**, on the existing database:
   ```bash
   npx wrangler d1 execute unbrowse-telemetry --remote --file schema.sql   # CREATE TABLE IF NOT EXISTS: safe to rerun
   ```
4. **The secret**, never in the repository:
   ```bash
   npx wrangler secret put GITHUB_TOKEN
   ```
5. **Deploy**: `npx wrangler deploy`. Then a report from a node with reports on opens an issue; `REPORTS_REPO` in
   [wrangler.jsonc](wrangler.jsonc) says which repository.

To stop filing at once, delete the secret (`npx wrangler secret delete GITHUB_TOKEN`): the relay answers 503 and
nodes hold their reports.
