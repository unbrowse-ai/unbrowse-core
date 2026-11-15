# Plan: the user goals as a check on a release candidate

A plan, not built. Written 14 November 2026. Nothing here runs yet.

## What it is for

Before a `release/X.Y` branch is merged into `main`, the goals in `goals.json` are run against the release
candidate's own programs, and Lewis reads what an agent tripped on before he ships.

## Decided (Lewis, 14 November 2026)

1. **The check waits for his yes; it never fails a release on its own.** Live sites change by themselves, so a goal
   that fails is a reading to look at, not a verdict. The check's status on the release commit stays pending until
   he approves on Telegram, then turns green.
2. **`run_bank.py` stays in the nightly CI as a smoke test** (`.github/workflows/bank.yml`) and stops feeding the
   ledger. Readings for the ledger come from agent-driven runs.
3. **This branch is not pushed or opened as a pull request by itself.** Its commits reach the stack through
   `feat/agent-harness-2026-11-14`, which also holds the queue, the run log and the ledger this plan runs on.

## Where it runs: the deck, pulled, never pushed to

The runs need the test identity (`UG_IDENTITY`: the scratch node's root key and its vault), which signs in to the
test accounts and the test inbox. It holds no login of a person's, but it should still stay on a machine Lewis owns,
not in a hosted runner's secrets.

- **The deck pulls.** A daemon hub routine on the deck looks every few minutes for a new release candidate: a
  finished run of the Release workflow for a `release/*` head whose commit has no `user-goals` status. That starts a
  hub programme. GitHub is never given a way in: no ssh key or Tailscale
  key in its secrets.
- **It tests what ships.** `release.yml` already builds every `release/X.Y` commit CI passes and publishes it as
  `X.Y.P-rc.N` on npm's `next` tag, with the run's `programs-linux-x64` artifact. The deck fetches that candidate
  (the npm package, or `gh run download`) and runs those programs. It does not build: the deck cannot build this
  workspace, and a rebuild is not the release candidate.
- **One goal a step.** The programme runs the harness queue one goal at a time, each on a fresh scratch node, the
  register goal of a site before its signed-in goals. The hub's own budget and time limits cap the run, and it
  pauses at the Claude usage limit and carries on after.
- **The last step is Lewis.** A step with `gate: approve` sends him the findings on Telegram and waits. His yes sets
  the commit status to success; no answer leaves it pending.
- **What is posted.** A `user-goals` commit status on the release head, and one comment on the pull request into
  `main`, rewritten by each run: each goal's `OUTCOME:` line and the findings, scrubbed of keys as `bank.yml`
  scrubs its report.

## In the way, in the order to clear them

| # | Blocker | As found on 14 November | What clears it |
|---|---|---|---|
| 1 | ~~The deck's disk~~ | Done, 15 November: 9.9 GB free became 32 GB, by removing only Rust build output, eight download and build caches, and the `node_modules` folders an install brings back, none belonging to a project with a job running in it | Nothing. Most of `~/.cache` was left: it holds virtual environments, engines and browsers that jobs on the deck use |
| 2 | ~~`scratch-node.sh` takes only a debug build~~ | Done: `RELEASE_BUILD=1` lets a release build through on Linux only, with its root key in a file in its own folder; macOS stays refused. Checked on the deck and by tests | Not yet run with a real release node: the first candidate will show whether it starts |
| 3 | ~~A release candidate's Linux programs~~ | Not a blocker: my first reading was wrong. `release.yml` builds and publishes every `release/*` commit CI passes | Nothing to build. Which of the two the deck fetches (npm `next` or the run's artifact) is chosen when the routine is written |
| 4 | No browser on the deck | No Chrome or Chromium installed | The node fetches its own (`fetch_browser`); check it does so on SteamOS |
| 5 | Node 25 or later on the deck | The deck has Node 24; the page sandbox needs 25 | Install it beside 24 and name it in `SIGNING_PROGRAM` |
| 6 | The test identity on the deck | It lives on the laptop, in `~/.unbrowse-user-goals/identity`, made by a debug build, whose key file is `devnet/root.key`; a release build reads `root.key` | Copy it once over ssh, the key under the release build's name; from then the deck's copy is the one that grows. Unchecked: that a release build opens a vault a debug build sealed |
| 7 | No `release/*` branch yet | None on origin | The first release cut |
| 8 | Only Linux is tested | The deck never runs the Mac build | Said in every report. A Mac run stays a hand run on the laptop until a Mac runner Lewis owns exists |
| 9 | A sign-up cannot finish yet | The challenge picture and the vault's two safeguards (worklist, 14 November) | Engine fixes, queued elsewhere |

## Cost and pace

One read goal cost $0.43 and three minutes for the user agent; a sign-up that fought a human check cost $2.68 and
five minutes. Thirteen goals a candidate is in the order of $10 to $30 and an hour or two, once per release
candidate commit, never per push. `bank.yml`'s header records why: a day of pushes once spent the week's allowance.

## Not decided

- Whether a candidate re-runs every goal or only the goals of sites whose routes or tool texts changed.
- What a regression is: a goal that was `OUTCOME: done` on the last shipped release and is not now. Whether that
  alone holds the approval message back for a second run before it reaches Lewis.
