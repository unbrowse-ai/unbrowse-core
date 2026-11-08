// -*- mode: Bluespec; -*-
/**
 * The settlement contracts' money lifecycle, and the node that drives them.
 *
 * Chain side (LeanSettlement, Listings): deposits, withdrawal requests and their wait, lines claimed once inside their
 * window and split five ways (contributor / site escrow / platform / servers / burn remainder), vesting and cashing out,
 * entries credited at first claim, delisted and relisted by their contributor, fees, and listing roots.
 *
 * Node side: what a node keeps and decides around those calls. Its agent keys pay from a payer chosen by epoch, a paid
 * call takes its place under the payer's deposit before the body comes, a server notes the bodies it released and takes
 * a line only against a note, a server refuses a payer whose backstop is late, the node tops its deposit up, reprices,
 * lists, delists and mends its routes against the chain, and tells its owner what a cash-out did.
 *
 * Every fix this spec stands for was a node-side fix (none of the ten PRs touched a .sol file): each broke a property of
 * the pair, contract and node, under an ordering nobody tried. Each `BUG_*` constant puts one pre-fix behaviour back.
 * The variant modules at the end fix them: `current` is the design as merged; each `pre_*` module reintroduces one bug.
 *
 * Amounts are small integers (USDC's smallest unit in the replay, so the split's rounding is the contract's own).
 */
module settlement {
  // ───────────────────────────────────────────── the contract's constants (LeanSettlement)

  /// `WITHDRAW_DELAY`: a withdrawal waits this many epochs after its last request. 2 on chain.
  const WITHDRAW_DELAY: int
  /// `CLAIM_WINDOW`: a voucher for epoch e is claimable in e and e + CLAIM_WINDOW. 1 on chain.
  const CLAIM_WINDOW: int
  /// `VEST_EPOCHS`: a claim vests this many epochs after the epoch it was made in. 14 on chain.
  const VEST_EPOCHS: int

  // ───────────────────────────────────────────── the node's constants

  /// The deposit floor a top-up fills to (the node's `top_up(floor, ...)`).
  const FLOOR: int
  /// `network::REFUSED_FOR`: how long a server refuses a payer.
  const REFUSED_FOR: int
  /// Leaves out the actions the Foundry replay can't drive (a credit moved by `Listings.correctCredit`).
  const REPLAYABLE: bool

  // ───────────────────────────────────────────── pre-fix behaviours, one per fix

  /// fix/a-withdrawal-stays-withdrawn (#403): the top-up read `balance`, not `balance - pending`.
  const BUG_TOPUP_READS_BALANCE: bool
  /// fix/a-line-answers-to-its-own-payer (#375): a payer change took effect at once, mid-stream.
  const BUG_PAYER_MOVES_MIDSTREAM: bool
  /// fix/a-line-answers-to-its-own-payer (#375): the cover check summed every payer's lines against one deposit.
  const BUG_COVER_COUNTS_EVERY_PAYER: bool
  /// fix/a-served-line-stays-owed (#414): a server's served notes lived in memory, lost on restart.
  const BUG_SERVED_NOTES_IN_MEMORY: bool
  /// fix/a-served-line-stays-owed (#414): a refusal for a late backstop stood after the line was paid.
  const BUG_REFUSAL_OUTLIVES_PAYMENT: bool
  /// fix/money-small-truths (#327): a cash-out always said "Sent.", even when nothing had vested.
  const BUG_CASH_OUT_ALWAYS_SENT: bool
  /// fix/a-fee-under-every-price-stays (#437): auto-pricing wrote any fee move, even one under every listed price.
  const BUG_FEE_WRITE_IGNORES_PRICES: bool
  /// fix/delist-means-delisted (#370): a delisted route's body was still served as the node's own.
  const BUG_SERVES_DELISTED: bool
  /// fix/delist-means-delisted (#370): a delist of an entry only the owner's wallet can write said done; no pass mended
  /// a mark and an entry that had come apart.
  const BUG_NO_MEND: bool
  /// fix/a-listing-waiting-says-so (#423): a route read as listed by its mark alone, and a listing whose poster had gone
  /// waited for good.
  const BUG_LISTING_WAITS_ON_POSTER: bool

  // ───────────────────────────────────────────── actors

  /// Payers: the node's own deposit and the owner's wallet, which granted the node's keys.
  pure val PAYERS = Set("N", "W")
  /// The node's agent keys.
  pure val AGENTS = Set("k1", "k2")
  /// Whoever can earn: the node, the wallet, another contributor, and the server that holds the routes.
  pure val EARNERS = Set("N", "W", "C", "S")
  pure val WALLETS = Set("N", "W", "C", "S", "platform")
  /// e1 is the node's own route (listed under the node's key or the wallet's); e2 is the other contributor's.
  pure val ENTRIES = Set("e1", "e2")
  pure def domainOf(e: str): str = if (e == "e1") "d1" else "d2"
  pure val AMOUNTS = Set(1, 7, 20, 33)
  pure val DEPOSITS = Set(10, 25, 40)
  pure val TICKS = Set(1, 2, 14)
  pure val FEES = Set(0, 1, 2, 3, 4)
  /// The price the node's listing of e1 names (R6.29: a use pays the fee or the listing's price, whichever is more).
  pure val LISTED_PRICE = 2
  pure val TOTAL_USDC = 120

  // ───────────────────────────────────────────── state

  type Account = { balance: int, pending: int, availableAt: int }
  /// An entry as Settlement holds it. `contributor` "" is none: no claim has shown its listing yet.
  type Entry = { contributor: str, live: bool }
  type Chain = {
    epoch: int,
    // USDC outside Settlement, by wallet.
    usdc: str -> int,
    // Settlement's own USDC.
    held: int,
    accounts: str -> Account,
    entries: str -> Entry,
    feeOf: str -> int,
    // `spentLine`, by the line's id.
    spent: Set[int],
    // `_vesting`: by earner, the epoch each claim was made in to what it vests.
    vesting: str -> (int -> int),
    escrow: str -> int,
    burnBuffer: int,
    // Listing roots posted (`postRoot`): the node's listing of e1 is the only one modelled.
    rootPosted: bool,
  }

  /// A paid call's place under its payer's deposit, taken before the body is fetched; also the body the server released.
  type Place = { id: int, agent: str, epoch: int, payer: str, entry: str, amount: int }
  /// A receipt line the node's key signed. `payer` is the deposit it was checked against; `kept` whether the server
  /// took it to claim.
  type Line = { id: int, agent: str, epoch: int, payer: str, entry: str, amount: int, kept: bool }

  type Node = {
    // Each key's payer, from the epoch it takes effect (`Agent::payer_at`).
    payerHist: str -> List[{ from: int, payer: str }],
    places: Set[Place],
    lines: Set[Line],
    nextId: int,
    // Whose key lists e1: the node's or the owner's wallet's (`listing::lister_wallet`).
    lister: str,
    // The route's listing: signed and kept, under a posted root, and the route's mark.
    signed: bool,
    rooted: bool,
    localLive: bool,
    // A reserve poster is up and holds the listing to post its root.
    posterUp: bool,
    // What the owner was last told: "" | "delisted" | "wallet sends" | "Sent." | "Nothing was ready".
    told: str,
  }

  type Server = {
    // Bodies released that a line may yet pay for (`network::Served`).
    notes: Set[Place],
    // Refused payers: until when, and the line whose late backstop it is for (-1 none).
    refusals: str -> { until: int, line: int },
  }

  /// What went wrong, as it happened: each is a breach of the invariant of the same name.
  type Ghost = {
    lostServedLine: bool,
    refusedPaidUp: bool,
    refusedCovered: bool,
    topUpShort: bool,
    cashOutSaidSent: bool,
    feeWriteMovedNothing: bool,
    apartAfterPass: bool,
    waitingWithNoPoster: bool,
    delistSaidDoneButLive: bool,
  }

  /// The step just taken, for the trace and its replay.
  type Act = { kind: str, who: str, agent: str, entry: str, n: int, line: int, ok: bool }

  var chain: Chain
  var node: Node
  var server: Server
  var ghost: Ghost
  var last: Act

  // ───────────────────────────────────────────── reading the state

  pure def min(a: int, b: int): int = if (a < b) a else b
  pure def max(a: int, b: int): int = if (a > b) a else b
  /// `_vest`: adds `n` to `w`'s bucket of epoch `at`.
  pure def addVest(v: str -> (int -> int), w: str, at: int, n: int): str -> (int -> int) =
    if (n == 0) v else v.setBy(w, m => if (m.keys().contains(at)) m.setBy(at, x => x + n) else m.put(at, n))

  def spendable(p: str): int = chain.accounts.get(p).balance - chain.accounts.get(p).pending
  /// The payer `a`'s lines of voucher epoch `e` are drawn from.
  def payerAt(a: str, e: int): str = node.payerHist.get(a).foldl("", (acc, x) => if (x.from <= e) x.payer else acc)
  /// Whether a voucher of epoch `e` can still be claimed.
  def windowOpen(e: int): bool = chain.epoch <= e + CLAIM_WINDOW
  def unclaimed(l: Line): bool = not(chain.spent.contains(l.id))
  def vestedOf(w: str): int = {
    val v = chain.vesting.get(w)
    v.keys().filter(at => at + VEST_EPOCHS <= chain.epoch).fold(0, (a, at) => a + v.get(at))
  }
  def vestingOf(w: str): int = {
    val v = chain.vesting.get(w)
    v.keys().filter(at => at + VEST_EPOCHS > chain.epoch).fold(0, (a, at) => a + v.get(at))
  }
  /// What the node's keys signed or hold a place for, still claimable, drawn from `p` (`claims::covered_by`); with
  /// `every`, drawn from any payer. Summed by fold, so two equal amounts are two lines.
  def owedOf(p: str, every: bool): int = {
    val ls = node.lines.filter(l => unclaimed(l) and windowOpen(l.epoch) and (every or payerAt(l.agent, l.epoch) == p))
    val ps = node.places.filter(x => windowOpen(x.epoch) and (every or payerAt(x.agent, x.epoch) == p))
    ls.fold(0, (a, l) => a + l.amount) + ps.fold(0, (a, x) => a + x.amount)
  }
  /// Whether `a`'s stream of `e` has begun: a line written, or a place taken (`claims::moving_payer`).
  def streamBegun(a: str, e: int): bool =
    node.lines.exists(l => l.agent == a and l.epoch == e) or node.places.exists(x => x.agent == a and x.epoch == e)
  /// The node's listings that are live, by their price: only e1, while its mark says listed.
  def livePrices: Set[int] = if (node.signed and node.localLive) Set(LISTED_PRICE) else Set()
  /// Whether moving the fee from `fee` to `fee1` changes what a use of any live listing costs (`store::moves_a_price`).
  pure def movesAPrice(fee: int, fee1: int, prices: Set[int]): bool = prices.exists(p => max(p, fee) != max(p, fee1))
  /// Whether the server serves e1's body as the node's own (`share::serves_own`).
  def servesOwn: bool = if (BUG_SERVES_DELISTED) node.signed else node.signed and node.localLive
  /// Whether the route reads as listed to the owner (`autolist::unspread`).
  def shownListed: bool = if (BUG_LISTING_WAITS_ON_POSTER) node.localLive else node.localLive and node.rooted

  // ───────────────────────────────────────────── init

  pure val NO_GHOST: Ghost = {
    lostServedLine: false, refusedPaidUp: false, refusedCovered: false, topUpShort: false, cashOutSaidSent: false,
    feeWriteMovedNothing: false, apartAfterPass: false, waitingWithNoPoster: false, delistSaidDoneButLive: false,
  }
  pure val NO_ACT: Act = { kind: "init", who: "", agent: "", entry: "", n: 0, line: -1, ok: true }

  action init = {
    nondet lister = PAYERS.oneOf()
    all {
      chain' = {
        epoch: 0,
        usdc: Map("N" -> 60, "W" -> 60, "C" -> 0, "S" -> 0, "platform" -> 0),
        held: 0,
        accounts: PAYERS.mapBy(_ => { balance: 0, pending: 0, availableAt: 0 }),
        entries: Map("e1" -> { contributor: "", live: false }, "e2" -> { contributor: "C", live: true }),
        feeOf: Set("N", "W", "C").mapBy(_ => 0),
        spent: Set(),
        vesting: EARNERS.mapBy(_ => Map()),
        escrow: Map("d1" -> 0, "d2" -> 0),
        burnBuffer: 0,
        rootPosted: false,
      },
      node' = {
        payerHist: AGENTS.mapBy(_ => [{ from: 0, payer: "N" }]),
        places: Set(), lines: Set(), nextId: 0, lister: lister,
        signed: false, rooted: false, localLive: false, posterUp: true, told: "",
      },
      server' = { notes: Set(), refusals: PAYERS.mapBy(_ => { until: -1, line: -1 }) },
      ghost' = NO_GHOST,
      last' = { ...NO_ACT, who: lister },
    }
  }

  // ───────────────────────────────────────────── chain: deposits

  action deposit = {
    nondet p = PAYERS.oneOf()
    nondet n = DEPOSITS.oneOf()
    all {
      chain.usdc.get(p) >= n,
      chain' = { ...chain,
        usdc: chain.usdc.setBy(p, x => x - n), held: chain.held + n,
        accounts: chain.accounts.setBy(p, a => { ...a, balance: a.balance + n }) },
      node' = node, server' = server, ghost' = ghost,
      last' = { ...NO_ACT, kind: "deposit", who: p, n: n },
    }
  }

  action requestWithdraw = {
    nondet p = PAYERS.oneOf()
    nondet n = Set(5, 10, 25, 40).oneOf()
    all {
      n <= spendable(p),
      chain' = { ...chain,
        accounts: chain.accounts.setBy(p, a => { ...a, pending: a.pending + n, availableAt: chain.epoch + WITHDRAW_DELAY }) },
      node' = node, server' = server, ghost' = ghost,
      last' = { ...NO_ACT, kind: "requestWithdraw", who: p, n: n },
    }
  }

  action withdraw = {
    nondet p = PAYERS.oneOf()
    val a = chain.accounts.get(p)
    val out = min(a.pending, a.balance)
    all {
      a.pending > 0, chain.epoch >= a.availableAt,
      chain' = { ...chain,
        usdc: chain.usdc.setBy(p, x => x + out), held: chain.held - out,
        accounts: chain.accounts.set(p, { balance: a.balance - out, pending: 0, availableAt: 0 }) },
      node' = node, server' = server, ghost' = ghost,
      last' = { ...NO_ACT, kind: "withdraw", who: p, n: out },
    }
  }

  action tick = {
    nondet k = TICKS.oneOf()
    all {
      chain' = { ...chain, epoch: chain.epoch + k },
      node' = node, server' = server, ghost' = ghost,
      last' = { ...NO_ACT, kind: "tick", n: k },
    }
  }

  // ───────────────────────────────────────────── chain: claims and their split

  /// Claims line `l` (`claimBatch`, a batch of one): anyone may send it, the payee, a tower or the payer's backstop. An
  /// entry no claim has shown yet is shown by this one when its listing is under a posted root (`showAndClaim`).
  action claim = {
    nondet l = node.lines.oneOf()
    val p = payerAt(l.agent, l.epoch)
    val e0 = chain.entries.get(l.entry)
    val shows = e0.contributor == "" and l.entry == "e1" and chain.rootPosted
    val e = if (shows) { contributor: node.lister, live: true } else e0
    val platformCut = l.amount * 5 / 100
    val site = l.amount * 30 / 100
    // The line names the server; it is neither the payer nor one of the payer's keys, so it takes the whole share.
    val servers = l.amount * 5 / 100
    val toContributor = l.amount * 55 / 100
    val burn = l.amount - site - servers - platformCut - toContributor
    val a = chain.accounts.get(p)
    all {
      unclaimed(l), chain.epoch >= l.epoch, windowOpen(l.epoch),
      e.contributor != "",
      l.amount <= a.balance,
      chain' = { ...chain,
        usdc: chain.usdc.setBy("platform", x => x + platformCut),
        held: chain.held - platformCut,
        accounts: chain.accounts.set(p, { ...a, balance: a.balance - l.amount, pending: min(a.pending, a.balance - l.amount) }),
        entries: chain.entries.set(l.entry, e),
        spent: chain.spent.union(Set(l.id)),
        vesting: addVest(addVest(chain.vesting, "S", chain.epoch, servers), e.contributor, chain.epoch, toContributor),
        escrow: chain.escrow.setBy(domainOf(l.entry), x => x + site),
        burnBuffer: chain.burnBuffer + burn },
      node' = node, server' = server, ghost' = ghost,
      last' = { ...NO_ACT, kind: "claim", who: p, agent: l.agent, entry: l.entry, n: l.amount, line: l.id, ok: shows },
    }
  }

  /// `withdrawVested`. The node's own cash-out is said to its owner.
  action cashOut = {
    nondet w = EARNERS.oneOf()
    val paid = vestedOf(w)
    val v = chain.vesting.get(w)
    val sent = paid > 0
    val said = if (BUG_CASH_OUT_ALWAYS_SENT or sent) "Sent." else "Nothing was ready"
    all {
      chain' = if (sent) { ...chain,
        usdc: chain.usdc.setBy(w, x => x + paid), held: chain.held - paid,
        vesting: chain.vesting.set(w, v.keys().filter(at => at + VEST_EPOCHS > chain.epoch).mapBy(at => v.get(at))) }
        else chain,
      node' = if (w == "N") { ...node, told: said } else node,
      server' = server,
      ghost' = { ...ghost, cashOutSaidSent: ghost.cashOutSaidSent or (w == "N" and said == "Sent." and not(sent)) },
      last' = { ...NO_ACT, kind: "cashOut", who: w, n: paid, ok: sent },
    }
  }

  // ───────────────────────────────────────────── node: paying for calls

  /// The owner moves a key to pay from the other payer (`claims::moving_payer`).
  action movePayer = {
    nondet a = AGENTS.oneOf()
    nondet p = PAYERS.oneOf()
    val from = if (BUG_PAYER_MOVES_MIDSTREAM or not(streamBegun(a, chain.epoch))) chain.epoch else chain.epoch + 1
    val kept = node.payerHist.get(a).select(x => x.from < from)
    all {
      payerAt(a, from) != p,
      node' = { ...node, payerHist: node.payerHist.set(a, kept.append({ from: from, payer: p })) },
      chain' = chain, server' = server, ghost' = ghost,
      last' = { ...NO_ACT, kind: "movePayer", who: p, agent: a, n: from },
    }
  }

  /// A paid call: the key's place is taken under its payer's deposit (`claims::reserve`), the server checks its
  /// refusals (`network::verify_body_voucher`), and releases the body, noting it (`network::served`).
  action serve = {
    nondet a = AGENTS.oneOf()
    nondet en = ENTRIES.oneOf()
    nondet n = AMOUNTS.oneOf()
    val p = payerAt(a, chain.epoch)
    val covered = owedOf(p, false) + n <= spendable(p)
    val coveredAsChecked = owedOf(p, BUG_COVER_COUNTS_EVERY_PAYER) + n <= spendable(p)
    val r = server.refusals.get(p)
    val paid = r.line >= 0 and chain.spent.contains(r.line)
    val stands = chain.epoch < r.until and not(paid and not(BUG_REFUSAL_OUTLIVES_PAYMENT))
    val x = { id: node.nextId, agent: a, epoch: chain.epoch, payer: p, entry: en, amount: n }
    val ok = coveredAsChecked and not(stands)
    all {
      node' = if (ok) { ...node, places: node.places.union(Set(x)), nextId: node.nextId + 1 } else node,
      // A refusal that ran out, or whose line was paid, is lifted (`network::lift`).
      server' = {
        notes: if (ok) server.notes.filter(m => m.epoch + CLAIM_WINDOW >= chain.epoch).union(Set(x)) else server.notes,
        refusals: if (not(stands) and r.until >= 0) server.refusals.set(p, { until: -1, line: -1 }) else server.refusals },
      chain' = chain,
      ghost' = { ...ghost,
        refusedCovered: ghost.refusedCovered or (covered and not(coveredAsChecked)),
        refusedPaidUp: ghost.refusedPaidUp or (stands and paid) },
      last' = { ...NO_ACT, kind: "serve", who: p, agent: a, entry: en, n: n, line: x.id, ok: ok },
    }
  }

  /// The key writes the call's line and sends it; the server keeps it only against a note of the body
  /// (`network::take_served`).
  action sendLine = {
    nondet x = node.places.oneOf()
    val note = server.notes.filter(m => m.agent == x.agent and m.payer == x.payer and m.entry == x.entry)
    val kept = note.size() > 0
    // One note goes: the one with the smallest id, as the file is read in order.
    val first = note.fold({ ...x, id: x.id + 1000000 }, (b, m) => if (m.id < b.id) m else b)
    all {
      windowOpen(x.epoch),
      node' = { ...node, places: node.places.exclude(Set(x)),
        lines: node.lines.union(Set({ id: x.id, agent: x.agent, epoch: x.epoch, payer: x.payer, entry: x.entry, amount: x.amount, kept: kept })) },
      server' = { ...server, notes: if (kept) server.notes.exclude(Set(first)) else server.notes },
      chain' = chain,
      // The body was released (every place is a body the server sent), so a line it can't take is a line it served free.
      ghost' = { ...ghost, lostServedLine: ghost.lostServedLine or not(kept) },
      last' = { ...NO_ACT, kind: "sendLine", who: x.payer, agent: x.agent, entry: x.entry, n: x.amount, line: x.id, ok: kept },
    }
  }

  /// The server restarts. What it keeps on disk stays.
  action serverRestarts = all {
    server' = if (BUG_SERVED_NOTES_IN_MEMORY) { ...server, notes: Set() } else server,
    chain' = chain, node' = node, ghost' = ghost,
    last' = { ...NO_ACT, kind: "serverRestarts" },
  }

  /// The server stops waiting on a line it kept whose window is in its last epoch, unclaimed: the payer's backstop is
  /// late (`served::backstop_overdue`), and it refuses the payer until the line is paid.
  action refuseOverdue = {
    nondet l = node.lines.oneOf()
    all {
      l.kept, unclaimed(l), chain.epoch == l.epoch + CLAIM_WINDOW,
      server' = { ...server, refusals: server.refusals.set(l.payer, { until: chain.epoch + REFUSED_FOR, line: l.id }) },
      chain' = chain, node' = node, ghost' = ghost,
      last' = { ...NO_ACT, kind: "refuseOverdue", who: l.payer, line: l.id },
    }
  }

  /// The node fills its own deposit back to the floor from its wallet (`wallet::top_up`).
  action topUp = {
    val a = chain.accounts.get("N")
    val deposited = if (BUG_TOPUP_READS_BALANCE) a.balance else a.balance - a.pending
    val give = if (deposited < FLOOR) min(FLOOR - deposited, chain.usdc.get("N")) else 0
    val after = a.balance + give - a.pending
    all {
      chain' = if (give > 0) { ...chain,
          usdc: chain.usdc.setBy("N", x => x - give), held: chain.held + give,
          accounts: chain.accounts.set("N", { ...a, balance: a.balance + give }) }
        else chain,
      node' = node, server' = server,
      ghost' = { ...ghost, topUpShort: ghost.topUpShort or (after < FLOOR and chain.usdc.get("N") - give > 0) },
      last' = { ...NO_ACT, kind: "topUp", who: "N", n: give, ok: give > 0 },
    }
  }

  /// Auto-pricing moves the fee once an epoch, writing it only when it changes a price (`main::reprice`).
  action reprice = {
    nondet fee1 = FEES.oneOf()
    val fee = chain.feeOf.get("N")
    val moves = movesAPrice(fee, fee1, livePrices)
    val send = fee1 != fee and (BUG_FEE_WRITE_IGNORES_PRICES or moves)
    all {
      send,
      chain' = { ...chain, feeOf: chain.feeOf.set("N", fee1) },
      node' = node, server' = server,
      ghost' = { ...ghost, feeWriteMovedNothing: ghost.feeWriteMovedNothing or not(moves) },
      last' = { ...NO_ACT, kind: "setFee", who: "N", n: fee1 },
    }
  }

  // ───────────────────────────────────────────── node: listing, delisting, mending

  /// The node signs its listing of the route and marks it listed; a poster that is up takes it to post under a root.
  action signListing = all {
    not(node.signed),
    node' = { ...node, signed: true, localLive: true },
    chain' = chain, server' = server, ghost' = ghost,
    last' = { ...NO_ACT, kind: "signListing", who: node.lister },
  }

  /// The poster posts the root over the listing (`postRoot`).
  action posterPosts = all {
    node.posterUp, node.signed, not(node.rooted),
    chain' = { ...chain, rootPosted: true },
    node' = { ...node, rooted: true },
    server' = server, ghost' = ghost,
    last' = { ...NO_ACT, kind: "postRoot", who: "poster" },
  }

  action posterGoes = all {
    node.posterUp,
    node' = { ...node, posterUp: false },
    chain' = chain, server' = server, ghost' = ghost,
    last' = { ...NO_ACT, kind: "posterGoes" },
  }

  /// The owner delists the route. The node writes the chain only with a key the chain takes it from
  /// (`listing::entry_step`); an entry only the wallet can write is asked of the owner.
  action delist = {
    val e = chain.entries.get("e1")
    val mine = e.contributor == "N" and e.live
    val wallets = e.contributor == "W" and e.live
    val said = if (wallets and not(BUG_NO_MEND)) "wallet sends" else "delisted"
    all {
      node.localLive,
      chain' = if (mine) { ...chain, entries: chain.entries.set("e1", { ...e, live: false }) } else chain,
      node' = { ...node, localLive: false, told: said },
      server' = server,
      ghost' = { ...ghost, delistSaidDoneButLive: ghost.delistSaidDoneButLive or (said == "delisted" and wallets) },
      last' = { ...NO_ACT, kind: "delist", who: if (mine) "N" else "", entry: "e1", ok: mine },
    }
  }

  /// The owner relists the route: back in the live set by the key the chain takes it from.
  action relist = {
    val e = chain.entries.get("e1")
    val mine = e.contributor == "N" and not(e.live)
    all {
      node.signed, not(node.localLive),
      chain' = if (mine) { ...chain, entries: chain.entries.set("e1", { ...e, live: true }) } else chain,
      node' = { ...node, localLive: true, told: if (e.contributor == "W" and not(e.live)) "wallet sends" else "" },
      server' = server, ghost' = ghost,
      last' = { ...NO_ACT, kind: "relist", who: if (mine) "N" else "", entry: "e1", ok: mine },
    }
  }

  /// The owner's wallet sends what the node asked of it (`main::wallet_sends`).
  action walletSends = {
    val e = chain.entries.get("e1")
    val back = node.localLive
    all {
      node.told == "wallet sends", e.contributor == "W", e.live != back,
      chain' = { ...chain, entries: chain.entries.set("e1", { ...e, live: back }) },
      node' = { ...node, told: "" },
      server' = server, ghost' = ghost,
      last' = { ...NO_ACT, kind: if (back) "relist" else "delist", who: "W", entry: "e1", ok: true },
    }
  }

  /// An earlier listing of the same body takes e1's credit (`Listings.correctCredit`).
  action creditMoves = {
    val e = chain.entries.get("e1")
    all {
      not(REPLAYABLE), e.contributor != "", e.contributor != "C",
      chain' = { ...chain, entries: chain.entries.set("e1", { contributor: "C", live: true }) },
      node' = node, server' = server, ghost' = ghost,
      last' = { ...NO_ACT, kind: "creditMoves", who: "C", entry: "e1" },
    }
  }

  /// The node's background pass: a listing with no poster left goes under the node's own root
  /// (`listing::adopt_reserve_roots`), and the route's mark and its entry are brought back together (`main::mend_listings`).
  action nodePass = {
    val postOwn = not(BUG_LISTING_WAITS_ON_POSTER) and not(node.posterUp) and node.signed and not(node.rooted)
    val e = chain.entries.get("e1")
    val ours = e.contributor == "N" or e.contributor == "W"
    val redelist = not(BUG_NO_MEND) and not(node.localLive) and e.contributor == "N" and e.live
    val unmark = not(BUG_NO_MEND) and node.localLive and e.contributor != "" and ((ours and not(e.live)) or (not(ours) and e.live))
    val live1 = if (unmark) false else node.localLive
    val e1 = if (redelist) { ...e, live: false } else e
    val rooted1 = node.rooted or postOwn
    all {
      chain' = { ...chain, rootPosted: chain.rootPosted or postOwn, entries: chain.entries.set("e1", e1) },
      node' = { ...node, rooted: rooted1, localLive: live1 },
      server' = server,
      ghost' = { ...ghost,
        waitingWithNoPoster: ghost.waitingWithNoPoster or (node.signed and not(rooted1) and not(node.posterUp)),
        apartAfterPass: ghost.apartAfterPass or (not(live1) and e1.contributor == "N" and e1.live)
          or (live1 and e1.contributor != "" and ((ours and not(e1.live)) or (not(ours) and e1.live))) },
      last' = { ...NO_ACT, kind: "nodePass", who: if (redelist) "N" else "", entry: "e1", ok: postOwn },
    }
  }

  action step = any {
    deposit, requestWithdraw, withdraw, tick, claim, claim, cashOut,
    movePayer, serve, serve, sendLine, sendLine, serverRestarts, refuseOverdue, topUp, reprice,
    signListing, posterPosts, posterGoes, delist, relist, walletSends, creditMoves, nodePass,
  }

  // ───────────────────────────────────────────── invariants

  /// Conservation (the contract's own): Settlement holds exactly its deposits, escrow, what vests and the burn buffer,
  /// and no USDC is made or lost anywhere. The split's rounding dust goes to the burn, so shares sum to the line.
  val money_is_conserved = and {
    chain.held == PAYERS.fold(0, (s, p) => s + chain.accounts.get(p).balance)
      + chain.escrow.get("d1") + chain.escrow.get("d2") + chain.burnBuffer
      + EARNERS.fold(0, (s, w) => s + vestedOf(w) + vestingOf(w)),
    WALLETS.fold(0, (s, w) => s + chain.usdc.get(w)) + chain.held == TOTAL_USDC,
  }

  /// A withdrawal never takes what it asked to leave from under a pending amount: pending is at most the balance.
  val pending_within_balance = PAYERS.forall(p => chain.accounts.get(p).pending <= chain.accounts.get(p).balance)

  /// Every line the node's keys signed or hold a place for, still inside its window, can be drawn from the payer its
  /// voucher names: the withdrawal delay outlasts the claim window, and the node checks each line against that payer.
  /// Breaks with WITHDRAW_DELAY <= CLAIM_WINDOW (a contract mutant) or a payer moved mid-stream (#375).
  val signed_lines_stay_payable = PAYERS.forall(p => owedOf(p, false) <= chain.accounts.get(p).balance)

  /// fix/a-line-answers-to-its-own-payer (#375): a stream keeps the payer its lines were checked against, so every line
  /// is drawn from the deposit that covered it.
  val a_line_answers_to_its_own_payer =
    node.lines.forall(l => l.payer == payerAt(l.agent, l.epoch))
    and node.places.forall(x => x.payer == payerAt(x.agent, x.epoch))

  /// fix/a-line-answers-to-its-own-payer (#375): a call is refused for the deposit only when its own payer's lines leave
  /// too little, never for lines another payer's deposit answers for.
  val a_deposit_answers_only_for_its_own_payer = not(ghost.refusedCovered)

  /// fix/a-withdrawal-stays-withdrawn (#403): a top-up fills what agents can spend, not a balance a withdrawal is
  /// leaving: after it the node's spendable deposit is at the floor, unless its wallet had nothing more to give.
  val a_top_up_fills_what_a_withdrawal_leaves_spendable = not(ghost.topUpShort)

  /// fix/a-served-line-stays-owed (#414): a body the server released has a note until its line comes, restart or not, so
  /// every line the server served is kept to be claimed.
  val a_served_line_stays_owed = not(ghost.lostServedLine)

  /// fix/a-served-line-stays-owed (#414): a refusal for a late backstop ends once its line is paid, whoever paid it.
  val a_refusal_ends_when_its_line_is_paid = not(ghost.refusedPaidUp)

  /// fix/money-small-truths (#327): a cash-out said sent moved money.
  val a_cash_out_said_sent_moved_money = not(ghost.cashOutSaidSent)

  /// fix/a-fee-under-every-price-stays (#437): every fee write auto-pricing pays for changes what some live listing costs.
  val a_fee_write_moves_a_price = not(ghost.feeWriteMovedNothing)

  /// fix/delist-means-delisted (#370): a delisted route's body is not served as the node's own.
  val a_delisted_route_is_not_served = servesOwn implies node.localLive

  /// fix/delist-means-delisted (#370): a delist said done is done: an entry only the owner's wallet can write is asked of
  /// the wallet, never reported delisted while live.
  val a_delist_said_done_is_done = not(ghost.delistSaidDoneButLive)

  /// fix/delist-means-delisted (#370): after the node's pass its route's mark and its entry agree: a delisted route has
  /// no live entry of the node's own (a claim showing the listing brings an uncredited one back live), and a route read
  /// as listed has an entry that is the node's or the wallet's, live, or none yet.
  val a_mark_and_its_entry_agree_after_a_pass = not(ghost.apartAfterPass)

  /// fix/a-listing-waiting-says-so (#423): a route read as listed is under a posted root, where others can find it.
  val a_route_read_as_listed_is_findable = shownListed implies chain.rootPosted

  /// fix/a-listing-waiting-says-so (#423): a listing whose poster has gone goes under the node's own root at its next pass.
  val a_listing_never_waits_on_a_gone_poster = not(ghost.waitingWithNoPoster)

  /// Every invariant of the current design at once.
  val all_invariants = and {
    money_is_conserved, pending_within_balance, signed_lines_stay_payable, a_line_answers_to_its_own_payer,
    a_deposit_answers_only_for_its_own_payer, a_top_up_fills_what_a_withdrawal_leaves_spendable,
    a_served_line_stays_owed, a_refusal_ends_when_its_line_is_paid, a_cash_out_said_sent_moved_money,
    a_fee_write_moves_a_price, a_delisted_route_is_not_served, a_delist_said_done_is_done,
    a_mark_and_its_entry_agree_after_a_pass, a_route_read_as_listed_is_findable, a_listing_never_waits_on_a_gone_poster,
  }

  // ───────────────────────────────────────────── reachability witnesses
  //
  // Each says some state is never reached, and each should be violated on `current`: one that holds means the model
  // can't reach that path, so the invariants guarding it pass for nothing. On `replayable` they also steer the traces
  // the Foundry replay runs (spec/traces.sh).

  /// A claim that shows e1's listing and credits it.
  val witness_never_a_claim_shows_the_listing = not(last.kind == "claim" and last.ok)
  /// A cash-out that moves vested money (14 epochs after a claim).
  val witness_never_a_cash_out_pays = not(last.kind == "cashOut" and last.ok)
  /// A withdrawal after some line was claimed.
  val witness_never_a_withdrawal_after_a_claim = not(last.kind == "withdraw" and last.n > 0 and chain.spent.size() > 0)
  /// A top-up that deposits while a withdrawal is pending.
  val witness_never_a_top_up_under_a_pending_withdrawal =
    not(last.kind == "topUp" and last.ok and chain.accounts.get("N").pending > 0)
  /// A refusal whose line has since been paid (what the lift is for).
  val witness_never_a_refused_payer_whose_line_is_paid =
    not(server.refusals.keys().exists(p => server.refusals.get(p).line >= 0 and chain.spent.contains(server.refusals.get(p).line)))
  /// A payer move that waits for the next epoch because the stream has begun.
  val witness_never_a_payer_move_waits = not(last.kind == "movePayer" and last.n > chain.epoch)
  /// The owner's wallet sending a delist the node asked of it.
  val witness_never_the_wallet_delists = not(last.kind == "delist" and last.who == "W")
  /// The node's pass delisting again an entry a claim brought back live.
  val witness_never_the_pass_delists_again = not(last.kind == "nodePass" and last.who == "N")
  /// The node's pass posting its own root after the poster went.
  val witness_never_the_node_posts_its_own_root = not(last.kind == "nodePass" and last.ok)
  /// The route unmarked after its credit moved to another contributor.
  val witness_never_a_moved_credit_unmarks_the_route =
    not(chain.entries.get("e1").contributor == "C" and not(node.localLive) and node.signed)
  /// Four lines paid in one run.
  val witness_never_four_lines_paid = chain.spent.size() < 4
  /// A relist the chain takes (the node's key, or the wallet's when asked).
  val witness_never_a_relist_on_chain = not(last.kind == "relist" and last.ok)
  /// A line on a delisted entry claimed (lines already signed stay claimable).
  val witness_never_a_delisted_entry_is_paid =
    not(last.kind == "claim" and last.entry == "e1" and not(chain.entries.get("e1").live))
}

// ───────────────────────────────────────────── the design as merged, and each fix undone

/// The contracts' constants, the node's, and every fix in.
module current {
  import settlement(
    WITHDRAW_DELAY = 2, CLAIM_WINDOW = 1, VEST_EPOCHS = 14, FLOOR = 10, REFUSED_FOR = 30, REPLAYABLE = false,
    BUG_TOPUP_READS_BALANCE = false, BUG_PAYER_MOVES_MIDSTREAM = false, BUG_COVER_COUNTS_EVERY_PAYER = false,
    BUG_SERVED_NOTES_IN_MEMORY = false, BUG_REFUSAL_OUTLIVES_PAYMENT = false, BUG_CASH_OUT_ALWAYS_SENT = false,
    BUG_FEE_WRITE_IGNORES_PRICES = false, BUG_SERVES_DELISTED = false, BUG_NO_MEND = false,
    BUG_LISTING_WAITS_ON_POSTER = false
  ).*
}

/// The current design without the actions the Foundry replay can't drive: the traces under test/lean/fixtures/quint.
module replayable {
  import settlement(
    WITHDRAW_DELAY = 2, CLAIM_WINDOW = 1, VEST_EPOCHS = 14, FLOOR = 10, REFUSED_FOR = 30, REPLAYABLE = true,
    BUG_TOPUP_READS_BALANCE = false, BUG_PAYER_MOVES_MIDSTREAM = false, BUG_COVER_COUNTS_EVERY_PAYER = false,
    BUG_SERVED_NOTES_IN_MEMORY = false, BUG_REFUSAL_OUTLIVES_PAYMENT = false, BUG_CASH_OUT_ALWAYS_SENT = false,
    BUG_FEE_WRITE_IGNORES_PRICES = false, BUG_SERVES_DELISTED = false, BUG_NO_MEND = false,
    BUG_LISTING_WAITS_ON_POSTER = false
  ).*
}

/// fix/a-withdrawal-stays-withdrawn (#403) undone: the top-up reads the balance.
module pre_topup_reads_balance {
  import settlement(
    WITHDRAW_DELAY = 2, CLAIM_WINDOW = 1, VEST_EPOCHS = 14, FLOOR = 10, REFUSED_FOR = 30, REPLAYABLE = false,
    BUG_TOPUP_READS_BALANCE = true, BUG_PAYER_MOVES_MIDSTREAM = false, BUG_COVER_COUNTS_EVERY_PAYER = false, BUG_SERVED_NOTES_IN_MEMORY = false, BUG_REFUSAL_OUTLIVES_PAYMENT = false, BUG_CASH_OUT_ALWAYS_SENT = false, BUG_FEE_WRITE_IGNORES_PRICES = false, BUG_SERVES_DELISTED = false, BUG_NO_MEND = false, BUG_LISTING_WAITS_ON_POSTER = false
  ).*
}

/// fix/a-line-answers-to-its-own-payer (#375) undone: a payer change takes effect mid-stream.
module pre_payer_moves_midstream {
  import settlement(
    WITHDRAW_DELAY = 2, CLAIM_WINDOW = 1, VEST_EPOCHS = 14, FLOOR = 10, REFUSED_FOR = 30, REPLAYABLE = false,
    BUG_TOPUP_READS_BALANCE = false, BUG_PAYER_MOVES_MIDSTREAM = true, BUG_COVER_COUNTS_EVERY_PAYER = false, BUG_SERVED_NOTES_IN_MEMORY = false, BUG_REFUSAL_OUTLIVES_PAYMENT = false, BUG_CASH_OUT_ALWAYS_SENT = false, BUG_FEE_WRITE_IGNORES_PRICES = false, BUG_SERVES_DELISTED = false, BUG_NO_MEND = false, BUG_LISTING_WAITS_ON_POSTER = false
  ).*
}

/// fix/a-line-answers-to-its-own-payer (#375) undone: one deposit answers for every payer's lines.
module pre_cover_counts_every_payer {
  import settlement(
    WITHDRAW_DELAY = 2, CLAIM_WINDOW = 1, VEST_EPOCHS = 14, FLOOR = 10, REFUSED_FOR = 30, REPLAYABLE = false,
    BUG_TOPUP_READS_BALANCE = false, BUG_PAYER_MOVES_MIDSTREAM = false, BUG_COVER_COUNTS_EVERY_PAYER = true, BUG_SERVED_NOTES_IN_MEMORY = false, BUG_REFUSAL_OUTLIVES_PAYMENT = false, BUG_CASH_OUT_ALWAYS_SENT = false, BUG_FEE_WRITE_IGNORES_PRICES = false, BUG_SERVES_DELISTED = false, BUG_NO_MEND = false, BUG_LISTING_WAITS_ON_POSTER = false
  ).*
}

/// fix/a-served-line-stays-owed (#414) undone: served notes are lost on restart.
module pre_served_notes_in_memory {
  import settlement(
    WITHDRAW_DELAY = 2, CLAIM_WINDOW = 1, VEST_EPOCHS = 14, FLOOR = 10, REFUSED_FOR = 30, REPLAYABLE = false,
    BUG_TOPUP_READS_BALANCE = false, BUG_PAYER_MOVES_MIDSTREAM = false, BUG_COVER_COUNTS_EVERY_PAYER = false, BUG_SERVED_NOTES_IN_MEMORY = true, BUG_REFUSAL_OUTLIVES_PAYMENT = false, BUG_CASH_OUT_ALWAYS_SENT = false, BUG_FEE_WRITE_IGNORES_PRICES = false, BUG_SERVES_DELISTED = false, BUG_NO_MEND = false, BUG_LISTING_WAITS_ON_POSTER = false
  ).*
}

/// fix/a-served-line-stays-owed (#414) undone: a refusal stands after its line is paid.
module pre_refusal_outlives_payment {
  import settlement(
    WITHDRAW_DELAY = 2, CLAIM_WINDOW = 1, VEST_EPOCHS = 14, FLOOR = 10, REFUSED_FOR = 30, REPLAYABLE = false,
    BUG_TOPUP_READS_BALANCE = false, BUG_PAYER_MOVES_MIDSTREAM = false, BUG_COVER_COUNTS_EVERY_PAYER = false, BUG_SERVED_NOTES_IN_MEMORY = false, BUG_REFUSAL_OUTLIVES_PAYMENT = true, BUG_CASH_OUT_ALWAYS_SENT = false, BUG_FEE_WRITE_IGNORES_PRICES = false, BUG_SERVES_DELISTED = false, BUG_NO_MEND = false, BUG_LISTING_WAITS_ON_POSTER = false
  ).*
}

/// fix/money-small-truths (#327) undone: a cash-out always says sent.
module pre_cash_out_always_sent {
  import settlement(
    WITHDRAW_DELAY = 2, CLAIM_WINDOW = 1, VEST_EPOCHS = 14, FLOOR = 10, REFUSED_FOR = 30, REPLAYABLE = false,
    BUG_TOPUP_READS_BALANCE = false, BUG_PAYER_MOVES_MIDSTREAM = false, BUG_COVER_COUNTS_EVERY_PAYER = false, BUG_SERVED_NOTES_IN_MEMORY = false, BUG_REFUSAL_OUTLIVES_PAYMENT = false, BUG_CASH_OUT_ALWAYS_SENT = true, BUG_FEE_WRITE_IGNORES_PRICES = false, BUG_SERVES_DELISTED = false, BUG_NO_MEND = false, BUG_LISTING_WAITS_ON_POSTER = false
  ).*
}

/// fix/a-fee-under-every-price-stays (#437) undone: any fee move is written.
module pre_fee_write_ignores_prices {
  import settlement(
    WITHDRAW_DELAY = 2, CLAIM_WINDOW = 1, VEST_EPOCHS = 14, FLOOR = 10, REFUSED_FOR = 30, REPLAYABLE = false,
    BUG_TOPUP_READS_BALANCE = false, BUG_PAYER_MOVES_MIDSTREAM = false, BUG_COVER_COUNTS_EVERY_PAYER = false, BUG_SERVED_NOTES_IN_MEMORY = false, BUG_REFUSAL_OUTLIVES_PAYMENT = false, BUG_CASH_OUT_ALWAYS_SENT = false, BUG_FEE_WRITE_IGNORES_PRICES = true, BUG_SERVES_DELISTED = false, BUG_NO_MEND = false, BUG_LISTING_WAITS_ON_POSTER = false
  ).*
}

/// fix/delist-means-delisted (#370) undone: a delisted route's body is still served.
module pre_serves_delisted {
  import settlement(
    WITHDRAW_DELAY = 2, CLAIM_WINDOW = 1, VEST_EPOCHS = 14, FLOOR = 10, REFUSED_FOR = 30, REPLAYABLE = false,
    BUG_TOPUP_READS_BALANCE = false, BUG_PAYER_MOVES_MIDSTREAM = false, BUG_COVER_COUNTS_EVERY_PAYER = false, BUG_SERVED_NOTES_IN_MEMORY = false, BUG_REFUSAL_OUTLIVES_PAYMENT = false, BUG_CASH_OUT_ALWAYS_SENT = false, BUG_FEE_WRITE_IGNORES_PRICES = false, BUG_SERVES_DELISTED = true, BUG_NO_MEND = false, BUG_LISTING_WAITS_ON_POSTER = false
  ).*
}

/// fix/delist-means-delisted (#370) undone: a wallet's delist says done, and nothing mends.
module pre_no_mend {
  import settlement(
    WITHDRAW_DELAY = 2, CLAIM_WINDOW = 1, VEST_EPOCHS = 14, FLOOR = 10, REFUSED_FOR = 30, REPLAYABLE = false,
    BUG_TOPUP_READS_BALANCE = false, BUG_PAYER_MOVES_MIDSTREAM = false, BUG_COVER_COUNTS_EVERY_PAYER = false, BUG_SERVED_NOTES_IN_MEMORY = false, BUG_REFUSAL_OUTLIVES_PAYMENT = false, BUG_CASH_OUT_ALWAYS_SENT = false, BUG_FEE_WRITE_IGNORES_PRICES = false, BUG_SERVES_DELISTED = false, BUG_NO_MEND = true, BUG_LISTING_WAITS_ON_POSTER = false
  ).*
}

/// fix/a-listing-waiting-says-so (#423) undone: listed by mark alone, waiting on a gone poster.
module pre_listing_waits_on_poster {
  import settlement(
    WITHDRAW_DELAY = 2, CLAIM_WINDOW = 1, VEST_EPOCHS = 14, FLOOR = 10, REFUSED_FOR = 30, REPLAYABLE = false,
    BUG_TOPUP_READS_BALANCE = false, BUG_PAYER_MOVES_MIDSTREAM = false, BUG_COVER_COUNTS_EVERY_PAYER = false, BUG_SERVED_NOTES_IN_MEMORY = false, BUG_REFUSAL_OUTLIVES_PAYMENT = false, BUG_CASH_OUT_ALWAYS_SENT = false, BUG_FEE_WRITE_IGNORES_PRICES = false, BUG_SERVES_DELISTED = false, BUG_NO_MEND = false, BUG_LISTING_WAITS_ON_POSTER = true
  ).*
}

/// A contract mutant, not a fix: WITHDRAW_DELAY = 1, no longer outlasting the claim window.
module mutant_withdraw_delay_within_window {
  import settlement(
    WITHDRAW_DELAY = 1, CLAIM_WINDOW = 1, VEST_EPOCHS = 14, FLOOR = 10, REFUSED_FOR = 30, REPLAYABLE = false,
    BUG_TOPUP_READS_BALANCE = false, BUG_PAYER_MOVES_MIDSTREAM = false, BUG_COVER_COUNTS_EVERY_PAYER = false, BUG_SERVED_NOTES_IN_MEMORY = false, BUG_REFUSAL_OUTLIVES_PAYMENT = false, BUG_CASH_OUT_ALWAYS_SENT = false, BUG_FEE_WRITE_IGNORES_PRICES = false, BUG_SERVES_DELISTED = false, BUG_NO_MEND = false, BUG_LISTING_WAITS_ON_POSTER = false
  ).*
}
