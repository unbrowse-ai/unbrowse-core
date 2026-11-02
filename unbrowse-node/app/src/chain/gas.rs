//! Paying for writes: signers, the gas a write needs, the owner told when the node can't pay, and reading logs in
//! windows an RPC accepts, and the activity line each write leaves.

use super::*;

/// About what one of the node's ordinary writes takes: the gas below which the owner is told the node can't pay for
/// its writes (`gas_short`). Each write is still checked against its own estimate as it is sent (`short_of`), and a
/// claim is sized to what the node holds (`claim_fits`).
pub(crate) const WRITE_GAS: u64 = 1_000_000;
/// The gas deploying the tokens, the pool, seeding it and Settlement (with the DNSSEC verifier its constructor makes)
/// take together, with room: about 11.6 million on a local Anvil.
pub(super) const DEPLOY_GAS: u64 = 16_000_000;

/// A provider that signs as `signer`, paying its own gas. Nothing is checked ahead: each write checks its own gas as
/// it is sent (`rpc::mined!`).
pub(crate) async fn as_signer(signer: PrivateKeySigner) -> Result<impl Provider + WalletProvider<Wallet = crate::rpc::NodeWallet> + Clone, String> {
    paying(signer, 0).await
}

/// The same, once the signer can pay for `gas` ahead of the writes it is for (a deploy's several). On the devnet
/// Anvil's own cheat tops it up when it runs low; on a live network the gas is real and the signer's own, so one that
/// can't pay is told where to get it, and nothing is sent.
pub(super) async fn paying(signer: PrivateKeySigner, gas: u64) -> Result<impl Provider + WalletProvider<Wallet = crate::rpc::NodeWallet> + Clone, String> {
    let me = signer.address();
    let p = ProviderBuilder::new().wallet(signer).connect_http(url());
    let bal = p.get_balance(me).await.map_err(|e| e.to_string())?;
    match live() {
        Some(l) => {
            // The node's fee estimates go up to twice the gas price, so the balance must cover that.
            let price = p.get_gas_price().await.map_err(|e| e.to_string())?;
            let need = U256::from(price) * U256::from(gas) * U256::from(2u64);
            if bal < need {
                return Err(needs_gas(l.net, me, bal, need));
            }
        }
        // `UNBROWSE_DEVNET_NO_GAS=1` keeps the devnet from topping this node's key up: a wallet with no gas, as a test
        // of listing and earning without it (spec §76 item 2). Its writes then fail as they would on a live network.
        None if std::env::var("UNBROWSE_DEVNET_NO_GAS").is_ok_and(|v| v.trim() == "1") => {}
        None if bal < U256::from(10u64).pow(U256::from(17u64)) => {
            let _: serde_json::Value = p
                .raw_request("anvil_setBalance".into(), (me, U256::from(10u64).pow(U256::from(19u64))))
                .await
                .map_err(|e| e.to_string())?;
        }
        None => {}
    }
    Ok(p)
}

/// Whether `me` can pay for the write `call` on a live network: its own estimate, at twice the gas price the node's
/// fee estimates go up to. Checked as each write is sent (`rpc::mined!`), so a write is refused and the owner told where
/// to get gas only when it is that write the node can't pay for. A write whose
/// estimate fails is left to fail as it is sent, with the chain's own reason. Nothing is checked on the devnet, where
/// Anvil tops the signer up. What the node is short of, said as the owner is told it; `None` when it can pay.
pub(crate) async fn short_of<P, D>(call: &alloy::contract::CallBuilder<P, D>, me: Address) -> Result<Option<String>, String>
where
    P: Provider + Clone,
    D: alloy::contract::CallDecoder + Clone,
{
    let Some(l) = live() else { return Ok(None) };
    let Ok(gas) = call.clone().from(me).estimate_gas().await else { return Ok(None) };
    let p = &call.provider;
    let price = p.get_gas_price().await.map_err(|e| e.to_string())?;
    let need = U256::from(price) * U256::from(gas) * U256::from(2u64);
    let have = p.get_balance(me).await.map_err(|e| e.to_string())?;
    Ok((have < need).then(|| needs_gas(l.net, me, have, need)))
}

/// Whether the write `call` would go out now: the node can pay for it.
pub(crate) async fn can_send<P, D>(call: &alloy::contract::CallBuilder<P, D>, me: Address) -> Result<(), String>
where
    P: Provider + Clone,
    D: alloy::contract::CallDecoder + Clone,
{
    match short_of(call, me).await? {
        None => Ok(()),
        Some(short) => Err(short),
    }
}

/// What the node's key can't pay, on a live network: the gas it has and about what one write needs, when it has less.
/// `None` on the devnet, where Anvil tops the key up, and whenever it can pay. The same test `paying` makes before a
/// write, asked ahead so the node can say it once and wait rather than fail write after write.
pub async fn gas_short(keys: &(dyn KeyStore + Sync)) -> Result<Option<GasShort>, String> {
    let Some(l) = live() else { return Ok(None) };
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let have = p.get_balance(me).await.map_err(|e| e.to_string())?;
    let price = p.get_gas_price().await.map_err(|e| e.to_string())?;
    let need = U256::from(price) * U256::from(WRITE_GAS) * U256::from(2u64);
    Ok((have < need).then(|| GasShort { have: gas_f(have), need: gas_f(need), why: needs_gas(l.net, me, have, need), chain_id: l.net.chain_id }))
}

/// A key that can't pay a write on a live network.
#[derive(Clone, Debug, Serialize)]
pub struct GasShort {
    pub have: f64,
    pub need: f64,
    /// What the owner is told: how much, and where to get more.
    pub why: String,
    pub chain_id: u64,
}

/// What an address that can't pay a write's gas on a live network is told: how much it has, about how much the write
/// needs, and where it gets more. Arc's gas is USDC, 18 decimals at the native level.
pub(crate) fn needs_gas(net: &arc::Network, who: Address, have: U256, need: U256) -> String {
    let get = match net.faucet {
        Some(f) => format!("get {} USDC (its gas) for {who:#x} from {f}", net.name),
        None => format!("send USDC (its gas) to {who:#x} on {}", net.name),
    };
    format!("{who:#x} has {} USDC for gas on {} and a write needs about {}: {get}", gas_f(have), net.name, gas_f(need).max(0.000001))
}

/// The most blocks one `eth_getLogs` may span: Arc's RPC refuses a wider range, so a history longer than this is
/// read in windows of it.
pub(super) const LOG_WINDOW: u64 = 10_000;

/// Inclusive block windows covering `from..=to`, none wider than `LOG_WINDOW`.
pub(super) fn log_windows(from: u64, to: u64) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    let mut start = from;
    while start <= to {
        let end = start.saturating_add(LOG_WINDOW - 1).min(to);
        out.push((start, end));
        if end == u64::MAX {
            break;
        }
        start = end + 1;
    }
    out
}

/// Every `event` the Settlement contract logged from block `from` to `to` (the head when `None`), read in windows
/// the RPC accepts.
pub(super) async fn settlement_logs(
    p: &impl Provider,
    d: &Deployment,
    event: FixedBytes<32>,
    from: u64,
    to: Option<u64>,
) -> Result<Vec<alloy::rpc::types::Log>, String> {
    logs(p, alloy::rpc::types::Filter::new().address(d.settlement).event_signature(event), from, to).await
}

/// Every log `filter` matches from block `from` to `to` (the head when `None`), read in windows the RPC accepts. A
/// window refused because the RPC hasn't caught up with the head is retried after a backoff.
pub(crate) async fn logs(
    p: &impl Provider,
    filter: alloy::rpc::types::Filter,
    from: u64,
    to: Option<u64>,
) -> Result<Vec<alloy::rpc::types::Log>, String> {
    /// What a load-balanced RPC answers when the node it reached is behind the head.
    const BEHIND_HEAD: i64 = -32014;
    let to = match to {
        Some(t) => t,
        None => p.get_block_number().await.map_err(|e| e.to_string())?,
    };
    let mut out = Vec::new();
    for (start, end) in log_windows(from, to) {
        let filter = filter.clone().from_block(start).to_block(end);
        let mut tries = 0u32;
        loop {
            match p.get_logs(&filter).await {
                Ok(logs) => {
                    out.extend(logs);
                    break;
                }
                Err(e) if tries < 3 && e.as_error_resp().is_some_and(|r| r.code == BEHIND_HEAD) => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_millis(250 << tries)).await;
                }
                Err(e) => return Err(e.to_string()),
            }
        }
    }
    Ok(out)
}

pub(crate) fn log(what: &str, kind: &str, unb_amount: Option<f64>, tx: &str, note: Option<String>) {
    store::log_activity(&Activity {
        at: store::now(),
        who: "You".into(),
        site: "Settlement".into(),
        what: what.into(),
        kind: kind.into(),
        result: "done".into(),
        ms: None,
        unb: unb_amount,
        tx: Some(tx.into()),
        note,
    });
}
