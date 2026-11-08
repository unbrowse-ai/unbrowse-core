//! Stake positions the owner holds (`RoutePositions`, docs/STAKE-ROUTES.md rule 10): each an ERC-721 token with its own
//! wallet, the staker of record in `RouteStakes`, so every rule on stake applies to it unchanged. The node reads the
//! positions this wallet holds now and collects their fees; minting, adding, unstaking and selling them is for a later
//! phase of the app.

use alloy::primitives::{Address, U256};
use alloy::providers::{Provider, WalletProvider};
use serde::Serialize;
use unbrowse_core::KeyStore;

use crate::rpc::ProviderBuilder;
use super::amounts::unb_f;
use super::gas::{as_signer, log, logs};
use super::stake::{stakes_of};
use super::{Chain, Deployment, LeanSettlement, RoutePositions, RouteStakes, owner_signer, url};

/// One position this wallet holds: its token id, the route it stakes on, its wallet, its stake there (warm or not,
/// and whether any counts), the pool fees it has earned and not yet collected, the USDC its wallet holds to pay out,
/// and stake taken off and cooling until `cool_until`.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Position {
    pub id: u64,
    pub route: String,
    pub wallet: String,
    pub staked: f64,
    pub counts: bool,
    pub uncollected: f64,
    pub earned: f64,
    pub cooling: f64,
    pub cool_until: u64,
}

/// The route positions of this deployment, if it has them.
fn positions_at(d: &Deployment) -> Result<Address, String> {
    d.positions.ok_or_else(|| "this deployment has no route positions".to_string())
}

/// The ids of the tokens `owner` holds now, from the positions' `Transfer` events to it, each confirmed by `ownerOf`.
async fn held_ids(p: &impl Provider, at: Address, from: u64, owner: Address) -> Result<Vec<U256>, String> {
    use alloy::sol_types::SolEvent;
    let f = alloy::rpc::types::Filter::new().address(at).event_signature(RoutePositions::Transfer::SIGNATURE_HASH).topic2(owner.into_word());
    let rp = RoutePositions::new(at, p);
    let mut out = Vec::new();
    for l in logs(p, f, from, None).await? {
        let Ok(ev) = RoutePositions::Transfer::decode_log(&l.inner) else { continue };
        if out.contains(&ev.tokenId) {
            continue;
        }
        // Sold or burned since: `ownerOf` names another, or reverts for a burned token.
        if rp.ownerOf(ev.tokenId).call().await.ok() == Some(owner) {
            out.push(ev.tokenId);
        }
    }
    out.sort();
    Ok(out)
}

/// Every position this wallet holds, read from the chain. None on a deployment without route positions.
pub async fn positions(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<Vec<Position>, String> {
    positions_of(chain, owner_signer(keys)?.address()).await
}

/// Every position `me` holds.
pub async fn positions_of(chain: &Chain, me: Address) -> Result<Vec<Position>, String> {
    let d = chain.deployed()?;
    let Some(at) = d.positions else { return Ok(Vec::new()) };
    let p = ProviderBuilder::new().connect_http(url());
    let rp = RoutePositions::new(at, &p);
    let st = RouteStakes::new(stakes_of(&p, &d).await?, &p);
    let s = LeanSettlement::new(d.settlement, &p);
    let e = |e: alloy::contract::Error| e.to_string();
    let mut out = Vec::new();
    for id in held_ids(&p, at, d.block, me).await? {
        let pos = rp.positionOf(id).call().await.map_err(e)?;
        let v = st.stakeOf(pos.route, pos.wallet).call().await.map_err(e)?;
        let c = st.checkOf(pos.route, pos.wallet).call().await.map_err(e)?;
        out.push(Position {
            id: id.to::<u64>(),
            route: format!("{:#x}", pos.route),
            wallet: format!("{:#x}", pos.wallet),
            staked: unb_f(v.staked),
            counts: v.counted,
            uncollected: d.usdc_f(v.earned),
            earned: d.usdc_f(s.earnedOf(pos.wallet).call().await.map_err(e)?),
            cooling: unb_f(c.cool),
            cool_until: c.coolUntil,
        });
    }
    Ok(out)
}

/// Collects position `id`'s fees and sends this wallet all the USDC its position's wallet has earned
/// (`RoutePositions.collect`). Only the token's holder may. Answers the transaction, or `None` when there was nothing.
pub async fn collect_position(chain: &Chain, keys: &(dyn KeyStore + Sync), id: u64) -> Result<Option<String>, String> {
    let d = chain.deployed()?;
    let at = positions_at(&d)?;
    let p = as_signer(owner_signer(keys)?).await?;
    let rp = RoutePositions::new(at, &p);
    let call = rp.collect(U256::from(id));
    // Nothing to collect reverts (`Nothing`); not holding it reverts too (`NotHolder`).
    if let Err(e) = call.call().await {
        let held = rp.ownerOf(U256::from(id)).call().await.ok() == Some(p.default_signer_address());
        return if held { Ok(None) } else { Err(format!("this wallet doesn't hold position {id}: {e}")) };
    }
    let tx = send!(call, "collecting the position's fees");
    log("Collected a stake position's fees", "claim", None, &tx, Some(format!("Position {id}: paid in USDC to this wallet")));
    Ok(Some(tx))
}

/// Collects every position this wallet holds that has fees to collect or USDC to pay out. Answers the transactions.
pub async fn collect_positions(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<Vec<String>, String> {
    let mut txs = Vec::new();
    for pos in positions(chain, keys).await? {
        if pos.uncollected > 0.0 || pos.earned > 0.0 {
            if let Some(tx) = collect_position(chain, keys, pos.id).await? {
                txs.push(tx);
            }
        }
    }
    Ok(txs)
}
