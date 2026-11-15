# User goals: an agent uses Unbrowse as a person's agent would, and a second one reads what it tripped on

The popular-sites bank asks whether a route answers. This asks whether an agent that has only Unbrowse's tools, and
a thing a person wants, gets it done, and what in the tools, the replies or the engine made that harder than it
should be.

```
sh test-banks/user-goals/run-goal.sh <goal id> [out folder]
```

One run is one goal on one fresh scratch node (`../popular-sites/scratch-node.sh`: off the peer network, sharing
off, reports off, never the owner's node or keys):

1. **The user agent**: a headless Claude Code with the node's MCP server and nothing else. No shell, no files, no
   web of its own, none of this repository's instructions, no word that it is a test. It is told `ask` from
   `goals.json`, word for word.
2. **The record**: every line it sent and read, with the time each arrived (`transcript.jsonl`; `transcript.md` is
   the same made readable), and the node's log.
3. **The reader**: a second agent with `reviewer.md` as its brief. It reads the record against the goal's `done` and
   `may`, which the user agent never saw, and writes `review.md`: an `OUTCOME:` line, what happened, findings stated
   as properties of Unbrowse with the site as evidence, and the numbers.

A review is a reading. Check what it calls wrong against the record before naming a cause, and fix what it finds in
the engine or the tool's description for every site, never for the one in the run (the root `CLAUDE.md`).

One goal at a time. `run-goal.sh` holds no loop over goals and nothing here scores an answer: a queue runs it once
per goal (`AGENTS.md`, "Testing against sites").

`../popular-sites/run_bank.py` stays in the nightly CI as a smoke test and no longer feeds the ledger: readings for
the ledger come from runs like these (Lewis, 14 November 2026). `RELEASE-CHECK.md` is the plan for running the goals
against a release candidate; that check waits for his yes and never fails a release on its own.

## Accounts

Goals that need an account use ones the agent makes itself, at the test inbox's address (`ug-<site>@…`): test
accounts only, never a person's, and only on sandboxes and sites built for test accounts, never on a live service
(Lewis, 15 November 2026). A signed-in goal names the register goal its login comes from (`after`). A `register` goal has the agent sign up with a login
the vault makes (`vault:new:<site>:<account>`: the password is derived from the node's root key and never stored);
the `signed-in` goals of that site then sign in with it. No password of the owner's is ever given to a test node.

So that a login made on one run still signs in on the next, the scratch node's root key and its vault's index are
kept between runs in `UG_IDENTITY` (default `~/.unbrowse-user-goals/identity`, never inside a repository). Routes,
sessions and the browser profile are not kept: each run learns the site and signs in again, as a new install would.

## What it needs

- A debug build of the node and of the browser program (`NODE`, `BROWSER_PROGRAM`, or scratch-node.sh's defaults).
- Node 25 or later for the page sandbox (`SIGNING_PROGRAM` where `node` on the path is older).
- `claude` signed in. The user agent's part of one read goal cost $0.43 and took three minutes on
  14 November 2026; the reader's part was not measured.

## Files

| File | What it is |
|---|---|
| `goals.json` | The goals: `ask` (all the agent is told), `done` and `may` (the reader's), `kind`, `site` |
| `run-goal.sh` | One run |
| `goal.py`, `stamp.py`, `transcript.py` | Write a goal's texts; stamp each line of the record with its time; print the record. None judges |
| `reviewer.md` | The reader's brief |
| `inbox/` | The test inbox Worker |
| `RELEASE-CHECK.md` | The plan for the release-candidate check, not built |

## The test inbox

`inbox/` is a small Cloudflare Worker at `inbox.unbrowse.si`: mail sent to `ug-<site>@unbrowse.si` is kept for a
week and shown on a plain page behind one password; mail to any other address is refused. The password was made at
set-up, set as the Worker's secret `INBOX_PASSWORD` and added to the test identity's vault as
`vault:inbox.unbrowse.si:tester`, and written nowhere else. An agent reads a confirmation message by signing in to
that page through Unbrowse, as it would any site, so no person's mailbox is ever given to a test node.

Deploy with `npx wrangler deploy` in `inbox/`. Mail reaches it through the zone's Email Routing catch-all rule, whose
action is this Worker.
