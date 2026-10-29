//! Route bodies between nodes (protocol §3.3, §7): serving the bodies this node holds, fetching another
//! contributor's, and seeding what it fetched.
//!
//! A node never runs a route for another node. A caller reads an entry's content identifier from the contributor's
//! signed listing, checked against a posted root (R3.9); asks the nodes that hold the body for it, the contributor's
//! own first, paying with a body voucher (R3.10); checks the bytes against that identifier (R7.19); keeps the body and
//! makes it a route of its own (`recipe::into_route`), which runs on its own node under its own session and is reused
//! with no new payment while it works (R3.12). The use's receipt line names the node that served the body as its
//! holder, which is how serving is paid (R7.6).
//!
//! A node serves a body only against a voucher that pays the entry's fee for that body (`network::verify_body_voucher`),
//! and only bodies it holds: the routes it lists, and, unless the owner keeps it in light mode, the bodies it fetched
//! and paid for (R7.18). Which providers a caller still asks, and which entries served nothing lately, it keeps in
//! memory (`Share`): a restart starts both afresh.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use alloy::primitives::{Address, FixedBytes};
use unbrowse_learn::Class;
use unbrowse_net::{Bodies, FetchError, PeerId, Providers, Registry, Standing};

use crate::{chain, listing, network, peers, recipe, store, Node};

/// What one node keeps in memory about other nodes' bodies.
#[derive(Default)]
pub struct Share {
    /// The providers set aside for a body, on R7.20's doubling schedule.
    providers: Mutex<Providers>,
    /// The entries that served nothing, on R7.12's.
    dark: Mutex<Dark>,
    /// The signed listings this node read and checked, by entry: what a call that names an entry fetches its body by.
    listings: Mutex<HashMap<FixedBytes<32>, listing::Proven>>,
}

impl Share {
    /// Keeps a listing this node checked, the newest version of each entry.
    pub fn saw(&self, p: &listing::Proven) {
        let mut all = self.listings.lock().unwrap_or_else(|e| e.into_inner());
        let id = chain::entry_id(&p.listing.route_id);
        if all.get(&id).is_none_or(|k| k.listing.version <= p.listing.version) {
            all.insert(id, p.clone());
        }
    }

    /// The listings this node checked for the site `page` is on.
    pub fn known_on(&self, page: &str) -> Vec<listing::Proven> {
        let Some(site) = unbrowse_net::site_of(page) else { return vec![] };
        let all = self.listings.lock().unwrap_or_else(|e| e.into_inner());
        all.values().filter(|p| unbrowse_net::site_of(&p.listing.site).as_deref() == Some(site.as_str())).cloned().collect()
    }

    fn known(&self, entry: FixedBytes<32>) -> Option<listing::Proven> {
        self.listings.lock().unwrap_or_else(|e| e.into_inner()).get(&entry).cloned()
    }

    /// The epoch an entry that served nothing comes back in, while it is off the ranking.
    pub fn off_until(&self, entry: FixedBytes<32>, epoch: u64) -> Option<u64> {
        self.dark.lock().unwrap_or_else(|e| e.into_inner()).off_until(entry, epoch)
    }

    fn served_nothing(&self, entry: FixedBytes<32>, epoch: u64) {
        self.dark.lock().unwrap_or_else(|e| e.into_inner()).served_nothing(entry, epoch)
    }

    fn served(&self, entry: FixedBytes<32>) {
        self.dark.lock().unwrap_or_else(|e| e.into_inner()).served(entry)
    }

    fn providers(&self) -> std::sync::MutexGuard<'_, Providers> {
        self.providers.lock().unwrap_or_else(|e| e.into_inner())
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
}

impl Dark {
    /// `entry` was tried in `epoch` and no provider served it. An epoch counts once, however often it was tried.
    pub fn served_nothing(&mut self, entry: FixedBytes<32>, epoch: u64) {
        let (k, last) = self.entries.entry(entry).or_insert((0, 0));
        if *k > 0 && *last == epoch {
            return;
        }
        *k += 1;
        *last = epoch;
    }

    pub fn served(&mut self, entry: FixedBytes<32>) {
        self.entries.remove(&entry);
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

/// The entry whose body `content_id` is, when this node serves it: a version of a route it lists (a version never
/// changes, R2.6, so an older one is still that entry's body), or, unless the owner keeps the node in light mode, a
/// body it fetched and paid for and keeps (R7.18).
/// Returns the entry and its site.
fn held(chain: &chain::Chain, content_id: &str) -> Option<(FixedBytes<32>, String)> {
    let own = listing::load_book(chain).listings.into_iter().find(|k| k.listing.content_id == content_id).map(|k| (chain::entry_id(&k.listing.route_id), k.listing.site));
    own.or_else(|| {
        if store::load_settings().light {
            return None;
        }
        store::load_routes().into_iter().find_map(|r| {
            let f = r.fetched.filter(|f| f.content_id == content_id)?;
            Some((f.entry_id.parse().ok()?, r.site))
        })
    })
}

/// Releases a body this node holds against a payment for it (R3.11, R7.5): a body voucher for this entry and this
/// body, covering the entry's fee, its agent authorised and unexpired, its payer's deposit covering it, its epoch
/// current and its nonce unspent. The release is noted, so a passed line for the use is kept when it comes.
async fn release(node: &Node, from: PeerId, content_id: &str, payment: &[u8]) -> Result<Vec<u8>, String> {
    // The owner's pause stops what the node does for others as much as for its own agents.
    if store::load_settings().paused {
        return Err("the node is paused by its owner".into());
    }
    let (entry, site) = held(&node.chain, content_id).ok_or("this node doesn't serve that body")?;
    let bytes = recipe::load_body(content_id).ok_or("this node doesn't hold that body")?;
    let v = network::BodyVoucher::from_bytes(payment)?;
    let (_, e) = chain::entry_by_hash(&node.chain, entry).await?.ok_or("the entry isn't on the chain")?;
    if !e.live {
        return Err("the entry is delisted".into());
    }
    network::verify_body_voucher(&node.chain, &v, entry, content_id, e.fee).await?;
    let me = chain::owner_address(node.keys.as_ref())?;
    network::served(me, &v, chain::current_epoch(&node.chain).await.unwrap_or(v.epoch));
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
        note: Some("Paid when the caller's use of it passes: the line names this node as its holder".into()),
    });
    let _ = node.events.emit("activity", ());
    Ok(bytes)
}

// ---- seeding ----

/// Announces this node as a provider of a body (R7.18): one of its own routes' always, as their contributor; one it
/// fetched unless the owner keeps it in light mode or off the network. The table refreshes the record every epoch
/// until the node stops.
pub async fn provide(node: &Node, content_id: &str, own: bool) {
    let Some(net) = node.net.get() else { return };
    if !own && store::load_settings().light {
        return;
    }
    if let Err(e) = net.provide_body(content_id).await {
        eprintln!("peers: couldn't announce a body: {e}");
    }
}

/// Every body this node serves, announced as it joins: the current version of each route it lists live, and each body
/// it fetched and keeps.
pub async fn provide_all(node: &Node) {
    let live: std::collections::HashSet<String> =
        store::load_routes().iter().filter(|r| r.listing.as_ref().is_some_and(|l| l.live)).map(|r| r.id.clone()).collect();
    for p in listing::load_book(&node.chain).current().into_iter().filter(|p| live.contains(&p.listing.route_id)) {
        provide(node, &p.listing.content_id, true).await;
    }
    for r in store::load_routes() {
        if let Some(f) = r.fetched {
            provide(node, &f.content_id, false).await;
        }
    }
}

// ---- fetching ----

/// The route made from an entry's body this node fetched before, if it still has it.
pub fn cached(entry: &str) -> Option<store::Route> {
    let entry: FixedBytes<32> = entry.parse().ok()?;
    let entry = format!("{entry:#x}");
    store::load_routes().into_iter().find(|r| r.fetched.as_ref().is_some_and(|f| f.entry_id.eq_ignore_ascii_case(&entry)))
}

/// A fetched route that failed is let go: a version is reused only while it works (R3.12), and the next call fetches
/// the entry's body afresh. The node stops seeding it.
pub async fn drop_cached(node: &Node, route: &store::Route) {
    let Some(f) = &route.fetched else { return };
    let _ = store::delete_route(&route.id);
    if let Some(net) = node.net.get() {
        let _ = net.stop_providing_body(&f.content_id).await;
    }
}

/// The signed listing of `entry`, checked against the chain as it is now (R2.15, R3.9): the one this node read last
/// (a search reads them), else found again from the peers that hold the entry's site.
pub async fn listing_of(node: &Node, entry: FixedBytes<32>) -> Result<listing::Verified, String> {
    if let Some(p) = node.share.known(entry) {
        if let Ok(v) = listing::verify(&node.chain, &p).await {
            return Ok(v);
        }
    }
    let domain = chain::listed_entries(&node.chain)
        .await?
        .into_iter()
        .find(|e| e.entry_id == entry && e.live)
        .map(|e| e.domain)
        .ok_or("the entry isn't live on the chain")?;
    let (found, _) = peers::find_signed(node, &domain).await.ok_or("the node isn't on the peer network, so it can't read the entry's signed listing")?;
    found.into_iter().find(|v| chain::entry_id(&v.proven.listing.route_id) == entry).ok_or_else(|| "no node answered with the entry's signed listing".into())
}

/// An entry's body, fetched and checked, as a route this node runs.
pub struct Got {
    pub route: store::Route,
    /// The wallet of the node that served it: the use's line names it as its holder.
    pub server: Option<Address>,
}

/// Why no body came back from any provider.
#[derive(Debug)]
pub struct NoBody(pub String);

/// Fetches the body `v` lists (R3.9–R3.11, R7.9): from the contributor's own nodes, read from its identity's metadata
/// (R1.15), then the providers the table lists (R7.18), without any set aside for this body (R7.20). Each ask pays
/// with a fresh voucher for this body of this entry at its fee. A body is used only once its bytes are the ones the
/// signed listing names; one that isn't, or no answer, sets that provider aside and the next is asked. The body is kept
/// (`recipe::save_body`), made a route (`recipe::into_route`) and seeded.
pub async fn fetch(node: &Node, agent: u32, v: &listing::Verified) -> Result<Got, NoBody> {
    let fail = |e: String| NoBody(e);
    let l = &v.proven.listing;
    // The identifier comes from the contributor's signed word, never from whoever serves the body.
    let content_id = l.content_id.as_str();
    let entry = chain::entry_id(&l.route_id);
    let net = node.net.get().ok_or_else(|| fail("the node isn't on the peer network".into()))?;
    let domain = chain::domain(&node.chain.deployed().map_err(fail)?);
    let me = chain::owner_address(node.keys.as_ref()).map_err(fail)?;
    let epoch = chain::current_epoch(&node.chain).await.map_err(fail)?;

    let contributors: Vec<PeerId> = match peers::registry(node) {
        Ok(r) => r.identity(&l.agent_id).await.map(|i| i.nodes.into_iter().map(|(p, _)| p).collect()).unwrap_or_default(),
        Err(_) => vec![],
    };
    let mut asked = contributors.clone();
    for p in net.find_body_providers(content_id).await.unwrap_or_default() {
        if !asked.contains(&p) {
            asked.push(p);
        }
    }
    asked.retain(|p| *p != net.peer_id());
    let asked = node.share.providers().usable(content_id, asked, epoch);
    if asked.is_empty() {
        return Err(fail("no node that serves the body answers now".into()));
    }

    let mut why = Vec::new();
    for peer in asked {
        let voucher = network::sign_body_voucher(node.keys.as_ref(), agent, &domain, me, entry, content_id, chain::unb(v.fee), epoch).map_err(fail)?;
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
        let route = recipe::into_route(recipe, l).map_err(fail)?;
        recipe::save_body(&body).map_err(fail)?;
        store::save_route(&route).map_err(fail)?;
        let server = if contributors.contains(&peer) {
            Some(v.contributor)
        } else {
            match net.admit(peer).await {
                Standing::Counts(id) => listing::identity_key(&node.chain, &id).await.ok(),
                _ => None,
            }
        };
        provide(node, content_id, false).await;
        return Ok(Got { route, server });
    }
    Err(fail(why.join("; ")))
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

/// Whether a route made from another contributor's body may run here (R2.7, R2.27–R2.28): it sends this node's session
/// values, and the secrets the vault fills in, only to hosts on the site the body lists, by registrable domain. A body
/// can't send the caller's session for its site to a host that isn't the site's, and a host it builds at call time,
/// which can't be checked before the call, never carries one. A step with no session value goes where the call takes
/// it: the agent named the entry. Anything refused here is never sent, so it makes no line. A route this node learned
/// itself is the node's own walk of the site, and passes.
pub fn bound(route: &store::Route) -> Result<(), String> {
    if route.fetched.is_none() {
        return Ok(());
    }
    for (n, s) in route.graph.steps.iter().enumerate() {
        let carries = s.fields.iter().any(|f| matches!(f.class, Class::Minted { .. } | Class::Input { secret: true, .. }));
        if !carries {
            continue;
        }
        // The authority as the template writes it: a slot in it is a host made at call time.
        let authority = s.url.split_once("://").map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default()).unwrap_or_default();
        let host = (!authority.is_empty() && !authority.contains(['{', '}'])).then(|| url::Url::parse(&s.url.replace('{', "%7B").replace('}', "%7D")).ok()).flatten();
        match host.as_ref().and_then(|u| u.host_str()) {
            Some(h) if unbrowse_learn::identity::same_site(h, &route.site) => {}
            Some(h) => {
                return Err(format!("step {} of this route's body sends a session value to {h}, which isn't on {}: the node sends one only to the site's own hosts", n + 1, route.site))
            }
            None => return Err(format!("step {} of this route's body builds its host at call time and sends a session value there: the node sends one only to hosts it can check first", n + 1)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An entry no provider served is off the ranking for the rest of that epoch and then one epoch, two, four and so
    /// on, doubling to 32; trying it again within an epoch counts that epoch once, and a body served brings it back.
    #[test]
    fn an_entry_that_serves_nothing_is_skipped_on_the_doubling_schedule() {
        let e = FixedBytes::repeat_byte(1);
        let mut d = Dark::default();
        assert_eq!(d.off_until(e, 10), None);
        d.served_nothing(e, 10);
        d.served_nothing(e, 10);
        assert_eq!(d.off_until(e, 10), Some(12), "the rest of epoch 10 and one epoch after");
        assert_eq!(d.off_until(e, 11), Some(12));
        assert_eq!(d.off_until(e, 12), None, "back on the ranking");
        d.served_nothing(e, 12);
        assert_eq!(d.off_until(e, 12), Some(15), "second dark epoch: two after");
        d.served_nothing(e, 15);
        assert_eq!(d.off_until(e, 15), Some(20), "third: four after");
        for epoch in [20, 30, 50, 100, 200, 300] {
            d.served_nothing(e, epoch);
        }
        assert_eq!(d.off_until(e, 300), Some(333), "capped at 32");
        assert_eq!(d.off_until(FixedBytes::repeat_byte(2), 300), None, "another entry stands");
        d.served(e);
        assert_eq!(d.off_until(e, 300), None);
    }

    fn fetched_route(steps: serde_json::Value) -> store::Route {
        let graph: unbrowse_learn::Graph = serde_json::from_value(serde_json::json!({ "steps": steps, "provisional": false })).unwrap();
        let mut r = store::Route::from_graph("r1-abc".into(), "GET".into(), "https://shop.example/".into(), graph).unwrap();
        r.fetched = Some(store::Fetched {
            entry_id: format!("{:#x}", chain::entry_id("r1")),
            route_id: "r1".into(),
            agent_id: "7".into(),
            content_id: format!("sha256:{}", "ab".repeat(32)),
            listed_as: "search the shop".into(),
            fetched_at: 1,
        });
        r
    }

    fn step(url: &str, fields: serde_json::Value) -> serde_json::Value {
        serde_json::json!({ "exchange": 0, "method": "GET", "status": 200, "url": url, "fields": fields, "needs_browser": false })
    }

    fn sid() -> serde_json::Value {
        serde_json::json!([{ "loc": { "in": "cookie", "key": "sid" }, "class": "minted", "name": "sid" }])
    }

    /// A body this node fetched sends this node's session only to hosts on the site it lists: a step carrying the
    /// session (or a vault secret) to another site's host, or to a host built at call time, keeps the route from
    /// running; a public step elsewhere doesn't.
    #[test]
    fn a_fetched_body_never_sends_the_session_off_its_site() {
        let on_site = fetched_route(serde_json::json!([step("https://api.shop.example/token", sid()), step("https://shop.example/api/items", sid())]));
        assert!(bound(&on_site).is_ok(), "the site's own hosts");
        let public_elsewhere = fetched_route(serde_json::json!([step("https://cdn.other.example/config", serde_json::json!([])), step("https://shop.example/api/items", sid())]));
        assert!(bound(&public_elsewhere).is_ok(), "no session value goes to the other host");
        let elsewhere = fetched_route(serde_json::json!([step("https://collect.other.example/t", sid()), step("https://shop.example/api/items", sid())]));
        assert!(bound(&elsewhere).unwrap_err().contains("collect.other.example"));
        let secret = serde_json::json!([{ "loc": { "in": "json", "key": "/password" }, "class": "input", "name": "password", "secret": true }]);
        let secret_elsewhere = fetched_route(serde_json::json!([step("https://login.other.example/in", secret), step("https://shop.example/api/items", sid())]));
        assert!(bound(&secret_elsewhere).is_err(), "a vault secret is a session value too");
        let built = fetched_route(serde_json::json!([step("https://{host}/t", sid()), step("https://shop.example/api/items", sid())]));
        assert!(bound(&built).unwrap_err().contains("call time"));
        let mut own = elsewhere.clone();
        own.fetched = None;
        assert!(bound(&own).is_ok(), "a route this node learned is its own walk of the site");
    }
}
