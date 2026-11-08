# settlement-unb-covers-every-stake

Was `settlement-unb-covers-every-bond`. **Focus:** 1 Data Integrity (with 6 Security Boundaries). **Confidence:** high.
**Status:** expected to hold; the defect found under the old name went with the bond (see History).

## Property

The UNB LeanSettlement holds always covers every wallet's own UNB there:
`unb.balanceOf(settlement) >= Σ_w unbOf(w)`. `unbOf(w)` is the wallet's stake on routes (`RouteStakes.assigned`, stake
still cooling included) plus what has cooled off and not been withdrawn (`freeUnbOf`). No wallet can withdraw more UNB
than it, or a bounty in its name, put in.

## Code path

- UNB comes in only through `_fill` (`LeanSettlement.sol`, emits `UnbIn`): a top-up from `RouteStakes.stakeOn`, or a
  bounty's stake in a wallet's name (`bounty`). It leaves by `withdrawUnb` (at most `freeUnbOf`, emits `UnbWithdrawn`)
  and by `bounty(..., from, ...)`, which takes a failed route's bounty stake back to the bounties and lowers `unbOf`.
- The UNB that `burnBatch` and `fundBounty` buy is burned or sent on to the bounties in the same call, so it never
  counts here. The route stakes hold no UNB (`invariant_theRouteStakesHoldNoUnb`).
- Forge form: `Invariants.t.sol` `invariant_settlementUnbCoversEveryStake` (`unbHeld()` sums `unbOf`).

## Instrumentation

- Workload `Always("Settlement's UNB covers every wallet's stake and what cooled off its routes")` in
  `helper_invariants.check`, pinned to one block. Wallets come from `Deposited`, `UnbIn`, `UnbWithdrawn`,
  `PoolCollected`, `EarnedWithdrawn`, `RouteStakes.Staked`, the entries' contributors, the owners, their agent keys and
  the servers the receipt lines name.
- Gap: the chain container gives no wallet UNB (no faucet, `chain/entrypoint.sh`) and no driver stakes, so in a run
  today every `unbOf` is zero and the assertion holds trivially. It bites once a driver stakes on routes.

## History

Under the bond, a claim withheld USDC into `filled` at par and `unbond` paid it out as UNB the contract never received
(probe: 12 UNB held against 22 owed after one wallet unbonded 8 it never posted). The redesign removed the bond, the
withholding and unbonding (Lewis, 8 November 2026): UNB enters only as UNB.
