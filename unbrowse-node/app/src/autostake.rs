//! Verifying by use (spec §74, R6.35): with `agent.auto_stake` above zero, the node backs the routes its agents pay
//! for. A passed line that pays another identity's entry at its listed price is already a check on the entry's route
//! (R6.27), so an agent that uses a route and finds it working has verified it; what the wallet lacks is stake there.
//!
//! - **Staking.** At each epoch close the node spreads up to the budget of its free bond across the routes its agents
//!   paid for in the last `route_pool.check_every` epochs, weighted by paid passed uses on another identity's entry at
//!   at least its fee, and rebalances with `stakeOn` and `unstakeFrom`. A route the agents stop using drops out; its
//!   stake cools (R6.24). Only stake this pass assigned is moved: the owner's own `stake_route` stake is left alone.
//! - **Keep-alive.** A kept recipe isn't fetched again (R3.12), so a route in heavy use can go a window without a paid
//!   line. Before stake would lapse the verifier pays one refresh fetch, but only if the stake's expected pool take over
//!   the next window beats the price (`chain::check_due`, `expected_take`); otherwise it lets the stake lapse, and the
//!   next rebalance moves it.
//! - **Self-submit.** A line of the node's own on a staked route still unclaimed in the last epoch of its claim window,
//!   or when its stake would lapse at the next close, is claimed by the node itself (R6.29).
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

use alloy::primitives::{Address, FixedBytes, U256};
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
    /// The epoch the keep-alive last let each route lapse in, so it says so once.
    #[serde(default)]
    pub skipped: BTreeMap<String, u64>,
    /// route key => epoch => the route's running sum per unit of stake (scaled by 1e36), as a decimal string.
    pub acc: BTreeMap<String, BTreeMap<u64, String>>,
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

/// The pool take `mine` UNB of stake can expect over the next window, in USDC: what a unit of stake earned on the route
/// over the last window (`acc_delta`, scaled by 1e36, in the USDC's units), times the stake, diluted by its own
/// arrival when it isn't counted yet (`counted` is the route's counted stake now).
pub fn expected_take(acc_delta: U256, mine: f64, counted: f64, counts: bool, usdc_decimals: u8) -> f64 {
    let per_unit = acc_delta.to_string().parse::<f64>().unwrap_or(0.0) / 1e36 * 1e18 / 10f64.powi(usdc_decimals as i32);
    let dilution = if counts || counted + mine <= 0.0 { 1.0 } else { counted / (counted + mine) };
    per_unit * mine * dilution
}

/// The running sum over the last window from the pass's snapshots: now's less the oldest kept in the window.
pub fn window_delta(snaps: Option<&BTreeMap<u64, String>>, now: u64, acc_now: U256) -> U256 {
    let Some(s) = snaps else { return U256::ZERO };
    let from = now.saturating_sub(chain::CHECK_EVERY);
    let old = s.range(from..now).next().and_then(|(_, v)| v.parse::<U256>().ok());
    old.map(|o| acc_now.saturating_sub(o)).unwrap_or(U256::ZERO)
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
/// pass, snapshots the staked routes' running sums and self-submits check lines whose window is closing.
pub async fn pass(node: &Node) {
    let Ok(keys) = node.key() else { return };
    let Ok(now) = chain::current_epoch(&node.chain).await else { return };
    let Ok(me) = chain::owner_address(keys) else { return };
    let budget = store::load_settings().auto_stake();
    // A node whose keys pay from the owner's wallet checks for the wallet (spec §76.2 item 2): the wallet stakes, not
    // this node's bond, so this node stakes nothing by use and leaves the wallet's stake to the wallet.
    if crate::agents::list().iter().any(|a| !a.revoked && a.pays_from().is_some()) {
        return;
    }
    let mut book = match load() {
        Ok(b) => b,
        Err(e) => return store::tell_once(&path(), &format!("staking: nothing is staked by itself until the stake book reads: {e}")),
    };
    reconcile(node, &mut book).await;
    // Snapshot each staked route's running sum once an epoch, for the keep-alive's expected take.
    for id in store::load_stakes() {
        let Ok(key) = chain::route_key(&id) else { continue };
        if let Ok(p) = chain::route_pool(&node.chain, key).await {
            let snaps = book.acc.entry(format!("{key:#x}")).or_default();
            snaps.entry(now).or_insert(p.acc.to_string());
            while snaps.len() > 2 * chain::CHECK_EVERY as usize {
                let first = *snaps.keys().next().unwrap();
                snaps.remove(&first);
            }
        }
    }
    if now > book.epoch && (budget > 0.0 || !book.stakes.is_empty()) {
        rebalance(node, &mut book, me, now, budget).await;
        book.epoch = now;
    }
    let _ = save(&book);
    self_submit(node, now).await;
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
    for (r, amount) in off {
        let note = match chain::unstake_route(&node.chain, keys, &r, amount).await {
            Ok(_) => {
                let left = book.stakes.get(&r).copied().unwrap_or(0.0) - amount;
                if left <= 0.0 {
                    book.stakes.remove(&r);
                } else {
                    book.stakes.insert(r.clone(), left);
                }
                format!("took {amount} UNB off; it cools before it can be staked again")
            }
            Err(e) => e,
        };
        activity(&format!("Verifying by use: route {r} is used less"), &note);
    }
    // Stake goes on only from free bond: the wallet's own UNB out of the bond.
    let mut free = chain::free_bond(&node.chain, keys).await.unwrap_or(0.0);
    for (r, amount) in on {
        let amount = amount.min(free).floor();
        if amount <= 0.0 {
            continue;
        }
        let note = match chain::stake_route(&node.chain, keys, &r, amount).await {
            Ok(_) => {
                free -= amount;
                *book.stakes.entry(r.clone()).or_default() += amount;
                format!("staked {amount} UNB, by its paid uses")
            }
            Err(e) => e,
        };
        activity(&format!("Verifying by use: route {r} is used"), &note);
    }
}

/// Submits, by the node itself, its own passed lines on staked routes whose claim window is in its last epoch, or whose
/// stake would lapse at the next close (§74.1 item 4), as checks through the court, each carrying its entry's signed
/// listing (R6.29): no payee can hold the check back. Lines the court won't count are left to the claim pass.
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
                let lapsing = chain::route_stake(&node.chain, keys, &format!("{route:#x}")).await.map(|s| s.lapse != 0 && s.lapse <= now + 1).unwrap_or(false);
                if e < now || lapsing {
                    due.push(entry);
                }
            }
            for entry in due {
                let Ok(listed) = share::listing_of(node, entry).await else { continue };
                if let Ok(Some(tx)) = chain::check_lines(&node.chain, keys, a.index, e, entry, &listed.proven.listing).await {
                    activity("Verifying by use: checked through this node's own lines", &tx);
                }
            }
        }
    }
}

fn activity(what: &str, note: &str) {
    store::log_activity(&store::Activity {
        at: store::now(),
        who: "verifier".into(),
        site: String::new(),
        what: what.into(),
        kind: "bond".into(),
        result: "done".into(),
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

/// Held for the whole of a pick (`verify`).
static VERIFYING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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
    let _one = VERIFYING.lock().await;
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
            stake_tx = Some(chain::stake_route(&node.chain, keys, &rk, more).await?);
        }
        book.picks.insert(rk.clone(), Pick { entry: entry.to_string(), amount: had + more.max(0.0) });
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

    /// The keep-alive pays a refresh fetch only when the next window's expected pool take beats the price.
    #[test]
    fn the_keep_alive_pays_only_when_the_pool_repays_it() {
        // A unit of stake earned 1e-6 USDC over the window (18-decimal USDC): 1e-6 * 1e36 / 1e18 per wei-unit.
        let delta = U256::from(10u128.pow(12)) * U256::from(10u128.pow(18));
        let take = expected_take(delta, 50_000.0, 50_000.0, true, 18);
        assert!((take - 0.05).abs() < 1e-9);
        assert!(take > 0.01, "repays a 0.01 fetch");
        assert!(expected_take(U256::ZERO, 50_000.0, 0.0, false, 18) == 0.0, "a quiet route repays nothing");
        let diluted = expected_take(delta, 50_000.0, 50_000.0, false, 18);
        assert!((diluted - 0.025).abs() < 1e-9, "stake not yet counted shares with what is");
        let snaps: BTreeMap<u64, String> = [(10, "100".to_string()), (12, "150".to_string())].into();
        assert_eq!(window_delta(Some(&snaps), 13, U256::from(400)), U256::from(300), "from the oldest in the window");
        assert_eq!(window_delta(None, 13, U256::from(400)), U256::ZERO);
    }
}
