//! Sharing the routes the node learns, by itself, with the owner able to say no (`share_routes`, a route's own
//! `share`). Listing writes nothing to the chain (R2.15): a listing is signed and spread, under a root this node posts
//! or the reserve's poster posts for it (R2.20). In the default mode (`used`) a route is listed once the
//! node's agents have shown they keep using it, the most used first, and in every mode the node lists a few routes a
//! pass and a bounded number a day.
//!
//! A route is listed only when all of these hold:
//! - it has run successfully through this node: a recording that never worked is never published;
//! - in `used` mode it has earned it ([`earned`]): passed on [`DAYS_EARNED`] different days, or [`RUNS_EARNED`] times;
//! - nothing the owner said keeps it off: the mode isn't `off`, its own `share` isn't `false`, no host it reaches is
//!   excluded, and it isn't one they delisted before (a delisted route comes back only when they share it again);
//! - the owner has signed in (R1.35), and the route was learned after: a route learned before the sign-in stays on
//!   the node for good (R2.8, `Route::local`);
//! - the owner has been shown which routes the node will share, before its first listing (`share_status`, R2.8);
//! - it can be shared at all: not another contributor's body, and its body carries nothing of the session (a route
//!   learned from the owner's own browsing is shared as its recipe, with placeholders, spec §72.1) (`recipe::of_route` refuses one that would, and that refusal stands);
//! - the node can list: its key is unlocked, it is on the peer network, Settlement is deployed on its chain, and its
//!   key can pay a root's gas, unless it sends its leaves to the reserve's poster, when it needs none (spec §76 item
//!   2). When it can't pay, it says so once and waits; the funds arriving resume it.
//!
//! Turning sharing off delists nothing: what is listed stays until the owner delists it (`delist_route`, one route;
//! `delist_all`, every one).

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::store::{self, Route, Settings, ShareMode};
use crate::{chain, recipe};
use crate::node::Node;
use crate::sync::Locked;

/// In `used` mode, a route that passed on this many different days has earned a listing.
pub const DAYS_EARNED: u32 = 3;
/// Or one that passed this many times, whatever the days.
pub const RUNS_EARNED: u64 = 5;
/// Routes listed at most in one pass of the background loop (once a minute): a first run with many routes waiting
/// spreads its writes out.
pub const PER_TICK: usize = 2;
/// How long a route whose listing failed (not for gas) waits before it is tried again.
const RETRY_AFTER: u64 = 3_600;

/// Why a route isn't listed (yet), as the owner is shown it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "why", rename_all = "snake_case")]
pub enum Waiting {
    /// Listed and live.
    Listed,
    /// Signed and kept, under no posted root yet, so nobody can check it and it isn't spread (R2.19). `poster` is whether
    /// a reserve's poster will post that root; with none, the node's own next pass does, and needs gas to.
    Unspread { poster: bool },
    /// It stays on this node: learned before the owner signed in, or no one has signed in yet (R2.8).
    Local { signed_in: bool },
    /// It will be listed once the owner has seen which routes the node shares (`share_status`).
    Preview,
    /// Sharing is off.
    Off,
    /// The owner keeps this route off the network, or delisted it before.
    OptedOut,
    /// It reaches a site the owner excluded.
    Excluded { host: String },
    /// It can't be shared: what `recipe` or the record says.
    NotShareable { reason: String },
    /// It hasn't run successfully through this node yet.
    NotRunYet,
    /// In `used` mode, it hasn't been used enough yet.
    BelowThreshold { days: u32, runs: u64, days_needed: u32, runs_needed: u64 },
    /// It will be listed: in this many passes, at most, if nothing else stops it.
    Queued,
    /// Today's listings are spent; it waits for tomorrow.
    CapReached { per_day: u32 },
    /// The node can't list now; why.
    Blocked { reason: Blocked },
    /// The last try failed; it is tried again later.
    Failed { error: String },
}

/// What keeps the node from listing anything right now.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Blocked {
    Locked,
    NetworkOff,
    NoSettlement { error: String },
    NoGas { have: f64, need: f64, message: String },
}

/// Whether a route has been used enough to earn a listing in `used` mode.
pub fn earned(route: &Route) -> bool {
    route.stats.pass_days >= DAYS_EARNED || route.stats.passed >= RUNS_EARNED
}

/// How much a route is used, to list the most used first: runs that passed, then days, then the latest.
fn usage(r: &Route) -> (u64, u32, u64) {
    (r.stats.passed, r.stats.pass_days, r.stats.last_at.unwrap_or(0))
}

/// How long after the node told the owner which routes it will share (in its activity log and output) the first
/// listing goes ahead when the owner hasn't looked: a node run from a shell alone is never stuck waiting.
pub const PREVIEW_GRACE_SECS: u64 = 86_400;

/// Whether the owner has been shown what the node shares: they looked (`share_status`), or were told a day ago.
pub fn preview_done(s: &Settings, now: u64) -> bool {
    s.share_previewed || s.share_preview_told.is_some_and(|t| now >= t + PREVIEW_GRACE_SECS)
}

/// What the owner is told once, when it signs in (R1.35, docs/STAKE-ROUTES.md rules 1 and 11): listing needs nothing
/// up front, and a route earns for the stake on it, not for its lister.
pub const EARN_NOTE: &str = "Listing needs nothing up front. A route's fees go to the stake on it, not to whoever listed it, so you earn from a route by staking on it; payouts are in USDC, in full.";

/// The routes as this deployment lists them. A listing is signed under one deployment, and its book is that
/// deployment's (`listing::load_book`): a route listed under contracts the network has since deployed again isn't
/// listed under these, so it reads as not listed and lists afresh. Without this, every route a node listed before a
/// redeploy read as listed and shared, and none was ever listed under the new contracts, so no other node found them.
/// A route the owner delisted stays delisted.
pub fn listed_here(mut routes: Vec<Route>, book: &crate::listing::Book) -> Vec<Route> {
    for r in &mut routes {
        let elsewhere = r.listing.as_ref().is_some_and(|l| l.live && l.entry_id.parse::<alloy::primitives::FixedBytes<32>>().map_or(true, |e| !book.holds(e)));
        if elsewhere {
            r.listing = None;
        }
    }
    routes
}

/// Where each route stands, and the routes that may be listed, most used first. `since` is when the owner signed in,
/// `None` before they have. Nothing here reads the chain: what the owner said, what the route is, and how it has been
/// used.
pub fn plan(routes: &[Route], s: &Settings, since: Option<u64>) -> (Vec<String>, HashMap<String, Waiting>) {
    let mut standing = HashMap::new();
    let mut ready: Vec<&Route> = Vec::new();
    for r in routes {
        let w = match (&r.listing, r.share) {
            (Some(l), _) if l.live => Some(Waiting::Listed),
            _ if r.local_since(since) => Some(Waiting::Local { signed_in: since.is_some() }),
            _ if r.fetched.is_some() => Some(Waiting::NotShareable { reason: "its body is another contributor's listing".into() }),
            (_, Some(false)) => Some(Waiting::OptedOut),
            // Delisted before and never shared again since: the owner's delist stands.
            (Some(_), None) => Some(Waiting::OptedOut),
            _ if s.share_routes == ShareMode::Off && r.share != Some(true) => Some(Waiting::Off),
            _ => None,
        };
        let w = w.or_else(|| store::excluded_host(r, &s.excluded).map(|host| Waiting::Excluded { host }));
        let w = w.or_else(|| recipe::of_route(r).err().map(|reason| Waiting::NotShareable { reason }));
        let w = w.or_else(|| (r.stats.passed == 0).then_some(Waiting::NotRunYet));
        // A route the owner shared by hand needn't earn it; in `all` mode none must.
        let must_earn = s.share_routes == ShareMode::Used && r.share != Some(true);
        let w = w.or_else(|| {
            (must_earn && !earned(r)).then_some(Waiting::BelowThreshold {
                days: r.stats.pass_days,
                runs: r.stats.passed,
                days_needed: DAYS_EARNED,
                runs_needed: RUNS_EARNED,
            })
        });
        let w = w.or_else(|| (!preview_done(s, store::now())).then_some(Waiting::Preview));
        match w {
            Some(w) => {
                standing.insert(r.id.clone(), w);
            }
            None => {
                ready.push(r);
                standing.insert(r.id.clone(), Waiting::Queued);
            }
        }
    }
    ready.sort_by(|a, b| usage(b).cmp(&usage(a)).then_with(|| a.id.cmp(&b.id)));
    (ready.into_iter().map(|r| r.id.clone()).collect(), standing)
}

/// Today's count once a listing counted before its write failed with `error`. A failure that may have landed stays
/// counted, so the cap holds however a write ended. One the node stopped itself for gas sent nothing, and it is tried
/// again every pass until the funds come: counted, those tries would spend the day's listings on nothing.
fn counted_after_failure(listed: u32, error: &str) -> u32 {
    if chain::stopped_for_gas(error) {
        listed.saturating_sub(1)
    } else {
        listed
    }
}

/// How many routes the node listed by itself today, kept across restarts so a restart never resets the day's cap.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Today {
    pub day: u64,
    pub listed: u32,
}

impl Today {
    fn on(mut self, day: u64) -> Self {
        if self.day != day {
            self = Today { day, listed: 0 };
        }
        self
    }
}

fn today_path() -> std::path::PathBuf {
    store::home().join("autolist.json")
}

/// Today's count, strictly: a count that is there and can't be read is an error, never a fresh day, which would list
/// the day's cap again.
fn today() -> Result<Today, String> {
    Ok(store::read_json_strict::<Today>(&today_path(), &unbrowse_files::AUTOLIST)?.on(store::now() / 86_400))
}

/// Which of the ready routes this pass lists: at most [`PER_TICK`], and no more than today leaves under the cap.
pub fn this_pass(ready: &[String], per_day: u32, listed_today: u32) -> Vec<String> {
    let left = per_day.saturating_sub(listed_today) as usize;
    ready.iter().take(left.min(PER_TICK)).cloned().collect()
}

/// What the loop knows between passes: why it last stopped, whether it said so, and the routes whose listing failed.
#[derive(Default)]
struct State {
    blocked: Option<Blocked>,
    said: bool,
    failed: std::collections::BTreeMap<String, (u64, String)>,
}

static STATE: Mutex<State> = Mutex::new(State { blocked: None, said: false, failed: std::collections::BTreeMap::new() });

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.locked()
}

/// What keeps the node from listing now, if anything: asked before any write, so a node that can't pay sends nothing.
async fn blocked(node: &Node) -> Option<Blocked> {
    if !node.unlocked() {
        return Some(Blocked::Locked);
    }
    if !crate::terms::network_on() {
        return Some(Blocked::NetworkOff);
    }
    if let Err(error) = node.chain.deployed() {
        return Some(Blocked::NoSettlement { error });
    }
    // A node that sends its leaves to the reserve's poster lists with no gas at all.
    if crate::reserve::endpoint().is_some() {
        return None;
    }
    match chain::gas_short(node.key().ok()?).await {
        Ok(Some(g)) => Some(Blocked::NoGas { have: g.have, need: g.need, message: g.why }),
        // A chain that didn't answer: this pass lists nothing, the next asks again.
        Err(error) => Some(Blocked::NoSettlement { error }),
        Ok(None) => None,
    }
}

/// One pass of the background loop: lists the routes this pass may, most used first. What it listed.
pub async fn tick(node: &std::sync::Arc<Node>) -> Vec<String> {
    let s = store::load_settings();
    let routes = listed_here(store::load_routes(), &crate::listing::load_book(&node.chain));
    let (ready, standing) = plan(&routes, &s, signed_in_since());
    tell_preview(&s, &standing);
    let now = store::now();
    let ready: Vec<String> = {
        let st = state();
        ready.into_iter().filter(|id| st.failed.get(id).is_none_or(|(at, _)| now >= at + RETRY_AFTER)).collect()
    };
    if ready.is_empty() {
        return Vec::new();
    }
    let why = blocked(node).await;
    {
        let mut st = state();
        if why != st.blocked {
            st.said = false;
        }
        st.blocked = why.clone();
        if let Some(b) = &why {
            if !st.said {
                st.said = true;
                drop(st);
                eprintln!("sharing: {} route{} waiting to be listed: {}", ready.len(), if ready.len() == 1 { "" } else { "s" }, said(b));
                node.events.emit("activity", ());
            }
            return Vec::new();
        }
    }
    let mut day = match today() {
        Ok(day) => day,
        Err(e) => {
            store::tell_once(&today_path(), &format!("sharing: nothing is listed by itself until today's count reads: {e}"));
            return Vec::new();
        }
    };
    let mut listed = Vec::new();
    for id in this_pass(&ready, s.list_per_day(), day.listed) {
        // Counted before the write: a listing that lands but answers an error still counts against the day. A count
        // that can't be kept stops the pass: the next one would read the day as not spent and list again.
        day.listed += 1;
        if let Err(e) = store::write_json(&today_path(), &unbrowse_files::AUTOLIST, &day) {
            store::tell_once(&today_path(), &format!("sharing: nothing more is listed by itself until today's count can be kept: {e}"));
            break;
        }
        match crate::commands::list_route(node, id.clone()).await {
            Ok(_) => {
                state().failed.remove(&id);
                listed.push(id);
            }
            Err(e) => {
                let gas = chain::stopped_for_gas(&e);
                eprintln!("sharing: listing {id}: {e}");
                let listed_after = counted_after_failure(day.listed, &e);
                state().failed.insert(id, (if gas { 0 } else { now }, e));
                if listed_after != day.listed {
                    day.listed = listed_after;
                    if let Err(e) = store::write_json(&today_path(), &unbrowse_files::AUTOLIST, &day) {
                        store::tell_once(&today_path(), &format!("sharing: today's count wasn't corrected: {e}"));
                    }
                }
                // Out of gas part way: the rest wait for the funds, the most used still first.
                if gas {
                    break;
                }
            }
        }
    }
    if !listed.is_empty() {
        node.events.emit("activity", ());
    }
    listed
}

fn said(b: &Blocked) -> String {
    match b {
        Blocked::Locked => "the node's key isn't unlocked yet".into(),
        Blocked::NetworkOff if crate::terms::standing(&store::load_settings()) == crate::terms::Standing::TermsDue => crate::terms::due(),
        Blocked::NetworkOff => "the node is off the peer network (`unbrowse-node network on` joins)".into(),
        Blocked::NoSettlement { error } => format!("Settlement can't be used: {error}"),
        Blocked::NoGas { message, .. } => format!("{message}; a node that only earns needs a few cents of USDC once, for its identity"),
    }
}

/// Wakes the loop's waits when something they wait on may have changed (the start funds arrived).
pub fn retry_now() {
    let mut st = state();
    st.blocked = None;
    st.said = false;
    st.failed.retain(|_, (at, _)| *at != 0);
}

/// What the owner is shown: the mode, today's count against the cap, what stops listing now, and each route's
/// standing.
#[derive(Serialize)]
pub struct View {
    pub mode: ShareMode,
    pub per_day: u32,
    pub listed_today: u32,
    pub blocked: Option<Blocked>,
    pub routes: Vec<RouteView>,
}

#[derive(Serialize)]
pub struct RouteView {
    pub id: String,
    pub site: String,
    pub what: String,
    pub share: Option<bool>,
    pub passed: u64,
    pub days: u32,
    #[serde(flatten)]
    pub standing: Waiting,
}

/// When this node went on the network, if it has (`link::on_network_since`): off it now, a route it learned while on
/// still reads as one it could share, and `blocked` keeps it from listing.
fn signed_in_since() -> Option<u64> {
    crate::link::joined_since()
}

/// Tells the owner once, in the activity log and the node's output, which routes it will share, when some are waiting
/// on the preview and the owner hasn't looked: listing goes ahead `PREVIEW_GRACE_SECS` later unless they keep them
/// private (R2.8, R2.14a).
fn tell_preview(s: &Settings, standing: &HashMap<String, Waiting>) {
    if s.share_previewed || s.share_preview_told.is_some() {
        return;
    }
    let mut waiting: Vec<&String> = standing.iter().filter(|(_, w)| **w == Waiting::Preview).map(|(id, _)| id).collect();
    if waiting.is_empty() {
        return;
    }
    waiting.sort();
    let list = waiting.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ");
    let note = format!("These routes will be shared in a day: {list}. `unbrowse-node share route <id> off`, or My routes in the window, keeps one private; `unbrowse-node share` shows them all.");
    eprintln!("sharing: {note}");
    store::log_activity(&store::Activity {
        at: store::now(),
        who: "Node".into(),
        site: String::new(),
        what: "Routes it will share".into(),
        kind: "share".into(),
        result: "waiting".into(),
        ms: None,
        unb: None,
        tx: None,
        note: Some(note),
    });
    let _held = store::settings_held();
    let mut s = store::load_settings();
    s.share_preview_told = Some(store::now());
    let _ = store::save_settings(&s);
}

/// The owner has looked at which routes the node will share and said go (`share_approve`): the first listing needn't
/// wait out the day it told them (R2.8). Only a press of theirs comes here, never a window reading `share_status`.
pub fn previewed() {
    let _held = store::settings_held();
    let mut s = store::load_settings();
    if !s.share_previewed {
        s.share_previewed = true;
        let _ = store::save_settings(&s);
        retry_now();
    }
}

pub fn view() -> View {
    view_of(store::load_routes())
}

/// `view` as the running node sees it: routes listed under another deployment read as not listed (`listed_here`).
pub fn view_on(chain: &chain::Chain) -> View {
    let book = crate::listing::load_book(chain);
    let mut v = view_of(listed_here(store::load_routes(), &book));
    unspread(&mut v, &book, crate::reserve::endpoint().is_some());
    v
}

/// A route marked listed whose latest listing has no posted root reads as what it is: nobody else can see it yet.
fn unspread(v: &mut View, book: &crate::listing::Book, poster: bool) {
    for r in v.routes.iter_mut().filter(|r| r.standing == Waiting::Listed) {
        if book.latest(&r.id).is_some_and(|k| k.root.is_none()) {
            r.standing = Waiting::Unspread { poster };
        }
    }
}

fn view_of(routes: Vec<Route>) -> View {
    let s = store::load_settings();
    let (ready, mut standing) = plan(&routes, &s, signed_in_since());
    let st = state();
    // What the window shows; the pass that lists refuses an unreadable count (`today`).
    let day = today().unwrap_or_default();
    let per_day = s.list_per_day();
    // Those today's cap leaves for later, and those a stop holds back, are said so.
    let room = per_day.saturating_sub(day.listed) as usize;
    for (i, id) in ready.iter().enumerate() {
        let w = if let Some((_, e)) = st.failed.get(id) {
            Waiting::Failed { error: e.clone() }
        } else if let Some(b) = &st.blocked {
            Waiting::Blocked { reason: b.clone() }
        } else if i >= room {
            Waiting::CapReached { per_day }
        } else {
            Waiting::Queued
        };
        standing.insert(id.clone(), w);
    }
    let routes = routes
        .into_iter()
        .map(|r| RouteView {
            standing: standing.remove(&r.id).unwrap_or(Waiting::NotRunYet),
            id: r.id,
            site: r.site,
            what: r.what,
            share: r.share,
            passed: r.stats.passed,
            days: r.stats.pass_days,
        })
        .collect();
    View { mode: s.share_routes, per_day, listed_today: day.listed, blocked: st.blocked.clone(), routes }
}

/// The owner's say on one route (R2.14a): on shares it (even one they delisted before, and in `used` mode before it
/// has earned it), off keeps it off the network from now on. Turning sharing off delists nothing: a listing already
/// made stays listed until the owner signs its withdrawal (`delist_route`, R2.16).
pub fn share_route(node: &std::sync::Arc<Node>, id: String, on: bool) -> Result<Route, String> {
    let route = store::update_route(&id, |r| r.share = Some(on))?.ok_or("no such route")?;
    state().failed.remove(&route.id);
    node.events.emit("activity", ());
    Ok(route)
}

/// Delists every route this node lists, and keeps each off the network until the owner shares it again. What it
/// delisted; a delist that fails is said and the rest go on.
pub async fn delist_all(node: &std::sync::Arc<Node>) -> Result<Vec<String>, String> {
    let mut done = Vec::new();
    let mut failed = None;
    for r in store::load_routes().into_iter().filter(|r| r.listing.as_ref().is_some_and(|l| l.live)) {
        match crate::commands::delist_route(node, r.id.clone()).await {
            Ok(_) => done.push(r.id),
            Err(e) => {
                failed.get_or_insert(format!("delisting {}: {e}", r.id));
            }
        }
    }
    node.events.emit("activity", ());
    match failed {
        Some(e) if done.is_empty() => Err(e),
        Some(e) => Err(format!("delisted {} and stopped: {e}", done.len())),
        None => Ok(done),
    }
}

/// What the owner is told once, the first time the node runs with sharing on.
pub fn notice(mode: ShareMode) -> Option<String> {
    let how = "`unbrowse-node share off` stops it, `unbrowse-node share route <id> off` keeps one route off, and Settings has the same";
    match mode {
        ShareMode::Used => Some(format!(
            "sharing is on: once your agents keep using a route this node learned (passed on {DAYS_EARNED} days or {RUNS_EARNED} times), the node lists it on the network so others can fetch it and you earn its fee. Nothing of your session goes with it; {how}"
        )),
        ShareMode::All => Some(format!("sharing is on for every route: each route this node learns is listed once it has run successfully. Nothing of your session goes with it; {how}")),
        ShareMode::Off => None,
    }
}

/// Says the notice on the node's log the first time it runs with sharing on, and records that it did. The window
/// shows the same once, and marks it seen the same way.
pub fn announce() {
    let _held = store::settings_held();
    let mut s = store::load_settings();
    if s.share_notice_seen {
        return;
    }
    if let Some(n) = notice(s.share_routes) {
        eprintln!("{n}");
        s.share_notice_seen = true;
        let _ = store::save_settings(&s);
    }
}

#[cfg(test)]
mod tests;
