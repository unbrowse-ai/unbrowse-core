# Plan: the node itself as a harness

A plan, not built. Written 14 November 2026 on `feat/agent-harness-2026-11-14`. No engine code is changed by it.

The testing harness (`test-banks/harness/`) runs Unbrowse from outside. It reads each ask into a closed outcome, holds
the ask's processes in a scope, logs every step, and enforces budgets. It does all of this by inferring things the
node does not say. Each inference is a gap (`test-banks/harness/gaps.md`), and each gap is a place where the node's
own replies and records are too loose. This plan moves the same ideas into the node, so that an agent calling
Unbrowse gets them on every ask. The testing harness then reads them instead of guessing.

The rule throughout is the repo's own (`CLAUDE.md`): each change is a property of the walk or the ask, never a site's
name; each has one reader; a fallback says so.

## Where it stands in the design graph

`unbrowse-graph` decides the client's calling rules, and this plan implements three of them:
- **`R3.17`**: the client checks each call mechanically and signs the result. A typed outcome is that check's result,
  given to the agent as well as to the line.
- **`R3.19`**: fall back to the next entry, and drive the browser only when no entry works. A fallback is a step of
  the ask, logged and budgeted.
- **`R5.17`**: an incumbent keeps its place until a challenger beats it by a stated test. The node's local
  replacement of a route by a relearned one should follow the same kind of stated rule.

Nothing in the graph covers the node's per-ask lifecycle: its outcome kinds, its scope of browsers, its log, its
budgets, keyed asks. Under the graph's own rules, a behaviour with no node is added there first. The nodes this plan
needs are drafted under "Graph nodes to add"; each would go in as `proposed`, because none has Lewis's words yet.

## The six parts

Each part says what the node does today, the change stated as a property, the files it touches, the test it needs,
and the gaps it closes. They are in the order to build them: each later part leans on the earlier.

### 1. Every reply says its outcome, from one closed set

**Today:**
- `/v1/do` and `unbrowse_do` answer with `how` (`learned`, `called`, `browse`, `network`) and free text (`why`,
  `error`, `route_failed`).
- `Unlearned` has four variants. `Hands(String)` carries a wall that held, a sign-in only the owner can give, and a
  challenge a solver could pass, all as one string.
- A walk that stopped on a challenge is reported as a timeout.
- The harness reads outcomes with regular expressions over these words (`outcome.py`): a second, smaller reader of
  what the node already knows, which AGENTS.md forbids ("one question, one reader").

**Change:** the set and the fields are the audit's reconciled design (`~/.unbrowse-xray/audit/patches/item8/RECONCILED.md`,
on `DESIGN.md` beside it), which supersedes this part where they differed; what follows is the harness's reading of it.
- **The set, 19, closed** (`enum Outcome`, serde `snake_case`): `answered`, `answered_empty`, `answered_cut`,
  `still_working`, `needs_hands`, `needs_person`, `challenge`, `refused`, `gone`, `not_allowed`, `no_route`,
  `call_failed`, `browser_declined`, `browser_missing`, `owner_unavailable`, `budget_spent`, `paused`, `bad_request`,
  `stopped`.
- **Where this plan said otherwise:**
  - `no_route_kept` is `no_route` (nothing kept does it and nothing was learned). The "it needs clicks or typing"
    sentence is `needs_hands`.
  - `refused` is three, each with its own next step: `refused` (a door held), `gone` (the page isn't there: 404/410,
    an offline or error page), `not_allowed` (an address the node won't walk).
  - `needs_person` is two: `needs_person` (a sign-in only the owner can give) and `needs_hands` (the page needs clicks
    or typing). An unread failure is `needs_hands` with `outcome_from: "unread"`, counted, never `needs_person`.
  - There is no `timed_out`: "The operation timed out." is the MCP client's own text. The node answers
    `still_working` while work goes on, or `budget_spent` with `spent` naming `wall` when the work was ended at its
    deadline.
- **Every reply carries**, beside `outcome`:
  - `outcome_from`: the reader that decided it (`trace.door`, `answer.sent_to_sign_in`, `mint.state`, `status`,
    `unread`, …);
  - `next`: the call to make next, `{tool, args}`, never a sentence to parse;
  - `ask`: the ask's id;
  - `spent`: each budget the node acted on, `{budget, count, limit, did}`, empty for a warm call;
  - `why`: today's prose, for people.
  Over MCP an error keeps `outcome`, `outcome_from`, `next` and `ask` (today it is flattened to `{"error": prose}`).
- **Split `Unlearned::Hands`** (13 places, and every string a `?` carries through `From<String>`) into `Door`, `SignIn`
  and `Check`, read with the readers `DESIGN.md` names:
  - `Door`: `Trace::door` holding to the walk's end;
  - `SignIn`: `answer::sent_to_sign_in`, `learn::page_detoured`, `learn::sign_in_asked`;
  - `Check`: the engine's mint state and `crates/learn/src/challenge.rs::asks_a_person` on the walk's last main
    document.
  Not `graph::Door::met`, which names a door from a vendor's mark. A walk stopped on a check is the check's, not a
  timeout's.
- **"Found nothing" is said:** a page read as the answer that lists nothing, or a JSON answer that only echoes the
  request beside an empty list, is `answered_empty`.

**Where:**
- the enum and the split: `app/src/learn.rs` (`Unlearned`, `NEEDS_HANDS`) and `app/src/api/goal.rs` (the reply);
- the readers: `crates/learn/src/answer.rs` and `trace.rs` (`Trace::door`);
- the schema, as AGENTS.md's operating rules require: `PRIMITIVES` in `app/src/api.rs`, named types in
  `apischema.rs`, then `agent-api.json` rewritten and both SDKs regenerated.

**Tests:**
- `every_do_reply_names_one_outcome`
- `hands_says_whether_a_door_a_sign_in_or_a_check_stood_in_the_way`
- `a_walk_stopped_on_a_challenge_is_said_as_the_door_not_a_timeout`
- `a_page_read_as_the_answer_says_when_it_lists_nothing`

The fixtures for each come from kept walks, named for the property.

**On the warm path:** nothing a warm call can feel. The outcome is a match on values the reply already holds (`ok`,
`error`, whether the data is empty, which the readers already compute); the split reads the walk only on a learn that
failed, never on a call.

**Closes:** gaps G1, G2, G3, G12. **The harness after it (commit 10, after the audit's nine):** `outcome.from_do` reads
`reply.outcome` (on errors too) and its regular
expressions go; a test over the kept run logs checks the two readings agree on every step recorded so far, before the
old reader is deleted.

### 2. No browser outlives the ask it was opened for

**Today:**
- A walk, a heal, a background try of the page (`try_the_page_later`, `page_try_starts`) and a mint each launch
  Chrome.
- A try runs in a profile under `tmp/unbrowse-node-tries/*/profile`, and nothing ties it to the ask that started
  it. On 14 November, 292 of these were left alive by a scratch node, up to 20 hours old, and the machine went past
  a load of 300 and restarted.
- **The resource audit has started on this class** on the x-ray branch: dcf8e126 closes a browser the node opens
  through the browser program once it is idle, and keeps a record of each launch (`browsers-launched`).

**Change:** every browser belongs to a scope.
- **Owning:** each ask holds a scope (`AskScope`), and every launch made on the ask's behalf is registered in it: the
  walk, the heal, the try behind it, the confirming browse.
- **Closing:** a scope closes when its work ends, however it ends (the reply, an error, a cancelled task, the
  node's shutdown), and closing stops every browser registered in it.
- **Background work:** a try behind a reply holds a child scope with a deadline, so it cannot outlive that deadline
  either.
- **Startup:** the launch records the audit added name their scope. A node starting up closes every recorded browser
  whose scope is not live, which is the boot-time sweep the testing harness does for its own scopes (`scoped.reap`).

**Where:** `app/src/browsers.rs` (`current`, the launch); `app/src/learn.rs` (`try_the_page_later`, the walk,
`verify_learned`); `crates/learn/src/mint.rs`; and the records the audit added in `app/src/store.rs`. Built on the
audit's commits, after its first pass, by its worker or with them.

**Tests:**
- `no_browser_of_an_ask_outlives_it` (count the browsers whose `--user-data-dir` is under the node's folder before
  and after an ask, as `test_harness.py` does for a scope);
- `a_tries_browser_closes_when_its_try_ends_however_it_ends`;
- `a_node_starting_closes_the_browsers_of_a_scope_that_is_gone`.

**On the warm path:** nothing. A warm call launches nothing; its scope is a struct with empty lists, opened and
dropped with the call.

**Closes:** the leak class behind the restart; it turns `cost.browsers_left` from a measurement into a guarantee.

### 3. Each ask keeps one event stream

**Today:** what one ask did is spread over four records and never joined: `activity.jsonl` (walks, learns),
`made.jsonl` (each call: rung, browser, steps), `sent.jsonl` (each request, under `UNBROWSE_SENT_LOG`), and
`node.log` (free text, `eye` lines). None says which ask a line served. The node's own asks are logged only as
`[own-ask] held` lines. Whether the work an ask started behind its reply has ended is never said; the harness waits
for the files to stop moving (G8).

**Change:** each ask gets an id, returned in its reply, and appends to `asks.jsonl`, append-only, one event a line:
- events: `started`, `walk`, `own_ask` (its family, from `own_asks::Ask`), `call` (its rung, whether a browser ran),
  `fell_back` (`RouteClient::fell_back`), `reply` (its outcome), `behind` (work that goes on after the reply),
  `ended`;
- every `sent.jsonl` line and every `made.jsonl` line carries the ask id and whose ask it served (the agent's call,
  or an own-ask family).

Names and shapes only, never a value, as `sent.jsonl` already writes. The existing records stay; they are folded into
this stream only once every reader of them reads it.

**Where:** `app/src/api/goal.rs` (the ask's start and reply); `app/src/run.rs` (`CallMade`, `made.jsonl`);
`crates/learn/src/http.rs` (`sent_line`); `app/src/learn/own_asks.rs` (`held_at` logs an event, not a free line);
`app/src/store.rs` (the file). The x-ray reads it (`scripts/xray/xray_log.py`), and so does the testing harness's
`Watch`.

**Tests:**
- `every_sent_line_says_whose_ask_it_served`
- `an_asks_own_work_behind_its_reply_says_when_it_ended`
- `a_reply_says_the_rung_of_its_answer`

**On the warm path:** one line a call, appended by the writer that already appends `made.jsonl`; the ask's few other
events are buffered and written at its end. Under a millisecond against a warm call's ~200 ms; the harness checks it
by `cost.ms_call` with the log on and off.

**Closes:** gaps G7, G8, G14. It also gives the audit's `cost.own_asks` a reading on every ask, not only on matrix
rows.

### 4. The node holds each ask to a budget

**Today:** the node's own asks are on or off by environment switch (`UNBROWSE_NO_SECOND_LOOK`, `_NONSENSE`, `_SHRINK`,
`_TRY`, `_PAGING`, read in one place, `own_asks.rs`). Nothing caps how many browsers an ask launches or how many
pages it loads. The audit's budgets (`docs/PERFORMANCE.md` on the x-ray branch) are measured afterwards, by the
harness, not held.

**Change:** each ask carries a budget, and the node spends it as it goes.
- **What it caps:** browser launches, page loads, own asks by family, wall time.
- **Defaults:** the audit's (`cost.browser_launches` 1 plus each kept probe, `cost.page_loads` 1 plus each kept
  probe, `cost.own_asks` 0 plus each kept probe).
- **The switches become budgets:** `own_asks::held(family)` asks whether that family's budget is spent, so one
  reader covers both, and an `UNBROWSE_NO_*` switch is a budget of 0 for that family.
- **A step the budget refuses is said:** an own ask skipped is an `own_ask` event marked `skipped: budget`; a reply
  that could not be made within the budget is `budget_spent`, naming what ran out. Never a silent skip, never a fake
  success.

**At the moment a budget is about to be exceeded**, the node does a stated thing there, not afterwards. What it did
is a closed entry in the reply's `spent` (the budget, the count, the limit). An answer in hand is never discarded for
a budget.

| Budget (the audit's field) | What the node does at that moment | `spent` entry | Outcome | Waits for the A/B and the owner |
|---|---|---|---|---|
| `cost.browser_launches`: 1 a learn, plus each kept probe | refuses to launch a second browser for one learn: an own ask that needs one is skipped; the agent's own walk always has its one | `refused_launch` (family) | unchanged; `budget_spent` only if the agent's own walk could not have its browser | **yes**: which probes are kept |
| `cost.page_loads`: 1, plus each kept probe | stops loading pages for its own asks at the count | `stopped_loads` | unchanged | **yes** |
| `cost.own_asks`: 0, plus each kept probe | stops its own asks of the site at the count; `own_asks::held` asks the count, so an `UNBROWSE_NO_*` switch is a budget of 0 for its family (one reader) | `stopped_own_asks` (family, count) | unchanged | **yes** |
| `cost.reply_bytes`: ~6 KB of default fields; 32 KB a hard ceiling | over the ceiling, cuts the reply, the named fields first, and says what was left out and how to ask for it: the field paths to name, the next page, the whole answer's file (`Truncated`, under today's `REPLY_BUDGET`) | `cut_reply` (kept and total bytes) | `answered_cut` | no |
| `cost.ms_first_reply`: floor + 3 s | answers before the caller's wait ends: at the wait less a margin, it replies with what it has and the ask's id, and the work goes on in the ask's scope; the same id or key asked again collects it | `answered_early` | `still_working` | the wait's default no; the 3 s over the floor yes (what runs before the reply is the A/B's question) |
| `cost.site_requests_per_call`: 1, +1 a page read on | sends a warm call's route steps and at most one read-on; a retry loop or a heal is not sent from the call path (REBUILD §7) | `refused_request` | `call_failed`, naming the step, where the route cannot answer without it | no |
| `cost.browsers_left`: 0 | (held by part 2's scope) | — | — | no |
| `cost.ms_call`, RSS, `cost.tools_bytes` | (speeds and sizes: flagged in the log, and held by tests: 100 warm calls with no growth; `tools/list` under 12 KB) | — | — | no |

**Which wait.** The "+ each kept probe" of launches, page loads and own asks, and the seconds over the floor of the
first reply, are what the A/B of the node's own asks decides. Until the owner reads it and sets `param.ask.*`, the
node counts them in `spent` and enforces them as unlimited, so today's behaviour is unchanged. The other rows are
enforced from their first commit. Flipping the learner's default is not this plan's to do.

**The caller's wait.** A caller is not asked how long it will wait. The ask takes an optional `wait_ms` (45 s when
unset, 300 s at most). `PROFILE_WAIT` is 30 s, so a wait for a site's profile ends inside the caller's wait and
answers `still_working`. A `still_working` answer is kept 5 min after its work ends for pickup by `ask`. Work behind a
reply is bounded at 120 s (`param.ask.wall`). No new primitive: the ask's id rides on `unbrowse_do`.

**On the warm path:** nothing a warm call can feel. An integer compare at each launch, load and own ask, and a warm
call makes none of those. The request count is one compare a request; the byte cut is the existing `REPLY_BUDGET`
pass; the wait is one timer an ask, which a warm call answers long before. The harness checks it by `cost.ms_call` on
the build before and after: `compare` must say `same` or `better`.

**Where:** `app/src/learn/own_asks.rs` (the one reader), `app/src/api/goal.rs` (the ask's budget, `wait_ms`, the early
reply), `app/src/browsers.rs` and the audit's `cdp/launched.rs` (a launch spends one), `app/src/run.rs`
(`REPLY_BUDGET` and `Truncated` become `answered_cut`'s evidence; the call path's request count),
`crates/learn/src/client.rs` (no heal launch inside a call), the settings (`store.rs`), `PRIMITIVES` and
`apischema.rs` (`wait_ms`, `spent`).

**Tests:**
- `an_own_ask_over_its_budget_is_skipped_and_said`
- `a_held_switch_is_a_budget_of_zero`
- `an_ask_that_cannot_answer_within_its_budget_says_budget_spent`
- `a_learn_never_launches_a_second_browser_past_its_budget`
- `a_cut_reply_says_what_it_left_out_and_how_to_ask_for_it`
- `an_ask_answers_before_its_callers_wait_ends_and_finishes_in_its_scope`
- `a_warm_call_sends_only_its_routes_steps_and_one_read_on`
- `an_answer_in_hand_is_never_discarded_for_a_budget`

### 5. An ask may carry a key, and a key is answered once

**Today:** a write that may have reached the site says so (`CallResult::possible_commit`, `retry`: `as_is`,
`check_first`, `never`), and the caller decides. An agent that retries after a lost reply cannot tell its retry from a
new ask.

**Change:** `unbrowse_do` and `unbrowse_call` take an optional `key`. The node keeps each keyed ask's reply, in the
stream of part 3. The same key asked again returns the kept reply, marked `replayed: true`, and sends the site
nothing. For writes this is the property CLAUDE.md names: no write is sent twice. For reads it is cheap idempotence,
and a resumable session for an agent that lost its context.

**Where:** `app/src/api.rs` (`PRIMITIVES`: one optional field, then the manifest and SDKs as AGENTS.md says),
`app/src/run.rs`, `app/src/api/goal.rs`.

**On the warm path:** one lookup of the key in a map before the call; nothing when no key is given.

**Tests:**
- `a_write_asked_twice_with_one_key_is_sent_once`
- `a_keyed_read_asked_again_answers_from_its_kept_reply_and_asks_the_site_nothing`

### 6. A route is replaced only by a stated rule

**Today:** a relearn or a second look can put another route in a route's place (`superseded` in `api/goal.rs`,
`verify_learned`), each by its own conditions in its own code path.

**Change:** one function decides whether a candidate route takes an incumbent's place, and every path asks it. It
says its rule:
- the candidate answers the site's tests (a second value changes the answer, a nonsense value finds nothing, a
  recheck matches, no write sent twice) at least as well as the incumbent did;
- and on more than one sighting.

This is `R5.17`'s shape, the network's promotion rule, applied to the node's own routes, and the testing harness's
`compare` rule (`rule.json`) in small.

**Where:** `app/src/learn.rs` (`verify_learned`, `learn_the_page_again`), `app/src/api/goal.rs` (`superseded`),
`app/src/learn/confirm.rs` (arm B's agreement).

**On the warm path:** nothing: the rule runs only where a learn proposes a replacement.

**Tests:**
- `a_route_takes_anothers_place_only_where_it_passes_the_sites_tests_as_well`
- `one_sighting_never_replaces_a_route`

## What the testing harness gains, and how the change is checked

Each part lets the harness drop an inference:
- part 1: its regular expressions;
- part 2: its own browser sweep, which stays only as a second check;
- part 3: settling by quiet files, and the unread `cost.own_asks`;
- part 4: its own budget polling, which stays as the outer cap;
- part 5: its keyed steps for writes.

Each part is checked through the harness by its own rule (`rule.json`): the matrix and the public goals, arm A on the
build before the part and on the build with it. `compare` must say `better` or `same`, with no regression on any
case, no new x-ray break, and `cost.browsers_left` 0. Part 1 is checked first offline, by the agreement test over
every kept run log, then live once the owner allows browser-heavy runs.

## Order, branch and size

1. **Part 1**, outcomes. The largest change to the API, and the one everything else names. Engine work: about
   `goal.rs`, `learn.rs` (`Unlearned`), `answer.rs`, `trace.rs`, plus the manifest and the SDKs.
2. **Part 3**, the stream. Additive; it touches the writers of the three existing records.
3. **Part 2**, scopes. On the resource audit's commits, after its first pass; with its worker, not beside it.
4. **Part 4**, budgets. Small once parts 2 and 3 exist: a launch, a page load and an own ask are already events.
5. **Part 5**, keys. Small, independent.
6. **Part 6**, the replacement rule. Small, but it changes which route stands, so it is A/B'd alone.

**Branch:** engine work goes on its own stacked branch, cut from `feat/xray-integration-2026-11-14` once the
resource audit's first pass is in: `feat/node-harness-<date>`. This harness branch merges it, never the other way.
None of it touches the learner's defaults, and none names a site.

## Part 1, the commits

The audit worker builds part 1, as nine commits (`RECONCILED.md`, "Commits, in order"). Each commit that adds a reply
field regenerates `agent-api.json` and the SDKs in the same commit: the manifest test fails otherwise, so this plan's
separate manifest commit is a step of each.

1. `Outcome`, `outcome_of`, `outcome_from` and `next`, set in one place per tool; the MCP envelope keeps them on errors.
2. The split of `Hands` into `Door`, `SignIn` and `Check`.
3. `answered_empty`.
4. A browse step says where it landed.
5. A declined browser said as declined; whether `ask_owner` can run is known before it is called.
6. The ask id on every reply, and `asks.jsonl` (`started`, `reply`, `behind`, `ended`).
7. Answer before the caller's wait: `wait_ms` (45 s default), `still_working` with `ask`, pickup by `ask`,
   `PROFILE_WAIT` 30 s, work behind a reply bounded at 120 s, the stop reaching every walk.
8. Progress over a stream, when the call gives `_meta.progressToken`.
9. The default fields (~6 KB), then the 32 KB ceiling as `answered_cut`.
10. **The harness's, on this branch:** `outcome.from_do` reads `reply.outcome`, `outcome_from`, `next`, `ask` and
    `spent`, error replies included. The old reader stays beside it until a test over every kept run log shows the
    two agree (folding `refused`, `gone` and `not_allowed` where an old reading was one `refused`); then it goes. The
    harness's names already match the 19 (`test-banks/harness/outcome.py`, `OUTCOMES`; old names read through
    `OLD_NAMES`).
    *Done (15 November):* `from_do` reads the node's word and carries `outcome_from`, `next`, `ask` and `spent`; the
    old reader is `from_do_text`, and each step's line carries its reading beside (`text_reading`, `text_gap`,
    `agrees`). The folds are `FOLDS` and `GAP_FOLDS`. `python3 outcome.py agree` reads both over every kept run
    (`test_the_two_readers_agree_over_every_kept_run_log`). On the six runs kept then it compared none: their eight
    bank steps ran on binaries from before the node said `outcome`, and their replies were pruned. The old reader
    goes once a run on this node has compared steps and none disagree.

Then parts 2 (scopes, on the stop flag and `cdp::launched`), the rest of 3, 4's enforcement (after the A/B), 5 and 6,
on `feat/node-harness-<date>`.

## Graph nodes to add (drafts, all `proposed`)

Written on `unbrowse-graph` branch `design/node-as-harness-2026-11-14` (8c0a8eb, local, not pushed): the six rules
below in `nodes/calling/`, and four `open` params (`param.ask.browser_launches`, `param.ask.page_loads`,
`param.ask.own_asks`, `param.ask.wall`, answered by Lewis). `graph.py check` passes; the review is recorded and
`INDEX.md` rewritten.

- `client.ask-outcome`: every reply to an agent names one outcome from a closed set, decided by the client's own
  readers (`R3.17`'s check, given to the agent).
- `client.ask-scope`: no browser the client opens outlives the ask it was opened for.
- `client.ask-log`: each ask keeps one append-only stream of its steps, and every request the client sends names the
  ask it served. Names and shapes only.
- `client.ask-budget`: the client holds each ask to a budget of browser launches, page loads, own asks and time, and
  says what a budget refused. With `param.ask.browser_launches`, `param.ask.page_loads`, `param.ask.own_asks` and
  `param.ask.wall`, each `open` until the owner sets it.
- `client.ask-key`: an ask may carry a key; the client answers a key once and sends a write once.
- `client.route-replace`: a route is replaced by a stated rule, never on one sighting (`R5.17`'s shape, locally).

## For Lewis to decide

- **Whether the budgets' values are his to set as `param` nodes**, and their first values. Default: until he sets them
  after the A/B, they are counted and not enforced, so today's behaviour stands.
- **Whether `budget_spent`, `still_working` and `challenge` are outcomes an agent sees.** They tell the agent the node
  stopped short, and why. Default: yes; a reply that never comes is worse.
- **Whether keyed asks are in `PRIMITIVES` for every agent, or for the owner's agents first.** Default: every agent.
- **The numbers, as reconciled with the audit** (`RECONCILED.md`, "The numbers"):
  - caller's wait when none is stated: 45 s;
  - `PROFILE_WAIT`: 30 s;
  - reply bytes: 32 KB a hard ceiling (`answered_cut`) and ~6 KB a default of fields (not a cut);
  - work behind a reply: 120 s;
  - a `still_working` result kept 5 min for pickup;
  - launch, page-load and own-ask budgets counted, not enforced, until the A/B.
  Each is the owner's to change.
- **Whether a heal launches inside a warm call or only behind it.** Default: behind it (REBUILD §7).
- **The graph branch `design/node-as-harness-2026-11-14` is not opened as a PR:** its rules need the owner's words.
