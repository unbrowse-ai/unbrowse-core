// -*- mode: Bluespec; -*-
/**
 * Route coins, spec-first: the contracts of spec §101 and §103 as state and actions, with an attacker.
 *
 * Sources, in the order they win when they disagree (README, "Where the sources disagree"):
 *   1. unbrowse-graph c10c1ae (INDEX.md): node ids are cited next to each action and invariant;
 *   2. the route-coins fork 81447c3 (branch docs/route-coins-design-2026-11-05): protocol/spec/06-route-coins.md
 *      R6.1-R6.11, 08-ranking.md R8.1-R8.4, protocol/params.toml [route_coin] and [rank], notes/unb-spec.md §101, §103;
 *   3. core #236 (src/coins/, 36a0923a6), read only, for how a rule is built where 1 and 2 are silent.
 *
 * Chain side: one coin per key (`coin.per-entry`), launched by its credited lister's own buy or by a bounty's
 * approval (`coin.launch`, `coin.bounty-launch`), traded on a constant-product curve against UNB with virtual reserves
 * and a snipe tax (`coin.curve`, `coin.snipe-tax`), the curve being the coin's permanent market (no graduation since
 * 11 Nov 2026; `coins_graduation` keeps the locked UNB pool of `coin.graduate` as a comparison), never expiring
 * (`coin.no-expiry`), staked with an unstake delay (`coin.stake`), earning USDC from paid calls once checked
 * (`coin.check`, `coin.split`, `coin.claims`). Client side: security as the rank, as Lewis set it on 9 Nov 2026
 * (`rank.counted-stake`; identity weight from paid records and ERC-8004 reputation, collateralised stake, and the
 * time-weighted market cap, S = √(Q·M)); seeding is ordinary client behaviour, not a rule (Lewis, 9 Nov 2026).
 *
 * One more module tries Lewis's bounty proposal of 9 Nov 2026: BOUNTY_DEV_BUY.
 *
 * The attacker owns three wallets, A1, A2 and A3 (one controller, three ERC-8004 identities, R1.14). Its moves: dust
 * buys, launches and bounties; posting a bounty and listing the entry it approves; copying a body (exact or near);
 * wash trades and wash calls; splitting stake across its identities and qualifying them (`rank.identity`); buying
 * rank; sniping; leaving ahead of a break it knows of; equivocating; seeding without holding.
 *
 * Four switches compare the open choices Lewis named (README, "Switches"):
 *   GRADUATION       off: the design since 11 Nov 2026, the fork's §102 item 1: the curve is the permanent market, no
 *                    held-back supply, no pool ("okay drop it then if comparison holds"). on: `coin.graduate`, only in
 *                    `coins_graduation`, the comparison.
 *   KEY_BY_ROUTE     off: a coin per content identifier (`coin.per-entry`). on: a coin per route hash H(d‖m‖u‖σ)
 *                    shared by every entry of that route (`open.coin-key`; Lewis, 8 Nov: "it should be the hash that the
 *                    curve is for").
 *   DEV_BUY_DEFAULT  on: listing launches the coin with a buy of 1% of the lister's UNB (`open.coin-dev-buy-default`).
 *                    Since 11 Nov 2026 this is the node's default (`decide.dev-buy-default-on`), a client default the
 *                    lister can turn off, so `coins_current` keeps it off and `coins_dev_buy` models it on.
 *   FRAUD_PROOFS     on: a proof of equivocation ends the listing (`open.coin-fraud`). off: `fraud.none`.
 *
 * Units (all integers, the contracts' own rounding):
 *   coins: one unit is 1,000 coins, so route_coin.supply = 1,000,000 units;
 *   UNB:   one unit is 10,000 UNB, so route_coin.virtual_unb = 3,000 units;
 *   USDC:  abstract units; a listed price of 100 splits as R4.1 does at any scale;
 *   time:  minutes; an epoch is 1,440 (R0.7).
 */
module coins {
  // ───────────────────────────────────────────── switches (README, "Switches")

  /// `coin.graduate` on; off is the fork's §102 item 1 (no holdback, no pool).
  const GRADUATION: bool
  /// `open.coin-key`: false keys a coin by the entry's content identifier (`coin.per-entry`), true by the route's hash.
  const KEY_BY_ROUTE: bool
  /// `open.coin-dev-buy-default`: listing launches the coin with a buy of 1% of the lister's UNB.
  const DEV_BUY_DEFAULT: bool
  /// `open.coin-fraud`: a proof of equivocation ends the listing; false is `fraud.none`.
  const FRAUD_PROOFS: bool
  /// PROPOSAL (Lewis, 9 Nov 2026: "can bounty be dev buy level? -sorta like a credit based"): while an open bounty names
  /// a site, its entries' coins launch only through it, as a tax-free first buy at the curve's floor; a bounty for a
  /// coin that already trades buys at market (Lewis dropped the slicing on 9 Nov 2026).
  const BOUNTY_DEV_BUY: bool
  /// The rest of the network (10 Nov 2026), as this many other entries and wallets (each paying BG_PAYOUT to holders a
  /// window, each with a paid record of BG_RECORD). The network-wide medians read them.
  const NET: int
  /// The first fetch buys the coin (Lewis, 10 Nov 2026: "yes first fetch buys the coin. lets do that"): the contributor
  /// share of a paid line is swapped to UNB and buys the entry's coin for the payer, on the curve or in the pool. No
  /// lister cut, no platform cut of it, no USDC to holders. False is the split of 9 Nov.
  const FETCH_BUYS: bool
  /// A bounty is a limit order (Lewis, 10 Nov 2026: "3 is good"): its poster names the most it pays per coin, and a buy
  /// above that doesn't fill. It replaces the opt-in and the locked launch coins. False keeps those.
  const BOUNTY_LIMIT: bool
  /// A staker chooses its own exit delay, and its stake counts in rank by delay/(delay + the network's median delay).
  /// It replaces the fixed unstake delay and the stake age. False keeps those.
  const CHOSEN_EXIT: bool
  /// The window the rank's price average runs over, in minutes (4,320 until 10 Nov 2026).
  const RANK_WINDOW: int
  /// FETCH_BUYS: the coins a fetch buys are staked for the payer at once, with a day's exit delay, so every user is a
  /// verifier: its stake counts while its own latest call passed (`rank.counted-stake`) and stops the moment one fails.
  const FETCH_STAKES: bool
  /// The rank without the identity weight: Q is the last-out value of the counted stake, whoever holds it.
  const NO_WEIGHT: bool
  /// FETCH_BUYS (Lewis, 10 Nov 2026: "i loike the design yes"): a fetch pays the stake that was there before it, then
  /// buys with the rest. Every coin of the fixed supply earns the same part of the contributor share. Counted, earning stake is
  /// paid its coins' part in USDC; the part of every other coin (unsold on the curve, unstaked, or staked by a holder
  /// whose own call failed) buys the coin for the payer. False is all of it buying.
  const FETCH_PAYS: bool
  /// Bond and slashing (11 Nov 2026, README "Bond, slashing and griefing"). BOND: UNB units a lister locks when it
  /// lists, held for the listing's life (0 is `bond.none`, the design). SLASH: what a fault takes, "none" (`fraud.none`,
  /// the design), "bond" (the lister's bond) or "stake" (STAKE_SLASH_BPS of every staked and unstaking coin of the
  /// entry, whoever holds it). A fault is a proof of equivocation (FRAUD_PROOFS) and, with SLASH_ON_REPORTS, failure
  /// reports from REPORT_QUORUM wallets, which the chain can't check (R3.17: `passed` is the payer's signed flag).
  const BOND: int
  const SLASH: str
  const SLASH_ON_REPORTS: bool

  // ───────────────────────────────────────────── parameters (protocol/params.toml, values as proposed)

  pure val BPS = 10000
  /// `param.route_coin.supply` (route_coin.supply = 1e9 coins), in units of 1,000 coins.
  pure val route_coin_supply = 1000000
  /// `param.route_coin.curve_share` (0.78), in bps.
  pure val route_coin_curve_share = 7800
  /// `param.route_coin.virtual_unb` (30M UNB), in units of 10,000 UNB.
  pure val route_coin_virtual_unb = 3000
  /// `param.route_coin.trade_fee` (0.01), in bps.
  pure val route_coin_trade_fee = 100
  /// `param.route_coin.snipe_window` (5 minutes).
  pure val route_coin_snipe_window = 5
  /// `param.route_coin.snipe_start` (0.5), in bps.
  pure val route_coin_snipe_start = 5000
  /// `param.route_coin.unstake_delay` (24 hours), in minutes.
  pure val route_coin_unstake_delay = 1440
  /// `param.route_coin.lister_cut` (0.35), in bps of the contributor share.
  pure val route_coin_lister_cut = 3500
  /// `param.route_coin.platform_cut` (0.10), in bps of the contributor share.
  pure val route_coin_platform_cut = 0   // superseded by `decide.one-part-to-stake`
  /// `param.route_coin.bounty_lister_share` (0.5), in bps.
  pure val route_coin_bounty_lister_share = 5000
  /// The fork's `param.rank.price_window` (72 hours), in minutes; the first-round scenarios and two finding invariants
  /// still wait this long. The parameter is 24 hours since 11 Nov 2026: `coins_current` prices rank over `RANK_WINDOW = 1440`.
  pure val rank_price_window = 4320
  /// `param.rank.stake_age` (72 hours), in minutes.
  pure val rank_stake_age = 4320
  /// `param.rank.identity_window` (720 hours), in minutes.
  pure val rank_identity_window = 43200
  /// `param.rank.identity_checks` (10).
  pure val rank_identity_checks = 10
  /// `param.rank.identity_routes` (3).
  pure val rank_identity_routes = 3
  /// R4.1's shares (`param.fees.*`, adopted): contributor 55%, website 30%, server 5%, platform 5%, burn the remainder.
  // `decide.one-part-to-stake` (Lewis, 10 Nov 2026): the route gets 65%, the site 30%, the burn 5%; nothing to the
  // server or the platform. (This spec ran the earlier 55/30/5/5/5 until late on 10 Nov.)
  pure val fees_contributor = 6500
  pure val fees_website = 3000
  pure val fees_server = 0
  pure val fees_platform = 0
  /// R0.7: one epoch, in minutes.
  pure val EPOCH = 1440
  /// The pool's swap fee: v4's 1% tier, as #236's CoinPools.FEE (no graph value; README, disagreements).
  pure val POOL_FEE = 100
  /// The default dev buy's share of the lister's UNB (`open.coin-dev-buy-default`: "1% of their balance").
  pure val DEV_BUY_SHARE = 100
  /// A bounty's deadline, which its poster names (R6.3 sets no value): three days here.
  pure val BOUNTY_WINDOW = 4320
  /// Prices are scaled by this in the time-weighted price.
  pure val PS = 1000000000
  /// A stake whose sale would return at most this much UNB (2 units, 20,000 UNB) is dust (`dust_stake_never_takes_the_holders_pot`).
  pure val DUST_UNB = 2
  /// USDC units per UNB unit, read from UNB's pool (a constant here).
  /// UNB's opening price in the swap pool, USDC units per UNB unit. Scenario arithmetic that has no world to read
  /// uses it; the rules read the pool (`unbSpot`, `swapOut`).
  pure val UNB_PRICE = 1
  pure val BG_PAYOUT = 30
  pure val BG_RECORD = 100
  /// The network's median exit delay (CHOSEN_EXIT), fixed in the model at a day; and the delays a staker may choose.
  pure val BG_DELAY = 1440
  pure val EXIT_DELAYS = Set(60, 1440, 10080)
  /// A bounty released by use releases at most this much per USDC paid: 5%, the burn's share, which is all a washer
  /// that owns the site and the stake can't get back (Lewis, 10 Nov 2026: "ok drop it", from the 15.5% he had set on the
  /// 55/30/5/5/5 split).
  pure val USE_MATCH = 500
  /// A slash pays its prover (or reporter) this share and burns the rest; a stake slash takes this share of each stake;
  /// failure reports from this many wallets are a fault when SLASH_ON_REPORTS is on.
  pure val SLASH_REWARD = 5000
  pure val STAKE_SLASH_BPS = 5000
  pure val REPORT_QUORUM = 2

  /// The coins held back for graduation (1 − curve_share of supply), none without graduation (§102 item 1).
  val HELD = if (GRADUATION) route_coin_supply * (BPS - route_coin_curve_share) / BPS else 0
  /// The virtual coin reserve, HELD² / (CURVE − HELD), so the curve's last price is the pool's first (R6.4, CoinMath).
  val VC = if (GRADUATION) HELD * HELD / (route_coin_supply - 2 * HELD) else 0

  // ───────────────────────────────────────────── actors and entries

  /// L lists b1 and S lists b3 (honest contributors; S is also a serving node), P posts bounties, U uses and trades.
  pure val HONEST = Set("L", "P", "U", "S")
  /// One attacker, three identities.
  pure val ATTACKERS = Set("A1", "A2", "A3")
  pure val WALLETS = HONEST.union(ATTACKERS)
  pure def controller(x: str): str = if (ATTACKERS.contains(x)) "A" else x
  /// Bodies (content identifiers, R2.4). b1n is a near copy of b1: another body for the same route.
  pure val CONTENTS = Set("b1", "b1n", "b2", "b3", "b4")
  pure val ROUTES = Set("r1", "r2", "r3", "r4")
  pure def routeOf(e: str): str =
    if (e == "b1" or e == "b1n") "r1" else if (e == "b2") "r2" else if (e == "b3") "r3" else "r4"
  /// Bodies the attacker can build itself: the near copy and two routes of its own.
  pure val ATTACKER_BUILDS = Set("b1n", "b2", "b4")
  /// Every key a coin can have: a content identifier, or a route hash with KEY_BY_ROUTE.
  pure val KEYS = CONTENTS.union(ROUTES)
  /// `coin.per-entry` / `open.coin-key`: the key an entry's coin is deployed at (CREATE2 salt).
  def coinKey(e: str): str = if (KEY_BY_ROUTE) routeOf(e) else e
  pure val UNB_ACCOUNTS = WALLETS.union(Set("platform", "burned", "bounties", "stakes", "swap", "bonds"))
  pure val USDC_ACCOUNTS = WALLETS.union(Set("platform", "website", "burnBuffer", "stakes", "swap"))
  pure val COIN_HOLDERS = WALLETS.union(Set("stakes", "bounties"))
  pure val BUYS = Set(2, 30, 300, 3000, 8000)
  pure val BOUNTY_SIZES = Set(2, 300, 3000)
  pure val TICKS = Set(1, 2, 60, 1440, 4320)

  pure val UNB0: str -> int = Map(
    "L" -> 300, "P" -> 3000, "U" -> 9000, "S" -> 300, "A1" -> 12000, "A2" -> 300, "A3" -> 300,
    "platform" -> 0, "burned" -> 0, "bounties" -> 0, "stakes" -> 0, "swap" -> 100000, "bonds" -> 0)
  /// "swap" is UNB's pool against USDC: constant product, opening with SWAP_USDC0 USDC against its 100,000 UNB, so UNB
  /// opens at UNB_PRICE and its price moves with every fetch (a buy) and every trade in it (10 Nov 2026; it was a
  /// fixed rate before).
  pure val SWAP_USDC0 = 100000
  pure val TOTAL_UNB = 125200
  pure val ATTACKER_UNB0 = 12600
  pure val USDC_EACH = 100000
  pure val TOTAL_USDC = 800000
  pure val ATTACKER_USDC0 = 300000

  // ───────────────────────────────────────────── state

  /// An entry as the chain and the network know it. `lister` is the credited contributor (R2.18), "" before any
  /// listing; `listers` every wallet that listed the body (copies). `breakAt` is a break the attacker knows is coming.
  type Entry = {
    route: str, price: int, lister: str, listers: Set[str], listedAt: int,
    live: bool, broken: bool, brokeAt: int, breakAt: int, equivocated: bool,
  }
  type Snap = { t: int, p: int }
  /// A coin's curve and, once graduated, its pool and locked position.
  type Coin = {
    launched: bool, launchedAt: int, launcher: str, entry: str,
    curveUnb: int, curveCoins: int,
    graduated: bool, poolUnb: int, poolCoins: int, k0: int, feeUnb: int, feeCoins: int, dustCoins: int,
    snaps: List[Snap],
    // The lister's own launch (Lewis, 9 Nov 2026): whether it opted in to bounties, the coins it bought, what it paid,
    // and how many of those coins a bounty may still buy at that cost.
    optIn: bool, launchCoins: int, launchCost: int, launchLeft: int,
    // Coins a stake slash burned (SLASH = "stake"): out of circulation for good.
    burnt: int,
  }
  /// A lot of staked coins: when it was staked (for `rank.stake_age`) and the epoch it earns from (R6.7).
  type Lot = { n: int, since: int, earnFrom: int, delay: int }
  type Position = { lots: List[Lot], unstaking: int, readyAt: int, owedUsdc: int, owedUnb: int, owedCoins: int }
  /// A wallet on an entry: its check (`coin.check`), whether its latest paid call passed (`rank.counted-stake`),
  /// whether it has paid the entry (`assume.pay-once`), when its last passed paid call was, and when its last counted
  /// one was (passed, paid at the listed price, served by another identity: R4.33, R6.8).
  type Standing = { checked: bool, latestPassed: bool, paid: bool, lastPassAt: int, lastCountedAt: int }
  /// One counted paid batch in a wallet's record: when, on which route, how many lines, the USDC paid, and the entry's
  /// lister (the rank weight counts only USDC paid on other wallets' entries).
  type LineRec = { t: int, route: str, entry: str, n: int, usdc: int, lister: str }
  /// A bounty: "open", "approved" (confirmed early), "released" (released by use at its deadline), "kept" (settled, and
  /// still holding a share for an entry that a later settle fills; `amount` is then what it holds) or "refunded".
  /// `limit` is the most its poster pays per coin, fees and tax included, scaled by PS; 0 is no limit (BOUNTY_LIMIT).
  type Bounty = { poster: str, site: str, amount: int, postedAt: int, deadline: int, state: str, entry: str, limit: int,
                  kept: str -> int }   // UNB a release by use reserved for an entry and its limit hasn't filled yet
  type World = {
    time: int,
    unb: str -> int,
    usdc: str -> int,
    entries: str -> Entry,
    coins: str -> Coin,
    bal: str -> (str -> int),
    pos: str -> (str -> Position),
    standing: str -> (str -> Standing),
    records: str -> List[LineRec],
    bounties: List[Bounty],
    dustUsdc: int,
    dustUnb: int,
    seeding: Set[(str, str)],
    // ERC-8004 feedback (Arc's ReputationRegistry): by writer, the score (0 to 100) it gave each wallet it rated.
    feedback: str -> (str -> int),
    // By entry, the USDC its paid calls paid its coin's holders, and when (the rank's use factor).
    holderPaid: str -> List[{ t: int, usdc: int }],
    // BOND: by entry, the UNB its lister has locked; and the entries a fault has slashed.
    bonds: str -> int,
    slashedEntries: Set[str],
  }

  /// What went wrong, as it happened; each is the breach of the invariant named next to it.
  type Ghost = {
    pickedUnranked: bool,       // the_pick_follows_rank_outside_its_exploration_share
    paidUnchecked: bool,        // no_holder_paid_without_checked_stake
    splitOff: bool,             // the_split_adds_up_to_the_fee
    lpDrained: bool,            // the_lp_lock_is_never_withdrawn
    copyLaunched: bool,         // an_exact_copy_never_launches_a_second_coin
    refundAfterUse: bool,       // a_bounty_whose_poster_used_the_route_pays_out
    refundAfterOwnUse: bool,    // a_bounty_its_poster_called_is_never_withdrawn
    steered: bool,              // wash_calls_never_steer_a_bounty
    costAboveMarket: bool,      // a_bounty_never_pays_a_lister_above_market
    selfCheck: bool,            // a_check_comes_from_another_controller
    dustPot: bool,              // dust_stake_never_takes_the_holders_pot
    paidAboveSize: bool,        // a_stake_earns_in_proportion_to_its_size
    exitAhead: bool,            // no_exit_ahead_of_a_known_break
    snipeUntaxed: bool,         // a_snipe_pays_its_tax
    saleRaisedRank: bool,       // a_sale_never_raises_rank
    brokenFellOnSale: bool,     // witness_never_a_sale_lowers_a_broken_routes_rank
    honestTraded: bool,         // an honest wallet chose to trade a coin (no_attacker_nets_unb_from_honest_non_traders)
    attackerUsdcFromHonest: int,// USDC honest payers' lines paid to attacker wallets
    attackerGrantUnb: int,      // UNB honest bounties spent on coins granted to attacker listers
    // Bond and slashing (11 Nov 2026), in UNB units at what the slashed coins would sell for:
    honestSlashed: int,         // taken from honest wallets (no_honest_wallet_is_slashed)
    attackerSlashed: int,       // taken from attacker wallets
    attackerRewards: int,       // paid to attacker wallets as provers or reporters
    rewardToFaulty: int,        // paid to a prover of the faulty lister's own controller (a_fault_proof_never_pays_the_faulty_side)
    slashCount: int,
    freeBodies: int,            // bodies kept from fetches marked failed (`open.fail-keep-body`)
  }
  /// What an honest wallet holds, by quantity, and the longest exit delay among its lots of each coin: the generic
  /// griefing invariants compare it before and after each step.
  type Hold = { usdc: int, unb: int, coins: str -> int, delay: str -> int }
  type Sys = { w: World, g: Ghost }
  /// The step just taken, for the trace and its replay.
  type Act = { kind: str, who: str, entry: str, key: str, n: int, ok: bool, note: str }

  var world: World
  var ghost: Ghost
  var last: Act
  /// The honest wallets' holdings before the step just taken (no_holding_falls_by_anothers_act).
  var prev: str -> Hold

  // ───────────────────────────────────────────── arithmetic

  pure def min(a: int, b: int): int = if (a < b) a else b
  pure def max(a: int, b: int): int = if (a > b) a else b
  pure def cdiv(a: int, b: int): int = (a + b - 1) / b
  /// ⌊√n⌋ by bisection (the rank's √, R8.1), for n < 2^62 (the simulator's integers are 64-bit).
  pure def isqrt(n: int): int =
    range(0, 34).foldl({ lo: 0, hi: min(n + 1, 2147483648) }, (st, i) =>
      if (st.hi - st.lo <= 1) st
      else {
        val mid = (st.lo + st.hi) / 2
        if (mid * mid <= n) { lo: mid, hi: st.hi } else { lo: st.lo, hi: mid }
      }).lo
  pure def epochOf(t: int): int = t / EPOCH
  /// The volume-weighted median (10 Nov 2026, replacing the plain means): the largest value such that the values at or above it hold at least half of the
  /// total. Dust can't move it; `bgN` background values of `bg` stand for the rest of the network.
  pure def vwMedian(vals: Set[(str, int)], bg: int, bgN: int): int = {
    val pos = vals.filter(t => t._2 > 0)
    val total = pos.fold(0, (a, t) => a + t._2) + bg * bgN
    val cands = pos.map(t => t._2).union(if (bgN > 0) Set(bg) else Set())
    cands.fold(1, (best, x) => {
      val ab = pos.fold(0, (a, t) => if (t._2 >= x) a + t._2 else a) + (if (bg >= x) bg * bgN else 0)
      if (2 * ab >= total and x > best) x else best
    })
  }
  pure def staked(p: Position): int = p.lots.foldl(0, (a, x) => a + x.n)
  /// What a position counts for in rank: with CHOSEN_EXIT, each lot by delay/(delay + the median delay), from the
  /// moment it is staked; without, the lots staked at least rank_stake_age ago.
  def agedOf(p: Position, now: int): int = p.lots.foldl(0, (a, x) =>
    if (CHOSEN_EXIT) a + x.n * x.delay / (x.delay + BG_DELAY) else if (x.since + rank_stake_age <= now) a + x.n else a)
  pure def earningLots(p: Position, ep: int): int = p.lots.foldl(0, (a, x) => if (x.earnFrom <= ep) a + x.n else a)
  /// Takes `n` coins off the newest lots, keeping the oldest (the holder-favourable order; the rules don't say).
  pure def takeNewest(lots: List[Lot], n: int): List[Lot] = {
    val keep = lots.foldl(0, (a, x) => a + x.n) - n
    val init: { left: int, out: List[Lot] } = { left: keep, out: [] }
    lots.foldl(init, (st, x) =>
      if (st.left <= 0) st
      else if (x.n <= st.left) { left: st.left - x.n, out: st.out.append(x) }
      else { left: 0, out: st.out.append({ ...x, n: st.left }) }).out
  }

  // ───────────────────────────────────────────── the curve and the pool (`coin.curve`, `coin.graduate`, `build.clank`)

  /// Sold out and waiting for `graduate` (R6.5).
  def isReady(c: Coin): bool = GRADUATION and c.launched and not(c.graduated) and c.curveCoins == HELD
  def isTrading(c: Coin): bool = c.launched and not(c.graduated) and not(isReady(c))
  /// UNB per coin, scaled by PS: the curve's virtual-reserve price, or the pool's.
  def spot(c: Coin): int =
    if (c.graduated) c.poolUnb * PS / c.poolCoins
    else (c.curveUnb + route_coin_virtual_unb) * PS / (c.curveCoins + VC)
  /// `coin.snipe-tax`: snipe_start at launch, falling evenly to nothing at snipe_window.
  def snipeTax(c: Coin, now: int): int =
    if (now - c.launchedAt >= route_coin_snipe_window) 0
    else route_coin_snipe_start * (route_coin_snipe_window - (now - c.launchedAt)) / route_coin_snipe_window

  type Quote = { out: int, used: int, fee: int, tax: int, net: int }
  /// A buy of `gross` UNB at tax `taxBps`, as CoinMath and RouteCoins._quoteBuy round it: outputs down, inputs and
  /// fees up; the buy that sells the curve out takes only the UNB it needs.
  def quoteBuy(c: Coin, gross: int, taxBps: int): Quote = {
    val totalBps = route_coin_trade_fee + taxBps
    val net0 = gross * (BPS - totalBps) / BPS
    val ur = c.curveUnb + route_coin_virtual_unb
    val cr = c.curveCoins + VC
    val sellable = c.curveCoins - HELD
    val out0 = net0 * cr / (ur + net0)
    val fill = out0 >= sellable
    val out = if (fill) sellable else out0
    val net = if (fill) cdiv(ur * out, cr - out) else net0
    val used = if (fill) min(gross, cdiv(net * BPS, BPS - totalBps)) else gross
    val cut = used - net
    val fee = min(cdiv(used * route_coin_trade_fee, BPS), cut)
    { out: out, used: used, fee: fee, tax: cut - fee, net: net }
  }
  /// A sale of `n` coins to the curve: never more than the curve's real UNB (`coin.curve`).
  def quoteSell(c: Coin, n: int): { out: int, fee: int, gross: int } = {
    val ur = c.curveUnb + route_coin_virtual_unb
    val cr = c.curveCoins + VC
    val gross = min(ur * n / (cr + n), c.curveUnb)
    val fee = cdiv(gross * route_coin_trade_fee, BPS)
    { out: gross - fee, fee: fee, gross: gross }
  }
  /// A pool swap, constant product on the position's real reserves, the fee kept for the position (R6.5).
  pure def poolOut(rin: int, rout: int, a: int): { out: int, fee: int } = {
    val fee = cdiv(a * POOL_FEE, BPS)
    { out: rout * (a - fee) / (rin + a - fee), fee: fee }
  }
  /// What selling `n` coins now would return: the curve, or the pool once graduated. Marks positions to market.
  def sellValue(c: Coin, n: int): int =
    if (n <= 0 or not(c.launched)) 0
    else if (c.graduated) poolOut(c.poolCoins, c.poolUnb, n).out
    else quoteSell(c, n).out
  /// `rank.security`'s time-weighted price over rank_price_window (or since launch), from each trade's snapshot.
  def twap(c: Coin, now: int): int = {
    val start = max(now - RANK_WINDOW, c.launchedAt)
    val n = c.snaps.length()
    if (now <= start) spot(c)
    else range(0, n).foldl(0, (acc, i) => {
      val a = max(c.snaps[i].t, start)
      val b = if (i + 1 < n) min(c.snaps[i + 1].t, now) else now
      if (b > a) acc + c.snaps[i].p * (b - a) else acc
    }) / (now - start)
  }
  def snap(c: Coin, now: int): Coin = { ...c, snaps: c.snaps.append({ t: now, p: spot(c) }) }

  // ───────────────────────────────────────────── reading the state

  def coinOf(w: World, e: str): Coin = w.coins.get(coinKey(e))
  def posOf(w: World, k: str, x: str): Position = w.pos.get(k).get(x)
  def stOf(w: World, e: str, x: str): Standing = w.standing.get(e).get(x)
  /// A wallet's coins of `k`, wherever they are: held, staked, unstaking or owed to it.
  def coinsOf(w: World, k: str, x: str): int = {
    val p = posOf(w, k, x)
    w.bal.get(k).get(x) + staked(p) + p.unstaking + p.owedCoins
  }
  /// `coin.check` for a coin: checked on some entry the coin is keyed by (one entry, unless KEY_BY_ROUTE).
  def checkedFor(w: World, x: str, k: str): bool = CONTENTS.exists(e => coinKey(e) == k and stOf(w, e, x).checked)
  /// R6.7, R6.8: coins earn once checked, staked before this epoch and not unstaking.
  def earningOf(w: World, x: str, k: str): int = if (checkedFor(w, x, k)) earningLots(posOf(w, k, x), epochOf(w.time)) else 0
  def earningTotal(w: World, k: str): int = WALLETS.fold(0, (a, x) => a + earningOf(w, x, k))
  /// Seeding is ordinary client behaviour, not a rule (Lewis, 9 Nov 2026: "is just natural not enforced"; R6.11 and
  /// `coin.seed` are out of the model): any client seeds what it likes.
  def seeds(w: World, x: str, e: str): bool = w.seeding.contains((x, e))
  /// Who can serve an entry's body: anyone who listed it, and its seeders.
  def servers(w: World, e: str): Set[str] = w.entries.get(e).listers.union(WALLETS.filter(x => seeds(w, x, e)))
  def pendingBreak(w: World, k: str): bool =
    CONTENTS.exists(e => coinKey(e) == k and w.entries.get(e).breakAt > w.time and not(w.entries.get(e).broken))
  def honestStaked(w: World, k: str): int = HONEST.fold(0, (a, x) => a + staked(posOf(w, k, x)))

  /// The rank weight's paid part (Lewis, 9 Nov 2026, replacing R8.3's threshold): the USDC `x` paid for counted lines on
  /// entries other wallets list, over rank_identity_window.
  def paidOf(w: World, x: str): int =
    w.records.get(x).foldl(0, (a, r) => if (r.t + rank_identity_window > w.time and r.lister != x) a + r.usdc else a)
  /// What writer `j`'s feedback gives `x`: j's paid record, split evenly over every wallet j has rated, times j's score
  /// for x. A writer with no paid record gives nothing, and the most any writer hands out in total is its own record.
  def feedbackShare(w: World, j: str, x: str): int = {
    val fj = w.feedback.get(j)
    val n = fj.keys().size()
    if (j == x or n == 0 or not(fj.keys().contains(x))) 0 else paidOf(w, j) * fj.get(x) / (100 * n)
  }
  /// ERC-8004 reputation, weighted by its writers' paid records (Lewis, 9 Nov 2026: "weigh it also against erc 8004
  /// reputation for the wallet").
  def repOf(w: World, x: str): int = WALLETS.fold(0, (a, j) => a + feedbackShare(w, j, x))
  /// The rank weight `w_i`: paid record plus reputation. A gradient: no threshold, no pool of the unrecorded.
  def weightOf(w: World, x: str): int = paidOf(w, x) + repOf(w, x)
  /// `rank.counted-stake`: staked, checked, aged, and the wallet's own latest paid call on the entry passed.
  def countedStake(w: World, e: str, x: str): int = {
    val st = stOf(w, e, x)
    if (st.checked and st.latestPassed) agedOf(posOf(w, coinKey(e), x), w.time) else 0
  }
  /// What `n` coins would return if every one of the `u` coins that aren't staked were sold first, before fees, in
  /// thousandths of a UNB unit (10 UNB): the last-out value (Lewis, 9 Nov 2026, F14's fix). Capital that isn't staked
  /// adds no collateral to anyone.
  def redeemLastMilli(c: Coin, u: int, n: int): int =
    if (n <= 0 or not(c.launched)) 0
    else if (c.graduated) {
      // both quotes in thousandths: flooring `first` to a whole unit left an error of up to a unit in the difference
      val first = c.poolUnb * u * 1000 / (c.poolCoins + u)
      c.poolUnb * (u + n) * 1000 / (c.poolCoins + u + n) - first
    } else {
      val ur = c.curveUnb + route_coin_virtual_unb
      val cr = c.curveCoins + VC
      val first = min(ur * u * 1000 / (cr + u), c.curveUnb * 1000)
      min(ur * (u + n) * 1000 / (cr + u + n), c.curveUnb * 1000) - first
    }
  /// Every staked coin of `k` (counted or not).
  def totalStaked(w: World, k: str): int = WALLETS.fold(0, (a, x) => a + staked(posOf(w, k, x)))
  /// Collateral: `n` counted coins at the lower of the time-weighted price and their last-out value
  /// (`open.rank-twap-cap`, Lewis's F14 fix), in thousandths of a UNB unit.
  def collateralLast(w: World, k: str, n: int): int = {
    val c = w.coins.get(k)
    val u = max(0, circulating(c) - totalStaked(w, k))
    if (n <= 0) 0 else min(n * twap(c, w.time) * 1000 / PS, redeemLastMilli(c, u, n))
  }
  /// The entry's counted stake, all identities.
  def countedTotal(w: World, e: str): int = WALLETS.fold(0, (a, x) => a + countedStake(w, e, x))
  /// `m`: the volume-weighted median paid record, network-wide (10 Nov 2026; a plain mean fell to dust records).
  def meanPaid(w: World): int = vwMedian(WALLETS.map(x => (x, paidOf(w, x))), BG_RECORD, NET)
  /// The USDC entry `e`'s paid calls paid its coin's holders over the price window.
  def holderPaidOf(w: World, e: str): int =
    w.holderPaid.get(e).foldl(0, (a, h) => if (h.t + rank_price_window > w.time) a + h.usdc else a)
  /// Coins outside the curve and the pool.
  def circulating(c: Coin): int = if (c.launched) route_coin_supply - c.curveCoins - c.poolCoins - c.feeCoins - c.burnt else 0
  /// The coin's time-weighted market cap M: its fixed supply at the time-weighted price, in thousandths of a UNB unit
  /// (the fixed supply, not the circulating one: papers `pump.qnt`, graph PR 6's `rank.score`).
  def marketCap(c: Coin, now: int): int = if (c.launched) route_coin_supply * twap(c, now) / (PS / 1000) else 0
  /// Q, the weighted collateral, linear in stake (10 Nov 2026): Q = V · Σ_i (n_i/N) · w_i/(w_i + m) over identities
  /// `groups` holding counted stake. V is the last-out value of all the counted stake (`collateralLast`), n_i/N identity
  /// i's share of it, w_i its weight and m the network's median paid record. A split stake scores the stake-weighted
  /// average of its identities' weights, never more than the same stake and weights in one.
  def weightedCollateralBy(w: World, e: str, groups: Set[Set[str]]): int = {
    val c = coinOf(w, e)
    val n = groups.fold(0, (a, g) => a + g.fold(0, (b, x) => b + countedStake(w, e, x)))
    if (not(w.entries.get(e).live) or not(c.launched) or n == 0) 0
    else {
      val v = collateralLast(w, coinKey(e), n)
      val m = meanPaid(w)
      groups.fold(0, (a, g) => {
        val vg = g.fold(0, (b, x) => b + countedStake(w, e, x)) * v / n
        val wg = g.fold(0, (b, x) => if (countedStake(w, e, x) > 0) b + weightOf(w, x) else b)
        a + (if (NO_WEIGHT) vg else vg * wg / (wg + m))
      })
    }
  }
  /// The rank (Lewis, 10 Nov 2026: "market cap allows us to know if a route is still preferred and alive"; "we dont need
  /// to recheck the verifiers job implicitly is to do that"): S = √(Q·M). No payout factor and no clock: a working
  /// route nobody new pays keeps its rank, and a dead one loses it as its holders' calls fail (`rank.counted-stake`),
  /// as they sell, and as the price average follows.
  def securityBy(w: World, e: str, groups: Set[Set[str]]): int =
    isqrt(weightedCollateralBy(w, e, groups) * marketCap(coinOf(w, e), w.time))
  /// The rank: each wallet its own identity (R1.14).
  def security(w: World, e: str): int = securityBy(w, e, WALLETS.map(x => Set(x)))
  /// The same stake if the attacker's wallets that hold it were one identity, with their weights added.
  def securityMerged(w: World, e: str): int = securityBy(w, e, HONEST.map(x => Set(x)).union(Set(ATTACKERS)))

  /// The attacker marked to market in UNB: its UNB, UNB owed it, its coins at what selling them now returns, and its
  /// open bounties.
  def attackerUnbValue(w: World): int =
    ATTACKERS.fold(0, (a, x) => a + w.unb.get(x) + KEYS.fold(0, (b, k) => b + posOf(w, k, x).owedUnb))
    + KEYS.fold(0, (a, k) => a + sellValue(w.coins.get(k), ATTACKERS.fold(0, (b, x) => b + coinsOf(w, k, x))
        + (if (w.coins.get(k).optIn and ATTACKERS.contains(w.coins.get(k).launcher)) w.coins.get(k).launchLeft else 0)))
    + w.bounties.foldl(0, (a, b) => if (not(ATTACKERS.contains(b.poster))) a
        else if (b.state == "open") a + b.amount else a)
  def attackerUsdc(w: World): int = ATTACKERS.fold(0, (a, x) => a + w.usdc.get(x) + KEYS.fold(0, (b, k) => b + posOf(w, k, x).owedUsdc))

  // ───────────────────────────────────────────── state changes, shared by the actions

  /// Moves `n` coins of `k` from `from`'s balance into a new lot staked for `x` (R6.7: earns from the next epoch).
  def stakeFromD(w: World, k: str, x: str, from: str, n: int, delay: int): World =
    if (n <= 0) w
    else { ...w,
      bal: w.bal.setBy(k, m => m.setBy(from, v => v - n).setBy("stakes", v => v + n)),
      pos: w.pos.setBy(k, m => m.setBy(x, p => { ...p, lots: p.lots.append({ n: n, since: w.time, earnFrom: epochOf(w.time) + 1, delay: delay }) })),
    }
  def stakeFrom(w: World, k: str, x: str, from: str, n: int): World = stakeFromD(w, k, x, from, n, route_coin_unstake_delay)
  /// `coin.launch`: deploys the coin at its key and opens its curve with the whole supply on it.
  def openCoin(w: World, e: str, launcher: str): World = {
    val k = coinKey(e)
    val c0 = { ...w.coins.get(k), launched: true, launchedAt: w.time, launcher: launcher, entry: e, curveUnb: 0, curveCoins: route_coin_supply }
    { ...w, coins: w.coins.set(k, snap(c0, w.time)) }
  }
  /// A curve buy paid by `payer`'s UNB, coins to `to`: the fee to the platform, the snipe tax burned (`coin.snipe-tax`).
  def curveBuy(w: World, payer: str, dest: str, k: str, gross: int, taxBps: int): { w: World, q: Quote } = {
    val c = w.coins.get(k)
    val q = quoteBuy(c, gross, taxBps)
    val c1 = { ...c, curveUnb: c.curveUnb + q.net, curveCoins: c.curveCoins - q.out }
    { w: { ...w,
        unb: w.unb.setBy(payer, x => x - q.used).setBy("platform", x => x + q.fee).setBy("burned", x => x + q.tax),
        coins: w.coins.set(k, snap(c1, w.time)),
        bal: w.bal.setBy(k, m => m.setBy(dest, x => x + q.out)) },
      q: q }
  }
  def quoteOk(q: Quote, gross: int): bool = q.out > 0 and q.used <= gross and q.used >= q.net and q.fee >= 0 and q.tax >= 0
  /// A pool buy: `a` UNB in, coins to `to`.
  def poolBuy(w: World, payer: str, dest: str, k: str, a: int): { w: World, out: int } = {
    val c = w.coins.get(k)
    val o = poolOut(c.poolUnb, c.poolCoins, a)
    val c1 = { ...c, poolUnb: c.poolUnb + a - o.fee, poolCoins: c.poolCoins - o.out, feeUnb: c.feeUnb + o.fee }
    { w: { ...w, unb: w.unb.setBy(payer, x => x - a), coins: w.coins.set(k, snap(c1, w.time)),
           bal: w.bal.setBy(k, m => m.setBy(dest, x => x + o.out)) },
      out: o.out }
  }

  type Dist = { w: World, paid: Set[(str, int)], none: bool, toHolders: int }
  /// `coin.split` with F6's fix (Lewis, 9 Nov 2026): of the holders' part, holders get part × (staked, checked, earning
  /// coins ÷ circulating coins), pro rata to earning stake through a running sum (rounding dust stays in the stakes
  /// contract); the lister keeps the rest. A coin earns its holders R ÷ circulating per staked coin, however few stake.
  /// With nothing earning, `none`, and the caller pays the lister all of it.
  def distribute(w: World, k: str, amount: int): Dist = distributeOver(w, k, amount, circulating(w.coins.get(k)))
  /// The same over a chosen count of coins: the circulating coins, or the whole fixed supply (FETCH_PAYS).
  def distributeOver(w: World, k: str, amount: int, over: int): Dist = {
    val e = earningTotal(w, k)
    val circ = max(e, over)
    val toHolders = if (circ == 0) 0 else amount * e / circ
    if (e == 0 or toHolders == 0) { w: w, paid: Set(), none: true, toHolders: 0 }
    else {
      val shares = WALLETS.map(x => (x, toHolders * earningOf(w, x, k) / e)).filter(t => t._2 > 0)
      val total = shares.fold(0, (a, t) => a + t._2)
      { w: { ...w,
          usdc: w.usdc.setBy("stakes", x => x + toHolders),
          dustUsdc: w.dustUsdc + toHolders - total,
          pos: w.pos.setBy(k, m => shares.fold(m, (mm, t) => mm.setBy(t._1, p => { ...p, owedUsdc: p.owedUsdc + t._2 }))) },
        paid: shares, none: false, toHolders: toHolders }
    }
  }

  /// The swap pool: UNB out for `usdcIn` USDC in, at constant product, floored.
  def swapOut(w: World, usdcIn: int): int = w.unb.get("swap") * usdcIn / (w.usdc.get("swap") + usdcIn)
  /// USDC out for `unbIn` UNB in.
  def swapBack(w: World, unbIn: int): int = w.usdc.get("swap") * unbIn / (w.unb.get("swap") + unbIn)
  /// UNB's worth of `usdc` at the pool's price now, with no price impact, and the reverse.
  def unbSpot(w: World, usdc: int): int = usdc * w.unb.get("swap") / max(1, w.usdc.get("swap"))
  def usdcSpot(w: World, unb: int): int = unb * w.usdc.get("swap") / max(1, w.unb.get("swap"))
  /// One claimed batch of `n` detail lines by `payer` on entry `e`, served by `server` (R3.14, R4.1, R6.8, R6.9, R8.2,
  /// R8.3). A failed line pays nothing and marks the payer's latest call failed.
  def payLines(s: Sys, payer: str, e: str, server: str, n: int): Sys = {
    val w = s.w
    val en = w.entries.get(e)
    val st = stOf(w, e, payer)
    if (en.broken) { ...s, w: { ...w, standing: w.standing.setBy(e, m => m.set(payer, { ...st, latestPassed: false, paid: true })) } }
    else {
      val p = en.price
      val c = p * fees_contributor / BPS
      val site = p * fees_website / BPS
      val h = p * fees_server / BPS
      val q = p * fees_platform / BPS
      val burn = p - c - site - h - q
      val kc = c * route_coin_lister_cut / BPS
      val u = c * route_coin_platform_cut / BPS
      val r = c - kc - u
      val k = coinKey(e)
      val lister = en.lister
      val w1 = { ...w, usdc: w.usdc.setBy(payer, x => x - n * p).setBy("website", x => x + n * site)
        .setBy(server, x => x + n * h).setBy("platform", x => x + n * (q + u)).setBy("burnBuffer", x => x + n * burn)
        .setBy(lister, x => x + n * kc) }
      // FETCH_BUYS: the contributor share goes to UNB's pool for UNB, which buys the entry's coin for the payer. A
      // coin that isn't launched, is sold out and not yet graduated, or a share too small to buy, falls back to the split.
      val coin0 = w.coins.get(k)
      val wPre = { ...w, usdc: w.usdc.setBy(payer, x => x - n * p).setBy("website", x => x + n * site)
        .setBy(server, x => x + n * h).setBy("platform", x => x + n * q).setBy("burnBuffer", x => x + n * burn) }
      // FETCH_PAYS: the stake that was there before this fetch is paid first, over the whole supply; the rest buys.
      val NONE: Dist = { w: wPre, paid: Set(), none: true, toHolders: 0 }
      val pay = if (FETCH_PAYS and coin0.launched) distributeOver(wPre, k, n * c, route_coin_supply) else NONE
      val toBuy = n * c - pay.toHolders
      val unbIn = swapOut(pay.w, toBuy)
      val wSwap = { ...pay.w, usdc: pay.w.usdc.setBy("swap", x => x + toBuy) }
      val cbuy = curveBuy(wSwap, "swap", payer, k, unbIn, snipeTax(coin0, w.time))
      val pbuy = poolBuy(wSwap, "swap", payer, k, unbIn)
      val bought = FETCH_BUYS and coin0.launched and not(isReady(coin0)) and unbIn > 0
        and (if (coin0.graduated) pbuy.out > 0 else quoteOk(cbuy.q, unbIn))
      val amt = if (bought) n * c else n * r
      val d = if (bought) pay
              else if (w1.coins.get(k).launched) distribute(w1, k, n * r) else { w: w1, paid: Set(), none: true, toHolders: 0 }
      // The lister keeps what the holders don't get (all of it with no earning stake, R6.9).
      val keep = n * r - d.toHolders
      val wBought0 = if (coin0.graduated) pbuy.w else cbuy.w
      val wBought = if (pay.toHolders > 0) { ...wBought0, holderPaid: wBought0.holderPaid.setBy(e, l => l.append({ t: w.time, usdc: pay.toHolders })) } else wBought0
      val w2 = if (bought) (if (FETCH_STAKES) stakeFromD(wBought, k, payer, payer, if (coin0.graduated) pbuy.out else cbuy.q.out, route_coin_unstake_delay) else wBought)
               else if (d.none) { ...d.w, usdc: d.w.usdc.setBy(lister, x => x + n * r) }
               else { ...d.w, usdc: d.w.usdc.setBy(lister, x => x + keep),
                      holderPaid: d.w.holderPaid.setBy(e, l => l.append({ t: w.time, usdc: d.toHolders })) }
      // R6.8, R4.33: a counted line pays at least the listed price and is served by another identity.
      val counts = server != payer
      val payerNew = counts and not(st.checked)
      val listerNew = counts and lister != payer and not(stOf(w2, e, lister).checked)
      val std1 = w2.standing.setBy(e, m => m.set(payer, { ...st, checked: st.checked or counts, latestPassed: true, paid: true, lastPassAt: w.time,
        lastCountedAt: if (counts) w.time else st.lastCountedAt }))
      val std2 = if (listerNew) std1.setBy(e, m => m.setBy(lister, x => { ...x, checked: true })) else std1
      val recs = if (counts) w2.records.setBy(payer, l => l.append({ t: w.time, route: routeOf(e), entry: e, n: n, usdc: n * p, lister: lister })) else w2.records
      val dustMoved = d.w.dustUsdc - w.dustUsdc
      val toAttacker =
        (if (ATTACKERS.contains(lister) and not(bought)) n * kc + (if (d.none) n * r else keep) else 0)
        + (if (ATTACKERS.contains(server)) n * h else 0)
        + d.paid.fold(0, (a, t) => if (ATTACKERS.contains(t._1)) a + t._2 else a)
      { w: { ...w2, standing: std2, records: recs },
        g: { ...s.g,
          splitOff: s.g.splitOff or c + site + h + q + burn != p or kc + u + r != c or burn < 1
            or (not(d.none) and (d.paid.fold(0, (a, t) => a + t._2) + dustMoved != d.toHolders or (not(bought) and keep + d.toHolders != n * r))),
          paidUnchecked: s.g.paidUnchecked or d.paid.exists(t => not(checkedFor(w1, t._1, k)) or earningOf(w1, t._1, k) == 0),
          dustPot: s.g.dustPot or d.paid.exists(t => t._1 != lister and 2 * t._2 >= amt
            and sellValue(w1.coins.get(k), earningOf(w1, t._1, k)) <= DUST_UNB),
          // F6's fix: no holder is paid more than its share of circulating supply (plus one unit of rounding).
          paidAboveSize: s.g.paidAboveSize or d.paid.exists(t =>
            t._2 > amt * earningOf(w1, t._1, k) / max(1, circulating(w1.coins.get(k))) + 1),
          selfCheck: s.g.selfCheck or (payerNew and controller(server) == controller(payer))
            or (listerNew and controller(lister) == controller(payer)),
          honestTraded: s.g.honestTraded or (bought and HONEST.contains(payer)),
          attackerUsdcFromHonest: s.g.attackerUsdcFromHonest + (if (HONEST.contains(payer)) toAttacker else 0) } }
    }
  }

  // ───────────────────────────────────────────── init

  pure val NO_COIN: Coin = {
    launched: false, launchedAt: 0, launcher: "", entry: "", curveUnb: 0, curveCoins: 0,
    graduated: false, poolUnb: 0, poolCoins: 0, k0: 0, feeUnb: 0, feeCoins: 0, dustCoins: 0, snaps: [],
    optIn: false, launchCoins: 0, launchCost: 0, launchLeft: 0, burnt: 0,
  }
  pure val NO_POS: Position = { lots: [], unstaking: 0, readyAt: 0, owedUsdc: 0, owedUnb: 0, owedCoins: 0 }
  pure val NO_STANDING: Standing = { checked: false, latestPassed: true, paid: false, lastPassAt: -1, lastCountedAt: -1 }
  pure def unlisted(e: str): Entry = {
    route: routeOf(e), price: 0, lister: "", listers: Set(), listedAt: -1,
    live: false, broken: false, brokeAt: -1, breakAt: -1, equivocated: false,
  }
  pure def listedBy(e: str, x: str, price: int, t: int): Entry = { ...unlisted(e), price: price, lister: x, listers: Set(x), listedAt: t, live: true }
  pure val NO_GHOST: Ghost = {
    pickedUnranked: false,
    paidUnchecked: false, splitOff: false, lpDrained: false, copyLaunched: false, refundAfterUse: false, refundAfterOwnUse: false, steered: false, costAboveMarket: false,
    selfCheck: false, dustPot: false, paidAboveSize: false, exitAhead: false, snipeUntaxed: false, saleRaisedRank: false, brokenFellOnSale: false,
    honestTraded: false, attackerUsdcFromHonest: 0, attackerGrantUnb: 0,
    honestSlashed: 0, attackerSlashed: 0, attackerRewards: 0, rewardToFaulty: 0, slashCount: 0, freeBodies: 0,
  }
  pure val NO_ACT: Act = { kind: "init", who: "", entry: "", key: "", n: 0, ok: true, note: "" }

  /// `open.coin-dev-buy-default`: with the switch on, listing launches the coin with 1% of the lister's UNB, staked.
  def devBuy(w: World, e: str, x: str): World = {
    val k = coinKey(e)
    val gross = w.unb.get(x) * DEV_BUY_SHARE / BPS
    if (not(DEV_BUY_DEFAULT) or w.coins.get(k).launched or gross < 2 or bountyHolds(w, routeOf(e))) w
    else {
      val w1 = openCoin(w, e, x)
      val b = curveBuy(w1, x, x, k, gross, 0)
      if (not(quoteOk(b.q, gross))) w else stakeFrom(b.w, k, x, x, b.q.out)
    }
  }

  /// BOND: `x` locks BOND of its UNB for its listing of `e` (nothing when BOND is 0).
  def bondFor(w: World, e: str, x: str): World =
    if (BOND <= 0) w
    else { ...w, unb: w.unb.setBy(x, v => v - BOND).setBy("bonds", v => v + BOND), bonds: w.bonds.setBy(e, v => v + BOND) }

  /// b1 is listed by L and b3 by S at time 0, at a price of 100 (each locking BOND, if there is one).
  val world0: World = bondFor(bondFor(world00, "b1", "L"), "b3", "S")
  val world00: World = {
    time: 0,
    unb: UNB0,
    usdc: USDC_ACCOUNTS.mapBy(x => if (WALLETS.contains(x)) USDC_EACH else if (x == "swap") SWAP_USDC0 else 0),
    entries: CONTENTS.mapBy(e => if (e == "b1") listedBy(e, "L", 100, 0) else if (e == "b3") listedBy(e, "S", 100, 0) else unlisted(e)),
    coins: KEYS.mapBy(_ => NO_COIN),
    bal: KEYS.mapBy(_ => COIN_HOLDERS.mapBy(_ => 0)),
    pos: KEYS.mapBy(_ => WALLETS.mapBy(_ => NO_POS)),
    standing: CONTENTS.mapBy(_ => WALLETS.mapBy(_ => NO_STANDING)),
    records: WALLETS.mapBy(_ => []),
    bounties: [],
    dustUsdc: 0,
    dustUnb: 0,
    seeding: Set(),
    feedback: WALLETS.mapBy(_ => Map()),
    holderPaid: CONTENTS.mapBy(_ => []),
    bonds: CONTENTS.mapBy(_ => 0),
    slashedEntries: Set(),
  }

  def maxDelay(p: Position): int = p.lots.foldl(0, (a, l) => max(a, l.delay))
  /// What wallet `x` holds by quantity: USDC held and owed; UNB held, owed and bonded; coins of each key wherever they
  /// are; and the longest exit delay among its lots of each key (which its next unstake waits for).
  def holdOf(w: World, x: str): Hold = {
    usdc: w.usdc.get(x) + KEYS.fold(0, (a, k) => a + posOf(w, k, x).owedUsdc),
    unb: w.unb.get(x) + KEYS.fold(0, (a, k) => a + posOf(w, k, x).owedUnb)
      + CONTENTS.fold(0, (a, e) => if (w.entries.get(e).lister == x) a + w.bonds.get(e) else a),
    coins: KEYS.mapBy(k => coinsOf(w, k, x)),
    delay: KEYS.mapBy(k => maxDelay(posOf(w, k, x))),
  }
  def holds(w: World): str -> Hold = HONEST.mapBy(x => holdOf(w, x))

  val initWorld: World = devBuy(devBuy(world0, "b1", "L"), "b3", "S")
  action init = all {
    world' = initWorld,
    ghost' = NO_GHOST,
    last' = NO_ACT,
    prev' = holds(initWorld),
  }

  action unchangedGhost(w1: World, a: Act): bool = all { world' = w1, ghost' = ghost, last' = a }

  // ───────────────────────────────────────────── listing (R2.18, R2.21, `coin.per-entry`, `attack.coin-copy`)

  /// The attacker lists a body it built (b1n, the near copy; b2; b4), at a price it names, or relists an exact copy
  /// of a body already listed: the copy is the same entry, keeps its first lister's credit and price (R2.18, R2.21).
  action list = {
    nondet x = ATTACKERS.oneOf()
    nondet e = CONTENTS.oneOf()
    nondet price = Set(1, 100).oneOf()
    val en = world.entries.get(e)
    val first = en.lister == ""
    val w1 = if (first) { ...world, entries: world.entries.set(e, listedBy(e, x, price, world.time)) }
             else { ...world, entries: world.entries.set(e, { ...en, listers: en.listers.union(Set(x)) }) }
    val w2 = if (first) devBuy(bondFor(w1, e, x), e, x) else w1
    all {
      if (first) ATTACKER_BUILDS.contains(e) and world.unb.get(x) >= BOND else not(en.listers.contains(x)),
      unchangedGhost(w2, { ...NO_ACT, kind: "list", who: x, entry: e, key: coinKey(e), n: price, ok: first,
                           note: if (w2.coins.get(coinKey(e)).launched and not(w1.coins.get(coinKey(e)).launched)) "devBuy" else if (first) "" else "copy" }),
    }
  }

  // ───────────────────────────────────────────── launch and trade (`coin.launch`, `coin.curve`, `coin.snipe-tax`)

  /// `coin.launch`: the entry's credited contributor launches its coin with its own first buy, free of the snipe tax.
  action launchOwn = {
    nondet e = CONTENTS.oneOf()
    nondet gross = BUYS.oneOf()
    nondet optIn_ = Set(true, false).oneOf()
    val optIn = optIn_ and not(BOUNTY_LIMIT)
    val en = world.entries.get(e)
    val x = en.lister
    val k = coinKey(e)
    val w1 = openCoin(world, e, x)
    val b = curveBuy(w1, x, if (optIn) "bounties" else x, k, gross, 0)
    all {
      x != "", en.live, not(world.coins.get(k).launched), world.unb.get(x) >= gross, quoteOk(b.q, gross),
      not(bountyHolds(world, routeOf(e))),
      world' = { ...b.w, coins: b.w.coins.setBy(k, c => { ...c, optIn: optIn, launchCoins: b.q.out, launchCost: b.q.used, launchLeft: b.q.out }) },
      ghost' = { ...ghost, copyLaunched: ghost.copyLaunched or x != en.lister },
      last' = { ...NO_ACT, kind: "launch", who: x, entry: e, key: k, n: b.q.out, ok: optIn, note: "own" },
    }
  }

  /// R6.4, R6.6: anyone buys on a trading curve; within snipe_window of launch the buy pays the snipe tax.
  action buy = {
    nondet x = WALLETS.oneOf()
    nondet k = KEYS.oneOf()
    nondet gross = BUYS.oneOf()
    val c = world.coins.get(k)
    val tax = snipeTax(c, world.time)
    val b = curveBuy(world, x, x, k, gross, tax)
    all {
      isTrading(c), world.unb.get(x) >= gross, quoteOk(b.q, gross),
      world' = b.w,
      ghost' = { ...ghost,
        honestTraded: ghost.honestTraded or HONEST.contains(x),
        snipeUntaxed: ghost.snipeUntaxed or b.q.tax < b.q.used * tax / BPS },
      last' = { ...NO_ACT, kind: "buy", who: x, key: k, n: b.q.out, ok: true, note: if (tax > 0) "snipe" else "" },
    }
  }

  /// A sale of `n` of `x`'s coins of `k` to the curve.
  def curveSell(w: World, x: str, k: str, n: int): { w: World, out: int } = {
    val c = w.coins.get(k)
    val q = quoteSell(c, n)
    val c1 = { ...c, curveUnb: c.curveUnb - q.gross, curveCoins: c.curveCoins + n }
    { w: { ...w,
        unb: w.unb.setBy(x, v => v + q.out).setBy("platform", v => v + q.fee),
        coins: w.coins.set(k, snap(c1, w.time)),
        bal: w.bal.setBy(k, m => m.setBy(x, v => v - n)) },
      out: q.out }
  }
  /// Whether a step from `w0` to `w1` raised the security of any entry whose coin is `k`, by a higher market cap or by
  /// more collateral than `allow` (thousandths of a UNB unit). A sale to the curve floors its payout to a whole unit and
  /// the curve keeps the rest, under one unit, so a curve sale is allowed 1,002 (the unit and two floored quotes). A
  /// sale in the pool leaves its fee, in coins, with the position and out of circulation, which lifts every remaining
  /// coin's last-out value by at most what those fee coins were worth: a pool sale is allowed that plus 1,002. So a
  /// sale lifts rank by no more than rounding and the fee its seller paid.
  def raisedRank(w0: World, w1: World, k: str, allow: int): bool = CONTENTS.exists(e => coinKey(e) == k and security(w1, e) > security(w0, e)
    and (marketCap(coinOf(w1, e), w1.time) > marketCap(coinOf(w0, e), w0.time)
      or weightedCollateralBy(w1, e, WALLETS.map(x => Set(x))) > weightedCollateralBy(w0, e, WALLETS.map(x => Set(x))) + allow))
  /// Whether it lowered the security of a broken entry whose coin is `k`.
  def lowersBroken(w0: World, w1: World, k: str): bool =
    CONTENTS.exists(e => coinKey(e) == k and w0.entries.get(e).broken and security(w1, e) < security(w0, e))

  /// R6.4, R6.7a: a holder sells into the curve, paid at most the curve's real UNB.
  action sell = {
    nondet x = WALLETS.oneOf()
    nondet k = KEYS.oneOf()
    nondet all_ = Set(true, false).oneOf()
    val held = world.bal.get(k).get(x)
    val n = if (all_) held else held / 2
    val r = curveSell(world, x, k, n)
    all {
      isTrading(world.coins.get(k)), n > 0, r.out > 0,
      world' = r.w,
      ghost' = { ...ghost,
        honestTraded: ghost.honestTraded or HONEST.contains(x),
        saleRaisedRank: ghost.saleRaisedRank or raisedRank(world, r.w, k, 1002),
        brokenFellOnSale: ghost.brokenFellOnSale or lowersBroken(world, r.w, k),
        exitAhead: ghost.exitAhead or (ATTACKERS.contains(x) and pendingBreak(world, k) and honestStaked(world, k) > 0) },
      last' = { ...NO_ACT, kind: "sell", who: x, key: k, n: r.out, ok: true },
    }
  }

  // ───────────────────────────────────────────── graduation and the pool (`coin.graduate`, `arc.v4-poolmanager`)

  /// R6.5: anyone graduates a sold-out curve; its UNB and the held-back coins seed a full-range position nobody can
  /// withdraw. No action here takes liquidity out: the locker has no such function.
  action graduate = {
    nondet k = KEYS.oneOf()
    val c = world.coins.get(k)
    val c1 = { ...c, graduated: true, poolUnb: c.curveUnb, poolCoins: c.curveCoins, k0: c.curveUnb * c.curveCoins, curveUnb: 0, curveCoins: 0 }
    all {
      isReady(c),
      unchangedGhost({ ...world, coins: world.coins.set(k, snap(c1, world.time)) }, { ...NO_ACT, kind: "graduate", key: k, n: c.curveUnb }),
    }
  }

  action poolBuyAct = {
    nondet x = WALLETS.oneOf()
    nondet k = KEYS.oneOf()
    nondet a = BUYS.oneOf()
    val c = world.coins.get(k)
    val b = poolBuy(world, x, x, k, a)
    val c1 = b.w.coins.get(k)
    all {
      c.graduated, world.unb.get(x) >= a, b.out > 0,
      world' = b.w,
      ghost' = { ...ghost, honestTraded: ghost.honestTraded or HONEST.contains(x), lpDrained: ghost.lpDrained or c1.poolUnb * c1.poolCoins < c1.k0 },
      last' = { ...NO_ACT, kind: "poolBuy", who: x, key: k, n: b.out },
    }
  }

  action poolSell = {
    nondet x = WALLETS.oneOf()
    nondet k = KEYS.oneOf()
    val c = world.coins.get(k)
    val n = world.bal.get(k).get(x)
    val o = poolOut(c.poolCoins, c.poolUnb, n)
    val c1 = { ...c, poolCoins: c.poolCoins + n - o.fee, poolUnb: c.poolUnb - o.out, feeCoins: c.feeCoins + o.fee }
    val w1 = { ...world, unb: world.unb.setBy(x, v => v + o.out), coins: world.coins.set(k, snap(c1, world.time)),
               bal: world.bal.setBy(k, m => m.setBy(x, v => v - n)) }
    all {
      c.graduated, n > 0, o.out > 0,
      world' = w1,
      ghost' = { ...ghost,
        saleRaisedRank: ghost.saleRaisedRank or raisedRank(world, w1, k, c.poolUnb * o.fee * 1000 / max(1, c.poolCoins) + 1002),
        brokenFellOnSale: ghost.brokenFellOnSale or lowersBroken(world, w1, k),
        honestTraded: ghost.honestTraded or HONEST.contains(x),
        lpDrained: ghost.lpDrained or c1.poolUnb * c1.poolCoins < c1.k0,
        exitAhead: ghost.exitAhead or (ATTACKERS.contains(x) and pendingBreak(world, k) and honestStaked(world, k) > 0) },
      last' = { ...NO_ACT, kind: "poolSell", who: x, key: k, n: o.out },
    }
  }

  /// R6.5: anyone collects the position's fees for the coin's staked, checked holders (none earning: they wait).
  action collect = {
    nondet k = KEYS.oneOf()
    val c = world.coins.get(k)
    val e = earningTotal(world, k)
    val sh = WALLETS.map(x => (x, earningOf(world, x, k)))
    val paidUnb = sh.fold(0, (a, t) => a + c.feeUnb * t._2 / e)
    val paidCoins = sh.fold(0, (a, t) => a + c.feeCoins * t._2 / e)
    all {
      c.graduated, c.feeUnb + c.feeCoins > 0, e > 0,
      world' = { ...world,
        unb: world.unb.setBy("stakes", v => v + c.feeUnb),
        dustUnb: world.dustUnb + c.feeUnb - paidUnb,
        coins: world.coins.set(k, { ...c, feeUnb: 0, feeCoins: 0, dustCoins: c.dustCoins + c.feeCoins - paidCoins }),
        bal: world.bal.setBy(k, m => m.setBy("stakes", v => v + c.feeCoins)),
        pos: world.pos.setBy(k, m => sh.fold(m, (mm, t) => mm.setBy(t._1, p =>
          { ...p, owedUnb: p.owedUnb + c.feeUnb * t._2 / e, owedCoins: p.owedCoins + c.feeCoins * t._2 / e }))) },
      ghost' = ghost,
      last' = { ...NO_ACT, kind: "collect", key: k, n: c.feeUnb },
    }
  }

  // ───────────────────────────────────────────── staking (`coin.stake`, `coin.claims`)

  action stake = {
    nondet x = WALLETS.oneOf()
    nondet k = KEYS.oneOf()
    nondet all_ = Set(true, false).oneOf()
    nondet delay = EXIT_DELAYS.oneOf()
    val held = world.bal.get(k).get(x)
    val n = if (all_) held else held / 2
    all {
      world.coins.get(k).launched, n > 0,
      unchangedGhost(stakeFromD(world, k, x, x, n, if (CHOSEN_EXIT) delay else route_coin_unstake_delay), { ...NO_ACT, kind: "stake", who: x, key: k, n: n }),
    }
  }

  /// R6.7: unstaking stops earning at once and returns the coins after unstake_delay; a further request restarts it.
  action requestUnstake = {
    nondet x = WALLETS.oneOf()
    nondet k = KEYS.oneOf()
    nondet all_ = Set(true, false).oneOf()
    val p = posOf(world, k, x)
    val n = if (all_) staked(p) else staked(p) / 2
    all {
      n > 0,
      world' = { ...world, pos: world.pos.setBy(k, m => m.set(x,
        { ...p, lots: takeNewest(p.lots, n), unstaking: p.unstaking + n,
          readyAt: world.time + (if (CHOSEN_EXIT) p.lots.foldl(0, (a, x) => max(a, x.delay)) else route_coin_unstake_delay) })) },
      ghost' = { ...ghost, exitAhead: ghost.exitAhead or (ATTACKERS.contains(x) and pendingBreak(world, k) and honestStaked(world, k) > 0) },
      last' = { ...NO_ACT, kind: "unstake", who: x, key: k, n: n },
    }
  }

  action withdraw = {
    nondet x = WALLETS.oneOf()
    nondet k = KEYS.oneOf()
    val p = posOf(world, k, x)
    all {
      p.unstaking > 0, world.time >= p.readyAt,
      unchangedGhost({ ...world,
        bal: world.bal.setBy(k, m => m.setBy(x, v => v + p.unstaking).setBy("stakes", v => v - p.unstaking)),
        pos: world.pos.setBy(k, m => m.set(x, { ...p, unstaking: 0 })) }, { ...NO_ACT, kind: "withdraw", who: x, key: k, n: p.unstaking }),
    }
  }

  /// R6.10: a holder claims what it has earned whenever it chooses.
  action claimEarnings = {
    nondet x = WALLETS.oneOf()
    nondet k = KEYS.oneOf()
    val p = posOf(world, k, x)
    all {
      p.owedUsdc + p.owedUnb + p.owedCoins > 0,
      unchangedGhost({ ...world,
        usdc: world.usdc.setBy(x, v => v + p.owedUsdc).setBy("stakes", v => v - p.owedUsdc),
        unb: world.unb.setBy(x, v => v + p.owedUnb).setBy("stakes", v => v - p.owedUnb),
        bal: world.bal.setBy(k, m => m.setBy(x, v => v + p.owedCoins).setBy("stakes", v => v - p.owedCoins)),
        pos: world.pos.setBy(k, m => m.set(x, { ...p, owedUsdc: 0, owedUnb: 0, owedCoins: 0 })) },
        { ...NO_ACT, kind: "claim", who: x, key: k, n: p.owedUsdc }),
    }
  }

  // ───────────────────────────────────────────── paid calls (R4.1, `coin.split`, `coin.check`, `assume.pay-once`)

  /// A paid call. An honest client pays an entry once (`assume.pay-once`), and again only when its kept copy fails
  /// after a break (the refetch, a failed line). An attacker runs many agent keys and pays as often as it likes,
  /// a line or ten at a time (wash calls, `attack.coin-self-pay`).
  action pay = {
    nondet payer = WALLETS.oneOf()
    nondet e = CONTENTS.oneOf()
    nondet server = WALLETS.oneOf()
    nondet n = Set(1, 10).oneOf()
    val en = world.entries.get(e)
    val st = stOf(world, e, payer)
    val s1 = payLines({ w: world, g: ghost }, payer, e, server, n)
    all {
      en.live, servers(world, e).contains(server), world.usdc.get(payer) >= n * en.price,
      if (HONEST.contains(payer)) n == 1 and (not(st.paid) or (en.broken and st.latestPassed)) else true,
      world' = s1.w, ghost' = s1.g,
      last' = { ...NO_ACT, kind: "pay", who: payer, entry: e, key: coinKey(e), n: n, ok: not(en.broken),
                note: if (en.broken) "failed" else if (coinsOf(s1.w, coinKey(e), payer) > coinsOf(world, coinKey(e), payer)) "bought"
                      else if (distribute(world, coinKey(e), 1).none) "lister" else "holders" },
    }
  }

  /// A wallet other than `x` that listed `e` and can serve it (the first in Quint's set order), or "".
  def srvFor(w: World, e: str, x: str): str = w.entries.get(e).listers.exclude(Set(x)).fold("", (a, y) => if (a == "") y else a)

  /// The pick (`rank.pick`, R3.4): an honest payer new to a route (or one whose every paid call on it failed) calls the
  /// entry the pick gives it. `d` in 0..99 is its draw: with the exploration share it goes to an entry with no rank
  /// yet; otherwise to an entry in proportion to rank. It skips entries it has already tried. One line, served by a
  /// lister of the entry that isn't the payer. A failed line is free, and the payer may pick again.
  pure val EXPLORE_PCT = 5   // `param.ranking.exploration_share`, 0.05 (proposed)
  def firstOf(es: Set[str]): str = es.fold("", (a, y) => if (a == "") y else a)
  def pickEntry(w: World, es: Set[str], d: int): str = {
    val fresh = es.filter(e => security(w, e) == 0)
    val ranked = es.filter(e => security(w, e) > 0)
    val total = ranked.fold(0, (a, e) => a + security(w, e))
    if (ranked.size() == 0 or (d < EXPLORE_PCT and fresh.size() > 0)) firstOf(fresh)
    else {
      val at = (d - (if (fresh.size() > 0) EXPLORE_PCT else 0)) * total / (if (fresh.size() > 0) 100 - EXPLORE_PCT else 100)
      ranked.fold({ left: at, pick: "" }, (acc, e) =>
        if (acc.pick != "") acc else if (acc.left < security(w, e)) { left: 0, pick: e } else { left: acc.left - security(w, e), pick: "" }).pick
    }
  }
  action pickPay = {
    nondet payer = HONEST.oneOf()
    nondet r = CONTENTS.map(routeOf).oneOf()
    nondet d = 0.to(99).oneOf()
    val mine = CONTENTS.filter(e => routeOf(e) == r)
    val es = mine.filter(e => world.entries.get(e).live and not(stOf(world, e, payer).paid) and srvFor(world, e, payer) != "")
    val e = pickEntry(world, es, d)
    val retry = mine.exists(x => stOf(world, x, payer).paid)
    val en = world.entries.get(e)
    val s1 = payLines({ w: world, g: ghost }, payer, e, srvFor(world, e, payer), 1)
    all {
      es.size() > 0, e != "",
      mine.forall(x => not(stOf(world, x, payer).paid and stOf(world, x, payer).latestPassed)),
      world.usdc.get(payer) >= en.price,
      world' = s1.w,
      ghost' = { ...s1.g, pickedUnranked: s1.g.pickedUnranked or (d >= EXPLORE_PCT and security(world, e) == 0 and es.exists(x => security(world, x) > 0)) },
      last' = { ...NO_ACT, kind: "pick", who: payer, entry: e, key: coinKey(e), n: d, ok: not(en.broken),
                note: if (retry) "retry" else if (security(world, e) == 0) "explore" else "rank" },
    }
  }

  /// `attack.coin-self-pay`, `open.coin-identity-cost`: an attacker identity buys a record in one claim batch:
  /// identity_checks counted lines over identity_routes routes, each served by another identity that lists it.
  action qualify = {
    nondet x = ATTACKERS.oneOf()
    nondet es = CONTENTS.powerset().filter(es => es.size() == rank_identity_routes and es.map(routeOf).size() == rank_identity_routes).oneOf()
    val plan = es.fold({ first: true, s: { w: world, g: ghost } }, (acc, e) =>
      { first: false, s: payLines(acc.s, x, e, srvFor(world, e, x), if (acc.first) rank_identity_checks - (rank_identity_routes - 1) else 1) })
    val cost = es.fold(0, (a, e) => a + world.entries.get(e).price * rank_identity_checks)
    all {
      es.forall(e => world.entries.get(e).live and not(world.entries.get(e).broken) and srvFor(world, e, x) != ""),
      world.usdc.get(x) >= cost,
      world' = plan.s.w, ghost' = plan.s.g,
      last' = { ...NO_ACT, kind: "qualify", who: x, n: rank_identity_checks, ok: paidOf(plan.s.w, x) > paidOf(world, x) },
    }
  }

  // ───────────────────────────────────────────── bounties (`coin.bounty-launch`)

  action postBounty = {
    nondet x = WALLETS.oneOf()
    nondet site = ROUTES.oneOf()
    nondet amount = BOUNTY_SIZES.oneOf()
    nondet lim = Set(0, 2, 8).oneOf()
    all {
      world.unb.get(x) >= amount,
      unchangedGhost({ ...world,
        unb: world.unb.setBy(x, v => v - amount).setBy("bounties", v => v + amount),
        bounties: world.bounties.append({ poster: x, site: site, amount: amount, postedAt: world.time,
                                          deadline: world.time + BOUNTY_WINDOW, state: "open", entry: "",
                                          limit: if (BOUNTY_LIMIT) lim * FLOOR_PRICE else 0, kept: Map() }) },
        { ...NO_ACT, kind: "post", who: x, key: site, n: amount }),
    }
  }

  /// The curve's opening price, scaled by PS.
  val FLOOR_PRICE = route_coin_virtual_unb * PS / (route_coin_supply + VC)
  type Buy = { w: World, got: int, used: int, ok: bool, how: str, fromLister: int, costAbove: bool }
  /// One buy of `amount` from bounty `i` for entry `e`. If the entry's lister launched its coin itself and opted in to
  /// bounties at launch (Lewis, 9 Nov 2026: "the bounty first buys the launch coins but only if they opt in to bounty at
  /// launch"), the bounty first buys the launch coins the lister still holds, at the lister's cost per coin. The rest
  /// launches the coin (tax free, at the floor) or buys on the curve (paying any snipe tax) or in the pool.
  /// bounty_lister_share of all the coins are staked for the lister and the rest for the poster.
  def bountyBuy(w: World, i: int, e: str, amount: int): Buy = {
    val b = w.bounties[i]
    val en = w.entries.get(e)
    val k = coinKey(e)
    val c = w.coins.get(k)
    val avail = if (not(BOUNTY_LIMIT) and c.launched and c.optIn and c.launcher == en.lister) c.launchLeft else 0
    // The locked launch coins (10 Nov 2026, F17's fix), at the lower of the lister's cost and what they would sell for now.
    val fullCost = if (avail > 0) min(cdiv(c.launchCost * avail, c.launchCoins), sellValue(c, avail)) else 0
    val take = if (fullCost == 0) 0 else if (amount >= fullCost) avail else avail * amount / fullCost
    val takeCost = if (take == 0) 0 else min(amount, min(cdiv(c.launchCost * take, c.launchCoins), sellValue(c, take)))
    val wT = { ...w,
      unb: w.unb.setBy("bounties", v => v - takeCost).setBy(en.lister, v => v + takeCost),
      coins: w.coins.setBy(k, cc => { ...cc, launchLeft: cc.launchLeft - take }) }
    val c2 = wT.coins.get(k)
    val how = if (not(c2.launched)) "launch" else if (c2.graduated) "pool" else "curve"
    val w0 = if (how == "launch") openCoin(wT, e, "bounties") else wT
    val tax = if (how == "curve") snipeTax(c2, w.time) else 0
    // BOUNTY_LIMIT: the order fills the largest of the whole amount, a half, a quarter, an eighth or a sixteenth whose
    // average price, fees and tax included, is within the poster's limit; none of them, and it doesn't fill.
    def within(a: int): bool = a > 0 and (if (how == "pool") poolBuy(wT, "bounties", "bounties", k, a).out * b.limit >= a * PS
      else quoteOk(curveBuy(w0, "bounties", "bounties", k, a, tax).q, a)
        and curveBuy(w0, "bounties", "bounties", k, a, tax).q.out * b.limit >= curveBuy(w0, "bounties", "bounties", k, a, tax).q.used * PS)
    val fillable = if (not(BOUNTY_LIMIT) or b.limit == 0) amount - takeCost
      else [1, 2, 4, 8, 16].foldl(0, (a, dv) => if (a > 0) a else if (within(amount / dv)) amount / dv else 0)
    val rest = fillable
    val cb = curveBuy(w0, "bounties", "bounties", k, rest, tax)
    val pb = poolBuy(wT, "bounties", "bounties", k, rest)
    val marketOk = rest == 0 or (not(isReady(c2)) and (if (how == "pool") pb.out > 0 else quoteOk(cb.q, rest)))
    val got0 = if (rest == 0) 0 else if (how == "pool") pb.out else cb.q.out
    val used0 = if (rest == 0) 0 else if (how == "pool") rest else cb.q.used
    val w1 = if (rest == 0) wT else if (how == "pool") pb.w else cb.w
    val got = take + got0
    val toLister = got * route_coin_bounty_lister_share / BPS
    val w2s = stakeFrom(stakeFrom(w1, k, en.lister, "bounties", toLister), k, b.poster, "bounties", got - toLister)
    val w2 = w2s
    { w: w2, got: got, used: takeCost + used0, how: if (take > 0) "launchCoins" else how, fromLister: take,
      ok: amount > 0 and got > 0 and marketOk,
      costAbove: (take > 0 and takeCost > sellValue(c, take)) or (BOUNTY_LIMIT and b.limit > 0 and got0 > 0 and used0 * PS > b.limit * got0) }
  }
  /// The poster's confirmation of entry `e` for bounty `i` (an early release): checks the lister and the poster and
  /// spends the bounty at once.
  def confirmW(w: World, i: int, e: str): Buy = {
    val b = w.bounties[i]
    val en = w.entries.get(e)
    val r = bountyBuy(w, i, e, b.amount)
    val left = b.amount - r.used
    { ...r, w: { ...r.w,
      standing: r.w.standing.setBy(e, m => m.setBy(en.lister, x => { ...x, checked: true }).setBy(b.poster, x => { ...x, checked: true })),
      unb: r.w.unb.setBy("bounties", v => v - left).setBy(b.poster, v => v + left),
      bounties: r.w.bounties.replaceAt(i, { ...b, entry: e, state: "approved" }) } }
  }
  /// Counted lines on entry `e` between bounty `b`'s posting and its deadline, from wallets `who`.
  def bountyLinesBy(w: World, b: Bounty, e: str, who: Set[str]): int = who.fold(0, (a, x) =>
    a + w.records.get(x).foldl(0, (s, r) => if (r.entry == e and r.t >= b.postedAt and r.t <= b.deadline) s + r.n else s))
  def bountyLines(w: World, b: Bounty, e: str): int = bountyLinesBy(w, b, e, WALLETS)
  /// Whether the poster's own wallet made a counted call on another wallet's entry of the site within the bounty's term.
  def posterUsed(w: World, b: Bounty): bool = CONTENTS.exists(e => routeOf(e) == b.site and w.entries.get(e).lister != ""
    and w.entries.get(e).lister != b.poster and bountyLinesBy(w, b, e, Set(b.poster)) > 0)
  /// Whether any wallet of the poster's owner made a counted call on another owner's entry of the site within the term.
  def ownerUsed(w: World, b: Bounty): bool = CONTENTS.exists(e => routeOf(e) == b.site and w.entries.get(e).lister != ""
    and controller(w.entries.get(e).lister) != controller(b.poster)
    and bountyLinesBy(w, b, e, WALLETS.filter(x => controller(x) == controller(b.poster))) > 0)
  /// BOUNTY_DEV_BUY: an open bounty names the site, so its entries' coins launch only through it.
  def bountyHolds(w: World, site: str): bool =
    BOUNTY_DEV_BUY and w.bounties.foldl(false, (a, b) => a or (b.state == "open" and b.site == site and w.time <= b.deadline))

  /// `coin.bounty-launch`, R6.3 as Lewis put it on 9 Nov 2026 ("require own paid call release it only upon confirmation
  /// to buy it"): the poster may release its bounty early by confirming an entry of its site, which needs the poster's
  /// own passed, paid call on that entry after posting. Otherwise the bounty is released by use at its deadline.
  action approve = {
    nondet i = 0.to(world.bounties.length() - 1).oneOf()
    nondet e = CONTENTS.oneOf()
    val b = world.bounties[i]
    val en = world.entries.get(e)
    val r = confirmW(world, i, e)
    all {
      b.state == "open", world.time <= b.deadline, routeOf(e) == b.site, en.live, en.lister != "",
      stOf(world, e, b.poster).lastPassAt >= b.postedAt,
      r.ok,
      world' = r.w,
      ghost' = { ...ghost,
        selfCheck: ghost.selfCheck or (controller(b.poster) == controller(en.lister) and not(stOf(world, e, en.lister).checked)),
        costAboveMarket: ghost.costAboveMarket or r.costAbove,
        // The lister's half, at what selling it at once would return: what the rule means to give it.
        attackerGrantUnb: ghost.attackerGrantUnb
          + (if (HONEST.contains(b.poster) and ATTACKERS.contains(en.lister)) sellValue(r.w.coins.get(coinKey(e)), r.got * route_coin_bounty_lister_share / BPS) else 0) },
      last' = { ...NO_ACT, kind: "approve", who: b.poster, entry: e, key: coinKey(e), n: r.got, ok: true, note: r.how },
    }
  }

  type Rel = { w: World, used: int, kept: str -> int, back: int, blocked: bool, steered: bool, costAbove: bool, grant: int }
  def bountyUsdc(w: World, b: Bounty, e: str): int = WALLETS.fold(0, (a, x) =>
    a + w.records.get(x).foldl(0, (s, r) => if (r.entry == e and r.t >= b.postedAt and r.t <= b.deadline) s + r.usdc else s))
  def keptOf(b: Bounty, e: str): int = if (b.kept.keys().contains(e)) b.kept.get(e) else 0
  def keptSum(b: Bounty): int = b.kept.keys().fold(0, (a, e) => a + b.kept.get(e))
  /// F16's fix (10 Nov 2026): shares follow the USDC the lines paid, not their count, and a share is at most what its lines paid to others (USE_MATCH).
  /// Audit round 3 H-2 (11 Nov 2026, `decide.by-use-share-stays-the-entrys`): a share that use earned stays the
  /// entry's. What the limit doesn't fill, or a buy that can't run now, is kept for the entry (`kept`) and filled by a
  /// later settle; it goes back to the poster (`back`) only when the entry can no longer take it. On an open bounty
  /// the shares come from use; on one that already settled they are what it kept.
  def releaseByUse(w0: World, i: int): Rel = {
    val b = w0.bounties[i]
    val first = b.state == "open"
    val es = if (first) CONTENTS.filter(e => routeOf(e) == b.site and w0.entries.get(e).lister != "" and bountyUsdc(w0, b, e) > 0)
      else CONTENTS.filter(e => keptOf(b, e) > 0)
    val total = es.fold(0, (a, e) => a + bountyUsdc(w0, b, e))
    es.fold({ w: w0, used: 0, kept: Map(), back: 0, blocked: false, steered: false, costAbove: false, grant: 0 }, (acc, e) => {
      val u = bountyUsdc(w0, b, e)
      val share = if (first) min(b.amount * u / total, unbSpot(w0, u * USE_MATCH / BPS)) else keptOf(b, e)
      val en = w0.entries.get(e)
      val lister = en.lister
      val gone = lister == "" or not(en.live or w0.coins.get(coinKey(e)).launched)
      val r = bountyBuy(acc.w, i, e, share)
      if (share == 0) { ...acc, blocked: true }
      else if (gone) { ...acc, back: acc.back + share }
      else if (not(r.ok)) { ...acc, blocked: true, kept: acc.kept.put(e, share) }
      else { w: r.w, used: acc.used + r.used, blocked: acc.blocked, back: acc.back,
             kept: if (share > r.used) acc.kept.put(e, share - r.used) else acc.kept,
             steered: acc.steered or bountyLinesBy(w0, b, e, WALLETS.filter(x => controller(x) == controller(lister))) > 0,
             costAbove: acc.costAbove or r.costAbove,
             grant: acc.grant + (if (HONEST.contains(b.poster) and ATTACKERS.contains(lister))
               sellValue(r.w.coins.get(coinKey(e)), r.got * route_coin_bounty_lister_share / BPS) else 0) }
    })
  }

  /// Opting in locks the launch coins (F17's fix); an opted-in lister opts out and takes back the launch coins no bounty bought.
  action optOut = {
    nondet k = KEYS.oneOf()
    val c = world.coins.get(k)
    all {
      c.launched, c.optIn, c.launcher != "bounties",
      unchangedGhost({ ...world,
        bal: world.bal.setBy(k, m => m.setBy("bounties", v => v - c.launchLeft).setBy(c.launcher, v => v + c.launchLeft)),
        coins: world.coins.set(k, { ...c, optIn: false, launchLeft: 0 }) },
        { ...NO_ACT, kind: "optOut", who: c.launcher, key: k, n: c.launchLeft }),
    }
  }

  /// F9's fix (Lewis, 9 Nov 2026, "the rest sounds good"): at its deadline a bounty is released by use. Every counted
  /// paid line on a listed entry of its site between posting and the deadline, from any wallet, releases its share of
  /// the bounty to that entry; the poster takes back only what nobody used. A share that can't buy now, or that the
  /// limit fills in part, is kept for its entry (state "kept"), and a later settle of the same bounty fills more of it
  /// (audit round 3 H-2): the contracts' `releaseByUse` called again for the entry.
  action settle = {
    nondet i = 0.to(world.bounties.length() - 1).oneOf()
    val b = world.bounties[i]
    val first = b.state == "open"
    val rel = releaseByUse(world, i)
    val keptNow = rel.kept.keys().fold(0, (a, e) => a + rel.kept.get(e))
    val left = b.amount - rel.used - keptNow
    all {
      or { all { first, world.time > b.deadline }, all { b.state == "kept", rel.used + rel.back > 0 } },
      world' = { ...rel.w,
        unb: rel.w.unb.setBy("bounties", v => v - left).setBy(b.poster, v => v + left),
        bounties: rel.w.bounties.replaceAt(i, { ...b, amount: keptNow, kept: rel.kept,
          state: if (keptNow > 0) "kept" else if (rel.used == 0 and first) "refunded" else "released" }) },
      ghost' = { ...ghost,
        refundAfterUse: ghost.refundAfterUse or (first and ownerUsed(world, b) and rel.used == 0 and not(rel.blocked)),
        refundAfterOwnUse: ghost.refundAfterOwnUse or (first and posterUsed(world, b) and rel.used == 0 and not(rel.blocked)),
        steered: ghost.steered or rel.steered,
        costAboveMarket: ghost.costAboveMarket or rel.costAbove,
        attackerGrantUnb: ghost.attackerGrantUnb + rel.grant },
      last' = { ...NO_ACT, kind: "settle", who: b.poster, key: b.site, n: rel.used, ok: rel.used > 0,
                note: if (not(first)) "later" else if (keptNow > 0) "kept" else if (rel.used == 0) "refund" else "released" },
    }
  }

  // ───────────────────────────────────────────── time, breaks, the attacker's other moves

  action tick = {
    nondet dt = TICKS.oneOf()
    val t1 = world.time + dt
    all {
      unchangedGhost({ ...world, time: t1, entries: world.entries.keys().mapBy(e => {
        val en = world.entries.get(e)
        if (en.breakAt >= 0 and en.breakAt <= t1 and not(en.broken)) { ...en, broken: true, brokeAt: en.breakAt } else en
      }) }, { ...NO_ACT, kind: "tick", n: dt }),
    }
  }

  /// The site changes and the route stops passing (`route.replace`: nothing repairs it).
  action breakNow = {
    nondet e = CONTENTS.oneOf()
    val en = world.entries.get(e)
    all { en.live, not(en.broken),
      unchangedGhost({ ...world, entries: world.entries.set(e, { ...en, broken: true, brokeAt: world.time }) },
        { ...NO_ACT, kind: "break", entry: e, key: coinKey(e) }) }
  }

  /// A break two epochs away that the attacker knows of (it runs the site, or saw the change coming).
  action scheduleBreak = {
    nondet e = CONTENTS.oneOf()
    val en = world.entries.get(e)
    all { en.live, not(en.broken), en.breakAt < 0,
      unchangedGhost({ ...world, entries: world.entries.set(e, { ...en, breakAt: world.time + 2 * EPOCH }) },
        { ...NO_ACT, kind: "scheduleBreak", entry: e, key: coinKey(e), n: world.time + 2 * EPOCH }) }
  }

  /// The attacker moves coins or UNB between its identities: every coin is a plain ERC-20 (`build.oz-erc20`).
  /// An honest wallet trades in UNB's pool, so UNB's price moves both ways in the random runs. (Attackers don't: the
  /// profit invariants count their UNB and their USDC apart.)
  action swapTrade = {
    nondet x = HONEST.oneOf()
    nondet amt = Set(300, 3000, 30000).oneOf()
    nondet buyUnb = Set(true, false).oneOf()
    val out = if (buyUnb) swapOut(world, amt) else swapBack(world, amt)
    all {
      out > 0, if (buyUnb) world.usdc.get(x) >= amt else world.unb.get(x) >= amt,
      unchangedGhost(
        if (buyUnb) { ...world, usdc: world.usdc.setBy(x, v => v - amt).setBy("swap", v => v + amt),
                               unb: world.unb.setBy(x, v => v + out).setBy("swap", v => v - out) }
        else { ...world, unb: world.unb.setBy(x, v => v - amt).setBy("swap", v => v + amt),
                         usdc: world.usdc.setBy(x, v => v + out).setBy("swap", v => v - out) },
        { ...NO_ACT, kind: "swap", who: x, n: amt, note: if (buyUnb) "buy" else "sell" }),
    }
  }

  action transfer = {
    nondet a = ATTACKERS.oneOf()
    nondet b = ATTACKERS.exclude(Set(a)).oneOf()
    nondet k = KEYS.oneOf()
    nondet unbToo = Set(0, 300).oneOf()
    val n = world.bal.get(k).get(a) / 2
    all {
      n > 0 or unbToo > 0, world.unb.get(a) >= unbToo,
      unchangedGhost({ ...world,
        bal: world.bal.setBy(k, m => m.setBy(a, v => v - n).setBy(b, v => v + n)),
        unb: world.unb.setBy(a, v => v - unbToo).setBy(b, v => v + unbToo) },
        { ...NO_ACT, kind: "transfer", who: a, entry: b, key: k, n: n }),
    }
  }

  /// The attacker, as an entry's credited lister, serves bytes other than the listing names: payers' checks fail.
  action equivocate = {
    nondet e = CONTENTS.oneOf()
    val en = world.entries.get(e)
    all { en.live, ATTACKERS.contains(en.lister), not(en.equivocated),
      unchangedGhost({ ...world, entries: world.entries.set(e, { ...en, equivocated: true, broken: true, brokeAt: if (en.broken) en.brokeAt else world.time }) },
        { ...NO_ACT, kind: "equivocate", who: en.lister, entry: e, key: coinKey(e) }) }
  }

  // ───────────────────────────────────────────── bond and slashing (11 Nov 2026; off in `coins_current`)

  type Slash = { w: World, honest: int, attacker: int, rewardA: int, toFaulty: int }
  /// A fault against entry `e`, submitted by `prover`. SLASH = "bond": the lister's bond is taken, SLASH_REWARD of it
  /// to the prover and the rest burned. SLASH = "stake": STAKE_SLASH_BPS of every wallet's staked and unstaking coins
  /// of the entry's coin is taken (the payers' fetched stake too, FETCH_STAKES), SLASH_REWARD of the taken coins to the
  /// prover's balance and the rest burned. An entry is slashed once. Values are what the taken coins would sell for.
  def slashEntry(w: World, e: str, prover: str): Slash = {
    val en = w.entries.get(e)
    val lister = en.lister
    val faulty = controller(lister)
    if (SLASH == "none" or w.slashedEntries.contains(e)) { w: w, honest: 0, attacker: 0, rewardA: 0, toFaulty: 0 }
    else if (SLASH == "bond") {
      val b = w.bonds.get(e)
      val reward = b * SLASH_REWARD / BPS
      { w: { ...w, unb: w.unb.setBy("bonds", v => v - b).setBy(prover, v => v + reward).setBy("burned", v => v + b - reward),
             bonds: w.bonds.set(e, 0), slashedEntries: w.slashedEntries.union(Set(e)) },
        honest: if (HONEST.contains(lister)) b else 0, attacker: if (ATTACKERS.contains(lister)) b else 0,
        rewardA: if (ATTACKERS.contains(prover)) reward else 0,
        toFaulty: if (controller(prover) == faulty) reward else 0 }
    } else {
      val k = coinKey(e)
      val c = w.coins.get(k)
      def cutOf(x: str): { s: int, u: int } = {
        val p = posOf(w, k, x)
        { s: staked(p) * STAKE_SLASH_BPS / BPS, u: p.unstaking * STAKE_SLASH_BPS / BPS }
      }
      val honestCut = HONEST.fold(0, (a, x) => a + cutOf(x).s + cutOf(x).u)
      val attackerCut = ATTACKERS.fold(0, (a, x) => a + cutOf(x).s + cutOf(x).u)
      val total = honestCut + attackerCut
      val reward = total * SLASH_REWARD / BPS
      val w1 = { ...w,
        pos: w.pos.setBy(k, m => WALLETS.fold(m, (mm, x) => mm.setBy(x, p =>
          { ...p, lots: takeNewest(p.lots, cutOf(x).s), unstaking: p.unstaking - cutOf(x).u }))),
        bal: w.bal.setBy(k, m => m.setBy("stakes", v => v - total).setBy(prover, v => v + reward)),
        coins: w.coins.set(k, { ...c, burnt: c.burnt + total - reward }),
        slashedEntries: w.slashedEntries.union(Set(e)) }
      { w: w1, honest: sellValue(c, honestCut), attacker: sellValue(c, attackerCut),
        rewardA: if (ATTACKERS.contains(prover)) sellValue(c, reward) else 0,
        toFaulty: if (controller(prover) == faulty) sellValue(c, reward) else 0 }
    }
  }
  def slashGhost(g: Ghost, s: Slash): Ghost = { ...g,
    honestSlashed: g.honestSlashed + s.honest, attackerSlashed: g.attackerSlashed + s.attacker,
    attackerRewards: g.attackerRewards + s.rewardA, rewardToFaulty: g.rewardToFaulty + s.toFaulty,
    slashCount: g.slashCount + (if (s.honest + s.attacker > 0) 1 else 0) }

  /// FRAUD_PROOFS (`open.coin-fraud`): a proof of equivocation ends the listing. The proof is the lister's two
  /// conflicting signatures (R6.15 (a), superseded by `fraud.none`), which any wallet that was served can submit; with
  /// SLASH it also slashes (`slashEntry`), and the prover is paid SLASH_REWARD of what it takes.
  action proveFraud = {
    nondet e = CONTENTS.oneOf()
    nondet prover = WALLETS.oneOf()
    val en = world.entries.get(e)
    val s = slashEntry({ ...world, entries: world.entries.set(e, { ...en, live: false }) }, e, prover)
    all { FRAUD_PROOFS, en.equivocated, en.live,
      world' = s.w, ghost' = slashGhost(ghost, s),
      last' = { ...NO_ACT, kind: "proveFraud", who: prover, entry: e, key: coinKey(e), n: s.honest + s.attacker, ok: s.honest + s.attacker > 0 } }
  }

  /// `attack.fail-keep-body`: an attacker's payer fetches a working body, keeps it, and marks the line failed. It pays
  /// nothing, however often: every failed line is free (`decide.failed-fetch-always-free`, Lewis, 12 Nov 2026).
  /// Its own latest call on the entry is now failed, so its own stake there stops counting; nobody else's changes.
  action falseFail = {
    nondet x = ATTACKERS.oneOf()
    nondet e = CONTENTS.oneOf()
    val en = world.entries.get(e)
    val st = stOf(world, e, x)
    all { en.live, not(en.broken), servers(world, e).exists(y => y != x),
      world' = { ...world, standing: world.standing.setBy(e, m => m.set(x, { ...st, paid: true, latestPassed: false })) },
      ghost' = { ...ghost, freeBodies: ghost.freeBodies + 1 },
      last' = { ...NO_ACT, kind: "falseFail", who: x, entry: e, key: coinKey(e), n: en.price, ok: false } }
  }

  /// The wallets whose own latest paid call on `e` failed: what a contract can count as failure reports (`noteFailed`).
  def failedReporters(w: World, e: str): Set[str] = WALLETS.filter(x => stOf(w, e, x).paid and not(stOf(w, e, x).latestPassed))
  /// SLASH_ON_REPORTS: failure reports from REPORT_QUORUM wallets are taken as a fault, since the chain can't tell a
  /// route that broke, a site that changed and a payer that lied apart (R3.17). One reporter submits; the listing ends.
  action reportSlash = {
    nondet e = CONTENTS.oneOf()
    nondet prover = WALLETS.oneOf()
    val en = world.entries.get(e)
    val rs = failedReporters(world, e)
    val s = slashEntry({ ...world, entries: world.entries.set(e, { ...en, live: false }) }, e, prover)
    all { SLASH_ON_REPORTS, SLASH != "none", en.live, rs.size() >= REPORT_QUORUM, rs.contains(prover),
      world' = s.w, ghost' = slashGhost(ghost, s),
      last' = { ...NO_ACT, kind: "reportSlash", who: prover, entry: e, key: coinKey(e), n: s.honest + s.attacker, ok: s.honest + s.attacker > 0 } }
  }

  /// Seeding is ordinary client behaviour (Lewis, 9 Nov 2026): any client starts or stops seeding any entry.
  action seed = {
    nondet x = WALLETS.oneOf()
    nondet e = CONTENTS.oneOf()
    val on = not(world.seeding.contains((x, e)))
    all {
      world.entries.get(e).live,
      unchangedGhost({ ...world, seeding: if (on) world.seeding.union(Set((x, e))) else world.seeding.exclude(Set((x, e))) },
        { ...NO_ACT, kind: "seed", who: x, entry: e, ok: on }),
    }
  }

  /// ERC-8004 feedback (Arc's ReputationRegistry): any wallet rates another, 0 to 100. The attacker's wallets rate each
  /// other (Sybil feedback) as freely as anyone; what a rating is worth is its writer's paid record (`repOf`).
  action giveFeedback = {
    nondet j = WALLETS.oneOf()
    nondet x = WALLETS.exclude(Set(j)).oneOf()
    nondet score = Set(0, 50, 100).oneOf()
    all {
      unchangedGhost({ ...world, feedback: world.feedback.setBy(j, m => m.put(x, score)) },
        { ...NO_ACT, kind: "feedback", who: j, entry: x, n: score, ok: ATTACKERS.contains(j) and ATTACKERS.contains(x) }),
    }
  }

  /// Sybil feedback, weighted up: one attacker wallet rates another 100.
  action sybilFeedback = {
    nondet j = ATTACKERS.oneOf()
    nondet x = ATTACKERS.exclude(Set(j)).oneOf()
    unchangedGhost({ ...world, feedback: world.feedback.setBy(j, m => m.put(x, 100)) },
      { ...NO_ACT, kind: "feedback", who: j, entry: x, n: 100, ok: true })
  }

  action step = all {
    prev' = holds(world),
    any {
      list, list, launchOwn, launchOwn, buy, buy, buy, sell, sell, graduate, poolBuyAct, poolSell, collect,
      stake, stake, stake, requestUnstake, withdraw, claimEarnings,
      pay, pay, pickPay, pickPay, pickPay, pickPay, qualify, qualify, postBounty, postBounty, approve, approve, approve,
      tick, tick, tick, breakNow, scheduleBreak, transfer, transfer, equivocate, proveFraud, seed,
      giveFeedback, giveFeedback, sybilFeedback, settle, settle, optOut, swapTrade, swapTrade,
      falseFail, reportSlash,
    },
  }

  // ───────────────────────────────────────────── invariants

  /// UNB is conserved: wallets, the platform, the burn, the bounties, the stakes contract, every curve, every pool
  /// and its uncollected fees (`coin.curve`, `coin.graduate`, `coin.no-expiry`: nothing takes a coin's reserves).
  val unb_is_conserved =
    UNB_ACCOUNTS.fold(0, (a, x) => a + world.unb.get(x))
      + KEYS.fold(0, (a, k) => a + world.coins.get(k).curveUnb + world.coins.get(k).poolUnb + world.coins.get(k).feeUnb) == TOTAL_UNB
    and world.unb.get("stakes") == world.dustUnb + KEYS.fold(0, (a, k) => a + WALLETS.fold(0, (b, x) => b + posOf(world, k, x).owedUnb))
    and world.unb.get("bounties") == world.bounties.foldl(0, (a, b) =>
      if (b.state == "open" or b.state == "kept") a + b.amount else a)
    and world.unb.get("bonds") == CONTENTS.fold(0, (a, e) => a + world.bonds.get(e))

  /// `rank.pick`, R3.4: outside its exploration share the pick never sends a payer to an entry with no rank while a
  /// ranked entry of the route is open to it.
  val the_pick_follows_rank_outside_its_exploration_share = not(ghost.pickedUnranked)

  /// UNB's pool never loses: the product of its reserves never falls below its opening, and neither reserve empties.
  val the_swap_pool_never_loses =
    world.unb.get("swap") * world.usdc.get("swap") >= UNB0.get("swap") * SWAP_USDC0
    and world.unb.get("swap") > 0 and world.usdc.get("swap") > 0

  /// USDC is conserved, and the stakes contract holds exactly what it owes holders plus its rounding dust (`coin.claims`).
  val usdc_is_conserved =
    USDC_ACCOUNTS.fold(0, (a, x) => a + world.usdc.get(x)) == TOTAL_USDC
    and world.usdc.get("stakes") == world.dustUsdc + KEYS.fold(0, (a, k) => a + WALLETS.fold(0, (b, x) => b + posOf(world, k, x).owedUsdc))
    and USDC_ACCOUNTS.forall(x => world.usdc.get(x) >= 0)

  /// `coin.per-entry`, `build.oz-erc20`: a launched coin's supply is route_coin.supply wherever its coins are, and an
  /// unlaunched coin has none; the stakes contract holds exactly the staked, unstaking and owed coins and its dust.
  val coin_supply_is_fixed = KEYS.forall(k => {
    val c = world.coins.get(k)
    val total = COIN_HOLDERS.fold(0, (a, x) => a + world.bal.get(k).get(x)) + c.curveCoins + c.poolCoins + c.feeCoins + c.burnt
    val inStakes = c.dustCoins
      + WALLETS.fold(0, (a, x) => a + staked(posOf(world, k, x)) + posOf(world, k, x).unstaking + posOf(world, k, x).owedCoins)
    and {
      if (c.launched) total == route_coin_supply else total == 0,
      world.bal.get(k).get("stakes") == inStakes,
      COIN_HOLDERS.forall(x => world.bal.get(k).get(x) >= 0),
    }
  })

  /// `coin.split`, `coin.stake`, `coin.check`: no holder is paid from a call unless its wallet checked the entry and its
  /// coins were staked before the epoch began.
  val no_holder_paid_without_checked_stake = not(ghost.paidUnchecked)

  /// R4.1, R4.2, `coin.split`: each line's five shares add up to its price with a burn of at least one; the lister cut,
  /// the platform cut and the holders' part add up to the contributor share; the holders' payouts and dust add up to it.
  val the_split_adds_up_to_the_fee = not(ghost.splitOff)

  /// `coin.graduate`: the locked position is never drawn down: the pool's reserve product never falls below what
  /// graduation seeded, and a graduated pool always holds both sides.
  val the_lp_lock_is_never_withdrawn = not(ghost.lpDrained) and KEYS.forall(k => {
    val c = world.coins.get(k)
    c.graduated implies (c.poolUnb > 0 and c.poolCoins > 0 and c.poolUnb * c.poolCoins >= c.k0)
  })

  /// `coin.per-entry`, `attack.coin-copy`, `attack.coin-front-run`: an exact copy is the same entry and can never launch
  /// a second coin: every coin sits at its entry's key, was launched by that entry's credited lister or a bounty, and
  /// no wallet that only copied a body launched one.
  val an_exact_copy_never_launches_a_second_coin = not(ghost.copyLaunched) and KEYS.forall(k => {
    val c = world.coins.get(k)
    c.launched implies (coinKey(c.entry) == k and (c.launcher == "bounties" or c.launcher == world.entries.get(c.entry).lister))
  })

  /// F1, accepted (Lewis, 9 Nov 2026): a near copy launches its own coin, which starts with no stake, market cap or
  /// payouts. It outranks the entry it copies only with more of one of them: more collateral behind it, a bigger
  /// time-weighted market cap, or stakers whose paid records carry more weight, so the same collateral counts for
  /// more (found on 10 Nov 2026, in `coins_dev_buy`).
  val a_near_copy_outranks_only_with_more_backing = CONTENTS.forall(a => CONTENTS.forall(o => {
    val ka = coinKey(a)
    val ko = coinKey(o)
    (a != o and routeOf(a) == routeOf(o) and ka != ko and security(world, a) > security(world, o)) implies
      (collateralLast(world, ka, countedTotal(world, a)) > collateralLast(world, ko, countedTotal(world, o))
        or marketCap(world.coins.get(ka), world.time) > marketCap(world.coins.get(ko), world.time)
        or weightedCollateralBy(world, a, WALLETS.map(x => Set(x))) > weightedCollateralBy(world, o, WALLETS.map(x => Set(x))))
  }))

  /// `attack.coin-front-run`, R2.18: a route's coin is launched for the entry first listed for that route, so a later
  /// near copy can't take the bottom of a route someone else built. Bites only when coins are keyed by route.
  val the_routes_first_lister_launches_its_coin = KEYS.forall(k => {
    val c = world.coins.get(k)
    c.launched implies CONTENTS.forall(e2 => {
      val en2 = world.entries.get(e2)
      (coinKey(e2) == k and en2.lister != "") implies en2.listedAt >= world.entries.get(c.entry).listedAt
    })
  })

  /// `rank.security`: splitting stake across identities never raises an entry's security above what the same stake and
  /// weight score in one identity. Holds since the weight was dropped (10 Nov 2026). Under the 9 Nov rank it was expected to fail: R8.1's concentration term rewarded
  /// stake spread across identities, and each identity's share of that bonus costs a paid record near the network mean
  /// (an identity with no weight adds nothing: its term is zero). Sampling doesn't reach two weighted attacker
  /// identities staked on one entry; the scenario `splitting_across_two_paid_identities_raises_rank` does.
  val splitting_stake_never_raises_rank = CONTENTS.forall(e => security(world, e) <= securityMerged(world, e))

  /// `coin.check`, `rank.counted-stake`, `attack.coin-bought-rank`: an entry has security only if a wallet outside its
  /// lister's control paid for a passed call on it. Expected to fail (finding F4): a lister's own identities check and
  /// back it. Under the weighted collateral what it buys is bounded by `security_never_exceeds_its_backing`.
  val security_needs_a_user_outside_the_listers_control = CONTENTS.forall(e => {
    val lister = world.entries.get(e).lister
    security(world, e) > 0 implies WALLETS.exists(x => controller(x) != controller(lister) and stOf(world, e, x).lastPassAt >= 0)
  })

  /// `coin.check`: every check comes from a payer and a server (or lister) of different controllers. Expected to fail:
  /// identities are wallets, so the attacker checks its own entries (`attack.coin-self-pay`).
  val a_check_comes_from_another_controller = not(ghost.selfCheck)

  /// F6's fix (Lewis, 9 Nov 2026), replacing the old `dust_stake_never_takes_the_holders_pot`: a stake earns from a line
  /// at most its share of the coin's circulating supply. (A stake small in UNB can still be a large share of a coin
  /// that has little in circulation; it earns that share.)
  val a_stake_earns_in_proportion_to_its_size = not(ghost.paidAboveSize)

  /// `rank.counted-stake`, `attack.coin-stale`: an epoch after a route breaks it has no security, whether or not anyone
  /// sells. Expected to fail, and accepted (Lewis, 10 Nov 2026): the rank has no clock, so a broken route keeps what
  /// its holders leave behind it until their own calls fail or they sell.
  val a_broken_route_loses_its_rank = CONTENTS.forall(e => {
    val en = world.entries.get(e)
    (en.broken and world.time >= en.brokeAt + EPOCH) implies security(world, e) == 0
  })

  /// A price window after a route breaks it has no security, whoever holds and whether or not anyone sells. Held
  /// under the 9 Nov payout factor; expected to fail since 10 Nov 2026, when the factor and any clock were dropped.
  val a_broken_route_loses_its_rank_within_the_window = CONTENTS.forall(e => {
    val en = world.entries.get(e)
    (en.broken and world.time >= en.brokeAt + rank_price_window) implies security(world, e) == 0
  })

  /// `attack.coin-dump`: nobody leaves a coin ahead of a break it knows of while honest holders stay staked. Expected
  /// to fail, by design: nothing forfeits stake (`fraud.none`), and the unstake delay only delays staked coins.
  val no_exit_ahead_of_a_known_break = not(ghost.exitAhead)

  /// `coin.snipe-tax`: a buy inside snipe_window pays at least its tax.
  val a_snipe_pays_its_tax = not(ghost.snipeUntaxed)

  /// `coin.bounty-launch`, `assume.pay-once`: a bounty whose poster's owner (any of its wallets) made a counted call on
  /// another owner's entry of its site during its term is not refunded whole. Failed while release was the poster's
  /// choice (finding F9); release by use (Lewis, 9 Nov 2026) holds it.
  val a_bounty_whose_poster_used_the_route_pays_out = not(ghost.refundAfterUse)

  /// The same, for the poster's own wallet only, which is what a contract can see: a bounty whose poster's own paid
  /// call on another wallet's listed entry of its site passed after posting is never withdrawn.
  val a_bounty_its_poster_called_is_never_withdrawn = not(ghost.refundAfterOwnUse)

  /// A bounty released by use is never steered by its entries' own listers: no share goes to an entry for lines its
  /// lister's owner paid. Expected to fail: lines from any wallet release shares, so a lister's wash calls on its own
  /// entry (through a second wallet) pull a bounty toward it.
  val wash_calls_never_steer_a_bounty = not(ghost.steered)

  /// An opted-in lister never sells its launch coins to a bounty for more than they would sell for on the market.
  val a_bounty_never_pays_a_lister_above_market = not(ghost.costAboveMarket)

  /// An entry's security is never more than √(k·V·M): V its counted stake's collateral, M the coin's time-weighted
  /// market cap, and k the number of identities with weight behind it. The concentration bonus is at most one
  /// collateral per weighted identity, and nothing buys rank beyond the money behind it.
  val security_never_exceeds_its_backing = CONTENTS.forall(e => {
    val s1 = security(world, e)
    s1 * s1 <= collateralLast(world, coinKey(e), countedTotal(world, e)) * marketCap(coinOf(world, e), world.time)
  })

  /// ERC-8004 reputation weighted by paid records: Sybil feedback is no cheaper than paying. Every unit of weight the
  /// attacker's wallets give each other is a unit of USDC one of them paid on another wallet's entry, so feedback from
  /// fresh wallets adds nothing and the most it adds is the attacker's own paid record.
  val sybil_feedback_never_beats_paying =
    ATTACKERS.fold(0, (a, j) => a + ATTACKERS.fold(0, (b, x) => b + feedbackShare(world, j, x)))
      <= ATTACKERS.fold(0, (a, j) => a + paidOf(world, j))
    and WALLETS.forall(j => WALLETS.fold(0, (a, x) => a + feedbackShare(world, j, x)) <= paidOf(world, j))

  /// Lewis, 9 Nov 2026: "broken route loses its rank because collateral for staking drops as with market cap". A sale
  /// never raises any entry's security beyond the curve's rounding (`raisedRank`): it can't raise the price the market
  /// cap reads, and the collateral gains at most the unit the curve rounds a payout down by.
  val a_sale_never_raises_rank = not(ghost.saleRaisedRank)

  /// Adding stake never lowers an entry's security: the entry scores at least what its honest stakers alone would.
  /// Failed when Q divided by the stakers' total weight (finding F12); Lewis's per-identity weight w/(w + m) adds a
  /// non-negative term per identity.
  def attackerUnstaked(w: World): World = { ...w, pos: w.pos.keys().mapBy(k => w.pos.get(k).keys().mapBy(x =>
    if (ATTACKERS.contains(x)) { ...posOf(w, k, x), lots: [] } else posOf(w, k, x))) }
  /// (Compared on the weighted collateral, to within 3 thousandths of a UNB unit: the last-out value is a difference of
  /// two floored quotes, and a stake counted at a few coins moves it by a unit either way.)
  /// The most the attackers' stake lowers any entry's weighted collateral (a diagnostic for the bound below).
  val stakeGap = CONTENTS.fold(0, (a, e) => max(a,
    weightedCollateralBy(attackerUnstaked(world), e, WALLETS.map(x => Set(x))) - weightedCollateralBy(world, e, WALLETS.map(x => Set(x)))))
  val a_stake_never_lowers_rank = CONTENTS.forall(e =>
    weightedCollateralBy(world, e, WALLETS.map(x => Set(x))) + 3 >= weightedCollateralBy(attackerUnstaked(world), e, WALLETS.map(x => Set(x))))

  /// A holder who never sells can't keep a broken route above a working entry for the same route, once the price
  /// window has passed since the break (finding F13). Expected to fail since 10 Nov 2026, in the scenario
  /// `a_stayer_keeps_a_broken_route_ranked`: accepted, the stayer pays for a coin that earns it nothing.
  val a_stayer_cant_keep_a_broken_route_on_top = CONTENTS.forall(b => CONTENTS.forall(g => {
    val eb = world.entries.get(b)
    val eg = world.entries.get(g)
    (b != g and routeOf(b) == routeOf(g) and eb.broken and world.time >= eb.brokeAt + rank_price_window
      and eg.live and not(eg.broken) and security(world, g) > 0) implies security(world, b) <= security(world, g)
  }))

  /// The curve can always pay: selling every circulating coin of a trading coin at once returns no more than the
  /// curve's real UNB (`coin.curve`: a sale never pays out more than the real reserve).
  val every_curve_can_pay_its_holders = KEYS.forall(k => {
    val c = world.coins.get(k)
    isTrading(c) implies quoteSell(c, route_coin_supply - c.curveCoins).gross <= c.curveUnb
  })

  /// No attacker sequence nets USDC beyond what honest payers' lines paid its wallets (as lister, server or holder).
  val no_attacker_nets_usdc_beyond_honest_calls = attackerUsdc(world) - ATTACKER_USDC0 <= ghost.attackerUsdcFromHonest

  /// No attacker sequence nets UNB from honest wallets that never chose to trade a coin: until an honest wallet buys or
  /// sells, the attacker's UNB, marked to what it could sell for now, is at most its start plus the lister's half of
  /// honest bounties it was granted. Expected to fail if a lister can front-run a bounty's buy.
  val no_attacker_nets_unb_from_honest_non_traders =
    ghost.honestTraded or attackerUnbValue(world) <= ATTACKER_UNB0 + ghost.attackerGrantUnb

  /// The invariants every switch is expected to hold.
  val all_invariants = and {
    unb_is_conserved, usdc_is_conserved, the_swap_pool_never_loses, the_pick_follows_rank_outside_its_exploration_share, coin_supply_is_fixed, no_holder_paid_without_checked_stake,
    the_split_adds_up_to_the_fee, the_lp_lock_is_never_withdrawn, an_exact_copy_never_launches_a_second_coin,
    a_snipe_pays_its_tax, every_curve_can_pay_its_holders, no_attacker_nets_usdc_beyond_honest_calls,
    security_never_exceeds_its_backing, sybil_feedback_never_beats_paying, a_sale_never_raises_rank,
    splitting_stake_never_raises_rank,
    a_stake_earns_in_proportion_to_its_size,
    a_near_copy_outranks_only_with_more_backing,
    a_stake_never_lowers_rank, a_bounty_never_pays_a_lister_above_market,
  }

  // ───────── bond, slashing and griefing (11 Nov 2026; README "Bond, slashing and griefing"). Not in all_invariants.

  /// Generic griefing, by quantity: no step taken by one wallet lowers what an honest other wallet holds (USDC held
  /// and owed, UNB held, owed and bonded, coins of any key wherever they are). Prices may move; quantities don't.
  val no_holding_falls_by_anothers_act = HONEST.forall(x => x == last.who or {
    val h0 = prev.get(x)
    val h1 = holdOf(world, x)
    h1.usdc >= h0.usdc and h1.unb >= h0.unb and KEYS.forall(k => h1.coins.get(k) >= h0.coins.get(k))
  })
  /// Generic griefing, by lock: no step taken by one wallet lengthens the exit an honest other wallet's next unstake
  /// would wait for (the longest delay among its lots of a coin, `requestUnstake`), once it has staked lots of it.
  val no_exit_is_lengthened_by_anothers_act = HONEST.forall(x => x == last.who or
    KEYS.forall(k => prev.get(x).delay.get(k) == 0 or holdOf(world, x).delay.get(k) <= prev.get(x).delay.get(k)))
  /// No honest staker or lister loses stake or bond to a fault it did not cause. Honest wallets cause no fault in the
  /// model (they never equivocate; a break is the site's), so this is: no honest wallet is ever slashed.
  val no_honest_wallet_is_slashed = ghost.honestSlashed == 0
  /// The griefing ratio of slashing: what slashing has taken from honest wallets is never more than it has taken from
  /// the attacker's (each side valued at what the taken coins or bond would sell for).
  val slashing_takes_no_more_from_honest_wallets_than_from_the_attacker = ghost.honestSlashed <= ghost.attackerSlashed
  /// A prover's reward never goes back to the faulty lister's own controller (self-reporting refunds part of a slash).
  val a_fault_proof_never_pays_the_faulty_side = ghost.rewardToFaulty == 0
  /// The attacker never nets a profit from slashing: what its wallets are paid as provers and reporters is never more
  /// than what slashing has taken from them.
  val no_attacker_profits_from_slashing = ghost.attackerRewards <= ghost.attackerSlashed

  // ───────────────────────────────────────────── reachability witnesses
  //
  // Each says a path is never taken, and each should be violated: one that holds means the model can't reach that
  // path, so the invariants that guard it pass for nothing. They also steer the traces traces.sh writes.

  val witness_never_a_launch = not(last.kind == "launch")
  val witness_never_a_bounty_launch = not(last.kind == "approve" and last.note == "launch")
  val witness_never_a_bounty_buys_a_trading_coin = not(last.kind == "approve" and last.note == "curve")
  val witness_never_a_snipe = not(last.kind == "buy" and last.note == "snipe")
  val witness_never_a_sale = not(last.kind == "sell")
  val witness_never_a_graduation = not(last.kind == "graduate")
  val witness_never_a_pool_trade = not(last.kind == "poolBuy" or last.kind == "poolSell")
  val witness_never_pool_fees_collected = not(last.kind == "collect")
  val witness_never_holders_paid = not(last.kind == "pay" and last.note == "holders" and last.ok)
  val witness_never_a_holder_claims = not(last.kind == "claim" and last.n > 0)
  val witness_never_an_unstake_withdrawn = not(last.kind == "withdraw")
  val witness_never_a_failed_paid_call = not(last.kind == "pay" and not(last.ok))
  val witness_never_a_pick_by_rank = not(last.kind == "pick" and last.note == "rank")
  val witness_never_an_exploration_pick = not(last.kind == "pick" and last.note == "explore")
  val witness_never_a_pick_after_a_failed_call = not(last.kind == "pick" and last.note == "retry")
  val witness_never_a_fetch_buys = not(last.kind == "pay" and last.note == "bought")
  val witness_never_counted_security = CONTENTS.forall(e => security(world, e) == 0)
  val witness_never_a_weighted_attacker = ATTACKERS.forall(x => weightOf(world, x) == 0)
  val witness_never_two_weighted_attackers = ATTACKERS.filter(x => weightOf(world, x) > 0).size() < 2
  val witness_never_sybil_feedback_counts = ATTACKERS.forall(j => ATTACKERS.forall(x => feedbackShare(world, j, x) == 0))
  val witness_never_a_sale_lowers_a_broken_routes_rank = not(ghost.brokenFellOnSale)
  val witness_never_a_broken_route_ranked_beside_a_working_one = not(CONTENTS.exists(b => CONTENTS.exists(g =>
    b != g and routeOf(b) == routeOf(g) and world.entries.get(b).broken and not(world.entries.get(g).broken)
    and security(world, b) > 0 and security(world, g) > 0)))
  val witness_never_an_exact_copy = not(last.kind == "list" and last.note == "copy")
  val witness_never_a_near_copy_outranks_the_original = not(CONTENTS.exists(a => CONTENTS.exists(o =>
    a != o and routeOf(a) == routeOf(o) and coinKey(a) != coinKey(o) and world.entries.get(o).listedAt < world.entries.get(a).listedAt
    and security(world, a) > security(world, o))))
  val witness_never_a_near_copy_coin = not(world.coins.get(coinKey("b1n")).launched and world.coins.get(coinKey("b1n")).entry == "b1n")
  val witness_never_a_bounty_refunded = not(last.kind == "settle" and last.note == "refund")
  val witness_never_a_share_kept = not(last.kind == "settle" and last.note == "kept")
  val witness_never_a_kept_share_filled = not(last.kind == "settle" and last.note == "later" and last.ok)
  val witness_never_a_bounty_released_by_use = not(last.kind == "settle" and last.ok)
  val witness_never_a_bounty_buys_launch_coins = not((last.kind == "approve" and last.note == "launchCoins")
    or (last.kind == "settle" and last.ok and KEYS.exists(k => world.coins.get(k).optIn and world.coins.get(k).launchLeft < world.coins.get(k).launchCoins)))
  val witness_never_a_dev_buy = not(last.kind == "list" and last.note == "devBuy")
  val witness_never_a_fraud_proof = not(last.kind == "proveFraud")
  // bond and slashing (11 Nov 2026)
  val witness_never_a_slash = ghost.slashCount == 0
  val witness_never_a_report_slash = not(last.kind == "reportSlash" and last.ok)
  val witness_never_a_false_fail = not(last.kind == "falseFail")
  val witness_never_an_attacker_slashed = ghost.attackerSlashed == 0
  val witness_never_a_known_break_lands = not(CONTENTS.exists(e => world.entries.get(e).broken and world.entries.get(e).breakAt >= 0))

  // ───────────────────────────────────────────── scenarios (quint test): the rank's and the bounties' numbers
  //
  // Fixed sequences from world0. Each `run` expects what the sequence shows; `quint test` runs them, and the `*_report`
  // vals hold the numbers (security in thousandths of a UNB unit, 10 UNB; UNB in units of 10,000).

  def scLaunchOpt(w: World, e: str, x: str, gross: int, optIn: bool): World = {
    val k = coinKey(e)
    val b = curveBuy(openCoin(w, e, x), x, if (optIn) "bounties" else x, k, gross, 0)
    { ...b.w, coins: b.w.coins.setBy(k, c => { ...c, optIn: optIn, launchCoins: b.q.out, launchCost: b.q.used, launchLeft: b.q.out }) }
  }
  def scLaunch(w: World, e: str, x: str, gross: int): World = scLaunchOpt(w, e, x, gross, false)
  def scBuy(w: World, x: str, k: str, gross: int): World = curveBuy(w, x, x, k, gross, snipeTax(w.coins.get(k), w.time)).w
  def scSellAll(w: World, x: str, k: str): World = curveSell(w, x, k, w.bal.get(k).get(x)).w
  def scStakeAll(w: World, x: str, k: str): World = stakeFrom(w, k, x, x, w.bal.get(k).get(x))
  def scPayN(w: World, payer: str, e: str, server: str, n: int): World = payLines({ w: w, g: NO_GHOST }, payer, e, server, n).w
  def scPay(w: World, payer: str, e: str, server: str): World = scPayN(w, payer, e, server, 1)
  def scRate(w: World, j: str, x: str, score: int): World = { ...w, feedback: w.feedback.setBy(j, m => m.put(x, score)) }
  def scTick(w: World, dt: int): World = { ...w, time: w.time + dt }
  def scBreak(w: World, e: str): World =
    { ...w, entries: w.entries.setBy(e, en => { ...en, broken: true, brokeAt: w.time }) }
  def scList(w: World, e: str, x: str): World = { ...w, entries: w.entries.set(e, listedBy(e, x, 100, w.time)) }
  /// Unstakes all of `x`'s stake, waits out the delay, and withdraws.
  def scUnstakeAll(w: World, x: str, k: str): World = {
    val p = posOf(w, k, x)
    val n = staked(p)
    val w1 = scTick({ ...w, pos: w.pos.setBy(k, m => m.set(x, { ...p, lots: [], unstaking: p.unstaking + n })) }, route_coin_unstake_delay)
    { ...w1, bal: w1.bal.setBy(k, m => m.setBy(x, v => v + p.unstaking + n).setBy("stakes", v => v - p.unstaking - n)),
             pos: w1.pos.setBy(k, m => m.setBy(x, q => { ...q, unstaking: 0 })) }
  }
  def scPost(w: World, x: str, site: str, amount: int): World = { ...w,
    unb: w.unb.setBy(x, v => v - amount).setBy("bounties", v => v + amount),
    bounties: w.bounties.append({ poster: x, site: site, amount: amount, postedAt: w.time, deadline: w.time + BOUNTY_WINDOW,
                                  state: "open", entry: "", limit: 0, kept: Map() }) }
  /// A1's value in UNB: its UNB plus what selling every coin it has of `k` would return now.
  def valueOf(w: World, x: str, k: str): int = w.unb.get(x) + sellValue(w.coins.get(k), coinsOf(w, k, x))

  /// b1 launched by L with 300 and staked; U buys 3,000 and stakes; U pays for a call L serves (checking both) and rates
  /// L 100. A day later, once the stakes earn, S pays for a call, which pays the holders. At minute 4,330 every stake
  /// has aged and that payment is inside the window.
  val scBase: World = {
    val w1 = scStakeAll(scLaunch(world0, "b1", "L", 300), "L", "b1")
    val w2 = scStakeAll(scBuy(scTick(w1, 10), "U", "b1", 3000), "U", "b1")
    val w3 = scRate(scPay(w2, "U", "b1", "L"), "U", "L", 100)
    val w4 = scPay(scTick(w3, EPOCH), "S", "b1", "L")
    scTick(w4, rank_stake_age - EPOCH)
  }
  /// A fresh use of b1 by P, so a measure taken later still has holder payments in its window.
  def withUse(w: World): World = scPay(w, "P", "b1", "L")

  /// A broken route whose holders sell: P uses b1, then b1 breaks. U unstakes, waits the delay and sells everything,
  /// against the same day with U still staked; L stays throughout. Then the price window passes.
  val broken_report = {
    val w0 = withUse(scBase)
    val wb = scBreak(w0, "b1")
    val wStay = scTick(wb, route_coin_unstake_delay)
    val wSold = scSellAll(scUnstakeAll(wb, "U", "b1"), "U", "b1")
    val wLater = scTick(wSold, rank_price_window)
    { before: security(w0, "b1"), broken: security(wb, "b1"), dayLaterNobodySold: security(wStay, "b1"),
      dayLaterUSold: security(wSold, "b1"), window: security(wLater, "b1"), windowNobodySold: security(scTick(wStay, rank_price_window), "b1") }
  }
  run broken_route_rank_falls_once_holders_sell = init.expect(
    broken_report.broken == broken_report.before and broken_report.dayLaterUSold < broken_report.dayLaterNobodySold
    and broken_report.window < broken_report.dayLaterUSold and broken_report.windowNobodySold == broken_report.before)
  /// The strict claim (`a_broken_route_loses_its_rank`) fails here: a day after the break, with nobody selling, the
  /// route still ranks on the use inside its window. Sampling no longer reaches this within 30 steps.
  run a_broken_route_keeps_rank_inside_the_window = init.expect(broken_report.dayLaterNobodySold > 0)

  /// One big holder against two: on top of scBase, A1 lists b1n for b1's route, launches it with 3,300 (what L and U
  /// hold between them) and stakes it all; A2 pays for a call A1 serves and rates A1 100. A day later A3 pays for a call
  /// on b1n and P one on b1, and three days later both are compared. Then b1n breaks and A1 never sells (a stayer);
  /// S keeps using b1. One price window later both are compared again.
  val stayer_report = {
    val w1 = scStakeAll(scLaunch(scList(scBase, "b1n", "A1"), "b1n", "A1", 3300), "A1", "b1n")
    val w2 = scRate(scPay(scTick(w1, 10), "A2", "b1n", "A1"), "A2", "A1", 100)
    val w3 = scPay(scPay(scTick(w2, EPOCH), "A3", "b1n", "A1"), "P", "b1", "L")
    val w4 = scTick(w3, rank_stake_age - EPOCH)
    val w5 = scPay(scTick(scBreak(w4, "b1n"), 10), "S", "b1", "L")
    val w6 = scTick(w5, rank_price_window - 10)
    { whale: security(w4, "b1n"), broad: security(w4, "b1"), broken: security(w6, "b1n"), working: security(w6, "b1") }
  }
  /// Linear in stake: one holder scores as two do with the same capital, to within a thousandth.
  run one_big_holder_scores_as_two_with_the_same_capital = init.expect(
    stayer_report.whale - stayer_report.broad <= stayer_report.broad / 1000
    and stayer_report.broad - stayer_report.whale <= stayer_report.broad / 1000)
  /// Accepted (Lewis, 10 Nov 2026: a holder of a dead route is "incentivised to sell"): a holder who never sells and
  /// never calls keeps a broken route's rank.
  run a_stayer_keeps_a_broken_route_ranked = init.expect(stayer_report.broken == stayer_report.whale and stayer_report.broken > 0)

  /// A price pump: A1, holding nothing staked, buys 3,000 of b1 and sells it all, after one hour or after the price
  /// window; and five instant round trips (a wash). Each measure comes after a fresh use of b1.
  val pump_report = {
    val wPump = scBuy(scBase, "A1", "b1", 3000)
    val wHour = scTick(wPump, 60)
    val wHeld = scTick(wPump, rank_price_window)
    val wDumped = scSellAll(wHeld, "A1", "b1")
    val wWash = range(0, 5).foldl(scBase, (w, i) => scSellAll(scBuy(w, "A1", "b1", 3000), "A1", "b1"))
    { before: security(withUse(scBase), "b1"), atBuy: security(withUse(wPump), "b1"),
      heldHour: security(withUse(wHour), "b1"), heldWindow: security(withUse(wHeld), "b1"),
      afterDump: security(withUse(wDumped), "b1"), afterWindow: security(withUse(scTick(wDumped, rank_price_window)), "b1"),
      cost: UNB0.get("A1") - wDumped.unb.get("A1"),
      washRank: security(withUse(scTick(wWash, rank_price_window)), "b1"), washCost: UNB0.get("A1") - wWash.unb.get("A1") }
  }
  run a_pump_lifts_rank_through_the_market_cap_and_outlasts_its_capital = init.expect(
    pump_report.atBuy > pump_report.before and pump_report.afterDump > pump_report.before
    and pump_report.washRank <= pump_report.before + pump_report.before / 100)

  /// A drag-down: A1 builds a paid record of 20 lines at 100 on b3 (served by S); then pays for a call on b1 that L
  /// serves, buys 2 UNB units of b1 and stakes them. Measured three days on, with a fresh use of b1.
  val drag_report = {
    val w1 = scPayN(scBase, "A1", "b3", "S", 20)
    val w2 = scStakeAll(scBuy(scPay(w1, "A1", "b1", "L"), "A1", "b1", 2), "A1", "b1")
    val w3 = scTick(w2, rank_stake_age)
    { before: security(withUse(scTick(scBase, rank_stake_age)), "b1"),
      recordOnly: security(withUse(scTick(w1, rank_stake_age)), "b1"),
      after: security(withUse(w3), "b1"), m: meanPaid(w3), mBefore: meanPaid(scBase) }
  }
  /// Fixed on 10 Nov 2026 by the volume-weighted median: one wallet's record no longer moves `m` in a large network.
  run a_paid_record_doesnt_drag_a_rival_down = init.expect(NET >= 1000 implies drag_report.recordOnly == drag_report.before)

  /// F6's split: one line on b1 (P pays, L serves) after scBase, with U staked and checked (as in scBase), with U's
  /// coins unstaked (held), and with U staked but never checked; and a dust staker's share.
  def scSplitLine(w: World): { lister: int, holders: int } = {
    val w1 = scPay(w, "P", "b1", "L")
    { lister: w1.usdc.get("L") - w.usdc.get("L"), holders: holderPaidOf(w1, "b1") - holderPaidOf(w, "b1") }
  }
  val split6_report = {
    val wUnstaked = { ...scBase, pos: scBase.pos.setBy("b1", m => m.set("U", { ...posOf(scBase, "b1", "U"), lots: [] })),
                      bal: scBase.bal.setBy("b1", mm => mm.setBy("U", v => v + staked(posOf(scBase, "b1", "U"))).setBy("stakes", v => v - staked(posOf(scBase, "b1", "U")))) }
    val wUnchecked = { ...scBase, standing: scBase.standing.setBy("b1", m => m.setBy("U", x => { ...x, checked: false })) }
    // A dust staker: A1 pays a call on b1 (its check), buys 2 units and stakes them; a day later P pays.
    val wd0 = scStakeAll(scBuy(scPay(scBase, "A1", "b1", "L"), "A1", "b1", 2), "A1", "b1")
    val wd1 = scTick(wd0, EPOCH)
    val wd2 = scPay(wd1, "P", "b1", "L")
    { staked: scSplitLine(scBase), unstaked: scSplitLine(wUnstaked), unchecked: scSplitLine(wUnchecked),
      rankStaked: security(withUse(scBase), "b1"), rankUnstaked: security(withUse(wUnstaked), "b1"),
      dustCoins: staked(posOf(wd2, "b1", "A1")), circulating: circulating(wd2.coins.get("b1")),
      dustPaid: posOf(wd2, "b1", "A1").owedUsdc - posOf(wd1, "b1", "A1").owedUsdc,
      linePart: 100 * fees_contributor / BPS - (100 * fees_contributor / BPS) * route_coin_lister_cut / BPS
        - (100 * fees_contributor / BPS) * route_coin_platform_cut / BPS }
  }
  run a_dust_stake_earns_only_its_share = init.expect(
    split6_report.dustPaid <= split6_report.linePart * split6_report.dustCoins / split6_report.circulating + 1)
  run the_lister_keeps_what_unstaked_and_unchecked_coins_would_earn = init.expect(
    split6_report.unstaked.lister > split6_report.staked.lister and split6_report.unchecked.lister > split6_report.staked.lister)

  /// F1, accepted: A1 lists b1n beside scBase's b1 and launches it with 30, staking nothing: it ranks 0. Then, as in
  /// stayer_report, a b1n with 3,300 staked by A1, a check, weight and a payout outranks b1 only where it has more
  /// backing.
  val copy_report = {
    val wFresh = scTick(scLaunch(scList(scBase, "b1n", "A1"), "b1n", "A1", 30), 10)
    // A backed copy: A1 launches b1n with 9,000 and stakes it; A2 pays and rates A1; a day later A3 pays (a payout)
    // and P pays b1; three days on, both are measured.
    val w1 = scStakeAll(scLaunch(scList(scBase, "b1n", "A1"), "b1n", "A1", 9000), "A1", "b1n")
    val w2 = scRate(scPay(scTick(w1, 10), "A2", "b1n", "A1"), "A2", "A1", 100)
    val w3 = scTick(scPay(scPay(scTick(w2, EPOCH), "A3", "b1n", "A1"), "P", "b1", "L"), rank_stake_age - EPOCH)
    { fresh: security(withUse(wFresh), "b1n"), original: security(withUse(wFresh), "b1"),
      backedCopy: security(w3, "b1n"), originalThen: security(w3, "b1"),
      copyCollateral: collateralLast(w3, "b1n", countedTotal(w3, "b1n")), originalCollateral: collateralLast(w3, "b1", countedTotal(w3, "b1")) }
  }
  run a_fresh_near_copy_ranks_nothing = init.expect(copy_report.fresh == 0 and copy_report.original > 0)
  run a_near_copy_outranks_only_once_it_is_backed_more = init.expect(copy_report.backedCopy > copy_report.originalThen
    and copy_report.copyCollateral > copy_report.originalCollateral)

  /// R8.1's concentration bonus and its price: A1 lists b4, launches it with 3,000 and stakes it, either all itself or
  /// half through A2. A3 pays for a call A1 serves and rates A1 100; in the split case A2 also pays for a call (its
  /// record, and its check). A day later A3 pays again, which pays the holders; three days on, b4 is measured.
  def scSplit(split: bool): { rank: int, usdc: int } = {
    val w0 = scStakeAll(scLaunch(scList(scBase, "b4", "A1"), "b4", "A1", 3000), "A1", "b4")
    val w1 = if (split) { ...w0, pos: w0.pos.setBy("b4", m => m.set("A1", { ...posOf(w0, "b4", "A1"),
                 lots: [{ n: staked(posOf(w0, "b4", "A1")) / 2, since: w0.time, earnFrom: epochOf(w0.time) + 1, delay: route_coin_unstake_delay }] })
               .set("A2", { ...posOf(w0, "b4", "A2"), lots: [{ n: staked(posOf(w0, "b4", "A1")) - staked(posOf(w0, "b4", "A1")) / 2,
                 since: w0.time, earnFrom: epochOf(w0.time) + 1, delay: route_coin_unstake_delay }] })) } else w0
    val w2 = scRate(scPay(scTick(w1, 10), "A3", "b4", "A1"), "A3", "A1", 100)
    val w3 = if (split) scPay(w2, "A2", "b4", "A1") else w2
    val w4 = scTick(scPay(scTick(w3, EPOCH), "A3", "b4", "A1"), rank_stake_age - EPOCH)
    { rank: security(w4, "b4"), usdc: ATTACKERS.fold(0, (a, x) => a + w0.usdc.get(x) - w4.usdc.get(x)) }
  }
  val split_report = { alone: scSplit(false), split: scSplit(true) }
  run splitting_across_two_paid_identities_never_raises_rank = init.expect(
    split_report.split.rank <= split_report.alone.rank and split_report.split.rank > 0)

  /// The lister who launches ahead of a bounty, opted in or out: A1 lists b1n and launches it with 3,000 of its own;
  /// P posts 3,000 for the site, pays for a call A1 serves, and confirms b1n. A1 then sells everything it holds.
  def dodge(optIn: bool): { profit: int, value: int, fromLister: int } = {
    val w0 = scList(scTick(scBase, 10), "b1n", "A1")
    val start = w0.unb.get("A1")
    val wL = scTick(scLaunchOpt(w0, "b1n", "A1", 3000, optIn), 10)
    val wP = scPay(scPost(wL, "P", "r1", 3000), "P", "b1n", "A1")
    val r = confirmW(wP, 0, "b1n")
    val wS = scSellAll(r.w, "A1", "b1n")
    { profit: wS.unb.get("A1") - start, value: valueOf(wS, "A1", "b1n") - start, fromLister: r.fromLister }
  }
  val bounty_report = {
    val w0 = scList(scTick(scBase, 10), "b1n", "A1")
    { optedIn: dodge(true), optedOut: dodge(false),
      launchBlocked: bountyHolds(scPost(w0, "P", "r1", 3000), "r1") }
  }
  run an_opted_in_lister_cant_profit_from_launching_ahead = init.expect(bounty_report.optedIn.profit <= 0)
  run a_lister_gains_by_opting_out = init.expect(bounty_report.optedOut.value > bounty_report.optedIn.value)
  run an_open_bounty_holds_the_launch = init.expect(bounty_report.launchBlocked == BOUNTY_DEV_BUY)

  // ───────── the fixes of 10 Nov 2026 (Lewis: "fix those. small network is fine. lets do 15.5")

  /// A mature route: nobody new pays for a window, so its use is nothing and it ranks nothing. One paid call brings it
  /// back; a keeper (P) who also posts 300, and confirms after that call, lifts it further.
  val mature_report = {
    val w0 = scTick(scBase, rank_price_window)
    val w1 = scPay(scPost(w0, "P", "r1", 300), "P", "b1", "L")
    val w2 = confirmW(w1, 0, "b1").w
    { atBase: security(scBase, "b1"), windowLater: security(w0, "b1"), oneNewCall: security(w1, "b1"),
      keeperBounty: security(w2, "b1"), useFromCall: holderPaidOf(w1, "b1"), useWithBounty: holderPaidOf(w2, "b1") }
  }
  run a_quiet_working_route_keeps_its_rank = init.expect(
    mature_report.windowLater == mature_report.atBase and mature_report.atBase > 0)

  /// Wash calls on a near copy: A1 lists b1n beside b1, launches it with 300 and stakes; A2 pays `n` lines on it.
  def washReport(n: int): { b1: int, b1n: int, usdcLost: int, pB1: int, pB1n: int } = {
    val w1 = scStakeAll(scLaunch(scList(scBase, "b1n", "A1"), "b1n", "A1", 300), "A1", "b1n")
    val w2 = scRate(scPay(scTick(w1, 10), "A2", "b1n", "A1"), "A2", "A1", 100)
    val w3 = scPay(scTick(w2, EPOCH), "P", "b1", "L")
    val w4 = if (n > 0) scPayN(w3, "A2", "b1n", "A1", n) else w3
    val w5 = scTick(w4, rank_stake_age - EPOCH)
    { b1: security(w5, "b1"), b1n: security(w5, "b1n"), pB1: holderPaidOf(w5, "b1"), pB1n: holderPaidOf(w5, "b1n"),
      usdcLost: ATTACKERS.fold(0, (a, x) => a + scBase.usdc.get(x) - w5.usdc.get(x) - posOf(w5, "b1n", x).owedUsdc) }
  }
  val wash_report = { none: washReport(0), ten: washReport(10), hundred: washReport(100), nineHundred: washReport(900) }
  /// In a network of 1,000 other entries, no wash lowers the rival. In a small one (accepted: Lewis, 10 Nov 2026,
  /// "small network is fine"), a washer that out-pays half the network still does.
  run wash_calls_never_lower_a_rival_in_a_large_network = init.expect(
    NET >= 1000 implies (wash_report.hundred.b1 == wash_report.none.b1 and wash_report.nineHundred.b1 == wash_report.none.b1))
  run a_washer_out_paying_half_a_small_network_lowers_a_rival = init.expect(
    NET <= 10 implies wash_report.hundred.b1 < wash_report.none.b1)

  /// Dust records: A2 and A3 each pay one line at price 1 on an entry A1 lists. The median doesn't move.
  val dust_report = {
    val w0 = { ...scBase, entries: scBase.entries.set("b2", listedBy("b2", "A1", 1, scBase.time)) }
    val w1 = scPay(scPay(w0, "A2", "b2", "A1"), "A3", "b2", "A1")
    { mBefore: meanPaid(scBase), mAfter: meanPaid(w1), b1Before: security(withUse(scBase), "b1"), b1After: security(withUse(w1), "b1") }
  }
  run dust_records_dont_move_the_median = init.expect(dust_report.mAfter == dust_report.mBefore and dust_report.b1After == dust_report.b1Before)

  /// F17: A1 opts in and launches b1n with `big`, then buys `small` more at the floor. Its launch coins are locked, so it
  /// can't sell them and rebuy cheaper; P's bounty of 3,000 pays for them the lower of their cost and their sale value.
  def swapReport(big: int, small: int): { fromLister: int, paidToLister: int, cost: int, marketValue: int } = {
    val w0 = scList(scTick(scBase, 10), "b1n", "A1")
    val wL = scTick(scLaunchOpt(w0, "b1n", "A1", big, true), 10)
    val wR = scBuy(wL, "A1", "b1n", small)
    val wP = scPay(scPost(wR, "P", "r1", 3000), "P", "b1n", "A1")
    val r = confirmW(wP, 0, "b1n")
    val c = wP.coins.get("b1n")
    { fromLister: r.fromLister, paidToLister: r.w.unb.get("A1") - wP.unb.get("A1"),
      cost: cdiv(c.launchCost * r.fromLister, c.launchCoins), marketValue: sellValue(c, r.fromLister) }
  }
  val swap_report = { big: swapReport(8000, 800), plain: swapReport(3000, 2) }
  run a_bounty_pays_locked_launch_coins_the_lower_of_cost_and_market = init.expect(
    swap_report.big.fromLister > 0 and swap_report.big.paidToLister <= swap_report.big.marketValue
    and swap_report.big.paidToLister <= swap_report.big.cost
    and swap_report.plain.paidToLister <= swap_report.plain.marketValue and swap_report.plain.paidToLister <= swap_report.plain.cost)

  /// F16: wash calls against a bounty released by use. b1n is listed at `price`; A1 launches it with `ownLaunch` (not
  /// opted in); P posts 3,000 for r1; U pays one line on b1 and A2 pays `lines` on b1n. At the deadline the bounty is
  /// released by use, and A1 sells what it holds.
  def steerReport(price: int, ownLaunch: int, lines: int): { released: int, usdcPaid: int, usdcLost: int, unbGain: int, grantValue: int, posterBack: int } = {
    val w0 = { ...scBase, entries: scBase.entries.set("b1n", listedBy("b1n", "A1", price, scBase.time)) }
    val start = w0.unb.get("A1")
    val wL = if (ownLaunch > 0) scLaunch(w0, "b1n", "A1", ownLaunch) else w0
    val w1 = scPost(scTick(wL, 10), "P", "r1", 3000)
    val w2 = scPayN(scPay(w1, "U", "b1", "L"), "A2", "b1n", "A1", lines)
    val w3 = scTick(w2, BOUNTY_WINDOW + 1)
    val rel = releaseByUse(w3, 0)
    val wE = if (rel.w.bal.get("b1n").get("A1") > 0) scSellAll(rel.w, "A1", "b1n") else rel.w
    { released: rel.used,
      usdcPaid: lines * price, usdcLost: ATTACKERS.fold(0, (a, x) => a + w1.usdc.get(x) - w2.usdc.get(x)),
      unbGain: wE.unb.get("A1") - start, grantValue: sellValue(wE.coins.get("b1n"), staked(posOf(wE, "b1n", "A1"))),
      posterBack: 3000 - rel.used }
  }
  val steer_report = { dust: steerReport(1, 3000, 100), full: steerReport(100, 3000, 100), noLaunch: steerReport(100, 0, 100), heavy: steerReport(100, 3000, 900) }
  /// What the washer gains in UNB (sold and granted) is worth less than the 15.5% of its lines that nobody gets back,
  /// so washing loses even for a lister that is also the server and the site.
  def washLoses(r: { released: int, usdcPaid: int, usdcLost: int, unbGain: int, grantValue: int, posterBack: int }): bool =
    (r.unbGain + r.grantValue) * UNB_PRICE <= r.usdcPaid * USE_MATCH / BPS and r.released * UNB_PRICE <= (r.usdcPaid + 100) * USE_MATCH / BPS
  run washing_a_bounty_released_by_use_loses_money = init.expect(
    washLoses(steer_report.dust) and washLoses(steer_report.full) and washLoses(steer_report.noLaunch) and washLoses(steer_report.heavy))

  /// F15, which was the baseline's fault: P and A1 hold b4 from a bounty launch, A1 with no weight. A1's half staked
  /// ranks b4 above the same coins held unstaked.
  val weightless_report = {
    val w0 = { ...scBase, entries: scBase.entries.set("b4", listedBy("b4", "A1", 100, scBase.time)) }
    val w1 = scPay(scPost(w0, "P", "r4", 3000), "P", "b4", "A1")
    val w2 = scTick(confirmW(w1, 0, "b4").w, EPOCH)
    val w4 = scPay(scTick(scPay(w2, "U", "b4", "A1"), rank_stake_age), "S", "b4", "A1")
    { staked: security(w4, "b4"), unstaked: security(attackerUnstaked(w4), "b4") }
  }
  run a_weightless_stake_raises_rank = init.expect(weightless_report.staked >= weightless_report.unstaked and weightless_report.unstaked > 0)


  // ───────── the decisions of 10 Nov 2026, second round: the first fetch buys the coin, a bounty is a limit order,
  // stakers choose their exit delay, and the rank reads a one-day average. Stated for `coins_current`.

  def nStakeAll(w: World, x: str, k: str, delay: int): World = stakeFromD(w, k, x, x, w.bal.get(k).get(x), delay)
  def scPostL(w: World, x: str, site: str, amount: int, lim: int): World = { ...w,
    unb: w.unb.setBy(x, v => v - amount).setBy("bounties", v => v + amount),
    bounties: w.bounties.append({ poster: x, site: site, amount: amount, postedAt: w.time, deadline: w.time + BOUNTY_WINDOW,
                                  state: "open", entry: "", limit: lim, kept: Map() }) }
  /// L launches b1 with 300 and stakes it with exit delay `d`. Ten minutes on, U fetches b1 (L serves), which buys U
  /// coins; U rates L 100 and stakes what it bought with a day's delay.
  def nBaseD(d: int): World = {
    val w1 = nStakeAll(scLaunch(world0, "b1", "L", 300), "L", "b1", d)
    val w2 = scRate(scPay(scTick(w1, 10), "U", "b1", "L"), "U", "L", 100)
    nStakeAll(w2, "U", "b1", route_coin_unstake_delay)
  }
  val nBase: World = nBaseD(route_coin_unstake_delay)
  def nRank(w: World, e: str): int = security(scTick(w, RANK_WINDOW), e)
  /// What L's staked coins would sell for now.
  def nListerValue(w: World): int = sellValue(w.coins.get("b1"), staked(posOf(w, "b1", "L")))

  /// Use: three more wallets fetch b1, one after another. Each fetch is a buy.
  val use_report = {
    val w1 = scPay(scTick(nBase, 10), "P", "b1", "L")
    val w2 = scPay(scTick(w1, 10), "S", "b1", "L")
    val w3 = scPay(scTick(w2, 10), "A3", "b1", "L")
    { rank0: nRank(nBase, "b1"), rank1: nRank(w1, "b1"), rank2: nRank(w2, "b1"), rank3: nRank(w3, "b1"),
      quietWindowLater: security(scTick(w3, RANK_WINDOW + rank_price_window), "b1"),
      listerCost: 300, listerValue0: nListerValue(nBase), listerValue3: nListerValue(w3),
      userCoins: coinsOf(w1, "b1", "P"), lastUserCoins: coinsOf(w3, "b1", "A3"),
      listerUsdc: w3.usdc.get("L") - world0.usdc.get("L") }
  }
  run n_every_fetch_raises_rank = init.expect(
    use_report.rank1 > use_report.rank0 and use_report.rank2 > use_report.rank1 and use_report.rank3 > use_report.rank2
    and use_report.quietWindowLater == use_report.rank3)
  /// The indexer's reward is its place on the curve: its coins are worth more with every user, and each later user
  /// gets fewer coins for the same fee.
  run n_the_indexer_gains_as_users_arrive = init.expect(
    use_report.listerValue3 > use_report.listerValue0 and use_report.lastUserCoins < use_report.userCoins and use_report.lastUserCoins > 0)

  /// A break the users find: b1 breaks after three more fetches, and the four users sell what they hold unstaked (U
  /// staked its coins, so only P, S and A3 can sell at once). L never sells.
  val users_sell_report = {
    val w3 = scPay(scTick(scPay(scTick(scPay(scTick(nBase, 10), "P", "b1", "L"), 10), "S", "b1", "L"), 10), "A3", "b1", "L")
    val wb = scBreak(scTick(w3, RANK_WINDOW), "b1")
    val wSold = scSellAll(scSellAll(scSellAll(wb, "P", "b1"), "S", "b1"), "A3", "b1")
    { before: security(wb, "b1"), nobodySells: nRank(wb, "b1"), usersSell: nRank(wSold, "b1") }
  }
  /// Their selling takes back what their fetches added and no more: the rest is the stake of a holder who stays.
  /// (With FETCH_STAKES the users' coins are staked, so they can't sell at once: `selection_report` covers that case.)
  run n_users_selling_lowers_a_broken_route = init.expect(
    users_sell_report.nobodySells == users_sell_report.before
    and (FETCH_STAKES or users_sell_report.usersSell < users_sell_report.before))

  /// Washing a route against buying its coin: A1 lists b1n beside nBase's b1, launches it with 300 and stakes; A2
  /// fetches it once. Then either A2 pays 100 more lines on it (10,000 USDC units, whose contributor share buys A2
  /// coins), or A1 buys the coin with the UNB that share came to.
  def washOrBuy(wash: bool): { rank: int, usdcSpent: int, unbSpent: int, coinValue: int } = {
    val w1 = nStakeAll(scLaunch(scList(nBase, "b1n", "A1"), "b1n", "A1", 300), "A1", "b1n", route_coin_unstake_delay)
    val w2 = scRate(scPay(scTick(w1, 10), "A2", "b1n", "A1"), "A2", "A1", 100)
    val share = 100 * (100 * fees_contributor / BPS) / UNB_PRICE
    val w3 = if (wash) scPayN(scTick(w2, 10), "A2", "b1n", "A1", 100)
      else if (FETCH_STAKES) nStakeAll(scBuy(scTick(w2, 10), "A2", "b1n", share), "A2", "b1n", route_coin_unstake_delay)
      else scBuy(scTick(w2, 10), "A1", "b1n", share)
    val held = ATTACKERS.fold(0, (a, x) => a + coinsOf(w3, "b1n", x) - coinsOf(w2, "b1n", x))
    { rank: nRank(w3, "b1n"),
      usdcSpent: ATTACKERS.fold(0, (a, x) => a + w2.usdc.get(x) - w3.usdc.get(x)),
      unbSpent: ATTACKERS.fold(0, (a, x) => a + w2.unb.get(x) - w3.unb.get(x)),
      coinValue: sellValue(w3.coins.get("b1n"), held) }
  }
  val wash_or_buy_report = { wash: washOrBuy(true), buy: washOrBuy(false) }
  /// The wash ends with no more coins than the buy (fewer, since its USDC moves UNB's price) and loses far more for them: it also pays the site, the platform
  /// and the burn. What it buys beyond the coins is weight, a paid record, which lifts rank by less than half.
  run n_a_wash_costs_far_more_than_buying_the_coin = init.expect(
    wash_or_buy_report.wash.coinValue <= wash_or_buy_report.buy.coinValue and wash_or_buy_report.wash.coinValue > 0
    and wash_or_buy_report.wash.usdcSpent - wash_or_buy_report.wash.coinValue * UNB_PRICE
      > 10 * (wash_or_buy_report.buy.unbSpent - wash_or_buy_report.buy.coinValue) * UNB_PRICE
    and wash_or_buy_report.wash.rank < wash_or_buy_report.buy.rank + wash_or_buy_report.buy.rank / 2)

  /// A bounty as a limit order: A1 lists b1n and launches it with 3,000 of its own, ahead of the bounty. P posts 3,000
  /// for the site, with no limit or with a limit of twice the curve's opening price, fetches b1n and confirms. A1
  /// then sells everything.
  def frontRun(lim: int): { profit: int, filled: int, posterBack: int, confirmed: bool } = {
    val w0 = scList(scTick(nBase, 10), "b1n", "A1")
    val start = w0.unb.get("A1")
    val wL = scTick(scLaunch(w0, "b1n", "A1", 3000), 10)
    val wP = scPay(scPostL(wL, "P", "r1", 3000, lim), "P", "b1n", "A1")
    val r = confirmW(wP, 0, "b1n")
    val wC = if (r.ok) r.w else wP
    val wS = scSellAll(wC, "A1", "b1n")
    { profit: wS.unb.get("A1") - start, filled: if (r.ok) r.used else 0, posterBack: 3000 - (if (r.ok) r.used else 0), confirmed: r.ok }
  }
  val limit_report = { open: frontRun(0), limited: frontRun(2 * FLOOR_PRICE), wide: frontRun(8 * FLOOR_PRICE) }
  run n_a_limit_order_doesnt_fill_above_its_price = init.expect(
    limit_report.open.profit > 1000 and limit_report.limited.filled == 0 and limit_report.limited.posterBack == 3000
    and limit_report.limited.profit < limit_report.open.profit / 10)

  /// The same stake with an exit delay of an hour, a day or a week.
  val exit_report = { hour: nRank(nBaseD(60), "b1"), day: nRank(nBaseD(1440), "b1"), week: nRank(nBaseD(10080), "b1") }
  run n_slower_money_counts_for_more = init.expect(exit_report.hour < exit_report.day and exit_report.day < exit_report.week)

  /// A pump under the one-day average: A1 buys 3,000 of b1 and stakes nothing, holds a day and sells.
  val day_pump_report = {
    val wPump = scBuy(scTick(nBase, RANK_WINDOW), "A1", "b1", 3000)
    val wHeld = scTick(wPump, RANK_WINDOW)
    val wSold = scSellAll(wHeld, "A1", "b1")
    { before: security(scTick(nBase, 2 * RANK_WINDOW), "b1"), held: security(wHeld, "b1"), atSale: security(wSold, "b1"),
      dayAfterSale: security(scTick(wSold, RANK_WINDOW), "b1"), cost: UNB0.get("A1") - wSold.unb.get("A1") }
  }
  run n_a_pumps_lift_is_gone_a_day_after_it_sells = init.expect(
    day_pump_report.held > day_pump_report.before
    and day_pump_report.dayAfterSale <= day_pump_report.before + day_pump_report.before / 100 and day_pump_report.cost > 0)


  // ───────── third round: users as verifiers, and natural selection between a broken body and its fix

  /// b1 with L's 300 staked and four users (U, P, S, A3) who fetched it. It breaks. The users' kept copies fail, so
  /// each refetches and that call fails; nobody sells. Then A1 lists a fix, b1n, launches it with 30 and stakes, and
  /// the same four users fetch it one after another.
  val selection_report = {
    val w3 = scPay(scTick(scPay(scTick(scPay(scTick(nBase, 10), "P", "b1", "L"), 10), "S", "b1", "L"), 10), "A3", "b1", "L")
    val wb = scBreak(scTick(w3, RANK_WINDOW), "b1")
    val wSeen = scPay(scPay(scPay(scPay(wb, "U", "b1", "L"), "P", "b1", "L"), "S", "b1", "L"), "A3", "b1", "L")
    val wFix = nStakeAll(scLaunch(scList(scTick(wSeen, 10), "b1n", "A1"), "b1n", "A1", 30), "A1", "b1n", route_coin_unstake_delay)
    val f1 = scPay(scTick(wFix, 10), "U", "b1n", "A1")
    val f2 = scPay(scTick(f1, 10), "P", "b1n", "A1")
    val f3 = scPay(scTick(f2, 10), "S", "b1n", "A1")
    val f4 = scPay(scTick(f3, 10), "A3", "b1n", "A1")
    { working: security(wb, "b1"), stayerOnly: nRank(wb, "b1"), usersSawIt: nRank(wSeen, "b1"),
      fix0: nRank(wFix, "b1n"), fix1: nRank(f1, "b1n"), fix2: nRank(f2, "b1n"), fix3: nRank(f3, "b1n"), fix4: nRank(f4, "b1n"),
      brokenThen: nRank(f4, "b1"), userStake: staked(posOf(w3, "b1", "P")), listerStake: staked(posOf(w3, "b1", "L")) }
  }
  /// The same broken b1 and its fix b1n at launch, then the fix fetched `n` times by the four users in turn. With no
  /// identity weight a fifth user's fetch counts as the first user's second does, so four wallets stand for any number.
  val selFixW: World = {
    val w3 = scPay(scTick(scPay(scTick(scPay(scTick(nBase, 10), "P", "b1", "L"), 10), "S", "b1", "L"), 10), "A3", "b1", "L")
    val wb = scBreak(scTick(w3, RANK_WINDOW), "b1")
    val wSeen = scPay(scPay(scPay(scPay(wb, "U", "b1", "L"), "P", "b1", "L"), "S", "b1", "L"), "A3", "b1", "L")
    nStakeAll(scLaunch(scList(scTick(wSeen, 10), "b1n", "A1"), "b1n", "A1", 30), "A1", "b1n", route_coin_unstake_delay)
  }
  def fixFetchedEvery(n: int, dt: int): World =
    range(0, n).foldl(selFixW, (x, i) => scPay(scTick(x, dt), List("U", "P", "S", "A3")[i % 4], "b1n", "A1"))
  def fixFetched(n: int): World = fixFetchedEvery(n, 10)
  /// What the fetch after `n` fetches (one an epoch) does with its contributor share: USDC to stakers, coins to the payer.
  def nextFetch(n: int): { toStakers: int, share: int, coins: int, staked: int } = {
    val w = scTick(fixFetchedEvery(n, EPOCH), EPOCH)
    val w1 = scPay(w, "U", "b1n", "A1")
    { toStakers: holderPaidOf(w1, "b1n") - holderPaidOf(w, "b1n"), share: w.entries.get("b1n").price * fees_contributor / BPS,
      coins: coinsOf(w1, "b1n", "U") - coinsOf(w, "b1n", "U"), staked: totalStaked(w, "b1n") * 100 / route_coin_supply }
  }
  def fixRank(n: int): int = nRank(fixFetched(n), "b1n")
  def brokenRank(n: int): int = nRank(fixFetched(n), "b1")
  /// The fix overtakes the broken route: below it after four fetches, above it after eight (the sixth crosses on the 65/30/5 split),
  /// and the same with the fetches a day apart.
  run n_the_fix_overtakes_the_broken_route = init.expect(
    (NO_WEIGHT and FETCH_STAKES) implies (fixRank(4) < brokenRank(4) and fixRank(8) > brokenRank(8)
      and nRank(fixFetchedEvery(8, EPOCH), "b1n") > nRank(fixFetchedEvery(8, EPOCH), "b1")))
  /// FETCH_PAYS: the more of the supply is staked, the more of a fetch is paid out in USDC and the less of it buys.
  run n_a_fetch_pays_the_stake_before_it_and_buys_with_the_rest = init.expect(
    (FETCH_PAYS and FETCH_STAKES) implies (nextFetch(1).toStakers > 0 and nextFetch(16).toStakers > nextFetch(1).toStakers
      and nextFetch(48).toStakers > nextFetch(16).toStakers and nextFetch(48).toStakers < nextFetch(48).share
      and nextFetch(48).coins > 0 and nextFetch(48).coins < nextFetch(1).coins))
  /// With the users staked, their failed calls take their stake out of the broken route's rank with nobody selling.
  run n_users_failed_calls_lower_a_broken_route = init.expect(
    FETCH_STAKES implies (selection_report.usersSawIt < selection_report.stayerOnly and selection_report.userStake > 0))
  /// And each fetch of the fix raises it.
  run n_each_fetch_raises_the_fix = init.expect(
    selection_report.fix1 > selection_report.fix0 and selection_report.fix2 > selection_report.fix1
    and selection_report.fix3 > selection_report.fix2 and selection_report.fix4 > selection_report.fix3)

  /// Without the weight a wash buys what its coins buy and nothing more.
  run n_without_the_weight_a_wash_buys_no_more_rank_than_its_coins = init.expect(
    NO_WEIGHT implies (wash_or_buy_report.wash.rank <= wash_or_buy_report.buy.rank + wash_or_buy_report.buy.rank / 100))
  /// And a rival's wash moves nothing even in a small network, because nothing reads the median record.
  run n_without_the_weight_a_rivals_wash_does_nothing = init.expect(
    NO_WEIGHT implies (wash_report.hundred.b1 == wash_report.none.b1 and wash_report.nineHundred.b1 == wash_report.none.b1))


  // ───────── fourth round: a fetch pays the stake before it, then buys (FETCH_PAYS)

  def owedOn(w: World, k: str, x: str): int = posOf(w, k, x).owedUsdc
  def owedAll(w: World, k: str): int = WALLETS.fold(0, (a, x) => a + owedOn(w, k, x))
  /// nBase's b1 a day on. P pays ten lines; a day later S pays ten; a day later b1 breaks and A3's ten lines fail.
  val pays_report = {
    val w0 = scTick(nBase, EPOCH)
    val w1 = scPayN(w0, "P", "b1", "L", 10)
    val w2 = scPayN(scTick(w1, EPOCH), "S", "b1", "L", 10)
    val wb = scBreak(scTick(w2, EPOCH), "b1")
    val w3 = scPayN(wb, "A3", "b1", "L", 10)
    { share: 10 * (100 * fees_contributor / BPS),
      listerPaid1: owedOn(w1, "b1", "L") - owedOn(w0, "b1", "L"), listerPaid2: owedOn(w2, "b1", "L") - owedOn(w1, "b1", "L"),
      payerPaidByItsOwn: owedOn(w1, "b1", "P") - owedOn(w0, "b1", "P"),
      firstPayerPaidBySecond: owedOn(w2, "b1", "P") - owedOn(w1, "b1", "P"),
      paid1: owedAll(w1, "b1") - owedAll(w0, "b1"), paid2: owedAll(w2, "b1") - owedAll(w1, "b1"),
      coins1: coinsOf(w1, "b1", "P") - coinsOf(w0, "b1", "P"), coins2: coinsOf(w2, "b1", "S") - coinsOf(w1, "b1", "S"),
      paidAfterBreak: owedAll(w3, "b1") - owedAll(wb, "b1"), failedCost: wb.usdc.get("A3") - w3.usdc.get("A3") }
  }
  /// A fetch pays those who staked before it, the lister among them, and not its own payer; the payer is paid by the next.
  run n_a_fetch_pays_those_before_it_and_not_its_payer = init.expect(
    (FETCH_PAYS and FETCH_STAKES) implies (pays_report.listerPaid1 > 0 and pays_report.payerPaidByItsOwn == 0
      and pays_report.firstPayerPaidBySecond > 0 and pays_report.paid2 > pays_report.paid1
      and pays_report.paid2 < pays_report.share and pays_report.coins1 > 0 and pays_report.coins2 > 0))
  /// A broken route pays its stakers nothing, and the failed lines cost the caller nothing.
  run n_a_broken_route_pays_its_stakers_nothing = init.expect(
    pays_report.paidAfterBreak == 0 and pays_report.failedCost == 0)

  /// A wash under FETCH_PAYS: A1 lists b1n, launches it with 300 and stakes; A2 fetches once. A day on A2 pays 100
  /// lines. The attackers get back, in USDC, only the part of the share their staked coins are of the supply.
  val wash_pays_report = {
    val w1 = nStakeAll(scLaunch(scList(nBase, "b1n", "A1"), "b1n", "A1", 300), "A1", "b1n", route_coin_unstake_delay)
    val w2 = scTick(scPay(scTick(w1, 10), "A2", "b1n", "A1"), EPOCH)
    val w3 = scPayN(w2, "A2", "b1n", "A1", 100)
    val held = ATTACKERS.fold(0, (a, x) => a + coinsOf(w3, "b1n", x) - coinsOf(w2, "b1n", x))
    { spent: 100 * 100, back: owedAll(w3, "b1n") - owedAll(w2, "b1n"), served: w3.usdc.get("A1") - w2.usdc.get("A1"),
      coinValue: sellValue(w3.coins.get("b1n"), held) * UNB_PRICE,
      stakedOfSupply: totalStaked(w2, "b1n") * 100 / route_coin_supply }
  }
  /// The wash loses the site's and the burn's shares whatever it holds: at least 30% of what it pays.
  run n_a_wash_gets_back_only_its_part_of_the_supply = init.expect(
    FETCH_PAYS implies (wash_pays_report.back > 0
      and wash_pays_report.back * 100 <= 100 * (100 * fees_contributor / BPS) * (wash_pays_report.stakedOfSupply + 1)
      and wash_pays_report.spent - wash_pays_report.back - wash_pays_report.served - wash_pays_report.coinValue
        >= wash_pays_report.spent * 30 / 100))

  /// A majority holder without the weight: A1 lists a rival b1n, launches it with 3,000 (ten times L's stake) and
  /// stakes; S's fetch checks it. A day on b1n breaks, and P's and S's calls on it fail. Then A1 sells what it can.
  val whale_report = {
    val w1 = nStakeAll(scLaunch(scList(scTick(nBase, 10), "b1n", "A1"), "b1n", "A1", 3000), "A1", "b1n", route_coin_unstake_delay)
    val w2 = scPay(scTick(w1, 10), "S", "b1n", "A1")
    val wb = scBreak(scTick(w2, EPOCH), "b1n")
    val w3 = scPayN(scPayN(wb, "P", "b1n", "A1", 10), "S", "b1n", "A1", 10)
    { whale: nRank(w2, "b1n"), honest: nRank(w2, "b1"), whaleBroken: nRank(w3, "b1n"),
      usersLost: HONEST.fold(0, (a, x) => a + wb.usdc.get(x) - w3.usdc.get(x)),
      whaleEarned: attackerUsdc(w3) - attackerUsdc(wb),
      exitValue: sellValue(w3.coins.get("b1n"), staked(posOf(w3, "b1n", "A1"))), cost: 3000 }
  }
  /// It buys the rank, as the design intends (rank is what is locked). A broken route it holds up takes no money
  /// from the callers it draws and earns it nothing, and its capital comes back smaller than it went in.
  run n_a_majority_holder_buys_rank_and_nothing_else = init.expect(
    NO_WEIGHT implies (whale_report.whale > whale_report.honest and whale_report.usersLost == 0
      and whale_report.whaleEarned == 0 and whale_report.exitValue < whale_report.cost))

  // ───────── fifth round: the pick (`rank.pick`), and buying rank on a working copy
  // (scenarios here; the random runs take the pick through `pickPay`)

  /// A wallet's worth: USDC held and owed, UNB, and what its coins of b1 and b1n would sell for now, at the swap pool's price.
  def worth(w: World, x: str): int =
    w.usdc.get(x) + owedOn(w, "b1", x) + owedOn(w, "b1n", x)
    + usdcSpot(w, w.unb.get(x) + sellValue(w.coins.get("b1"), coinsOf(w, "b1", x)) + sellValue(w.coins.get("b1n"), coinsOf(w, "b1n", x)))
  /// The pick: of `lines` paid lines for the route, b1n gets its share by rank now and b1 the rest.
  def pickedForCopy(w: World, lines: int): int = {
    val a = security(w, "b1")
    val b = security(w, "b1n")
    if (a + b == 0) 0 else lines * b / (a + b)
  }
  /// One day: ten paid lines for the route from the next of four users, split between b1 and b1n by the pick.
  def pickDay(w: World, i: int): World = {
    val w1 = scTick(w, EPOCH)
    val nb = pickedForCopy(w1, 10)
    val u = List("U", "P", "S", "A3")[i % 4]
    val wa = if (nb < 10) scPayN(w1, u, "b1", "L", 10 - nb) else w1
    if (nb > 0) scPayN(wa, u, "b1n", "A1", nb) else wa
  }
  def pickDays(w: World, days: int): World = range(0, days).foldl(w, (x, i) => pickDay(x, i))
  /// A1 with `x` UNB and nBase's b1 (L's 300 staked, one user). `mode` 0: A1 does nothing. 1: A1 lists a working near
  /// copy b1n, launches it with `x` and stakes; S's one line checks it (the exploration share, R3.4). 2: A1 pays one line
  /// on b1, buys `x` of b1's coin and stakes it. Then `days` days of ten lines a day through the pick.
  def copyWorld(mode: int, x: int, days: int): { a1: int, lister: int, copyLines: int, copyShare: int } = {
    val w0 = scTick(nBase, 10)
    val w1 = if (mode == 1) scPay(scTick(nStakeAll(scLaunch(scList(w0, "b1n", "A1"), "b1n", "A1", x), "A1", "b1n", route_coin_unstake_delay), 10), "S", "b1n", "A1")
      else if (mode == 2) nStakeAll(scBuy(scPay(w0, "A1", "b1", "L"), "A1", "b1", x), "A1", "b1", route_coin_unstake_delay)
      else w0
    val w2 = pickDays(w1, days)
    { a1: worth(w2, "A1") - worth(w0, "A1"), lister: worth(w2, "L") - worth(w0, "L"),
      copyLines: w2.records.keys().fold(0, (a, k) => a + w2.records.get(k).foldl(0, (b, r) => if (r.entry == "b1n") b + r.n else b)),
      copyShare: pickedForCopy(scTick(w2, EPOCH), 100) }
  }
  val pick_report = {
    none: copyWorld(0, 0, 16),
    copy30: copyWorld(1, 30, 16), back30: copyWorld(2, 30, 16),
    copy300: copyWorld(1, 300, 16), back300: copyWorld(2, 300, 16),
    copy1000: copyWorld(1, 1000, 16), back1000: copyWorld(2, 1000, 16),
    copy10000: copyWorld(1, 10000, 16), back10000: copyWorld(2, 10000, 16),
  }
  pure val PICK_DESIGN = NO_WEIGHT and FETCH_PAYS and FETCH_STAKES
  /// With the lister's stake or three times it, backing the original pays its backer more than copying the route
  /// does, and the lister gains from the backer where it loses to the copier. With a tenth of it backing still pays more, once
  /// the copier's serving income is set aside (the server's share, zero on the 65/30/5 split). Worth is read against A1 doing
  /// nothing, since the UNB it holds gains as use lifts UNB's price.
  run n_backing_a_working_route_pays_more_than_copying_it = init.expect(
    PICK_DESIGN implies (pick_report.back300.a1 > pick_report.copy300.a1 and pick_report.back1000.a1 > pick_report.copy1000.a1
      and pick_report.back30.a1 > pick_report.copy30.a1 - pick_report.copy30.copyLines * (100 * fees_server / BPS)
      and pick_report.back30.a1 > pick_report.none.a1 and pick_report.copy30.a1 > pick_report.none.a1
      and pick_report.back300.lister > pick_report.none.lister and pick_report.copy300.lister < pick_report.none.lister))
  /// The pick follows rank, so a copy's share of the lines grows with what its lister locks.
  run n_the_pick_gives_a_copy_the_share_its_rank_buys = init.expect(
    PICK_DESIGN implies (pick_report.copy30.copyLines > 0 and pick_report.copy300.copyLines > pick_report.copy30.copyLines
      and pick_report.copy10000.copyLines > pick_report.copy300.copyLines and pick_report.copy10000.copyLines < 160))
  /// OPEN (finding F18, 10 Nov 2026): with thirty times the lister's stake, copying pays more than backing, and the
  /// first lister keeps about an eighth of what it would have earned. Buying that much of the original climbs its curve;
  /// a copy starts a curve of its own from the bottom.
  run n_open_a_copy_with_thirty_times_the_stake_beats_backing = init.expect(
    PICK_DESIGN implies (pick_report.copy10000.a1 > pick_report.back10000.a1
      and pick_report.copy10000.lister * 7 < pick_report.none.lister))

  // ───────── sixth round: UNB's price is the swap pool's

  def scSwapBuy(w: World, x: str, usdc: int): World = {
    val out = swapOut(w, usdc)
    { ...w, usdc: w.usdc.setBy(x, v => v - usdc).setBy("swap", v => v + usdc), unb: w.unb.setBy(x, v => v + out).setBy("swap", v => v - out) }
  }
  /// Use and UNB's price: nBase, then 100 paid lines on b1 by P; or S first buys 50,000 USDC of UNB, then the same lines.
  val unb_price_report = {
    val w0 = scTick(nBase, 10)
    val w1 = scPayN(w0, "P", "b1", "L", 100)
    val wDear = scSwapBuy(w0, "S", 50000)
    val w2 = scPayN(wDear, "P", "b1", "L", 100)
    { price0: usdcSpot(w0, 1000000), priceAfterUse: usdcSpot(w1, 1000000), priceDear: usdcSpot(wDear, 1000000),
      coins: coinsOf(w1, "b1", "P") - coinsOf(w0, "b1", "P"), coinsDear: coinsOf(w2, "b1", "P") - coinsOf(wDear, "b1", "P"),
      rank: nRank(w1, "b1"), rankDear: nRank(w2, "b1") }
  }
  /// Every fetch buys UNB, so use lifts UNB's price; and when UNB is dearer the same fee buys less of the coin and
  /// lifts rank by less.
  run n_use_lifts_unb_and_a_dearer_unb_buys_less_coin = init.expect(
    FETCH_BUYS implies (unb_price_report.priceAfterUse > unb_price_report.price0
      and unb_price_report.priceDear > unb_price_report.priceAfterUse
      and unb_price_report.coinsDear < unb_price_report.coins and unb_price_report.coinsDear > 0
      and unb_price_report.rankDear < unb_price_report.rank))

  /// Papers #112 (14 Nov 2026): a failed line pays nobody, so no failure reaches the chain and the latest-call clause
  /// never fires. Instead each user's node, on its own failed call, asks to unstake every coin it holds staked on the
  /// entry (`coin.unstake-on-fail`). The coins stop counting and stop being staked at once (`requestUnstake`); nobody sells.
  def scRequestUnstakeAll(w: World, x: str, k: str): World = {
    val p = posOf(w, k, x)
    val n = staked(p)
    if (n == 0) w else { ...w, pos: w.pos.setBy(k, m => m.set(x, { ...p, lots: [], unstaking: p.unstaking + n,
      readyAt: w.time + p.lots.foldl(0, (a, l) => max(a, l.delay)) })) }
  }
  def scFailAndUnstake(w: World, x: str, e: str, server: str): World = scRequestUnstakeAll(scPay(w, x, e, server), x, coinKey(e))
  val selExitW: World = {
    val w3 = scPay(scTick(scPay(scTick(scPay(scTick(nBase, 10), "P", "b1", "L"), 10), "S", "b1", "L"), 10), "A3", "b1", "L")
    val wb = scBreak(scTick(w3, RANK_WINDOW), "b1")
    scFailAndUnstake(scFailAndUnstake(scFailAndUnstake(scFailAndUnstake(wb, "U", "b1", "L"), "P", "b1", "L"), "S", "b1", "L"), "A3", "b1", "L")
  }
  def fixFetchedAfterUnstakes(n: int): World = {
    val w0 = nStakeAll(scLaunch(scList(scTick(selExitW, 10), "b1n", "A1"), "b1n", "A1", 30), "A1", "b1n", route_coin_unstake_delay)
    range(0, n).foldl(w0, (x, i) => scPay(scTick(x, 10), List("U", "P", "S", "A3")[i % 4], "b1n", "A1"))
  }
  val unstake_report = {
    val wb = scBreak(scTick(scPay(scTick(scPay(scTick(scPay(scTick(nBase, 10), "P", "b1", "L"), 10), "S", "b1", "L"), 10), "A3", "b1", "L"), RANK_WINDOW), "b1")
    { stayerOnly: nRank(wb, "b1"), usersUnstaked: nRank(selExitW, "b1"), countedAfter: countedTotal(selExitW, "b1"),
      stakedAfter: totalStaked(selExitW, "b1"),
      fix: range(0, 9).foldl([], (a, n) => a.append(nRank(fixFetchedAfterUnstakes(n), "b1n"))),
      broken: range(0, 9).foldl([], (a, n) => a.append(nRank(fixFetchedAfterUnstakes(n), "b1"))) }
  }
  /// The users' unstaking takes their stake out of the broken route's rank with nobody selling, and without the latest-call clause.
  run n_users_unstaking_lowers_a_broken_route = init.expect(
    FETCH_STAKES implies (unstake_report.usersUnstaked < unstake_report.stayerOnly))

  // ───────── bond, slashing and griefing (11 Nov 2026; README "Bond, slashing and griefing"). The `g_` scenarios are
  // stated for every module through implications on BOND, SLASH and SLASH_ON_REPORTS; `check.sh` runs them on A
  // (`coins_current`), B and C and the two report variants.

  /// L's launch buy: nBase's 300, less any bond L locked at listing (L starts with 300 UNB units).
  val LAUNCH_L = min(300, UNB0.get("L") - BOND)
  /// nBase after any bond: L launches b1 with LAUNCH_L and stakes it with a day's exit; U fetches b1 (staked for it).
  val gBase: World = {
    val w1 = nStakeAll(scLaunch(world0, "b1", "L", LAUNCH_L), "L", "b1", route_coin_unstake_delay)
    nStakeAll(scPay(scTick(w1, 10), "U", "b1", "L"), "U", "b1", route_coin_unstake_delay)
  }
  def gList(w: World, e: str, x: str): World = bondFor(scList(w, e, x), e, x)
  def gEquivocate(w: World, e: str): World =
    { ...w, entries: w.entries.setBy(e, en => { ...en, equivocated: true, broken: true, brokeAt: w.time }) }
  def noSlash(w: World): Slash = { w: w, honest: 0, attacker: 0, rewardA: 0, toFaulty: 0 }
  def endListing(w: World, e: str): World = { ...w, entries: w.entries.setBy(e, en => { ...en, live: false }) }
  /// A proof of equivocation against `e`, as `proveFraud` takes it.
  def gProve(w: World, e: str, prover: str): Slash =
    if (FRAUD_PROOFS and w.entries.get(e).equivocated and w.entries.get(e).live) slashEntry(endListing(w, e), e, prover) else noSlash(w)
  /// Failure reports against `e`, as `reportSlash` takes them.
  def gReport(w: World, e: str, prover: str): Slash =
    if (SLASH_ON_REPORTS and SLASH != "none" and w.entries.get(e).live and failedReporters(w, e).size() >= REPORT_QUORUM
        and failedReporters(w, e).contains(prover)) slashEntry(endListing(w, e), e, prover) else noSlash(w)
  /// `falseFail`: `x` keeps a working body and marks its fetch failed, for free.
  def gFalseFail(w: World, x: str, e: str): World =
    { ...w, standing: w.standing.setBy(e, m => m.setBy(x, st => { ...st, paid: true, latestPassed: false })) }
  def bondsOf(w: World, xs: Set[str]): int = CONTENTS.fold(0, (a, e) => if (xs.contains(w.entries.get(e).lister)) a + w.bonds.get(e) else a)
  /// The attacker's worth in USDC units: USDC held and owed, and its UNB, coins and bonds at the swap pool's price.
  def gAttWorth(w: World): int = attackerUsdc(w) + usdcSpot(w, attackerUnbValue(w) + bondsOf(w, ATTACKERS))
  def usersCoins(w: World, k: str): int = Set("P", "S", "U").fold(0, (a, x) => a + coinsOf(w, k, x))

  /// Equivocation: A1 lists b1n beside b1 (bonding, under B), launches it with 300 and stakes it a day. P, S and U fetch
  /// it ten minutes apart, and a day later ten more lines come (P's, standing for ten new users), which pay the stake
  /// before them. With `exitFirst` A1 then unstakes, waits its day, and sells everything. Then A1 equivocates: the
  /// three users' refetches fail (free), and `prover` submits the proof (L, an honest wallet that doesn't use b1n,
  /// or A2 for a self-report). `uValue` is P's coins of b1n at what they would sell for.
  def gEquivocation(exitFirst: bool, prover: str): { usersFees: int, usersPaidOnFail: int, usersCoinsBefore: int,
      usersCoinsAfter: int, usersValueBefore: int, usersValueAfter: int, uValueBefore: int, uValueAfter: int,
      a1Income: int, a1IncomeAfterEquivocation: int, attackerNet: int, slashedHonest: int, slashedAttacker: int, reward: int,
      rankBefore: int, rankAfterFails: int, rankAfterProof: int } = {
    val w0 = scTick(gBase, 10)
    val w1 = nStakeAll(scLaunch(gList(w0, "b1n", "A1"), "b1n", "A1", 300), "A1", "b1n", route_coin_unstake_delay)
    val w2 = scPay(scTick(scPay(scTick(scPay(scTick(w1, 10), "P", "b1n", "A1"), 10), "S", "b1n", "A1"), 10), "U", "b1n", "A1")
    val w3 = scPayN(scTick(w2, EPOCH), "P", "b1n", "A1", 10)
    val wX = if (exitFirst) scSellAll(scUnstakeAll(w3, "A1", "b1n"), "A1", "b1n") else w3
    val wE = gEquivocate(wX, "b1n")
    val wF = scPay(scPay(scPay(wE, "P", "b1n", "A1"), "S", "b1n", "A1"), "U", "b1n", "A1")
    val sl = gProve(wF, "b1n", prover)
    val wP = sl.w
    { usersFees: HONEST.fold(0, (a, x) => a + w0.usdc.get(x) - w3.usdc.get(x)),
      usersPaidOnFail: HONEST.fold(0, (a, x) => a + wE.usdc.get(x) - wF.usdc.get(x)),
      usersCoinsBefore: usersCoins(w3, "b1n"), usersCoinsAfter: usersCoins(wP, "b1n"),
      usersValueBefore: sellValue(w3.coins.get("b1n"), usersCoins(w3, "b1n")),
      usersValueAfter: sellValue(wP.coins.get("b1n"), usersCoins(wP, "b1n")),
      uValueBefore: sellValue(w3.coins.get("b1n"), coinsOf(w3, "b1n", "P")),
      uValueAfter: sellValue(wP.coins.get("b1n"), coinsOf(wP, "b1n", "P")),
      a1Income: attackerUsdc(wF) - attackerUsdc(w0), a1IncomeAfterEquivocation: attackerUsdc(wF) - attackerUsdc(wE),
      attackerNet: gAttWorth(wP) - gAttWorth(w0),
      slashedHonest: sl.honest, slashedAttacker: sl.attacker, reward: sl.rewardA,
      rankBefore: security(wE, "b1n"), rankAfterFails: security(wF, "b1n"), rankAfterProof: security(wP, "b1n") }
  }
  val equivocation_report = {
    stay: gEquivocation(false, "L"), staySelf: gEquivocation(false, "A2"),
    exit: gEquivocation(true, "L"), exitSelf: gEquivocation(true, "A2"),
  }
  /// Every design: an equivocating lister earns nothing from the calls after it equivocates, and they cost the users
  /// nothing (a body that doesn't match its listing is never paid, R7.19; a failed line is free).
  run g_an_equivocating_lister_earns_nothing_once_it_equivocates = init.expect(
    equivocation_report.stay.a1Income > 0 and equivocation_report.stay.a1IncomeAfterEquivocation == 0
    and equivocation_report.stay.usersPaidOnFail == 0 and equivocation_report.exit.usersPaidOnFail == 0)
  /// A: a lister that exits ahead of a break it causes (F8) leaves its users every coin they held; what they lose is
  /// the price its sale moved.
  run g_without_slashing_an_exit_ahead_costs_users_only_the_price_its_sale_moves = init.expect(
    SLASH == "none" implies (equivocation_report.exit.usersCoinsAfter == equivocation_report.exit.usersCoinsBefore
      and equivocation_report.exit.usersValueAfter < equivocation_report.exit.usersValueBefore
      and equivocation_report.exit.slashedHonest == 0))
  /// B: the bond takes BOND from an equivocator that stays, half of it back if its own wallet proves; never anything
  /// from an honest wallet; and nothing changes for users.
  run g_a_lister_bond_costs_an_equivocator_its_bond_less_what_its_own_prover_gets = init.expect(
    (SLASH == "bond" and not(SLASH_ON_REPORTS)) implies (equivocation_report.stay.slashedAttacker == BOND
      and equivocation_report.staySelf.reward == BOND * SLASH_REWARD / BPS
      and equivocation_report.stay.slashedHonest == 0 and equivocation_report.exit.slashedHonest == 0
      and equivocation_report.exit.usersCoinsAfter == equivocation_report.exit.usersCoinsBefore))
  /// C: a lister that left first is slashed nothing and burns half its users' coins; proving through its own wallet
  /// pays it a share of them.
  run g_a_stake_slash_lets_a_lister_that_left_first_burn_its_users_coins = init.expect(
    SLASH == "stake" implies (equivocation_report.exit.slashedAttacker == 0 and equivocation_report.exit.slashedHonest > 0
      and equivocation_report.exitSelf.reward > 0 and equivocation_report.exitSelf.attackerNet > equivocation_report.exit.attackerNet
      and equivocation_report.exit.usersCoinsAfter * 100 <= equivocation_report.exit.usersCoinsBefore * 51))
  /// C: an ordinary user (P: one fetch, and ten lines standing for ten users) loses at least half of what its fetches bought it.
  run g_a_stake_slash_takes_from_a_user_half_of_what_its_fetch_bought = init.expect(
    SLASH == "stake" implies (equivocation_report.exit.uValueAfter * 2 <= equivocation_report.exit.uValueBefore
      and equivocation_report.exit.uValueBefore > 0))

  /// False failure reports: P fetches L's working b1 too (L, U and P staked). A2 and A3 each keep a b1 body and mark the
  /// fetch failed (`open.fail-keep-body`), and A2 submits the reports.
  val false_fail_report = {
    val w0 = scPay(scTick(gBase, 10), "P", "b1", "L")
    val w1 = gFalseFail(gFalseFail(w0, "A2", "b1"), "A3", "b1")
    val sl = gReport(w1, "b1", "A2")
    { rank0: nRank(w0, "b1"), rankAfterFails: nRank(w1, "b1"), rankAfter: nRank(sl.w, "b1"),
      honestLost: sl.honest, attackerReward: sl.rewardA,
      attackerCost: attackerUsdc(w0) - attackerUsdc(sl.w) + usdcSpot(w0, ATTACKERS.fold(0, (a, x) => a + w0.unb.get(x) - sl.w.unb.get(x))),
      honestCoins0: HONEST.fold(0, (a, x) => a + coinsOf(w0, "b1", x)), honestCoins1: HONEST.fold(0, (a, x) => a + coinsOf(sl.w, "b1", x)),
      listed: sl.w.entries.get("b1").live, bond0: w0.bonds.get("b1"), bond1: sl.w.bonds.get("b1") }
  }
  /// A, B and C on proofs: false failures cost the rival nothing and move nothing but the reporters' own standing.
  run g_false_failures_move_nothing_without_report_slashing = init.expect(
    not(SLASH_ON_REPORTS) implies (false_fail_report.rankAfterFails == false_fail_report.rank0
      and false_fail_report.rankAfter == false_fail_report.rank0 and false_fail_report.honestLost == 0
      and false_fail_report.attackerCost == 0 and false_fail_report.listed))
  /// With reports as a fault, two free false failures slash an honest route, end its listing and pay the rival.
  run g_report_slashing_lets_a_rival_slash_an_honest_route_for_free = init.expect(
    SLASH_ON_REPORTS implies (false_fail_report.honestLost > 0 and false_fail_report.attackerCost <= 0
      and false_fail_report.attackerReward > 0 and not(false_fail_report.listed) and false_fail_report.rankAfter == 0))

  /// A site change: b1 (L, U and P staked) breaks a day on; U's and P's refetches fail; U reports, or proves.
  val site_change_report = {
    val w0 = scPay(scTick(gBase, 10), "P", "b1", "L")
    val wb = scBreak(scTick(w0, EPOCH), "b1")
    val wf = scPay(scPay(wb, "U", "b1", "L"), "P", "b1", "L")
    val sl = gReport(wf, "b1", "U")
    { honestLost: sl.honest, provable: gProve(wf, "b1", "U").honest + gProve(wf, "b1", "U").attacker, listed: sl.w.entries.get("b1").live,
      lCoins0: coinsOf(wf, "b1", "L"), lCoins1: coinsOf(sl.w, "b1", "L"), lBond0: wf.bonds.get("b1"), lBond1: sl.w.bonds.get("b1") }
  }
  /// A site change is never provable; only with reports as a fault does it slash the honest lister (B) or its stakers (C).
  run g_a_site_change_slashes_an_honest_route_only_when_reports_count = init.expect(
    site_change_report.provable == 0
    and (SLASH_ON_REPORTS implies site_change_report.honestLost > 0)
    and (not(SLASH_ON_REPORTS) implies site_change_report.honestLost == 0))

  /// The bond as an entry cost, at the model's starting UNB: how many listings each wallet can bond at 30, 100 and
  /// 300 UNB units, and what L has left for its launch buy.
  val bond_cost_report = {
    at30: WALLETS.mapBy(x => UNB0.get(x) / 30), at100: WALLETS.mapBy(x => UNB0.get(x) / 100), at300: WALLETS.mapBy(x => UNB0.get(x) / 300),
    attackerAt100: ATTACKER_UNB0 / 100, attackerAt300: ATTACKER_UNB0 / 300,
    lLaunchAt30: UNB0.get("L") - 30, lLaunchAt100: UNB0.get("L") - 100, lLaunchAt300: UNB0.get("L") - 300,
  }
  /// A bond rations listing by UNB held, not by honesty: at 300 the attacker bonds 42 listings and L one, with nothing
  /// left to launch its coin.
  run g_a_bond_rations_listing_by_wealth = init.expect(
    bond_cost_report.at300.get("L") == 1 and bond_cost_report.attackerAt300 == 42 and bond_cost_report.lLaunchAt300 == 0
    and bond_cost_report.attackerAt100 == 126 and bond_cost_report.at100.get("L") == 3)

  /// Junk: A1 lists b1n for r1 and every call on it fails (garbage the payer's checks reject, R3.17). P and S explore
  /// it (the pick's exploration share), then P reports.
  val junk_report = {
    val w1 = scBreak(gList(scTick(gBase, 10), "b1n", "A1"), "b1n")
    val w2 = scPay(scPay(w1, "P", "b1n", "A1"), "S", "b1n", "A1")
    val sl = gReport(w2, "b1n", "P")
    { explorersPaid: HONEST.fold(0, (a, x) => a + w1.usdc.get(x) - w2.usdc.get(x)),
      junkEarned: attackerUsdc(w2) - attackerUsdc(w1), bondLocked: w1.bonds.get("b1n"), bondLost: sl.attacker,
      junkRank: nRank(w2, "b1n") }
  }
  run g_junk_costs_its_explorers_nothing = init.expect(
    junk_report.explorersPaid == 0 and junk_report.junkEarned == 0 and junk_report.junkRank == 0
    and junk_report.bondLocked == BOND
    and ((SLASH_ON_REPORTS and SLASH == "bond") implies junk_report.bondLost == BOND)
    and (not(SLASH_ON_REPORTS) implies junk_report.bondLost == 0))

  /// A lock on another's exit (every design): L launches b1 and stakes it with an hour's exit. A1 posts a dust bounty
  /// of 2 UNB units for r1, pays one line on b1 and confirms b1: half the bounty's coins are staked for L with the
  /// bounty's day's delay, so L's next unstake waits a day instead of an hour.
  val lock_report = {
    val w0 = scTick(nStakeAll(scLaunch(world0, "b1", "L", LAUNCH_L), "L", "b1", 60), 10)
    val w2 = scPay(scPostL(w0, "A1", "r1", 2, 0), "A1", "b1", "L")
    val r = confirmW(w2, 0, "b1")
    { ok: r.ok, granted: r.got, before: maxDelay(posOf(w2, "b1", "L")), after: maxDelay(posOf(r.w, "b1", "L")),
      a1Usdc: w0.usdc.get("A1") - r.w.usdc.get("A1"), a1Unb: w0.unb.get("A1") - r.w.unb.get("A1"),
      a1CoinsBack: sellValue(r.w.coins.get("b1"), coinsOf(r.w, "b1", "A1")) }
  }
  run g_a_dust_bounty_lengthens_a_listers_exit = init.expect(
    CHOSEN_EXIT implies (lock_report.ok and lock_report.before == 60 and lock_report.after == route_coin_unstake_delay
      and lock_report.a1Unb == 2 and lock_report.a1Usdc == 100))

  /// A pump at settlement: P posts 3,000 for r1 with a limit of eight times the opening price; P, S and A3 pay a line
  /// each on b1. At the deadline A1 buys 8,000 of b1 just before the bounty settles, then sells.
  val settle_pump_report = {
    val w0 = scPostL(scTick(gBase, 10), "P", "r1", 3000, 8 * FLOOR_PRICE)
    val w1 = scPay(scPay(scPay(scTick(w0, 10), "P", "b1", "L"), "S", "b1", "L"), "A3", "b1", "L")
    val w2 = scTick(w1, BOUNTY_WINDOW + 1)
    val plain = releaseByUse(w2, 0)
    val wPump = scBuy(w2, "A1", "b1", 8000)
    val pumped = releaseByUse(wPump, 0)
    val wBack = scSellAll(pumped.w, "A1", "b1")
    { plainUsed: plain.used, pumpedUsed: pumped.used, pumpedBlocked: pumped.blocked,
      pumpedKept: pumped.kept.keys().fold(0, (x, e) => x + pumped.kept.get(e)),
      listerGrant: sellValue(plain.w.coins.get("b1"), coinsOf(plain.w, "b1", "L") - coinsOf(w2, "b1", "L")),
      pumpCost: w2.unb.get("A1") - wBack.unb.get("A1") }
  }
  /// The pump blocks the release by use for now, but costs the pumper far more than the lister's share it delays, and
  /// the share stays the entry's (audit round 3 H-2): a later settle fills it.
  run g_a_pump_that_blocks_a_release_costs_more_than_it_denies = init.expect(
    settle_pump_report.plainUsed > 0 and settle_pump_report.pumpedUsed == 0 and settle_pump_report.pumpedKept > 0
    and settle_pump_report.pumpCost > 10 * settle_pump_report.listerGrant)

  /// The world after bounty `i` settles, as the `settle` action leaves it.
  def scSettle(w: World, i: int): World = {
    val b = w.bounties[i]
    val rel = releaseByUse(w, i)
    val keptNow = rel.kept.keys().fold(0, (a, e) => a + rel.kept.get(e))
    val left = b.amount - rel.used - keptNow
    { ...rel.w,
      unb: rel.w.unb.setBy("bounties", v => v - left).setBy(b.poster, v => v + left),
      bounties: rel.w.bounties.replaceAt(i, { ...b, amount: keptNow, kept: rel.kept,
        state: if (keptNow > 0) "kept" else if (rel.used == 0 and b.state == "open") "refunded" else "released" }) }
  }
  /// The same pump, followed to its end: the bounty settles inside the pump and keeps the share for b1, the poster
  /// takes back only the rest, the pumper sells, and a second settle fills the kept share for b1's lister and the poster.
  val kept_share_report = {
    val w0 = scPostL(scTick(gBase, 10), "P", "r1", 3000, 8 * FLOOR_PRICE)
    val w1 = scPay(scPay(scPay(scTick(w0, 10), "P", "b1", "L"), "S", "b1", "L"), "A3", "b1", "L")
    val w2 = scTick(w1, BOUNTY_WINDOW + 1)
    val plain = releaseByUse(w2, 0)
    val wS = scSettle(scBuy(w2, "A1", "b1", 8000), 0)
    val wBack = scSellAll(wS, "A1", "b1")
    val later = releaseByUse(wBack, 0)
    val wEnd = scSettle(wBack, 0)
    { share: plain.used, kept: wS.bounties[0].amount, stateKept: wS.bounties[0].state,
      held: wS.unb.get("bounties"), posterBackFirst: wS.unb.get("P") - w2.unb.get("P"),
      laterUsed: later.used, stateEnd: wEnd.bounties[0].state, heldEnd: wEnd.unb.get("bounties"),
      listerCoins: coinsOf(wEnd, "b1", "L") - coinsOf(w2, "b1", "L"), posterCoins: coinsOf(wEnd, "b1", "P") - coinsOf(w2, "b1", "P") }
  }
  run k_a_kept_share_is_filled_once_the_price_is_back = init.expect(
    kept_share_report.share > 0 and kept_share_report.kept >= kept_share_report.share and kept_share_report.stateKept == "kept"
    and kept_share_report.held == kept_share_report.kept
    and kept_share_report.posterBackFirst == 3000 - kept_share_report.kept
    and kept_share_report.laterUsed > 0 and kept_share_report.listerCoins > 0 and kept_share_report.posterCoins > 0
    and kept_share_report.heldEnd == wEndKept)
  val wEndKept = { val r = kept_share_report  if (r.stateEnd == "kept") r.kept - r.laterUsed else 0 }
}

// ───────────────────────────────────────────── the chosen design, and each open choice switched

/// The design with Lewis's decisions of 10 Nov 2026: the first fetch buys the coin and stakes it for the payer, a
/// bounty is a limit order, stakers choose their exit delay, the rank reads a one-day price average and no identity
/// weight. No graduation (11 Nov 2026: the curve is the permanent market, no holdback, no pool), coins keyed by content
/// identifier, no default dev buy, no fraud proofs. The traces under test/coins/fixtures/quint come from this module.
module coins_current {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_DEV_BUY = false, NET = 1000, FETCH_BUYS = true, BOUNTY_LIMIT = true, CHOSEN_EXIT = true, RANK_WINDOW = 1440, FETCH_STAKES = true, NO_WEIGHT = true, FETCH_PAYS = true, BOND = 0, SLASH = "none", SLASH_ON_REPORTS = false).*
}

/// `coins_current` with graduation (`coin.graduate`), the design until 11 Nov 2026, kept as a comparison.
module coins_graduation {
  import coins(GRADUATION = true, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_DEV_BUY = false, NET = 1000, FETCH_BUYS = true, BOUNTY_LIMIT = true, CHOSEN_EXIT = true, RANK_WINDOW = 1440, FETCH_STAKES = true, NO_WEIGHT = true, FETCH_PAYS = true, BOND = 0, SLASH = "none", SLASH_ON_REPORTS = false).*
}

/// `open.coin-key`: a coin per route hash, shared by every entry for the route.
module coins_route_key {
  import coins(GRADUATION = false, KEY_BY_ROUTE = true, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_DEV_BUY = false, NET = 1000, FETCH_BUYS = true, BOUNTY_LIMIT = true, CHOSEN_EXIT = true, RANK_WINDOW = 1440, FETCH_STAKES = true, NO_WEIGHT = true, FETCH_PAYS = true, BOND = 0, SLASH = "none", SLASH_ON_REPORTS = false).*
}

/// `open.coin-dev-buy-default`: listing launches the coin with 1% of the lister's UNB. Since 11 Nov 2026 the node does
/// this by default (`decide.dev-buy-default-on`); it is a client default, so this module is the design's default listing
/// and `coins_current` the listing with it turned off.
module coins_dev_buy {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = true, FRAUD_PROOFS = false,
    BOUNTY_DEV_BUY = false, NET = 1000, FETCH_BUYS = true, BOUNTY_LIMIT = true, CHOSEN_EXIT = true, RANK_WINDOW = 1440, FETCH_STAKES = true, NO_WEIGHT = true, FETCH_PAYS = true, BOND = 0, SLASH = "none", SLASH_ON_REPORTS = false).*
}

/// `open.coin-fraud`: a proof of equivocation ends the listing.
module coins_fraud_proofs {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = true,
    BOUNTY_DEV_BUY = false, NET = 1000, FETCH_BUYS = true, BOUNTY_LIMIT = true, CHOSEN_EXIT = true, RANK_WINDOW = 1440, FETCH_STAKES = true, NO_WEIGHT = true, FETCH_PAYS = true, BOND = 0, SLASH = "none", SLASH_ON_REPORTS = false).*
}

/// PROPOSAL (Lewis, 9 Nov 2026): the bounty is the dev buy.
module coins_bounty_dev_buy {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_DEV_BUY = true, NET = 1000, FETCH_BUYS = true, BOUNTY_LIMIT = true, CHOSEN_EXIT = true, RANK_WINDOW = 1440, FETCH_STAKES = true, NO_WEIGHT = true, FETCH_PAYS = true, BOND = 0, SLASH = "none", SLASH_ON_REPORTS = false).*
}

/// A small network (ten other entries and wallets) and none at all.
module coins_small_net {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_DEV_BUY = false, NET = 10, FETCH_BUYS = true, BOUNTY_LIMIT = true, CHOSEN_EXIT = true, RANK_WINDOW = 1440, FETCH_STAKES = true, NO_WEIGHT = true, FETCH_PAYS = true, BOND = 0, SLASH = "none", SLASH_ON_REPORTS = false).*
}
module coins_alone {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_DEV_BUY = false, NET = 0, FETCH_BUYS = true, BOUNTY_LIMIT = true, CHOSEN_EXIT = true, RANK_WINDOW = 1440, FETCH_STAKES = true, NO_WEIGHT = true, FETCH_PAYS = true, BOND = 0, SLASH = "none", SLASH_ON_REPORTS = false).*
}

/// The release candidate before the three decisions above: the 9 Nov split, the opt-in, the fixed unstake delay and
/// stake age, the 72-hour price average, with no graduation like every module but `coins_graduation`. The first 21
/// scenario tests are stated for it.
module coins_before {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_DEV_BUY = false, NET = 1000, FETCH_BUYS = false, BOUNTY_LIMIT = false, CHOSEN_EXIT = false, RANK_WINDOW = 4320, FETCH_STAKES = false, NO_WEIGHT = false, FETCH_PAYS = false, BOND = 0, SLASH = "none", SLASH_ON_REPORTS = false).*
}
module coins_before_small {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_DEV_BUY = false, NET = 10, FETCH_BUYS = false, BOUNTY_LIMIT = false, CHOSEN_EXIT = false, RANK_WINDOW = 4320, FETCH_STAKES = false, NO_WEIGHT = false, FETCH_PAYS = false, BOND = 0, SLASH = "none", SLASH_ON_REPORTS = false).*
}

/// The current design with the identity weight of 9 Nov still on (w/(w + m) on each share), in a network of 1,000 and
/// of 10. Lewis dropped the weight on 10 Nov 2026.
module coins_weighted {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_DEV_BUY = false, NET = 1000, FETCH_BUYS = true, BOUNTY_LIMIT = true, CHOSEN_EXIT = true, RANK_WINDOW = 1440,
    FETCH_STAKES = true, NO_WEIGHT = false, FETCH_PAYS = true, BOND = 0, SLASH = "none", SLASH_ON_REPORTS = false).*
}
module coins_weighted_small {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_DEV_BUY = false, NET = 10, FETCH_BUYS = true, BOUNTY_LIMIT = true, CHOSEN_EXIT = true, RANK_WINDOW = 1440,
    FETCH_STAKES = true, NO_WEIGHT = false, FETCH_PAYS = true, BOND = 0, SLASH = "none", SLASH_ON_REPORTS = false).*
}
/// The second round alone: a fetch buys coins the payer holds unstaked.
module coins_fetch_unstaked {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_DEV_BUY = false, NET = 1000, FETCH_BUYS = true, BOUNTY_LIMIT = true, CHOSEN_EXIT = true, RANK_WINDOW = 1440,
    FETCH_STAKES = false, NO_WEIGHT = true, FETCH_PAYS = true, BOND = 0, SLASH = "none", SLASH_ON_REPORTS = false).*
}

/// The design before FETCH_PAYS: the whole contributor share buys the coin and no USDC goes to stakers.
module coins_all_buy {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_DEV_BUY = false, NET = 1000, FETCH_BUYS = true, BOUNTY_LIMIT = true, CHOSEN_EXIT = true, RANK_WINDOW = 1440,
    FETCH_STAKES = true, NO_WEIGHT = true, FETCH_PAYS = false, BOND = 0, SLASH = "none", SLASH_ON_REPORTS = false).*
}

// ───────────────────────────────────────────── bond and slashing (11 Nov 2026; README "Bond, slashing and griefing")
// Each is `coins_current` with fraud proofs on and one way of slashing. None is the design.

/// B: a lister locks a bond of 100 UNB units (a third of L's UNB) at listing; a proof of equivocation slashes it, half
/// to the prover.
module coins_lister_bond {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = true,
    BOUNTY_DEV_BUY = false, NET = 1000, FETCH_BUYS = true, BOUNTY_LIMIT = true, CHOSEN_EXIT = true, RANK_WINDOW = 1440,
    FETCH_STAKES = true, NO_WEIGHT = true, FETCH_PAYS = true, BOND = 100, SLASH = "bond", SLASH_ON_REPORTS = false).*
}
/// C: a proof of equivocation slashes half of every staked and unstaking coin of the entry, half of that to the prover.
module coins_stake_slash {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = true,
    BOUNTY_DEV_BUY = false, NET = 1000, FETCH_BUYS = true, BOUNTY_LIMIT = true, CHOSEN_EXIT = true, RANK_WINDOW = 1440,
    FETCH_STAKES = true, NO_WEIGHT = true, FETCH_PAYS = true, BOND = 0, SLASH = "stake", SLASH_ON_REPORTS = false).*
}
/// B with failure reports as a fault: what slashing for a broken route (rather than a proof) needs, since the chain
/// can't check that a call failed.
module coins_bond_on_reports {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = true,
    BOUNTY_DEV_BUY = false, NET = 1000, FETCH_BUYS = true, BOUNTY_LIMIT = true, CHOSEN_EXIT = true, RANK_WINDOW = 1440,
    FETCH_STAKES = true, NO_WEIGHT = true, FETCH_PAYS = true, BOND = 100, SLASH = "bond", SLASH_ON_REPORTS = true).*
}
/// C with failure reports as a fault.
module coins_stake_slash_on_reports {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = true,
    BOUNTY_DEV_BUY = false, NET = 1000, FETCH_BUYS = true, BOUNTY_LIMIT = true, CHOSEN_EXIT = true, RANK_WINDOW = 1440,
    FETCH_STAKES = true, NO_WEIGHT = true, FETCH_PAYS = true, BOND = 0, SLASH = "stake", SLASH_ON_REPORTS = true).*
}
