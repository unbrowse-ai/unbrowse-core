//! Agent keys: what the owner authorises each to spend, and what each has spent this epoch.

use super::*;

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
    let p = ProviderBuilder::new().connect_http(url());
    LeanSettlement::new(d.settlement, &p).epoch().call().await.map_err(|e| e.to_string())
}
