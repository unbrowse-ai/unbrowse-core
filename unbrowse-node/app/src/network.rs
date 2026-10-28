//! Network route discovery and remote calls (Phase 3).
//!
//! When a local search finds nothing, the node queries the chain for entries other nodes listed,
//! ranked by how well they match the agent's words and by price, cheapest first.  A call to a
//! network route goes through the holder node's HTTP API, paid by a signed voucher the serving
//! node verifies before running the route.
//!
//! Node discovery lives in a shared folder on devnet; on Arc it moves to on-chain ERC-8004
//! metadata (`setMetadata`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use alloy::primitives::{keccak256, Address, FixedBytes, Signature as PrimitiveSig, U256};
use alloy::signers::SignerSync;
use alloy::sol_types::{Eip712Domain, SolStruct};
use serde::{Deserialize, Serialize};
use unbrowse_core::KeyStore;

use crate::{chain, store};

// ---- node discovery ----

/// Where nodes on this machine advertise their endpoints, so other nodes can find them.
fn network_dir() -> PathBuf {
    std::env::var_os("UNBROWSE_NETWORK_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".unbrowse-network")
        })
}

/// What a node writes when it starts, so other nodes can reach it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NodeAd {
    pub address: String,
    pub endpoint: String,
    pub name: String,
    pub at: u64,
}

/// Announces this node's endpoint so other nodes on this machine can find it.
pub fn advertise(address: &str, port: u16, name: &str) -> Result<(), String> {
    let dir = network_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let addr = address.to_lowercase();
    let ad = NodeAd {
        address: addr.clone(),
        endpoint: format!("http://127.0.0.1:{port}"),
        name: name.into(),
        at: store::now(),
    };
    store::write_json(&dir.join(format!("{}.json", addr.trim_start_matches("0x"))), &ad)
}

/// Finds a node's HTTP endpoint by its on-chain address.
pub fn find_endpoint(address: &str) -> Option<String> {
    let dir = network_dir();
    let addr = address.to_lowercase();
    let clean = addr.trim_start_matches("0x");
    let ad: NodeAd = store::read_json(&dir.join(format!("{clean}.json")));
    Some(ad.endpoint).filter(|e| !e.is_empty())
}

// ---- network route search ----

/// A route available on the network from another node.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NetworkRoute {
    /// The entry's id on the chain (hex, `0x` prefix).
    pub entry_id: String,
    /// The domain the route serves.
    pub domain: String,
    /// What the route does, in the contributor's words.
    pub description: String,
    /// The contributor node's on-chain address (hex, `0x` prefix).
    pub contributor: String,
    /// The fee in UNB for one call.
    pub fee: f64,
}

fn words(s: &str) -> Vec<String> {
    s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 3).map(String::from).collect()
}

/// Searches the chain for live entries that match the query, excluding this node's own.
pub async fn search_network(chain: &chain::Chain, keys: &(dyn KeyStore + Sync), query: &str) -> Result<Vec<NetworkRoute>, String> {
    let me = chain::owner_address(keys)?;
    let entries = chain::listed_entries(chain).await?;
    let q = words(query);

    let mut scored: Vec<(usize, NetworkRoute)> = entries
        .into_iter()
        .filter(|e| e.live && e.contributor != me)
        .map(|e| {
            let hay = format!("{} {}", e.domain, e.description).to_lowercase();
            let score = q.iter().filter(|w| hay.contains(w.as_str())).count();
            let nr = NetworkRoute {
                entry_id: format!("{:#x}", e.entry_id),
                domain: e.domain,
                description: e.description,
                contributor: format!("{:#x}", e.contributor),
                fee: e.fee,
            };
            (score, nr)
        })
        .filter(|(n, _)| q.is_empty() || *n > 0)
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.fee.total_cmp(&b.1.fee)));
    Ok(scored.into_iter().map(|(_, r)| r).collect())
}

// ---- voucher signing and verification ----

alloy::sol! {
    /// One remote call an agent pays for, as EIP-712 typed data under Settlement's domain (`chain::domain`). It is
    /// its own type, so its signature can never be redeemed as a running voucher, nor a running voucher's passed off
    /// as one of these.
    struct RemoteCall {
        address payer;
        address agent;
        bytes32 entryId;
        uint256 amount;
        uint64 epoch;
        bytes32 nonce;
    }
}

/// A signed authorization for one remote call: the calling node's agent proves it authorized the
/// payment for one entry at one fee.  The serving node verifies the signature and the agent's
/// authorization on chain before running the route.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Voucher {
    pub payer: Address,
    pub agent: Address,
    pub entry_id: FixedBytes<32>,
    /// UNB in its smallest unit, as the contract counts it.
    pub amount: U256,
    pub epoch: u64,
    /// Unique per voucher, so the serving node can refuse one it has already run a call for.
    pub nonce: FixedBytes<32>,
    pub signature: String,
}

impl Voucher {
    fn signing_hash(&self, domain: &Eip712Domain) -> FixedBytes<32> {
        RemoteCall {
            payer: self.payer,
            agent: self.agent,
            entryId: self.entry_id,
            amount: self.amount,
            epoch: self.epoch,
            nonce: self.nonce,
        }
        .eip712_signing_hash(domain)
    }
}

/// A nonce no other voucher from this node carries: the clock in nanoseconds, the process and a counter, hashed.
fn fresh_nonce() -> FixedBytes<32> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let n = COUNT.fetch_add(1, Ordering::Relaxed);
    keccak256([&nanos.to_be_bytes()[..], &std::process::id().to_be_bytes(), &n.to_be_bytes()].concat())
}

/// Signs a voucher for a remote call using the agent's key, under `domain`.
pub fn sign_voucher(
    keys: &(dyn KeyStore + Sync),
    agent_index: u32,
    domain: &Eip712Domain,
    payer: Address,
    entry_id: FixedBytes<32>,
    amount: U256,
    epoch: u64,
) -> Result<Voucher, String> {
    let agent_key = chain::agent_signer(keys, agent_index)?;
    let mut v = Voucher {
        payer,
        agent: agent_key.address(),
        entry_id,
        amount,
        epoch,
        nonce: fresh_nonce(),
        signature: String::new(),
    };
    let sig = agent_key.sign_hash_sync(&v.signing_hash(domain)).map_err(|e| e.to_string())?;
    v.signature = format!("0x{}", hex::encode(sig.as_bytes()));
    Ok(v)
}

/// Recovers the signer's address from a message hash and a hex-encoded 65-byte signature.
fn recover_signer(hash: &FixedBytes<32>, sig_hex: &str) -> Result<Address, String> {
    let bytes = hex::decode(sig_hex.strip_prefix("0x").unwrap_or(sig_hex)).map_err(|e| format!("bad signature hex: {e}"))?;
    if bytes.len() != 65 {
        return Err(format!("signature must be 65 bytes, got {}", bytes.len()));
    }
    let v = bytes[64];
    let parity = if v >= 27 { (v - 27) != 0 } else { v != 0 };
    let sig = PrimitiveSig::from_bytes_and_parity(&bytes[..64], parity);
    sig.recover_address_from_prehash(hash).map_err(|e| format!("signature recovery: {e}"))
}

/// Verifies a voucher's signature under `domain` and returns the recovered agent address. A voucher signed for
/// another chain or another Settlement deployment recovers a different key, so it is refused.
pub fn verify_voucher(v: &Voucher, domain: &Eip712Domain) -> Result<Address, String> {
    let recovered = recover_signer(&v.signing_hash(domain), &v.signature)?;
    if recovered != v.agent {
        return Err("voucher signature doesn't match the claimed agent".into());
    }
    Ok(recovered)
}

/// The vouchers this node has run a call for, by agent and nonce, with the epoch each was for. Kept while the epoch
/// is still accepted, so a voucher pays for one call, not for every call it is resent with.
static SPENT: Mutex<Vec<(Address, FixedBytes<32>, u64)>> = Mutex::new(Vec::new());

/// Marks a voucher spent, unless it already was. Entries for epochs no longer accepted are dropped.
fn spend(v: &Voucher, epoch: u64) -> Result<(), String> {
    let mut spent = SPENT.lock().unwrap();
    spent.retain(|(_, _, e)| e + 1 >= epoch);
    if spent.iter().any(|(a, n, _)| *a == v.agent && *n == v.nonce) {
        return Err("this voucher has already paid for a call".into());
    }
    spent.push((v.agent, v.nonce, v.epoch));
    Ok(())
}

/// Verifies the voucher's signature, that it pays for `entry_id` at its fee, the agent's authorization on chain and
/// that the payer's deposit covers the fee, then marks it spent.
pub async fn verify_voucher_on_chain(chain: &chain::Chain, v: &Voucher, entry_id: FixedBytes<32>, entry_fee: f64) -> Result<(), String> {
    let d = chain.deployed()?;
    verify_voucher(v, &chain::domain(&d))?;

    if v.entry_id != entry_id {
        return Err("the voucher pays for another entry".into());
    }
    if v.amount < chain::unb(entry_fee) {
        return Err(format!("voucher amount {} doesn't cover the fee {}", chain::to_f(v.amount), entry_fee));
    }

    chain::check_agent(chain, v.payer, v.agent).await?;
    if chain::spendable(chain, v.payer).await? < v.amount {
        return Err("the payer's deposit doesn't cover the fee".into());
    }

    let epoch = chain::current_epoch(chain).await.unwrap_or(0);
    if v.epoch != epoch && v.epoch + 1 != epoch {
        return Err("voucher epoch is too old".into());
    }

    spend(v, epoch)
}

// ---- receipts for served calls ----

/// Checks a line a payer's agent sent for a call this node served, and keeps it to claim: the running voucher's
/// signature under Settlement's domain, the agent's authorization, the line's proof, that it passed, that it pays
/// one of this node's live entries, and at least that entry's fee.
pub async fn accept_receipt(chain: &chain::Chain, keys: &(dyn KeyStore + Sync), paid: &chain::PaidLine) -> Result<(), String> {
    let d = chain.deployed()?;
    let (v, l) = (paid.voucher(), paid.line());
    let signer = recover_signer(&chain::voucher_digest(&d, &v), &format!("0x{}", hex::encode(&paid.signature)))?;
    if signer != v.agent {
        return Err("the voucher isn't signed by its agent".into());
    }
    chain::check_agent(chain, v.payer, v.agent).await?;
    if !chain::proves(v.receiptsRoot, chain::line_leaf(&l), &paid.proof) {
        return Err("the line isn't in the voucher".into());
    }
    if !l.passed {
        return Err("only a passed line pays".into());
    }
    let me = chain::owner_address(keys)?;
    match chain::entry_by_hash(chain, l.entryId).await? {
        Some((contributor, e)) if contributor == me && e.live => {
            if l.amount < chain::unb(e.fee) {
                return Err(format!("the line pays {} UNB, under the fee of {}", chain::to_f(l.amount), e.fee));
            }
        }
        _ => return Err("the line pays no live entry of this node".into()),
    }
    chain::owe(paid.clone())
}

/// Sends the node that served a call the line paying for it, under the agent's latest running voucher.
pub async fn send_receipt(chain: &chain::Chain, keys: &(dyn KeyStore + Sync), agent_index: u32, epoch: u64, line: u64, server: &str) -> Result<(), String> {
    let endpoint = find_endpoint(server).ok_or_else(|| format!("can't reach the node at {server}"))?;
    let run = chain::running_voucher(chain, keys, agent_index, epoch).await?.ok_or("no receipt lines to send")?;
    let paid = chain::PaidLine::of(&run, line as usize).ok_or("no such receipt line")?;
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{endpoint}/v1/remote/receipt"))
        .json(&paid)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("sending the receipt: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("the serving node refused the receipt: {}", resp.text().await.unwrap_or_default()));
    }
    Ok(())
}

// ---- remote call (calling side) ----

/// Calls a route on a remote node, paid by the agent's voucher.
pub async fn call_remote(
    chain: &chain::Chain,
    keys: &(dyn KeyStore + Sync),
    agent_index: u32,
    entry_id_hex: &str,
    contributor: &str,
    inputs: HashMap<String, String>,
) -> Result<serde_json::Value, String> {
    let endpoint = find_endpoint(contributor).ok_or_else(|| format!("can't reach the node at {contributor}"))?;

    let epoch = chain::current_epoch(chain).await.unwrap_or(0);
    let me = chain::owner_address(keys)?;

    let entry_id: FixedBytes<32> = entry_id_hex.parse().map_err(|e| format!("bad entry id: {e}"))?;
    let (_, ev) = chain::entry_by_hash(chain, entry_id).await?.ok_or("the entry isn't on the chain")?;

    let domain = chain::domain(&chain.deployed()?);
    let voucher = sign_voucher(keys, agent_index, &domain, me, entry_id, chain::unb(ev.fee), epoch)?;

    let body = serde_json::json!({ "inputs": inputs, "voucher": voucher });

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{endpoint}/v1/remote/call/{entry_id_hex}"))
        .json(&body)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|e| format!("remote call: {e}"))?;

    if !resp.status().is_success() {
        let text = resp.text().await.unwrap_or_default();
        let msg = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(String::from))
            .unwrap_or(text);
        return Err(msg);
    }

    resp.json().await.map_err(|e| format!("bad response from remote node: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn domain(chain_id: u64, settlement: Address) -> Eip712Domain {
        chain::domain(&chain::Deployment { settlement, chain_id, ..Default::default() })
    }

    fn signed(d: &Eip712Domain) -> Voucher {
        let keys = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&keys).unwrap();
        let payer = chain::owner_address(&keys).unwrap();
        sign_voucher(&keys, 0, d, payer, FixedBytes::repeat_byte(7), chain::unb(0.5), 3).unwrap()
    }

    #[test]
    fn a_voucher_verifies_under_the_domain_it_was_signed_for() {
        let d = domain(5042, Address::repeat_byte(1));
        let v = signed(&d);
        assert_eq!(verify_voucher(&v, &d).unwrap(), v.agent);
    }

    #[test]
    fn a_voucher_signed_for_another_chain_is_refused() {
        let v = signed(&domain(5042002, Address::repeat_byte(1)));
        assert!(verify_voucher(&v, &domain(5042, Address::repeat_byte(1))).is_err());
    }

    #[test]
    fn a_voucher_signed_for_another_settlement_is_refused() {
        let v = signed(&domain(5042, Address::repeat_byte(1)));
        assert!(verify_voucher(&v, &domain(5042, Address::repeat_byte(2))).is_err());
    }

    #[test]
    fn a_voucher_whose_terms_were_changed_is_refused() {
        let d = domain(5042, Address::repeat_byte(1));
        let mut v = signed(&d);
        v.amount = chain::unb(5.0);
        assert!(verify_voucher(&v, &d).is_err(), "a raised amount");
        let mut v = signed(&d);
        v.entry_id = FixedBytes::repeat_byte(8);
        assert!(verify_voucher(&v, &d).is_err(), "another entry");
    }

    #[test]
    fn a_voucher_pays_for_one_call() {
        let d = domain(5042, Address::repeat_byte(1));
        let v = signed(&d);
        spend(&v, 3).unwrap();
        assert!(spend(&v, 3).is_err(), "resent");
        assert!(spend(&signed(&d), 3).is_ok(), "a fresh voucher from the same agent");
    }

    #[test]
    fn two_vouchers_signed_at_once_differ() {
        assert_ne!(fresh_nonce(), fresh_nonce());
    }
}
