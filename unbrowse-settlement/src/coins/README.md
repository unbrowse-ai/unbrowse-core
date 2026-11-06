# Route coins: the second contract design

`src/lean/` is the current design: UNB staked on routes, a route pool, the bond and its withholding. `src/coins/` is the
route-coin design of spec §101 (unbrowse-ai/unbrowse-route-coins, `protocol/spec/06-route-coins.md` and
`08-ranking.md`): one coin per entry, launched by a bounty or its lister, staked to earn from the entry's paid calls,
with picks following security. The two are separate deployments. A network runs one or the other, and its network file
says which (`economy`: `stake` or `coins`).

The coin design keeps the lean contracts that aren't about money: `Listings` (signed listings and credit), `Domains`
(escrow and site proofs), `FailureCap` (free failures), and `RouteStakes` with its `FraudCourt` (the court's books,
takedowns and each contributor's payers). `RouteStakes` is deployed only for those; its route pool is passed nothing.

## The contracts

| Contract | What it is |
|---|---|
| `CoinSettlement` | `LeanSettlement` with the route-coin split in place of the route pool and the bond's withholding. Of each site line's contributor share `c`, 35% stays with the credited contributor (`LISTER_CUT_BPS`, `route_coin.lister_cut`), 10% goes to the platform (`PLATFORM_CUT_BPS`), and the rest to the coin's staked, checked holders through `CoinStakes.take`; with no coin, or no staked and checked coins, the contributor is paid it. Every claimed site line is reported to `CoinStakes.line`. Everything else (deposits, agent keys, vouchers, claims, the five-way split, skill lines, escrow, vesting, the burn batch) is the lean design's, unchanged |
| `RouteCoins` | Every coin's curve. `launch` clones the coin at `CREATE2(RouteCoins, salt = entryId)` and makes its first buy, by the bounties contract or the entry's credited contributor only. `buy`/`sell` on a constant-product curve against UNB with virtual reserves (`CoinMath`), 1% trade fee to the platform, a snipe tax of 50% falling to 0 over 5 minutes to the burn, a deadline and a minimum on every trade. The buy that sells the curve's 78% graduates the coin (anyone may retry `graduate`). A coin not graduated in 30 days stops trading; `expire` then `redeem` pays holders their pro-rata share of the curve's UNB. It keeps each coin's time-weighted price for security |
| `CoinPools` | Graduated coins' Uniswap v4 pools against UNB. It is the pools' hook (only it may open a pool keyed to it, so nobody opens a coin's pool at a false price first; after each swap it reports the price) and the owner of each pool's one full-range position, which no code here can remove. `collect` sends the position's fees to the coin's stakers. `swap` is a convenience over the PoolManager |
| `CoinStakes` | Staking (24-hour unstaking, earning nothing meanwhile), checks (R6.8) that count toward security for 7 epochs, each wallet's latest outcome per entry (R8.2), each wallet's record of paid checks (R8.3), and three running sums per coin (USDC from calls, UNB and coins from pool fees), so no write loops over holders. `security(entryId)` computes `(Σ √s_i)²` in a view |
| `CoinBounties` | Bounties in UNB for a site. The poster's own passed, paid call on an entry of that site, naming the bounty, approves it (`named`, from Settlement). The poster or the lister then `execute`s it: the bounty launches the coin or buys it, and the coins are staked half for the lister and half for the poster, both counted as checked. Unapproved by its deadline, or approved for a coin that expired, it goes back |
| `RouteCoin` | The coin: a fixed-supply ERC-20 clone with no owner, mint, burn or hook |
| `CoinMath` | The curve's arithmetic, from Clank |

## What came from Clank, and what changed

The curve, the graduation and the locked position follow Clank's launch contracts (MIT), recovered byte for byte with
an audit in [lalalune/daosfun-source](https://github.com/lalalune/daosfun-source) (`clank/`). Kept: the 780M/220M split
whose virtual coin reserve makes the curve's last price the pool's opening price, rounding that favours the curve, the
terminal partial fill with its refund, the decaying snipe tax, graduation tried on the filling buy, a full-range v4
position nobody can withdraw, and a hook that stops anyone else opening the pool.

Changed:

- **The audit's two findings are fixed.** Every trade names a deadline (CL-03). A launch that never graduates refunds
  its holders from the curve; Clank's sends failed launches' reserves to its owner (CL-02).
- **No owner anywhere.** Clank's factory and hook have owners; nothing here does (R10.3).
- **One contract for the pool side.** Clank uses a graduation executor, a locker, an initialisation hook and a
  PositionManager NFT through Permit2. `CoinPools` is the hook, the position's owner and the fee collector, and talks
  only to the PoolManager.
- **No free coins.** Every coin is bought; a bounty's buy is split between lister and poster (spec §101 item 2).
- **Fees go to stakers, not a creator.** The pool's fees go to the coin's staked, checked holders (R6.5).
- **A price for the rank.** Each coin has a time-weighted price, on the curve and in its pool, for security (R8.1).

The Solana DAO program in the same repository (its redemption and fee-share code, and its audit's BM-1 unbound-pool
finding) shaped two choices: a coin's pool is bound to the coin by its key and hook, and refunds come only from the
coin's own curve.

## Deploying

Order, with addresses predicted by the deployer's nonce (`test/coins/RouteCoins.t.sol` `_deployCoins`, and the node's
`chain::deploy_as`): the leak verifier; `RouteStakes` and `Domains`, naming Settlement; `CoinStakes`; `CoinBounties`;
`RouteCoins`, which makes `CoinPools` at a CREATE2 salt mined so its address carries exactly the hook flags
`(1 << 13) | (1 << 6)`; then `CoinSettlement`, which checks that the route stakes, the domains, the bounties and the coin
stakes all name it.

`CoinPools` needs a Uniswap v4 PoolManager. Arc mainnet has one (UNB's own pool trades there), and its network file
names it. Tests and the private devnet deploy v4-core's own, built in its own profile because it pins solc 0.8.26:

```sh
FOUNDRY_PROFILE=v4 forge build      # out-v4/PoolManager.sol/PoolManager.json
forge test --match-path 'test/coins/*'
```

`lib/v4-core/UPSTREAM` records the vendored v4-core files and their licences: the interfaces, types and libraries are
MIT, and PoolManager is BUSL-1.1, compiled here only for tests and the devnet, never deployed on a live network. Lewis accepted this
on 6 November 2026.

## Open

- **Checks lapse after 7 epochs (`CHECK_EPOCHS`, proposed).** A payer pays an entry once (§77) and runs the kept body
  free after, so a staker's later failures never reach the chain, and R8.2's "latest call failed" could only ever see a
  failed first fetch. Instead each wallet's check counts toward security for `CHECK_EPOCHS` after the passed line (or
  bounty) that made it. A lister's check renews with every passed paid call another identity makes to its route. A
  staker's node calls the entry again, paid, before its check lapses (`recheck_pass`, reads with default inputs only).
  A broken route's call can't pass, so its stakers stop counting without anyone reporting, and a node that skips its
  re-checks only loses its own share of security. `noteFailed` still records a failed line within the free-failure
  cap, which drops the wallet at once; nobody has to submit it for the window to work.
- **Stake age with top-ups.** A wallet's `since` is the stake-weighted time it staked, so a top-up delays its whole
  stake's age in proportion, rather than ageing each lot on its own.
- **Snipe tax to the burn.** R6.6 sends the tax to the burn buffer, which holds USDC; the tax is UNB, so it is burned
  directly.
- **Vesting.** Claims still vest 14 epochs, as in the lean design; whether they should with no bond is OPEN (R3.27).
