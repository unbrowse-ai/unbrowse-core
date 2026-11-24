//! What the owner does to a route's listing: lists, prices, reprices, mends and delists it, from the window's commands
//! (`commands::OWNER_COMMANDS`) and the node's own passes, beside the listings they change.

use crate::{chain, leak, link, listing, optout, peers, recipe, share, store, sync::Locked, terms, Node, St};

/// The fee a node starts at when its owner hasn't set one: the client's suggested detail fee (`fees.suggested_detail`).
/// The protocol sets no price (R3.30); auto pricing moves it from here.
const STARTING_FEE: f64 = 0.01;

/// Lists the route at the node's fee. The price belongs to the node: one that has none yet starts at the suggested fee.
pub(crate) async fn list(node: St<'_>, id: String) -> Result<store::Route, String> {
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
    // A site that opted out for Unbrowse in its robots rules (R4.32) has none of its routes listed.
    if let Some(why) = optout::refuses_async(&route).await {
        return Err(why);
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
    // A route delisted before takes a new version even of the same body, or a node that heard its withdrawal never
    // reads it as back (R2.16).
    let again = route.listing.as_ref().is_some_and(|l| !l.live);
    let listed = match again {
        true => listing::republish(&node.chain, node.key()?, &node.info.name, &id, &route.what, &body, STARTING_FEE).await?,
        false => listing::publish(&node.chain, node.key()?, &node.info.name, &id, &route.what, &body, STARTING_FEE).await?,
    };
    let content = listing::load_book(&node.chain).latest(&id).map(|k| k.listing.content_id.clone()).ok_or("the listing wasn't kept")?;
    // A body credited on the chain to this wallet and delisted before is put back in the live set (R2.16). One the chain
    // takes only from the owner's wallet, or one another contributor holds, isn't listed by saying so here: nothing
    // would spread it (`peers::ServedListings`).
    let entry = chain::content_entry_id(&content);
    let me = chain::owner_address(node.key()?)?;
    let wallet = listing::lister_wallet(&node.chain, node.key()?).await?;
    let on_chain = chain::entry_by_hash(&node.chain, entry).await?.map(|(by, e)| (by, e.live));
    let tx = match listing::entry_step(on_chain, true, me, wallet) {
        listing::EntryStep::Nothing => String::new(),
        listing::EntryStep::Node => chain::relist_entry(&node.chain, node.key()?, entry, &route.what).await?,
        listing::EntryStep::Wallet(by) => return Err(wallet_sends(node, by, entry, true)?),
        listing::EntryStep::Theirs => return Err("this body's entry on the chain is another contributor's, so it stays theirs to list".into()),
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
        // Under the owner's wallet, whose key this node doesn't hold: it waits for the wallet's signature
        // (`listings_to_sign`), and spreads once the owner signs it (`listing_sign`).
        None if listing::load_book(&node.chain).latest(&id).is_some_and(|k| !k.signed()) => {
            eprintln!("listing: {id} waits for your wallet to sign it before it spreads")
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
        chain::owner::done(node, chain::set_fee(&node.chain, node.key()?, fee, None).await).await?;
        share::announce_reprice(node);
    }
    store::save_pricing(&p)?;
    node.events.emit("activity", ());
    Ok(p)
}

/// The price each of this node's live routes lists, in whole USDC: 0 for one with no listing kept or no price in it.
pub(crate) fn live_prices(node: &Node) -> Result<Vec<f64>, String> {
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

/// What the owner's wallet has to send for `entry` to leave the chain's live set, or with `back` to rejoin it, said as a
/// failure of the command that needed it and kept in the activity log: this node can't write it, and no one else will.
fn wallet_sends(node: St<'_>, by: alloy::primitives::Address, entry: alloy::primitives::FixedBytes<32>, back: bool) -> Result<String, String> {
    let (to, data) = chain::entry_call(&node.chain, entry, back)?;
    let what = if back { "This entry is delisted on the chain, and only your wallet can list it again" } else { "This node stopped serving and spreading the route, but its entry stays live on the chain until your wallet delists it" };
    let call = format!("Send from {by:#x} to {to:#x} with data {data}");
    store::log_activity(&store::Activity { at: store::now(), who: "This node".into(), site: String::new(), what: what.into(), kind: "list".into(), result: "asked".into(), ms: None, unb: None, tx: None, note: Some(call.clone()) });
    Ok(format!("{what}. {call}"))
}

/// Delists the route, and keeps it off the network: the node never lists it again by itself until the owner shares
/// it again (`autolist::share_route`). An entry only the owner's wallet can delist answers an error saying what it sends:
/// the node has done its part, and the network still shows the entry.
pub(crate) async fn delist(node: St<'_>, id: String) -> Result<store::Route, String> {
    let route = store::load_route(&id).ok_or("no such route")?;
    // A body a claim has credited to this wallet is delisted on the chain. One no claim has shown yet has no entry: it
    // is withdrawn between nodes, by no longer serving or spreading it (R2.16).
    let entry = route.listing.as_ref().and_then(|l| l.entry_id.parse::<alloy::primitives::FixedBytes<32>>().ok());
    let me = chain::owner_address(node.key()?)?;
    let wallet = listing::lister_wallet(&node.chain, node.key()?).await?;
    let mut left_to = None;
    let tx = match entry {
        Some(e) => {
            let on_chain = chain::entry_by_hash(&node.chain, e).await?.map(|(by, v)| (by, v.live));
            match listing::entry_step(on_chain, false, me, wallet) {
                listing::EntryStep::Node => chain::delist_entry(&node.chain, node.key()?, e, &route.what).await?,
                listing::EntryStep::Wallet(by) => {
                    left_to = Some((by, e));
                    String::new()
                }
                _ => String::new(),
            }
        }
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
    peers::listings_changed().await;
    share::stop_serving_own(node, &route.id).await;
    // The nodes that keep a copy or serve the site hear of it in seconds, and read the chain again.
    if let Some(e) = entry {
        share::announce_delist(node, &route.site, e).await;
    }
    node.events.emit("activity", ());
    match left_to {
        Some((by, e)) => Err(wallet_sends(node, by, e, false)?),
        None => Ok(route),
    }
}

/// How often the routes' marks are read against the chain (`mend`): one read for each listed route.
const MEND_EVERY: std::time::Duration = std::time::Duration::from_secs(600);

/// When `mend` last looked.
static MENDED: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// Brings each route's listing mark and its entry on the chain back together (`listing::mend`), from the background
/// pass: nothing else looks once a write has gone by.
pub(crate) async fn mend(node: St<'_>) {
    {
        let mut last = MENDED.locked();
        if last.is_some_and(|t| t.elapsed() < MEND_EVERY) {
            return;
        }
        *last = Some(std::time::Instant::now());
    }
    let Ok(keys) = node.key() else { return };
    let (Ok(me), Ok(wallet)) = (chain::owner_address(keys), listing::lister_wallet(&node.chain, keys).await) else { return };
    for r in store::load_routes() {
        let Some(l) = &r.listing else { continue };
        let Ok(entry) = l.entry_id.parse::<alloy::primitives::FixedBytes<32>>() else { continue };
        // A chain that didn't answer: the next look reads it again.
        let Ok(on_chain) = chain::entry_by_hash(&node.chain, entry).await else { continue };
        match listing::mend(l.live, on_chain.map(|(by, e)| (by, e.live)), me, wallet) {
            listing::Mend::Nothing => {}
            listing::Mend::Delist => match chain::delist_entry(&node.chain, keys, entry, &r.what).await {
                Ok(tx) => {
                    let _ = store::update_route(&r.id, |r| {
                        if let Some(l) = r.listing.as_mut() {
                            l.tx = tx;
                        }
                    });
                }
                Err(e) => eprintln!("listings: delisting {} again: {e}", r.id),
            },
            step @ (listing::Mend::MarkDelisted | listing::Mend::Moved(_)) => {
                if let listing::Mend::Moved(by) = step {
                    store::log_activity(&store::Activity {
                        at: store::now(),
                        who: "This node".into(),
                        site: r.site.clone(),
                        what: format!("{} is no longer this node's listing", r.what),
                        kind: "list".into(),
                        result: "refused".into(),
                        ms: None,
                        unb: None,
                        tx: None,
                        note: Some(format!("Its entry is credited to {by:#x}, under an earlier listing of the same body")),
                    });
                }
                let _ = store::update_route(&r.id, |r| {
                    if let Some(l) = r.listing.as_mut() {
                        l.live = false;
                    }
                });
                peers::listings_changed().await;
                share::stop_serving_own(node, &r.id).await;
                node.events.emit("activity", ());
            }
        }
    }
}
