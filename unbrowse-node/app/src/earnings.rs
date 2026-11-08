//! What the wallet earned, by where it came from (the owner, 1 Nov 2026: "show separately money earned from staking to
//! verify vs whatever they index themselves"). A lister is paid nothing for its entries: a route line's whole
//! contributor share goes to its route's pool (docs/STAKE-ROUTES.md rule 1), so whatever a wallet indexes it earns from
//! as the stake on those routes, like any other staker. So a wallet earns:
//! - **from serving**: the serving share of lines that named this node as a server (R4.3);
//! - **from staking**: what its stake earned from route pools (R6.26), collected and still to collect;
//! - **from positions**: what the stake positions it holds earned (`RoutePositions`, rule 10), collected and still to
//!   collect.
//!
//! Settlement pays every earning in full, in USDC, into `earnedOf`, withdrawn at once (`withdrawEarned`): nothing vests
//! and nothing is withheld. A pool collection is announced (`PoolCollected`) and a withdrawal too (`EarnedWithdrawn`);
//! a serving share is credited inside the claim with no event of its own, so serving is what the wallet was credited
//! in all (what it holds now plus what it withdrew) less what it collected from pools. A position pays its holder
//! directly from its own wallet (`Collected`), never through the holder's `earnedOf`.

use std::collections::HashMap;

use alloy::primitives::{Address, FixedBytes, U256};
use alloy::providers::Provider;
use alloy::sol_types::SolEvent;
use serde::Serialize;

use crate::chain::{self, Chain, LeanSettlement, RoutePositions, RouteStakes};
use crate::rpc::ProviderBuilder;

/// One source's earnings, in USDC.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Line {
    /// Credited to the wallet, all time.
    pub earned: f64,
    /// Earned on the chain and not yet collected (a route pool's, or a position's): collecting it pays it.
    pub uncollected: f64,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Earnings {
    pub serving: Line,
    pub staking: Line,
    pub positions: Line,
    /// What Settlement holds for the wallet to withdraw now (`earnedOf`), and what it has withdrawn, all time.
    pub withdrawable: f64,
    pub withdrawn: f64,
}

/// The contributor share of a claimed line, which goes whole to the line's route's pool (rule 1), as `_claim` computes
/// it: 55% of the amount, rounded down.
pub fn pooled_part(amount: U256) -> U256 {
    amount * U256::from(chain::SPLIT.contributor) / U256::from(100u8)
}

/// Who held an entry's credit at `at` (block, log index), from its `credits` in the order made: the last one at or
/// before it. None for a line older than any credit read.
fn credit_at(credits: &[((u64, u64), Address)], at: (u64, u64)) -> Option<Address> {
    credits.iter().rev().find(|(when, _)| *when <= at).map(|(_, who)| *who)
}

/// One claimed line: the entry's contributor when it was claimed, and the contributor share it paid into its route's
/// pool ([`pooled_part`]). The contributor is paid none of it: credit only names who built an entry.
pub struct Take {
    pub contributor: Address,
    pub pooled: U256,
}

/// Every claimed line of `d` since it was deployed, with the entry's contributor then: the one reading of what an
/// identity's entries were used for that the Wallet screen and the leaderboard show.
pub async fn takes(p: &impl Provider, d: &chain::Deployment) -> Result<Vec<Take>, String> {
    let s = LeanSettlement::new(d.settlement, p);
    let e = |x: alloy::contract::Error| x.to_string();
    let sf = alloy::rpc::types::Filter::new().address(d.settlement).event_signature(LeanSettlement::Claimed::SIGNATURE_HASH);
    let mut contributors: HashMap<FixedBytes<32>, Address> = HashMap::new();
    let credits = chain::credit_history(p, d).await?;
    let mut out = Vec::new();
    for l in chain::logs(p, sf, d.block, None).await? {
        let Ok(ev) = LeanSettlement::Claimed::decode_log(&l.inner) else { continue };
        #[allow(clippy::map_entry)] // the value is read from the chain between the check and the insert
        if !contributors.contains_key(&ev.entryId) {
            contributors.insert(ev.entryId, s.entry(ev.entryId).call().await.map_err(e)?.contributor);
        }
        // Whoever held the credit then: a credit that moved since doesn't move what was claimed.
        let at = (l.block_number.unwrap_or(0), l.log_index.unwrap_or(0));
        let contributor = credits.get(&ev.entryId).and_then(|c| credit_at(c, at)).unwrap_or(contributors[&ev.entryId]);
        out.push(Take { contributor, pooled: pooled_part(ev.amount) });
    }
    Ok(out)
}

pub async fn of(chain: &Chain, me: Address) -> Result<Earnings, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(chain::url());
    let s = LeanSettlement::new(d.settlement, &p);
    let stakes = chain::stakes_of(&p, &d).await?;
    let st = RouteStakes::new(stakes, &p);
    let e = |x: alloy::contract::Error| x.to_string();
    let mine = |sig: FixedBytes<32>| alloy::rpc::types::Filter::new().address(d.settlement).event_signature(sig).topic1(me.into_word());

    let mut out = Earnings::default();
    let mut collected = U256::ZERO;
    for l in chain::logs(&p, mine(LeanSettlement::PoolCollected::SIGNATURE_HASH), d.block, None).await? {
        if let Ok(ev) = LeanSettlement::PoolCollected::decode_log(&l.inner) {
            collected += ev.amount;
        }
    }
    let mut withdrawn = U256::ZERO;
    for l in chain::logs(&p, mine(LeanSettlement::EarnedWithdrawn::SIGNATURE_HASH), d.block, None).await? {
        if let Ok(ev) = LeanSettlement::EarnedWithdrawn::decode_log(&l.inner) {
            withdrawn += ev.amount;
        }
    }
    let holds = s.earnedOf(me).call().await.map_err(e)?;
    out.staking.earned = d.usdc_f(collected);
    out.serving.earned = d.usdc_f((holds + withdrawn).saturating_sub(collected));
    out.withdrawable = d.usdc_f(holds);
    out.withdrawn = d.usdc_f(withdrawn);
    for r in chain::staked_routes(&p, stakes, d.block, me).await? {
        out.staking.uncollected += d.usdc_f(st.stakeOf(r, me).call().await.map_err(e)?.earned);
    }

    // The positions this wallet holds, and what positions paid it, whichever it held then.
    if let Some(at) = d.positions {
        let f = alloy::rpc::types::Filter::new().address(at).event_signature(RoutePositions::Collected::SIGNATURE_HASH).topic2(me.into_word());
        for l in chain::logs(&p, f, d.block, None).await? {
            if let Ok(ev) = RoutePositions::Collected::decode_log(&l.inner) {
                out.positions.earned += d.usdc_f(ev.paid);
            }
        }
        // Not yet paid: each held position's fees not yet collected, and what its wallet holds.
        out.positions.uncollected = chain::positions_of(chain, me).await?.iter().map(|p| p.uncollected + p.earned).sum();
    }
    Ok(out)
}

/// `collect_earnings`: collects everything still to collect, from each route this wallet's stake earned on and each
/// position it holds, as one tap does in the window. Each is paid in full at once. Answers the transactions.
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
    txs.extend(chain::collect_positions(chain, keys).await?);
    Ok(txs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A credit that moves leaves past lines with whoever held it when they were claimed, and a line claimed in the same
    /// transaction as its entry's first credit is that credit's.
    #[test]
    fn a_line_stays_with_whoever_held_the_credit_when_it_paid() {
        let (first, second) = (Address::repeat_byte(1), Address::repeat_byte(2));
        let credits = [((10, 3), first), ((50, 0), second)];
        assert_eq!(credit_at(&credits, (10, 4)), Some(first), "shown and claimed in one transaction");
        assert_eq!(credit_at(&credits, (49, 9)), Some(first), "before the credit moved");
        assert_eq!(credit_at(&credits, (50, 1)), Some(second), "after it");
        assert_eq!(credit_at(&credits, (9, 0)), None, "older than any credit read");
    }

    /// A line's whole contributor share goes to its route's pool, as the contract divides it.
    #[test]
    fn a_lines_pool_part_is_the_contracts_arithmetic() {
        let u = |x: u64| U256::from(x);
        assert_eq!(pooled_part(u(10_000)), u(5_500));
        assert_eq!(pooled_part(u(10_001)), u(5_500), "rounded down, as Solidity divides");
    }
}
