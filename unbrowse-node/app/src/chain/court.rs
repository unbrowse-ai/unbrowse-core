//! Fraud and leak cases and their votes (R6.15, R6.16, R6.31 to R6.34): the court route stakes make.

use super::*;

// ── fraud (R6.15, R6.16, R6.31 to R6.34)

/// The court of this deployment, made by its route stakes.
pub(super) async fn court_of(p: &impl Provider, d: &Deployment) -> Result<Address, String> {
    if let Some(a) = fixed(d.settlement, "court") {
        return Ok(a);
    }
    let a = RouteStakes::new(stakes_of(p, d).await?, p).court().call().await.map_err(|e| e.to_string())?;
    keep_fixed(d.settlement, "court", a);
    Ok(a)
}

/// Two listings and their signatures, as JSON: `{"a": Listing, "sig_a": "0x…", "b": Listing, "sig_b": "0x…"}`, each
/// Listing in the field names `Listings.Listing` has.
#[derive(Clone, serde::Deserialize, Serialize)]
pub struct ProofListings {
    pub a: ProofListing,
    pub sig_a: String,
    pub b: ProofListing,
    pub sig_b: String,
}

#[derive(Clone, serde::Deserialize, Serialize)]
pub struct ProofListing {
    #[serde(rename = "routeId")]
    pub route_id: String,
    pub site: String,
    #[serde(rename = "contentId")]
    pub content_id: String,
    #[serde(rename = "agentId")]
    pub agent_id: String,
    pub version: u64,
    #[serde(default)]
    pub supersedes: String,
    pub terms: String,
}

impl ProofListing {
    fn sol(&self) -> Result<FraudCourt::Listing, String> {
        Ok(FraudCourt::Listing {
            routeId: self.route_id.clone(),
            site: self.site.clone(),
            contentId: self.content_id.clone(),
            agentId: self.agent_id.clone(),
            version: self.version,
            supersedes: self.supersedes.clone(),
            terms: self.terms.parse().map_err(|_| "terms is a 32-byte hex hash".to_string())?,
        })
    }
}

pub(super) fn sig_bytes(s: &str) -> Result<alloy::primitives::Bytes, String> {
    s.parse().map_err(|_| format!("not a signature: {s}"))
}

/// The pair id of a proof: the court's own, from the two listings' digests.
pub(super) async fn pair_of(p: &impl Provider, d: &Deployment, pr: &ProofListings) -> Result<FixedBytes<32>, String> {
    let court = FraudCourt::new(court_of(p, d).await?, p);
    let ls_addr = LeanSettlement::new(d.settlement, p).listings().call().await.map_err(|e| e.to_string())?;
    let digest = |l: FraudCourt::Listing| {
        let ls = ListingsDigest::new(ls_addr, p);
        async move {
            ls.digest(ListingsDigest::Listing {
                routeId: l.routeId,
                site: l.site,
                contentId: l.contentId,
                agentId: l.agentId,
                version: l.version,
                supersedes: l.supersedes,
                terms: l.terms,
            })
            .call()
            .await
            .map_err(|e| e.to_string())
        }
    };
    let da = digest(pr.a.sol()?).await?;
    let db = digest(pr.b.sol()?).await?;
    court.pairOf(da, db).call().await.map_err(|e| e.to_string())
}

/// Commits to a fraud proof (§73.5 item 3): the node reveals it from the next epoch on and follows its case to the end
/// (`cases_pass`), and `fraud_reveal` is there for the owner. The proof is kept before the commitment is sent: a receipt
/// that times out must not leave a commitment nothing can reveal. Answers the pair id.
pub async fn fraud_commit(chain: &Chain, keys: &(dyn KeyStore + Sync), pr: &ProofListings) -> Result<(String, String), String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = as_signer(owner_signer(keys)?).await?;
    let pair = pair_of(&p, &d, pr).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let evidence = court.evidenceOf(sig_bytes(&pr.sig_a)?, sig_bytes(&pr.sig_b)?).call().await.map_err(|e| e.to_string())?;
    let c = court.commitment(pair, me, evidence).call().await.map_err(|e| e.to_string())?;
    let at = RouteStakes::new(stakes_of(&p, &d).await?, &p).epoch().call().await.map_err(|e| e.to_string())?;
    let pr = pr.clone();
    let id = format!("{pair:#x}");
    super::cases::edit_book(|b| {
        b.cases.entry(id).or_insert(super::cases::KeptCase { proof: pr, at, revealed: false });
    })?;
    let tx = send!(court.commit(c), "committing to the fraud proof");
    log("Committed to a fraud proof", "bond", None, &tx, Some("The node reveals it from the next epoch: the first commitment revealed takes the reporter's share".into()));
    Ok((tx, format!("{pair:#x}")))
}

/// Reveals a committed fraud proof: the first reveal convicts the signer and freezes its route's backers for the vote.
pub async fn fraud_reveal(chain: &Chain, keys: &(dyn KeyStore + Sync), pr: &ProofListings) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let pair = pair_of(&p, &d, pr).await?;
    let tx = send!(court.reveal(pr.a.sol()?, sig_bytes(&pr.sig_a)?, pr.b.sol()?, sig_bytes(&pr.sig_b)?), "revealing the fraud proof");
    log("Revealed a fraud proof", "bond", None, &tx, Some("The signer's whole bond is forfeited; its route's backers are frozen while jurors vote".into()));
    // Revealed here or by the owner's own command, the case is followed from now on.
    let at = RouteStakes::new(stakes_of(&p, &d).await?, &p).epoch().call().await.map_err(|e| e.to_string())?;
    let pr = pr.clone();
    super::cases::edit_book(|b| b.cases.entry(format!("{pair:#x}")).or_insert(super::cases::KeptCase { proof: pr, at, revealed: true }).revealed = true)?;
    Ok(tx)
}

/// Freezes, for each proof on a route whose vote still runs, every backer the proof reaches (anyone may): its stake on
/// the route, when one of its checks in the window before the fraud went through the fraudulent entry, whatever its
/// later checks went through (R6.31). Answers how many it froze.
pub async fn register_backers(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str) -> Result<u32, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let st_addr = stakes_of(&p, &d).await?;
    let st = RouteStakes::new(st_addr, &p);
    let r = route_key(route_id)?;
    let now: u64 = st.epoch().call().await.map_err(|e| e.to_string())?;
    let proofs = st.proofsOn(r, FixedBytes::ZERO).call().await.map_err(|e| e.to_string())?.count;
    let stakers = route_stakers(&p, st_addr, d.block, r).await?;
    let mut n = 0;
    for k in 1..=proofs {
        let pr = st.proofOf(r, k).call().await.map_err(|e| e.to_string())?;
        if pr.state != 0 || pr.until <= now {
            continue;
        }
        for &w in &stakers {
            if st.frozenOf(r, k, w).call().await.map_err(|e| e.to_string())?.pending {
                send!(st.register(r, w, k), "freezing a backer");
                n += 1;
            }
        }
    }
    Ok(n)
}

/// Every wallet that ever staked on route `r`, from its `Staked` events.
pub(super) async fn route_stakers(p: &impl Provider, stakes: Address, from: u64, r: FixedBytes<32>) -> Result<Vec<Address>, String> {
    use alloy::sol_types::SolEvent;
    let f = alloy::rpc::types::Filter::new().address(stakes).event_signature(RouteStakes::Staked::SIGNATURE_HASH).topic2(r);
    let mut out = Vec::new();
    for l in logs(p, f, from, None).await? {
        if let Ok(ev) = RouteStakes::Staked::decode_log(&l.inner) {
            if !out.contains(&ev.wallet) {
                out.push(ev.wallet);
            }
        }
    }
    Ok(out)
}

/// Closes a case, in up to two steps (R6.16, R6.34): once its vote is over, the court decides whether the backers are
/// spared, and the node settles every backer its proof froze (their share of the cap is burned and they are marked,
/// unless spared); once no earlier commitment can still be revealed, `claims.vest` after the first reveal, the court
/// pays the reporter's share. Called after both, one call does both. A closed case goes straight to its backers, and a
/// backer that can't be settled stops nobody else, so calling again takes up what is left.
pub async fn fraud_close(chain: &Chain, keys: &(dyn KeyStore + Sync), pair: &str, route_id: &str) -> Result<String, String> {
    let d = chain.deployed()?;
    let pair: FixedBytes<32> = pair.parse().map_err(|_| "a pair id is 0x and 64 hex digits".to_string())?;
    let p = as_signer(owner_signer(keys)?).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let was = court.cases(pair).call().await.map_err(|e| e.to_string())?;
    let tx = if was.closed { String::new() } else { send!(court.close(pair), "closing the fraud case") };
    let case = court.cases(pair).call().await.map_err(|e| e.to_string())?;
    let st_addr = stakes_of(&p, &d).await?;
    let st = RouteStakes::new(st_addr, &p);
    let (settled, failed) = super::cases::settle_backers(&st, d.block, route_key(route_id)?, case.proof).await?;
    if !failed.is_empty() {
        return Err(format!("settled {settled} backers, and these wait for another call: {}", failed.join("; ")));
    }
    log("Closed a fraud case", "bond", None, &tx, None);
    Ok(tx)
}

/// Marks a version of one of this wallet's routes broken (R5.14): an equivocation on it found later spares its backers.
pub async fn mark_broken(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str, version: u64) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let tx = send!(court.markBroken(route_id.to_string(), version), "marking the version broken");
    log("Marked a route version broken", "list", None, &tx, None);
    Ok(tx)
}

// ── leaked credentials (R6.15 (b), R6.36)

/// Whether this deployment's court checks leak proofs with SP1's mock verifier: then a leak is proven by executing the
/// leak program, and its proof bytes are empty.
pub async fn leak_verifier_is_mock(chain: &Chain) -> Result<bool, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let v = FraudCourt::new(court_of(&p, &d).await?, &p).verifier().call().await.map_err(|e| e.to_string())?;
    let code = p.get_code_at(v).await.map_err(|e| e.to_string())?;
    Ok(code == SP1MockVerifier::DEPLOYED_BYTECODE)
}

/// Commits to a leak proof of the body whose SHA-256 is `digest`: reveal it from the next epoch. The commitment names
/// the digest, this wallet and the proof it will reveal (`leakEvidenceOf`), so it says nothing of the body, and nobody
/// without the proof can make one that takes the reporter's share.
pub async fn leak_commit(chain: &Chain, keys: &(dyn KeyStore + Sync), digest: FixedBytes<32>, public_values: &str, proof: &str) -> Result<String, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = as_signer(owner_signer(keys)?).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let values: Bytes = public_values.parse().map_err(|_| "public values are 0x and hex".to_string())?;
    let proof: Bytes = proof.parse().map_err(|_| "a proof is 0x and hex".to_string())?;
    let key = court.leakOf(digest).call().await.map_err(|e| e.to_string())?;
    let evidence = court.leakEvidenceOf(values, proof).call().await.map_err(|e| e.to_string())?;
    let c = court.commitment(key, me, evidence).call().await.map_err(|e| e.to_string())?;
    let tx = send!(court.commit(c), "committing to the leak proof");
    log("Committed to a leak proof", "bond", None, &tx, Some("Reveal it from the next epoch: the first commitment revealed takes the reporter's share".into()));
    Ok(tx)
}

/// Reveals a leak proof: the listing that names the body, its signature, and the leak program's public values and
/// proof. The first reveal forfeits the leaker's bond and takes the entry down.
pub async fn leak_reveal(chain: &Chain, keys: &(dyn KeyStore + Sync), l: &ProofListing, sig: &str, public_values: &str, proof: &str) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let values: Bytes = public_values.parse().map_err(|_| "public values are 0x and hex".to_string())?;
    let proof: Bytes = proof.parse().map_err(|_| "a proof is 0x and hex".to_string())?;
    let tx = send!(court.revealLeak(l.sol()?, sig_bytes(sig)?, values, proof), "revealing the leak proof");
    log("Revealed a leak proof", "bond", None, &tx, Some("The leaker's bond is forfeited and the entry is taken down; the reporter's share is paid when the case closes".into()));
    Ok(tx)
}

/// Closes a leak case once its window is over: the reporter's share goes to the earliest commitment revealed.
pub async fn leak_close(chain: &Chain, keys: &(dyn KeyStore + Sync), digest: FixedBytes<32>) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let key = court.leakOf(digest).call().await.map_err(|e| e.to_string())?;
    let tx = send!(court.close(key), "closing the leak case");
    log("Closed a leak case", "bond", None, &tx, None);
    Ok(tx)
}

/// A leak case as the court keeps it: the epoch it opened in, and whether it is closed. `None` while unproven.
pub async fn leak_case(chain: &Chain, digest: FixedBytes<32>) -> Result<Option<(u64, bool)>, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let key = court.leakOf(digest).call().await.map_err(|e| e.to_string())?;
    let c = court.cases(key).call().await.map_err(|e| e.to_string())?;
    Ok((c.fraudster != Address::ZERO).then_some((c.opened, c.closed)))
}

/// Shows a signed listing under its posted root to `Listings` (anyone may), which credits its body's entry to its
/// contributor if no earlier listing of it is credited (R2.18). A leak proof needs the entry: a leaked body is never
/// paid for, so no claim credits it.
pub async fn show_listing(chain: &Chain, keys: &(dyn KeyStore + Sync), proven: &crate::listing::Proven) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let ls = LeanSettlement::new(d.settlement, &p).listings().call().await.map_err(|e| e.to_string())?;
    Ok(send!(ListingsDigest::new(ls, &p).show(vec![proven.shown()?]), "showing the listing"))
}

/// Where the chain credits `entry`: the contributor, its listing's root's block and its leaf's place in that root. A zero
/// contributor is no credit yet.
pub async fn place_of(chain: &Chain, entry: FixedBytes<32>) -> Result<(Address, u64, u64), String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let ls = LeanSettlement::new(d.settlement, &p).listings().call().await.map_err(|e| e.to_string())?;
    let at = ListingsDigest::new(ls, &p).placeOf(entry).call().await.map_err(|e| e.to_string())?;
    Ok((at.contributor, at.rootBlock, at.leaf.to::<u64>()))
}

/// Moves a body's credit to `proven`, an earlier listing of it (`Listings.correctCredit`, R2.18; anyone may). `None`,
/// with nothing sent, when the chain wouldn't take it: the credit is final, or nothing is left to move.
pub async fn correct_credit(chain: &Chain, keys: &(dyn KeyStore + Sync), proven: &crate::listing::Proven) -> Result<Option<String>, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let ls = LeanSettlement::new(d.settlement, &p).listings().call().await.map_err(|e| e.to_string())?;
    let at = ListingsDigest::new(ls, &p);
    let call = at.correctCredit(proven.shown()?);
    if call.call().await.is_err() {
        return Ok(None);
    }
    Ok(Some(send!(call, "moving a credit to the earlier listing")))
}

/// One proven leak, as the court's `Leaked` event names it, or one skill proven to call a website (`SkillCallsSite`,
/// R6.15 (c)): both take the contributor's entries on the route down (R6.36), so the node takes the body down alike.
#[derive(Clone, Debug)]
#[allow(dead_code)] // the event as the court emits it; the take-down reads only some of it
pub struct LeakEvent {
    pub digest: FixedBytes<32>,
    pub entry: FixedBytes<32>,
    pub domain_hash: FixedBytes<32>,
    pub leaker: Address,
    pub pattern: u32,
    pub by: Address,
    pub block: u64,
    /// A skill proven to call a website, not a leak: no pattern, no domain.
    pub skill: bool,
}

/// The leaks and the skills calling a website proven in blocks `from` to the latest, and the latest block read.
pub async fn leaks_since(chain: &Chain, from: u64) -> Result<(Vec<LeakEvent>, u64), String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    use alloy::sol_types::SolEvent;
    let court = court_of(&p, &d).await?;
    let to = p.get_block_number().await.map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for (a, b) in log_windows(from.max(d.block), to) {
        let f = alloy::rpc::types::Filter::new()
            .address(court)
            .event_signature(vec![FraudCourt::Leaked::SIGNATURE_HASH, FraudCourt::SkillCallsSite::SIGNATURE_HASH])
            .from_block(a)
            .to_block(b);
        // Each answer bounded in bytes and logs (`window_logs`, R11-CHAIN-2).
        for l in window_logs(&url(), &f, a, b).await? {
            let block = l.block_number.unwrap_or(b);
            if let Ok(ev) = FraudCourt::Leaked::decode_log(&l.inner) {
                out.push(LeakEvent {
                    digest: ev.digest,
                    entry: ev.entry,
                    domain_hash: ev.domainHash,
                    leaker: ev.leaker,
                    pattern: ev.pattern,
                    by: ev.by,
                    block,
                    skill: false,
                });
            } else if let Ok(ev) = FraudCourt::SkillCallsSite::decode_log(&l.inner) {
                out.push(LeakEvent {
                    digest: ev.digest,
                    entry: ev.entry,
                    domain_hash: FixedBytes::ZERO,
                    leaker: ev.author,
                    pattern: 0,
                    by: ev.by,
                    block,
                    skill: true,
                });
            }
        }
    }
    Ok((out, to))
}

/// Commits a juror's vote on a case (R6.34), answering the salt to reveal it with. The salt is random and kept before
/// the commitment is sent: a juror commits once, so a salt lost to a receipt that timed out is a vote that can't be
/// revealed. The node reveals it in the vote's last epoch by itself (`cases_pass`).
pub async fn vote_commit(chain: &Chain, keys: &(dyn KeyStore + Sync), pair: &str, accidental: bool) -> Result<(String, String), String> {
    let d = chain.deployed()?;
    let pair: FixedBytes<32> = pair.parse().map_err(|_| "a pair id is 0x and 64 hex digits".to_string())?;
    let me = owner_signer(keys)?.address();
    let p = as_signer(owner_signer(keys)?).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    // A vote already on chain keeps its salt: a second commitment could only revert, and writing over it loses the reveal.
    if !court.voteCommits(pair, me).call().await.map_err(|e| e.to_string())?.is_zero() {
        return Err("this wallet already committed a vote on the case; the node reveals it in the vote's last epoch".into());
    }
    let salt = super::cases::vote_salt()?;
    let c = court.voteCommitment(pair, accidental, salt, me).call().await.map_err(|e| e.to_string())?;
    // The juror's own stake is read on the routes it has counted on throughout (R6.34): every route it holds stake on,
    // in ascending order, as the court takes them.
    let st_addr = stakes_of(&p, &d).await?;
    let st = RouteStakes::new(st_addr, &p);
    let mut routes = Vec::new();
    for r in staked_routes(&p, st_addr, d.block, me).await? {
        if !st.stakeOf(r, me).call().await.map_err(|e| e.to_string())?.staked.is_zero() {
            routes.push(r);
        }
    }
    routes.sort();
    let (id, kept) = (format!("{pair:#x}"), super::cases::KeptVote { accidental, salt: format!("{salt:#x}") });
    super::cases::edit_book(|b| drop(b.votes.insert(id, kept)))?;
    let tx = send!(court.commitVote(pair, c, routes), "committing the vote");
    Ok((tx, format!("{salt:#x}")))
}

pub async fn vote_reveal(chain: &Chain, keys: &(dyn KeyStore + Sync), pair: &str, accidental: bool, salt: &str) -> Result<String, String> {
    let d = chain.deployed()?;
    let pair: FixedBytes<32> = pair.parse().map_err(|_| "a pair id is 0x and 64 hex digits".to_string())?;
    let salt: FixedBytes<32> = salt.parse().map_err(|_| "a salt is 0x and 64 hex digits".to_string())?;
    let p = as_signer(owner_signer(keys)?).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    Ok(send!(court.revealVote(pair, accidental, salt), "revealing the vote"))
}
