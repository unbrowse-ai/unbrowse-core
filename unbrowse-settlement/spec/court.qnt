// -*- mode: Bluespec; -*-
/**
 * A fraud case from the reporting node's side (`FraudCourt.commit`, `reveal`, the backers' freeze, `decide`, `unfreeze`,
 * `close`; the node's `chain::cases`).
 *
 * The court runs on windows nobody is reminded of: a commitment can be revealed from `REVEAL_DELAY` epochs after it is
 * mined until `VEST_EPOCHS` after, the vote runs `VOTE_EPOCHS` from the reveal, the backers it reached stay frozen until
 * someone settles them once it is decided, and the reporter's share waits for someone to close the case. Every step is
 * open to anyone, so each needs an owner. The fix made the node that committed the proof that owner: it keeps the proof
 * and salt on disk before the commitment is sent (`KeptCase`), and its background pass takes each step when it falls due
 * (`case_step`).
 *
 * Modelled: one proof, a commitment that may sit in the mempool, the node's memory and disk, restarts, the clock, and a
 * backer's stake frozen by the case. The pass is part of every tick, as the node's runs every few seconds. Not modelled:
 * the jurors' accident vote and its salts (the same shape, `KeptVote`), competing reporters, the proof's content.
 */
module court {
  /// fix/fraud-cases-have-an-owner (#321) undone: the salt lives in the process that committed, and no pass takes the
  /// case's steps: only an owner's command reveals, and nobody decides, settles or closes.
  const BUG_NO_OWNER: bool

  pure val REVEAL_DELAY = 1
  pure val VOTE_EPOCHS = 7
  pure val VEST_EPOCHS = 14
  pure val STAKE = 5

  type Case = { opened: int, decided: bool, closed: bool }
  type State = {
    epoch: int,
    // chain: the commitment (mined at, -1 none; pending in the mempool), the case (opened -1 none), our frozen stake
    sent: bool,
    committedAt: int,
    case: Case,
    frozen: int,
    // the node: the proof and salt on disk and in memory
    onDisk: bool,
    inMemory: bool,
  }
  var s: State
  var last: str

  pure val NO_CASE: Case = { opened: -1, decided: false, closed: false }

  action init = all {
    s' = { epoch: 0, sent: false, committedAt: -1, case: NO_CASE, frozen: 0, onDisk: false, inMemory: false },
    last' = "init",
  }

  def knowsSalt: bool = s.onDisk or s.inMemory
  def revealDue(st: State): bool =
    st.committedAt >= 0 and st.case.opened < 0 and st.epoch >= st.committedAt + REVEAL_DELAY
    and st.epoch <= st.committedAt + VEST_EPOCHS

  /// Reveals: opens the case and freezes the backers the vote reaches.
  def reveal(st: State): State = { ...st, case: { opened: st.epoch, decided: false, closed: false }, frozen: STAKE }

  /// The node's pass: each step due, in order (`case_step`). Without an owner, nothing.
  def pass(st: State): State =
    if (BUG_NO_OWNER or not(st.onDisk or st.inMemory)) st
    else {
      val r = if (revealDue(st)) reveal(st) else st
      val c = r.case
      val d = if (c.opened >= 0 and not(c.decided) and r.epoch >= c.opened + VOTE_EPOCHS)
        { ...r, case: { ...c, decided: true }, frozen: 0 } else r
      val dc = d.case
      if (dc.decided and not(dc.closed) and d.epoch > dc.opened + VEST_EPOCHS)
        { ...d, case: { ...dc, closed: true } } else d
    }

  /// The node commits its proof: kept on disk first (the fix), or only in the process (before it).
  action commit = all {
    not(s.sent),
    s' = { ...s, sent: true, onDisk: not(BUG_NO_OWNER), inMemory: true },
    last' = "commit",
  }

  action mine = all {
    s.sent, s.committedAt < 0,
    s' = { ...s, committedAt: s.epoch },
    last' = "mine",
  }

  action restart = all {
    s' = { ...s, inMemory: false },
    last' = "restart",
  }

  /// The owner asks the node to reveal (the only way before the fix): it needs the salt in memory.
  action ownerReveals = all {
    s.inMemory, revealDue(s),
    s' = reveal(s),
    last' = "ownerReveals",
  }

  /// Epochs pass, and the node's pass runs.
  action tick = {
    nondet k = Set(1, 3, 7).oneOf()
    all {
      s' = pass({ ...s, epoch: s.epoch + k }),
      last' = "tick",
    }
  }

  action step = any { commit, mine, restart, ownerReveals, tick }

  /// fix/fraud-cases-have-an-owner (#321): a commitment that can still be revealed has its proof and salt somewhere.
  val a_commitment_open_to_reveal_keeps_its_salt = revealDue(s) implies knowsSalt

  /// fix/fraud-cases-have-an-owner (#321): no commitment of the node's lapses unrevealed (its reveal window passes with
  /// no case).
  val no_commitment_lapses_unrevealed =
    not(s.committedAt >= 0 and s.case.opened < 0 and s.epoch > s.committedAt + VEST_EPOCHS)

  /// fix/fraud-cases-have-an-owner (#321): a backer's stake stays frozen only while its case's vote runs.
  val a_frozen_backer_is_settled_once_the_vote_is_over =
    s.frozen > 0 implies (s.case.opened >= 0 and s.epoch < s.case.opened + VOTE_EPOCHS)

  /// fix/fraud-cases-have-an-owner (#321): a case is closed, and the reporter's share paid, once its window is over.
  val a_case_closes_once_its_window_is_over =
    (s.case.opened >= 0 and s.epoch > s.case.opened + VEST_EPOCHS) implies s.case.closed

  val all_invariants = and {
    a_commitment_open_to_reveal_keeps_its_salt, no_commitment_lapses_unrevealed,
    a_frozen_backer_is_settled_once_the_vote_is_over, a_case_closes_once_its_window_is_over,
  }
}

module court_current { import court(BUG_NO_OWNER = false).* }
/// fix/fraud-cases-have-an-owner (#321) undone.
module court_pre_no_owner { import court(BUG_NO_OWNER = true).* }
