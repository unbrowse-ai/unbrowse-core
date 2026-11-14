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

- **The deck pulls.** A daemon hub routine on the deck looks at `release/*` on GitHub every few minutes. A new head
  commit with no `user-goals` status starts a hub programme. GitHub is never given a way in: no ssh key or Tailscale
  key in its secrets.
- **It tests what ships.** The deck downloads the Linux programs CI built for that commit and runs those. It does not
  build: the deck cannot build this workspace, and a rebuild is not the release candidate.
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
| 1 | The deck's disk | 8 GB free on `/home`; the hub's health check reads "down" for it | Lewis chooses what goes; old offload build folders are the likely first candidates |
| 2 | `scratch-node.sh` takes only a debug build | It refuses any `NODE` whose path lacks `/debug/`, because a macOS release build takes the owner's Keychain root key | A Linux release build run with its own `UNBROWSE_HOME` keeps its root key in a file there; allow that case, keep the refusal on macOS, with a test |
| 3 | A release candidate's Linux programs | `release.yml` builds `linux-x64` only for `main` | A job that builds the same programs for a `release/*` head and keeps them as an artifact the deck can fetch |
| 4 | No browser on the deck | No Chrome or Chromium installed | The node fetches its own (`fetch_browser`); check it does so on SteamOS |
| 5 | Node 25 or later on the deck | The deck has Node 24; the page sandbox needs 25 | Install it beside 24 and name it in `SIGNING_PROGRAM` |
| 6 | The test identity on the deck | It lives on the laptop, in `~/.unbrowse-user-goals/identity` | Copy it once over ssh; from then the deck's copy is the one that grows, and the laptop's is a backup |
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
