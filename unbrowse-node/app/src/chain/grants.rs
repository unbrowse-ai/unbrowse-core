//! Agent keys: what the owner authorises each to spend, and what each has spent this epoch.

use alloy::primitives::Address;
use alloy::providers::Provider;
use unbrowse_core::KeyStore;

use crate::rpc::ProviderBuilder;
use crate::sync::Locked;
use super::gas::{as_signer, logs};
use super::{Chain, EPOCH, LeanSettlement, agent_signer, live, owner_signer, url};

pub async fn authorize(chain: &Chain, keys: &(dyn KeyStore + Sync), index: u32, cap: f64, expiry: u64) -> Result<String, String> {
    let d = chain.deployed()?;
    let agent = agent_signer(keys, index)?.address();
    let p = as_signer(owner_signer(keys)?).await?;
    let tx = send!(LeanSettlement::new(d.settlement, &p).authorizeAgent(agent, d.usdc_units(cap), expiry), "authorising the agent key");
    Ok(tx)
}

pub async fn revoke(chain: &Chain, keys: &(dyn KeyStore + Sync), index: u32) -> Result<String, String> {
    let d = chain.deployed()?;
    let agent = agent_signer(keys, index)?.address();
    let p = as_signer(owner_signer(keys)?).await?;
    let tx = send!(LeanSettlement::new(d.settlement, &p).revokeAgent(agent), "revoking the agent key");
    Ok(tx)
}

/// An agent key's grant as the chain has it: its cap a voucher epoch in USDC and its expiry in unix seconds (0 for
/// none); `None` for a key the wallet never granted, or revoked.
pub async fn agent_grant(chain: &Chain, keys: &(dyn KeyStore + Sync), index: u32) -> Result<Option<(f64, u64)>, String> {
    grant_of(chain, owner_signer(keys)?.address(), agent_signer(keys, index)?.address()).await
}

/// `payer`'s grant to `agent`, as `agent_grant` reads it: the owner's wallet's grant to one of this node's keys.
pub async fn grant_of(chain: &Chain, payer: Address, agent: Address) -> Result<Option<(f64, u64)>, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let a = LeanSettlement::new(d.settlement, &p).agentOf(payer, agent).call().await.map_err(|e| e.to_string())?;
    Ok((!a.capPerEpoch.is_zero() && !a.revoked).then(|| (d.usdc_f(a.capPerEpoch), a.expiry)))
}

/// The wallet agent `index`'s vouchers for `epoch` name as payer: the owner's wallet once it granted the key
/// (`agents::Agent::payers`, spec §76.1 item 1.7), else the node's own.
pub fn payer_of(keys: &(dyn KeyStore + Sync), index: u32, epoch: u64) -> Result<Address, String> {
    match crate::agents::payer_at(index, epoch) {
        Some(w) => Ok(w),
        None => Ok(owner_signer(keys)?.address()),
    }
}

/// The call the owner's wallet sends to grant agent key `agent` against its own deposit: `authorizeAgent`, to
/// Settlement. The node can't send it, since a grant is the payer's own (`msg.sender`).
pub fn authorize_call(chain: &Chain, agent: Address, cap: f64, expiry: u64) -> Result<(Address, alloy::primitives::Bytes), String> {
    use alloy::sol_types::SolCall;
    // A wallet's grant always runs out (§76.2 item 3): the owner renews it, never grants a key for good.
    if expiry == 0 {
        return Err("a wallet's grant needs an expiry".into());
    }
    let d = chain.deployed()?;
    let call = LeanSettlement::authorizeAgentCall { agent, capPerEpoch: d.usdc_units(cap), expiry };
    Ok((d.settlement, call.abi_encode().into()))
}

/// `payer`'s grant to `agent` in full: its cap in USDC, expiry, whether revoked, and what it has paid this epoch;
/// `None` for none.
pub async fn agent_terms(chain: &Chain, payer: Address, agent: Address) -> Result<Option<(f64, u64, bool, f64)>, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let a = LeanSettlement::new(d.settlement, &p).agentOf(payer, agent).call().await.map_err(|e| e.to_string())?;
    Ok((!a.capPerEpoch.is_zero()).then(|| (d.usdc_f(a.capPerEpoch), a.expiry, a.revoked, d.usdc_f(a.spentThisEpoch))))
}

/// The keys `payer` ever granted, from its `AgentAuthorized` events: the owner's wallet's keys on all its nodes.
pub async fn granted_by(chain: &Chain, payer: Address) -> Result<Vec<Address>, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let filter = alloy::rpc::types::Filter::new().address(d.settlement).event_signature(<LeanSettlement::AgentAuthorized as alloy::sol_types::SolEvent>::SIGNATURE_HASH).topic1(payer.into_word());
    let mut out: Vec<Address> = logs(&p, filter, chain.registry_from().unwrap_or(0), None).await?.iter().filter_map(|l| l.topics().get(2).map(|t| Address::from_word(*t))).collect();
    out.dedup();
    let mut seen = std::collections::HashSet::new();
    out.retain(|a| seen.insert(*a));
    Ok(out)
}

/// What the contract has paid under an agent key's vouchers for voucher epoch `epoch`, and the key's cap for that
/// epoch: the numbers a line filed under `epoch` is judged by when it is claimed (`claimedOf`, `termsFor`), which is
/// not always the epoch the chain is in by the time it is read.
pub async fn agent_spend(chain: &Chain, keys: &(dyn KeyStore + Sync), index: u32, epoch: u64) -> Result<(f64, f64), String> {
    let d = chain.deployed()?;
    let agent = agent_signer(keys, index)?.address();
    let me = payer_of(keys, index, epoch)?;
    let p = ProviderBuilder::new().connect_http(url());
    let s = LeanSettlement::new(d.settlement, &p);
    let a = s.agentOf(me, agent).call().await.map_err(|e| e.to_string())?;
    if a.capPerEpoch.is_zero() {
        return Ok((0.0, 0.0));
    }
    let spent = s.claimedOf(me, agent, epoch).call().await.map_err(|e| e.to_string())?;
    let terms = s.termsFor(me, agent, epoch).call().await.map_err(|e| e.to_string())?;
    Ok((d.usdc_f(spent), d.usdc_f(terms.capPerEpoch)))
}

pub async fn advance_day(chain: &Chain) -> Result<(), String> {
    if let Some(net) = chain.network() {
        return Err(format!("advancing a day moves a devnet's clock; {} keeps real time", net.name));
    }
    chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let _: serde_json::Value = p.raw_request("evm_increaseTime".into(), (EPOCH,)).await.map_err(|e| e.to_string())?;
    let _: serde_json::Value = p.raw_request("evm_mine".into(), ()).await.map_err(|e| e.to_string())?;
    Ok(())
}

pub async fn current_epoch(chain: &Chain) -> Result<u64, String> {
    let d = chain.deployed()?;
    if live().is_some() {
        if let Some(e) = EPOCH_SEEN.locked().as_ref().filter(|s| s.settlement == d.settlement && std::time::Instant::now() < s.until) {
            return Ok(e.epoch);
        }
    }
    let p = ProviderBuilder::new().connect_http(url());
    let s = LeanSettlement::new(d.settlement, &p);
    let epoch = s.epoch().call().await.map_err(|e| e.to_string())?;
    if live().is_some() {
        let length = s.epochLength().call().await.map_err(|e| e.to_string())?;
        if let Ok(Some(b)) = p.get_block_by_number(alloy::eips::BlockNumberOrTag::Latest).await {
            let hold = epoch_hold(epoch, length, b.header.timestamp);
            *EPOCH_SEEN.locked() = Some(EpochSeen { settlement: d.settlement, epoch, until: std::time::Instant::now() + hold });
        }
    }
    Ok(epoch)
}

/// The epoch last read from a live chain's Settlement, and until when it holds. `epoch()` is the block time over the
/// epoch's length, the same until the next boundary, and the node asked for it on nearly every pass of every loop:
/// about a quarter of an idle node's RPC requests, which a public RPC's rate limit spends on nothing. A devnet's time
/// is moved by hand, so its epoch is always read.
struct EpochSeen {
    settlement: Address,
    epoch: u64,
    until: std::time::Instant,
}

static EPOCH_SEEN: std::sync::Mutex<Option<EpochSeen>> = std::sync::Mutex::new(None);

/// How long an epoch read at chain time `now` holds: until `EPOCH_MARGIN` before the next boundary, and never more than
/// `EPOCH_HOLD_MAX`, so a chain whose clock jumps is read again soon.
fn epoch_hold(epoch: u64, length: u64, now: u64) -> std::time::Duration {
    const EPOCH_MARGIN: u64 = 5;
    const EPOCH_HOLD_MAX: u64 = 300;
    let next = epoch.saturating_add(1).saturating_mul(length);
    std::time::Duration::from_secs(next.saturating_sub(now).saturating_sub(EPOCH_MARGIN).min(EPOCH_HOLD_MAX))
}

#[cfg(test)]
mod epoch_tests {
    use super::*;

    /// An epoch read holds until a little before the next boundary, five minutes at most, and not at all at a boundary.
    #[test]
    fn an_epoch_read_holds_until_just_before_its_boundary() {
        let length = 3600;
        assert_eq!(epoch_hold(10, length, 10 * length + 100), std::time::Duration::from_secs(300), "far from the boundary: the cap");
        assert_eq!(epoch_hold(10, length, 11 * length - 65), std::time::Duration::from_secs(60), "a minute and five seconds left");
        assert_eq!(epoch_hold(10, length, 11 * length - 3), std::time::Duration::ZERO, "inside the margin: read every time");
        assert_eq!(epoch_hold(10, length, 11 * length + 10), std::time::Duration::ZERO, "past it");
    }
}
