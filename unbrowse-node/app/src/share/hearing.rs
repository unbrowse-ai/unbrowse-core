//! What the network hears about bodies: the sites this node watches, the notices it announces (a listing, a delisting,
//! a new fee), and what it does on hearing another node's.

use std::sync::Arc;
use std::time::{Duration, Instant};

use alloy::primitives::FixedBytes;
use unbrowse_net::{Change, ChangeKind, Heard};

use crate::{chain, listing, peers, store, node::Node};
use crate::sync::Locked;

use super::*;

/// How long the node remembers when it last began reading the chain for an entry because of a notice. A notice that
/// arrived before such a read began is one the read answers; one older than this is read again, which only costs a read.
pub(super) const RECHECKED_FOR: Duration = Duration::from_secs(60);

/// The sites whose change notices this node watches: those it lists live routes for, so it is on the topic its own
/// notices go out on; those it keeps another contributor's body for; and those it holds routes for.
pub fn watched_sites() -> Vec<String> {
    let mut sites: Vec<String> = store::load_routes()
        .into_iter()
        .filter(|r| r.fetched.is_some() || r.listing.as_ref().is_some_and(|l| l.live))
        .map(|r| r.site)
        .chain(store::load_held().into_iter().map(|h| h.site))
        .collect();
    sites.sort();
    sites.dedup();
    sites
}

/// Watches the sites `watched_sites` names, and no others.
pub async fn watch(node: &Node) {
    if let Some(net) = node.net.get() {
        if let Err(e) = net.watch(watched_sites()).await {
            eprintln!("peers: couldn't watch the sites this node keeps routes for: {e}");
        }
    }
}

/// The notices that say this node changed `entries` on the chain, each `(site, entry)`: one a site, at most
/// `MAX_CHANGED` entries each.
pub(super) fn notices(kind: ChangeKind, entries: Vec<(String, FixedBytes<32>)>) -> Vec<Change> {
    let mut by_site: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for (site, entry) in entries {
        let Some(site) = unbrowse_net::site_of(&site) else { continue };
        let ids = by_site.entry(site).or_default();
        let id = format!("{entry:#x}");
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    by_site
        .into_iter()
        .flat_map(|(site, ids)| ids.chunks(unbrowse_net::changes::MAX_CHANGED).map(|c| Change::now(&site, kind, c.to_vec())).collect::<Vec<_>>())
        .collect()
}

/// Says on each site's topic that this node changed `entries` on the chain, once the change has landed there: the
/// nodes that keep or serve them read the chain again now rather than within `LIVE_FOR`. It runs in the background:
/// a node that hears nothing reads the chain on its own schedule, so a notice that doesn't go out costs only time.
pub fn announce(node: &Node, kind: ChangeKind, entries: Vec<(String, FixedBytes<32>)>) {
    publish(node, notices(kind, entries));
}

/// Publishes notices in the background.
pub(super) fn publish(node: &Node, notices: Vec<Change>) {
    let Some(net) = node.net.get().cloned() else { return };
    tokio::spawn(async move {
        for c in notices {
            let site = c.site.clone();
            if let Err(e) = net.publish_change(c).await {
                eprintln!("peers: couldn't tell the nodes watching {site}: {e}");
            }
        }
    });
}

/// Says on the site's topic that this node delisted the route whose body is `entry`. The notice carries the delist
/// signed by the key that signed the listing (`listing::sign_withdrawal`): the chain holds the entry only once a claim
/// has credited it, and until then the signature is the contributor's word that the listing is withdrawn (R2.16).
pub async fn announce_delist(node: &Node, site: &str, entry: FixedBytes<32>) {
    let signed = async {
        let content = listing::load_book(&node.chain).listings.into_iter().find(|k| k.listing.entry() == entry).map(|k| k.listing.content_id).ok_or("no listing of it")?;
        let lister = listing::lister(&node.chain, node.keys.as_ref(), &node.info.name).await?;
        let domain = chain::domain(&node.chain.deployed()?);
        let site = unbrowse_net::site_of(site).ok_or("not a site")?;
        let mut c = Change::now(&site, ChangeKind::Delisted, vec![format!("{entry:#x}")]);
        c.signed = vec![listing::sign_withdrawal(&lister.key, &domain, entry, &content, c.at)?];
        Ok::<_, String>(c)
    };
    match signed.await {
        Ok(c) => publish(node, vec![c]),
        Err(e) => {
            eprintln!("peers: couldn't sign the delist of {entry:#x}, so it goes out unsigned: {e}");
            announce(node, ChangeKind::Delisted, vec![(site.to_string(), entry)]);
        }
    }
}

/// Whether `sig` is the signed withdrawal, at `at`, of the listing this node read for `entry` and keeps the body of:
/// the key that signed that listing signed it.
pub(super) fn withdrawn_by_lister(node: &Node, entry: FixedBytes<32>, content_id: &str, sig: &str, at: u64) -> bool {
    let Some(p) = node.share.known(entry).filter(|p| p.listing.content_id == content_id) else { return false };
    let Ok(d) = node.chain.deployed() else { return false };
    let domain = chain::domain(&d);
    match (p.listing.signer(&domain), listing::withdrawal_signer(sig, &domain, entry, content_id, at)) {
        (Ok(lister), Ok(signer)) => lister == signer,
        _ => false,
    }
}

/// Says on their sites' topics that this node's fee changed, which every entry it lists live charges.
pub fn announce_reprice(node: &Node) {
    let entries = store::load_routes()
        .into_iter()
        .filter_map(|r| r.listing.filter(|l| l.live).and_then(|l| l.entry_id.parse::<FixedBytes<32>>().ok()).map(|e| (r.site, e)))
        .collect();
    announce(node, ChangeKind::Repriced, entries);
}

/// A change notice from a node that counts: the chain is read again, now, for each entry it names that this node keeps
/// a copy of or holds. A kept copy whose entry is delisted is dropped (`still_listed`); a held route whose entry is
/// delisted is released, and one still live takes the fee the chain shows. Whatever the notice says, only what the
/// chain says changes anything, so a notice for an entry still live, or one this node has nothing of, changes nothing.
pub async fn on_change(node: &Node, heard: Heard, arrived: Instant) {
    for (i, id) in heard.change.entries.iter().enumerate() {
        let Ok(entry) = id.parse::<FixedBytes<32>>() else { continue };
        {
            // A read of the entry that began after this notice arrived saw the chain as it was after the change the
            // notice tells of, so it answers this notice too. One that began before it, however recent, didn't: a
            // second notice soon after a first is a second change, and is read again.
            let mut rechecked = node.share.rechecked.locked();
            if rechecked.get(&entry).is_some_and(|began| *began > arrived) {
                continue;
            }
            let now = Instant::now();
            rechecked.insert(entry, now);
            if rechecked.len() > unbrowse_net::MAX_KEPT {
                rechecked.retain(|_, began| now.saturating_duration_since(*began) < RECHECKED_FOR);
            }
        }
        let withdrawal = heard.change.signed.get(i).filter(|_| heard.change.kind == ChangeKind::Delisted);
        for r in store::load_routes().into_iter().filter(|r| r.fetched.as_ref().is_some_and(|f| f.entry_id.parse::<FixedBytes<32>>().ok() == Some(entry))) {
            node.share.forget_live(entry);
            // An entry no claim has put on the chain is withdrawn by its contributor's signature alone (R2.16).
            if let (Some(sig), Some(f)) = (withdrawal, r.fetched.as_ref()) {
                if matches!(chain::entry_by_hash(&node.chain, entry).await, Ok(None)) && withdrawn_by_lister(node, entry, &f.content_id, sig, heard.change.at) {
                    let version = node.share.known(entry).map_or(0, |p| p.listing.version);
                    node.share.withdraw(entry, version);
                    drop_kept(node, &r, entry).await;
                    eprintln!("peers: {} withdrew its route {id}, signed by the key that listed it: the copy this node kept is dropped", heard.identity);
                    continue;
                }
            }
            let read = store::Route { write: false, ..r };
            if still_listed(node, &read).await == Err(NotRun::Delisted) {
                eprintln!("peers: {} said its route {id} is delisted, and the chain agrees: the copy this node kept is dropped", heard.identity);
            }
        }
        recheck_held(node, entry).await;
    }
}

/// Reads the chain for a held route's entry: one delisted is released and no longer held, one still live takes the fee
/// the chain shows. A chain that can't be read leaves it as it is.
pub(super) async fn recheck_held(node: &Node, entry: FixedBytes<32>) {
    let held = store::load_held();
    let Some(h) = held.iter().find(|h| h.entry_id.parse::<FixedBytes<32>>().ok() == Some(entry)).cloned() else { return };
    let Ok(on_chain) = chain::entry_by_hash(&node.chain, entry).await else { return };
    let mut held = held;
    match on_chain {
        Some((_, e)) if e.live => {
            if (h.fee - e.fee).abs() < 1e-12 {
                return;
            }
            for x in held.iter_mut().filter(|x| x.entry_id == h.entry_id) {
                x.fee = e.fee;
            }
        }
        _ => {
            let Ok(me) = chain::owner_address(node.keys.as_ref()) else { return };
            held.retain(|x| x.entry_id != h.entry_id);
            held.extend(peers::release_all(node, me, vec![h]).await);
        }
    }
    store::log_failed("save the routes it holds", store::save_held(&held));
}

/// Hands every change notice the network reads to `on_change`, one at a time, for as long as the network runs.
pub fn hear_changes(node: Arc<Node>, net: &unbrowse_net::Net) {
    let Some(mut heard) = net.changes() else { return };
    tokio::spawn(async move {
        while let Some(h) = heard.recv().await {
            // Taken off the stream no sooner than it arrived, so a read that began after this began after it came.
            let arrived = Instant::now();
            on_change(&node, h, arrived).await;
        }
    });
}

/// What happens to an entry's tries: a body served brings it back to the ranking, none sets it aside.
pub fn tried(node: &Node, entry: FixedBytes<32>, epoch: u64, served: bool) {
    if served {
        node.share.served(entry);
    } else {
        node.share.served_nothing(entry, epoch);
    }
}

// ---- running another contributor's body ----
