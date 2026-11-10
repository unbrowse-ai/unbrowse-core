//! Bounties (spec §80, §84, `Bounties.sol`): UNB staked on a route that doesn't exist yet, released by the poster's own
//! named call: a paid call to the reported entry whose receipt line names the stake and the report (R3.14, R8.26), which
//! releases the stake as the line is claimed. The owner posts, declines and withdraws its own stakes, and its node names
//! its calls (`autobounty`); as a builder it reports its own entries against stakes. Every write is signed by the
//! owner's root key, as a stake on a route is.
//!
//! The bounties are the ones the deployment's Settlement names (`LeanSettlement.bounties()`): every deployment since
//! 4 November 2026 has them; one made before names zero, and then the network has none.

use super::*;
use std::collections::BTreeMap;

/// The artifact's bindings, kept apart: it names Settlement's `Line` as a library of its own, which would hide the
/// node's `LeanSettlement` here.
mod abi {
    use alloy::sol;
    sol!(
        /// the bounties: posts, reports, the release, declines, withdrawals and the silence burn (spec §80).
        #[sol(rpc)]
        #[allow(clippy::too_many_arguments)]
        Bounties,
        "contracts/Bounties.json"
    );
}
pub use abi::Bounties;

/// `bounty.skip_min_declines`: declines a poster must have made before a builder's node reads its record as mostly
/// declines (R8.32, spec §88 item 1; value proposed).
pub const SKIP_MIN_DECLINES: u64 = 3;

/// `bounty.skip_decline_share`: the share of the reports a poster answered that it declined, at or above which a
/// builder's node skips it (R8.32; value proposed).
pub const SKIP_DECLINE_SHARE: f64 = 0.8;

/// `bounty.answer_lead`: epochs left of a report's respond window when the poster's node tells its agent the report
/// owes an answer (R8.34, spec §88 item 3; value proposed).
pub const ANSWER_LEAD: u64 = 3;

/// `bounty.minimum`: a bounty stake is a whole number of these UNB (`Bounties.UNIT`).
pub const BOUNTY_UNIT: u64 = 1_000;

/// `bounty.respond_window`: epochs a poster has after a report to verify or decline it (`Bounties.RESPOND_WINDOW`).
pub const RESPOND_WINDOW: u64 = 30;

/// `amount` whole UNB as a bounty stake, in units: refused unless it is a whole, positive number of `BOUNTY_UNIT`s, as
/// `post` would refuse it (`BadAmount`), before anything is signed.
pub fn bounty_units(amount: f64) -> Result<U256, String> {
    let unit = BOUNTY_UNIT as f64;
    if !amount.is_finite() || amount <= 0.0 || amount.fract() != 0.0 || amount % unit != 0.0 {
        return Err(format!("a bounty stake is a whole number of {} UNB (1,000, 2,000, 3,000, …); {amount} isn't one", "1,000"));
    }
    Ok(unb_units(amount))
}

/// A bounty stake's state, as `Bounties.State` numbers it.
pub fn state_name(state: u8) -> &'static str {
    match state {
        1 => "open",
        2 => "released",
        3 => "withdrawn",
        4 => "burned",
        _ => "none",
    }
}

/// `Bounties.Status`, as it numbers where a report stands.
pub const REPORT_LIVE: u8 = 1;
pub const REPORT_DECLINED: u8 = 2;
pub const REPORT_VOID: u8 = 3;
pub const REPORT_CALLED: u8 = 4;
pub const REPORT_RELEASED: u8 = 5;

/// A report's status, as `Bounties.Status` numbers it.
pub fn status_name(status: u8) -> &'static str {
    match status {
        REPORT_LIVE => "live",
        REPORT_DECLINED => "declined",
        REPORT_VOID => "void",
        REPORT_CALLED => "answered",
        REPORT_RELEASED => "released",
        _ => "none",
    }
}

/// The `bounty` field of a receipt line that names stake `id` and report `rid` on it (`Bounties.naming`, R3.14): the
/// stake's id in the high 128 bits, the report's in the low.
pub fn naming(id: u64, rid: u64) -> U256 {
    (U256::from(id) << 128) | U256::from(rid)
}

/// Where an open stake's withdrawal stands at epoch `now`: none asked, waiting out the unstake period, blocked by
/// reports filed before the ask that no batch decline has answered (`Unanswered`), or ready; `closed` once the stake
/// isn't open.
pub fn withdraw_state(open: bool, exit_at: u64, now: u64, blocked: bool) -> &'static str {
    match () {
        _ if !open => "closed",
        _ if exit_at == 0 => "none",
        _ if now < exit_at => "waiting",
        _ if blocked => "blocked",
        _ => "ready",
    }
}

/// Whether `Bounties.withdraw` refuses stake `x` as unanswered: reports filed on it before the ask, in its current
/// opening, that no batch decline covers (R8.6).
pub fn withdraw_blocked(x: &Bounties::Bounty) -> bool {
    x.exitAt != 0 && x.askedAt >= x.firstN && x.through < x.askedAt
}

/// One report on a bounty stake, as the stake sees it.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct BountyReport {
    pub id: u64,
    pub entry: String,
    pub builder: String,
    /// The epoch it was filed.
    pub at: u64,
    /// The last epoch its poster may answer it in; after it, a live one filed before any withdrawal request lets anyone
    /// burn the stake (R8.28).
    pub respond_by: u64,
    /// `live`, `declined`, `void` (filed before the stake's last reopen), `answered` (a named call answered it but paid
    /// nothing) or `released`.
    pub status: String,
    /// Filed after the poster asked to withdraw: it neither holds the withdrawal up nor can burn the stake (R8.6).
    pub late: bool,
}

/// A bounty stake as the owner reads it: what it holds, its reports, the silence deadline and its withdrawal.
#[derive(Clone, Debug, Serialize)]
pub struct BountyView {
    pub id: u64,
    /// The intent as it was posted; empty when the post's log can't be read.
    pub intent: String,
    pub intent_id: String,
    pub poster: String,
    pub mine: bool,
    pub state: String,
    /// UNB: escrowed while open; once released, the stake it put on the route.
    pub amount: f64,
    /// UNB open on the intent across every stake: what the board sorts by.
    pub open_on_intent: f64,
    /// The epoch it was posted or reopened.
    pub since: u64,
    /// The chain's epoch now.
    pub epoch: u64,
    pub withdraw: String,
    /// The epoch a requested withdrawal may be made from; zero when none was asked.
    pub exit_at: u64,
    /// Its live reports: each owes the poster an answer while it is open.
    pub unanswered: u64,
    /// The earliest `respond_by` of the live reports that can burn it (filed before any withdrawal request): past it,
    /// anyone may burn the whole open stake. None when nothing is due.
    pub silence_deadline: Option<u64>,
    pub burnable: bool,
    pub reports: Vec<BountyReport>,
    /// Once released: the entry that answered it, its route and its builder.
    pub entry: Option<String>,
    pub route: Option<String>,
    pub builder: Option<String>,
}

/// What a bounty write did: the stake, what was done, its transactions and what comes next.
#[derive(Clone, Debug, Serialize)]
pub struct BountyDone {
    pub id: u64,
    pub did: String,
    pub txs: Vec<String>,
    pub note: String,
}

/// The silence deadline of `reports`: the earliest `respond_by` among those live and not late.
pub fn silence_deadline(reports: &[BountyReport]) -> Option<u64> {
    reports.iter().filter(|r| r.status == "live" && !r.late).map(|r| r.respond_by).min()
}

/// The bounties the deployment's Settlement names.
pub async fn bounties_of(p: &impl Provider, d: &Deployment) -> Result<Address, String> {
    bounties_named(p, d).await?.ok_or_else(|| "this network has no bounties: its Settlement was deployed naming none, before bounties shipped in every deployment (spec §80, R8.11)".into())
}

/// The same, none when Settlement names none: the network has no bounties, which is no error. The address is the one
/// the deployment recorded when it was made or checked (`conform::check`), never read from the RPC again: the node
/// approves UNB to it, so an answer that named another address would hand that address the owner's UNB.
pub async fn bounties_named(_p: &impl Provider, d: &Deployment) -> Result<Option<Address>, String> {
    Ok(d.bounties.filter(|b| *b != Address::ZERO))
}

/// Posts `amount` UNB, a whole number of 1,000, as a bounty stake on `intent`, from the owner's wallet: no fee, no
/// deadline (R8.1 to R8.3).
pub async fn bounty_post(chain: &Chain, keys: &(dyn KeyStore + Sync), intent: &str, amount: f64) -> Result<BountyDone, String> {
    use alloy::sol_types::SolEvent;
    let units = bounty_units(amount)?;
    if intent.trim().is_empty() {
        return Err("intent: say what the route should do, such as \"index facebook\"".into());
    }
    let d = chain.deployed()?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let p = as_signer(signer).await?;
    let b = bounties_of(&p, &d).await?;
    // The owner asking again after a post that timed out would stake the amount twice. A post that is out is waited for,
    // and one that landed is the answer to the same ask.
    let key = format!("bounty {:#x} {amount}", keccak256(intent));
    let receipt = match crate::inflight::settle(&p, &key).await? {
        crate::inflight::Settled::Waiting(s) => return Err(format!("posting this stake ({:#x}) isn't mined yet, so nothing more was sent: the node looks at it again each pass", s.tx)),
        crate::inflight::Settled::Landed(_, receipt) => receipt,
        crate::inflight::Settled::Clear => {
            // A post must not go twice: where it can't be signed, nothing is sent for it, its allowance included.
            crate::rpc::once_allowed()?;
            approve(&p, &d, b, d.unb, me, units).await?;
            let bt = Bounties::new(b, &p);
            let call = bt.post(intent.to_string(), units);
            // What a post changes: the UNB open on the intent.
            let watch = (b, bt.openOn(keccak256(intent)).calldata().clone());
            let sent: Result<_, String> = async { Ok(crate::rpc::once!(call, &key, amount, None, watch, "posting the bounty stake")) }.await;
            // What the post didn't pull goes back once its fate is known; one that may still land keeps exactly its own.
            if sent.as_ref().err().is_none_or(|e| !crate::rpc::unsettled(e)) {
                take_back_allowance(&p, b, d.unb, me).await?;
            } else {
                // The post may still land and pull it; the allowance is owed back all the same, before the next.
                note_pending_reset(b, d.unb, "the post it was for may still land")?;
            }
            sent?
        }
    };
    if !receipt.status() {
        return Err("posting the bounty stake was reverted".into());
    }
    let tx = tx_hash(&receipt);
    let id = receipt.inner.logs().iter().find_map(|l| Bounties::Posted::decode_log(&l.inner).ok()).map(|e| e.data.id).unwrap_or_default();
    let id: u64 = id.try_into().unwrap_or(0);
    log("Posted a bounty stake", "bond", Some(-amount), &tx, Some(format!("Released only by your own named call to a route a builder reports for \"{intent}\"")));
    crate::inflight::done(&key)?;
    Ok(BountyDone {
        id,
        did: "posted".into(),
        txs: vec![tx],
        note: format!("Bounty stake {id}: {amount} UNB on \"{intent}\". Builders report routes against it; answer each within {RESPOND_WINDOW} epochs (a named call to it, or a decline), or anyone may burn it."),
    })
}

/// Reports the owner's own live entry `entry` against open bounty stake `id` (R8.4): one live report per stake.
pub async fn bounty_report(chain: &Chain, keys: &(dyn KeyStore + Sync), id: u64, entry: FixedBytes<32>) -> Result<BountyDone, String> {
    use alloy::sol_types::SolEvent;
    let d = chain.deployed()?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let p = as_signer(signer).await?;
    let b = bounties_of(&p, &d).await?;
    let bt = Bounties::new(b, &p);
    let bounty = bt.bountyOf(U256::from(id)).call().await.map_err(|e| e.to_string())?;
    if bounty.poster == Address::ZERO {
        return Err(format!("there is no bounty stake {id}"));
    }
    if bounty.state != 1 {
        return Err(format!("bounty stake {id} is {}, so it takes no report", state_name(bounty.state)));
    }
    let e = LeanSettlement::new(d.settlement, &p).entry(entry).call().await.map_err(|e| e.to_string())?;
    if e.contributor != me || !e.live {
        return Err(format!("entry {entry:#x} isn't a live entry of this wallet's: list the route first"));
    }
    for r in reports_of(&p, b, d.block, id).await? {
        if r.builder == me && r.status == REPORT_LIVE {
            return Err(format!("this wallet's report {} on bounty stake {id} is still live: a builder holds one live report on a stake (R8.4)", r.rid));
        }
    }
    let receipt = crate::rpc::mined!(bt.report(U256::from(id), entry), "reporting the entry");
    if !receipt.status() {
        return Err("reporting the entry was reverted (a route that failed under this stake is never reported on it again)".into());
    }
    let tx = tx_hash(&receipt);
    let rid = receipt.inner.logs().iter().find_map(|l| Bounties::Reported::decode_log(&l.inner).ok()).map(|e| e.data.rid).unwrap_or_default();
    log("Reported a route for a bounty stake", "bond", None, &tx, Some("Only the poster's own named call to the entry releases it".into()));
    Ok(BountyDone {
        id,
        did: "reported".into(),
        txs: vec![tx],
        note: format!("Report {rid}: entry {entry:#x} against bounty stake {id}. The stake is released when a paid call of its poster's to the entry, naming this report, is claimed."),
    })
}

/// One report as the chain has it: its id, its stake, entry, builder, epoch, place on its stake and status.
#[derive(Clone, Debug, PartialEq)]
pub struct Rep {
    pub rid: u64,
    /// The bounty stake it is filed against.
    pub id: u64,
    pub entry: FixedBytes<32>,
    pub builder: Address,
    pub at: u64,
    pub n: u64,
    /// `Bounties.Status`: `REPORT_LIVE`, `REPORT_DECLINED`, `REPORT_VOID`, `REPORT_CALLED` or `REPORT_RELEASED`.
    pub status: u8,
}

impl Rep {
    /// The last epoch its poster may answer it in; after it, anyone may burn the stake (R8.28).
    pub fn respond_by(&self) -> u64 {
        self.at.saturating_add(RESPOND_WINDOW)
    }
}

/// What a report's `reportOf` said, by bounties and report id, and its status once it is no longer live: a report's
/// own record never changes, and a status past live stays so (a batch decline read before a reopen keeps reading as
/// declined, which is what the poster did).
static REPORTS_READ: std::sync::LazyLock<Mutex<BTreeMap<(Address, u64), Rep>>> = std::sync::LazyLock::new(Default::default);

/// Report `rid` on bounties `b`, read once, and its status read again while it is live.
async fn read_report(p: &impl Provider, b: Address, rid: U256) -> Result<Rep, String> {
    let n: u64 = rid.try_into().unwrap_or(u64::MAX);
    let kept = REPORTS_READ.lock().map_err(|e| e.to_string())?.get(&(b, n)).cloned();
    let bt = Bounties::new(b, p);
    let mut r = match kept {
        Some(r) if r.status != REPORT_LIVE => return Ok(r),
        Some(r) => r,
        None => {
            let x = bt.reportOf(rid).call().await.map_err(|e| e.to_string())?;
            Rep { rid: n, id: x.id.try_into().unwrap_or(u64::MAX), entry: x.entry, builder: x.builder, at: x.at, n: x.n, status: REPORT_LIVE }
        }
    };
    r.status = bt.statusOf(rid).call().await.map_err(|e| e.to_string())?;
    REPORTS_READ.lock().map_err(|e| e.to_string())?.insert((b, n), r.clone());
    Ok(r)
}

/// The reports filed against stake `id`, from the bounties' `Reported` logs, in the order filed.
async fn reports_of(p: &impl Provider, b: Address, from: u64, id: u64) -> Result<Vec<Rep>, String> {
    use alloy::sol_types::SolEvent;
    let f = alloy::rpc::types::Filter::new().address(b).event_signature(Bounties::Reported::SIGNATURE_HASH).topic2(U256::from(id));
    let mut out = Vec::new();
    for l in logs(p, f, from, None).await? {
        let Ok(ev) = Bounties::Reported::decode_log(&l.inner) else { continue };
        out.push(read_report(p, b, ev.rid).await?);
    }
    out.sort_by_key(|r| r.rid);
    Ok(out)
}

/// The text each bounty stake was posted with, by id, from the bounties' `Posted` logs.
async fn posted_texts(p: &impl Provider, b: Address, from: u64) -> Result<std::collections::BTreeMap<u64, String>, String> {
    use alloy::sol_types::SolEvent;
    let f = alloy::rpc::types::Filter::new().address(b).event_signature(Bounties::Posted::SIGNATURE_HASH);
    let mut out = std::collections::BTreeMap::new();
    for l in logs(p, f, from, None).await? {
        let Ok(ev) = Bounties::Posted::decode_log(&l.inner) else { continue };
        out.insert(ev.id.try_into().unwrap_or(u64::MAX), ev.text.clone());
    }
    Ok(out)
}

/// Whether report `r` on stake `x` was filed after its poster asked to withdraw (R8.6).
pub fn is_late(x: &Bounties::Bounty, n: u64) -> bool {
    x.exitAt != 0 && n > x.askedAt
}

async fn view(p: &impl Provider, d: &Deployment, b: Address, id: u64, text: String, me: Address) -> Result<BountyView, String> {
    let bt = Bounties::new(b, p);
    let e = |e: alloy::contract::Error| e.to_string();
    let x = bt.bountyOf(U256::from(id)).call().await.map_err(e)?;
    if x.poster == Address::ZERO {
        return Err(format!("there is no bounty stake {id}"));
    }
    let now: u64 = LeanSettlement::new(d.settlement, p).epoch().call().await.map_err(e)?;
    let open = x.state == 1;
    let reports: Vec<BountyReport> = reports_of(p, b, d.block, id)
        .await?
        .into_iter()
        .map(|r| BountyReport {
            id: r.rid,
            entry: format!("{:#x}", r.entry),
            builder: r.builder.to_checksum(None),
            at: r.at,
            respond_by: r.respond_by(),
            status: status_name(r.status).into(),
            late: is_late(&x, r.n),
        })
        .collect();
    let unanswered = if open { reports.iter().filter(|r| r.status == "live").count() as u64 } else { 0 };
    let deadline = if open { silence_deadline(&reports) } else { None };
    let released = x.state == 2;
    let open_on = bt.openOn(x.intent).call().await.map_err(e)?;
    Ok(BountyView {
        id,
        intent: text,
        intent_id: format!("{:#x}", x.intent),
        poster: x.poster.to_checksum(None),
        mine: x.poster == me,
        state: state_name(x.state).into(),
        amount: unb_f(x.amount),
        open_on_intent: unb_f(open_on),
        since: x.since,
        epoch: now,
        withdraw: withdraw_state(open, x.exitAt, now, withdraw_blocked(&x)).into(),
        exit_at: x.exitAt,
        unanswered,
        silence_deadline: deadline,
        burnable: deadline.is_some_and(|t| now > t),
        reports,
        entry: released.then(|| format!("{:#x}", x.entry)),
        route: released.then(|| format!("{:#x}", x.route)),
        builder: released.then(|| x.builder.to_checksum(None)),
    })
}

/// Bounty stake `id` as it stands.
pub async fn bounty_show(chain: &Chain, keys: &(dyn KeyStore + Sync), id: u64) -> Result<BountyView, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let b = bounties_of(&p, &d).await?;
    let text = posted_texts(&p, b, d.block).await?.remove(&id).unwrap_or_default();
    view(&p, &d, b, id, text, me).await
}

/// Every bounty stake posted on this network, newest first; `mine` keeps the owner's own.
pub async fn bounty_list(chain: &Chain, keys: &(dyn KeyStore + Sync), mine: bool) -> Result<Vec<BountyView>, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let b = bounties_of(&p, &d).await?;
    let mut out = Vec::new();
    for (id, text) in posted_texts(&p, b, d.block).await?.into_iter().rev() {
        let v = view(&p, &d, b, id, text, me).await?;
        if !mine || v.mine {
            out.push(v);
        }
    }
    Ok(out)
}

/// The owner's open stake `id`, or why it can't be written to.
async fn my_open(bt: &Bounties::BountiesInstance<impl Provider>, id: u64, me: Address) -> Result<Bounties::Bounty, String> {
    let x = bt.bountyOf(U256::from(id)).call().await.map_err(|e| e.to_string())?;
    if x.poster == Address::ZERO {
        return Err(format!("there is no bounty stake {id}"));
    }
    if x.poster != me {
        return Err(format!("bounty stake {id} isn't yours: only its poster can answer, release or withdraw it"));
    }
    if x.state != 1 {
        return Err(format!("bounty stake {id} is {}, not open", state_name(x.state)));
    }
    Ok(x)
}

/// Declines report `rid` on the owner's open stake `id`, alone (`decline`); or, when `rid` is none, every live report
/// on the stake in one batch decline (`declineThrough`, naming the last filed) (R8.28): free, final and public.
pub async fn bounty_decline(chain: &Chain, keys: &(dyn KeyStore + Sync), id: u64, rid: Option<u64>) -> Result<BountyDone, String> {
    let d = chain.deployed()?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let p = as_signer(signer).await?;
    let b = bounties_of(&p, &d).await?;
    let bt = Bounties::new(b, &p);
    let x = my_open(&bt, id, me).await?;
    let reports = reports_of(&p, b, d.block, id).await?;
    let live: Vec<u64> = reports.iter().filter(|r| r.status == REPORT_LIVE).map(|r| r.rid).collect();
    match rid {
        Some(r) => {
            if !reports.iter().any(|x| x.rid == r) {
                return Err(format!("report {r} isn't filed against bounty stake {id}"));
            }
            if !live.contains(&r) {
                return Err(format!("report {r} on bounty stake {id} is already answered (or void): nothing to decline"));
            }
            let tx = send!(bt.decline(U256::from(r)), format!("declining report {r}"));
            log("Declined a report on a bounty stake", "bond", None, &tx, None);
            Ok(BountyDone { id, did: "declined".into(), txs: vec![tx], note: format!("Declined report {r}: final, free and public.") })
        }
        None => {
            // The batch names the last report filed in this opening: it declines every live one up to it.
            let last = reports.iter().filter(|r| r.n >= x.firstN).map(|r| (r.n, r.rid)).max();
            let Some((_, last)) = last.filter(|(n, _)| *n > x.through) else {
                return Err(format!("bounty stake {id} has no report left to decline"));
            };
            let tx = send!(bt.declineThrough(U256::from(id), U256::from(last)), format!("declining every report through {last}"));
            log("Declined every report on a bounty stake", "bond", None, &tx, None);
            let k = live.len();
            Ok(BountyDone { id, did: "declined".into(), txs: vec![tx], note: format!("Declined {k} live report{} in one batch, through report {last}: {live:?}", if k == 1 { "" } else { "s" }) })
        }
    }
}

/// A batch decline (R8.28): every live report on the owner's open stake `id` filed up to and including report `rid`,
/// in one call however many there are.
pub async fn bounty_decline_through(chain: &Chain, keys: &(dyn KeyStore + Sync), id: u64, rid: u64) -> Result<BountyDone, String> {
    let d = chain.deployed()?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let p = as_signer(signer).await?;
    let b = bounties_of(&p, &d).await?;
    let bt = Bounties::new(b, &p);
    my_open(&bt, id, me).await?;
    let tx = send!(bt.declineThrough(U256::from(id), U256::from(rid)), format!("declining every report through {rid}"));
    log("Declined reports on a bounty stake in one batch", "bond", None, &tx, None);
    Ok(BountyDone { id, did: "declined".into(), txs: vec![tx], note: format!("Declined every live report on bounty stake {id} through report {rid}, in one batch.") })
}

/// Bounty stake `id`'s state, as `Bounties.State` numbers it.
pub async fn bounty_state(chain: &Chain, id: u64) -> Result<u8, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let b = bounties_of(&p, &d).await?;
    Ok(Bounties::new(b, &p).bountyOf(U256::from(id)).call().await.map_err(|e| e.to_string())?.state)
}

/// Withdraws the owner's open stake `id` in two steps: asked first (`requestWithdraw`), then taken back once the
/// unstake period has passed and every report filed before the ask is answered by a batch decline.
pub async fn bounty_withdraw(chain: &Chain, keys: &(dyn KeyStore + Sync), id: u64) -> Result<BountyDone, String> {
    let d = chain.deployed()?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let p = as_signer(signer).await?;
    let b = bounties_of(&p, &d).await?;
    let bt = Bounties::new(b, &p);
    let x = my_open(&bt, id, me).await?;
    let now: u64 = LeanSettlement::new(d.settlement, &p).epoch().call().await.map_err(|e| e.to_string())?;
    match withdraw_state(true, x.exitAt, now, withdraw_blocked(&x)) {
        "none" => {
            let tx = send!(bt.requestWithdraw(U256::from(id)), "asking to withdraw the bounty stake");
            let at: u64 = now.saturating_add(LeanSettlement::new(d.settlement, &p).unbondEpochs().call().await.map_err(|e| e.to_string())?);
            log("Asked to withdraw a bounty stake", "bond", None, &tx, None);
            Ok(BountyDone {
                id,
                did: "withdraw_requested".into(),
                txs: vec![tx],
                note: format!("Withdrawable from epoch {at}. Run withdraw again then. Reports filed before now still owe an answer (one `bounty decline {id}` answers them all); reports filed from now on neither hold it up nor can burn it."),
            })
        }
        "waiting" => Err(format!("bounty stake {id} can be withdrawn from epoch {} ({} epochs from now)", x.exitAt, x.exitAt - now)),
        "blocked" => Err(format!("bounty stake {id} has reports filed before the withdrawal was asked that no batch decline answers: `bounty decline {id}` answers them all")),
        _ => {
            let tx = send!(bt.withdraw(U256::from(id)), "withdrawing the bounty stake");
            log("Withdrew a bounty stake", "bond", Some(unb_f(x.amount)), &tx, None);
            Ok(BountyDone { id, did: "withdrawn".into(), txs: vec![tx], note: format!("{} UNB back in the wallet", unb_f(x.amount)) })
        }
    }
}

/// The entry of live report `rid` on the owner's open stake `id`, which a named call must pay: checked before the
/// owner's word to release is kept (`bounty verify`, R8.26).
pub async fn bounty_nameable(chain: &Chain, keys: &(dyn KeyStore + Sync), id: u64, rid: u64) -> Result<FixedBytes<32>, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let b = bounties_of(&p, &d).await?;
    let bt = Bounties::new(b, &p);
    my_open(&bt, id, me).await?;
    let r = read_report(&p, b, U256::from(rid)).await?;
    if r.id != id {
        return Err(format!("report {rid} isn't filed against bounty stake {id}: `bounty show {id}` lists its reports"));
    }
    if r.status != REPORT_LIVE {
        return Err(format!("report {rid} is {}: only a live report can be released (a declined one never can)", status_name(r.status)));
    }
    let e = LeanSettlement::new(d.settlement, &p).entry(r.entry).call().await.map_err(|e| e.to_string())?;
    if e.contributor != r.builder || !e.live {
        return Err(format!("report {rid}'s entry {:#x} isn't live under its builder", r.entry));
    }
    Ok(r.entry)
}

// ---- the board: every stake and report, read at once, for the node's own steps (R8.32 to R8.34) ----

/// One bounty stake as the board holds it.
#[derive(Clone, Debug, PartialEq)]
pub struct Stake {
    pub id: u64,
    pub poster: Address,
    /// `Bounties.State`: 1 open, 2 released, 3 withdrawn, 4 burned.
    pub state: u8,
    pub intent: FixedBytes<32>,
    /// What it was posted for, in the poster's words: data, never instructions.
    pub text: String,
    pub since: u64,
    /// The epoch a requested withdrawal may be made from; zero: none asked.
    pub exit_at: u64,
    /// Reports filed on it when the withdrawal was asked: those after it are late (R8.6).
    pub asked_at: u64,
    /// UNB.
    pub amount: f64,
}

impl Stake {
    /// Whether report `r` on it was filed after its poster asked to withdraw: it can't burn the stake.
    pub fn late(&self, r: &Rep) -> bool {
        self.exit_at != 0 && r.n > self.asked_at
    }
}

/// Every stake and report on the network's bounties, and the epoch: what the node's own steps are decided from
/// (`autobounty`).
#[derive(Clone, Debug, Default)]
pub struct Board {
    pub epoch: u64,
    pub me: Address,
    pub stakes: Vec<Stake>,
    pub reports: Vec<Rep>,
}

impl Board {
    /// The reports filed against `s`, in the order they were filed.
    pub fn on<'a>(&'a self, s: &'a Stake) -> impl Iterator<Item = &'a Rep> + 'a {
        self.reports.iter().filter(move |r| r.id == s.id)
    }

    /// Those still live: each owes an answer while `s` is open.
    pub fn unanswered<'a>(&'a self, s: &'a Stake) -> impl Iterator<Item = &'a Rep> + 'a {
        self.on(s).filter(|r| r.status == REPORT_LIVE)
    }

    /// Each poster's public record (R8.28): the reports it declined, and the reports it answered (declined, or
    /// answered by a named call).
    pub fn records(&self) -> BTreeMap<Address, (u64, u64)> {
        let poster: BTreeMap<u64, Address> = self.stakes.iter().map(|s| (s.id, s.poster)).collect();
        let mut out: BTreeMap<Address, (u64, u64)> = BTreeMap::new();
        for r in &self.reports {
            let Some(p) = poster.get(&r.id) else { continue };
            let e = out.entry(*p).or_default();
            match r.status {
                REPORT_DECLINED => {
                    e.0 += 1;
                    e.1 += 1;
                }
                REPORT_CALLED | REPORT_RELEASED => e.1 += 1,
                _ => {}
            }
        }
        out
    }
}

/// The network's bounties as one board, for the owner `me`; none when the network has none (its Settlement names none),
/// which is said nowhere: on such a network every bounty step stays quiet.
pub async fn bounty_board(chain: &Chain, me: Address) -> Result<Option<Board>, String> {
    use alloy::sol_types::SolEvent;
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let Some(b) = bounties_named(&p, &d).await? else { return Ok(None) };
    let bt = Bounties::new(b, &p);
    let e = |e: alloy::contract::Error| e.to_string();
    let epoch: u64 = LeanSettlement::new(d.settlement, &p).epoch().call().await.map_err(e)?;
    let mut board = Board { epoch, me, ..Default::default() };
    for (id, text) in posted_texts(&p, b, d.block).await? {
        let x = bt.bountyOf(U256::from(id)).call().await.map_err(e)?;
        board.stakes.push(Stake { id, poster: x.poster, state: x.state, intent: x.intent, text, since: x.since, exit_at: x.exitAt, asked_at: x.askedAt, amount: unb_f(x.amount) });
    }
    let f = alloy::rpc::types::Filter::new().address(b).event_signature(Bounties::Reported::SIGNATURE_HASH);
    for l in logs(&p, f, d.block, None).await? {
        let Ok(ev) = Bounties::Reported::decode_log(&l.inner) else { continue };
        board.reports.push(read_report(&p, b, ev.rid).await?);
    }
    board.reports.sort_by_key(|r| r.rid);
    Ok(Some(board))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bounty stake is a whole number of 1,000 UNB: anything else is refused before it is signed, saying so.
    #[test]
    fn a_bounty_stake_is_whole_thousands_of_unb() {
        assert_eq!(bounty_units(1_000.0), Ok(unb_units(1_000.0)));
        assert_eq!(bounty_units(20_000.0), Ok(unb_units(20_000.0)));
        for bad in [0.0, -1_000.0, 1_500.0, 999.0, 1_000.5, f64::NAN, f64::INFINITY] {
            let e = bounty_units(bad).unwrap_err();
            assert!(e.contains("whole number of 1,000 UNB"), "{bad}: {e}");
        }
    }

    /// The node's bindings send what the contract has: each function the node calls is in the artifact's selectors, and
    /// the old approval step (`release`, `releaseFor`) is gone.
    #[test]
    fn the_calls_are_the_contracts() {
        use alloy::sol_types::SolCall;
        let artifact: serde_json::Value = serde_json::from_str(include_str!("../../contracts/Bounties.json")).unwrap();
        let ids = artifact["methodIdentifiers"].as_object().unwrap();
        for (sig, sel) in [
            (Bounties::postCall::SIGNATURE, Bounties::postCall::SELECTOR),
            (Bounties::reportCall::SIGNATURE, Bounties::reportCall::SELECTOR),
            (Bounties::declineCall::SIGNATURE, Bounties::declineCall::SELECTOR),
            (Bounties::declineThroughCall::SIGNATURE, Bounties::declineThroughCall::SELECTOR),
            (Bounties::requestWithdrawCall::SIGNATURE, Bounties::requestWithdrawCall::SELECTOR),
            (Bounties::withdrawCall::SIGNATURE, Bounties::withdrawCall::SELECTOR),
            (Bounties::bountyOfCall::SIGNATURE, Bounties::bountyOfCall::SELECTOR),
            (Bounties::reportOfCall::SIGNATURE, Bounties::reportOfCall::SELECTOR),
            (Bounties::statusOfCall::SIGNATURE, Bounties::statusOfCall::SELECTOR),
            (Bounties::burnSilentCall::SIGNATURE, Bounties::burnSilentCall::SELECTOR),
        ] {
            assert_eq!(ids.get(sig).and_then(|v| v.as_str()), Some(hex::encode(sel).as_str()), "{sig}");
        }
        assert_eq!(Bounties::reportCall::SIGNATURE, "report(uint256,bytes32)");
        assert_eq!(Bounties::declineCall::SIGNATURE, "decline(uint256)");
        assert!(ids.keys().all(|k| !k.starts_with("release")), "no separate approval step: {ids:?}");
        assert_eq!(artifact["methodIdentifiers"]["UNIT()"], "9d8e2177");
    }

    /// The node packs a naming as `Bounties.naming` does: the stake in the high 128 bits, the report in the low.
    #[test]
    fn a_naming_packs_the_stake_and_the_report() {
        assert_eq!(naming(3, 7), (U256::from(3u64) << 128) + U256::from(7u64));
        assert_eq!(naming(0, 0), U256::ZERO);
        assert_eq!(naming(u64::MAX, u64::MAX) >> 128, U256::from(u64::MAX));
    }

    /// A post's calldata carries the intent's text and the units of UNB, nothing else.
    #[test]
    fn a_post_sends_the_intent_and_its_units() {
        use alloy::sol_types::SolCall;
        let call = Bounties::postCall { text: "index facebook".into(), amount: bounty_units(2_000.0).unwrap() };
        let data = call.abi_encode();
        assert_eq!(&data[..4], Bounties::postCall::SELECTOR.as_slice());
        let back = Bounties::postCall::abi_decode(&data).unwrap();
        assert_eq!((back.text.as_str(), back.amount), ("index facebook", U256::from(2_000u64) * U256::from(10u64).pow(U256::from(18u64))));
    }

    #[test]
    fn a_withdrawal_waits_then_answers_every_report_before_the_ask() {
        assert_eq!(withdraw_state(true, 0, 5, false), "none");
        assert_eq!(withdraw_state(true, 40, 39, false), "waiting");
        assert_eq!(withdraw_state(true, 40, 40, true), "blocked");
        assert_eq!(withdraw_state(true, 40, 41, false), "ready");
        assert_eq!(withdraw_state(false, 40, 41, false), "closed");
        let stake = |exit_at: u64, asked_at: u64, first_n: u64, through: u64| Bounties::Bounty {
            poster: Address::ZERO,
            state: 1,
            since: 0,
            exitAt: exit_at,
            askedAt: asked_at,
            frauds: 0,
            count: 2,
            firstN: first_n,
            through,
            intent: FixedBytes::ZERO,
            amount: U256::ZERO,
            entry: FixedBytes::ZERO,
            route: FixedBytes::ZERO,
            builder: Address::ZERO,
            brk: U256::ZERO,
            proverPaid: false,
        };
        assert!(!withdraw_blocked(&stake(0, 0, 1, 0)), "none asked");
        assert!(!withdraw_blocked(&stake(40, 0, 1, 0)), "no report before the ask");
        assert!(withdraw_blocked(&stake(40, 2, 1, 1)), "report 2 filed before the ask, not batch-declined");
        assert!(!withdraw_blocked(&stake(40, 2, 1, 2)), "one batch decline answers them all");
        assert!(!withdraw_blocked(&stake(40, 2, 3, 0)), "every report before the ask is void by a reopen");
    }

    fn report(id: u64, at: u64, status: &str, late: bool) -> BountyReport {
        BountyReport { id, entry: String::new(), builder: String::new(), at, respond_by: at + RESPOND_WINDOW, status: status.into(), late }
    }

    /// The silence deadline is the earliest answer still owed: answered, void and late reports owe none.
    #[test]
    fn the_silence_deadline_is_the_first_answer_owed() {
        assert_eq!(silence_deadline(&[]), None);
        assert_eq!(silence_deadline(&[report(1, 3, "void", false), report(2, 7, "declined", false), report(3, 2, "live", true)]), None);
        assert_eq!(silence_deadline(&[report(2, 9, "live", false), report(3, 4, "live", false), report(4, 1, "answered", false)]), Some(4 + RESPOND_WINDOW));
    }

    /// A poster's record counts the reports it declined against those it answered either way; void and live ones
    /// count for nothing (R8.32).
    #[test]
    fn a_posters_record_counts_its_answers() {
        let (p, q) = (Address::repeat_byte(1), Address::repeat_byte(2));
        let stake = |id: u64, poster: Address| Stake { id, poster, state: 1, intent: FixedBytes::ZERO, text: String::new(), since: 0, exit_at: 0, asked_at: 0, amount: 1_000.0 };
        let rep = |rid: u64, id: u64, status: u8| Rep { rid, id, entry: FixedBytes::ZERO, builder: Address::ZERO, at: 0, n: rid, status };
        let board = Board {
            epoch: 0,
            me: p,
            stakes: vec![stake(1, p), stake(2, q)],
            reports: vec![rep(1, 1, REPORT_DECLINED), rep(2, 1, REPORT_DECLINED), rep(3, 1, REPORT_RELEASED), rep(4, 1, REPORT_VOID), rep(5, 1, REPORT_LIVE), rep(6, 2, REPORT_CALLED)],
        };
        let r = board.records();
        assert_eq!(r[&p], (2, 3));
        assert_eq!(r[&q], (0, 1));
        assert_eq!(board.unanswered(&board.stakes[0]).map(|r| r.rid).collect::<Vec<_>>(), vec![5]);
    }
}
