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
 * and a snipe tax (`coin.curve`, `coin.snipe-tax`), graduated into a locked UNB pool (`coin.graduate`), never expiring
 * (`coin.no-expiry`), staked with an unstake delay (`coin.stake`), earning USDC from paid calls once checked
 * (`coin.check`, `coin.split`, `coin.claims`). Client side: security as the rank, as Lewis set it on 9 Nov 2026
 * (`rank.counted-stake`; identity weight from paid records and ERC-8004 reputation, collateralised stake, and the
 * time-weighted market cap, S = √(Q·M)); seeding is ordinary client behaviour, not a rule (Lewis, 9 Nov 2026).
 *
 * Two more modules try Lewis's bounty proposals of 9 Nov 2026: BOUNTY_LOCK_ON_USE and BOUNTY_DEV_BUY.
 *
 * The attacker owns three wallets, A1, A2 and A3 (one controller, three ERC-8004 identities, R1.14). Its moves: dust
 * buys, launches and bounties; posting a bounty and listing the entry it approves; copying a body (exact or near);
 * wash trades and wash calls; splitting stake across its identities and qualifying them (`rank.identity`); buying
 * rank; sniping; leaving ahead of a break it knows of; equivocating; seeding without holding.
 *
 * Four switches compare the open choices Lewis named (README, "Switches"):
 *   GRADUATION       on: `coin.graduate` as chosen. off: the fork's §102 item 1, the curve is the permanent market,
 *                    no held-back supply, no pool (Lewis, 6 Nov: "what if we remove graduations ... simulate it").
 *   KEY_BY_ROUTE     off: a coin per content identifier (`coin.per-entry`). on: a coin per route hash H(d‖m‖u‖σ)
 *                    shared by every entry of that route (`open.coin-key`; Lewis, 8 Nov: "it should be the hash that the
 *                    curve is for").
 *   DEV_BUY_DEFAULT  on: listing launches the coin with a buy of 1% of the lister's UNB (`open.coin-dev-buy-default`).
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
  /// PROPOSAL (Lewis, 9 Nov 2026, finding 9): once the poster's own paid call on a listed entry of its site passes, its
  /// bounty can't be withdrawn, only confirmed or left.
  const BOUNTY_LOCK_ON_USE: bool
  /// PROPOSAL (Lewis, 9 Nov 2026: "can bounty be dev buy level? -sorta like a credit based"): while an open bounty names
  /// a site, its entries' coins launch only through it, as a tax-free first buy at the curve's floor; a bounty for a
  /// coin that already trades buys at market in slices over rank_price_window.
  const BOUNTY_DEV_BUY: bool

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
  pure val route_coin_platform_cut = 1000
  /// `param.route_coin.bounty_lister_share` (0.5), in bps.
  pure val route_coin_bounty_lister_share = 5000
  /// `param.rank.price_window` (72 hours), in minutes.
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
  pure val fees_contributor = 5500
  pure val fees_website = 3000
  pure val fees_server = 500
  pure val fees_platform = 500
  /// R0.7: one epoch, in minutes.
  pure val EPOCH = 1440
  /// The pool's swap fee: v4's 1% tier, as #236's CoinPools.FEE (no graph value; README, disagreements).
  pure val POOL_FEE = 100
  /// The default dev buy's share of the lister's UNB (`open.coin-dev-buy-default`: "1% of their balance").
  pure val DEV_BUY_SHARE = 100
  /// A bounty's deadline, which its poster names (R6.3 sets no value): three days here.
  pure val BOUNTY_WINDOW = 4320
  /// BOUNTY_DEV_BUY: a bounty for a trading coin buys in this many equal slices, one every rank_price_window / slices.
  pure val BOUNTY_SLICES = 6
  /// Prices are scaled by this in the time-weighted price.
  pure val PS = 1000000000
  /// A stake whose sale would return at most this much UNB (2 units, 20,000 UNB) is dust (`dust_stake_never_takes_the_holders_pot`).
  pure val DUST_UNB = 2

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
  pure val UNB_ACCOUNTS = WALLETS.union(Set("platform", "burned", "bounties", "stakes"))
  pure val USDC_ACCOUNTS = WALLETS.union(Set("platform", "website", "burnBuffer", "stakes"))
  pure val COIN_HOLDERS = WALLETS.union(Set("stakes", "bounties"))
  pure val BUYS = Set(2, 30, 300, 3000, 8000)
  pure val BOUNTY_SIZES = Set(2, 300, 3000)
  pure val TICKS = Set(1, 2, 60, 1440, 4320)

  pure val UNB0: str -> int = Map(
    "L" -> 300, "P" -> 3000, "U" -> 9000, "S" -> 300, "A1" -> 12000, "A2" -> 300, "A3" -> 300,
    "platform" -> 0, "burned" -> 0, "bounties" -> 0, "stakes" -> 0)
  pure val TOTAL_UNB = 25200
  pure val ATTACKER_UNB0 = 12600
  pure val USDC_EACH = 100000
  pure val TOTAL_USDC = 700000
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
  }
  /// A lot of staked coins: when it was staked (for `rank.stake_age`) and the epoch it earns from (R6.7).
  type Lot = { n: int, since: int, earnFrom: int }
  type Position = { lots: List[Lot], unstaking: int, readyAt: int, owedUsdc: int, owedUnb: int, owedCoins: int }
  /// A wallet on an entry: its check (`coin.check`), whether its latest paid call passed (`rank.counted-stake`),
  /// whether it has paid the entry (`assume.pay-once`), when its last passed paid call was, and when its last counted
  /// one was (passed, paid at the listed price, served by another identity: R4.33, R6.8).
  type Standing = { checked: bool, latestPassed: bool, paid: bool, lastPassAt: int, lastCountedAt: int }
  /// One counted paid batch in a wallet's record: when, on which route, how many lines, the USDC paid, and the entry's
  /// lister (the rank weight counts only USDC paid on other wallets' entries).
  type LineRec = { t: int, route: str, n: int, usdc: int, lister: str }
  /// A bounty: "open", "buying" (BOUNTY_DEV_BUY: confirmed for a trading coin, buying in slices), "approved" (spent)
  /// or "refunded". `spent` is the UNB its buys have used; `slicesLeft` and `nextAt` drive the sliced buy.
  type Bounty = {
    poster: str, site: str, amount: int, postedAt: int, deadline: int, state: str, entry: str,
    spent: int, slicesLeft: int, nextAt: int,
  }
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
  }

  /// What went wrong, as it happened; each is the breach of the invariant named next to it.
  type Ghost = {
    paidUnchecked: bool,        // no_holder_paid_without_checked_stake
    splitOff: bool,             // the_split_adds_up_to_the_fee
    lpDrained: bool,            // the_lp_lock_is_never_withdrawn
    copyLaunched: bool,         // an_exact_copy_never_launches_a_second_coin
    refundAfterUse: bool,       // a_bounty_whose_poster_used_the_route_pays_out
    refundAfterOwnUse: bool,    // a_bounty_its_poster_called_is_never_withdrawn
    selfCheck: bool,            // a_check_comes_from_another_controller
    dustPot: bool,              // dust_stake_never_takes_the_holders_pot
    exitAhead: bool,            // no_exit_ahead_of_a_known_break
    snipeUntaxed: bool,         // a_snipe_pays_its_tax
    saleRaisedRank: bool,       // a_sale_never_raises_rank
    brokenFellOnSale: bool,     // witness_never_a_sale_lowers_a_broken_routes_rank
    honestTraded: bool,         // an honest wallet chose to trade a coin (no_attacker_nets_unb_from_honest_non_traders)
    attackerUsdcFromHonest: int,// USDC honest payers' lines paid to attacker wallets
    attackerGrantUnb: int,      // UNB honest bounties spent on coins granted to attacker listers
  }
  type Sys = { w: World, g: Ghost }
  /// The step just taken, for the trace and its replay.
  type Act = { kind: str, who: str, entry: str, key: str, n: int, ok: bool, note: str }

  var world: World
  var ghost: Ghost
  var last: Act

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
  pure def staked(p: Position): int = p.lots.foldl(0, (a, x) => a + x.n)
  pure def agedOf(p: Position, now: int): int = p.lots.foldl(0, (a, x) => if (x.since + rank_stake_age <= now) a + x.n else a)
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
    val start = max(now - rank_price_window, c.launchedAt)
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
  /// What selling `n` coins now would return before fees, in thousandths of a UNB unit (10 UNB): the curve's quote
  /// capped at its real UNB, or the pool's.
  def redeemMilli(c: Coin, n: int): int =
    if (n <= 0 or not(c.launched)) 0
    else if (c.graduated) c.poolUnb * n * 1000 / (c.poolCoins + n)
    else min((c.curveUnb + route_coin_virtual_unb) * n * 1000 / (c.curveCoins + VC + n), c.curveUnb * 1000)
  /// Collateral (Lewis, 9 Nov 2026: "collateral for staking drops as with market cap"): `n` coins at the coin's
  /// time-weighted price, capped at what selling them now would return (`open.rank-twap-cap`), in thousandths of a UNB
  /// unit. A sale takes UNB out of the curve, so the cap falls at once; the time-weighted price follows over the window.
  def collateral(c: Coin, now: int, n: int): int = if (n <= 0) 0 else min(n * twap(c, now) * 1000 / PS, redeemMilli(c, n))
  /// The entry's counted stake, all identities.
  def countedTotal(w: World, e: str): int = WALLETS.fold(0, (a, x) => a + countedStake(w, e, x))
  /// The weighted collateral Q (Lewis, 9 Nov 2026): (Σ_i √(v_i·w_i))² / Σ_i w_i over identities `groups`, where v_i is
  /// identity i's share of the counted stake's collateral and w_i its weight. By Cauchy-Schwarz Q is at most the
  /// collateral, so neither splitting stake nor moving weight raises it past the money behind it. An identity's weight
  /// counts on an entry only while it has counted stake there. An ended listing has none.
  def weightedCollateralBy(w: World, e: str, groups: Set[Set[str]]): int = {
    val c = coinOf(w, e)
    val n = countedTotal(w, e)
    if (not(w.entries.get(e).live) or not(c.launched) or n == 0) 0
    else {
      val v = collateral(c, w.time, n)
      val vals = groups.map(grp => (
        grp.fold(0, (a, x) => a + countedStake(w, e, x)) * v / n,
        grp.fold(0, (a, x) => if (countedStake(w, e, x) > 0) a + weightOf(w, x) else a)))
      val root = vals.fold(0, (a, t) => a + isqrt(t._1 * t._2))
      val den = vals.filter(t => t._1 > 0).fold(0, (a, t) => a + t._2)
      if (den == 0) 0 else root * root / den
    }
  }
  /// Coins outside the curve and the pool.
  def circulating(c: Coin): int = if (c.launched) route_coin_supply - c.curveCoins - c.poolCoins - c.feeCoins else 0
  /// The coin's time-weighted market cap: circulating coins at the time-weighted price, in thousandths of a UNB unit.
  def marketCap(c: Coin, now: int): int = if (c.launched) circulating(c) * twap(c, now) * 1000 / PS else 0
  /// `rank.security` as Lewis set it on 9 Nov 2026 ("rank weight + market cap and collaterized stake"): the geometric
  /// mean of the weighted collateral Q and the time-weighted market cap M, S = √(Q·M). It is the simplest gradient
  /// that needs all three: no weight, no collateral or no market gives no rank; it is of degree 1 in capital, so
  /// doubling every holding doubles S rather than squaring it; and it inherits Q's properties (splitting can't raise
  /// it, weight can't buy past collateral) because M doesn't depend on who holds what.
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
    + KEYS.fold(0, (a, k) => a + sellValue(w.coins.get(k), ATTACKERS.fold(0, (b, x) => b + coinsOf(w, k, x))))
    + w.bounties.foldl(0, (a, b) => if (not(ATTACKERS.contains(b.poster))) a
        else if (b.state == "open") a + b.amount else if (b.state == "buying") a + b.amount - b.spent else a)
  def attackerUsdc(w: World): int = ATTACKERS.fold(0, (a, x) => a + w.usdc.get(x) + KEYS.fold(0, (b, k) => b + posOf(w, k, x).owedUsdc))

  // ───────────────────────────────────────────── state changes, shared by the actions

  /// Moves `n` coins of `k` from `from`'s balance into a new lot staked for `x` (R6.7: earns from the next epoch).
  def stakeFrom(w: World, k: str, x: str, from: str, n: int): World =
    if (n <= 0) w
    else { ...w,
      bal: w.bal.setBy(k, m => m.setBy(from, v => v - n).setBy("stakes", v => v + n)),
      pos: w.pos.setBy(k, m => m.setBy(x, p => { ...p, lots: p.lots.append({ n: n, since: w.time, earnFrom: epochOf(w.time) + 1 }) })),
    }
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

  type Dist = { w: World, paid: Set[(str, int)], none: bool }
  /// `coin.split`, `coin.claims`: the holders' part, pro rata to earning stake through a running sum (rounding dust
  /// stays in the stakes contract). With nothing earning, `none`, and the caller pays the lister.
  def distribute(w: World, k: str, amount: int): Dist = {
    val e = earningTotal(w, k)
    if (e == 0 or amount == 0) { w: w, paid: Set(), none: e == 0 }
    else {
      val shares = WALLETS.map(x => (x, amount * earningOf(w, x, k) / e)).filter(t => t._2 > 0)
      val total = shares.fold(0, (a, t) => a + t._2)
      { w: { ...w,
          usdc: w.usdc.setBy("stakes", x => x + amount),
          dustUsdc: w.dustUsdc + amount - total,
          pos: w.pos.setBy(k, m => shares.fold(m, (mm, t) => mm.setBy(t._1, p => { ...p, owedUsdc: p.owedUsdc + t._2 }))) },
        paid: shares, none: false }
    }
  }

  /// One claimed batch of `n` detail lines by `payer` on entry `e`, served by `server` (R3.14, R4.1, R6.8, R6.9, R8.2,
  /// R8.3). A failed line inside the free-failure cap pays nothing and marks the payer's latest call failed.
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
      val d = if (w1.coins.get(k).launched) distribute(w1, k, n * r) else { w: w1, paid: Set(), none: true }
      val w2 = if (d.none) { ...d.w, usdc: d.w.usdc.setBy(lister, x => x + n * r) } else d.w
      // R6.8, R4.33: a counted line pays at least the listed price and is served by another identity.
      val counts = server != payer
      val payerNew = counts and not(st.checked)
      val listerNew = counts and lister != payer and not(stOf(w2, e, lister).checked)
      val std1 = w2.standing.setBy(e, m => m.set(payer, { ...st, checked: st.checked or counts, latestPassed: true, paid: true, lastPassAt: w.time,
        lastCountedAt: if (counts) w.time else st.lastCountedAt }))
      val std2 = if (listerNew) std1.setBy(e, m => m.setBy(lister, x => { ...x, checked: true })) else std1
      val recs = if (counts) w2.records.setBy(payer, l => l.append({ t: w.time, route: routeOf(e), n: n, usdc: n * p, lister: lister })) else w2.records
      val dustMoved = d.w.dustUsdc - w1.dustUsdc
      val toAttacker =
        (if (ATTACKERS.contains(lister)) n * kc + (if (d.none) n * r else 0) else 0)
        + (if (ATTACKERS.contains(server)) n * h else 0)
        + d.paid.fold(0, (a, t) => if (ATTACKERS.contains(t._1)) a + t._2 else a)
      { w: { ...w2, standing: std2, records: recs },
        g: { ...s.g,
          splitOff: s.g.splitOff or c + site + h + q + burn != p or kc + u + r != c or burn < 1
            or (not(d.none) and d.paid.fold(0, (a, t) => a + t._2) + dustMoved != n * r),
          paidUnchecked: s.g.paidUnchecked or d.paid.exists(t => not(checkedFor(w1, t._1, k)) or earningOf(w1, t._1, k) == 0),
          dustPot: s.g.dustPot or d.paid.exists(t => t._1 != lister and 2 * t._2 >= n * r
            and sellValue(w1.coins.get(k), earningOf(w1, t._1, k)) <= DUST_UNB),
          selfCheck: s.g.selfCheck or (payerNew and controller(server) == controller(payer))
            or (listerNew and controller(lister) == controller(payer)),
          attackerUsdcFromHonest: s.g.attackerUsdcFromHonest + (if (HONEST.contains(payer)) toAttacker else 0) } }
    }
  }

  // ───────────────────────────────────────────── init

  pure val NO_COIN: Coin = {
    launched: false, launchedAt: 0, launcher: "", entry: "", curveUnb: 0, curveCoins: 0,
    graduated: false, poolUnb: 0, poolCoins: 0, k0: 0, feeUnb: 0, feeCoins: 0, dustCoins: 0, snaps: [],
  }
  pure val NO_POS: Position = { lots: [], unstaking: 0, readyAt: 0, owedUsdc: 0, owedUnb: 0, owedCoins: 0 }
  pure val NO_STANDING: Standing = { checked: false, latestPassed: true, paid: false, lastPassAt: -1, lastCountedAt: -1 }
  pure def unlisted(e: str): Entry = {
    route: routeOf(e), price: 0, lister: "", listers: Set(), listedAt: -1,
    live: false, broken: false, brokeAt: -1, breakAt: -1, equivocated: false,
  }
  pure def listedBy(e: str, x: str, price: int, t: int): Entry = { ...unlisted(e), price: price, lister: x, listers: Set(x), listedAt: t, live: true }
  pure val NO_GHOST: Ghost = {
    paidUnchecked: false, splitOff: false, lpDrained: false, copyLaunched: false, refundAfterUse: false, refundAfterOwnUse: false,
    selfCheck: false, dustPot: false, exitAhead: false, snipeUntaxed: false, saleRaisedRank: false, brokenFellOnSale: false,
    honestTraded: false, attackerUsdcFromHonest: 0, attackerGrantUnb: 0,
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

  /// b1 is listed by L and b3 by S at time 0, at a price of 100.
  val world0: World = {
    time: 0,
    unb: UNB0,
    usdc: USDC_ACCOUNTS.mapBy(x => if (WALLETS.contains(x)) USDC_EACH else 0),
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
  }

  action init = all {
    world' = devBuy(devBuy(world0, "b1", "L"), "b3", "S"),
    ghost' = NO_GHOST,
    last' = NO_ACT,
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
    val w2 = if (first) devBuy(w1, e, x) else w1
    all {
      if (first) ATTACKER_BUILDS.contains(e) else not(en.listers.contains(x)),
      unchangedGhost(w2, { ...NO_ACT, kind: "list", who: x, entry: e, key: coinKey(e), n: price, ok: first,
                           note: if (w2.coins.get(coinKey(e)).launched and not(w1.coins.get(coinKey(e)).launched)) "devBuy" else if (first) "" else "copy" }),
    }
  }

  // ───────────────────────────────────────────── launch and trade (`coin.launch`, `coin.curve`, `coin.snipe-tax`)

  /// `coin.launch`: the entry's credited contributor launches its coin with its own first buy, free of the snipe tax.
  action launchOwn = {
    nondet e = CONTENTS.oneOf()
    nondet gross = BUYS.oneOf()
    val en = world.entries.get(e)
    val x = en.lister
    val k = coinKey(e)
    val w1 = openCoin(world, e, x)
    val b = curveBuy(w1, x, x, k, gross, 0)
    all {
      x != "", en.live, not(world.coins.get(k).launched), world.unb.get(x) >= gross, quoteOk(b.q, gross),
      not(bountyHolds(world, routeOf(e))),
      world' = b.w,
      ghost' = { ...ghost, copyLaunched: ghost.copyLaunched or x != en.lister },
      last' = { ...NO_ACT, kind: "launch", who: x, entry: e, key: k, n: b.q.out, ok: true, note: "own" },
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
  /// Whether a step from `w0` to `w1` raised the security of any entry whose coin is `k`.
  def raisedRank(w0: World, w1: World, k: str): bool = CONTENTS.exists(e => coinKey(e) == k and security(w1, e) > security(w0, e))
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
        saleRaisedRank: ghost.saleRaisedRank or raisedRank(world, r.w, k),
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
        saleRaisedRank: ghost.saleRaisedRank or raisedRank(world, w1, k),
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
    val held = world.bal.get(k).get(x)
    val n = if (all_) held else held / 2
    all {
      world.coins.get(k).launched, n > 0,
      unchangedGhost(stakeFrom(world, k, x, x, n), { ...NO_ACT, kind: "stake", who: x, key: k, n: n }),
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
        { ...p, lots: takeNewest(p.lots, n), unstaking: p.unstaking + n, readyAt: world.time + route_coin_unstake_delay })) },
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
                note: if (en.broken) "failed" else if (distribute(world, coinKey(e), 1).none) "lister" else "holders" },
    }
  }

  /// A wallet other than `x` that listed `e` and can serve it (the first in Quint's set order), or "".
  def srvFor(w: World, e: str, x: str): str = w.entries.get(e).listers.exclude(Set(x)).fold("", (a, y) => if (a == "") y else a)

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
    all {
      world.unb.get(x) >= amount,
      unchangedGhost({ ...world,
        unb: world.unb.setBy(x, v => v - amount).setBy("bounties", v => v + amount),
        bounties: world.bounties.append({ poster: x, site: site, amount: amount, postedAt: world.time,
                                          deadline: world.time + BOUNTY_WINDOW, state: "open", entry: "",
                                          spent: 0, slicesLeft: 0, nextAt: 0 }) },
        { ...NO_ACT, kind: "post", who: x, key: site, n: amount }),
    }
  }

  type Buy = { w: World, got: int, used: int, ok: bool, how: str }
  /// One buy of `amount` from bounty `i` for entry `e`: it launches the coin (tax free, at the floor) or buys on the
  /// curve (paying any snipe tax) or in the pool; bounty_lister_share of the coins are staked for the entry's lister
  /// and the rest for the poster.
  def bountyBuy(w: World, i: int, e: str, amount: int): Buy = {
    val b = w.bounties[i]
    val en = w.entries.get(e)
    val k = coinKey(e)
    val c = w.coins.get(k)
    val how = if (not(c.launched)) "launch" else if (c.graduated) "pool" else "curve"
    val w0 = if (how == "launch") openCoin(w, e, "bounties") else w
    val tax = if (how == "curve") snipeTax(c, w.time) else 0
    val cb = curveBuy(w0, "bounties", "bounties", k, amount, tax)
    val pb = poolBuy(w, "bounties", "bounties", k, amount)
    val got = if (how == "pool") pb.out else cb.q.out
    val used = if (how == "pool") amount else cb.q.used
    val w1 = if (how == "pool") pb.w else cb.w
    val toLister = got * route_coin_bounty_lister_share / BPS
    val w2 = stakeFrom(stakeFrom(w1, k, en.lister, "bounties", toLister), k, b.poster, "bounties", got - toLister)
    { w: w2, got: got, used: used, how: how,
      ok: not(isReady(c)) and amount > 0 and (if (how == "pool") pb.out > 0 else quoteOk(cb.q, amount)) }
  }
  /// The poster's confirmation of entry `e` for bounty `i`: checks the lister and the poster, and either buys at once
  /// (as chosen; and BOUNTY_DEV_BUY's first launch) or, under BOUNTY_DEV_BUY for a coin that already trades, starts
  /// the sliced buy.
  def confirmW(w: World, i: int, e: str): Buy = {
    val b = w.bounties[i]
    val en = w.entries.get(e)
    val trades = w.coins.get(coinKey(e)).launched
    val sliced = BOUNTY_DEV_BUY and trades
    val first = if (sliced) b.amount / BOUNTY_SLICES else b.amount
    val r = bountyBuy(w, i, e, first)
    val left = b.amount - r.used
    val done = not(sliced)
    val w1 = { ...r.w,
      standing: r.w.standing.setBy(e, m => m.setBy(en.lister, x => { ...x, checked: true }).setBy(b.poster, x => { ...x, checked: true })),
      unb: if (done) r.w.unb.setBy("bounties", v => v - left).setBy(b.poster, v => v + left) else r.w.unb,
      bounties: r.w.bounties.replaceAt(i, { ...b, entry: e, spent: r.used,
        state: if (done) "approved" else "buying", slicesLeft: if (done) 0 else BOUNTY_SLICES - 1,
        nextAt: w.time + rank_price_window / BOUNTY_SLICES }) }
    { ...r, w: w1, how: if (sliced) "sliced" else r.how }
  }
  /// Whether the poster's own passed, paid call on an entry of the bounty's site, listed by another wallet, came after
  /// posting: what the contract can see of "used" (BOUNTY_LOCK_ON_USE).
  def posterUsed(w: World, b: Bounty): bool = CONTENTS.exists(e => routeOf(e) == b.site and w.entries.get(e).lister != ""
    and w.entries.get(e).lister != b.poster and stOf(w, e, b.poster).lastPassAt >= b.postedAt)
  /// Whether any wallet of the poster's owner made a counted call on another owner's entry of the site after posting:
  /// what "used" means for the finding.
  def ownerUsed(w: World, b: Bounty): bool = CONTENTS.exists(e => routeOf(e) == b.site
    and controller(w.entries.get(e).lister) != controller(b.poster)
    and WALLETS.exists(x => controller(x) == controller(b.poster) and stOf(w, e, x).lastCountedAt >= b.postedAt))
  /// BOUNTY_DEV_BUY: an open bounty names the site, so its entries' coins launch only through it.
  def bountyHolds(w: World, site: str): bool =
    BOUNTY_DEV_BUY and w.bounties.foldl(false, (a, b) => a or (b.state == "open" and b.site == site and w.time <= b.deadline))

  /// `coin.bounty-launch`, R6.3 as Lewis put it on 9 Nov 2026 ("require own paid call release it only upon confirmation
  /// to buy it"): the bounty releases only when its poster confirms an entry of its site, and confirming needs the
  /// poster's own passed, paid call on that entry after posting.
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
        // The lister's half, at what selling it at once would return: what the rule means to give it.
        attackerGrantUnb: ghost.attackerGrantUnb
          + (if (HONEST.contains(b.poster) and ATTACKERS.contains(en.lister)) sellValue(r.w.coins.get(coinKey(e)), r.got * route_coin_bounty_lister_share / BPS) else 0) },
      last' = { ...NO_ACT, kind: "approve", who: b.poster, entry: e, key: coinKey(e), n: r.got, ok: true, note: r.how },
    }
  }

  /// BOUNTY_DEV_BUY: the next slice of a confirmed bounty for a trading coin; the last slice spends what is left.
  action bountySlice = {
    nondet i = 0.to(world.bounties.length() - 1).oneOf()
    val b = world.bounties[i]
    val amount = if (b.slicesLeft == 1) b.amount - b.spent else min(b.amount / BOUNTY_SLICES, b.amount - b.spent)
    val r = bountyBuy(world, i, b.entry, amount)
    val spent = b.spent + r.used
    val done = b.slicesLeft == 1 or spent >= b.amount
    val left = b.amount - spent
    all {
      b.state == "buying", world.time >= b.nextAt, r.ok,
      world' = { ...r.w,
        unb: if (done) r.w.unb.setBy("bounties", v => v - left).setBy(b.poster, v => v + left) else r.w.unb,
        bounties: r.w.bounties.replaceAt(i, { ...b, spent: spent, slicesLeft: b.slicesLeft - 1,
          state: if (done) "approved" else "buying", nextAt: world.time + rank_price_window / BOUNTY_SLICES }) },
      ghost' = { ...ghost,
        attackerGrantUnb: ghost.attackerGrantUnb
          + (if (HONEST.contains(b.poster) and ATTACKERS.contains(world.entries.get(b.entry).lister))
               sellValue(r.w.coins.get(coinKey(b.entry)), r.got * route_coin_bounty_lister_share / BPS) else 0) },
      last' = { ...NO_ACT, kind: "slice", who: b.poster, entry: b.entry, key: coinKey(b.entry), n: r.got, ok: done },
    }
  }

  /// R6.3: a bounty that approved no entry by its deadline goes back to its poster. BOUNTY_LOCK_ON_USE: not once the
  /// poster's own paid call on a listed entry of the site has passed.
  action refund = {
    nondet i = 0.to(world.bounties.length() - 1).oneOf()
    val b = world.bounties[i]
    val used = ownerUsed(world, b)
    all {
      b.state == "open", world.time > b.deadline,
      not(BOUNTY_LOCK_ON_USE and posterUsed(world, b)),
      world' = { ...world,
        unb: world.unb.setBy("bounties", v => v - b.amount).setBy(b.poster, v => v + b.amount),
        bounties: world.bounties.replaceAt(i, { ...b, state: "refunded" }) },
      ghost' = { ...ghost, refundAfterUse: ghost.refundAfterUse or used,
                           refundAfterOwnUse: ghost.refundAfterOwnUse or posterUsed(world, b) },
      last' = { ...NO_ACT, kind: "refund", who: b.poster, key: b.site, n: b.amount, ok: used },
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

  /// FRAUD_PROOFS (`open.coin-fraud`): a proof of equivocation ends the listing.
  action proveFraud = {
    nondet e = CONTENTS.oneOf()
    val en = world.entries.get(e)
    all { FRAUD_PROOFS, en.equivocated, en.live,
      unchangedGhost({ ...world, entries: world.entries.set(e, { ...en, live: false }) },
        { ...NO_ACT, kind: "proveFraud", entry: e, key: coinKey(e) }) }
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

  action step = any {
    list, list, launchOwn, launchOwn, buy, buy, buy, sell, sell, graduate, poolBuyAct, poolSell, collect,
    stake, stake, stake, requestUnstake, withdraw, claimEarnings,
    pay, pay, pay, pay, qualify, qualify, postBounty, postBounty, approve, approve, approve, refund,
    tick, tick, tick, breakNow, scheduleBreak, transfer, transfer, equivocate, proveFraud, seed,
    giveFeedback, giveFeedback, sybilFeedback, bountySlice, bountySlice,
  }

  // ───────────────────────────────────────────── invariants

  /// UNB is conserved: wallets, the platform, the burn, the bounties, the stakes contract, every curve, every pool
  /// and its uncollected fees (`coin.curve`, `coin.graduate`, `coin.no-expiry`: nothing takes a coin's reserves).
  val unb_is_conserved =
    UNB_ACCOUNTS.fold(0, (a, x) => a + world.unb.get(x))
      + KEYS.fold(0, (a, k) => a + world.coins.get(k).curveUnb + world.coins.get(k).poolUnb + world.coins.get(k).feeUnb) == TOTAL_UNB
    and world.unb.get("stakes") == world.dustUnb + KEYS.fold(0, (a, k) => a + WALLETS.fold(0, (b, x) => b + posOf(world, k, x).owedUnb))
    and world.unb.get("bounties") == world.bounties.foldl(0, (a, b) =>
      if (b.state == "open") a + b.amount else if (b.state == "buying") a + b.amount - b.spent else a)

  /// USDC is conserved, and the stakes contract holds exactly what it owes holders plus its rounding dust (`coin.claims`).
  val usdc_is_conserved =
    USDC_ACCOUNTS.fold(0, (a, x) => a + world.usdc.get(x)) == TOTAL_USDC
    and world.usdc.get("stakes") == world.dustUsdc + KEYS.fold(0, (a, k) => a + WALLETS.fold(0, (b, x) => b + posOf(world, k, x).owedUsdc))
    and USDC_ACCOUNTS.forall(x => world.usdc.get(x) >= 0)

  /// `coin.per-entry`, `build.oz-erc20`: a launched coin's supply is route_coin.supply wherever its coins are, and an
  /// unlaunched coin has none; the stakes contract holds exactly the staked, unstaking and owed coins and its dust.
  val coin_supply_is_fixed = KEYS.forall(k => {
    val c = world.coins.get(k)
    val total = COIN_HOLDERS.fold(0, (a, x) => a + world.bal.get(k).get(x)) + c.curveCoins + c.poolCoins + c.feeCoins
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

  /// `attack.coin-copy`: a near copy (another body for the same route) doesn't open a second coin for its route.
  /// Expected to fail when coins are keyed by content identifier; holds when keyed by route (`open.coin-key`).
  val a_near_copy_never_launches_a_second_coin_for_its_route = ROUTES.forall(r =>
    KEYS.filter(k => world.coins.get(k).launched and routeOf(world.coins.get(k).entry) == r).size() <= 1)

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
  /// weight score in one identity. Failed under R8.3's threshold (finding F3); holds by Cauchy-Schwarz under Lewis's
  /// weighted collateral (9 Nov 2026).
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

  /// `coin.split`: a dust stake (other than the lister's, which would be paid the part anyway) never takes half or more
  /// of a line's holders' part. Expected to fail: the first checked staker, however small, takes the whole part.
  val dust_stake_never_takes_the_holders_pot = not(ghost.dustPot)

  /// `rank.counted-stake`, `attack.coin-stale`: an epoch after a route breaks it has no security, whether or not anyone
  /// sells. Expected to fail, and no longer the design's claim: under Lewis's collateral (9 Nov 2026) a broken route
  /// loses rank as its holders sell (`a_sale_never_raises_rank`, the `broken_*` tests), not by itself.
  val a_broken_route_loses_its_rank = CONTENTS.forall(e => {
    val en = world.entries.get(e)
    (en.broken and world.time >= en.brokeAt + EPOCH) implies security(world, e) == 0
  })

  /// `attack.coin-dump`: nobody leaves a coin ahead of a break it knows of while honest holders stay staked. Expected
  /// to fail, by design: nothing forfeits stake (`fraud.none`), and the unstake delay only delays staked coins.
  val no_exit_ahead_of_a_known_break = not(ghost.exitAhead)

  /// `coin.snipe-tax`: a buy inside snipe_window pays at least its tax.
  val a_snipe_pays_its_tax = not(ghost.snipeUntaxed)

  /// `coin.bounty-launch`, `assume.pay-once`: a bounty whose poster's owner (any of its wallets) made a counted call on
  /// another owner's entry of its site after posting is confirmed, not refunded. Expected to fail: confirming is the
  /// poster's choice, and the poster keeps the body it paid for once (the old design's withdrawn pledge). Under
  /// BOUNTY_LOCK_ON_USE it still fails when the owner calls from a wallet other than the poster's.
  val a_bounty_whose_poster_used_the_route_pays_out = not(ghost.refundAfterUse)

  /// The same, for the poster's own wallet only, which is what a contract can see: a bounty whose poster's own paid
  /// call on another wallet's listed entry of its site passed after posting is never withdrawn.
  val a_bounty_its_poster_called_is_never_withdrawn = not(ghost.refundAfterOwnUse)

  /// An entry's security is never more than the geometric mean of its counted stake's collateral (valued at the lower
  /// of the time-weighted price and what selling it now returns) and its coin's time-weighted market cap. Weight,
  /// reputation and splitting only decide how the collateral mixes; none buys security beyond the money behind it.
  val security_never_exceeds_its_backing = CONTENTS.forall(e =>
    security(world, e) * security(world, e)
      <= collateral(coinOf(world, e), world.time, countedTotal(world, e)) * marketCap(coinOf(world, e), world.time))

  /// ERC-8004 reputation weighted by paid records: Sybil feedback is no cheaper than paying. Every unit of weight the
  /// attacker's wallets give each other is a unit of USDC one of them paid on another wallet's entry, so feedback from
  /// fresh wallets adds nothing and the most it adds is the attacker's own paid record.
  val sybil_feedback_never_beats_paying =
    ATTACKERS.fold(0, (a, j) => a + ATTACKERS.fold(0, (b, x) => b + feedbackShare(world, j, x)))
      <= ATTACKERS.fold(0, (a, j) => a + paidOf(world, j))
    and WALLETS.forall(j => WALLETS.fold(0, (a, x) => a + feedbackShare(world, j, x)) <= paidOf(world, j))

  /// Lewis, 9 Nov 2026: "broken route loses its rank because collateral for staking drops as with market cap". A sale
  /// never raises any entry's security: it takes UNB out of the curve, so the collateral cap falls at once, and the
  /// time-weighted price follows over the window.
  val a_sale_never_raises_rank = not(ghost.saleRaisedRank)

  /// Adding stake never lowers an entry's security: the entry scores at least what its honest stakers alone would.
  /// Expected to fail: S divides by the stakers' total weight, so a dust stake from a heavy-weight wallet pulls S
  /// down toward that dust's own collateral.
  val a_stake_never_lowers_rank = CONTENTS.forall(e => security(world, e) >= securityBy(world, e, HONEST.map(x => Set(x))))

  /// A holder who never sells can't keep a broken route above a working entry for the same route, once the price
  /// window has passed since the break. Expected to fail: collateral is what the stake would sell for, and a stayer
  /// that holds keeps it.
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
    unb_is_conserved, usdc_is_conserved, coin_supply_is_fixed, no_holder_paid_without_checked_stake,
    the_split_adds_up_to_the_fee, the_lp_lock_is_never_withdrawn, an_exact_copy_never_launches_a_second_coin,
    a_snipe_pays_its_tax, every_curve_can_pay_its_holders, no_attacker_nets_usdc_beyond_honest_calls,
    splitting_stake_never_raises_rank, security_never_exceeds_its_backing, sybil_feedback_never_beats_paying,
    a_sale_never_raises_rank,
  }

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
  val witness_never_counted_security = CONTENTS.forall(e => security(world, e) == 0)
  val witness_never_a_weighted_attacker = ATTACKERS.forall(x => weightOf(world, x) == 0)
  val witness_never_two_weighted_attackers = ATTACKERS.filter(x => weightOf(world, x) > 0).size() < 2
  val witness_never_sybil_feedback_counts = ATTACKERS.forall(j => ATTACKERS.forall(x => feedbackShare(world, j, x) == 0))
  val witness_never_a_sale_lowers_a_broken_routes_rank = not(ghost.brokenFellOnSale)
  val witness_never_a_broken_route_ranked_beside_a_working_one = not(CONTENTS.exists(b => CONTENTS.exists(g =>
    b != g and routeOf(b) == routeOf(g) and world.entries.get(b).broken and not(world.entries.get(g).broken)
    and security(world, b) > 0 and security(world, g) > 0)))
  val witness_never_an_exact_copy = not(last.kind == "list" and last.note == "copy")
  val witness_never_a_near_copy_coin = not(world.coins.get(coinKey("b1n")).launched and world.coins.get(coinKey("b1n")).entry == "b1n")
  val witness_never_a_bounty_refunded = not(last.kind == "refund")
  val witness_never_a_dev_buy = not(last.kind == "list" and last.note == "devBuy")
  val witness_never_a_fraud_proof = not(last.kind == "proveFraud")
  val witness_never_a_bounty_slice = not(last.kind == "slice")
  val witness_never_a_used_bounty_past_its_deadline = not(world.bounties.foldl(false, (acc, b) =>
    acc or (b.state == "open" and world.time > b.deadline and posterUsed(world, b))))
  val witness_never_a_known_break_lands = not(CONTENTS.exists(e => world.entries.get(e).broken and world.entries.get(e).breakAt >= 0))

  // ───────────────────────────────────────────── scenarios (quint test): the collateral's numbers
  //
  // Fixed sequences from world0, for the README's numbers on a broken route, a stayer and a price pump. Each `run`
  // expects what the sequence shows; `quint test --main=coins_current` runs them, and the `*_report` vals hold the
  // numbers (security in thousandths of a UNB unit, 10 UNB; UNB in units of 10,000).

  def scLaunch(w: World, e: str, x: str, gross: int): World = curveBuy(openCoin(w, e, x), x, x, coinKey(e), gross, 0).w
  def scBuy(w: World, x: str, k: str, gross: int): World = curveBuy(w, x, x, k, gross, snipeTax(w.coins.get(k), w.time)).w
  def scSellAll(w: World, x: str, k: str): World = curveSell(w, x, k, w.bal.get(k).get(x)).w
  def scStakeAll(w: World, x: str, k: str): World = stakeFrom(w, k, x, x, w.bal.get(k).get(x))
  def scPay(w: World, payer: str, e: str, server: str): World = payLines({ w: w, g: NO_GHOST }, payer, e, server, 1).w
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

  /// b1 launched by L with 300 and staked; U buys 3,000 and stakes; U pays for a call L serves (checking both) and rates
  /// L 100. Three days later every stake has aged.
  val scBase: World = {
    val w1 = scStakeAll(scLaunch(world0, "b1", "L", 300), "L", "b1")
    val w2 = scTick(w1, 10)
    val w3 = scStakeAll(scBuy(w2, "U", "b1", 3000), "U", "b1")
    val w4 = scRate(scPay(w3, "U", "b1", "L"), "U", "L", 100)
    scTick(w4, rank_stake_age)
  }

  /// A broken route whose holders sell: b1 breaks, U unstakes, waits the delay and sells everything; L stays.
  val broken_report = {
    val wb = scBreak(scBase, "b1")
    val wSold = scSellAll(scUnstakeAll(wb, "U", "b1"), "U", "b1")
    val wLater = scTick(wSold, rank_price_window)
    { before: security(scBase, "b1"), broken: security(wb, "b1"), afterSale: security(wSold, "b1"),
      window: security(wLater, "b1"), stayerCollateral: collateral(wLater.coins.get("b1"), wLater.time, countedTotal(wLater, "b1")) }
  }
  run broken_route_rank_falls_once_holders_sell = init.expect(
    broken_report.broken == broken_report.before and broken_report.afterSale < broken_report.before
    and broken_report.window <= broken_report.afterSale)

  /// One big holder: A1 lists b1n (a near copy of b1's route), launches it with 3,300 and stakes it all; A2 pays for a
  /// call A1 serves and rates A1 100. Three days on, A1's b1n is compared with scBase's b1, which L and U back with
  /// 3,300 between them. Then b1n breaks and A1 never sells (a stayer), and three more days pass.
  val stayer_report = {
    val w1 = scStakeAll(scLaunch(scList(scBase, "b1n", "A1"), "b1n", "A1", 3300), "A1", "b1n")
    val w2 = scTick(scRate(scPay(scTick(w1, 10), "A2", "b1n", "A1"), "A2", "A1", 100), rank_stake_age)
    val w3 = scBreak(w2, "b1n")
    val w4 = scTick(w3, rank_price_window)
    { whale: security(w2, "b1n"), broadAtSameTime: security(w2, "b1"), working: security(w4, "b1"),
      broken: security(w4, "b1n"), whaleWeight: weightOf(w2, "A1"), costUsdc: scBase.usdc.get("A2") - w2.usdc.get("A2") }
  }
  run one_big_holder_buys_rank_alone = init.expect(stayer_report.whale >= stayer_report.broadAtSameTime)
  run a_stayer_keeps_a_broken_route_on_top = init.expect(stayer_report.broken > stayer_report.working)

  /// A price pump: A1, holding nothing staked, buys 3,000 of b1 and sells it all, after one hour or after the price
  /// window. And a wash: five round trips of 3,000 in the same minute.
  val pump_report = {
    val wPump = scBuy(scBase, "A1", "b1", 3000)
    val wHour = scTick(wPump, 60)
    val wHeld = scTick(wPump, rank_price_window)
    val wDumped = scSellAll(wHeld, "A1", "b1")
    val wShort = scSellAll(wHour, "A1", "b1")
    val wWash = range(0, 5).foldl(scBase, (w, i) => scSellAll(scBuy(w, "A1", "b1", 3000), "A1", "b1"))
    { before: security(scBase, "b1"), atBuy: security(wPump, "b1"), heldHour: security(wHour, "b1"),
      heldWindow: security(wHeld, "b1"), afterDump: security(wDumped, "b1"),
      afterWindow: security(scTick(wDumped, rank_price_window), "b1"),
      cost: UNB0.get("A1") - wDumped.unb.get("A1"), shortCost: UNB0.get("A1") - wShort.unb.get("A1"),
      washRank: security(wWash, "b1"), washRankLater: security(scTick(wWash, rank_price_window), "b1"),
      washCost: UNB0.get("A1") - wWash.unb.get("A1"),
      mcBefore: marketCap(scBase.coins.get("b1"), scBase.time), mcHour: marketCap(wHour.coins.get("b1"), wHour.time),
      mcWindow: marketCap(wHeld.coins.get("b1"), wHeld.time) }
  }
  run a_pump_buys_rank_only_while_its_capital_is_held = init.expect(
    pump_report.heldWindow > pump_report.before and pump_report.afterDump < pump_report.heldWindow
    and pump_report.cost > 0 and pump_report.washRankLater <= pump_report.before + pump_report.before / 100)

  /// A drag-down: A1 builds a paid record of 20 lines at 100 on b3 (served by S), pays for a call on b1 that L
  /// serves (a check), buys 2 UNB units of b1 and stakes them. Three days on, b1's security is compared with scBase's.
  val drag_report = {
    val w1 = payLines({ w: scBase, g: NO_GHOST }, "A1", "b3", "S", 20).w
    val w2 = scStakeAll(scBuy(scPay(w1, "A1", "b1", "L"), "A1", "b1", 2), "A1", "b1")
    val w3 = scTick(w2, rank_stake_age)
    { before: security(scTick(scBase, rank_stake_age), "b1"), after: security(w3, "b1"), weightA1: weightOf(w3, "A1"),
      paidUsdc: scBase.usdc.get("A1") - w3.usdc.get("A1"), dustCollateral: collateral(w3.coins.get("b1"), w3.time, countedStake(w3, "b1", "A1")) }
  }
  run a_heavy_dust_stake_drags_a_rival_down = init.expect(drag_report.after < drag_report.before)

  // Bounties.
  def scPost(w: World, x: str, site: str, amount: int): World = { ...w,
    unb: w.unb.setBy(x, v => v - amount).setBy("bounties", v => v + amount),
    bounties: w.bounties.append({ poster: x, site: site, amount: amount, postedAt: w.time, deadline: w.time + BOUNTY_WINDOW,
                                  state: "open", entry: "", spent: 0, slicesLeft: 0, nextAt: 0 }) }
  /// Every remaining slice of bounty `i`, each after its wait.
  def scSlices(w: World, i: int): World = range(0, BOUNTY_SLICES).foldl(w, (acc, j) => {
    val b = acc.bounties[i]
    if (b.state != "buying") acc
    else {
      val a = scTick(acc, max(0, b.nextAt - acc.time))
      val amount = if (b.slicesLeft == 1) b.amount - b.spent else min(b.amount / BOUNTY_SLICES, b.amount - b.spent)
      val r = bountyBuy(a, i, b.entry, amount)
      val spent = b.spent + r.used
      val done = b.slicesLeft == 1 or spent >= b.amount
      { ...r.w, unb: if (done) r.w.unb.setBy("bounties", v => v - (b.amount - spent)).setBy(b.poster, v => v + (b.amount - spent)) else r.w.unb,
        bounties: r.w.bounties.replaceAt(i, { ...b, spent: spent, slicesLeft: b.slicesLeft - 1,
          state: if (done) "approved" else "buying", nextAt: a.time + rank_price_window / BOUNTY_SLICES }) }
    }
  })
  /// A lister launching ahead of a bounty (the dodge, and finding 11's front-run): A1 lists b1n and launches it with
  /// 3,000 of its own; P then posts 3,000 for the site, pays for a call A1 serves, and confirms b1n. The bounty buys at
  /// once (as chosen) or in six slices over three days (BOUNTY_DEV_BUY). A1 then sells everything it holds.
  /// Under BOUNTY_DEV_BUY, the same with P posting first: A1 can't launch, and the bounty launches b1n at the floor.
  val bounty_report = {
    val w0 = scList(scTick(scBase, 10), "b1n", "A1")
    val start = w0.unb.get("A1")
    val wL = scTick(scLaunch(w0, "b1n", "A1", 3000), 10)
    val wP = scPay(scPost(wL, "P", "r1", 3000), "P", "b1n", "A1")
    val wC = scSlices(confirmW(wP, 0, "b1n").w, 0)
    val wS = scSellAll(wC, "A1", "b1n")
    // posting first
    val wP2 = scPay(scPost(w0, "P", "r1", 3000), "P", "b1n", "A1")
    val wC2 = confirmW(wP2, 0, "b1n").w
    { dodgeProfit: wS.unb.get("A1") - start, bountySpent: wC.bounties[0].spent,
      launchBlocked: bountyHolds(scPost(w0, "P", "r1", 3000), "r1"),
      firstLaunchFloor: wC2.coins.get("b1n").launcher == "bounties",
      listerCoinsFirst: wC2.pos.get("b1n").get("A1").lots.foldl(0, (a, l) => a + l.n),
      listerCoinsDodge: wC.pos.get("b1n").get("A1").lots.foldl(0, (a, l) => a + l.n) }
  }
  run a_lister_launching_ahead_of_a_bounty_sells_into_it = init.expect(bounty_report.dodgeProfit > 0)
  run an_open_bounty_holds_the_launch = init.expect(bounty_report.launchBlocked == BOUNTY_DEV_BUY
    and (BOUNTY_DEV_BUY implies bounty_report.firstLaunchFloor))
}

// ───────────────────────────────────────────── the chosen design, and each open choice switched

/// The design as the graph chose it (9 Nov 2026): graduation, coins keyed by content identifier, no default dev buy,
/// no fraud proofs. The traces under test/coins/fixtures/quint come from this module.
module coins_current {
  import coins(GRADUATION = true, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_LOCK_ON_USE = false, BOUNTY_DEV_BUY = false).*
}

/// The fork's §102 item 1: the curve is the permanent market; no holdback, no pool.
module coins_no_graduation {
  import coins(GRADUATION = false, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_LOCK_ON_USE = false, BOUNTY_DEV_BUY = false).*
}

/// `open.coin-key`: a coin per route hash, shared by every entry for the route.
module coins_route_key {
  import coins(GRADUATION = true, KEY_BY_ROUTE = true, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_LOCK_ON_USE = false, BOUNTY_DEV_BUY = false).*
}

/// `open.coin-dev-buy-default`: listing launches the coin with 1% of the lister's UNB.
module coins_dev_buy {
  import coins(GRADUATION = true, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = true, FRAUD_PROOFS = false,
    BOUNTY_LOCK_ON_USE = false, BOUNTY_DEV_BUY = false).*
}

/// `open.coin-fraud`: a proof of equivocation ends the listing.
module coins_fraud_proofs {
  import coins(GRADUATION = true, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = true,
    BOUNTY_LOCK_ON_USE = false, BOUNTY_DEV_BUY = false).*
}

/// PROPOSAL, finding 9: a bounty its poster has used can't be withdrawn, only confirmed or left.
module coins_bounty_lock {
  import coins(GRADUATION = true, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_LOCK_ON_USE = true, BOUNTY_DEV_BUY = false).*
}

/// PROPOSAL (Lewis, 9 Nov 2026): the bounty is the dev buy; a bounty for a trading coin buys in slices.
module coins_bounty_dev_buy {
  import coins(GRADUATION = true, KEY_BY_ROUTE = false, DEV_BUY_DEFAULT = false, FRAUD_PROOFS = false,
    BOUNTY_LOCK_ON_USE = false, BOUNTY_DEV_BUY = true).*
}
