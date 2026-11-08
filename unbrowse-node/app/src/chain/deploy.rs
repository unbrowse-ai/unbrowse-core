//! Deploying the contracts: the devnet's own, and a live network's shared set, with the guards a mainnet deploy needs.

use std::path::PathBuf;

use alloy::primitives::{Address, Bytes, U256};
use alloy::providers::{Provider, WalletProvider};
use alloy::signers::local::PrivateKeySigner;
use serde::{Deserialize, Serialize};
use unbrowse_core::KeyStore;

use crate::arc;
use crate::rpc::ProviderBuilder;
use crate::store::{self};
use super::amounts::{UNB_DECIMALS, unb_units, usdc_units, whole};
use super::bounty::Bounties;
use super::gas::{DEPLOY_GAS, paying};
use super::network::{Existing, NetworkFile, V4Pool, V4_VARS, existing_var, home_network_file, network_file, v4_pool};
use super::{Deployment, Domains, EPOCH, LeanSettlement, Live, OpenValues, POOL_SEED, ROOT_ANCHORS, RoutePositions, RouteStakes, UNB, UNBOND, USDC, UnbPool, V4Manager, V4UnbPool, check_rpc, code_hash, escrow_wait, owner_signer, set_live};

/// What a stand-in pool is seeded with, in whole tokens of each: its depth and its opening price (USDC a UNB is
/// `usdc / unb`). Set by whoever deploys; the devnet's is `POOL_SEED` of each, minted from its own faucets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PoolSeed {
    pub usdc: f64,
    pub unb: f64,
}

/// Who Settlement pays the platform share: the address `existing` names, else the deployer. Settlement has no way to
/// change it, so it is that address's for good; `mainnet_guard` refuses to let it default where the money is real.
pub(super) fn platform_of(existing: &Existing, deployer: Address) -> Result<Address, String> {
    match existing.platform {
        Some(a) if a.is_zero() => Err("the platform share's recipient is the zero address: Settlement refuses it, after every other contract is deployed".into()),
        Some(a) => Ok(a),
        None => Ok(deployer),
    }
}

/// What a deploy has made so far, written after each contract it makes (`chain deploy` keeps it in
/// `networks/<network>.deploying.json`). A deploy is a dozen writes on a public RPC, and one that failed partway (the
/// RPC gone, the gas run out, another write taking the key's nonce) left everything it had made, a real pool seed
/// included, for the next run to make again. A rerun uses what is recorded here and still on the chain. Only the key
/// that made them uses them, on the chain it made them on, and only for the same deploy (`asked`). A v4 pool's adapter
/// isn't kept: it is one contract, made again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    pub by: Address,
    pub chain_id: u64,
    /// The deploy asked for: the network's own contracts, the seed and the values the contracts are made with. A
    /// rerun asking for another is refused, so nothing made for one is used for the other.
    pub asked: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usdc: Option<Address>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unb: Option<Address>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<Address>,
    /// Whether the stand-in pool holds its seed: set once the seed is added, so a rerun never seeds it twice.
    #[serde(default)]
    pub seeded: bool,
    /// The Settlement the books below name (`books_kept`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<Address>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stakes: Option<Address>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domains: Option<Address>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounties: Option<Address>,
    /// The route positions, made after Settlement and naming it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub positions: Option<Address>,
    /// The block Settlement was made in, once it was: where its logs start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_at: Option<u64>,
}

/// Where `chain deploy` keeps what it has made on `net` until the deployment is recorded.
pub fn deploying_path(net: &arc::Network) -> PathBuf {
    store::home().join("networks").join(format!("{}.deploying.json", net.name))
}

/// The books a deploy keeps (the route stakes, the domain proofs and the bounties, `made` in that order) and the
/// Settlement they name. Each names Settlement's address, `me`'s contract at the nonce after the last book, and
/// Settlement's constructor refuses books that name another. Books an earlier run made are kept when the key, at
/// `nonce` now, still makes the Settlement they `named` once it has made the books missing. A write from the key since
/// (another writer, or a book sent and lost) moved its nonce past that, and books naming a Settlement it can never
/// make are of no use: all are made again, naming the one after them.
pub fn books_kept(made: [Option<Address>; 3], named: Option<Address>, me: Address, nonce: u64) -> ([Option<Address>; 3], Address) {
    let missing = made.iter().filter(|b| b.is_none()).count() as u64;
    match named {
        Some(next) if missing < 3 && me.create(nonce + missing) == next => (made, next),
        _ => ([None; 3], me.create(nonce + 3)),
    }
}

/// Whether `me`, whose next write takes `nonce`, makes Settlement at `next`, the address the books name. Not when a
/// write from the key landed since the books' nonce was read (another writer): Settlement sent then is refused by its
/// own constructor, its gas spent for nothing.
pub fn settlement_lands(me: Address, nonce: u64, next: Address) -> Result<(), String> {
    if me.create(nonce) == next {
        return Ok(());
    }
    Err(format!(
        "another write from {me:#x} landed while the contracts that name Settlement were made, so Settlement can't go at {next:#x}, the address they name. Nothing more was sent: run `chain deploy` again once nothing else writes with this key, and it keeps what was made that still fits"
    ))
}

/// `at`, recorded by an earlier run, when a contract is still there.
async fn still_there(p: &impl Provider, at: Option<Address>) -> Result<Option<Address>, String> {
    let Some(a) = at else { return Ok(None) };
    Ok((!p.get_code_at(a).await.map_err(|e| e.to_string())?.is_empty()).then_some(a))
}

/// Deploys LeanSettlement signed by `signer`, with the spec's constructor values, on the USDC, UNB and pool `existing`
/// names, deploying a stand-in for each it doesn't: the test tokens (a test USDC of `test_usdc_decimals`), whose
/// faucets the signer then owns, and a constant-product pool of the two, seeded with `seed`. The seed of a token the
/// signer deployed is minted; of one the network has, it comes from the signer's own balance, checked before anything
/// is sent. With no seed, a pool of two test tokens gets `POOL_SEED` of each, and a deploy that would stand one up
/// beside a network's own token is refused: how much of real money goes into it is never assumed. Settlement's
/// platform-share recipient (`platform_of`) has no other power over it: the pool, the DNSSEC trust anchors
/// (`ROOT_ANCHORS`) and the escrow wait (`escrow_wait`) are fixed by the deploy.
///
/// What an earlier run made (`so_far`) is used where it is still on the chain, and each contract made is recorded
/// there and handed to `keep` before the next write, so a run that stops partway is picked up by the next (`Progress`).
pub(super) async fn deploy_as(
    signer: PrivateKeySigner,
    gas: u64,
    existing: &Existing,
    v4: Option<&V4Pool>,
    test_usdc_decimals: u8,
    seed: Option<PoolSeed>,
    escrow_wait: u64,
    open: &OpenValues,
    mut so_far: Progress,
    keep: &(dyn Fn(&Progress) -> Result<(), String> + Sync),
) -> Result<Deployment, String> {
    let me = signer.address();
    let platform = platform_of(existing, me)?;
    let p = paying(signer, gas).await?;
    let made = |what: &str, r: &alloy::rpc::types::TransactionReceipt| -> Result<Address, String> {
        if !r.status() {
            return Err(format!("deploying {what} was reverted"));
        }
        r.contract_address.ok_or_else(|| format!("deploying {what}: no contract address"))
    };
    // A run that made Settlement and stopped before the network's file recorded it: a second would split the network.
    // Only the route positions may still be missing then, and they are made naming it.
    if let Some(next) = still_there(&p, so_far.next).await? {
        if let (Some(d), None) = (made_settlement(&p, &so_far, next).await?, still_there(&p, so_far.positions).await?) {
            return positions_for(&p, d, &mut so_far, keep).await;
        }
        return Err(format!(
            "an earlier `chain deploy` made Settlement at {next:#x} and stopped before recording it; a second one would split the network. Record that one in the network's file by hand"
        ));
    }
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
    // Fees settle in USDC and stake in UNB (spec §41). Each is the network's own when its file names it, else the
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
    // What an earlier run made, read before anything is sent: a stand-in token or pool the network doesn't name, still
    // there, and the pool only while it trades the tokens this deploy uses.
    let usdc_kept = if want.usdc.is_none() { still_there(&p, so_far.usdc).await? } else { None };
    let unb_kept = if want.unb.is_none() { still_there(&p, so_far.unb).await? } else { None };
    let pool_kept = match (want.pool, want.usdc.or(usdc_kept), want.unb.or(unb_kept), still_there(&p, so_far.pool).await?) {
        (None, Some(u), Some(b), Some(a)) => {
            let pl = UnbPool::new(a, &p);
            let trades = (pl.usdc().call().await.map_err(|e| e.to_string())?, pl.unb().call().await.map_err(|e| e.to_string())?);
            (trades == (u, b)).then_some(a)
        }
        _ => None,
    };
    // A pool an earlier run seeded takes no seed again, so nothing is drawn for one.
    let seeded = pool_kept.is_some() && so_far.seeded;
    let seed_units = seed_units.filter(|_| !seeded);
    // The open values, checked before anything is sent.
    let (domain_deposit, witness_fee, minority_loss) = open.units(usdc_decimals)?;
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
    let usdc = match want.usdc.or(usdc_kept) {
        Some(a) => a,
        None => {
            let a = made("USDC", &crate::rpc::mined!(USDC::deploy_builder(&p, usdc_decimals), "deploy USDC"))?;
            so_far.usdc = Some(a);
            keep(&so_far)?;
            a
        }
    };
    let token = match want.unb.or(unb_kept) {
        Some(a) => a,
        None => {
            let a = made("UNB", &crate::rpc::mined!(UNB::deploy_builder(&p), "deploy UNB"))?;
            so_far.unb = Some(a);
            keep(&so_far)?;
            a
        }
    };
    let pool = match want.pool {
        Some(a) => a,
        None => {
            let pool = match pool_kept {
                Some(a) => a,
                None => {
                    let a = made("the pool", &crate::rpc::mined!(UnbPool::deploy_builder(&p, usdc, token), "deploy the pool"))?;
                    so_far.pool = Some(a);
                    so_far.seeded = false;
                    keep(&so_far)?;
                    a
                }
            };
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
                so_far.seeded = true;
                keep(&so_far)?;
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
    let me = p.default_signer_address();
    let nonce = p.get_transaction_count(me).pending().await.map_err(|e| e.to_string())?;
    // The route stakes, the domain proofs (R4.14, R4.15) and the bounties (spec §80, §84) all name the Settlement this
    // key deploys after them, and Settlement's constructor refuses any that names another. Bounties ship in every
    // deployment (owner, 4 November 2026: R8.11 decided).
    let made_before = [still_there(&p, so_far.stakes).await?, still_there(&p, so_far.domains).await?, still_there(&p, so_far.bounties).await?];
    let ([stakes, domains, bounties], next) = books_kept(made_before, so_far.next, me, nonce);
    (so_far.stakes, so_far.domains, so_far.bounties, so_far.next) = (stakes, domains, bounties, Some(next));
    keep(&so_far)?;
    let stakes = match stakes {
        Some(a) => a,
        None => {
            let a = made(
                "the route stakes",
                &crate::rpc::mined!(RouteStakes::deploy_builder(&p, next, EPOCH), "deploy the route stakes"),
            )?;
            so_far.stakes = Some(a);
            keep(&so_far)?;
            a
        }
    };
    let domains = match domains {
        Some(a) => a,
        None => {
            let a = made(
                "the domain proofs",
                &crate::rpc::mined!(
                    Domains::deploy_builder(&p, next, Bytes::from_static(&ROOT_ANCHORS), escrow_wait, EPOCH, domain_deposit, witness_fee, minority_loss),
                    "deploy the domain proofs"
                ),
            )?;
            so_far.domains = Some(a);
            keep(&so_far)?;
            a
        }
    };
    let bounties = match bounties {
        Some(a) => a,
        None => {
            let a = made("the bounties", &crate::rpc::mined!(Bounties::deploy_builder(&p, next, token), "deploy the bounties"))?;
            so_far.bounties = Some(a);
            keep(&so_far)?;
            a
        }
    };
    // Settlement goes only where the books expect it (`settlement_lands`).
    settlement_lands(me, p.get_transaction_count(me).pending().await.map_err(|e| e.to_string())?, next)?;
    let receipt = crate::rpc::mined!(
        LeanSettlement::deploy_builder(
            &p,
            usdc,
            token,
            EPOCH,
            UNBOND,
            platform,
            pool,
            identity,
            stakes,
            domains,
            bounties
        ),
        "deploy Settlement"
    );
    let settlement = made("Settlement", &receipt)?;
    // The domain proofs' constructor made the verifier.
    let dnssec = LeanSettlement::new(settlement, &p).dnssec().call().await.map_err(|e| format!("reading Settlement's DNSSEC verifier: {e}"))?;
    // Settlement's logs start in the block that made it.
    let block = receipt.block_number.ok_or("deploy Settlement: no block")?;
    let d = Deployment { usdc, usdc_decimals, unb: token, pool, settlement, dnssec, domains, escrow_wait, bounties: Some(bounties), positions: None, chain_id, block, code: code_hash() };
    positions_for(&p, d, &mut so_far, keep).await
}

/// The deployment an earlier run made at `settlement` and stopped before recording, as the chain names it, when every
/// book `so_far` records is the one it names: what a rerun finishes by making the route positions.
async fn made_settlement(p: &impl Provider, so_far: &Progress, settlement: Address) -> Result<Option<Deployment>, String> {
    let s = LeanSettlement::new(settlement, p);
    let e = |e: alloy::contract::Error| e.to_string();
    let (stakes, domains, bounties) = (s.stakes().call().await.map_err(e)?, s.domains().call().await.map_err(e)?, s.bounties().call().await.map_err(e)?);
    if Some(stakes) != so_far.stakes || Some(domains) != so_far.domains || Some(bounties) != so_far.bounties {
        return Ok(None);
    }
    let (Some(usdc), Some(block)) = (s.usdc().call().await.ok(), so_far.settled_at) else { return Ok(None) };
    let usdc_decimals = USDC::new(usdc, p).decimals().call().await.map_err(e)?;
    Ok(Some(Deployment {
        usdc,
        usdc_decimals,
        unb: s.unb().call().await.map_err(e)?,
        pool: s.pool().call().await.map_err(e)?,
        settlement,
        dnssec: s.dnssec().call().await.map_err(e)?,
        domains,
        escrow_wait: Domains::new(domains, p).escrowWait().call().await.map_err(e)?,
        bounties: Some(bounties),
        positions: None,
        chain_id: p.get_chain_id().await.map_err(|e| e.to_string())?,
        block,
        code: code_hash(),
    }))
}

/// Makes the route positions naming `d`'s Settlement (docs/STAKE-ROUTES.md rule 10), and answers the deployment with
/// them. Settlement is recorded first, so a run that stops here makes only the positions again.
async fn positions_for(
    p: &(impl Provider + WalletProvider<Wallet = crate::rpc::NodeWallet> + Clone),
    mut d: Deployment,
    so_far: &mut Progress,
    keep: &(dyn Fn(&Progress) -> Result<(), String> + Sync),
) -> Result<Deployment, String> {
    (so_far.next, so_far.settled_at) = (Some(d.settlement), Some(d.block));
    keep(so_far)?;
    let r = crate::rpc::mined!(RoutePositions::deploy_builder(p, d.settlement), "deploy the route positions");
    if !r.status() {
        return Err("deploying the route positions was reverted".into());
    }
    let a = r.contract_address.ok_or("deploying the route positions: no contract address")?;
    so_far.positions = Some(a);
    keep(so_far)?;
    d.positions = Some(a);
    Ok(d)
}

/// The contracts a network names, checked before anything is sent: each is a contract, a named pool's pair fills in
/// the tokens left out and must match the ones named, and a named UNB counts in 18 decimals, as the node counts UNB.
/// A named USDC may count in any: the deployment records its own (Arc's has 6).
pub(super) async fn named(p: &impl Provider, existing: &Existing) -> Result<Existing, String> {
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
    if existing.platform.is_none() {
        return Err(format!(
            "on {} a deploy never assumes the deploying key takes the platform share: Settlement fixes its recipient for good, and that key is a node's, online. Name a multisig with {}, or under `existing` in {}",
            net.name,
            existing_var(net, "platform"),
            home_network_file(net).display(),
        ));
    }
    Ok(())
}

/// What a deploy on a v4 pool needs besides its key: the USDC and UNB the key pairs, and no other pool named beside it.
pub(super) fn v4_guard(net: &arc::Network, existing: &Existing, v4: &V4Pool, seed: Option<PoolSeed>) -> Result<(Address, Address), String> {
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

/// Deploys the contracts every node on a live network shares, signed by the owner's key: Settlement, paying the platform
/// share to who `existing` names, else the owner (`platform_of`), on the USDC, UNB and pool the network's file names under `existing`, and a
/// stand-in for each it doesn't (test tokens whose faucets the owner then holds, a pool seeded with `seed`). Only the owner runs this, by
/// hand (`unbrowse-node chain deploy`); never when the network's file already names a Settlement on chain, since a
/// second one would split the network. Writes the owner's copy of the network's file, and returns where.
pub async fn deploy_shared(l: &Live, keys: &(dyn KeyStore + Sync), seed: Option<PoolSeed>, open: &OpenValues) -> Result<(PathBuf, NetworkFile), String> {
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
    let escrow = escrow_wait(file.escrow_wait)?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let read = ProviderBuilder::new().connect_http(l.rpc.clone());
    let mined = read.get_transaction_count(me).latest().await.map_err(|e| e.to_string())?;
    let pending = read.get_transaction_count(me).pending().await.map_err(|e| e.to_string())?;
    key_is_quiet(me, mined, pending)?;
    // What an earlier run of this deploy made, by this key on this chain; one of another key or chain is no use here.
    let asked = asked_of(&file.existing, v4.as_ref(), seed, escrow, open);
    let progress_at = deploying_path(l.net);
    let kept: Progress = store::read_json_strict(&progress_at, &unbrowse_files::DEPLOYING)?;
    let so_far = if kept.by == me && kept.chain_id == l.net.chain_id {
        if kept.asked != asked {
            return Err(format!(
                "{} records a deploy on {} asked with other values, still under way: run it again as it was asked (the same flags and variables), or move that file aside to start over",
                progress_at.display(),
                l.net.name
            ));
        }
        kept
    } else {
        Progress { by: me, chain_id: l.net.chain_id, asked, ..Default::default() }
    };
    let keep = |p: &Progress| store::write_json(&progress_at, &unbrowse_files::DEPLOYING, p);
    let d = deploy_as(signer, DEPLOY_GAS, &file.existing, v4.as_ref(), 18, seed, escrow, open, so_far, &keep).await?;
    file.network = l.net.name.into();
    file.chain_id = l.net.chain_id;
    file.deployment = Some(d);
    let path = home_network_file(l.net);
    store::write_json(&path, &unbrowse_files::NETWORK, &file)?;
    // The deployment is recorded, and with it everything made on the way.
    let _ = std::fs::remove_file(&progress_at);
    Ok((path, file))
}

/// A deploy as `Progress::asked` records it: everything the contracts are made with that the owner chooses.
pub(super) fn asked_of(existing: &Existing, v4: Option<&V4Pool>, seed: Option<PoolSeed>, escrow: u64, open: &OpenValues) -> String {
    format!("{existing:?} {v4:?} {seed:?} {escrow} {open:?}")
}

/// Whether `me` is free for a deploy: no write of its still pending (`pending` past `mined`). A deploy's contracts go
/// one after another from this key, and the books name the Settlement it makes after them (`books_kept`); a write in
/// flight says something else is writing with the key now (the node, running with it here or elsewhere), and its next
/// write would take a nonce the deploy counts on.
pub fn key_is_quiet(me: Address, mined: u64, pending: u64) -> Result<(), String> {
    if pending <= mined {
        return Ok(());
    }
    Err(format!(
        "{me:#x} has {} write{} still pending: something else is writing with this key, a node running with it perhaps. A deploy's contracts go one after another from this key alone: stop the other writer, let its writes land, and run `chain deploy` again",
        pending - mined,
        if pending - mined == 1 { "" } else { "s" }
    ))
}
