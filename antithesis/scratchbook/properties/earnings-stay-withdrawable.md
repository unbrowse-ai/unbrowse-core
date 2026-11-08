# earnings-stay-withdrawable

Was `vesting-stays-withdrawable`. **Focus:** 1 Data Integrity (funds reachable), with 5 Resource Boundaries.
**Confidence:** high. **Status:** expected to hold; the gas defect found under the old name went with vesting (see
History).

## Property

An earner can always withdraw what it has earned: `withdrawEarned()` fits in one transaction under the block gas limit
for every wallet with `earnedOf(w) > 0`, however many lines or pool collections credited it.

## Code path

- A claim credits each server a line names its serving share in full (`_payHolders`: `earnedOf[h] += each`, no event);
  `collectPool(route)` credits what a wallet's stake earned on a route's pool (`PoolCollected`).
- `withdrawEarned` reads one balance, zeroes it and sends it (`EarnedWithdrawn`), reverting `NothingEarned()` when
  there is none. No loop: its gas doesn't grow with the number of credits.

## Instrumentation

- Workload in `helper_invariants.check`: for every known wallet with `earnedOf > 0`, `Reachable("an earner had earnings
  to withdraw")`, then `eth_estimateGas` of `withdrawEarned` from it: `Always("withdrawing earnings fits in a block")`
  against the latest block's gas limit, and `AlwaysOrUnreachable("withdrawing earnings never fails for an earner who has
  some")`, which lets a `NothingEarned` through (withdrawn between the pinned read and the estimate).

## History

Under vesting, every claimed line pushed one entry per earner, and `withdrawVested` walked them all: about 12.4k gas an
entry, so an earner with about 2,400 entries couldn't withdraw under a 30M block. The redesign pays earnings in full
with nothing to vest (Lewis, 8 November 2026).
