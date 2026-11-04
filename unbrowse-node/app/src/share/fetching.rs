//! Fetching another contributor's route body: its signed listing, a provider that serves it, and the copy kept here.

use alloy::primitives::{Address, FixedBytes};
use unbrowse_net::{FetchError, PeerId, Registry, Standing};

use crate::{chain, listing, network, peers, recipe, store, node::Node};

use super::*;

/// The route made from an entry's body this node fetched before, if it still has it.
pub fn cached(entry: &str) -> Option<store::Route> {
    let entry: FixedBytes<32> = entry.parse().ok()?;
    let entry = format!("{entry:#x}");
    store::load_routes().into_iter().find(|r| r.fetched.as_ref().is_some_and(|f| f.entry_id.eq_ignore_ascii_case(&entry)))
}

/// A fetched route that failed is let go: a version is reused only while it works (R3.12), and the next call fetches
/// the entry's body afresh. The node stops seeding the body, unless it still serves it under another entry.
pub async fn drop_cached(node: &Node, route: &store::Route) {
    let Some(f) = &route.fetched else { return };
    store::log_failed(&format!("delete route {}", route.id), store::delete_route(&route.id));
    if !held(&node.chain, &f.content_id).is_empty() {
        return;
    }
    if let Some(net) = node.net.get() {
        let _ = net.stop_providing_body(&f.content_id).await;
    }
}

/// The signed listing of `entry`, checked against the chain as it is now (R2.15, R3.9): the one this node read last
/// (a search reads them), else found again from the peers that hold the entry's site.
pub async fn listing_of(node: &Node, entry: FixedBytes<32>) -> Result<listing::Verified, String> {
    if let Some(p) = node.share.known(entry).or_else(|| listing::held_listing(&node.chain, entry)) {
        if let Ok(v) = listing::verify(&node.chain, &p).await {
            return Ok(v);
        }
    }
    let domain = chain::listed_entries(&node.chain)
        .await?
        .into_iter()
        .find(|e| e.entry_id == entry && e.live)
        .map(|e| e.domain)
        .ok_or("this node holds no listing of the entry, and no claim has credited it on the chain: search its site first")?;
    let (found, _) = peers::find_signed(node, &domain).await.ok_or("the node isn't on the peer network, so it can't read the entry's signed listing")?;
    found.into_iter().find(|v| v.entry() == entry).ok_or_else(|| "no node answered with the entry's signed listing".into())
}

/// An entry's body, fetched and checked, as a route this node runs. Nothing of it is on disk yet: `keep` keeps it once
/// its use has a line.
pub struct Got {
    pub route: store::Route,
    /// The wallet of the node that served it: the use's line names it as its server.
    pub server: Option<Address>,
    /// The peer that served it, where the use's receipt is handed when its node isn't on this machine.
    pub server_peer: Option<PeerId>,
    /// The body's bytes, as checked against the listing's content identifier.
    pub body: Vec<u8>,
}

/// Why no body came back. `dark` says whether that is the entry's providers serving nothing (R7.11, R7.20): those
/// asked served no listed body, every provider was already set aside for serving nothing, or the lookups found none.
/// A failure of the caller's own (its chain, its keys, its disk, no network, a provider lookup that errored) says
/// nothing about the entry and doesn't set it aside. `refused` says the listed body was
/// served and is one this node won't run (`recipe::goes_where_it_may`): its body is set aside, not dark, and the try
/// is never made, so it makes no line (R2.28).
#[derive(Debug)]
pub struct NoBody {
    pub why: String,
    pub dark: bool,
    pub refused: bool,
}

/// Why a fetch has no provider left to ask, given how many providers of the body it knew of before those set aside
/// (R7.20) were left out, and whether a lookup of them errored. An entry is dark only when none of its providers serves
/// it (R7.11, R7.20): every provider it knew set aside for serving nothing (perhaps under another entry with the same
/// body), or lookups that answered with no provider at all, mean none serves it. Only a lookup that errored and left
/// it knowing nobody is this node's own failure, which says nothing about the entry.
pub(super) fn no_provider_left(known: usize, lookup_failed: bool) -> NoBody {
    match (known, lookup_failed) {
        (0, true) => NoBody { why: "this node couldn't look up the nodes that serve the body".into(), dark: false, refused: false },
        (0, false) => NoBody { why: "no node serves the body".into(), dark: true, refused: false },
        _ => NoBody { why: "every node that serves the body served nothing lately and is set aside".into(), dark: true, refused: false },
    }
}

/// Fetches the body `v` lists (R3.9–R3.11, R7.9): from the contributor's own nodes, read from its identity's metadata
/// (R1.15), then the providers the table lists (R7.18), without any set aside for this body (R7.20). Each ask pays
/// with a fresh voucher for this body of this entry at its fee. A body is used only once its bytes are the ones the
/// signed listing names; one that isn't, or no answer, sets that provider aside and the next is asked. The body is made
/// a route (`recipe::into_route`) and handed back unsaved: the caller writes the use's line and only then keeps it
/// (`keep`), so a crash, a refusal or a failed run between the two never leaves a body kept that no line paid for.
pub async fn fetch(node: &Node, agent: u32, v: &listing::Verified) -> Result<Got, NoBody> {
    // The caller's own failure, before any provider is asked or after one served the listed body.
    let fail = |e: String| NoBody { why: e, dark: false, refused: false };
    let l = &v.proven.listing;
    // The identifier comes from the contributor's signed word, never from whoever serves the body.
    let content_id = l.content_id.as_str();
    let entry = l.entry();
    // A body proven to leak is never fetched or paid for again (R7.20).
    if crate::leak::taken_down(content_id) {
        return Err(NoBody { why: "the body was proven to leak a credential and is taken down".into(), dark: false, refused: true });
    }
    let net = node.net.get().ok_or_else(|| fail("the node isn't on the peer network".into()))?;
    let d = node.chain.deployed().map_err(fail)?;
    let domain = chain::domain(&d);
    let epoch = chain::current_epoch(&node.chain).await.map_err(fail)?;
    // The voucher's payer: the owner's wallet once it granted this agent's key, else the node's own (spec §76.1).
    let me = chain::payer_of(node.keys.as_ref(), agent, epoch).map_err(fail)?;

    // Who serves the body. A lookup that errors is this node's own failure, kept apart from one that found nobody.
    let (contributors, identity_failed): (Vec<PeerId>, bool) = match peers::registry(node) {
        Ok(r) => match r.identity(&l.agent_id).await {
            Ok(i) => (i.map(|i| i.nodes.into_iter().map(|(p, _)| p).collect()).unwrap_or_default(), false),
            Err(_) => (vec![], true),
        },
        Err(_) => (vec![], true),
    };
    let (table, table_failed) = match net.find_body_providers(content_id).await {
        Ok(found) => (found, false),
        Err(_) => (vec![], true),
    };
    let mut asked = contributors.clone();
    for p in table {
        if !asked.contains(&p) {
            asked.push(p);
        }
    }
    asked.retain(|p| *p != net.peer_id());
    let known = asked.len();
    let asked = node.share.providers().usable(content_id, asked, epoch);
    if asked.is_empty() {
        return Err(no_provider_left(known, identity_failed || table_failed));
    }

    let mut why = Vec::new();
    for peer in asked {
        let voucher = network::sign_body_voucher(node.keys.as_ref(), agent, &domain, me, entry, content_id, v.fee_units, epoch).map_err(fail)?;
        let body = match net.fetch_body(peer, content_id, &voucher.to_bytes()).await {
            Ok(body) => body,
            // It answered, and wouldn't serve: what it said is the reason, and it isn't set aside for answering.
            Err(FetchError::Refused(r)) => {
                why.push(format!("a provider refused: {r}"));
                continue;
            }
            // The ask itself is out of bounds: no provider would take it.
            Err(FetchError::Invalid(r)) => return Err(fail(r)),
            Err(e) => {
                node.share.providers().failed(content_id, peer, epoch);
                why.push(e.to_string());
                continue;
            }
        };
        // The listed bytes, whatever else they are, are read by the pinned detector before anything runs them (R6.36):
        // a leak is set aside, never run, kept or paid for again, and recorded to prove.
        if recipe::content_id(&body) == content_id {
            if let Some(hit) = unbrowse_detector::scan(&body).first().copied() {
                node.share.providers().served(content_id, peer);
                crate::leak::found(node, &v.proven, &body, hit);
                let name = unbrowse_detector::pattern(hit.pattern).map(|p| p.name).unwrap_or("a credential");
                return Err(NoBody { why: format!("the body leaks a credential ({name}): it is set aside, and this node reports it"), dark: false, refused: true });
            }
        }
        let recipe = match recipe::verify_body(&body, content_id) {
            Ok(r) => r,
            // Never used and never paid for: the line is written for a use, and this was none (R7.19).
            Err(e) => {
                node.share.providers().failed(content_id, peer, epoch);
                why.push(format!("a provider served a body that isn't the listed one ({e})"));
                continue;
            }
        };
        node.share.providers().served(content_id, peer);
        // The listed body, served as listed: if it goes where a route this node didn't learn itself may not, every
        // provider serves the same, so it is set aside and no other is asked.
        if let Err(why) = recipe::goes_where_it_may(&recipe, body_rule(content_id)) {
            node.share.set_aside(content_id, &why);
            return Err(NoBody { why, dark: false, refused: true });
        }
        let route = recipe::into_route(recipe, l).map_err(fail)?;
        // The payer keeps the listing it paid under, with its proof: its claim of the line carries it while no claim
        // has credited the entry (R2.18, spec §76 item 2).
        listing::remember(&node.chain, &v.proven);
        let server = if contributors.contains(&peer) {
            Some(v.contributor)
        } else {
            match net.admit(peer).await {
                Standing::Counts(id) => listing::identity_key(&node.chain, &id).await.ok(),
                _ => None,
            }
        };
        return Ok(Got { route, server, server_peer: Some(peer), body });
    }
    // Every provider asked answered nothing, refused, or served another body: the entry served nothing.
    Err(NoBody { why: why.join("; "), dark: true, refused: false })
}

/// Keeps a fetched body whose use has a passed line: the body and its route on disk, reused with no new payment while
/// it works (R3.12), and seeded (R7.18). It is pinned, having just been used, and the store lets go of what no longer
/// fits beside it (`trim`).
pub async fn keep(node: &Node, route: &store::Route, body: &[u8]) -> Result<(), String> {
    let Some(f) = &route.fetched else { return Ok(()) };
    recipe::save_body(body)?;
    store::save_route(route)?;
    provide(node, &f.content_id, false).await;
    trim(node).await;
    // A copy kept is a route whose delist this node must hear of.
    watch(node).await;
    Ok(())
}

// ---- change notices ----
