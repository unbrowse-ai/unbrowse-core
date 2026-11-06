//! Whether a live network's contracts are the ones this node was built for, read from the chain.
//!
//! The node can't make another peer run the rules, but it can refuse to put money or trust in a contract that doesn't
//! run them. The network's file says where Settlement is and nothing more is taken from it: from that one address the
//! node walks every contract the deployment is made of, as the chain names them, and for each one checks
//!
//! - **its code**: the deployed code, with its immutables and the compiler's metadata blanked, is what this build's
//!   sources compile to (`contracts/runtime.json`, written by `unbrowse-settlement/script/runtime-manifest.py`). The
//!   metadata changes with a comment, so a comment never costs a redeploy;
//! - **its links**: blanking the immutables leaves them to be read. Each contract must name the others back, and the
//!   values a deploy fixes must be the ones it always fixes: the leak verifier is Groth16's, on the pinned program, and
//!   stake unbonds in `UNBOND` epochs. Otherwise a constructor of someone's own could point the right code at the
//!   wrong books.
//!
//! A deployment that fails is refused like one that isn't there: the node runs, and only what needs Settlement says
//! why it can't. Nothing here is a rule a peer has to agree to, so nodes on older builds don't change what it finds.
//!
//! What this doesn't reach: storage a constructor of someone's own wrote (only the creation transaction shows that),
//! Settlement's platform address and the open values (a deploy chooses them, and nothing here says what they must be),
//! and UNB, which on mainnet is the network's own token, not this code; it is held to the pool's pair.

use std::collections::HashMap;
use std::sync::LazyLock;

use sha2::{Digest, Sha256};

use super::*;

sol! {
    /// What every contract that serves one Settlement names.
    #[sol(rpc)]
    interface NamesSettlement {
        function settlement() external view returns (address);
    }
    /// The registry Listings checks signers in.
    #[sol(rpc)]
    interface ListingsLinks {
        function identity() external view returns (address);
    }
    /// What the fraud court was made with.
    #[sol(rpc)]
    interface CourtLinks {
        function stakes() external view returns (address);
        function verifier() external view returns (address);
        function leakProgram() external view returns (bytes32);
    }
    /// What the bounties settle in, and the books of their break reports.
    #[sol(rpc)]
    interface BountiesLinks {
        function unb() external view returns (address);
        function breaks() external view returns (address);
    }
    /// What a route-coin Settlement adds: its coin stakes.
    #[sol(rpc)]
    interface CoinSettlementLinks {
        function coins() external view returns (address);
    }
    /// What the coin stakes were made with.
    #[sol(rpc)]
    interface CoinStakesLinks {
        function coins() external view returns (address);
        function bounties() external view returns (address);
        function pools() external view returns (address);
        function usdc() external view returns (address);
        function unb() external view returns (address);
    }
    /// What the coins' curves were made with.
    #[sol(rpc)]
    interface RouteCoinsLinks {
        function unb() external view returns (address);
        function bounties() external view returns (address);
        function stakes() external view returns (address);
        function implementation() external view returns (address);
        function pools() external view returns (address);
    }
    /// What the coins' v4 hook and locker was made with.
    #[sol(rpc)]
    interface CoinPoolsLinks {
        function manager() external view returns (address);
        function coins() external view returns (address);
        function stakes() external view returns (address);
        function unb() external view returns (address);
    }
    /// What the coin bounties settle in and buy.
    #[sol(rpc)]
    interface CoinBountiesLinks {
        function unb() external view returns (address);
        function coins() external view returns (address);
        function stakes() external view returns (address);
    }
    /// The pair a pool trades.
    #[sol(rpc)]
    interface PoolPair {
        function usdc() external view returns (address);
        function unb() external view returns (address);
    }
}

/// What one contract's deployed code must be.
#[derive(Deserialize)]
pub(super) struct Expected {
    size: usize,
    sha256: String,
    /// Where a deployment or a comment may change it: `(start, length)`.
    pub(super) blank: Vec<(usize, usize)>,
}

#[derive(Deserialize)]
struct Runtime {
    contracts: HashMap<String, Expected>,
}

static RUNTIME: LazyLock<Runtime> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../contracts/runtime.json")).expect("contracts/runtime.json reads"));

pub(super) fn expected(contract: &str) -> &'static Expected {
    RUNTIME.contracts.get(contract).unwrap_or_else(|| panic!("contracts/runtime.json has no {contract}"))
}

/// Whether `code` is what `contract` compiles to, whatever its immutables and metadata.
pub(super) fn built_from(contract: &str, code: &[u8]) -> bool {
    let e = expected(contract);
    if code.len() != e.size {
        return false;
    }
    let mut masked = code.to_vec();
    for (start, length) in &e.blank {
        masked[*start..start + length].fill(0);
    }
    hex::encode(Sha256::digest(&masked)) == e.sha256
}

/// Reads one value of a contract whose code has been checked, so a failure is the RPC's, not the contract's.
macro_rules! read {
    ($net:expr, $what:expr, $call:expr) => {
        $call.call().await.map_err(|e| Missing::Unreachable(format!("reading {} on {}: {e}", $what, $net.name)))?
    };
}

async fn code_at(p: &impl Provider, net: &arc::Network, what: &str, at: Address) -> Result<Bytes, Missing> {
    p.get_code_at(at).await.map_err(|e| Missing::Unreachable(format!("reading {what} on {}: {e}", net.name)))
}

fn other_code(net: &arc::Network, what: &str, at: Address) -> Missing {
    Missing::Absent(format!("{what} on {} at {at:#x} was deployed from other contracts than this node's; update the node", net.name))
}

async fn same_code(p: &impl Provider, net: &arc::Network, what: &str, contract: &str, at: Address) -> Result<(), Missing> {
    if built_from(contract, &code_at(p, net, what, at).await?) {
        Ok(())
    } else {
        Err(other_code(net, what, at))
    }
}

fn names<T: PartialEq + std::fmt::Debug>(net: &arc::Network, what: &str, found: T, want: T) -> Result<(), Missing> {
    if found == want {
        Ok(())
    } else {
        Err(Missing::Absent(format!("{what} on {} is {found:?}, not {want:?}; update the network file", net.name)))
    }
}

/// Walks the deployment from Settlement: every contract it is made of is this node's code, and they name each other.
pub(super) async fn check(p: &impl Provider, net: &arc::Network, d: &Deployment) -> Result<(), Missing> {
    // A route-coin deployment's Settlement is the lean one with the coin split (`CoinSettlement`); what it shares with
    // the lean one is checked the same way, and its coin contracts after.
    let coins = d.is_coins();
    same_code(p, net, "Settlement", if coins { "CoinSettlement" } else { "LeanSettlement" }, d.settlement).await?;
    let me = d.settlement;
    let s = LeanSettlement::new(me, p);
    // What the node pays and swaps through is the file's word until these agree with Settlement's.
    names(net, "Settlement's USDC", read!(net, "Settlement's USDC", s.usdc()), d.usdc)?;
    let unb = read!(net, "Settlement's UNB", s.unb());
    names(net, "Settlement's UNB", unb, d.unb)?;
    let pool = read!(net, "Settlement's pool", s.pool());
    names(net, "Settlement's pool", pool, d.pool)?;
    names(net, "Settlement's unbonding, in epochs,", read!(net, "Settlement's unbonding", s.unbondEpochs()), UNBOND)?;

    let at = read!(net, "Settlement's listings", s.listings());
    same_code(p, net, "Settlement's listings", "Listings", at).await?;
    names(net, "The listings' Settlement", read!(net, "the listings' Settlement", NamesSettlement::new(at, p).settlement()), me)?;
    names(net, "The listings' registry", read!(net, "the listings' registry", ListingsLinks::new(at, p).identity()), net.identity)?;

    let at = read!(net, "Settlement's failure cap", s.failures());
    same_code(p, net, "Settlement's failure cap", "FailureCap", at).await?;
    names(net, "The failure cap's Settlement", read!(net, "the failure cap's Settlement", NamesSettlement::new(at, p).settlement()), me)?;

    let stakes = read!(net, "Settlement's route stakes", s.stakes());
    same_code(p, net, "Settlement's route stakes", "RouteStakes", stakes).await?;
    let books = RouteStakes::new(stakes, p);
    names(net, "The route stakes' Settlement", read!(net, "the route stakes' Settlement", books.settlement()), me)?;
    let court = read!(net, "the fraud court", books.court());
    same_code(p, net, "The fraud court", "FraudCourt", court).await?;
    let links = CourtLinks::new(court, p);
    names(net, "The fraud court's stakes", read!(net, "the fraud court's stakes", links.stakes()), stakes)?;
    let verifier = read!(net, "the leak verifier", links.verifier());
    same_code(p, net, "The leak verifier", "SP1VerifierGroth16", verifier).await?;
    let program: FixedBytes<32> = LEAK_PROGRAM.trim().parse().map_err(|_| Missing::Absent("the pinned leak program's key isn't 32 bytes of hex".into()))?;
    names(net, "The leak program", read!(net, "the leak program", links.leakProgram()), program)?;

    let domains = read!(net, "Settlement's domain proofs", s.domains());
    same_code(p, net, "Settlement's domain proofs", "Domains", domains).await?;
    let proofs = Domains::new(domains, p);
    names(net, "The domain proofs' Settlement", read!(net, "the domain proofs' Settlement", proofs.settlement()), me)?;
    let dnssec = read!(net, "Settlement's DNSSEC verifier", s.dnssec());
    names(net, "The domain proofs' verifier", read!(net, "the domain proofs' verifier", proofs.dnssec()), dnssec)?;
    same_code(p, net, "The DNSSEC verifier", "FixedDNSSEC", dnssec).await?;

    // Settlement may run with neither: what it doesn't name it never pays through.
    let bounties = read!(net, "Settlement's bounties", s.bounties());
    if coins {
        check_coins(p, net, d, unb, bounties).await?;
    } else if bounties != Address::ZERO {
        same_code(p, net, "Settlement's bounties", "Bounties", bounties).await?;
        names(net, "The bounties' Settlement", read!(net, "the bounties' Settlement", NamesSettlement::new(bounties, p).settlement()), me)?;
        let links = BountiesLinks::new(bounties, p);
        names(net, "The bounties' UNB", read!(net, "the bounties' UNB", links.unb()), unb)?;
        let breaks = read!(net, "the bounties' break reports", links.breaks());
        same_code(p, net, "The bounties' break reports", "Breaks", breaks).await?;
        names(net, "The break reports' Settlement", read!(net, "the break reports' Settlement", NamesSettlement::new(breaks, p).settlement()), me)?;
    }
    if pool != Address::ZERO {
        let code = code_at(p, net, "Settlement's pool", pool).await?;
        if !built_from("UnbPool", &code) && !built_from("V4UnbPool", &code) {
            return Err(other_code(net, "Settlement's pool", pool));
        }
        let pair = PoolPair::new(pool, p);
        names(net, "The pool's USDC", read!(net, "the pool's USDC", pair.usdc()), d.usdc)?;
        names(net, "The pool's UNB", read!(net, "the pool's UNB", pair.unb()), unb)?;
    }
    Ok(())
}

/// A route-coin deployment's own contracts, walked from its Settlement: its coin stakes, their curves, the curves' v4
/// hook and locker, the coin implementation the curves clone, and the coin bounties, each built from this node's
/// sources and naming the others back, at the addresses the network's file records. The v4 PoolManager is the
/// network's own (Uniswap's on mainnet), so only its address is held to the hook's.
async fn check_coins(p: &impl Provider, net: &arc::Network, d: &Deployment, unb: Address, bounties: Address) -> Result<(), Missing> {
    let me = d.settlement;
    let c = d.coin_set().map_err(Missing::Absent)?;
    let stakes = read!(net, "Settlement's coin stakes", CoinSettlementLinks::new(me, p).coins());
    same_code(p, net, "Settlement's coin stakes", "CoinStakes", stakes).await?;
    names(net, "Settlement's coin stakes", stakes, c.stakes)?;
    names(net, "The coin stakes' Settlement", read!(net, "the coin stakes' Settlement", NamesSettlement::new(stakes, p).settlement()), me)?;
    let cs = CoinStakesLinks::new(stakes, p);
    names(net, "The coin stakes' USDC", read!(net, "the coin stakes' USDC", cs.usdc()), d.usdc)?;
    names(net, "The coin stakes' UNB", read!(net, "the coin stakes' UNB", cs.unb()), unb)?;
    names(net, "The coin stakes' bounties", read!(net, "the coin stakes' bounties", cs.bounties()), bounties)?;

    let curves = read!(net, "the coin stakes' coins", cs.coins());
    same_code(p, net, "The coins' curves", "RouteCoins", curves).await?;
    names(net, "The coins' curves", curves, c.coins)?;
    names(net, "The curves' Settlement", read!(net, "the curves' Settlement", NamesSettlement::new(curves, p).settlement()), me)?;
    let rc = RouteCoinsLinks::new(curves, p);
    names(net, "The curves' UNB", read!(net, "the curves' UNB", rc.unb()), unb)?;
    names(net, "The curves' bounties", read!(net, "the curves' bounties", rc.bounties()), bounties)?;
    names(net, "The curves' stakes", read!(net, "the curves' stakes", rc.stakes()), stakes)?;
    let coin = read!(net, "the coin implementation", rc.implementation());
    same_code(p, net, "The coin implementation", "RouteCoin", coin).await?;

    let pools = read!(net, "the curves' pools", rc.pools());
    same_code(p, net, "The coins' pools", "CoinPools", pools).await?;
    names(net, "The coins' pools", pools, c.pools)?;
    names(net, "The coin stakes' pools", read!(net, "the coin stakes' pools", cs.pools()), pools)?;
    let cp = CoinPoolsLinks::new(pools, p);
    names(net, "The pools' curves", read!(net, "the pools' curves", cp.coins()), curves)?;
    names(net, "The pools' stakes", read!(net, "the pools' stakes", cp.stakes()), stakes)?;
    names(net, "The pools' UNB", read!(net, "the pools' UNB", cp.unb()), unb)?;
    names(net, "The pools' v4 PoolManager", read!(net, "the pools' v4 PoolManager", cp.manager()), c.manager)?;

    same_code(p, net, "Settlement's coin bounties", "CoinBounties", bounties).await?;
    names(net, "Settlement's coin bounties", bounties, c.bounties)?;
    names(net, "The coin bounties' Settlement", read!(net, "the coin bounties' Settlement", NamesSettlement::new(bounties, p).settlement()), me)?;
    let cb = CoinBountiesLinks::new(bounties, p);
    names(net, "The coin bounties' UNB", read!(net, "the coin bounties' UNB", cb.unb()), unb)?;
    names(net, "The coin bounties' curves", read!(net, "the coin bounties' curves", cb.coins()), curves)?;
    names(net, "The coin bounties' stakes", read!(net, "the coin bounties' stakes", cb.stakes()), stakes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each contract the node carries is what the manifest says, so the manifest can't drift from what it deploys.
    /// (CI's `runtime-manifest.py --check` holds it, and those made by a constructor, to the sources.)
    #[test]
    fn the_manifest_is_what_the_node_carries() {
        for (name, code) in [
            ("LeanSettlement", &LeanSettlement::DEPLOYED_BYTECODE),
            ("RouteStakes", &RouteStakes::DEPLOYED_BYTECODE),
            ("Domains", &Domains::DEPLOYED_BYTECODE),
            ("SP1VerifierGroth16", &SP1VerifierGroth16::DEPLOYED_BYTECODE),
            ("UnbPool", &UnbPool::DEPLOYED_BYTECODE),
            ("V4UnbPool", &V4UnbPool::DEPLOYED_BYTECODE),
            ("CoinSettlement", &super::coins::coin_abi::CoinSettlement::DEPLOYED_BYTECODE),
            ("CoinStakes", &super::coins::coin_abi::CoinStakes::DEPLOYED_BYTECODE),
            ("CoinBounties", &super::coins::coin_abi::CoinBounties::DEPLOYED_BYTECODE),
            ("RouteCoins", &super::coins::coin_abi::RouteCoins::DEPLOYED_BYTECODE),
            ("RouteCoin", &super::coins::coin_abi::RouteCoin::DEPLOYED_BYTECODE),
            ("CoinPools", &super::coins::pools_abi::CoinPools::DEPLOYED_BYTECODE),
        ] {
            assert!(built_from(name, code), "{name}: run unbrowse-settlement/script/runtime-manifest.py");
        }
        assert!(!built_from("SP1VerifierGroth16", &SP1MockVerifier::DEPLOYED_BYTECODE), "the mock is no verifier for a shared network");
    }

    /// The deployments this build ships run its code, read from the chains themselves. A release whose network file
    /// names contracts older than its own fails here: its nodes would refuse them. Read only.
    /// `cargo test -p unbrowse-node-app shipped_networks -- --ignored` (needs the network).
    #[tokio::test]
    #[ignore = "needs the network"]
    async fn the_shipped_networks_run_this_builds_code() {
        for net in arc::NETWORKS {
            let file: NetworkFile = serde_json::from_str(net.file).unwrap();
            let Some(d) = file.deployment else { continue };
            let p = ProviderBuilder::new().connect_http(net.rpc.parse().unwrap());
            check(&p, net, &d).await.unwrap_or_else(|e| panic!("{}: {}", net.name, e.why()));
        }
    }

    /// An immutable or the metadata may differ; a byte of code, or the code's size, may not.
    #[test]
    fn only_the_blanks_may_differ() {
        let code = LeanSettlement::DEPLOYED_BYTECODE.to_vec();
        let e = expected("LeanSettlement");
        let mut other = code.clone();
        for (start, length) in &e.blank {
            other[*start..start + length].fill(0xab);
        }
        assert!(built_from("LeanSettlement", &other), "every blank filled in");

        let open = (0..code.len()).find(|i| !e.blank.iter().any(|(s, l)| (*s..s + l).contains(i))).unwrap();
        let mut changed = code.clone();
        changed[open] ^= 1;
        assert!(!built_from("LeanSettlement", &changed), "one byte of code");
        assert!(!built_from("LeanSettlement", &code[..code.len() - 1]), "shorter");
        assert!(!built_from("LeanSettlement", &[]), "no code");
    }
}
