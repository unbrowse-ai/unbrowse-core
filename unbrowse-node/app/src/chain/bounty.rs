//! Bounties (spec §80, `Bounties.sol`): UNB staked on a route that doesn't exist yet, released by the poster's own
//! passed paid call to the entry a builder reported. The owner posts, declines, verifies and withdraws its own stakes;
//! as a builder it reports its own entries. Every write is signed by the owner's root key, as a stake on a route is.
//!
//! The bounties are the ones the deployment's Settlement names (`LeanSettlement.bounties()`): none when it names zero.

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

/// Where an open stake's withdrawal stands at epoch `now`: none asked, waiting out the unstake period, blocked by
/// reports it hasn't declined (`Unanswered`), or ready; `closed` once the stake isn't open.
pub fn withdraw_state(open: bool, exit_at: u64, now: u64, unanswered: u64) -> &'static str {
    match () {
        _ if !open => "closed",
        _ if exit_at == 0 => "none",
        _ if now < exit_at => "waiting",
        _ if unanswered != 0 => "blocked",
        _ => "ready",
    }
}

/// One report on a bounty stake's intent, as the stake sees it.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct BountyReport {
    pub id: u64,
    pub entry: String,
    pub builder: String,
    /// The epoch it was made.
    pub at: u64,
    /// The last epoch the poster may verify or decline it in; after it, anyone may burn the stake (R8.28).
    pub respond_by: u64,
    /// Whether it counts against the stake: made on its intent since the stake opened.
    pub counted: bool,
    pub declined: bool,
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
    /// The epoch it was posted or reopened: the poster's calls before it don't release it.
    pub since: u64,
    /// The chain's epoch now.
    pub epoch: u64,
    pub withdraw: String,
    /// The epoch a requested withdrawal may be made from; zero when none was asked.
    pub exit_at: u64,
    /// Reports counted against it that the poster hasn't declined.
    pub unanswered: u64,
    /// The earliest `respond_by` of those: past it, anyone may burn the whole open stake. None when nothing is due.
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

/// The silence deadline of `reports`: the earliest `respond_by` among those counted and not declined.
pub fn silence_deadline(reports: &[BountyReport]) -> Option<u64> {
    reports.iter().filter(|r| r.counted && !r.declined).map(|r| r.respond_by).min()
}

/// The bounties the deployment's Settlement names.
pub async fn bounties_of(p: &impl Provider, d: &Deployment) -> Result<Address, String> {
    bounties_named(p, d).await?.ok_or_else(|| "this network has no bounties: its Settlement was deployed naming none (spec §80, R8.11)".into())
}

/// The same, none when Settlement names none: the network has no bounties, which is no error.
pub async fn bounties_named(p: &impl Provider, d: &Deployment) -> Result<Option<Address>, String> {
    let b = LeanSettlement::new(d.settlement, p).bounties().call().await.map_err(|e| e.to_string())?;
    Ok((b != Address::ZERO).then_some(b))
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
    approve(&p, b, d.unb, me, units).await?;
    let receipt = crate::rpc::mined!(Bounties::new(b, &p).post(intent.to_string(), units), "posting the bounty stake");
    if !receipt.status() {
        return Err("posting the bounty stake was reverted".into());
    }
    let tx = tx_hash(&receipt);
    let id = receipt.inner.logs().iter().find_map(|l| Bounties::Posted::decode_log(&l.inner).ok()).map(|e| e.data.id).unwrap_or_default();
    let id: u64 = id.try_into().unwrap_or(0);
    log("Posted a bounty stake", "bond", Some(-amount), &tx, Some(format!("Released only by your own passed paid call to a route a builder reports for \"{intent}\"")));
    Ok(BountyDone {
        id,
        did: "posted".into(),
        txs: vec![tx],
        note: format!("Bounty stake {id}: {amount} UNB on \"{intent}\". Builders report routes for it; answer each within {RESPOND_WINDOW} epochs (verify or decline), or anyone may burn it."),
    })
}

/// Reports the owner's own live entry `entry` against bounty stake `id`'s intent (R8.4).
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
    let e = LeanSettlement::new(d.settlement, &p).entry(entry).call().await.map_err(|e| e.to_string())?;
    if e.contributor != me || !e.live {
        return Err(format!("entry {entry:#x} isn't a live entry of this wallet's: list the route first"));
    }
    let receipt = crate::rpc::mined!(bt.report(bounty.intent, entry), "reporting the entry");
    if !receipt.status() {
        return Err("reporting the entry was reverted".into());
    }
    let tx = tx_hash(&receipt);
    let rid = receipt.inner.logs().iter().find_map(|l| Bounties::Reported::decode_log(&l.inner).ok()).map(|e| e.data.rid).unwrap_or_default();
    log("Reported a route for a bounty stake", "bond", None, &tx, Some("Only the poster's own passed paid call to the entry releases it".into()));
    Ok(BountyDone {
        id,
        did: "reported".into(),
        txs: vec![tx],
        note: format!("Report {rid}: entry {entry:#x}. The stake is released when its poster's own paid call to the entry passes and is claimed."),
    })
}

/// The reports made on `intent`, from the bounties' `Reported` logs.
async fn reports_on(p: &impl Provider, b: Address, from: u64, intent: FixedBytes<32>) -> Result<Vec<(u64, FixedBytes<32>, Address, u64)>, String> {
    use alloy::sol_types::SolEvent;
    let f = alloy::rpc::types::Filter::new().address(b).event_signature(Bounties::Reported::SIGNATURE_HASH).topic2(intent);
    let bt = Bounties::new(b, p);
    let mut out = Vec::new();
    for l in logs(p, f, from, None).await? {
        let Ok(ev) = Bounties::Reported::decode_log(&l.inner) else { continue };
        let r = bt.reportOf(ev.rid).call().await.map_err(|e| e.to_string())?;
        out.push((ev.rid.try_into().unwrap_or(u64::MAX), r.entry, r.builder, r.at));
    }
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

async fn view(p: &impl Provider, d: &Deployment, b: Address, id: u64, text: String, me: Address) -> Result<BountyView, String> {
    let bt = Bounties::new(b, p);
    let e = |e: alloy::contract::Error| e.to_string();
    let x = bt.bountyOf(U256::from(id)).call().await.map_err(e)?;
    if x.poster == Address::ZERO {
        return Err(format!("there is no bounty stake {id}"));
    }
    let now: u64 = LeanSettlement::new(d.settlement, p).epoch().call().await.map_err(e)?;
    let open = x.state == 1;
    let mut reports = Vec::new();
    for (rid, entry, builder, at) in reports_on(p, b, d.block, x.intent).await? {
        let declined = bt.declined(U256::from(id), U256::from(rid)).call().await.map_err(e)?;
        reports.push(BountyReport {
            id: rid,
            entry: format!("{entry:#x}"),
            builder: builder.to_checksum(None),
            at,
            respond_by: at.saturating_add(RESPOND_WINDOW),
            counted: open && rid >= x.firstRid,
            declined,
        });
    }
    let unanswered: u64 = bt.unanswered(U256::from(id)).call().await.map_err(e)?.try_into().unwrap_or(u64::MAX);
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
        withdraw: withdraw_state(open, x.exitAt, now, unanswered).into(),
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
        return Err(format!("bounty stake {id} isn't yours: only its poster can answer, verify or withdraw it"));
    }
    if x.state != 1 {
        return Err(format!("bounty stake {id} is {}, not open", state_name(x.state)));
    }
    Ok(x)
}

/// Declines report `rid` on the owner's open stake `id` and every report counted against it before it, or, when `rid`
/// is none, every report counted against it (R8.28): one transaction however many, free, and public.
pub async fn bounty_decline(chain: &Chain, keys: &(dyn KeyStore + Sync), id: u64, rid: Option<u64>) -> Result<BountyDone, String> {
    let d = chain.deployed()?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let p = as_signer(signer).await?;
    let b = bounties_of(&p, &d).await?;
    let bt = Bounties::new(b, &p);
    let x = my_open(&bt, id, me).await?;
    let mut counted = Vec::new();
    for (r, ..) in reports_on(&p, b, d.block, x.intent).await? {
        if r >= x.firstRid {
            counted.push(r);
        }
    }
    let through = match rid {
        Some(r) if counted.contains(&r) => r,
        Some(r) => return Err(format!("report {r} isn't counted against bounty stake {id}")),
        None => *counted.iter().max().ok_or_else(|| format!("bounty stake {id} has no report to decline"))?,
    };
    let mut due = Vec::new();
    for r in counted.into_iter().filter(|r| *r <= through) {
        if !bt.declined(U256::from(id), U256::from(r)).call().await.map_err(|e| e.to_string())? {
            due.push(r);
        }
    }
    if due.is_empty() {
        return Err(format!("bounty stake {id} has no report left to decline through report {through}"));
    }
    let tx = send!(bt.decline(U256::from(id), U256::from(through)), format!("declining reports through {through}"));
    log("Declined reports on a bounty stake", "bond", None, &tx, None);
    let n = due.len();
    Ok(BountyDone { id, did: "declined".into(), txs: vec![tx], note: format!("Declined {n} report{} through report {through}: {due:?}", if n == 1 { "" } else { "s" }) })
}

/// Withdraws the owner's open stake `id` in two steps: asked first (`requestWithdraw`), then taken back once the
/// unstake period has passed and every report counted against it is declined.
pub async fn bounty_withdraw(chain: &Chain, keys: &(dyn KeyStore + Sync), id: u64) -> Result<BountyDone, String> {
    let d = chain.deployed()?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let p = as_signer(signer).await?;
    let b = bounties_of(&p, &d).await?;
    let bt = Bounties::new(b, &p);
    let x = my_open(&bt, id, me).await?;
    let now: u64 = LeanSettlement::new(d.settlement, &p).epoch().call().await.map_err(|e| e.to_string())?;
    let unanswered: u64 = bt.unanswered(U256::from(id)).call().await.map_err(|e| e.to_string())?.try_into().unwrap_or(u64::MAX);
    match withdraw_state(true, x.exitAt, now, unanswered) {
        "none" => {
            let tx = send!(bt.requestWithdraw(U256::from(id)), "asking to withdraw the bounty stake");
            let at: u64 = now.saturating_add(LeanSettlement::new(d.settlement, &p).unbondEpochs().call().await.map_err(|e| e.to_string())?);
            log("Asked to withdraw a bounty stake", "bond", None, &tx, None);
            Ok(BountyDone {
                id,
                did: "withdraw_requested".into(),
                txs: vec![tx],
                note: format!("Withdrawable from epoch {at}. Run withdraw again then. Reports still count until then: answer each or the stake can be burned."),
            })
        }
        "waiting" => Err(format!("bounty stake {id} can be withdrawn from epoch {} ({} epochs from now)", x.exitAt, x.exitAt - now)),
        "blocked" => Err(format!("bounty stake {id} has {unanswered} report(s) not yet declined: verify or decline each first (bounty decline {id})")),
        _ => {
            let tx = send!(bt.withdraw(U256::from(id)), "withdrawing the bounty stake");
            log("Withdrew a bounty stake", "bond", Some(unb_f(x.amount)), &tx, None);
            Ok(BountyDone { id, did: "withdrawn".into(), txs: vec![tx], note: format!("{} UNB back in the wallet", unb_f(x.amount)) })
        }
    }
}

/// One of the poster's own paid lines: the agent key and voucher epoch it was signed under, and the line.
#[derive(Clone)]
pub struct MyLine {
    pub agent: Address,
    pub epoch: u64,
    pub line: LeanSettlement::Line,
}

/// The lines that could release a stake opened at `since` through the reports `on` (rid, entry): passed, under a
/// voucher of `since` or later, paying a reported entry. In report order, then line order. The contract still wants each
/// claimed (`spentLine`), which only the chain knows.
pub fn release_candidates<'a>(on: &[(u64, FixedBytes<32>)], lines: &'a [MyLine], since: u64) -> Vec<(u64, &'a MyLine)> {
    let mut out = Vec::new();
    for (rid, entry) in on {
        for l in lines.iter().filter(|l| l.line.passed && l.epoch >= since && l.line.entryId == *entry) {
            out.push((*rid, l));
        }
    }
    out
}

/// The paid lines this node's agents signed with `payer` paying, from the receipts they kept, for voucher epochs from
/// `since` on.
fn my_lines(keys: &(dyn KeyStore + Sync), payer: Address, since: u64, decimals: u8) -> Result<Vec<MyLine>, String> {
    let mut out = Vec::new();
    let Ok(files) = std::fs::read_dir(dir().join("receipts")) else { return Ok(out) };
    for f in files.flatten() {
        let name = f.file_name().to_string_lossy().to_string();
        let Some((agent, epoch)) = name.strip_suffix(".json").and_then(|n| n.split_once('-')) else { continue };
        let (Ok(agent), Ok(epoch)) = (agent.parse::<u32>(), epoch.parse::<u64>()) else { continue };
        if epoch < since || payer_of(keys, agent, epoch)? != payer {
            continue;
        }
        let key = agent_signer(keys, agent)?.address();
        for r in receipts(agent, epoch)? {
            out.push(MyLine { agent: key, epoch, line: super::claims::line_of(&r, decimals) });
        }
    }
    out.sort_by_key(|l| (l.epoch, l.line.index));
    Ok(out)
}

/// Releases the owner's open stake `id` on report `rid`, the one the owner says answered its intent, with its own
/// passed paid call to that report's entry, once the entry's builder has claimed it (R8.26): the builder's part pays
/// it, the rest stays the owner's stake on the route. Only the poster releases, naming the report; a declined report
/// never releases.
pub async fn bounty_verify(chain: &Chain, keys: &(dyn KeyStore + Sync), id: u64, rid: u64) -> Result<BountyDone, String> {
    match try_release(chain, keys, id, rid).await? {
        Release::Done(done) => Ok(done),
        Release::NoCall { since, entry } => Err(format!(
            "none of your paid calls since epoch {since} reached a reported entry and passed: call the reported route (entry {entry:#x}) and run verify once its builder has claimed it"
        )),
        Release::Unclaimed => Err("your paid call to a reported entry hasn't been claimed by its builder yet: verify again once it is (a claim lands within an epoch or two)".into()),
    }
}

/// What a try at releasing a stake came to: released, or why not yet: no passed paid call of the owner's reached the
/// entry since the stake opened, or none that did has been claimed.
#[derive(Clone, Debug)]
pub enum Release {
    Done(BountyDone),
    NoCall { since: u64, entry: FixedBytes<32> },
    Unclaimed,
}

/// `bounty_verify`'s release, saying "not yet" apart from a refusal, so the node can keep an approval and try again
/// (R8.33).
pub async fn try_release(chain: &Chain, keys: &(dyn KeyStore + Sync), id: u64, rid: u64) -> Result<Release, String> {
    use alloy::sol_types::SolValue;
    let d = chain.deployed()?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let p = as_signer(signer).await?;
    let b = bounties_of(&p, &d).await?;
    let bt = Bounties::new(b, &p);
    let x = my_open(&bt, id, me).await?;
    let s = LeanSettlement::new(d.settlement, &p);
    let Some((_, entry, builder, _)) = reports_on(&p, b, d.block, x.intent).await?.into_iter().find(|(r, ..)| *r == rid && *r >= x.firstRid) else {
        return Err(format!("report {rid} isn't counted against bounty stake {id}: `bounty show {id}` lists its reports"));
    };
    if bt.declined(U256::from(id), U256::from(rid)).call().await.map_err(|e| e.to_string())? {
        return Err(format!("report {rid} is declined: a declined report never releases the stake"));
    }
    let e = s.entry(entry).call().await.map_err(|e| e.to_string())?;
    if e.contributor != builder || !e.live {
        return Err(format!("report {rid}'s entry {entry:#x} isn't live under its builder"));
    }
    let on = vec![(rid, entry)];
    let lines = my_lines(keys, me, x.since, d.usdc_decimals)?;
    let candidates = release_candidates(&on, &lines, x.since);
    if candidates.is_empty() {
        return Ok(Release::NoCall { since: x.since, entry });
    }
    for (rid, l) in candidates {
        let key = keccak256((me, l.agent, l.epoch, line_leaf(&l.line)).abi_encode_params());
        if !s.spentLine(key).call().await.map_err(|e| e.to_string())? {
            continue;
        }
        let line = abi::LeanSettlement::Line { index: l.line.index, entryId: l.line.entryId, amount: l.line.amount, passed: l.line.passed, holders: l.line.holders.clone() };
        let tx = send!(bt.release(U256::from(id), U256::from(rid), l.agent, l.epoch, line), "releasing the bounty stake");
        log("Released a bounty stake by your own use", "bond", None, &tx, Some("Half went to the builder (5% of it burned, 5% to the platform); the rest is your stake on the route".into()));
        return Ok(Release::Done(BountyDone {
            id,
            did: "released".into(),
            txs: vec![tx],
            note: format!("Released on report {rid}: half to its builder, the rest staked on the route in your name; take it off with unstake_route"),
        }));
    }
    Ok(Release::Unclaimed)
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
    pub first_rid: u64,
    /// Reports on its intent before `first_rid`, and how many counted since it declined.
    pub seen: u64,
    pub declines: u64,
    /// UNB.
    pub amount: f64,
}

/// One report as the board holds it: its intent, entry, builder, epoch and place among its intent's reports.
#[derive(Clone, Debug, PartialEq)]
pub struct Rep {
    pub rid: u64,
    pub intent: FixedBytes<32>,
    pub entry: FixedBytes<32>,
    pub builder: Address,
    pub at: u64,
    pub n: u64,
}

impl Rep {
    /// The last epoch its poster may answer it in; after it, anyone may burn the stake (R8.28).
    pub fn respond_by(&self) -> u64 {
        self.at.saturating_add(RESPOND_WINDOW)
    }
}

/// Every stake and report on the network's bounties, the releases each stake had, and the epoch: what the node's own
/// steps are decided from (`autobounty`).
#[derive(Clone, Debug, Default)]
pub struct Board {
    pub epoch: u64,
    pub me: Address,
    pub stakes: Vec<Stake>,
    pub reports: Vec<Rep>,
    /// Releases by stake id, from the `Released` logs (a reopened stake may have had more than one).
    pub released: BTreeMap<u64, u64>,
}

impl Board {
    /// Whether `r` is declined on `s`, as `Bounties.declined` reads it.
    pub fn declined(s: &Stake, r: &Rep) -> bool {
        r.intent == s.intent && r.rid >= s.first_rid && r.n > s.seen && r.n - s.seen <= s.declines
    }

    /// The reports counted against `s`, in the order they were made.
    pub fn counted<'a>(&'a self, s: &'a Stake) -> impl Iterator<Item = &'a Rep> + 'a {
        self.reports.iter().filter(move |r| r.intent == s.intent && r.rid >= s.first_rid)
    }

    /// Those `s` hasn't declined: each owes an answer while `s` is open.
    pub fn unanswered<'a>(&'a self, s: &'a Stake) -> impl Iterator<Item = &'a Rep> + 'a {
        self.counted(s).filter(move |r| !Self::declined(s, r))
    }

    /// Each poster's public record (R8.28): the reports it declined, and the reports it answered (declined, or released
    /// on).
    pub fn records(&self) -> BTreeMap<Address, (u64, u64)> {
        let mut out: BTreeMap<Address, (u64, u64)> = BTreeMap::new();
        for s in &self.stakes {
            let e = out.entry(s.poster).or_default();
            let released = self.released.get(&s.id).copied().unwrap_or(0);
            e.0 += s.declines;
            e.1 += s.declines + released;
        }
        out
    }
}

/// What a report's `reportOf` said, by bounties and report id: a report never changes, so it is read once.
static REPORTS_READ: std::sync::LazyLock<Mutex<BTreeMap<(Address, u64), (u64, u64)>>> = std::sync::LazyLock::new(Default::default);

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
        board.stakes.push(Stake {
            id,
            poster: x.poster,
            state: x.state,
            intent: x.intent,
            text,
            since: x.since,
            first_rid: x.firstRid,
            seen: x.seen,
            declines: x.declines,
            amount: unb_f(x.amount),
        });
    }
    let f = alloy::rpc::types::Filter::new().address(b).event_signature(Bounties::Reported::SIGNATURE_HASH);
    for l in logs(&p, f, d.block, None).await? {
        let Ok(ev) = Bounties::Reported::decode_log(&l.inner) else { continue };
        let rid: u64 = ev.rid.try_into().unwrap_or(u64::MAX);
        let read = REPORTS_READ.lock().map_err(|e| e.to_string())?.get(&(b, rid)).copied();
        let (at, n) = match read {
            Some(r) => r,
            None => {
                let r = bt.reportOf(ev.rid).call().await.map_err(e)?;
                REPORTS_READ.lock().map_err(|e| e.to_string())?.insert((b, rid), (r.at, u64::from(r.n)));
                (r.at, u64::from(r.n))
            }
        };
        board.reports.push(Rep { rid, intent: ev.intent, entry: ev.entry, builder: ev.builder, at, n });
    }
    board.reports.sort_by_key(|r| r.rid);
    let f = alloy::rpc::types::Filter::new().address(b).event_signature(Bounties::Released::SIGNATURE_HASH);
    for l in logs(&p, f, d.block, None).await? {
        let Ok(ev) = Bounties::Released::decode_log(&l.inner) else { continue };
        *board.released.entry(ev.id.try_into().unwrap_or(u64::MAX)).or_default() += 1;
    }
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

    /// The node's bindings send what the contract has: each function the node calls is in the artifact's selectors.
    #[test]
    fn the_calls_are_the_contracts() {
        use alloy::sol_types::SolCall;
        let artifact: serde_json::Value = serde_json::from_str(include_str!("../../contracts/Bounties.json")).unwrap();
        let ids = artifact["methodIdentifiers"].as_object().unwrap();
        for (sig, sel) in [
            (Bounties::postCall::SIGNATURE, Bounties::postCall::SELECTOR),
            (Bounties::reportCall::SIGNATURE, Bounties::reportCall::SELECTOR),
            (Bounties::releaseCall::SIGNATURE, Bounties::releaseCall::SELECTOR),
            (Bounties::declineCall::SIGNATURE, Bounties::declineCall::SELECTOR),
            (Bounties::requestWithdrawCall::SIGNATURE, Bounties::requestWithdrawCall::SELECTOR),
            (Bounties::withdrawCall::SIGNATURE, Bounties::withdrawCall::SELECTOR),
            (Bounties::bountyOfCall::SIGNATURE, Bounties::bountyOfCall::SELECTOR),
            (Bounties::unansweredCall::SIGNATURE, Bounties::unansweredCall::SELECTOR),
        ] {
            assert_eq!(ids.get(sig).and_then(|v| v.as_str()), Some(hex::encode(sel).as_str()), "{sig}");
        }
        assert_eq!(artifact["methodIdentifiers"]["UNIT()"], "9d8e2177");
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
    fn a_withdrawal_waits_then_answers_every_report() {
        assert_eq!(withdraw_state(true, 0, 5, 0), "none");
        assert_eq!(withdraw_state(true, 40, 39, 0), "waiting");
        assert_eq!(withdraw_state(true, 40, 40, 1), "blocked");
        assert_eq!(withdraw_state(true, 40, 41, 0), "ready");
        assert_eq!(withdraw_state(false, 40, 41, 0), "closed");
    }

    fn report(id: u64, at: u64, counted: bool, declined: bool) -> BountyReport {
        BountyReport { id, entry: String::new(), builder: String::new(), at, respond_by: at + RESPOND_WINDOW, counted, declined }
    }

    /// The silence deadline is the earliest answer still owed: declined reports and those from before the stake
    /// opened owe none.
    #[test]
    fn the_silence_deadline_is_the_first_answer_owed() {
        assert_eq!(silence_deadline(&[]), None);
        assert_eq!(silence_deadline(&[report(1, 3, false, false), report(2, 7, true, true)]), None);
        assert_eq!(silence_deadline(&[report(2, 9, true, false), report(3, 4, true, false), report(4, 1, true, true)]), Some(4 + RESPOND_WINDOW));
    }

    fn line(entry: FixedBytes<32>, passed: bool, epoch: u64, index: u64) -> MyLine {
        MyLine { agent: Address::repeat_byte(7), epoch, line: LeanSettlement::Line { index: U256::from(index), entryId: entry, amount: U256::from(1u64), passed, holders: vec![] } }
    }

    /// Only the poster's own passed lines to a reported entry, under a voucher from the stake's opening on, can release
    /// it: a failed line, a line before the post, or a line to another entry never does.
    #[test]
    fn only_a_passed_line_to_a_reported_entry_since_the_post_releases() {
        let (a, b, c) = (FixedBytes::repeat_byte(1), FixedBytes::repeat_byte(2), FixedBytes::repeat_byte(3));
        let lines = vec![line(a, false, 10, 0), line(a, true, 9, 1), line(b, true, 10, 2), line(c, true, 11, 3), line(a, true, 12, 4)];
        let got: Vec<(u64, u64)> = release_candidates(&[(5, a), (6, c)], &lines, 10).iter().map(|(r, l)| (*r, l.line.index.to::<u64>())).collect();
        assert_eq!(got, vec![(5, 4), (6, 3)]);
        assert!(release_candidates(&[(5, b)], &lines, 11).is_empty());
    }
}
