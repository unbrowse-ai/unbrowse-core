# Route-coin contracts

The route-coin design of 10 November 2026 (`protocol/spec/06-route-coins.md`, `04-fees.md`, `05-ranking.md`,
`08-bounties.md`), built against the Quint model `spec/coins/coins.qnt` (module `coins_current`): the interfaces for
the whole set, the coin and its curve (stage 1), and staking, the fetch path and bounties (stage 2). Graduation is
built beside them (`CoinGraduation.sol`, `CoinInitGuardHook.sol`) behind `ICoinGraduation`.

| File | What it is |
|---|---|
| `ICoins.sol` | `IRouteCoins`, `ICoinGraduation`, `ICoinStakes`, `ICoinFetch`, `ICoinBounties`, and `ICoinSettlement` (the `LeanSettlement` views the coins call: `entry`, `controllerOf`, `epoch`). Each function names the spec rule it implements. |
| `CoinMath.sol` | The curve's arithmetic: Clank's quotes (`lib/clank`, MIT, byte for byte) fed the deployment's numbers, with the buy that sells the curve out composed as the model's `quoteBuy` does. |
| `RouteCoin.sol` | OpenZeppelin 5.7 `ERC20`, cloned per entry at `CREATE2(RouteCoins, salt = entryId)` with the entry id as its only immutable argument. The whole supply is minted once, to the curve. No owner, mint, burn, pause, fee or hook. |
| `RouteCoins.sol` | The factory and every coin's curve: launch, buy, sell, the snipe tax, the trade fee, the price cumulative, the sold-out state and the graduation hook. No owner, admin, pause, expiry or refund. |
| `CoinStakes.sol` | Lots per (coin, wallet, exit delay); earning from the next epoch; one running sum per coin and currency over the fixed supply; checks and latest-passed flags from Settlement's `noteLine`; pool fees through `addPoolFees`; claims by pull. |
| `CoinFetch.sol` | `onLine`: a claimed line's route share pays earlier stake, then swaps to UNB on the steady quote and buys the coin for the payer, staked for it; parks per (coin, payer) when it can't buy now; owes `coin.split`'s fallback to the contributor by pull. |
| `CoinBounties.sol` | Limit orders on a site: the poster's confirmation after its own counting line, release by use capped at 5% of what lines paid, coins split lister/poster and staked, refunds by pull. |

`entryId` is `keccak256("unbrowse/content/", contentId)`, as `Listings.entryIdOf` makes it, so the coin is keyed by
the entry's content identifier (`coin.per-entry`).

## How it behaves

- **Numbers.** Every `route_coin.*` number is a constructor immutable (brief Q10): `supply`, `curveShareBps`,
  `virtualUnb`, `tradeFeeBps`, `snipeStartBps`, `snipeWindow`. The held-back coins are `supply · (1 − curve_share)` and
  the virtual coin reserve is `held² / (supply − 2·held)`, both rounded down as the model does, so the curve's last price
  is the pool's first.
- **Rounding.** Coins out, a buy's net and a sale's gross round down; the fee and the UNB a buy needs round up (Clank's
  rule, and the model's). The snipe rate is whole basis points, rounded down, as the model's `snipeTax`. The tax is the
  cut left after the fee, so a buy can burn one unit of rounding outside the window, as in the model.
- **Launch** (`coin.launch`). Only the live entry's credited contributor (`ICoinSettlement.entry`) or the bounty
  contract. One transaction clones the coin, mints the supply to the curve and makes the first buy, which pays no snipe
  tax. A launch that buys nothing reverts, so no coin exists without a buy.
- **Trades** (`coin.curve`). `buy` and `sell` take a deadline and a minimum (CL-03). A buy's minimum is a price: on the
  buy that sells the curve out it scales with the UNB actually used, and the rest of the offer is never taken. A sale
  is capped at the curve's real UNB; `invariant_every_curve_can_pay_its_holders` shows the cap never has to bind.
- **Fee** (`coin.curve`, brief Q3, undecided). 1% of each trade's UNB accrues to one immutable `FEE_RECIPIENT`, who
  pulls it with `withdrawFees()`. The destination is the one function `_accrueFee`.
- **Snipe tax** (`coin.snipe-tax`). 50% at launch, falling evenly to nothing at 5 minutes, on every buy but the launch
  buy, with no exemption list. Burned as UNB (`burn`, or the dead address for a UNB without it, as `Domains` does).
- **Price record.** `observe(coin)` is ∫ price dt in seconds since launch. The first trade at a later timestamp weighs
  the price that held since the last one, so a push undone at one timestamp weighs nothing. A client's time-weighted
  price over `[a, b]` is `(observe at b − observe at a) / (b − a)`; `Bought` and `Sold` carry the reserves after each
  trade so the same can be rebuilt from logs. There is no on-chain ring of snapshots (brief §1.4).
- **Selling out and graduation** (`coin.graduate`, brief Q4). The buy that takes the last coin for sale marks the coin
  `SoldOut` and tries `GRADUATION.seed` in the same transaction, through a call to itself with `GRADUATION_GAS`. A buy
  with less gas left than that plus 1/32 reverts `LowGas` (the `_tryBuy` guard), so it never half-applies. If the try
  fails, the buy stands and anyone may call `graduate`; it pays its caller nothing. A sold-out coin neither buys nor
  sells until it graduates (the model's `isTrading`). A deployment that holds nothing back (`curveShareBps = 10_000`)
  never sells out and names no graduation, which is the model's `coins_no_graduation`.
- **Reserves are counted, never read from balances.** Tokens sent unasked are nobody's and change nothing.
- **Reentrancy.** `ReentrancyGuardTransient` on every external function that moves tokens. `graduateFromBuy` has no
  lock and answers only the contract itself.

Sizes (`forge build --sizes`): `RouteCoins` 9,896 bytes runtime, `RouteCoin` 1,981. Gas in the unit suite: a buy
about 103,000 (median; 2.09M at most, the filling buy forwarding graduation its gas), a launch about 309,000.

## The model's numbers

`test/coins/RouteCoinsModel.t.sol` deploys at the model's own numbers in base units: supply 1,000,000, curve share
78%, virtual UNB 3,000. One base unit is then one model unit (the model counts a coin unit as 1,000 coins and a UNB
unit as 10,000 UNB), a model minute is 60 seconds, and every rounding is the model's. The launches of 30, 300 and
3,000, a buy of 3,000 and its sale, the snipe tax by minute, a snipe buy, a dust buy and the filling buy match
`coins_current` exactly; each expected value names the Quint expression it came from. At the spec's numbers the same
opening matches the model scaled to within 0.001%: the model rounds to 1,000 coins and truncates its virtual coin
reserve by 0.57 of a unit.

## Staking, the fetch and bounties

- **Lots** (`coin.stake`, `rank.exit-delay`). A wallet's stake in a coin is one lot per exit delay it chose, at most
  `MAX_LOTS` (8). Each lot unlocks after its own delay: asking coins back takes the newest first, stops their earning at
  once, and sets that lot's clock only. `stakeFor` (the fetch's buy, a bounty's grant) uses the recipient's own
  `fetchDelayOf` (the deployment's `DEFAULT_DELAY`, `route_coin.unstake_delay`, until it sets one), so it adds coins to
  a lot the holder chose and never moves a clock or touches coins asked back. A wallet whose lots are full gets the
  coins unstaked instead, so a fetch never fails on it.
- **Earning** (`coin.stake`, `coin.fetch-pays`, `coin.holders-share`). Coins staked in an epoch earn from the next.
  A line's route share `R` pays the staked, checked coins earning now `⌊R · e / SUPPLY⌋` (`e` their count): each coin of
  the fixed supply earns the same part, and the part of every other coin (unsold, unstaked, unchecked, too recent) stays
  with the fetch to buy. The paid part raises one running sum per coin by `⌊paid · 1e36 / e⌋`, which holders pull with
  `claim`. Lazily accrued, what all holders can claim is at most what was paid in; the rest is dust that stays in the
  contract (under a unit per holder per payout, `invariant_stakes_hold_what_they_owe_plus_dust`). Per coin there is one
  earning count and one pending bucket, and per wallet one pending bucket: every touch rolls what came due, recording
  the running sums at the epoch's start, so no loop runs over holders or over more than a wallet's 8 lots.
- **Checks and flags** (`coin.check`, `rank.counted-stake`). Only Settlement's `noteLine` writes them. A counting passed
  line served by another party (`controllerOf`) checks the payer, and the server too when the server is the entry's
  credited contributor. A counting passed line sets the payer's latest-passed flag, a failed line clears it, and a line
  of an earlier epoch never overwrites a later one. `reportFailed` changes only its caller's own flag.
- **Pool fees** (`coin.graduate`). The graduation contract approves and calls `addPoolFees`, which pulls them; with
  nobody earning they wait and are shared on a later call (the model's `collect`).
- **The fetch** (`coin.fetch-pays`, `coin.fetch-buys`, `coin.fetch-stakes`, `coin.split`). `onLine` pays earlier stake
  first, then swaps the rest on `IUnbPool.steadyQuoteUnbOut` (its minimum out), buys at the curve's quote of that moment
  and stakes for the payer. The swap, buy and stake are one call to itself with `FETCH_GAS`, so any failure unwinds all
  three: a pool that reverts, quotes nothing steady, burns its gas or pays short, a curve sold out or graduated, or a
  price above its time-weighted mean by more than `MAX_DRIFT_BPS` parks the USDC for (coin, payer). Anyone completes a
  parked buy with `completeBuy`, ending staked for the payer; the caller gets nothing. An entry with no coin, or a part
  too small to buy anything, is owed to the credited contributor, who withdraws it.
- **The sandwich bound** (brief Part 3 item 4). The reference is the curve's own price record (`observe`) over at least
  `WINDOW` seconds: when the curve hasn't traded for a window its price is its own mean; otherwise the fetch reads the
  newest of two marks of the cumulative at least a window old, which it moves on at each touch and anyone may move with
  `poke`. A coin younger than a window has no mean and its fetches park until it has one. `WINDOW` is at least the snipe
  window, so a fetch never pays the snipe tax.
- **Bounties** (chapter 8). `post` takes the poster's UNB for a site with a limit per coin (fees and tax included; zero
  for market) and a deadline. `confirm` (the poster, before the deadline, once its own counting line on the entry was
  claimed since posting) buys at once: it launches the coin with the bounty as its untaxed first buy, or buys on the
  curve; with a limit it buys the most coins whose average is within it (closed form on the curve, backed off for
  rounding), and a confirmation that would buy nothing reverts so the bounty stays open. After the deadline `settle`
  fixes the release by use: at most `USE_CAP_BPS` (5%) of the USDC that counting lines on the site's entries paid while
  it was open, in UNB at the pool's steady quote, never more than the bounty; `releaseByUse` gives each entry its share
  in proportion to its lines' USDC (shares add up exactly to the reserve). Lines from the entry's contributor's own
  party (`controllerOf`) don't count. Every buy splits its coins `LISTER_SHARE_BPS` (50%) to the contributor and the
  rest to the poster, both through `stakeFor`. What nothing fills or uses is the poster's to take back with `refund`.
  Use is counted in checkpoints per entry and per site, only while a bounty for the site is open, so a line costs the
  same however many bounties a site has.

## What Settlement calls, in order (stage B)

For each claimed line on an entry, after its existing checks and split (and ideally once per (entry, payer) per claim
call, summing the lines):

1. If the line passed and counts (R4.33): `ICoinBounties(bounties).onCountingLine(bytes32 entryId, address payer,
   uint256 usdcPaid)`, with the USDC the lines paid.
2. If the line pays the route (a passed line, or a failed line beyond the free-failure cap, R4.22):
   `usdc.safeTransfer(fetch, routeShare)`, then `ICoinFetch(fetch).onLine(bytes32 entryId, address payer, uint256
   routeShare)`. It reverts only `LowGas` (send estimate plus margin, as for the withholding swap) or on Settlement's
   own error (`NotFunded`); every pool or curve state parks.
3. Always: `ICoinStakes(stakes).noteLine(bytes32 entryId, address payer, address server, uint64 epoch, bool passed,
   bool counting)`, with the voucher's epoch.

`noteLine` comes after `onLine`, as the model's `payLines` checks after it pays: a line's own check never makes its
payer or lister earn from that line. `CoinStakes` reads `entry`, `controllerOf` and `epoch` back from Settlement during
the call.

## New numbers (constructor immutables, not in `params.toml`)

| Contract | Name | Proposed | Why |
|---|---|---|---|
| `CoinFetch` | `WINDOW` | 900 s (15 min) | The UNB pool's 900-block window, read in seconds; at least the snipe window (300 s). The model tests deploy 300 s. |
| `CoinFetch` | `MAX_DRIFT_BPS` | 100 (1%) | The UNB pool's `MAX_DRIFT_BPS`. |
| `CoinFetch` | `FETCH_GAS` | 1,500,000 | Swap, buy and stake inside a claim; Settlement's own swap gets `POOL_GAS` 1,000,000. To be measured against `V4UnbPool`. |
| `CoinStakes` | `MAX_LOTS` | 8 (constant) | A gas bound: distinct exit delays per wallet and coin. |
| `CoinStakes` | `MAX_DELAY` | 2^32 − 1 s (constant) | A type bound, not a policy. |

`DEFAULT_DELAY` (`route_coin.unstake_delay`), `LISTER_SHARE_BPS` (`route_coin.bounty_lister_share`) and `USE_CAP_BPS`
(`route_coin.bounty_use_cap`) are constructor immutables of their parameters.

## Brief Part 3: what covers each item

Tests are in `test/coins/`: `RouteCoins.t.sol` (unit), `RouteCoinsFuzz.t.sol`, `RouteCoinsInvariants.t.sol`,
`RouteCoinsAttacks.t.sol`, `RouteCoinsModel.t.sol`; `CoinStakes.t.sol`, `CoinFetch.t.sol`, `CoinBounties.t.sol`,
`StackInvariants.t.sol` and `StackModel.t.sol` for stage 2.

| # | Item | Here | Covered by |
|---|---|---|---|
| 1 | Curve rounding direction | yes | `testFuzz_a_buy_rounds_for_the_curve`, `testFuzz_a_sale_rounds_for_the_curve`, `testFuzz_buy_then_sell_never_profits`, `invariant_every_curve_can_pay_its_holders` (the brief's `invariant_curve_unb_covers_every_sale`, under the model's name), `invariant_the_curve_product_never_falls`, `invariant_unb_is_conserved`, the model tests |
| 2 | Virtual reserves and forced graduation | in part | Virtual reserves are immutables; graduation is a function of the sold-out state and pays nobody: `test_a_forced_fill_gains_nothing_from_graduation`, `test_a_graduation_that_fails_leaves_the_buy_standing_and_anyone_retries`. The brief's "fill, graduate and sell in one transaction nets ≤ 0" needs the pool: graduation stage |
| 3 | Sniping and bundled buys | yes | `test_snipe_tax_falls_from_half_to_nothing_over_five_minutes_and_is_burned`, `test_every_buy_in_the_window_pays_the_tax_even_bundled`, `test_the_launch_buy_pays_no_snipe_tax`, `testFuzz_the_snipe_tax_falls_evenly`, `test_model_snipe_tax_by_minute`, `test_model_snipe_buy_burns_half` |
| 4 | Sandwiching the fetch's swap and buy | yes | `test_fetch_buy_rejects_cross_block_manipulation` (a push in block N and the claim in N+1 park; the pusher sells back 1,960,200 of its 2,000,000 UNB), `test_a_push_inside_the_drift_buys_and_still_costs_the_pusher` (100,000 back as 98,010), `test_a_sniper_gains_nothing_from_a_young_coins_fetch` (1,000,000 back as 485,100), `test_a_young_coin_parks_until_it_has_a_window`, `test_model_same_minute_fetches_park_under_the_drift_bound`. The swap's minimum is the pool's steady quote; the buy's is the curve's quote in the same call |
| 5 | Reentrancy | token and graduation paths | `test_reentry_through_the_token_is_refused_everywhere` (all six entry points, from inside a buy and a sale), `test_a_graduation_that_re_enters_is_refused`, `test_coins_reach_a_contract_without_calling_it`, `test_graduate_refuses_a_trading_coin_and_graduate_from_buy_refuses_callers`. The v4 unlock callback and hook: graduation stage |
| 6 | Pool initialised early at a wrong price | no: graduation stage | the init-guard hook |
| 7 | Donation griefing | yes | `test_donations_change_nothing`; the invariant handler donates UNB and coins and `invariant_unb_is_conserved`, `invariant_coin_supply_is_fixed` keep their books |
| 8 | Forcing, blocking or failing graduation | the hook | `test_a_graduation_that_fails_leaves_the_buy_standing_and_anyone_retries`, `test_a_graduation_that_burns_its_gas_leaves_the_buy_standing`, `test_a_filling_buy_without_gas_for_graduation_reverts_low_gas`, `test_a_launch_buy_that_sells_the_curve_out_graduates_at_launch`, `invariant_a_sold_out_curve_holds_only_the_held_back_coins`. Checking on every buy that the pool can be seeded (Clank's per-tick bound) is the graduation stage's |
| 9 | LP-lock bypass | no: graduation stage | |
| 10 | Fee-on-transfer and rebasing tokens | yes | `test_a_fee_on_transfer_unb_is_refused_on_the_first_pull` (every UNB pull checks the amount received); `test_the_coin_is_a_plain_erc20` |
| 11 | Reward-per-share inflation | yes | The sum divides the paid part by the earning count, which is paid `⌊R · e / SUPPLY⌋`: nothing to inflate. `testFuzz_a_stake_earns_in_proportion_to_its_size` (F6), `invariant_stakes_hold_what_they_owe_plus_dust`, `test_model_pays_report` (63/11 then 126/23/90, as the model) |
| 12 | Stake just before a payout | yes | `test_a_stake_earns_from_the_next_epoch_only`, `test_a_check_starts_earning_from_then_and_never_pays_the_past`, `test_model_pays_report` (`payerPaidByItsOwn` 0), `test_a_line_pays_earlier_stake_then_buys_and_stakes_for_the_payer` (the line's own check comes after its payout) |
| 13 | Dust and DoS on lots | yes | One lot per delay, at most 8; only the fetch and bounty contracts `stakeFor`, into the wallet's own fetch-delay lot: `test_stake_refuses_bad_terms` (`TooManyLots`), `test_lots_of_one_delay_are_one_lot`, `test_only_the_fetch_and_bounty_contracts_stake_for_a_wallet`, `test_stake_for_a_wallet_whose_lots_are_full_sends_the_coins_unstaked` |
| 14 | Unstake delay bypassed by transfer | yes | Staked coins sit in `CoinStakes`; there is no receipt token. `test_unstaking_takes_the_newest_coins_and_stops_earning_at_once`, `test_withdraw_returns_coins_after_the_lots_own_delay`, `test_asking_again_restarts_only_that_lots_clock`, `test_a_grant_never_lengthens_or_relocks_a_holders_lot`, `test_model_lock_report_fails_to_grief`, `invariant_no_exit_is_lengthened_by_anothers_act` |
| 15 | CREATE2 squatting and front-running | yes | `test_launch_refuses_anyone_else`, `test_a_front_run_launch_reverts_and_the_contributor_still_launches`, `test_a_squatters_clone_lands_elsewhere_and_cannot_mint`, `test_the_coin_lands_where_predicted_and_nowhere_else`, `test_funds_sent_to_the_coin_address_first_do_not_block_its_launch`, `test_only_the_factory_mints_and_only_once`, `test_an_entry_launches_once` |
| 16 | Signature replay | does not apply | these contracts take no signed message |
| 17 | Voucher double-spend | does not apply | Settlement's `spentLine`; one line is one `onLine` call (fetch stage) |
| 18 | USDC decimals | does not apply | the curve is UNB only; the interfaces state USDC in 6 decimals |
| 19 | Bounty limit front-running | yes | `test_model_limit_report_open`/`_limited`/`_wide` (2,337 / −14 / 3,000 filled, as the model), `test_a_front_run_above_the_limit_fills_nothing`, `test_a_limit_fills_only_what_its_price_allows`, `testFuzz_a_limited_fill_is_the_most_within_the_limit`, `testFuzz_quote_unb_for_coins_is_the_least_that_buys_them` |
| 20 | Bounty dust fills, cancelling, wash release | yes | `test_a_dust_share_fills_nothing`, `test_refund_is_the_posters_pull_of_what_is_its_own` (nothing back before the deadline, the reserve stays), `test_lines_from_the_contributors_own_party_release_nothing`, `test_a_one_party_drain_by_use_is_held_to_five_percent` (model numbers), `test_release_by_use_shares_add_up_to_the_reserve`, `test_model_settle_pump_report_plain`/`_pumped`, `test_a_lines_cost_does_not_grow_with_the_bounties_on_its_site` |
| 21 | Buy-and-burn sandwiching | the tax side | the snipe tax burns UNB with no swap (`test_snipe_tax_falls_…`, `test_a_unb_without_burn_sends_the_tax_to_the_dead_address`); `burnBatch` is untouched |
| 22 | Self-payment and wash loops | does not apply | the curve pays nobody for a trade; Settlement and `CoinFetch` |
| 23 | Cheap griefing of others' funds | yes | `invariant_no_stranger_lowers_anothers_holdings` (curve), `invariant_no_holding_falls_by_anothers_act` and `invariant_no_exit_is_lengthened_by_anothers_act` (all four contracts, every action), `test_a_report_of_failure_changes_only_the_reporters_flag`, `test_model_false_failures_move_nothing`, `test_no_call_takes_from_a_wallet_but_its_own`. Every payout is pulled: fees, holders' earnings, contributors' fallback, bounty refunds |
| 24 | Claim gas around a try | yes | `test_a_claim_without_gas_for_the_buy_reverts_low_gas` (whole or `LowGas`), `test_a_line_never_reverts_on_the_pools_state` (a pool that spins costs a claim its allowance and no more), `test_a_filling_buy_without_gas_for_graduation_reverts_low_gas` |
| 25 | Chain-client findings | does not apply | node code |

## Where this departs from the spec or the model

1. **The snipe tax is burned as UNB**, not "sent to the burn buffer" (`coin.snipe-tax`): the buffer holds USDC. The model
   and the brief burn it (QREADME item 16).
2. **The trade fee goes to one immutable address by pull.** The spec says "to the platform"; who that is, and whether
   it should be the stakers or the burn instead, is the owner's (brief Q3).
3. **A sold-out coin does not trade** until it graduates, as in the model. The spec is silent. With graduation in the
   filling buy the state lasts one transaction unless graduation fails.
4. **Seconds, not blocks, for the snipe window** (and, in the interfaces, exit delays). R1.28 counts epochs in blocks;
   the snipe window (5 minutes) and the exit delay (24 hours) are not epochs.
5. **A graduated coin does not trade through `RouteCoins` yet.** `buy` and `sell` revert `WrongState(Graduated)`; the
   interface says they will route to the pool once graduation exists.
6. **The price cumulative is on chain** (one running sum per coin, no ring), because a client needs a time-weighted price
   it doesn't have to trust to one block. The brief's §1.4 dropped the silo's 3-hour ring, not this.
7. **A launch needs a live entry for the bounty contract too.** `coin.bounty-launch` releases "when an entry is listed
   for it", so this is the same rule enforced in one place.

Stage 2:

8. **The fetch's buy has a drift bound the model doesn't.** A fetch buys only when the coin's price is within 1% of its
   mean over 15 minutes, and a coin younger than that parks its fetches. At the model's numbers one fetch moves a curve
   about 4%, so two fetches in one minute park the second (`test_model_same_minute_fetches_park_under_the_drift_bound`;
   completed later, they end with exactly the model's coins). `settle_pump_report` replays with the bound opened.
9. **A claim that can't give the buy its gas reverts `LowGas`; it does not park.** The brief asked for low gas to park.
   Parking on the caller's gas would make `eth_estimateGas`, which finds the least gas that succeeds, pick the parking
   path every time, so no claim at its estimate would ever buy. The security branch reached the same rule for the
   withholding swap (`_tryBuy`, update of 11 Nov). Gas a pool burns inside the allowance parks.
10. **A fetch never pays the snipe tax.** The model's fetch buys at any time and pays the tax inside the window; here a
    coin younger than `WINDOW` (≥ the snipe window) parks the fetch instead.
11. **The lister is checked when it served the line, not on any counted line.** `coin.check` says "its own live listing
    of the entry served"; the model (and #236) checks the contributor on every counted line (QREADME item 18). In the
    model's scenarios the lister serves, so they agree.
12. **A passed line that doesn't count leaves the latest-passed flag alone.** R4.33 says such a line "keeps no stake
    counting"; the model sets the flag on every passed line.
13. **A by-use release counts no line from the contributor's own party** (`controllerOf`). The spec says "from any
    wallet"; the brief (item 20) asks for the filter. Unlinked wallets count as in the model, held by the 5% cap.
14. **A limited bounty fills the most coins within its limit**, not the largest of the whole, a half … a sixteenth (the
    model's approximation). Where the whole fits, both spend it all, so `limit_report` matches.
15. **A confirmation that buys nothing reverts and leaves the bounty open** (the model's `confirmW` is then not `ok` and
    the bounty stays open, so they agree); a by-use share that buys nothing goes to the poster, as in the model.
16. **Release by use converts the 5% at the pool's steady quote** (with the quote's own price impact); the model uses the
    pool's spot price. On the model's numbers they agree for `settle_pump_report` (14).
17. **A bounty's coins are checked by the approving call, not by the bounty contract.** `coin.bounty-launch` says both
    halves are "checked from the approving call"; the poster's own counting line, which a confirmation needs, checks the
    poster, and the lister when it served that line. A grant to a lister that did not serve earns once the lister is
    checked another way. Only Settlement writes checks.

## What later stages must honour

- `ICoinSettlement` is `LeanSettlement`'s `entry(bytes32)`, `controllerOf(address)` and `epoch()` as they are today.
  Stage B may change what `entry` computes for `live` (today it reads `RouteStakes.takenDown`) but not its signature.
- **Wiring is by constructor immutables, with no admin.** `RouteCoins` names `BOUNTIES`, `FEE_RECIPIENT` and
  `GRADUATION`. Contracts deployed after it learn its address; contracts it names are deployed at addresses the deploy
  script predicts. Each later contract should check in its constructor that `RouteCoins` names it.
- `ICoinGraduation.seed(coin, unb, coins)` is called once per coin, only by `RouteCoins`, after it has transferred
  exactly those amounts; a revert leaves the coin `SoldOut` and retryable. Graduation must succeed within
  `GRADUATION_GAS`, and its `priceOf`/`observe` take over a graduated coin's price record from the graduation timestamp.
- After graduation `IRouteCoins.buy`/`sell`/`quote*` keep their signatures and route to the pool, so `CoinFetch` and
  `CoinBounties` always buy through `RouteCoins`.
- `ICoinStakes`: one lot per (coin, wallet, exit delay); `stakeFor` uses the wallet's own `fetchDelayOf`, so a fetch or a
  grant never lengthens a lot the holder chose; `noteLine` carries the line's epoch so a late claim can't overwrite a
  later result; `payHolders` divides by the fixed supply. `addPoolFees` pulls (approve first), takes either amount as
  zero and never reverts for want of earning stake.
- `ICoinFetch.onLine` is called after Settlement has transferred the USDC (it checks it holds it); it reverts only
  `LowGas` for want of gas, parks on any pool or curve state (`completeBuy` by anyone), and owes `coin.split`'s
  fallback to the contributor by pull. Settlement calls the three hooks in the order above.
- Deployment order: `RouteCoins` (naming the predicted `CoinBounties`), `CoinStakes` (naming the predicted `CoinFetch`),
  `CoinFetch` (checks `CoinStakes.FETCH()`), `CoinBounties` (checks `RouteCoins.BOUNTIES()`); `StackBase` does it.
- Once graduation trades a coin in its pool, `CoinFetch.buyFor` must accept `Graduated` and read the pool's last trade
  time (today `lastTradeAt` is the curve's); until then a graduated coin's fetches park.
- Prices are UNB per coin scaled by 1e18 everywhere (`priceOf`, `observe`, `ICoinBounties.Bounty.limitPrice`).

## Found in the brief, the spec or the model

- **Brief Part 3 item 4's test can't be met by its mitigation.** A price stored at the first touch of each block stops a
  push in the claim's own block, but the test pushes in block N and claims in N+1, where that stored price is the pushed
  one. `CoinFetch` now reads a windowed mean of the curve's own record; its window and drift are new numbers.
- **The model's `settle_pump_report` pump sells the curve out**, then its scenario sells back into the sold-out curve,
  which its own `sell` action forbids. The contract test pumps 5,000 instead (`test_model_settle_pump_report_pumped`).
- **`coin.bounty-launch` says the bounty releases "when an entry is listed for it"**; how a bounty matches an entry is
  open (`open.coin-bounty-site`). The contract matches on the domain hash Settlement's `entry` returns.
- **Unclaimed by-use shares wait forever.** Release by use is per entry and anyone may call it; an entry nobody releases
  keeps its share in the bounty. The spec says nothing on how long a share waits for its entry.
- **A graduation that can never succeed freezes the coin**: no buy and no sale. The graduation stage must make every
  accepted buy leave a seedable pool (Clank checks the v4 per-tick bound on each trade), or the owner must decide that
  sales reopen a sold-out curve.
- **`coin.curve` says the fee goes "to the platform"**, while `decide.one-part-to-stake` says the platform takes no
  share of a detail fee and `build.clank` says no owner anywhere. Both can hold (a trade fee is not a detail fee), but
  "the platform" needs an address and a decision (Q3).
- **`coin.claims` says "Merkle root" and `coin.holders-share` says "running sum"** (brief Q1). The interfaces follow the
  running sum.
- **`params.toml` still describes `route_coin.unstake_delay` as "unstaking takes this long"**, though `rank.exit-delay`
  makes it the client's default. The interfaces treat it as the default fetch delay.
- **`GRADUATION_GAS` is a number with no parameter.** It is a deployment constant, to be measured once graduation exists.
- **The model's `quoteSell` cap never binds** in any reachable state (`every_curve_can_pay_its_holders`); it is kept
  because `coin.curve` requires it.
