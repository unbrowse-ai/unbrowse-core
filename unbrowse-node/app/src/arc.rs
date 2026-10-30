//! The networks the node runs on, and the addresses on each that it uses but doesn't deploy. Nothing outside this
//! table names a chain ID or an address the node didn't deploy itself.
//!
//! Every value here was read from the chain it names on 28 October 2026: the chain ID from its RPC, USDC's decimals
//! and name, and the ERC-8004 registries' code and `name()` ("AgentIdentity"). `the_table_matches_the_live_chains`
//! reads them again.

use alloy::primitives::{address, Address};

// USDC and the Reputation registry are read by the payments and ratings that move onto them next.
#[allow(dead_code)]
#[derive(Debug)]
pub struct Network {
    pub name: &'static str,
    pub chain_id: u64,
    pub rpc: &'static str,
    /// USDC's ERC-20 interface to Arc's native gas token: 6 decimals, EIP-3009 authorisations.
    pub usdc: Address,
    /// The ERC-8004 IdentityRegistry: one identity per wallet, its metadata, its agent wallet.
    pub identity: Address,
    /// The ERC-8004 ReputationRegistry.
    pub reputation: Address,
    /// Where an address gets this network's gas for free, if anywhere: a testnet's faucet.
    pub faucet: Option<&'static str>,
    /// The network's file as this build ships it (`app/networks/<name>.json`): the contracts every node on it shares
    /// (`chain::NetworkFile`).
    pub file: &'static str,
}

pub const ARC_MAINNET: Network = Network {
    name: "arc-mainnet",
    chain_id: 5042,
    rpc: "https://rpc.mainnet.arc.io",
    usdc: address!("3600000000000000000000000000000000000000"),
    identity: address!("8004A169FB4a3325136EB29fA0ceB6D2e539a432"),
    reputation: address!("8004BAa17C55a88189AE136b182e5fdA19dE9b63"),
    faucet: None,
    file: include_str!("../networks/arc-mainnet.json"),
};

pub const ARC_TESTNET: Network = Network {
    name: "arc-testnet",
    chain_id: 5042002,
    rpc: "https://rpc.testnet.arc.io",
    usdc: address!("3600000000000000000000000000000000000000"),
    identity: address!("8004A818BFB912233c491871b3d84c89A494BD9e"),
    reputation: address!("8004B663056A597Dffe9eCcC1965A193B7388713"),
    faucet: Some("Circle's faucet, https://faucet.circle.com"),
    file: include_str!("../networks/arc-testnet.json"),
};

/// Every Arc network the node knows.
pub const NETWORKS: [&Network; 2] = [&ARC_MAINNET, &ARC_TESTNET];

/// The chain ID of a devnet that forks nothing: Anvil's own, on which no Arc contract exists.
pub const LOCAL_CHAIN_ID: u64 = 31337;

/// Arc's base fee never falls below 20 Gwei. A devnet that forks nothing starts at the same base fee, so its fees
/// behave as Arc's do.
pub const BASE_FEE_FLOOR: u128 = 20_000_000_000;

/// The Arc network with this chain ID, if it is one.
pub fn by_chain_id(id: u64) -> Option<&'static Network> {
    NETWORKS.into_iter().find(|n| n.chain_id == id)
}

/// The Arc network with this name, if it is one.
pub fn by_name(name: &str) -> Option<&'static Network> {
    NETWORKS.into_iter().find(|n| n.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::ProviderBuilder;
    use alloy::providers::Provider;
    use alloy::sol;

    sol! {
        #[sol(rpc)]
        interface Named {
            function name() external view returns (string);
            function decimals() external view returns (uint8);
        }
    }

    #[test]
    fn a_network_is_found_by_its_id_and_its_name() {
        assert_eq!(by_chain_id(5042002).map(|n| n.name), Some("arc-testnet"));
        assert_eq!(by_name("arc-mainnet").map(|n| n.chain_id), Some(5042));
        assert!(by_chain_id(LOCAL_CHAIN_ID).is_none(), "a plain devnet is no Arc network");
    }

    /// Reads every value in the table from the chain it names. Needs the network:
    /// `cargo test -p unbrowse-node-app arc -- --ignored`
    #[tokio::test]
    #[ignore = "needs the network"]
    async fn the_table_matches_the_live_chains() {
        for n in NETWORKS {
            let p = ProviderBuilder::new().connect_http(n.rpc.parse().unwrap());
            assert_eq!(p.get_chain_id().await.unwrap(), n.chain_id, "{}", n.name);
            let usdc = Named::new(n.usdc, &p);
            assert_eq!(usdc.decimals().call().await.unwrap(), 6, "{} USDC", n.name);
            assert_eq!(usdc.name().call().await.unwrap(), "USDC", "{} USDC", n.name);
            assert_eq!(Named::new(n.identity, &p).name().call().await.unwrap(), "AgentIdentity", "{} identity", n.name);
            assert!(!p.get_code_at(n.reputation).await.unwrap().is_empty(), "{} reputation", n.name);
        }
    }

    /// Arc finalizes each block as it commits it (Malachite BFT, "deterministic, sub-second"): its RPC serves the
    /// `finalized` and `safe` blocks, and they are the head or a block behind it. The node counts a write once its
    /// block is final (`rpc::finalized`), so on Arc that costs a read or two; if this ever fails, writes start waiting
    /// out `FINALITY_TIMEOUT`. Measured on 31 October 2026: 0 blocks behind on most reads, 1 on a few, on both
    /// networks. Needs the network: `cargo test -p unbrowse-node-app arc -- --ignored`
    #[tokio::test]
    #[ignore = "needs the network"]
    async fn arc_blocks_are_final_as_they_are_made() {
        use alloy::eips::BlockNumberOrTag;
        for n in NETWORKS {
            let p = ProviderBuilder::new().connect_http(n.rpc.parse().unwrap());
            for _ in 0..5 {
                let head = p.get_block_number().await.unwrap();
                for tag in [BlockNumberOrTag::Finalized, BlockNumberOrTag::Safe] {
                    let at = p.get_block_by_number(tag).await.unwrap().unwrap_or_else(|| panic!("{} serves {tag}", n.name)).header.number;
                    // Read after the head, so a block made between the two reads puts it ahead, never further behind.
                    assert!(at + 2 >= head, "{}: the {tag} block {at} is more than two behind the head {head}", n.name);
                }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
        }
    }
}
