//! What the wallet earned, by where it came from (the owner, 1 Nov 2026: "show separately money earned from staking to
//! verify vs whatever they index themselves"):
//! - **from your routes**: the contributor share of the lines that paid this wallet's entries, less what each route's
//!   pool took of it (R6.25), and a skill's author share (R4.9);
//! - **from serving**: the serving share of lines that named this node as a server (R4.3);
//! - **from verifying**: what its stake earned from route pools (R6.26), collected and still to collect;
//! - **from delegating**: what its delegations earned after each verifier's commission (R6.30).
//!
//! Settlement vests each earner's take of a claim once, so one `Vesting` (and one `BondWithheld` while the bond is short)
//! covers every role a claim paid it in. A claim's take is split between roles by what each role was owed in that
//! transaction, read from its own `Claimed` and `Pooled` events with the contract's arithmetic, and a pool collection is
//! all verifying, or all delegating when the "route" it collects is a wallet's vault. A vesting tranche is withdrawable
//! once `VEST_EPOCHS` have passed, and withdrawn once a `VestedWithdrawn` came after that, since a withdrawal takes
//! everything vested: so each role's vesting, withdrawable and withdrawn sums are exact, and the roles add up to the
//! wallet's `vestingOf` and `vestedOf`.

use std::collections::{BTreeMap, HashMap};

use alloy::primitives::{Address, FixedBytes, U256};
use alloy::providers::Provider;
use alloy::sol_types::SolEvent;
use serde::Serialize;

use crate::chain::{self, Chain, LeanSettlement, RouteStakes};
use crate::chain::rpc::ProviderBuilder;

/// One role's earnings, in USDC.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Line {
    /// Credited to the wallet by claims or collections, all time: vested, withheld into the bond, or both.
    pub earned: f64,
    /// Of that, still vesting.
    pub vesting: f64,
    /// Vested and withdrawable now.
    pub withdrawable: f64,
    /// Already withdrawn to the wallet.
    pub withdrawn: f64,
    /// Withheld into the bond as UNB while the bond was short (R6.8): not USDC to withdraw.
    pub to_bond: f64,
    /// Earned on the chain and not yet collected (a route pool's or a vault's): collecting it vests it.
    pub uncollected: f64,
    /// Held with stake a fraud proof froze, until its vote ends (§73.5 item 6): paid back if the vote spares it,
    /// burned if not.
    pub held: f64,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Earnings {
    pub routes: Line,
    pub serving: Line,
    pub verifying: Line,
    pub delegating: Line,
    /// The wallet's own totals as Settlement keeps them, which the roles' vesting and withdrawable add up to.
    pub vesting: f64,
    pub withdrawable: f64,
}

/// What this wallet was owed as a contributor in one transaction, in USDC units.
#[derive(Default, Clone, Copy)]
struct Owed {
    routes: U256,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    Routes,
    Serving,
    Verifying,
    Delegating,
}

/// A vault's key as a pool collection names it: a wallet's address, left-padded (`collect_delegation`). Route keys are
/// hashes, so one with twelve zero bytes in front is a wallet.
fn is_vault(route: FixedBytes<32>) -> bool {
    route.0[..12].iter().all(|b| *b == 0)
}

/// The contributor's take of one claimed line, as `_claim` computes it: a skill's author share, or the contributor
/// share less what the route's pool took.
pub fn line_take(amount: U256, skill: bool, pooled: U256) -> U256 {
    if skill {
        amount * U256::from(90u8) / U256::from(100u8)
    } else {
        (amount * U256::from(55u8) / U256::from(100u8)).saturating_sub(pooled)
    }
}

/// A tranche's state at epoch `now`, with withdrawals made at epochs `outs` (sorted): vesting, withdrawable or
/// withdrawn.
pub fn tranche(e: u64, vest: u64, now: u64, outs: &[u64]) -> u8 {
    if e + vest > now {
        0
    } else if outs.iter().any(|w| *w >= e + vest) {
        2
    } else {
        1
    }
}

pub async fn read(chain: &Chain, me: Address) -> Result<Earnings, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(chain::url());
    let s = LeanSettlement::new(d.settlement, &p);
    let stakes = chain::stakes_of(&p, &d).await?;
    let st = RouteStakes::new(stakes, &p);
    let e = |x: alloy::contract::Error| x.to_string();
    let vest_epochs: u64 = s.VEST_EPOCHS().call().await.map_err(e)?;
    let length: u64 = s.epochLength().call().await.map_err(e)?;
    let now: u64 = s.epoch().call().await.map_err(e)?;
    let from = d.block;
    let sf = |sig: FixedBytes<32>| alloy::rpc::types::Filter::new().address(d.settlement).event_signature(sig);
    let mine = |sig: FixedBytes<32>| sf(sig).topic1(me.into_word());

    // What each transaction owed this wallet as a contributor, from its Claimed lines and the Pooled logs before each.
    let mut by_tx: HashMap<FixedBytes<32>, Vec<alloy::rpc::types::Log>> = HashMap::new();
    for l in chain::logs(&p, sf(LeanSettlement::Claimed::SIGNATURE_HASH), from, None).await? {
        if let Some(t) = l.transaction_hash {
            by_tx.entry(t).or_default().push(l);
        }
    }
    let mut pooled_by_tx: HashMap<FixedBytes<32>, Vec<(u64, FixedBytes<32>, U256)>> = HashMap::new();
    let pf = alloy::rpc::types::Filter::new().address(stakes).event_signature(RouteStakes::Pooled::SIGNATURE_HASH);
    for l in chain::logs(&p, pf, from, None).await? {
        let (Some(t), Some(i)) = (l.transaction_hash, l.log_index) else { continue };
        if let Ok(ev) = RouteStakes::Pooled::decode_log(&l.inner) {
            pooled_by_tx.entry(t).or_default().push((i, ev.route, ev.amount));
        }
    }
    let mut entries: HashMap<FixedBytes<32>, (Address, bool, FixedBytes<32>)> = HashMap::new();
    let mut owed: HashMap<FixedBytes<32>, Owed> = HashMap::new();
    for (tx, lines) in by_tx.iter_mut() {
        lines.sort_by_key(|l| l.log_index);
        let mut prev = None;
        for l in lines.iter() {
            let Ok(ev) = LeanSettlement::Claimed::decode_log(&l.inner) else { continue };
            let idx = l.log_index.unwrap_or(0);
            #[allow(clippy::map_entry)] // the value is read from the chain between the check and the insert
            if !entries.contains_key(&ev.entryId) {
                let en = s.entry(ev.entryId).call().await.map_err(e)?;
                let route = s.entryRoute(ev.entryId).call().await.map_err(e)?;
                entries.insert(ev.entryId, (en.contributor, en.domainHash.is_zero(), route));
            }
            let (contributor, skill, route) = entries[&ev.entryId];
            if contributor == me {
                let took = pooled_by_tx
                    .get(tx)
                    .map(|ps| ps.iter().filter(|(i, r, _)| *r == route && *i < idx && prev.is_none_or(|p| *i > p)).fold(U256::ZERO, |t, (_, _, a)| t + *a))
                    .unwrap_or_default();
                owed.entry(*tx).or_default().routes += line_take(ev.amount, skill, took);
            }
            prev = Some(idx);
        }
    }

    // Pool collections: verifying, or delegating for a vault.
    let mut collected: HashMap<FixedBytes<32>, Role> = HashMap::new();
    for l in chain::logs(&p, mine(LeanSettlement::PoolCollected::SIGNATURE_HASH), from, None).await? {
        let Ok(ev) = LeanSettlement::PoolCollected::decode_log(&l.inner) else { continue };
        if let Some(t) = l.transaction_hash {
            collected.insert(t, if is_vault(ev.route) { Role::Delegating } else { Role::Verifying });
        }
    }

    // Each transaction's take for this wallet: vested and withheld.
    let mut vested: BTreeMap<FixedBytes<32>, Vec<(u64, U256)>> = BTreeMap::new();
    for l in chain::logs(&p, mine(LeanSettlement::Vesting::SIGNATURE_HASH), from, None).await? {
        let (Ok(ev), Some(t)) = (LeanSettlement::Vesting::decode_log(&l.inner), l.transaction_hash) else { continue };
        vested.entry(t).or_default().push((ev.epoch, ev.amount));
    }
    let mut withheld: HashMap<FixedBytes<32>, U256> = HashMap::new();
    for l in chain::logs(&p, mine(LeanSettlement::BondWithheld::SIGNATURE_HASH), from, None).await? {
        let (Ok(ev), Some(t)) = (LeanSettlement::BondWithheld::decode_log(&l.inner), l.transaction_hash) else { continue };
        *withheld.entry(t).or_default() += ev.usdcWithheld;
    }
    let mut outs = Vec::new();
    for l in chain::logs(&p, mine(LeanSettlement::VestedWithdrawn::SIGNATURE_HASH), from, None).await? {
        if let Some(n) = l.block_number {
            if let Ok(Some(b)) = p.get_block_by_number(n.into()).await {
                outs.push(b.header.timestamp / length);
            }
        }
    }
    outs.sort();

    let mut out = Earnings::default();
    let txs: std::collections::BTreeSet<FixedBytes<32>> = vested.keys().chain(withheld.keys()).copied().collect();
    for t in txs {
        let tranches = vested.get(&t).cloned().unwrap_or_default();
        let held_back = withheld.get(&t).copied().unwrap_or_default();
        let take = tranches.iter().fold(held_back, |a, (_, x)| a + *x);
        if take.is_zero() {
            continue;
        }
        // The roles this take paid, and their parts of it.
        let parts: Vec<(Role, U256)> = match collected.get(&t) {
            Some(r) => vec![(*r, take)],
            None => {
                let routes = owed.get(&t).map(|o| o.routes.min(take)).unwrap_or_default();
                vec![(Role::Routes, routes), (Role::Serving, take - routes)]
            }
        };
        for (role, part) in parts {
            if part.is_zero() {
                continue;
            }
            let line = match role {
                Role::Routes => &mut out.routes,
                Role::Serving => &mut out.serving,
                Role::Verifying => &mut out.verifying,
                Role::Delegating => &mut out.delegating,
            };
            // A role's share of the take, applied to each tranche and to what was withheld, as a fraction of units.
            let share = |x: U256| d.usdc_f(x * part / take);
            line.earned += d.usdc_f(part);
            line.to_bond += share(held_back);
            for (ep, amount) in &tranches {
                match tranche(*ep, vest_epochs, now, &outs) {
                    0 => line.vesting += share(*amount),
                    1 => line.withdrawable += share(*amount),
                    _ => line.withdrawn += share(*amount),
                }
            }
        }
    }

    // Still to collect, and held: from each route this wallet staked on, and each wallet it delegated to.
    for r in chain::staked_routes(&p, stakes, from, me).await? {
        let v = st.stakeOf(r, me).call().await.map_err(e)?;
        out.verifying.uncollected += d.usdc_f(v.earned);
        let n = st.proofsOn(r, FixedBytes::ZERO).call().await.map_err(e)?.count;
        for k in 1..=n {
            let f = st.frozenOf(r, k, me).call().await.map_err(e)?;
            out.verifying.held += d.usdc_f(f.held);
        }
    }
    let df = alloy::rpc::types::Filter::new().address(stakes).event_signature(RouteStakes::Delegated::SIGNATURE_HASH).topic1(me.into_word());
    let mut seen = std::collections::HashSet::new();
    for l in chain::logs(&p, df, from, None).await? {
        let Ok(ev) = RouteStakes::Delegated::decode_log(&l.inner) else { continue };
        if seen.insert(ev.wallet) {
            out.delegating.uncollected += d.usdc_f(st.positionOf(ev.wallet, me).call().await.map_err(e)?.earned);
        }
    }
    out.vesting = d.usdc_f(s.vestingOf(me).call().await.map_err(e)?);
    out.withdrawable = d.usdc_f(s.vestedOf(me).call().await.map_err(e)?);
    Ok(out)
}

/// `collect_earnings`: collects everything still to collect, from each route this wallet's stake earned on and each
/// wallet it delegated to, as one tap does in the window. Each collection vests like a claim. Answers the transactions.
pub async fn collect_all(chain: &Chain, keys: &(dyn unbrowse_core::KeyStore + Sync)) -> Result<Vec<String>, String> {
    let d = chain.deployed()?;
    let me = chain::owner_address(keys)?;
    let p = ProviderBuilder::new().connect_http(chain::url());
    let stakes = chain::stakes_of(&p, &d).await?;
    let st = RouteStakes::new(stakes, &p);
    let mut txs = Vec::new();
    for r in chain::staked_routes(&p, stakes, d.block, me).await? {
        if !st.stakeOf(r, me).call().await.map_err(|e| e.to_string())?.earned.is_zero() {
            txs.push(chain::collect_pool(chain, keys, &format!("{r:#x}")).await?);
        }
    }
    let df = alloy::rpc::types::Filter::new().address(stakes).event_signature(RouteStakes::Delegated::SIGNATURE_HASH).topic1(me.into_word());
    let mut seen = std::collections::HashSet::new();
    for l in chain::logs(&p, df, d.block, None).await? {
        let Ok(ev) = RouteStakes::Delegated::decode_log(&l.inner) else { continue };
        if seen.insert(ev.wallet) && !st.positionOf(ev.wallet, me).call().await.map_err(|e| e.to_string())?.earned.is_zero() {
            txs.push(chain::collect_delegation(chain, keys, &format!("{:#x}", ev.wallet)).await?);
        }
    }
    Ok(txs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The contributor's take is the contract's: 55% less the pool's part, or a skill author's 90%, in whole units.
    #[test]
    fn a_lines_take_is_the_contracts_arithmetic() {
        let u = |x: u64| U256::from(x);
        assert_eq!(line_take(u(10_000), false, u(0)), u(5_500));
        assert_eq!(line_take(u(10_000), false, u(1_650)), u(3_850), "the pool took its 30% of the 55%");
        assert_eq!(line_take(u(10_001), false, u(0)), u(5_500), "rounded down, as Solidity divides");
        assert_eq!(line_take(u(10_000), true, u(0)), u(9_000), "a skill's author");
    }

    /// A tranche vests for VEST_EPOCHS, and a withdrawal at or after it matured takes it.
    #[test]
    fn a_tranche_is_vesting_withdrawable_or_withdrawn() {
        assert_eq!(tranche(10, 14, 23, &[]), 0);
        assert_eq!(tranche(10, 14, 24, &[]), 1);
        assert_eq!(tranche(10, 14, 30, &[20]), 1, "a withdrawal before it matured didn't take it");
        assert_eq!(tranche(10, 14, 30, &[24]), 2);
    }

    #[test]
    fn a_vault_is_a_padded_wallet() {
        assert!(is_vault(Address::repeat_byte(7).into_word()));
        assert!(!is_vault(alloy::primitives::keccak256(b"unbrowse/entry/r")));
    }
}
