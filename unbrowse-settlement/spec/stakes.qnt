// -*- mode: Bluespec; -*-
/**
 * A node staking UNB on routes by use (`autostake::pass`, `chain::stake_for`, `RouteStakes.stakeOn`).
 *
 * The chain takes a second stake as a second, and undoing one costs the unbonding wait, so a stake is a write the chain
 * would take twice. A write can leave the node's sight and still land: past its receipt timeout, or across a restart.
 * The node keeps a record of each stake before it goes (`inflight`, `<chain>/sending.json`) and its stake book
 * (`autostake.json`), two files, written one after the other, so a node can stop between them.
 *
 * Modelled: one route, the book's target, the mempool, receipts that arrive or time out, restarts at any point between
 * two writes, and the pass that reads kept records before it stakes. Not modelled: unstaking and cooling, picks, the
 * free bond running out (the target fits the bond).
 */
module stakes {
  /// fix/stake-sent-is-staked-once (#369) undone: no record kept; a stake whose receipt timed out is sent again.
  const BUG_NO_INFLIGHT_RECORD: bool
  /// fix/stake-sent-is-staked-once (#369) undone: a stake met twice (book kept, record not yet let go) counts twice.
  const BUG_COUNT_NOT_BY_TX: bool

  /// What the pass wants staked on the route.
  pure val TARGET = 10
  pure val AMOUNTS = Set(4, 6, 10)

  type Tx = { id: int, amount: int }
  type Kept = { tx: int, amount: int }
  type State = {
    // chain
    staked: int,
    mempool: Set[Tx],
    landed: Set[Tx],
    // the node's disk
    book: int,
    counted: Set[int],
    // The record of the stake out on the route (-1: none).
    kept: Kept,
    // the node's memory: the stake whose receipt it waits on (-1: none)
    waiting: int,
    nextTx: int,
  }
  var s: State
  var last: str

  pure val NONE: Kept = { tx: -1, amount: 0 }

  action init = all {
    s' = { staked: 0, mempool: Set(), landed: Set(), book: 0, counted: Set(), kept: NONE, waiting: -1, nextTx: 0 },
    last' = "init",
  }

  def landedTx(id: int): bool = s.landed.exists(t => t.id == id)
  def amountOf(id: int): int = s.landed.union(s.mempool).fold(0, (a, t) => if (t.id == id) t.amount else a)
  /// Counts stake `tx` in the book, once whatever brings it (`Book::count`).
  def count(st: State, tx: int, amount: int): State =
    if (st.counted.contains(tx) and not(BUG_COUNT_NOT_BY_TX)) st
    else { ...st, book: st.book + amount, counted: st.counted.union(Set(tx)) }

  /// The pass stakes what the book says is missing (`rebalance`), unless a stake kept may still land or isn't counted
  /// (`stake_for`: `Settled::Waiting`, `Settled::Landed` with a book).
  action send = {
    nondet amount = AMOUNTS.oneOf()
    val clear = BUG_NO_INFLIGHT_RECORD or s.kept.tx < 0
    all {
      s.book + amount <= TARGET, clear, s.waiting < 0,
      s' = { ...s,
        mempool: s.mempool.union(Set({ id: s.nextTx, amount: amount })),
        kept: if (BUG_NO_INFLIGHT_RECORD) s.kept else { tx: s.nextTx, amount: amount },
        waiting: s.nextTx, nextTx: s.nextTx + 1 },
      last' = "send",
    }
  }

  /// A stake is mined: the chain takes it as a stake of its own, whatever came before it.
  action mine = {
    nondet t = s.mempool.oneOf()
    all {
      s' = { ...s, mempool: s.mempool.exclude(Set(t)), landed: s.landed.union(Set(t)), staked: s.staked + t.amount },
      last' = "mine",
    }
  }

  /// The receipt comes while the node still waits: the stake is counted and the book kept.
  action receipt = all {
    s.waiting >= 0, landedTx(s.waiting),
    s' = { ...count(s, s.waiting, amountOf(s.waiting)), waiting: -1 },
    last' = "receipt",
  }

  /// After the book is kept, the record goes (`inflight::done`): a second write, after the first.
  action letGo = all {
    s.kept.tx >= 0, s.waiting < 0, s.counted.contains(s.kept.tx),
    s' = { ...s, kept: NONE },
    last' = "letGo",
  }

  /// The receipt times out: the write left the node's sight and may still land.
  action timeout = all {
    s.waiting >= 0,
    s' = { ...s, waiting: -1 },
    last' = "timeout",
  }

  /// The node stops and starts: what it waited on in memory is gone, its files stay.
  action restart = all {
    s' = { ...s, waiting: -1 },
    last' = "restart",
  }

  /// The pass first reads the chain for the stake kept (`settle_kept`): one that landed is counted, then let go.
  action settleKept = all {
    not(BUG_NO_INFLIGHT_RECORD), s.kept.tx >= 0, s.waiting < 0, landedTx(s.kept.tx),
    s' = count(s, s.kept.tx, s.kept.amount),
    last' = "settleKept",
  }

  action step = any { send, mine, receipt, letGo, timeout, restart, settleKept }

  /// fix/stake-sent-is-staked-once (#369): a stake sent is staked once. What is on the chain and on its way never
  /// passes what the book wanted.
  val a_stake_sent_is_staked_once = s.staked + s.mempool.fold(0, (a, t) => a + t.amount) <= TARGET

  /// fix/stake-sent-is-staked-once (#369): the book never counts stake the chain doesn't hold.
  val the_book_counts_no_more_than_the_chain_holds = s.book <= s.staked

  /// fix/stake-sent-is-staked-once (#369): with nothing kept or in flight, the book is what the chain holds.
  val with_nothing_out_the_book_is_the_chain =
    (s.kept.tx < 0 and s.waiting < 0 and s.mempool.size() == 0) implies s.book == s.staked

  val all_invariants = and {
    a_stake_sent_is_staked_once, the_book_counts_no_more_than_the_chain_holds, with_nothing_out_the_book_is_the_chain,
  }
}

module stakes_current { import stakes(BUG_NO_INFLIGHT_RECORD = false, BUG_COUNT_NOT_BY_TX = false).* }
/// fix/stake-sent-is-staked-once (#369) undone: no record of a stake sent.
module stakes_pre_no_inflight { import stakes(BUG_NO_INFLIGHT_RECORD = true, BUG_COUNT_NOT_BY_TX = false).* }
/// fix/stake-sent-is-staked-once (#369) undone: a stake met twice counts twice.
module stakes_pre_count_twice { import stakes(BUG_NO_INFLIGHT_RECORD = false, BUG_COUNT_NOT_BY_TX = true).* }
