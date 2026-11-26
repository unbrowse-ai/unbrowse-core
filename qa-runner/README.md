# QA runner (UNB-300)

Judges any commit's node with one fixed runner and one fixed task list, so an old commit is judged exactly as a new
one. The runner (this folder, plus `test-banks/gate/run_gate.py`'s client and judge, and the pinned CLI) comes from its
own checkout; only the node, its browser program, its `unb mcp` and its own `scratch-node.sh` come from the commit
under test.

## Run it

CI runs `qa-runner.yml` on Blacksmith `blacksmith-8vcpu-ubuntu-2404`. With ChatGPT subscription authentication,
dispatch from staging and use a commit already in staging's history. The node and model sessions share a runner.

- With legacy model authentication, before this file is on staging, push a branch named
  `qa-runner/<commit or branch>` made from a commit that carries the runner. One branch per commit; they run side by
  side.

  ```sh
  git push origin <runner-commit>:refs/heads/qa-runner/<full-sha-under-test>
  gh run list --workflow qa-runner.yml --branch qa-runner/<full-sha-under-test>
  ```
- Once on staging: `gh workflow run qa-runner.yml --ref staging -f ref=<commit or branch> [-f ids=a,b]`.
- From another workflow (`workflow_call`, inputs `ref`, `ids`, `tasks: runner|bank`): the regression bisect
  (`qa-bisect.yml`, started by `regression-watch.yml` when a bank on staging goes red) judges each commit of a range
  this way, a bank task the runner's list lacks read from `test-banks/gate/bank.json`. By hand:
  `gh workflow run qa-bisect.yml -f task=<id> -f good=<sha> -f bad=<sha>`.
- Results: the run's summary (a table per task) and the artifact `qa-runner-<sha>` (`results.jsonl`, `report.md`,
  `summary.json`, each scratch node's own `nN-node.log` for `xray_pick`, the clients' streams `runs/round-*/*.out`). The job is red unless every task is right.

Local (the Deck: heavy, one at a time, never while a game runs):

```sh
SIGNING_PROGRAM=~/.local/node/node-v26.13.1-linux-x64/bin/node \
systemd-run --user --scope -p MemoryMax=7G choom -n 800 -- \
  python3 -I qa-runner/qa_runner.py local --ref <commit|branch> --out /tmp/qr-<sha> [--ids a,b] [--jobs 2] \
  [--bins <folder>/debug]
```

Without `--bins` it exports the commit with `git archive` into `~/.cache/unbrowse-qa-runner/src/<sha>` (no clone, no
worktree), builds a debug node and browser there (dependencies shared across commits under `target/`), and keeps the
binaries in `bin/<sha>/debug`. `--bins` names a folder ending in `/debug` with `unbrowse-node`, `unb`, `agent-browser`
already built from that commit. The local client and judge are the machine's `claude` CLI (Sonnet by default).
`results.jsonl` resumes: a rerun skips tasks already judged, except infra.

The mask rules and whose answer it is are `test-banks/gate/answer_source.py`, the reader the gate bank and the
promotion gate ask too, so the gate lowers a masked answer exactly as the runner does.

## Old commits

- A commit whose `unb` has no `mcp` (before #586, 16 Nov 2026) is reached at the node's own `<node>/mcp` with the agent
  key as a bearer, as its `unbrowse connect` registered it (`has_stdio_mcp`, `qa_runner.py mcp-json`).
- A commit's own `scratch-node.sh` that fails is replaced once by the runner's; one with none gets the runner's with
  `SETTINGS_V=` (a settings file with no format version, which v13.17 reads).
- Replies before 22 Nov carry no `browser`, so a `second_value_browserless` task cannot be right there: unprovable,
  not proven broken.
- To judge only some tasks on a pushed branch (no `ids` input on push), push a runner commit whose `tasks.json` holds
  only those; `.harness/fake-greens/bisect/` (step 2 of UNB-300) has the helpers and every run so far.

## What a result says

| class | means |
|---|---|
| right | the node's tools answered, the judge found the check met, and no rule lowered it |
| wrong | check unmet, the agent failed, timed out or left the task unfinished, or a rule lowered it: `answer_mask` (`{session}` in the answer), `reply_mask` (`{session}` in the node's own answer data, though the agent rebuilt the value), `no_route` (on a task marked `answer_by_route`, every steve:* task: no route answered, only a page to read), `route_mask` (a route's own `site` or `path` is `{session}`), `browser` (on a task marked `second_value_browserless`: fewer than two values answered, the last value needed the browser, or its reply does not say; each page of a `pages` batch is a value, and the node's batch entries do not carry `browser` today) |
| blocked | the agent reported a wall; never right |
| infra | the MCP never connected, no judge verdict, or the answer was not the node's (`off_node`: another tool ran, or no call to the node). `ToolSearch` only loads the node's own tools and is not another tool |
| not_run | no result |

Per task, `summary.json` rows also carry `on_node`, `node_calls`, `other_tools`, `reply_mask`, `by_route`,
`values_answered`, `browser_last`, the gate's own
`outcome`, the judge's words, `expected` (what staging 6443f6129 did per Steve and PR #919) and `as_expected`.
Rules only lower a verdict. Exit 0 only when every task is right (`QA_RUNNER_ALL_RIGHT`), else 3
(`QA_RUNNER_NOT_ALL_RIGHT right=… wrong=… blocked=… infra=… not_run=… unexpected=…`).

## Tasks

`tasks.json`: Steve's 24 Nov 2026 sites (`steve:*`, each naming his message id) and the gate slice copied whole.
Steve's broken sites expect `wrong` (eBay: `wrong` or `blocked`); Open Library, GitHub and amazon.com are controls
that #919 found fixed and expect `right`. `expect` never changes a verdict; it only says whether a run reproduces his
list. Add a task here, not in the commit under test.

## Tests

`python3 -I qa-runner/test_qa_runner.py` (in promotion-gate.yml's harness job).
