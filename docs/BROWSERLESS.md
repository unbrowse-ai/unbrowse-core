# Browserless: the plan

The goal is one sentence: **after a page has been learned once, every call to its route is plain HTTP, and the
browser is spent only where the site's own door makes it unavoidable — once per credential, not once per call.**

This is the plan the work of 2026-11-07/08 points at. It records what is already true, what the browser still does
on the call path, and the order to remove it, with a measurable exit for each phase.

---

## 1. What "browserless" means here

| Measure | Today | Target |
|---|---|---|
| browser launches per call, across the test bank | not measured; some sites open one per call (Trip.com's signing bridge) | **≤ 0.02**, and 0 for a warm route whose credential is alive |
| warm call latency, median | 0.1–4 s on routes with no browser step; 22 s on Trip.com (page bridge) | **< 3 s** median, no browser on the path |
| calls one browser visit buys on a walled site | 1 credential until its `Max-Age` | **hundreds**, bounded only by the credential's life |
| sites that never answer without a browser | eBay, OpenTable (headless) | unchanged: the wall is the wall; they cost one headed visit, or nothing |

"Browserless" never means "spoof the client". It means the node is the client: a Chrome-shaped transport, the
session a real browser earned, and the page's own producers re-run with the page's own state.

## 2. The three kinds of consistency

Everything a site checks about "is this the same client" is one of three things, and each is solved differently:

| Kind | Examples | How it is kept |
|---|---|---|
| **State** | cookies, clearance, csrf/meta tokens, `localStorage`/`sessionStorage` | stored in the jar (`.json`, `.scope`, `.meta`, `.storage`) and re-derived on staleness (`refresh_session`) |
| **Profile** | UA, client hints, header order, TLS/JA4, H2 settings | reproduced deterministically by `ChromeFetch`, measured against the minting browser |
| **Address** | source IP | per-site egress pin: the browser and the calls leave through one SOCKS5 upstream |
| **Sample** | canvas, WebGL, audio, screen, navigator, timezone | *missing*: capture at mint into `jars/<host>.json.fp`, feed the signing sandbox |

The fourth row is the gap that keeps the page bridge on the call path.

## 3. Where the browser is still used (measured)

| Site | What happens | Why |
|---|---|---|
| Trip.com | route learned (`POST …/FlightListSearchSSE`), warm call returns 79–85 itineraries in **22 s** | the signing sandbox misses the first signed call, turns itself off, and the **page bridge opens a browser page per call** |
| eBay | learn refused headless (Radware 403); headed leaves a browser "for verification" | the door is met before a route exists |
| OpenTable | learn refused headless (Akamai) | as above |
| Carousell | 49 listings, cold 1.9 s / warm 2.2 s, no browser | values are derived from the page; no script producer |
| Lazada | warm 0.6 s; before `refresh_session` a stale cookie opened a browser (12.6 s) | fixed: stale sessions are re-minted over HTTP from the root page |
| HN (control) | 131 ms | plain route |

Two of the browser uses are legitimate and stay: a **wall** is met with a real browser (a headed one, or the
owner's hand), and a **device-bound credential** is earned by one. The removable one is the page bridge on every
call — that is Phase 1 and 2.

## 4. Phases

### Phase 0 — Instrument the baseline

Before changing anything, make the number visible so every phase can be judged.

- Count browser launches per call in the node (the scratch harness's guard already logs them; add a counter to
  `run::CallResult` and the activity line: `browser: true|false`).
- A test bank (`test-banks/popular-sites/`) run that records, per site: `how`, ms, success, browser launches, and the
  door record if any. This is the scoreboard for the rest.
- **Exit:** a table of the report's 10 sites with launches/call and warm latency, on a clean scratch node.

### Phase 1 — Make the signing sandbox sufficient (remove the page bridge from the path)

The page bridge exists because the sandbox cannot yet be the page. Five gaps, in order of value:

1. **Fingerprint sample at mint** (`MintedSession.fingerprint`, `jars/<host>.json.fp`). Capture canvas/WebGL/audio
   hashes, screen, `hardwareConcurrency`, languages, timezone, plugins, `navigator` fields at mint (one
   `Runtime.evaluate`), and feed them to the sandbox so a producer that samples the environment computes the same
   values the browser did. A sample is not a secret; it lives in the jar (0600), never in a route.
2. **Worker and iframe capture.** *Built* (`Target.setAutoAttach`, flattened, workers run without waiting): the mint
   logs a worker's calls under its own session and reads each body on the session that made the request, so a worker
   call is in the walk and a same-numbered request on another session never pairs with the wrong answer. Live proof
   waits on a page whose *API* is worker-driven; the test bank's pages made no worker calls, and none regressed.
3. **WASM producers.** Carry the wasm modules the page loaded (`Graph.scripts` learns JS today) and instantiate them
   in the sandbox with the captured imports; a producer implemented in wasm is re-run, never decompiled.
4. **A network in the sandbox.** *Built*: the sandbox's `fetch` records the call (for the signature read-back) and
   asks a loopback bridge the runner serves for the signing call; the runner applies `with_session_cookies`, the
   route's site check and its transport, so the fetch leaves from the pinned address with the session. A per-run token
   guards the line; a host off the route's site is refused. `Fetch::sign_request` now takes `&mut self`. Gate:
   `sandbox.rs::a_script_that_fetches_while_it_signs_gets_the_nodes_answer`.
   What it does not yet cover: an `import()` of a lazily loaded chunk (the sandbox has no module loader), which is
   why Trip.com's producer still falls to the page bridge.
5. **Taint-based producer discovery.** `signing::discover` finds a producer by a quoted header name. Generalise:
   from each request field, walk backwards through bodies, headers, storage, DOM and the captured scripts/wasm to
   the code that wrote it (`Class::Script`), including values assembled across several scripts.

- **Exit:** Trip.com's warm call signs in the sandbox (no page bridge, no browser launch) and still returns
  itineraries; a synthetic gate for each of the five gaps; browser launches/call on Trip.com = 0.

### Phase 2 — A warm page bridge, for what the sandbox still cannot sign

Some producers genuinely need a DOM, a canvas or a worker the sandbox will not have. For those, stop paying a page
load per call:

- Keep **one browser and one page per site warm** (per profile, TTL-bounded, evicted with the door's credential),
  and let `signed_page` read the calls from that page instead of opening a new one. Cache the `METHOD path → Signed`
  map per run already exists; extend it across calls with a TTL.
- On staleness, reload the warm page rather than relaunch the browser.
- **Exit:** Trip.com (if any step still needs the bridge) and one other page-bridge site: warm latency < 5 s,
  launches/call ≤ 0.02.

**Phase 2, attempted and reverted.** A stable page session per site and a read of the page's already-recorded calls
(no clear, no open) was built and measured: it changed which call Trip.com's route answered with and the route
stopped carrying flights. The page bridge's page is not safely reusable without the state the walk had — the call may
be made only after the page does something, and a page left open is not a page that just walked. Reverted; the entry
stands until there is a way to tell a warm page's calls from the walk's.

### Phase 3 — Request-shape fidelity (stop drawing walls at all)

A wall is often the transport and headers, not a token.

- Client hints (`sec-ch-ua`, `sec-ch-ua-mobile`, `sec-ch-ua-platform`), `priority`, and the `Accept`/`sec-fetch-*`
  shape for script calls — read from the minting browser, not guessed.
- Verify header order and casing against the browser with a TLS/HTTP echo page (`UNBROWSE_TLS_DEBUG`), the same way
  the JA4 is measured.
- Cookies already go out longest-path-first, oldest-first, with expiry; keep the metadata in the jar.
- **Exit:** every plain `403` in the test bank either disappears or is a recorded door; no `403` caused by a shape
  difference from the minting browser.

### Phase 4 — Doors: one visit per credential, never per call

Already built: `Door` on the route (class, statuses, credential, TTL, earner), the `Door` replay error, the
browserless `refresh_session` before any browser, and `shared_mint` (opt-in, same-site, logged).

- Persist the door with the route across restarts (`doors.json` exists; make the route record the one it met).
- Credential reuse: skip a call's browser when the jar holds the credential and its `Max-Age` has not passed.
- **Exit:** on a walled site that a warm profile passes, N calls per browser visit (measure N; target ≥ 100).

### Phase 5 — Sharing without a client (done, kept honest)

- Account keys are the caller's inputs and are removed from the URL/body templates.
- A shared route goes only to the site its listing names.
- A shared route mints only with `shared_mint`, only on its own site, logged.

- **Exit (already):** the gates in `docs/GENERALITY.md`; no route body carries a session, storage or sample.

## 5. The line

The engine will not synthesise a vendor's token, extract a per-customer key from an obfuscated bundle, or replay a
sensor payload that belongs to another client. Those are the vendors' checks and the vendors' product; the work that
survives is *being the client*: state in the jar, profile in the transport, address in the pin, producers run again
with the page's own code. For a device-bound attestation the honest cost is one real visit per credential — the plan
makes that once per TTL, not once per call.

## 6. Risks and unknowns

- **Environment fidelity.** The sandbox's canvas/WebGL/audio are stubs fed by a sample; a producer that reads pixels
  or measures real timing may still diverge. The sample is the mitigation; a warm page (Phase 2) is the fallback.
- **WASM + workers.** Capturing every target and carrying wasm grows the route; both need size bounds (the script cap
  is 4 MB today).
- **Sandbox network.** A real fetch from the sandbox widens what a route's scripts can reach; it must be held to the
  route's site and the egress rule, and it must never be able to name another host.
- **Measurement honesty.** The Trip.com call is a page bridge plus an SSE stream; the Phase 0 counters tell the two
  apart, and the plan's targets are stated per cause.
- **The right tie-break was the record list's length, not its words.** A call that lists 78 itineraries beside a call
  answering three fare policies: the rule now scores the longest list in an answer (`(n).ln_1p() × 1.5`) and reads an
  event stream's keys from its last event. That picks Trip.com's SSE (83 itineraries) and Carousell's `/ds/` search
  (49 titles) in fresh walks; the earlier name/price ratio promoted policies and had to go.
- **Tie-breaks that cost more than they buy.** A records-shaped score (names/prices beat identifiers) was added to the
  rule and removed: on Trip.com it promoted a list of fare policies over the itinerary stream, and the route stopped
  answering flights. The learner's own bytes-and-words rule picked the right call on both Trip.com (83 itineraries)
  and Carousell (49 titles) once the paging fix was in; the score was not needed.
- **A stream's completeness beats its latency.** The event-stream read stops on `[DONE]`, the stream's end, 120 s, or
  60 s of silence — not on a short quiet mark. Trip.com computes the flight list for tens of seconds after its first
  event; a 2 s quiet cut the answer to the policy list alone.
