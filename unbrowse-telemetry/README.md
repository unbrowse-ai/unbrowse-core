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
→ 204; 400 with the reason, 405, 413 or 415: refused, nothing kept; 503 (D1 down): nothing kept, the node drops it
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
→ 202 the same with "issue": null, "number": null, for a problem whose issue is still being opened
→ 400 with the reason, 405, 413 or 415: refused, nothing kept
→ 429 (a limit), 502 (GitHub didn't take it) or 503 (not set up, or D1 failed): nothing filed, and the node tries
  later; a 502 can follow an issue GitHub opened without answering, which the next day's report finds instead of
  opening another, and a report retried after a 503 may be counted twice
```

The fields, their lists and lengths are `reports` in [schema.json](schema.json), which the node's tests read too, with
examples of the scrub and the fingerprint that both sides must produce (each scrub example lists what must not be
left of it). A report with any other field, a URL with a query, or a route with anything but its shape is refused
whole. The text is scrubbed again here ([src/scrub.js](src/scrub.js), [src/mask.js](src/mask.js)), whatever the node did, after decoding and
dropping hidden characters: query strings and fragments, logins in URLs, emails, IP addresses, numbers of nine digits
or more however spaced, hex, tokens, values of fields named as secrets, and vault references; hosts keep only the
site's own name (`*.atlassian.net`, `[internal]`, `[ip]`), and a route's or page's path only its plain words.

- **One problem, one issue.** The fingerprint is a hash of what the node says about a report, never an agent's free
  text: the kind, the tool, the route's method, host and path, the page's host, the last failed call's class and
  error (the node's own words: `Failed: step 2 of 2 answered 403`), and, for a report that says it is the node's, its
  error. The first report of a fingerprint opens an issue, labelled `agent-report` and the kind, with the summary as
  its title and the rest in a fixed template where every value sits in a code block (no markdown, link or mention
  renders). Later reports bump its count and add a "seen again" comment, at most once a day, that holds only the
  count: nothing a sender wrote. A problem whose issue was closed opens a new issue that names the old one; one whose
  issue is gone (deleted or moved) opens a new one too. If D1 loses a new issue's number, or GitHub's answer to opening
  it never comes, the next day's report finds it by its fingerprint (GitHub's search, open issues only) before opening
  another.
- **Limits.** 20 reports an install a day, and 30 issues and 100 comments a day the relay tries to make, from
  everyone, so a flood can't bury the repository (a try GitHub turns down counts too). The install id is the sender's own word, so its limit only slows an honest node; the daily caps hold
  whatever ids are sent, and the edge rate limit below slows one address. D1 keeps today's count under
  `sha256(install_id:day)`, and drops earlier days' counts by an index on the day.
- **Source.** A report that says `source: "node"` is labelled as unverified in its issue: the relay can't tell a node
  from anyone else.
- **What D1 keeps** (`report_issues`, `report_limits` in [schema.sql](schema.sql)): each fingerprint's issue, kind,
  count and days, and today's counts. Never a report's text, which lives only in the public issue; never the install
  id itself, the caller's IP address or a header.

## Code

| File | Owns |
|---|---|
| [src/index.js](src/index.js) | the Worker's entry: which path goes where |
| [src/http.js](src/http.js) | answers, and reading a JSON body within its size (the only headers read) |
| [src/ingest.js](src/ingest.js) | `POST /v1/events`: a batch kept whole in D1, or refused whole |
| [src/event.js](src/event.js) | what an event may hold |
| [src/check.js](src/check.js) | what both schemas check alike: OS, error class, version, install id, the small predicates |
| [src/relay.js](src/relay.js) | `POST /v1/reports`: open, count or hold, within the day's limits |
| [src/report.js](src/report.js) | what a report may hold, its public form and its fingerprint |
| [src/scrub.js](src/scrub.js) | the scrub, step for step the node's `report::scrub` |
| [src/text.js](src/text.js) | text as it may sit in an issue: nothing hidden, no control characters, capped |
| [src/mask.js](src/mask.js) | how a host, a path and a URL are kept, and the tally of what was masked |
| [src/issue.js](src/issue.js) | the issue's title and body, and the "seen again" comment |
| [src/github.js](src/github.js) | GitHub's issues API |
| [src/store.js](src/store.js) | what D1 keeps for reports: the day's counters, each problem's claim and issue |
| [src/hash.js](src/hash.js), [src/types.js](src/types.js) | SHA-256 in hex; the bindings', D1's and the readers' shared types |

One shape per kind of answer: `checkEvent` / `checkReport` return the reason a value is refused, or null; `readJson`,
`readBatch` and `readReport` return `{ error }` or `{ value }`; GitHub calls return `{ ok: true, value }` or
`{ ok: false, reason }`, the reason `unknown` (it may have happened), `refused` or `gone` (404 or 410).

## Test

```bash
cd unbrowse-telemetry && npm test     # node --test test/*.test.mjs; Node 22.13 or later (node:sqlite)
npm run lint                          # ESLint (npx, nothing installed here) and the JSDoc types (tsc --checkJs)
```

No dependencies: the tests run the worker's handler with Node's `Request`, D1's SQL on Node's own SQLite loaded with
`schema.sql` (`test/d1.mjs`, for both endpoints), and a stand-in for GitHub's issues API. `events.test.mjs` and
`report.test.mjs` run each endpoint end to end through `handle()` (with event.js, ingest.js and index.js; with
report.js and the relay); github, http, issue, mask, relay, scrub and store each have a unit test of the same name. No test
reaches GitHub.

## Deploy

CI never deploys it. The first time, from this folder, with a Cloudflare account that holds `unbrowse.ai`:

```bash
npm run wrangler -- d1 create unbrowse-telemetry      # put the id it prints in wrangler.jsonc
npm run wrangler -- d1 execute unbrowse-telemetry --remote --file schema.sql
npm run wrangler -- deploy                             # serves telemetry.unbrowse.ai
```

Until it is deployed, nodes' sends fail and are dropped: the node works the same.

Anyone can post well-formed events, and the worker keeps no count of who sent what, so bound them at the edge, by IP:
in the Cloudflare dashboard for `unbrowse.ai`, Security → WAF → Rate limiting rules, a rule matching
`http.host eq "telemetry.unbrowse.ai" and http.request.uri.path eq "/v1/events"`, counting by IP, 30 requests per
10 minutes (a node sends a batch a minute at most), action Block for 1 hour.

### Turning on bug reports

The relay answers 503 (and nodes keep their reports queued, for up to a week) until it has a token and a repository
(`REPORTS_REPO`). `npm run wrangler` is wrangler at the version package.json pins. Once:

1. **The label.** In unbrowse-ai/unbrowse, create the label `agent-report` (and, if you want them coloured, one per
   kind: `wrong_data`, `false_success`, `failed`, `slow`, `confusing`, `other`; GitHub makes any that are missing).
2. **A token that can only file issues there.** A fine-grained personal access token (or a GitHub App's installation
   token) with access to **only** unbrowse-ai/unbrowse and the single permission **Issues: read and write**. Nothing
   else: not contents, not other repositories. A token from a bot account keeps the issues from appearing as a
   person's.
3. **The tables**, on the existing database:
   ```bash
   npm run wrangler -- d1 execute unbrowse-telemetry --remote --file schema.sql   # CREATE TABLE IF NOT EXISTS: safe to rerun
   ```
4. **The secret**, never in the repository:
   ```bash
   npm run wrangler -- secret put GITHUB_TOKEN
   ```
5. **A rate limit at the edge**, by IP, so one sender can't spend the day's issues and comments: in the Cloudflare
   dashboard for `unbrowse.ai`, Security → WAF → Rate limiting rules, create a rule matching
   `http.host eq "telemetry.unbrowse.ai" and http.request.uri.path eq "/v1/reports"`, counting by IP, 10 requests per
   10 minutes, action Block for 1 hour. Cloudflare counts at its edge; the worker still never receives or keeps the IP.
6. **Deploy**: `npm run wrangler -- deploy`. Then a report from a node with reports on opens an issue; `REPORTS_REPO` in
   [wrangler.jsonc](wrangler.jsonc) says which repository.

To stop filing at once, delete the secret (`npm run wrangler -- secret delete GITHUB_TOKEN`): the relay answers 503 and
nodes hold their reports.
