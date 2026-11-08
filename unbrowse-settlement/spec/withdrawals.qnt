// -*- mode: Bluespec; -*-
/**
 * Withdrawing a listing no claim has put on the chain (R2.16, `share::Withdrawn`, `share::hear_withdrawal`).
 *
 * An entry is one body, and many contributors may list it (R2.4). Before any claim credits the entry on the chain, a
 * contributor takes its listing back with a signed withdrawal heard between nodes; listing again takes a new version.
 * A peer that read the listings decides from what it heard which listings stand, and so whether it still fetches or runs
 * the entry, and whom a fetch pays.
 *
 * Modelled: two contributors listing one body, their withdrawals and relistings, one peer that hears them in any order,
 * reads listings (again) from the network at any time, keeps a copy of the body or not, and restarts. Not modelled: the
 * chain (no claim credits the entry here: once one does, the chain's entry decides), the bound on kept withdrawals.
 */
module withdrawals {
  /// fix/a-withdrawal-is-its-listers (#431) undone: the peer held withdrawals in memory, lost on restart.
  const BUG_WITHDRAWN_IN_MEMORY: bool
  /// fix/a-withdrawal-is-its-listers (#431) undone: a withdrawal took back the whole entry, every contributor's listing.
  const BUG_WITHDRAWAL_TAKES_THE_ENTRY: bool
  /// fix/a-withdrawal-is-its-listers (#431) undone: only a peer keeping the body's copy heard a withdrawal.
  const BUG_ONLY_KEEPERS_HEAR: bool
  /// fix/a-withdrawal-is-its-listers (#431) undone: a route listed again with the same body kept its version.
  const BUG_RELIST_KEEPS_VERSION: bool

  pure val LISTERS = Set("L1", "L2")

  type Listing = { lister: str, version: int }
  type State = {
    // each contributor: its listing's version, and whether it stands (not withdrawn)
    version: str -> int,
    listed: str -> bool,
    // the peer: listings read this run (memory) and kept on disk, and withdrawals, by lister, of the version withdrawn
    read: Set[Listing],
    known: Set[Listing],
    withdrawn: str -> int,
    keepsCopy: bool,
    // what the peer has heard since each contributor's last change (the invariants' premises)
    heardWithdrawal: str -> bool,
    // whether, when it heard, the peer had read the version the withdrawal takes back
    heardCurrent: str -> bool,
    readSince: str -> bool,
  }
  var s: State
  var last: { kind: str, who: str }

  action init = {
    nondet keeps = Set(true, false).oneOf()
    all {
      s' = {
        version: LISTERS.mapBy(_ => 1), listed: LISTERS.mapBy(_ => true),
        read: Set(), known: Set(), withdrawn: LISTERS.mapBy(_ => 0), keepsCopy: keeps,
        heardWithdrawal: LISTERS.mapBy(_ => false), heardCurrent: LISTERS.mapBy(_ => false), readSince: LISTERS.mapBy(_ => false),
      },
      last' = { kind: "init", who: "" },
    }
  }

  /// Whether listing `l` is one its contributor withdrew: no later version was read since (`Withdrawn::covers`). Before
  /// the fix a withdrawal was the entry's, so any withdrawal covered every listing of it.
  def covers(st: State, l: Listing): bool =
    if (BUG_WITHDRAWAL_TAKES_THE_ENTRY) LISTERS.exists(m => st.withdrawn.get(m) >= 1)
    else st.withdrawn.get(l.lister) >= l.version
  /// Whether the peer still uses `m`'s listing: it read it this run, and no withdrawal covers it.
  def stands(m: str): bool = s.read.exists(l => l.lister == m and l.version == s.version.get(m) and not(covers(s, l)))

  /// A contributor withdraws its listing, and signs the notice.
  action withdraw = {
    nondet m = LISTERS.oneOf()
    all {
      s.listed.get(m),
      s' = { ...s, listed: s.listed.set(m, false), heardWithdrawal: s.heardWithdrawal.set(m, false), heardCurrent: s.heardCurrent.set(m, false), readSince: s.readSince.set(m, false) },
      last' = { kind: "withdraw", who: m },
    }
  }

  /// A contributor lists the route again: a new version, even of the same body (`listing::republish`).
  action relist = {
    nondet m = LISTERS.oneOf()
    all {
      not(s.listed.get(m)),
      s' = { ...s, listed: s.listed.set(m, true),
        version: if (BUG_RELIST_KEEPS_VERSION) s.version else s.version.setBy(m, v => v + 1),
        heardWithdrawal: s.heardWithdrawal.set(m, false), heardCurrent: s.heardCurrent.set(m, false), readSince: s.readSince.set(m, false) },
      last' = { kind: "relist", who: m },
    }
  }

  /// The peer reads `m`'s current listing from the network, a copy anyone may still hold. A later version than the
  /// one withdrawn brings it back (`Withdrawn::republished`).
  action read = {
    nondet m = LISTERS.oneOf()
    val l = { lister: m, version: s.version.get(m) }
    val back = if (BUG_WITHDRAWAL_TAKES_THE_ENTRY)
        (if (LISTERS.exists(x => s.withdrawn.get(x) >= 1 and s.withdrawn.get(x) < l.version)) LISTERS.mapBy(_ => 0) else s.withdrawn)
      else if (s.withdrawn.get(m) < l.version) s.withdrawn.set(m, 0) else s.withdrawn
    all {
      s' = { ...s, read: s.read.union(Set(l)), known: s.known.union(Set(l)), withdrawn: back,
        readSince: s.readSince.set(m, true) },
      last' = { kind: "read", who: m },
    }
  }

  /// The peer hears `m`'s signed withdrawal. It takes back the listings, read this run or kept on disk, that `m`'s key
  /// signed (`withdrawn_by`), whether or not it keeps the body. Before the fix: only a peer keeping a copy, and the
  /// version noted was that of the listing read last, whoever's.
  action hear = {
    nondet m = LISTERS.oneOf()
    val seen = s.read.union(s.known)
    val mine = seen.filter(l => l.lister == m)
    val v = mine.fold(0, (a, l) => if (l.version > a) l.version else a)
    val reaches = not(BUG_ONLY_KEEPERS_HEAR) or s.keepsCopy
    all {
      not(s.listed.get(m)), mine.size() > 0,
      s' = { ...s,
        read: s.read.union(mine),
        withdrawn: if (reaches) s.withdrawn.set(m, v) else s.withdrawn,
        heardWithdrawal: s.heardWithdrawal.set(m, true),
        heardCurrent: s.heardCurrent.set(m, v == s.version.get(m)) },
      last' = { kind: "hear", who: m },
    }
  }

  /// The peer restarts: what it read this run is gone; what it keeps on disk stays.
  action restart = all {
    s' = { ...s, read: Set(), readSince: LISTERS.mapBy(_ => false), withdrawn: if (BUG_WITHDRAWN_IN_MEMORY) LISTERS.mapBy(_ => 0) else s.withdrawn },
    last' = { kind: "restart", who: "" },
  }

  action step = any { withdraw, relist, read, hear, restart }

  /// fix/a-withdrawal-is-its-listers (#431): a withdrawal heard holds, across restarts and whether or not the peer kept
  /// a copy: the peer never uses a listing its contributor took back and hasn't listed again, when it had read the
  /// version taken back by the time it heard.
  val a_withdrawal_heard_holds_for_the_version_read =
    LISTERS.forall(m => (s.heardWithdrawal.get(m) and s.heardCurrent.get(m) and not(s.listed.get(m))) implies not(stands(m)))

  /// The same, for any version: a withdrawal heard holds even against a version of the listing the peer reads only after
  /// it. FAILS ON THE CURRENT DESIGN (a finding, see spec/README.md): the withdrawal names the entry and the body, not the
  /// version (`listing::withdrawal_digest`), so a peer keeps it as the version it had read; a later version read after
  /// it, even one its contributor withdrew before the peer heard, reads as the listing put back (`Withdrawn::republished`).
  val a_withdrawal_heard_holds = LISTERS.forall(m => (s.heardWithdrawal.get(m) and not(s.listed.get(m))) implies not(stands(m)))

  /// fix/a-withdrawal-is-its-listers (#431): a withdrawal takes back only its signer's listing, and a listing put back
  /// is heard back: a peer that read a standing listing since its contributor last changed it uses it.
  val a_withdrawal_takes_back_only_its_signers_listing =
    LISTERS.forall(m => (s.listed.get(m) and s.readSince.get(m)) implies stands(m))

  /// Every invariant the current design holds (`a_withdrawal_heard_holds` is left out: it is the finding).
  val all_invariants = a_withdrawal_heard_holds_for_the_version_read and a_withdrawal_takes_back_only_its_signers_listing
}

module withdrawals_current {
  import withdrawals(BUG_WITHDRAWN_IN_MEMORY = false, BUG_WITHDRAWAL_TAKES_THE_ENTRY = false, BUG_ONLY_KEEPERS_HEAR = false, BUG_RELIST_KEEPS_VERSION = false).*
}
module withdrawals_pre_in_memory {
  import withdrawals(BUG_WITHDRAWN_IN_MEMORY = true, BUG_WITHDRAWAL_TAKES_THE_ENTRY = false, BUG_ONLY_KEEPERS_HEAR = false, BUG_RELIST_KEEPS_VERSION = false).*
}
module withdrawals_pre_takes_the_entry {
  import withdrawals(BUG_WITHDRAWN_IN_MEMORY = false, BUG_WITHDRAWAL_TAKES_THE_ENTRY = true, BUG_ONLY_KEEPERS_HEAR = false, BUG_RELIST_KEEPS_VERSION = false).*
}
module withdrawals_pre_only_keepers_hear {
  import withdrawals(BUG_WITHDRAWN_IN_MEMORY = false, BUG_WITHDRAWAL_TAKES_THE_ENTRY = false, BUG_ONLY_KEEPERS_HEAR = true, BUG_RELIST_KEEPS_VERSION = false).*
}
module withdrawals_pre_relist_keeps_version {
  import withdrawals(BUG_WITHDRAWN_IN_MEMORY = false, BUG_WITHDRAWAL_TAKES_THE_ENTRY = false, BUG_ONLY_KEEPERS_HEAR = false, BUG_RELIST_KEEPS_VERSION = true).*
}
