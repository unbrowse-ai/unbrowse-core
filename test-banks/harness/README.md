# The harness: one command a step, one typed line an outcome, one log a run

A harness driven by an agent (Claude Code, following `skills/unbrowse-harness/SKILL.md`), made of files and commands:
no server, no daemon, no new runtime. Python's standard library and POSIX sh. It grows from the user-goals bank
(`../user-goals/`: goals, a fresh node per goal, an agent with only Unbrowse's tools, a reviewer) and the x-ray
(`scripts/xray/`: the measure of what a learn kept).

```sh
H=test-banks/harness/harness
$H new --arm B --cases matrix:plain,bank:pypi.org --node <unbrowse-node> --browser <agent-browser> \
       --tests <app test binary> --lab <learn test binary> --signing <node 25+>   # prints {"run": "<id>", ...}
$H status <run>                     # done, next, interrupted, waiting (after/hold)
$H step <run> bank:pypi.org/first   # one keyed step: prints its outcome line, exits with its outcome's code
$H resume <run> [--one]             # from the first unfinished step, in plan order; each step prints its line
$H judge <run> <key> right|wrong --why "what I read"   # the agent's reading of an answer
$H decide <run> "kept: ..."         # a decision, into the run's log
$H score <run>                      # the run's score
$H compare <run A> <run B>          # one verdict under rule.json
$H affected <A>..<B> [--run R]      # the goals an engine diff is worth re-running, and why
$H reap                             # closes scopes whose owner was killed (every command does this first)
$H prune [--cap MB] [--dry-run]     # holds runs/ and bin/ under the cap, oldest first (new and resume do it too)
$H prune --run <id> [--whole]       # one run's step folders, or the run itself where nothing still names it
$H prune-bins [--dry-run]           # the pins no run with a step left names, whatever the cap
$H keep <run> --why "..."           # a run never pruned (a baseline a later run is compared against)
$H hold -- <command>                # runs another heavy command holding the machine's lock (a matrix A/B)
$H void <run> --from T --to T --why "..."   # a window whose timings are void (an overloaded machine)
```

Binaries default to `HARNESS_NODE`, `HARNESS_BROWSER`, `HARNESS_TESTS`, `HARNESS_LAB` (else the checkout's own debug
builds). `new` hard-links each into `~/.unbrowse-harness/bin/` (no disk spent; a rebuild in its tree does not change
it mid-run) and records its hash and the commit its tree stood at when it was built (`head_at_build`, read from the
tree's reflog, and `next_commit_within_10min`: a build is often made just before the commit of the same tree). A
pin costs disk only once its tree's build replaced the original; `prune-bins` removes the pins no run names.

## The outcome line (`outcome.py`)

Every step prints exactly one JSON line. `outcome` is one of a closed set, and the exit code says which:

| outcome | exit | from |
|---|---|---|
| **the node's 19** (the audit's item 8, reconciled: `~/.unbrowse-xray/audit/patches/item8/RECONCILED.md`) | | until the node writes `outcome` (the audit's commits 1 to 9), read from its words; then from `reply.outcome` (commit 10, the harness's) |
| `answered` | 0 | the call answered and the answer holds something (a matrix row: the fixture site's `pass`; recorded: every walk's answer reached) |
| `answered_empty` | 10 | ok, and the answer holds nothing (what a nonsense value should get) |
| `answered_cut` | 22 | answered, part left out: the reply says what and how to ask for it |
| `still_working` | 23 | the node replied before the caller's wait ended; collected by `ask` |
| `needs_hands` | 24 | "loading the page sends no call that answers the goal: it needs clicks or typing"; and an unread `Hands` (`outcome_from: unread`, gap G3) |
| `needs_person` | 13 | a sign-in only the owner can give (not yet told apart in the node's words: G3) |
| `challenge` | 25 | a check for a person stood in the way (G2, G3) |
| `refused` | 12 | the site's door (`met the site's door`) |
| `gone` | 26 | the page isn't there (HTTP 502, `Unlearned::Gone`) |
| `not_allowed` | 27 | an address the node won't walk (HTTP 400, `Unlearned::Unwalkable`; the 400s on arguments look the same today: G1) |
| `no_route` | 14 | nothing kept does it and nothing was learned (recorded: the lab wrote no route) |
| `call_failed` | 15 | a route was kept and its call failed for a reason the node named; a request that timed out is one (G2) |
| `browser_declined`, `browser_missing`, `owner_unavailable`, `paused`, `bad_request`, `stopped` | 28, 29, 31, 32, 33, 34 | the node's own, read once it writes them |
| `budget_spent` | 18 | a cap stopped it: the node's, or the harness's (the case's calls, wall time or model cost; the step was stopped) |
| **the harness's own** | | about the run, not the reply |
| `answered_wrong` | 11 | a property says it is not the answer: a later value answered as the first did; the matrix site's "says nothing of"; a route that takes no value; the reviewer's "said wrong" or "said done" |
| `not_done` | 35 | the reviewer's reading of a user goal: not done, and the agent said so |
| `node_failed` | 17 | the node or the binary did not start or died |
| `no_recording` | 19 | recorded mode, and no kept walk stands in: a recorded miss, never a guess |
| `machine_busy` | 21 | the step did not start: the load average is over the cores (`HARNESS_MAX_LOAD`), the machine's lock is held, or another run drives browsers (a matrix test binary, a lab corpus test). Nothing was opened; the step stays unfinished and `resume` stops there |
| `untold` | 20 | the node's words do not say which; `gap` names the entry in `gaps.md` |

The node says no `timed_out`: "The operation timed out." is an MCP client's own text. Names the harness wrote
before the reconciliation are read as the reconciled set reads them (`outcome.OLD_NAMES`: `no_route_kept` is
`needs_hands`, `timed_out` is `call_failed`).

An interrupted step has no outcome: it prints `{"interrupted": "SIGTERM", "scope": {...}}`, exits 30, and stays
unfinished. Every line also carries `cost`: the resource audit's budget fields (`cost.browsers_left`, `cost.browser_launches`,
`cost.page_loads`, `cost.own_asks`, `cost.site_requests_per_call`, `cost.ms_first_reply`, `cost.ms_call`,
`cost.reply_bytes`, and the floors, `cost.tools_bytes` and RSS), with `cost_unread` naming each one the harness could
not read and why; their budgets are in `rule.json` (`budgets`), and the score counts the steps over each. Beside
`outcome` the line carries its evidence: `key`, `case`, `value`, `arm`, `mode`, `route`, `how`,
`ms` (the step), `reply_ms` (to the node's reply), `rung`, `ceiling`, `browser` (the reply's) and `browser_ran` (any
call of the step), `calls`, `page_loads`, `site_requests`, `browser_requests`, `model_requests`, `usd`, `answer` (a
fingerprint of the data, never the data), `xray` (routes, breaks, risks, notes, flags of the home the step left),
`new_breaks` (its `xray.sh diff` from the home before), `scope_left` (processes the scope left: 0), `log` (the step's
folder). The answer itself is in the step's folder (`reply.json`), to be read.

## The scope (`scoped.py`)

Each step runs in a scope: a fresh folder `/tmp/uh-XXXXXX` (short: the browser's socket path holds it), a port the
OS picks (never 7788, and never the x-ray loop's, the user goals' or the bank's defaults), the arm's switches. When
the step ends, by its outcome, an error, a signal (TERM, INT, HUP) or its budget, the scope stops the node and the
whole tree under it, then every process whose command line names the folder (a Chrome that outlived its parent), and
removes the folder; `scope.stopped` records how many it stopped, how many it had to KILL, and how many were left. `scope.stopped` also counts the browsers whose profile
(`--user-data-dir`) is inside the folder, before the sweep and after it (`browsers_before`, `browsers_left`): the
node's own, a walk's, and the background tries' under `tmp/unbrowse-node-tries/*/profile`, which outlive the node
that started them unless something stops them. A KILL cannot be caught: each scope keeps a lease (`~/.unbrowse-harness/leases/`) naming its owner's pid and the machine's boot time, and
every command first reaps the scopes whose owner is gone or ran before the machine last started (`scope.reaped`: a pid
is reused after a restart, so a lease of another boot is dead whatever its pid says). The lock is an `flock`: the
kernel lets it go when its holder dies or the machine restarts; `reap` clears a dead holder's note.

## Its own disk (`prune.py`)

`~/.unbrowse-harness/` (runs and pinned binaries) is held under `HARNESS_CAP_MB` (default 2048). `new` and the end of
`resume` prune to the cap by themselves, oldest first: first a pin no run with a step left names, then the step
folders of a finished run, never of a run with a step left, one marked `keep`, or the newest run. Pruning a run keeps
its `run.json` and `events.jsonl` (`status`, `score` and `compare` read only those) and writes its score into the log
first (`run.pruned`). A run is deleted whole only when asked, and never while a resume, a keep or a compare names it.
Disk is counted by blocks, each file once; a pin that shares its file with a build output frees nothing, and says so.

## The machine

A browser-heavy step (any live step, and a recorded bank step, which runs the lab's corpus test) first asks whether
the machine can take it: the load average under `HARNESS_MAX_LOAD` (default the number of cores), the lock free, and
no other run driving browsers. If not, the step prints `machine_busy` and starts nothing. The matrix and lab binaries
run under `agentgrid heavy --` where the machine has it (one heavy job a slot, machine-wide; `HARNESS_NO_HEAVY=1`
leaves it out). Every outcome line carries `load` and `t_start`/`t_end`; `harness void` marks a window's timings
void, and `score` and `compare` then leave those steps' times out (`timing_void`), while their outcomes and counts
stand. `test_harness.py` kills a step mid-way both
ways and checks that nothing is left.

A bank page's four values run as four steps, each on its own node, started on the home the step before left (its
routes, jars and logs; never a browser profile, which holds a session and is large: gaps.md G6). After the reply the
node is left to settle (its own asks behind the reply, a second look or a confirming browse, are the learn's cost),
then stopped.

## Live or recorded (`--mode`)

- **live**: a bank page through a scratch node (`../popular-sites/scratch-node.sh`) asked `/v1/do`; a matrix row
  through the app's test binary (`primitives::one_row::the_matrix_through_the_learner_the_switch_names`, one row,
  `MATRIX_ROWS`), whose site is the loopback fixture; a user goal through `../user-goals/run-goal.sh`.
- **recorded**: a bank page through the learn crate's test binary
  (`lab::corpus::a_route_the_learner_writes_from_two_walks_is_called_against_each_walks_recording`) over a corpus
  made of that site's kept walks (`UNBROWSE_CORPUS`, else every folder of `~/.unbrowse-corpus`): the route the
  learner writes from the walks, called against each walk's recording through the engine's own `Recorded` site. One
  step a case. A site with fewer than two walks, a matrix row or a user goal is `no_recording`.

## The run (`run.py`)

`~/.unbrowse-harness/runs/<id>/`: `run.json` (written once: arm, mode, plan, binaries, the rule and the cases as they
were), `events.jsonl` (append-only), `steps/<key>/` (the home a step left, its log, its reply, its table or
transcript). Keys are stable: `matrix:<row>/row`, `bank:<site>/{first,second,nonsense,third}`, `user:<goal>/goal`,
`<case>/recorded`. A finished step run again prints its recorded line with `"recorded": true` and asks nothing.
`resume` runs the first unfinished step whose `after` steps answered, then the next. A signed-in user goal comes
`after` the register goal its login comes from (goals.json `after`); a step after one that did not answer waits and
says why. Goals the owner has not cleared (the sign-ups on news.ycombinator.com and openlibrary.org) are `hold`:
never run. Events: `run.created`, `step.started`, `step.outcome` (with the line), `step.interrupted`, `step.error`,
`step.judged`, `xray.diff`, `scope.started`, `scope.stopped`, `scope.reaped`, `decision`. A new session reads the
folder and goes on.

## Cases, score and the rule (`cases.json`, `rule.json`, `score.py`)

`cases.json` is written by `cases.py --write` from the matrix (`matrix.json`), the bank's public search pages
(`search-cases.json`) and the user goals (`goals.json`); `test_cases` fails when it drifts. Each case has its values
(first, second, nonsense, third), what shows it is right, the outcomes it expects for each value, its ceiling, and
its budget (`calls`, `wall_s`, `usd` per step). `rule.json` holds the score and the rule for "better"; a run carries
its copy from the moment it was made, and `compare` refuses two runs made under different rules. Verdicts and exit
codes: `better` 0, `same` 0, `mixed` 3, `worse` 4, `blocked` 5, `incomparable` 6. A regression on any case blocks;
a live case's regression is listed under `recheck`, to be run again before it is called one.

The arms are a run's first-class field (`arms.json`): `base` (the classifier), `A` (by example, with the node's own
asks) and `B` (none of them, a route of one sighting confirmed by use: `ARM_B`, `UNBROWSE_CONFIRM_BY_USE`,
`UNBROWSE_NO_*`). An A/B is two runs of the same cases, one an arm, then `compare`.

## A release candidate (the user goals' open questions)

- **Every goal, or only the affected?** A candidate re-runs the goals `affected` lists for the diff from the last
  shipped release, and replays the rest recorded. A full run of every goal stays the rule before a merge into `main`.
- **What is a regression?** `rule.json`: a case right on the baseline run (the last shipped release's) and not on the
  candidate's. A live case's regression is rechecked once before it is called one. As decided (RELEASE-CHECK.md),
  the verdict is a reading for the owner: the check waits for his yes and never fails a release on its own.
- `run_bank.py` stays in nightly CI as a smoke test and feeds no ledger: the harness does not read it.

## Its tests

```sh
python3 -I -m unittest discover -s test-banks/harness -p 'test_*.py' -v
```

They run on a stand-in node (`testdata/fake-node.py`) that asks no site: the outcomes from the engine's own words,
a step killed with TERM and with KILL leaving nothing, a resume from the interrupted step with the home carried over,
a finished step as a no-op, a budget, `after` and `hold`, the rule's verdicts, the cases against their sources, and
that no site's name is in the harness's code.
