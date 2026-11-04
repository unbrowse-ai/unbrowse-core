//! The owner's commands on the chain: its status, the wallet and deposit, the bond, route stakes and delegation,
//! fraud proofs and votes, and what the chain says of each route and agent.

use std::sync::Arc;

use serde::Serialize;

use crate::sync::Locked;
use crate::node::Node;
use crate::node::market::with_activity;
use crate::{agents, autostake, chain, link, peers, store};

#[derive(Serialize)]
pub(crate) struct ChainStatus {
    up: bool,
    error: Option<String>,
    rpc: String,
    /// `devnet`, or the live network the node runs on.
    network: String,
    deployment: Option<chain::Deployment>,
    /// A live network that answers but has no Settlement this node can use: payments aren't open there yet. Never on
    /// the devnet, whose contracts the node deploys itself.
    settlement_missing: bool,
}

pub(crate) fn chain_status(node: &Arc<Node>) -> ChainStatus {
    let d = node.chain.deployment.locked().clone();
    let mut error = node.chain_error.locked().clone();
    let mut settlement_missing = false;
    let (network, rpc) = match node.chain.network() {
        Some(net) => {
            // On a live network the chain can be up with no Settlement to use yet: that is why the money is down.
            settlement_missing = error.is_none() && d.is_none();
            error = error.or_else(|| node.chain.deployed().err());
            (net.name.to_string(), chain::url().to_string())
        }
        None => (chain::DEVNET.to_string(), "Local devnet (Anvil)".into()),
    };
    ChainStatus { up: d.is_some(), error, rpc, network, deployment: d, settlement_missing }
}

pub(crate) async fn wallet(node: &Arc<Node>) -> Result<chain::WalletView, String> {
    chain::wallet(&node.chain, node.key()?).await
}

pub(crate) async fn faucet(node: &Arc<Node>, amount: f64) -> Result<String, String> {
    with_activity(node, chain::faucet(&node.chain, node.key()?, amount).await)
}

pub(crate) async fn deposit(node: &Arc<Node>, amount: f64) -> Result<String, String> {
    with_activity(node, chain::deposit(&node.chain, node.key()?, amount).await)
}

pub(crate) async fn request_withdraw(node: &Arc<Node>, amount: f64) -> Result<String, String> {
    with_activity(node, chain::request_withdraw(&node.chain, node.key()?, amount).await)
}

/// The owner's linked wallet, where withdrawals go: earnings never wait at the node's own address.
pub(crate) fn payout_wallet(node: &Arc<Node>) -> Option<alloy::primitives::Address> {
    link::signed_in(node).and_then(|l| l.owner.parse().ok())
}

pub(crate) async fn withdraw(node: &Arc<Node>) -> Result<String, String> {
    with_activity(node, chain::withdraw_to(&node.chain, node.key()?, payout_wallet(node)).await)
}

pub(crate) async fn withdraw_vested(node: &Arc<Node>) -> Result<String, String> {
    let tx = chain::withdraw_vested_to(&node.chain, node.key()?, payout_wallet(node)).await?;
    node.events.emit("activity", ());
    Ok(tx.unwrap_or_default())
}

pub(crate) async fn post_bond(node: &Arc<Node>, amount: f64) -> Result<String, String> {
    with_activity(node, chain::post_bond(&node.chain, node.key()?, amount).await)
}

pub(crate) async fn request_unbond(node: &Arc<Node>, amount: f64) -> Result<String, String> {
    with_activity(node, chain::request_unbond(&node.chain, node.key()?, amount).await)
}

pub(crate) async fn stake_route(node: &Arc<Node>, id: String, amount: f64) -> Result<String, String> {
    with_activity(node, chain::stake_route(&node.chain, node.key()?, &id, amount).await)
}

pub(crate) async fn unstake_route(node: &Arc<Node>, id: String, amount: f64) -> Result<String, String> {
    with_activity(node, chain::unstake_route(&node.chain, node.key()?, &id, amount).await)
}

pub(crate) async fn collect_pool(node: &Arc<Node>, id: String) -> Result<String, String> {
    with_activity(node, chain::collect_pool(&node.chain, node.key()?, &id).await)
}

pub(crate) async fn release_route(node: &Arc<Node>, id: String) -> Result<String, String> {
    with_activity(node, chain::release_route(&node.chain, node.key()?, &id).await)
}

pub(crate) async fn delegate(node: &Arc<Node>, wallet: String, amount: f64) -> Result<String, String> {
    with_activity(node, chain::delegate(&node.chain, node.key()?, &wallet, amount).await)
}

pub(crate) async fn undelegate(node: &Arc<Node>, wallet: String, amount: f64) -> Result<String, String> {
    with_activity(node, chain::undelegate(&node.chain, node.key()?, &wallet, amount).await)
}

pub(crate) async fn withdraw_exit(node: &Arc<Node>, wallet: String) -> Result<String, String> {
    with_activity(node, chain::withdraw_exit(&node.chain, node.key()?, &wallet).await)
}

pub(crate) async fn set_commission(node: &Arc<Node>, percent: f64) -> Result<String, String> {
    with_activity(node, chain::set_commission(&node.chain, node.key()?, percent).await)
}

pub(crate) async fn collect_delegation(node: &Arc<Node>, wallet: String) -> Result<String, String> {
    with_activity(node, chain::collect_delegation(&node.chain, node.key()?, &wallet).await)
}

pub(crate) async fn delegation(node: &Arc<Node>, wallet: String) -> Result<chain::Delegation, String> {
    chain::delegation(&node.chain, node.key()?, &wallet).await
}

/// The routes and entries this wallet backs, and the risk of backing them (spec §74.1 item 5).
pub(crate) async fn backing(node: &Arc<Node>) -> Result<autostake::Backing, String> {
    autostake::backing(node).await
}

pub(crate) async fn fraud_commit(node: &Arc<Node>, proof: chain::ProofListings) -> Result<FraudCommitted, String> {
    let (tx, pair) = chain::fraud_commit(&node.chain, node.key()?, &proof).await?;
    Ok(FraudCommitted { tx: with_activity(node, Ok(tx))?, pair })
}

#[derive(Serialize)]
pub(crate) struct FraudCommitted {
    tx: String,
    pair: String,
}

pub(crate) async fn fraud_reveal(node: &Arc<Node>, proof: chain::ProofListings) -> Result<String, String> {
    with_activity(node, chain::fraud_reveal(&node.chain, node.key()?, &proof).await)
}

pub(crate) async fn register_backers(node: &Arc<Node>, id: String) -> Result<u32, String> {
    chain::register_backers(&node.chain, node.key()?, &id).await
}

pub(crate) async fn fraud_close(node: &Arc<Node>, pair: String, id: String) -> Result<String, String> {
    with_activity(node, chain::fraud_close(&node.chain, node.key()?, &pair, &id).await)
}

pub(crate) async fn mark_broken(node: &Arc<Node>, id: String, version: u64) -> Result<String, String> {
    with_activity(node, chain::mark_broken(&node.chain, node.key()?, &id, version).await)
}

#[derive(Serialize)]
pub(crate) struct VoteCommitted {
    tx: String,
    salt: String,
}

pub(crate) async fn vote_commit(node: &Arc<Node>, pair: String, accidental: bool) -> Result<VoteCommitted, String> {
    let (tx, salt) = chain::vote_commit(&node.chain, node.key()?, &pair, accidental).await?;
    Ok(VoteCommitted { tx, salt })
}

pub(crate) async fn vote_reveal(node: &Arc<Node>, pair: String, accidental: bool, salt: String) -> Result<String, String> {
    chain::vote_reveal(&node.chain, node.key()?, &pair, accidental, &salt).await
}

pub(crate) async fn unbond(node: &Arc<Node>) -> Result<String, String> {
    with_activity(node, chain::unbond(&node.chain, node.key()?).await)
}

#[derive(Serialize)]
pub(crate) struct LeftNetwork {
    tx: String,
    /// The epoch the whole bond comes back in.
    back_at: u64,
}

/// The owner stops listing for good: every route stops being shared and spread, every route stake is taken off, and the
/// wallet leaves (R6.14), so its whole bond comes back `claims.unbond` epochs later, collected by the node then.
pub(crate) async fn leave_network(node: &Arc<Node>) -> Result<LeftNetwork, String> {
    let (tx, back_at) = chain::leave(&node.chain, node.key()?).await?;
    for r in store::load_routes().into_iter().filter(|r| r.listing.as_ref().is_some_and(|l| l.live)) {
        store::update_route(&r.id, |r| {
            r.share = Some(false);
            if let Some(l) = r.listing.as_mut() {
                l.live = false;
            }
        })?;
    }
    peers::listings_changed();
    node.events.emit("activity", ());
    Ok(LeftNetwork { tx, back_at })
}

pub(crate) async fn advance_day(node: &Arc<Node>) -> Result<(), String> {
    chain::advance_day(&node.chain).await
}

#[derive(Serialize)]
pub(crate) struct RouteChain {
    id: String,
    listed: bool,
    live: bool,
    fee: f64,
    held: bool,
    /// This node's stake on the route (R6.24 to R6.27): UNB staked, whether it counts, USDC earned to collect, the epoch
    /// of its last check and the one it lapses at, and stake taken off and still cooling.
    staked: f64,
    stake_counts: bool,
    pool_earned: f64,
    last_check: u64,
    lapse: u64,
    cooling: f64,
}

/// What the chain says about each route: listed, its fee, held by this node, and this node's stake on it.
pub(crate) async fn routes_on_chain(node: &Arc<Node>) -> Result<Vec<RouteChain>, String> {
    let mut out = Vec::new();
    let me = chain::owner_address(node.key()?)?;
    for r in store::load_routes() {
        let entry = r.listing.as_ref().map(|l| l.entry_id.clone()).or_else(|| r.fetched.as_ref().map(|f| f.entry_id.clone()));
        let id = entry.as_deref().and_then(|e| e.parse::<alloy::primitives::FixedBytes<32>>().ok());
        let e = match id {
            Some(id) => chain::entry_by_hash(&node.chain, id).await?.map(|(_, e)| e),
            None => None,
        };
        let held = match &entry {
            Some(x) => chain::is_holding(&node.chain, me, x).await.unwrap_or(false),
            None => false,
        };
        let st = chain::route_stake(&node.chain, node.key()?, &r.id).await.unwrap_or_default();
        out.push(RouteChain {
            id: r.id,
            listed: e.is_some(),
            live: e.as_ref().is_some_and(|e| e.live),
            fee: e.map(|e| e.fee).unwrap_or(0.0),
            held,
            staked: st.staked,
            stake_counts: st.counts,
            pool_earned: st.earned,
            last_check: st.last_check,
            lapse: st.lapse,
            cooling: st.cooling,
        });
    }
    Ok(out)
}

#[derive(Serialize)]
pub(crate) struct AgentSpend {
    index: u32,
    spent: f64,
    cap: f64,
}

pub(crate) async fn agents_spend(node: &Arc<Node>) -> Result<Vec<AgentSpend>, String> {
    let mut out = Vec::new();
    let epoch = chain::current_epoch(&node.chain).await?;
    for a in agents::list() {
        if let Ok((spent, cap)) = chain::agent_spend(&node.chain, node.key()?, a.index, epoch).await {
            out.push(AgentSpend { index: a.index, spent, cap });
        }
    }
    Ok(out)
}

pub(crate) async fn board(node: &Arc<Node>) -> Result<Vec<chain::BoardRow>, String> {
    chain::board(&node.chain).await
}
