# The node holds its own minimums

Written 14 November 2026, on `feat/agent-harness-2026-11-14`. A design, not built: no engine code is changed by it.

The harness (`test-banks/harness/`) measures the node from outside: a closed outcome for each step, the processes
each step leaves, the node's own asks, and the resource audit's `cost.*` fields against their budgets. Those
minimums hold only while someone runs the harness. This page says how the node itself holds them on every ask, so
they stay true with nobody watching. The harness then checks them, instead of being the only thing that does.

It adds no rule the design graph does not state. The rules are proposed on `unbrowse-graph` branch
`design/node-as-harness-2026-11-14`: `client.ask-outcome`, `client.ask-scope`, `client.ask-log`, `client.ask-budget`
and its four open params (`param.ask.*`). They implement `R3.17` (the mechanical check of each call) and `R3.19`
(browse only when no entry works). The budgets are the audit's (`docs/PERFORMANCE.md` on
`feat/xray-integration-2026-11-14`, "Budgets as score fields"); this page does not restate their numbers, it says
what the node does at each. `docs/NODE-AS-HARNESS.md` is the shorter plan this replaces for its parts 1 to 4; its
parts 5 (keyed asks) and 6 (one replacement rule) stand as written there.

## 1. Why the node, and not the harness

Measured, 14 November (the harness's runs and the audit's table):

| Fact | Number |
|---|---|
| Browser launches per first learn of a public search page | 5 (harness, two sites); 3 (audit, one page) |
| Page loads per first ask | 3 to 4; of 96 loads on 19 sites, 71 were the node's own |
| Browsers a scratch node's background tries left alive | 292, up to 20 hours old; the machine restarted under the load |
| One `unbrowse_do` reply, default fields | 11 to 18 KB compact, against about 6 KB of the fields the goal named |
| `tools/list`, every session | 30.9 KB against a budget of 12 KB |
| Places the harness reads an outcome from prose | every reply; four kinds of reply it cannot tell apart at all (`gaps.md` G1 to G4) |

A harness that counts these after the fact finds them. Only the node, at the moment it is about to launch, load,
ask or reply, can keep them from happening.

## 2. What stands

- **The audit's lifecycle** (7f0f3c8f, `browsers: none outlives the node that launched it`): `cdp::launched` notes
  each browser the engine launches, in memory and in `<home>/browsers-launched`. `close_all()` takes them all on the
  node's way out (TERM, INT, HUP), and a node starting reaps those a dead node of its home left.
- **The audit's idle close** (dcf8e126): every command to the browser program states `PROGRAM_IDLE` (30 min).
- **The stop flag**, which the audit is about to add: a walk cancelled with the ask that gave up on it
  (PERFORMANCE.md "Next", item 4). Section 4 builds on it and does not design it again.
- **The reply cap**: `REPLY_BUDGET` (64 KB, `app/src/run.rs`) and `Truncated` (`kept_bytes`, `total_bytes`,
  `cuts`, `whole`, `note`) already cut a large answer and say where the whole is.
- **The own-asks switches**: one reader, `app/src/learn/own_asks.rs` (`Ask`: second look, nonsense, shrink, try,
  paging; `held`, `held_at`).
- **The records**: `made.jsonl` (a call's rung, browser, steps), `sent.jsonl` (`UNBROWSE_SENT_LOG`, one line a
  request), `activity.jsonl`, and the audit's `browser {"launched"…}` lines and cost strip (49b7ecb5).
- **The readers of AGENTS.md** ("One question, one reader"): `Trace::door`, `answer::not_an_answer`,
  `RouteClient::fell_back`, `app/src/challenge.rs`. Every decision below asks one of them; none adds a copy.

## 3. Every reply says its outcome

**Property:** every reply an agent gets names one outcome from a closed set, decided by the node's own readers. No
agent has to parse prose to know what happened. The prose stays, as `why`, for the reader.

### The set

| `outcome` | Means | Today it is said as | Gap |
|---|---|---|---|
| `answered` | the call answered and the answer holds what the goal asked | `how: learned \| called \| network`, `result.ok: true` | — |
| `answered_empty` | the site answered that it has nothing for this value | `ok: true` with a page saying "no results", or a JSON echo of the query beside an empty list | G12 |
| `answered_cut` | answered, and the reply was cut to its byte budget: `left_out` says what, and `ask_for` how to get it (named `fields`, the next page, the whole file) | `result.truncated`, read only if the agent looks | — |
| `still_working` | the caller's wait is about to end: the reply carries what the node has and an `ask` id, and the work goes on in the ask's scope | a reply that never comes: the caller's tool call times out | G2's sibling |
| `needs_hands` | the page needs clicks or typing: the agent drives it with `unbrowse_browse` | `how: browse`, `why: "loading the page sends no call that answers the goal…"` (`NEEDS_HANDS`) | — |
| `refused` | the site refused, with `refused_by`: `door` (a wall that held), `gone` (not there, to a browser holding the session), `unwalkable` (not a page, or the owner excluded it) | `how: browse` and a door's prose; HTTP 502; HTTP 400 | G1, G3 |
| `needs_sign_in` | the site asks for a sign-in the node holds no login for; the owner, or the vault's new-login path, can give one | inside `Unlearned::Hands(String)` | G3 |
| `challenge` | the browser met a check it, or a solver, may pass (`unbrowse_challenge`) | inside `Hands`, or "The operation timed out" | G2, G3 |
| `call_failed` | a route was kept and its call failed for a reason the node names (`failed_at`: the step, its status) | `result.ok: false`, `error`, `route_failed` | — |
| `timed_out` | the node's own deadline passed on a site that was slow, not on a door or a check | "timed out", whatever the cause | G2 |
| `budget_spent` | a budget stopped the ask before any answer (`spent`, section 6, says which) | not said: the ask ran on | — |

**Evidence.** Every reply also carries:
- `outcome_from`: the reader that decided the outcome (`Trace::door`, `answer::not_an_answer`, the vault, the
  challenge reader, `unread`);
- `spent`: the budgets that acted on the ask, each a closed entry (section 6);
- `ask`: the ask's id (section 5).

**Harness-only outcomes.** `no_route_kept` (G1's free-text case) is `needs_hands` here. `node_failed`,
`no_recording`, `machine_busy` and `untold` stay the harness's own: they are about the run, not the reply.

### `Unlearned::Hands` split

`Hands` is named at 12 places (`learn.rs` 7, `api/goal.rs` 5, `primitives.rs` 1), and `impl From<String> for
Unlearned` makes every error string that a `?` carries out of the learner into `Hands`. That is why a door, a sign-in
and a check arrive as one string: most were never told apart where they were made. So the split reads the walk where
the reply is made, `api/goal.rs`, when `learned` is `Err(Hands(why))`:

1. The walk's door holds to its end (`Trace::door`): `Door`, outcome `refused` with `refused_by: door`.
2. The walk found a sign-in form the vault reads as the site's (the path that already offers `vault:new:`):
   `SignIn`, outcome `needs_sign_in`.
3. The challenge reader finds a check's frame or page: `Check`, outcome `challenge`.
4. None of these: `Hands` as it is, outcome `needs_hands`, with `outcome_from: unread`. The case stays visible and
   counted, never guessed.

A walk that timed out while the last document was a door's or a check's takes 1 or 3, not `timed_out` (G2).
`From<String>` stays until each `?` that should be one of the three is made one at its source, each with a fixture
from a kept walk.

### G1 to G4

| Gap | Closed by |
|---|---|
| G1: a reply the harness does not know | every reply names an outcome from this set: the harness reads `outcome`, never `how` and prose |
| G2: a challenged walk said as a timeout | the split's rule: a timeout on a door's or a check's document is `refused` or `challenge` |
| G3: one string for a door, a sign-in and a check | the split |
| G4: a matrix verdict in words the harness does not know | the matrix's line carries the reply's `outcome` and `outcome_from` beside its verdict (`primitives.rs`, `arm_b_line` and the arm A line alike) |

### Where it lands

- **One reply type:** a closed enum `Outcome` and a `Reply` struct built in one function in `app/src/api/goal.rs`,
  so every branch that answers sets an outcome or does not compile. Today those branches build `json!` by hand.
- **The split:** `app/src/learn.rs` (`Unlearned`, `NEEDS_HANDS`); `crates/learn/src/answer.rs`, `trace.rs` and
  `page.rs` for `answered_empty` (the page reader says when the list it read is empty).
- **The schema:** `PRIMITIVES` (`app/src/api.rs`), the named types (`app/src/apischema.rs`), `agent-api.json`
  rewritten, and `unbrowse-sdk/codegen/generate.py` run, as AGENTS.md's operating rules say.
- **Its consumers:** the window reaches the type through codegen once the window has a Zig target. Today its
  `types.zig` is hand-written for the owner's screens, and agent replies are not among them. The harness reads it in
  `outcome.from_do`, beside its old reader until a test over every kept run log shows the two agree.

**Tests:**
- `every_do_reply_names_one_outcome`
- `hands_says_whether_a_door_a_sign_in_or_a_check_stood_in_the_way`
- `a_walk_stopped_on_a_challenge_is_said_as_the_door_not_a_timeout`
- `a_page_read_as_the_answer_says_when_it_lists_nothing`
- `every_matrix_line_carries_the_replys_outcome`

**On the warm path:** nothing a warm call can feel. The outcome is a match on values the reply already holds (`ok`,
`error`, the data's emptiness, which the page and JSON readers already compute). The split reads the walk only on a
learn that failed, never on a call.

## 4. A scope per ask

**Property:** each ask owns every browser, page and task it starts, and ends them however the ask ends:
- its reply;
- an error;
- its caller leaving (an HTTP connection closed, or an MCP `notifications/cancelled`);
- the caller's wait ending;
- the node stopping.

**Built on** `cdp::launched` (7f0f3c8f) and the audit's stop flag:

- **Opening:** an `AskScope` is opened where an ask enters (`api/goal.rs`, the call primitive, `unbrowse_browse`).
  Every launch made on its behalf is noted in `cdp::launched` with the scope's id: the walk, the second look, the
  try, the confirming browse, a heal, a program browser started for a route's browser step. So is every page it
  opens, and every task it spawns (`spawn_blocking` and threads), the latter with the stop flag each checks.
- **Closing:** the scope closes when the ask's work ends. Closing sets the stop flag of its tasks and closes its
  pages, then its browsers (`launched`'s own close). It does not wait on a task that has not stopped: it records it,
  and the node's exit and the next start still reap it (7f0f3c8f).
- **The caller leaving:** today a caller that leaves is never heard. `api/mcp.rs` handles no `notifications/cancelled`,
  and a dropped connection drops only the handler's future, not the `spawn_blocking` walk inside it. The scope makes
  both one event: the handler holds the scope, and its drop closes the scope.
- **Work behind the reply** (the second look, the try, a confirming browse): it runs in a child scope with its own
  deadline (`param.ask.wall`, section 6), so it cannot outlive that deadline either. Whether that work runs at all is
  the A/B's question (section 6), not this one's.

**Where:** `app/src/api/goal.rs`, `app/src/api/mcp.rs` (cancellation), `app/src/api/call.rs`, `app/src/browse.rs`,
`app/src/learn.rs` (`try_the_page_later`, `verify_learned`, the walk); the audit's `cdp/launched.rs` (a scope id on
each record) and its stop flag; `crates/learn/src/mint.rs`.

**Tests:**
- `no_browser_page_or_task_of_an_ask_outlives_it`: count processes and tasks by scope before and after, as the
  harness's `scope.stopped` counts browsers by profile;
- `a_caller_that_leaves_ends_its_asks_work`: close the connection mid-walk, and send `notifications/cancelled`
  mid-walk;
- `work_behind_a_reply_ends_at_its_deadline`
- `a_scope_that_cannot_stop_a_task_says_so_and_the_next_start_reaps_it`

**On the warm path:** nothing a warm call can feel. A warm call launches nothing; its scope is a struct with empty
lists, opened and dropped with the call.

## 5. The ask's own log

**Property:** each ask keeps one append-only record of its steps. Every request the node sends says which ask it
served and whose ask it was: the agent's, or one of the node's own asks by family (G14). The record says when the
work behind the reply ended (G8), and the reply says the rung of its own answer (G7). Names, counts and sizes only,
never a value.

- `asks.jsonl` in the home, one line an event:
  - `started` (the primitive, the site, the arm's switches);
  - `walk` (its loads, the time it took);
  - `own_ask` (family, kept or `skipped`, and by which budget);
  - `launch` (the browser's scope);
  - `call` (the rung, the browser, the steps, the bytes);
  - `fell_back` (`RouteClient::fell_back`'s words, by kind);
  - `reply` (outcome, `outcome_from`, `spent`, bytes);
  - `behind` (work begun after the reply);
  - `ended` (all of the ask's work over, with its totals).
- Every `sent.jsonl` and `made.jsonl` line gains `ask` and `for` (`agent`, or the family from `own_asks::Ask`). The
  harness's `cost.own_asks` is then read on every ask, not only on matrix rows.
- The reply gains `rung`, from the call that made its answer (G7). Today a step's rung is the highest of every line
  the step added, the node's own calls included.
- The existing records stay. They fold into this one only when every reader of them (the x-ray's `xray_log.py`, the
  harness's `Watch`, the census) reads it.

**Where:** `app/src/api/goal.rs` (started, reply), `app/src/run.rs` (`CallMade`), `crates/learn/src/http.rs`
(`sent_line`), `app/src/learn/own_asks.rs` (`held_at` writes an event, not a free line), `app/src/store.rs` (the
file), `scripts/xray/xray_log.py`, `test-banks/harness/steps.py`.

**Tests:**
- `every_sent_line_says_whose_ask_it_served`
- `an_asks_work_behind_its_reply_says_when_it_ended`
- `a_reply_says_the_rung_of_its_answer`
- `an_asks_log_holds_no_value`: the x-ray's shape rule, held to the file

**On the warm path:** one appended line a call, written by the writer that already appends `made.jsonl`. The ask's
few events are buffered and written at its end, plus `ended`. Under a millisecond against the call's 200 ms. The
harness measures it: `cost.ms_call` with the log on and off.

## 6. Budgets the node holds

**Property:** the node checks each budget at the moment it is about to spend, not afterwards, and does a stated thing
there. What it did is a closed entry in the reply's `spent`, with the budget, the count and the limit. When a budget
stops the ask before any answer, the outcome is `budget_spent`. An answer in hand is never discarded for a budget.

| Field (audit's) | At the moment it is about to be exceeded, the node | `spent` entry | Outcome | Waits for the A/B |
|---|---|---|---|---|
| `cost.browsers_left` 0 | (enforced by section 4: a scope closes its browsers) | — | — | no |
| `cost.browser_launches` 1 + each kept probe | refuses to launch a second browser for a learn: an own ask that needs one is skipped; the agent's own walk always has its one; a heal inside a call may not launch (REBUILD §7: heals leave the call path) | `refused_launch` (family) | unchanged; `budget_spent` only if the agent's own walk could not have its browser | **yes**: which probes are kept |
| `cost.page_loads` 1 + each kept probe | stops loading pages for own asks at the count | `stopped_loads` | unchanged | **yes** |
| `cost.own_asks` 0 + each kept probe | stops the node's own asks of the site at the count (`own_asks::held` asks the budget; an `UNBROWSE_NO_*` switch is a budget of 0 for its family: one reader) | `stopped_own_asks` (family, count) | unchanged | **yes** |
| `cost.site_requests_per_call` 1 (+1 a page read on) | sends a warm call's route steps and at most one read-on; a further request (a retry loop, a heal) is not sent from the call path | `refused_request` | `call_failed`, `failed_at` naming it, where the route cannot answer without it | no |
| `cost.ms_first_reply` floor + 3 s | answers before the caller's wait ends: at the caller's stated wait less a margin, it replies with what it has and the ask's id, and the work goes on in the ask's scope; the same key or id asked again collects it | `answered_early` | `still_working` | the wait's default no; the 3 s over the floor yes (what runs before the reply is the A/B's) |
| `cost.ms_call` floor + 30 ms | (a speed: measured and flagged in the log, not enforced) | — | — | no |
| `cost.reply_bytes` the named fields, compact | cuts the reply to its byte budget, the named fields first, and says what was left out (`Truncated.cuts`) and how to ask for it: the field paths to name, the next page, the whole file | `cut_reply` (kept and total bytes) | `answered_cut` | no |
| `cost.tools_bytes` 12000 | (static: held by a test on the manifest, which fails above 12 KB) | — | — | no |
| `cost.rss_mb_idle` 50, `cost.rss_mb_after_100` flat | (held by tests: idle RSS, and 100 warm calls with no growth) | — | — | no |

**Which wait for the owner.** The "+ each kept probe" of launches, page loads and own asks, and the seconds over the
floor of the first reply, are what the A/B of the node's own asks decides (arm A today, arm B `ARM_B=1`). Until the
owner decides, the node enforces them as unlimited: it counts them in `spent` and enforces nothing, so today's
behaviour is unchanged. Every other row is enforced from its first commit: a scope's browsers, the call path's
requests, the caller's wait, the reply's bytes, the manifest's size and the RSS tests.

**The caller's wait.** An MCP client and an HTTP caller wait some seconds before giving up, and the node is not told
how long. The ask takes an optional `wait_ms`. With none, the node uses `param.ask.wall`'s first-reply share (the
owner's to set; section 9's default). The node replies by then with `still_working` and the ask's id. A caller that
asks again with that id (or the ask's key, `NODE-AS-HARNESS.md` part 5) gets the finished reply, or `still_working`
again. No new primitive is added: the id rides on `unbrowse_do`.

**Where:** `app/src/learn/own_asks.rs` (the one reader of a family's allowance), `app/src/api/goal.rs` (the ask's
budget, `wait_ms`, the early reply), `app/src/browsers.rs` and the audit's `cdp/launched.rs` (a launch spends one),
`app/src/run.rs` (`REPLY_BUDGET`, `Truncated` becomes `answered_cut`'s evidence; the call path's request count),
`crates/learn/src/client.rs` (no heal launch inside a call), `app/src/store.rs` (settings), `PRIMITIVES` and
`apischema.rs` (`wait_ms`, `spent`).

**Tests:**
- `a_learn_never_launches_a_second_browser_past_its_budget`
- `an_own_ask_over_its_budget_is_skipped_and_said`
- `a_held_switch_is_a_budget_of_zero`
- `a_warm_call_sends_only_its_routes_steps_and_one_read_on`
- `an_ask_answers_before_its_callers_wait_ends_and_finishes_in_its_scope`
- `a_cut_reply_says_what_it_left_out_and_how_to_ask_for_it`
- `the_tools_list_is_under_its_budget`
- `a_hundred_warm_calls_do_not_grow_the_node`
- `an_answer_in_hand_is_never_discarded_for_a_budget`

**On the warm path:** an integer compare at each launch, load and own ask, and a warm call makes none of those. The
request count is one compare a request. The byte cut is the existing `REPLY_BUDGET` pass. The wait is one timer per
ask, which a warm call answers long before. Nothing a warm call can feel. The harness checks it by `cost.ms_call` on
the build before and after: `compare` must say `same` or `better`.

## 7. The order to build in

1. **Section 3**, outcomes. Everything after names them, and it closes G1 to G4 and G12. It touches no browser.
2. **Section 5**, the log, tags first (`sent.jsonl` and `made.jsonl` lines gain `ask` and `for`). Additive.
3. **Section 4**, the scope, once the audit's stop flag is in: a scope id on `cdp::launched`'s records, then the
   caller leaving.
4. **Section 6**, the budgets that do not wait for the owner: the reply's bytes as `answered_cut`, `still_working`,
   the call path's request count, the manifest and RSS tests.
5. **Section 6**, the budgets that wait: built in the same commit as the counters, set to unlimited, and enforced
   only when the owner sets `param.ask.*` after the A/B.

**Branch:** engine work goes on its own stacked branch, cut from `feat/xray-integration-2026-11-14` once the audit's
first pass is in, and merged into the harness branch, never the other way. Each step is checked through the harness:
the matrix and the public goals, arm A before and after. `compare` must say `better` or `same`, with no regression,
no new x-ray break, `cost.browsers_left` 0, and `cost.ms_call` within tolerance. None of it changes the learner's
defaults or names a site.

## 8. What the harness keeps doing

The harness stays the outside check: it still counts browsers by profile, polls its own caps, and sweeps what a step
leaves. When the node holds a minimum, the harness's count of it becomes a test that the node did, and a difference
between the two is a finding.

## 9. Open questions for the owner, each with a default

| Question | Default until he answers |
|---|---|
| The outcome names: `needs_sign_in` and `challenge` as their own outcomes, rather than one `needs_person` | as in section 3: a sign-in is the vault's or the owner's, a check is a solver's; one name would send each to the wrong one |
| Should an agent see `still_working` and `budget_spent`, which say the node stopped short? | yes: a reply that never comes is worse, and R3.19's fallback needs to know |
| The caller's wait when none is stated (`wait_ms`) | 50 s: inside the common 60 s MCP client timeout, with room for the reply |
| The reply's byte budget | 32 KB, under today's 64 KB `REPLY_BUDGET` cut, with the named fields first; the audit's ~6 KB target follows once default fields are named |
| The work behind a reply: its deadline (`param.ask.wall`) | 120 s: the longest second look and try the audit measured ran about 50 s after the reply |
| `param.ask.browser_launches`, `page_loads`, `own_asks` | unlimited (counted, not enforced) until the A/B is read; then the arm the owner keeps sets them |
| Does a heal launch inside a warm call, or only behind it? | behind it (REBUILD §7): the call answers `call_failed` with `failed_at`, and the heal runs in the ask's child scope |
| Push the graph branch (`design/node-as-harness-2026-11-14`) as a PR? | yes, its rules `proposed` and its params `open`, after this page is read |
