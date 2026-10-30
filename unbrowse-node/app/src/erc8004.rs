//! The node's ERC-8004 identity (R1.14–R1.16): one identity per wallet, registered once in Arc's IdentityRegistry.
//! Its metadata says where the owner's nodes are, which is how other nodes find them and decide they count (R1.15,
//! spec §53).
//!
//! R1.15 names the metadata keys; how their values are written is set here. `unbrowse.peerId` is a JSON array of
//! peer IDs, one per node, at the node's index; `unbrowse.addrs` is the matching array of address lists;
//! `unbrowse.version` is the client's version; `unbrowse.registeredAt` is the block the identity was registered in.
//! The last is a pointer, never trusted: a reader finds the identity's `Registered` event in that very block, and that
//! block's hash is the anchor that fixes where the identity's nodes sit (`unbrowse_net::position`). Nobody could know
//! it while choosing keys, and the identity can't move it.

use alloy::primitives::{keccak256, Address, B256, U256};
use alloy::providers::{Provider, ProviderBuilder};
use alloy::rpc::types::Filter;
use alloy::sol;
use alloy::sol_types::SolEvent;
use serde::{Deserialize, Serialize};
use unbrowse_core::KeyStore;
use unbrowse_net::{Identity, Multiaddr, PeerId, Registry};

use crate::{arc, chain, store};

sol! {
    #[sol(rpc)]
    interface IdentityRegistry {
        function register(string agentURI) external returns (uint256 agentId);
        function setAgentURI(uint256 agentId, string newURI) external;
        function setMetadata(uint256 agentId, string metadataKey, bytes metadataValue) external;
        function getMetadata(uint256 agentId, string metadataKey) external view returns (bytes);
        function tokenURI(uint256 tokenId) external view returns (string);
        function ownerOf(uint256 tokenId) external view returns (address);
        event Registered(uint256 indexed agentId, string agentURI, address indexed owner);
        event MetadataSet(uint256 indexed agentId, string indexed indexedMetadataKey, string metadataKey, bytes metadataValue);
    }
}

pub const PEER_ID: &str = "unbrowse.peerId";
pub const ADDRS: &str = "unbrowse.addrs";
pub const VERSION: &str = "unbrowse.version";
pub const REGISTERED_AT: &str = "unbrowse.registeredAt";

/// The owner's identity on one chain.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Registration {
    pub chain_id: u64,
    pub registry: String,
    pub owner: String,
    /// The identity, as the decimal `agentId`.
    pub agent_id: String,
    pub block: u64,
    /// The hash of the block the identity was registered in.
    pub anchor: B256,
}

/// Where the owner's identity on this chain is kept. A devnet that forks Arc testnet has its chain ID and registry
/// address, so an identity on a live network is kept apart from the devnet's: the fork's is unknown to the network.
fn saved_path(chain: &chain::Chain, owner: Address) -> std::path::PathBuf {
    let name = format!("erc8004-{owner:#x}.json");
    match chain.network() {
        Some(net) => store::home().join(net.name).join(name),
        None => store::home().join(name),
    }
}

/// The ERC-8004 registry of the chain the node is on, if it has one: an Arc network, or a devnet that forks one.
pub fn registry_of(chain: &chain::Chain) -> Option<&'static arc::Network> {
    chain.chain_id().ok().and_then(arc::by_chain_id)
}

/// The owner's identity on this chain, registering it the first time. The registration file is filled in once the
/// node knows its peer ID (`publish`).
pub async fn ensure(chain: &chain::Chain, keys: &(dyn KeyStore + Sync), name: &str) -> Result<Registration, String> {
    let chain_id = chain.chain_id()?;
    let net = arc::by_chain_id(chain_id).ok_or("this chain has no ERC-8004 registry")?;
    let signer = chain::owner_signer(keys)?;
    let owner = signer.address();
    let saved: Registration = store::read_json(&saved_path(chain, owner));
    if saved.chain_id == chain_id && saved.registry == format!("{:#x}", net.identity) && !saved.agent_id.is_empty() {
        return Ok(saved);
    }
    // A chain that only says it is an Arc network (an RPC that isn't one) has no registry to register in.
    if provider().get_code_at(net.identity).await.map_err(|e| e.to_string())?.is_empty() {
        return Err(format!("there's no ERC-8004 registry at {:#x} on this chain", net.identity));
    }
    let p = chain::as_signer(signer).await?;
    let reg = IdentityRegistry::new(net.identity, &p);
    let uri = registration_file(name, None);
    let receipt = reg
        .register(uri)
        .send()
        .await
        .map_err(|e| format!("registering the identity: {e}"))?
        .get_receipt()
        .await
        .map_err(|e| format!("registering the identity: {e}"))?;
    if !receipt.status() {
        return Err("registering the identity was reverted".into());
    }
    let event = receipt
        .inner
        .logs()
        .iter()
        .find_map(|l| IdentityRegistry::Registered::decode_log(&l.inner).ok())
        .ok_or("the registry didn't say which identity it made")?;
    let block = receipt.block_number.ok_or("no block for the registration")?;
    let anchor = receipt.block_hash.ok_or("no block hash for the registration")?;
    let agent_id = event.agentId;
    let tx = reg.setMetadata(agent_id, REGISTERED_AT.into(), block.to_string().into_bytes().into());
    tx.send().await.map_err(|e| e.to_string())?.get_receipt().await.map_err(|e| e.to_string())?;
    let r = Registration {
        chain_id,
        registry: format!("{:#x}", net.identity),
        owner: format!("{owner:#x}"),
        agent_id: agent_id.to_string(),
        block,
        anchor,
    };
    store::write_json(&saved_path(chain, owner), &r)?;
    Ok(r)
}

/// The ERC-8004 registration file, as a data URI: the identity's name, its node's libp2p endpoint once it has one,
/// and the trust models it supports (R1.15).
fn registration_file(name: &str, libp2p: Option<&str>) -> String {
    let services: Vec<serde_json::Value> =
        libp2p.map(|e| serde_json::json!({ "name": "libp2p", "endpoint": e })).into_iter().collect();
    let file = serde_json::json!({
        "type": "https://eips.ethereum.org/EIPS/eip-8004#registration-v1",
        "name": name,
        "services": services,
        "supportedTrust": ["reputation", "crypto-economic"],
    });
    format!("data:application/json,{}", percent_encoding::utf8_percent_encode(&file.to_string(), percent_encoding::NON_ALPHANUMERIC))
}

/// Says where the owner's node is: its peer ID and addresses at index 0, its client's version, and its libp2p
/// endpoint in the registration file. A value already on chain is not written again.
pub async fn publish(keys: &(dyn KeyStore + Sync), r: &Registration, name: &str, peer: &PeerId, addrs: &[String]) -> Result<(), String> {
    let p = chain::as_signer(chain::owner_signer(keys)?).await?;
    let registry: Address = r.registry.parse().map_err(|e| format!("{e}"))?;
    let reg = IdentityRegistry::new(registry, &p);
    let id: U256 = r.agent_id.parse().map_err(|e| format!("{e}"))?;
    let want = [
        (PEER_ID, serde_json::to_vec(&[peer.to_string()]).map_err(|e| e.to_string())?),
        (ADDRS, serde_json::to_vec(&[addrs]).map_err(|e| e.to_string())?),
        (VERSION, env!("CARGO_PKG_VERSION").as_bytes().to_vec()),
    ];
    for (key, value) in want {
        let now = reg.getMetadata(id, key.into()).call().await.map_err(|e| e.to_string())?;
        if now.as_ref() != value.as_slice() {
            let tx = reg.setMetadata(id, key.into(), value.into());
            tx.send().await.map_err(|e| e.to_string())?.get_receipt().await.map_err(|e| e.to_string())?;
        }
    }
    let endpoint = addrs.first().map(|a| format!("{a}/p2p/{peer}"));
    let uri = registration_file(name, endpoint.as_deref());
    if reg.tokenURI(id).call().await.ok().as_deref() != Some(uri.as_str()) {
        let tx = reg.setAgentURI(id, uri);
        tx.send().await.map_err(|e| e.to_string())?.get_receipt().await.map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// The wallet that holds an identity now: the registry is an ERC-721, so an identity's owner is its token's. A listing
/// is signed by this wallet's key (R2.15).
pub async fn owner_of(registry: Address, agent_id: &str) -> Result<Address, String> {
    let id: U256 = agent_id.parse().map_err(|_| format!("{agent_id} isn't an agentId"))?;
    let p = provider();
    IdentityRegistry::new(registry, &p).ownerOf(id).call().await.map_err(|e| format!("reading who holds identity {agent_id}: {e}"))
}

/// The registry as the peer network reads it: an identity is its ERC-8004 metadata, and its anchor the hash of the
/// block its `Registered` event is in.
pub struct Erc8004Registry {
    pub registry: Address,
    /// Where to start reading registrations for first contact: the devnet's first block, or the protocol's on Arc.
    pub from_block: u64,
}

fn provider() -> impl alloy::providers::Provider + Clone {
    ProviderBuilder::new().connect_http(chain::url())
}

impl Erc8004Registry {
    async fn read(&self, id: U256) -> Option<Identity> {
        let p = provider();
        let reg = IdentityRegistry::new(self.registry, &p);
        let text = |b: alloy::primitives::Bytes| String::from_utf8(b.to_vec()).ok();
        let at: u64 = text(reg.getMetadata(id, REGISTERED_AT.into()).call().await.ok()?)?.parse().ok()?;
        let peers: Vec<String> = serde_json::from_str(&text(reg.getMetadata(id, PEER_ID.into()).call().await.ok()?)?).ok()?;
        let addrs: Vec<Vec<String>> =
            serde_json::from_str(&text(reg.getMetadata(id, ADDRS.into()).call().await.ok()?)?).unwrap_or_default();
        // The pointer is checked, never trusted: the identity's own registration must be in that block.
        let filter = Filter::new()
            .address(self.registry)
            .event_signature(IdentityRegistry::Registered::SIGNATURE_HASH)
            .topic1(B256::from(id));
        let found = chain::logs(&p, filter, at, Some(at)).await.ok()?;
        let anchor = found.first()?.block_hash?;
        let nodes = peers
            .iter()
            .enumerate()
            .filter_map(|(i, peer)| {
                let addrs: Vec<Multiaddr> = addrs.get(i).into_iter().flatten().filter_map(|a| a.parse().ok()).collect();
                Some((peer.parse().ok()?, addrs))
            })
            .collect();
        Some(Identity { id: id.to_string(), anchor: anchor.0, nodes })
    }
}

impl Registry for Erc8004Registry {
    async fn identity(&self, id: &str) -> Option<Identity> {
        self.read(id.parse().ok()?).await
    }

    /// Every identity that said where a node of its is, since `from_block`.
    async fn seeds(&self) -> Vec<(PeerId, Multiaddr)> {
        let p = provider();
        let filter = Filter::new()
            .address(self.registry)
            .event_signature(IdentityRegistry::MetadataSet::SIGNATURE_HASH)
            .topic2(keccak256(PEER_ID));
        let logs = chain::logs(&p, filter, self.from_block, None).await.unwrap_or_default();
        let mut ids: Vec<U256> = logs.iter().filter_map(|l| l.topics().get(1).map(|t| U256::from_be_bytes(t.0))).collect();
        ids.sort();
        ids.dedup();
        let mut out = Vec::new();
        for id in ids {
            if let Some(identity) = self.read(id).await {
                for (peer, addrs) in identity.nodes {
                    out.extend(addrs.into_iter().map(|a| (peer, a)));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registration_file_names_the_libp2p_endpoint_once_there_is_one() {
        let decode = |uri: String| -> serde_json::Value {
            let body = uri.strip_prefix("data:application/json,").unwrap();
            serde_json::from_str(&percent_encoding::percent_decode_str(body).decode_utf8().unwrap()).unwrap()
        };
        let before = decode(registration_file("a node", None));
        assert_eq!(before["services"], serde_json::json!([]));
        assert_eq!(before["supportedTrust"], serde_json::json!(["reputation", "crypto-economic"]));
        let after = decode(registration_file("a node", Some("/ip4/127.0.0.1/tcp/4001/p2p/12D3Koo")));
        assert_eq!(after["services"][0]["endpoint"], "/ip4/127.0.0.1/tcp/4001/p2p/12D3Koo");
    }
}
