//! The node's own moves in the market, made for the owner (an owner command) or by the node itself (the claim
//! loop): listing and delisting routes, pricing them, checking routes it stakes on, and claiming what it is owed.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Serialize;

use crate::node::Node;
use crate::{agents, api, autostake, chain, leak, link, listing, peers, recipe, share, store, watchtower};

/// Tells the window something changed on the chain (its `activity` event), and hands back the write's result as it
/// was: what an owner command answers once its transaction went out, or didn't.
pub(crate) fn with_activity(node: &Node, r: Result<String, String>) -> Result<String, String> {
    node.events.emit("activity", ());
    r
}

/// What a check did: the paid fetch's line, and the claim that put it on chain (R6.27, R6.29).
#[derive(Serialize)]
pub(crate) struct Checked {
    pub(crate) route: String,
    pub(crate) entry: String,
    pub(crate) claim: Option<String>,
    pub(crate) stake: chain::RouteStake,
}

/// Checks route `id` now (R6.27): a paid fetch of another identity's entry on it, at least at the price its signed
/// listing lists, made by this node's first agent key and submitted by this node itself at once through the court's
/// `check`, carrying that listing and its terms, so no payee can hold the check back (R6.29).
pub(crate) async fn check_route(node: &Arc<Node>, id: String, inputs: HashMap<String, String>) -> Result<Checked, String> {
    run_check(node, &id, None, inputs).await
}

/// The entry route `key` is checked through: the one the agent picked, else a body listed for the route whose signed
/// listing this node read, this run or kept from before (every entry is a body's, `Listings.entryIdOf`), else the
/// route key itself, which names an entry only when nothing else is known and is refused as none.
pub(crate) fn check_through(node: &Node, book: &autostake::Book, key: alloy::primitives::FixedBytes<32>) -> alloy::primitives::FixedBytes<32> {
    book.picks
        .get(&format!("{key:#x}"))
        .and_then(|p| p.entry.parse().ok())
        .or_else(|| node.share.entry_on(key))
        .or_else(|| node.chain.deployed().ok().and_then(|d| listing::known_entry_on(&d, key)))
        .unwrap_or(key)
}

/// A check of route `id` (R6.27) through entry `through`, or with none named through the entry `check_through` finds
/// for it, calling the route with `inputs`.
pub(crate) async fn run_check(node: &Arc<Node>, id: &str, through: Option<alloy::primitives::FixedBytes<32>>, inputs: HashMap<String, String>) -> Result<Checked, String> {
    let through = match through {
        Some(entry) => entry,
        None => check_through(node, &autostake::load(), chain::route_key(id)?),
    };
    let entry = format!("{through:#x}");
    let me = chain::owner_address(node.key()?)?;
    // An entry no claim has credited yet (every new listing, R2.18) is credited from its signed, rooted listing first:
    // anyone may (`Listings.show`), and the check needs an entry on the chain to pay and to record.
    let (contributor, ev) = match chain::entry_by_hash(&node.chain, through).await? {
        Some(found) => found,
        None => {
            let listed = share::listing_of(node, through)
                .await
                .map_err(|e| format!("no live entry on that route to check through: search the route's site first, so this node reads its listing ({e})"))?;
            // Refused before the show's gas is spent, as it is again below for a credited entry.
            if listed.contributor == me || listed.contributor == listing::lister_wallet(&node.chain, node.key()?).await? {
                return Err("the route's entry is this node's own: a check pays another identity's entry (§73.5 item 2)".into());
            }
            chain::show_listing(&node.chain, node.key()?, &listed.proven).await?;
            chain::entry_by_hash(&node.chain, through).await?.ok_or("the entry's listing was shown, and the chain still holds no entry for it")?
        }
    };
    if contributor == me || contributor == listing::lister_wallet(&node.chain, node.key()?).await? {
        return Err("the route's entry is this node's own: a check pays another identity's entry (§73.5 item 2)".into());
    }
    if !ev.live {
        return Err("the route's entry is delisted".into());
    }
    // The key that lasts longest (zero never expires): one that has expired pays nobody, and a provider refuses it.
    let a = agents::list()
        .into_iter()
        .filter(|a| !a.revoked)
        .max_by_key(|a| if a.expires == 0 { u64::MAX } else { a.expires })
        .ok_or("no agent key to pay with: make one first")?;
    // The entry's signed listing: the check carries it, and the fetch pays at least the price it lists.
    let listed = share::listing_of(node, through).await?;
    let ran = api::call_entry(node, &a, &entry, inputs, "", true, Vec::new()).await.map_err(api::Fail::into_message)?;
    // A use that failed is a failed line, never a check: say so rather than answer a check with nothing claimed.
    if ran["ok"] == serde_json::Value::Bool(false) {
        return Err(format!("the check's call failed, so it checked nothing: {}", ran["error"].as_str().unwrap_or("the route failed")));
    }
    let epoch = chain::current_epoch(&node.chain).await?;
    let claim = chain::check_lines(&node.chain, node.key()?, a.index, epoch, through, &listed.proven.listing).await?;
    let stake = chain::route_stake(&node.chain, node.key()?, id).await?;
    Ok(Checked { route: id.to_string(), entry, claim, stake })
}

/// The fee a node starts at when its owner hasn't set one: the client's suggested detail fee (`fees.suggested_detail`).
/// The protocol sets no price (R3.30); auto pricing moves it from here.
pub(crate) const STARTING_FEE: f64 = 0.01;

/// Lists the route at the node's fee. The price belongs to the node: one that has none yet starts at the suggested fee.
pub(crate) async fn list_route(node: &Arc<Node>, id: String) -> Result<store::Route, String> {
    let route = store::load_route(&id).ok_or("no such route")?;
    // Listing needs the node on the network, and a route learned before it joined stays on this node for good (R1.35, R2.8).
    let Some(since) = link::on_network(node) else {
        return Err("this node is off the network, so routes stay on it (`unbrowse-node network on` joins on its own wallet)".into());
    };
    if route.local_since(Some(since)) {
        return Err("this route was learned while the node was off the network, so it stays on this node".into());
    }
    if route.fetched.is_some() {
        return Err("this route's body is another contributor's listing: it runs here, and only they list it".into());
    }
    // The body others will fetch, with nothing of the owner's in it; a route that can't be shared is refused here,
    // before anything is written to the chain.
    // The detector runs on the exact bytes a listing publishes (R6.36): a body it flags is refused. Only a devnet drive
    // of the leak path may list one anyway (`UNBROWSE_TEST_LIST_LEAKS`).
    let body = if leak::may_list_leaks() {
        let body = recipe::compile_with(&route, false)?;
        if let Err(e) = recipe::of_route(&route) {
            eprintln!("list: listing it anyway, as UNBROWSE_TEST_LIST_LEAKS asks (devnet only): {e}");
        }
        body
    } else {
        recipe::of_route(&route)?
    };
    // Signed and kept, with nothing written to the chain for it (R2.15): no `listEntry`, and no `setFee` (the listing
    // lists its price, `STARTING_FEE` while the wallet has set none). Under a posted root before the network hears of
    // it (R2.19): this node's, or the reserve's next one (R2.20), until which it waits unspread. The chain learns of it
    // at its first claim, which credits its body's entry (`Listings.showAndClaim`, R2.18).
    let listed = listing::publish(&node.chain, node.key()?, &node.info.name, &id, &route.what, &body, STARTING_FEE).await?;
    let content = listing::load_book(&node.chain).latest(&id).map(|k| k.listing.content_id.clone()).ok_or("the listing wasn't kept")?;
    // A body credited on the chain to this wallet and delisted before is put back in the live set (R2.16).
    let entry = chain::content_entry_id(&content);
    let me = chain::owner_address(node.key()?)?;
    let tx = match chain::entry_by_hash(&node.chain, entry).await? {
        Some((by, e)) if by == me && !e.live => chain::relist_entry(&node.chain, node.key()?, entry, &route.what).await?,
        _ => String::new(),
    };
    // Set on the record as it is now: a call that ran meanwhile keeps its stats.
    let listing = store::Listing { entry_id: format!("{entry:#x}"), tx, listed_at: store::now(), live: true };
    let route = store::update_route(&id, |r| r.listing = Some(listing))?.ok_or("the route was deleted while it was listed; delist the entry")?;
    match listed {
        Some(p) => {
            peers::provide(node, &route.site).await;
            // Its body is served from here: callers fetch it, pay for it and run it themselves (R7.1).
            share::provide(node, &p.listing.content_id, true).await;
        }
        None => eprintln!("listing: {id} waits for the reserve's next root before it spreads"),
    }
    node.events.emit("activity", ());
    Ok(route)
}

/// The owner sets the node's fee, and whether it follows demand between a floor and a ceiling. Turning the auto
/// mode on starts its count afresh from this block.
pub(crate) async fn set_pricing(node: &Arc<Node>, fee: f64, auto: bool, floor: f64, ceiling: f64) -> Result<store::Pricing, String> {
    if fee <= 0.0 || (auto && (floor <= 0.0 || ceiling < floor)) {
        return Err(if fee <= 0.0 { "set a fee above zero" } else { "set a floor above zero and a ceiling at or above it" }.into());
    }
    let fee = if auto { fee.clamp(floor, ceiling) } else { fee };
    let mut p = store::load_pricing();
    if auto && !p.auto {
        let block = chain::latest_block(&node.chain).await?;
        p.epoch = chain::current_epoch(&node.chain).await?;
        p.block = block;
        p.lines = 0;
    }
    p.auto = auto;
    if auto {
        p.floor = floor;
        p.ceiling = ceiling;
    }
    if (chain::fee_of(&node.chain, node.key()?).await? - fee).abs() > 1e-9 {
        with_activity(node, chain::set_fee(&node.chain, node.key()?, fee, None).await)?;
        share::announce_reprice(node);
    }
    store::save_pricing(&p)?;
    node.events.emit("activity", ());
    Ok(p)
}

/// Once an epoch, an auto-priced node moves its fee with the paid fetches its routes drew since the last look. The
/// epoch is recorded before the fee is sent: a `setFee` that lands but answers an error, or a restart before the record,
/// then never moves the fee a second time in the epoch from the fee it already moved (one step at most an epoch). A
/// send that truly failed leaves the fee where it was until the next epoch's look.
pub(crate) async fn reprice(node: &Node) -> Result<(), String> {
    let mut p = store::load_pricing();
    if !p.auto {
        return Ok(());
    }
    let epoch = chain::current_epoch(&node.chain).await?;
    if !p.due(epoch) {
        return Ok(());
    }
    let (lines, block) = chain::paid_since(&node.chain, node.key()?, p.block).await?;
    let listed = store::load_routes().iter().any(|r| r.listing.as_ref().is_some_and(|l| l.live));
    let fee = chain::fee_of(&node.chain, node.key()?).await?;
    let market = peers::market_fee(node).await;
    let before = p.lines;
    let send = p.look(epoch, block, lines, fee, market, listed);
    store::save_pricing(&p)?;
    if let Some(next) = send {
        let others = market.map(|m| format!("; others charge {m} USDC for the same sites")).unwrap_or_default();
        let why = format!("{lines} paid fetch{} last epoch, {before} the one before{others}", if lines == 1 { "" } else { "es" });
        chain::set_fee(&node.chain, node.key()?, next, Some(why)).await?;
        share::announce_reprice(node);
        node.events.emit("activity", ());
    }
    Ok(())
}

/// Delists the route, and keeps it off the network: the node never lists it again by itself until the owner shares
/// it again (`autolist::share_route`).
pub(crate) async fn delist_route(node: &Arc<Node>, id: String) -> Result<store::Route, String> {
    let route = store::load_route(&id).ok_or("no such route")?;
    // A body a claim has credited to this wallet is delisted on the chain. One no claim has shown yet has no entry: it
    // is withdrawn between nodes, by no longer serving or spreading it (R2.16).
    let entry = route.listing.as_ref().and_then(|l| l.entry_id.parse::<alloy::primitives::FixedBytes<32>>().ok());
    let me = chain::owner_address(node.key()?)?;
    let tx = match entry {
        Some(e) => match chain::entry_by_hash(&node.chain, e).await? {
            Some((by, v)) if by == me && v.live => chain::delist_entry(&node.chain, node.key()?, e, &route.what).await?,
            _ => String::new(),
        },
        None => String::new(),
    };
    let route = store::update_route(&id, |r| {
        r.share = Some(false);
        if let Some(l) = r.listing.as_mut() {
            l.live = false;
            l.tx = tx;
        }
    })?
    .ok_or("the entry is delisted; the route was deleted meanwhile")?;
    peers::listings_changed();
    // The nodes that keep a copy or serve the site hear of it in seconds, and read the chain again.
    if let Some(e) = entry {
        share::announce_delist(node, &route.site, e).await;
    }
    node.events.emit("activity", ());
    Ok(route)
}

pub(crate) async fn hold_route(node: &Arc<Node>, id: String, on: bool) -> Result<(), String> {
    let route = store::load_route(&id).ok_or("no such route")?;
    let entry = route.listing.as_ref().map(|l| l.entry_id.clone()).or_else(|| route.fetched.as_ref().map(|f| f.entry_id.clone())).ok_or("the route has no entry: list it first")?;
    chain::hold_entry(&node.chain, node.key()?, &entry, on).await?;
    node.events.emit("activity", ());
    Ok(())
}

/// Claims every agent's passed lines for this epoch and the last (the claim window is one epoch), and the lines other
/// nodes' agents sent for calls this node served, and those it holds as a watchtower: now, when the owner asks, or once
/// they are worth their gas, as the claim loop does (`chain::ClaimWhen`), then the burn batch if this epoch's is due
/// (`chain::burn_batch`). One claim that fails doesn't hold up the others: each is tried, and the first failure is
/// reported after.
pub(crate) async fn claim_all(node: &Node, when: chain::ClaimWhen) -> Result<u32, String> {
    let epoch = chain::current_epoch(&node.chain).await?;
    let mut n = 0;
    let mut failed = None;
    let mut count = |r: Result<Option<String>, String>| match r {
        Ok(Some(_)) => n += 1,
        Ok(None) => {}
        Err(e) => {
            failed.get_or_insert(e);
        }
    };
    for a in agents::list() {
        for e in [epoch.saturating_sub(1), epoch] {
            count(chain::claim(&node.chain, node.key()?, a.index, e, when).await);
        }
    }
    count(chain::claim_owed(&node.chain, node.key()?, when).await);
    // The lines this node holds as a watchtower for payers whose nodes are away, in the last stretch of their window.
    count(watchtower::claim_watched(node, when).await);
    // The burn batch is no claim, so it isn't counted, but its failure is said like one.
    if let Err(e) = chain::burn_batch(&node.chain, node.key()?, when).await {
        failed.get_or_insert(e);
    }
    if n > 0 {
        node.events.emit("activity", ());
    }
    failed.map_or(Ok(n), Err)
}

/// The owner's claim: every line that can be paid goes now, worth its gas or not.
pub(crate) async fn claim_now(node: &Arc<Node>) -> Result<u32, String> {
    claim_all(node, chain::ClaimWhen::Now).await
}
