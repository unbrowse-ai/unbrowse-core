# Testing the bank through Unbrowse MCP

The 400 entries in `sites.json` are **candidate sites**, not 400 known API
routes. The HTTP and local Chrome results in this directory are separate from
Unbrowse route learning. Use the local Unbrowse MCP tools for each site test;
local file tools may read fixtures and write reports. Work in small batches so
each result can be inspected before continuing.

## Public route test

Start with a site whose public search URL was actually observed. The existing
`browser-fixtures/wikipedia.json` and `browser-fixtures/govuk.json` provide
two examples. Select a **new** site and goal for a fresh-route test: both of
these examples have already been learned on the current node. A fresh route
means no local route with that exact goal was present before the first call;
do not delete the owner's routes to manufacture a fresh state.

For each site:

1. Record the site, exact goal, two harmless query values, and observed HTTPS
   URLs. A `scenario_candidates` entry in `sites.json` is not proof that a
   search route exists. If discovering the URL requires `unbrowse_browse`,
   label that stage **scouting**; it may itself learn a route.
2. Call `unbrowse_search` with an empty query **before** the first goal call.
   Record whether a local route with the same goal already exists. If it does,
   label the case `preexisting` and test replay, not fresh discovery.
3. Call `unbrowse_do` with the goal and first URL. Record `how`, route ID,
   target host, input names, `result.ok`, and any error. Check that the
   requested value is bound to a route input and that the returned content
   answers the first query. `how: learned` with `result.ok: true` alone is a
   transport pass, not a search pass. `how: browse` needs an observed
   interaction through `unbrowse_browse`; it is not a learned-route pass yet.
4. Call `unbrowse_do` with the **same goal** and second URL or the route's
   named input. A replay pass requires `how: called`, the same route ID,
   `result.ok: true`, and evidence that the second value changed the target
   request and answer. A route with no bound input cannot pass a two-value
   search replay. Record a new `learned`, `browse`, error, or challenge as
   its own outcome rather than calling it a pass.
5. Optionally call `unbrowse_call` with that route ID and a third harmless
   value. This checks direct replay, separately from goal selection.

Scouting before the first goal call warms the browser session even if it saves
only routes under a different goal. Label such a check `fresh goal route,
scouted session`; it does not measure discovery from a pristine browser.

Public checks must remain read-only. A login wall, CAPTCHA, 403/429/503, or
site denial is `blocked` or `requires_account`, never a passing route. Do not
solve challenges, submit forms, or make purchases in the public batch.

## Authenticated route test

Run this only for a named site with a disposable account the owner controls.
Before Claude starts, provide the site scope, login URL, protected URL, test
account label, and the Vault reference for its password. Put the password in
the Unbrowse Vault on this Mac; do not put it in Claude's prompt, a fixture,
or a report. Copy `mcp-auth.example.json` to a private path and fill only
the test account identifier, Vault reference, observed URLs, and markers.
Record any identity-provider origin used by the actual login flow. Use only
the supplied account and URLs.

1. Open the protected URL with `unbrowse_browse` and record the guest state.
   If a session is already active, mark the guest check `not_tested`; closing
   a browser does not prove cookies were cleared.
2. Open the login URL and inspect `snapshot -i`. Fill the account identifier
   into the observed field. Fill the password field with its
   `vault:<site>:<account>` reference; Unbrowse types the actual password on
   the matching site. Submit only the observed login control.
3. If MFA or a human challenge appears, stop and ask the owner to complete
   that step; record `needs_owner` until it is completed. Never store the code.
4. Open the protected URL and verify a site-specific authenticated marker.
   Test one harmless **read** with `unbrowse_do`, then replay the learned route
   with the same test account. Record whether session renewal, the protected
   result, and replay actually work. Keep response bodies out of the report.
5. If the test fixture includes an observed logout control, log out and check
   the protected URL returns to its guest state. A session-expiry test needs
   a separate documented expiry or revocation strategy.

For a service on a non-default HTTPS port, name the Vault entry and reference
with `host:port` (for example `vault:example.org:2083:admin`). If a protected
page URL contains a session identifier, verify access through the browser but
do not pass that URL to `unbrowse_do` or save it in a route fixture. Record
learned-route replay as `not_tested_session_url_recording_risk` until the node
can remove session segments before recording routes. The cPanel check in
`mcp-runs/2026-10-28-newlife-cpanel-auth.md` is an example.

Do not run account changes, messages, checkout, or other writes as part of an
auth test. They are separate opt-in scenarios in `scenarios.json`.

## Outcome files

Write one metadata-only JSON and one short Markdown summary under
`test-banks/popular-sites/mcp-runs/` for each batch. Include run time, node
version, site, phase (`scouting`, `fresh`, `preexisting`, `auth`), goal, public
URLs without sensitive query strings, observed route ID, `how`, `result.ok`,
pass/fail/blocked classification, and a short error category. For auth, record
guest/login/protected/replay/logout outcomes and the test-account **label**,
never credentials, cookies, session IDs, one-time codes, full response bodies,
or URLs containing auth codes. Count sites and checks separately; a site can
have several checks. Link the outcome files from `README.md` after review.

## Prompt to paste into Claude Code

Use this in the Claude session where the `unbrowse_*` MCP tools are available:

```text
Read /Users/owner/Downloads/unbrowse-repos/unbrowse-core/test-banks/popular-sites/MCP_TEST_PLAN.md and the bank's README, sites.json, and available browser-fixtures. Use only the Unbrowse MCP tools for website access; local file tools are allowed for reading fixtures and writing results. Run a bounded public batch of up to five sites. For each site, distinguish scouting, genuinely fresh discovery, and replay according to the plan. Use two harmless values for an observed public search route; do not guess routes from scenario_candidates alone. Record metadata-only JSON and a concise Markdown report under test-banks/popular-sites/mcp-runs/. Show me the report path and a table of learned, called, blocked, and failed outcomes. Do not test login or writes in this batch.
```

For auth, supply a **specific** private fixture path after the owner has
created the test account and Vault reference, then ask Claude to run only that
site's `auth` steps above and write a separate report. The two current public
MCP examples and their route IDs are in `mcp-smoke-results.json`.

```text
Read /Users/owner/Downloads/unbrowse-repos/unbrowse-core/test-banks/popular-sites/MCP_TEST_PLAN.md and my private MCP auth fixture at <ABSOLUTE_FIXTURE_PATH>. Test only the named disposable account and URLs in that fixture. Use only Unbrowse MCP tools for website access; use the Vault reference for the password, never a raw password. Record guest access, login, protected read-route learning, replay, and logout as separate outcomes. Stop for an MFA or human challenge and ask me to complete it. Save a metadata-only JSON and a short Markdown report under test-banks/popular-sites/mcp-runs/; do not save credentials, cookies, codes, full response bodies, or auth URLs with query strings. Show me the report path and any blocked or failed step.
```
