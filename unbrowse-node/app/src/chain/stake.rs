//! The bond, route stakes and delegation, and leaving the network.
//!
//! A wallet's bond is exactly the UNB it has staked on routes, own and delegated, stake cooling off a route included
//! (R6.3, R6.24, spec §85). It starts at zero and has no price. It fills only as stake: the builder's part of a released
//! bounty, half of every claim of a wallet that lists (withheld, swapped and staked on the claim's routes), and top-ups
//! and delegation the wallet stakes on routes it names. Withholding has no target, so it applies to every claim.

use super::*;

/// The route stakes' books of this deployment (R6.24 to R6.27), from Settlement.
pub(crate) async fn stakes_of(p: &impl Provider, d: &Deployment) -> Result<Address, String> {
    if let Some(a) = fixed(d.settlement, "stakes") {
        return Ok(a);
    }
    let a = LeanSettlement::new(d.settlement, p).stakes().call().await.map_err(|e| e.to_string())?;
    keep_fixed(d.settlement, "stakes", a);
    Ok(a)
}

/// Addresses a deployment fixed when it was made (its route stakes, their court), by Settlement and name: read once a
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

/// Stakes `amount` UNB on any route (R6.24): UNB delegated to this wallet and not yet staked, and its own UNB out of
/// the bond, first; the rest is a top-up from the wallet (R6.23), which Settlement takes in the same write. It counts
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
    log("Staked UNB on a route", "bond", None, &tx, Some(format!("Stake counts from the epoch after this node checks or uses the route (ongoing checks come from frequent/recent users)")));
    Ok(tx)
}

/// Takes `amount` UNB of stake off a route at once (R6.24): it stops counting now and cools for the unbonding delay,
/// still reachable by a fraud proof about the route, before it is free (`release_route`); what it earned stays.
pub async fn unstake_route(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str, amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let st = stakes_of(&p, &d).await?;
    let tx = send!(RouteStakes::new(st, &p).unstakeFrom(route_key(route_id)?, unb_units(amount)), "taking stake off the route");
    log("Took stake off a route", "bond", None, &tx, Some("It cools for the unbonding delay, still your bond, then leaves it: the node frees it and pays it back to the wallet".into()));
    Ok(tx)
}

/// Frees stake taken off a route once it has cooled: it leaves the bond (R6.24), and the wallet's own UNB is free to
/// withdraw (`unbond`) or stake again.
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
pub(super) async fn checked_through<P: Provider>(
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
/// Spec §90: no repeated refresh-check loop. A node only runs an initial check when stake was placed on a route the
/// wallet has never checked yet (`r.lapse == 0`); ongoing checks come as a side effect of active/passive use by
/// frequent and recent users who stake on routes that work.
pub fn check_due(r: &RouteStake, _epoch: u64, _expected: f64, _price: f64) -> bool {
    r.staked > 0.0 && r.lapse == 0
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

/// UNB this wallet holds unstaked and may stake on routes (R6.23, R6.24, spec §§85, 89): its own liquid UNB in the
/// wallet (`stakeOn` pulls a top-up directly from it) plus any unassigned bond on legacy deployments.
pub async fn free_bond(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<f64, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let b = LeanSettlement::new(d.settlement, &p).bondOf(me).call().await.map_err(|e| e.to_string())?;
    let delegated = RouteStakes::new(stakes_of(&p, &d).await?, &p).delegated(me).call().await.map_err(|e| e.to_string())?;
    let unb_held = UNB::new(d.unb, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?;
    Ok(unb_f((b.filled + delegated).saturating_sub(b.bond) + unb_held))
}

// ── delegation (R6.30)

/// Delegates `amount` UNB from this wallet to `wallet`, any wallet with an identity (R6.30), for shares of its vault:
/// the UNB counts in that wallet's bond once it stakes it on a route, and this wallet is paid `1 − κ` of its pool
/// earnings in proportion of delegated stake to its whole bond. No bond is needed to receive it.
pub async fn delegate(chain: &Chain, keys: &(dyn KeyStore + Sync), wallet: &str, amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let w: Address = wallet.parse().map_err(|_| format!("not a wallet: {wallet}"))?;
    // The identity the contract checks speaks for the wallet: its ERC-8004 agentId, or on a chain with none, the wallet.
    let agent_id = match crate::erc8004::registry_of(chain) {
        Some(_) => crate::erc8004::identity_of(chain, w).await?.ok_or_else(|| format!("{wallet} has no identity on this chain to delegate to"))?,
        None => format!("{w:#x}"),
    };
    let p = as_signer(owner_signer(keys)?).await?;
    let st = stakes_of(&p, &d).await?;
    let units = unb_units(amount);
    // What the wallet's stake earned before now is split first (R6.30): the delegation names every route it ever staked
    // on, in ascending order, as the contract takes them, so all of its counting stake is covered.
    let mut routes = staked_routes(&p, st, d.block, w).await?;
    routes.sort();
    send!(UNB::new(d.unb, &p).approve(st, units), "approving UNB for the delegation");
    let tx = send!(RouteStakes::new(st, &p).delegate(w, agent_id, units, routes), "delegating UNB");
    log(&format!("Delegated UNB to {wallet}"), "bond", Some(amount), &tx, Some("It counts in that wallet's bond once staked on a route; taking it out waits the unbonding delay".into()));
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

/// Leaves the network (R6.14): every route stake of this wallet's taken off first (R6.24), where it cools, then
/// `leave()`, which takes its entries out of the live set. The stake leaves the bond `claims.unbond` epochs from now,
/// and the claim loop frees it and pays the wallet's own UNB back then (`unbond_due`). Stake frozen by a fraud proof
/// can't be taken off until the vote decides it, so leaving waits for that. Returns the transaction and the epoch the
/// stake has cooled by.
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
    let back = s.epoch().call().await.map_err(|e| e.to_string())? + UNBOND;
    log("Left the network", "bond", None, &tx, Some(format!("Your routes are out of the live set and your stake is cooling off them: it leaves the bond in epoch {back}, {UNBOND} epochs from now, and the node pays it back then")));
    Ok((tx, back))
}

/// Frees every route stake of this wallet's that has finished cooling, so it leaves the bond (R6.24), and withdraws
/// the wallet's own UNB out of the bond, with no word from the owner. Nothing while nothing has cooled or is free.
pub async fn unbond_due(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<Option<String>, String> {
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
    let b = LeanSettlement::new(d.settlement, &read).bondOf(me).call().await.map_err(|e| e.to_string())?;
    if cooled.is_empty() && b.filled <= b.own {
        return Ok(None);
    }
    let mut freed = None;
    if !cooled.is_empty() {
        let p = as_signer(owner_signer(keys)?).await?;
        let st = RouteStakes::new(st_addr, &p);
        for route in cooled {
            freed = Some(send!(st.release(route), "freeing cooled stake"));
        }
        // Stake that cooled may have stood on UNB delegated to this wallet, which goes back to its vault, not to the
        // wallet: then nothing of its own is free, and freeing was the whole of it.
        let b = LeanSettlement::new(d.settlement, &read).bondOf(me).call().await.map_err(|e| e.to_string())?;
        if b.filled <= b.own {
            return Ok(freed);
        }
    }
    unbond(chain, keys).await.map(Some)
}

/// Withdraws this wallet's own UNB that is out of its bond: stake that cooled off its routes and was freed (R6.24). The
/// cooling was the wait, so there is no second one.
pub async fn unbond(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let s = LeanSettlement::new(d.settlement, &p);
    let b = s.bondOf(me).call().await.map_err(|e| e.to_string())?;
    let free = b.filled.saturating_sub(b.own);
    if free.is_zero() {
        return Err("nothing of this wallet's is out of its bond: take stake off a route (unstake_route) and let it cool first".into());
    }
    let tx = send!(s.unbond(free), "withdrawing UNB out of the bond");
    log("Withdrew UNB that left the bond", "bond", Some(unb_f(free)), &tx, None);
    Ok(tx)
}
