//! Network route discovery and remote calls (Phase 3).
//!
//! When a local search finds nothing, the node first asks the peer network for the site the agent
//! named (`peers`), and otherwise queries the chain for entries other nodes listed, ranked by how
//! well they match the agent's words and by price, cheapest first: the role an index node plays.
//! A call to a network route goes through the holder node's HTTP API, paid by a signed voucher the
//! serving node verifies before running the route.
//!
//! Node ads live in a shared folder on devnet, standing in for each identity's ERC-8004 metadata
//! (`unbrowse.peerId`, `unbrowse.addrs`); on Arc they move on chain (`setMetadata`).

use std::collections::HashMap;
use std::path::PathBuf;

use alloy::primitives::{keccak256, Address, FixedBytes, Signature as PrimitiveSig};
use alloy::signers::SignerSync;
use serde::{Deserialize, Serialize};
use unbrowse_core::KeyStore;

use crate::{chain, store};

// ---- node discovery ----

/// Where nodes on this machine advertise their endpoints, so other nodes can find them.
pub fn network_dir() -> PathBuf {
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
    /// The node's peer ID in the peer network, once it has joined.
    #[serde(default)]
    pub peer_id: String,
    /// Where the node listens in the peer network.
    #[serde(default)]
    pub addrs: Vec<String>,
}

fn ad_path(address: &str) -> PathBuf {
    network_dir().join(format!("{}.json", address.to_lowercase().trim_start_matches("0x")))
}

/// Every node ad on this machine.
pub fn ads() -> Vec<NodeAd> {
    let Ok(dir) = std::fs::read_dir(network_dir()) else { return vec![] };
    dir.flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .map(|e| store::read_json::<NodeAd>(&e.path()))
        .filter(|ad| !ad.address.is_empty())
        .collect()
}

/// The ad of the node run by this address, if it has one.
pub fn ad_of(address: &str) -> Option<NodeAd> {
    let ad: NodeAd = store::read_json(&ad_path(address));
    Some(ad).filter(|a| !a.address.is_empty())
}

/// Announces this node's endpoint so other nodes on this machine can find it.
pub fn advertise(address: &str, port: u16, name: &str) -> Result<(), String> {
    std::fs::create_dir_all(network_dir()).map_err(|e| e.to_string())?;
    let addr = address.to_lowercase();
    let ad = NodeAd {
        address: addr.clone(),
        endpoint: format!("http://127.0.0.1:{port}"),
        name: name.into(),
        at: store::now(),
        ..Default::default()
    };
    store::write_json(&ad_path(&addr), &ad)
}

/// Adds the node's peer ID and listen addresses to its ad: on Arc, `setMetadata` with `unbrowse.peerId` and
/// `unbrowse.addrs` (R1.15).
pub fn advertise_peer(address: &str, peer_id: &str, addrs: &[String]) -> Result<(), String> {
    let mut ad = ad_of(address).ok_or("advertise the node first")?;
    ad.peer_id = peer_id.into();
    ad.addrs = addrs.to_vec();
    store::write_json(&ad_path(address), &ad)
}

/// Finds a node's HTTP endpoint by its on-chain address.
pub fn find_endpoint(address: &str) -> Option<String> {
    ad_of(address).map(|ad| ad.endpoint).filter(|e| !e.is_empty())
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

/// A signed authorization for one remote call: the calling node's agent proves it authorized the
/// payment for one entry at one fee.  The serving node verifies the signature and the agent's
/// authorization on chain before running the route.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Voucher {
    pub payer: String,
    pub agent: String,
    pub entry_id: String,
    pub amount: f64,
    pub epoch: u64,
    pub nonce: u64,
    pub signature: String,
}

fn voucher_hash(payer: &str, agent: &str, entry_id: &str, amount: f64, epoch: u64, nonce: u64) -> FixedBytes<32> {
    let msg = format!("unbrowse/remote-call\n{payer}\n{agent}\n{entry_id}\n{amount}\n{epoch}\n{nonce}");
    keccak256(msg.as_bytes())
}

/// Signs a voucher for a remote call using the agent's key.
pub fn sign_voucher(
    keys: &(dyn KeyStore + Sync),
    agent_index: u32,
    payer: &str,
    entry_id: &str,
    amount: f64,
    epoch: u64,
    nonce: u64,
) -> Result<Voucher, String> {
    let agent_key = chain::agent_signer(keys, agent_index)?;
    let agent_addr = format!("{:#x}", agent_key.address());
    let hash = voucher_hash(payer, &agent_addr, entry_id, amount, epoch, nonce);
    let sig = agent_key.sign_hash_sync(&hash).map_err(|e| e.to_string())?;
    Ok(Voucher {
        payer: payer.to_string(),
        agent: agent_addr,
        entry_id: entry_id.to_string(),
        amount,
        epoch,
        nonce,
        signature: format!("0x{}", hex::encode(sig.as_bytes())),
    })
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

/// Verifies a voucher's signature and returns the recovered agent address.
pub fn verify_voucher(v: &Voucher) -> Result<Address, String> {
    let hash = voucher_hash(&v.payer, &v.agent, &v.entry_id, v.amount, v.epoch, v.nonce);
    let recovered = recover_signer(&hash, &v.signature)?;
    let claimed: Address = v.agent.parse().map_err(|_| "bad agent address in voucher".to_string())?;
    if recovered != claimed {
        return Err("voucher signature doesn't match the claimed agent".into());
    }
    Ok(recovered)
}

/// Verifies the voucher's signature and checks the agent's authorization on chain.
pub async fn verify_voucher_on_chain(chain: &chain::Chain, v: &Voucher, entry_fee: f64) -> Result<(), String> {
    verify_voucher(v)?;

    if v.amount < entry_fee - 1e-9 {
        return Err(format!("voucher amount {} doesn't cover the fee {}", v.amount, entry_fee));
    }

    let payer: Address = v.payer.parse().map_err(|_| "bad payer address in voucher".to_string())?;
    let agent: Address = v.agent.parse().map_err(|_| "bad agent address in voucher".to_string())?;
    chain::check_agent(chain, payer, agent).await?;

    let epoch = chain::current_epoch(chain).await.unwrap_or(0);
    if v.epoch != epoch && v.epoch + 1 != epoch {
        return Err("voucher epoch is too old".into());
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
    let nonce = store::now();
    let me = chain::owner_address(keys)?;
    let payer = format!("{me:#x}");

    let entry_id: FixedBytes<32> = entry_id_hex.parse().map_err(|e| format!("bad entry id: {e}"))?;
    let (_, ev) = chain::entry_by_hash(chain, entry_id).await?.ok_or("the entry isn't on the chain")?;

    let voucher = sign_voucher(keys, agent_index, &payer, entry_id_hex, ev.fee, epoch, nonce)?;

    let body = serde_json::json!({ "inputs": inputs, "voucher": voucher });

    let client = unbrowse_learn::tls::client().build().map_err(|e| e.to_string())?;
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
