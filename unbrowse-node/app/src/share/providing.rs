//! Serving route bodies to other nodes: releasing one for a paid line, providing what this node lists and keeps, and
//! trimming the store to its size.

use std::collections::HashMap;

use alloy::primitives::FixedBytes;
use unbrowse_net::PeerId;

use crate::{chain, listing, network, recipe, store, node::Node};

use super::*;

/// Releases a body this node holds against a payment for it (R3.11, R7.5): a body voucher for one of the entries this
/// node serves the body under and for this body, covering that entry's fee, its agent authorised and unexpired, its
/// payer's deposit covering it, its epoch current and its nonce unspent. Every check is made against the voucher's own
/// entry: it must be live, and one of this node's own is still this node's on the chain. The release is noted, so a
/// passed line for the use is kept when it comes.
pub(super) async fn release(node: &Node, from: PeerId, content_id: &str, payment: &[u8]) -> Result<Vec<u8>, String> {
    // The owner's pause stops what the node does for others as much as for its own agents.
    if store::load_settings().paused {
        return Err("the node is paused by its owner".into());
    }
    let under = held(&node.chain, content_id);
    if under.is_empty() {
        return Err("this node doesn't serve that body".into());
    }
    if crate::leak::taken_down(content_id) {
        return Err("that body was proven to leak a credential and is taken down".into());
    }
    let bytes = recipe::load_body(content_id).ok_or("this node doesn't hold that body")?;
    let v = network::BodyVoucher::from_bytes(payment)?;
    // The entry is the one the voucher pays for, so long as its listing names this body; an entry whose listing
    // names another is paid for with another body's voucher. A node that keeps the body for one entry also serves it
    // for another whose signed listing it has read and checked and that names the same body: the body is the same
    // bytes whichever entry lists it.
    let (entry, site, whose) = match under.into_iter().find(|(e, _, _)| *e == v.entry_id) {
        Some(u) => u,
        None => seen_under(node, content_id, v.entry_id).await.ok_or("the voucher pays for an entry this node doesn't serve that body under")?,
    };
    // The listing the body is served under, checked as a caller checks it (`listing::verify`): signed and under a posted
    // root, and, once a claim has credited the body's entry, credited to the same contributor and live. No claim may
    // have shown it yet: a listing is on the chain only from its first claim (R2.18), so its server takes vouchers for
    // it before then too, at its listed price (spec §76 item 2).
    let me = chain::owner_address(node.keys.as_ref())?;
    // This node's listings are credited to its own wallet, or to the owner's wallet it lists under (spec §76.2 item 1).
    let ours = [me, listing::lister_wallet(&node.chain, node.keys.as_ref()).await?];
    let p = match whose {
        Whose::Own => listing::load_book(&node.chain).of_entry(entry),
        _ => listing::held_listing(&node.chain, entry).or_else(|| node.share.known(entry)),
    }
    .ok_or("this node holds no posted listing of the entry")?;
    let e = listing::verify(&node.chain, &p).await?;
    if whose == Whose::Own && !ours.contains(&e.contributor) {
        return Err("the entry is another contributor's".into());
    }
    network::verify_body_voucher(&node.chain, &v, entry, content_id, e.fee_units).await?;
    // A body callers pay for is one the store keeps longest.
    recipe::used_body(content_id, std::time::SystemTime::now());
    network::served(me, &v, chain::current_epoch(&node.chain).await.unwrap_or(v.epoch));
    // Whether the payer's next failure would be free (R4.21, R7.5): what the server takes on if the use fails. It serves
    // either way: the cap is never a ban (R4.24), and past it a failed line pays in full.
    let free = chain::fail_free(&node.chain, v.payer, v.epoch).await.unwrap_or(true);
    store::log_activity(&store::Activity::new(format!("peer:{from}"), site, format!("Served a route's body to {:#x}", v.payer), "body", "done")
        .amount(e.fee)
        .note(format!(
            "Paid when the caller's use of it passes: the line names this node as its server, which earns it the serving share. {}",
            if free { "A failed use is free: the caller is within its free-failure cap" } else { "The caller is past its free-failure cap, so a failed use pays in full" }
        )));
    node.events.emit("activity", ());
    Ok(bytes)
}

// ---- seeding ----

/// Announces this node as a provider of a body (R7.18), only when it would serve it: one of its own routes' always, as
/// their contributor; one it fetched unless the owner keeps it in light mode or off the network. Never a body set
/// aside (`Share::set_aside`), which this node won't run and so doesn't hand on. The table refreshes the record every
/// epoch until the node stops, or lets the body go (`trim`).
pub async fn provide(node: &Node, content_id: &str, own: bool) {
    let Some(net) = node.net.get() else { return };
    if !own && store::load_settings().light {
        return;
    }
    if node.share.refused(content_id).is_some() || crate::leak::taken_down(content_id) {
        return;
    }
    if let Err(e) = net.provide_body(content_id).await {
        eprintln!("peers: couldn't announce a body: {e}");
    }
}

/// Every body this node serves, announced as it joins: the current version of each route it lists live, and each body
/// it fetched and keeps, once the store is within its bound (`trim`). Only a body whose bytes are on disk is announced:
/// a caller sent to a node that has let a body go pays for nothing and sets the node aside. A body is announced once by
/// its content id, which every entry it serves is fetched by.
pub async fn provide_all(node: &Node) {
    trim(node).await;
    let on_disk: std::collections::HashSet<String> = recipe::kept_bodies().into_iter().map(|(c, _, _)| c).collect();
    let live: std::collections::HashSet<String> =
        store::load_routes().iter().filter(|r| r.listing.as_ref().is_some_and(|l| l.live)).map(|r| r.id.clone()).collect();
    let mut said = std::collections::HashSet::new();
    for p in listing::load_book(&node.chain).current().into_iter().filter(|p| live.contains(&p.listing.route_id)) {
        if on_disk.contains(&p.listing.content_id) && said.insert(p.listing.content_id.clone()) {
            provide(node, &p.listing.content_id, true).await;
        }
    }
    for r in store::load_routes() {
        if let Some(f) = r.fetched {
            if on_disk.contains(&f.content_id) && said.insert(f.content_id.clone()) {
                provide(node, &f.content_id, false).await;
            }
        }
    }
}

// ---- the body store ----

/// How long a body this node's agents used stays pinned after its last use (or its fetch): a week, so a task an agent
/// comes back to weekly never pays for the same body twice, while a body nobody here has used for longer is the first
/// the store lets go once it is full. Its route runs from the copy until then, as before.
pub const PINNED_FOR: u64 = 7 * 86_400;

/// How long a body file that no listing or route names yet is pinned: whatever kept it (a publish, a fetch's `keep`)
/// names it in the next moment, and the store must not let it go in between.
pub const JUST_KEPT: u64 = 10 * 60;

/// The node's store of route bodies as it stands on disk at `now` (seconds), each body with its footprint (its file and
/// the route records made from it), when it was last used, and whether it is pinned (IPFS's pinning, R7.18 note):
///
/// - a body the node lists itself, any version of it (`listing::load_book`), is pinned: it is the node's own route,
///   and its callers fetch it from here;
/// - a body a route made from it was used within `PINNED_FOR` is pinned: this node's agents use it;
/// - anything else is a cache, let go least recently used first once the store is over its bound (`trim`).
///
/// A body's last use is the latest of its file's time (when it was kept or last served to a paying caller,
/// `recipe::used_body`), and the last call and the fetch of each route made from it. All of it is read from disk, so
/// a restart accounts for the store exactly as before it.
pub fn body_store(chain: &chain::Chain, now: u64) -> Vec<store::Stored> {
    let own: std::collections::HashSet<String> = listing::load_book(chain).listings.into_iter().map(|k| k.listing.content_id).collect();
    let mut by: HashMap<String, (store::Stored, bool)> = HashMap::new();
    for (content_id, bytes, at) in recipe::kept_bodies() {
        let pinned = own.contains(&content_id);
        by.insert(content_id.clone(), (store::Stored { content_id, bytes, used_at: at, pinned }, false));
    }
    // A route made from a body counts toward it, even when the body's file is gone: it is the same body, kept to run.
    for r in store::load_routes() {
        let Some(f) = &r.fetched else { continue };
        let used = r.stats.last_at.unwrap_or(0).max(f.fetched_at);
        let (s, named) = by.entry(f.content_id.clone()).or_insert_with(|| (store::Stored { content_id: f.content_id.clone(), bytes: 0, used_at: 0, pinned: own.contains(&f.content_id) }, false));
        s.bytes += store::route_bytes(&r.id);
        s.used_at = s.used_at.max(used);
        s.pinned |= now.saturating_sub(used) < PINNED_FOR;
        *named = true;
    }
    by.into_values()
        .map(|(mut s, named)| {
            // A body no listing and no route names, kept a moment ago: what kept it is about to name it.
            if !named && !own.contains(&s.content_id) && now.saturating_sub(s.used_at) < JUST_KEPT {
                s.pinned = true;
            }
            s
        })
        .collect()
}

/// Keeps the store within `storage_gb` (`store::body_bound`): every body `store::over_bound` chooses, unpinned and least
/// recently used first, is let go (`evict`). Run after each body kept, as the node joins, and on the background pass,
/// so a lowered setting or a pin that lapsed takes effect within a minute. Returns the bodies let go.
pub async fn trim(node: &Node) -> Vec<String> {
    let bound = store::body_bound(store::load_settings().storage_gb);
    let stored = body_store(&node.chain, store::now());
    let out = store::over_bound(&stored, bound);
    if out.is_empty() {
        return out;
    }
    sut_reachable!("the body store let go of its least recently used bodies to stay within storage_gb", &serde_json::json!({ "bodies": out.len() }));
    for content_id in &out {
        evict(node, content_id).await;
    }
    store::log_activity(&store::Activity::new("Node", "", format!("Let go of {} route bod{} nobody here used lately, to stay within storage", out.len(), if out.len() == 1 { "y" } else { "ies" }), "body", "done")
        .note("A route made from one is fetched again, and paid for, the next time an agent asks for it".to_string()));
    node.events.emit("activity", ());
    out
}

/// Lets a body go: the routes made from it, its bytes, and the node's provider record for it, so the table stops
/// sending callers here for a body this node no longer holds (R7.18). A route made from it is fetched again, and paid
/// for, the next time an agent asks for it.
pub(super) async fn evict(node: &Node, content_id: &str) {
    for r in store::load_routes().into_iter().filter(|r| r.fetched.as_ref().is_some_and(|f| f.content_id == content_id)) {
        store::log_failed(&format!("delete route {}", r.id), store::delete_route(&r.id));
        if let Some(entry) = r.fetched.as_ref().and_then(|f| f.entry_id.parse::<FixedBytes<32>>().ok()) {
            node.share.forget_live(entry);
        }
    }
    recipe::drop_body(content_id);
    if let Some(net) = node.net.get() {
        let _ = net.stop_providing_body(content_id).await;
    }
}

// ---- fetching ----
