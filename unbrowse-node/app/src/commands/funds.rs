//! The owner's commands over money on the chain: the wallet, the deposit, stake, positions and claims.

use serde::Serialize;

use crate::node::{Node, St};
use crate::sync::Locked;
use crate::{agents, autostake, chain, link, money, watchtower};

#[derive(Serialize)]
pub(crate) struct ChainStatus {
    pub(crate) up: bool,
    pub(crate) error: Option<String>,
    pub(crate) rpc: String,
    /// `devnet`, or the live network the node runs on.
    pub(crate) network: String,
    pub(crate) deployment: Option<chain::Deployment>,
    /// A live network that answers but has no Settlement this node can use: payments aren't open there yet. Never on
    /// the devnet, whose contracts the node deploys itself.
    pub(crate) settlement_missing: bool,
    /// Whether payments work (`money::payments`): the windows show this, and work out nothing of their own.
    pub(crate) payments: &'static str,
}

pub(crate) fn chain_status(node: St) -> ChainStatus {
    let d = node.chain.deployment.locked().clone();
    let mut error = node.chain_error.locked().clone();
    let mut settlement_missing = false;
    let live = node.chain.network().is_some();
    let (network, rpc) = match node.chain.network() {
        Some(net) => {
            // On a live network the chain can be up with no Settlement to use yet: that is why the money is down.
            settlement_missing = error.is_none() && d.is_none();
            error = error.or_else(|| node.chain.deployed().err());
            (net.name.to_string(), chain::url().to_string())
        }
        None => (chain::DEVNET.to_string(), "Local devnet (Anvil)".into()),
    };
    let payments = money::payments(live, d.is_some(), settlement_missing, error.is_some());
    ChainStatus { up: d.is_some(), error, rpc, network, deployment: d, settlement_missing, payments }
}

pub(crate) async fn wallet(node: St<'_>) -> Result<chain::WalletView, String> {
    chain::wallet(&node.chain, node.key()?).await
}

pub(crate) fn with_activity(node: &Node, r: Result<String, String>) -> Result<String, String> {
    node.events.emit("activity", ());
    r
}

pub(crate) async fn faucet(node: St<'_>, amount: f64) -> Result<String, String> {
    with_activity(node, chain::faucet(&node.chain, node.key()?, amount).await)
}

pub(crate) async fn deposit(node: St<'_>, amount: f64) -> Result<String, String> {
    with_activity(node, chain::deposit(&node.chain, node.key()?, amount).await)
}

pub(crate) async fn request_withdraw(node: St<'_>, amount: f64) -> Result<String, String> {
    with_activity(node, chain::request_withdraw(&node.chain, node.key()?, amount).await)
}

pub(crate) async fn withdraw(node: St<'_>) -> Result<String, String> {
    // The owner's linked wallet, once confirmed, is where withdrawals go: earnings never wait at the node's own address.
    let to = link::payout(node).await?;
    with_activity(node, chain::withdraw_to(&node.chain, node.key()?, to).await)
}

pub(crate) async fn withdraw_earned(node: St<'_>) -> Result<String, String> {
    let to = link::payout(node).await?;
    let tx = chain::withdraw_earned_to(&node.chain, node.key()?, to).await?;
    node.events.emit("activity", ());
    Ok(tx.unwrap_or_default())
}

pub(crate) async fn stake_route(node: St<'_>, id: String, amount: f64) -> Result<String, String> {
    with_activity(node, chain::stake_route(&node.chain, node.key()?, &id, amount).await)
}

pub(crate) async fn unstake_route(node: St<'_>, id: String, amount: f64) -> Result<String, String> {
    with_activity(node, chain::unstake_route(&node.chain, node.key()?, &id, amount).await)
}

pub(crate) async fn collect_pool(node: St<'_>, id: String) -> Result<String, String> {
    with_activity(node, chain::collect_pool(&node.chain, node.key()?, &id).await)
}

pub(crate) async fn release_route(node: St<'_>, id: String) -> Result<String, String> {
    with_activity(node, chain::release_route(&node.chain, node.key()?, &id).await)
}

/// The routes and entries this wallet backs, and the risk of backing them (spec §74.1 item 5).
pub(crate) async fn backing(node: St<'_>) -> Result<autostake::Backing, String> {
    autostake::backing(node).await
}

pub(crate) async fn withdraw_unb(node: St<'_>) -> Result<String, String> {
    with_activity(node, chain::withdraw_unb(&node.chain, node.key()?).await)
}

pub(crate) async fn positions(node: St<'_>) -> Result<Vec<chain::Position>, String> {
    chain::positions(&node.chain, node.key()?).await
}

pub(crate) async fn collect_position(node: St<'_>, id: u64) -> Result<String, String> {
    let tx = chain::collect_position(&node.chain, node.key()?, id).await?;
    node.events.emit("activity", ());
    Ok(tx.unwrap_or_default())
}

pub(crate) async fn advance_day(node: St<'_>) -> Result<(), String> {
    chain::advance_day(&node.chain).await
}

/// Claims every agent's passed lines for this epoch and the last (the claim window is one epoch), and the lines other
/// nodes' agents sent for calls this node served, and those it holds as a watchtower: now, when the owner asks, or once
/// they are worth their gas, as the claim loop does (`chain::ClaimWhen`), then the burn batch if this epoch's is due
/// (`chain::burn_batch`), and then buys UNB for the bounties of routes whose income waited for stake
/// (`chain::fund_bounties`). One claim that fails
/// doesn't hold up the others: each is tried, and the first failure is reported after.
pub(crate) async fn claim_all(node: &Node, when: chain::ClaimWhen) -> Result<u32, String> {
    let epoch = chain::current_epoch(&node.chain).await?;
    let mut n = 0;
    let mut failed = None;
    let mut count = |r: Result<Option<String>, String>| match r {
        Ok(Some(_)) => n += 1,
        Ok(None) => {}
        Err(e) => {
            failed.get_or_insert(e);
        }
    };
    for a in agents::list() {
        for e in [epoch.saturating_sub(1), epoch] {
            count(chain::claim(&node.chain, node.key()?, a.index, e, when).await);
        }
    }
    count(chain::claim_owed(&node.chain, node.key()?, when).await);
    // The lines this node holds as a watchtower for payers whose nodes are away, in the last stretch of their window.
    count(watchtower::claim_watched(node, when).await);
    // The burn batch is no claim, so it isn't counted, but its failure is said like one.
    if let Err(e) = chain::burn_batch(&node.chain, node.key()?, when).await {
        failed.get_or_insert(e);
    }
    // Income a route earned while no stake counted there goes to its bounty (docs/STAKE-ROUTES.md rule 6).
    if let Err(e) = chain::fund_bounties(&node.chain, node.key()?, when).await {
        failed.get_or_insert(e);
    }
    if n > 0 {
        node.events.emit("activity", ());
    }
    failed.map_or(Ok(n), Err)
}

/// The owner's claim: every line that can be paid goes now, worth its gas or not.
pub(crate) async fn claim_now(node: St<'_>) -> Result<u32, String> {
    claim_all(node, chain::ClaimWhen::Now).await
}

pub(crate) async fn board(node: St<'_>) -> Result<Vec<chain::BoardRow>, String> {
    chain::board(&node.chain).await
}
