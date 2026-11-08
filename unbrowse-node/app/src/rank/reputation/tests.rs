use super::*;

fn wallet(n: u64) -> Address {
    Address::from_word(B256::from(alloy::primitives::U256::from(n)))
}

fn id(n: u64) -> B256 {
    B256::from(alloy::primitives::U256::from(n))
}

/// A chain history built step by step, as a test scripts it.
#[derive(Default)]
struct Script {
    h: History,
    next: u64,
}

const FEE: f64 = 0.01;
/// Payers count from here, contributors below.
const PAYERS: u64 = 10_000;

impl Script {
    fn list(&mut self, entry: u64, contributor: u64, site: &str, what: &str, epoch: u64) -> B256 {
        self.next += 1;
        self.h.entries.push(Listed {
            id: id(entry),
            contributor: wallet(contributor),
            site: site.into(),
            what: what.into(),
            fee: FEE,
            listed_at: (epoch * 1000 + self.next, 0),
            listed_epoch: epoch,
            ended_epoch: None,
        });
        id(entry)
    }

    fn pay(&mut self, payer: u64, entry: B256, epoch: u64) {
        // Each payer signs with an agent key of its own.
        self.h.uses.push(Use { entry, payer: wallet(payer), agent: wallet(payer + 1_000_000), amount: FEE, epoch });
    }

    /// Three strangers' entries on three sites, which payers build their records on.
    fn strangers(&mut self) -> [B256; 3] {
        [self.list(901, 91, "a.example", "list news", 0), self.list(902, 92, "b.example", "list jobs", 0), self.list(903, 93, "c.example", "list films", 0)]
    }

    /// Payers `from..to` each build a record on the strangers' entries in epochs 0 to 2: 21 lines, 3 sites.
    fn honest_payers(&mut self, from: u64, to: u64) {
        let s = self.strangers_or_list();
        for j in from..to {
            for e in 0..3 {
                for k in 0..7 {
                    self.pay(j, s[k % 3], e);
                }
            }
        }
    }

    fn strangers_or_list(&mut self) -> [B256; 3] {
        if self.h.entries.iter().any(|e| e.id == id(901)) {
            [id(901), id(902), id(903)]
        } else {
            self.strangers()
        }
    }

    fn at(&self, epoch: u64) -> Standings {
        standings(&self.h, epoch, &NoProofYet)
    }
}

/// The chain keeps a hash of an entry's site and none of its words, so an entry this node read no listing of has no
/// name here. Two of those on different sites aren't one route: they would compete for one default, and the first
/// listed would stand in for every entry nobody here has read.
#[test]
fn entries_with_no_listing_read_are_never_one_route() {
    let mut t = Script::default();
    let (a, b) = (t.list(1, 1, "", "", 1), t.list(2, 2, "", "", 1));
    let s = standings(&t.h, 5, &NoProofYet);
    assert_eq!(s.routes.len(), 2);
    assert_ne!(s.route_of(a).map(|r| r.entries[0].entry), s.route_of(b).map(|r| r.entries[0].entry));
}

fn default_of(s: &Standings, entry: B256) -> Option<B256> {
    s.route_of(entry).and_then(|r| r.default)
}

#[test]
fn the_default_follows_passed_independent_use() {
    let mut s = Script::default();
    s.honest_payers(PAYERS, PAYERS + 40);
    let x = s.list(1, 1, "shop.example", "search items", 1);
    let y = s.list(2, 2, "shop.example", "Search ITEMS", 2);
    // X is used by forty independent payers in epochs 5 to 10.
    for e in 5..=10 {
        for j in PAYERS..PAYERS + 40 {
            s.pay(j, x, e);
        }
    }
    let early = s.at(5);
    assert_eq!(default_of(&early, x), Some(x), "the earliest listing is the default before any evidence (R5.17)");
    assert!(early.of(x).unwrap().unverified && early.of(y).unwrap().unverified);
    let s11 = s.at(11);
    assert_eq!(default_of(&s11, x), Some(x), "and keeps it while it is used");
    assert_eq!(s11.route_of(x).unwrap().entries[0].entry, x, "and is shown first");
    assert!(!s11.of(x).unwrap().unverified && s11.of(y).unwrap().unverified);
    // X breaks: from epoch 11 the same payers use Y instead.
    for e in 11..=60 {
        for j in PAYERS..PAYERS + 40 {
            s.pay(j, y, e);
        }
    }
    let s13 = s.at(13);
    assert!(!s13.of(y).unwrap().unverified, "Y is past the floor");
    assert_eq!(default_of(&s13, x), Some(x), "the incumbent keeps the default until the test is sure");
    let switched = (12..=60).find(|&e| default_of(&s.at(e), x) == Some(y)).expect("Y takes the default as X's evidence decays and Y's grows");
    println!("Y became the default at epoch {switched}");
    let last = s.at(61);
    assert_eq!(default_of(&last, x), Some(y));
    assert_eq!(last.route_of(x).unwrap().entries[0].entry, y, "the default is shown first");
    assert!(last.of(y).unwrap().pass_rate > last.of(x).unwrap().pass_rate);
}

#[test]
fn a_sybil_ring_paying_itself_does_not_move_the_default() {
    let mut s = Script::default();
    s.honest_payers(PAYERS, PAYERS + 40);
    let x = s.list(1, 1, "shop.example", "search items", 1);
    for e in 5..=60 {
        for j in PAYERS..PAYERS + 40 {
            s.pay(j, x, e);
        }
    }
    let y = s.list(2, 2, "shop.example", "search items", 2);
    let before = s.at(61);
    assert_eq!(default_of(&before, x), Some(x));

    // The challenger's contributor (wallet 2) runs a ring of 300 wallets three ways at once.
    let ring = 50_000u64;
    // a. Wallets it funded, which build records on the ring's own entries on three sites and pay Y.
    let ring_sites = [s.list(801, 2, "r1.example", "list a", 1), s.list(802, 2, "r2.example", "list b", 1), s.list(803, 2, "r3.example", "list c", 1)];
    for j in ring..ring + 100 {
        s.h.links.push(Link::Sent { from: wallet(2), to: wallet(j) });
    }
    // b. Wallets funded through a go-between it funded: two hops.
    s.h.links.push(Link::Sent { from: wallet(2), to: wallet(777) });
    for j in ring + 100..ring + 200 {
        s.h.links.push(Link::Sent { from: wallet(777), to: wallet(j) });
    }
    // c. Wallets that pay each other's entries, and Y, with keys the contributor authorised.
    for j in ring + 200..ring + 300 {
        s.h.links.push(Link::Key { wallet: wallet(2), agent: wallet(j + 1_000_000) });
    }
    for j in ring..ring + 300 {
        for e in 10..13 {
            for k in 0..7 {
                s.pay(j, ring_sites[k % 3], e);
            }
        }
        for e in 14..=60 {
            for _ in 0..5 {
                s.pay(j, y, e);
            }
        }
    }
    // d. And the contributor pays its own entry.
    for e in 14..=60 {
        for _ in 0..100 {
            s.pay(2, y, e);
        }
    }
    let after = s.at(61);
    assert_eq!(default_of(&after, x), Some(x), "the ring doesn't move the default");
    assert_eq!(after.of(y).unwrap().counted_uses, 0, "none of its uses count");
    assert!(after.of(y).unwrap().unverified);
    assert_eq!(after.of(x).unwrap().counted_uses, before.of(x).unwrap().counted_uses, "nor do they touch the default's evidence");
    // Its wallets have no standing to lend elsewhere either: their lines were all on entries of the contributor
    // that reaches them.
    let z = s.list(3, 3, "shop.example", "search items", 61);
    for e in 61..=64 {
        for j in ring..ring + 300 {
            s.pay(j, z, e);
        }
    }
    assert_eq!(s.at(65).of(z).unwrap().counted_uses, 0, "a ring's wallets earn no standing by paying themselves");
}

#[test]
fn paying_a_stranger_never_links_a_payer_to_it() {
    let mut s = Script::default();
    s.honest_payers(PAYERS, PAYERS + 30);
    let x = s.list(1, 1, "shop.example", "search items", 1);
    for e in 5..=6 {
        for j in PAYERS..PAYERS + 30 {
            s.pay(j, x, e);
        }
    }
    assert_eq!(s.at(7).of(x).unwrap().counted_uses, 60, "each payer's line on the entry runs from it to the contributor, never back");
}

#[test]
fn a_payer_with_no_record_counts_for_nothing() {
    let mut s = Script::default();
    let x = s.list(1, 1, "shop.example", "search items", 0);
    // One line an epoch for 19 epochs: under 20 lines in the window, so no record yet.
    for e in 0..19 {
        for j in PAYERS..PAYERS + 50 {
            s.pay(j, x, e);
        }
    }
    let st = s.at(20);
    assert_eq!(st.of(x).unwrap().counted_uses, 0);
    assert_eq!(st.of(x).unwrap().pass_rate, rate(0.0, 0.0));
}

/// A payer with a record has at least 20 paid lines over the last 30 epochs (§5 terms, `refund.min_lines`,
/// `refund.window`), on one site or many and however recently it began: the old site and age counts are retired
/// (spec §70). Lines older than the window stop counting.
#[test]
fn a_record_is_twenty_paid_lines_in_the_last_thirty_epochs() {
    let mut s = Script::default();
    let a = s.list(901, 91, "a.example", "list news", 0);
    let x = s.list(1, 1, "shop.example", "search items", 0);
    // Twenty lines on one site in one epoch: a record from the next epoch on.
    for j in PAYERS..PAYERS + 10 {
        for _ in 0..RECORD_LINES {
            s.pay(j, a, 0);
        }
        s.pay(j, x, 1);
    }
    assert_eq!(s.at(2).of(x).unwrap().counted_uses, 10, "one site and one epoch are enough");
    // Thirty epochs on, those lines are out of the window: a use then counts for nothing.
    let mut late = Script { h: s.h.clone(), next: s.next };
    for j in PAYERS..PAYERS + 10 {
        late.pay(j, x, RECORD_WINDOW + 1);
    }
    assert_eq!(late.at(RECORD_WINDOW + 2).of(x).unwrap().counted_uses, 10, "the late uses add nothing");
    // Nineteen lines in the window are not a record.
    let mut short = Script::default();
    let a = short.list(901, 91, "a.example", "list news", 0);
    let x = short.list(1, 1, "shop.example", "search items", 0);
    for j in PAYERS..PAYERS + 10 {
        for _ in 0..RECORD_LINES - 1 {
            short.pay(j, a, 0);
        }
        short.pay(j, x, 1);
    }
    assert_eq!(short.at(2).of(x).unwrap().counted_uses, 0);
}

/// A payer's spread is the distinct routes and sites it paid for (R5.2): two routes on one site weigh more than
/// one.
#[test]
fn spread_counts_routes_as_well_as_sites() {
    let one = Record { lines: [(0, 20)].into(), spend: 0.2, sites: ["a.example".to_string()].into(), routes: [0].into(), first: Some(0) };
    let two = Record { routes: [0, 1].into(), ..Record { lines: [(0, 20)].into(), spend: 0.2, sites: ["a.example".to_string()].into(), routes: HashSet::new(), first: Some(0) } };
    assert!(one.weight(1) > 0.0);
    assert!(two.weight(1) > one.weight(1), "{} vs {}", two.weight(1), one.weight(1));
}

/// A passed line counts in shared reputation from any payer with a record (R5.3), linked or not; only switch
/// evidence leaves out payers linked to the challenger's contributor (R5.18), so their uses never move the default
/// nor count towards leaving unverified (R3.36).
#[test]
fn a_linked_payer_lifts_the_pass_rate_but_never_the_switch() {
    let mut s = Script::default();
    s.honest_payers(PAYERS, PAYERS + 40);
    let x = s.list(1, 1, "shop.example", "search items", 1);
    let y = s.list(2, 2, "shop.example", "search items", 1);
    // Y's contributor funded every payer, so each is linked to Y, not to X; they use only Y.
    for j in PAYERS..PAYERS + 40 {
        s.h.links.push(Link::Sent { from: wallet(2), to: wallet(j) });
    }
    for e in 5..=20 {
        for j in PAYERS..PAYERS + 40 {
            s.pay(j, y, e);
        }
    }
    let st = s.at(21);
    let sy = st.of(y).unwrap();
    assert!(sy.passes > 0.0 && sy.pass_rate > rate(0.0, 0.0), "linked payers' passes count in shared reputation");
    assert_eq!(sy.counted_uses, 0, "but not as switch evidence");
    assert!(sy.unverified);
    assert_eq!(default_of(&st, x), Some(x), "so Y never takes the default");
}

/// Any live entry may challenge the default (R5.17): with no evidence floor, a challenger with fewer than 30
/// counted uses takes the default as soon as the test is sure, and a new route's default is its earliest listing.
#[test]
fn a_challenger_needs_no_evidence_floor_to_switch() {
    let mut s = Script::default();
    let x = s.list(1, 1, "shop.example", "search items", 1);
    s.list(2, 2, "shop.example", "search items", 1);
    assert_eq!(default_of(&s.at(1), x), Some(x), "the earliest listing, with no evidence at all");
    // Twenty passes of weight one for the challenger, none for the incumbent: under the old floor of 30.
    let (p, f) = (vec![0.0, 20.0], vec![0.0, 0.0]);
    assert!(beats((20.0, 0.0), (0.0, 0.0)) >= SWITCH_CONFIDENCE);
    assert_eq!(next_default(Some(0), &[0, 1], (&p, &f), (&p, &f)), Some(1), "the test alone decides");
    // Switch evidence is the challenger's unlinked evidence only (R5.18): the same passes from linked payers move
    // nothing.
    let none = vec![0.0, 0.0];
    assert_eq!(next_default(Some(0), &[0, 1], (&p, &f), (&none, &f)), Some(0));
}

/// Reputation travels (R5.5) only from domains whose escrow a wallet other than the contributor claimed. Uses on
/// its own domain lift only its entries there; uses on a domain nobody claimed lift none.
#[test]
fn reputation_travels_only_from_domains_another_wallet_claimed() {
    let mut s = Script::default();
    s.honest_payers(PAYERS, PAYERS + 40);
    let claimed = s.list(1, 1, "claimed.example", "list a", 1);
    let own = s.list(2, 1, "own.example", "list b", 1);
    let open = s.list(3, 1, "open.example", "list c", 1);
    for e in 5..=10 {
        for j in PAYERS..PAYERS + 40 {
            s.pay(j, claimed, e);
            s.pay(j, own, e);
            s.pay(j, open, e);
        }
    }
    let prior = rate(0.0, 0.0);
    assert_eq!(s.at(11).contributor_rate(wallet(1), "elsewhere.example"), prior, "no domain claimed: nothing travels");
    s.h.escrow_claimed.insert("claimed.example".into(), wallet(77));
    s.h.escrow_claimed.insert("own.example".into(), wallet(1));
    let st = s.at(11);
    let (p, f) = (st.of(claimed).unwrap().passes, st.of(claimed).unwrap().fails);
    assert_eq!(st.contributor_rate(wallet(1), "elsewhere.example"), rate(p, f), "only the domain another wallet claimed travels");
    let (op, of) = (st.of(own).unwrap().passes, st.of(own).unwrap().fails);
    assert_eq!(st.contributor_rate(wallet(1), "own.example"), rate(p + op, f + of), "its own domain lifts its entries there");
    assert!(st.of(open).unwrap().passes > 0.0, "the unclaimed domain's uses are real, and travel nowhere");
}

#[test]
fn unverified_entries_still_get_explored() {
    let mut s = Script::default();
    s.honest_payers(PAYERS, PAYERS + 40);
    let x = s.list(1, 1, "shop.example", "search items", 1);
    let y = s.list(2, 2, "shop.example", "search items", 2);
    let z = s.list(3, 3, "shop.example", "search items", 2);
    for e in 5..=10 {
        for j in PAYERS..PAYERS + 40 {
            s.pay(j, x, e);
        }
    }
    let st = s.at(11);
    assert_eq!(default_of(&st, x), Some(x));
    let found = || vec![(z, wallet(3)), (y, wallet(2)), (x, wallet(1))];
    let of = |t: &(B256, Address)| Candidate { entry: t.0, contributor: t.1, site: "shop.example".into(), fee: FEE };
    // A fixed sequence of draws, so the test always sees the same picks.
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let (mut firsts, n) = (HashMap::<B256, u32>::new(), 20_000);
    for _ in 0..n {
        let p = order(&st, found(), of, true, (next(), next()), |_| false);
        *firsts.entry(p.order[0].0).or_default() += 1;
        assert_eq!(p.explored.is_some(), p.order[0].0 != x);
        assert_eq!(p.order.len(), 3, "every entry stays a candidate");
    }
    let explored = (firsts.get(&y).copied().unwrap_or(0) + firsts.get(&z).copied().unwrap_or(0)) as f64 / n as f64;
    assert!((explored - EXPLORATION_SHARE).abs() < 0.01, "about 5% of read picks explore: {explored}");
    assert!(firsts.get(&y).copied().unwrap_or(0) > 0 && firsts.get(&z).copied().unwrap_or(0) > 0, "each unverified entry is explored: {firsts:?}");
    // A goal that changes something never explores.
    for _ in 0..2_000 {
        let p = order(&st, found(), of, false, (next(), next()), |_| false);
        assert_eq!(p.order[0].0, x);
        assert!(p.explored.is_none());
    }
    // An entry the chain doesn't show yet is unverified too, and can be explored.
    let fresh = id(77);
    let p = order(&st, vec![(x, wallet(1)), (fresh, wallet(7))], of, true, (0.0, 0.5), |_| false);
    assert_eq!(p.explored, Some(fresh));
}

#[test]
fn with_no_verified_entry_every_pick_follows_the_pass_rate() {
    let mut s = Script::default();
    let y = s.list(2, 2, "shop.example", "search items", 2);
    let z = s.list(3, 3, "shop.example", "search items", 1);
    let w = s.list(4, 4, "shop.example", "search items", 2);
    let st = s.at(3);
    let of = |t: &(B256, Address, f64)| Candidate { entry: t.0, contributor: t.1, site: "shop.example".into(), fee: t.2 };
    let p = order(&st, vec![(y, wallet(2), 0.01), (z, wallet(3), 0.02), (w, wallet(4), 0.005)], of, true, (0.0, 0.0), |_| false);
    assert!(p.explored.is_none(), "nothing to explore away from");
    let firsts: Vec<B256> = p.order.iter().map(|t| t.0).collect();
    assert_eq!(firsts, vec![z, w, y], "the earliest listing is the default (R5.17); then, with equal evidence, the cheaper first");
}

#[test]
fn an_entry_that_failed_here_goes_last_for_two_hours() {
    let st = Standings::default();
    let (a, b) = (id(4242), id(4343));
    let now = 1_000_000u64;
    let mut demotions = Demoted::default();
    demotions.demote(a, now);
    assert!(demotions.demoted(a, now + 3600));
    assert!(!demotions.demoted(a, now + LOCAL_DEMOTION.as_secs()));
    assert!(!demotions.demoted(b, now));
    let of = |t: &B256| Candidate { entry: *t, contributor: wallet(1), site: "shop.example".into(), fee: FEE };
    let p = order(&st, vec![a, b], of, true, (1.0, 0.0), |e| demotions.demoted(e, now));
    assert_eq!(p.order, vec![b, a]);
}

#[test]
fn a_failure_counts_only_from_a_verified_person_once_a_route_a_day() {
    struct Only(Address);
    impl Personhood for Only {
        fn verified(&self, payer: Address) -> bool {
            payer == self.0
        }
    }
    let mut s = Script::default();
    s.honest_payers(PAYERS, PAYERS + 2);
    let x = s.list(1, 1, "shop.example", "search items", 1);
    for _ in 0..5 {
        s.h.failures.push(Failure { entry: x, payer: wallet(PAYERS), epoch: 4 });
        s.h.failures.push(Failure { entry: x, payer: wallet(PAYERS + 1), epoch: 4 });
    }
    assert_eq!(standings(&s.h, 5, &NoProofYet).of(x).unwrap().fails, 0.0, "nobody is verified yet");
    let verified = standings(&s.h, 5, &Only(wallet(PAYERS)));
    let one = Record { lines: [(0, 7), (1, 7), (2, 7)].into(), spend: 0.21, sites: ["a.example", "b.example", "c.example"].map(String::from).into(), routes: [0, 1, 2].into(), first: Some(0) }.weight(4);
    assert!((verified.of(x).unwrap().fails - one).abs() < 1e-12, "one complaint, from the verified person: {}", verified.of(x).unwrap().fails);
    assert!(verified.of(x).unwrap().pass_rate < rate(0.0, 0.0));
}

#[test]
fn a_payer_that_misreports_a_canary_has_no_standing_for_the_penalty() {
    let operator = wallet(5);
    let mut s = Script::default();
    s.h.canary_operator = Some(operator);
    s.honest_payers(PAYERS, PAYERS + 30);
    let x = s.list(1, 1, "shop.example", "search items", 1);
    for e in 5..=6 {
        for j in PAYERS..PAYERS + 30 {
            s.pay(j, x, e);
        }
    }
    let clean = s.at(7).of(x).unwrap().counted_uses;
    assert_eq!(clean, 60);
    let reveal = CanaryReveal { epoch: 4, by: operator, salt: id(9), canaries: vec![Canary { entry: x, payer: wallet(PAYERS), good: false, passed: true }] };
    let mut cheat = s.h.clone();
    cheat.canary_commitments.push(CanaryCommitment { epoch: 4, by: operator, hash: reveal.commitment() });
    cheat.canary_reveals.push(reveal.clone());
    assert_eq!(standings(&cheat, 7, &NoProofYet).of(x).unwrap().counted_uses, 58, "the payer that passed a known-bad answer counts for nothing");
    assert_eq!(standings(&cheat, 4, &NoProofYet).of(x).unwrap().counted_uses, 0, "nothing yet: x's uses come later");
    // Past the penalty, it counts again, once it has a record in the window again.
    let mut later = cheat.clone();
    for k in 0..RECORD_LINES {
        later.uses.push(Use { entry: id(901 + k % 3), payer: wallet(PAYERS), agent: wallet(PAYERS + 1_000_000), amount: FEE, epoch: 4 + CANARY_PENALTY - 1 });
    }
    for e in 4 + CANARY_PENALTY..4 + CANARY_PENALTY + 2 {
        later.uses.push(Use { entry: x, payer: wallet(PAYERS), agent: wallet(PAYERS + 1_000_000), amount: FEE, epoch: e });
    }
    assert_eq!(standings(&later, 4 + CANARY_PENALTY + 2, &NoProofYet).of(x).unwrap().counted_uses, 60);
    // A reveal that doesn't match the first commitment, or comes from anyone but the operator, changes nothing.
    let mut wrong = s.h.clone();
    wrong.canary_commitments.push(CanaryCommitment { epoch: 4, by: operator, hash: id(1) });
    wrong.canary_commitments.push(CanaryCommitment { epoch: 4, by: operator, hash: reveal.commitment() });
    wrong.canary_reveals.push(reveal.clone());
    assert_eq!(standings(&wrong, 7, &NoProofYet).of(x).unwrap().counted_uses, clean);
    let mut stranger = s.h.clone();
    let theirs = CanaryReveal { by: wallet(6), ..reveal.clone() };
    stranger.canary_commitments.push(CanaryCommitment { epoch: 4, by: wallet(6), hash: theirs.commitment() });
    stranger.canary_reveals.push(theirs);
    assert_eq!(standings(&stranger, 7, &NoProofYet).of(x).unwrap().counted_uses, clean);
    // A canary line is the operator's test, never a use of the entry.
    let mut planted = s.h.clone();
    let good = CanaryReveal { epoch: 5, by: operator, salt: id(3), canaries: vec![Canary { entry: x, payer: wallet(PAYERS + 1), good: true, passed: true }] };
    planted.canary_commitments.push(CanaryCommitment { epoch: 5, by: operator, hash: good.commitment() });
    planted.canary_reveals.push(good);
    assert_eq!(standings(&planted, 6, &NoProofYet).of(x).unwrap().counted_uses, 29);
    assert_eq!(standings(&planted, 7, &NoProofYet).of(x).unwrap().counted_uses, 59);
}

#[test]
fn the_switch_test_is_monotone_and_ties_keep_the_incumbent() {
    // More passes for a challenger never lose a switch it had won.
    let mut last = 0.0;
    for p in (0..400).step_by(10) {
        let b = beats((p as f64, 0.0), (5.0, 0.0));
        assert!(b + 1e-12 >= last, "passes {p}: {b} after {last}");
        last = b;
    }
    assert!(last >= SWITCH_CONFIDENCE, "enough passes win: {last}");
    // A better incumbent never makes switching easier.
    let mut last = 1.0;
    for p in (0..400).step_by(10) {
        let b = beats((100.0, 0.0), (p as f64, 0.0));
        assert!(b <= last + 1e-12, "incumbent passes {p}: {b} after {last}");
        last = b;
    }
    assert!(beats((10.0, 0.0), (10.0, 0.0)) < 0.5, "equal evidence never switches");
    // Two entries with the same evidence: the earlier listing keeps the default.
    let mut s = Script::default();
    s.honest_payers(PAYERS, PAYERS + 40);
    let y = s.list(2, 2, "shop.example", "search items", 1);
    let x = s.list(1, 1, "shop.example", "search items", 1);
    for e in 5..=10 {
        for j in PAYERS..PAYERS + 40 {
            s.pay(j, x, e);
            s.pay(j, y, e);
        }
    }
    assert_eq!(default_of(&s.at(11), x), Some(y), "listed first");
}

#[test]
fn a_default_that_stops_being_live_hands_over_to_the_best_left() {
    let mut s = Script::default();
    s.honest_payers(PAYERS, PAYERS + 40);
    let x = s.list(1, 1, "shop.example", "search items", 1);
    let y = s.list(2, 2, "shop.example", "search items", 1);
    for e in 5..=10 {
        for j in PAYERS..PAYERS + 40 {
            s.pay(j, x, e);
            if j < PAYERS + 30 {
                s.pay(j, y, e);
            }
        }
    }
    assert_eq!(default_of(&s.at(11), x), Some(x));
    s.h.entries[3].ended_epoch = Some(12);
    let st = s.at(12);
    assert_eq!(default_of(&st, x), Some(y));
    assert!(!st.of(x).unwrap().live);
    assert_eq!(st.route_of(x).unwrap().entries.last().unwrap().entry, x, "shown, last, as not live");
}

#[test]
fn every_node_reading_the_chain_gets_the_same_standings_whatever_order_the_logs_came_in() {
    let mut s = Script::default();
    s.honest_payers(PAYERS, PAYERS + 40);
    let x = s.list(1, 1, "shop.example", "search items", 1);
    let y = s.list(2, 2, "shop.example", "search items", 2);
    for e in 5..=30 {
        for j in PAYERS..PAYERS + 40 {
            s.pay(j, if e < 12 { x } else { y }, e);
        }
    }
    let one = s.at(31);
    let mut shuffled = s.h.clone();
    shuffled.uses.reverse();
    shuffled.entries.reverse();
    let two = standings(&shuffled, 31, &NoProofYet);
    assert_eq!(one.routes, two.routes);
}
