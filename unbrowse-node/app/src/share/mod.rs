//! Route bodies between nodes (protocol §3.3, §7): serving the bodies this node holds, fetching another
//! contributor's, and seeding what it fetched.
//!
//! A node never runs a route for another node. A caller reads an entry's content identifier from the contributor's
//! signed listing, checked against a posted root (R3.9); asks the nodes that hold the body for it, the contributor's
//! own first, paying with a body voucher (R3.10); checks the bytes against that identifier (R7.19); keeps the body and
//! makes it a route of its own (`recipe::into_route`), which runs on its own node under its own session and is reused
//! with no new payment while it works (R3.12). The use's receipt line names the node that served the body as its
//! server, which is how serving is paid (R7.6). The body is kept (`keep`) only once that line is written and passed:
//! a body this node keeps is one its use was billed for.
//!
//! A node serves a body only against a voucher that pays the entry's fee for that body (`network::verify_body_voucher`),
//! and only bodies it holds: the routes it lists, and, unless the owner keeps it in light mode, the bodies it fetched
//! and paid for (R7.18). Which providers a caller still asks, and which entries served nothing lately, it keeps in
//! `Share`, saved under the node's home on every change (`Share::kept`): a restart still skips them, rather than
//! learning again, one timeout each, which providers are gone.
//!
//! A delist or a reprice reaches the nodes that keep a copy or serve the site in seconds (`announce`, `on_change`): the
//! contributor's node says so on the site's topic, and each node that watches it (`watch`) reads the chain again at
//! once for the entries it names. The chain stays the truth: a notice makes a node read it, never changes anything by
//! itself, and a node that heard nothing still reads it within `LIVE_FOR`.
//!
//! Here: what the node keeps of other nodes' bodies (`Share`). The parts: `rules` (whether a body may run here),
//! `providing` (serving bodies), `fetching` (fetching one) and `hearing` (the notices nodes send of them).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alloy::primitives::FixedBytes;
use unbrowse_net::{Bodies, PeerId, Providers};

use crate::{chain, listing, store, node::Node};
use crate::sync::Locked;

mod rules;
mod providing;
mod fetching;
mod hearing;
#[cfg(test)]
mod tests;

pub(crate) use rules::{bound, check_kept, egress, still_listed, NotRun};
#[cfg(test)]
pub(crate) use rules::run_as_own_in_tests;
pub(crate) use providing::{provide, provide_all, trim};
pub(crate) use fetching::{cached, drop_cached, fetch, keep, listing_of, NoBody};
pub(crate) use hearing::{announce_delist, announce_reprice, hear_changes, tried, watch};
use rules::{body_rule, drop_kept};
use providing::release;

// Read only by the tests.
#[cfg(test)]
use providing::body_store;
#[cfg(test)]
use fetching::no_provider_left;
#[cfg(test)]
use hearing::notices;

/// What one node keeps in memory about other nodes' bodies.
#[derive(Default)]
pub struct Share {
    /// The providers set aside for a body, on R7.20's doubling schedule.
    providers: Mutex<Providers>,
    /// The entries that served nothing, on R7.12's.
    dark: Mutex<Dark>,
    /// The signed listings this node read and checked, by entry: what a call that names an entry fetches its body by.
    /// Listings of one body are one entry (R2.4) and only accumulate (R2.16), so an entry keeps each contributor's
    /// listing of each route, the newest version of it, and the last one read last.
    listings: Mutex<HashMap<FixedBytes<32>, Vec<listing::Proven>>>,
    /// When the chain last showed each entry whose body this node keeps as live: a read route runs from its kept body
    /// for `LIVE_FOR` after that without asking the chain again.
    live: Mutex<HashMap<FixedBytes<32>, Instant>>,
    /// The bodies, by content identifier, that go where a route this node didn't learn itself may not (R2.28), and
    /// why: an entry that lists one is skipped, never paid for. Its providers served it, so it isn't dark; it is the
    /// body that is bad, and a version never changes (R2.6).
    refused: Mutex<HashMap<String, String>>,
    /// When a change notice last made the node begin reading the chain for each entry: a notice that arrived before
    /// that read began is one the read answers.
    rechecked: Mutex<HashMap<FixedBytes<32>, Instant>>,
    /// The entries whose contributor signed a withdrawal of their listing before any claim put them on the chain, with
    /// the version withdrawn (R2.16): neither run nor fetched again until a later version is listed.
    withdrawn: Mutex<HashMap<FixedBytes<32>, u64>>,
}

/// The files the two schedules are kept in, under the node's home.
pub const SET_ASIDE_FILE: &str = "set-aside.json";

pub const DARK_FILE: &str = "dark-entries.json";

impl Share {
    /// The node's share state with the providers set aside (R7.20) and the entries that served nothing (R7.12) as
    /// they were last saved under `home`, and saved there again on every change. A file that doesn't read is empty.
    pub fn kept(home: &std::path::Path) -> Share {
        Share {
            providers: Mutex::new(Providers::open(home.join(SET_ASIDE_FILE))),
            dark: Mutex::new(Dark::open(home.join(DARK_FILE))),
            ..Share::default()
        }
    }

    /// Keeps a listing this node checked under its entry (its body's, `SignedListing::entry`): beside the other
    /// listings of the same body, in place of an older version of the same contributor's listing of the same route.
    pub fn saw(&self, p: &listing::Proven) {
        let mut all = self.listings.locked();
        let id = p.listing.entry();
        let kept = all.entry(id).or_default();
        let same = |k: &listing::Proven| k.listing.agent_id == p.listing.agent_id && k.listing.route_id == p.listing.route_id;
        match kept.iter().position(same) {
            Some(i) if kept[i].listing.version > p.listing.version => {}
            Some(i) => {
                kept.remove(i);
                kept.push(p.clone());
            }
            None => {
                if kept.len() >= LISTINGS_PER_ENTRY {
                    kept.remove(0);
                }
                kept.push(p.clone());
            }
        }
        // Republishing restores a withdrawn listing (R2.16).
        let mut withdrawn = self.withdrawn.locked();
        if withdrawn.get(&id).is_some_and(|v| *v < p.listing.version) {
            withdrawn.remove(&id);
        }
    }

    /// Whether the contributor withdrew `entry`'s listing, as the version this node read last.
    pub fn withdrawn(&self, entry: FixedBytes<32>) -> bool {
        self.withdrawn.locked().contains_key(&entry)
    }

    fn withdraw(&self, entry: FixedBytes<32>, version: u64) {
        self.withdrawn.locked().insert(entry, version);
    }

    /// The listings this node checked for the site `page` is on.
    pub fn known_on(&self, page: &str) -> Vec<listing::Proven> {
        let Some(site) = unbrowse_net::site_of(page) else { return vec![] };
        let all = self.listings.locked();
        all.values()
            .flatten()
            .filter(|p| unbrowse_net::site_of(&p.listing.site).as_deref() == Some(site.as_str()) && !self.withdrawn(p.listing.entry()))
            .cloned()
            .collect()
    }

    /// An entry of route `key` (`chain::route_key`) whose signed listing this node read.
    pub(crate) fn entry_on(&self, key: FixedBytes<32>) -> Option<FixedBytes<32>> {
        let all = self.listings.locked();
        all.iter().find(|(_, ps)| ps.iter().any(|p| chain::route_key(&p.listing.route_id).ok() == Some(key))).map(|(e, _)| *e)
    }

    /// The listing of `entry` this node read last: any listing of an entry names its body, which is all a fetch needs.
    pub(crate) fn known(&self, entry: FixedBytes<32>) -> Option<listing::Proven> {
        self.listings.locked().get(&entry).and_then(|ps| ps.last().cloned())
    }

    /// The listing of `entry` whose words are `description`, else the one read last.
    pub(crate) fn known_as(&self, entry: FixedBytes<32>, description: &str) -> Option<listing::Proven> {
        let all = self.listings.locked();
        let ps = all.get(&entry)?;
        ps.iter().rev().find(|p| p.listing.terms.description == description).or(ps.last()).cloned()
    }

    /// The epoch an entry that served nothing comes back in, while it is off the ranking.
    pub fn off_until(&self, entry: FixedBytes<32>, epoch: u64) -> Option<u64> {
        self.dark.locked().off_until(entry, epoch)
    }

    fn served_nothing(&self, entry: FixedBytes<32>, epoch: u64) {
        self.dark.locked().served_nothing(entry, epoch)
    }

    fn served(&self, entry: FixedBytes<32>) {
        self.dark.locked().served(entry)
    }

    fn providers(&self) -> std::sync::MutexGuard<'_, Providers> {
        self.providers.locked()
    }

    /// The chain showed `entry` live at `at`.
    pub(crate) fn saw_live(&self, entry: FixedBytes<32>, at: Instant) {
        self.live.locked().insert(entry, at);
    }

    /// Whether the chain showed `entry` live within `LIVE_FOR` of `now`.
    pub(crate) fn live_lately(&self, entry: FixedBytes<32>, now: Instant) -> bool {
        self.live.locked().get(&entry).is_some_and(|at| now.saturating_duration_since(*at) < LIVE_FOR)
    }

    /// Why the body `content_id` names is set aside, if it is.
    pub fn refused(&self, content_id: &str) -> Option<String> {
        self.refused.locked().get(content_id).cloned()
    }

    /// Sets aside the body `content_id` names: it goes where a route this node didn't learn itself may not.
    pub fn set_aside(&self, content_id: &str, why: &str) {
        self.refused.locked().insert(content_id.to_string(), why.to_string());
    }

    fn forget_live(&self, entry: FixedBytes<32>) {
        self.live.locked().remove(&entry);
    }

    /// Moves every answer the chain gave back by `by`, as if that long had passed since.
    #[cfg(test)]
    fn age_live(&self, by: Duration) {
        for at in self.live.locked().values_mut() {
            *at = at.checked_sub(by).unwrap_or(*at);
        }
    }
}

/// The most listings one entry keeps (`Share::saw`): the oldest read goes first past it.
const LISTINGS_PER_ENTRY: usize = 32;

/// How long an entry the chain showed live is taken to still be live, for a read route run from its kept body: a delist
/// reaches a node that keeps the body within this long, and a route called often reads the chain once in it.
pub const LIVE_FOR: Duration = Duration::from_secs(10 * 60);

/// The entries none of whose providers served a body (R7.11, R7.12). On its `k`-th dark epoch an entry is off the
/// ranking for the rest of that epoch and `min(2^(k-1), 32)` epochs after it: callers skip it and try the next entry.
/// A body served clears its count, as a good serve clears a provider's (`Providers::served`); whether the count should
/// ever reset is open in R7.12.
#[derive(Clone, Debug, Default)]
pub struct Dark {
    /// Dark epochs counted, and the last one.
    entries: HashMap<FixedBytes<32>, (u32, u64)>,
    /// The file the schedule is kept in, if any.
    kept: Option<std::path::PathBuf>,
}

/// One dark entry, as the file keeps it.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct KeptDark {
    entry: FixedBytes<32>,
    count: u32,
    last: u64,
}

impl Dark {
    /// The schedule kept at `path` (`unbrowse_net::load_kept`: small, versioned, bounded, and empty when it doesn't
    /// read), saved there on every change.
    pub fn open(path: std::path::PathBuf) -> Dark {
        let entries = unbrowse_net::load_kept::<KeptDark>(&path, &unbrowse_files::DARK_ENTRIES).into_iter().filter(|k| k.count > 0).map(|k| (k.entry, (k.count, k.last))).collect();
        Dark { entries, kept: Some(path) }
    }

    /// `entry` was tried in `epoch` and no provider served it. An epoch counts once, however often it was tried.
    pub fn served_nothing(&mut self, entry: FixedBytes<32>, epoch: u64) {
        let (k, last) = self.entries.entry(entry).or_insert((0, 0));
        if *k > 0 && *last == epoch {
            return;
        }
        *k += 1;
        *last = epoch;
        // Past the bound, the entries dark longest ago are forgotten first.
        while self.entries.len() > unbrowse_net::MAX_KEPT {
            let Some(oldest) = self.entries.iter().min_by_key(|(_, (_, last))| *last).map(|(e, _)| *e) else { break };
            self.entries.remove(&oldest);
        }
        self.save();
    }

    pub fn served(&mut self, entry: FixedBytes<32>) {
        if self.entries.remove(&entry).is_some() {
            self.save();
        }
    }

    fn save(&self) {
        let Some(path) = &self.kept else { return };
        let items: Vec<KeptDark> = self.entries.iter().map(|(e, (count, last))| KeptDark { entry: *e, count: *count, last: *last }).collect();
        unbrowse_net::save_kept(path, &unbrowse_files::DARK_ENTRIES, &items);
    }

    /// While `entry` is off the ranking in `epoch`, the epoch it returns in.
    pub fn off_until(&self, entry: FixedBytes<32>, epoch: u64) -> Option<u64> {
        let (k, last) = *self.entries.get(&entry)?;
        let back = last.saturating_add(1).saturating_add(unbrowse_net::exclusion(k));
        (epoch >= last && epoch < back).then_some(back)
    }
}

// ---- serving ----

/// What this node answers a caller that asks it for a body: the body, once its payment checks.
pub struct Served(pub Arc<Node>);

impl Bodies for Served {
    async fn serve(&self, from: PeerId, content_id: &str, payment: &[u8]) -> Result<Vec<u8>, String> {
        release(&self.0, from, content_id, payment).await
    }
}

/// The entries this node serves the body `content_id` under, each with its site and whose it is: every version of a
/// route it lists that names the body (a version never changes, R2.6, so an older one is still that entry's body), and,
/// unless the owner keeps the node in light mode, every entry whose body it fetched and paid for and keeps (R7.18).
/// Entries that list byte-identical bodies share one content id, so a body may serve several; the body is held once,
/// by its content id, and each entry is paid for as itself.
fn held(chain: &chain::Chain, content_id: &str) -> Vec<(FixedBytes<32>, String, Whose)> {
    let mut out: Vec<(FixedBytes<32>, String, Whose)> = Vec::new();
    for k in listing::load_book(chain).listings.into_iter().filter(|k| k.listing.content_id == content_id) {
        let entry = k.listing.entry();
        if !out.iter().any(|(e, _, _)| *e == entry) {
            out.push((entry, k.listing.site, Whose::Own));
        }
    }
    if !store::load_settings().light {
        for r in store::load_routes() {
            let Some(f) = r.fetched.filter(|f| f.content_id == content_id) else { continue };
            let Ok(entry) = f.entry_id.parse::<FixedBytes<32>>() else { continue };
            if !out.iter().any(|(e, _, _)| *e == entry) {
                out.push((entry, r.site, Whose::Fetched));
            }
        }
    }
    out
}

/// Whose an entry a node serves a body under is: its own listing, another contributor's it fetched, or another
/// contributor's whose signed listing names a body this node keeps for an entry it fetched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Whose {
    Own,
    Fetched,
    Seen,
}

/// `entry`, when this node seeds the body `content_id` and the signed listing it read for `entry` names that body and
/// still checks against the chain (its signer's, live, under a posted root). Never in light mode.
async fn seen_under(node: &Node, content_id: &str, entry: FixedBytes<32>) -> Option<(FixedBytes<32>, String, Whose)> {
    if store::load_settings().light {
        return None;
    }
    let p = node.share.known(entry).filter(|p| p.listing.content_id == content_id)?;
    let v = listing::verify(&node.chain, &p).await.ok()?;
    Some((entry, v.proven.listing.site, Whose::Seen))
}
