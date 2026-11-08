//! Watchtowers for unclaimed lines (Lightning's, roadmap item 1, R3.28). A voucher for epoch e can be claimed only
//! through e + 1, and an agent's receipt lines live on its node, so a payer whose node is off for two epochs would
//! lose the contributor, the site and the server what its lines pay them. A claim is authorised by the payer agent's
//! signature on the voucher, not by who sends it, so:
//!
//! - **hand over**: as a stream grows, a node hands its signed running voucher and its passed, unclaimed lines
//!   (`chain::stream`) to watchtowers: the site's tower (`{site}/tower/v1`) on a live network, and `TOWERS` peers of
//!   distinct identities from its routing table over `/unbrowse/tower/1`. It hands a stream again only once it has
//!   changed, so a node stopped mid-epoch has already handed over every line it signed before it stopped.
//! - **hold**: every node is a watchtower for its peers. It checks what it is handed (`chain::check_stream`) and keeps
//!   it in a bounded store, `MAX_LINES` lines in all and `MAX_LINES_PER_PAYER` for any one payer; a node in light
//!   mode watches for no one.
//! - **claim**: a tower does nothing until the last stretch of a line's window (`due`, `TOWER_LEAD` before it closes),
//!   after the serving node's claim (once its lines are worth its gas) and the payer's backstop (half way through epoch
//!   e + 1, `chain::backstop_due`). Then it claims whatever is still unclaimed, from its own gas, and only when the gas is no more than the lines pay out.
//!   A line already claimed is seen spent and dropped without a transaction.
//!
//! A tower can only cause a claim to be made. It can't redirect a payment or change a line: the contract checks the
//! agent's signature and the line's proof, and pays the lines' own payees, never the submitter.

use std::sync::{Arc, Mutex};

use alloy::primitives::U256;
use unbrowse_net::{PeerId, Standing, Towers};

use crate::chain::{self, PaidLine, EPOCH};
use crate::rpc::ProviderBuilder;
use crate::store::{self, Activity};
use crate::{agents};
use crate::node::Node;
use crate::sync::Locked;

/// The site's watchtower on a live network, `{site}/tower/v1`: the first site the node knows (`link::sites`).
fn site_tower() -> Option<String> {
    crate::chain::live()?;
    Some(format!("{}/tower/v1", crate::link::sites()[0]))
}

/// Peers of distinct identities a node hands each stream to, besides the site's tower.
pub const TOWERS: usize = 2;
/// Lines a tower holds for others, in all and for any one payer: past either, a hand-over of new lines is refused and
/// its node hands them to another tower.
pub const MAX_LINES: usize = 4096;
pub const MAX_LINES_PER_PAYER: usize = 512;
/// Lines in one hand-over: well inside `unbrowse_net::MAX_HANDED_BYTES`, at about a kilobyte a line.
pub const PART: usize = 128;
/// How long before a line's window closes its towers claim it: the last quarter of the window's last epoch, which
/// leaves the serving node's claim and the payer's backstop (half way through that epoch) to go first.
pub const TOWER_LEAD: u64 = EPOCH / 4;

/// Whether a line of voucher epoch `epoch` is a tower's to claim at chain time `at`: in the last `TOWER_LEAD` of its
/// window, which closes as epoch `epoch + 2` begins.
pub fn due(epoch: u64, at: u64) -> bool {
    at >= epoch.saturating_add(2).saturating_mul(EPOCH).saturating_sub(TOWER_LEAD)
}

fn held_path() -> std::path::PathBuf {
    chain::dir().join("watching.json")
}

fn handed_path() -> std::path::PathBuf {
    chain::dir().join("handed.json")
}

/// One writer at a time for the tower's store.
static HELD: Mutex<()> = Mutex::new(());

fn lock() -> std::sync::MutexGuard<'static, ()> {
    HELD.locked()
}

/// The lines this node holds for other nodes' payers.
pub fn held() -> Result<Vec<PaidLine>, String> {
    store::read_json_strict(&held_path(), &unbrowse_files::WATCHING)
}

/// Keeps checked lines of one stream, in epoch `now`. A line already held is replaced by the same line under a newer
/// voucher (a larger total), which a claim can always use; lines whose window has closed are let go. New lines past
/// the store's bounds refuse the whole hand-over, and nothing is written.
fn keep(lines: Vec<PaidLine>, now: u64) -> Result<(), String> {
    let _one = lock();
    let mut all = held()?;
    all.retain(|o| o.epoch.saturating_add(1) >= now);
    let mut fresh: Vec<PaidLine> = Vec::new();
    for l in lines {
        match all.iter_mut().find(|o| chain::owed_key(o) == chain::owed_key(&l)) {
            Some(o) if l.cumulative >= o.cumulative => *o = l,
            Some(_) => {}
            None if !fresh.iter().any(|f| chain::owed_key(f) == chain::owed_key(&l)) => fresh.push(l),
            None => {}
        }
    }
    if let Some(payer) = fresh.first().map(|l| l.payer) {
        let theirs = all.iter().filter(|o| o.payer == payer).count();
        if all.len() + fresh.len() > MAX_LINES || theirs + fresh.len() > MAX_LINES_PER_PAYER {
            return Err("this tower holds as many lines as it keeps; hand them to another".into());
        }
    }
    all.extend(fresh);
    store::write_json(&held_path(), &unbrowse_files::WATCHING, &all)
}

/// Lets go of lines claimed or that can't be any more, leaving every other line, kept since or not.
fn forget(gone: &[(alloy::primitives::Address, alloy::primitives::Address, u64, U256)]) -> Result<(), String> {
    let _one = lock();
    let mut all = held()?;
    all.retain(|o| !gone.contains(&chain::owed_key(o)));
    store::write_json(&held_path(), &unbrowse_files::WATCHING, &all)
}

/// Checks lines a node handed this one and keeps them to claim if their payer doesn't.
pub async fn hold(chain: &chain::Chain, lines: Vec<PaidLine>) -> Result<(), String> {
    if lines.len() > PART {
        return Err(format!("a hand-over is at most {PART} lines"));
    }
    chain::check_stream(chain, &lines).await?;
    keep(lines, chain::current_epoch(chain).await?)
}

/// The node's side of `/unbrowse/tower/1`: what a peer hands it is one stream's lines, as JSON.
pub struct Watch(pub Arc<Node>);

impl Towers for Watch {
    async fn hold(&self, _from: PeerId, handed: &[u8]) -> Result<(), String> {
        // A node in light mode serves nothing for others (R1.11), watching included.
        if store::load_settings().light {
            return Err("a node in light mode watches for no one".into());
        }
        let lines: Vec<PaidLine> = serde_json::from_slice(handed).map_err(|e| format!("the hand-over doesn't read: {e}"))?;
        // A line paying one of this node's own listings is its receipt, handed over by a payer on another machine
        // (`network::hand_receipt`): it is kept to claim as the node's own, checked as a receipt is. The rest it
        // watches for its peers.
        let (own, others) = mine(lines, |entry| crate::listing::load_book(&self.0.chain).of_entry(entry).is_some());
        for paid in &own {
            crate::network::accept_receipt(&self.0.chain, self.0.keys.as_ref(), paid).await?;
        }
        if others.is_empty() {
            return Ok(());
        }
        hold(&self.0.chain, others).await
    }
}

/// The lines that pay one of this node's own listings (`is_mine`, by entry), and the rest.
fn mine(lines: Vec<PaidLine>, is_mine: impl Fn(alloy::primitives::FixedBytes<32>) -> bool) -> (Vec<PaidLine>, Vec<PaidLine>) {
    lines.into_iter().partition(|p| is_mine(p.line().entryId))
}

/// Whether claiming `lines` costs no more in gas, at `price` wei a unit, than they pay out: by the claim gas model,
/// one call per `CLAIM_BATCH` lines. A tower pays for a claim that isn't its own, so it never pays more than it saves.
fn worth(lines: &[PaidLine], price: u128, usdc: impl Fn(U256) -> f64) -> bool {
    let n = lines.len();
    let calls = n.div_ceil(chain::CLAIM_BATCH).max(1) as u64;
    let ls: Vec<_> = lines.iter().map(PaidLine::line).collect();
    let gas = chain::CLAIM_GAS.of(n, chain::earners(&ls)).saturating_add(chain::CLAIM_GAS.call.saturating_mul(calls - 1));
    let cost = chain::gas_f(U256::from(price) * U256::from(gas));
    cost <= lines.iter().map(|o| usdc(o.amount)).sum::<f64>()
}

/// `lines` split at epoch `now` into those whose window is open and the keys of those it closed on: no claim pays one of
/// the second, so it is let go, and never counted as paying for a claim's gas.
fn by_window(lines: Vec<PaidLine>, now: u64) -> (Vec<PaidLine>, Vec<(alloy::primitives::Address, alloy::primitives::Address, u64, U256)>) {
    let (open, closed): (Vec<_>, Vec<_>) = lines.into_iter().partition(|o| o.epoch.saturating_add(1) >= now);
    (open, closed.iter().map(chain::owed_key).collect())
}

/// Whether someone has claimed line `o` already, which pays this tower nothing to do again.
async fn spent(d: &chain::Deployment, o: &PaidLine) -> Result<bool, String> {
    let p = ProviderBuilder::new().connect_http(chain::url());
    let key = chain::spent_key(&o.voucher(), chain::line_leaf(&o.line()));
    chain::LeanSettlement::new(d.settlement, &p).spentLine(key).call().await.map_err(|e| e.to_string())
}

/// Claims the lines this node holds for others whose window is in its last stretch (`due`), or all of them when the
/// owner asks. Lines already claimed, or past their window, are let go, and neither counts toward what a claim is
/// worth: the tower pays the gas, and only an unclaimed line in its window pays anyone for it.
pub async fn claim_watched(node: &Node, when: chain::ClaimWhen) -> Result<Option<String>, String> {
    let all = held()?;
    if all.is_empty() {
        return Ok(None);
    }
    let d = node.chain.deployed()?;
    let at = chain::chain_time(&node.chain).await?;
    let (open, closed) = by_window(all, chain::current_epoch(&node.chain).await?);
    if !closed.is_empty() {
        forget(&closed)?;
    }
    let due: Vec<PaidLine> = open.into_iter().filter(|o| when == chain::ClaimWhen::Now || due(o.epoch, at)).collect();
    if due.is_empty() {
        return Ok(None);
    }
    if let chain::ClaimWhen::Worth(_) = when {
        // With none left to pay, the pass below sends nothing and lets the claimed lines go.
        let mut unclaimed = Vec::new();
        for o in &due {
            if !spent(&d, o).await? {
                unclaimed.push(o.clone());
            }
        }
        let price = crate::chain::gas_price(&ProviderBuilder::new().connect_http(chain::url())).await?;
        if !unclaimed.is_empty() && !worth(&unclaimed, price, |x| d.usdc_f(x)) {
            return Ok(None);
        }
    }
    let paid = chain::claim_for_others(&node.chain, node.key()?, due).await?;
    forget(&paid.gone.iter().copied().chain(paid.claimed.iter().map(chain::owed_key)).collect::<Vec<_>>())?;
    if let (None, Some(e)) = (&paid.tx, paid.failed) {
        return Err(e);
    }
    if let Some(tx) = &paid.tx {
        let n = paid.claimed.len();
        store::log_activity(&Activity {
            at: store::now(),
            who: "Node".into(),
            site: "Settlement".into(),
            what: format!("Claimed {n} line{} for payers whose nodes were away", if n == 1 { "" } else { "s" }),
            kind: "claim".into(),
            result: "done".into(),
            ms: None,
            unb: Some(paid.claimed.iter().map(|o| d.usdc_f(o.amount)).sum()),
            tx: Some(tx.clone()),
            note: Some("As their watchtower: the lines pay the payees they name, and this node only paid the gas".into()),
        });
    }
    Ok(paid.tx)
}

/// What this node last handed its towers of each stream: (agent, epoch, lines, voucher total).
pub(crate) type Mark = (u32, u64, usize, U256);

/// Hands every agent's stream for this epoch and the last to the node's towers, each once it has changed since it was
/// last handed over. Called once a pass of the claim loop, so the towers hold a stream within a minute of a line.
pub async fn hand_over(node: &Node) {
    let (Ok(keys), Ok(now)) = (node.key(), chain::current_epoch(&node.chain).await) else { return };
    let mut handed: Vec<Mark> = store::read_json(&handed_path(), &unbrowse_files::HANDED);
    let before = handed.len();
    handed.retain(|m| m.1.saturating_add(1) >= now);
    let mut changed = handed.len() != before;
    for a in agents::list() {
        for e in [now.saturating_sub(1), now] {
            let Ok(lines) = chain::stream(&node.chain, keys, a.index, e).await else { continue };
            let Some(first) = lines.first() else { continue };
            let mark = (a.index, e, lines.len(), first.cumulative);
            if handed.contains(&mark) {
                continue;
            }
            let (took, asked) = hand(node, &lines).await;
            if handed_to_all(took, asked) {
                handed.retain(|m| (m.0, m.1) != (a.index, e));
                handed.push(mark);
                changed = true;
            }
        }
    }
    if changed {
        let _ = store::write_json(&handed_path(), &unbrowse_files::HANDED, &handed);
    }
}

/// Whether a stream is handed for good: every tower asked took it. A node has towers so that one being away doesn't lose
/// the lines, so one taking them isn't enough, and a stream some tower missed goes again on the next pass (a tower that
/// took it already keeps it once).
fn handed_to_all(took: usize, asked: usize) -> bool {
    asked > 0 && took == asked
}

/// Hands one stream to every tower, in parts of `PART` lines. How many towers took all of it, and how many were asked.
async fn hand(node: &Node, lines: &[PaidLine]) -> (usize, usize) {
    let parts: Vec<Vec<u8>> = lines.chunks(PART).filter_map(|p| serde_json::to_vec(p).ok()).collect();
    let (mut took, mut asked) = (0, 0);
    if let Some(url) = site_tower() {
        asked += 1;
        let client = reqwest::Client::new();
        let mut all = true;
        for p in &parts {
            let sent = client.post(&url).header("content-type", "application/json").body(p.clone()).timeout(std::time::Duration::from_secs(30)).send().await;
            all &= sent.is_ok_and(|r| r.status().is_success());
        }
        took += usize::from(all);
    }
    if let Some(net) = node.net.get() {
        for peer in towers(net).await {
            asked += 1;
            let mut all = true;
            for p in &parts {
                all &= net.hand_over(peer, p.clone()).await.is_ok();
            }
            took += usize::from(all);
        }
    }
    (took, asked)
}

/// The peers a node hands its streams to: the first `TOWERS` in its routing table, nearest first, that count, one per
/// identity, so one owner's nodes are one tower.
async fn towers(net: &unbrowse_net::Net) -> Vec<PeerId> {
    let mut ids = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for (p, _) in net.table().await {
        if out.len() >= TOWERS {
            break;
        }
        if let Standing::Counts(id) = net.admit(p).await {
            if ids.insert(id) {
                out.push(p);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
