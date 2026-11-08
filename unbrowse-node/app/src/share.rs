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

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alloy::primitives::{Address, FixedBytes};
use unbrowse_learn::egress::Egress;
use unbrowse_learn::Class;
use unbrowse_net::{Bodies, Change, ChangeKind, FetchError, Heard, PeerId, Providers, Registry, Standing};

use crate::{chain, listing, network, peers, recipe, store};
use crate::node::Node;
use crate::sync::Locked;

/// What one node keeps in memory about other nodes' bodies.
#[derive(Default)]
pub struct Share {
    /// The entries that failed in this node (R5.4).
    demoted: Mutex<crate::rank::reputation::Demoted>,
    /// The providers set aside for a body, on R7.20's doubling schedule.
    providers: Mutex<Providers>,
    /// The entries that served nothing, on R7.12's.
    dark: Mutex<Dark>,
    /// The bodies refused for what this network did, not for what they say (`rest`).
    resting: Mutex<HashMap<String, (String, Instant)>>,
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
/// The file local demotions are kept in, under the node's home.
pub const DEMOTED_FILE: &str = "demoted.json";

/// How long a body refused for what this network did rests (`Share::rest`).
const RESTS_FOR: Duration = Duration::from_secs(600);

impl Share {
    /// The node's share state with the providers set aside (R7.20) and the entries that served nothing (R7.12) as
    /// they were last saved under `home`, and saved there again on every change. A file that doesn't read is empty.
    pub fn kept(home: &std::path::Path) -> Share {
        Share {
            providers: Mutex::new(Providers::open(home.join(SET_ASIDE_FILE))),
            dark: Mutex::new(Dark::open(home.join(DARK_FILE))),
            demoted: Mutex::new(crate::rank::reputation::Demoted::open(home.join(DEMOTED_FILE))),
            resting: Mutex::default(),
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

    /// A use of `entry` ran and failed: it goes last in this node's picks for `LOCAL_DEMOTION` (R5.4).
    pub fn demote(&self, entry: FixedBytes<32>) {
        self.demoted.locked().demote(entry, store::now());
    }

    /// Whether a failure here still demotes `entry`.
    pub fn demoted(&self, entry: FixedBytes<32>) -> bool {
        self.demoted.locked().demoted(entry, store::now())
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

    /// Leaves the body `content_id` names alone for a while: it was refused for where this network sent it just now, so
    /// its entry isn't fetched and refused over and over, and it is looked at again once a VPN or a captive portal may
    /// have gone.
    pub fn rest(&self, content_id: &str, why: &str) {
        self.resting.locked().insert(content_id.to_string(), (why.to_string(), Instant::now()));
    }

    /// Why the body `content_id` names rests, while it does.
    pub fn resting(&self, content_id: &str) -> Option<String> {
        self.resting.locked().get(content_id).filter(|(_, at)| at.elapsed() < RESTS_FOR).map(|(why, _)| why.clone())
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

/// Why a route made from another contributor's body didn't run from the copy this node keeps.
#[derive(Debug, PartialEq)]
pub enum NotRun {
    /// The contributor delisted the entry: the kept body is dropped, and the route is neither offered nor run again.
    Delisted,
    /// The route writes and the chain couldn't be read, so whether the entry is still live is unknown.
    Unchecked(String),
}

impl NotRun {
    pub fn why(&self) -> String {
        match self {
            NotRun::Delisted => "its contributor delisted this route, so the copy this node kept was dropped and nothing ran: use another route for the site, or learn one with unbrowse_do".into(),
            NotRun::Unchecked(e) => format!("this route changes things on the site, and the chain couldn't be read to check its contributor still lists it, so nothing ran ({e}): try again once the chain answers"),
        }
    }
}

/// Whether a route made from another contributor's body may run from the copy this node keeps: its entry must still be
/// live. Delisting is the contributor's way to withdraw a route, so it has to reach every node that kept the body, not
/// only those that fetch it afresh. A read route asks the chain at most once in `LIVE_FOR`, and keeps running while
/// the chain can't be read: what it does is only read. A route that writes asks every time, and never runs on an
/// answer it couldn't get. A delisted entry's body and route are dropped here. A route this node learned itself passes.
pub async fn still_listed(node: &Node, route: &store::Route) -> Result<(), NotRun> {
    let Some(f) = &route.fetched else { return Ok(()) };
    let Ok(entry) = f.entry_id.parse::<FixedBytes<32>>() else {
        drop_cached(node, route).await;
        return Err(NotRun::Delisted);
    };
    if !route.write && node.share.live_lately(entry, Instant::now()) {
        return Ok(());
    }
    match chain::entry_by_hash(&node.chain, entry).await {
        Ok(Some((_, e))) if e.live => {
            node.share.saw_live(entry, Instant::now());
            Ok(())
        }
        // No claim has credited the body's entry yet, so nothing on the chain can have delisted it: it is withdrawn, if
        // at all, between nodes (R2.16).
        Ok(None) => {
            node.share.saw_live(entry, Instant::now());
            Ok(())
        }
        Ok(Some(_)) => {
            sut_reachable!("a kept copy of a delisted route was dropped instead of run", &serde_json::json!({ "entry": f.entry_id, "write": route.write }));
            drop_kept(node, route, entry).await;
            Err(NotRun::Delisted)
        }
        Err(e) if route.write => {
            sut_reachable!("a kept route that writes didn't run while the chain couldn't say it is listed", &serde_json::json!({ "entry": f.entry_id }));
            Err(NotRun::Unchecked(e))
        }
        Err(_) => Ok(()),
    }
}

/// Drops a kept copy whose entry is delisted, or withdrawn: the route goes, and its bytes too unless they are a body this
/// node lists itself or keeps for another entry.
async fn drop_kept(node: &Node, route: &store::Route, entry: FixedBytes<32>) {
    let Some(f) = &route.fetched else { return };
    node.share.forget_live(entry);
    drop_cached(node, route).await;
    let elsewhere = listing::load_book(&node.chain).listings.iter().any(|k| k.listing.content_id == f.content_id)
        || store::load_routes().iter().any(|r| r.fetched.as_ref().is_some_and(|o| o.content_id == f.content_id));
    if !elsewhere {
        recipe::drop_body(&f.content_id);
    }
}

/// Asks the chain about every kept body whose entry it hasn't shown live within `LIVE_FOR`, so a delisted route stops
/// being offered within that bound even when no agent calls it. A chain that can't be read leaves them as they are.
pub async fn check_kept(node: &Node) {
    let now = Instant::now();
    for r in store::load_routes() {
        let Some(entry) = r.fetched.as_ref().and_then(|f| f.entry_id.parse::<FixedBytes<32>>().ok()) else { continue };
        if node.share.live_lately(entry, now) {
            continue;
        }
        // Only the read's outcome matters here: a write route's unknown is the same as a read's.
        let read = store::Route { write: false, ..r };
        let _ = still_listed(node, &read).await;
    }
}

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

/// Releases a body this node holds against a payment for it (R3.11, R7.5): a body voucher for one of the entries this
/// node serves the body under and for this body, covering that entry's fee, its agent authorised and unexpired, its
/// payer's deposit covering it, its epoch current and its nonce unspent. Every check is made against the voucher's own
/// entry: it must be live, and one of this node's own is still this node's on the chain. The release is noted, so a
/// passed line for the use is kept when it comes.
async fn release(node: &Node, from: PeerId, content_id: &str, payment: &[u8]) -> Result<Vec<u8>, String> {
    // The owner's pause stops what the node does for others as much as for its own agents.
    if store::load_settings().paused {
        return Err("the node is paused by its owner".into());
    }
    let under = held(&node.chain, content_id);
    if under.is_empty() {
        return Err("this node doesn't serve that body".into());
    }
    if crate::leak::taken_down(content_id) {
        return Err("that body leaks a credential: it is never served".into());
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
    store::log_activity(&store::Activity {
        at: store::now(),
        who: format!("peer:{from}"),
        site,
        what: format!("Served a route's body to {:#x}", v.payer),
        kind: "body".into(),
        result: "done".into(),
        ms: None,
        unb: Some(e.fee),
        tx: None,
        note: Some(format!(
            "Paid when the caller's use of it passes: the line names this node as its server, which earns it the serving share. {}",
            if free { "A failed use is free: the caller is within its free-failure cap" } else { "The caller is past its free-failure cap, so a failed use pays in full" }
        )),
    });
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
/// - a body the node lists itself, any version of it, on any chain (`listing::listed_bodies`), is pinned: it is the node's own route,
///   and its callers fetch it from here;
/// - a body a route made from it was used within `PINNED_FOR` is pinned: this node's agents use it;
/// - anything else is a cache, let go least recently used first once the store is over its bound (`trim`).
///
/// A body's last use is the latest of its file's time (when it was kept or last served to a paying caller,
/// `recipe::used_body`), and the last call and the fetch of each route made from it. All of it is read from disk, so
/// a restart accounts for the store exactly as before it.
pub fn body_store(now: u64) -> Vec<store::Stored> {
    let own = listing::listed_bodies();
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
    let stored = body_store(store::now());
    let out = store::over_bound(&stored, bound);
    if out.is_empty() {
        return out;
    }
    sut_reachable!("the body store let go of its least recently used bodies to stay within storage_gb", &serde_json::json!({ "bodies": out.len() }));
    for content_id in &out {
        evict(node, content_id).await;
    }
    store::log_activity(&store::Activity {
        at: store::now(),
        who: "Node".into(),
        site: String::new(),
        what: format!("Let go of {} route bod{} nobody here used lately, to stay within storage", out.len(), if out.len() == 1 { "y" } else { "ies" }),
        kind: "body".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note: Some("A route made from one is fetched again, and paid for, the next time an agent asks for it".into()),
    });
    node.events.emit("activity", ());
    out
}

/// Lets a body go: the routes made from it, its bytes, and the node's provider record for it, so the table stops
/// sending callers here for a body this node no longer holds (R7.18). A route made from it is fetched again, and paid
/// for, the next time an agent asks for it.
async fn evict(node: &Node, content_id: &str) {
    for r in store::load_routes().into_iter().filter(|r| r.fetched.as_ref().is_some_and(|f| f.content_id == content_id)) {
        let _ = store::delete_route(&r.id);
        if let Some(entry) = r.fetched.as_ref().and_then(|f| f.entry_id.parse::<FixedBytes<32>>().ok()) {
            node.share.forget_live(entry);
        }
    }
    recipe::drop_body(content_id);
    if let Some(net) = node.net.get() {
        let _ = net.stop_providing_body(content_id).await;
    }
    peers::listings_changed();
}

// ---- fetching ----

/// The route made from an entry's body this node fetched before, if it still has it.
pub fn cached(entry: &str) -> Option<store::Route> {
    let entry: FixedBytes<32> = entry.parse().ok()?;
    let entry = format!("{entry:#x}");
    // A kept body is run from the cache only while it passes every check a fetched body passes now (`recheck_kept`).
    store::load_routes().into_iter().find(|r| r.fetched.as_ref().is_some_and(|f| f.entry_id.eq_ignore_ascii_case(&entry) && recheck_kept(f).is_ok()))
}

/// Whether the kept body behind `f` passes every check a fetched body passes now (`recipe::recheck`): one kept before a
/// rule was added doesn't. A route whose body bytes the store let go of can't be checked again and runs as it was kept;
/// bytes that are there and no longer hash to their name are another body.
fn recheck_kept(f: &store::Fetched) -> Result<(), String> {
    match recipe::kept_bytes(&f.content_id) {
        Some(b) => recipe::recheck(&b, &f.content_id, body_rule(&f.content_id)).map(drop).map_err(|e| e.to_string()),
        None => Ok(()),
    }
}

/// Why a route made from someone else's kept body doesn't run, if it doesn't: the body is set aside, or no longer passes
/// the checks. Every way to a kept route runs through here (`run_route`, the owner's own call), not only a call that
/// names its entry: it runs under the owner's session, and a route found by its id or its goal is the same body.
pub fn may_run_kept(node: &Node, route: &store::Route) -> Result<(), String> {
    let Some(f) = &route.fetched else { return Ok(()) };
    if let Some(why) = node.share.refused(&f.content_id) {
        return Err(why);
    }
    // A site's word against its routes reaches kept copies as a contributor's delisting does (R4.17).
    if crate::sitepolicy::of(&route.site).is_some_and(|p| p.delisted) {
        return Err(format!("{} delisted its routes (its site policy, R4.17)", route.site));
    }
    recheck_kept(f)
}

/// Whether a refusal of `route`'s call is the body's own doing: what its steps say breaks the rule by itself (plain HTTP,
/// an address inside, a host made at call time), so it would be refused anywhere. A body whose steps all pass was refused
/// for where a name resolved or a site redirected on this network just now: a VPN or a captive portal does that to every
/// body it touches, and that is nothing to delete a paid-for copy over.
pub fn refused_for_what_it_says(route: &store::Route) -> bool {
    route.graph.steps.iter().any(|s| {
        let authority = s.url.split_once("://").map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default()).unwrap_or_default();
        let url = (!authority.contains(['{', '}'])).then(|| url::Url::parse(&s.url.replace('{', "%7B").replace('}', "%7D")).ok()).flatten();
        url.is_none_or(|u| unbrowse_learn::egress::Egress::Foreign.request(&u).is_err())
    })
}

/// A fetched route that failed is let go: a version is reused only while it works (R3.12), and the next call fetches
/// the entry's body afresh. The node stops seeding the body, unless it still serves it under another entry.
pub async fn drop_cached(node: &Node, route: &store::Route) {
    let Some(f) = &route.fetched else { return };
    let _ = store::delete_route(&route.id);
    peers::listings_changed();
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
fn no_provider_left(known: usize, lookup_failed: bool) -> NoBody {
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
    // A body flagged as leaking a credential is never fetched or paid for again (R7.20).
    if crate::leak::taken_down(content_id) {
        return Err(NoBody { why: "the body leaks a credential: it is never fetched, run or paid for".into(), dark: false, refused: true });
    }
    let net = node.peers().ok_or_else(|| fail("the node isn't on the peer network".into()))?;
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
            // This node's network stopped under the ask: the failure is its own, and is no mark against the peer.
            Err(_) if net.stopped() => return Err(fail("the node left the peer network".into())),
            Err(e) => {
                node.share.providers().failed(content_id, peer, epoch);
                why.push(e.to_string());
                continue;
            }
        };
        // Every check runs before anything runs the body (`recipe::admit`): the listed bytes are read by the pinned
        // detector (R6.36), and a body that sets the session, the connection or a credential of its own, or goes
        // where a route this node didn't learn itself may not, is the listed one all the same: every provider serves
        // the same, so the entry is set aside and no other is asked. Never used and never paid for: the line is
        // written for a use, and this was none (R7.19).
        let route = match recipe::admit(&body, l, body_rule(content_id)) {
            Ok(route) => route,
            Err(recipe::Refusal::NotListed(e)) => {
                node.share.providers().failed(content_id, peer, epoch);
                why.push(format!("a provider served a body that isn't the listed one ({e})"));
                continue;
            }
            Err(recipe::Refusal::Leaks(hit)) => {
                node.share.providers().served(content_id, peer);
                crate::leak::found(node, &v.proven, hit);
                let why = format!("{}: it is set aside for good, never run, kept or paid for", recipe::Refusal::Leaks(hit));
                return Err(NoBody { why, dark: false, refused: true });
            }
            Err(recipe::Refusal::SetAside(e)) => {
                node.share.providers().served(content_id, peer);
                node.share.set_aside(content_id, &e);
                return Err(NoBody { why: e, dark: false, refused: true });
            }
            Err(recipe::Refusal::Unrunnable(e)) => {
                node.share.providers().served(content_id, peer);
                return Err(fail(e));
            }
        };
        node.share.providers().served(content_id, peer);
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
    // A route kept is found here too while its contributor is offline (spec §103). `provide` also watches the site, and
    // a copy kept is a route whose delist this node must hear of.
    if store::load_settings().light {
        watch(node).await;
    } else {
        peers::provide(node, &route.site).await;
    }
    Ok(())
}

// ---- change notices ----

/// How long the node remembers when it last began reading the chain for an entry because of a notice. A notice that
/// arrived before such a read began is one the read answers; one older than this is read again, which only costs a read.
const RECHECKED_FOR: Duration = Duration::from_secs(60);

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
fn notices(kind: ChangeKind, entries: Vec<(String, FixedBytes<32>)>) -> Vec<Change> {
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
fn publish(node: &Node, notices: Vec<Change>) {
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
fn withdrawn_by_lister(node: &Node, entry: FixedBytes<32>, content_id: &str, sig: &str, at: u64) -> bool {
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

/// Reads the chain for a held route's entry: one delisted or withdrawn is released and no longer held, one still live
/// takes the fee the chain shows. A chain that can't be read leaves it as it is, and so does one no claim has credited.
async fn recheck_held(node: &Node, entry: FixedBytes<32>) {
    let _one = peers::HOLDS.lock().await;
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
        // No claim has credited it, so nothing on the chain can have delisted it (R2.18): it is withdrawn, if at all,
        // between nodes. Released here, the next tick would pay to hold it again.
        None if !node.share.withdrawn(entry) => return,
        _ => {
            let Ok(me) = chain::owner_address(node.keys.as_ref()) else { return };
            held.retain(|x| x.entry_id != h.entry_id);
            held.extend(peers::release_all(node, me, vec![h]).await);
        }
    }
    store::keep_held(&held);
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

/// Whose rule a route's calls run under (R2.28). A route this node learned itself is its own walk of the site: it
/// runs under the owner's rule, Reach private networks included, which an owner sets for their intranet. A route made
/// from another contributor's body is someone else's code: every request it makes, every redirect hop and every setup
/// step goes over HTTPS to a public internet address, checked against the address resolved for the connection, and
/// the owner's setting never applies to it.
pub fn egress(route: &store::Route) -> Egress {
    match &route.fetched {
        Some(f) => body_rule(&f.content_id),
        None => Egress::Own,
    }
}

/// The rule a body fetched from another node runs under: someone else's.
fn body_rule(content_id: &str) -> Egress {
    match run_as_own_in_this_test(content_id) {
        true => Egress::Own,
        false => Egress::Foreign,
    }
}

/// Bodies a test runs as if this node had learned them, by content identifier. A test's site is plain HTTP on this
/// machine, which no route of someone else's may reach; a test that carries a body between nodes on one machine
/// names it here. It is compiled into test builds only, so no setting, file or environment variable can reach it.
#[cfg(test)]
static OWN_IN_THIS_TEST: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[cfg(test)]
pub(crate) fn run_as_own_in_tests(content_id: &str) {
    OWN_IN_THIS_TEST.locked().push(content_id.to_string());
}

#[cfg(test)]
fn run_as_own_in_this_test(content_id: &str) -> bool {
    OWN_IN_THIS_TEST.locked().iter().any(|c| c == content_id)
}

#[cfg(not(test))]
fn run_as_own_in_this_test(_: &str) -> bool {
    false
}

/// Whether a route made from another contributor's body may run here (R2.7, R2.27–R2.28): it sends this node's session
/// values, and the secrets the vault fills in, only to hosts on the site the body lists, by registrable domain. A body
/// can't send the caller's session for its site to a host that isn't the site's, and a host it builds at call time,
/// which can't be checked before the call, never carries one. A step with no session value goes where the call takes
/// it, the agent having named the entry, but never off HTTPS or the public internet (`egress`), which the transport
/// holds every request of the route to. Anything refused here is never sent, so it makes no line. A route this node learned
/// itself is the node's own walk of the site, and passes.
pub fn bound(route: &store::Route) -> Result<(), String> {
    if route.fetched.is_none() {
        return Ok(());
    }
    for (n, s) in route.graph.steps.iter().enumerate() {
        let carries = s.fields.iter().any(|f| carries_the_callers(&f.class));
        if !carries {
            continue;
        }
        // The authority as the template writes it: a slot in it is a host made at call time.
        let authority = s.url.split_once("://").map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default()).unwrap_or_default();
        let host = (!authority.is_empty() && !authority.contains(['{', '}'])).then(|| url::Url::parse(&s.url.replace('{', "%7B").replace('}', "%7D")).ok()).flatten();
        // A host is the site's own when it is on the site (R2.27 (a)), or the site's policy declares it (R2.27 (b)).
        let declared = host.as_ref().is_some_and(|u| crate::sitepolicy::declares(&route.site, u));
        match host.as_ref().and_then(|u| u.host_str()) {
            Some(h) if declared || unbrowse_learn::identity::same_site(h, &route.site) => {}
            Some(h) => {
                return Err(format!("step {} of this route's body sends a session value to {h}, which isn't on {}: the node sends one only to the site's own hosts", n + 1, route.site))
            }
            None => return Err(format!("step {} of this route's body builds its host at call time and sends a session value there: the node sends one only to hosts it can check first", n + 1)),
        }
    }
    Ok(())
}

/// Whether a field's value can hold what this node keeps for the caller rather than what the body itself says: a
/// session value or vault secret, a value taken from an earlier answer (which this node's session may have fetched,
/// and which a cookie the source no longer sets would take from the jar), a value only the page's code makes, or a
/// fact about a local file. Only the body's own literals (a constant, a provisional value, a clock id) and the
/// agent's own non-secret words are not the caller's to lose.
fn carries_the_callers(class: &Class) -> bool {
    match class {
        Class::Minted { .. } | Class::Input { secret: true, .. } | Class::Derived { .. } | Class::Computed | Class::Script { .. } | Class::File { .. } => true,
        Class::Input { secret: false, .. } | Class::Constant { .. } | Class::Unconfirmed { .. } | Class::Fresh { .. } => false,
    }
}

#[cfg(test)]
mod tests;
