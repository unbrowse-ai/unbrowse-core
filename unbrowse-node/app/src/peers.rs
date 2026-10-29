//! The node in the peer network (spec §53): it joins the Kademlia table under its owner's identity, announces the
//! sites it has listed routes for, and finds other nodes' routes for a site the agent names.
//!
//! On Arc, and on a devnet that forks it, the registry is the ERC-8004 IdentityRegistry (`erc8004`): the identity is
//! the owner's `agentId`, its metadata says where its nodes are, and the hash of the block that registered it is the
//! anchor that fixes each node's position. A devnet that forks nothing has no registry, so there the identity is the
//! owner's wallet address and the folder of node ads stands in.

use std::sync::Arc;

use alloy::primitives::{keccak256, Address, FixedBytes};
use serde::{Deserialize, Serialize};
use unbrowse_net::{Claim, Config, Identity, Keypair, Listing, Listings, Multiaddr, Net, PeerId, Registry};

use crate::erc8004::{self, Erc8004Registry};
use crate::{chain, network, store, Node};

/// Which of the owner's nodes this is. A devnet identity runs one.
const INDEX: u32 = 0;

/// The anchor on a devnet that forks nothing. It has no registration to draw one from, so it is drawn from the address
/// alone: a node there can be placed, but nothing stops an identity from choosing its address.
pub fn anchor(identity: &str) -> [u8; 32] {
    keccak256(format!("unbrowse/devnet-anchor\n{}", identity.to_lowercase())).0
}

/// The registry on a devnet that forks nothing, read from the node ads on this machine.
pub struct DevnetRegistry;

impl Registry for DevnetRegistry {
    async fn identity(&self, id: &str) -> Option<Identity> {
        let ad = network::ad_of(id)?;
        let peer: PeerId = ad.peer_id.parse().ok()?;
        let addrs = ad.addrs.iter().filter_map(|a| a.parse().ok()).collect();
        Some(Identity { id: ad.address.clone(), anchor: anchor(&ad.address), nodes: vec![(peer, addrs)] })
    }

    async fn seeds(&self) -> Vec<(PeerId, Multiaddr)> {
        network::ads()
            .into_iter()
            .filter_map(|ad| Some((ad.peer_id.parse::<PeerId>().ok()?, ad.addrs)))
            .flat_map(|(p, addrs)| addrs.into_iter().filter_map(move |a| Some((p, a.parse().ok()?))))
            .collect()
    }
}

/// The registry the node reads: ERC-8004 where the chain has it, the folder of node ads where it doesn't.
pub enum Registries {
    Erc8004(Erc8004Registry),
    Devnet(DevnetRegistry),
}

impl Registry for Registries {
    async fn identity(&self, id: &str) -> Option<Identity> {
        match self {
            Registries::Erc8004(r) => r.identity(id).await,
            Registries::Devnet(r) => r.identity(id).await,
        }
    }

    async fn seeds(&self) -> Vec<(PeerId, Multiaddr)> {
        match self {
            Registries::Erc8004(r) => r.seeds().await,
            Registries::Devnet(r) => r.seeds().await,
        }
    }
}

/// What this node answers when a seeker asks for a site's listings: its own live entries, and — when the owner has
/// turned on holding (§6 serving role) — the other contributors' routes it holds for that site.
struct ServedListings(Arc<Node>);

/// How long this node's own listings, as read from the chain, answer seekers before the chain is read again.
const OWN_LISTINGS_FOR: std::time::Duration = std::time::Duration::from_secs(60);

/// This node's own live listings, every site's, as last read from the chain. Any connected peer may ask, admitted
/// or not, so asking reads this: the chain is read at most once a while, however many ask, one reading at a time.
static OWN: tokio::sync::Mutex<Option<(std::time::Instant, Vec<Listing>)>> = tokio::sync::Mutex::const_new(None);

impl ServedListings {
    async fn read(&self) -> Option<Vec<Listing>> {
        let me = chain::owner_address(self.0.keys.as_ref()).ok()?;
        let entries = chain::listed_entries(&self.0.chain).await.ok()?;
        Some(
            entries
                .into_iter()
                .filter(|e| e.live && e.contributor == me)
                .filter_map(|e| {
                    Some(Listing {
                        entry_id: format!("{:#x}", e.entry_id),
                        site: unbrowse_net::site_of(&e.domain)?,
                        description: e.description,
                        contributor: format!("{:#x}", e.contributor),
                        fee: e.fee,
                    })
                })
                .collect(),
        )
    }
}

impl Listings for ServedListings {
    async fn site(&self, site: &str) -> Vec<Listing> {
        let mut own = OWN.lock().await;
        if own.as_ref().is_none_or(|(at, _)| at.elapsed() >= OWN_LISTINGS_FOR) {
            if let Some(read) = self.read().await {
                *own = Some((std::time::Instant::now(), read));
            }
        }
        let mut out: Vec<Listing> =
            own.as_ref().map(|(_, ls)| ls.iter().filter(|l| l.site == site).cloned().collect()).unwrap_or_default();
        // When holding is on, also serve the routes this node holds for others (§6 serving role).
        if store::load_settings().hold_routes {
            for h in store::load_held().into_iter().filter(|h| h.site == site) {
                if !out.iter().any(|l| l.entry_id == h.entry_id) {
                    out.push(Listing {
                        entry_id: h.entry_id,
                        site: site.to_string(),
                        description: h.description,
                        contributor: h.contributor,
                        fee: h.fee,
                    });
                }
            }
        }
        out
    }
}

/// The node's key in the peer network, kept with the identity and slot it was placed for.
#[derive(Default, Serialize, Deserialize)]
struct PeerKey {
    identity: String,
    #[serde(default)]
    anchor: String,
    index: u32,
    bits: u32,
    key: String,
}

/// The key for this identity's slot: the saved one if it still sits there, else a new one, ground once.
fn key_for(identity: &str, anchor: [u8; 32], bits: u32) -> Result<Keypair, String> {
    let path = store::home().join("peer-key.json");
    let saved: PeerKey = store::read_json(&path);
    if saved.identity == identity && saved.anchor == hex::encode(anchor) && saved.index == INDEX && saved.bits == bits {
        if let Some(k) = hex::decode(&saved.key).ok().and_then(|b| Keypair::from_protobuf_encoding(&b).ok()) {
            if unbrowse_net::placed(&k.public().to_peer_id(), identity, &anchor, INDEX, bits) {
                return Ok(k);
            }
        }
    }
    let k = unbrowse_net::grind(identity, &anchor, INDEX, bits);
    let bytes = k.to_protobuf_encoding().map_err(|e| e.to_string())?;
    let saved = PeerKey { identity: identity.into(), anchor: hex::encode(anchor), index: INDEX, bits, key: hex::encode(bytes) };
    store::write_json(&path, &saved)?;
    Ok(k)
}

/// Joins the peer network as the owner's identity and announces every site the node has listed routes for.
pub async fn start(node: Arc<Node>) -> Result<Net, String> {
    let me = format!("{:#x}", chain::owner_address(node.keys.as_ref())?);
    let (identity, anchor, registry, registration) = match erc8004::registry_of(&node.chain) {
        Some(net) => {
            let r = erc8004::ensure(&node.chain, node.keys.as_ref(), &node.info.name).await?;
            let from_block = node.chain.deployed()?.block;
            (r.agent_id.clone(), r.anchor.0, Registries::Erc8004(Erc8004Registry { registry: net.identity, from_block }), Some(r))
        }
        None => (me.clone(), anchor(&me), Registries::Devnet(DevnetRegistry), None),
    };
    let mut cfg = Config::new(Claim { identity: identity.clone(), index: INDEX });
    // The devnet's nodes share one machine: they listen on loopback and every address they listen on is reachable.
    // On Arc a node listens on every interface and AutoNAT decides whether it serves the table or only asks it.
    cfg.listen = vec!["/ip4/127.0.0.1/tcp/0".parse().map_err(|e| format!("{e}"))?];
    cfg.announce_listen = true;
    cfg.saved = Some(store::home().join("peer-table.json"));
    cfg.version = crate::update::RUNNING.into();
    cfg.min_peer_version = crate::update::network_minimum();
    let bits = cfg.rules.position_bits;
    let key = tokio::task::spawn_blocking(move || key_for(&identity, anchor, bits)).await.map_err(|e| e.to_string())??;
    let net = Net::start(key, cfg, Arc::new(registry), Arc::new(ServedListings(node.clone()))).await?;

    let mut addrs = Vec::new();
    for _ in 0..50 {
        addrs = net.listening().await;
        if !addrs.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let addrs: Vec<String> = addrs.iter().map(|a| a.to_string()).collect();
    network::advertise_peer(&me, &net.peer_id().to_string(), &addrs)?;
    if let Some(r) = &registration {
        erc8004::publish(node.keys.as_ref(), r, &node.info.name, &net.peer_id(), &addrs).await?;
    }

    let n = net.clone();
    let owner: Address = me.parse().map_err(|e| format!("{e}"))?;
    let entries = chain::listed_entries(&node.chain).await.unwrap_or_default();
    let sites: std::collections::BTreeSet<String> =
        entries.iter().filter(|e| e.live && e.contributor == owner).filter_map(|e| unbrowse_net::site_of(&e.domain)).collect();
    tokio::spawn(async move {
        // A provider record goes to the peers closest to the site's key, so the node waits until it knows some.
        for _ in 0..120 {
            if !n.table().await.is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        for site in sites {
            if let Err(e) = n.provide(&site).await {
                eprintln!("peers: couldn't announce {site}: {e}");
            }
        }
    });
    Ok(net)
}

/// The node listed or delisted an entry: the next seeker is answered from the chain as it is now.
pub async fn listings_changed() {
    *OWN.lock().await = None;
}

/// Announces a site the node has just listed a route for.
pub async fn provide(node: &Node, domain: &str) {
    listings_changed().await;
    let (Some(net), Some(site)) = (node.net.get(), unbrowse_net::site_of(domain)) else { return };
    if let Err(e) = net.provide(&site).await {
        eprintln!("peers: couldn't announce {site}: {e}");
    }
}

/// How many routes the node may hold for others, from the `storage_gb` setting. A held listing is light metadata, so
/// this is a generous per-route estimate rather than a true byte count (the pilot's stand-in; §7 leaves the accounting
/// to the owner, R7.3).
fn max_held(storage_gb: f64) -> usize {
    const PER_ROUTE_KB: f64 = 64.0;
    ((storage_gb * 1_000_000.0 / PER_ROUTE_KB) as usize).max(1)
}

/// The §6 serving role, run on a tick: when the owner has turned on holding, the node finds other contributors' routes
/// for the sites it already touches, registers as a holder on-chain and stores each so it serves them (earning the
/// serving share when a seeker names it). Over the `storage_gb` bound it drops the oldest; turned off, it releases all.
///
/// The pilot discovers routes for the sites the node already engages — its own routes and what it already holds —
/// rather than by its exact DHT position; holding by position is a follow-up (§26, §53).
pub async fn hold_tick(node: &Arc<Node>) {
    use std::collections::BTreeSet;
    let s = store::load_settings();
    let mut held = store::load_held();
    if !s.hold_routes {
        for h in &held {
            let _ = chain::hold_entry(&node.chain, node.keys.as_ref(), &h.entry_id, false).await;
        }
        if !held.is_empty() {
            let _ = store::save_held(&[]);
        }
        return;
    }
    let cap = max_held(s.storage_gb);
    // The sites the node engages with: its own listed routes, the hosts it has walked, and what it already holds.
    let sites: BTreeSet<String> = store::load_routes()
        .iter()
        .filter_map(|r| unbrowse_net::site_of(&r.site))
        .chain(store::walked_hosts().iter().filter_map(|h| unbrowse_net::site_of(h)))
        .chain(held.iter().filter_map(|h| unbrowse_net::site_of(&h.site)))
        .collect();
    let mut changed = false;
    for site in &sites {
        if held.len() >= cap {
            break;
        }
        let Some((routes, _)) = find(node, site).await else { continue };
        for r in routes {
            if held.len() >= cap {
                break;
            }
            if held.iter().any(|h| h.entry_id == r.entry_id) {
                continue;
            }
            if chain::hold_entry(&node.chain, node.keys.as_ref(), &r.entry_id, true).await.is_ok() {
                held.push(store::HeldRoute {
                    entry_id: r.entry_id,
                    site: site.clone(),
                    contributor: r.contributor,
                    description: r.description,
                    fee: r.fee,
                    held_at: store::now(),
                });
                changed = true;
                store::log_activity(&store::Activity {
                    at: store::now(),
                    who: "Node".into(),
                    site: site.clone(),
                    what: "Held a route to serve for others".into(),
                    kind: "bond".into(),
                    result: "done".into(),
                    ms: None,
                    unb: None,
                    tx: None,
                    note: Some("Earns the 5% serving share when a seeker routes through this node".into()),
                });
            }
        }
    }
    // Over the bound: drop the oldest, releasing each on-chain.
    if held.len() > cap {
        held.sort_by(|a, b| a.held_at.cmp(&b.held_at));
        let drop = held.len() - cap;
        for h in held.drain(0..drop) {
            let _ = chain::hold_entry(&node.chain, node.keys.as_ref(), &h.entry_id, false).await;
        }
        changed = true;
    }
    if changed {
        let _ = store::save_held(&held);
    }
    // Make this node findable as a provider for the sites it now serves.
    if let Some(net) = node.net.get() {
        for site in held.iter().filter_map(|h| unbrowse_net::site_of(&h.site)).collect::<BTreeSet<_>>() {
            let _ = net.provide(&site).await;
        }
    }
}

/// What other contributors charge for routes to the sites this node lists: the median of their fees, as the peer
/// network returns them, checked against the chain. None when nobody else lists them.
pub async fn market_fee(node: &Node) -> Option<f64> {
    let sites: std::collections::BTreeSet<String> = store::load_routes()
        .iter()
        .filter(|r| r.listing.as_ref().is_some_and(|l| l.live))
        .filter_map(|r| unbrowse_net::site_of(&r.site))
        .collect();
    let mut fees = Vec::new();
    for site in sites {
        // Repricing waits on the network no longer than an agent's search does, so a slow answer never holds up the
        // claims that run after it.
        if let Ok(Some((routes, _))) = tokio::time::timeout(std::time::Duration::from_secs(15), find(node, &site)).await {
            fees.extend(routes.iter().map(|r| r.fee).filter(|f| *f > 0.0));
        }
    }
    median(fees)
}

fn median(mut xs: Vec<f64>) -> Option<f64> {
    xs.sort_by(|a, b| a.total_cmp(b));
    let n = xs.len();
    match n {
        0 => None,
        _ if n % 2 == 1 => Some(xs[n / 2]),
        _ => Some((xs[n / 2 - 1] + xs[n / 2]) / 2.0),
    }
}

/// Other nodes' live routes for the site a query names, each checked against the chain: an entry the chain doesn't
/// hold, or holds as delisted or as another contributor's, is dropped. `checked` says whether enough distinct
/// identities answered to catch one leaving routes out.
pub async fn find(node: &Node, query: &str) -> Option<(Vec<network::NetworkRoute>, bool)> {
    let net = node.net.get()?;
    let site = query.split_whitespace().find_map(|w| unbrowse_net::site_of(w.trim_matches(|c: char| ",;()\"'".contains(c))).filter(|_| w.contains('.')))?;
    let found = net.find(&site).await.ok()?;
    let me = chain::owner_address(node.keys.as_ref()).ok();
    let mut routes = Vec::new();
    for l in found.listings {
        let Ok(id) = l.entry_id.parse::<FixedBytes<32>>() else { continue };
        let Ok(Some((contributor, entry))) = chain::entry_by_hash(&node.chain, id).await else { continue };
        if !entry.live || Some(contributor) == me || format!("{contributor:#x}") != l.contributor.to_lowercase() {
            continue;
        }
        routes.push(network::NetworkRoute { entry_id: l.entry_id, domain: l.site, description: l.description, contributor: l.contributor, fee: entry.fee });
    }
    Some((routes, found.checked))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_market_is_the_middle_fee() {
        assert_eq!(median(vec![]), None);
        assert_eq!(median(vec![0.03, 0.01, 0.02]), Some(0.02));
        assert_eq!(median(vec![0.04, 0.01, 0.02, 0.03]), Some(0.025));
    }

    #[test]
    fn the_storage_setting_bounds_how_many_routes_are_held() {
        // The bound grows with the setting and is never zero, so a holder always has room for at least one.
        assert!(max_held(4.0) > max_held(2.0));
        assert_eq!(max_held(0.0), 1);
        assert_eq!(max_held(4.0), 62_500); // 4 GB / 64 KB a route
    }

    fn node(keys: unbrowse_core::MemoryStore, name: &str) -> Arc<Node> {
        let id = unbrowse_core::load_or_create(&keys).unwrap();
        Arc::new(Node {
            keys: Box::new(keys),
            identity: std::sync::RwLock::new(Some(Ok(crate::IdentityView { address: id.address.to_checksum(), created: true }))),
            info: crate::NodeInfo { name: name.into(), version: "test".into(), api_port: 0, dev: true },
            approvals: crate::agents::Approvals::default(),
            walks: crate::learn::Walks::default(),
            chain: chain::Chain::default(),
            chain_error: std::sync::Mutex::new(None),
            events: crate::api::Events::default(),
            net: std::sync::OnceLock::new(),
        })
    }

    /// Two nodes on one Anvil chain, in a scratch folder: one lists a route for a site, the other names the site and
    /// finds the route through the peer network, checked against the chain.
    /// `cargo test -p unbrowse-node-app peers -- --ignored --nocapture`
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn a_node_finds_another_nodes_route_by_naming_its_site() {
        let scratch = std::env::temp_dir().join(format!("unbrowse-peers-test-{}", std::process::id()));
        std::env::set_var("UNBROWSE_HOME", &scratch);
        std::env::set_var("UNBROWSE_NETWORK_DIR", scratch.join("network"));
        std::env::set_var("UNBROWSE_DEVNET_PORT", "8598");

        let a = node(unbrowse_core::MemoryStore::default(), "a");
        let b = node(unbrowse_core::MemoryStore::default(), "b");
        a.chain.start().await.expect("chain");
        b.chain.start().await.expect("chain");
        let keys = a.keys.as_ref();
        chain::faucet(&a.chain, keys, 50_000.0).await.unwrap();
        chain::deposit(&a.chain, keys, 20_000.0).await.unwrap();
        chain::set_fee(&a.chain, keys, 0.5, None).await.unwrap();
        chain::list_entry(&a.chain, keys, "route-flights", "www.example.com", "Search flights").await.unwrap();

        for (n, port) in [(&a, 1), (&b, 2)] {
            let me = format!("{:#x}", chain::owner_address(n.keys.as_ref()).unwrap());
            network::advertise(&me, port, &n.info.name).unwrap();
            let net = start(n.clone()).await.expect("join");
            n.net.set(net).ok();
        }

        let mut found = None;
        for _ in 0..60 {
            if let Some((routes, checked)) = find(&b, "search flights on https://example.com/").await {
                if !routes.is_empty() {
                    found = Some((routes, checked));
                    break;
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        let (routes, checked) = found.expect("b finds a's route by naming the site");
        // On a fork of Arc the identities are ERC-8004 ones: the claim names an agentId, which the folder of node ads
        // can't answer for, so finding the route means the registry admitted the peer.
        assert!(erc8004::registry_of(&a.chain).is_some(), "the devnet forks Arc testnet (this test needs the network)");
        let owner = chain::owner_address(a.keys.as_ref()).unwrap();
        let r: erc8004::Registration = store::read_json(&store::home().join(format!("erc8004-{owner:#x}.json")));
        assert!(r.agent_id.parse::<u64>().is_ok(), "a registered as an ERC-8004 identity: {r:?}");
        let a_addr = format!("{:#x}", chain::owner_address(a.keys.as_ref()).unwrap());
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].entry_id, format!("{:#x}", chain::entry_id("route-flights")));
        assert_eq!((routes[0].domain.as_str(), routes[0].contributor.as_str(), routes[0].fee), ("example.com", a_addr.as_str(), 0.5));
        assert!(!checked, "one identity answered");
        assert!(find(&a, "example.com").await.is_some_and(|(r, _)| r.is_empty()), "a node's own routes aren't network routes");

        // b turns on the serving role (§6): it holds a's route and serves it, so a line it serves names it a holder and
        // it earns the serving share. b engages example.com (a walked profile), which seeds what it holds.
        std::fs::create_dir_all(store::home().join("profiles").join("example.com")).unwrap();
        let mut set = store::load_settings();
        set.hold_routes = true;
        store::save_settings(&set).unwrap();
        hold_tick(&b).await;
        let held = store::load_held();
        let entry_hex = format!("{:#x}", chain::entry_id("route-flights"));
        assert_eq!(held.len(), 1, "b holds a's route");
        assert_eq!(held[0].entry_id, entry_hex);
        let b_me = chain::owner_address(b.keys.as_ref()).unwrap();
        assert!(chain::is_holding(&b.chain, b_me, &entry_hex).await.unwrap(), "b is a holder on-chain");
        let served = ServedListings(b.clone()).site("example.com").await;
        assert!(served.iter().any(|l| l.entry_id == entry_hex), "b serves the held route to seekers");

        // Turning it off releases what it held.
        set.hold_routes = false;
        store::save_settings(&set).unwrap();
        hold_tick(&b).await;
        assert!(store::load_held().is_empty(), "b drops its held routes");
        assert!(!chain::is_holding(&b.chain, b_me, &entry_hex).await.unwrap(), "and releases them on-chain");

        let _ = std::fs::remove_dir_all(&scratch);
    }
}
