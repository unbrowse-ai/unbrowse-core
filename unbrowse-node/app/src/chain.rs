//! The money, on a local chain (PRD §3 Figure 3, US-003, US-004, US-009, US-010, US-017, US-026; spec §27).
//!
//! The node runs Anvil with its state kept in `~/.unbrowse/devnet`, deploys the test USDC and UNB tokens, a stand-in
//! UNB/USDC pool seeded from the devnet's faucets, and the lean Settlement contract the first time, and signs every
//! write with the owner's root key. A new devnet forks Arc
//! testnet (`arc`), so the real USDC and ERC-8004 registries sit at their real addresses; it forks nothing when
//! `UNBROWSE_DEVNET_FORK=none` or Arc testnet doesn't answer. Stock Anvil can't reproduce Arc's own rules (the base
//! fee's 20 Gwei floor, the blocklist, its precompiles): its fork lets the base fee fall below the floor, so a devnet
//! is cheaper than Arc, never dearer. The node never sets fees by hand; its estimates are twice the base fee Arc
//! reports plus a tip, which clears the floor. Agents' payments are real
//! running vouchers: each paid detail fetch adds a receipt line, the agent's key signs the voucher, and the node
//! claims the passed lines from the contract, which splits each one 55% contributor, 30% the site's escrow, 5%
//! platform, 5% the node that served the use and 5% bought and burned (spec §47.2). Of the contributor's 55%, 30% goes
//! to the pool of the line's route while stake counts there, paid pro rata to the stake (spec §71, R6.25 to R6.27;
//! `RouteStakes`), and the entry is paid the rest. Fees settle in USDC and the bond
//! in UNB (spec §41); the two meet only in the pool Settlement names, where the withheld part of a claim buys the
//! bond's UNB and, once an epoch, the burn buffer buys UNB to burn (`burnBatch`).
//! Arc testnet is the same contracts at another RPC URL.
//!
//! A node can instead run on a live Arc network (`chain` in Settings, or `UNBROWSE_CHAIN`): then no Anvil is started,
//! every call goes to the network's RPC, and the contracts are the ones every node on that network shares, read from
//! the network's file (`NetworkFile`). Gas is real there: each signer pays its own from the USDC it holds, and the
//! node never makes any.
//!
//! Devnet only: the faucet mints test UNB (on a live network only UNB's owner can), and "advance a day" moves the
//! chain's clock so withdrawals and unbonding can be seen without waiting.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use alloy::primitives::{keccak256, Address, Bytes, FixedBytes, U256};
use alloy::providers::{Provider, WalletProvider};
use alloy::signers::local::PrivateKeySigner;
use alloy::signers::SignerSync;
use alloy::sol;
use serde::{Deserialize, Serialize};
use unbrowse_core::{KeyStore, RootKey};

use crate::arc;
use crate::rpc::ProviderBuilder;
use crate::store::{self, Activity};

sol!(
    #[sol(rpc)]
    #[allow(clippy::too_many_arguments)]
    LeanSettlement,
    "contracts/LeanSettlement.json"
);
sol!(
    #[sol(rpc)]
    RouteStakes,
    "contracts/RouteStakes.json"
);
sol! {
    /// What the node calls of the fraud court (`FraudCourt`, made by RouteStakes's own constructor, so its code is part
    /// of RouteStakes's): committed proofs, the vote, `markBroken`, and checks that carry the entry's signed listing.
    #[sol(rpc)]
    #[allow(clippy::too_many_arguments)]
    interface FraudCourt {
        struct Listing {
            string routeId;
            string site;
            string contentId;
            string agentId;
            uint64 version;
            string supersedes;
            bytes32 terms;
        }
        struct Voucher {
            address payer;
            address agent;
            uint64 epoch;
            uint256 cumulative;
            uint64 lines;
            uint64 passedLines;
            bytes32 receiptsRoot;
        }
        struct Line {
            uint256 index;
            bytes32 entryId;
            uint256 amount;
            bool passed;
            address[] holders;
        }
        function check(
            Voucher calldata v, bytes calldata agentSig, Line calldata l, bytes32[] calldata proof, address staker,
            bytes calldata stakerSig, Listing calldata listing, bytes calldata listingSig, bytes calldata terms
        ) external;
        function listedPrice(bytes32 entryId, Listing calldata l, bytes calldata sig, bytes calldata terms) external view returns (uint256);
        function priceOf(bytes calldata terms) external pure returns (uint256);
        function commit(bytes32 c) external;
        function reveal(Listing calldata a, bytes calldata sigA, Listing calldata b, bytes calldata sigB) external;
        function markBroken(string calldata routeId, uint64 version) external;
        function commitVote(bytes32 pair, bytes32 c) external;
        function revealVote(bytes32 pair, bool accidental, bytes32 salt) external;
        function close(bytes32 pair) external;
        function pairOf(bytes32 da, bytes32 db) external pure returns (bytes32);
        function commitment(bytes32 pair, address submitter) external pure returns (bytes32);
        function voteCommitment(bytes32 pair, bool accidental, bytes32 salt, address juror) external pure returns (bytes32);
        function cases(bytes32 pair) external view returns (
            address fraudster, uint32 proof, uint64 opened, bytes32 route, address reporter, uint64 since, uint128 share,
            uint32 votes, uint32 accidental, bool closed, bytes32 broken
        );
        function revealLeak(Listing calldata l, bytes calldata sig, bytes calldata publicValues, bytes calldata proof) external;
        function leakOf(bytes32 digest) external pure returns (bytes32);
        function verifier() external view returns (address);
        function leakProgram() external view returns (bytes32);
        event Leaked(
            bytes32 indexed digest, bytes32 indexed entry, bytes32 indexed domainHash, address leaker, uint32 pattern,
            uint32 version, address by, bool committed
        );
        event SkillCallsSite(bytes32 indexed digest, bytes32 indexed entry, address indexed author, address by, uint256 at);
    }
}
sol!(
    /// SP1's mock verifier shape: takes only empty proofs. A devnet asked for it (`UNBROWSE_LEAK_VERIFIER=mock`, and
    /// the node's own tests) deploys it, so a leak is proven by executing the leak program rather than proving it.
    #[sol(rpc)]
    SP1MockVerifier,
    "contracts/SP1MockVerifier.json"
);
sol!(
    /// SP1's Groth16 verifier (`fraud.proof_system`), as SP1 v6.10.0's circuit artifacts publish it.
    #[sol(rpc)]
    SP1VerifierGroth16,
    "contracts/SP1VerifierGroth16.json"
);

/// The pinned leak program's verifying key (`unbrowse-leak-prover vkey`): the program, and so the detector version it
/// runs (`fraud.detector`), that a leak proof must be a proof of. Rebuilt with the prover whenever the detector or the
/// program changes, and checked against the prover's own answer in the prover's tests.
pub const LEAK_PROGRAM: &str = include_str!("../../prover/program.vkey");

/// Whether this devnet proves leaks with SP1's mock verifier rather than its Groth16 one.
fn leak_mock() -> bool {
    cfg!(test) || std::env::var("UNBROWSE_LEAK_VERIFIER").is_ok_and(|v| v.trim() == "mock")
}
sol!(
    #[sol(rpc)]
    UNB,
    "contracts/UNB.json"
);
sol!(
    #[sol(rpc)]
    USDC,
    "contracts/USDC.json"
);
sol!(
    #[sol(rpc)]
    UnbPool,
    "contracts/UnbPool.json"
);
sol!(
    #[sol(rpc)]
    V4UnbPool,
    "contracts/V4UnbPool.json"
);
sol! {
    /// What a deploy reads of a Uniswap v4 PoolManager: a word of its storage, to see that a pool's key names a pool
    /// before the adapter over it is sent.
    #[sol(rpc)]
    interface V4Manager {
        function extsload(bytes32 slot) external view returns (bytes32);
    }
}
sol! {
    /// What the node calls of `Listings` (made by Settlement's own constructor, at `listings()`): the EIP-712 digest a
    /// listing's contributor signs; showing listings at their first claim (`showAndClaim`), which credits an entry to
    /// the earliest listing of its content (R2.18); and where an entry's credited listing sits. The public note that a
    /// node serves an entry (`holdRoute`) is on `RouteStakes`, for room in Settlement's creation code.
    #[sol(rpc)]
    #[allow(clippy::too_many_arguments)]
    interface ListingsDigest {
        struct Listing {
            string routeId;
            string site;
            string contentId;
            string agentId;
            uint64 version;
            string supersedes;
            bytes32 terms;
        }
        struct Shown {
            Listing listing;
            bytes sig;
            bytes32 root;
            uint256 index;
            bytes32[] proof;
        }
        struct Voucher {
            address payer;
            address agent;
            uint64 epoch;
            uint256 cumulative;
            uint64 lines;
            uint64 passedLines;
            bytes32 receiptsRoot;
        }
        struct Line {
            uint256 index;
            bytes32 entryId;
            uint256 amount;
            bool passed;
            address[] holders;
        }
        function digest(Listing calldata l) external view returns (bytes32);
        function show(Shown[] calldata shown) external;
        function showAndClaim(
            Shown[] calldata shown, bytes[] calldata terms, Voucher[] calldata vs, bytes[] calldata agentSigs,
            Line[] calldata lines, bytes32[][] calldata proofs
        ) external;
        function placeOf(bytes32 entryId) external view returns (address contributor, uint64 rootBlock, uint24 leaf);
        function entryIdOf(string calldata contentId) external pure returns (bytes32);
        event Credited(bytes32 indexed entryId, address indexed contributor, bytes32 indexed root, uint64 rootBlock, uint24 leaf, address previous);
    }
}
sol! {
    /// What the node reads of Settlement's DNSSEC verifier (`FixedDNSSEC`, made by Settlement's own constructor, so its
    /// code is part of Settlement's): the trust anchors it proves domains from.
    #[sol(rpc)]
    interface DnssecVerifier {
        function anchors() external view returns (bytes);
    }
}
sol! {
    /// What the node reads of Settlement's free-failure cap (`FailureCap`, made by the route stakes' constructor for
    /// Settlement, at `failures()`): how many of a payer's failed lines a claim may charge now, and whether a payer's
    /// next failure would be free (R4.21).
    #[sol(rpc)]
    interface FailureCap {
        function chargeableFailures(address payer, address agent, uint64 epoch, uint64 lines, uint64 passedLines) external view returns (uint256);
        function failFree(address payer, uint64 epoch) external view returns (bool);
    }
}

/// The devnet's port; `UNBROWSE_DEVNET_PORT` moves it (tests run their own chain beside the app's).
fn port() -> u16 {
    std::env::var("UNBROWSE_DEVNET_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8546)
}
/// Spec values (§26, protocol/params.toml [bond], [claims]): a 24-hour epoch, one entry bond per wallet with a
/// 50,000 UNB floor and a 250,000 UNB opening price, unbonding over 30 epochs (it must outlast the 14-epoch vesting).
pub const EPOCH: u64 = 86_400;
pub const BOND_FLOOR: u64 = 50_000;
pub const BOND_OPEN: u64 = 250_000;
const UNBOND: u64 = 30;
/// How many epochs after a domain's wallet is proven its escrow is released to it (`escrow.wait`), unless the deploy
/// names another (`escrow_wait`). The spec leaves it OPEN for the owner; two weeks, as long as a claim vests, gives a
/// domain's real owner time to notice a hijacked record and prove a newer one before any USDC moves.
pub const ESCROW_WAIT: u64 = 14;

/// The escrow wait a deploy gives Settlement (R4.14, `escrow.wait`, OPEN in the spec): what the network's file names
/// (`escrow_wait`), else `UNBROWSE_ESCROW_WAIT`, else `ESCROW_WAIT`. It is a constructor argument, fixed for the
/// deployment's life, so choosing another means a new deployment.
pub fn escrow_wait(file: Option<u64>) -> Result<u64, String> {
    if let Some(w) = file {
        return Ok(w);
    }
    match std::env::var("UNBROWSE_ESCROW_WAIT").ok().filter(|v| !v.trim().is_empty()) {
        None => Ok(ESCROW_WAIT),
        Some(v) => v.trim().parse().map_err(|_| format!("UNBROWSE_ESCROW_WAIT={v} isn't a number of epochs")),
    }
}
/// The DNSSEC trust anchors every Settlement this node deploys proves domains from (R4.14): the IANA root's DS records
/// for KSK-2017 (key tag 20326) and KSK-2024 (38696), algorithm 8, SHA-256, in the wire form ENS's verifier reads
/// (https://data.iana.org/root-anchors/root-anchors.xml). A live network's Settlement with other anchors is refused
/// (`usable`), so a test zone's root never decides a real domain's escrow.
pub const ROOT_ANCHORS: [u8; 94] = alloy::hex!(
    "00002b000100000e1000244f660802e06d44b80b8f1d39a95c0b0d7c65d08458e880409bbc683457104237c7f8ec8d"
    "00002b000100000e10002497280802683d2d0acb8c9b712a1948b27f741219298d0a450d612c483af444a4c0fb2b16"
);
/// What a stand-in pool is seeded with when its deployer mints both tokens, in whole tokens of each: one USDC a UNB,
/// deep enough that a day of a devnet's claims barely moves it (Settlement refuses a swap that would move it 1%).
const POOL_SEED: u64 = 1_000_000;

/// Where the node keeps what it signed and is owed on the chain it runs on: the devnet's folder, or one for each live
/// network, so a receipt made on one chain is never claimed on another.
pub(crate) fn dir() -> PathBuf {
    match live() {
        Some(l) => store::home().join(l.net.name),
        None => store::home().join("devnet"),
    }
}

// ---- which chain ----

/// A live network the node runs on, and the RPC it reaches it at.
#[derive(Clone, Debug)]
pub struct Live {
    pub net: &'static arc::Network,
    pub rpc: reqwest_url::Url,
}

/// The chain the node runs on: its own devnet, or a live Arc network.
#[derive(Clone, Debug)]
pub enum Mode {
    Devnet,
    Live(Live),
}

/// The chain's name as the setting writes it.
pub const DEVNET: &str = "devnet";

/// The names the setting takes: the devnet's, and each Arc network's.
pub fn names() -> Vec<&'static str> {
    std::iter::once(DEVNET).chain(arc::NETWORKS.iter().map(|n| n.name)).collect()
}

/// The chain this node runs on: `UNBROWSE_CHAIN` when set, else the `chain` setting; on a live network, its RPC from
/// the table unless `UNBROWSE_RPC` names another. Read once, when the chain starts.
pub fn chosen() -> Result<Mode, String> {
    let env = |k: &str| std::env::var(k).ok();
    choose(env("UNBROWSE_CHAIN").as_deref(), &store::load_settings().chain, env("UNBROWSE_RPC").as_deref())
}

fn choose(env: Option<&str>, setting: &str, rpc: Option<&str>) -> Result<Mode, String> {
    fn given(v: Option<&str>) -> Option<&str> {
        v.map(str::trim).filter(|v| !v.is_empty())
    }
    let name = given(env).or(given(Some(setting))).unwrap_or(DEVNET);
    if name == DEVNET {
        return Ok(Mode::Devnet);
    }
    let net = arc::by_name(name).ok_or_else(|| format!("there's no chain named {name}: it is one of {}", names().join(", ")))?;
    let rpc = given(rpc).unwrap_or(net.rpc);
    let rpc = rpc.parse().map_err(|e| format!("the RPC {rpc} isn't a URL: {e}"))?;
    Ok(Mode::Live(Live { net, rpc }))
}

/// The live network this process's chain started on, if it started on one. Every provider reads its RPC from here.
static LIVE: RwLock<Option<Live>> = RwLock::new(None);

pub fn live() -> Option<Live> {
    LIVE.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn set_live(l: Option<Live>) {
    *LIVE.write().unwrap_or_else(|e| e.into_inner()) = l;
}

/// Back to the devnet, for a test that started a live chain.
#[cfg(test)]
pub fn forget_live() {
    set_live(None);
}

/// Whether a live network's RPC answers as the chain it is named for. Nothing goes on before it does: a node that
/// signed on the wrong chain would pay there.
async fn check_rpc(l: &Live) -> Result<(), String> {
    let p = ProviderBuilder::new().connect_http(l.rpc.clone());
    match tokio::time::timeout(Duration::from_secs(10), p.get_chain_id()).await {
        Ok(Ok(id)) if id == l.net.chain_id => Ok(()),
        Ok(Ok(id)) => Err(format!("the RPC at {} is chain {id}, not {} ({})", l.rpc, l.net.name, l.net.chain_id)),
        Ok(Err(e)) => Err(format!("{} doesn't answer at {}: {e}", l.net.name, l.rpc)),
        Err(_) => Err(format!("{} didn't answer at {} within 10 seconds", l.net.name, l.rpc)),
    }
}

// ---- a live network's shared contracts ----

/// What a live network's file records: the contracts every node on the network shares, and the block its
/// registrations start at. The build ships one for each network (`app/networks/<name>.json`, `arc::Network::file`);
/// `~/.unbrowse/networks/<name>.json`, when there is one, is read instead (`chain deploy` writes it).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NetworkFile {
    /// What the file is, for whoever opens it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    pub network: String,
    pub chain_id: u64,
    /// The block nodes read ERC-8004 registrations from: no Unbrowse identity was registered before it.
    #[serde(default)]
    pub registry_from: Option<u64>,
    /// UNB and Settlement, once someone deployed them; `null` until then.
    #[serde(default)]
    pub deployment: Option<Deployment>,
    /// Contracts already on the network that `chain deploy` uses instead of deploying a stand-in.
    #[serde(default)]
    pub existing: Existing,
    /// The escrow wait `chain deploy` gives Settlement, in epochs (`escrow.wait`, OPEN in the spec); unset, the node's
    /// default (`escrow_wait`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub escrow_wait: Option<u64>,
}

/// The network's own USDC, UNB and UNB/USDC pool, when they exist: `chain deploy` builds Settlement on them instead of
/// deploying the test ones. Each left `null` is deployed as the stand-in. A pool fixes the pair it trades, so a token
/// left out is read from a named pool, and one named must be the pool's.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Existing {
    #[serde(default)]
    pub usdc: Option<Address>,
    #[serde(default)]
    pub unb: Option<Address>,
    #[serde(default)]
    pub pool: Option<Address>,
}

/// The owner's own copy of a network's file, read over the one the build ships.
pub fn home_network_file(net: &arc::Network) -> PathBuf {
    store::home().join("networks").join(format!("{}.json", net.name))
}

/// The network's file: the owner's copy when there is one, else the build's. One that doesn't read, or names
/// another chain, is an error, never read as empty: it says which contracts hold the money.
pub fn network_file(net: &arc::Network) -> Result<NetworkFile, String> {
    named_by_env(read_network_file(net, &home_network_file(net), net.file)?, net, |k| std::env::var(k).ok())
}

/// The variable on the owner's machine that names a network's own token or pool, over its file: for `arc-mainnet` and
/// `unb`, `UNBROWSE_ARC_MAINNET_UNB`. A deploy can build on an address that isn't written in the repo.
pub fn existing_var(net: &arc::Network, what: &str) -> String {
    format!("UNBROWSE_{}_{}", net.name.to_uppercase().replace('-', "_"), what.to_uppercase())
}

/// `f` with its `existing` USDC, UNB and pool taken from the owner's variables where they are set (`existing_var`).
/// A value that isn't an address is refused, so a typo never deploys a test token in its place.
fn named_by_env(mut f: NetworkFile, net: &arc::Network, var: impl Fn(&str) -> Option<String>) -> Result<NetworkFile, String> {
    for (what, slot) in [("usdc", &mut f.existing.usdc), ("unb", &mut f.existing.unb), ("pool", &mut f.existing.pool)] {
        let name = existing_var(net, what);
        if let Some(v) = var(&name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
            *slot = Some(v.parse::<Address>().map_err(|_| format!("{name} is set to {v:?}, which isn't an address"))?);
        }
    }
    Ok(f)
}

/// A Uniswap v4 pool of UNB against USDC, the one `chain deploy` puts the adapter (`V4UnbPool`) over and builds
/// Settlement on. Named only on the operator's machine (`v4_pool`), never in a file: its key holds UNB's address.
#[derive(Clone, Debug, PartialEq)]
pub struct V4Pool {
    /// The v4 PoolManager.
    pub manager: Address,
    /// The pool key's hook, its fee (0x800000 when the hook sets it), and its tick spacing.
    pub hook: Address,
    pub fee: u32,
    pub tick_spacing: i32,
    /// What the hook takes of a buy's USDC before the swap, rounded up, in basis points.
    pub buy_fee_bps: u64,
    /// The LP fee a buy swaps at, in pips.
    pub lp_fee: u32,
}

impl V4Pool {
    /// The pool's key for `usdc` and `unb`: v4 orders a key's currencies by address.
    fn key(&self, usdc: Address, unb: Address) -> V4UnbPool::V4PoolKey {
        let (currency0, currency1) = if usdc < unb { (usdc, unb) } else { (unb, usdc) };
        V4UnbPool::V4PoolKey {
            currency0,
            currency1,
            fee: alloy::primitives::Uint::<24, 1>::from(self.fee),
            tickSpacing: alloy::primitives::Signed::<24, 1>::try_from(self.tick_spacing).expect("checked in v4_pool"),
            hooks: self.hook,
        }
    }

    /// Where the manager keeps the pool's first word (v4's `StateLibrary`: `pools` is slot 6), zero when no pool has
    /// that key.
    fn state_slot(&self, usdc: Address, unb: Address) -> FixedBytes<32> {
        use alloy::sol_types::SolValue;
        let id = keccak256(self.key(usdc, unb).abi_encode());
        keccak256((id, U256::from(6u64)).abi_encode())
    }
}

/// The variables that name a v4 pool (`V4Pool`), each `existing_var(net, …)`: for arc-mainnet
/// `UNBROWSE_ARC_MAINNET_V4_MANAGER`, `_V4_HOOK`, `_V4_FEE`, `_V4_TICK_SPACING`, `_V4_BUY_FEE_BPS` and `_V4_LP_FEE`.
pub const V4_VARS: [&str; 6] = ["v4_manager", "v4_hook", "v4_fee", "v4_tick_spacing", "v4_buy_fee_bps", "v4_lp_fee"];

/// The v4 pool the operator's variables name, if they name one: all of `V4_VARS`, or none. Some but not all set, or one
/// that doesn't read, is refused, so a typo never deploys past the pool it meant.
pub fn v4_pool(net: &arc::Network, var: impl Fn(&str) -> Option<String>) -> Result<Option<V4Pool>, String> {
    let got: Vec<(String, Option<String>)> = V4_VARS
        .iter()
        .map(|w| {
            let name = existing_var(net, w);
            let v = var(&name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
            (name, v)
        })
        .collect();
    if got.iter().all(|(_, v)| v.is_none()) {
        return Ok(None);
    }
    let missing: Vec<&str> = got.iter().filter(|(_, v)| v.is_none()).map(|(n, _)| n.as_str()).collect();
    if !missing.is_empty() {
        return Err(format!("a v4 pool is named by all of its variables; set {} too", missing.join(", ")));
    }
    let val = |i: usize| got[i].1.as_deref().unwrap_or_default();
    let addr = |i: usize| val(i).parse::<Address>().map_err(|_| format!("{} is set to {:?}, which isn't an address", got[i].0, val(i)));
    let num = |i: usize, most: i128| -> Result<i128, String> {
        let v = val(i);
        let n = match v.strip_prefix("0x") {
            Some(h) => i128::from_str_radix(h, 16),
            None => v.parse::<i128>(),
        };
        n.ok().filter(|n| *n >= 0 && *n <= most).ok_or_else(|| format!("{} is set to {v:?}, which isn't a number from 0 to {most}", got[i].0))
    };
    let spacing = num(3, 32_767)?;
    if spacing == 0 {
        return Err(format!("{} is 0; a pool's ticks are spaced by at least 1", got[3].0));
    }
    Ok(Some(V4Pool {
        manager: addr(0)?,
        hook: addr(1)?,
        fee: num(2, 0xFF_FFFF)? as u32,
        tick_spacing: spacing as i32,
        buy_fee_bps: num(4, 9_999)? as u64,
        lp_fee: num(5, 999_999)? as u32,
    }))
}

fn read_network_file(net: &arc::Network, home: &Path, shipped: &str) -> Result<NetworkFile, String> {
    // The owner's copy is a file the node keeps, so one read forward leaves its old bytes beside it; the built-in one
    // is part of the build.
    let (read, from) = match std::fs::read(home) {
        Ok(t) => (unbrowse_files::NETWORK.read_from(home, &t), home.display().to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (unbrowse_files::NETWORK.read(shipped.as_bytes()), format!("the built-in networks/{}.json", net.name)),
        Err(e) => return Err(format!("{} doesn't read ({e})", home.display())),
    };
    let f: NetworkFile = read.map_err(|r| match r {
        unbrowse_files::Refusal::Unreadable(e) => format!("{from} doesn't read ({e}); fix or remove it"),
        r => r.message(Path::new(&from)),
    })?;
    let chain_ids = std::iter::once(f.chain_id).chain(f.deployment.as_ref().map(|d| d.chain_id));
    if let Some(other) = chain_ids.into_iter().find(|id| *id != net.chain_id) {
        return Err(format!("{from} is for chain {other}, not {} ({})", net.name, net.chain_id));
    }
    Ok(f)
}

/// Why Settlement can't be used on a live network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Missing {
    /// The RPC didn't answer the question: worth asking again soon.
    Unreachable(String),
    /// The chain answered: there's no Settlement recorded, no contract where the file says, or one from other code.
    /// That changes only when someone deploys, so it is asked again rarely.
    Absent(String),
}

impl Missing {
    fn why(&self) -> &str {
        match self {
            Missing::Unreachable(w) | Missing::Absent(w) => w,
        }
    }
}

/// Whether a recorded deployment can be used: on the chain, made from this node's contracts.
async fn usable(p: &impl Provider, net: &arc::Network, d: &Deployment) -> Result<Deployment, Missing> {
    let code = p.get_code_at(d.settlement).await.map_err(|e| Missing::Unreachable(format!("reading Settlement on {}: {e}", net.name)))?;
    if code.is_empty() {
        return Err(Missing::Absent(format!("the {} network file names Settlement at {:#x}, but there's no contract there", net.name, d.settlement)));
    }
    // A deployment that records no code was written by hand; one that records other code talks another ABI.
    if !d.code.is_empty() && d.code != code_hash() {
        return Err(Missing::Absent(format!("Settlement on {} was deployed from other contracts than this node's; update the node", net.name)));
    }
    // Every amount on it is counted in its USDC's decimals, so they are the token's own word, not the file's: a file
    // written by hand, or before they were recorded, may say none or other ones.
    let usdc_decimals = USDC::new(d.usdc, p).decimals().call().await.map_err(|e| Missing::Unreachable(format!("reading Settlement's USDC on {}: {e}", net.name)))?;
    // The code hash covers the verifier's code, which Settlement's constructor makes, but not the trust anchors it was
    // given: a Settlement on any root but the DNS's own would let whoever signs that root decide every site's escrow.
    let s = LeanSettlement::new(d.settlement, p);
    let dnssec = s.dnssec().call().await.map_err(|e| Missing::Unreachable(format!("reading Settlement's DNSSEC verifier on {}: {e}", net.name)))?;
    let anchors = DnssecVerifier::new(dnssec, p).anchors().call().await.map_err(|e| Missing::Unreachable(format!("reading its trust anchors on {}: {e}", net.name)))?;
    if anchors.as_ref() != ROOT_ANCHORS {
        return Err(Missing::Absent(format!("Settlement on {} proves domains from other trust anchors than the DNS root's; update the network file", net.name)));
    }
    let escrow_wait = s.escrowWait().call().await.map_err(|e| Missing::Unreachable(format!("reading Settlement's escrow wait on {}: {e}", net.name)))?;
    // A key's cap is a daily limit because an epoch is a day: a Settlement counting epochs of another length would make
    // every limit the owner sets, and every "today" the node says, wrong.
    let epoch_length: u64 = s.epochLength().call().await.map_err(|e| Missing::Unreachable(format!("reading Settlement's epoch on {}: {e}", net.name)))?;
    if epoch_length != EPOCH {
        return Err(Missing::Absent(format!("Settlement on {} counts epochs of {epoch_length} s, not a day; update the network file", net.name)));
    }
    Ok(Deployment { usdc_decimals, dnssec, escrow_wait, ..d.clone() })
}

// ---- amounts ----
//
// The node holds every sum as a number of whole tokens (`f64`), and the chain as a count of a token's smallest units.
// Each token has its own decimals: Settlement's USDC those its deployment records (Arc's own USDC counts in 6 as an
// ERC-20, a devnet's test USDC in 18), UNB 18, and the chain's native gas 18 (Arc's gas is USDC, 18 decimals at the
// native level). A sum is turned into units by the decimal it is written as, never by multiplying a float, so a
// sum the owner typed or the chain said comes back as the same units every time.

/// The decimals UNB counts in; the node takes no UNB with others (`named`).
pub const UNB_DECIMALS: u8 = 18;
/// The decimals the chain's native gas counts in.
pub const GAS_DECIMALS: u8 = 18;

/// Which way a sum finer than a token's smallest unit goes when it is turned into units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Round {
    Down,
    Up,
}

/// `x` whole tokens as units of a token of `decimals`. A sum that isn't a number above zero is none.
fn units(x: f64, decimals: u8, round: Round) -> U256 {
    if !x.is_finite() || x <= 0.0 {
        return U256::ZERO;
    }
    // The shortest decimal that reads back as `x` (Rust never writes it with an exponent): the sum as it was written.
    let written = format!("{x}");
    let (int, frac) = written.split_once('.').unwrap_or((&written, ""));
    let d = usize::from(decimals);
    let (kept, past) = frac.split_at(frac.len().min(d));
    let Ok(mut n) = U256::from_str_radix(&format!("{int}{kept:0<d$}"), 10) else { return U256::MAX };
    if round == Round::Up && past.bytes().any(|b| b != b'0') {
        n = n.saturating_add(U256::from(1u8));
    }
    n
}

/// `x` units of a token of `decimals`, as whole tokens: the nearest number to the decimal they make.
fn whole(x: U256, decimals: u8) -> f64 {
    let d = usize::from(decimals);
    let digits = format!("{:0>w$}", x.to_string(), w = d + 1);
    let (int, frac) = digits.split_at(digits.len() - d);
    format!("{int}.{frac}").trim_end_matches('.').parse().unwrap_or(f64::MAX)
}

/// A sum of USDC moved or capped (a deposit, a withdrawal, a key's cap), in units of a USDC of `decimals`: rounded
/// down, so what goes on the chain never passes what the owner set.
pub fn usdc_units(x: f64, decimals: u8) -> U256 {
    units(x, decimals, Round::Down)
}

/// A fee in units of a USDC of `decimals`: rounded up, so a payer never pays less than the fee its contributor set,
/// and a line or voucher for a fee read from the chain is that fee's units exactly.
pub fn usdc_fee_units(x: f64, decimals: u8) -> U256 {
    units(x, decimals, Round::Up)
}

/// Units of a USDC of `decimals`, as whole USDC.
pub fn usdc_f(x: U256, decimals: u8) -> f64 {
    whole(x, decimals)
}

/// A sum of UNB (a bond, an unbonding, the faucet's), in units, rounded down.
pub fn unb_units(x: f64) -> U256 {
    units(x, UNB_DECIMALS, Round::Down)
}

/// Units of UNB, as whole UNB.
pub fn unb_f(x: U256) -> f64 {
    whole(x, UNB_DECIMALS)
}

/// A sum of the chain's native gas, in units, rounded down.
pub fn gas_units(x: f64) -> U256 {
    units(x, GAS_DECIMALS, Round::Down)
}

/// Units of the chain's native gas, as whole coins.
pub fn gas_f(x: U256) -> f64 {
    whole(x, GAS_DECIMALS)
}

/// What a deployment that recorded no decimals for its USDC counts in: every one made before they were recorded was a
/// test USDC of 18.
fn eighteen() -> u8 {
    18
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Deployment {
    pub usdc: Address,
    /// The decimals Settlement's USDC counts in, read from it once when the deployment is made (`decimals()`): every
    /// fee, deposit, cap, claim and earning on this deployment is in units of it.
    #[serde(default = "eighteen")]
    pub usdc_decimals: u8,
    pub unb: Address,
    /// The UNB/USDC pool Settlement swaps through (R9.27), fixed when it was deployed: nobody can name another.
    #[serde(default)]
    pub pool: Address,
    pub settlement: Address,
    /// Settlement's DNSSEC verifier (`LeanSettlement.dnssec()`), made by its constructor on `ROOT_ANCHORS`; zero in a
    /// deployment made before it existed.
    #[serde(default)]
    pub dnssec: Address,
    /// The epochs a proven domain waits before its escrow is released (`LeanSettlement.escrowWait()`).
    #[serde(default)]
    pub escrow_wait: u64,
    pub chain_id: u64,
    pub block: u64,
    /// The contracts' code this deployment was made from: when the node's contracts change, the devnet gets new ones.
    #[serde(default)]
    pub code: String,
}

impl Default for Deployment {
    fn default() -> Self {
        Deployment {
            usdc: Address::ZERO,
            usdc_decimals: eighteen(),
            unb: Address::ZERO,
            pool: Address::ZERO,
            settlement: Address::ZERO,
            dnssec: Address::ZERO,
            escrow_wait: 0,
            chain_id: 0,
            block: 0,
            code: String::new(),
        }
    }
}

impl Deployment {
    /// A sum of this deployment's USDC moved or capped, in its units (`usdc_units`).
    pub fn usdc_units(&self, x: f64) -> U256 {
        usdc_units(x, self.usdc_decimals)
    }

    /// A fee in this deployment's USDC, in its units (`usdc_fee_units`).
    pub fn fee_units(&self, x: f64) -> U256 {
        usdc_fee_units(x, self.usdc_decimals)
    }

    /// Units of this deployment's USDC, as whole USDC.
    pub fn usdc_f(&self, x: U256) -> f64 {
        usdc_f(x, self.usdc_decimals)
    }
}

/// What the node's contracts are, by their creation code.
fn code_hash() -> String {
    let mut all = LeanSettlement::BYTECODE.to_vec();
    all.extend_from_slice(&RouteStakes::BYTECODE);
    all.extend_from_slice(&SP1MockVerifier::BYTECODE);
    all.extend_from_slice(&SP1VerifierGroth16::BYTECODE);
    all.extend_from_slice(LEAK_PROGRAM.trim().as_bytes());
    all.extend_from_slice(&UNB::BYTECODE);
    all.extend_from_slice(&USDC::BYTECODE);
    all.extend_from_slice(&UnbPool::BYTECODE);
    format!("{:#x}", keccak256(&all))
}

pub struct Chain {
    anvil: Mutex<Option<Child>>,
    pub deployment: Mutex<Option<Deployment>>,
    /// The live network the chain started on; `None` on the devnet.
    live: Mutex<Option<Live>>,
    /// Where the network's registrations start, from its file (live only).
    registry_from: Mutex<Option<u64>>,
    /// Why Settlement can't be used on the live network, while it can't.
    unavailable: Mutex<Option<String>>,
}

impl Default for Chain {
    fn default() -> Self {
        Self {
            anvil: Mutex::new(None),
            deployment: Mutex::new(None),
            live: Mutex::new(None),
            registry_from: Mutex::new(None),
            unavailable: Mutex::new(None),
        }
    }
}

impl Drop for Chain {
    fn drop(&mut self) {
        if let Some(mut c) = self.anvil.lock().unwrap().take() {
            let _ = c.kill();
        }
    }
}

/// The key that deploys the devnet's contracts and runs its faucet, made for each devnet and kept in it. Anvil's own
/// accounts are not used: their keys are public, and on a fork of Arc anyone may already have changed them (account
/// #0 carries an EIP-7702 delegation on Arc testnet, so the ERC-8004 registry refuses to mint to it).
fn deployer() -> Result<PrivateKeySigner, String> {
    let path = dir().join("deployer.key");
    if let Ok(hex) = std::fs::read_to_string(&path) {
        return hex.trim().parse().map_err(|e: alloy::signers::local::LocalSignerError| e.to_string());
    }
    let key = PrivateKeySigner::random();
    std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
    std::fs::write(&path, format!("{:#x}", key.to_bytes())).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(key)
}

/// The devnet's mark: an account only its own secret names, and the balance the node gives it on a chain it starts.
/// The secret is made with the devnet and kept in it, readable by this user only, so a listener the node didn't start
/// counts as this devnet only if it holds the mark: another process that took the port can't know where to look.
fn devnet_mark() -> Result<(Address, U256), String> {
    let path = dir().join("mark.key");
    let saved = std::fs::read_to_string(&path).ok().and_then(|h| hex::decode(h.trim()).ok()).and_then(|b| <[u8; 32]>::try_from(b).ok());
    let secret = match saved {
        Some(s) => s,
        None => {
            let mut s = [0u8; 32];
            getrandom::fill(&mut s).map_err(|e| e.to_string())?;
            std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
            std::fs::write(&path, hex::encode(s)).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            }
            s
        }
    };
    Ok(mark_of(&secret))
}

fn mark_of(secret: &[u8; 32]) -> (Address, U256) {
    let account = Address::from_slice(&keccak256([&secret[..], b"unbrowse/devnet-mark/account"].concat())[12..]);
    let balance = U256::from_be_slice(&keccak256([&secret[..], b"unbrowse/devnet-mark/balance"].concat())[..8]) + U256::from(1u64);
    (account, balance)
}

/// What a devnet forks, recorded when it is made.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct DevnetNetwork {
    fork: Option<String>,
}

/// What this devnet forks, decided when it is made and kept for its life: Arc testnet, unless
/// `UNBROWSE_DEVNET_FORK=none`, or another Arc network named there, or nothing when that network doesn't answer. A
/// devnet made before this was recorded forks nothing.
async fn devnet_fork() -> Option<&'static arc::Network> {
    let path = dir().join("network.json");
    if path.exists() {
        let saved: DevnetNetwork = store::read_json(&path, &unbrowse_files::DEVNET_NETWORK);
        return saved.fork.as_deref().and_then(arc::by_name);
    }
    let wanted = if dir().join("state.json").exists() {
        None
    } else {
        match std::env::var("UNBROWSE_DEVNET_FORK").ok().as_deref() {
            Some("none") | Some("") => None,
            Some(name) => arc::by_name(name),
            None => Some(&arc::ARC_TESTNET),
        }
    };
    let fork = match wanted {
        Some(n) if answers(n).await => Some(n),
        _ => None,
    };
    let _ = store::write_json(&path, &unbrowse_files::DEVNET_NETWORK, &DevnetNetwork { fork: fork.map(|n| n.name.to_string()) });
    fork
}

/// Whether a network's RPC answers, as the chain it says it is.
async fn answers(n: &arc::Network) -> bool {
    let Ok(url) = n.rpc.parse() else { return false };
    let p = ProviderBuilder::new().connect_http(url);
    matches!(tokio::time::timeout(Duration::from_secs(5), p.get_chain_id()).await, Ok(Ok(id)) if id == n.chain_id)
}

fn anvil_bin() -> PathBuf {
    crate::store::user_home().join(".foundry").join("bin").join(format!("anvil{}", std::env::consts::EXE_SUFFIX))
}

pub(crate) fn owner_signer(keys: &(dyn KeyStore + Sync)) -> Result<PrivateKeySigner, String> {
    let root = RootKey::load(keys).map_err(|e| e.to_string())?;
    PrivateKeySigner::from_slice(&*root.secret()).map_err(|e| e.to_string())
}

pub(crate) fn agent_signer(keys: &(dyn KeyStore + Sync), index: u32) -> Result<PrivateKeySigner, String> {
    let root = RootKey::load(keys).map_err(|e| e.to_string())?;
    PrivateKeySigner::from_slice(&*root.agent(index).secret()).map_err(|e| e.to_string())
}

/// The RPC every provider uses: the live network's, or the devnet's on loopback.
pub(crate) fn url() -> reqwest_url::Url {
    match live() {
        Some(l) => l.rpc,
        None => format!("http://127.0.0.1:{}", port()).parse().expect("static url"),
    }
}

mod reqwest_url {
    pub use alloy::transports::http::reqwest::Url;
}

impl Chain {
    /// Starts the chain the node runs on (`chosen`). The devnet always has its contracts; a live network may have none
    /// recorded yet, and the node runs without them.
    pub async fn start(&self) -> Result<Option<Deployment>, String> {
        match chosen()? {
            Mode::Devnet => self.start_devnet().await.map(Some),
            Mode::Live(l) => self.start_live(l).await,
        }
    }

    /// Joins a live network: its RPC must answer as the chain it is named for, and its contracts are the ones its file
    /// records. Nothing is started and no cheat is used. With none recorded the node still runs (its identity, the
    /// peer network), and only what needs Settlement says why it can't.
    async fn start_live(&self, l: Live) -> Result<Option<Deployment>, String> {
        check_rpc(&l).await?;
        let file = network_file(l.net)?;
        set_live(Some(l.clone()));
        *self.live.lock().unwrap() = Some(l.clone());
        *self.registry_from.lock().unwrap() = file.registry_from;
        Ok(self.settle(&l, &file).await.ok())
    }

    /// Takes the Settlement `file` records on the live network `l`, if it can be used, or says why not.
    async fn settle(&self, l: &Live, file: &NetworkFile) -> Result<Deployment, Missing> {
        let p = ProviderBuilder::new().connect_http(l.rpc.clone());
        let found = match &file.deployment {
            Some(d) => usable(&p, l.net, d).await,
            None => Err(Missing::Absent(format!("Settlement isn't deployed on {} yet", l.net.name))),
        };
        match &found {
            Ok(d) => {
                *self.unavailable.lock().unwrap() = None;
                *self.deployment.lock().unwrap() = Some(d.clone());
            }
            Err(why) => *self.unavailable.lock().unwrap() = Some(why.why().to_string()),
        }
        found
    }

    /// Looks for Settlement again on a live network where it couldn't be used when the chain started: the network's
    /// file read afresh, the contract it names checked again. A node that started while its RPC didn't answer takes
    /// Settlement once it does, with no restart. `Ok` once Settlement is usable, as it always is on the devnet once
    /// started.
    pub async fn find_settlement(&self) -> Result<(), Missing> {
        if self.deployed().is_ok() {
            return Ok(());
        }
        let Some(l) = self.live.lock().unwrap().clone() else { return Err(Missing::Unreachable("the local chain is still starting".into())) };
        let file = network_file(l.net).map_err(Missing::Absent)?;
        *self.registry_from.lock().unwrap() = file.registry_from;
        self.settle(&l, &file).await.map(|_| ())
    }

    /// Starts Anvil (or finds it running) and deploys the contracts if this chain has never seen them.
    async fn start_devnet(&self) -> Result<Deployment, String> {
        set_live(None);
        std::fs::create_dir_all(dir()).map_err(|e| e.to_string())?;
        let probe = ProviderBuilder::new().connect_http(url());
        let mut started = false;
        if probe.get_chain_id().await.is_err() {
            let bin = anvil_bin();
            if !bin.exists() {
                return Err("Anvil isn't installed (~/.foundry/bin/anvil); run foundryup".into());
            }
            let mut anvil = Command::new(bin);
            // Loopback only, and no CORS: a web page in a browser on this machine can't drive the chain the node
            // trusts for its agents' caps, its listings and its fees.
            anvil.args(["--host", "127.0.0.1", "--port", &port().to_string(), "--no-cors", "--silent", "--state-interval", "5"]);
            // Anvil's finalized block runs two epochs behind its head; with none, each block is final as it is made,
            // as Arc's are, so a write the devnet mines counts at once (`rpc::finalized`).
            anvil.args(["--slots-in-an-epoch", &devnet_epoch_slots()?.to_string()]);
            match devnet_fork().await {
                // The fork brings the network's chain ID, base fee and contracts.
                Some(n) => anvil.args(["--fork-url", n.rpc]),
                None => anvil.args(["--chain-id", &arc::LOCAL_CHAIN_ID.to_string(), "--base-fee", &arc::BASE_FEE_FLOOR.to_string()]),
            };
            let mut child = anvil
                .arg("--state")
                .arg(dir().join("state.json"))
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("couldn't start Anvil: {e}"))?;
            // A fork reads its first state over the network.
            for _ in 0..300 {
                if probe.get_chain_id().await.is_ok() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            // An Anvil that couldn't take the port has stopped: what answers there is something else.
            if !matches!(child.try_wait(), Ok(None)) {
                return Err(format!("Anvil couldn't start on 127.0.0.1:{}: something else holds the port", port()));
            }
            *self.anvil.lock().unwrap() = Some(child);
            started = true;
        }
        let (mark, balance) = devnet_mark()?;
        if started {
            let _: serde_json::Value = probe.raw_request("anvil_setBalance".into(), (mark, balance)).await.map_err(|e| e.to_string())?;
        } else if probe.get_balance(mark).await.ok() != Some(balance) {
            return Err(format!(
                "something on 127.0.0.1:{} answers as a chain but can't show it is this node's devnet; stop it, or set UNBROWSE_DEVNET_PORT",
                port()
            ));
        }
        let saved: Option<Deployment> = store::read_json_opt(&dir().join("deployment.json"), &unbrowse_files::DEPLOYMENT);
        if let Some(d) = saved {
            let code = probe.get_code_at(d.settlement).await.map_err(|e| e.to_string())?;
            if !code.is_empty() && d.code == code_hash() {
                *self.deployment.lock().unwrap() = Some(d.clone());
                return Ok(d);
            }
        }
        let d = deploy_as(deployer()?, DEPLOY_GAS, &Existing::default(), None, devnet_usdc_decimals()?, None, escrow_wait(None)?).await?;
        store::write_json(&dir().join("deployment.json"), &unbrowse_files::DEPLOYMENT, &d)?;
        *self.deployment.lock().unwrap() = Some(d.clone());
        Ok(d)
    }

    pub fn deployed(&self) -> Result<Deployment, String> {
        if let Some(d) = self.deployment.lock().unwrap().clone() {
            return Ok(d);
        }
        Err(self.unavailable.lock().unwrap().clone().unwrap_or_else(|| "the local chain is still starting".into()))
    }

    /// The live network the chain started on; `None` on the devnet.
    pub fn network(&self) -> Option<&'static arc::Network> {
        self.live.lock().unwrap().as_ref().map(|l| l.net)
    }

    /// The ID of the chain the node runs on, once it has started: a live network's, or the devnet's.
    pub fn chain_id(&self) -> Result<u64, String> {
        match self.network() {
            Some(net) => Ok(net.chain_id),
            None => self.deployed().map(|d| d.chain_id),
        }
    }

    /// The block to read ERC-8004 registrations from: on a live network the one its file names (else its
    /// deployment's), on the devnet its first.
    pub fn registry_from(&self) -> Result<u64, String> {
        match self.network() {
            Some(_) => Ok(self.registry_from.lock().unwrap().or_else(|| self.deployed().ok().map(|d| d.block)).unwrap_or(0)),
            None => self.deployed().map(|d| d.block),
        }
    }

    /// Whether the chain the node reads runs on this machine, as the devnet's Anvil does: then only nodes on this
    /// machine share its registry, and the peer network stays on loopback.
    pub fn is_local(&self) -> bool {
        url().host_str().is_some_and(|h| h == "localhost" || h.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback()))
    }
}

fn tx_hash<T: std::fmt::Debug>(r: &alloy::rpc::types::TransactionReceipt<T>) -> String {
    format!("{:#x}", r.transaction_hash)
}

/// Sends a write and waits for it to be mined (`rpc::mined!`: one write at a time, each bounded), giving its hash.
macro_rules! send {
    ($call:expr, $what:expr) => {{
        let receipt = crate::rpc::mined!($call, $what);
        if !receipt.status() {
            return Err(format!("{} was reverted", $what));
        }
        tx_hash(&receipt)
    }};
}

/// The decimals a devnet's test USDC counts in: 18 unless `UNBROWSE_DEVNET_USDC_DECIMALS` names others, as a test of
/// a USDC with Arc's 6 does. Read when the devnet deploys its contracts.
fn devnet_usdc_decimals() -> Result<u8, String> {
    match std::env::var("UNBROWSE_DEVNET_USDC_DECIMALS").ok().filter(|v| !v.trim().is_empty()) {
        None => Ok(18),
        Some(v) => v.trim().parse().ok().filter(|d| *d <= 36).ok_or_else(|| format!("UNBROWSE_DEVNET_USDC_DECIMALS={v} isn't a number of decimals")),
    }
}

/// The slots in an epoch of the devnet's Anvil: 0, so its blocks are final as they are made, as Arc's are, unless
/// `UNBROWSE_DEVNET_EPOCH_SLOTS` names more, as a test of a chain whose blocks become final later does (Anvil's
/// finalized block is then two epochs behind its head). Read when the devnet's Anvil starts.
fn devnet_epoch_slots() -> Result<u64, String> {
    match std::env::var("UNBROWSE_DEVNET_EPOCH_SLOTS").ok().filter(|v| !v.trim().is_empty()) {
        None => Ok(0),
        Some(v) => v.trim().parse().map_err(|_| format!("UNBROWSE_DEVNET_EPOCH_SLOTS={v} isn't a number of slots")),
    }
}

/// What a stand-in pool is seeded with, in whole tokens of each: its depth and its opening price (USDC a UNB is
/// `usdc / unb`). Set by whoever deploys; the devnet's is `POOL_SEED` of each, minted from its own faucets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PoolSeed {
    pub usdc: f64,
    pub unb: f64,
}

/// Deploys LeanSettlement signed by `signer`, with the spec's constructor values, on the USDC, UNB and pool `existing`
/// names, deploying a stand-in for each it doesn't: the test tokens (a test USDC of `test_usdc_decimals`), whose
/// faucets the signer then owns, and a constant-product pool of the two, seeded with `seed`. The seed of a token the
/// signer deployed is minted; of one the network has, it comes from the signer's own balance, checked before anything
/// is sent. With no seed, a pool of two test tokens gets `POOL_SEED` of each, and a deploy that would stand one up
/// beside a network's own token is refused: how much of real money goes into it is never assumed. The signer is
/// Settlement's platform-share recipient and has no other power over it: the pool, the DNSSEC trust anchors
/// (`ROOT_ANCHORS`) and the escrow wait (`escrow_wait`) are fixed by the deploy.
async fn deploy_as(
    signer: PrivateKeySigner,
    gas: u64,
    existing: &Existing,
    v4: Option<&V4Pool>,
    test_usdc_decimals: u8,
    seed: Option<PoolSeed>,
    escrow_wait: u64,
) -> Result<Deployment, String> {
    let me = signer.address();
    let platform = me;
    let p = paying(signer, gas).await?;
    let made = |what: &str, r: &alloy::rpc::types::TransactionReceipt| -> Result<Address, String> {
        if !r.status() {
            return Err(format!("deploying {what} was reverted"));
        }
        r.contract_address.ok_or_else(|| format!("deploying {what}: no contract address"))
    };
    let mut want = named(&p, existing).await?;
    // UNB's v4 pool: its key must name a pool on the manager, read before anything is sent, and the adapter over it is
    // Settlement's pool. The tokens were checked above; the adapter's constructor checks they are the key's pair.
    if let Some(v) = v4 {
        let (Some(usdc), Some(unb)) = (want.usdc, want.unb) else {
            return Err("a v4 pool's key pairs the network's USDC and UNB; name both".into());
        };
        let first = V4Manager::new(v.manager, &p).extsload(v.state_slot(usdc, unb)).call().await.map_err(|e| format!("reading the v4 PoolManager at {:#x}: {e}", v.manager))?;
        if first.is_zero() {
            return Err(format!("the v4 PoolManager at {:#x} has no pool with that key: check its hook, fee and tick spacing", v.manager));
        }
        let adapter = made(
            "the v4 pool's adapter",
            &crate::rpc::mined!(
                V4UnbPool::deploy_builder(&p, v.manager, v.key(usdc, unb), usdc, U256::from(v.buy_fee_bps), alloy::primitives::Uint::<24, 1>::from(v.lp_fee)),
                "deploy the v4 pool's adapter"
            ),
        )?;
        let reserve = V4UnbPool::new(adapter, &p).reserveUsdc().call().await.map_err(|e| format!("reading the v4 pool's depth: {e}"))?;
        if reserve.is_zero() {
            return Err(format!("the v4 pool has no liquidity at its price; Settlement would never swap through it (adapter {adapter:#x})"));
        }
        want.pool = Some(adapter);
    }
    // Fees settle in USDC and the bond in UNB (spec §41). Each is the network's own when its file names it, else the
    // test token, on a live network too until it names one.
    let usdc_decimals = match want.usdc {
        Some(a) => USDC::new(a, &p).decimals().call().await.map_err(|e| format!("reading USDC's decimals: {e}"))?,
        None => test_usdc_decimals,
    };
    let minted = want.usdc.is_none() && want.unb.is_none();
    let seed = match (want.pool, seed) {
        (Some(_), _) => None,
        (None, Some(s)) => Some(s),
        (None, None) if minted => Some(PoolSeed { usdc: POOL_SEED as f64, unb: POOL_SEED as f64 }),
        (None, None) => {
            return Err("the network's file names its own token but no pool, so a stand-in pool is deployed beside it: say how much USDC and UNB to seed it with (`chain deploy --pool <usdc> <unb>`)".into())
        }
    };
    let seed_units = seed.map(|s| (usdc_units(s.usdc, usdc_decimals), unb_units(s.unb)));
    if let Some((u, b)) = seed_units {
        if u.is_zero() || b.is_zero() {
            return Err("a pool is seeded with some of each token".into());
        }
        // A seed of the network's own token comes from what the signer holds: checked before anything is sent.
        for (what, token, need, decimals) in [("USDC", want.usdc, u, usdc_decimals), ("UNB", want.unb, b, UNB_DECIMALS)] {
            let Some(token) = token else { continue };
            let held = USDC::new(token, &p).balanceOf(me).call().await.map_err(|e| format!("reading the {what} held: {e}"))?;
            if held < need {
                return Err(format!("{me:#x} holds {} {what} and the pool's seed is {}", whole(held, decimals), whole(need, decimals)));
            }
        }
    }
    let usdc = match want.usdc {
        Some(a) => a,
        None => made("USDC", &crate::rpc::mined!(USDC::deploy_builder(&p, usdc_decimals), "deploy USDC"))?,
    };
    let token = match want.unb {
        Some(a) => a,
        None => made("UNB", &crate::rpc::mined!(UNB::deploy_builder(&p), "deploy UNB"))?,
    };
    let pool = match want.pool {
        Some(a) => a,
        None => {
            let pool = made("the pool", &crate::rpc::mined!(UnbPool::deploy_builder(&p, usdc, token), "deploy the pool"))?;
            if let Some((u, b)) = seed_units {
                if want.usdc.is_none() {
                    let _ = send!(USDC::new(usdc, &p).faucet(me, u), "minting the pool's USDC");
                }
                if want.unb.is_none() {
                    let _ = send!(UNB::new(token, &p).faucet(me, b), "minting the pool's UNB");
                }
                let _ = send!(USDC::new(usdc, &p).approve(pool, u), "approving the pool's USDC");
                let _ = send!(UNB::new(token, &p).approve(pool, b), "approving the pool's UNB");
                let _ = send!(UnbPool::new(pool, &p).addLiquidity(u, b, U256::ZERO, me), "seeding the pool");
            }
            pool
        }
    };
    // Listings checks a listing's signer against its ERC-8004 identity in the chain's registry (R2.14); a chain with
    // none known (a plain devnet) gives none, and an identity then speaks for itself.
    let chain_id = p.get_chain_id().await.map_err(|e| e.to_string())?;
    let identity = arc::by_chain_id(chain_id).map(|n| n.identity).unwrap_or(Address::ZERO);
    // The route stakes' books (R6.24 to R6.27) name the Settlement this key deploys next, and Settlement's constructor
    // refuses books that name another: they are a contract of their own because Settlement's creation code has no room
    // for them under EIP-3860's limit.
    // The leak proof's verifier (R6.15 (b), `fraud.proof_system`): SP1's Groth16 verifier, or its mock shape on a devnet
    // asked for one. Made first, so the route stakes are still the key's next contract but one before Settlement.
    let verifier = if leak_mock() {
        made("the mock leak verifier", &crate::rpc::mined!(SP1MockVerifier::deploy_builder(&p), "deploy the mock leak verifier"))?
    } else {
        made("the leak verifier", &crate::rpc::mined!(SP1VerifierGroth16::deploy_builder(&p), "deploy the leak verifier"))?
    };
    let program: FixedBytes<32> = LEAK_PROGRAM.trim().parse().map_err(|_| "the pinned leak program's key isn't 32 bytes of hex".to_string())?;
    let me = p.default_signer_address();
    let nonce = p.get_transaction_count(me).pending().await.map_err(|e| e.to_string())?;
    let stakes = made(
        "the route stakes",
        &crate::rpc::mined!(RouteStakes::deploy_builder(&p, me.create(nonce + 1), EPOCH, verifier, program), "deploy the route stakes"),
    )?;
    let receipt = crate::rpc::mined!(
        LeanSettlement::deploy_builder(
            &p,
            usdc,
            token,
            EPOCH,
            unb_units(BOND_FLOOR as f64),
            unb_units(BOND_OPEN as f64),
            UNBOND,
            platform,
            pool,
            Bytes::from_static(&ROOT_ANCHORS),
            escrow_wait,
            identity,
            stakes
        ),
        "deploy Settlement"
    );
    let settlement = made("Settlement", &receipt)?;
    // Its constructor made the verifier.
    let dnssec = LeanSettlement::new(settlement, &p).dnssec().call().await.map_err(|e| format!("reading Settlement's DNSSEC verifier: {e}"))?;
    // Settlement's logs start in the block that made it.
    let block = receipt.block_number.ok_or("deploy Settlement: no block")?;
    Ok(Deployment { usdc, usdc_decimals, unb: token, pool, settlement, dnssec, escrow_wait, chain_id, block, code: code_hash() })
}

/// The contracts a network names, checked before anything is sent: each is a contract, a named pool's pair fills in
/// the tokens left out and must match the ones named, and a named UNB counts in 18 decimals, as the node counts UNB.
/// A named USDC may count in any: the deployment records its own (Arc's has 6).
async fn named(p: &impl Provider, existing: &Existing) -> Result<Existing, String> {
    let mut want = existing.clone();
    for (what, a) in [("USDC", want.usdc), ("UNB", want.unb), ("the pool", want.pool)] {
        if let Some(a) = a {
            if p.get_code_at(a).await.map_err(|e| e.to_string())?.is_empty() {
                return Err(format!("the network file names {what} at {a:#x}, but there's no contract there"));
            }
        }
    }
    if let Some(pool) = want.pool {
        let pl = UnbPool::new(pool, p);
        let pair = [("USDC", &mut want.usdc, pl.usdc().call().await), ("UNB", &mut want.unb, pl.unb().call().await)];
        for (what, mine, theirs) in pair {
            let theirs = theirs.map_err(|e| format!("reading the pool's {what}: {e}"))?;
            match mine {
                Some(a) if *a != theirs => return Err(format!("the network file names {what} {a:#x}, but its pool trades {theirs:#x}")),
                _ => *mine = Some(theirs),
            }
        }
    }
    if let Some(a) = want.unb {
        let d = UNB::new(a, p).decimals().call().await.map_err(|e| format!("reading UNB's decimals: {e}"))?;
        if d != UNB_DECIMALS {
            return Err(format!("UNB at {a:#x} counts in {d} decimals; the node counts UNB in {UNB_DECIMALS}"));
        }
    }
    Ok(want)
}

/// On Arc mainnet a deploy builds on UNB's live token and its existing public pool and never stands up its own, nor a
/// test USDC (spec §75.4): the stand-ins are for devnets and the testnet. Their addresses come from the operator's own
/// machine at deploy time, never from the file the build ships, which names neither: either an `IUnbPool` with
/// `UNBROWSE_ARC_MAINNET_POOL` (and `_UNB`, else read from the pool), or `existing` in
/// `~/.unbrowse/networks/arc-mainnet.json`; or UNB's v4 pool by its key (`v4_pool`, the `_V4_*` variables, with
/// `_UNB`), which the deploy puts its adapter over.
pub fn mainnet_guard(net: &arc::Network, existing: &Existing, v4: Option<&V4Pool>, seed: Option<PoolSeed>) -> Result<(), String> {
    if net.chain_id != arc::ARC_MAINNET.chain_id {
        return Ok(());
    }
    let shipped: NetworkFile = serde_json::from_str(net.file).map_err(|e| e.to_string())?;
    if shipped.existing.unb.is_some() || shipped.existing.pool.is_some() {
        return Err(format!("the built-in networks/{}.json names a UNB or a pool; it must name neither, so a deploy takes them from the operator's machine", net.name));
    }
    if existing.usdc != Some(net.usdc) {
        return Err(format!("on {} Settlement's USDC is Arc's own; a deploy never stands up a test USDC there", net.name));
    }
    if seed.is_some() {
        return Err(format!("on {} a deploy never seeds a pool of its own: it builds on UNB's existing public pool", net.name));
    }
    if existing.pool.is_none() && v4.is_none() {
        return Err(format!(
            "on {} a deploy never deploys its own UNB or pool: name UNB's existing pool (and UNB, else it is read from the pool) with {} and {}, or under `existing` in {}; or UNB's v4 pool by its key with {} and {}",
            net.name,
            existing_var(net, "pool"),
            existing_var(net, "unb"),
            home_network_file(net).display(),
            existing_var(net, "unb"),
            V4_VARS.iter().map(|w| existing_var(net, w)).collect::<Vec<_>>().join(", "),
        ));
    }
    Ok(())
}

/// What a deploy on a v4 pool needs besides its key: the USDC and UNB the key pairs, and no other pool named beside it.
fn v4_guard(net: &arc::Network, existing: &Existing, v4: &V4Pool, seed: Option<PoolSeed>) -> Result<(Address, Address), String> {
    if existing.pool.is_some() {
        return Err(format!("both a pool ({}) and a v4 pool ({}) are named; Settlement swaps through one", existing_var(net, "pool"), existing_var(net, "v4_manager")));
    }
    if seed.is_some() {
        return Err("a deploy on a v4 pool seeds nothing: the pool is UNB's own".into());
    }
    let usdc = existing.usdc.ok_or_else(|| format!("a v4 pool's key pairs UNB with the network's USDC; name it with {}", existing_var(net, "usdc")))?;
    let unb = existing.unb.ok_or_else(|| format!("a v4 pool's key names UNB; name it with {}", existing_var(net, "unb")))?;
    if v4.manager == Address::ZERO {
        return Err(format!("{} is the zero address", existing_var(net, "v4_manager")));
    }
    Ok((usdc, unb))
}

/// Deploys the contracts every node on a live network shares, signed by the owner's key: Settlement, with the owner as
/// its platform-share recipient (its only part in it), on the USDC, UNB and pool the network's file names under `existing`, and a
/// stand-in for each it doesn't (test tokens whose faucets the owner then holds, a pool seeded with `seed`). Only the owner runs this, by
/// hand (`unbrowse-node chain deploy`); never when the network's file already names a Settlement on chain, since a
/// second one would split the network. Writes the owner's copy of the network's file, and returns where.
pub async fn deploy_shared(l: &Live, keys: &(dyn KeyStore + Sync), seed: Option<PoolSeed>) -> Result<(PathBuf, NetworkFile), String> {
    check_rpc(l).await?;
    let mut file = network_file(l.net)?;
    set_live(Some(l.clone()));
    if let Some(d) = &file.deployment {
        let p = ProviderBuilder::new().connect_http(l.rpc.clone());
        if !p.get_code_at(d.settlement).await.map_err(|e| e.to_string())?.is_empty() {
            return Err(format!("Settlement is already deployed on {} at {:#x}; a second deployment would split the network", l.net.name, d.settlement));
        }
    }
    let v4 = v4_pool(l.net, |k| std::env::var(k).ok())?;
    mainnet_guard(l.net, &file.existing, v4.as_ref(), seed)?;
    if let Some(v) = &v4 {
        v4_guard(l.net, &file.existing, v, seed)?;
    }
    let d = deploy_as(owner_signer(keys)?, DEPLOY_GAS, &file.existing, v4.as_ref(), 18, seed, escrow_wait(file.escrow_wait)?).await?;
    file.network = l.net.name.into();
    file.chain_id = l.net.chain_id;
    file.deployment = Some(d);
    let path = home_network_file(l.net);
    store::write_json(&path, &unbrowse_files::NETWORK, &file)?;
    Ok((path, file))
}

/// About what one of the node's ordinary writes takes: the gas below which the owner is told the node can't pay for
/// its writes (`gas_short`). Each write is still checked against its own estimate as it is sent (`short_of`), and a
/// claim is sized to what the node holds (`claim_fits`).
pub(crate) const WRITE_GAS: u64 = 1_000_000;
/// The gas deploying the tokens, the pool, seeding it and Settlement (with the DNSSEC verifier its constructor makes)
/// take together, with room: about 11.6 million on a local Anvil.
const DEPLOY_GAS: u64 = 16_000_000;

/// A provider that signs as `signer`, paying its own gas. Nothing is checked ahead: each write checks its own gas as
/// it is sent (`rpc::mined!`).
pub(crate) async fn as_signer(signer: PrivateKeySigner) -> Result<impl Provider + WalletProvider<Wallet = crate::rpc::NodeWallet> + Clone, String> {
    paying(signer, 0).await
}

/// The same, once the signer can pay for `gas` ahead of the writes it is for (a deploy's several). On the devnet
/// Anvil's own cheat tops it up when it runs low; on a live network the gas is real and the signer's own, so one that
/// can't pay is told where to get it, and nothing is sent.
async fn paying(signer: PrivateKeySigner, gas: u64) -> Result<impl Provider + WalletProvider<Wallet = crate::rpc::NodeWallet> + Clone, String> {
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
const LOG_WINDOW: u64 = 10_000;

/// Inclusive block windows covering `from..=to`, none wider than `LOG_WINDOW`.
fn log_windows(from: u64, to: u64) -> Vec<(u64, u64)> {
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
async fn settlement_logs(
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

fn log(what: &str, kind: &str, unb_amount: Option<f64>, tx: &str, note: Option<String>) {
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

/// How the contract splits each fee, in percent: `CONTRIB_PCT`, `SITE_PCT`, `PLATFORM_PCT` and `HOLDERS_PCT` in
/// `LeanSettlement.sol` (spec §47.2), and the burn, the rest. The node's one statement of it: what it reads earnings
/// back with, and what the owner's windows show.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Split {
    pub contributor: u8,
    pub site: u8,
    pub platform: u8,
    pub serving: u8,
    pub burn: u8,
}

pub const SPLIT: Split = Split { contributor: 55, site: 30, platform: 5, serving: 5, burn: 5 };

impl Split {
    /// The contributor's share, as a fraction of the fee.
    pub fn contributor_share(self) -> f64 {
        f64::from(self.contributor) / 100.0
    }

    /// As the activity log says it.
    pub fn said(self) -> String {
        format!(
            "{}% contributor (30% of it to the route's stakers while stake counts there), {}% the site escrow, {}% platform, {}% the serving node, {}% burned",
            self.contributor, self.site, self.platform, self.serving, self.burn
        )
    }
}

#[derive(Serialize)]
pub struct WalletView {
    pub address: String,
    pub chain_id: u64,
    pub block: u64,
    pub epoch: u64,
    pub epoch_ends_in: u64,
    pub usdc: String,
    pub unb: String,
    pub settlement: String,
    /// Settlement's USDC in the owner's wallet. Where that USDC is the chain's gas (Arc's own), this is the gas too.
    pub held: f64,
    pub unb_held: f64,
    pub deposit: f64,
    pub pending_withdrawal: f64,
    pub withdraw_epoch: u64,
    /// The wallet's one entry bond (§33.2), all in UNB: what it has posted and withheld, what withholding fills it to
    /// (its base price, R6.8; `bond_target` is that same number, kept for clients that read it), its base (join) price,
    /// how much of it is assigned to routes (R6.24), and any stake on its way out. The network join price is what a new
    /// wallet would pay to join now.
    pub bond_filled: f64,
    pub bond_target: f64,
    pub bond_assigned: f64,
    pub bond_base: f64,
    pub bond_unbonding: f64,
    pub bond_unbond_epoch: u64,
    pub bond_join_epoch: u64,
    /// Whether the wallet has left (R6.14) and not listed since: its whole bond is unbonding and its entries are out of
    /// the live set.
    pub bond_left: bool,
    pub join_price: f64,
    /// UNB delegated to this wallet, counting in its bond (R6.30); its commission in percent, the next and when it
    /// applies; and its mark: the epoch it ends at (in the past once ended) and how many it has had (R6.33).
    pub bond_delegated: f64,
    pub commission: f64,
    pub next_commission: f64,
    pub commission_from: u64,
    pub marked_until: u64,
    pub marks: u64,
    pub earned: Earned,
    /// Earnings still vesting (locked until §33's vesting window passes) and those vested and withdrawable now, in USDC.
    pub vesting: f64,
    pub vested: f64,
    /// The node's detail fee, for every route it lists, and how it moves.
    pub fee: f64,
    pub pricing: store::Pricing,
    /// How each fee is split (`SPLIT`).
    pub split: Split,
}

#[derive(Default, Serialize)]
pub struct Earned {
    /// Paid to this identity by claims, by role, all time: as the entry that served (the contributor share less what
    /// the route's pool took), as the node that served, and from route pools its stake earned and it collected.
    pub entries: f64,
    /// The serving share of the lines that named this node as their server.
    pub holding: f64,
    pub pool: f64,
    /// Lines claimed for this identity's entries, all time.
    pub lines: u64,
    pub by_day: Vec<(u64, f64)>,
}

pub async fn wallet(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<WalletView, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let s = LeanSettlement::new(d.settlement, &p);
    let epoch: u64 = s.epoch().call().await.map_err(|e| e.to_string())?;
    let now = p.get_block_by_number(alloy::eips::BlockNumberOrTag::Latest).await.map_err(|e| e.to_string())?.map(|b| b.header.timestamp).unwrap_or(0);
    let acct = s.account(me).call().await.map_err(|e| e.to_string())?;
    let bond = s.bondOf(me).call().await.map_err(|e| e.to_string())?;
    let join_price = s.joinPriceNow().call().await.map_err(|e| e.to_string())?;
    let held = USDC::new(d.usdc, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?;
    let unb_held = UNB::new(d.unb, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?;
    let vesting = s.vestingOf(me).call().await.map_err(|e| e.to_string())?;
    let vested = s.vestedOf(me).call().await.map_err(|e| e.to_string())?;
    let block = p.get_block_number().await.map_err(|e| e.to_string())?;
    let st = RouteStakes::new(stakes_of(&p, &d).await?, &p);
    let vault = st.vaultOf(me).call().await.map_err(|e| e.to_string())?;
    let mark = st.markOf(me).call().await.map_err(|e| e.to_string())?;
    Ok(WalletView {
        address: format!("{me:#x}"),
        chain_id: d.chain_id,
        block,
        epoch,
        epoch_ends_in: (epoch + 1) * EPOCH - now.min((epoch + 1) * EPOCH),
        usdc: format!("{:#x}", d.usdc),
        unb: format!("{:#x}", d.unb),
        settlement: format!("{:#x}", d.settlement),
        held: d.usdc_f(held),
        unb_held: unb_f(unb_held),
        deposit: d.usdc_f(acct.balance),
        pending_withdrawal: d.usdc_f(acct.pending),
        withdraw_epoch: acct.availableAt,
        bond_filled: unb_f(bond.filled),
        bond_target: unb_f(bond.base),
        bond_assigned: unb_f(bond.assigned),
        bond_base: unb_f(bond.base),
        bond_unbonding: unb_f(bond.unbonding),
        bond_unbond_epoch: bond.unbondAt,
        bond_join_epoch: bond.joinedEpoch,
        bond_left: bond.left,
        join_price: unb_f(join_price),
        bond_delegated: unb_f(vault.unb),
        commission: vault.kappa.saturating_to::<u64>() as f64 / 100.0,
        next_commission: vault.nextKappa.saturating_to::<u64>() as f64 / 100.0,
        commission_from: vault.kappaAt,
        marked_until: mark.until,
        marks: mark.count as u64,
        earned: earned(&p, &d, me).await.unwrap_or_default(),
        vesting: d.usdc_f(vesting),
        vested: d.usdc_f(vested),
        fee: d.usdc_f(s.feeOf(me).call().await.map_err(|e| e.to_string())?),
        pricing: store::load_pricing(),
        split: SPLIT,
    })
}

/// What the Money screen reads of the node's own wallet (`crate::money`), cheaply: no event logs. All USDC but the
/// security hold, which is UNB.
#[derive(Clone, Debug, Default)]
pub struct MoneyParts {
    /// Settlement's USDC at the node's address.
    pub held: f64,
    /// Its deposit, all of it, and what agents can still draw on (less a withdrawal it asked for).
    pub deposit: f64,
    pub spendable: f64,
    /// Of what is held, what the node keeps for its own network fees: where USDC is the chain's gas, at least a claim
    /// batch's gas or the owner's gas reserve; none where gas is apart (`top_up`).
    pub keep: f64,
    /// Earnings vesting, and vested and ready to cash out.
    pub vesting: f64,
    pub vested: f64,
    /// UNB in the bond.
    pub bond_filled: f64,
}

pub async fn money_parts(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<MoneyParts, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let s = LeanSettlement::new(d.settlement, &p);
    let acct = s.account(me).call().await.map_err(|e| e.to_string())?;
    let held = USDC::new(d.usdc, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?;
    let spendable = s.spendable(me).call().await.map_err(|e| e.to_string())?;
    let keep = match chain.network() {
        Some(net) if gas_is_usdc(net, &d) => {
            let price = p.get_gas_price().await.map_err(|e| e.to_string())?;
            store::load_settings().gas_reserve_usdc.max(gas_f(claim_reserve(price)))
        }
        _ => 0.0,
    };
    Ok(MoneyParts {
        held: d.usdc_f(held),
        deposit: d.usdc_f(acct.balance),
        spendable: d.usdc_f(spendable),
        keep,
        vesting: d.usdc_f(s.vestingOf(me).call().await.map_err(|e| e.to_string())?),
        vested: d.usdc_f(s.vestedOf(me).call().await.map_err(|e| e.to_string())?),
        bond_filled: unb_f(s.bondOf(me).call().await.map_err(|e| e.to_string())?.filled),
    })
}

/// What this node's agents signed for and not yet seen claimed, in every voucher epoch still claimable at `epoch`:
/// already spent, though the deposit still shows it until the claim (`unclaimed`).
pub fn signed_unclaimed(epoch: u64) -> f64 {
    unclaimed(&dir().join("receipts"), epoch).unwrap_or(0.0)
}

/// What this identity earned, read back from the chain's events: the contributor's share of each claimed line of its
/// entries (Claimed), less what the line's route pool took (`RouteStakes.Pooled`, the log just before the line's
/// `Claimed`); what it collected from route pools (PoolCollected); and everything claims and collections credited it
/// (Vesting, and BondWithheld while its bond was short), whose rest is the serving share of the lines that named it as
/// their server, whatever it holds on chain.
async fn earned(p: &impl Provider, d: &Deployment, me: Address) -> Result<Earned, String> {
    use alloy::sol_types::SolEvent;
    let s = LeanSettlement::new(d.settlement, p);
    let day_of = |n: Option<u64>| async move {
        match n {
            Some(n) => p.get_block_by_number(n.into()).await.ok().flatten().map(|b| b.header.timestamp / EPOCH).unwrap_or(0),
            None => 0,
        }
    };
    let claimed = settlement_logs(p, d, LeanSettlement::Claimed::SIGNATURE_HASH, d.block, None).await?;
    // What each line's route pool took, keyed by the transaction and the index of the line's Claimed log after it.
    let stakes = stakes_of(p, d).await?;
    let pooled_filter = alloy::rpc::types::Filter::new().address(stakes).event_signature(RouteStakes::Pooled::SIGNATURE_HASH);
    let mut pooled: std::collections::HashMap<(Option<FixedBytes<32>>, u64), U256> = Default::default();
    for l in logs(p, pooled_filter, d.block, None).await? {
        let Ok(ev) = RouteStakes::Pooled::decode_log(&l.inner) else { continue };
        if let Some(i) = l.log_index {
            pooled.insert((l.transaction_hash, i + 1), ev.amount);
        }
    }
    let mut out = Earned::default();
    for l in claimed {
        let Ok(ev) = LeanSettlement::Claimed::decode_log(&l.inner) else { continue };
        if s.entry(ev.entryId).call().await.map_err(|e| e.to_string())?.contributor == me {
            let took = l.log_index.and_then(|i| pooled.get(&(l.transaction_hash, i))).map(|a| d.usdc_f(*a)).unwrap_or(0.0);
            out.entries += d.usdc_f(ev.amount) * SPLIT.contributor_share() - took;
            out.lines += 1;
        }
    }
    let mine = |event: FixedBytes<32>| alloy::rpc::types::Filter::new().address(d.settlement).event_signature(event).topic1(me.into_word());
    for l in logs(p, mine(LeanSettlement::PoolCollected::SIGNATURE_HASH), d.block, None).await? {
        let Ok(ev) = LeanSettlement::PoolCollected::decode_log(&l.inner) else { continue };
        out.pool += d.usdc_f(ev.amount);
    }
    let mut days: std::collections::BTreeMap<u64, f64> = Default::default();
    let mut credited = 0.0;
    for l in logs(p, mine(LeanSettlement::Vesting::SIGNATURE_HASH), d.block, None).await? {
        let Ok(ev) = LeanSettlement::Vesting::decode_log(&l.inner) else { continue };
        credited += d.usdc_f(ev.amount);
        *days.entry(day_of(l.block_number).await).or_default() += d.usdc_f(ev.amount);
    }
    for l in logs(p, mine(LeanSettlement::BondWithheld::SIGNATURE_HASH), d.block, None).await? {
        let Ok(ev) = LeanSettlement::BondWithheld::decode_log(&l.inner) else { continue };
        credited += d.usdc_f(ev.usdcWithheld);
        *days.entry(day_of(l.block_number).await).or_default() += d.usdc_f(ev.usdcWithheld);
    }
    out.holding = (credited - out.entries - out.pool).max(0.0);
    out.by_day = days.into_iter().collect();
    Ok(out)
}

/// Mints test UNB to the owner. On the devnet its own deployer mints; on a live network only UNB's owner can, so the
/// node's owner mints there only if they deployed it.
pub async fn faucet(chain: &Chain, keys: &(dyn KeyStore + Sync), amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    match chain.network() {
        // The devnet's deployer owns both test tokens and mints them.
        None => {
            let p = as_signer(deployer()?).await?;
            let _ = send!(USDC::new(d.usdc, &p).faucet(me, d.usdc_units(amount)), "the USDC faucet");
            let tx = send!(UNB::new(d.unb, &p).faucet(me, unb_units(amount)), "the UNB faucet");
            log("Test USDC and UNB from the devnet faucet", "deposit", Some(amount), &tx, Some("Devnet only: on Arc you fund USDC and buy UNB through the pool".into()));
            Ok(tx)
        }
        // On a live network only a token this node's owner deployed mints: the test UNB, and a test USDC where the
        // network had no USDC of its own. The network's own USDC is funded from its faucet, never minted here.
        Some(net) => {
            let read = ProviderBuilder::new().connect_http(url());
            let owner = UNB::new(d.unb, &read).owner().call().await.map_err(|e| e.to_string())?;
            if owner != me {
                return Err(format!("test UNB on {} is minted only by whoever deployed it there ({owner:#x}); this node's owner didn't", net.name));
            }
            let p = as_signer(owner_signer(keys)?).await?;
            if d.usdc != net.usdc && USDC::new(d.usdc, &read).owner().call().await.ok() == Some(me) {
                let _ = send!(USDC::new(d.usdc, &p).faucet(me, d.usdc_units(amount)), "the USDC faucet");
            }
            let tx = send!(UNB::new(d.unb, &p).faucet(me, unb_units(amount)), "the UNB faucet");
            log(&format!("Test UNB from the {} faucet", net.name), "deposit", Some(amount), &tx, Some("Minted by UNB's owner, who deployed it".into()));
            Ok(tx)
        }
    }
}

/// Approves the Settlement to pull `amount` of `token` from the owner, if it can't already: UNB, for the bond. A USDC
/// deposit needs no approval (`deposit`, EIP-3009). UNB has the ERC-20 allowance ABI USDC's binding names.
async fn approve(p: &(impl Provider + WalletProvider<Wallet = crate::rpc::NodeWallet>), settlement: Address, token: Address, me: Address, amount: U256) -> Result<(), String> {
    let t = UNB::new(token, p);
    let allowed = t.allowance(me, settlement).call().await.map_err(|e| e.to_string())?;
    if allowed < amount {
        let _ = send!(t.approve(settlement, U256::MAX), "approving the token");
    }
    Ok(())
}

pub async fn deposit(chain: &Chain, keys: &(dyn KeyStore + Sync), amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let p = as_signer(signer).await?;
    // Where Settlement's USDC is the chain's gas, the deposit and the gas are one balance: a deposit never takes what
    // the node keeps to claim a full batch of what its agents signed (`claim_reserve`).
    if let Some(net) = chain.network().filter(|n| gas_is_usdc(n, &d)) {
        let have = p.get_balance(me).await.map_err(|e| e.to_string())?;
        let price = p.get_gas_price().await.map_err(|e| e.to_string())?;
        let keep = claim_reserve(price);
        if have < keep {
            return Err(needs_gas(net, me, have, keep));
        }
        if have.saturating_sub(gas_units(amount)) < keep {
            sut_reachable!("a deposit was refused to keep the gas a full claim batch needs");
            let most = d.usdc_f(d.usdc_units(gas_f(have.saturating_sub(keep))));
            return Err(format!(
                "{me:#x} has {} USDC on {}, which is its gas too, and keeps {} of it for gas: it can deposit at most {most}",
                gas_f(have),
                net.name,
                gas_f(keep)
            ));
        }
    }
    let units = d.usdc_units(amount);
    // One call, and no approval first: the key signs USDC's EIP-3009 authorisation for Settlement to pull the deposit
    // (Arc's USDC has `receiveWithAuthorization`, and so does the devnet's), naming its own account as the one credited.
    use alloy::sol_types::SolCall;
    let mut salt = [0u8; 32];
    getrandom::fill(&mut salt).map_err(|e| e.to_string())?;
    let salt = FixedBytes::from(salt);
    // Valid by the chain's clock, which USDC judges it by: a devnet moved on by `advance_day` runs ahead of this
    // machine's, where an authorisation timed by the machine's clock has already expired.
    let chain_now = p.get_block_by_number(alloy::eips::BlockNumberOrTag::Latest).await.ok().flatten().map(|b| b.header.timestamp).unwrap_or(0);
    let valid_before = U256::from(store::now().max(chain_now) + DEPOSIT_AUTH_SECS);
    let domain = Eip3009::new(d.usdc, &p).DOMAIN_SEPARATOR().call().await.map_err(|e| format!("reading USDC's EIP-712 domain: {e}"))?;
    let sig = deposit_authorization(p.wallet().key(), domain, d.settlement, me, units, valid_before, salt)?;
    let call = LeanSettlement::depositWithAuthorizationCall { from: me, to: me, amount: units, validBefore: valid_before, salt, sig };
    let calls = vec![(d.settlement, Bytes::from(call.abi_encode()))];
    let receipts = crate::rpc::batch(&p, calls, "the deposit").await?;
    let last = receipts.last().ok_or("the deposit sent nothing")?;
    if receipts.iter().any(|r| !r.status()) {
        return Err("the deposit was reverted".into());
    }
    let tx = tx_hash(last);
    log("Moved USDC into your agents' deposit", "deposit", Some(amount), &tx, None);
    Ok(tx)
}

/// How long a deposit's authorisation is good for: long enough for the write and its retries.
const DEPOSIT_AUTH_SECS: u64 = 3_600;

sol! {
    /// What the node reads of USDC's EIP-3009 support: Circle's FiatTokenV2, on Arc and as the devnet's stand-in.
    #[sol(rpc)]
    interface Eip3009 {
        function DOMAIN_SEPARATOR() external view returns (bytes32);
        function authorizationState(address authorizer, bytes32 nonce) external view returns (bool);
    }
}

/// EIP-3009's `ReceiveWithAuthorization` typehash.
fn receive_typehash() -> FixedBytes<32> {
    keccak256("ReceiveWithAuthorization(address from,address to,uint256 value,uint256 validAfter,uint256 validBefore,bytes32 nonce)")
}

/// The nonce of a deposit's authorisation, as Settlement's `depositWithAuthorization` makes it: the account credited
/// and a salt, so whoever submits the authorisation can't credit another account.
pub(crate) fn deposit_nonce(to: Address, salt: FixedBytes<32>) -> FixedBytes<32> {
    use alloy::sol_types::SolValue;
    keccak256((to, salt).abi_encode())
}

/// `from`'s signature, under USDC's EIP-712 domain `domain`, authorising Settlement to pull `value` into `to`'s
/// deposit until `valid_before` (unix seconds): what `depositWithAuthorization` takes, as r ‖ s ‖ v.
pub(crate) fn deposit_authorization(
    from: &PrivateKeySigner,
    domain: FixedBytes<32>,
    settlement: Address,
    to: Address,
    value: U256,
    valid_before: U256,
    salt: FixedBytes<32>,
) -> Result<Bytes, String> {
    use alloy::sol_types::SolValue;
    let item = (receive_typehash(), from.address(), settlement, value, U256::ZERO, valid_before, deposit_nonce(to, salt)).abi_encode();
    let digest = keccak256([&[0x19u8, 0x01][..], domain.as_slice(), keccak256(item).as_slice()].concat());
    let sig = from.sign_hash_sync(&digest).map_err(|e| e.to_string())?;
    Ok(Bytes::from(sig.as_bytes().to_vec()))
}

/// On a live chain with Settlement, moves Settlement's USDC that the node's wallet holds into its deposit while what
/// agents' paid lines can be drawn on, the deposit, is below `floor`: as much as brings it up to the floor, no more,
/// so USDC the owner keeps in the wallet for something else stays there. It moves only USDC the wallet holds: a node
/// with none deposits nothing.
/// One deposit a call; the devnet's owner deposits by hand. What it deposited, if anything.
///
/// When the deployment's USDC is the chain's gas token (the network's own USDC interface, `arc::Network::usdc`), the
/// wallet's USDC and its gas are one balance: `reserve` of it always stays for gas, and never less than a full claim
/// batch takes at the gas price now (`claim_reserve`), and only what is above it moves. With a token of its own (a
/// test USDC), the gas is apart and the whole token balance can move.
pub async fn top_up(chain: &Chain, keys: &(dyn KeyStore + Sync), floor: f64, reserve: f64) -> Result<Option<f64>, String> {
    let Some(net) = chain.network() else { return Ok(None) };
    if !(floor > 0.0) {
        return Ok(None);
    }
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let s = LeanSettlement::new(d.settlement, &p);
    let deposited = s.account(me).call().await.map_err(|e| e.to_string())?.balance;
    let held = USDC::new(d.usdc, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?;
    // Both in the deployment's USDC units: the reserve rounded up, so at least it stays for gas, and the floor down.
    let held = if gas_is_usdc(net, &d) {
        let claims = gas_f(claim_reserve(p.get_gas_price().await.map_err(|e| e.to_string())?));
        held.saturating_sub(units(reserve.max(claims), d.usdc_decimals, Round::Up))
    } else {
        held
    };
    let floor = d.usdc_units(floor);
    if deposited >= floor || held.is_zero() {
        return Ok(None);
    }
    // A whole number of the token's units, so the deposit turns back into exactly them and never asks for more than
    // the wallet holds.
    let amount = d.usdc_f((floor - deposited).min(held));
    if amount <= 0.0 {
        return Ok(None);
    }
    deposit(chain, keys, amount).await?;
    Ok(Some(amount))
}

/// About how much USDC the owner should send the node's address for it to deposit `short` at once: where the
/// deposit's USDC is the chain's gas, a deposit leaves the gas the node keeps (`top_up`), so that is sent too.
pub async fn to_fund(chain: &Chain, me: Address, short: f64) -> Option<f64> {
    let d = chain.deployed().ok()?;
    let p = ProviderBuilder::new().connect_http(url());
    let held = d.usdc_f(USDC::new(d.usdc, &p).balanceOf(me).call().await.ok()?);
    let keep = match chain.network() {
        Some(net) if gas_is_usdc(net, &d) => {
            let price = p.get_gas_price().await.ok()?;
            store::load_settings().gas_reserve_usdc.max(gas_f(claim_reserve(price)))
        }
        _ => 0.0,
    };
    Some((short + keep - held).max(0.0))
}

/// Whether the deployment's USDC is the chain's gas token: the network's own USDC interface, whose balance is the
/// account's gas. Read from the deployment and the network table, never from the network's name.
pub fn gas_is_usdc(net: &arc::Network, d: &Deployment) -> bool {
    d.usdc == net.usdc
}

pub async fn request_withdraw(chain: &Chain, keys: &(dyn KeyStore + Sync), amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let tx = send!(LeanSettlement::new(d.settlement, &p).requestWithdraw(d.usdc_units(amount)), "the withdrawal request");
    log("Asked to withdraw from the deposit", "withdraw", Some(-amount), &tx, Some("Completes two epochs after the request".into()));
    Ok(tx)
}

/// Pays out the withdrawal asked for, and with `to` (the owner's linked wallet) sends it on there in the same write.
pub async fn withdraw_to(chain: &Chain, keys: &(dyn KeyStore + Sync), to: Option<Address>) -> Result<String, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = as_signer(owner_signer(keys)?).await?;
    // What `withdraw` pays: the pending amount, or the balance if claims drew it lower.
    let a = LeanSettlement::new(d.settlement, &p).account(me).call().await.map_err(|e| e.to_string())?;
    let amount = a.pending.min(a.balance);
    let tx = paid_out(&p, &d, Bytes::from(alloy::sol_types::SolCall::abi_encode(&LeanSettlement::withdrawCall {})), amount, to, "the withdrawal").await?;
    let note = to.map(|w| format!("Sent on to your wallet {w:#x}"));
    log(if to.is_some() { "Withdrew from the deposit to your wallet" } else { "Withdrew from the deposit" }, "withdraw", None, &tx, note);
    Ok(tx)
}

pub async fn post_bond(chain: &Chain, keys: &(dyn KeyStore + Sync), amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let p = as_signer(signer).await?;
    approve(&p, d.settlement, d.unb, me, unb_units(amount)).await?;
    let tx = send!(LeanSettlement::new(d.settlement, &p).postBond(unb_units(amount)), "posting the bond");
    log("Posted UNB to the bond", "bond", Some(-amount), &tx, Some("One bond backs every entry; a full bond stops claims being withheld, and it never raises what you earn".into()));
    Ok(tx)
}

pub async fn request_unbond(chain: &Chain, keys: &(dyn KeyStore + Sync), amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let tx = send!(LeanSettlement::new(d.settlement, &p).requestUnbond(unb_units(amount)), "the unbond request");
    log("Asked to unbond UNB", "bond", None, &tx, Some("Only bond above the base price and above what is staked on routes can leave; it returns after the unbonding delay".into()));
    Ok(tx)
}

/// The route stakes' books of this deployment (R6.24 to R6.27), from Settlement.
pub(crate) async fn stakes_of(p: &impl Provider, d: &Deployment) -> Result<Address, String> {
    LeanSettlement::new(d.settlement, p).stakes().call().await.map_err(|e| e.to_string())
}

/// Assigns `amount` UNB of the bond, own and delegated, to any route (R6.24). It counts from the epoch close after
/// this wallet's next check of the route (R6.27): a paid line on another identity's entry there at its price, or a line
/// its own entry served for another payer. The route is named as the node names it.
pub async fn stake_route(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str, amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let st = stakes_of(&p, &d).await?;
    let tx = send!(RouteStakes::new(st, &p).stakeOn(route_key(route_id)?, unb_units(amount)), "staking on the route");
    store::remember_stake(route_id);
    log("Staked UNB on a route", "bond", None, &tx, Some(format!("Stake counts from the epoch after this node checks the route, and while it checks it every {CHECK_EVERY} epochs")));
    Ok(tx)
}

/// Takes `amount` UNB of stake off a route at once (R6.24): it stops counting now and cools for the unbonding delay,
/// still reachable by a fraud proof about the route, before it is free (`release_route`); what it earned stays.
pub async fn unstake_route(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str, amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let st = stakes_of(&p, &d).await?;
    let tx = send!(RouteStakes::new(st, &p).unstakeFrom(route_key(route_id)?, unb_units(amount)), "taking stake off the route");
    log("Took stake off a route", "bond", None, &tx, Some("It cools for the unbonding delay before it can be staked again or unbonded".into()));
    Ok(tx)
}

/// Frees stake taken off a route once it has cooled.
pub async fn release_route(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let st = stakes_of(&p, &d).await?;
    let tx = send!(RouteStakes::new(st, &p).release(route_key(route_id)?), "freeing cooled stake");
    log("Freed stake that had cooled", "bond", None, &tx, None);
    Ok(tx)
}

/// Collects what this wallet's stake earned from a route's pool (R6.26): a claim like any other, which vests. While the
/// wallet is marked (R6.33) it is burned instead.
pub async fn collect_pool(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let tx = send!(LeanSettlement::new(d.settlement, &p).collectPool(route_key(route_id)?), "collecting from the route's pool");
    log("Collected from a route's pool", "claim", None, &tx, Some("Pool earnings vest like any claim; while this wallet is marked they are burned".into()));
    Ok(tx)
}

/// `route_pool.check_every`: a check keeps stake counting this many epochs (R6.27).
pub const CHECK_EVERY: u64 = 4;

/// A route as the owner names it: the node's route id, or the route's key on chain, `0x` and 64 hex digits.
pub fn route_key(route_id: &str) -> Result<FixedBytes<32>, String> {
    if route_id.len() == 66 && route_id.starts_with("0x") {
        return route_id.parse().map_err(|_| format!("not a route key: {route_id}"));
    }
    Ok(entry_id(route_id))
}

/// This wallet's stake on a route: UNB staked (warm or not), whether any counts now, USDC its stake has earned there
/// to collect, the epoch of its last check and the one its stake lapses at (zero: never checked), the entries its checks
/// on the route went through in the last `route_pool.check_every` epochs (a fraud proof about any of them reaches its
/// stake, R6.31), and stake taken off and cooling (R6.24 to R6.27).
#[derive(Clone, Default, Serialize)]
pub struct RouteStake {
    pub staked: f64,
    pub counts: bool,
    pub earned: f64,
    pub last_check: u64,
    pub lapse: u64,
    pub checked: Vec<String>,
    pub cooling: f64,
    pub cool_until: u64,
}

pub async fn route_stake(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str) -> Result<RouteStake, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let st = RouteStakes::new(stakes_of(&p, &d).await?, &p);
    let id = route_key(route_id)?;
    let v = st.stakeOf(id, me).call().await.map_err(|e| e.to_string())?;
    let c = st.checkOf(id, me).call().await.map_err(|e| e.to_string())?;
    let now: u64 = st.epoch().call().await.map_err(|e| e.to_string())?;
    Ok(RouteStake {
        staked: unb_f(v.staked),
        counts: v.counted,
        earned: d.usdc_f(v.earned),
        last_check: c.lastCheck,
        lapse: c.lapse,
        checked: checked_through(&p, &st, d.block, id, me, now).await?.iter().map(|e| format!("{e:#x}")).collect(),
        cooling: unb_f(c.cool),
        cool_until: c.coolUntil,
    })
}

/// The entries `who`'s checks on route `r` went through in the last `CHECK_EVERY` epochs, from its `Checked` events and
/// the record the stakes keep per entry (R6.31): what a fraud proof could reach its stake there by.
async fn checked_through<P: Provider>(
    p: &P,
    st: &RouteStakes::RouteStakesInstance<&P>,
    from: u64,
    r: FixedBytes<32>,
    who: Address,
    now: u64,
) -> Result<Vec<FixedBytes<32>>, String> {
    use alloy::sol_types::SolEvent;
    let f = alloy::rpc::types::Filter::new()
        .address(*st.address())
        .event_signature(RouteStakes::Checked::SIGNATURE_HASH)
        .topic1(who.into_word())
        .topic2(r);
    let mut out = Vec::new();
    for l in logs(p, f, from, None).await? {
        let Ok(ev) = RouteStakes::Checked::decode_log(&l.inner) else { continue };
        if out.contains(&ev.entry) {
            continue;
        }
        // Kept as `epoch + CHECK_EVERY`: past now, the check is within the window.
        if st.seenOf(r, who, ev.entry).call().await.map_err(|e| e.to_string())?.last > now {
            out.push(ev.entry);
        }
    }
    Ok(out)
}

/// Whether a verifier should check `r` now (R6.27, R6.35): stake never checked gets its first check; stake that would
/// lapse at the next close, or has lapsed, is checked only if its expected pool take over the next window (`expected`,
/// `autostake::expected_take`) beats the check's price. Otherwise it lapses, and earns nothing until a check pays.
pub fn check_due(r: &RouteStake, epoch: u64, expected: f64, price: f64) -> bool {
    if r.staked <= 0.0 {
        return false;
    }
    if r.lapse == 0 {
        return true;
    }
    r.lapse <= epoch + 1 && expected > price
}

/// The route an entry serves, by its key.
pub async fn entry_route(chain: &Chain, entry: FixedBytes<32>) -> Result<FixedBytes<32>, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    LeanSettlement::new(d.settlement, &p).entryRoute(entry).call().await.map_err(|e| e.to_string())
}

/// A route's pool as the route stakes have it: its counted stake, in UNB, and its running sum.
pub struct RoutePoolView {
    pub counted: f64,
    pub acc: U256,
}

pub async fn route_pool(chain: &Chain, route: FixedBytes<32>) -> Result<RoutePoolView, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let v = RouteStakes::new(stakes_of(&p, &d).await?, &p).routePool(route).call().await.map_err(|e| e.to_string())?;
    Ok(RoutePoolView { counted: unb_f(v.counted), acc: v.acc })
}

/// USDC route `route`'s pool took since the start of epoch `since`, from its `Pooled` logs.
pub async fn pool_inflow(chain: &Chain, route: FixedBytes<32>, since: u64) -> Result<f64, String> {
    use alloy::sol_types::SolEvent;
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let st = stakes_of(&p, &d).await?;
    let f = alloy::rpc::types::Filter::new().address(st).event_signature(RouteStakes::Pooled::SIGNATURE_HASH).topic1(route);
    let mut total = U256::ZERO;
    let mut at: std::collections::HashMap<u64, u64> = Default::default();
    for l in logs(&p, f, d.block, None).await? {
        let Ok(ev) = RouteStakes::Pooled::decode_log(&l.inner) else { continue };
        let Some(n) = l.block_number else { continue };
        let ts = match at.get(&n) {
            Some(t) => *t,
            None => {
                let t = p.get_block_by_number(n.into()).await.ok().flatten().map(|b| b.header.timestamp).unwrap_or(0);
                at.insert(n, t);
                t
            }
        };
        if ts / EPOCH >= since {
            total += ev.amount;
        }
    }
    Ok(d.usdc_f(total))
}

/// This wallet's bond free to stake: filled and delegated, less what is assigned, cooling or frozen.
pub async fn free_bond(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<f64, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let b = LeanSettlement::new(d.settlement, &p).bondOf(me).call().await.map_err(|e| e.to_string())?;
    let delegated = RouteStakes::new(stakes_of(&p, &d).await?, &p).delegated(me).call().await.map_err(|e| e.to_string())?;
    Ok(unb_f((b.filled + delegated).saturating_sub(b.assigned)))
}

// ── delegation (R6.30)

/// Delegates `amount` UNB from this wallet to `wallet`, for shares of its vault: the UNB counts in that wallet's bond
/// and it may stake it; this wallet is paid `1 − κ` of its pool earnings in proportion of delegated to total bond.
pub async fn delegate(chain: &Chain, keys: &(dyn KeyStore + Sync), wallet: &str, amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let w: Address = wallet.parse().map_err(|_| format!("not a wallet: {wallet}"))?;
    let p = as_signer(owner_signer(keys)?).await?;
    let st = stakes_of(&p, &d).await?;
    let units = unb_units(amount);
    send!(UNB::new(d.unb, &p).approve(st, units), "approving UNB for the delegation");
    let tx = send!(RouteStakes::new(st, &p).delegate(w, units), "delegating UNB");
    log(&format!("Delegated UNB to {wallet}"), "bond", Some(amount), &tx, Some("It counts in that wallet's bond; taking it out waits the unbonding delay".into()));
    Ok(tx)
}

/// Takes `amount` UNB of this wallet's delegation to `wallet` out: it leaves the bond now and may be withdrawn after the
/// unbonding delay (`withdraw_exit`). Stake of that wallet's is taken off routes as needed so its stake fits its bond.
pub async fn undelegate(chain: &Chain, keys: &(dyn KeyStore + Sync), wallet: &str, amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let w: Address = wallet.parse().map_err(|_| format!("not a wallet: {wallet}"))?;
    let me = owner_signer(keys)?.address();
    let p = as_signer(owner_signer(keys)?).await?;
    let st_addr = stakes_of(&p, &d).await?;
    let st = RouteStakes::new(st_addr, &p);
    let pos = st.positionOf(w, me).call().await.map_err(|e| e.to_string())?;
    if pos.unb.is_zero() {
        return Err("nothing delegated to that wallet".into());
    }
    let want = unb_units(amount).min(pos.unb);
    let shares = (pos.shares * want / pos.unb).max(U256::from(1)).min(pos.shares);
    let routes = staked_routes(&p, st_addr, d.block, w).await?;
    let tx = send!(st.undelegate(w, shares, routes), "taking the delegation out");
    log(&format!("Took UNB delegated to {wallet} out"), "bond", Some(amount), &tx, Some("It may be withdrawn after the unbonding delay".into()));
    Ok(tx)
}

/// The routes `wallet` ever staked on, from its `Staked` events: where a trim may have to take stake off.
pub(crate) async fn staked_routes(p: &impl Provider, stakes: Address, from: u64, wallet: Address) -> Result<Vec<FixedBytes<32>>, String> {
    use alloy::sol_types::SolEvent;
    let f = alloy::rpc::types::Filter::new().address(stakes).event_signature(RouteStakes::Staked::SIGNATURE_HASH).topic1(wallet.into_word());
    let mut out = Vec::new();
    for l in logs(p, f, from, None).await? {
        if let Ok(ev) = RouteStakes::Staked::decode_log(&l.inner) {
            if !out.contains(&ev.route) {
                out.push(ev.route);
            }
        }
    }
    Ok(out)
}

/// Withdraws UNB that has finished leaving `wallet`'s vault.
pub async fn withdraw_exit(chain: &Chain, keys: &(dyn KeyStore + Sync), wallet: &str) -> Result<String, String> {
    let d = chain.deployed()?;
    let w: Address = wallet.parse().map_err(|_| format!("not a wallet: {wallet}"))?;
    let p = as_signer(owner_signer(keys)?).await?;
    let st = stakes_of(&p, &d).await?;
    let tx = send!(RouteStakes::new(st, &p).withdrawExit(w), "withdrawing undelegated UNB");
    log("Withdrew undelegated UNB", "bond", None, &tx, None);
    Ok(tx)
}

/// Sets this wallet's commission on its delegators' part of its pool earnings, in percent; it applies after the
/// unbonding delay.
pub async fn set_commission(chain: &Chain, keys: &(dyn KeyStore + Sync), percent: f64) -> Result<String, String> {
    if !(0.0..=100.0).contains(&percent) {
        return Err("a commission is between 0 and 100 percent".into());
    }
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let st = stakes_of(&p, &d).await?;
    let tx = send!(RouteStakes::new(st, &p).setCommission(U256::from((percent * 100.0).round() as u64)), "setting the commission");
    log(&format!("Set the delegators' commission to {percent}%"), "bond", None, &tx, Some("It takes effect after the unbonding delay".into()));
    Ok(tx)
}

/// Collects what this wallet earned as a delegator to `wallet`: a claim that vests.
pub async fn collect_delegation(chain: &Chain, keys: &(dyn KeyStore + Sync), wallet: &str) -> Result<String, String> {
    let d = chain.deployed()?;
    let w: Address = wallet.parse().map_err(|_| format!("not a wallet: {wallet}"))?;
    let p = as_signer(owner_signer(keys)?).await?;
    let tx = send!(LeanSettlement::new(d.settlement, &p).collectPool(w.into_word()), "collecting delegation earnings");
    log(&format!("Collected earnings delegated to {wallet}"), "claim", None, &tx, Some("They vest like any claim".into()));
    Ok(tx)
}

/// This wallet's delegation to `wallet`, and that wallet's vault.
#[derive(Clone, Default, Serialize)]
pub struct Delegation {
    pub wallet: String,
    pub shares: String,
    pub unb: f64,
    pub earned: f64,
    pub exit: f64,
    pub exit_epoch: u64,
    pub vault_unb: f64,
    pub commission: f64,
    pub next_commission: f64,
    pub commission_from: u64,
    pub marked_until: u64,
    pub marks: u64,
}

pub async fn delegation(chain: &Chain, keys: &(dyn KeyStore + Sync), wallet: &str) -> Result<Delegation, String> {
    let d = chain.deployed()?;
    let w: Address = wallet.parse().map_err(|_| format!("not a wallet: {wallet}"))?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let st = RouteStakes::new(stakes_of(&p, &d).await?, &p);
    let pos = st.positionOf(w, me).call().await.map_err(|e| e.to_string())?;
    let v = st.vaultOf(w).call().await.map_err(|e| e.to_string())?;
    let m = st.markOf(w).call().await.map_err(|e| e.to_string())?;
    Ok(Delegation {
        wallet: format!("{w:#x}"),
        shares: pos.shares.to_string(),
        unb: unb_f(pos.unb),
        earned: d.usdc_f(pos.earned),
        exit: unb_f(pos.exit),
        exit_epoch: pos.exitAt,
        vault_unb: unb_f(v.unb),
        commission: v.kappa.saturating_to::<u64>() as f64 / 100.0,
        next_commission: v.nextKappa.saturating_to::<u64>() as f64 / 100.0,
        commission_from: v.kappaAt,
        marked_until: m.until,
        marks: m.count as u64,
    })
}

// ── fraud (R6.15, R6.16, R6.31 to R6.34)

/// The court of this deployment, made by its route stakes.
async fn court_of(p: &impl Provider, d: &Deployment) -> Result<Address, String> {
    RouteStakes::new(stakes_of(p, d).await?, p).court().call().await.map_err(|e| e.to_string())
}

/// Two listings and their signatures, as JSON: `{"a": Listing, "sig_a": "0x…", "b": Listing, "sig_b": "0x…"}`, each
/// Listing in the field names `Listings.Listing` has.
#[derive(Clone, serde::Deserialize, Serialize)]
pub struct ProofListings {
    pub a: ProofListing,
    pub sig_a: String,
    pub b: ProofListing,
    pub sig_b: String,
}

#[derive(Clone, serde::Deserialize, Serialize)]
pub struct ProofListing {
    #[serde(rename = "routeId")]
    pub route_id: String,
    pub site: String,
    #[serde(rename = "contentId")]
    pub content_id: String,
    #[serde(rename = "agentId")]
    pub agent_id: String,
    pub version: u64,
    #[serde(default)]
    pub supersedes: String,
    pub terms: String,
}

impl ProofListing {
    fn sol(&self) -> Result<FraudCourt::Listing, String> {
        Ok(FraudCourt::Listing {
            routeId: self.route_id.clone(),
            site: self.site.clone(),
            contentId: self.content_id.clone(),
            agentId: self.agent_id.clone(),
            version: self.version,
            supersedes: self.supersedes.clone(),
            terms: self.terms.parse().map_err(|_| "terms is a 32-byte hex hash".to_string())?,
        })
    }
}

fn sig_bytes(s: &str) -> Result<alloy::primitives::Bytes, String> {
    s.parse().map_err(|_| format!("not a signature: {s}"))
}

/// The pair id of a proof: the court's own, from the two listings' digests.
async fn pair_of(p: &impl Provider, d: &Deployment, pr: &ProofListings) -> Result<FixedBytes<32>, String> {
    let court = FraudCourt::new(court_of(p, d).await?, p);
    let ls_addr = LeanSettlement::new(d.settlement, p).listings().call().await.map_err(|e| e.to_string())?;
    let digest = |l: FraudCourt::Listing| {
        let ls = ListingsDigest::new(ls_addr, p);
        async move {
            ls.digest(ListingsDigest::Listing {
                routeId: l.routeId,
                site: l.site,
                contentId: l.contentId,
                agentId: l.agentId,
                version: l.version,
                supersedes: l.supersedes,
                terms: l.terms,
            })
            .call()
            .await
            .map_err(|e| e.to_string())
        }
    };
    let da = digest(pr.a.sol()?).await?;
    let db = digest(pr.b.sol()?).await?;
    court.pairOf(da, db).call().await.map_err(|e| e.to_string())
}

/// Commits to a fraud proof (§73.5 item 3): reveal it with `fraud_reveal` from the next epoch on. Answers the pair id.
pub async fn fraud_commit(chain: &Chain, keys: &(dyn KeyStore + Sync), pr: &ProofListings) -> Result<(String, String), String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = as_signer(owner_signer(keys)?).await?;
    let pair = pair_of(&p, &d, pr).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let c = court.commitment(pair, me).call().await.map_err(|e| e.to_string())?;
    let tx = send!(court.commit(c), "committing to the fraud proof");
    log("Committed to a fraud proof", "bond", None, &tx, Some("Reveal it from the next epoch: the first commitment revealed takes the reporter's share".into()));
    Ok((tx, format!("{pair:#x}")))
}

/// Reveals a committed fraud proof: the first reveal convicts the signer and freezes its route's backers for the vote.
pub async fn fraud_reveal(chain: &Chain, keys: &(dyn KeyStore + Sync), pr: &ProofListings) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let tx = send!(court.reveal(pr.a.sol()?, sig_bytes(&pr.sig_a)?, pr.b.sol()?, sig_bytes(&pr.sig_b)?), "revealing the fraud proof");
    log("Revealed a fraud proof", "bond", None, &tx, Some("The signer's whole bond is forfeited; its route's backers are frozen while jurors vote".into()));
    Ok(tx)
}

/// Freezes, for each proof on a route whose vote still runs, every backer the proof reaches (anyone may): its stake on
/// the route, when one of its checks in the window before the fraud went through the fraudulent entry, whatever its
/// later checks went through (R6.31). Answers how many it froze.
pub async fn register_backers(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str) -> Result<u32, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let st_addr = stakes_of(&p, &d).await?;
    let st = RouteStakes::new(st_addr, &p);
    let r = route_key(route_id)?;
    let now: u64 = st.epoch().call().await.map_err(|e| e.to_string())?;
    let proofs = st.proofsOn(r, FixedBytes::ZERO).call().await.map_err(|e| e.to_string())?.count;
    let stakers = route_stakers(&p, st_addr, d.block, r).await?;
    let mut n = 0;
    for k in 1..=proofs {
        let pr = st.proofOf(r, k).call().await.map_err(|e| e.to_string())?;
        if pr.state != 0 || pr.until <= now {
            continue;
        }
        for &w in &stakers {
            if st.frozenOf(r, k, w).call().await.map_err(|e| e.to_string())?.pending {
                send!(st.register(r, w, k), "freezing a backer");
                n += 1;
            }
        }
    }
    Ok(n)
}

/// Every wallet that ever staked on route `r`, from its `Staked` events.
async fn route_stakers(p: &impl Provider, stakes: Address, from: u64, r: FixedBytes<32>) -> Result<Vec<Address>, String> {
    use alloy::sol_types::SolEvent;
    let f = alloy::rpc::types::Filter::new().address(stakes).event_signature(RouteStakes::Staked::SIGNATURE_HASH).topic2(r);
    let mut out = Vec::new();
    for l in logs(p, f, from, None).await? {
        if let Ok(ev) = RouteStakes::Staked::decode_log(&l.inner) {
            if !out.contains(&ev.wallet) {
                out.push(ev.wallet);
            }
        }
    }
    Ok(out)
}

/// Closes a case once its vote is over, then settles every backer its proof froze: their share of the cap is burned
/// and they are marked, unless the backers were spared.
pub async fn fraud_close(chain: &Chain, keys: &(dyn KeyStore + Sync), pair: &str, route_id: &str) -> Result<String, String> {
    let d = chain.deployed()?;
    let pair: FixedBytes<32> = pair.parse().map_err(|_| "a pair id is 0x and 64 hex digits".to_string())?;
    let p = as_signer(owner_signer(keys)?).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let tx = send!(court.close(pair), "closing the fraud case");
    let case = court.cases(pair).call().await.map_err(|e| e.to_string())?;
    let st_addr = stakes_of(&p, &d).await?;
    let st = RouteStakes::new(st_addr, &p);
    let r = route_key(route_id)?;
    for w in route_stakers(&p, st_addr, d.block, r).await? {
        if !st.frozenOf(r, case.proof, w).call().await.map_err(|e| e.to_string())?.frozen.is_zero() {
            send!(st.unfreeze(r, case.proof, w), "settling a frozen backer");
        }
    }
    log("Closed a fraud case", "bond", None, &tx, None);
    Ok(tx)
}

/// Marks a version of one of this wallet's routes broken (R5.14): an equivocation on it found later spares its backers.
pub async fn mark_broken(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str, version: u64) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let tx = send!(court.markBroken(route_id.to_string(), version), "marking the version broken");
    log("Marked a route version broken", "list", None, &tx, None);
    Ok(tx)
}

// ── leaked credentials (R6.15 (b), R6.36)

/// Whether this deployment's court checks leak proofs with SP1's mock verifier: then a leak is proven by executing the
/// leak program, and its proof bytes are empty.
pub async fn leak_verifier_is_mock(chain: &Chain) -> Result<bool, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let v = FraudCourt::new(court_of(&p, &d).await?, &p).verifier().call().await.map_err(|e| e.to_string())?;
    let code = p.get_code_at(v).await.map_err(|e| e.to_string())?;
    Ok(code == SP1MockVerifier::DEPLOYED_BYTECODE)
}

/// Commits to a leak proof of the body whose SHA-256 is `digest`: reveal it from the next epoch. The commitment names
/// only the digest and this wallet, so it says nothing of the body.
pub async fn leak_commit(chain: &Chain, keys: &(dyn KeyStore + Sync), digest: FixedBytes<32>) -> Result<String, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = as_signer(owner_signer(keys)?).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let key = court.leakOf(digest).call().await.map_err(|e| e.to_string())?;
    let c = court.commitment(key, me).call().await.map_err(|e| e.to_string())?;
    let tx = send!(court.commit(c), "committing to the leak proof");
    log("Committed to a leak proof", "bond", None, &tx, Some("Reveal it from the next epoch: the first commitment revealed takes the reporter's share".into()));
    Ok(tx)
}

/// Reveals a leak proof: the listing that names the body, its signature, and the leak program's public values and
/// proof. The first reveal forfeits the leaker's bond and takes the entry down.
pub async fn leak_reveal(chain: &Chain, keys: &(dyn KeyStore + Sync), l: &ProofListing, sig: &str, public_values: &str, proof: &str) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let values: Bytes = public_values.parse().map_err(|_| "public values are 0x and hex".to_string())?;
    let proof: Bytes = proof.parse().map_err(|_| "a proof is 0x and hex".to_string())?;
    let tx = send!(court.revealLeak(l.sol()?, sig_bytes(sig)?, values, proof), "revealing the leak proof");
    log("Revealed a leak proof", "bond", None, &tx, Some("The leaker's bond is forfeited and the entry is taken down; the reporter's share is paid when the case closes".into()));
    Ok(tx)
}

/// Closes a leak case once its window is over: the reporter's share goes to the earliest commitment revealed.
pub async fn leak_close(chain: &Chain, keys: &(dyn KeyStore + Sync), digest: FixedBytes<32>) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let key = court.leakOf(digest).call().await.map_err(|e| e.to_string())?;
    let tx = send!(court.close(key), "closing the leak case");
    log("Closed a leak case", "bond", None, &tx, None);
    Ok(tx)
}

/// A leak case as the court keeps it: the epoch it opened in, and whether it is closed. `None` while unproven.
pub async fn leak_case(chain: &Chain, digest: FixedBytes<32>) -> Result<Option<(u64, bool)>, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let key = court.leakOf(digest).call().await.map_err(|e| e.to_string())?;
    let c = court.cases(key).call().await.map_err(|e| e.to_string())?;
    Ok((c.fraudster != Address::ZERO).then_some((c.opened, c.closed)))
}

/// Shows a signed listing under its posted root to `Listings` (anyone may), which credits its body's entry to its
/// contributor if no earlier listing of it is credited (R2.18). A leak proof needs the entry: a leaked body is never
/// paid for, so no claim credits it.
pub async fn show_listing(chain: &Chain, keys: &(dyn KeyStore + Sync), proven: &crate::listing::Proven) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let ls = LeanSettlement::new(d.settlement, &p).listings().call().await.map_err(|e| e.to_string())?;
    Ok(send!(ListingsDigest::new(ls, &p).show(vec![proven.shown()?]), "showing the listing"))
}

/// One proven leak, as the court's `Leaked` event names it, or one skill proven to call a website (`SkillCallsSite`,
/// R6.15 (c)): both take the contributor's entries on the route down (R6.36), so the node takes the body down alike.
#[derive(Clone, Debug)]
pub struct LeakEvent {
    pub digest: FixedBytes<32>,
    pub entry: FixedBytes<32>,
    pub domain_hash: FixedBytes<32>,
    pub leaker: Address,
    pub pattern: u32,
    pub by: Address,
    pub block: u64,
    /// A skill proven to call a website, not a leak: no pattern, no domain.
    pub skill: bool,
}

/// The leaks and the skills calling a website proven in blocks `from` to the latest, and the latest block read.
pub async fn leaks_since(chain: &Chain, from: u64) -> Result<(Vec<LeakEvent>, u64), String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    use alloy::sol_types::SolEvent;
    let court = court_of(&p, &d).await?;
    let to = p.get_block_number().await.map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for (a, b) in log_windows(from.max(d.block), to) {
        let f = alloy::rpc::types::Filter::new()
            .address(court)
            .event_signature(vec![FraudCourt::Leaked::SIGNATURE_HASH, FraudCourt::SkillCallsSite::SIGNATURE_HASH])
            .from_block(a)
            .to_block(b);
        for l in p.get_logs(&f).await.map_err(|e| e.to_string())? {
            let block = l.block_number.unwrap_or(b);
            if let Ok(ev) = FraudCourt::Leaked::decode_log(&l.inner) {
                out.push(LeakEvent {
                    digest: ev.digest,
                    entry: ev.entry,
                    domain_hash: ev.domainHash,
                    leaker: ev.leaker,
                    pattern: ev.pattern,
                    by: ev.by,
                    block,
                    skill: false,
                });
            } else if let Ok(ev) = FraudCourt::SkillCallsSite::decode_log(&l.inner) {
                out.push(LeakEvent {
                    digest: ev.digest,
                    entry: ev.entry,
                    domain_hash: FixedBytes::ZERO,
                    leaker: ev.author,
                    pattern: 0,
                    by: ev.by,
                    block,
                    skill: true,
                });
            }
        }
    }
    Ok((out, to))
}

/// Commits a juror's vote on a case (R6.34), answering the salt to reveal it with.
pub async fn vote_commit(chain: &Chain, keys: &(dyn KeyStore + Sync), pair: &str, accidental: bool) -> Result<(String, String), String> {
    let d = chain.deployed()?;
    let pair: FixedBytes<32> = pair.parse().map_err(|_| "a pair id is 0x and 64 hex digits".to_string())?;
    let me = owner_signer(keys)?.address();
    let p = as_signer(owner_signer(keys)?).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    let salt = keccak256(format!("{me:#x}/{pair:#x}/{}", store::now()).as_bytes());
    let c = court.voteCommitment(pair, accidental, salt, me).call().await.map_err(|e| e.to_string())?;
    let tx = send!(court.commitVote(pair, c), "committing the vote");
    Ok((tx, format!("{salt:#x}")))
}

pub async fn vote_reveal(chain: &Chain, keys: &(dyn KeyStore + Sync), pair: &str, accidental: bool, salt: &str) -> Result<String, String> {
    let d = chain.deployed()?;
    let pair: FixedBytes<32> = pair.parse().map_err(|_| "a pair id is 0x and 64 hex digits".to_string())?;
    let salt: FixedBytes<32> = salt.parse().map_err(|_| "a salt is 0x and 64 hex digits".to_string())?;
    let p = as_signer(owner_signer(keys)?).await?;
    let court = FraudCourt::new(court_of(&p, &d).await?, &p);
    Ok(send!(court.revealVote(pair, accidental, salt), "revealing the vote"))
}

/// Leaves the network (R6.14): every route stake of this wallet's taken off first (R6.24), where it cools, then
/// `leave()`, which takes its entries out of the live set and starts its whole bond unbonding. The bond comes back
/// `claims.unbond` epochs from now (`unbond`, which the claim loop sends once it is due, `unbond_due`). Stake frozen by
/// a fraud proof can't be taken off until the vote decides it, so leaving waits for that. Returns the transaction and
/// the epoch the bond comes back in.
pub async fn leave(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<(String, u64), String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let st_addr = stakes_of(&p, &d).await?;
    let st = RouteStakes::new(st_addr, &p);
    for route in staked_routes(&p, st_addr, d.block, me).await? {
        let staked = st.stakeOf(route, me).call().await.map_err(|e| e.to_string())?.staked;
        if !staked.is_zero() {
            let _ = send!(st.unstakeFrom(route, staked), "taking stake off a route to leave");
        }
    }
    let assigned = st.assigned(me).call().await.map_err(|e| e.to_string())?;
    let cooling = st.cooling(me).call().await.map_err(|e| e.to_string())?;
    if assigned != cooling {
        return Err(format!("{} UNB of this wallet's stake is frozen by a fraud proof on a route it backed; it can leave once the vote has decided it (`unfreeze`)", unb_f(assigned - cooling)));
    }
    let s = LeanSettlement::new(d.settlement, &p);
    let tx = send!(s.leave(), "leaving");
    let back = s.bondOf(me).call().await.map_err(|e| e.to_string())?.unbondAt;
    log("Left the network", "bond", None, &tx, Some(format!("Your routes are out of the live set and your whole bond is unbonding: it comes back in epoch {back}, {UNBOND} epochs from now, and the node collects it then")));
    Ok((tx, back))
}

/// Collects a finished unbonding, once it is due: what `leave` or `request_unbond` started comes back to the wallet
/// with no word from the owner (R6.14). Nothing while nothing is due.
pub async fn unbond_due(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<Option<String>, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let read = ProviderBuilder::new().connect_http(url());
    let s = LeanSettlement::new(d.settlement, &read);
    let b = s.bondOf(me).call().await.map_err(|e| e.to_string())?;
    let now: u64 = s.epoch().call().await.map_err(|e| e.to_string())?;
    if b.unbonding.is_zero() || now < b.unbondAt {
        return Ok(None);
    }
    unbond(chain, keys).await.map(Some)
}

pub async fn unbond(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let tx = send!(LeanSettlement::new(d.settlement, &p).unbond(), "the unbond");
    log("Unbonded UNB", "bond", None, &tx, None);
    Ok(tx)
}

/// Runs Settlement's burn batch (R4.6) once this epoch's is due: it swaps the burn buffer, a capped share of the pool
/// at a time, for UNB, and burns it. Anyone may run it, and it repays its caller from the buffer
/// for a fixed gas at the base fee plus the relayer margin (R1.7), so the node sends it as a write it pays for itself.
/// `None` when there is nothing to send: this epoch's batch has run, the buffer holds no
/// more than the repayment, the pool can't swap (the buffer waits), or the node can't pay the gas. When `when` is
/// `Worth`, as in the claim loop, the node waits a share of the epoch drawn from its own address, so the network's
/// nodes don't all send it at the epoch's first minute; the first to send runs it and the rest find it run.
pub async fn burn_batch(chain: &Chain, keys: &(dyn KeyStore + Sync), when: ClaimWhen) -> Result<Option<String>, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let s = LeanSettlement::new(d.settlement, &p);
    let now: u64 = s.epoch().call().await.map_err(|e| e.to_string())?;
    if U256::from(now) < s.nextBurnEpoch().call().await.map_err(|e| e.to_string())? {
        return Ok(None);
    }
    if let ClaimWhen::Worth(_) = when {
        let length: u64 = s.epochLength().call().await.map_err(|e| e.to_string())?;
        let at = p.get_block_by_number(alloy::eips::BlockNumberOrTag::Latest).await.map_err(|e| e.to_string())?.map(|b| b.header.timestamp).unwrap_or(0);
        if at % length.max(1) < burn_offset(me, length) {
            return Ok(None);
        }
    }
    // A gas estimate runs at a base fee of zero, where the batch repays nothing and skips the repayment's transfer, so
    // it comes in short of what the batch takes once mined. The limit is set instead: what isn't used isn't paid.
    let call = s.burnBatch().gas(BURN_BATCH_GAS);
    if call.call().await.is_err() || short_of(&call, me).await?.is_some() {
        return Ok(None);
    }
    let tx = send!(call, "the burn batch");
    log("Ran the burn batch", "claim", None, &tx, Some("repaid its gas from the burn buffer".into()));
    Ok(Some(tx))
}

/// The gas limit the node sends `burnBatch` with: well over the about 182,000 it takes through the stand-in pool, and
/// the 250,000 the contract repays (`BATCH_GAS` in `LeanSettlement.sol`).
const BURN_BATCH_GAS: u64 = 400_000;

/// How far into an epoch of `length` seconds the claim loop lets `me` run the burn batch: a point in its first half,
/// drawn from the address, so that nodes spread out and one has usually run it before the next would.
pub fn burn_offset(me: Address, length: u64) -> u64 {
    let half = (length / 2).max(1);
    u64::from_be_bytes(me.0[12..20].try_into().unwrap_or_default()) % half
}

pub fn entry_id(route_id: &str) -> FixedBytes<32> {
    keccak256(format!("unbrowse/entry/{route_id}").as_bytes())
}

/// The entry a body is paid under (`Listings.entryIdOf`): `keccak256("unbrowse/content/" ‖ contentId)`. Every entry is
/// a body's, credited to the earliest signed listing of it shown at a claim (R2.18); a route is listed by signing a
/// listing, with nothing written to the chain (R2.15). Identical bodies are one entry (R2.21).
pub fn content_entry_id(content_id: &str) -> FixedBytes<32> {
    keccak256(format!("unbrowse/content/{content_id}").as_bytes())
}

/// The `Listings` contract Settlement made (`listings()`).
pub async fn listings_of(p: &impl Provider, d: &Deployment) -> Result<Address, String> {
    LeanSettlement::new(d.settlement, p).listings().call().await.map_err(|e| e.to_string())
}

/// A wallet's detail fee on the chain (`feeOf`): zero for one that never set it, as a wallet that lists with no gas
/// doesn't (its listing's terms carry its price).
pub async fn fee_of_wallet(chain: &Chain, who: Address) -> Result<U256, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    LeanSettlement::new(d.settlement, &p).feeOf(who).call().await.map_err(|e| e.to_string())
}

/// The stand-in body tests list a route by (`list_entry`, tests only): a content id named for the route.
#[cfg(test)]
pub fn test_content(route_id: &str) -> String {
    format!("sha256:{:x}", keccak256(route_id.as_bytes()))
}

/// The entry tests pay for a route listed with `list_entry`: its stand-in body's.
#[cfg(test)]
pub fn test_entry(route_id: &str) -> FixedBytes<32> {
    content_entry_id(&test_content(route_id))
}

/// Lists `route_id` as tests list one: a signed listing of its stand-in body (`test_content`) under a root this wallet
/// posts, shown to `Listings` at once (`show`), which credits the body's entry to this wallet as a first claim would.
/// What tests from before signed listings did with `listEntry`, which this deployment has none of.
#[cfg(test)]
pub async fn list_entry(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str, site: &str, what: &str) -> Result<String, String> {
    use crate::listing::{Price, SignedListing, Terms};
    let d = chain.deployed()?;
    let key = owner_signer(keys)?;
    let p = as_signer(key.clone()).await?;
    let fee = LeanSettlement::new(d.settlement, &p).feeOf(key.address()).call().await.map_err(|e| e.to_string())?;
    let listing = SignedListing {
        route_id: route_id.into(),
        site: site.into(),
        content_id: test_content(route_id),
        agent_id: crate::listing::own_identity(chain, keys, "test").await?,
        version: 1,
        supersedes: None,
        terms: Terms { description: what.into(), response: None, price: if fee.is_zero() { Price::default() } else { Price::listed(fee) } },
        sig: String::new(),
    }
    .signed(&key, &domain(&d))?;
    let leaf = listing.leaf(&domain(&d));
    post_root(chain, keys, leaf).await?;
    let proven = crate::listing::Proven { listing: listing.clone(), leaf, root: leaf, index: 0, proof: vec![] };
    // Kept in the node's book, as its own listings are, under the root it posted.
    let mut book = crate::listing::load_book(chain);
    book.listings.push(crate::listing::Kept { listing, leaf, root: Some(leaf) });
    book.roots.push(crate::listing::Posted { root: leaf, leaves: vec![leaf], block: root_block(chain, leaf).await?, tx: String::new() });
    crate::listing::keep_book(chain, &book);
    let ls = ListingsDigest::new(listings_of(&p, &d).await?, &p);
    Ok(send!(ls.show(vec![proven.shown()?]), "showing the listing"))
}

/// A route listed with `list_entry`'s entry on the chain (tests only).
#[cfg(test)]
pub async fn entry(chain: &Chain, route_id: &str) -> Result<Option<EntryView>, String> {
    Ok(entry_by_hash(chain, test_entry(route_id)).await?.map(|(_, e)| e))
}

/// Holds a route listed with `list_entry` (tests only).
#[cfg(test)]
pub async fn hold(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str, on: bool) -> Result<String, String> {
    hold_entry(chain, keys, &format!("{:#x}", test_entry(route_id)), on).await
}

/// Puts an entry of this wallet's back in the live set after it delisted it or left (`relistEntry`, R2.16).
pub async fn relist_entry(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: FixedBytes<32>, what: &str) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let tx = send!(LeanSettlement::new(d.settlement, &p).relistEntry(entry), "relisting the entry");
    log(&format!("Relisted {what}"), "list", None, &tx, None);
    Ok(tx)
}

/// Sets the node's detail fee: one write reprices every route it lists.
pub async fn set_fee(chain: &Chain, keys: &(dyn KeyStore + Sync), fee: f64, why: Option<String>) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let tx = send!(LeanSettlement::new(d.settlement, &p).setFee(d.fee_units(fee)), "setting the fee");
    log(&format!("Priced your routes at {fee} USDC a fetch"), "list", None, &tx, why);
    Ok(tx)
}

/// The node's detail fee on the chain.
pub async fn fee_of(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<f64, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    LeanSettlement::new(d.settlement, &p).feeOf(me).call().await.map(|f| d.usdc_f(f)).map_err(|e| e.to_string())
}

pub async fn latest_block(chain: &Chain) -> Result<u64, String> {
    chain.deployed()?;
    ProviderBuilder::new().connect_http(url()).get_block_number().await.map_err(|e| e.to_string())
}

/// The paid fetches of this node's entries claimed after `from_block`, and the block the count ends on.
pub async fn paid_since(chain: &Chain, keys: &(dyn KeyStore + Sync), from_block: u64) -> Result<(u64, u64), String> {
    use alloy::sol_types::SolEvent;
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let s = LeanSettlement::new(d.settlement, &p);
    let latest = p.get_block_number().await.map_err(|e| e.to_string())?;
    let from = from_block.max(d.block) + 1;
    if from > latest {
        return Ok((0, latest));
    }
    let logs = settlement_logs(&p, &d, LeanSettlement::Claimed::SIGNATURE_HASH, from, Some(latest)).await?;
    let mut mine: std::collections::HashMap<FixedBytes<32>, bool> = Default::default();
    let mut lines = 0;
    for l in logs {
        let Ok(ev) = LeanSettlement::Claimed::decode_log(&l.inner) else { continue };
        let is_mine = match mine.get(&ev.entryId) {
            Some(m) => *m,
            None => {
                let m = s.entry(ev.entryId).call().await.map_err(|e| e.to_string())?.contributor == me;
                *mine.entry(ev.entryId).or_insert(m)
            }
        };
        lines += u64::from(is_mine);
    }
    Ok((lines, latest))
}

/// Takes a credited entry of this wallet's out of the live set (`delistEntry`). A listing no claim has shown yet has no
/// entry to delist: it is withdrawn between nodes (R2.16).
pub async fn delist_entry(chain: &Chain, keys: &(dyn KeyStore + Sync), entry: FixedBytes<32>, what: &str) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let tx = send!(LeanSettlement::new(d.settlement, &p).delistEntry(entry), "delisting the entry");
    log(&format!("Delisted {what}"), "list", None, &tx, Some("One bond stands behind all your entries, so delisting unbonds nothing".into()));
    Ok(tx)
}


/// Whether `holder` is registered on-chain as a holder of the entry `entry_id_hex`, as of the chain's final block: a
/// hold or release in a block that may still be dropped isn't yet what `held.json` follows.
pub async fn is_holding(chain: &Chain, holder: Address, entry_id_hex: &str) -> Result<bool, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let id: FixedBytes<32> = entry_id_hex.parse().map_err(|e| format!("bad entry id: {e}"))?;
    RouteStakes::new(stakes_of(&p, &d).await?, &p).holding(holder, id).block(crate::rpc::SETTLED).call().await.map_err(|e| e.to_string())
}

/// The entries `holder` holds on the chain now: those its `HoldStarted` events name, each still held as of the
/// chain's final block.
pub async fn holds_of(chain: &Chain, holder: Address) -> Result<std::collections::HashSet<FixedBytes<32>>, String> {
    use alloy::sol_types::SolEvent;
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let at = stakes_of(&p, &d).await?;
    let filter = alloy::rpc::types::Filter::new().address(at).event_signature(RouteStakes::HoldStarted::SIGNATURE_HASH).topic1(holder.into_word());
    let s = RouteStakes::new(at, &p);
    let mut out = std::collections::HashSet::new();
    for l in logs(&p, filter, d.block, None).await? {
        let Ok(ev) = RouteStakes::HoldStarted::decode_log(&l.inner) else { continue };
        if !out.contains(&ev.routeId) && s.holding(holder, ev.routeId).block(crate::rpc::SETTLED).call().await.map_err(|e| e.to_string())? {
            out.insert(ev.routeId);
        }
    }
    Ok(out)
}

/// Holds or releases another contributor's entry by its id (the §6 serving role): registering as a holder of a route
/// this node did not contribute, so a line it serves names it among the holders and it earns the serving share.
pub async fn hold_entry(chain: &Chain, keys: &(dyn KeyStore + Sync), entry_id_hex: &str, on: bool) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let s = RouteStakes::new(stakes_of(&p, &d).await?, &p);
    let id: FixedBytes<32> = entry_id_hex.parse().map_err(|e| format!("bad entry id: {e}"))?;
    let tx = if on { send!(s.holdRoute(id), "holding a route") } else { send!(s.releaseHold(id), "releasing a route") };
    Ok(tx)
}

#[derive(Serialize)]
pub struct EntryView {
    pub live: bool,
    pub fee: f64,
    /// The hash of the entry's domain in its canonical form (`domain_hash`).
    #[serde(skip)]
    pub domain_hash: FixedBytes<32>,
}

/// The hash the contract keys an entry's domain by: its `canonicalDomain` (ASCII lowercase, no trailing dot), hashed.
pub fn domain_hash(domain: &str) -> FixedBytes<32> {
    let d = domain.strip_suffix('.').unwrap_or(domain);
    keccak256(d.to_ascii_lowercase().as_bytes())
}


/// Posts a listing root (R2.17, R2.19): anyone may, with no bond. Returns the transaction and the block the root is
/// first recorded in, which a root posted before keeps.
pub async fn post_root(chain: &Chain, keys: &(dyn KeyStore + Sync), root: FixedBytes<32>) -> Result<(String, u64), String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let s = LeanSettlement::new(d.settlement, &p);
    let tx = send!(s.postRoot(root), "posting the listing root");
    let block = s.rootBlock(root).call().await.map_err(|e| e.to_string())?;
    Ok((tx, block))
}

/// The block a listing root was first posted in; zero when it never was.
pub async fn root_block(chain: &Chain, root: FixedBytes<32>) -> Result<u64, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    LeanSettlement::new(d.settlement, &p).rootBlock(root).call().await.map_err(|e| e.to_string())
}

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

// ---- receipts, vouchers and claims (spec §27.1) ----

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Receipt {
    pub index: u64,
    pub route_id: String,
    pub amount: f64,
    pub passed: bool,
    pub claimed: bool,
    pub at: u64,
    /// The entry the line pays, by its on-chain id: another contributor's, whose body this node fetched. A line kept
    /// from before every line named its entry (when the node's agents still paid its own routes' fee) has none, and
    /// pays the entry its `route_id` names.
    #[serde(default)]
    pub entry: Option<FixedBytes<32>>,
    /// The holders the line names: the node that served the body, or none. Written with the line and never changed,
    /// so every voucher hashes it the same way and it can't be claimed once under each. A line kept from before names
    /// none.
    #[serde(default)]
    pub holders: Option<Vec<Address>>,
}

fn receipts_path(agent: u32, epoch: u64) -> PathBuf {
    dir().join("receipts").join(format!("{agent}-{epoch}.json"))
}

/// An agent's receipt lines for a voucher epoch. A file that is there and doesn't read is an error, never an empty
/// ledger: lines already signed would be written over, and the cap and the deposit checked against nothing.
pub fn receipts(agent: u32, epoch: u64) -> Result<Vec<Receipt>, String> {
    store::read_json_strict(&receipts_path(agent, epoch), &unbrowse_files::RECEIPTS)
}

/// One writer at a time for the receipt and owed files. A change reads the file, makes itself and writes it back
/// while holding this, and is never held across a wait on the chain: a claim that waited on the chain merges what it
/// learned into the file as it stands then, so a line written while it waited is never written over.
static LEDGER: Mutex<()> = Mutex::new(());

/// One claim pass at a time (the minute's loop, the owner's claim now), so two never submit the same lines.
static CLAIMING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn ledger() -> std::sync::MutexGuard<'static, ()> {
    LEDGER.lock().unwrap_or_else(|e| e.into_inner())
}

/// What paid calls in flight have set aside, by (agent, voucher epoch): each took its place under the key's cap and
/// the payer's deposit before it fetched a body or reached the site (`reserve`), and gives it back when its line is
/// written or the call ends without one. Read and changed only while `LEDGER` is held, so two calls checked at once
/// each see the other's place.
static HELD: Mutex<std::collections::BTreeMap<(u32, u64), f64>> = Mutex::new(std::collections::BTreeMap::new());

fn held() -> std::sync::MutexGuard<'static, std::collections::BTreeMap<(u32, u64), f64>> {
    HELD.lock().unwrap_or_else(|e| e.into_inner())
}

/// Changes an agent's receipt lines for an epoch as the file holds them now, and writes them back.
fn edit_receipts<T>(agent: u32, epoch: u64, change: impl FnOnce(&mut Vec<Receipt>) -> Result<T, String>) -> Result<T, String> {
    let _one = ledger();
    let mut all = receipts(agent, epoch)?;
    let out = change(&mut all)?;
    store::write_json(&receipts_path(agent, epoch), &unbrowse_files::RECEIPTS, &all)?;
    Ok(out)
}

/// A paid call's place under the agent key's cap and the payer's deposit, taken before the call fetches a body or
/// reaches the site (`reserve`). Writing the call's line (`line`) spends it; dropped unspent, when the call ends
/// without a line, it is given back.
#[derive(Debug)]
pub struct Reserved {
    agent: u32,
    epoch: u64,
    amount: f64,
    spent: f64,
    cap: f64,
    deposit: f64,
    open: bool,
}

/// Takes the place one passed line of `amount` will need, for `agent` in voucher epoch `epoch`, or refuses the call
/// before it touches anything. The cap counts every line this node signed for that epoch, claimed or not, and every
/// place calls in flight hold, against the cap for that epoch; `spent` is what the contract has paid under that
/// epoch's vouchers (`agent_spend`), counted too in case lines this file doesn't hold were paid. The deposit counts
/// every unclaimed line and place in every epoch still claimable. All of it is read under the lock that writes lines,
/// so two calls checked at once can't both take the last room.
pub fn reserve(agent: u32, epoch: u64, amount: f64, spent: f64, cap: f64, deposit: f64) -> Result<Reserved, String> {
    let _one = ledger();
    let all = receipts(agent, epoch)?;
    let mut places = held();
    let in_flight = places.get(&(agent, epoch)).copied().unwrap_or(0.0);
    if let Err(e) = within_cap(&all, spent, cap, in_flight + amount) {
        sut_reachable!("a paid call was refused for the cap before it fetched a body or reached the site", &serde_json::json!({ "agent": agent, "epoch": epoch, "cap": cap, "in_flight": in_flight }));
        return Err(e);
    }
    covered_by(&dir().join("receipts"), epoch, amount, deposit, &places)?;
    // Calls running at once each hold a place: the reservation is what keeps them from both taking the last room.
    sut_sometimes!(in_flight > 0.0, "a paid call took its place under the cap while another call held one", &serde_json::json!({ "agent": agent, "epoch": epoch }));
    *places.entry((agent, epoch)).or_default() += amount;
    Ok(Reserved { agent, epoch, amount, spent, cap, deposit, open: true })
}

impl Reserved {
    /// Writes the line of a use of another contributor's `entry`, naming the node that served its body (or none), in
    /// the place the call took, at the amount reserved, passed or failed: a failed line is free while its payer is
    /// within the free-failure cap and charged in full past it (R4.20, R4.22), so it keeps the room the call took. The
    /// place is given back either way. It is the only line a node writes: a route it learned itself is free to its own
    /// agents.
    pub fn network_line(mut self, entry: FixedBytes<32>, server: Option<Address>, passed: bool) -> Result<Receipt, String> {
        self.open = false;
        let _one = ledger();
        self.give_back();
        let written = write_line(self.agent, self.epoch, entry, server.into_iter().collect(), self.amount, passed, self.spent, self.cap, self.deposit);
        // The place was taken under the same lock before the call reached the site, so the cap and the deposit can't
        // refuse its line now: only a receipt file that can't be read or written can.
        if let Err(e) = &written {
            if e.contains("daily limit") || e.contains("doesn't cover") {
                sut_unreachable!("a reserved call's line was refused for the cap or the deposit after it ran", &serde_json::json!({ "agent": self.agent, "epoch": self.epoch, "passed": passed, "error": e }));
            }
        }
        written
    }

    /// Called with `LEDGER` held.
    fn give_back(&self) {
        let mut places = held();
        if let Some(h) = places.get_mut(&(self.agent, self.epoch)) {
            *h -= self.amount;
            if *h <= 1e-12 {
                places.remove(&(self.agent, self.epoch));
            }
        }
    }
}

impl Drop for Reserved {
    fn drop(&mut self) {
        if self.open {
            let _one = ledger();
            self.give_back();
        }
    }
}

/// Adds a receipt line for one paid detail fetch of the entry `route_id` names, its body served by no node the line
/// names. The cap and the deposit are enforced here, before anything is signed (FR-2): `deposit` is what the payer
/// can be drawn on for (`spendable`). A call that fetches a body reserves its place first (`reserve`) and writes its
/// line through it; this is the two at once.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn add_receipt(agent: u32, epoch: u64, route_id: &str, amount: f64, passed: bool, spent: f64, cap: f64, deposit: f64) -> Result<Receipt, String> {
    add_network_receipt(agent, epoch, test_entry(route_id), None, amount, passed, spent, cap, deposit)
}

/// Adds a receipt line for a use of another contributor's `entry`, whose body this node fetched and ran itself: it
/// names the node that served the body as the line's server, so the serving share pays it (R7.6). A try no node
/// served a body for names no server: it is a failed use of the entry, the request unanswered (R7.11).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn add_network_receipt(agent: u32, epoch: u64, entry: FixedBytes<32>, server: Option<Address>, amount: f64, passed: bool, spent: f64, cap: f64, deposit: f64) -> Result<Receipt, String> {
    reserve(agent, epoch, amount, spent, cap, deposit)?.network_line(entry, server, passed)
}

/// The voucher epoch a receipt file holds, from its name (`<agent>-<epoch>.json`).
fn file_epoch(name: &str) -> Option<u64> {
    name.strip_suffix(".json").and_then(|n| n.rsplit_once('-')).and_then(|(_, e)| e.parse::<u64>().ok())
}

/// What this node's agents have signed for and not yet seen claimed, in every voucher epoch still claimable at
/// `epoch`, from the receipts kept in `folder`: all of it can still be drawn from the payer's deposit. A failed line
/// counts too: past the free-failure cap it is charged as a passed one (R4.22), and which failures are free is only
/// settled when they are claimed. A file that doesn't read is an error: what it holds may be drawn too.
fn unclaimed(folder: &std::path::Path, epoch: u64) -> Result<f64, String> {
    let files = match std::fs::read_dir(folder) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0.0),
        Err(e) => return Err(format!("{} doesn't read ({e})", folder.display())),
    };
    let mut owed = 0.0;
    for f in files {
        let f = f.map_err(|e| format!("{} doesn't read ({e})", folder.display()))?;
        if !file_epoch(&f.file_name().to_string_lossy()).is_some_and(|e| e + 1 >= epoch) {
            continue;
        }
        let lines: Vec<Receipt> = store::read_json_strict(&f.path(), &unbrowse_files::RECEIPTS)?;
        owed += lines.iter().filter(|r| !r.claimed).map(|r| r.amount).sum::<f64>();
    }
    Ok(owed)
}

/// Whether the payer's deposit still covers one more line of `amount`, on top of every line its agents signed
/// that can still be claimed (in `folder`) and every place a call in flight holds. A line past the deposit would make
/// the claim carrying it revert.
fn covered_by(folder: &std::path::Path, epoch: u64, amount: f64, deposit: f64, places: &std::collections::BTreeMap<(u32, u64), f64>) -> Result<(), String> {
    let held: f64 = places.iter().filter(|((_, e), _)| e + 1 >= epoch).map(|(_, h)| h).sum();
    let owed = unclaimed(folder, epoch)? + held;
    if owed + amount > deposit + 1e-9 {
        return Err(format!(
            "the balance this agent pays from (${}) doesn't cover this call on top of the ${} it already used: the owner adds funds in the Unbrowse app, under Money",
            crate::money::usdc(deposit),
            crate::money::usdc(owed)
        ));
    }
    Ok(())
}

/// Whether `extra` more fits under the key's cap for the epoch `all` holds the lines of: every line signed for it
/// counts, passed or failed, claimed or not, or the contract's `spent` plus the unclaimed ones if that is more (lines
/// paid that this file doesn't hold). A failed line counts because past the free-failure cap it is charged like a
/// passed one; a free one only holds room it never spends. A line past the cap is one the contract will never pay.
fn within_cap(all: &[Receipt], spent: f64, cap: f64, extra: f64) -> Result<(), String> {
    let signed: f64 = all.iter().map(|r| r.amount).sum();
    let pending: f64 = all.iter().filter(|r| !r.claimed).map(|r| r.amount).sum();
    if signed.max(spent + pending) + extra > cap + 1e-9 {
        return Err(format!("this would pass this agent's daily limit of ${}: the owner can raise it in the Unbrowse app, under Money", crate::money::usdc(cap)));
    }
    Ok(())
}

/// Writes one line, with `LEDGER` held, at its real amount whether it passed or failed, and only within the cap and
/// the deposit, counting every other call's place: a failed line past the free-failure cap is charged in full.
#[allow(clippy::too_many_arguments)]
fn write_line(
    agent: u32,
    epoch: u64,
    entry: FixedBytes<32>,
    holders: Vec<Address>,
    amount: f64,
    passed: bool,
    spent: f64,
    cap: f64,
    deposit: f64,
) -> Result<Receipt, String> {
    let mut all = receipts(agent, epoch)?;
    {
        let places = held();
        within_cap(&all, spent, cap, places.get(&(agent, epoch)).copied().unwrap_or(0.0) + amount)?;
        covered_by(&dir().join("receipts"), epoch, amount, deposit, &places)?;
    }
    let r = Receipt {
        index: all.len() as u64,
        route_id: format!("remote:{entry:#x}"),
        amount,
        passed,
        claimed: false,
        at: store::now(),
        entry: Some(entry),
        holders: Some(holders),
    };
    all.push(r.clone());
    // A line is written only within the cap as it stands now (an owner may have lowered the cap under lines signed
    // before; a line kept from before failed lines carried their amount adds nothing).
    sut_always_less_than_or_equal_to!(
        all.iter().map(|r| r.amount).sum::<f64>(),
        cap + 1e-9,
        "a line never takes the epoch's signed total past the key's cap",
        &serde_json::json!({ "agent": agent, "epoch": epoch, "passed": passed })
    );
    store::write_json(&receipts_path(agent, epoch), &unbrowse_files::RECEIPTS, &all)?;
    Ok(r)
}

/// A receipt line as the contract hashes it, its amount in units of a USDC of `decimals`. A receipt holds the fee it
/// paid as whole USDC, as the chain said it, so the line's units are that fee's exactly, on a deployment of any
/// decimals: a receipt file kept from before decimals were recorded makes the same lines it always did.
fn line_of(r: &Receipt, decimals: u8) -> LeanSettlement::Line {
    LeanSettlement::Line {
        index: U256::from(r.index),
        entryId: r.entry.unwrap_or_else(|| entry_id(&r.route_id)),
        amount: usdc_fee_units(r.amount, decimals),
        passed: r.passed,
        holders: r.holders.clone().unwrap_or_default(),
    }
}

/// The Merkle leaf the contract computes for a line (`lineLeaf`): OpenZeppelin's double hash over the line, with
/// the holders packed as 32-byte words.
pub fn line_leaf(l: &LeanSettlement::Line) -> FixedBytes<32> {
    use alloy::sol_types::SolValue;
    let packed: Vec<u8> = l.holders.iter().flat_map(|h| h.into_word().0).collect();
    keccak256(keccak256((l.index, l.entryId, l.amount, l.passed, keccak256(&packed)).abi_encode_params()))
}

/// Submits this node's own passed, unclaimed lines on `entry` in agent `agent`'s stream for `epoch` as checks (R6.29):
/// each through the court's `check`, which claims it for its payees exactly as a claim does and counts it as this
/// wallet's check on the entry's route, carrying the entry's signed listing `listing` and its terms in full, so the
/// contract reads the listed price from them. A line under that price, or one the court refuses, is left for the
/// ordinary claim pass. Answers the last transaction sent.
pub async fn check_lines(
    chain: &Chain,
    keys: &(dyn KeyStore + Sync),
    agent: u32,
    epoch: u64,
    entry: FixedBytes<32>,
    listing: &crate::listing::SignedListing,
) -> Result<Option<String>, String> {
    let _claiming = CLAIMING.lock().await;
    let d = chain.deployed()?;
    let Some(run) = running_voucher(chain, keys, agent, epoch).await? else { return Ok(None) };
    let lines: Vec<Receipt> = receipts(agent, epoch)?.into_iter().take(run.lines.len()).collect();
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let st = RouteStakes::new(stakes_of(&p, &d).await?, &p);
    let court = FraudCourt::new(st.court().call().await.map_err(|e| e.to_string())?, &p);
    let terms = alloy::primitives::Bytes::from(listing.terms_bytes());
    let l = FraudCourt::Listing {
        routeId: listing.route_id.clone(),
        site: listing.site.clone(),
        contentId: listing.content_id.clone(),
        agentId: listing.agent_id.clone(),
        version: listing.version,
        supersedes: listing.supersedes.clone().unwrap_or_default(),
        terms: listing.terms_hash(),
    };
    let lsig = sig_bytes(&listing.sig)?;
    let price = court.listedPrice(entry, l.clone(), lsig.clone(), terms.clone()).call().await.map_err(|e| format!("the entry's signed listing lists no price a check can be held to: {e}"))?;
    let v = &run.voucher;
    // The payer is the staker. A line paid from this node's own deposit carries its own signature linking the two
    // (§73.5 item 5); one paid from the owner's wallet's deposit, which a key of this node's signed, is the wallet's
    // check and needs none (spec §76.2 item 2): the wallet stakes, and anyone may send its check.
    let staker = v.payer;
    let staker_sig = if staker == me {
        let digest = st.payerDigest(me, me).call().await.map_err(|e| e.to_string())?;
        alloy::primitives::Bytes::from(owner_signer(keys)?.sign_hash_sync(&digest).map_err(|e| e.to_string())?.as_bytes().to_vec())
    } else {
        alloy::primitives::Bytes::new()
    };
    let fv = FraudCourt::Voucher { payer: v.payer, agent: v.agent, epoch: v.epoch, cumulative: v.cumulative, lines: v.lines, passedLines: v.passedLines, receiptsRoot: v.receiptsRoot };
    let mut tx = None;
    let mut done = Vec::new();
    for i in 0..lines.len() {
        let r = &run.lines[i];
        if !lines[i].passed || lines[i].claimed || r.entryId != entry || r.amount < price {
            continue;
        }
        let fl = FraudCourt::Line { index: r.index, entryId: r.entryId, amount: r.amount, passed: r.passed, holders: r.holders.clone() };
        let call = court.check(fv.clone(), run.sig.clone(), fl, run.proofs[i].clone(), staker, staker_sig.clone(), l.clone(), lsig.clone(), terms.clone());
        if call.call().await.is_err() {
            continue;
        }
        tx = Some(send!(call, "checking the route"));
        done.push(i);
    }
    edit_receipts(agent, epoch, |all| {
        for &i in &done {
            if let Some(r) = all.get_mut(i) {
                r.claimed = true;
            }
        }
        Ok(())
    })?;
    Ok(tx)
}

/// One claim transaction: its lines, each with its voucher, signature and proof, and the signed listings it shows
/// for entries no claim has credited yet. Sent as `claimBatch` when it shows none, else as `Listings.showAndClaim`,
/// which credits each entry to the earliest listing shown of its body (R2.18) and then claims the lines; each listing
/// carries its terms in full, so a line paying another identity's entry at least its listed price is also its payer's
/// check (R6.29). Whoever sends it pays its gas; it pays whom the lines name.
#[derive(Clone, Default)]
pub(crate) struct Claim {
    vs: Vec<LeanSettlement::Voucher>,
    sigs: Vec<Bytes>,
    lines: Vec<LeanSettlement::Line>,
    proofs: Vec<Vec<FixedBytes<32>>>,
    shown: Vec<ListingsDigest::Shown>,
    terms: Vec<Bytes>,
}

impl Claim {
    fn push(&mut self, v: &LeanSettlement::Voucher, sig: &Bytes, l: &LeanSettlement::Line, proof: &[FixedBytes<32>]) {
        self.vs.push(v.clone());
        self.sigs.push(sig.clone());
        self.lines.push(l.clone());
        self.proofs.push(proof.to_vec());
    }

    /// A claim of one line.
    fn one(v: &LeanSettlement::Voucher, sig: &Bytes, l: &LeanSettlement::Line, proof: &[FixedBytes<32>]) -> Claim {
        let mut c = Claim::default();
        c.push(v, sig, l, proof);
        c
    }

    /// Adds, for each entry its lines pay that no claim has credited yet, the signed listing this node holds for it:
    /// its own, or the one it fetched the body under (`listing::held_listing`). An entry it holds none for is left as
    /// it is, and a line on it is refused (`UnknownEntry`) like any line the chain won't pay.
    async fn showing(mut self, chain: &Chain, p: &impl Provider, d: &Deployment) -> Result<Claim, String> {
        let s = LeanSettlement::new(d.settlement, p);
        let mut seen = std::collections::BTreeSet::new();
        for l in &self.lines {
            if !seen.insert(l.entryId) {
                continue;
            }
            if s.entry(l.entryId).call().await.map_err(|e| e.to_string())?.contributor != Address::ZERO {
                continue;
            }
            let Some(held) = crate::listing::held_listing(chain, l.entryId) else { continue };
            self.shown.push(held.shown()?);
            self.terms.push(Bytes::from(held.listing.terms_bytes()));
        }
        Ok(self)
    }

    fn listings_voucher(v: &LeanSettlement::Voucher) -> ListingsDigest::Voucher {
        ListingsDigest::Voucher { payer: v.payer, agent: v.agent, epoch: v.epoch, cumulative: v.cumulative, lines: v.lines, passedLines: v.passedLines, receiptsRoot: v.receiptsRoot }
    }

    fn listings_line(l: &LeanSettlement::Line) -> ListingsDigest::Line {
        ListingsDigest::Line { index: l.index, entryId: l.entryId, amount: l.amount, passed: l.passed, holders: l.holders.clone() }
    }

    /// Whether the chain would take it now.
    async fn takes<P: Provider + Clone>(&self, p: &P, d: &Deployment) -> bool {
        if self.shown.is_empty() {
            return LeanSettlement::new(d.settlement, p).claimBatch(self.vs.clone(), self.sigs.clone(), self.lines.clone(), self.proofs.clone()).call().await.is_ok();
        }
        let Ok(at) = listings_of(p, d).await else { return false };
        ListingsDigest::new(at, p)
            .showAndClaim(
                self.shown.clone(),
                self.terms.clone(),
                self.vs.iter().map(Self::listings_voucher).collect(),
                self.sigs.clone(),
                self.lines.iter().map(Self::listings_line).collect(),
                self.proofs.clone(),
            )
            .call()
            .await
            .is_ok()
    }

    /// Whether `me` can pay its gas now.
    async fn fits<P: Provider + Clone>(&self, p: &P, d: &Deployment, me: Address) -> Result<(), String> {
        if self.shown.is_empty() {
            return can_send(&LeanSettlement::new(d.settlement, p).claimBatch(self.vs.clone(), self.sigs.clone(), self.lines.clone(), self.proofs.clone()), me).await;
        }
        let at = listings_of(p, d).await?;
        let ls = ListingsDigest::new(at, p);
        let call = ls.showAndClaim(
            self.shown.clone(),
            self.terms.clone(),
            self.vs.iter().map(Self::listings_voucher).collect(),
            self.sigs.clone(),
            self.lines.iter().map(Self::listings_line).collect(),
            self.proofs.clone(),
        );
        can_send(&call, me).await
    }

    /// Sends it, signed and paid for by `p`'s key.
    async fn send<P: Provider + WalletProvider<Wallet = crate::rpc::NodeWallet> + Clone>(&self, p: &P, d: &Deployment, what: &str) -> Result<String, String> {
        if self.shown.is_empty() {
            return Ok(send!(LeanSettlement::new(d.settlement, p).claimBatch(self.vs.clone(), self.sigs.clone(), self.lines.clone(), self.proofs.clone()), what));
        }
        let at = listings_of(p, d).await?;
        let ls = ListingsDigest::new(at, p);
        let call = ls.showAndClaim(
            self.shown.clone(),
            self.terms.clone(),
            self.vs.iter().map(Self::listings_voucher).collect(),
            self.sigs.clone(),
            self.lines.iter().map(Self::listings_line).collect(),
            self.proofs.clone(),
        );
        sut_reachable!("a claim showed the signed listing of an entry no claim had credited", &serde_json::json!({ "listings": self.shown.len() }));
        Ok(send!(call, format!("{what}, showing {} listing{} at its first claim", self.shown.len(), if self.shown.len() == 1 { "" } else { "s" })))
    }
}


/// The key the contract marks a claimed line spent under (`spentLine`).
pub fn spent_key(v: &LeanSettlement::Voucher, leaf: FixedBytes<32>) -> FixedBytes<32> {
    use alloy::sol_types::SolValue;
    keccak256((v.payer, v.agent, v.epoch, leaf).abi_encode_params())
}

/// Whether `proof` takes `leaf` to `root` in a sorted-pair tree, as OpenZeppelin's `MerkleProof` checks it.
pub fn proves(root: FixedBytes<32>, leaf: FixedBytes<32>, proof: &[FixedBytes<32>]) -> bool {
    let up = proof.iter().fold(leaf, |h, p| {
        if h <= *p { keccak256([h.as_slice(), p.as_slice()].concat()) } else { keccak256([p.as_slice(), h.as_slice()].concat()) }
    });
    up == root
}

mod typed {
    alloy::sol! {
        /// The running voucher as EIP-712 types it; the same struct as the contract's `Voucher`.
        struct Voucher { address payer; address agent; uint64 epoch; uint256 cumulative; uint64 lines; uint64 passedLines; bytes32 receiptsRoot; }
    }
}

/// The EIP-712 digest the agent key signs for a running voucher: the contract's `voucherDigest`, computed here.
pub fn voucher_digest(d: &Deployment, v: &LeanSettlement::Voucher) -> FixedBytes<32> {
    use alloy::sol_types::SolStruct;
    typed::Voucher {
        payer: v.payer,
        agent: v.agent,
        epoch: v.epoch,
        cumulative: v.cumulative,
        lines: v.lines,
        passedLines: v.passedLines,
        receiptsRoot: v.receiptsRoot,
    }
    .eip712_signing_hash(&domain(d))
}

/// Sorted-pair Merkle tree over already-hashed leaves (OpenZeppelin's MerkleProof convention). Returns the root
/// and each leaf's proof.
pub(crate) fn merkle(leaves: &[FixedBytes<32>]) -> (FixedBytes<32>, Vec<Vec<FixedBytes<32>>>) {
    let pair = |a: FixedBytes<32>, b: FixedBytes<32>| if a <= b { keccak256([a.as_slice(), b.as_slice()].concat()) } else { keccak256([b.as_slice(), a.as_slice()].concat()) };
    let mut proofs: Vec<Vec<FixedBytes<32>>> = vec![Vec::new(); leaves.len()];
    let mut level: Vec<(FixedBytes<32>, Vec<usize>)> = leaves.iter().enumerate().map(|(i, l)| (*l, vec![i])).collect();
    if level.is_empty() {
        return (FixedBytes::ZERO, proofs);
    }
    while level.len() > 1 {
        let mut next = Vec::new();
        for chunk in level.chunks(2) {
            if let [a, b] = chunk {
                for &i in &a.1 {
                    proofs[i].push(b.0);
                }
                for &i in &b.1 {
                    proofs[i].push(a.0);
                }
                next.push((pair(a.0, b.0), [a.1.clone(), b.1.clone()].concat()));
            } else {
                // An odd node is carried up a level unchanged.
                next.push(chunk[0].clone());
            }
        }
        level = next;
    }
    (level[0].0, proofs)
}

/// An agent's running voucher for an epoch, over every receipt line so far, signed by the agent key; with each
/// line and its proof.
pub struct Running {
    pub voucher: LeanSettlement::Voucher,
    pub sig: Bytes,
    pub lines: Vec<LeanSettlement::Line>,
    pub proofs: Vec<Vec<FixedBytes<32>>>,
}

/// The running voucher over `lines`, unsigned. Its total is every line's own units, failed lines included, so it
/// covers each line it signs, and a failed line past the free-failure cap can be charged (R4.22); a free failure is
/// never charged, because the contract takes a failed line only past the cap. It counts every line and the passed
/// ones (R3.13), the counts the contract judges the cap by (R4.21).
pub fn voucher_over(payer: Address, agent: Address, epoch: u64, lines: &[LeanSettlement::Line], root: FixedBytes<32>) -> LeanSettlement::Voucher {
    let cumulative = lines.iter().fold(U256::ZERO, |t, l| t.saturating_add(l.amount));
    let passed = lines.iter().filter(|l| l.passed).count();
    LeanSettlement::Voucher { payer, agent, epoch, cumulative, lines: lines.len() as u64, passedLines: passed as u64, receiptsRoot: root }
}

/// Signs the agent's running voucher for `epoch`, over the lines written so far: one written since waits for the
/// next voucher. Every line names its holders as it is written; one kept from before names none, as it always did.
pub async fn running_voucher(chain: &Chain, keys: &(dyn KeyStore + Sync), agent: u32, epoch: u64) -> Result<Option<Running>, String> {
    let d = chain.deployed()?;
    let receipts = receipts(agent, epoch)?;
    if receipts.is_empty() {
        return Ok(None);
    }
    let me = payer_of(keys, agent, epoch)?;
    let agent_key = agent_signer(keys, agent)?;
    let lines: Vec<_> = receipts.iter().map(|r| line_of(r, d.usdc_decimals)).collect();
    let (root, proofs) = merkle(&lines.iter().map(line_leaf).collect::<Vec<_>>());
    let voucher = voucher_over(me, agent_key.address(), epoch, &lines, root);
    let sig = agent_key.sign_hash_sync(&voucher_digest(&d, &voucher)).map_err(|e| e.to_string())?;
    Ok(Some(Running { voucher, sig: Bytes::from(sig.as_bytes().to_vec()), lines, proofs }))
}

/// The most lines one claim transaction carries. By `CLAIM_GAS` 40 lines paying one contributor and one server take
/// about 2.5 million gas, well under a block, so a backlog is paid in several transactions rather than never.
pub const CLAIM_BATCH: usize = 40;

/// What a claim transaction takes in gas: once for the call, once more for each line it carries, and once for each
/// wallet it pays. A claim settles each earner once however many of its lines pay that earner (the withheld part of
/// a short bond bought through the pool in one swap, the rest vested in one write), and buys the burn share in one
/// swap, so a line in a batch costs a fraction of a claim of one line.
#[derive(Clone, Copy, Debug)]
pub struct ClaimGas {
    pub call: u64,
    pub line: u64,
    pub earner: u64,
}

impl ClaimGas {
    pub fn of(self, lines: usize, earners: usize) -> u64 {
        self.call.saturating_add(self.line.saturating_mul(lines as u64)).saturating_add(self.earner.saturating_mul(earners as u64))
    }
}

/// The node's claim gas model, measured: the receipts' `gasUsed` of claims the node itself sent on local Anvil
/// (`claim_gas_is_a_call_plus_its_lines`, which fails if a claim takes more than this or the model drifts far above
/// it). One contributor whose bond is short, so each claim makes its swap, and one server, each line counted by the
/// free-failure cap (`FailureCap.count`): 274,292 gas for 1 line, 785,316 for 10 and 2,539,498 for 40 (58,700 a line
/// past the twentieth). Ten contributors and one server: 1,535,830 for 10 lines, some 83,400 for each wallet past the
/// first two (1 November 2026, on Settlement v2; the model sits 1% to 3% above each). An earner's very first claim
/// writes its storage fresh and costs about 270,000 more, once ever; the model leaves that out, and the write's own
/// estimate, checked as it is sent, shrinks a batch that can't pay for it (`claim`). A first claim that shows a
/// listing (`showAndClaim`) costs more again, once a body.
pub const CLAIM_GAS: ClaimGas = ClaimGas { call: 52_000, line: 58_800, earner: 84_000 };

/// The most wallets the lines can pay: each entry's contributor and each server named, counted once each. An entry
/// is counted as a wallet of its own though two may share a contributor, so this is never below the true number.
pub fn earners<'a>(lines: impl IntoIterator<Item = &'a LeanSettlement::Line>) -> usize {
    let (mut entries, mut servers) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
    for l in lines {
        entries.insert(l.entryId);
        servers.extend(l.holders.iter().copied());
    }
    entries.len() + servers.len()
}

/// The share of what a batch pays its gas may cost before the claim loop sends it, until the owner says otherwise.
pub const CLAIM_GAS_SHARE: f64 = 0.10;

/// How the node sends a stream's claim: now, as the owner asks, or once it is worth sending.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClaimWhen {
    /// Every line that can be paid, at once (the owner's `claim_now`).
    Now,
    /// Once the lines are worth their gas: at most this share of what they pay (`claim_due`).
    Worth(f64),
}

/// Whether a stream of `lines` paying `earners` wallets and `pays` USDC in all is sent now, at a gas price of
/// `price` (wei, in the chain's native coin, which on Arc is USDC). Once its gas is at most `share` of what the lines
/// pay; once the lines fill a batch, since more lines would only start another; and whatever they pay once the stream
/// is `closed`, so that no line is lost by waiting.
pub fn claim_due(lines: usize, earners: usize, pays: f64, price: u128, share: f64, closed: bool) -> bool {
    if lines == 0 {
        return false;
    }
    let gas = gas_f(U256::from(price) * U256::from(CLAIM_GAS.of(lines.min(CLAIM_BATCH), earners)));
    closed || lines >= CLAIM_BATCH || gas <= share * pays
}

/// The most lines one claim may carry that `have` (wei) pays for at a gas price of `price`, by `CLAIM_GAS` at twice
/// the price, as each write is checked (`short_of`), up to `CLAIM_BATCH`; `earners(n)` is how many wallets the first
/// `n` lines pay. Zero when it can't pay for one.
pub fn claim_fits(have: U256, price: u128, earners: impl Fn(usize) -> usize) -> usize {
    let at = U256::from(price) * U256::from(2u64);
    (1..=CLAIM_BATCH).rev().find(|&n| at * U256::from(CLAIM_GAS.of(n, earners(n))) <= have).unwrap_or(0)
}

/// The gas the node keeps for its claims, in wei: what a full batch paying one contributor and one server takes at
/// twice the gas price. A deposit never moves it out of the wallet (`deposit`, `top_up`), so the node can always
/// claim what its agents signed; a batch paying more wallets than that is sent in smaller ones.
pub fn claim_reserve(price: u128) -> U256 {
    U256::from(price) * U256::from(CLAIM_GAS.of(CLAIM_BATCH, 2)) * U256::from(2u64)
}

/// How many of `lines` the next claim `p` signs may carry: on a live network, what the signer's gas pays for, so a short balance sends a smaller batch rather than none; an error
/// saying where to get gas when it can't pay for one. The devnet's Anvil tops the signer up, so a full batch there.
async fn claim_size(p: &impl Provider, me: Address, _d: &Deployment, lines: &[LeanSettlement::Line]) -> Result<usize, String> {
    let Some(l) = live() else { return Ok(CLAIM_BATCH.min(lines.len())) };
    let price = p.get_gas_price().await.map_err(|e| e.to_string())?;
    let have = p.get_balance(me).await.map_err(|e| e.to_string())?;
    let first = |n: usize| earners(&lines[..n.min(lines.len())]);
    match claim_fits(have, price, first).min(lines.len()) {
        0 => Err(needs_gas(l.net, me, have, U256::from(price) * U256::from(CLAIM_GAS.of(1, first(1))) * U256::from(2u64))),
        n => Ok(n),
    }
}

/// The unsettled lines a claim sends: every passed one, and the first `charge` failed ones, the failures past the
/// payer's free-failure cap. Which failures are charged is the payer's to pick: the contract charges only how many are
/// past the cap, whichever they are, so the oldest go.
fn chargeable(unsettled: &[Receipt], charge: usize) -> Vec<Receipt> {
    let mut failed = 0;
    unsettled
        .iter()
        .filter(|r| {
            r.passed || {
                failed += 1;
                failed <= charge
            }
        })
        .cloned()
        .collect()
}

/// The free-failure cap's address (`LeanSettlement.failures`).
async fn failure_cap(p: &impl Provider, settlement: Address) -> Result<Address, String> {
    LeanSettlement::new(settlement, p).failures().call().await.map_err(|e| e.to_string())
}

/// How many of `v`'s payer's failed lines a claim under `v` may charge now (`FailureCap.chargeableFailures`, at
/// Settlement's `failures()`), counting `v`'s own counts as the claim would.
async fn chargeable_failures(p: &impl Provider, settlement: Address, v: &LeanSettlement::Voucher) -> Result<U256, String> {
    let cap = failure_cap(p, settlement).await?;
    FailureCap::new(cap, p).chargeableFailures(v.payer, v.agent, v.epoch, v.lines, v.passedLines).call().await.map_err(|e| e.to_string())
}

/// Whether one more failed line of `payer` in a voucher for `epoch` would be free by the counts claimed so far
/// (`FailureCap.failFree`, R4.21): what a server reads before it releases a body (R7.5).
pub async fn fail_free(chain: &Chain, payer: Address, epoch: u64) -> Result<bool, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let cap = failure_cap(&p, d.settlement).await?;
    FailureCap::new(cap, &p).failFree(payer, epoch).call().await.map_err(|e| e.to_string())
}

/// The lines this node already said the chain won't pay, so each is told once (`claim`).
static UNPAYABLE: Mutex<std::collections::BTreeSet<(u32, u64, u64)>> = Mutex::new(std::collections::BTreeSet::new());

/// Signs this epoch's running voucher for an agent and claims every passed line not yet spent, including lines for
/// calls other nodes served: anyone may submit a line, and it pays whom it names. A line its payee already claimed is
/// marked claimed and skipped. Each line is tried alone, and in order the lines must fit together what the deposit,
/// the key's cap for the epoch and the voucher still allow, since a batch is all or nothing: one the chain refuses
/// is left out and told, and one the deposit no longer covers is left for a later try, so neither keeps the others
/// from being paid. The rest go in batches of at most `CLAIM_BATCH`, or fewer when the node's gas pays for fewer
/// (`claim_size`), and a batch the chain would refuse whole is claimed line by line.
///
/// `when` says whether the lines go now (the owner asked) or only once they are worth their gas (`claim_due`): a
/// stream whose epoch is over takes no more lines, so waiting can't make it cheaper, and it is claimed on the first
/// pass after, a whole epoch before its window closes.
pub async fn claim(chain: &Chain, keys: &(dyn KeyStore + Sync), agent: u32, epoch: u64, when: ClaimWhen) -> Result<Option<String>, String> {
    let _claiming = CLAIMING.lock().await;
    let d = chain.deployed()?;
    let unsettled: Vec<Receipt> = receipts(agent, epoch)?.into_iter().filter(|r| !r.claimed).collect();
    if unsettled.is_empty() {
        return Ok(None);
    }
    let Some(run) = running_voucher(chain, keys, agent, epoch).await? else { return Ok(None) };
    let v = &run.voucher;
    // How many failed lines the chain would charge now, counting this voucher's counts: none while the payer is within
    // its cap, so a stream of free failures sends nothing.
    let charge = if unsettled.iter().any(|r| !r.passed) {
        let read = ProviderBuilder::new().connect_http(url());
        usize::try_from(chargeable_failures(&read, d.settlement, v).await?).unwrap_or(usize::MAX)
    } else {
        0
    };
    let open: Vec<Receipt> = chargeable(&unsettled, charge);
    if open.is_empty() {
        return Ok(None);
    }
    if let ClaimWhen::Worth(share) = when {
        let read = ProviderBuilder::new().connect_http(url());
        let now: u64 = LeanSettlement::new(d.settlement, &read).epoch().call().await.map_err(|e| e.to_string())?;
        let price = read.get_gas_price().await.map_err(|e| e.to_string())?;
        let owed: Vec<_> = open.iter().map(|r| line_of(r, d.usdc_decimals)).collect();
        let worth = claim_due(open.len(), earners(&owed), open.iter().map(|r| r.amount).sum(), price, share, epoch < now);
        // Each payee claims its own lines (R3.22): the serving node claims the lines it served as soon as they are
        // worth its gas (`claim_owed`). The payer's claim is the backstop, sent once the stream's window is half over
        // (`backstop_due`), for whatever no payee claimed: the lines that pay a wallet that only earns and has no gas,
        // whose first claim carries its listing (`showAndClaim`, spec §76 item 2), and lines whose receipt never
        // reached their payee.
        let at = chain_time(chain).await?;
        let due = worth && backstop_due(epoch, at);
        // Passed lines are claimed within their window: the backstop never holds back a stream past half its last epoch.
        sut_always!(due || !backstop_due(epoch, at), "a stream past its backstop is never held back for its gas", &serde_json::json!({ "agent": agent, "epoch": epoch, "now": now, "lines": open.len() }));
        if !due {
            sut_reachable!("a payer's claim waited for its payees to claim first", &serde_json::json!({ "agent": agent, "epoch": epoch, "lines": open.len() }));
            return Ok(None);
        }
    }
    let lines: Vec<Receipt> = receipts(agent, epoch)?.into_iter().take(run.lines.len()).collect();
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let s = LeanSettlement::new(d.settlement, &p);
    let (mut todo, mut spent, mut refused) = (Vec::new(), Vec::new(), Vec::new());
    let picked: std::collections::BTreeSet<u64> = open.iter().map(|r| r.index).collect();
    // Passed lines first, then the failed ones past the cap: a batch takes the voucher's counts on its first line.
    let mut open: Vec<usize> = (0..lines.len()).filter(|&i| !lines[i].claimed && picked.contains(&lines[i].index)).collect();
    open.sort_by_key(|&i| !lines[i].passed);
    let paid = s.claimedOf(v.payer, v.agent, v.epoch).call().await.map_err(|e| e.to_string())?;
    let cap = s.termsFor(v.payer, v.agent, v.epoch).call().await.map_err(|e| e.to_string())?.capPerEpoch;
    // A line draws on the payer's whole deposit.
    let mut room = s.account(v.payer).call().await.map_err(|e| e.to_string())?.balance;
    let mut under_cap = cap.saturating_sub(paid);
    let mut under_voucher = v.cumulative.saturating_sub(paid);
    for i in open {
        let l = &run.lines[i];
        let key = spent_key(v, line_leaf(l));
        if s.spentLine(key).call().await.map_err(|e| e.to_string())? {
            // Marked claimed only once the claim that spent it is final. One in a block that isn't final yet (a claim
            // given up on before its block was) is neither marked nor sent again: a later pass marks it, or claims it
            // again if a reorg drops that block.
            if s.spentLine(key).block(crate::rpc::SETTLED).call().await.map_err(|e| e.to_string())? {
                spent.push(i);
            }
        } else if l.amount > room {
            // The deposit may grow again before the window closes: left for a later try.
        } else if l.amount <= under_cap && l.amount <= under_voucher && Claim::one(v, &run.sig, l, &run.proofs[i]).showing(chain, &p, &d).await?.takes(&p, &d).await {
            room -= l.amount;
            under_cap -= l.amount;
            under_voucher -= l.amount;
            todo.push(i);
        } else if l.passed {
            refused.push(i);
        }
        // A failed line the chain no longer charges (another claim took the payer's excess first) is free: left alone.
    }
    // Only the lines this pass settled change, in the file as it stands now.
    let mark = |settled: &[usize]| {
        edit_receipts(agent, epoch, |all| {
            for &i in settled {
                if let Some(r) = all.get_mut(i) {
                    r.claimed = true;
                }
            }
            Ok(())
        })
    };
    mark(&spent)?;
    tell_unpayable(agent, epoch, &refused.iter().map(|&i| &lines[i]).collect::<Vec<_>>());
    let (mut tx, mut claimed, mut total, mut failed) = (None, 0usize, 0.0, None);
    let batch_of = |part: &[usize]| {
        let mut c = Claim::default();
        for &i in part {
            c.push(v, &run.sig, &run.lines[i], &run.proofs[i]);
        }
        c.showing(chain, &p, &d)
    };
    let mut rest = &todo[..];
    while !rest.is_empty() {
        // Sized as each batch goes, from the gas left after the last: by the model, then halved while the batch's own
        // estimate is more than the node can pay.
        let ahead: Vec<_> = rest.iter().map(|&i| run.lines[i].clone()).collect();
        let mut size = match claim_size(&p, me, &d, &ahead).await {
            Ok(n) => n,
            Err(e) => {
                failed.get_or_insert(e);
                break;
            }
        };
        while size > 1 && batch_of(&rest[..size]).await?.fits(&p, &d, me).await.is_err() {
            size /= 2;
        }
        let (batch, after) = rest.split_at(size);
        rest = after;
        let whole: Vec<Vec<usize>> = if batch_of(batch).await?.takes(&p, &d).await { vec![batch.to_vec()] } else { batch.iter().map(|&i| vec![i]).collect() };
        for part in whole {
            let c = batch_of(&part).await?;
            let sent = c.send(&p, &d, if part.len() == 1 { "claiming a line" } else { "claiming" }).await;
            match sent {
                Ok(t) => {
                    mark(&part)?;
                    claimed += part.len();
                    total += part.iter().map(|&i| lines[i].amount).sum::<f64>();
                    tx = Some(t);
                }
                Err(e) if part.len() == 1 => {
                    tell_unpayable(agent, epoch, &[&lines[part[0]]]);
                    failed.get_or_insert(e);
                }
                Err(e) => {
                    failed.get_or_insert(e);
                }
            }
        }
    }
    if let Some(tx) = &tx {
        store::log_activity(&Activity {
            at: store::now(),
            who: "Node".into(),
            site: "Settlement".into(),
            what: format!("Claimed {claimed} receipt line{}", if claimed == 1 { "" } else { "s" }),
            kind: "claim".into(),
            result: "done".into(),
            ms: None,
            unb: Some(total),
            tx: Some(tx.clone()),
            note: Some(format!("Split on chain (USDC): {}", SPLIT.said())),
        });
    }
    match (tx, failed) {
        (None, Some(e)) => Err(e),
        (tx, _) => Ok(tx),
    }
}

/// Tells the owner, once a line, that the chain won't pay a line this node signed: over the key's cap or the voucher,
/// or refused for another reason. The other lines are paid without it.
fn tell_unpayable(agent: u32, epoch: u64, refused: &[&Receipt]) {
    let mut told = UNPAYABLE.lock().unwrap_or_else(|e| e.into_inner());
    for r in refused {
        if !told.insert((agent, epoch, r.index)) {
            continue;
        }
        store::log_activity(&Activity {
            at: store::now(),
            who: "Node".into(),
            site: "Settlement".into(),
            what: format!("A receipt line the chain won't pay (agent {agent}, epoch {epoch}, line {})", r.index),
            kind: "claim".into(),
            result: "failed".into(),
            ms: None,
            unb: Some(r.amount),
            tx: None,
            note: Some("Claiming it alone is refused (past the key's cap or the voucher), so it is left out and every other line is paid".into()),
        });
    }
}

// ---- lines other nodes' agents signed for calls this node served ----

/// A receipt line a payer's agent signed for a call this node served, with the running voucher that covers it:
/// everything a claim needs.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PaidLine {
    pub payer: Address,
    pub agent: Address,
    pub epoch: u64,
    pub cumulative: U256,
    /// The voucher's counts (R3.13): every line so far, and the passed ones. A line kept from before vouchers counted
    /// them has none, and its old signature no longer checks.
    #[serde(default)]
    pub lines: u64,
    #[serde(default)]
    pub passed_lines: u64,
    pub receipts_root: FixedBytes<32>,
    pub signature: Bytes,
    pub index: U256,
    pub entry_id: FixedBytes<32>,
    pub amount: U256,
    pub passed: bool,
    pub holders: Vec<Address>,
    pub proof: Vec<FixedBytes<32>>,
}

impl PaidLine {
    pub fn of(run: &Running, i: usize) -> Option<PaidLine> {
        let (l, proof) = (run.lines.get(i)?, run.proofs.get(i)?);
        let v = &run.voucher;
        Some(PaidLine {
            payer: v.payer,
            agent: v.agent,
            epoch: v.epoch,
            cumulative: v.cumulative,
            lines: v.lines,
            passed_lines: v.passedLines,
            receipts_root: v.receiptsRoot,
            signature: run.sig.clone(),
            index: l.index,
            entry_id: l.entryId,
            amount: l.amount,
            passed: l.passed,
            holders: l.holders.clone(),
            proof: proof.clone(),
        })
    }

    pub fn voucher(&self) -> LeanSettlement::Voucher {
        LeanSettlement::Voucher {
            payer: self.payer,
            agent: self.agent,
            epoch: self.epoch,
            cumulative: self.cumulative,
            lines: self.lines,
            passedLines: self.passed_lines,
            receiptsRoot: self.receipts_root,
        }
    }

    pub fn line(&self) -> LeanSettlement::Line {
        LeanSettlement::Line { index: self.index, entryId: self.entry_id, amount: self.amount, passed: self.passed, holders: self.holders.clone() }
    }
}

// ---- a stream handed to watchtowers, and taken from one (see `watchtower`) ----

/// An agent's stream for `epoch` as a watchtower takes it: the running voucher over every line written so far, signed
/// by the agent key, with each passed line not yet seen claimed and its proof. Everything a claim of those lines needs,
/// and nothing a tower could change: the contract checks the signature and pays the payees the lines name.
pub async fn stream(chain: &Chain, keys: &(dyn KeyStore + Sync), agent: u32, epoch: u64) -> Result<Vec<PaidLine>, String> {
    let Some(run) = running_voucher(chain, keys, agent, epoch).await? else { return Ok(vec![]) };
    let lines = receipts(agent, epoch)?;
    Ok((0..run.lines.len()).filter(|&i| lines.get(i).is_some_and(|r| r.passed && !r.claimed)).filter_map(|i| PaidLine::of(&run, i)).collect())
}

/// Checks lines a node handed this one to claim for it, before they are kept: one stream (a payer's agent, an epoch)
/// whose window is still open, each line passed, inside its voucher by its proof, within its voucher's total, and
/// signed by the voucher's agent under this deployment's Settlement, an agent the payer authorized. What only a claim
/// can tell (the deposit, the cap, a line already spent) is left to the claim, which tries each line before it pays
/// gas for it.
pub async fn check_stream(chain: &Chain, lines: &[PaidLine]) -> Result<(), String> {
    let d = chain.deployed()?;
    let Some(first) = lines.first() else { return Err("no lines".into()) };
    if lines.iter().any(|o| (o.payer, o.agent, o.epoch) != (first.payer, first.agent, first.epoch)) {
        return Err("a hand-over is one stream: one payer's agent, one epoch".into());
    }
    for o in lines {
        let (v, l) = (o.voucher(), o.line());
        let sig = alloy::primitives::Signature::try_from(o.signature.as_ref()).map_err(|e| format!("the voucher's signature doesn't read: {e}"))?;
        if sig.recover_address_from_prehash(&voucher_digest(&d, &v)).ok() != Some(v.agent) {
            return Err("the voucher isn't signed by its agent".into());
        }
        if !l.passed {
            return Err("only a passed line pays".into());
        }
        if l.amount > v.cumulative {
            return Err("the line pays more than its voucher's total".into());
        }
        if !proves(v.receiptsRoot, line_leaf(&l), &o.proof) {
            return Err("the line isn't in the voucher".into());
        }
    }
    let now = current_epoch(chain).await?;
    if first.epoch > now || first.epoch.saturating_add(1) < now {
        return Err("the voucher's epoch can't be claimed now".into());
    }
    check_agent(chain, first.payer, first.agent).await
}

/// How long into the last epoch of a line's window its payer waits for the payees to claim before claiming what they
/// left itself: half of it, which leaves the other half before the window closes.
const BACKSTOP_WAIT: u64 = EPOCH / 2;

/// Whether a payer's line of `epoch` is the payer's to claim at chain time `at`: once its window's last epoch is
/// `BACKSTOP_WAIT` old. Before then the line is its payees' to claim (R3.22).
pub(crate) fn backstop_due(epoch: u64, at: u64) -> bool {
    at >= epoch.saturating_add(1).saturating_mul(EPOCH).saturating_add(BACKSTOP_WAIT)
}

/// How long past a line's backstop its server waits before it takes the payer's claim as overdue (R3.22): an eighth of
/// an epoch, room for a claim pass and its block.
pub const BACKSTOP_GRACE: u64 = EPOCH / 8;

/// The lines this node served that `payer` signed and that are still owed (unclaimed, as far as this node has seen).
pub fn owed_of(payer: Address) -> Vec<PaidLine> {
    store::read_json::<Vec<PaidLine>>(&owed_path(), &unbrowse_files::OWED).into_iter().filter(|o| o.payer == payer).collect()
}

/// Whether `payer`'s backstop claim is overdue (R3.22, spec §76.2 item 9): a line it signed for a body this node served
/// is unclaimed on the chain past its backstop and the grace after it. A payee that claims its own lines (it has gas)
/// never sees one; a server with no gas relies on the payer's backstop, and stops serving a payer that skips it.
pub async fn backstop_overdue(chain: &Chain, payer: Address) -> Result<Option<String>, String> {
    let owed = owed_of(payer);
    if owed.is_empty() {
        return Ok(None);
    }
    let at = chain_time(chain).await?;
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let s = LeanSettlement::new(d.settlement, &p);
    // Passed lines only: a failed one within the cap is never claimable, and one past it is the payee's to charge.
    for o in owed.iter().filter(|o| o.passed && backstop_due(o.epoch, at.saturating_sub(BACKSTOP_GRACE))) {
        if !s.spentLine(spent_key(&o.voucher(), line_leaf(&o.line()))).call().await.map_err(|e| e.to_string())? {
            return Ok(Some(format!("its line {} of epoch {} is unclaimed past its backstop", o.index, o.epoch)));
        }
    }
    Ok(None)
}

fn owed_path() -> PathBuf {
    dir().join("owed.json")
}

/// The line a payer's agent signed, by what names it: one line of one running voucher.
pub fn owed_key(o: &PaidLine) -> (Address, Address, u64, U256) {
    (o.payer, o.agent, o.epoch, o.index)
}

/// Keeps a line to claim, once. A line not kept yet is kept only if `admit` says so.
pub fn owe(line: PaidLine, admit: impl FnOnce() -> bool) -> Result<(), String> {
    let _one = ledger();
    let mut all: Vec<PaidLine> = store::read_json_strict(&owed_path(), &unbrowse_files::OWED)?;
    if all.iter().any(|o| owed_key(o) == owed_key(&line)) {
        return Ok(());
    }
    if !admit() {
        return Err("no call this node served is waiting for that line".into());
    }
    all.push(line);
    store::write_json(&owed_path(), &unbrowse_files::OWED, &all)
}

/// Lets go of owed lines that were claimed or can't be any more, leaving every other line, kept since or not.
fn forget_owed(gone: &[(Address, Address, u64, U256)]) -> Result<(), String> {
    let _one = ledger();
    let mut all: Vec<PaidLine> = store::read_json_strict(&owed_path(), &unbrowse_files::OWED)?;
    all.retain(|o| !gone.contains(&owed_key(o)));
    store::write_json(&owed_path(), &unbrowse_files::OWED, &all)
}

/// Claims the lines other nodes' agents signed for calls this node served, in one batch. Each is tried first: a
/// line already spent (its payer claimed it) or outside its claim window is dropped. One whose voucher is no longer
/// enough (later lines were claimed under a newer voucher) is kept until its window closes, since the payer's own
/// claim with the newer voucher pays it. Lines that pass alone but not together (between them they pass their
/// voucher or the payer's deposit) are claimed one by one, so none holds up the others.
///
/// Each payee claims its own lines (R3.22): this is the serving node's claim of what it served, sent as soon as the
/// lines are worth its gas (`claim_due`). A line on an entry no claim has credited yet carries the signed listing this
/// node holds for it (`Claim::showing`, `Listings.showAndClaim`). The payer's own claim is the backstop, once the
/// window is half over (`backstop_due`). Batches are sized to the node's gas as the payer's are.
pub async fn claim_owed(chain: &Chain, keys: &(dyn KeyStore + Sync), when: ClaimWhen) -> Result<Option<String>, String> {
    let _claiming = CLAIMING.lock().await;
    let all: Vec<PaidLine> = store::read_json_strict(&owed_path(), &unbrowse_files::OWED)?;
    if all.is_empty() {
        return Ok(None);
    }
    let d = chain.deployed()?;
    if let ClaimWhen::Worth(share) = when {
        // The lines this node served are its own to claim (R3.22), as soon as they are worth their gas, or whatever they
        // pay once their window is closing.
        let read = ProviderBuilder::new().connect_http(url());
        let now: u64 = LeanSettlement::new(d.settlement, &read).epoch().call().await.map_err(|e| e.to_string())?;
        let price = read.get_gas_price().await.map_err(|e| e.to_string())?;
        let lines: Vec<_> = all.iter().map(PaidLine::line).collect();
        let pays: f64 = all.iter().map(|o| d.usdc_f(o.amount)).sum();
        if !claim_due(all.len(), earners(&lines), pays, price, share, all.iter().any(|o| o.epoch < now)) {
            return Ok(None);
        }
    }
    let paid = claim_paid(chain, keys, all, "claiming served calls", true).await?;
    forget_owed(&paid.gone.iter().copied().chain(paid.claimed.iter().map(owed_key)).collect::<Vec<_>>())?;
    if let (None, Some(e)) = (&paid.tx, paid.failed) {
        return Err(e);
    }
    if let Some(tx) = &paid.tx {
        let total: f64 = paid.claimed.iter().map(|o| d.usdc_f(o.amount)).sum();
        store::log_activity(&Activity {
            at: store::now(),
            who: "Node".into(),
            site: "Settlement".into(),
            what: format!("Claimed {} served call{}", paid.claimed.len(), if paid.claimed.len() == 1 { "" } else { "s" }),
            kind: "claim".into(),
            result: "done".into(),
            ms: None,
            unb: Some(total),
            tx: Some(tx.clone()),
            note: Some(format!("Paid from the callers' deposits in USDC: {}", SPLIT.said())),
        });
    }
    Ok(paid.tx)
}

/// The chain's time now: the latest block's timestamp, which the contract's epochs are counted in.
pub async fn chain_time(chain: &Chain) -> Result<u64, String> {
    chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    Ok(p.get_block_by_number(alloy::eips::BlockNumberOrTag::Latest).await.map_err(|e| e.to_string())?.map(|b| b.header.timestamp).unwrap_or(0))
}

/// Claims lines this node holds as a watchtower for other nodes' payers (`watchtower`), one claim pass at a time with
/// the node's own.
pub async fn claim_for_others(chain: &Chain, keys: &(dyn KeyStore + Sync), lines: Vec<PaidLine>) -> Result<Paid, String> {
    let _claiming = CLAIMING.lock().await;
    claim_paid(chain, keys, lines, "claiming for a payer whose node is away", false).await
}

/// What a claim of lines someone else's agent signed came to.
pub struct Paid {
    /// The last transaction sent, if any was.
    pub tx: Option<String>,
    /// The lines it paid.
    pub claimed: Vec<PaidLine>,
    /// The lines no claim can pay any more: already spent (their payer, or someone else, claimed them), or outside
    /// their window.
    pub gone: Vec<(Address, Address, u64, U256)>,
    /// The first failure, if one stopped a batch.
    pub failed: Option<String>,
}

/// Claims lines another node's agents signed, sent from this node's own key: anyone may submit a line, and it pays
/// whom it names. Each is tried first: one already spent or outside its claim window is gone. One whose voucher is no
/// longer enough (later lines were claimed under a newer voucher) is left as it is: the payer's own claim with the
/// newer voucher pays it. Lines that pass alone but not together (between them they pass their voucher or the payer's
/// deposit) are claimed one by one, so none holds up the others. Batches are sized to the node's gas as the payer's
/// are. Called with `CLAIMING` held.
async fn claim_paid(chain: &Chain, keys: &(dyn KeyStore + Sync), all: Vec<PaidLine>, what: &'static str, served: bool) -> Result<Paid, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let s = LeanSettlement::new(d.settlement, &p);
    let now: u64 = s.epoch().call().await.map_err(|e| e.to_string())?;
    let (mut todo, mut gone) = (Vec::new(), Vec::new());
    // Failed lines each payer may still be charged for, read the first time one of its failed lines comes up: a failed
    // line within the payer's free-failure cap is never sent (R4.20).
    let mut charge: std::collections::BTreeMap<Address, U256> = std::collections::BTreeMap::new();
    for o in all {
        let (v, l) = (o.voucher(), o.line());
        let key = spent_key(&v, line_leaf(&l));
        if now > o.epoch.saturating_add(1) || o.epoch > now {
            // A served line whose window closed unclaimed: its payer skipped its backstop (R3.22), and this server stops
            // serving it (spec §76.2 item 9).
            if served && now > o.epoch.saturating_add(1) && l.passed && !s.spentLine(key).call().await.map_err(|e| e.to_string())? {
                crate::network::refuse(o.payer, "its backstop claim never came: a line it signed went unclaimed past its window", now);
            }
            gone.push(owed_key(&o));
            continue;
        }
        if !l.passed {
            let left = match charge.get(&o.payer) {
                Some(n) => *n,
                None => chargeable_failures(&p, d.settlement, &v).await?,
            };
            if left.is_zero() {
                charge.insert(o.payer, left);
                continue;
            }
            charge.insert(o.payer, left - U256::from(1u64));
        }
        if s.spentLine(key).call().await.map_err(|e| e.to_string())? {
            // Let go of once the claim that spent it is final; until then it is kept, and not sent again.
            if s.spentLine(key).block(crate::rpc::SETTLED).call().await.map_err(|e| e.to_string())? {
                gone.push(owed_key(&o));
            }
            continue;
        }
        if Claim::one(&v, &o.signature, &l, &o.proof).showing(chain, &p, &d).await?.takes(&p, &d).await {
            todo.push(o);
        }
    }
    let (mut tx, mut claimed, mut failed) = (None, Vec::new(), None);
    let batch_of = |part: &[PaidLine]| {
        let mut c = Claim::default();
        for o in part {
            c.push(&o.voucher(), &o.signature, &o.line(), &o.proof);
        }
        c.showing(chain, &p, &d)
    };
    let mut rest = &todo[..];
    while !rest.is_empty() {
        let ahead: Vec<_> = rest.iter().map(PaidLine::line).collect();
        let mut size = match claim_size(&p, me, &d, &ahead).await {
            Ok(n) => n,
            Err(e) => {
                failed = Some(e);
                break;
            }
        };
        while size > 1 && batch_of(&rest[..size]).await?.fits(&p, &d, me).await.is_err() {
            size /= 2;
        }
        let (part, after) = rest.split_at(size);
        rest = after;
        let batch = batch_of(part).await?;
        if batch.takes(&p, &d).await {
            let sent = batch.send(&p, &d, what).await;
            match sent {
                Ok(t) => {
                    tx = Some(t);
                    claimed.extend(part.iter().cloned());
                }
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        } else {
            for o in part {
                let one = Claim::one(&o.voucher(), &o.signature, &o.line(), &o.proof).showing(chain, &p, &d).await?;
                if let Ok(t) = one.send(&p, &d, what).await {
                    tx = Some(t);
                    claimed.push(o.clone());
                }
            }
        }
    }
    Ok(Paid { tx, claimed, gone, failed })
}

/// Withdraws every earning that has vested (§33: earnings vest before they can be drawn), paying it out in USDC.
/// Earnings still vesting stay in the contract, where a fraud proof can still claw them back.
/// Withdraws vested earnings, and with `to` (the owner's linked wallet) sends them on there in the same write: earnings
/// never wait at the node's address (`rpc::batch`: one transaction where the chain can make one).
pub async fn withdraw_vested_to(chain: &Chain, keys: &(dyn KeyStore + Sync), to: Option<Address>) -> Result<Option<String>, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = as_signer(owner_signer(keys)?).await?;
    let s = LeanSettlement::new(d.settlement, &p);
    let vested = s.vestedOf(me).call().await.map_err(|e| e.to_string())?;
    if vested.is_zero() {
        return Ok(None);
    }
    let tx = paid_out(&p, &d, Bytes::from(alloy::sol_types::SolCall::abi_encode(&LeanSettlement::withdrawVestedCall {})), vested, to, "withdrawing vested earnings").await?;
    store::log_activity(&Activity {
        at: store::now(),
        who: "Node".into(),
        site: "Settlement".into(),
        what: if to.is_some() { "Withdrew vested earnings to your wallet".into() } else { "Withdrew vested earnings".into() },
        kind: "claim".into(),
        result: "done".into(),
        ms: None,
        unb: Some(d.usdc_f(vested)),
        tx: Some(tx.clone()),
        note: Some(match to {
            Some(w) => format!("Paid in USDC from earnings that cleared the §33 vesting window, to {w:#x}"),
            None => "Paid in USDC from earnings that cleared the §33 vesting window".into(),
        }),
    });
    Ok(Some(tx))
}

/// Settlement's payout `call` to the node's address, and with `to`, `amount` of it sent on to `to` in the same batch.
async fn paid_out(
    p: &(impl Provider + WalletProvider<Wallet = crate::rpc::NodeWallet> + Clone),
    d: &Deployment,
    call: Bytes,
    amount: U256,
    to: Option<Address>,
    what: &str,
) -> Result<String, String> {
    use alloy::sol_types::SolCall;
    let mut calls = vec![(d.settlement, call)];
    if let Some(to) = to.filter(|_| !amount.is_zero()) {
        calls.push((d.usdc, Bytes::from(USDC::transferCall { to, value: amount }.abi_encode())));
    }
    let receipts = crate::rpc::batch(p, calls, what).await?;
    if receipts.iter().any(|r| !r.status()) {
        return Err(format!("{what} was reverted"));
    }
    Ok(tx_hash(receipts.last().ok_or_else(|| format!("{what} sent nothing"))?))
}

/// What a payer's lines can still be drawn on for: its deposit less any withdrawal it has asked for.
pub async fn spendable(chain: &Chain, payer: Address) -> Result<U256, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    LeanSettlement::new(d.settlement, &p).spendable(payer).call().await.map_err(|e| e.to_string())
}

/// The same, in whole USDC.
pub async fn spendable_usdc(chain: &Chain, payer: Address) -> Result<f64, String> {
    let d = chain.deployed()?;
    spendable(chain, payer).await.map(|u| d.usdc_f(u))
}

#[derive(Serialize)]
pub struct BoardRow {
    pub contributor: String,
    pub entries: u64,
    pub lines: u64,
    pub earned: f64,
    pub sites: u64,
}

/// The leaderboard, from the chain's own logs: who listed entries and what their claimed lines paid them.
pub async fn board(chain: &Chain) -> Result<Vec<BoardRow>, String> {
    use alloy::sol_types::SolEvent;
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let s = LeanSettlement::new(d.settlement, &p);
    let mut rows: std::collections::HashMap<Address, (u64, u64, f64, std::collections::HashSet<String>)> = Default::default();
    let head = p.get_block_number().await.map_err(|e| e.to_string())?;
    for (id, contributor, _) in credited(&p, &d, d.block, Some(head)).await? {
        let e = s.entry(id).call().await.map_err(|e| e.to_string())?;
        if e.contributor != contributor {
            continue;
        }
        let r = rows.entry(contributor).or_default();
        r.0 += 1;
        r.3.insert(format!("{:#x}", e.domainHash));
    }
    let claimed = settlement_logs(&p, &d, LeanSettlement::Claimed::SIGNATURE_HASH, d.block, Some(head)).await?;
    for l in claimed {
        if let Ok(ev) = LeanSettlement::Claimed::decode_log(&l.inner) {
            let e = s.entry(ev.entryId).call().await.map_err(|e| e.to_string())?;
            let r = rows.entry(e.contributor).or_default();
            r.1 += 1;
            // The contributor's share; the serving share goes to whichever node served each line.
            r.2 += d.usdc_f(ev.amount) * SPLIT.contributor_share();
        }
    }
    let mut out: Vec<BoardRow> = rows
        .into_iter()
        .map(|(a, (entries, lines, earned, sites))| BoardRow { contributor: format!("{a:#x}"), entries, lines, earned, sites: sites.len() as u64 })
        .collect();
    out.sort_by(|a, b| b.lines.cmp(&a.lines).then(b.earned.total_cmp(&a.earned)));
    Ok(out)
}

// ---- network route discovery (Phase 3) ----

/// The owner's on-chain address.
pub fn owner_address(keys: &(dyn KeyStore + Sync)) -> Result<Address, String> {
    Ok(owner_signer(keys)?.address())
}

/// An entry on the chain with its event-time metadata and current state.
pub struct ListedEntry {
    pub entry_id: FixedBytes<32>,
    pub contributor: Address,
    pub domain: String,
    pub description: String,
    pub fee: f64,
    pub live: bool,
}

/// The entries `Listings` credited from `from` to `to`, each with the contributor its latest credit named, in the
/// order credited (`Credited`). The chain learns of a listing only at its first claim (R2.18), so this is every entry
/// some claim has shown, never every listing: listings no claim has shown yet are found between nodes (R2.15).
async fn credited(p: &impl Provider, d: &Deployment, from: u64, to: Option<u64>) -> Result<Vec<(FixedBytes<32>, Address, (u64, u64))>, String> {
    use alloy::sol_types::SolEvent;
    let at = listings_of(p, d).await?;
    let filter = alloy::rpc::types::Filter::new().address(at).event_signature(ListingsDigest::Credited::SIGNATURE_HASH);
    let mut out: Vec<(FixedBytes<32>, Address, (u64, u64))> = Vec::new();
    for l in logs(p, filter, from, to).await? {
        let Ok(ev) = ListingsDigest::Credited::decode_log(&l.inner) else { continue };
        out.retain(|(e, _, _)| *e != ev.entryId);
        out.push((ev.entryId, ev.contributor, (l.block_number.unwrap_or(from), l.log_index.unwrap_or(0))));
    }
    Ok(out)
}

/// Every entry a claim has credited on the chain, with its current state, and its site and description from the
/// signed listing this node holds for it (its own, or one it read from a peer): the chain keeps no description and
/// only a hash of the site. No listing event is read: a listing writes nothing to the chain (R2.15), so the index is
/// the credits and the listings nodes spread, not `listEntry`, which this deployment has none of.
pub async fn listed_entries(chain: &Chain) -> Result<Vec<ListedEntry>, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let s = LeanSettlement::new(d.settlement, &p);
    let mut out = Vec::new();
    for (id, _, _) in credited(&p, &d, d.block, None).await? {
        let e = s.entry(id).call().await.map_err(|e| e.to_string())?;
        if e.contributor == Address::ZERO {
            continue;
        }
        let Some(l) = crate::listing::held_listing(chain, id) else { continue };
        if l.listing.site.is_empty() {
            continue; // a skill: no route to search for
        }
        let listed = l.listing.terms.price.units().unwrap_or_default();
        out.push(ListedEntry {
            entry_id: id,
            contributor: e.contributor,
            domain: l.listing.site.to_ascii_lowercase(),
            description: l.listing.terms.description.clone(),
            fee: d.usdc_f(e.fee.max(listed)),
            live: e.live,
        });
    }
    Ok(out)
}

/// Reads an entry by its raw hash (for network calls where the caller knows the entry id, not the route id).
pub async fn entry_by_hash(chain: &Chain, id: FixedBytes<32>) -> Result<Option<(Address, EntryView)>, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let e = LeanSettlement::new(d.settlement, &p).entry(id).call().await.map_err(|e| e.to_string())?;
    Ok((e.contributor != Address::ZERO).then(|| (e.contributor, EntryView { live: e.live, fee: d.usdc_f(e.fee), domain_hash: e.domainHash })))
}

/// The EIP-712 domain the Settlement contract signs under: its name and version, this chain and its own address. A
/// signature made under it holds on no other chain and for no other deployment.
pub fn domain(d: &Deployment) -> alloy::sol_types::Eip712Domain {
    alloy::sol_types::eip712_domain! {
        name: "Unbrowse Settlement",
        version: "1",
        chain_id: d.chain_id,
        verifying_contract: d.settlement,
    }
}

/// Checks that `agent` is authorized by `payer` on the chain, hasn't been revoked and hasn't expired: as the contract
/// judges a voucher of this epoch, a key whose expiry falls at or before the epoch's start has expired.
pub async fn check_agent(chain: &Chain, payer: Address, agent: Address) -> Result<(), String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let s = LeanSettlement::new(d.settlement, &p);
    let a = s.agentOf(payer, agent).call().await.map_err(|e| format!("checking agent: {e}"))?;
    if a.capPerEpoch == U256::ZERO {
        return Err("the agent isn't authorized by the payer".into());
    }
    if a.revoked {
        return Err("the agent has been revoked".into());
    }
    if a.expiry != 0 {
        let (epoch, length) = (s.epoch().call().await.map_err(|e| e.to_string())?, s.epochLength().call().await.map_err(|e| e.to_string())?);
        if a.expiry <= epoch.saturating_mul(length) {
            return Err("the agent's key has expired".into());
        }
    }
    Ok(())
}

// ---- reputation: what the chain shows about entries and their uses (spec §5) ----

/// The chain's record for `rank::reputation`, kept between reads: each read takes only the blocks finalized since the
/// last one, so a pick never rereads the whole chain.
#[derive(Default)]
struct UseRecord {
    /// The Settlement it was read from: another deployment starts over.
    settlement: Address,
    /// The last block read.
    to: u64,
    epoch_length: u64,
    platform: Address,
    /// Each entry's latest listing: contributor, domain, description, (block, log index).
    listed: std::collections::HashMap<FixedBytes<32>, (Address, String, String, (u64, u64))>,
    /// Each entry's delistings, and each wallet's leavings, by block.
    delisted: std::collections::HashMap<FixedBytes<32>, Vec<u64>>,
    left: std::collections::HashMap<Address, Vec<u64>>,
    fees: std::collections::HashMap<Address, U256>,
    uses: Vec<crate::rank::reputation::Use>,
    keys: std::collections::BTreeSet<(Address, Address)>,
    sent: std::collections::BTreeSet<(Address, Address)>,
    /// Each wallet whose USDC sends have been read, and up to which block.
    sends_read: std::collections::HashMap<Address, u64>,
    stamps: std::collections::HashMap<u64, u64>,
}

static RECORD: tokio::sync::Mutex<Option<UseRecord>> = tokio::sync::Mutex::const_new(None);

/// The block every node reading this chain agrees on: its finalized block, or its head on a chain whose RPC names
/// none (a block there is final as it is made).
async fn agreed_block(p: &impl Provider) -> Result<u64, String> {
    match p.get_block_by_number(alloy::eips::BlockNumberOrTag::Finalized).await {
        Ok(Some(b)) => Ok(b.header.number),
        _ => p.get_block_number().await.map_err(|e| e.to_string()),
    }
}

/// The epoch block `n` was made in, as Settlement counts epochs: its timestamp over the epoch's length.
async fn epoch_of_block(p: &impl Provider, r: &mut UseRecord, n: u64, stamp: Option<u64>) -> Result<u64, String> {
    let t = match stamp.or_else(|| r.stamps.get(&n).copied()) {
        Some(t) => t,
        None => p.get_block_by_number(n.into()).await.map_err(|e| e.to_string())?.ok_or_else(|| format!("block {n} isn't on the chain"))?.header.timestamp,
    };
    r.stamps.insert(n, t);
    Ok(t / r.epoch_length.max(1))
}

/// What the chain shows for reputation, up to the block every node agrees on: entries as listed, delisted and left;
/// each claimed line, every one paid from its payer's deposit; each agent key a wallet authorised; and
/// USDC sent between wallets Settlement knows (payers and contributors), the edges an audit can link payers by (R6.13).
/// Failure reports and canary sets have no place on the chain yet, so none are read.
pub async fn reputation_history(d: &Deployment) -> Result<crate::rank::reputation::History, String> {
    use alloy::sol_types::SolEvent;
    use crate::rank::reputation::{History, Link, Listed, Use};
    let p = ProviderBuilder::new().connect_http(url());
    let s = LeanSettlement::new(d.settlement, &p);
    // The record is taken out while it is read into and put back only once the read is whole: a read that fails
    // halfway leaves none, and the next one starts over rather than count a line twice.
    let mut held = RECORD.lock().await;
    let mut kept = match held.take() {
        Some(r) if r.settlement == d.settlement => r,
        _ => {
            let epoch_length = s.epochLength().call().await.map_err(|e| e.to_string())?;
            let platform = s.platform().call().await.map_err(|e| e.to_string())?;
            UseRecord { settlement: d.settlement, to: d.block.saturating_sub(1), epoch_length, platform, ..UseRecord::default() }
        }
    };
    let r = &mut kept;
    let to = agreed_block(&p).await?;
    if to > r.to {
        let from = r.to + 1;
        // An entry is listed on the chain when a claim first shows its signed listing (`Listings.Credited`); its site
        // and description come from the listing this node holds for it, when it holds one.
        for (id, contributor, at) in credited(&p, d, from, Some(to)).await? {
            let (site, what) = crate::listing::held_listing_at(d, id).map(|l| (l.listing.site, l.listing.terms.description)).unwrap_or_default();
            r.listed.insert(id, (contributor, site, what, at));
        }
        let wanted = vec![
            LeanSettlement::EntryDelisted::SIGNATURE_HASH,
            LeanSettlement::Left::SIGNATURE_HASH,
            LeanSettlement::FeeSet::SIGNATURE_HASH,
            LeanSettlement::Claimed::SIGNATURE_HASH,
            LeanSettlement::AgentAuthorized::SIGNATURE_HASH,
        ];
        let mut found = logs(&p, alloy::rpc::types::Filter::new().address(d.settlement).event_signature(wanted), from, Some(to)).await?;
        found.sort_by_key(|l| (l.block_number, l.log_index));
        for l in found {
            let block = l.block_number.unwrap_or(from);
            if let Ok(ev) = LeanSettlement::EntryDelisted::decode_log(&l.inner) {
                r.delisted.entry(ev.entryId).or_default().push(block);
            } else if let Ok(ev) = LeanSettlement::Left::decode_log(&l.inner) {
                r.left.entry(ev.identity).or_default().push(block);
            } else if let Ok(ev) = LeanSettlement::FeeSet::decode_log(&l.inner) {
                r.fees.insert(ev.contributor, ev.fee);
            } else if let Ok(ev) = LeanSettlement::Claimed::decode_log(&l.inner) {
                let epoch = epoch_of_block(&p, r, block, l.block_timestamp).await?;
                r.uses.push(Use { entry: ev.entryId, payer: ev.payer, agent: ev.agent, amount: d.usdc_f(ev.amount), epoch });
            } else if let Ok(ev) = LeanSettlement::AgentAuthorized::decode_log(&l.inner) {
                r.keys.insert((ev.payer, ev.agent));
            }
        }
        // USDC sent between the wallets Settlement knows. A wallet seen for the first time has its sends read from
        // Settlement's first block; the rest only over the new blocks.
        let known: std::collections::BTreeSet<Address> =
            r.uses.iter().map(|u| u.payer).chain(r.listed.values().map(|e| e.0)).filter(|a| *a != d.settlement && *a != d.pool).collect();
        let mut fresh: Vec<Address> = Vec::new();
        let mut again: Vec<Address> = Vec::new();
        for a in &known {
            match r.sends_read.get(a) {
                None => fresh.push(*a),
                Some(_) => again.push(*a),
            }
        }
        let transfer = USDC::Transfer::SIGNATURE_HASH;
        for (who, start) in [(fresh, d.block), (again, from)] {
            for chunk in who.chunks(64) {
                let senders: Vec<FixedBytes<32>> = chunk.iter().map(|a| a.into_word()).collect();
                let filter = alloy::rpc::types::Filter::new().address(d.usdc).event_signature(transfer).topic1(senders);
                for l in logs(&p, filter, start, Some(to)).await? {
                    if let Ok(ev) = USDC::Transfer::decode_log(&l.inner) {
                        if known.contains(&ev.to) && ev.from != ev.to {
                            r.sent.insert((ev.from, ev.to));
                        }
                    }
                }
                for a in chunk {
                    r.sends_read.insert(*a, to);
                }
            }
        }
        r.to = to;
    }

    let mut h = History { canary_operator: Some(r.platform), ..History::default() };
    let mut ids: Vec<_> = r.listed.keys().copied().collect();
    ids.sort();
    for id in ids {
        let (contributor, domain, description, at) = r.listed[&id].clone();
        // It stopped being live at its first delisting or leaving after this listing.
        let ended = r.delisted.get(&id).into_iter().flatten().chain(r.left.get(&contributor).into_iter().flatten()).copied().filter(|b| *b >= at.0).min();
        let listed_epoch = epoch_of_block(&p, r, at.0, None).await?;
        let ended_epoch = match ended {
            Some(b) => Some(epoch_of_block(&p, r, b, None).await?),
            None => None,
        };
        h.entries.push(Listed {
            id,
            contributor,
            site: unbrowse_learn::identity::site_of(&domain),
            what: description,
            fee: d.usdc_f(r.fees.get(&contributor).copied().unwrap_or_default()),
            listed_at: at,
            listed_epoch,
            ended_epoch,
        });
    }
    h.uses = r.uses.clone();
    h.links = r.keys.iter().map(|&(wallet, agent)| Link::Key { wallet, agent }).chain(r.sent.iter().map(|&(from, to)| Link::Sent { from, to })).collect();
    *held = Some(kept);
    Ok(h)
}

/// Every route's standings now (`rank::reputation::standings`), from the chain's own record, with nobody verified as
/// a person: no proof of personhood is chosen yet (R1.34). It takes the deployment, not the chain, so a pick can leave
/// it reading in the background when it can't wait for it.
pub async fn standings(d: Deployment) -> Result<crate::rank::reputation::Standings, String> {
    let h = reputation_history(&d).await?;
    let p = ProviderBuilder::new().connect_http(url());
    let now = LeanSettlement::new(d.settlement, &p).epoch().call().await.map_err(|e| e.to_string())?;
    Ok(crate::rank::reputation::standings(&h, now, &crate::rank::reputation::NoProofYet))
}

/// Test only: a test USDC of `decimals` put at `at` on the Anvil at `rpc`, as a network whose own USDC sits at a fixed
/// address has it (Arc's, at `arc::Network::usdc`): the code of one deployed for it, and what its constructor stored.
/// Returns its owner, who mints it: the test stands in for the network's faucet.
#[cfg(test)]
pub(crate) async fn stand_in_usdc(rpc: &str, at: Address, decimals: u8) -> PrivateKeySigner {
    let owner = PrivateKeySigner::random();
    let p = ProviderBuilder::new().wallet(owner.clone()).connect_http(rpc.parse().unwrap());
    let _: serde_json::Value = p.raw_request("anvil_setBalance".into(), (owner.address(), gas_units(1.0))).await.unwrap();
    let made = USDC::deploy_builder(&p, decimals).send().await.unwrap().get_receipt().await.unwrap().contract_address.unwrap();
    let code = p.get_code_at(made).await.unwrap();
    let _: serde_json::Value = p.raw_request("anvil_setCode".into(), (at, code)).await.unwrap();
    // The ERC-20's name and symbol and the faucet's owner: every slot its constructor wrote is among the first few.
    for slot in 0..8u64 {
        let v = p.get_storage_at(made, U256::from(slot)).await.unwrap();
        if !v.is_zero() {
            let _: serde_json::Value = p.raw_request("anvil_setStorageAt".into(), (at, U256::from(slot), FixedBytes::<32>::from(v))).await.unwrap();
        }
    }
    owner
}

/// Test only: `amount` whole USDC minted to `to` by the owner of the stand-in USDC at `token`, in its own decimals.
#[cfg(test)]
pub(crate) async fn mint_stand_in(rpc: &str, owner: &PrivateKeySigner, token: Address, to: Address, amount: f64) {
    let p = ProviderBuilder::new().wallet(owner.clone()).connect_http(rpc.parse().unwrap());
    let t = USDC::new(token, &p);
    let units = usdc_units(amount, t.decimals().call().await.unwrap());
    assert!(t.faucet(to, units).send().await.unwrap().get_receipt().await.unwrap().status(), "minting the stand-in USDC");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `reputation_history` reads off a real Settlement: each claimed line, paid from its payer's deposit, as a
    /// use, each agent key a wallet authorised, USDC sent between wallets Settlement knows, and an entry's
    /// end when it is delisted; a second read takes only the new blocks and counts no line twice. `cargo test -p
    /// unbrowse-node-app the_chain_shows_each_use_key_and_send_reputation_reads -- --ignored`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn the_chain_shows_each_use_key_and_send_reputation_reads() {
        use crate::rank::reputation::Link;
        let _one = crate::testchain::one_at_a_time().await;
        crate::testchain::home("reputation-anvil");
        let _env = crate::testchain::Env::set(&[("UNBROWSE_DEVNET_PORT", crate::testchain::free_port().to_string()), ("UNBROWSE_DEVNET_FORK", "none".into())]);
        let chain = Chain::default();
        let d = chain.start().await.expect("chain").expect("the devnet's contracts");
        let wallet = || {
            let k = unbrowse_core::MemoryStore::default();
            unbrowse_core::load_or_create(&k).unwrap();
            k
        };
        let (contributor, honest, sybil) = (wallet(), wallet(), wallet());
        faucet(&chain, &contributor, 1_000.0).await.unwrap();
        set_fee(&chain, &contributor, 0.25, None).await.unwrap();
        list_entry(&chain, &contributor, "route-rep", "www.shop.example", "Search items").await.unwrap();
        let c_addr = owner_address(&contributor).unwrap();
        // The contributor funds one payer with its own USDC: an edge from it to that payer.
        let s_addr = owner_address(&sybil).unwrap();
        {
            let p = as_signer(owner_signer(&contributor).unwrap()).await.unwrap();
            async {
                let _ = crate::rpc::mined!(USDC::new(d.usdc, &p).transfer(s_addr, d.usdc_units(50.0)), "funding the payer");
                Ok::<(), String>(())
            }
            .await
            .unwrap();
        }
        faucet(&chain, &honest, 1_000.0).await.unwrap();
        for k in [&honest, &sybil] {
            deposit(&chain, k, 20.0).await.unwrap();
            authorize(&chain, k, 0, 100.0, 0).await.unwrap();
        }
        let epoch = current_epoch(&chain).await.unwrap();
        // One passed line of 0.25 on the entry, signed by the payer's agent and claimed by the payer.
        let pay = |keys: &unbrowse_core::MemoryStore, index: u64| {
            let payer = owner_signer(keys).unwrap();
            let agent = agent_signer(keys, 0).unwrap();
            let d = d.clone();
            async move {
                let line = LeanSettlement::Line { index: U256::from(index), entryId: test_entry("route-rep"), amount: d.fee_units(0.25), passed: true, holders: vec![] };
                let leaf = line_leaf(&line);
                let v = LeanSettlement::Voucher { payer: payer.address(), agent: agent.address(), epoch, cumulative: d.fee_units(0.25) * U256::from(index + 1), lines: index + 1, passedLines: index + 1, receiptsRoot: leaf };
                let sig = agent.sign_hash_sync(&voucher_digest(&d, &v)).unwrap();
                let p = as_signer(payer).await.unwrap();
                let s = LeanSettlement::new(d.settlement, &p);
                async {
                    let _ = crate::rpc::mined!(s.claimBatch(vec![v], vec![Bytes::from(sig.as_bytes().to_vec())], vec![line], vec![vec![]]), "claiming");
                    Ok::<(), String>(())
                }
                .await
                .unwrap();
            }
        };
        pay(&honest, 0).await;
        pay(&sybil, 0).await;

        let h = reputation_history(&d).await.unwrap();
        let h_addr = owner_address(&honest).unwrap();
        let payers: Vec<Address> = h.uses.iter().map(|u| u.payer).collect();
        assert_eq!(payers.len(), 2, "two lines paid from deposits: {payers:?}");
        assert!(payers.contains(&h_addr) && payers.contains(&s_addr));
        assert!(h.uses.iter().all(|u| u.entry == test_entry("route-rep") && (u.amount - 0.25).abs() < 1e-9 && u.epoch == epoch));
        assert!(h.uses.iter().any(|u| u.payer == h_addr && u.agent == agent_signer(&honest, 0).unwrap().address()));
        for k in [&honest, &sybil] {
            let key = Link::Key { wallet: owner_address(k).unwrap(), agent: agent_signer(k, 0).unwrap().address() };
            assert!(h.links.contains(&key), "{key:?}");
        }
        assert!(h.links.contains(&Link::Sent { from: c_addr, to: s_addr }), "the contributor's USDC reaching a payer: {:?}", h.links);
        assert!(!h.links.iter().any(|l| matches!(l, Link::Sent { to, .. } | Link::Sent { from: to, .. } if *to == d.settlement)), "Settlement itself is no wallet");
        assert_eq!(h.entries.len(), 1);
        let e = &h.entries[0];
        assert_eq!((e.contributor, e.site.as_str(), e.what.as_str(), e.fee, e.ended_epoch), (c_addr, "shop.example", "Search items", 0.25, None));
        assert_eq!(h.canary_operator, Some(LeanSettlement::new(d.settlement, &ProviderBuilder::new().connect_http(url())).platform().call().await.unwrap()));

        // The standings from it: the entry is its route's only one, unverified, with no default.
        let st = standings(d.clone()).await.unwrap();
        let s = st.of(test_entry("route-rep")).unwrap();
        assert!(s.unverified && !s.default && s.live);

        // Delisted, it ends; read again, no line is counted twice.
        delist_entry(&chain, &contributor, test_entry("route-rep"), "Search items").await.unwrap();
        let again = reputation_history(&d).await.unwrap();
        assert_eq!(again.uses.len(), 2);
        assert_eq!(again.entries[0].ended_epoch, Some(current_epoch(&chain).await.unwrap()));
    }

    /// On mainnet a deploy refuses to stand up its own UNB, pool or USDC, and takes UNB's pool only from the operator's
    /// machine; the shipped file names neither. Elsewhere nothing changes.
    #[test]
    fn a_mainnet_deploy_builds_only_on_the_existing_unb_and_pool() {
        let net = &arc::ARC_MAINNET;
        let shipped: NetworkFile = serde_json::from_str(net.file).unwrap();
        assert_eq!((shipped.existing.unb, shipped.existing.pool), (None, None), "the shipped file names neither");
        let arcs = Existing { usdc: Some(net.usdc), ..Default::default() };
        let e = mainnet_guard(net, &arcs, None, None).unwrap_err();
        assert!(e.contains("never deploys its own UNB or pool") && e.contains("UNBROWSE_ARC_MAINNET_POOL"), "{e}");
        let named = Existing { pool: Some(Address::repeat_byte(7)), ..arcs.clone() };
        assert!(mainnet_guard(net, &named, None, None).is_ok(), "the pool named on the operator's machine");
        assert!(mainnet_guard(net, &named, None, Some(PoolSeed { usdc: 1.0, unb: 1.0 })).unwrap_err().contains("never seeds a pool"));
        assert!(mainnet_guard(net, &Existing { usdc: None, ..named.clone() }, None, None).unwrap_err().contains("Arc's own"), "never a test USDC");
        assert!(mainnet_guard(&arc::ARC_TESTNET, &Existing::default(), None, None).is_ok(), "the testnet takes stand-ins");
    }

    /// UNB's v4 pool is named by all six of its variables or none; a partial set, or one that doesn't read, is refused
    /// with the variable's name. On mainnet the key alone is enough for the guard, with UNB named beside it, and never
    /// together with an `IUnbPool` or a seed.
    #[test]
    fn a_v4_pool_is_named_by_all_its_variables_or_none() {
        let net = &arc::ARC_MAINNET;
        let all: std::collections::HashMap<String, String> = [
            ("v4_manager", format!("{:#x}", Address::repeat_byte(0x11))),
            ("v4_hook", format!("{:#x}", Address::repeat_byte(0x22))),
            ("v4_fee", "0x800000".into()),
            ("v4_tick_spacing", "200".into()),
            ("v4_buy_fee_bps", "500".into()),
            ("v4_lp_fee", "0".into()),
        ]
        .into_iter()
        .map(|(w, v)| (existing_var(net, w), v))
        .collect();
        assert!(all.contains_key("UNBROWSE_ARC_MAINNET_V4_MANAGER") && all.contains_key("UNBROWSE_ARC_MAINNET_V4_BUY_FEE_BPS"));
        assert_eq!(v4_pool(net, |_| None).unwrap(), None, "none set: no v4 pool");
        let v = v4_pool(net, |k| all.get(k).cloned()).unwrap().expect("all set");
        assert_eq!(
            v,
            V4Pool { manager: Address::repeat_byte(0x11), hook: Address::repeat_byte(0x22), fee: 0x80_0000, tick_spacing: 200, buy_fee_bps: 500, lp_fee: 0 }
        );
        let without = |name: &str| v4_pool(net, |k| if k == name { None } else { all.get(k).cloned() }).unwrap_err();
        assert!(without("UNBROWSE_ARC_MAINNET_V4_HOOK").contains("set UNBROWSE_ARC_MAINNET_V4_HOOK too"));
        let with = |name: &str, v: &str| v4_pool(net, |k| if k == name { Some(v.to_string()) } else { all.get(k).cloned() });
        assert!(with("UNBROWSE_ARC_MAINNET_V4_MANAGER", "nope").unwrap_err().contains("isn't an address"));
        assert!(with("UNBROWSE_ARC_MAINNET_V4_TICK_SPACING", "0").unwrap_err().contains("at least 1"));
        assert!(with("UNBROWSE_ARC_MAINNET_V4_BUY_FEE_BPS", "10000").unwrap_err().contains("from 0 to 9999"), "a cut of everything");
        assert!(with("UNBROWSE_ARC_MAINNET_V4_LP_FEE", "-1").unwrap_err().contains("isn't a number"));

        // The key orders its currencies by address, whichever is UNB.
        let (lo, hi) = (Address::repeat_byte(0x05), Address::repeat_byte(0x36));
        for (usdc, unb) in [(hi, lo), (lo, hi)] {
            let k = v.key(usdc, unb);
            assert_eq!((k.currency0, k.currency1), (lo, hi));
        }

        let arcs = Existing { usdc: Some(net.usdc), unb: Some(lo), pool: None };
        assert!(mainnet_guard(net, &arcs, Some(&v), None).is_ok(), "the v4 key stands for the pool");
        assert_eq!(v4_guard(net, &arcs, &v, None).unwrap(), (net.usdc, lo));
        assert!(v4_guard(net, &Existing { unb: None, ..arcs.clone() }, &v, None).unwrap_err().contains("UNBROWSE_ARC_MAINNET_UNB"));
        assert!(v4_guard(net, &Existing { pool: Some(Address::repeat_byte(7)), ..arcs.clone() }, &v, None).unwrap_err().contains("Settlement swaps through one"));
        assert!(v4_guard(net, &arcs, &v, Some(PoolSeed { usdc: 1.0, unb: 1.0 })).unwrap_err().contains("seeds nothing"));
        let e = mainnet_guard(net, &Existing { unb: Some(lo), ..Existing { usdc: Some(net.usdc), ..Default::default() } }, None, None).unwrap_err();
        assert!(e.contains("UNBROWSE_ARC_MAINNET_V4_MANAGER"), "the refusal names the v4 way too: {e}");
    }

    #[test]
    fn nodes_spread_their_burn_batches_over_the_first_half_of_an_epoch() {
        let day = 86_400;
        let offsets: Vec<u64> = (1u8..=50).map(|i| burn_offset(Address::from([i; 20]), day)).collect();
        assert!(offsets.iter().all(|o| *o < day / 2), "every node may run it by midday");
        let mut distinct = offsets.clone();
        distinct.sort();
        distinct.dedup();
        assert!(distinct.len() > 40, "and different nodes wait different times");
        assert_eq!(burn_offset(Address::ZERO, 1), 0, "a one-second epoch never waits");
    }

    #[test]
    fn a_node_runs_on_its_devnet_unless_told_otherwise() {
        assert!(matches!(choose(None, "devnet", None), Ok(Mode::Devnet)));
        assert!(matches!(choose(None, "", None), Ok(Mode::Devnet)), "an empty setting is the default");
        assert_eq!(store::Settings::default().chain, DEVNET);
    }

    #[test]
    fn the_setting_names_a_live_network_and_the_environment_overrides_it() {
        let Ok(Mode::Live(l)) = choose(None, "arc-testnet", None) else { panic!("the setting names arc-testnet") };
        assert_eq!((l.net.chain_id, l.rpc.as_str()), (arc::ARC_TESTNET.chain_id, "https://rpc.testnet.arc.io/"), "its RPC from the table");
        assert!(matches!(choose(Some("devnet"), "arc-testnet", None), Ok(Mode::Devnet)), "UNBROWSE_CHAIN over the setting");
        let Ok(Mode::Live(l)) = choose(Some("arc-mainnet"), "devnet", None) else { panic!("UNBROWSE_CHAIN names arc-mainnet") };
        assert_eq!(l.net.chain_id, arc::ARC_MAINNET.chain_id);
        assert!(matches!(choose(Some(" "), "devnet", None), Ok(Mode::Devnet)), "an empty variable chooses nothing");
        let Ok(Mode::Live(l)) = choose(None, "arc-testnet", Some("http://127.0.0.1:9999")) else { panic!("arc-testnet") };
        assert_eq!(l.rpc.as_str(), "http://127.0.0.1:9999/", "UNBROWSE_RPC moves the RPC");
        assert!(matches!(choose(None, "devnet", Some("http://127.0.0.1:9999")), Ok(Mode::Devnet)), "and only a live network's");
        let e = choose(Some("another-chain"), "devnet", None).unwrap_err();
        assert!(e.contains("devnet, arc-mainnet, arc-testnet"), "{e}");
        assert!(choose(None, "arc-testnet", Some("not a url")).is_err());
    }

    #[test]
    fn a_networks_own_token_can_be_named_on_the_owners_machine_not_in_the_repo() {
        let net = &arc::ARC_MAINNET;
        let shipped = read_network_file(net, Path::new("/nonexistent/unbrowse/network.json"), net.file).unwrap();
        assert_eq!(existing_var(net, "unb"), "UNBROWSE_ARC_MAINNET_UNB");
        let token = Address::repeat_byte(7);
        let named = named_by_env(shipped.clone(), net, |k| (k == "UNBROWSE_ARC_MAINNET_UNB").then(|| format!("{token:#x}"))).unwrap();
        assert_eq!(named.existing.unb, Some(token), "the variable names the UNB");
        assert_eq!(named.existing.usdc, shipped.existing.usdc, "what it doesn't name stays as the file says");
        let unset = named_by_env(shipped.clone(), net, |_| None).unwrap();
        assert_eq!(unset.existing, shipped.existing, "with nothing set the file stands");
        let typo = named_by_env(shipped, net, |k| (k == "UNBROWSE_ARC_MAINNET_UNB").then(|| "0x12".to_string()));
        assert!(typo.unwrap_err().contains("UNBROWSE_ARC_MAINNET_UNB"), "a value that isn't an address is refused, never deployed past");
    }

    #[test]
    fn every_network_ships_a_file_for_its_own_chain() {
        for net in arc::NETWORKS {
            let f = read_network_file(net, Path::new("/nonexistent/unbrowse/network.json"), net.file).unwrap();
            assert_eq!((f.network.as_str(), f.chain_id), (net.name, net.chain_id));
            assert!(f.registry_from.is_some(), "{} names where its registrations start", net.name);
            // Each network names its own USDC, the one its gas is, so Settlement's fees are in it; no network has its
            // own UNB or pool yet, so `chain deploy` stands up the test UNB and a pool beside the USDC. An old file
            // without the place to name them reads as naming none.
            assert_eq!(f.existing, Existing { usdc: Some(net.usdc), ..Default::default() }, "{} names its own USDC", net.name);
            assert!(net.file.contains("\"existing\""), "{} shows where to name them", net.name);
        }
        let old: NetworkFile = serde_json::from_str(r#"{"network":"arc-testnet","chain_id":5042002,"deployment":null}"#).unwrap();
        assert_eq!(old.existing, Existing::default());
    }

    /// The owner's copy of a network's file is read over the build's; with neither naming a deployment the node runs
    /// without Settlement; a file that doesn't read or names another chain is refused, never read as empty.
    #[test]
    fn the_owners_network_file_is_read_over_the_built_in_one() {
        let scratch = store::scratch_home("network-file");
        let net = &arc::ARC_TESTNET;
        let home = home_network_file(net);
        let shipped = r#"{"about":"…","network":"arc-testnet","chain_id":5042002,"registry_from":7,"deployment":null}"#;
        let f = read_network_file(net, &home, shipped).unwrap();
        assert!(f.deployment.is_none(), "absent: no deployment recorded");
        assert_eq!(f.registry_from, Some(7));

        let d = Deployment { usdc: Address::repeat_byte(3), usdc_decimals: 6, unb: Address::repeat_byte(1), pool: Address::repeat_byte(4), settlement: Address::repeat_byte(2), dnssec: Address::repeat_byte(6), escrow_wait: ESCROW_WAIT, chain_id: net.chain_id, block: 9, code: code_hash() };
        let mine = NetworkFile { network: net.name.into(), chain_id: net.chain_id, registry_from: Some(7), deployment: Some(d.clone()), ..Default::default() };
        store::write_json(&home, &unbrowse_files::NETWORK, &mine).unwrap();
        let f = read_network_file(net, &home, shipped).unwrap();
        assert_eq!(f.deployment.map(|d| (d.settlement, d.block)), Some((d.settlement, 9)), "the owner's copy wins");

        std::fs::write(&home, r#"{"network":"arc-mainnet","chain_id":5042,"deployment":null}"#).unwrap();
        assert!(read_network_file(net, &home, shipped).unwrap_err().contains("not arc-testnet"));
        let elsewhere = NetworkFile { deployment: Some(Deployment { chain_id: 1, ..d }), ..mine };
        store::write_json(&home, &unbrowse_files::NETWORK, &elsewhere).unwrap();
        assert!(read_network_file(net, &home, shipped).unwrap_err().contains("chain 1"), "a deployment made on another chain");
        std::fs::write(&home, "{").unwrap();
        assert!(read_network_file(net, &home, shipped).unwrap_err().contains("doesn't read"));
        let _ = std::fs::remove_dir_all(scratch);
    }

    /// On a live network the registry is found by the chain's own ID, whether or not Settlement is there, and the
    /// devnet's clock is never moved.
    #[tokio::test]
    async fn a_live_chain_refuses_what_only_a_devnet_does() {
        let chain = Chain::default();
        *chain.live.lock().unwrap() = Some(Live { net: &arc::ARC_TESTNET, rpc: "http://127.0.0.1:9".parse().unwrap() });
        *chain.unavailable.lock().unwrap() = Some("Settlement isn't deployed on arc-testnet yet".into());
        assert_eq!(chain.chain_id().unwrap(), arc::ARC_TESTNET.chain_id);
        assert_eq!(crate::erc8004::registry_of(&chain).map(|n| n.name), Some("arc-testnet"), "no Settlement, still the registry");
        assert_eq!(chain.deployed().unwrap_err(), "Settlement isn't deployed on arc-testnet yet");
        assert!(advance_day(&chain).await.unwrap_err().contains("keeps real time"));
        *chain.deployment.lock().unwrap() = Some(Deployment { chain_id: arc::ARC_TESTNET.chain_id, ..Default::default() });
        assert!(advance_day(&chain).await.unwrap_err().contains("keeps real time"), "with Settlement too");
    }

    /// USDC an owner sends to the node's address lands in its wallet (a deposit credits whoever sends it); the node
    /// moves it into its deposit, up to the floor, once a call, on a live chain only. Here with a test USDC of the network's own making (18 decimals), whose balance is apart from the gas,
    /// so none of it is held back.
    /// `cargo test -p unbrowse-node-app top_up -- --ignored` (needs Anvil).
    #[tokio::test]
    #[ignore = "needs Anvil"]
    async fn usdc_the_owner_sends_the_wallet_becomes_the_deposit_up_to_the_floor() {
        let _one = crate::testchain::one_at_a_time().await;
        crate::testchain::home("top-up");
        let anvil = crate::testchain::Anvil::start(arc::ARC_TESTNET.chain_id).await;
        let _env = crate::testchain::Env::set(&[("UNBROWSE_CHAIN", "arc-testnet".into()), ("UNBROWSE_RPC", anvil.url())]);
        // A network file that names no USDC of its own: the deploy stands up a test one, and its gas is apart.
        let net = &arc::ARC_TESTNET;
        store::write_json(&home_network_file(net), &unbrowse_files::NETWORK, &NetworkFile { existing: Existing::default(), ..network_file(net).unwrap() }).unwrap();
        // Whoever runs the network deploys it; the faucet's key is theirs, and holds the test USDC's faucet.
        let operator = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&operator).unwrap();
        anvil.fund(owner_address(&operator).unwrap()).await;
        let Ok(Mode::Live(l)) = chosen() else { panic!("arc-testnet") };
        let (_, file) = deploy_shared(&l, &operator, None).await.expect("deployed");
        let d = file.deployment.unwrap();
        assert_eq!(d.usdc_decimals, 18);

        let node = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&node).unwrap();
        let me = owner_address(&node).unwrap();
        let chain = Chain::default();
        chain.start().await.expect("the node on its live chain");
        assert_eq!(top_up(&chain, &node, 0.5, 0.25).await.unwrap(), None, "nothing in the wallet, nothing to move");

        // The owner sends 0.25 of gas and 0.5 of Settlement's USDC to the node's address.
        let p = ProviderBuilder::new().connect_http(anvil.url().parse().unwrap());
        let _: serde_json::Value = p.raw_request("anvil_setBalance".into(), (me, gas_units(0.25))).await.unwrap();
        // The transfer, as a mint from the test USDC the operator's key owns: the node's wallet ends up holding it.
        async fn send_usdc(operator: &unbrowse_core::MemoryStore, d: &Deployment, to: Address, amount: f64) -> Result<(), String> {
            let p = as_signer(owner_signer(operator)?).await?;
            let _ = crate::rpc::mined!(USDC::new(d.usdc, &p).faucet(to, d.usdc_units(amount)), "the faucet's USDC");
            Ok(())
        }
        send_usdc(&operator, &d, me, 0.5).await.unwrap();
        let sent = p.get_transaction_count(me).await.unwrap();
        assert_eq!(top_up(&chain, &node, 0.5, 0.25).await.unwrap(), Some(0.5), "the wallet's USDC becomes the deposit");
        let s = LeanSettlement::new(d.settlement, &p);
        assert_eq!(s.account(me).call().await.unwrap().balance, d.usdc_units(0.5));
        // One transaction and no approval: Settlement pulled it under the key's EIP-3009 authorisation.
        assert_eq!(p.get_transaction_count(me).await.unwrap(), sent + 1, "the deposit is one transaction");
        assert_eq!(USDC::new(d.usdc, &p).allowance(me, d.settlement).call().await.unwrap(), U256::ZERO, "no approval was made");
        assert_eq!(USDC::new(d.usdc, &p).balanceOf(me).call().await.unwrap(), U256::ZERO);
        // At the floor, more USDC in the wallet stays the owner's.
        send_usdc(&operator, &d, me, 2.0).await.unwrap();
        assert_eq!(top_up(&chain, &node, 0.5, 0.25).await.unwrap(), None, "the deposit is at the floor");
        assert_eq!(top_up(&chain, &node, 1.0, 0.25).await.unwrap(), Some(0.5), "up to a higher floor, and no more");
        assert_eq!(USDC::new(d.usdc, &p).balanceOf(me).call().await.unwrap(), d.usdc_units(1.5));
        assert!(!gas_is_usdc(l.net, &d), "a test USDC of its own: its gas is apart, so no reserve is held back from it");
        let native = Deployment { usdc: l.net.usdc, ..d.clone() };
        assert!(gas_is_usdc(l.net, &native), "the network's own USDC is its gas");
        forget_live();
    }

    /// The node keeps its own deposit filled even while the owner's wallet grants every one of its keys: a key falls
    /// back to the node's own deposit whenever the wallet's can't cover a call (`owner_nodes::pays_from_wallet`).
    /// `cargo test -p unbrowse-node-app keeps_its_own_deposit -- --ignored` (needs Anvil).
    #[tokio::test]
    #[ignore = "needs Anvil"]
    async fn the_node_keeps_its_own_deposit_filled_while_a_wallet_grants_its_keys() {
        let _one = crate::testchain::one_at_a_time().await;
        crate::testchain::home("own-deposit");
        let anvil = crate::testchain::Anvil::start(arc::ARC_TESTNET.chain_id).await;
        let _env = crate::testchain::Env::set(&[("UNBROWSE_CHAIN", "arc-testnet".into()), ("UNBROWSE_RPC", anvil.url())]);
        let net = &arc::ARC_TESTNET;
        store::write_json(&home_network_file(net), &unbrowse_files::NETWORK, &NetworkFile { existing: Existing::default(), ..network_file(net).unwrap() }).unwrap();
        let operator = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&operator).unwrap();
        anvil.fund(owner_address(&operator).unwrap()).await;
        let Ok(Mode::Live(l)) = chosen() else { panic!("arc-testnet") };
        let (_, file) = deploy_shared(&l, &operator, None).await.expect("deployed");
        let d = file.deployment.unwrap();

        let n = crate::testchain::node("own-deposit");
        n.chain.start().await.expect("the node on its live chain");
        let me = owner_address(n.keys.as_ref()).unwrap();
        // Every key pays from the owner's wallet, as once its grant is taken.
        let a = crate::agents::ensure_first(n.keys.as_ref(), 0).unwrap().unwrap();
        crate::agents::set_payer(a.index, 0, Some(Address::repeat_byte(0xa1))).unwrap();
        anvil.fund(me).await;
        async fn send_usdc(operator: &unbrowse_core::MemoryStore, d: &Deployment, to: Address, amount: f64) -> Result<(), String> {
            let p = as_signer(owner_signer(operator)?).await?;
            let _ = crate::rpc::mined!(USDC::new(d.usdc, &p).faucet(to, d.usdc_units(amount)), "the faucet's USDC");
            Ok(())
        }
        send_usdc(&operator, &d, me, 1.0).await.unwrap();
        let p = ProviderBuilder::new().connect_http(anvil.url().parse().unwrap());
        assert!(crate::top_up(&n).await, "the node's own deposit is filled though the wallet grants every key");
        let s = LeanSettlement::new(d.settlement, &p);
        assert_eq!(s.account(me).call().await.unwrap().balance, d.usdc_units(store::DEPOSIT_FLOOR_USDC));
        forget_live();
    }

    /// On a copy of Arc mainnet, `chain deploy` with UNB and its v4 pool named on the operator's machine puts the
    /// adapter over UNB's real pool and builds Settlement on it, and a buy through the adapter pays its quote to the
    /// unit, through the pool's hook. Every address comes from the environment (`UNBROWSE_ARC_MAINNET_RPC`, `_UNB` and
    /// the `_V4_*` variables), never from the repo; the test says so and passes without them. Arc's USDC moves the
    /// native balance through a precompile Anvil lacks, so a 6-decimal stand-in takes its address, holding what the real
    /// one held for the manager. `cargo test -p unbrowse-node-app a_mainnet_deploy_builds -- --ignored`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs Anvil and Arc mainnet's RPC to fork"]
    async fn a_mainnet_deploy_builds_settlement_on_unbs_v4_pool() {
        let net = &arc::ARC_MAINNET;
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let (Some(rpc), Some(unb), Ok(Some(v4))) = (var("UNBROWSE_ARC_MAINNET_RPC"), var(&existing_var(net, "unb")), v4_pool(net, |k| var(k))) else {
            eprintln!("skipped: set UNBROWSE_ARC_MAINNET_RPC, {} and the {} variables", existing_var(net, "unb"), existing_var(net, "v4_*"));
            return;
        };
        let unb: Address = unb.parse().unwrap();
        let _one = crate::testchain::one_at_a_time().await;
        crate::testchain::home("v4-deploy");
        let anvil = crate::testchain::Anvil::fork(net.chain_id, &rpc).await;
        let p = ProviderBuilder::new().connect_http(anvil.url().parse().unwrap());
        let held = USDC::new(net.usdc, &p).balanceOf(v4.manager).call().await.unwrap();
        let usdc_owner = stand_in_usdc(&anvil.url(), net.usdc, 6).await;
        let minter = ProviderBuilder::new().wallet(usdc_owner.clone()).connect_http(anvil.url().parse().unwrap());
        assert!(USDC::new(net.usdc, &minter).faucet(v4.manager, held).send().await.unwrap().get_receipt().await.unwrap().status());
        let _env = crate::testchain::Env::set(&[("UNBROWSE_CHAIN", "arc-mainnet".into()), ("UNBROWSE_RPC", anvil.url())]);

        let operator = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&operator).unwrap();
        anvil.fund(owner_address(&operator).unwrap()).await;
        let Ok(Mode::Live(l)) = chosen() else { panic!("arc-mainnet") };
        let (_, file) = deploy_shared(&l, &operator, None).await.expect("deployed on UNB's v4 pool");
        let d = file.deployment.unwrap();
        assert_eq!((d.usdc, d.usdc_decimals, d.unb), (net.usdc, 6, unb), "Arc's USDC and the live UNB");
        let s = LeanSettlement::new(d.settlement, &p);
        assert_eq!(s.pool().call().await.unwrap(), d.pool, "Settlement swaps through the adapter");
        let a = V4UnbPool::new(d.pool, &p);
        assert_eq!((a.usdc().call().await.unwrap(), a.unb().call().await.unwrap(), a.manager().call().await.unwrap()), (net.usdc, unb, v4.manager));
        assert!(a.reserveUsdc().call().await.unwrap() > U256::ZERO, "the pool has depth at its price");
        assert_eq!(file.existing, network_file(net).unwrap().existing, "the file keeps only what the build ships: no UNB, no pool");

        // A buy of 1 USDC through the adapter, at its quote, from a payer of its own.
        let payer = PrivateKeySigner::random();
        anvil.fund(payer.address()).await;
        assert!(USDC::new(net.usdc, &minter).faucet(payer.address(), U256::from(1_000_000u64)).send().await.unwrap().get_receipt().await.unwrap().status());
        let pp = ProviderBuilder::new().wallet(payer.clone()).connect_http(anvil.url().parse().unwrap());
        let quote = a.quoteUnbOut(U256::from(1_000_000u64)).call().await.unwrap();
        assert!(quote > U256::ZERO);
        assert!(USDC::new(net.usdc, &pp).approve(d.pool, U256::from(1_000_000u64)).send().await.unwrap().get_receipt().await.unwrap().status());
        let bought = V4UnbPool::new(d.pool, &pp).swapUsdcForUnb(U256::from(1_000_000u64), quote, payer.address()).send().await.unwrap().get_receipt().await.unwrap();
        assert!(bought.status(), "the buy went through the hook");
        println!("the buy took {} gas", bought.gas_used);
        let got = UNB::new(unb, &p).balanceOf(payer.address()).call().await.unwrap();
        assert_eq!(got, quote, "the buy paid its quote to the unit");
        assert_eq!(USDC::new(net.usdc, &p).balanceOf(payer.address()).call().await.unwrap(), U256::ZERO, "and took exactly the USDC named");
        println!("1 USDC bought {got} UNB-units through the hook (adapter {:#x} on the fork)", d.pool);
        forget_live();
    }

    /// USDC an owner sends on the network's own USDC, 6 decimals at its fixed address: one native amount, here 0.75,
    /// is the node's gas and its deposit at once. The node moves 0.5 into the deposit and keeps 0.25 for gas. Anvil
    /// keeps the native balance apart from the stand-in token, so 0.75 of each is given, standing in for the one
    /// balance: the token side shows the split, and the native side that the deposit left the gas the reserve.
    /// `cargo test -p unbrowse-node-app top_up -- --ignored` (needs Anvil).
    #[tokio::test]
    #[ignore = "needs Anvil"]
    async fn a_top_up_on_the_networks_own_usdc_keeps_its_gas_and_deposits_the_rest() {
        let _one = crate::testchain::one_at_a_time().await;
        crate::testchain::home("top-up-native");
        let anvil = crate::testchain::Anvil::start(arc::ARC_TESTNET.chain_id).await;
        let _env = crate::testchain::Env::set(&[("UNBROWSE_CHAIN", "arc-testnet".into()), ("UNBROWSE_RPC", anvil.url())]);
        let net = &arc::ARC_TESTNET;
        let circle = stand_in_usdc(&anvil.url(), net.usdc, 6).await;
        let operator = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&operator).unwrap();
        anvil.fund(owner_address(&operator).unwrap()).await;
        mint_stand_in(&anvil.url(), &circle, net.usdc, owner_address(&operator).unwrap(), 1_000.0).await;
        let Ok(Mode::Live(l)) = chosen() else { panic!("arc-testnet") };
        let (_, file) = deploy_shared(&l, &operator, Some(PoolSeed { usdc: 1_000.0, unb: 1_000.0 })).await.expect("deployed");
        let d = file.deployment.unwrap();
        assert_eq!((d.usdc, d.usdc_decimals), (net.usdc, 6));
        assert!(gas_is_usdc(net, &d));

        let node = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&node).unwrap();
        let me = owner_address(&node).unwrap();
        let chain = Chain::default();
        chain.start().await.expect("the node on its live chain");

        // The owner sends 0.75 USDC, one native amount.
        let p = ProviderBuilder::new().connect_http(anvil.url().parse().unwrap());
        let _: serde_json::Value = p.raw_request("anvil_setBalance".into(), (me, gas_units(0.75))).await.unwrap();
        mint_stand_in(&anvil.url(), &circle, net.usdc, me, 0.75).await;
        assert_eq!(top_up(&chain, &node, 0.5, 0.25).await.unwrap(), Some(0.5), "0.5 deposited");
        let s = LeanSettlement::new(d.settlement, &p);
        assert_eq!(s.account(me).call().await.unwrap().balance, U256::from(500_000u64), "0.5 USDC, in 6 decimals");
        assert_eq!(USDC::new(d.usdc, &p).balanceOf(me).call().await.unwrap(), U256::from(250_000u64), "0.25 kept for gas");
        let gas = gas_f(p.get_balance(me).await.unwrap());
        assert!(gas > 0.74 && gas < 0.75, "the approve and the deposit paid their gas from it: {gas}");
        println!("after the top-up: deposit 0.5, wallet 0.25 USDC; the two writes took {} of gas", 0.75 - gas);
        // Nothing above the reserve is left to move, even toward a higher floor.
        assert_eq!(top_up(&chain, &node, 1.0, 0.25).await.unwrap(), None, "the reserve stays for gas");
        forget_live();
    }

    /// A new node on a network whose USDC is its gas starts at nothing: Money says how much starts it and where to add
    /// it. Once that lands at its address, the node registers its identity and deposits from it by itself, and Money
    /// shows the balance with nothing more needed. The answer is the `Money` the manifest names.
    /// `cargo test -p unbrowse-node-app an_empty_node_is_told -- --ignored` (needs Anvil).
    #[tokio::test]
    #[ignore = "needs Anvil"]
    async fn an_empty_node_is_told_what_starts_it_then_registers_deposits_and_shows_its_balance() {
        let _one = crate::testchain::one_at_a_time().await;
        crate::testchain::home("money-start");
        let anvil = crate::testchain::Anvil::start(arc::ARC_TESTNET.chain_id).await;
        anvil.with_registry().await;
        let _env = crate::testchain::Env::set(&[("UNBROWSE_CHAIN", "arc-testnet".into()), ("UNBROWSE_RPC", anvil.url())]);
        let net = &arc::ARC_TESTNET;
        // Registrations are read from this chain's first block: a fresh Anvil is nowhere near the real one's.
        store::write_json(&home_network_file(net), &unbrowse_files::NETWORK, &NetworkFile { registry_from: Some(0), ..network_file(net).unwrap() }).unwrap();
        let circle = stand_in_usdc(&anvil.url(), net.usdc, 6).await;
        let operator = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&operator).unwrap();
        anvil.fund(owner_address(&operator).unwrap()).await;
        mint_stand_in(&anvil.url(), &circle, net.usdc, owner_address(&operator).unwrap(), 1_000.0).await;
        let Ok(Mode::Live(l)) = chosen() else { panic!("arc-testnet") };
        let (_, file) = deploy_shared(&l, &operator, Some(PoolSeed { usdc: 1_000.0, unb: 1_000.0 })).await.expect("deployed");
        assert!(gas_is_usdc(net, &file.deployment.unwrap()));

        let n = crate::testchain::node("money-start");
        n.chain.start().await.expect("the node on its live chain");
        crate::agents::ensure_first(n.keys.as_ref(), 0).unwrap();
        let me = owner_address(n.keys.as_ref()).unwrap();
        let types = crate::apischema::types();
        let said = |m: &crate::money::Money| {
            let v = serde_json::to_value(m).unwrap();
            crate::apischema::check(&crate::apischema::r("Money"), &v, &types).unwrap_or_else(|e| panic!("money against its type: {e}"));
            v
        };

        // Empty: the registration, the deposit floor and the fees it keeps, in one figure.
        let empty = said(&crate::money::of(&n).await.unwrap());
        assert_eq!((empty["payments"].as_str(), empty["balance"].as_str()), (Some("open"), Some("0.00")));
        let need: f64 = empty["needed_to_start"].as_str().unwrap().parse().unwrap();
        let floor = store::load_settings().deposit_floor_usdc;
        assert!(need >= link_identity() + floor + store::GAS_RESERVE_USDC - 1e-9, "registration, deposit and fees: {need}");
        let url = empty["add_funds_url"].as_str().unwrap();
        assert!(url.contains(&format!("#node={me:#x}&chain={}&min={}&nonce=", net.chain_id, empty["needed_to_start"].as_str().unwrap())), "{url}");
        assert_eq!((empty["agents"][0]["daily_limit"].as_str(), empty["agents"][0]["spent_today"].as_str()), (Some("5.00"), Some("0.00")));

        // That much lands at its address (Anvil keeps the native gas apart from the stand-in token: both are given).
        let p = ProviderBuilder::new().connect_http(anvil.url().parse().unwrap());
        let _: serde_json::Value = p.raw_request("anvil_setBalance".into(), (me, gas_units(need))).await.unwrap();
        mint_stand_in(&anvil.url(), &circle, net.usdc, me, need).await;
        // The node registers its identity (as it joins the network once it can pay) and deposits, by itself.
        crate::erc8004::ensure(&n.chain, n.keys.as_ref(), "money-start").await.expect("registered from the top-up");
        assert!(crate::top_up(&n).await, "the top-up deposits");
        let started = said(&crate::money::of(&n).await.unwrap());
        assert_eq!(started["needed_to_start"].as_str(), Some("0.00"), "{started}");
        assert_eq!(started["balance"].as_str().map(|b| b.parse::<f64>().unwrap()), Some(need), "the whole top-up is the balance: {started}");
        assert_eq!(started["parts"]["deposit"].as_str(), Some("0.50"));
        assert!(started["available_to_spend"].as_str().unwrap().parse::<f64>().unwrap() >= floor - 1e-9);
        assert!(crate::erc8004::identity_of(&n.chain, me).await.unwrap().is_some(), "registered");
        forget_live();
    }

    fn link_identity() -> f64 {
        crate::link::IDENTITY_USDC
    }

    /// Arc testnet's gas price on 30 October 2026: its 20 gwei base fee floor and a 5 gwei tip.
    const ARC_PRICE: u128 = 25_000_000_000;

    #[test]
    fn a_line_too_small_to_pay_for_its_claim_waits() {
        // One 0.01 USDC line: its claim's gas is about what the line pays, far past a tenth of it.
        assert!(!claim_due(1, 2, 0.01, ARC_PRICE, CLAIM_GAS_SHARE, false));
        assert!(!claim_due(CLAIM_BATCH - 1, 2, 0.01 * (CLAIM_BATCH - 1) as f64, ARC_PRICE, CLAIM_GAS_SHARE, false), "nor a batch short of full");
        assert!(!claim_due(0, 0, 0.0, ARC_PRICE, CLAIM_GAS_SHARE, true), "and no lines are never a claim");
    }

    #[test]
    fn lines_go_once_they_pay_for_their_gas() {
        // Lines of 0.05 USDC: a claim of one costs more than a tenth of it; enough of them carry the call's part.
        let wait = |n: usize| !claim_due(n, 2, 0.05 * n as f64, ARC_PRICE, CLAIM_GAS_SHARE, false);
        assert!(wait(1));
        let first = (1..CLAIM_BATCH).find(|&n| !wait(n)).expect("some batch short of full pays for itself");
        assert!(first > 1 && (first..CLAIM_BATCH).all(|n| !wait(n)), "from {first} lines on, every claim goes");
        let gas = gas_f(U256::from(ARC_PRICE) * U256::from(CLAIM_GAS.of(first, 2)));
        assert!(gas <= CLAIM_GAS_SHARE * 0.05 * first as f64, "and its gas is within the share: {gas}");
        assert!(claim_due(1, 2, 1.0, ARC_PRICE, CLAIM_GAS_SHARE, false), "a dear line goes alone");
        assert!(!claim_due(10, 20, 0.5, ARC_PRICE, CLAIM_GAS_SHARE, false), "a line goes later when it pays many wallets: each costs the claim gas");
        assert!(!claim_due(1, 2, 1.0, ARC_PRICE * 100, CLAIM_GAS_SHARE, false), "unless gas is dear too: the price is the chain's");
    }

    #[test]
    fn a_closed_stream_goes_however_little_it_pays() {
        // Its epoch is over, so no more lines join it and waiting can't make it cheaper: it goes before its window.
        assert!(claim_due(1, 2, 0.0001, ARC_PRICE * 100, CLAIM_GAS_SHARE, true));
        assert!(claim_due(1, 2, 0.0001, ARC_PRICE, 0.0, true), "whatever share the owner set");
    }

    #[test]
    fn a_full_batch_goes_whatever_it_pays() {
        assert!(claim_due(CLAIM_BATCH, 2, 0.0001, ARC_PRICE, CLAIM_GAS_SHARE, false));
        assert!(claim_due(CLAIM_BATCH * 3, 2, 0.0001, ARC_PRICE, 0.0, false));
    }

    #[test]
    fn a_short_balance_sends_a_smaller_batch() {
        let two = |_: usize| 2;
        let pays_for = |lines: usize| U256::from(ARC_PRICE) * U256::from(2u64) * U256::from(CLAIM_GAS.of(lines, 2));
        assert_eq!(claim_fits(pays_for(CLAIM_BATCH) * U256::from(5u64), ARC_PRICE, two), CLAIM_BATCH, "never past a full batch");
        assert_eq!(claim_fits(pays_for(7), ARC_PRICE, two), 7);
        assert_eq!(claim_fits(pays_for(7) - U256::from(1u64), ARC_PRICE, two), 6);
        assert_eq!(claim_fits(pays_for(1), ARC_PRICE, two), 1, "down to one line");
        assert_eq!(claim_fits(pays_for(1) - U256::from(1u64), ARC_PRICE, two), 0, "and none it can't pay for");
        assert_eq!(claim_fits(claim_reserve(ARC_PRICE), ARC_PRICE, two), CLAIM_BATCH, "the gas a deposit keeps pays a full batch");
        assert!(claim_fits(pays_for(7), ARC_PRICE, |n| 2 * n) < 7, "fewer when each line pays wallets of its own");
    }

    #[test]
    fn a_batch_counts_each_wallet_it_pays_once() {
        let (a, b) = (FixedBytes::repeat_byte(1), FixedBytes::repeat_byte(2));
        let line = |entry, holders: Vec<Address>| LeanSettlement::Line { index: U256::ZERO, entryId: entry, amount: U256::ZERO, passed: true, holders };
        let server = Address::repeat_byte(9);
        assert_eq!(earners(&[line(a, vec![]), line(a, vec![])]), 1, "the payer's own lines pay their contributor");
        assert_eq!(earners(&[line(a, vec![server]), line(a, vec![server]), line(b, vec![server])]), 3);
    }

    /// Each payee claims its own lines (R3.22): the payer's claim waits for them through half the last epoch of the
    /// window, and then claims what they left, with half an epoch still to go.
    #[test]
    fn a_payers_claim_waits_for_its_payees_through_half_its_last_epoch() {
        let e = 20_000;
        let window_ends = (e + 1 + 1) * EPOCH;
        assert!(!backstop_due(e, e * EPOCH + 1), "not in its own epoch, when its payees claim");
        assert!(!backstop_due(e, (e + 1) * EPOCH), "nor as it closes");
        assert!(backstop_due(e, (e + 1) * EPOCH + BACKSTOP_WAIT), "half way through the last epoch of its window");
        assert!(window_ends - ((e + 1) * EPOCH + BACKSTOP_WAIT) >= EPOCH / 2, "with half an epoch left to claim it");
    }

    #[test]
    fn a_claim_gas_share_is_a_number_zero_or_more() {
        assert_eq!(store::check_claim_gas_share(0.25), Ok(0.25));
        assert_eq!(store::check_claim_gas_share(0.0), Ok(0.0));
        assert!(store::check_claim_gas_share(-0.1).is_err() && store::check_claim_gas_share(f64::NAN).is_err());
        let hand_edited = store::Settings { claim_gas_share: f64::INFINITY, ..Default::default() };
        assert_eq!(hand_edited.claim_gas_share(), CLAIM_GAS_SHARE, "one the node can't read is the default");
        let old: store::Settings = serde_json::from_str(r#"{"map_while_browsing":true,"hold_routes":false,"signed_in_calls":true,"paused":false,"api_port":7788,"storage_gb":4.0,"excluded":[]}"#).unwrap();
        assert_eq!(old.claim_gas_share, CLAIM_GAS_SHARE, "a settings file from before it reads the default");
    }

    #[test]
    fn a_signer_without_gas_is_told_where_to_get_it() {
        let who = Address::repeat_byte(0xab);
        let m = needs_gas(&arc::ARC_TESTNET, who, U256::ZERO, gas_units(0.05));
        assert!(m.contains(&format!("{who:#x}")) && m.contains("arc-testnet USDC") && m.contains("https://faucet.circle.com"), "{m}");
        assert!(m.contains("about 0.05"), "{m}");
        let m = needs_gas(&arc::ARC_MAINNET, who, U256::ZERO, gas_units(0.05));
        assert!(m.contains(&format!("send USDC (its gas) to {who:#x} on arc-mainnet")) && !m.contains("faucet"), "{m}");
    }

    async fn answering(p: &impl Provider) {
        for _ in 0..100 {
            if p.get_chain_id().await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("Anvil didn't start");
    }

    /// The live path end to end, with a local Anvil standing in for Arc testnet (its chain ID, nothing forked, no
    /// network): a node starts with no Settlement recorded and runs without it; an owner with no gas is told where to
    /// get it and nothing is sent; the owner deploys on the network's own USDC, which writes the owner's network file;
    /// a restarted node reads it, pays its own gas, and settles in that USDC's 6 decimals; and an RPC that is another
    /// chain is refused.
    ///
    /// Arc's USDC is its gas: the ERC-20 at `arc::Network::usdc` reads and moves the native balance, in 6 decimals
    /// where the native level has 18. Anvil has no such token, so a 6-decimal test USDC is put at that address
    /// (`stand_in_usdc`) and the native balance stays its own. The test stands in for the one balance by giving the
    /// owner as much of each, and by checking each side in its own decimals: the token's amounts in 6, the gas in 18.
    /// What it can't show: that a deposit or a claim lowers the gas (on Arc it does, here only the token moves), and
    /// that gas spent lowers the token balance; the deposit's gas reserve is checked against the native balance alone.
    /// `cargo test -p unbrowse-node-app a_live_network -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs Anvil"]
    async fn a_live_network_runs_on_the_contracts_its_file_records() {
        let scratch = std::env::temp_dir().join(format!("unbrowse-live-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::env::set_var("UNBROWSE_HOME", &scratch);
        let (port, other_port) = ("8594", "8595");
        let net = &arc::ARC_TESTNET;
        let mut stand_in = Command::new(anvil_bin())
            .args(["--host", "127.0.0.1", "--port", port, "--silent", "--chain-id", &net.chain_id.to_string(), "--base-fee", &arc::BASE_FEE_FLOOR.to_string()])
            .args(["--slots-in-an-epoch", "0"])
            .spawn()
            .unwrap();
        let mut other_chain = Command::new(anvil_bin()).args(["--host", "127.0.0.1", "--port", other_port, "--silent"]).spawn().unwrap();
        let rpc = format!("http://127.0.0.1:{port}");
        let probe = ProviderBuilder::new().connect_http(rpc.parse().unwrap());
        answering(&probe).await;
        answering(&ProviderBuilder::new().connect_http(format!("http://127.0.0.1:{other_port}").parse().unwrap())).await;
        // The network's own USDC, at its fixed address, in its 6 decimals; the test is its faucet.
        assert_eq!(network_file(net).unwrap().existing.usdc, Some(net.usdc), "the built-in file names it");
        let circle = stand_in_usdc(&rpc, net.usdc, 6).await;
        std::env::set_var("UNBROWSE_CHAIN", net.name);
        std::env::set_var("UNBROWSE_RPC", &rpc);
        let keys = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&keys).unwrap();
        let owner = owner_address(&keys).unwrap();

        // No deployment recorded: the node starts, has no Anvil of its own, and says why Settlement can't be used.
        let chain = Chain::default();
        assert!(chain.start().await.expect("the node starts on arc-testnet").is_none());
        assert!(chain.anvil.lock().unwrap().is_none(), "no Anvil started");
        assert_eq!(url().as_str(), format!("{rpc}/"), "every provider uses the network's RPC");
        assert_eq!(chain.deployed().unwrap_err(), "Settlement isn't deployed on arc-testnet yet");
        assert_eq!(deposit(&chain, &keys, 1.0).await.unwrap_err(), "Settlement isn't deployed on arc-testnet yet");
        assert_eq!(crate::erc8004::registry_of(&chain).map(|n| n.name), Some(net.name));
        assert_eq!(chain.registry_from().unwrap(), network_file(net).unwrap().registry_from.unwrap());
        // A chain that only says it is Arc testnet has no registry there: nothing is registered or sent.
        let e = crate::erc8004::ensure(&chain, &keys, "a node").await.unwrap_err();
        assert!(e.contains("no ERC-8004 registry"), "{e}");

        // Gas is the owner's own: with none, the deployment is refused before anything is sent, and no cheat pays it.
        let Ok(Mode::Live(l)) = chosen() else { panic!("arc-testnet") };
        let seed = PoolSeed { usdc: 1_000.0, unb: 1_000.0 };
        let e = deploy_shared(&l, &keys, Some(seed)).await.unwrap_err();
        assert!(e.contains(&format!("{owner:#x}")) && e.contains("faucet"), "{e}");
        assert_eq!(probe.get_balance(owner).await.unwrap(), U256::ZERO);
        assert_eq!(probe.get_transaction_count(owner).await.unwrap(), 0);

        // With gas, a pool beside the network's own USDC is never seeded with an amount nobody set, nor with USDC the
        // owner doesn't hold: both are refused before anything is sent.
        let funded = gas_units(10_000.0);
        let _: serde_json::Value = probe.raw_request("anvil_setBalance".into(), (owner, funded)).await.unwrap();
        let e = deploy_shared(&l, &keys, None).await.unwrap_err();
        assert!(e.contains("say how much USDC and UNB"), "{e}");
        let e = deploy_shared(&l, &keys, Some(seed)).await.unwrap_err();
        assert!(e.contains("holds 0 USDC and the pool's seed is 1000"), "{e}");
        assert_eq!(probe.get_transaction_count(owner).await.unwrap(), 0, "nothing sent");

        // The owner gets USDC from the network's faucet, as much as it has gas, and deploys: Settlement on the
        // network's own USDC, the test UNB, and a pool seeded from the owner's USDC and minted UNB.
        mint_stand_in(&rpc, &circle, net.usdc, owner, 10_000.0).await;
        let (path, file) = deploy_shared(&l, &keys, Some(seed)).await.expect("the owner deploys");
        assert_eq!(path, scratch.join("networks").join("arc-testnet.json"));
        let d = file.deployment.clone().unwrap();
        assert_eq!((d.chain_id, file.chain_id, file.registry_from), (net.chain_id, net.chain_id, network_file(net).unwrap().registry_from));
        assert_eq!((d.usdc, d.usdc_decimals), (net.usdc, 6), "the network's own USDC, its decimals recorded");
        println!("deployed UNB {:#x} Settlement {:#x} in block {} for {} USDC of gas", d.unb, d.settlement, d.block, gas_f(funded - probe.get_balance(owner).await.unwrap()));
        assert_eq!(network_file(net).unwrap().deployment.map(|f| f.settlement), Some(d.settlement), "the owner's file is read over the built-in one");
        assert!(deploy_shared(&l, &keys, Some(seed)).await.unwrap_err().contains("already deployed"), "never a second Settlement");
        assert!(chain.deployed().is_err(), "a running node takes the deployment at its next start");
        let usdc = USDC::new(net.usdc, &probe);
        assert_eq!(usdc.balanceOf(owner).call().await.unwrap(), usdc_units(9_000.0, 6), "the seed came from the owner's USDC");

        // Restarted, the node reads it. Writes pay their own gas; the owner deployed UNB, so its faucet is theirs, and
        // the network's own USDC is never minted.
        drop(chain);
        let chain = Chain::default();
        assert_eq!(chain.start().await.unwrap().map(|d| (d.settlement, d.usdc_decimals)), Some((d.settlement, 6)));
        faucet(&chain, &keys, 300_000.0).await.unwrap();
        assert_eq!(usdc.balanceOf(owner).call().await.unwrap(), usdc_units(9_000.0, 6), "the faucet minted UNB alone");
        deposit(&chain, &keys, 1_000.0).await.unwrap();
        post_bond(&chain, &keys, BOND_OPEN as f64).await.unwrap();
        set_fee(&chain, &keys, 0.5, None).await.unwrap();
        // A listing is signed under the owner's ERC-8004 identity (spec §76.1), registered the first time: the stand-in
        // registry goes where Arc testnet's is, as on Arc, and the owner pays its gas.
        let registry: Bytes = include_str!("../tests/fixtures/erc8004/Erc8004StandIn.runtime.hex").trim().parse().unwrap();
        let _: serde_json::Value = probe.raw_request("anvil_setCode".into(), (net.identity, registry)).await.unwrap();
        list_entry(&chain, &keys, "route-a", "news.example", "Search news").await.unwrap();
        let w = wallet(&chain, &keys).await.unwrap();
        assert_eq!((w.chain_id, w.deposit, w.bond_filled, w.held), (net.chain_id, 1_000.0, BOND_OPEN as f64, 8_000.0));
        let s = LeanSettlement::new(d.settlement, &probe);
        assert_eq!(s.account(owner).call().await.unwrap().balance, U256::from(1_000_000_000u64), "a thousand USDC, in 6 decimals");
        assert_eq!(s.feeOf(owner).call().await.unwrap(), U256::from(500_000u64));
        assert_eq!(entry(&chain, "route-a").await.unwrap().unwrap().fee, 0.5);
        assert!(advance_day(&chain).await.unwrap_err().contains("keeps real time"));

        // A deposit never takes the gas the node keeps: the token here is the gas on Arc, so it is checked against
        // the gas the owner has left.
        let all_the_gas = gas_f(probe.get_balance(owner).await.unwrap());
        let e = deposit(&chain, &keys, all_the_gas).await.unwrap_err();
        assert!(e.contains("which is its gas too") && e.contains("it can deposit at most"), "{e}");

        // An agent key's cap, the receipt line it signs and the claim are all in the USDC's 6 decimals.
        authorize(&chain, &keys, 0, 10.0, 0).await.unwrap();
        assert_eq!(s.agentOf(owner, agent_signer(&keys, 0).unwrap().address()).call().await.unwrap().capPerEpoch, U256::from(10_000_000u64));
        let epoch = current_epoch(&chain).await.unwrap();
        add_receipt(0, epoch, "route-a", 0.5, true, 0.0, 10.0, 1_000.0).unwrap();
        claim(&chain, &keys, 0, epoch, ClaimWhen::Now).await.unwrap().expect("the line is claimed");
        let paid = s.claimedOf(owner, agent_signer(&keys, 0).unwrap().address(), epoch).call().await.unwrap();
        assert_eq!(paid, U256::from(500_000u64), "the fee's units, exactly");
        assert_eq!(wallet(&chain, &keys).await.unwrap().deposit, 999.5);

        // Gas for a claim of three lines, not of all ten waiting: the node sends batches no bigger than its gas pays
        // for, sized again from what is left after each, rather than one it can't pay for or none.
        let price = probe.get_gas_price().await.unwrap();
        let few = U256::from(price) * U256::from(2u64) * U256::from(CLAIM_GAS.of(3, 1));
        let _: serde_json::Value = probe.raw_request("anvil_setBalance".into(), (owner, few)).await.unwrap();
        for _ in 0..10 {
            add_receipt(0, epoch, "route-a", 0.5, true, 0.0, 10.0, 1_000.0).unwrap();
        }
        let open = || receipts(0, epoch).unwrap().iter().filter(|r| r.passed && !r.claimed).count();
        let sent = probe.get_transaction_count(owner).await.unwrap();
        claim(&chain, &keys, 0, epoch, ClaimWhen::Now).await.unwrap().expect("smaller batches are claimed");
        let (paid_lines, txs) = (10 - open(), (probe.get_transaction_count(owner).await.unwrap() - sent) as usize);
        assert!(paid_lines > 0, "the gas pays for some");
        assert!(txs >= paid_lines.div_ceil(3) && txs > 1, "no batch carried more than the gas paid for: {paid_lines} lines in {txs} claims");
        let paid = d.usdc_f(s.claimedOf(owner, agent_signer(&keys, 0).unwrap().address(), epoch).call().await.unwrap());
        assert!((paid - 0.5 * (1 + paid_lines) as f64).abs() < 1e-9, "what was claimed was paid: {paid}");
        // With gas for no line, the owner is told where to get it and nothing is sent.
        add_receipt(0, epoch, "route-a", 0.5, true, 0.0, 10.0, 1_000.0).unwrap();
        let left = open();
        let _: serde_json::Value = probe.raw_request("anvil_setBalance".into(), (owner, U256::from(price))).await.unwrap();
        let sent = probe.get_transaction_count(owner).await.unwrap();
        let e = claim(&chain, &keys, 0, epoch, ClaimWhen::Now).await.unwrap_err();
        assert!(e.contains("for gas") && e.contains("faucet"), "{e}");
        assert_eq!((open(), probe.get_transaction_count(owner).await.unwrap()), (left, sent), "nothing sent");
        let _: serde_json::Value = probe.raw_request("anvil_setBalance".into(), (owner, funded)).await.unwrap();
        claim(&chain, &keys, 0, epoch, ClaimWhen::Now).await.unwrap().expect("with gas, the rest");
        assert_eq!(open(), 0);
        assert_eq!(wallet(&chain, &keys).await.unwrap().deposit, 994.0, "every line paid, once");

        // Another owner: UNB's faucet isn't theirs, and with no gas a write is refused and nothing pays it.
        let other = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&other).unwrap();
        let them = owner_address(&other).unwrap();
        assert!(faucet(&chain, &other, 1.0).await.unwrap_err().contains("minted only by"));
        let e = deposit(&chain, &other, 1.0).await.unwrap_err();
        assert!(e.contains(&format!("{them:#x}")) && e.contains("arc-testnet USDC"), "{e}");
        assert_eq!(probe.get_balance(them).await.unwrap(), U256::ZERO, "no cheat paid its gas");

        // The deploy stood up a pool of the network's USDC and the test UNB, seeded as the owner said, and Settlement
        // swaps through it.
        assert_eq!(s.pool().call().await.unwrap(), d.pool);
        let pool = UnbPool::new(d.pool, &probe);
        assert_eq!((pool.usdc().call().await.unwrap(), pool.unb().call().await.unwrap()), (d.usdc, d.unb));
        assert_eq!(pool.reserveUsdc().call().await.unwrap(), usdc_units(1_000.0, 6), "seeded with 1,000 USDC; a claim never swaps to burn");
        assert_eq!(pool.reserveUnb().call().await.unwrap(), unb_units(1_000.0), "and 1,000 UNB");
        assert!(s.burnBuffer().call().await.unwrap() > U256::ZERO, "the claims' burn share waits in the buffer for burnBatch");

        // A network whose file names its pool builds Settlement on it: the tokens are the pool's, and nothing but
        // the leak verifier, the route stakes and Settlement are deployed. One that names a token the pool doesn't trade
        // is refused before anything is sent.
        let mut named = network_file(net).unwrap();
        named.deployment = None;
        named.existing = Existing { usdc: Some(d.unb), unb: None, pool: Some(d.pool) };
        store::write_json(&path, &unbrowse_files::NETWORK, &named).unwrap();
        let sent = probe.get_transaction_count(owner).await.unwrap();
        let e = deploy_shared(&l, &keys, None).await.unwrap_err();
        assert!(e.contains("its pool trades"), "{e}");
        assert_eq!(probe.get_transaction_count(owner).await.unwrap(), sent, "nothing sent");
        named.existing = Existing { pool: Some(d.pool), ..Default::default() };
        store::write_json(&path, &unbrowse_files::NETWORK, &named).unwrap();
        let (_, on_pool) = deploy_shared(&l, &keys, None).await.expect("Settlement on the named pool");
        let d2 = on_pool.deployment.unwrap();
        assert_eq!((d2.usdc, d2.usdc_decimals, d2.unb, d2.pool), (d.usdc, 6, d.unb, d.pool), "the pool's own pair");
        assert_ne!(d2.settlement, d.settlement);
        assert_eq!(probe.get_transaction_count(owner).await.unwrap(), sent + 3, "only the leak verifier, the route stakes and Settlement were deployed");
        assert_eq!(on_pool.existing, named.existing, "the file keeps what it named");

        // An RPC that answers as another chain is never taken for the network.
        std::env::set_var("UNBROWSE_RPC", format!("http://127.0.0.1:{other_port}"));
        let e = Chain::default().start().await.unwrap_err();
        assert!(e.contains("is chain 31337, not arc-testnet"), "{e}");

        for c in [&mut stand_in, &mut other_chain] {
            let _ = c.kill();
            let _ = c.wait();
        }
        std::env::remove_var("UNBROWSE_CHAIN");
        std::env::remove_var("UNBROWSE_RPC");
        set_live(None);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// A node on Arc testnet itself, read only: the RPC answers as Arc testnet, the registry is there, and the node
    /// starts whether or not the built-in file records Settlement yet. Nothing is signed or sent. Needs the network:
    /// `cargo test -p unbrowse-node-app a_node_starts_on_arc_testnet -- --ignored`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs the network"]
    async fn a_node_starts_on_arc_testnet() {
        let scratch = std::env::temp_dir().join(format!("unbrowse-arc-testnet-test-{}", std::process::id()));
        std::env::set_var("UNBROWSE_HOME", &scratch);
        std::env::set_var("UNBROWSE_CHAIN", "arc-testnet");
        std::env::remove_var("UNBROWSE_RPC");
        let chain = Chain::default();
        let d = chain.start().await.expect("Arc testnet answers as itself");
        match network_file(&arc::ARC_TESTNET).unwrap().deployment {
            Some(f) => assert_eq!(d.map(|d| d.settlement), Some(f.settlement)),
            None => assert_eq!(chain.deployed().unwrap_err(), "Settlement isn't deployed on arc-testnet yet"),
        }
        let net = crate::erc8004::registry_of(&chain).expect("the registry, by chain ID");
        let p = ProviderBuilder::new().connect_http(url());
        assert!(!p.get_code_at(net.identity).await.unwrap().is_empty(), "the real IdentityRegistry");
        assert!(chain.registry_from().unwrap() <= p.get_block_number().await.unwrap());
        std::env::remove_var("UNBROWSE_CHAIN");
        set_live(None);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn a_devnet_mark_is_named_by_its_secret_alone() {
        let (a, x) = mark_of(&[1; 32]);
        assert_eq!((a, x), mark_of(&[1; 32]));
        let (b, y) = mark_of(&[2; 32]);
        assert!(a != b && x != y);
        assert!(x > U256::ZERO);
    }

    #[test]
    fn a_single_leaf_is_its_own_root() {
        let a = keccak256(b"a");
        let (root, proofs) = merkle(&[a]);
        assert_eq!(root, a);
        assert!(proofs[0].is_empty());
    }

    #[test]
    fn proofs_verify_against_the_root() {
        let leaves: Vec<_> = (0..5u8).map(|i| keccak256([i])).collect();
        let (root, proofs) = merkle(&leaves);
        for (leaf, proof) in leaves.iter().zip(&proofs) {
            let mut h = *leaf;
            for p in proof {
                h = if h <= *p { keccak256([h.as_slice(), p.as_slice()].concat()) } else { keccak256([p.as_slice(), h.as_slice()].concat()) };
            }
            assert_eq!(h, root);
        }
    }

    #[test]
    fn a_log_read_longer_than_the_cap_pages() {
        assert_eq!(log_windows(5, 5), vec![(5, 5)]);
        assert_eq!(log_windows(0, 9_999), vec![(0, 9_999)]);
        assert_eq!(log_windows(0, 25_000), vec![(0, 9_999), (10_000, 19_999), (20_000, 25_000)]);
        assert!(log_windows(10, 9).is_empty(), "nothing to read before the start");
        for (a, b) in log_windows(123, 1_000_000) {
            assert!(b - a < LOG_WINDOW, "window {a}..={b} is wider than the RPC allows");
        }
        assert_eq!(log_windows(u64::MAX - 3, u64::MAX), vec![(u64::MAX - 3, u64::MAX)], "the last block ends the read");
    }

    /// Every agent's passed, unclaimed lines in epochs still claimable count against the deposit; failed, claimed
    /// and lapsed lines don't.
    #[test]
    fn a_line_is_never_signed_past_the_payers_deposit() {
        let folder = std::env::temp_dir().join(format!("unbrowse-covers-test-{}", std::process::id()));
        let line = |amount: f64, passed: bool, claimed: bool| Receipt {
            index: 0,
            route_id: "r".into(),
            amount,
            passed,
            claimed,
            at: 0,
            entry: None,
            holders: None,
        };
        store::write_json(&folder.join("0-9.json"), &unbrowse_files::RECEIPTS, &vec![line(4.0, true, false), line(0.0, false, false), line(50.0, true, true)]).unwrap();
        store::write_json(&folder.join("1-10.json"), &unbrowse_files::RECEIPTS, &vec![line(3.0, true, false)]).unwrap();
        store::write_json(&folder.join("1-8.json"), &unbrowse_files::RECEIPTS, &vec![line(100.0, true, false)]).unwrap(); // its window has closed
        let none = std::collections::BTreeMap::new();
        assert_eq!(unclaimed(&folder, 10), Ok(7.0));
        assert!(covered_by(&folder, 10, 3.0, 10.0, &none).is_ok());
        assert!(covered_by(&folder, 10, 3.5, 10.0, &none).is_err(), "7 already signed for, 3.5 more is past a deposit of 10");
        assert!(covered_by(&folder.join("none"), 10, 3.5, 3.5, &none).is_ok());
        // A call in flight holds its place against the deposit too, in any agent's stream still claimable.
        let places = std::collections::BTreeMap::from([((2, 10), 1.0), ((0, 3), 50.0)]);
        assert!(covered_by(&folder, 10, 2.5, 10.0, &places).is_err(), "7 signed and 1 held: 2.5 more is past 10");
        assert!(covered_by(&folder, 10, 2.0, 10.0, &places).is_ok(), "a place in a closed window holds nothing");
        // A receipt file that doesn't read is an error, never nothing signed.
        std::fs::write(folder.join("3-10.json"), "not json").unwrap();
        assert!(unclaimed(&folder, 10).is_err());
        assert!(covered_by(&folder, 10, 0.1, 1_000.0, &none).is_err());
        let _ = std::fs::remove_dir_all(&folder);
    }

    fn line(amount: f64, passed: bool, claimed: bool) -> Receipt {
        Receipt { index: 0, route_id: "r".into(), amount, passed, claimed, at: 0, entry: None, holders: Some(vec![]) }
    }

    /// A receipt file written while lines carried a trial-credit flag still reads, and makes the line it always made:
    /// every line it wrote was a paid one. So does a line a peer sends with the flag.
    #[test]
    fn a_receipt_or_line_that_names_credit_still_reads() {
        let old: Vec<Receipt> = serde_json::from_value(serde_json::json!([{ "index": 2, "route_id": "r", "amount": 0.01, "passed": true,
            "claimed": false, "at": 7, "holders": [], "credit": false }])).unwrap();
        assert_eq!((old[0].index, old[0].amount, old[0].passed), (2, 0.01, true));
        let l = line_of(&old[0], 6);
        assert_eq!((l.index, l.amount, l.holders.len()), (U256::from(2), U256::from(10_000u64), 0));
        let run = Running {
            voucher: LeanSettlement::Voucher { payer: Address::ZERO, agent: Address::ZERO, epoch: 1, cumulative: l.amount, lines: 1, passedLines: 1, receiptsRoot: line_leaf(&l) },
            sig: Bytes::new(),
            lines: vec![l],
            proofs: vec![vec![]],
        };
        let mut sent = serde_json::to_value(PaidLine::of(&run, 0).unwrap()).unwrap();
        sent.as_object_mut().unwrap().insert("credit".into(), serde_json::json!(false));
        let read: PaidLine = serde_json::from_value(sent).unwrap();
        assert_eq!(line_leaf(&read.line()), line_leaf(&line_of(&old[0], 6)));
    }

    /// The cap counts every passed line signed for the epoch, claimed or not, and every place a call in flight holds,
    /// so a call the key's cap can't cover is refused before it fetches a body or reaches the site. Here the claim loop
    /// has marked one line claimed while the contract's count read earlier still says 0: that line still counts.
    #[test]
    fn cap_is_checked_before_the_site_is_called() {
        let _home = store::scratch_home("cap-before-site");
        let (agent, epoch) = (901, 50_000);
        store::write_json(&receipts_path(agent, epoch), &unbrowse_files::RECEIPTS, &vec![line(0.4, true, true), line(0.4, true, false)]).unwrap();
        let refused = reserve(agent, epoch, 0.4, 0.0, 1.0, 100.0).expect_err("0.8 signed, 0.4 more passes a cap of 1");
        assert!(refused.contains("daily limit of $1.00"), "{refused}");
        let place = reserve(agent, epoch, 0.2, 0.0, 1.0, 100.0).expect("0.2 fits");
        assert!(reserve(agent, epoch, 0.1, 0.0, 1.0, 100.0).is_err(), "the place taken counts");
        // The contract paid more than this file shows (lines another device signed): that counts instead.
        assert!(reserve(agent + 1, epoch, 0.4, 0.7, 1.0, 100.0).is_err());
        drop(place);
        assert!(reserve(agent, epoch, 0.2, 0.0, 1.0, 100.0).is_ok(), "a call that ended without a line gave its place back");
    }

    /// Calls checked at once can't both take the last room under the cap: of ten calls of 0.3 against a cap of 1.0,
    /// three get a place and the others are refused, and the lines they write sum to no more than the cap.
    #[test]
    fn no_passed_line_past_the_cap() {
        let home = store::scratch_home("no-line-past-cap");
        let (agent, epoch) = (902, 60_000);
        let places: Vec<_> = (0..10)
            .map(|_| {
                let home = home.clone();
                std::thread::spawn(move || {
                    store::use_home(&home);
                    reserve(agent, epoch, 0.3, 0.0, 1.0, 100.0).ok().map(|p| p.network_line(test_entry("route-a"), None, true).unwrap())
                })
            })
            .collect();
        let written: Vec<Receipt> = places.into_iter().filter_map(|t| t.join().unwrap()).collect();
        assert_eq!(written.len(), 3);
        let lines = receipts(agent, epoch).unwrap();
        assert!((lines.iter().map(|r| r.amount).sum::<f64>() - 0.9).abs() < 1e-9);
        let mut indexes: Vec<u64> = lines.iter().map(|r| r.index).collect();
        indexes.sort();
        assert_eq!(indexes, [0, 1, 2], "indexes stay dense and unique");
        // A failed use writes its line at its fee: past the free-failure cap it is charged (R4.22), so it keeps its room.
        let failed = reserve(agent, epoch, 0.1, 0.0, 1.0, 100.0).unwrap().network_line(test_entry("route-a"), None, false).unwrap();
        assert!(!failed.passed && (failed.amount - 0.1).abs() < 1e-9);
        assert!(reserve(agent, epoch, 0.1, 0.0, 1.0, 100.0).is_err(), "1.0 signed, a failure included: nothing more fits");
    }

    /// A voucher counts every line and the passed ones (R3.13), and its total covers every line, failed ones too, so
    /// a failure past the free-failure cap can be charged (R4.22).
    #[test]
    fn a_voucher_counts_its_lines_and_covers_its_failures() {
        let l = |index: u64, amount: u64, passed: bool| LeanSettlement::Line { index: U256::from(index), entryId: test_entry("route-a"), amount: U256::from(amount), passed, holders: vec![] };
        let lines = [l(0, 10, true), l(1, 5, false), l(2, 7, true), l(3, 3, false)];
        let v = voucher_over(Address::repeat_byte(1), Address::repeat_byte(2), 9, &lines, FixedBytes::repeat_byte(3));
        assert_eq!((v.lines, v.passedLines), (4, 2));
        assert_eq!(v.cumulative, U256::from(25u64), "the total is every line's, failed ones included");
        let none = voucher_over(Address::ZERO, Address::ZERO, 9, &[], FixedBytes::ZERO);
        assert_eq!((none.lines, none.passedLines, none.cumulative), (0, 0, U256::ZERO));
    }

    /// The node signs the digest the contract checks: the EIP-712 hash of the voucher type with its counts, computed
    /// here by hand from the contract's type string.
    #[test]
    fn the_voucher_digest_is_the_contracts() {
        use alloy::sol_types::SolValue;
        let d = Deployment { settlement: Address::repeat_byte(9), chain_id: 5042, ..Default::default() };
        let v = LeanSettlement::Voucher {
            payer: Address::repeat_byte(1),
            agent: Address::repeat_byte(2),
            epoch: 20_717,
            cumulative: U256::from(22u64),
            lines: 3,
            passedLines: 2,
            receiptsRoot: FixedBytes::repeat_byte(4),
        };
        let typehash = keccak256(b"Voucher(address payer,address agent,uint64 epoch,uint256 cumulative,uint64 lines,uint64 passedLines,bytes32 receiptsRoot)");
        let strukt = keccak256((typehash, v.payer, v.agent, v.epoch, v.cumulative, v.lines, v.passedLines, v.receiptsRoot).abi_encode_params());
        let dom = keccak256(
            (
                keccak256(b"EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)"),
                keccak256(b"Unbrowse Settlement"),
                keccak256(b"1"),
                U256::from(d.chain_id),
                d.settlement,
            )
                .abi_encode_params(),
        );
        assert_eq!(voucher_digest(&d, &v), keccak256([&b"\x19\x01"[..], dom.as_slice(), strukt.as_slice()].concat()));
        let mut fewer = v.clone();
        fewer.passedLines = 3;
        assert_ne!(voucher_digest(&d, &fewer), voucher_digest(&d, &v), "the counts are signed");
    }

    /// A claim sends every passed line and only as many failed ones as the chain says are past the payer's cap,
    /// oldest first; the rest are free and never sent.
    #[test]
    fn a_claim_sends_only_the_failures_past_the_cap() {
        let r = |index: u64, passed: bool| Receipt { index, ..line(0.1, passed, false) };
        let all = [r(0, true), r(1, false), r(2, true), r(3, false), r(4, false)];
        let picked = |n: usize| chargeable(&all, n).iter().map(|r| r.index).collect::<Vec<_>>();
        assert_eq!(picked(0), [0, 2], "within the cap no failure goes");
        assert_eq!(picked(1), [0, 1, 2]);
        assert_eq!(picked(2), [0, 1, 2, 3]);
        assert_eq!(picked(9), [0, 1, 2, 3, 4]);
    }

    /// Every entry is a body's (`Listings.entryIdOf`), never a route's: two routes listing one body are one entry, and
    /// the key a route is staked on is another namespace.
    #[test]
    fn an_entry_is_its_bodys() {
        let id = content_entry_id("sha256:ab");
        assert_eq!(id, keccak256(b"unbrowse/content/sha256:ab"));
        assert_ne!(id, entry_id("sha256:ab"), "a route key is another namespace");
    }

    /// The escrow wait is a deploy-time choice: the network's file, else `UNBROWSE_ESCROW_WAIT`, else 14 epochs.
    #[test]
    fn the_escrow_wait_is_the_deploys_choice() {
        assert_eq!(escrow_wait(Some(3)).unwrap(), 3);
        if std::env::var_os("UNBROWSE_ESCROW_WAIT").is_none() {
            assert_eq!(escrow_wait(None).unwrap(), ESCROW_WAIT);
        }
    }

    /// A line is filed under the voucher epoch its place was taken in, the one its cap was read for, never under an
    /// epoch the call guessed after the fact (epoch 0 when the chain didn't answer).
    #[test]
    fn passed_lines_are_filed_under_their_real_epoch() {
        let _home = store::scratch_home("line-epoch");
        let (agent, epoch) = (903, 70_000);
        let place = reserve(agent, epoch, 0.5, 0.0, 10.0, 100.0).unwrap();
        place.network_line(test_entry("route-a"), None, true).unwrap();
        assert_eq!(receipts(agent, epoch).unwrap().len(), 1);
        assert!(!receipts_path(agent, 0).exists(), "nothing under epoch 0");
    }

    /// A receipt file that is there and doesn't read stops paid calls for that agent: no place is taken, no line is
    /// written, and the file is never written over with a shorter ledger.
    #[test]
    fn receipt_ledger_never_shrinks() {
        let _home = store::scratch_home("ledger-never-shrinks");
        let (agent, epoch) = (904, 80_000);
        let path = receipts_path(agent, epoch);
        store::write_json(&path, &unbrowse_files::RECEIPTS, &vec![line(1.0, true, false), line(1.0, true, false), line(1.0, true, false)]).unwrap();
        let kept = std::fs::read(&path).unwrap();
        let mut torn = kept.clone();
        torn.truncate(kept.len() / 2);
        std::fs::write(&path, &torn).unwrap();
        assert!(receipts(agent, epoch).is_err(), "a file that doesn't read is an error, not an empty ledger");
        assert!(reserve(agent, epoch, 1.0, 0.0, 10.0, 100.0).is_err());
        assert!(add_receipt(agent, epoch, "route-a", 1.0, true, 0.0, 10.0, 100.0).is_err());
        assert!(add_receipt(agent, epoch, "route-a", 1.0, false, 0.0, 10.0, 100.0).is_err(), "a failed line isn't written over it either");
        assert_eq!(std::fs::read(&path).unwrap(), torn, "nothing wrote over the file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&path, &kept).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();
            let unreadable = std::fs::read(&path).is_err();
            if unreadable {
                assert!(add_receipt(agent, epoch, "route-a", 1.0, true, 0.0, 10.0, 100.0).is_err(), "an unreadable file is an error too");
            }
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(receipts(agent, epoch).unwrap().len(), 3, "the three signed lines are all still there");
        }
    }

    /// Each token's sums come back as the units they went in as: USDC in its deployment's decimals (Arc's 6, a
    /// devnet's 18), UNB and the native gas in 18.
    #[test]
    fn amounts_carry_their_tokens_decimals() {
        let e = |d: u64| U256::from(10u64).pow(U256::from(d));
        for d in [6u8, 18] {
            assert_eq!(usdc_f(usdc_units(1234.567891, d), d), 1234.567891, "{d} decimals");
            assert_eq!(usdc_units(1.0, d), e(u64::from(d)));
            // Written as a decimal, never multiplied as a float: 0.29 is 0.29, not a unit under it.
            assert_eq!(usdc_units(0.29, d), U256::from(29u64) * e(u64::from(d) - 2));
            assert_eq!(usdc_units(0.0, d), U256::ZERO);
            assert_eq!((usdc_units(-1.0, d), usdc_units(f64::NAN, d)), (U256::ZERO, U256::ZERO), "nothing that isn't a sum");
        }
        assert_eq!(usdc_units(1.0, 6), U256::from(1_000_000u64));
        assert_eq!(usdc_f(U256::from(631_026_622u64), 6), 631.026622);
        assert_eq!((unb_units(1.0), gas_units(1.0)), (e(18), e(18)));
        assert_eq!(unb_f(e(18) * U256::from(250_000u64)), 250_000.0);
        assert_eq!(gas_f(U256::from(25u64) * e(9) * U256::from(2_000_000u64)), 0.05, "a write's reserve at 25 gwei");
        assert_eq!(whole(U256::from(7u64), 0), 7.0);
    }

    /// A sum finer than a USDC's smallest unit never rounds in the payer's favour past what the owner set: a fee
    /// rounds up, so its contributor is paid at least it, and a deposit or a key's cap rounds down, so no more is
    /// moved or allowed than the owner said. A fee read back from the chain turns into its own units again.
    #[test]
    fn a_sum_finer_than_a_unit_rounds_against_the_payer_never_past_the_setting() {
        assert_eq!(usdc_fee_units(0.0000015, 6), U256::from(2u64), "a fee rounds up");
        assert_eq!(usdc_units(0.0000015, 6), U256::from(1u64), "a cap or a deposit rounds down");
        assert_eq!(usdc_fee_units(0.0000001, 6), U256::from(1u64), "a fee above zero is never free");
        assert_eq!(usdc_fee_units(0.01, 6), U256::from(10_000u64), "a whole number of units stays as it is");
        for units in [1u64, 10_000, 123_456, 50_000_000, 1_000_000_000_007] {
            let u = U256::from(units);
            assert_eq!(usdc_fee_units(usdc_f(u, 6), 6), u, "{units}");
            assert_eq!(usdc_units(usdc_f(u, 6), 6), u, "{units}");
        }
    }

    /// A receipt file an 18-decimal devnet kept before decimals were recorded makes the same lines and voucher total
    /// it always did: its amounts were whole USDC as the chain said them, never finer than a millionth, and an 18-
    /// decimal deployment turns them into the units the node used to send.
    #[test]
    fn an_old_receipt_on_an_18_decimal_devnet_makes_the_same_lines() {
        let old_units = |x: f64| U256::from((x * 1e6).round() as u128) * U256::from(1_000_000_000_000u64);
        let old: Vec<Receipt> = serde_json::from_str(
            r#"[{"index":0,"route_id":"r","amount":0.5,"passed":true,"claimed":true,"at":1},
                {"index":1,"route_id":"r","amount":0.0,"passed":false,"claimed":false,"at":2},
                {"index":2,"route_id":"r","amount":0.29,"passed":true,"claimed":false,"at":3},
                {"index":3,"route_id":"r","amount":0.000123,"passed":true,"claimed":false,"at":4}]"#,
        )
        .unwrap();
        let old_deployment: Deployment = serde_json::from_str(
            r#"{"usdc":"0x0000000000000000000000000000000000000003","unb":"0x0000000000000000000000000000000000000001","settlement":"0x0000000000000000000000000000000000000002","chain_id":31337,"block":1}"#,
        )
        .unwrap();
        assert_eq!(old_deployment.usdc_decimals, 18, "a deployment that recorded none was an 18-decimal test USDC");
        for r in &old {
            assert_eq!(line_of(r, old_deployment.usdc_decimals).amount, old_units(r.amount), "line {}", r.index);
        }
        let total = old.iter().filter(|r| r.passed).fold(U256::ZERO, |t, r| t + line_of(r, 18).amount);
        assert_eq!(total, old_units(0.5 + 0.29 + 0.000123), "the voucher's total, as it was");
        // The same file on a 6-decimal deployment: the same fees, in its units.
        assert_eq!(line_of(&old[2], 6).amount, U256::from(290_000u64));
        assert_eq!(line_of(&old[3], 6).amount, U256::from(123u64));
    }

    /// A new devnet forks Arc testnet: the chain is Arc testnet's, the real ERC-8004 IdentityRegistry and USDC are at
    /// their real addresses, and the contracts are deployed by the devnet's own key, never one of Anvil's public
    /// accounts. Needs the network:
    /// `cargo test -p unbrowse-node-app a_new_devnet_forks_arc -- --ignored`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs the network"]
    async fn a_new_devnet_forks_arc_testnet() {
        let scratch = std::env::temp_dir().join(format!("unbrowse-fork-test-{}", std::process::id()));
        std::env::set_var("UNBROWSE_HOME", &scratch);
        std::env::set_var("UNBROWSE_DEVNET_PORT", "8597");
        let chain = Chain::default();
        let d = chain.start().await.expect("chain").expect("the devnet's contracts");
        let p = ProviderBuilder::new().connect_http(url());
        assert_eq!(d.chain_id, arc::ARC_TESTNET.chain_id);
        assert!(!p.get_code_at(arc::ARC_TESTNET.identity).await.unwrap().is_empty(), "the real IdentityRegistry");
        assert!(!p.get_code_at(arc::ARC_TESTNET.usdc).await.unwrap().is_empty(), "the real USDC");
        let me = deployer().unwrap().address();
        assert_ne!(me, "0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266".parse::<Address>().unwrap(), "not Anvil's account #0");
        assert!(!p.get_code_at(d.settlement).await.unwrap().is_empty(), "Settlement deployed on the fork");
        drop(chain);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// The whole money path on a real Anvil chain, in a scratch folder: faucet, deposit, pledge, list, authorise an
    /// agent, two paid fetches and a failed one, a claim that splits on chain, then a withdrawal across epochs.
    /// `cargo test -p unbrowse-node-app chain -- --ignored --nocapture`
    /// A chain the node didn't start, already on the devnet's port, is never taken for its devnet; its own devnet,
    /// left running, is. `UNBROWSE_DEVNET_FORK=none cargo test -p unbrowse-node-app devnet -- --ignored`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn a_chain_the_node_did_not_start_is_never_taken_for_its_devnet() {
        let scratch = std::env::temp_dir().join(format!("unbrowse-devnet-mark-test-{}", std::process::id()));
        std::env::set_var("UNBROWSE_HOME", &scratch);
        std::env::set_var("UNBROWSE_DEVNET_PORT", "8597");
        let mut other = Command::new(anvil_bin()).args(["--host", "127.0.0.1", "--port", "8597", "--silent"]).spawn().unwrap();
        let probe = ProviderBuilder::new().connect_http(url());
        for _ in 0..100 {
            if probe.get_chain_id().await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let refused = Chain::default().start().await;
        let _ = other.kill();
        let _ = other.wait();
        assert!(refused.is_err(), "a listener without the devnet's mark");
        for _ in 0..50 {
            if probe.get_chain_id().await.is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let own = Chain::default();
        own.start().await.expect("the node's own devnet");
        // A second node on the same devnet finds it running and knows it by its mark.
        Chain::default().start().await.expect("the devnet, found running");
        drop(own);
        let _ = std::fs::remove_dir_all(&scratch);
    }
    /// The verifier checks a staked route once its stake would lapse within the coming epoch, and a route whose pool
    /// didn't repay a check's price half as often (R6.27, §73.1 item 3).
    #[test]
    fn the_verifier_checks_before_a_lapse_and_backs_off_when_a_check_doesnt_pay() {
        let st = |lapse: u64| RouteStake { staked: 10.0, lapse, last_check: lapse.saturating_sub(CHECK_EVERY), ..Default::default() };
        assert!(check_due(&st(0), 7, 0.0, 0.01), "never checked: check");
        assert!(!check_due(&st(14), 10, 0.05, 0.01), "three epochs left: wait");
        assert!(check_due(&st(14), 13, 0.05, 0.01), "lapsing at the next close, and the next window's take repays it: check");
        assert!(!check_due(&st(14), 13, 0.005, 0.01), "the take doesn't repay a check: let it lapse");
        assert!(!check_due(&st(14), 16, 0.0, 0.01), "lapsed on a quiet route: stays lapsed");
        assert!(check_due(&st(14), 16, 0.02, 0.01), "lapsed, and the pool would repay a check: check");
        assert!(!check_due(&RouteStake::default(), 3, 1.0, 0.01), "nothing staked: no check");
    }


    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn pays_and_claims_on_a_local_chain() {
        pays_and_claims(18).await;
    }

    /// The same on a devnet whose test USDC counts in 6 decimals, as Arc's own does, beside UNB's 18: every fee,
    /// line, voucher, cap and claim in its units. `UNBROWSE_DEVNET_FORK=none cargo test -p unbrowse-node-app
    /// pays_and_claims -- --ignored`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn pays_and_claims_on_a_local_chain_with_a_6_decimal_usdc() {
        pays_and_claims(6).await;
    }

    /// On a free port: a fixed one collides with another worktree's chain running the same test.
    async fn pays_and_claims(decimals: u8) {
        let port = crate::testchain::free_port().to_string();
        let _one = crate::testchain::one_at_a_time().await;
        let scratch = std::env::temp_dir().join(format!("unbrowse-chain-test-{}-{decimals}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::env::set_var("UNBROWSE_HOME", &scratch);
        let _env = crate::testchain::Env::set(&[("UNBROWSE_DEVNET_PORT", port), ("UNBROWSE_DEVNET_USDC_DECIMALS", decimals.to_string())]);
        let keys = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&keys).unwrap();
        let chain = Chain::default();
        let d = chain.start().await.expect("chain").expect("the devnet's contracts");
        println!("deployed UNB {:#x} Settlement {:#x}, USDC of {} decimals", d.unb, d.settlement, d.usdc_decimals);
        assert_eq!(d.usdc_decimals, decimals);
        {
            let p = ProviderBuilder::new().connect_http(url());
            assert_eq!(USDC::new(d.usdc, &p).decimals().call().await.unwrap(), decimals, "the test USDC counts as the deployment says");
            assert_eq!(UnbPool::new(d.pool, &p).reserveUsdc().call().await.unwrap(), d.usdc_units(POOL_SEED as f64), "the pool's USDC, in its units");
            assert_eq!(UnbPool::new(d.pool, &p).reserveUnb().call().await.unwrap(), unb_units(POOL_SEED as f64));
        }

        // Enough UNB to fill the entry bond so claims aren't withheld; USDC for the deposit.
        faucet(&chain, &keys, 300_000.0).await.unwrap();
        deposit(&chain, &keys, 20_000.0).await.unwrap();
        set_fee(&chain, &keys, 0.5, None).await.unwrap();
        list_entry(&chain, &keys, "route-a", "hn.algolia.com", "Search stories").await.unwrap();
        assert_eq!(entry(&chain, "route-a").await.unwrap().unwrap().fee, 0.5, "the entry is priced at the node's fee");
        // Listing joined the node at the opening price; fill the bond to its target so earnings vest in full.
        let target = wallet(&chain, &keys).await.unwrap().bond_target;
        assert_eq!(target, BOND_OPEN as f64, "the node joins at the opening price on a fresh devnet");
        post_bond(&chain, &keys, target).await.unwrap();
        hold(&chain, &keys, "route-a", true).await.unwrap();
        let w = wallet(&chain, &keys).await.unwrap();
        println!("held {} deposit {} bond_filled {} target {}", w.held, w.deposit, w.bond_filled, w.bond_target);
        assert_eq!(w.deposit, 20_000.0);
        assert_eq!(w.bond_filled, BOND_OPEN as f64, "bond filled to target");

        authorize(&chain, &keys, 0, 100.0, 0).await.unwrap();
        let epoch = current_epoch(&chain).await.unwrap();

        // The node hashes vouchers, lines and spent keys exactly as the contract does, so it can sign, prove and check
        // claims without asking the chain.
        {
            let p = ProviderBuilder::new().connect_http(url());
            let s = LeanSettlement::new(d.settlement, &p);
            let me = owner_address(&keys).unwrap();
            let agent = agent_signer(&keys, 0).unwrap().address();
            let v = LeanSettlement::Voucher { payer: me, agent, epoch, cumulative: d.fee_units(1.5), lines: 3, passedLines: 2, receiptsRoot: keccak256(b"receipts") };
            assert_eq!(voucher_digest(&d, &v), s.voucherDigest(v.clone()).call().await.unwrap(), "voucher digest");
            for holders in [vec![], vec![me], vec![me, agent]] {
                let l = LeanSettlement::Line { index: U256::from(3), entryId: test_entry("route-a"), amount: d.fee_units(0.5), passed: true, holders };
                assert_eq!(line_leaf(&l), s.lineLeaf(l.clone()).call().await.unwrap(), "line leaf with {} holder(s)", l.holders.len());
            }
        }
        // Lines paying route-a's entry, its body served by no node they name. The node never writes these for its own
        // agents' calls of its own route (those are free); the contract pays any line whose entry the payer lists as it
        // pays another's, which is what the split below checks.
        add_receipt(0, epoch, "route-a", 0.5, true, 0.0, 100.0, 20_000.0).unwrap();
        add_receipt(0, epoch, "route-a", 0.5, false, 0.0, 100.0, 20_000.0).unwrap();
        add_receipt(0, epoch, "route-a", 0.5, true, 0.0, 100.0, 20_000.0).unwrap();
        assert!(receipts(0, epoch).unwrap().iter().all(|r| r.entry == Some(test_entry("route-a")) && r.holders == Some(vec![])), "each line names its entry and its holders as it is written");
        assert!(add_receipt(0, epoch, "route-a", 200.0, true, 0.0, 100.0, 20_000.0).is_err(), "the cap is enforced before signing");
        assert!(add_receipt(0, epoch, "route-a", 0.5, true, 0.0, 100.0, 1.0).is_err(), "so is the deposit: 1 USDC is already signed for");
        let tx = claim(&chain, &keys, 0, epoch, ClaimWhen::Now).await.unwrap().expect("something to claim");
        println!("claimed in {tx}");
        assert!(claim(&chain, &keys, 0, epoch, ClaimWhen::Now).await.unwrap().is_none(), "nothing left to claim");

        let w = wallet(&chain, &keys).await.unwrap();
        println!("after claim: deposit {} earned entries {} holding {} lines {}", w.deposit, w.earned.entries, w.earned.holding, w.earned.lines);
        // Two passed lines of 0.5: 1.0 left the deposit. The node is this route's contributor and nothing is staked on
        // the route, so it earns the whole contributor share, 0.55 USDC (with stake counting there, 30% of it would go
        // to the route's pool) —
        // but earnings vest (§33), so they sit in the contract, not the wallet. The lines name no server, so the
        // serving share's 0.05 burns with the burn's 0.05; 0.3 went to the site escrow, 0.05 to the platform. The bond is full, so nothing is withheld; its UNB is
        // apart from the USDC balance, which is just faucet − deposit.
        assert!((w.deposit - 19_999.0).abs() < 1e-9);
        assert!((w.held - (300_000.0 - 20_000.0)).abs() < 1e-9, "held {} (earnings vest; the bond is UNB)", w.held);
        assert!((w.vesting - 0.55).abs() < 1e-9, "the contributor's share vesting, never the payer's own serving share: {}", w.vesting);
        assert_eq!(w.vested, 0.0, "nothing vested yet");
        assert_eq!(w.earned.lines, 2);
        assert!(w.earned.holding.abs() < 1e-9, "no serving share for lines that name no server: {}", w.earned.holding);
        assert_eq!(paid_since(&chain, &keys, 0).await.unwrap().0, 2, "both passed lines count as demand");
        // The burn share waits in Settlement's burn buffer (R4.6): 5% of the 1.0 claimed, and the 5% serving share no
        // server was named for, so 0.1 USDC. The pool the devnet was deployed with is untouched until `burnBatch`.
        {
            let p = ProviderBuilder::new().connect_http(url());
            let s = LeanSettlement::new(d.settlement, &p);
            assert_eq!(s.pool().call().await.unwrap(), d.pool);
            assert_eq!(d.usdc_f(s.burnBuffer().call().await.unwrap()), 0.1, "the burn share is in the buffer");
            let reserve = UnbPool::new(d.pool, &p).reserveUsdc().call().await.unwrap();
            assert_eq!(reserve, d.usdc_units(POOL_SEED as f64), "and no claim swapped to burn");
            // The node runs this epoch's burn batch: the buffer, less the caller's repayment, buys UNB through the pool
            // and burns it, and the batch can't run again until the next epoch.
            let unb = UNB::new(d.unb, &p);
            let supply = unb.totalSupply().call().await.unwrap();
            assert!(burn_batch(&chain, &keys, ClaimWhen::Now).await.unwrap().is_some(), "the batch is due");
            assert!(unb.totalSupply().call().await.unwrap() < supply, "the UNB it bought was burned");
            let swapped = UnbPool::new(d.pool, &p).reserveUsdc().call().await.unwrap() - reserve;
            let left = s.burnBuffer().call().await.unwrap();
            assert!(swapped > U256::ZERO && swapped + left <= d.usdc_units(0.1), "the buffer paid the swap and the repayment");
            assert_eq!(s.nextBurnEpoch().call().await.unwrap(), U256::from(epoch + 1));
            assert!(burn_batch(&chain, &keys, ClaimWhen::Now).await.unwrap().is_none(), "once an epoch");
        }

        // A use of another node's entry, whose body that node served, is paid from this node's deposit, to that node,
        // under this agent's running voucher: the serving node checks the line and claims it.
        let server = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&server).unwrap();
        let s_addr = owner_address(&server).unwrap();
        faucet(&chain, &server, 300_000.0).await.unwrap();
        set_fee(&chain, &server, 0.25, None).await.unwrap();
        list_entry(&chain, &server, "route-r", "news.example", "Search news").await.unwrap();
        post_bond(&chain, &server, wallet(&chain, &server).await.unwrap().bond_target).await.unwrap();
        hold(&chain, &server, "route-r", true).await.unwrap();
        let s_held = wallet(&chain, &server).await.unwrap().held;
        let deposit_before = wallet(&chain, &keys).await.unwrap().deposit;

        let line = add_network_receipt(0, epoch, test_entry("route-r"), Some(s_addr), 0.25, true, 0.0, 100.0, 20_000.0).unwrap();
        let run = running_voucher(&chain, &keys, 0, epoch).await.unwrap().unwrap();
        let paid = PaidLine::of(&run, line.index as usize).unwrap();
        let mut raised = paid.clone();
        raised.amount = d.fee_units(2.5);
        assert!(crate::network::accept_receipt(&chain, &server, &raised).await.is_err(), "a line whose amount was changed");
        let others = PaidLine::of(&run, 0).unwrap();
        assert!(crate::network::accept_receipt(&chain, &server, &others).await.is_err(), "a line for another node's entry");
        assert!(crate::network::accept_receipt(&chain, &server, &paid).await.is_err(), "a line for a body the node never served");
        let body = format!("sha256:{}", "ab".repeat(32));
        let fetch = crate::network::sign_body_voucher(&keys, 0, &domain(&d), owner_address(&keys).unwrap(), test_entry("route-r"), &body, d.fee_units(0.25), epoch).unwrap();
        crate::network::served(owner_address(&keys).unwrap(), &fetch, epoch);
        assert!(crate::network::accept_receipt(&chain, &server, &paid).await.is_err(), "another node served that body");
        crate::network::served(s_addr, &fetch, epoch);
        crate::network::accept_receipt(&chain, &server, &paid).await.unwrap();
        crate::network::accept_receipt(&chain, &server, &paid).await.unwrap();
        claim_owed(&chain, &server, ClaimWhen::Now).await.unwrap().expect("the served call is claimed");
        assert!(claim_owed(&chain, &server, ClaimWhen::Now).await.unwrap().is_none(), "a line is kept once and claimed once");

        let s_after = wallet(&chain, &server).await.unwrap();
        // 0.25 from the payer: 55% contributor + 5% holder = 0.15 USDC, both the serving node, vest (§33) rather than
        // land in the wallet; 30% escrow, 5% platform, 5% burned.
        assert!((s_after.held - s_held).abs() < 1e-9, "earnings vest, not in the wallet: {} then {}", s_held, s_after.held);
        assert!((s_after.vesting - 0.15).abs() < 1e-9, "server's contributor + serving shares vesting: {}", s_after.vesting);
        assert!((s_after.earned.holding - 0.0125).abs() < 1e-9, "the serving share, read back: {}", s_after.earned.holding);
        assert!((wallet(&chain, &keys).await.unwrap().deposit - (deposit_before - 0.25)).abs() < 1e-9, "paid from the caller's deposit");

        // Vesting (§33): nothing to draw yet; after the vesting window the serving node withdraws its earnings in USDC.
        assert!(withdraw_vested_to(&chain, &server, None).await.unwrap().is_none(), "nothing vested yet");
        for _ in 0..14 {
            advance_day(&chain).await.unwrap();
        }
        let before = wallet(&chain, &server).await.unwrap();
        assert!((before.vested - 0.15).abs() < 1e-9, "all vested after the window: {}", before.vested);
        assert_eq!(before.vesting, 0.0, "none left vesting");
        withdraw_vested_to(&chain, &server, None).await.unwrap().expect("vested earnings to withdraw");
        let drawn = wallet(&chain, &server).await.unwrap();
        assert!((drawn.held - (s_held + 0.15)).abs() < 1e-9, "vested earnings paid out: {} then {}", s_held, drawn.held);
        assert_eq!(drawn.vested, 0.0, "nothing left to withdraw");
        assert!(claim(&chain, &keys, 0, epoch, ClaimWhen::Now).await.unwrap().is_none(), "the payer's own claim skips the line its payee claimed");
        assert!(receipts(0, epoch).unwrap()[line.index as usize].claimed, "and marks it claimed");

        request_withdraw(&chain, &keys, 999.0).await.unwrap();
        assert!(withdraw_to(&chain, &keys, None).await.is_err(), "not before two epochs");
        advance_day(&chain).await.unwrap();
        advance_day(&chain).await.unwrap();
        withdraw_to(&chain, &keys, None).await.unwrap();
        let w = wallet(&chain, &keys).await.unwrap();
        assert!((w.deposit - (19_000.0 - 0.25)).abs() < 1e-9, "999 withdrawn after the served call's 0.25");
        let board = board(&chain).await.unwrap();
        println!("board: {} contributor(s), top {} lines {:.2} USDC", board.len(), board[0].lines, board[0].earned);

        // One unpayable line never blocks the rest. Three lines of 4 under a cap of 10 (one slipped past the cap, as
        // lines another device signed would): the contract refuses the three together, so the claim pays the two that
        // fit, tells the third, and keeps it unclaimed.
        let now = current_epoch(&chain).await.unwrap();
        let written = |agent: u32, n: usize, amount: f64| {
            let lines: Vec<Receipt> = (0..n)
                .map(|i| Receipt { index: i as u64, route_id: "route-a".into(), amount, passed: true, claimed: false, at: 0, entry: Some(test_entry("route-a")), holders: None })
                .collect();
            store::write_json(&receipts_path(agent, now), &unbrowse_files::RECEIPTS, &lines).unwrap();
        };
        authorize(&chain, &keys, 1, 10.0, 0).await.unwrap();
        written(1, 3, 4.0);
        claim(&chain, &keys, 1, now, ClaimWhen::Now).await.unwrap().expect("the lines that fit are paid");
        let p = ProviderBuilder::new().connect_http(url());
        let s = LeanSettlement::new(d.settlement, &p);
        let me = owner_address(&keys).unwrap();
        let claimed_of = |agent: Address| s.claimedOf(me, agent, now);
        assert_eq!(d.usdc_f(claimed_of(agent_signer(&keys, 1).unwrap().address()).call().await.unwrap()), 8.0);
        let left: Vec<bool> = receipts(1, now).unwrap().iter().map(|r| r.claimed).collect();
        assert_eq!(left, [true, true, false], "the line past the cap waits, told, and blocks nothing");
        assert!(claim(&chain, &keys, 1, now, ClaimWhen::Now).await.unwrap().is_none(), "and isn't sent again");

        // A backlog longer than one batch is paid in several transactions, every line of it.
        authorize(&chain, &keys, 2, 1_000.0, 0).await.unwrap();
        written(2, CLAIM_BATCH * 2 + 10, 0.01);
        claim(&chain, &keys, 2, now, ClaimWhen::Now).await.unwrap().expect("the backlog is paid");
        assert!(receipts(2, now).unwrap().iter().all(|r| r.claimed), "every line of the backlog is claimed");
        let paid = d.usdc_f(claimed_of(agent_signer(&keys, 2).unwrap().address()).call().await.unwrap());
        assert!((paid - 0.01 * (CLAIM_BATCH * 2 + 10) as f64).abs() < 1e-9, "{paid}");
        drop(chain);
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// A devnet of the test's own, forking nothing, and a payer on it: a deposit, a fee of `fee`, one listed route and
    /// `agents` agent keys. Its home, chain and keys; the guards stay held while the test runs.
    async fn payer_on_a_devnet(name: &str, fee: f64, agents: u32) -> (PathBuf, crate::testchain::Env, Chain, unbrowse_core::MemoryStore) {
        let home = crate::testchain::home(name);
        let env = crate::testchain::Env::set(&[("UNBROWSE_DEVNET_PORT", crate::testchain::free_port().to_string()), ("UNBROWSE_DEVNET_FORK", "none".into())]);
        let keys = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&keys).unwrap();
        let chain = Chain::default();
        chain.start().await.expect("chain").expect("the devnet's contracts");
        faucet(&chain, &keys, 10_000.0).await.unwrap();
        deposit(&chain, &keys, 1_000.0).await.unwrap();
        set_fee(&chain, &keys, fee, None).await.unwrap();
        list_entry(&chain, &keys, "route-a", "news.example", "Search news").await.unwrap();
        for a in 0..agents {
            authorize(&chain, &keys, a, 100.0, 0).await.unwrap();
        }
        (home, env, chain, keys)
    }

    /// A deposit's EIP-3009 authorisation is timed by the chain's clock, which USDC judges it by: once `advance_day`
    /// has moved a devnet's clock past this machine's, a deposit still goes in. `cargo test -p unbrowse-node-app
    /// a_deposit_goes_in -- --ignored`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs Anvil"]
    async fn a_deposit_goes_in_after_the_devnet_clock_moves_on() {
        let _one = crate::testchain::one_at_a_time().await;
        let (home, _env, chain, keys) = payer_on_a_devnet("deposit-clock", 0.01, 1).await;
        let before = wallet(&chain, &keys).await.unwrap().deposit;
        advance_day(&chain).await.unwrap();
        advance_day(&chain).await.unwrap();
        assert!(chain_time(&chain).await.unwrap() > store::now() + DEPOSIT_AUTH_SECS, "the devnet's clock is past this machine's");
        deposit(&chain, &keys, 5.0).await.expect("valid by the chain's clock");
        assert_eq!(wallet(&chain, &keys).await.unwrap().deposit, before + 5.0);
        drop(chain);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The node claims a failed line only past its payer's free-failure cap, read from the chain's `FailureCap`
    /// (R4.20 to R4.22): a fresh payer fails free 5 times, and the 6th is charged as a passed line. The free ones are
    /// never sent and stay unclaimed. `cargo test -p unbrowse-node-app only_failures_past_the_cap -- --ignored`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs Anvil"]
    async fn only_failures_past_the_cap_are_claimed_on_a_local_chain() {
        let _one = crate::testchain::one_at_a_time().await;
        let (home, _env, chain, keys) = payer_on_a_devnet("free-failures", 0.01, 1).await;
        let d = chain.deployed().unwrap();
        let p = ProviderBuilder::new().connect_http(url());
        let s = LeanSettlement::new(d.settlement, &p);
        let me = owner_address(&keys).unwrap();
        let a = agent_signer(&keys, 0).unwrap().address();
        let epoch = current_epoch(&chain).await.unwrap();
        let claimed_on_chain = || async { d.usdc_f(s.claimedOf(me, a, epoch).call().await.unwrap()) };
        let settled = || receipts(0, epoch).unwrap().iter().filter(|r| r.claimed).map(|r| r.index).collect::<Vec<_>>();
        for passed in [true, false, false, false, false, false, false, true] {
            add_receipt(0, epoch, "route-a", 0.01, passed, 0.0, 100.0, 1_000.0).unwrap();
        }
        // 8 lines, 6 failed: max(8, 20) · 25% = 5 are free, so one failed line is charged, the oldest.
        claim(&chain, &keys, 0, epoch, ClaimWhen::Now).await.unwrap().expect("claimed");
        assert!((claimed_on_chain().await - 0.03).abs() < 1e-9, "two passed lines and one failed past the cap");
        assert_eq!(settled(), [0, 1, 7]);
        assert!(claim(&chain, &keys, 0, epoch, ClaimWhen::Now).await.unwrap().is_none(), "the free failures are never sent");
        // A 7th failure is past the cap too.
        add_receipt(0, epoch, "route-a", 0.01, false, 0.0, 100.0, 1_000.0).unwrap();
        claim(&chain, &keys, 0, epoch, ClaimWhen::Now).await.unwrap().expect("claimed");
        assert!((claimed_on_chain().await - 0.04).abs() < 1e-9);
        assert_eq!(settled(), [0, 1, 2, 7]);
        let cap = s.failures().call().await.unwrap();
        let left = FailureCap::new(cap, &p).chargeableFailures(me, a, epoch, 9, 2).call().await.unwrap();
        assert!(left.is_zero(), "nothing more to charge");
        drop(chain);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The claim loop's pass over one agent, as `claim_all` makes it: the last epoch's lines and this one's, each
    /// once worth sending.
    async fn loop_pass(chain: &Chain, keys: &unbrowse_core::MemoryStore, agent: u32) {
        let now = current_epoch(chain).await.unwrap();
        for e in [now.saturating_sub(1), now] {
            claim(chain, keys, agent, e, ClaimWhen::Worth(CLAIM_GAS_SHARE)).await.unwrap();
        }
    }

    /// Lines each paying far less than their claim's gas (as 0.01 USDC lines do at Arc's gas price; the devnet's gas
    /// is cheaper, so the lines are priced from its own) wait while their epoch runs and go together on the loop's
    /// first pass after it, a whole epoch before their window closes: over several days, every line is paid on chain
    /// and none is left past its window. The owner's claim sends what the loop waits on, and a line dear enough to pay
    /// for its own claim goes at once. `cargo test -p unbrowse-node-app claims_wait -- --ignored`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs Anvil"]
    async fn claims_wait_until_worth_it_and_no_line_outlives_its_window() {
        let _one = crate::testchain::one_at_a_time().await;
        let (home, _env, chain, keys) = payer_on_a_devnet("claims-wait", 0.01, 3).await;
        let d = chain.deployed().unwrap();
        let p = ProviderBuilder::new().connect_http(url());
        let s = LeanSettlement::new(d.settlement, &p);
        let me = owner_address(&keys).unwrap();
        // A claim of one line, at the gas price now: the chain's price only falls while the lines wait, since a block
        // is made only when something is sent.
        let one = gas_f(U256::from(p.get_gas_price().await.unwrap()) * U256::from(CLAIM_GAS.of(1, 1)));
        let (small, dear) = (one / 20.0, one * 50.0);
        let (d, s) = (&d, &s);
        let claimed_on_chain = |agent: u32, e: u64| {
            let a = agent_signer(&keys, agent).unwrap().address();
            async move { d.usdc_f(s.claimedOf(me, a, e).call().await.unwrap()) }
        };
        let paid = |got: f64, want: f64| (got - want).abs() <= want * 1e-6;
        let open = |agent: u32, e: u64| receipts(agent, e).unwrap().iter().filter(|r| r.passed && !r.claimed).count();
        // The chain's clock moved to just past the backstop of a stream of epoch `e`.
        let past_the_backstop = |e: u64| {
            let p = ProviderBuilder::new().connect_http(url());
            async move {
                let at = (e + 1) * EPOCH + BACKSTOP_WAIT + 1;
                let _: serde_json::Value = p.raw_request("evm_setNextBlockTimestamp".into(), (at,)).await.unwrap();
                let _: serde_json::Value = p.raw_request("evm_mine".into(), ()).await.unwrap();
            }
        };

        let start = current_epoch(&chain).await.unwrap();
        let days = 4u64;
        for day in 0..days {
            let now = current_epoch(&chain).await.unwrap();
            assert_eq!(now, start + day);
            // A light day: a fetch now and then, a pass of the loop after each.
            for _ in 0..3 {
                add_receipt(0, now, "route-a", small, true, 0.0, 100.0, 1_000.0).unwrap();
                loop_pass(&chain, &keys, 0).await;
            }
            assert_eq!(open(0, now), 3, "day {day}: lines too small to pay for their claim wait");
            assert_eq!(claimed_on_chain(0, now).await, 0.0);
            // The payer's claim is the backstop (R3.22): it waits for the payees through half the window's last epoch,
            // then claims what they left, with half an epoch to go.
            past_the_backstop(now).await;
            loop_pass(&chain, &keys, 0).await;
            assert_eq!(open(0, now), 0, "day {day}: the day's lines went on the first pass past their backstop");
            assert!(paid(claimed_on_chain(0, now).await, 3.0 * small), "and were paid on chain");
        }
        loop_pass(&chain, &keys, 0).await;
        for e in start..start + days {
            assert_eq!(open(0, e), 0, "epoch {e}: no line left");
            assert!(paid(claimed_on_chain(0, e).await, 3.0 * small), "epoch {e}: every line paid inside its window");
        }

        // The owner's claim overrides the wait.
        let now = current_epoch(&chain).await.unwrap();
        add_receipt(1, now, "route-a", small, true, 0.0, 100.0, 1_000.0).unwrap();
        assert!(claim(&chain, &keys, 1, now, ClaimWhen::Worth(CLAIM_GAS_SHARE)).await.unwrap().is_none(), "the loop waits");
        claim(&chain, &keys, 1, now, ClaimWhen::Now).await.unwrap().expect("the owner's claim goes now");
        assert_eq!(open(1, now), 0);
        assert!(paid(claimed_on_chain(1, now).await, small));

        // A line that pays well past its claim's gas is its payees' to claim first: the payer's loop leaves it until the
        // backstop, then sends it.
        add_receipt(2, now, "route-a", dear, true, 0.0, 100.0, 1_000.0).unwrap();
        loop_pass(&chain, &keys, 2).await;
        assert_eq!(open(2, now), 1, "a dear line waits for its payees too");
        past_the_backstop(now).await;
        loop_pass(&chain, &keys, 2).await;
        assert_eq!(open(2, now), 0, "and goes at the backstop");
        drop(chain);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A chain whose blocks become final two blocks after they are made (Anvil with one slot an epoch), and a task
    /// that makes a block every 100ms while `mining` is set: blocks are made only when the test lets them, so a block
    /// is held short of final for as long as the test needs.
    fn mined_while(mining: std::sync::Arc<std::sync::atomic::AtomicBool>) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let p = ProviderBuilder::new().connect_http(url());
            loop {
                if mining.load(std::sync::atomic::Ordering::SeqCst) {
                    let _ = p.raw_request::<_, serde_json::Value>("evm_mine".into(), ()).await;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
    }

    /// Finality before a claim counts, on a chain whose blocks become final two blocks after they are made. A claim
    /// whose block a reorg drops before it is final fails rather than counting: its lines aren't marked claimed, the
    /// chain paid nothing, and the next pass claims them again. A claim spent on the chain in a block that isn't final
    /// yet, sent by anyone, isn't marked by a pass either, nor sent again; once a reorg drops it, it is claimed again.
    /// A claim whose block is final is never sent again. `cargo test -p unbrowse-node-app reorg -- --ignored
    /// --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs Anvil"]
    async fn a_claim_a_reorg_dropped_is_claimed_again_and_a_final_one_never_again() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let _one = crate::testchain::one_at_a_time().await;
        let home = crate::testchain::home("reorg");
        let _env = crate::testchain::Env::set(&[
            ("UNBROWSE_DEVNET_PORT", crate::testchain::free_port().to_string()),
            ("UNBROWSE_DEVNET_FORK", "none".into()),
            ("UNBROWSE_DEVNET_EPOCH_SLOTS", "1".into()),
        ]);
        let mining = std::sync::Arc::new(AtomicBool::new(true));
        let miner = mined_while(mining.clone());
        let keys = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&keys).unwrap();
        let chain = Chain::default();
        let d = chain.start().await.expect("chain").expect("the devnet's contracts");
        faucet(&chain, &keys, 10_000.0).await.unwrap();
        deposit(&chain, &keys, 1_000.0).await.unwrap();
        set_fee(&chain, &keys, 0.5, None).await.unwrap();
        list_entry(&chain, &keys, "route-a", "news.example", "Search news").await.unwrap();
        authorize(&chain, &keys, 0, 100.0, 0).await.unwrap();
        authorize(&chain, &keys, 1, 100.0, 0).await.unwrap();
        let p = ProviderBuilder::new().connect_http(url());
        let me = owner_address(&keys).unwrap();
        let s = LeanSettlement::new(d.settlement, &p);
        let epoch = current_epoch(&chain).await.unwrap();
        let paid = |agent: u32| {
            let (d, s, a) = (&d, &s, agent_signer(&keys, agent).unwrap().address());
            async move { d.usdc_f(s.claimedOf(me, a, epoch).call().await.unwrap()) }
        };
        let marked = |agent: u32| receipts(agent, epoch).unwrap().iter().filter(|r| r.claimed).count();
        // The chain makes no block of its own until `mining` is set again; the claim's write makes one.
        let hold = || async {
            mining.store(false, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(300)).await;
            p.get_block_number().await.unwrap()
        };
        let made_after = |before: u64| {
            let p = &p;
            async move {
                for _ in 0..600 {
                    let now = p.get_block_number().await.unwrap();
                    if now > before {
                        return now;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                panic!("no block made after {before}");
            }
        };
        let reorg = || async {
            let _: serde_json::Value = p.raw_request("anvil_reorg".into(), (1u64, Vec::<serde_json::Value>::new())).await.unwrap();
        };

        // The node's own claim is mined, and a reorg drops its block before it is final.
        for _ in 0..2 {
            add_receipt(0, epoch, "route-a", 0.5, true, 0.0, 100.0, 1_000.0).unwrap();
        }
        let before = hold().await;
        let (claimed, ()) = tokio::join!(claim(&chain, &keys, 0, epoch, ClaimWhen::Now), async {
            let at = made_after(before).await;
            let block = p.get_block_by_number(at.into()).await.unwrap().unwrap();
            assert_eq!(block.transactions.len(), 1, "the claim's block");
            // The node has its receipt by now (a local RPC is polled every 250ms) and waits for the block to be final,
            // which it can't be while no block follows it.
            tokio::time::sleep(Duration::from_secs(2)).await;
            assert!(p.get_block_by_number(alloy::eips::BlockNumberOrTag::Finalized).await.unwrap().unwrap().header.number < at, "and not final");
            reorg().await;
            mining.store(true, Ordering::SeqCst);
        });
        let err = claimed.expect_err("a claim whose block was dropped doesn't count");
        assert!(err.contains("reorg"), "{err}");
        assert_eq!(marked(0), 0, "its lines aren't marked claimed");
        assert_eq!(paid(0).await, 0.0, "and the chain paid nothing");
        claim(&chain, &keys, 0, epoch, ClaimWhen::Now).await.unwrap().expect("claimed again");
        assert_eq!(marked(0), 2);
        assert_eq!(paid(0).await, 1.0);

        // Lines spent by a claim whose block isn't final yet, sent past the node: a pass neither marks them nor sends
        // them again; once a reorg drops that block, the next pass claims them.
        for _ in 0..2 {
            add_receipt(1, epoch, "route-a", 0.5, true, 0.0, 100.0, 1_000.0).unwrap();
        }
        let run = running_voucher(&chain, &keys, 1, epoch).await.unwrap().unwrap();
        let signer = as_signer(owner_signer(&keys).unwrap()).await.unwrap();
        let mine = LeanSettlement::new(d.settlement, &signer);
        let batch = mine.claimBatch(
            run.lines.iter().map(|_| run.voucher.clone()).collect(),
            run.lines.iter().map(|_| run.sig.clone()).collect(),
            run.lines.clone(),
            run.proofs.clone(),
        );
        hold().await;
        assert!(batch.send().await.unwrap().get_receipt().await.unwrap().status(), "mined, not final");
        assert_eq!(paid(1).await, 1.0, "spent on the chain's head");
        let nonce = p.get_transaction_count(me).await.unwrap();
        assert!(claim(&chain, &keys, 1, epoch, ClaimWhen::Now).await.unwrap().is_none(), "nothing sent");
        assert_eq!(p.get_transaction_count(me).await.unwrap(), nonce);
        assert_eq!(marked(1), 0, "and nothing marked while its block may still be dropped");
        reorg().await;
        mining.store(true, Ordering::SeqCst);
        assert_eq!(paid(1).await, 0.0, "the reorg dropped it");
        claim(&chain, &keys, 1, epoch, ClaimWhen::Now).await.unwrap().expect("claimed again");
        assert_eq!((marked(1), paid(1).await), (2, 1.0));

        // A final claim is never sent again, however many blocks follow it.
        let nonce = p.get_transaction_count(me).await.unwrap();
        for agent in [0, 1] {
            assert!(claim(&chain, &keys, agent, epoch, ClaimWhen::Now).await.unwrap().is_none());
        }
        let _: serde_json::Value = p.raw_request("anvil_mine".into(), ("0x10",)).await.unwrap();
        for agent in [0, 1] {
            assert!(claim(&chain, &keys, agent, epoch, ClaimWhen::Now).await.unwrap().is_none());
        }
        assert_eq!(p.get_transaction_count(me).await.unwrap(), nonce, "no claim sent again");
        assert_eq!((paid(0).await, paid(1).await), (1.0, 1.0));
        miner.abort();
        drop(chain);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// What claims take in gas, read from the receipts of claims the node sends, against `CLAIM_GAS`, which the node
    /// sizes its batches, its claims' worth and its gas reserve by: 1 to 40 lines for an entry whose contributor's bond
    /// is short, so every swap a claim makes is made, each naming a server other than the payer; then lines paying ten
    /// contributors, each short of its bond. No claim takes more than the model says, and the model is never far
    /// above what one took. An earner's very first claim, which writes its storage fresh, is shown apart: the model
    /// leaves it out, and the write's own estimate guards it. `cargo test -p unbrowse-node-app claim_gas -- --ignored
    /// --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs Anvil"]
    async fn claim_gas_is_a_call_plus_its_lines() {
        let _one = crate::testchain::one_at_a_time().await;
        let (home, _env, chain, keys) = payer_on_a_devnet("claim-gas", 0.01, 1).await;
        let mut entries = Vec::new();
        for i in 0..10 {
            let c = unbrowse_core::MemoryStore::default();
            unbrowse_core::load_or_create(&c).unwrap();
            set_fee(&chain, &c, 0.01, None).await.unwrap();
            list_entry(&chain, &c, &format!("route-c{i}"), &format!("site{i}.example"), "Search").await.unwrap();
            assert!(wallet(&chain, &c).await.unwrap().bond_filled < BOND_OPEN as f64, "the contributor's bond is short");
            entries.push(test_entry(&format!("route-c{i}")));
        }
        let server = Address::repeat_byte(0x5e);
        let p = ProviderBuilder::new().connect_http(url());
        let epoch = current_epoch(&chain).await.unwrap();
        let claimed = |lines: Vec<FixedBytes<32>>| {
            let (chain, keys, p) = (&chain, &keys, &p);
            async move {
                for e in &lines {
                    add_network_receipt(0, epoch, *e, Some(server), 0.01, true, 0.0, 100.0, 1_000.0).unwrap();
                }
                let tx = claim(chain, keys, 0, epoch, ClaimWhen::Now).await.unwrap().expect("claimed");
                p.get_transaction_receipt(tx.parse().unwrap()).await.unwrap().expect("its receipt").gas_used
            }
        };
        let first = claimed(vec![entries[0]]).await;
        println!("the first claim ever for its contributor and server, 1 line: {first} gas");
        let mut shapes: Vec<(usize, usize, u64)> = Vec::new();
        for n in [1usize, 2, 5, 10, 20, 40] {
            shapes.push((n, 2, claimed(vec![entries[0]; n]).await));
        }
        claimed(entries[1..].to_vec()).await; // each of the other contributors' first claim
        shapes.push((10, 11, claimed(entries.clone()).await));
        // Every shape is printed before any is judged, so a model that drifts shows all it is off by at once.
        for &(n, earners, used) in &shapes {
            let model = CLAIM_GAS.of(n, earners);
            println!("{n:>2} line(s) paying {earners:>2} wallets: {used:>9} gas; the model says {model:>9} ({:.2}x)", model as f64 / used as f64);
        }
        for (n, earners, used) in shapes {
            let model = CLAIM_GAS.of(n, earners);
            assert!(used <= model, "{n} lines took {used} gas, past the model's {model}");
            assert!((model as f64) < used as f64 * 1.15, "the model is far above what {n} lines took: {model} for {used}");
        }
        drop(chain);
        let _ = std::fs::remove_dir_all(&home);
    }
}
