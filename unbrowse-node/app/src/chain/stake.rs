//! The bond, route stakes, and leaving the network.
//!
//! A wallet's bond is exactly its own UNB staked on routes, stake cooling off a route included (R6.3, R6.24, spec §85).
//! It starts at zero and has no price. It fills only as stake: the builder's part of a released bounty, half of every
//! claim of a wallet that lists (withheld, swapped and staked on the claim's routes), and top-ups the wallet stakes on
//! routes it names. Withholding has no target, so it applies to every claim.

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

/// Records `at` as the deployment's `name`, over anything kept before: what the deployment check verified is the word.
pub(crate) fn pin_fixed(settlement: Address, name: &'static str, at: Address) {
    let mut all = FIXED.locked();
    all.retain(|(s, n, _)| !(*s == settlement && *n == name));
    all.push((settlement, name, at));
}

pub(crate) fn keep_fixed(settlement: Address, name: &'static str, at: Address) {
    let mut all = FIXED.locked();
    if !all.iter().any(|(s, n, _)| *s == settlement && *n == name) {
        all.push((settlement, name, at));
    }
}

/// Stakes `amount` UNB on any route (R6.24): its own UNB out of the bond first; the rest is a top-up from the wallet (R6.23), which Settlement takes in the same write. It counts
/// from the epoch close after this wallet's next check of the route (R6.27): a paid line on another identity's entry
/// there at its price, or a line its own entry served for another payer. The route is named as the node names it.
pub async fn stake_route(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str, amount: f64) -> Result<String, String> {
    stake_for(chain, keys, route_id, amount, None).await
}

/// What a stake on `route_id` is kept under while it is out (`inflight`): one a route, whatever the route was called.
pub fn stake_key(route_id: &str) -> Result<String, String> {
    Ok(format!("{STAKE_KEY}{:#x}", route_key(route_id)?))
}

/// What every kept stake's key starts with; the route's key follows.
pub const STAKE_KEY: &str = "stake ";

/// `stake_route` for a book that counts the stake (`book` says how, `autostake`): its record stays until that book is
/// kept, and whoever asked lets it go (`inflight::done`). The chain takes a second stake as a second, and undoing one
/// takes `claims.unbond` epochs, so nothing is sent while an earlier stake on the route may still land.
pub async fn stake_for(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str, amount: f64, book: Option<String>) -> Result<String, String> {
    use crate::inflight::{self, Settled};
    let d = chain.deployed()?;
    let signer = owner_signer(keys)?;
    let me = signer.address();
    let p = as_signer(signer).await?;
    let st = stakes_of(&p, &d).await?;
    let key = stake_key(route_id)?;
    match inflight::settle(&p, &key).await? {
        Settled::Clear => {}
        Settled::Waiting(s) => return Err(format!("an earlier stake of {} UNB on this route ({:#x}) isn't mined yet, so nothing more was sent: the node looks at it again each pass", s.amount, s.tx)),
        // The stake pass counts it, and the route is clear after that.
        Settled::Landed(s, _) if s.book.is_some() => return Err(format!("an earlier stake of {} UNB on this route ({:#x}) landed and isn't counted yet, so nothing more was sent: the next pass counts it", s.amount, s.tx)),
        Settled::Landed(s, r) => {
            let tx = tx_hash(&r);
            staked(route_id, &tx)?;
            inflight::done(&key)?;
            // Asked again for what already went on, this is that stake.
            if s.amount == amount && book.is_none() {
                return Ok(tx);
            }
        }
    }
    // A stake must not go twice: where it can't be signed, nothing is sent for it, its allowance included.
    crate::rpc::once_allowed()?;
    approve(&p, &d, d.settlement, d.unb, me, unb_units(amount)).await?;
    let books = RouteStakes::new(st, &p);
    let call = books.stakeOn(route_key(route_id)?, unb_units(amount));
    // What a stake changes: the wallet's stake on the route.
    let watch = (st, books.stakeOf(route_key(route_id)?, me).calldata().clone());
    let sent: Result<_, String> = async { Ok(crate::rpc::once!(call, &key, amount, book.clone(), watch, "staking on the route")) }.await;
    // Whatever the stake didn't pull goes back, once the chain has said what became of it; a write that may still land
    // keeps the allowance it needs, which is the stake's amount and no more.
    if sent.as_ref().err().is_none_or(|e| !crate::rpc::unsettled(e)) {
        take_back_allowance(&p, d.settlement, d.unb, me).await?;
    } else {
        // The stake may still land and pull it; the allowance is owed back all the same, before the next.
        note_pending_reset(d.settlement, d.unb, "the stake it was for may still land")?;
    }
    let receipt = sent?;
    if !receipt.status() {
        return Err("staking on the route was reverted".into());
    }
    let tx = tx_hash(&receipt);
    // A list that can't be kept leaves the record, so the next pass adds the route: the verifier reads only this list.
    staked(route_id, &tx).map_err(|e| format!("the stake went on ({tx}), and the route can't be added to the staked list yet: {e}"))?;
    if book.is_none() {
        inflight::done(&key)?;
    }
    Ok(tx)
}

/// Freezes this wallet's stake on `r` when the route's latest proof reaches it, and says so. Any write of the wallet's
/// own on the route judges it first (`RoutePool._own`), so `unstakeFrom` would freeze the stake and then find none to
/// take off: it reverts `OverStake`, the freeze goes with it, and the owner is told nothing that helps. Registering first
/// makes the freeze stand. Answers whether it froze anything.
async fn freeze_first<P: Provider + WalletProvider<Wallet = crate::rpc::NodeWallet> + Clone>(st: &RouteStakes::RouteStakesInstance<&P>, r: FixedBytes<32>, me: Address) -> Result<bool, String> {
    let k = st.proofsOn(r, FixedBytes::ZERO).call().await.map_err(|e| e.to_string())?.count;
    if k == 0 || !st.frozenOf(r, k, me).call().await.map_err(|e| e.to_string())?.pending {
        return Ok(false);
    }
    send!(st.register(r, me, k), "freezing stake a fraud proof reaches");
    Ok(true)
}

/// What follows a stake that landed: the route joins the list the verifier checks, and the owner sees it.
pub(crate) fn staked(route_id: &str, tx: &str) -> Result<(), String> {
    store::remember_stake(route_id)?;
    log("Staked UNB on a route", "bond", None, tx, Some("Stake counts from the epoch after this node checks or uses the route (ongoing checks come from frequent/recent users)".into()));
    Ok(())
}

/// Takes `amount` UNB of stake off a route at once (R6.24): it stops counting now and cools for the unbonding delay,
/// still reachable by a fraud proof about the route, before it is free (`release_route`); what it earned stays.
pub async fn unstake_route(chain: &Chain, keys: &(dyn KeyStore + Sync), route_id: &str, amount: f64) -> Result<String, String> {
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let st = stakes_of(&p, &d).await?;
    let r = route_key(route_id)?;
    if freeze_first(&RouteStakes::new(st, &p), r, me).await? {
        return Err("a fraud proof about this route reaches this stake: it is frozen until the vote decides it, and the node settles it then".into());
    }
    let tx = send!(RouteStakes::new(st, &p).unstakeFrom(r, unb_units(amount)), "taking stake off the route");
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

/// Swaps and stakes this wallet's withheld USDC that waits (R6.9). When a claim's own swap can't be made (a pool too
/// thin for the impact limit, or with nothing to sell), the withheld half isn't paid out: it waits in Settlement as USDC
/// for the claim's routes until the wallet has it swapped (`stakeHeld`), a capped slice of the pool at a time, and
/// staked there, where it earns from the route's pool. Runs with the claims. `None` when nothing waits or the pool
/// can't swap it yet, and then it waits for the next pass.
pub async fn stake_held(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<Option<String>, String> {
    use alloy::sol_types::SolEvent;
    let d = chain.deployed()?;
    let p = as_signer(owner_signer(keys)?).await?;
    let me = p.default_signer_address();
    let s = LeanSettlement::new(d.settlement, &p);
    if s.heldOf(me).call().await.map_err(|e| e.to_string())?.is_zero() {
        return Ok(None);
    }
    // The routes it waits for are the ones the claims that held it named.
    let f = alloy::rpc::types::Filter::new().address(d.settlement).event_signature(LeanSettlement::WithholdHeld::SIGNATURE_HASH).topic1(me.into_word());
    let mut routes: Vec<FixedBytes<32>> = Vec::new();
    for l in logs(&p, f, d.block, None).await? {
        if let Ok(ev) = LeanSettlement::WithholdHeld::decode_log(&l.inner) {
            if !routes.contains(&ev.route) {
                routes.push(ev.route);
            }
        }
    }
    let mut last = None;
    for r in routes {
        if s.heldOn(me, r).call().await.map_err(|e| e.to_string())?.is_zero() {
            continue;
        }
        let call = s.stakeHeld(r);
        // A swap the pool can't make yet reverts: the USDC waits.
        if call.call().await.is_err() {
            continue;
        }
        let call = match super::gas::swap_limit(&call).await { Some(g) => call.gas(g), None => call };
        let tx = send!(call, "staking withheld USDC");
        log("Staked withheld USDC on a route", "bond", None, &tx, Some("Half of a claim that couldn't be swapped when it was made, bought as UNB and staked on the claim's route".into()));
        last = Some(tx);
    }
    Ok(last)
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
/// to collect, the epoch of its last check, `lapse`, the chain's name for the epoch its stake began counting (zero: it
/// isn't, so its next check starts it; stake doesn't lapse, spec §91), the entries its checks on the route went through
/// (a fraud proof about any of them reaches its stake, R6.31), and stake taken off and cooling (R6.24 to R6.27).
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
    Ok(RouteStake {
        staked: unb_f(v.staked),
        counts: v.counted,
        earned: d.usdc_f(v.earned),
        last_check: c.lastCheck,
        lapse: c.lapse,
        checked: checked_through(&p, &st, d.block, id, me).await?.iter().map(|e| format!("{e:#x}")).collect(),
        cooling: unb_f(c.cool),
        cool_until: c.coolUntil,
    })
}

/// The entries `who`'s checks on route `r` went through, from its `Checked` events and the record the stakes keep per
/// entry (R6.31, spec §91): what a fraud proof could reach its stake there by.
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
        // Spec §91: a check counts from its epoch on, with no window, so any recorded check reaches a later fraud.
        if st.checkedAtOf(r, who, ev.entry).call().await.map_err(|e| e.to_string())? != 0 {
            out.push(ev.entry);
        }
    }
    Ok(out)
}

/// Whether a verifier should check `r` now (R6.27, R6.35, spec §91): one check is all stake needs, since checked stake
/// counts until it is taken off. A node checks only stake that isn't counting (`r.lapse == 0`); after that, ongoing
/// checks come as a side effect of active and passive use by frequent and recent users who stake on routes that work,
/// and there is no refresh loop.
pub fn check_due(r: &RouteStake) -> bool {
    r.staked > 0.0 && r.lapse == 0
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
    for l in logs(&p, f, d.block, None).await? {
        let Ok(ev) = RouteStakes::Pooled::decode_log(&l.inner) else { continue };
        let Some(n) = l.block_number else { continue };
        if n / d.blocks_per_epoch() >= since {
            total += ev.amount;
        }
    }
    Ok(d.usdc_f(total))
}

/// UNB this wallet holds unstaked and may stake on routes (R6.23, R6.24, spec §§85, 89): its own liquid UNB in the
/// wallet (`stakeOn` pulls a top-up directly from it) plus any unassigned bond.
pub async fn free_bond(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<f64, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let p = ProviderBuilder::new().connect_http(url());
    let b = LeanSettlement::new(d.settlement, &p).bondOf(me).call().await.map_err(|e| e.to_string())?;
    let unb_held = UNB::new(d.unb, &p).balanceOf(me).call().await.map_err(|e| e.to_string())?;
    Ok(unb_f(b.filled.saturating_sub(b.bond) + unb_held))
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

/// The wallets a fraud proof convicted, from the route stakes' `Convicted` events.
async fn convicted(p: &impl Provider, stakes: Address, from: u64) -> Result<Vec<Address>, String> {
    use alloy::sol_types::SolEvent;
    let f = alloy::rpc::types::Filter::new().address(stakes).event_signature(RouteStakes::Convicted::SIGNATURE_HASH);
    let mut out = Vec::new();
    for l in logs(p, f, from, None).await? {
        if let Ok(ev) = RouteStakes::Convicted::decode_log(&l.inner) {
            if !out.contains(&ev.wallet) {
                out.push(ev.wallet);
            }
        }
    }
    Ok(out)
}

/// Which of a route's stakers may hold a void record there: the ones a fraud proof convicted.
pub fn void_candidates(stakers: &[Address], convicted: &[Address]) -> Vec<Address> {
    stakers.iter().filter(|w| convicted.contains(w)).copied().collect()
}

/// Takes the void records of convicted wallets out of the routes this wallet has stake on. A proof clears its own route
/// and can't walk the rest, and until a record is cleared the route's pool goes on paying its weight, which nobody can
/// collect and which comes out of what the stake counted there earns (R6.26). Clearing pays nobody, so a wallet does it
/// where that weight takes from its own stake. Answers how many it cleared.
pub async fn clear_void_due(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<u32, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let read = ProviderBuilder::new().connect_http(url());
    let st_addr = stakes_of(&read, &d).await?;
    let found = convicted(&read, st_addr, d.block).await?;
    if found.is_empty() {
        return Ok(0);
    }
    let st = RouteStakes::new(st_addr, &read);
    let mut due = Vec::new();
    for r in staked_routes(&read, st_addr, d.block, me).await? {
        if st.stakeOf(r, me).call().await.map_err(|e| e.to_string())?.staked.is_zero() {
            continue;
        }
        for w in void_candidates(&super::court::route_stakers(&read, st_addr, d.block, r).await?, &found) {
            // Refused for a record that is no longer void (`NotForfeited`): cleared already, or a later generation's.
            if st.clearVoid(r, w).call().await.is_ok() {
                due.push((r, w));
            }
        }
    }
    if due.is_empty() {
        return Ok(0);
    }
    let p = as_signer(owner_signer(keys)?).await?;
    let st = RouteStakes::new(st_addr, &p);
    for (r, w) in &due {
        send!(st.clearVoid(*r, *w), "clearing a convicted wallet's void stake");
    }
    Ok(due.len() as u32)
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
        // What a proof reaches is frozen, so it stays out of what comes off and the check below can name it.
        freeze_first(&st, route, me).await?;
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

/// Whether a wallet's stake on a route should come off by itself: it left, and a claim on a line it earned while it
/// listed staked the withheld half there since (R6.9). It left to have its UNB back, and only it can take stake off.
pub fn stake_left_behind(left: bool, staked: U256) -> bool {
    left && !staked.is_zero()
}

/// Frees every route stake of this wallet's that has finished cooling, so it leaves the bond (R6.24), and withdraws
/// the wallet's own UNB out of the bond, with no word from the owner. A wallet that left takes off what its last claims
/// staked, to cool like the rest. Nothing while nothing has cooled or is free.
pub async fn unbond_due(chain: &Chain, keys: &(dyn KeyStore + Sync)) -> Result<Option<String>, String> {
    let d = chain.deployed()?;
    let me = owner_signer(keys)?.address();
    let read = ProviderBuilder::new().connect_http(url());
    let st_addr = stakes_of(&read, &d).await?;
    let st = RouteStakes::new(st_addr, &read);
    let now: u64 = st.epoch().call().await.map_err(|e| e.to_string())?;
    let b = LeanSettlement::new(d.settlement, &read).bondOf(me).call().await.map_err(|e| e.to_string())?;
    let mut cooled = Vec::new();
    let mut behind = Vec::new();
    for route in staked_routes(&read, st_addr, d.block, me).await? {
        let c = st.checkOf(route, me).call().await.map_err(|e| e.to_string())?;
        if !c.cool.is_zero() && c.coolUntil <= now {
            cooled.push(route);
        }
        if b.left {
            let staked = st.stakeOf(route, me).call().await.map_err(|e| e.to_string())?.staked;
            if stake_left_behind(b.left, staked) {
                behind.push((route, staked));
            }
        }
    }
    if !cooled.is_empty() || !behind.is_empty() {
        let p = as_signer(owner_signer(keys)?).await?;
        let st = RouteStakes::new(st_addr, &p);
        for route in cooled.iter() {
            send!(st.release(*route), "freeing cooled stake");
        }
        for (route, staked) in behind {
            send!(st.unstakeFrom(route, staked), "taking stake a claim left behind off a route");
        }
    }
    if cooled.is_empty() && b.filled <= b.bond {
        return Ok(None);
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
    let free = b.filled.saturating_sub(b.bond);
    if free.is_zero() {
        return Err("nothing of this wallet's is out of its bond: take stake off a route (unstake_route) and let it cool first".into());
    }
    let tx = send!(s.unbond(free), "withdrawing UNB out of the bond");
    log("Withdrew UNB that left the bond", "bond", Some(unb_f(free)), &tx, None);
    Ok(tx)
}
