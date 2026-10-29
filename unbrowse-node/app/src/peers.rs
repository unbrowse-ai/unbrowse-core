//! The node in the peer network (spec §53): it joins the Kademlia table under its owner's identity, announces the
//! sites it has listed routes for, and finds other nodes' routes for a site the agent names.
//!
//! On Arc, and on a devnet that forks it, the registry is the ERC-8004 IdentityRegistry (`erc8004`): the identity is
//! the owner's `agentId`, its metadata says where its nodes are, and the hash of the block that registered it is the
//! anchor that fixes each node's position. A devnet that forks nothing has no registry, so there the identity is the
//! owner's wallet address and the folder of node ads stands in.
//!
//! A devnet runs on one machine, so its nodes listen on loopback. On a live chain other machines' nodes read the same
//! registry, so a node listens on every interface on a port it keeps across restarts, and publishes the addresses
//! another machine could dial (`unbrowse_net::reach`), again whenever they change.

use std::sync::Arc;

use alloy::primitives::{keccak256, Address, FixedBytes};
use serde::{Deserialize, Serialize};
use unbrowse_net::{Claim, Config, Identity, Keypair, Listing, Listings, Multiaddr, Net, PeerId, Registry};

use crate::erc8004::{self, Erc8004Registry};
use crate::{chain, network, store, Node};

/// Which of the owner's nodes this is. A devnet identity runs one.
const INDEX: u32 = 0;

/// The ports a node picks its peer port from: below every common OS's range for outgoing connections, so the port is
/// still free when the node starts again.
const PORTS: std::ops::Range<u16> = 20_000..30_000;

/// How long a node runs before an address it published and hasn't seen again is taken as gone: long enough for peers
/// to dial it back and a relay to take its reservation.
const SETTLE: std::time::Duration = std::time::Duration::from_secs(300);

/// How often a running node checks whether its addresses changed.
const RECHECK: std::time::Duration = std::time::Duration::from_secs(30);

/// Whether the node is on a live chain, which nodes on other machines share: one with an ERC-8004 registry that isn't
/// a devnet on this machine.
fn live(node: &Node) -> bool {
    erc8004::registry_of(&node.chain).is_some() && !node.chain.is_local()
}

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

/// What this node answers when a seeker asks for a site's listings: its own live entries for that site.
struct OwnListings(Arc<Node>);

/// How long this node's own listings, as read from the chain, answer seekers before the chain is read again.
const OWN_LISTINGS_FOR: std::time::Duration = std::time::Duration::from_secs(60);

/// This node's own live listings, every site's, as last read from the chain. Any connected peer may ask, admitted
/// or not, so asking reads this: the chain is read at most once a while, however many ask, one reading at a time.
static OWN: tokio::sync::Mutex<Option<(std::time::Instant, Vec<Listing>)>> = tokio::sync::Mutex::const_new(None);

impl OwnListings {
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

impl Listings for OwnListings {
    async fn site(&self, site: &str) -> Vec<Listing> {
        let mut own = OWN.lock().await;
        if own.as_ref().is_none_or(|(at, _)| at.elapsed() >= OWN_LISTINGS_FOR) {
            if let Some(read) = self.read().await {
                *own = Some((std::time::Instant::now(), read));
            }
        }
        own.as_ref().map(|(_, ls)| ls.iter().filter(|l| l.site == site).cloned().collect()).unwrap_or_default()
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

/// The peer port, chosen once: the one `UNBROWSE_PEER_PORT` names, else the one saved last time while it is free,
/// else a fresh free one from `PORTS`, which is then saved. The same port on every start keeps the addresses the node
/// publishes the same, so starting costs no write.
fn choose_port(named: Option<&str>, saved: Option<u16>, free: impl Fn(u16) -> bool, mut fresh: impl FnMut() -> u16) -> Result<(u16, bool), String> {
    if let Some(n) = named {
        return n.trim().parse().ok().filter(|p| *p != 0).map(|p| (p, false)).ok_or_else(|| format!("UNBROWSE_PEER_PORT={n} isn't a port"));
    }
    if let Some(p) = saved.filter(|p| *p != 0 && free(*p)) {
        return Ok((p, false));
    }
    (0..64).map(|_| fresh()).find(|p| free(*p)).map(|p| (p, true)).ok_or_else(|| "no free port for the peer network".into())
}

#[derive(Default, Serialize, Deserialize)]
struct PeerPort {
    port: u16,
}

fn peer_port() -> Result<u16, String> {
    let path = store::home().join("peer-port.json");
    let saved: PeerPort = store::read_json(&path);
    // Free for both transports on every interface: TCP and QUIC share the port.
    let free = |p: u16| std::net::TcpListener::bind(("0.0.0.0", p)).is_ok() && std::net::UdpSocket::bind(("0.0.0.0", p)).is_ok();
    let fresh = || {
        let mut b = [0u8; 2];
        let _ = getrandom::fill(&mut b);
        PORTS.start + u16::from_be_bytes(b) % (PORTS.end - PORTS.start)
    };
    let named = std::env::var("UNBROWSE_PEER_PORT").ok();
    let (port, new) = choose_port(named.as_deref(), Some(saved.port), free, fresh)?;
    if new {
        store::write_json(&path, &PeerPort { port })?;
    }
    Ok(port)
}

/// The addresses the owner names in `UNBROWSE_ANNOUNCE`, comma-separated multiaddrs; one that doesn't read is
/// skipped and said.
fn announced(named: &str) -> Vec<Multiaddr> {
    named
        .split(',')
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .filter_map(|a| a.parse().map_err(|e| eprintln!("peers: UNBROWSE_ANNOUNCE: {a} isn't an address ({e})")).ok())
        .collect()
}

/// What the node published last, and for which identity and peer.
#[derive(Default, Serialize, Deserialize)]
struct Published {
    identity: String,
    peer_id: String,
    addrs: Vec<String>,
}

/// The addresses to publish, given what was published last and what the node finds now. Until the node has run
/// `SETTLE`, an address published before and not seen yet is kept: peers haven't had time to confirm it again, and
/// dropping it now to add it back a minute later is two writes for nothing. The same addresses in another order are
/// what was published.
fn to_publish(last: &[String], now: &[String], settled: bool) -> Vec<String> {
    let mut out = now.to_vec();
    if !settled {
        out.extend(last.iter().filter(|a| !now.contains(a)).cloned());
    }
    let same = out.len() == last.len() && out.iter().all(|a| last.contains(a));
    if same { last.to_vec() } else { out }
}

/// Says where the node is: in its ad, and on a chain with a registry, in its identity's metadata (which writes only
/// what changed).
async fn publish(node: &Node, me: &str, registration: Option<&erc8004::Registration>, peer: &PeerId, addrs: &[String]) -> Result<(), String> {
    network::advertise_peer(me, &peer.to_string(), addrs)?;
    if let Some(r) = registration {
        erc8004::publish(node.keys.as_ref(), r, &node.info.name, peer, addrs).await?;
    }
    let identity = registration.map(|r| r.agent_id.clone()).unwrap_or_else(|| me.to_string());
    store::write_json(&store::home().join("peer-published.json"), &Published { identity, peer_id: peer.to_string(), addrs: addrs.to_vec() })
}

/// What the node finds it can be reached at, once its interfaces have been reported: they come one at a time.
async fn settled_addresses(net: &Net) -> Vec<String> {
    let mut addrs = Vec::new();
    for _ in 0..50 {
        addrs = net.published().await;
        if !addrs.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    for _ in 0..10 {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let now = net.published().await;
        if now == addrs {
            break;
        }
        addrs = now;
    }
    addrs.iter().map(|a| a.to_string()).collect()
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
    let live = live(&node);
    if live {
        // On a live chain a node listens on every interface, and serves the table once a peer has dialled it back;
        // until then, or if none can, it only asks, and is reached through a relay.
        cfg.listen = unbrowse_net::listen_all(tokio::task::spawn_blocking(peer_port).await.map_err(|e| e.to_string())??);
        cfg.announce = announced(&std::env::var("UNBROWSE_ANNOUNCE").unwrap_or_default());
    } else {
        // The devnet's nodes share one machine: they listen on loopback and every address they listen on is reachable.
        cfg.listen = vec!["/ip4/127.0.0.1/tcp/0".parse().map_err(|e| format!("{e}"))?];
        cfg.announce_listen = true;
    }
    let identity_name = identity.clone();
    cfg.saved = Some(store::home().join("peer-table.json"));
    cfg.version = crate::update::RUNNING.into();
    cfg.min_peer_version = crate::update::network_minimum();
    let bits = cfg.rules.position_bits;
    let key = tokio::task::spawn_blocking(move || key_for(&identity, anchor, bits)).await.map_err(|e| e.to_string())??;
    let net = Net::start(key, cfg, Arc::new(registry), Arc::new(OwnListings(node.clone()))).await?;

    // What was published last stands until the node has seen its addresses again; a devnet's are all known at once.
    let saved: Published = store::read_json(&store::home().join("peer-published.json"));
    let peer = net.peer_id();
    let mut last = if saved.identity == identity_name && saved.peer_id == peer.to_string() { saved.addrs } else { vec![] };
    let started = std::time::Instant::now();
    let target = to_publish(&last, &settled_addresses(&net).await, !live);
    if target.is_empty() {
        eprintln!("peers: no address another machine could dial yet; the node publishes once it has one");
    } else {
        publish(&node, &me, registration.as_ref(), &peer, &target).await?;
        last = target;
    }
    {
        let (node, net, me) = (node.clone(), net.clone(), me.clone());
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(RECHECK).await;
                let now: Vec<String> = net.published().await.iter().map(|a| a.to_string()).collect();
                let target = to_publish(&last, &now, !live || started.elapsed() >= SETTLE);
                if target.is_empty() || target == last {
                    continue;
                }
                // A write that fails is tried again at the next check.
                match publish(&node, &me, registration.as_ref(), &peer, &target).await {
                    Ok(()) => last = target,
                    Err(e) => eprintln!("peers: couldn't publish where the node is: {e}"),
                }
            }
        });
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
    fn the_peer_port_stays_the_same_across_starts() {
        let free = |_: u16| true;
        let mut picks = [21_000u16, 22_000, 23_000].into_iter();
        // The first start picks one and saves it; later starts keep it while it is free.
        assert_eq!(choose_port(None, None, free, || picks.next().unwrap()), Ok((21_000, true)));
        assert_eq!(choose_port(None, Some(21_000), free, || unreachable!()), Ok((21_000, false)));
        // Taken by something else: a fresh free one, saved.
        let mut picks = [21_000u16, 22_000].into_iter();
        assert_eq!(choose_port(None, Some(21_000), |p| p != 21_000, || picks.next().unwrap()), Ok((22_000, true)));
        // The owner's choice wins, isn't saved, and must be a port.
        assert_eq!(choose_port(Some("4001"), Some(21_000), free, || unreachable!()), Ok((4001, false)));
        assert!(choose_port(Some("forty"), None, free, || 21_000).is_err());
        assert!(choose_port(Some("0"), None, free, || 21_000).is_err());
    }

    #[test]
    fn unchanged_addresses_are_not_published_again() {
        let v = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let last = v(&["/ip4/203.0.113.9/tcp/4001", "/ip4/100.64.0.7/tcp/4001"]);
        // The same set in another order is what was published.
        assert_eq!(to_publish(&last, &v(&["/ip4/100.64.0.7/tcp/4001", "/ip4/203.0.113.9/tcp/4001"]), true), last);
        // Just after a restart, an address peers haven't confirmed again yet is kept; a new one is added at once.
        assert_eq!(to_publish(&last, &v(&["/ip4/100.64.0.7/tcp/4001"]), false), last);
        assert_eq!(
            to_publish(&last, &v(&["/ip4/100.64.0.7/tcp/4001", "/ip4/192.168.1.4/tcp/4001"]), false),
            v(&["/ip4/100.64.0.7/tcp/4001", "/ip4/192.168.1.4/tcp/4001", "/ip4/203.0.113.9/tcp/4001"])
        );
        // Once the node has run a while, one nobody reaches any more goes.
        assert_eq!(to_publish(&last, &v(&["/ip4/100.64.0.7/tcp/4001"]), true), v(&["/ip4/100.64.0.7/tcp/4001"]));
    }

    #[test]
    fn the_owner_names_addresses_comma_separated() {
        assert_eq!(announced(" /ip4/203.0.113.9/tcp/4001, nonsense ,,/ip6/2001:db8::7/udp/4001/quic-v1"), [
            "/ip4/203.0.113.9/tcp/4001".parse::<Multiaddr>().unwrap(),
            "/ip6/2001:db8::7/udp/4001/quic-v1".parse().unwrap()
        ]);
        assert!(announced("").is_empty());
    }

    #[test]
    fn the_market_is_the_middle_fee() {
        assert_eq!(median(vec![]), None);
        assert_eq!(median(vec![0.03, 0.01, 0.02]), Some(0.02));
        assert_eq!(median(vec![0.04, 0.01, 0.02, 0.03]), Some(0.025));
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
        chain::pledge(&a.chain, keys, 2_000.0).await.unwrap();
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
        let _ = std::fs::remove_dir_all(&scratch);
    }
}
