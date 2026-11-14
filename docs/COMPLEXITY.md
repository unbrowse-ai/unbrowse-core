# What each part costs, measured

Written 14 November 2026 on `feat/agent-harness-2026-11-14`. Each row gives a part's cost in terms of its input, as it
is today and as a proposed change would make it, and the floor no change can beat, with why. Every number is a
measurement, and each says where it came from. Where a cost was only read from the source and not timed, the row says
"from the source". Inputs measured:

- **The corpus**: `~/.unbrowse-corpus`, 60 sites with two kept walks each. Requests per walk: median 145, max 1285.
- **The owner's home**: `~/.unbrowse`, 280 routes and 17,692 holes. Holes per route: median 6, max 7,374. One route
  holds 42% of all holes.
- **The matrix homes**: the harness's runs `1114-204640-A-l` (arm A) and `1114-204705-B-l` (arm B), three rows
  each, kept under `~/.unbrowse-harness/runs/`.
- **The live A/B notes**: `/tmp/xray-loop/` (`worklist.md`, `live/`).

**Live timings below were taken while the machine was overloaded** (14 November, 20:40 to 21:50: 292 orphaned Chrome
processes of another node's route tries and two matrix runs at once, load average over 260 on 10 cores). They are
marked void in their runs (`timing.void`), are not usable as measures, and are kept only as what was seen. Counts
(page loads, requests, outcomes, scores) stand. Times are to be measured again once the load is under about 10.

Nothing in `unbrowse-node/` or `unbrowse-browser/` was changed for this. The engine changes proposed are listed at the
end for the x-ray loop worker, each stated as a property, with the test it would need.

## The table

| Part | Input | Today (measured) | After (proposed) | Floor, and why |
|---|---|---|---|---|
| Page loads per learn | asks `a`, learns `l` | **4 a learn** for a typical search site; **96 loads for 25 agent asks over 19 sites**, 71 of them the node's own (`worklist.md` §d). Live arm A (by example, with own asks): **44 loads over 12 learns, 3.7 a learn** (40 asks, 10 sites). Live arm B so far: **18 over 13, 1.4 a learn**. This run's arm A on two public pages: 3 loads (pypi.org), 4 (archive.org) | Arm B: one load an agent ask, plus one confirming load on a route's first new value: **2 a learn**, measured on all six matrix rows of both arms (`page_loads` 2) | **1 a first visit.** The page has to be loaded once to see what it calls: no walk, no route. **2 to confirm**: one sighting cannot tell a caller's value from a constant, so the second value's load is the confirmation (arm B makes it the agent's own ask, not an extra one) |
| Site requests per learn | requests per walk `r` | The browser's requests: matrix rows **167 to 195**; pypi.org **779**; archive.org **2,538** for one learn (four loads). The node's own requests (`sent.jsonl`): pypi.org's learn **6**, its warm calls **1 each**; archive.org's learn 21 | Proportional to loads: the loads row's cut carries through | `r` for each load: the browser makes what the page makes. The node's own: 1 a warm call |
| Shrinking (leave-one-out) | parts `k` a route could drop | **k asks a learn**, one a part left out (source, `mint_trial_as_walked`, `links::with_proposed_links`, `checked_with`). Over the corpus's 37 learned bodies, offline: **52 asks in all, 1.4 a learn, at most 9 for one body, 0 for 26 of them** (note under the table). Live arm A's log says `[shrink] left out` 3 times over 12 learns, each one header; it does not say how many asks each took | Held under arm B (`UNBROWSE_NO_SHRINK`): **0 asks**, the route stands as walked. Where shrinking stays: halve the parts (drop half, keep the half the site still answers without): **O(log k) asks for one part the site needs**, O(d·log k) for `d` it needs | **0 is the floor**: a route as walked already answers. Shrinking buys a smaller route, never a right one; it is an option to spend, not a cost to bear |
| Pairing calls across two walks (`graph::align_with`, the one reader behind `align_by` and `the_same_call_there`) | calls `n` and `m` on the two walks; values `s` a call sends | **Quadratic**: each call of A scores every call of B (`n·m` `alike()` calls), then the chosen pair is held against every call of A (`n` more). Each score compares slot lists, `O(s²)`. On the corpus: **8,004,545 `alike()` scores** over 60 site pairs; the largest single pair, n=1285 and m=1433, takes 3,492,630. `the_same_call_there` builds the whole alignment to answer for one call: the node asks it once a history walk (`learn.rs:2581`), and once each in `trial`, `links` and `confirm`. The lab memoises one alignment per pair of walks (`Lab::sightings`) | Key by what `alike()` already requires (method, host, path length): **2,387,052 scores, 29.8% of today**. Exact path as the key: 0.56%, but **45% of a walk's calls have no exact-path twin** (ids, tokens and cache-busters in the path), so they fall back to the scan and the total is 40.7%. Path shape (a piece with a digit, or 16+ characters, masked) leaves 26.9%. Memoise the alignment per pair of walks in the node too, as the lab does: one alignment, not one per question | **Quadratic within a key.** Two calls at one address that differ only in values can each be the other's twin, and which one pairs depends on every value they send: inside a bucket, each must be scored against each. A key bounds the buckets; it cannot remove them |
| Wiring per hole (the lab's synthesis) | holes `h`, sightings `w` (walks), candidate sources `c` a hole | **O(h · w · c)** from the source: each hole tries each way (`Lab::feeds`, the kinds in order), each checked on every sighting. The answers a route carries are capped (`ANSWERS` = 40, `ANSWERS_CAP` = 512 KB). Holes per route on the owner's home: median 6, one route 7,374 | Unchanged: linear in holes. The 7,374-hole route is the input to fix (one route is 42% of the home) | **Linear in holes**: each hole needs at least one look at where its value came from |
| The digest search (`signing::fit_by_search_by`) | parts `p` a call carries (its values, cookie pieces, `MOST_CONSTANTS` = 64 of the script's constants, each at most `MOST_PART` = 64 characters) | **Combinatorial**: every ordered choice of 2 to 4 parts × separators, hashed against the first sighting: about `p⁴`. **Bounded** at `MOST_TRIED` = 6,000,000 hashes a hole, which 64 constants alone pass (64⁴ ≈ 16.8 M) | Order the parts by where the walk says a page hashes from (the call's own values first, then cookies, then constants), so a hit comes early; the bound stays | **Combinatorial, and only bounded.** A digest hides its parts: nothing short of trying orders tells which were hashed. Two sightings verify a hit; a miss past the bound is said (`a check that did not run is not a pass`) |
| The x-ray's read and draw | holes `h` | **Linear**: the owner's home (280 routes, 17,692 holes) read in **1.14 s**, about 64 µs a hole. A step's home (1 route, 15 holes) **0.05 s**. `diff` reads both homes (3.17 s for the owner's home against itself); routes pair by id first (a dict), and only routes without a matching id are scanned against each other (`pair_routes`), which is quadratic in those leftovers. The live page draws the overview in about 0.3 s from 0.3 MB (`scripts/xray/README.md`) | Unchanged | Linear: every hole is read once |
| The harness: a step | one step | One scratch node started, one ask, the node's own work behind it, the node stopped. **Times under overload, void:** matrix row 20.6 s. pypi.org: first value **82 s** (36 s to the reply, 41 s settling, node start and stop), warm values about 1 s to the reply. archive.org: first value 159 s (67 s to the reply, 89 s settling) | Settling is the node's own asks behind the reply. Under arm B they are held, and settling ends at the first quiet window | One node start a step (each step has its own scope, so a killed step leaves nothing behind) |
| The harness: a re-run, with and without `affected` | cases `C`, engine diff `Δ` | Without: **every case live**, `C` × (the steps of a case). With: `affected` reads the engine's source on both sides (**about 7 s**, two `engine-map.py` reads), maps the diff's lines to functions, and lists the cases whose kept routes hold a changed kind, or whose call or pick the diff reaches. The call reaches **1,130 of 3,978 functions (28%)** and the pick **923 (23%)**, so a diff inside either lists every case. Over the last 30 engine commits: see the note under the table | The kinds alone, without the reach rule, list only the cases holding a changed kind; the reach rule is what makes most engine diffs "all". Narrower: `engine-map.py` resolving a method call by its receiver, so the reach is known (see the note) | **A full run before a merge**: `affected` reads the source, not behaviour, and a function's reach is approximate (`engine-map.py` resolves calls by name) |
| The harness: resume and status | events `e`, steps `t` | `status` folds the whole log: **0.2 ms** for 41 events, **6.6 ms for 1,097 events** (97 cases, 274 steps). `resume` folded it again before each step: measured on that run, **193 ms over the run, 1.54 ms a step at the end**: O(t · e). (An earlier note here said about 1.8 s; that was 6.6 ms × 274, an extrapolation, not a measurement.) | **Done** (5c687095): the fold is kept with its byte offset and each read takes only what was appended. Measured on the same run: **19 ms over the run, 0.05 ms a step at the end**; a fresh session folds the whole log once in **2.3 ms** | Linear in events, once: a new session has to read the log to know where the run is |
| The harness: its own disk | runs `r`, pins `p` | Unbounded before this round: every run kept its step folders (homes, walks, replies) and every pin stayed. Measured: runs 25 MB for seven runs (one public run alone 24 MB, its homes and walk captures); pins 829 MB, four of five sole copies once their build outputs were replaced | **Capped** (`HARNESS_CAP_MB`, default 2048), pruned oldest first by `new` and `resume`: unneeded pins, then finished runs' step folders, never what a resume, a keep or a compare names. Asked once by the owner: 221 MB freed (854 to 633 MB): the public run's steps (25.6 MB), one pin no run with a step left named (206.2 MB), the voided recorded run (24 KB) | The pins a run with a step left names, and each run's log (KBs) |

**Shrinking, per site, offline** (`~/.unbrowse-harness/measure/shrink.txt`, the corpus's 2026-11-11 folder, 420 s
under `agentgrid heavy`; no site asked):
- **Totals:** 37 bodies learned. Leave-one-out would try **52 parts in all, so 52 asks**: 39 fixed headers the page
  wrote and 13 open values. The browser's own headers, the body's framing and every cookie are never tried (504
  headers and 481 cookies were not candidates).
- **Spread:** 26 bodies would try nothing. The other 11 would try 1, 1, 1, 2, 3, 6, 7, 7, 7, 8 and 9. Most of the
  big counts are Chrome's own `x-browser-*` headers, which the capture cannot say who wrote (docs/REBUILD.md §12).
- **Halving:** against the worst body's 9, a halving search needs at most 4 asks a part the site needs, and 1 where
  it needs none.

**`affected` over the last 30 engine commits** (`~/.unbrowse-harness/measure/affected-history.jsonl`, the x-ray
branch's last 30 commits that touch the engine, each read on its own against the public run's two bank cases):
**3.4 to 4.0 s each**, for two reads of the source.
- **27 of 30 list every case** and 3 list none (their changed lines hold no function).
- **Unknown reach:** for 15 of the 27, at least one changed function's callers climb to one `engine-map.py` cannot
  resolve. The map reads calls by plain name, so a method (`client.send(..)`) is never seen called. 850 of the 4,000
  functions have no resolved caller, and 2,864 of the 2,871 functions outside the call and pick reach climb to one.
- **By kind:** 11 commits change a function that writes or branches on a hole kind. For 6 of them a kept route of a
  case holds that kind, and only 2 were listed by kind alone (ff523b87, 8cf95846).
- **What it means:** with today's map, `affected` is all-or-nothing for an engine diff. Its use is the reason line
  per case: which kinds, the call or the pick. Before this rule it answered "none" for b0bf8b88, the change to the
  request sender every call goes through: a false "none", now said as unknown reach. Narrowing needs the map to know
  a method's callers (proposal 8 below).

## How each was measured

- Pairing: `~/.unbrowse-harness/measure/align.py`, over the request lines of both walks of each corpus site. It
  counts the `alike()` calls today's loops make (`n·m + n·n`), and the same two loops inside each key.
- Page loads and site requests: the harness's own step lines (`page_loads` from `activity.jsonl` `Walked` lines,
  `site_requests` from `sent.jsonl`, `browser_requests` from the walk captures), and the x-ray loop's live homes
  (`/tmp/xray-loop/live/`: arm A's home is `before-b-…`, saved before arm B wiped it; arm B's home is `/tmp/ucx`).
- Shrinking: the lab's `what_shrinking_would_try_of_each_learned_body` over `~/.unbrowse-corpus/2026-11-11` (no
  site asked), from the learn crate's test binary the harness pinned (its tree stood at 39ac3f0a when it was built,
  a minute before 8cf95846 was committed: `head_at_build`).
- Recorded mode: run `1114-215648-A-r` (load about 5). pypi.org's recorded step took 3.4 s and archive.org's 1.4 s,
  through `agentgrid heavy`.
- The x-ray: `wiring.snapshot` and `wiring.diff`, timed in-process.
- The harness: `harness status` and `run.next_steps` on a run made with every case's steps finished.

## Engine changes proposed (for the x-ray loop worker; none made here)

Each is stated as a property of the walk or the call, with the test it would need. No site is named.

1. **"The same call on another walk" is asked once per pair of walks.** The node memoises the alignment of two
   walks the way the lab does (`Lab::sightings`), and `the_same_call_there` reads from it. Today the node builds a
   whole alignment for each call it asks about.
   Test: `asking_the_same_call_there_twice_aligns_the_walks_once`.
2. **Two calls are scored against each other only if they could be the same call.** `align_with` buckets both walks
   by method, host and number of path pieces (the test `alike()` already applies first) and scores within a bucket.
   The same pairs come out at 29.8% of today's scores on the corpus.
   Test: `the_pairing_within_buckets_pairs_as_the_full_scan_does` (both pairings, every corpus pair).
3. **A learn is one page load per agent ask, plus one to confirm.** Arm B's rule: the second sighting comes from the
   agent's next value (`UNBROWSE_CONFIRM_BY_USE`), not from the node's own second walk. The matrix already shows 2
   loads a row in both arms; live, arm A spends 3.7 a learn.
   Test: `a_learn_and_its_confirmation_load_the_page_twice_in_all`.
4. **Shrinking halves.** Leave-one-out becomes a halving search over the parts. The site answering without a half
   drops that half whole.
   Test: `shrinking_asks_the_site_at_most_twice_the_log_of_its_parts_for_one_part_it_needs`.
5. **The digest search tries the call's own values first.** Parts are ordered by where a page hashes from (the
   call's own values, its cookies, then the script's constants), so a hit comes before the bound.
   Test: `a_digest_over_the_calls_own_values_is_found_before_any_constant_is_tried`.
6. **A route says no more holes than the walk had places.** The owner's home holds a route of 7,374 holes, 42% of
   the home. A hole is a place a value sits in one request; a body that repeats a place once per element of a list
   it sends is one hole a list, not one an element.
   Test: `a_list_sent_in_a_body_is_one_hole_not_one_per_element`. Read that route with the x-ray first: this row is
   a measurement of the size, not yet a diagnosis.
8. **Who calls a method is known.** `engine-map.py` (the x-ray's, on the x-ray branch; not engine code) resolves a
   method call by its receiver's type where the source says it (`self.`, a typed binding), so a function's reach
   from a route's call is known, and `harness affected` can say "none" for a diff that reaches no kept route.
   Test: `a_method_called_through_its_receiver_has_its_caller` in `scripts/xray/test_harness.py`.
9. **What the harness could not tell apart** (`test-banks/harness/gaps.md`, G1 to G12). Each entry names its
   property and its test. The ones that change outcomes most:
   - G2: a challenged walk is said as a timeout.
   - G3: `Unlearned::Hands` is one string for a door, a sign-in and a check.
   - G12: a page read as the answer says "no results" in words, not as empty data.
