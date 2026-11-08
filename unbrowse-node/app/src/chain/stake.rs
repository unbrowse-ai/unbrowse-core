//! Stake on routes (R6.24 to R6.27, docs/STAKE-ROUTES.md).
//!
//! A wallet's UNB in Settlement (`unbOf`) is its stake on routes, stake cooling off a route included (`assigned`), and
//! what has cooled off and is free to withdraw or stake again (`freeUnbOf`). Stake comes from the builder's part of a
//! released bounty and from UNB the wallet stakes on routes it names; there is no bond to fill and nothing withheld
//! from claims (Lewis, 8 November 2026). Stake taken off a route stops earning at once and cools one epoch.

use alloy::primitives::{Address, FixedBytes, U256};
use alloy::providers::{Provider, WalletProvider};
use serde::Serialize;
use unbrowse_core::KeyStore;

use crate::rpc::ProviderBuilder;
use crate::store::{self};
use crate::sync::Locked;
use super::amounts::{unb_f, unb_units};
use super::gas::{as_signer, log, logs};
use super::listing::{entry_id};
use super::wallet::approve;
use super::{Chain, Deployment, EPOCH, LeanSettlement, RouteStakes, UNB, UNBOND, owner_signer, url};

/// The route stakes' books of this deployment (R6.24 to R6.27), from Settlement.
pub(crate) async fn stakes_of(p: &impl Provider, d: &Deployment) -> Result<Address, String> {
    if let Some(a) = fixed(d.settlement, "stakes") {
        return Ok(a);
    }
    let a = LeanSettlement::new(d.settlement, p).stakes().call().await.map_err(|e| e.to_string())?;
    keep_fixed(d.settlement, "stakes", a);
    Ok(a)
}

/// Addresses a deployment fixed when it was made (its route stakes, their checks), by Settlement and name: read once a
/// run, since nothing changes them, rather than on every pass that needs them.
static FIXED: std::sync::Mutex<Vec<(Address, &'static str, Address)>> = std::sync::Mutex::new(Vec::new());

pub(crate) fn fixed(settlement: Address, name: &'static str) -> Option<Address> {
    FIXED.locked().iter().find(|(s, n, _)| *s == settlement && *n == name).map(|(_, _, a)| *a)
}

pub(crate) fn keep_fixed(settlement: Address, name: &'static str, at: Address) {
    let mut all = FIXED.locked();
    if !all.iter().any(|(s, n, _)| *s == settlement && *n == name) {
        all.push((settlement, name, at));
    }
}

/// Stakes `amount` UNB on any route (R6.24): its own free UNB in Settlement first; the rest is a top-up from the wallet
/// (R6.23), which Settlement takes in the same write. Its weight is fixed at this wallet's first check of the route, or
/// now if it has checked it already (docs/STAKE-ROUTES.md rule 4). It counts
/// from the epoch close after this wallet's next check of the route (R6.27): a paid line on another identity's entry
/// there at its price, or a line its own entry served for another payer. The route is named as the node names it.
pub async fn stake_route(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str, amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let p = as_signer(signer).await?;
    let st = stakes_of(&p, &d).await?;
    approve(&p, d.settlement, d.unb, me, unb_units(amount)).await?;
    let tx = send!(RouteStakes::new(st, &p).stakeOn(route_key(route_id)?, unb_units(amount)), "staking on the route");
    store::remember_stake(route_id);
    log("Staked UNB on a route", "stake", None, &tx, Some("Stake counts from the epoch after this node checks or uses the route, and earns its share of all the route's contributor fees".into()));
    Ok(tx)
}

/// Takes `amount` UNB of stake off a route at once (R6.24): it stops counting now and cools for one epoch before it is
/// free (`release_route`); what it earned stays to collect.
pub async fn unstake_route(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str, amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let st = stakes_of(&p, &d).await?;
    let r = route_key(route_id)?;
    let tx = send!(RouteStakes::new(st, &p).unstakeFrom(r, unb_units(amount)), "taking stake off the route");
    log("Took stake off a route", "stake", None, &tx, Some(format!("It cools for {UNBOND} epoch, then the node frees it and pays it back to the wallet")));
    Ok(tx)
}

/// Frees stake taken off a route once it has cooled (R6.24): the wallet's own UNB is free to withdraw (`withdraw_unb`)
/// or stake again.
pub async fn release_route(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let st = stakes_of(&p, &d).await?;
    let tx = send!(RouteStakes::new(st, &p).release(route_key(route_id)?), "freeing cooled stake");
    log("Freed stake that had cooled", "stake", None, &tx, None);
    Ok(tx)
}

/// Collects what this wallet's stake earned from a route's pool (R6.26), paid in full, to withdraw at once
/// (`withdraw_earned`).
pub async fn collect_pool(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let tx = send!(LeanSettlement::new(d.settlement, &p).collectPool(route_key(route_id)?), "collecting from the route's pool");
    log("Collected from a route's pool", "claim", None, &tx, Some("Paid in full, in USDC: withdraw it with your other earnings".into()));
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
/// to collect, the epoch of its last check (zero: never, so its next check starts it counting; stake doesn't lapse,
/// spec §91), the entries its checks on the route went through, and stake taken off and cooling (R6.24 to R6.27).
#[derive(Clone, Default, Serialize)]
pub struct RouteStake {
    pub staked: f64,
    pub counts: bool,
    pub earned: f64,
    pub last_check: u64,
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
    Ok(RouteStake {
        staked: unb_f(v.staked),
        counts: v.counted,
        earned: d.usdc_f(v.earned),
        last_check: c.lastCheck,
        checked: checked_through(&p, &st, d.block, id, me).await?.iter().map(|e| format!("{e:#x}")).collect(),
        cooling: unb_f(c.cool),
        cool_until: c.coolUntil,
    })
}

/// The entries `who`'s checks on route `r` went through, from its `Checked` events and the record the stakes keep per
/// entry (spec §91): what a break report on the route reads (R8.36).
pub(super) async fn checked_through<P: Provider>(
    p: &P,
    st: &RouteStakes::RouteStakesInstance<&P>,
    from: u64,
    r: FixedBytes<32>,
    who: Address,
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
        if st.checkedAtOf(r, who, ev.entry).call().await.map_err(|e| e.to_string())? != 0 {
            out.push(ev.entry);
        }
    }
    Ok(out)
}

/// Whether a verifier should check `r` now (R6.27, R6.35, spec §91): one check is all stake needs, since checked stake
/// counts until it is taken off. A node checks only stake it has never checked (`last_check == 0`), and that check
/// fixes the stake's early weight (docs/STAKE-ROUTES.md rule 4); after that, checks come as a side effect of use, and
/// there is no refresh loop.
pub fn check_due(r: &RouteStake) -> bool {
    r.staked > 0.0 && r.last_check == 0 && !r.counts
}

/// The route an entry serves, by its key.
pub async fn entry_route(chain: &Chain, entry: FixedBytes<32>) -> Result<FixedBytes<32>, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    LeanSettlement::new(d.settlement, &p).entryRoute(entry).call().await.map_err(|e| e.to_string())
}

/// A route's pool as the route stakes have it: its counted stake, in UNB.
pub struct RoutePoolView {
    pub counted: f64,
}

pub async fn route_pool(chain: &Chain, route: FixedBytes<32>) -> Result<RoutePoolView, String> {
    let d = chain.deployed()?;
    let p = ProviderBuilder::new().connect_http(url());
    let v = RouteStakes::new(stakes_of(&p, &d).await?, &p).routePool(route).call().await.map_err(|e| e.to_string())?;
    Ok(RoutePoolView { counted: unb_f(v.counted) })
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

/// UNB this wallet holds unstaked and may stake on routes (R6.23, R6.24): its own liquid UNB in the wallet (`stakeOn`
/// pulls a top-up directly from it) plus its UNB in Settlement that is off every route (`freeUnbOf`).
pub async fn free_unb(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<f64, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let free = LeanSettlement::new(d.settlement, &p).freeUnbOf(me).call().await.map_err(|e| e.to_string())?;
    let unb_held = UNB::new(d.unb, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?;
    Ok(unb_f(free + unb_held))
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

/// Frees every route stake of this wallet's that has finished cooling (R6.24) and withdraws the wallet's own UNB that is
/// off its routes, with no word from the owner. Nothing while nothing has cooled or is free.
pub async fn withdraw_unb_due(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<Option<String>, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let read = ProviderBuilder::new().connect_http(url());
    let st_addr = stakes_of(&read, &d).await?;
    let st = RouteStakes::new(st_addr, &read);
    let now: u64 = st.epoch().call().await.map_err(|e| e.to_string())?;
    let mut cooled = Vec::new();
    for route in staked_routes(&read, st_addr, d.block, me).await? {
        let c = st.checkOf(route, me).call().await.map_err(|e| e.to_string())?;
        if !c.cool.is_zero() && c.coolUntil <= now {
            cooled.push(route);
        }
    }
    if !cooled.is_empty() {
        let p = as_signer(owner_signer(keys)?).await?;
        let st = RouteStakes::new(st_addr, &p);
        for route in cooled.iter() {
            send!(st.release(*route), "freeing cooled stake");
        }
    }
    let free = LeanSettlement::new(d.settlement, &read).freeUnbOf(me).call().await.map_err(|e| e.to_string())?;
    if free.is_zero() {
        return Ok(None);
    }
    withdraw_unb(chain, keys).await.map(Some)
}

/// Withdraws this wallet's own UNB that is off its routes: stake that cooled off them and was freed (R6.24). The cooling
/// was the wait, so there is no second one.
pub async fn withdraw_unb(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let s = LeanSettlement::new(d.settlement, &p);
    let free = s.freeUnbOf(me).call().await.map_err(|e| e.to_string())?;
    if free.is_zero() {
        return Err("none of this wallet's UNB is off its routes: take stake off a route (unstake_route) and let it cool one epoch first".into());
    }
    let tx = send!(s.withdrawUnb(free), "withdrawing UNB off the routes");
    log("Withdrew UNB that cooled off its routes", "stake", Some(unb_f(free)), &tx, None);
    Ok(tx)
}
