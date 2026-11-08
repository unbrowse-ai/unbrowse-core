//! Listing the owner's routes, delisting them, and the fee they list at.

use serde::Serialize;

use crate::node::{Node, St};
use crate::{chain, leak, link, listing, peers, recipe, share, store, terms};
use super::funds::with_activity;

/// The fee a node starts at when its owner hasn't set one: the client's suggested detail fee (`fees.suggested_detail`).
/// The protocol sets no price (R3.30); auto pricing moves it from here.
const STARTING_FEE: f64 = 0.01;

/// Lists the route at the node's fee. The price belongs to the node: one that has none yet starts at the suggested fee.
pub(crate) async fn list_route(node: St<'_>, id: String) -> Result<store::Route, String> {
    let route = store::load_route(&id).ok_or("no such route")?;
    // Listing needs the node on the network, and a route learned before it joined stays on this node for good (R1.35, R2.8).
    let Some(since) = link::on_network(node) else {
        return Err(match terms::standing(&store::load_settings()) {
            terms::Standing::TermsDue => terms::due(),
            _ => "this node is off the network, so routes stay on it (`unbrowse-node network on` joins on its own wallet)".into(),
        });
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
pub(crate) async fn set_pricing(node: St<'_>, fee: f64, auto: bool, floor: f64, ceiling: f64) -> Result<store::Pricing, String> {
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

/// The price each of this node's live routes lists, in whole USDC: 0 for one with no listing kept or no price in it.
fn live_prices(node: &Node) -> Result<Vec<f64>, String> {
    let d = node.chain.deployed()?;
    let book = listing::load_book(&node.chain);
    let price = |id: &str| book.latest(id).and_then(|k| k.listing.terms.price.units()).map(|u| d.usdc_f(u)).unwrap_or(0.0);
    Ok(store::load_routes().iter().filter(|r| r.listing.as_ref().is_some_and(|l| l.live)).map(|r| price(&r.id)).collect())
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
    let prices = live_prices(node)?;
    if let Some(next) = send.filter(|next| store::moves_a_price(fee, *next, &prices)) {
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
pub(crate) async fn delist_route(node: St<'_>, id: String) -> Result<store::Route, String> {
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

pub(crate) async fn hold_route(node: St<'_>, id: String, on: bool) -> Result<(), String> {
    let route = store::load_route(&id).ok_or("no such route")?;
    let entry = route.listing.as_ref().map(|l| l.entry_id.clone()).or_else(|| route.fetched.as_ref().map(|f| f.entry_id.clone())).ok_or("the route has no entry: list it first")?;
    chain::hold_entry(&node.chain, node.key()?, &entry, on).await?;
    node.events.emit("activity", ());
    Ok(())
}

#[derive(Serialize)]
pub(crate) struct RouteChain {
    pub(crate) id: String,
    pub(crate) listed: bool,
    pub(crate) live: bool,
    pub(crate) fee: f64,
    pub(crate) held: bool,
    /// This node's stake on the route (R6.24 to R6.27): UNB staked, whether it counts, USDC earned to collect, the epoch
    /// of its last check (zero: never; stake doesn't lapse), and stake taken off and still cooling.
    pub(crate) staked: f64,
    pub(crate) stake_counts: bool,
    pub(crate) pool_earned: f64,
    pub(crate) last_check: u64,
    pub(crate) cooling: f64,
}

/// What the chain says about each route: listed, its fee, held by this node, and this node's stake on it.
pub(crate) async fn routes_on_chain(node: St<'_>) -> Result<Vec<RouteChain>, String> {
    let mut out = Vec::new();
    let me = chain::owner_address(node.key()?)?;
    for r in store::load_routes() {
        let entry = r.listing.as_ref().map(|l| l.entry_id.clone()).or_else(|| r.fetched.as_ref().map(|f| f.entry_id.clone()));
        let id = entry.as_deref().and_then(|e| e.parse::<alloy::primitives::FixedBytes<32>>().ok());
        let e = match id {
            Some(id) => chain::entry_by_hash(&node.chain, id).await?.map(|(_, e)| e),
            None => None,
        };
        let held = match &entry {
            Some(x) => chain::is_holding(&node.chain, me, x).await.unwrap_or(false),
            None => false,
        };
        let st = chain::route_stake(&node.chain, node.key()?, &r.id).await.unwrap_or_default();
        out.push(RouteChain {
            id: r.id,
            listed: e.is_some(),
            live: e.as_ref().is_some_and(|e| e.live),
            fee: e.map(|e| e.fee).unwrap_or(0.0),
            held,
            staked: st.staked,
            stake_counts: st.counts,
            pool_earned: st.earned,
            last_check: st.last_check,
            cooling: st.cooling,
        });
    }
    Ok(out)
}
