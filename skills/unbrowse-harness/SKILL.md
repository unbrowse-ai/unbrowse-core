---
name: unbrowse-harness
description: Improve Unbrowse by the harness's loop. Pick goals, run them through the scoped harness, read the typed outcomes and the x-ray diff, have a reviewer propose ONE general change, re-run the affected goals, compare under the stated rule, and keep or drop the change. Use when asked to "run the harness", "A/B the arms", "is this change better", "re-run the affected goals", "check a release candidate", or to pick up a run another session left (`~/.unbrowse-harness/runs/<id>`). For engine work in the unbrowse-core repo.
---

# unbrowse-harness

The harness is files and commands in `test-banks/harness/` (its README says every command and field). You are its
conductor: it has no loop of its own. Each command does one thing and prints JSON lines; you read them and decide the
next. Never grep a log to learn an outcome: the line says it.

```sh
H=test-banks/harness/harness
```

## The loop

1. **Say what "better" means before anything runs.** It is `test-banks/harness/rule.json`. If this change needs
   another rule, change `rule.json` first and commit it, then make both runs under it (compare refuses two runs made
   under different rules). Write the candidate and what it should move into the run's log: `$H decide <run> "..."`.
2. **Pick the goals.** For a candidate engine change, `$H affected <base>..<candidate> --run <the last full run>`
   lists the goals worth running live, and why: the hole kinds the changed functions write or branch on, a route's
   call or the pick reached by the change, the matrix runner, the tools' text. Run the rest recorded
   (`--mode recorded`). A full live run of every case stays the rule before a merge.
3. **Make the baseline and the candidate runs.** Same cases, one run per arm or per build:
   `$H new --arm A --cases <sel> --node .. --browser .. --tests .. --lab .. --signing <node 25+>`, then the same with
   the candidate (`--arm B`, or the candidate's binaries). `new` pins the binaries and records the commit each was
   built from: check `head_at_build` is what you meant to test.
4. **Run them.** `$H resume <run>` runs the steps in order, one at a time, each in its own scope. Run it in a terminal
   pane with notify-on-exit (`agentgrid heavy --` in front where the machine is shared), never a background shell
   job. One scratch node at a time on this machine: the harness holds a lock. Live drives few and short; prefer
   recorded.
5. **Read each outcome line.** `outcome` is closed (README table). For a bank page, open the step's `reply.json` and
   read the data: the names, the prices, the dates. Say what you read with `$H judge <run> <key> right|wrong --why`.
   A count of bytes or `ok: true` is not a reading. A line with `gap` is a place the engine does not say enough
   (`gaps.md`): do not decide it for the engine.
6. **Read the x-ray.** Each step's `xray` and `new_breaks`, and the `xray.diff` events in `events.jsonl`. For more,
   `UB_DIR=<run>/steps/<key>/after scripts/xray/xray.sh state`, or `xray.sh diff <step A>/after <step B>/after`. Read
   the engine functions it lists before naming a cause.
7. **Review.** A reviewer, a fresh agent that is given the run folder and not your conclusion, reads `events.jsonl`,
   the step folders (replies, the user goals' `transcript.md` and `review.md`) and the x-ray, and proposes **one**
   change of one of three kinds:
   - a tool's description (`PRIMITIVES` in `unbrowse-node/app/src/api.rs`, then the manifest as AGENTS.md says);
   - a skill's text;
   - an engine rule, stated as a property of the walk with no site's name in it ("a call that sends the walked page's
     own address is reporting the page"), with the test name it needs.
   One change a round, so the compare can say what it did.
8. **Make it, re-run the affected goals, compare.** `$H affected` for the change's own diff, the affected goals live,
   then `$H compare <baseline> <candidate>`. The verdict is one of `better`, `same`, `mixed`, `worse`, `blocked`,
   `incomparable`.
9. **Keep or drop, by the rule.** `better`: keep. `same`: keep only if the change is the simpler. `mixed`: not
   better; say which score matters and why, and make that the next round's rule, not this one's. `worse`: drop.
   `blocked`: drop, unless every `recheck` key, run again in a fresh run, comes back right (a site's door moves
   between two asks). Then `incomparable` means the runs were not the same experiment: make them again. Write the
   decision: `$H decide <run> "kept|dropped: <change>, <verdict>, <why>"`.

## Picking up a run

A run is its folder: `$H status <run>` says what is done, what is next, what was interrupted and what waits (a sign-in
`after` its sign-up, a `hold`). `$H resume <run>` goes on from the first unfinished step. A finished step run again
is a no-op that prints its recorded line. A run killed with KILL is reaped by the next command: its Chrome is stopped
and its folder removed (`scope.reaped` in the log).

## Its disk

The harness holds `~/.unbrowse-harness/` under `HARNESS_CAP_MB` by itself (`new` and `resume` prune oldest first). Mark
a baseline a later run will be compared against with `$H keep <run> --why ...`; never delete a run by hand.

## A release candidate

Re-run what `affected` lists against the last shipped release's run, the rest recorded, and a full run before the
merge into `main`. A regression is a case right on the shipped release's run and not on the candidate's, rechecked
once. The verdict is a reading for Lewis: the check waits for his yes and never fails a release on its own
(`test-banks/user-goals/RELEASE-CHECK.md`). `run_bank.py` stays a nightly smoke test and feeds no ledger.

## Never

- **Edit a kept route, a fixture, a recorded walk or an expected value** (`cases.json`'s `expect`, `learned.json`,
  `matrix.json`, `baseline.json`, a corpus case) so that a run passes. If one looks wrong, read its git history, say
  so with the evidence, and leave it.
- **Fix a route by hand**, or call a tool that changes one route on one node (`unbrowse_judge` with links or fields)
  to make a case pass. Change the engine so every learn does it; the proof is a fresh learn where only the ask was
  typed, then a site that did not expose the gap.
- **Add a site's name to the engine**, the learner or the transport, or a list of names to grow. Site names belong in
  tests, as fixtures named for the property they check.
- **Flip the learner's default** (`UNBROWSE_LEARN_BY_EXAMPLE`, `UNBROWSE_CONFIRM_BY_USE`, the `UNBROWSE_NO_*`
  switches, `SECOND_WALK`): an arm is a run's field, not a new default. The owner flips defaults.
- **Run a held goal** (`hold` in `cases.json`: sign-ups on sites the owner has not cleared), or point a run at the
  owner's node (port 7788) or keys.
- **Print a cookie, a token, a password or a session value.** Shapes only. The run folder is outside the repository
  because routes and transcripts name sites; never copy it in.
- **Call a step's outcome by hand.** If the line's outcome is wrong, the reader in `outcome.py` is wrong: fix the
  reader with a test, from the engine's own words, or name the gap in `gaps.md`.
