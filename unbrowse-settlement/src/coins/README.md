# Route-coin contracts

The route-coin design of 10 November 2026 (`protocol/spec/06-route-coins.md`, `04-fees.md`, `05-ranking.md`,
`08-bounties.md`), built against the Quint model `spec/coins/coins.qnt` (module `coins_current`). This first stage is
the interfaces for the whole set, the coin and its curve. Staking, the fetch, bounties and graduation come next, behind
the interfaces in `ICoins.sol`.

| File | What it is |
|---|---|
| `ICoins.sol` | `IRouteCoins`, `ICoinGraduation`, `ICoinStakes`, `ICoinFetch`, `ICoinBounties`, and `ICoinSettlement` (the `LeanSettlement` views the coins call: `entry`, `controllerOf`, `epoch`). Each function names the spec rule it implements. |
| `CoinMath.sol` | The curve's arithmetic: Clank's quotes (`lib/clank`, MIT, byte for byte) fed the deployment's numbers, with the buy that sells the curve out composed as the model's `quoteBuy` does. |
| `RouteCoin.sol` | OpenZeppelin 5.7 `ERC20`, cloned per entry at `CREATE2(RouteCoins, salt = entryId)` with the entry id as its only immutable argument. The whole supply is minted once, to the curve. No owner, mint, burn, pause, fee or hook. |
| `RouteCoins.sol` | The factory and every coin's curve: launch, buy, sell, the snipe tax, the trade fee, the price cumulative, the sold-out state and the graduation hook. No owner, admin, pause, expiry or refund. |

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

## Brief Part 3: what covers each item

Tests are in `test/coins/`: `RouteCoins.t.sol` (unit), `RouteCoinsFuzz.t.sol`, `RouteCoinsInvariants.t.sol`,
`RouteCoinsAttacks.t.sol`, `RouteCoinsModel.t.sol`.

| # | Item | Here | Covered by |
|---|---|---|---|
| 1 | Curve rounding direction | yes | `testFuzz_a_buy_rounds_for_the_curve`, `testFuzz_a_sale_rounds_for_the_curve`, `testFuzz_buy_then_sell_never_profits`, `invariant_every_curve_can_pay_its_holders` (the brief's `invariant_curve_unb_covers_every_sale`, under the model's name), `invariant_the_curve_product_never_falls`, `invariant_unb_is_conserved`, the model tests |
| 2 | Virtual reserves and forced graduation | in part | Virtual reserves are immutables; graduation is a function of the sold-out state and pays nobody: `test_a_forced_fill_gains_nothing_from_graduation`, `test_a_graduation_that_fails_leaves_the_buy_standing_and_anyone_retries`. The brief's "fill, graduate and sell in one transaction nets ≤ 0" needs the pool: graduation stage |
| 3 | Sniping and bundled buys | yes | `test_snipe_tax_falls_from_half_to_nothing_over_five_minutes_and_is_burned`, `test_every_buy_in_the_window_pays_the_tax_even_bundled`, `test_the_launch_buy_pays_no_snipe_tax`, `testFuzz_the_snipe_tax_falls_evenly`, `test_model_snipe_tax_by_minute`, `test_model_snipe_buy_burns_half` |
| 4 | Sandwiching the fetch's swap and buy | no: `CoinFetch` | `buy` takes a minimum and a deadline, and `observe` gives a manipulation-weighted price; the fetch's on-chain bound is `CoinFetch`'s. See "Found in the brief" below |
| 5 | Reentrancy | token and graduation paths | `test_reentry_through_the_token_is_refused_everywhere` (all six entry points, from inside a buy and a sale), `test_a_graduation_that_re_enters_is_refused`, `test_coins_reach_a_contract_without_calling_it`, `test_graduate_refuses_a_trading_coin_and_graduate_from_buy_refuses_callers`. The v4 unlock callback and hook: graduation stage |
| 6 | Pool initialised early at a wrong price | no: graduation stage | the init-guard hook |
| 7 | Donation griefing | yes | `test_donations_change_nothing`; the invariant handler donates UNB and coins and `invariant_unb_is_conserved`, `invariant_coin_supply_is_fixed` keep their books |
| 8 | Forcing, blocking or failing graduation | the hook | `test_a_graduation_that_fails_leaves_the_buy_standing_and_anyone_retries`, `test_a_graduation_that_burns_its_gas_leaves_the_buy_standing`, `test_a_filling_buy_without_gas_for_graduation_reverts_low_gas`, `test_a_launch_buy_that_sells_the_curve_out_graduates_at_launch`, `invariant_a_sold_out_curve_holds_only_the_held_back_coins`. Checking on every buy that the pool can be seeded (Clank's per-tick bound) is the graduation stage's |
| 9 | LP-lock bypass | no: graduation stage | |
| 10 | Fee-on-transfer and rebasing tokens | yes | `test_a_fee_on_transfer_unb_is_refused_on_the_first_pull` (every UNB pull checks the amount received); `test_the_coin_is_a_plain_erc20` |
| 11 | Reward-per-share inflation | no: `CoinStakes` | `ICoinStakes.payHolders` is over the fixed supply, as the item asks |
| 12 | Stake just before a payout | no: `CoinStakes` | `ICoinStakes.Lot` keeps `pending` coins and `pendingFrom` |
| 13 | Dust and DoS on lots | no: `CoinStakes` | lots are one per exit delay per coin, so a wallet has at most `MAX_LOTS`; only the fetch and bounty contracts `stakeFor` |
| 14 | Unstake delay bypassed by transfer | no: `CoinStakes` | |
| 15 | CREATE2 squatting and front-running | yes | `test_launch_refuses_anyone_else`, `test_a_front_run_launch_reverts_and_the_contributor_still_launches`, `test_a_squatters_clone_lands_elsewhere_and_cannot_mint`, `test_the_coin_lands_where_predicted_and_nowhere_else`, `test_funds_sent_to_the_coin_address_first_do_not_block_its_launch`, `test_only_the_factory_mints_and_only_once`, `test_an_entry_launches_once` |
| 16 | Signature replay | does not apply | these contracts take no signed message |
| 17 | Voucher double-spend | does not apply | Settlement's `spentLine`; one line is one `onLine` call (fetch stage) |
| 18 | USDC decimals | does not apply | the curve is UNB only; the interfaces state USDC in 6 decimals |
| 19 | Bounty limit front-running | the quote it needs | `quoteUnbForCoins` is the least UNB that buys a given number of coins: `testFuzz_quote_unb_for_coins_is_the_least_that_buys_them`. The fill at the limit is `CoinBounties`' |
| 20 | Bounty dust fills, cancelling, wash release | no: `CoinBounties` | |
| 21 | Buy-and-burn sandwiching | the tax side | the snipe tax burns UNB with no swap (`test_snipe_tax_falls_…`, `test_a_unb_without_burn_sends_the_tax_to_the_dead_address`); `burnBatch` is untouched |
| 22 | Self-payment and wash loops | does not apply | the curve pays nobody for a trade; Settlement and `CoinFetch` |
| 23 | Cheap griefing of others' funds | yes | `invariant_no_stranger_lowers_anothers_holdings` (a stranger calls every function with random arguments), `test_no_call_takes_from_a_wallet_but_its_own`, `test_trade_fees_accrue_to_the_one_recipient_who_withdraws_them`. No transition happens after silence: only a buy sells a coin out |
| 24 | Claim gas around a try | the filling buy | `test_a_filling_buy_without_gas_for_graduation_reverts_low_gas`. The claim's own guard is `CoinFetch`'s |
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
  later result; `payHolders` divides by the fixed supply.
- `ICoinFetch.onLine` is called after Settlement has transferred the USDC; it must never revert the claim (park per
  coin and payer, `completeBuy` by anyone), and owes `coin.split`'s fallback to the contributor by pull.
- Prices are UNB per coin scaled by 1e18 everywhere (`priceOf`, `observe`, `ICoinBounties.Bounty.limitPrice`).

## Found in the brief, the spec or the model

- **Brief Part 3 item 4's test can't be met by its mitigation.** A price stored at the first touch of each block stops a
  push in the claim's own block, but the test pushes in block N and claims in N+1, where that stored price is the pushed
  one. `CoinFetch` needs a windowed reference for the coin like the UNB pool's `Twap` (900 blocks, 1% drift), and that
  window is a number `params.toml` doesn't have.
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
