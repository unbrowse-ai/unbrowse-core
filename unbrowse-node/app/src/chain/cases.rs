//! What a fraud case still needs after its commit, kept on disk and done by the node itself (R6.16, R6.31, R6.34).
//!
//! The court runs on windows nobody is reminded of: a commitment voids `claims.vest` epochs after it, a juror reveals in
//! one epoch, backers nobody registers before the vote ends are never reached, and held earnings wait for someone to
//! close the case. Each step is open to anyone, so each needs an owner: this node, for the proofs it committed
//! (`KeptCase`), the votes it committed (`KeptVote`) and the stake of its own a proof froze (`settle_own`). What is kept
//! is written before the transaction that needs it is sent, so a receipt that times out loses neither a proof nor a salt.
//! The rules are `case_step` and `vote_step`, pure functions of the epoch and what the court says.

use std::collections::BTreeMap;

use super::court::{court_of, route_stakers, sig_bytes};
use super::*;
use crate::sync::Locked;

/// The court's own windows (`FraudCourt.REVEAL_DELAY`, `VOTE_EPOCHS`, `VEST_EPOCHS`). `chain/conform.rs` holds a live
/// network to the code they are read from.
const REVEAL_DELAY: u64 = 1;
const VOTE_EPOCHS: u64 = 7;
const VEST_EPOCHS: u64 = 14;

/// A vote this node committed, with the salt that reveals it. The salt is secret until the reveal.
#[derive(Clone, Debug, PartialEq, Serialize, serde::Deserialize)]
pub struct KeptVote {
    pub accidental: bool,
    pub salt: String,
}

/// A proof this node committed or revealed: what it reveals with, the epoch it was kept in, and whether its reveal went
/// through.
#[derive(Clone, Serialize, serde::Deserialize)]
pub struct KeptCase {
    pub proof: ProofListings,
    pub at: u64,
    #[serde(default)]
    pub revealed: bool,
}

/// The node's court record, by pair id.
#[derive(Clone, Default, Serialize, serde::Deserialize)]
pub struct CaseBook {
    #[serde(default)]
    pub votes: BTreeMap<String, KeptVote>,
    #[serde(default)]
    pub cases: BTreeMap<String, KeptCase>,
}

fn book_path() -> std::path::PathBuf {
    dir().join("court.json")
}

/// Passes and owner commands both write the book.
static BOOK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The book as it stands. A file that doesn't read is an error, never an empty book: writing over it would lose salts.
fn read_book() -> Result<CaseBook, String> {
    store::read_json_strict(&book_path(), &unbrowse_files::COURT)
}

/// Changes the book, whole or not at all.
pub(super) fn edit_book(change: impl FnOnce(&mut CaseBook)) -> Result<(), String> {
    let _one = BOOK.locked();
    let mut b = read_book()?;
    change(&mut b);
    store::write_json(&book_path(), &unbrowse_files::COURT, &b)
}

/// A salt for a vote commitment: 32 bytes from the system, so nothing public can be searched to read the vote before
/// its reveal (R6.34: the commitment hides it).
pub(super) fn vote_salt() -> Result<FixedBytes<32>, String> {
    let mut s = [0u8; 32];
    getrandom::fill(&mut s).map_err(|e| e.to_string())?;
    Ok(FixedBytes::from(s))
}

/// What the court holds of a case, as far as the steps read it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaseState {
    pub opened: u64,
    pub decided: bool,
    pub closed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CaseStep {
    /// Nothing is due yet.
    Wait,
    /// The commitment stands: reveal it.
    Reveal,
    /// The commitment was never mined, or its window passed with no case: nothing more can be done.
    Void,
    /// The vote runs: freeze the backers it reaches. A backer not reached by its end walks.
    Register,
    /// The vote is over: the court decides the backers, and they are settled.
    Decide,
    /// Decided: settle what is left of the backers until the reporter's share can be paid.
    Settle,
    /// No earlier commitment can still be revealed: pay the reporter's share.
    Pay,
    /// Closed: settle any backer still frozen and forget the case.
    Done,
}

/// The next step of a case kept at epoch `at`. `committed` is the epoch its commitment was mined in, `case` what the
/// court holds. A case another's reveal opened is still ours to reveal into, for the reporter's share of an earlier
/// commitment, and to follow.
pub fn case_step(now: u64, at: u64, revealed: bool, committed: Option<u64>, case: Option<CaseState>) -> CaseStep {
    if !revealed && !case.is_some_and(|c| c.closed) {
        match committed {
            Some(e) if now < e + REVEAL_DELAY => return CaseStep::Wait,
            Some(e) if now <= e + VEST_EPOCHS => return CaseStep::Reveal,
            Some(_) if case.is_none() => return CaseStep::Void,
            // A commitment sent this epoch or the last may still be on its way.
            None if case.is_none() => return if now > at + 1 { CaseStep::Void } else { CaseStep::Wait },
            _ => {}
        }
    }
    let Some(c) = case else { return CaseStep::Wait };
    if c.closed {
        CaseStep::Done
    } else if now < c.opened + VOTE_EPOCHS {
        CaseStep::Register
    } else if !c.decided {
        CaseStep::Decide
    } else if now > c.opened + VEST_EPOCHS {
        CaseStep::Pay
    } else {
        CaseStep::Settle
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VoteStep {
    Wait,
    Reveal,
    /// Its one epoch passed, or the case is decided: a reveal can only revert.
    Gone,
}

/// A vote is revealed in the last epoch of the vote, and in no other (`FraudCourt.revealVote`).
pub fn vote_step(now: u64, case: Option<CaseState>) -> VoteStep {
    let Some(c) = case else { return VoteStep::Wait };
    let last = c.opened + VOTE_EPOCHS - 1;
    if now < last {
        VoteStep::Wait
    } else if now == last && !c.decided {
        VoteStep::Reveal
    } else {
        VoteStep::Gone
    }
}

/// The stakes' epoch, the court's case `pair` and, for `commitment`, the epoch it was committed in, all read with a
/// witness at the final block (`rpc::call_witnessed`): `None` when none stood behind them. A vote or case leaves the
/// book only when the step these give says so too (R7 sweep): the book holds a juror's salt and a reporter's proof,
/// which the one RPC's word must never make the node forget.
async fn witnessed_view(p: &impl Provider, st: Address, court: Address, pair: FixedBytes<32>, commitment: Option<FixedBytes<32>>) -> Result<Option<(u64, Option<CaseState>, Option<u64>)>, String> {
    let Some(now) = crate::rpc::call_witnessed(p, st, &RouteStakes::epochCall {}).await? else { return Ok(None) };
    let Some(c) = crate::rpc::call_witnessed(p, court, &FraudCourt::casesCall { pair }).await? else { return Ok(None) };
    let case = (c.fraudster != Address::ZERO).then_some(CaseState { opened: c.opened, decided: c.decided, closed: c.closed });
    let committed = match commitment {
        Some(k) => match crate::rpc::call_witnessed(p, court, &FraudCourt::commitsCall { c: k }).await? {
            Some(m) => (m.blockNumber != 0).then_some(m.epoch),
            None => return Ok(None),
        },
        None => None,
    };
    Ok(Some((now, case, committed)))
}

/// What the court holds of `pair`, `None` while no reveal has opened it.
async fn case_of(court: &FraudCourt::FraudCourtInstance<&impl Provider>, pair: FixedBytes<32>) -> Result<Option<(CaseState, FixedBytes<32>, u32)>, String> {
    let c = court.cases(pair).call().await.map_err(|e| e.to_string())?;
    Ok((c.fraudster != Address::ZERO).then_some((CaseState { opened: c.opened, decided: c.decided, closed: c.closed }, c.route, c.proof)))
}

/// Settles every backer proof `k` froze on route `r`, whatever becomes of any one of them: a backer that can't be settled
/// now is named and the rest go on, and a later call takes up what is left. Answers how many it settled and who failed.
pub(super) async fn settle_backers<P: Provider + WalletProvider<Wallet = crate::rpc::NodeWallet> + Clone>(st: &RouteStakes::RouteStakesInstance<&P>, from: u64, r: FixedBytes<32>, k: u32) -> Result<(u32, Vec<String>), String> {
    async fn one<P: Provider + WalletProvider<Wallet = crate::rpc::NodeWallet> + Clone>(st: &RouteStakes::RouteStakesInstance<&P>, r: FixedBytes<32>, k: u32, w: Address) -> Result<String, String> {
        Ok(send!(st.unfreeze(r, k, w), "settling a frozen backer"))
    }
    let (mut settled, mut failed) = (0, Vec::new());
    for w in route_stakers(st.provider(), *st.address(), from, r).await? {
        if st.frozenOf(r, k, w).call().await.map_err(|e| e.to_string())?.frozen.is_zero() {
            continue;
        }
        match one(st, r, k, w).await {
            Ok(_) => settled += 1,
            Err(e) => failed.push(format!("{w:#x}: {e}")),
        }
    }
    Ok((settled, failed))
}

/// Closes the case that opened proof `k` on `r` when nobody has: the reveals on the route name it. Stake of this wallet's
/// waits on that close, and anyone may make it.
async fn close_proof<P: Provider + WalletProvider<Wallet = crate::rpc::NodeWallet> + Clone>(court: &FraudCourt::FraudCourtInstance<&P>, from: u64, r: FixedBytes<32>, k: u32) -> Result<(), String> {
    use alloy::sol_types::SolEvent;
    let f = alloy::rpc::types::Filter::new().address(*court.address()).event_signature(FraudCourt::Revealed::SIGNATURE_HASH).topic3(r);
    for l in logs(court.provider(), f, from, None).await? {
        let Ok(ev) = FraudCourt::Revealed::decode_log(&l.inner) else { continue };
        if court.cases(ev.pair).call().await.map_err(|e| e.to_string())?.proof == k {
            send!(court.close(ev.pair), "closing the fraud case");
            return Ok(());
        }
    }
    Err(format!("no case opened proof {k} on the route"))
}

/// This wallet's stake a proof froze, settled once the vote is over: held earnings wait on it, and no reporter may be
/// left to do it. Answers how many proofs it settled.
async fn settle_own(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<u32, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let read = ProviderBuilder::new().connect_http(url());
    let st_addr = stakes_of(&read, &d).await?;
    let st = RouteStakes::new(st_addr, &read);
    let now: u64 = st.epoch().call().await.map_err(|e| e.to_string())?;
    let mut due = Vec::new();
    for r in staked_routes(&read, st_addr, d.block, me).await? {
        let n = st.proofsOn(r, FixedBytes::ZERO).call().await.map_err(|e| e.to_string())?.count;
        for k in 1..=n {
            if st.frozenOf(r, k, me).call().await.map_err(|e| e.to_string())?.frozen.is_zero() {
                continue;
            }
            let pr = st.proofOf(r, k).call().await.map_err(|e| e.to_string())?;
            if pr.state != 0 || pr.until <= now {
                due.push((r, k, pr.state));
            }
        }
    }
    if due.is_empty() {
        return Ok(0);
    }
    let p = as_signer(owner_signer(keys)?).await?;
    let st = RouteStakes::new(st_addr, &p);
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let mut n = 0;
    for (r, k, state) in due {
        if state == 0 {
            close_proof(&court, d.block, r, k).await?;
        }
        send!(st.unfreeze(r, k, me), "settling this wallet's frozen stake");
        n += 1;
    }
    Ok(n)
}

/// One pass over the book and this wallet's frozen stake. A step that fails is said and tried again next pass; it never
/// stops the others.
pub async fn cases_pass(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<(), String> {
    let d = chain.deployed()?;
    if let Err(e) = settle_own(chain, keys).await {
        eprintln!("court: {e}");
    }
    let book = read_book()?;
    if book.votes.is_empty() && book.cases.is_empty() {
        return Ok(());
    }
    let me = owner_signer(keys)?.address();
    let p = as_signer(owner_signer(keys)?).await?;
    let st_addr = stakes_of(&p, &d).await?;
    let st = RouteStakes::new(st_addr, &p);
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let now: u64 = st.epoch().call().await.map_err(|e| e.to_string())?;
    for (id, v) in book.votes {
        let Ok(pair) = id.parse::<FixedBytes<32>>() else { continue };
        let state = case_of(&court, pair).await?.map(|c| c.0);
        match vote_step(now, state) {
            VoteStep::Wait => {}
            // A reveal's receipt is one RPC's word: the vote stays in the book until a witness reads its epoch gone.
            VoteStep::Reveal => match vote_reveal(chain, keys, &id, v.accidental, &v.salt).await {
                Ok(tx) => log("Revealed a juror's vote", "bond", None, &tx, None),
                Err(e) => eprintln!("court: revealing the vote on {id}: {e}"),
            },
            VoteStep::Gone => {
                if witnessed_view(&p, st_addr, *court.address(), pair, None).await?.is_some_and(|(now, case, _)| vote_step(now, case) == VoteStep::Gone) {
                    edit_book(|b| drop(b.votes.remove(&id)))?;
                }
            }
        }
    }
    for (id, c) in book.cases {
        let Ok(pair) = id.parse::<FixedBytes<32>>() else { continue };
        let open = case_of(&court, pair).await?;
        let evidence = court.evidenceOf(sig_bytes(&c.proof.sig_a)?, sig_bytes(&c.proof.sig_b)?).call().await.map_err(|e| e.to_string())?;
        let commitment = court.commitment(pair, me, evidence).call().await.map_err(|e| e.to_string())?;
        let commit = court.commits(commitment).call().await.map_err(|e| e.to_string())?;
        let committed = (commit.blockNumber != 0).then_some(commit.epoch);
        let step = case_step(now, c.at, c.revealed, committed, open.map(|o| o.0));
        let done = match step {
            CaseStep::Wait => Ok(()),
            CaseStep::Reveal => fraud_reveal(chain, keys, &c.proof).await.map(drop),
            CaseStep::Void => {
                let seen = witnessed_view(&p, st_addr, *court.address(), pair, Some(commitment)).await?;
                if seen.is_some_and(|(now, case, committed)| case_step(now, c.at, c.revealed, committed, case) == CaseStep::Void) {
                    log("A fraud proof's commitment lapsed", "bond", None, "", Some("It was never revealed in its window, so its reporter's share is gone".into()));
                    edit_book(|b| drop(b.cases.remove(&id)))
                } else {
                    Ok(())
                }
            }
            CaseStep::Register => match open {
                Some((_, route, _)) => register_backers(chain, keys, &format!("{route:#x}")).await.map(drop),
                None => Ok(()),
            },
            CaseStep::Decide | CaseStep::Pay => match open {
                Some((_, route, _)) => fraud_close(chain, keys, &id, &format!("{route:#x}")).await.map(drop),
                None => Ok(()),
            },
            // `close` between its two steps does nothing and still costs gas, so the backers are settled without it.
            CaseStep::Settle | CaseStep::Done => match open {
                Some((_, route, k)) => match settle_backers(&st, d.block, route, k).await {
                    Ok((_, failed)) if failed.is_empty() => Ok(()),
                    Ok((_, failed)) => Err(failed.join("; ")),
                    Err(e) => Err(e),
                },
                None => Ok(()),
            },
        };
        match done {
            Ok(()) if step == CaseStep::Done => {
                let seen = witnessed_view(&p, st_addr, *court.address(), pair, Some(commitment)).await?;
                if seen.is_some_and(|(now, case, committed)| case_step(now, c.at, c.revealed, committed, case) == CaseStep::Done) {
                    edit_book(|b| drop(b.cases.remove(&id)))?;
                }
            }
            Ok(()) => {}
            Err(e) => eprintln!("court: case {id}: {e}"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPEN: CaseState = CaseState { opened: 100, decided: false, closed: false };

    /// The commitment waits out the reveal delay, stands for `claims.vest` epochs, and after that a case can't be had.
    #[test]
    fn a_commitment_is_revealed_inside_its_window_and_only_there() {
        assert_eq!(case_step(50, 50, false, Some(50), None), CaseStep::Wait, "the epoch it was made in is too early");
        assert_eq!(case_step(51, 50, false, Some(50), None), CaseStep::Reveal);
        assert_eq!(case_step(64, 50, false, Some(50), None), CaseStep::Reveal, "the last epoch it stands");
        assert_eq!(case_step(65, 50, false, Some(50), None), CaseStep::Void);
    }

    /// A commitment whose transaction never landed is given the epoch after it was sent, then let go: revealing without
    /// one would convict and burn the reporter's share.
    #[test]
    fn a_commitment_that_never_landed_is_not_revealed() {
        assert_eq!(case_step(50, 50, false, None, None), CaseStep::Wait);
        assert_eq!(case_step(51, 50, false, None, None), CaseStep::Wait);
        assert_eq!(case_step(52, 50, false, None, None), CaseStep::Void);
    }

    /// Backers are registered through the whole vote, the case is decided after it, its backers settled, and the
    /// reporter paid once no earlier commitment can still be revealed.
    #[test]
    fn a_revealed_case_walks_to_its_end() {
        assert_eq!(case_step(100, 99, true, Some(99), Some(OPEN)), CaseStep::Register);
        assert_eq!(case_step(106, 99, true, Some(99), Some(OPEN)), CaseStep::Register, "the vote's last epoch");
        assert_eq!(case_step(107, 99, true, Some(99), Some(OPEN)), CaseStep::Decide);
        let decided = CaseState { decided: true, ..OPEN };
        assert_eq!(case_step(108, 99, true, Some(99), Some(decided)), CaseStep::Settle);
        assert_eq!(case_step(114, 99, true, Some(99), Some(decided)), CaseStep::Settle, "a later reveal may still name an earlier commitment");
        assert_eq!(case_step(115, 99, true, Some(99), Some(decided)), CaseStep::Pay);
        let closed = CaseState { closed: true, ..decided };
        assert_eq!(case_step(115, 99, true, Some(99), Some(closed)), CaseStep::Done);
    }

    /// Another's reveal opened the case: an earlier commitment of ours can still take the reporter's share, and once ours
    /// can't be revealed the case is still followed to its end, never dropped.
    #[test]
    fn a_case_another_opened_is_revealed_into_and_followed() {
        assert_eq!(case_step(101, 99, false, Some(99), Some(OPEN)), CaseStep::Reveal);
        assert_eq!(case_step(114, 99, false, Some(99), Some(CaseState { decided: true, ..OPEN })), CaseStep::Settle, "past our window");
        let closed = CaseState { decided: true, closed: true, ..OPEN };
        assert_eq!(case_step(104, 99, false, Some(99), Some(closed)), CaseStep::Done, "a closed case takes no reveal");
    }

    /// The whole of a case on a real court, with nobody asking: a commitment is revealed once its delay is over, the case
    /// is decided after the vote, and closed and forgotten once no earlier commitment can be revealed. `cargo test -p
    /// unbrowse-node-app a_committed_proof_walks_to_its_close_by_itself -- --ignored`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn a_committed_proof_walks_to_its_close_by_itself() {
        use crate::listing::{Price, SignedListing, Terms};
        let _one = crate::testchain::one_at_a_time().await;
        crate::testchain::home("court-anvil");
        let _env = crate::testchain::Env::set(&[("UNBROWSE_DEVNET_PORT", crate::testchain::free_port().to_string()), ("UNBROWSE_DEVNET_FORK", "none".into())]);
        let chain = Chain::default();
        let d = chain.start().await.expect("chain").expect("the devnet's contracts");
        let wallet = || {
            let k = unbrowse_core::MemoryStore::default();
            unbrowse_core::load_or_create(&k).unwrap();
            k
        };
        let (fraudster, reporter) = (wallet(), wallet());
        faucet(&chain, &fraudster, 1_000.0).await.unwrap();
        faucet(&chain, &reporter, 1_000.0).await.unwrap();
        list_entry(&chain, &fraudster, "route-f", "www.shop.example", "Search items").await.unwrap();

        // Two bodies signed under one version of one route: the fraud of R6.15 (a).
        let key = owner_signer(&fraudster).unwrap();
        let agent = crate::listing::own_identity(&chain, &fraudster, "test").await.unwrap();
        let signed = |content: String| {
            let l = SignedListing {
                route_id: "route-f".into(),
                site: "www.shop.example".into(),
                content_id: content,
                agent_id: agent.clone(),
                version: 1,
                supersedes: None,
                terms: Terms { description: "Search items".into(), response: None, price: Price::default() },
                sig: String::new(),
            };
            l.signed(&key, &domain(&d)).unwrap()
        };
        let (a, b) = (signed(test_content("route-f")), signed(test_content("another body")));
        let of = |l: &SignedListing| ProofListing {
            route_id: l.route_id.clone(),
            site: l.site.clone(),
            content_id: l.content_id.clone(),
            agent_id: l.agent_id.clone(),
            version: l.version,
            supersedes: String::new(),
            terms: format!("{:#x}", l.terms_hash()),
        };
        let proof = ProofListings { a: of(&a), sig_a: a.sig.clone(), b: of(&b), sig_b: b.sig.clone() };

        let (_, pair) = fraud_commit(&chain, &reporter, &proof).await.unwrap();
        let id: FixedBytes<32> = pair.parse().unwrap();
        let p = ProviderBuilder::new().connect_http(url());
        let court = FraudCourt::new(court_of(&p, &d).await.unwrap(), &p);
        macro_rules! case {
            () => {
                court.cases(id).call().await.unwrap()
            };
        }

        cases_pass(&chain, &reporter).await.unwrap();
        assert_eq!(case!().fraudster, Address::ZERO, "the reveal delay isn't over");
        advance_day(&chain).await.unwrap();
        cases_pass(&chain, &reporter).await.unwrap();
        assert_eq!(case!().fraudster, key.address(), "revealed with nobody asking");
        assert_eq!(case!().reporter, owner_address(&reporter).unwrap(), "under its commitment");

        for _ in 0..7 {
            advance_day(&chain).await.unwrap();
        }
        cases_pass(&chain, &reporter).await.unwrap();
        assert!(case!().decided, "decided once the vote is over");
        assert!(!case!().closed);
        for _ in 0..8 {
            advance_day(&chain).await.unwrap();
        }
        cases_pass(&chain, &reporter).await.unwrap();
        assert!(case!().closed, "the reporter's share paid");
        cases_pass(&chain, &reporter).await.unwrap();
        assert!(read_book().unwrap().cases.is_empty(), "and the case forgotten");
    }

    /// A juror's reveal has one epoch.
    #[test]
    fn a_vote_is_revealed_in_the_votes_last_epoch_alone() {
        assert_eq!(vote_step(105, Some(OPEN)), VoteStep::Wait);
        assert_eq!(vote_step(106, Some(OPEN)), VoteStep::Reveal);
        assert_eq!(vote_step(107, Some(OPEN)), VoteStep::Gone);
        assert_eq!(vote_step(106, Some(CaseState { decided: true, ..OPEN })), VoteStep::Gone);
        assert_eq!(vote_step(106, None), VoteStep::Wait);
    }

    /// The salt hides the vote only if nothing public gives it: two commitments by one wallet on one pair in one second
    /// get salts that have nothing to do with each other.
    #[test]
    fn a_vote_salt_is_not_derived_from_anything_public() {
        let (a, b) = (vote_salt().unwrap(), vote_salt().unwrap());
        assert_ne!(a, b);
        assert_ne!(a, FixedBytes::ZERO);
    }

    /// What was kept reads back whole, so a reveal after a restart has its salt and its proof.
    #[test]
    fn the_book_keeps_a_salt_across_a_restart() {
        let path = store::scratch_home("court-book").join("court.json");
        let vote = KeptVote { accidental: true, salt: "0x01".into() };
        let mut book = CaseBook::default();
        book.votes.insert("0xabc".into(), vote.clone());
        store::write_json(&path, &unbrowse_files::COURT, &book).unwrap();
        let read: CaseBook = store::read_json_strict(&path, &unbrowse_files::COURT).unwrap();
        assert_eq!(read.votes["0xabc"], vote);
    }

    /// A book that doesn't read is an error: treating it as empty and writing would throw every salt away.
    #[test]
    fn a_book_that_does_not_read_is_never_taken_for_an_empty_one() {
        let path = store::scratch_home("court-book-bad").join("court.json");
        std::fs::write(&path, "not json").unwrap();
        assert!(store::read_json_strict::<CaseBook>(&path, &unbrowse_files::COURT).is_err());
    }
}
