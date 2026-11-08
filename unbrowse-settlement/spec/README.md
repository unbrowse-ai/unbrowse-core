# The settlement spec, in Quint

An executable spec of the settlement contracts' money lifecycle and of the node that drives them, in
[Quint](https://github.com/informalsystems/quint) (`@informalsystems/quint` 0.33.1). Each of ten recent fixes is a named
invariant. Each fix can be undone by a constant, and undoing it lets the simulator find the bug again. A Foundry test
replays traces of the model against the real contracts and holds them to the same state, step by step.

- [Why the node is in it](#why-the-node-is-in-it)
- [Files](#files)
- [What is modelled](#what-is-modelled)
- [The invariants and the fixes they stand for](#the-invariants-and-the-fixes-they-stand-for)
- [How to run it](#how-to-run-it)
- [Results](#results)
- [A finding: a withdrawal that outruns its version](#a-finding-a-withdrawal-that-outruns-its-version)
- [The bridge to the contracts](#the-bridge-to-the-contracts)
- [Apalache](#apalache)
- [Gaps](#gaps)

## Why the node is in it

None of the ten fixes touched a `.sol` file. Each was a change to the node (`unbrowse-node/app`, the UI, the window) in
how it calls the contracts, keeps its records, or tells its owner what happened. What broke each time was a property of
the pair, contract and node, under an action ordering nobody had tried: a restart between two writes, a payer moved in
the middle of an epoch, a poster that went away. A spec of the contracts alone would hold all ten invariants trivially.
So the model has the contracts' state machine, and around it the node state each fix is about: records on disk, records
in memory, and what the node says.

## Files

| File | What |
|---|---|
| [`settlement.qnt`](settlement.qnt) | module `settlement`: deposits, withdrawals, claims and their split, vesting and cash-out, entries, fees and roots on the chain; the node's payers by epoch, paid calls, the server's notes and refusals, top-up, repricing, listing, delisting and mending. Variant modules at the end: `current`, `replayable`, one `pre_*` per fix, `mutant_withdraw_delay_within_window`. The `witness_never_*` vals are the reachability witnesses |
| [`stakes.qnt`](stakes.qnt) | a node staking on a route by use: the mempool, receipts that time out, the in-flight record and the stake book, restarts between writes. `stakes_current`, `stakes_pre_*` |
| [`court.qnt`](court.qnt) | a fraud case from the reporter's side: commit, reveal window, the vote, frozen backers, decide, close. `court_current`, `court_pre_no_owner` |
| [`withdrawals.qnt`](withdrawals.qnt) | two contributors listing one body, signed withdrawals heard between nodes, relisting, a peer that restarts. `withdrawals_current`, `withdrawals_pre_*` |
| [`check.sh`](check.sh) | runs every result below with its seed and prints one line each; exits non-zero on any unexpected result |
| [`traces.sh`](traces.sh), [`itf-to-steps.mjs`](itf-to-steps.mjs) | make the traces the Foundry replay runs, under `test/lean/fixtures/quint/` |
| [`../test/lean/QuintTraces.t.sol`](../test/lean/QuintTraces.t.sol), [`../test/utils/QuintReplay.sol`](../test/utils/QuintReplay.sol) | the replay |

## What is modelled

**On the chain** (`LeanSettlement`, `Listings`), as the contracts do it:

- `deposit`; `requestWithdraw` (at most what is spendable, adding to `pending` and restarting the wait at
  `epoch + WITHDRAW_DELAY`); `withdraw` (after the wait, paying `min(pending, balance)`).
- `claimBatch` of one line. The line is spent once, and only within its window, `[e, e + CLAIM_WINDOW]`. It is drawn
  from the payer its voucher names, at most the balance, and `pending` is clamped to what is left. It is split
  platform 5% (sent), site 30% (to the domain's escrow, since no domain is proven), servers 5% (to the one server the
  line names), contributor 55% (vested), and the burn takes the remainder, so the rounding dust burns. A claim of an
  entry no claim has shown yet shows its listing first, if the listing is under a posted root, and credits it live.
  A delisted entry's lines still pay.
- `_vest` and `withdrawVested`: by earner and epoch, vested after `VEST_EPOCHS`, reverting `NothingVested` when none.
- `delistEntry` and `relistEntry` by the contributor only, `setFee`, `postRoot`, and `Listings.correctCredit` moving a
  credit to another contributor (left out of the replayable module).

**In the node:** each agent key's payer by epoch, the cover check before a paid call (`claims::reserve`), the place it
holds, the line it writes, and the server's served notes and refusals. Also the top-up, auto-pricing, signing and posting
a listing, delisting through the key the chain takes it from, and the pass that mends a mark and its entry. In the other
modules: the stake book and in-flight record, the case book, and a peer's withdrawals. Every module has restarts, which
lose what is in memory and keep what is on disk.

**Abstracted away:**

- Amounts are a few small integers (lines of 1, 7, 20 or 33; deposits of 10, 25 or 40; 60 USDC each for the node and
  the wallet).
- Two payers, two keys, two entries, one server, one platform.
- Each line is its own voucher, and the key's cap is unlimited.
- Every line passes, so the free-failure cap (`FailureCap`) is out.
- No pool is named, so nothing is withheld for the bond, and no stake is on the routes the money module pays, so the
  contributor share is never pooled.
- The UNB side (bonds, leaving, the burn batch's swap, route pools paying stakers) is out, and so are `Domains` (escrow
  is only accrued) and `Bounties`.
- Signatures and Merkle proofs are taken as valid.
- The stake module's `mine` is the chain's `stakeOn`, and its other chain state (cooling, the warm-up) is out.
- The court module is one proof with no jurors' vote.

## The invariants and the fixes they stand for

| Invariant | Module | Stands for | Pre-fix variant |
|---|---|---|---|
| `money_is_conserved` | settlement | the contract: Settlement holds exactly balances + escrow + vesting + burn buffer, and no USDC is made or lost | (holds in every variant) |
| `pending_within_balance` | settlement | the contract: a claim clamps `pending` to what is left | |
| `signed_lines_stay_payable` | settlement | the contract and the node: every line still in its window can be drawn from its voucher's payer, because the withdrawal delay outlasts the claim window and each line is checked against that payer | `pre_payer_moves_midstream`, `mutant_withdraw_delay_within_window` |
| `a_line_answers_to_its_own_payer` | settlement | fix/a-line-answers-to-its-own-payer (#375): a stream keeps the payer its lines were checked against | `pre_payer_moves_midstream` |
| `a_deposit_answers_only_for_its_own_payer` | settlement | fix/a-line-answers-to-its-own-payer (#375): a call is refused for the deposit only for its own payer's lines | `pre_cover_counts_every_payer` |
| `a_top_up_fills_what_a_withdrawal_leaves_spendable` | settlement | fix/a-withdrawal-stays-withdrawn (#403) | `pre_topup_reads_balance` |
| `a_served_line_stays_owed` | settlement | fix/a-served-line-stays-owed (#414): a released body has a note until its line comes, across restarts | `pre_served_notes_in_memory` |
| `a_refusal_ends_when_its_line_is_paid` | settlement | fix/a-served-line-stays-owed (#414) | `pre_refusal_outlives_payment` |
| `a_cash_out_said_sent_moved_money` | settlement | fix/money-small-truths (#327) | `pre_cash_out_always_sent` |
| `a_fee_write_moves_a_price` | settlement | fix/a-fee-under-every-price-stays (#437) | `pre_fee_write_ignores_prices` |
| `a_delisted_route_is_not_served` | settlement | fix/delist-means-delisted (#370) | `pre_serves_delisted` |
| `a_delist_said_done_is_done` | settlement | fix/delist-means-delisted (#370): a delist only the wallet can write is asked of the wallet | `pre_no_mend` |
| `a_mark_and_its_entry_agree_after_a_pass` | settlement | fix/delist-means-delisted (#370): a claim that brings an entry back live, or a credit moved to another contributor, is mended | `pre_no_mend` |
| `a_route_read_as_listed_is_findable` | settlement | fix/a-listing-waiting-says-so (#423) | `pre_listing_waits_on_poster` |
| `a_listing_never_waits_on_a_gone_poster` | settlement | fix/a-listing-waiting-says-so (#423) | `pre_listing_waits_on_poster` |
| `a_stake_sent_is_staked_once` | stakes | fix/stake-sent-is-staked-once (#369) | `stakes_pre_no_inflight` |
| `the_book_counts_no_more_than_the_chain_holds` | stakes | fix/stake-sent-is-staked-once (#369): a stake met twice counts once | `stakes_pre_count_twice` |
| `with_nothing_out_the_book_is_the_chain` | stakes | fix/stake-sent-is-staked-once (#369) | `stakes_pre_no_inflight` |
| `a_commitment_open_to_reveal_keeps_its_salt` | court | fix/fraud-cases-have-an-owner (#321) | `court_pre_no_owner` |
| `no_commitment_lapses_unrevealed` | court | fix/fraud-cases-have-an-owner (#321) | `court_pre_no_owner` |
| `a_frozen_backer_is_settled_once_the_vote_is_over` | court | fix/fraud-cases-have-an-owner (#321) | `court_pre_no_owner` |
| `a_case_closes_once_its_window_is_over` | court | fix/fraud-cases-have-an-owner (#321) | `court_pre_no_owner` |
| `a_withdrawal_heard_holds_for_the_version_read` | withdrawals | fix/a-withdrawal-is-its-listers (#431): across restarts, at every peer that read the listing | `withdrawals_pre_in_memory`, `withdrawals_pre_only_keepers_hear` |
| `a_withdrawal_takes_back_only_its_signers_listing` | withdrawals | fix/a-withdrawal-is-its-listers (#431): one contributor's withdrawal leaves another's listing of the body; a relisted body takes a new version | `withdrawals_pre_takes_the_entry`, `withdrawals_pre_relist_keeps_version` |
| `a_withdrawal_heard_holds` | withdrawals | the same against any version: **fails on the current design** ([the finding](#a-finding-a-withdrawal-that-outruns-its-version)) | |

Each module's `all_invariants` is the conjunction of those its current design holds.

## How to run it

```sh
npm i -g @informalsystems/quint@0.33.1          # node 22; quint and node must be on PATH for the scripts
cd unbrowse-settlement

quint typecheck spec/settlement.qnt              # and stakes.qnt, court.qnt, withdrawals.qnt
spec/check.sh                                    # every result below, with its seed (about 5 minutes)
SAMPLES=10000 STEPS=20 spec/check.sh             # quicker

# one at a time
quint run --main=current --invariant=all_invariants --max-samples=50000 --max-steps=30 spec/settlement.qnt
quint run --main=pre_topup_reads_balance --invariant=a_top_up_fills_what_a_withdrawal_leaves_spendable \
  --seed=0x403 --max-samples=20000 --max-steps=25 spec/settlement.qnt          # prints the counterexample
quint run ... --out-itf=/tmp/trace.itf.json                                    # and writes it as ITF

# the replay
spec/traces.sh                                   # regenerates test/lean/fixtures/quint/*.json
PATH=$HOME/.foundry/bin:$PATH forge test --match-contract QuintTracesTest
```

## Results

All of these come from `spec/check.sh`, simulator backend (rust), Quint 0.33.1.

### Before: each fix undone, its bug found again

Each run is 20,000 samples of 25 steps with a fixed seed, and each finds the violation in under a second. The
simulator doesn't shrink a counterexample, so the steps given are the ones that make the bug. The full trace prints
with the seed.

| Variant / invariant | Seed | The counterexample |
|---|---|---|
| `pre_topup_reads_balance` / `a_top_up_fills_what_a_withdrawal_leaves_spendable` | `0x403` | N deposits to 20 and asks to withdraw 15. Spendable is 5, and the top-up reads the balance (20 ≥ the floor of 10), so it deposits nothing, with 40 USDC in N's wallet |
| `pre_payer_moves_midstream` / `a_line_answers_to_its_own_payer` | `0x375` | a key's stream has begun, the owner moves it to the other payer, and the move takes effect in the same epoch |
| `pre_payer_moves_midstream` / `signed_lines_stay_payable` | `0x3751` | in epoch 16 k1 pays from N, and a call of 7 takes its place against N's deposit of 25. The owner moves k1 to W from epoch 16, so the voucher for that stream now names W, whose balance is 0: the call's line can't be paid |
| `pre_cover_counts_every_payer` / `a_deposit_answers_only_for_its_own_payer` | `0x3752` | W holds a place of 7 against its own deposit. N deposits 10, and N's call of 7 is refused: W's 7 is counted against N's 10 too (14 > 10) |
| `pre_served_notes_in_memory` / `a_served_line_stays_owed` | `0x414` | a body is served (note taken), the server restarts, the line comes, and no note is there for it: the line isn't kept, so the server served it for nothing |
| `pre_refusal_outlives_payment` / `a_refusal_ends_when_its_line_is_paid` | `0x4141` | a line of 33 is kept and its window reaches its last epoch, so the server refuses N. The line is then claimed (by a tower), and N's next call is still refused |
| `pre_cash_out_always_sent` / `a_cash_out_said_sent_moved_money` | `0x327` | a cash-out with nothing vested is told "Sent." |
| `pre_fee_write_ignores_prices` / `a_fee_write_moves_a_price` | `0x437` | with the route listed at a price of 2, the fee moves from 2 to 0. Every use still costs 2, and the write goes |
| `pre_serves_delisted` / `a_delisted_route_is_not_served` | `0x370` | the owner delists, and the body is still served as the node's own |
| `pre_no_mend` / `a_delist_said_done_is_done` | `0x3701` | an entry credited to the owner's wallet is delisted from the node, which can't send it, and the owner is told it is delisted |
| `pre_no_mend` / `a_mark_and_its_entry_agree_after_a_pass` | `0x3702` | listed under W, a claim credits e1 to W, and then an earlier listing moves the credit to C. The node's pass leaves the route marked listed while every use pays C |
| `pre_listing_waits_on_poster` / `a_route_read_as_listed_is_findable` | `0x423` | a listing signed and not yet under a root reads as listed |
| `pre_listing_waits_on_poster` / `a_listing_never_waits_on_a_gone_poster` | `0x4231` | the poster goes before posting, and the node's pass leaves the listing waiting |
| `mutant_withdraw_delay_within_window` / `signed_lines_stay_payable` | `0x2` | a contract mutant, `WITHDRAW_DELAY = 1`. In epoch 17 a call of 33 takes its place against N's deposit of 35, and N asks to withdraw 25. The withdrawal goes in epoch 18, while the call's line is still claimable, and leaves 10 |
| `stakes_pre_no_inflight` / `a_stake_sent_is_staked_once` | `0x369` | `send → restart → send`: the restart loses the receipt the node waited on, nothing records the stake, and it is sent again: two stakes for one target |
| `stakes_pre_no_inflight` / `with_nothing_out_the_book_is_the_chain` | `0x3691` | `send → mine → timeout`: the stake is on the chain, the receipt timed out, and the book never counts it |
| `stakes_pre_count_twice` / `the_book_counts_no_more_than_the_chain_holds` | `0x3692` | `send → restart → mine → settleKept → restart → settleKept`: the book is kept, the record not yet let go, and the same stake is counted twice |
| `court_pre_no_owner` / `no_commitment_lapses_unrevealed` | `0x3211` | `commit → mine@10 → restart → … @27`: the salt went with the process, no pass reveals, and the commitment lapses |
| `court_pre_no_owner` / `a_commitment_open_to_reveal_keeps_its_salt` | `0x321` | `commit@7 → restart → mine@10 → … → tick@17`: the commitment is open to reveal, and the salt went with the process |
| `court_pre_no_owner` / `a_frozen_backer_is_settled_once_the_vote_is_over` | `0x3212` | the owner reveals, the vote ends, and the backer's stake stays frozen: nobody decides or settles it |
| `court_pre_no_owner` / `a_case_closes_once_its_window_is_over` | `0x3213` | a case past its window, never closed |
| `withdrawals_pre_in_memory` / `a_withdrawal_heard_holds_for_the_version_read` | `0x431` | the peer hears L2's withdrawal, restarts, reads a copy of L2's listing again, and uses it |
| `withdrawals_pre_only_keepers_hear` / same | `0x4311` | a peer that read the listing and keeps no copy ignores the withdrawal |
| `withdrawals_pre_takes_the_entry` / `a_withdrawal_takes_back_only_its_signers_listing` | `0x4312` | L2 withdraws, and the peer, which read L1's relisted listing, stops using L1's listing of the same body too |
| `withdrawals_pre_relist_keeps_version` / same | `0x4313` | L1 relists the same body under the same version, and the peer that heard its withdrawal reads it and keeps it withdrawn |

Each pre-fix variant was a single constant flipped. Each counterexample is the ordering its fix's PR describes:
the restart between two writes (#369, #414, #321, #431), the payer moved mid-stream (#375), the poster that went (#423).

### After: the current design holds every invariant

| Module | Run | Result |
|---|---|---|
| `settlement` (`current`) | 2 × 50,000 samples × 30 steps, seeds `0x1`, `0x2` | ok, all 15 invariants (and 2 more seeds, `0x3`, `0x4`, by hand: ok) |
| `stakes` (`stakes_current`) | 50,000 × 30, seed `0x1` | ok |
| `court` (`court_current`) | 50,000 × 30, seed `0x1` | ok |
| `withdrawals` (`withdrawals_current`) | 50,000 × 30, seed `0x1` (also 100,000 × 30 by hand) | ok, both invariants it holds |

That these pass only means something if the paths they guard are reached. The 13 `witness_never_*` vals of
`settlement.qnt` each say a path is never taken, and `check.sh` shows each is violated, so each path is reached within 30
steps. The paths: a claim that shows the listing, a cash-out that pays, a withdrawal after a claim, a top-up under a
pending withdrawal, a refused payer whose line is paid, a payer move that waits for the next epoch, the wallet's delist,
the pass delisting again, the node posting its own root, a moved credit unmarking the route, four lines paid, a relist
the chain takes, and a delisted entry's line paid.

### What building it found

- **In the model:** the first 50,000-sample run of `current` broke `money_is_conserved`. The model summed a wallet's
  vesting buckets as a set of amounts, so two buckets of 3 counted once. That was the model's bug, not the contract's,
  and it would have made the model's cash-outs underpay. Conservation caught it. It is fixed (sums go by fold over
  keys), and the replay below now holds the model's vesting to the contract's at every step.
- **In the node:** [the finding](#a-finding-a-withdrawal-that-outruns-its-version).
- **In the contracts:** no divergence. All ten replays matched the contracts at every field after every step on
  their first run.

## A finding: a withdrawal that outruns its version

`a_withdrawal_heard_holds` fails on the current design (seed `0x431f`). This is in the node as merged, not in the model.

A signed withdrawal names the entry, the body and the time it was signed (`listing::withdrawal_digest(domain, entry,
content_id, at)`), and not the listing's version. A listing carries no time. So a peer keeps a withdrawal as the version
of the listing *it had read* (`Withdrawn::add(listing, at)`), and any later version it reads counts as the listing put
back (`Withdrawn::republished`: `w.version >= l.version`).

1. L1 lists v1, and the peer reads it.
2. L1 withdraws, then relists the same body as v2 (`listing::republish` takes a new version, as #431 made it), then
   withdraws v2.
3. The peer hears the withdrawal. The signature covers v2's body, which is v1's body, so it takes back the listing it
   read, and keeps it as v1.
4. A copy of v2 still circulating reaches the peer, for example from a node that hadn't heard yet. It reads v2 > v1 as
   the listing put back, and fetches and runs a listing its contributor withdrew.

The general property is that a withdrawal heard holds against every version signed before it, not only against the
version this peer happened to have read. Two possible fixes: compare the withdrawal's `at` with when a version was
listed, which needs a time in the signed listing, or sign the version into the withdrawal. The model keeps
`a_withdrawal_heard_holds` as the failing statement of the gap. `a_withdrawal_heard_holds_for_the_version_read` is the
part the current design holds. Severity is low: it needs a relist and a re-withdraw racing a stale copy, and before any
claim. Once a claim credits the entry, the chain's `delistEntry` decides instead.

## The bridge to the contracts

`traces.sh` runs the `replayable` module, which is `current` without `correctCredit`. It writes 10 traces of 23 to 30
steps, each the counterexample to one reachability witness (so it reaches that path), plus two random runs, with fixed
seeds. `itf-to-steps.mjs` turns each ITF trace into a flat step list carrying what the model says the chain holds after
each step. `QuintTraces.t.sol` replays each one:

- It deploys `LeanSettlement` (no pool, 6-decimal USDC), its `Listings`, `RouteStakes` and `Domains`, gives N and W
  60 units each, authorises k1 and k2 for both, and shows C's listing.
- It takes each step on the chain: `deposit`, `requestWithdraw`, `withdraw`, `warp`, `claimBatch` (after `Listings.show`
  when the claim shows e1's listing), `withdrawVested` (expecting `NothingVested` when the model paid nothing), `setFee`,
  `postRoot`, `delistEntry`, `relistEntry`. Node-only steps change nothing on the chain.
- After each step it asserts the contracts equal the model: the epoch, both accounts (balance, pending, availableAt),
  five wallets' USDC, Settlement's USDC, both escrows, the burn buffer, `vestedOf` and `vestingOf` of four earners, both
  entries' contributor and liveness, N's fee, and whether e1's root is posted.
- It then checks the model's own invariants on the contracts: Settlement's USDC equals everything it owes, no USDC is
  made or lost, and pending never exceeds the balance.

Across the 10 traces the replay takes 14 claims (7 of them showing a listing), 2 cash-outs that pay and 15 that revert,
5 withdrawals, 19 deposits and 11 top-ups that deposit, 13 fee writes, 8 root posts (4 by the poster, 4 by the node's
pass), 3 delists and a relist on the chain, and 28 ticks (7 of them 14 epochs, to vest).

To confirm the replay can fail, one claim's expected escrow was raised by one by hand: the test failed at that step with `escrow of b.example after step 18 (claim): 6 != 7`.

## Apalache

`quint verify` hands the spec to [Apalache](https://apalache-mc.org), a symbolic model checker. Where `quint run`
samples executions, Apalache checks *every* execution up to a bound (`--max-steps`), with the nondeterministic choices
solved by Z3 rather than drawn. With `--inductive-invariant` it can prove an invariant for executions of any length. That
fits `money_is_conserved`, `pending_within_balance` and `signed_lines_stay_payable`, if each is strengthened until it is
inductive. A violation it finds is also a shortest counterexample, where the simulator's are long.

It needs Java 17 or later, which this machine doesn't have, so nothing here was verified. To enable it:

```sh
brew install openjdk@17                          # or any JDK 17+ on PATH
quint verify --main=stakes_current --invariant=all_invariants --max-steps=12 spec/stakes.qnt     # Quint fetches Apalache itself
quint verify --main=court_current --invariant=all_invariants --max-steps=12 spec/court.qnt
quint verify --main=withdrawals_current --invariant=all_invariants --max-steps=12 spec/withdrawals.qnt
quint verify --main=current --invariant=money_is_conserved --max-steps=8 spec/settlement.qnt
```

The three small modules should verify as written. `settlement.qnt` is bigger, and the rest of its state is Sets of
records, which Apalache handles, but bounds of 8 to 10 steps are the realistic start. The ghost flags, which record a
breach the moment it happens, keep every invariant a state property, which is what Apalache checks.

## Gaps

- **The node side is modelled from reading the code, not tested against it.** The replay holds the chain side to the
  contracts. Nothing holds the model's node to the Rust. A trace replay against the node (its `chain::tests` harness on
  Anvil) would be the next bridge.
- **Left out of the money module:** the free-failure cap (failed lines, `chargeableFailures` per stream, which #414 also
  touched), the key's cap and revocation, voucher counts, the UNB side (withholding through a pool, bonds, route pools
  paying stakers, the burn batch), `Domains` paying escrow out, `Bounties`.
- The juror's vote and its salt (`KeptVote`) aren't modelled. The case module has one proof and one backer.
- Liveness is stated as safety. "A case runs to its end" is `a_case_closes_once_its_window_is_over` with the node's pass
  inside every tick, and "a listing whose poster went gets a root" is a ghost flag checked after each pass. A node down
  for a whole window is outside the model, as is any fairness beyond that.
- The UI half of #327 (a restore dialog that couldn't be left half way) has no money in it and isn't modelled.
- Simulation only: no Apalache run, so the "after" results are samples, not proofs.
