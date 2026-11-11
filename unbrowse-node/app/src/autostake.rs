//! Verifying by use (spec §74, R6.35): with `agent.auto_stake` above zero, the node backs the routes its agents pay
//! for. A passed line that pays another identity's entry at its listed price is already a check on the entry's route
//! (R6.27), so an agent that uses a route and finds it working has verified it; what the wallet lacks is stake there.
//!
//! - **Staking.** At each epoch close the node spreads up to the budget of its free bond across the routes its agents
//!   paid for in the last `route_pool.check_every` epochs, weighted by paid passed uses on another identity's entry at
//!   at least its fee, and rebalances with `stakeOn` and `unstakeFrom`. A route the agents stop using drops out; its
//!   stake cools (R6.24). Only stake this pass assigned is moved: the owner's own `stake_route` stake is left alone.
//! - **The first check.** Checked stake counts until it is taken off (spec §91), so stake needs one check and no
//!   refresh. Stake that isn't counting gets one paid fetch from the verifier (`chain::check_due`).
//! - **Self-submit.** A line of the node's own on a staked route still unclaimed in the last epoch of its claim window,
//!   or on a route whose stake isn't counting yet, is claimed by the node itself (R6.29). Every other line goes the
//!   batched way: a check through the court costs a line about four times the gas (docs/MONEY.md).
//! - **Picking routes (§74.1 item 5).** The agent may also stake on routes it doesn't use and check them: the node
//!   offers it the listed routes ranked by expected pool take per UNB, less the cost of checks (`candidates`), and the
//!   agent picks a route and the entry it checks through, the entry it answers for (`verify`). Picks share the same
//!   budget, and their checks spend at most `agent.check_budget` an epoch.
//! - **The risk shows.** `backing` lists every route and entry the wallet backs; the setting's description, the CLI and
//!   the window say before it is turned on that a fraud proof on one of them can take that stake (R6.31) and mark the
//!   wallet (R6.33).
//!
//! Every rule here is a client rule a peer gains by following, and changes nothing for a peer that doesn't run it.

use std::collections::BTreeMap;

use alloy::primitives::{Address, FixedBytes};
use serde::{Deserialize, Serialize};

use crate::{agents, chain, share, store, Node};

/// What the setting says before it is turned on (§74.1 item 5).
pub const RISK: &str = "Stake the node assigns to routes your agents use is backing: a fraud proof on an entry your agents checked through can take that stake, up to ten times the fraudster's own bond across all its backers, and mark this wallet for 90 epochs, during which its pool earnings are burned.";

/// The pass's own book: the epoch it last rebalanced at, the stake it assigned on each route (by key), and each
/// route's running sum at recent epochs, for the expected pool take.
#[derive(Default, Serialize, Deserialize)]
pub struct Book {
    pub epoch: u64,
    pub stakes: BTreeMap<String, f64>,
    /// Routes the agent picked to verify (§74.1 item 5), by key: the entry it checks through and the stake on it.
    #[serde(default)]
    pub picks: BTreeMap<String, Pick>,
    /// USDC spent on check fetches for picked routes, by epoch.
    #[serde(default)]
    pub check_spent: BTreeMap<u64, f64>,
    /// The last stakes counted, by transaction: the book and the record of a stake (`inflight`) are two files, so a node
    /// that stops between keeping one and letting go of the other meets the same stake twice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub counted: Vec<String>,
}

/// How many stakes `Book::counted` remembers: only a stake whose record is still kept can come back.
const COUNTED: usize = 32;

/// What a stake by use says it is for, in its record (`chain::stake_for`).
const BY_USE: &str = "use";

/// What a stake on a pick says, with the entry it is checked through.
fn by_pick(entry: &str) -> String {
    format!("pick {entry}")
}

/// Held while a change to the book is made: a pass, a pick and the verifier each read the book and write it back, and
/// one that wrote what it read before another's change would take that change back out.
static BOOK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Changes the book as the file holds it now, and keeps it.
pub async fn edit<T>(change: impl FnOnce(&mut Book) -> T) -> Result<T, String> {
    let _one = BOOK.lock().await;
    let _file = store::hold_money_file(&path(), store::MONEY_LOCK_WAIT)?;
    let mut book = load()?;
    let out = change(&mut book);
    save(&book)?;
    Ok(out)
}

fn path() -> std::path::PathBuf {
    store::home().join("auto-stake.json")
}

/// The book, strictly: one that is there and can't be read is an error, never empty, which would stake the budget again
/// and forget stake that was sent.
pub fn load() -> Result<Book, String> {
    store::read_json_strict(&path(), &unbrowse_files::AUTO_STAKE)
}

/// Keeps the book. One that can't be kept is said once a run: the next pass would read stake that was sent as unsent.
fn save(b: &Book) -> Result<(), String> {
    store::write_json(&path(), &unbrowse_files::AUTO_STAKE, b).inspect_err(|e| store::tell_once(&path(), &format!("staking: the stake book can't be kept: {e}")))
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Pick {
    pub entry: String,
    pub amount: f64,
}

impl Book {
    /// The budget left for staking by use once the agent's picks are taken out of it.
    pub fn for_use(&self, budget: f64) -> f64 {
        (budget - self.picks.values().map(|p| p.amount).sum::<f64>()).max(0.0)
    }

    /// Whether a check fetch of `price` for a picked route fits this epoch's check budget.
    pub fn check_fits(&self, epoch: u64, price: f64, check_budget: f64) -> bool {
        self.check_spent.get(&epoch).copied().unwrap_or(0.0) + price <= check_budget + 1e-12
    }

    /// Counts stake `tx` put on `route`, `by` use or a pick (`by_pick`), once whatever brings it here.
    fn count(&mut self, route: &str, by: &str, amount: f64, tx: &str) {
        if self.counted.iter().any(|t| t == tx) {
            return;
        }
        match by.strip_prefix("pick ") {
            Some(entry) => self.picks.entry(route.to_string()).or_insert(Pick { entry: entry.to_string(), amount: 0.0 }).amount += amount,
            None => *self.stakes.entry(route.to_string()).or_default() += amount,
        }
        self.counted.push(tx.to_string());
        if self.counted.len() > COUNTED {
            self.counted.remove(0);
        }
    }
}

/// What a route offers a verifier staking `stake` UNB on it, per UNB over the next window: its pool's take over the
/// last window (`inflow`, USDC) shared with the stake counted there, less one check at `price`.
pub fn net_per_unb(inflow: f64, counted: f64, stake: f64, price: f64) -> f64 {
    if stake <= 0.0 {
        return 0.0;
    }
    (inflow * stake / (counted + stake) - price) / stake
}

/// How much of `budget` UNB each used route gets: in proportion to its paid passed uses, rounded down to whole UNB.
pub fn targets(uses: &BTreeMap<String, u64>, budget: f64) -> BTreeMap<String, f64> {
    let total: u64 = uses.values().sum();
    if budget <= 0.0 || total == 0 {
        return BTreeMap::new();
    }
    uses.iter().map(|(r, &n)| (r.clone(), (budget * n as f64 / total as f64).floor())).filter(|(_, a)| *a > 0.0).collect()
}

/// The stake to take off (first) and to put on, to move `current` to `target`. A change under a tenth of what the route
/// holds is left, so stake doesn't churn, and cool, every epoch.
pub fn moves(current: &BTreeMap<String, f64>, target: &BTreeMap<String, f64>) -> (Vec<(String, f64)>, Vec<(String, f64)>) {
    let (mut off, mut on) = (Vec::new(), Vec::new());
    for (r, &have) in current {
        let want = target.get(r).copied().unwrap_or(0.0);
        if want < have && (want == 0.0 || have - want > 0.1 * have) {
            off.push((r.clone(), have - want));
        }
    }
    for (r, &want) in target {
        let have = current.get(r).copied().unwrap_or(0.0);
        if want > have && (have == 0.0 || want - have > 0.1 * have) {
            on.push((r.clone(), want - have));
        }
    }
    (off, on)
}

/// Whether a passed line of the node's own, signed for epoch `e`, goes through the court now rather than the batched
/// claim: its claim window is in its last epoch, so no payee can hold the check back (R6.29), or the wallet's stake on
/// the line's route isn't counting and this check starts it from the next close (R6.27).
pub fn submit_now(e: u64, now: u64, stake: &chain::RouteStake) -> bool {
    e < now || chain::check_due(stake)
}

/// The cuts that go now. A removal made while earlier stake cools restarts the wait for both (`RoutePool.unstake`), so a
/// route trimmed a little each epoch would never free what it cools: a trim waits until `cooling` is done. Taking a
/// route's stake off whole still goes, since no later cut follows it.
pub fn cuts_now(off: Vec<(String, f64)>, target: &BTreeMap<String, f64>, cooling: impl Fn(&str) -> f64) -> Vec<(String, f64)> {
    off.into_iter().filter(|(r, _)| !target.contains_key(r) || cooling(r) <= 0.0).collect()
}

/// What the owner's budget has left over the stake the book holds, by use and by pick.
pub fn room(book: &Book, budget: f64) -> f64 {
    (budget - book.stakes.values().sum::<f64>() - book.picks.values().map(|p| p.amount).sum::<f64>()).max(0.0)
}

/// The stake by use that goes on: each of `on` in turn, whole UNB, at most the free bond and the budget's `room` left
/// after those before it. Planned before any is sent, so one that fails leaves less staked, never more.
pub fn to_put_on(on: Vec<(String, f64)>, mut free: f64, mut room: f64) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    for (r, amount) in on {
        let amount = amount.min(free).min(room).floor();
        if amount > 0.0 {
            free -= amount;
            room -= amount;
            out.push((r, amount));
        }
    }
    out
}

/// Frecency weight for a paid passed use `age` epochs ago (0 = current epoch): recent calls carry higher weight so
/// stake naturally follows the routes this node's agents use most frequently and recently (spec §91).
pub fn frecency_weight(age: u64) -> u64 {
    chain::CHECK_EVERY.saturating_sub(age)
}

/// The routes the node's agents paid for recently, by route key, weighted by frecency (frequency × recency of paid
/// passed uses on another identity's entry at at least its fee, §74.1 item 1, §90).
async fn uses(node: &Node, me: Address, now: u64) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    for a in agents::list() {
        for e in now.saturating_sub(chain::CHECK_EVERY - 1)..=now {
            let w = frecency_weight(now.saturating_sub(e));
            if w == 0 {
                continue;
            }
            let Ok(lines) = chain::receipts(a.index, e) else { continue };
            for l in lines.iter().filter(|l| l.passed) {
                let Some(entry) = l.entry else { continue };
                let Ok(Some((contributor, ev))) = chain::entry_by_hash(&node.chain, entry).await else { continue };
                if contributor == me || l.amount + 1e-12 < ev.fee {
                    continue;
                }
                let Ok(route) = chain::entry_route(&node.chain, entry).await else { continue };
                *out.entry(format!("{route:#x}")).or_default() += w;
            }
        }
    }
    out
}

/// One pass, run with each claim pass: at an epoch close, rebalances the budget across the routes in use; at every
/// pass, self-submits the check lines that are due.
pub async fn pass(node: &Node) {
    let Ok(keys) = node.key() else { return };
    let Ok(now) = chain::current_epoch(&node.chain).await else { return };
    let Ok(me) = chain::owner_address(keys) else { return };
    let budget = store::load_settings().auto_stake();
    let one = BOOK.lock().await;
    let Ok(file) = store::hold_money_file(&path(), store::MONEY_LOCK_WAIT) else { return store::tell_once(&path(), "staking: another process holds the stake book, so nothing is staked by itself this pass") };
    let mut book = match load() {
        Ok(b) => b,
        Err(e) => return store::tell_once(&path(), &format!("staking: nothing is staked by itself until the stake book reads: {e}")),
    };
    settle_kept(&mut book).await;
    reconcile(node, &mut book).await;
    // A node whose keys pay from the owner's wallet checks for the wallet (spec §76.2 item 2): the wallet stakes, not
    // this node's bond, so this node stakes nothing by use and leaves the wallet's stake to the wallet. The book still
    // follows the chain, for the day the keys pay from the node again.
    if crate::agents::list().iter().any(|a| !a.revoked && a.pays_from().is_some()) {
        let _ = save(&book);
        return;
    }
    if now > book.epoch && (budget > 0.0 || !book.stakes.is_empty()) {
        rebalance(node, &mut book, me, now, budget).await;
        book.epoch = now;
    }
    let _ = save(&book);
    drop(file);
    drop(one);
    self_submit(node, now).await;
}

/// Reads the chain for every stake kept (`inflight`) before the book is read against it. One that landed goes in the
/// book and the staked list, and its record goes only once both are kept. One that may still land stays out of the book,
/// and `chain::stake_for` sends nothing more on its route until it is settled.
async fn settle_kept(book: &mut Book) {
    use crate::inflight::{self, Settled};
    let p = crate::rpc::ProviderBuilder::new().connect_http(chain::url());
    let Ok(kept) = inflight::all() else { return };
    for s in kept.into_iter().filter(|s| s.key.starts_with(chain::STAKE_KEY)) {
        let Ok(Settled::Landed(s, r)) = inflight::settle(&p, &s.key).await else { continue };
        let route = s.key.trim_start_matches(chain::STAKE_KEY);
        let tx = format!("{:#x}", r.transaction_hash);
        if let Some(by) = &s.book {
            book.count(route, by, s.amount, &tx);
            if save(book).is_err() {
                continue;
            }
        }
        if chain::staked(route, &tx).is_ok() {
            let _ = inflight::done(&s.key);
        }
    }
}

/// Brings the book to what the chain holds: stake a proof froze or burned, or the owner took off, is no longer the
/// pass's to count against the budget. What the book records is at most what is staked on the route now.
async fn reconcile(node: &Node, book: &mut Book) {
    let Ok(keys) = node.key() else { return };
    let routes: Vec<String> = book.stakes.keys().chain(book.picks.keys()).cloned().collect();
    for r in routes {
        let Ok(st) = chain::route_stake(&node.chain, keys, &r).await else { continue };
        let pick = book.picks.get(&r).map(|p| p.amount).unwrap_or(0.0);
        let by_use = book.stakes.get(&r).copied().unwrap_or(0.0);
        // Picks keep their part first; what is left on chain is the part by use.
        let pick_now = pick.min(st.staked);
        let use_now = by_use.min(st.staked - pick_now);
        if pick_now <= 0.0 {
            book.picks.remove(&r);
        } else if let Some(p) = book.picks.get_mut(&r) {
            p.amount = pick_now;
        }
        if use_now <= 0.0 {
            book.stakes.remove(&r);
        } else {
            book.stakes.insert(r, use_now);
        }
    }
}

async fn rebalance(node: &Node, book: &mut Book, me: Address, now: u64, budget: f64) {
    let Ok(keys) = node.key() else { return };
    let used = if budget > 0.0 { uses(node, me, now).await } else { BTreeMap::new() };
    // Routes the agent picked keep their own stake; use shares what is left of the budget.
    let used: BTreeMap<String, u64> = used.into_iter().filter(|(r, _)| !book.picks.contains_key(r)).collect();
    let want = targets(&used, book.for_use(budget));
    let (off, on) = moves(&book.stakes, &want);
    let mut cooling = BTreeMap::new();
    for (r, _) in &off {
        if let Ok(st) = chain::route_stake(&node.chain, keys, r).await {
            cooling.insert(r.clone(), st.cooling);
        }
    }
    for (r, amount) in cuts_now(off, &want, |r| cooling.get(r).copied().unwrap_or(0.0)) {
        let (note, result) = match chain::unstake_route(&node.chain, keys, &r, amount).await {
            Ok(_) => {
                let left = book.stakes.get(&r).copied().unwrap_or(0.0) - amount;
                if left <= 0.0 {
                    book.stakes.remove(&r);
                } else {
                    book.stakes.insert(r.clone(), left);
                }
                let _ = save(book);
                (format!("took {amount} UNB off; it cools before it can be staked again"), "done")
            }
            Err(e) => (e, "failed"),
        };
        activity(&format!("Verifying by use: route {r} is used less"), &note, result);
    }
    // Stake goes on only from free bond, the wallet's own UNB out of the bond, and only within what the budget has left
    // once the stake the book holds now is counted: a cut that waits (`cuts_now`, or one too small to make) still holds.
    let free = chain::free_bond(&node.chain, keys).await.unwrap_or(0.0);
    for (r, amount) in to_put_on(on, free, room(book, budget)) {
        let (note, result) = match chain::stake_for(&node.chain, keys, &r, amount, Some(BY_USE.into())).await {
            Ok(tx) => {
                book.count(&r, BY_USE, amount, &tx);
                // Kept before the record goes: a node that stops here finds the stake in one or the other.
                if save(book).is_ok() {
                    if let Ok(key) = chain::stake_key(&r) {
                        let _ = crate::inflight::done(&key);
                    }
                }
                (format!("staked {amount} UNB, by its paid uses"), "done")
            }
            Err(e) => (e, "failed"),
        };
        activity(&format!("Verifying by use: route {r} is used"), &note, result);
    }
}

/// Submits, by the node itself, its own passed lines on staked routes that `submit_now` says are due (§74.1 item 4), as
/// checks through the court, each carrying its entry's signed listing (R6.29): no payee can hold the check back. Lines
/// the court won't count are left to the claim pass.
async fn self_submit(node: &Node, now: u64) {
    let Ok(keys) = node.key() else { return };
    let staked: Vec<FixedBytes<32>> = store::load_stakes().iter().filter_map(|id| chain::route_key(id).ok()).collect();
    if staked.is_empty() {
        return;
    }
    for a in agents::list() {
        for e in [now.saturating_sub(1), now] {
            let Ok(lines) = chain::receipts(a.index, e) else { continue };
            let mut due: Vec<FixedBytes<32>> = Vec::new();
            for l in lines.iter().filter(|l| l.passed && !l.claimed) {
                let Some(entry) = l.entry else { continue };
                if due.contains(&entry) {
                    continue;
                }
                let Ok(route) = chain::entry_route(&node.chain, entry).await else { continue };
                if !staked.contains(&route) {
                    continue;
                }
                let Ok(stake) = chain::route_stake(&node.chain, keys, &format!("{route:#x}")).await else { continue };
                if submit_now(e, now, &stake) {
                    due.push(entry);
                }
            }
            for entry in due {
                let Ok(listed) = share::listing_of(node, entry).await else { continue };
                if let Ok(Some(tx)) = chain::check_lines(&node.chain, keys, a.index, e, entry, &listed.proven.listing).await {
                    activity("Verifying by use: checked through this node's own lines", &tx, "done");
                }
            }
        }
    }
}

fn activity(what: &str, note: &str, result: &str) {
    store::log_activity(&store::Activity {
        at: store::now(),
        who: "verifier".into(),
        site: String::new(),
        what: what.into(),
        kind: "bond".into(),
        result: result.into(),
        ms: None,
        unb: None,
        tx: None,
        note: Some(note.into()),
    });
}

/// One route this wallet backs, for the owner to see (§74.1 item 5).
#[derive(Serialize)]
pub struct Backed {
    pub route: String,
    /// The entries the wallet's checks on the route went through in the last `route_pool.check_every` epochs: a fraud
    /// proof about any of them reaches its stake there (R6.31).
    pub entries: Vec<String>,
    pub staked: f64,
    pub counts: bool,
    pub lapse: u64,
    pub cooling: f64,
    /// Whether the stake is the node's own, by its agents' use or pick (`agent.auto_stake`), not one the owner made.
    pub by_use: bool,
}

#[derive(Serialize)]
pub struct Backing {
    pub budget: f64,
    pub risk: &'static str,
    pub routes: Vec<Backed>,
}

pub async fn backing(node: &Node) -> Result<Backing, String> {
    let keys = node.key()?;
    let book = load()?;
    let mut routes = Vec::new();
    for id in store::load_stakes() {
        let st = chain::route_stake(&node.chain, keys, &id).await?;
        if st.staked <= 0.0 && st.cooling <= 0.0 {
            continue;
        }
        let key = format!("{:#x}", chain::route_key(&id)?);
        routes.push(Backed {
            by_use: book.stakes.contains_key(&key) || book.picks.contains_key(&key),
            route: key,
            entries: st.checked.clone(),
            staked: st.staked,
            counts: st.counts,
            lapse: st.lapse,
            cooling: st.cooling,
        });
    }
    Ok(Backing { budget: store::load_settings().auto_stake(), risk: RISK, routes })
}

/// One route the agent could verify (§74.1 item 5).
#[derive(Serialize)]
pub struct Candidate {
    pub route: String,
    /// Live entries of other identities on the route, with their fees: the agent picks the one it checks through.
    pub entries: Vec<CandidateEntry>,
    pub counted: f64,
    /// USDC the route's pool took over the last window.
    pub inflow: f64,
    /// USDC a UNB staked here can expect over the next window, at a stake of `stake`, less one check at the cheapest
    /// entry's fee: what the list is ranked by.
    pub net_per_unb: f64,
    pub check_price: f64,
    /// This wallet's stake there now, and whether the agent picked it.
    pub staked: f64,
    pub picked: bool,
}

#[derive(Serialize)]
pub struct CandidateEntry {
    pub entry: String,
    pub contributor: String,
    pub fee: f64,
}

#[derive(Serialize)]
pub struct Candidates {
    pub budget: f64,
    /// The budget not yet staked, by use or by pick: the stake each route is ranked at.
    pub stake: f64,
    pub check_budget: f64,
    pub check_spent: f64,
    pub risk: &'static str,
    pub routes: Vec<Candidate>,
}

/// The listed routes ranked by what verifying them pays per UNB, less checks (§74.1 item 5).
pub async fn candidates(node: &Node) -> Result<Candidates, String> {
    let keys = node.key()?;
    let me = chain::owner_address(keys)?;
    let settings = store::load_settings();
    let budget = settings.auto_stake();
    let book = load()?;
    let now = chain::current_epoch(&node.chain).await?;
    let assigned: f64 = book.stakes.values().sum::<f64>() + book.picks.values().map(|p| p.amount).sum::<f64>();
    let stake = (budget - assigned).max(0.0).max(1.0);
    let mut by_route: BTreeMap<String, Vec<CandidateEntry>> = BTreeMap::new();
    for e in chain::listed_entries(&node.chain).await? {
        if !e.live || e.contributor == me {
            continue;
        }
        let Ok(route) = chain::entry_route(&node.chain, e.entry_id).await else { continue };
        by_route.entry(format!("{route:#x}")).or_default().push(CandidateEntry {
            entry: format!("{:#x}", e.entry_id),
            contributor: format!("{:#x}", e.contributor),
            fee: e.fee,
        });
    }
    let mut routes = Vec::new();
    for (route, entries) in by_route {
        let key: FixedBytes<32> = route.parse().map_err(|_| "a route key".to_string())?;
        let pool = chain::route_pool(&node.chain, key).await?;
        let inflow = chain::pool_inflow(&node.chain, key, now.saturating_sub(chain::CHECK_EVERY)).await.unwrap_or(0.0);
        let check_price = entries.iter().map(|e| e.fee).fold(f64::INFINITY, f64::min);
        let st = chain::route_stake(&node.chain, keys, &route).await.unwrap_or_default();
        routes.push(Candidate {
            net_per_unb: net_per_unb(inflow, pool.counted, stake, check_price),
            route: route.clone(),
            entries,
            counted: pool.counted,
            inflow,
            check_price,
            staked: st.staked,
            picked: book.picks.contains_key(&route),
        });
    }
    routes.sort_by(|a, b| b.net_per_unb.partial_cmp(&a.net_per_unb).unwrap_or(std::cmp::Ordering::Equal));
    Ok(Candidates {
        budget,
        stake,
        check_budget: settings.check_budget(),
        check_spent: book.check_spent.get(&now).copied().unwrap_or(0.0),
        risk: RISK,
        routes,
    })
}

/// What the agent's pick did.
#[derive(Serialize)]
pub struct Verified {
    pub route: String,
    pub entry: String,
    pub staked: f64,
    pub stake_tx: Option<String>,
    pub check: Option<serde_json::Value>,
    pub note: String,
}

/// The agent picks route `route` to verify through `entry` with `amount` UNB (§74.1 item 5): within the owner's
/// budget, on another identity's live entry there. The stake goes on (or, at `amount` 0, comes off, cooling), and one
/// check is paid through the entry now unless this epoch's check budget can't cover it.
pub async fn verify(node: &std::sync::Arc<Node>, route: &str, entry: &str, amount: f64) -> Result<Verified, String> {
    // An amount is what the pick holds after the call, from 0 up: a negative one would take off more than the pick
    // holds, the owner's stake by use with it.
    if !amount.is_finite() || amount < 0.0 {
        return Err(format!("amount is the UNB to have staked on the route, 0 or more, not {amount}"));
    }
    // One pick at a time: each reads the book, checks the budget against it and stakes, so two at once would each see
    // the budget free and stake it twice.
    let _one = BOOK.lock().await;
    let _file = store::hold_money_file(&path(), store::MONEY_LOCK_WAIT)?;
    let keys = node.key()?;
    let me = chain::owner_address(keys)?;
    let settings = store::load_settings();
    let budget = settings.auto_stake();
    if budget <= 0.0 {
        return Err("verifying is off: the owner sets a budget with Earn from routes I use (agent.auto_stake)".into());
    }
    let key = chain::route_key(route)?;
    let rk = format!("{key:#x}");
    let e: FixedBytes<32> = entry.parse().map_err(|_| "an entry id is 0x and 64 hex digits".to_string())?;
    let (contributor, ev) = chain::entry_by_hash(&node.chain, e).await?.ok_or("no such entry")?;
    if contributor == me || !ev.live || chain::entry_route(&node.chain, e).await? != key {
        return Err("pick a live entry of another identity's on that route".into());
    }
    let mut book = load()?;
    settle_kept(&mut book).await;
    reconcile(node, &mut book).await;
    let had = book.picks.get(&rk).map(|p| p.amount).unwrap_or(0.0);
    let others: f64 = book.stakes.values().sum::<f64>() + book.picks.iter().filter(|(r, _)| **r != rk).map(|(_, p)| p.amount).sum::<f64>();
    if others + amount > budget + 1e-9 {
        return Err(format!("that is over the owner's budget: {budget} UNB, with {others} UNB already staked by use or pick"));
    }
    let mut stake_tx = None;
    if amount > had {
        let more = (amount - had).min(chain::free_bond(&node.chain, keys).await?).floor();
        if more > 0.0 {
            let tx = chain::stake_for(&node.chain, keys, &rk, more, Some(by_pick(entry))).await?;
            book.count(&rk, &by_pick(entry), more, &tx);
            stake_tx = Some(tx);
        }
        book.picks.insert(rk.clone(), Pick { entry: entry.to_string(), amount: had + more.max(0.0) });
        // Kept now: anything below can fail, and the stake is on the chain whatever it does. The record goes after the
        // book, so a book that can't be kept is counted again by the next pass.
        if more > 0.0 && save(&book).is_ok() {
            crate::inflight::done(&chain::stake_key(&rk)?)?;
        }
    } else if amount < had {
        stake_tx = Some(chain::unstake_route(&node.chain, keys, &rk, had - amount).await?);
        if amount <= 0.0 {
            book.picks.remove(&rk);
        } else {
            book.picks.insert(rk.clone(), Pick { entry: entry.to_string(), amount });
        }
    } else {
        book.picks.insert(rk.clone(), Pick { entry: entry.to_string(), amount });
    }
    let now = chain::current_epoch(&node.chain).await?;
    let (check, note) = if amount <= 0.0 {
        (None, "taken off; the stake cools before it is free".to_string())
    } else if !book.check_fits(now, ev.fee, settings.check_budget()) {
        (None, format!("staked; no check this epoch, as {} USDC more is over the check budget", ev.fee))
    } else {
        // The check's fee is kept against the budget before it is paid: a fee the book can't keep isn't paid.
        *book.check_spent.entry(now).or_default() += ev.fee;
        save(&book)?;
        let c = crate::run_check_through(node, &rk, e).await?;
        (serde_json::to_value(&c).ok(), "staked and checked through the entry you picked".to_string())
    };
    // The stake is sent by now: a book that can't be kept is said, and the answer still says what was sent.
    let _ = save(&book);
    let staked = chain::route_stake(&node.chain, keys, &rk).await.map(|s| s.staked).unwrap_or(0.0);
    Ok(Verified { route: rk, entry: entry.to_string(), staked, stake_tx, check, note })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stake book that is there and can't be read is never read as empty: an empty one would stake the budget again
    /// and forget the stake that was sent.
    #[test]
    fn a_stake_book_that_doesnt_read_is_never_empty() {
        let _home = store::scratch_home("stake-book-spoiled");
        assert!(load().is_ok_and(|b| b.stakes.is_empty()), "no book yet is an empty one");
        std::fs::write(path(), b"{ not json").unwrap();
        assert!(load().is_err());
    }

    /// The pass never stakes past the owner's budget: a cut that waits (stake cooling, or a trim too small to make)
    /// still holds its stake, and a pick holds its own, so what goes on elsewhere is held to what the budget has left.
    #[test]
    fn stake_by_use_never_passes_the_budget_while_a_cut_waits() {
        let budget = 100.0;
        let total = |b: &Book, on: &[(String, f64)]| b.stakes.values().sum::<f64>() + b.picks.values().map(|p| p.amount).sum::<f64>() + on.iter().map(|(_, a)| a).sum::<f64>();
        // All on one route; then a second is used as much, while the first is still cooling an earlier trim.
        let mut book = Book::default();
        book.stakes.insert("a".into(), 100.0);
        let want = targets(&BTreeMap::from([("a".to_string(), 1), ("b".to_string(), 1)]), book.for_use(budget));
        let (off, on) = moves(&book.stakes, &want);
        assert!(cuts_now(off, &want, |_| 5.0).is_empty(), "the trim waits");
        let put = to_put_on(on, 1_000.0, room(&book, budget));
        assert!(total(&book, &put) <= budget, "{put:?}");
        // A trim too small to make: the route keeps 100 and another wants 9.
        let want = targets(&BTreeMap::from([("a".to_string(), 91), ("b".to_string(), 9)]), book.for_use(budget));
        let (off, on) = moves(&book.stakes, &want);
        assert!(off.is_empty(), "under a tenth, left");
        assert!(total(&book, &to_put_on(on, 1_000.0, room(&book, budget))) <= budget);
        // A pick the agent made holds its stake; stake by use fits around it, and the free bond still bounds it.
        let mut book = Book::default();
        book.stakes.insert("a".into(), 50.0);
        book.picks.insert("p".into(), Pick { entry: "0xe".into(), amount: 40.0 });
        let put = to_put_on(vec![("b".into(), 30.0), ("c".into(), 30.0)], 1_000.0, room(&book, budget));
        assert_eq!(put, vec![("b".to_string(), 10.0)]);
        assert_eq!(to_put_on(vec![("b".into(), 30.0)], 4.5, 100.0), vec![("b".to_string(), 4.0)], "whole UNB of the free bond");
    }

    /// The book and a stake's record are two files, so the same stake can reach the book twice: it counts once.
    #[test]
    fn a_stake_that_landed_is_counted_once() {
        let mut b = Book::default();
        b.count("r", BY_USE, 100.0, "0xa");
        b.count("r", BY_USE, 100.0, "0xa");
        assert_eq!(b.stakes.get("r"), Some(&100.0));
        b.count("r", BY_USE, 50.0, "0xb");
        assert_eq!(b.stakes.get("r"), Some(&150.0), "another stake is another stake");
        b.count("p", &by_pick("0xe"), 10.0, "0xc");
        assert_eq!(b.picks.get("p").map(|p| (p.entry.as_str(), p.amount)), Some(("0xe", 10.0)), "a pick keeps its entry");
        for i in 0..COUNTED * 2 {
            b.count("r", BY_USE, 0.0, &format!("0x{i}"));
        }
        assert_eq!(b.counted.len(), COUNTED, "only a stake with a record can come back, so the list stays short");
    }

    /// A trim while stake cools restarts its wait (`RoutePool.unstake`), so it waits; a route left whole doesn't.
    #[test]
    fn a_trim_waits_for_stake_that_cools_and_a_whole_cut_does_not() {
        let target = BTreeMap::from([("trimmed".to_string(), 80.0)]);
        let off = vec![("trimmed".to_string(), 20.0), ("dropped".to_string(), 100.0)];
        assert_eq!(cuts_now(off.clone(), &target, |_| 5.0), vec![("dropped".to_string(), 100.0)]);
        assert_eq!(cuts_now(off.clone(), &target, |_| 0.0), off, "nothing cooling, nothing waits");
    }

    fn m(xs: &[(&str, u64)]) -> BTreeMap<String, u64> {
        xs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    /// Stake follows use: the budget splits by paid passed uses, and nothing is staked with no budget or no use.
    #[test]
    fn frecency_weights_recent_and_frequent_uses() {
        assert_eq!(frecency_weight(0), 4);
        assert_eq!(frecency_weight(1), 3);
        assert_eq!(frecency_weight(3), 1);
        assert_eq!(frecency_weight(4), 0);
        // A route used today (weight 4) gets more stake than one used 3 epochs ago (weight 1).
        let t = targets(&m(&[("recent", frecency_weight(0)), ("older", frecency_weight(3))]), 1_000.0);
        assert_eq!(t.get("recent"), Some(&800.0));
        assert_eq!(t.get("older"), Some(&200.0));
    }

    #[test]
    fn stake_follows_paid_use() {
        let t = targets(&m(&[("r1", 3), ("r2", 1)]), 1_000.0);
        assert_eq!(t.get("r1"), Some(&750.0));
        assert_eq!(t.get("r2"), Some(&250.0));
        assert!(targets(&m(&[("r1", 3)]), 0.0).is_empty(), "0 is off");
        assert!(targets(&BTreeMap::new(), 1_000.0).is_empty());
    }

    /// A route the agents stop using drops out, a new one comes in, and a small drift is left alone.
    #[test]
    fn rebalancing_takes_off_unused_routes_and_ignores_drift() {
        let cur: BTreeMap<String, f64> = [("r1".to_string(), 750.0), ("r2".to_string(), 250.0)].into();
        let (off, on) = moves(&cur, &targets(&m(&[("r1", 1), ("r3", 1)]), 1_000.0));
        assert_eq!(off, vec![("r1".to_string(), 250.0), ("r2".to_string(), 250.0)]);
        assert_eq!(on, vec![("r3".to_string(), 500.0)]);
        let (off, on) = moves(&cur, &[("r1".to_string(), 740.0), ("r2".to_string(), 260.0)].into());
        assert!(off.is_empty() && on.is_empty(), "under a tenth: no churn");
    }

    /// A route ranks by what a UNB staked there takes from the pool over a window, less a check: a quiet route ranks
    /// below a busy one, and one whose take doesn't cover its check goes negative.
    #[test]
    fn candidates_rank_by_take_per_unb_less_checks() {
        let busy = net_per_unb(10.0, 10_000.0, 10_000.0, 0.01);
        let quiet = net_per_unb(0.005, 0.0, 10_000.0, 0.01);
        assert!(busy > quiet);
        assert!((busy - (5.0 - 0.01) / 10_000.0).abs() < 1e-12);
        assert!(quiet < 0.0, "a quiet pool doesn't pay for its check");
        assert_eq!(net_per_unb(1.0, 0.0, 0.0, 0.01), 0.0);
    }

    /// Picks share the budget with stake by use, and their checks keep within the check budget an epoch.
    #[test]
    fn picks_share_the_budget_and_checks_keep_to_the_check_budget() {
        let mut b = Book::default();
        b.picks.insert("r1".into(), Pick { entry: "e".into(), amount: 300.0 });
        assert_eq!(b.for_use(1_000.0), 700.0);
        assert_eq!(b.for_use(200.0), 0.0);
        assert!(b.check_fits(5, 0.05, 0.10));
        b.check_spent.insert(5, 0.08);
        assert!(!b.check_fits(5, 0.05, 0.10), "over this epoch's budget");
        assert!(b.check_fits(6, 0.05, 0.10), "a new epoch, a new budget");
    }

    /// A counted stake leaves a line to the batched claim until its window's last epoch. Once any stake was checked the
    /// chain's `lapse` is never zero and only ever in the past, so the old test of it, `lapse <= now + 1`, sent every line
    /// through the court, at about four times the gas, on every pass.
    #[test]
    fn a_counted_stake_leaves_todays_lines_to_the_batched_claim() {
        let counted = chain::RouteStake { staked: 10.0, lapse: 7, ..Default::default() };
        let waiting = chain::RouteStake { staked: 10.0, lapse: 0, ..Default::default() };
        assert!(!submit_now(20, 20, &counted), "this epoch's line can wait for the claim");
        assert!(submit_now(19, 20, &counted), "the last epoch of its window: no payee can hold the check back");
        assert!(submit_now(20, 20, &waiting), "this line starts the stake counting from the next close");
    }
}
