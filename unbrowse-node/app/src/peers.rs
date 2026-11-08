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
use crate::{chain, listing, network, store};
use crate::node::Node;
use crate::sync::Locked;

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
    async fn identity(&self, id: &str) -> Result<Option<Identity>, String> {
        let Some(ad) = network::ad_of(id) else { return Ok(None) };
        let Ok(peer) = ad.peer_id.parse::<PeerId>() else { return Ok(None) };
        let addrs = ad.addrs.iter().filter_map(|a| a.parse().ok()).collect();
        Ok(Some(Identity { id: ad.address.clone(), anchor: anchor(&ad.address), nodes: vec![(peer, addrs)] }))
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
    async fn identity(&self, id: &str) -> Result<Option<Identity>, String> {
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

/// What this node answers when a seeker asks for a site's listings: its own signed listings for that site, each with
/// its leaf, root and proof, whose entries are live on the chain; when the owner has turned on holding (§6 serving
/// role) and the node isn't in light mode, the signed listings of the other contributors' routes it holds for that
/// site; and, by default, the listings of the routes it fetched and keeps (R7.21, spec §103): a route stays findable
/// while its contributor is offline, by whoever kept its body. A light node serves nothing for others (R1.11). Its own
/// come first, then those it holds, then those it keeps: an answer carries what fits of them in that order
/// (`unbrowse_net` bounds it).
struct ServedListings(Arc<Node>);

/// How long this node's own listings, as read from the chain, answer seekers before the chain is read again.
const OWN_LISTINGS_FOR: std::time::Duration = std::time::Duration::from_secs(60);

/// Each node's own live listings, every site's, as last read from the chain, by its owner's wallet. Any connected peer
/// may ask, admitted or not, so asking reads this: the chain is read at most once a while, however many ask, one
/// reading at a time (`READING`), and a reading never holds up an answer that can be made from what was read before.
/// (One process runs one node; a test runs several, and each answers with its own.)
static OWN: std::sync::Mutex<Option<std::collections::HashMap<Address, (std::time::Instant, Vec<Listing>)>>> = std::sync::Mutex::new(None);

/// Held while the chain is read for `OWN`.
static READING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Counts the node's listings changing (`listings_changed`): a reading that began before a change doesn't land after it.
static OWN_CHANGES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How long the listings of kept routes answer seekers before the chain is read again: as `OWN_LISTINGS_FOR`, so a flood
/// of asks is a read a minute, and a route its contributor delisted stops being served within that.
const KEPT_LISTINGS_FOR: std::time::Duration = std::time::Duration::from_secs(60);

/// Each node's kept routes' listings, as last checked against the chain, by its owner's wallet.
static KEPT: std::sync::Mutex<Option<std::collections::HashMap<Address, (std::time::Instant, Vec<Listing>)>>> = std::sync::Mutex::new(None);

/// Held while the chain is read for `KEPT`.
static READING_KEPT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Whether a kept route's listing is one to serve: never in light mode (R1.11), never one its contributor withdrew,
/// only with its body on disk to back it, and never this node's own, which are served as its own.
fn serves_kept(light: bool, withdrawn: bool, has_body: bool, own: bool) -> bool {
    !light && !withdrawn && has_body && !own
}

/// The most bytes one signed listing may take in an answer: a provider's answer carries many, within the network's
/// bound on an answer.
const MAX_SIGNED_BYTES: usize = 7 * 1024;

fn own_cached(me: Address) -> Option<(std::time::Instant, Vec<Listing>)> {
    OWN.locked().get_or_insert_with(Default::default).get(&me).cloned()
}

impl ServedListings {
    async fn read(&self) -> Option<Vec<Listing>> {
        let me = chain::owner_address(self.0.keys.as_ref()).ok()?;
        let wallet = listing::lister_wallet(&self.0.chain, self.0.keys.as_ref()).await.ok()?;
        // Only what is signed and under a posted root spreads (R2.19), and only routes the owner keeps listed: one it
        // delisted is withdrawn between nodes by no longer being spread, whether or not a claim ever credited it
        // (R2.16). The chain has a say only once a claim has credited the body's entry: it must still be this wallet's
        // and live. Before that, a listing spreads with no entry on the chain at all (R2.15).
        let listed: std::collections::HashSet<String> =
            store::load_routes().into_iter().filter(|r| r.listing.as_ref().is_some_and(|l| l.live)).map(|r| r.id).collect();
        let book = listing::load_book(&self.0.chain);
        let posted_at = |root: FixedBytes<32>| book.roots.iter().find(|r| r.root == root).map(|r| r.block).unwrap_or(0);
        let mut current: Vec<listing::Proven> = book.current().into_iter().filter(|p| listed.contains(&p.listing.route_id)).collect();
        current.sort_by_key(|p| std::cmp::Reverse(posted_at(p.root)));
        let mut out = Vec::new();
        for p in current {
            let id = p.listing.entry();
            match chain::entry_by_hash(&self.0.chain, id).await.ok()? {
                Some((by, e)) if (by != me && by != wallet) || !e.live => continue,
                _ => {}
            }
            let Ok(by) = listing::identity_key(&self.0.chain, &p.listing.agent_id).await else { continue };
            let Ok((fee, _)) = listing::price(&self.0.chain, by, &p.listing).await else { continue };
            let Some(signed) = serde_json::to_value(&p).ok().filter(|v| v.to_string().len() <= MAX_SIGNED_BYTES) else { continue };
            let Some(site) = unbrowse_net::site_of(&p.listing.site) else { continue };
            out.push(Listing {
                entry_id: format!("{id:#x}"),
                site,
                description: p.listing.terms.description.clone(),
                contributor: format!("{by:#x}"),
                fee,
                signed: Some(signed),
            });
        }
        Some(out)
    }

    /// Reads the node's own listings from the chain into `OWN`, unless the node's listings changed meanwhile.
    async fn refresh(&self, me: Address) {
        let changes = OWN_CHANGES.load(std::sync::atomic::Ordering::SeqCst);
        if let Some(read) = self.read().await {
            let mut all = OWN.locked();
            if OWN_CHANGES.load(std::sync::atomic::Ordering::SeqCst) == changes {
                all.get_or_insert_with(Default::default).insert(me, (std::time::Instant::now(), read));
            }
        }
    }

    /// The node's own listings: what was read last, read again in the background once it is stale; read now, one
    /// reading at a time, only when nothing has been read yet.
    async fn own(&self, me: Address) -> Vec<Listing> {
        match own_cached(me) {
            Some((at, ls)) if at.elapsed() < OWN_LISTINGS_FOR => ls,
            Some((_, ls)) => {
                if let Ok(reading) = READING.try_lock() {
                    let served = ServedListings(self.0.clone());
                    tokio::spawn(async move {
                        served.refresh(me).await;
                        drop(reading);
                    });
                }
                ls
            }
            None => {
                let _reading = READING.lock().await;
                if own_cached(me).is_none() {
                    self.refresh(me).await;
                }
                own_cached(me).map(|(_, ls)| ls).unwrap_or_default()
            }
        }
    }
}

impl ServedListings {
    /// The signed listings of the routes this node fetched and keeps, each checked against the chain. A keeper holds the
    /// listing it paid under (`listing::held_listing`), on disk, so a restart keeps serving it. A seeker checks every
    /// listing itself, so a keeper can neither change one nor make one up.
    async fn kept(&self, me: Address) -> Vec<Listing> {
        let cached = KEPT.locked().get_or_insert_with(Default::default).get(&me).cloned();
        if let Some((at, ls)) = &cached {
            if at.elapsed() < KEPT_LISTINGS_FOR {
                return ls.clone();
            }
        }
        // One reading at a time: anyone else is answered from what was read last.
        let Ok(_one) = READING_KEPT.try_lock() else { return cached.map(|(_, ls)| ls).unwrap_or_default() };
        let wallet = listing::lister_wallet(&self.0.chain, self.0.keys.as_ref()).await.ok();
        let light = store::load_settings().light;
        let mut out = Vec::new();
        for r in store::load_routes() {
            let Some(f) = r.fetched else { continue };
            let Ok(id) = f.entry_id.parse::<FixedBytes<32>>() else { continue };
            if !serves_kept(light, self.0.share.withdrawn(id), crate::recipe::load_body(&f.content_id).is_some(), false) {
                continue;
            }
            let Some(p) = listing::held_listing(&self.0.chain, id) else { continue };
            let Ok(v) = listing::verify(&self.0.chain, &p).await else { continue };
            if !serves_kept(light, false, true, v.contributor == me || Some(v.contributor) == wallet) {
                continue;
            }
            let Some(signed) = serde_json::to_value(&p).ok().filter(|s| s.to_string().len() <= MAX_SIGNED_BYTES) else { continue };
            let Some(site) = unbrowse_net::site_of(&p.listing.site) else { continue };
            out.push(Listing { entry_id: format!("{id:#x}"), site, description: p.listing.terms.description.clone(), contributor: format!("{:#x}", v.contributor), fee: v.fee, signed: Some(signed) });
        }
        KEPT.locked().get_or_insert_with(Default::default).insert(me, (std::time::Instant::now(), out.clone()));
        out
    }
}

impl Listings for ServedListings {
    async fn site(&self, site: &str) -> Vec<Listing> {
        let Ok(me) = chain::owner_address(self.0.keys.as_ref()) else { return vec![] };
        let mut out: Vec<Listing> = self.own(me).await.into_iter().filter(|l| l.site == site).collect();
        // When holding is on, also serve the routes this node holds for others (§6 serving role), each as its
        // contributor signed it: a seeker keeps only signed listings, so a held route whose listing this node hasn't
        // checked itself isn't offered.
        let settings = store::load_settings();
        if settings.hold_routes && !settings.light {
            let mut held: Vec<store::HeldRoute> = store::load_held().into_iter().filter(|h| h.site == site).collect();
            held.sort_by_key(|h| std::cmp::Reverse(h.held_at));
            for h in held {
                // Listings of one body are one entry, each with its own words: a held route is skipped only when its
                // own listing is already in the answer.
                if out.iter().any(|l| l.entry_id == h.entry_id && l.description == h.description) {
                    continue;
                }
                let Some(p) = h.entry_id.parse::<FixedBytes<32>>().ok().and_then(|id| self.0.share.known_as(id, &h.description)) else { continue };
                let Some(signed) = serde_json::to_value(&p).ok().filter(|v| v.to_string().len() <= MAX_SIGNED_BYTES) else { continue };
                out.push(Listing { entry_id: h.entry_id, site: site.to_string(), description: h.description, contributor: h.contributor, fee: h.fee, signed: Some(signed) });
            }
        }
        for l in self.kept(me).await.into_iter().filter(|l| l.site == site) {
            if !out.iter().any(|o| o.entry_id == l.entry_id && o.description == l.description) {
                out.push(l);
            }
        }
        out
    }
}

/// The registry this node reads identities from: ERC-8004 where the chain has it, the folder of node ads where it
/// doesn't.
pub fn registry(node: &Node) -> Result<Registries, String> {
    Ok(match erc8004::registry_of(&node.chain) {
        Some(net) => Registries::Erc8004(Erc8004Registry::new(net.identity, node.chain.registry_from()?)),
        None => Registries::Devnet(DevnetRegistry),
    })
}

/// The node's key in the peer network, kept with the identity and slot it was placed for.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct PeerKey {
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
    let saved: PeerKey = store::read_json(&path, &unbrowse_files::PEER_KEY);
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
    store::write_json(&path, &unbrowse_files::PEER_KEY, &saved)?;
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
pub(crate) struct PeerPort {
    port: u16,
}

fn peer_port() -> Result<u16, String> {
    let path = store::home().join("peer-port.json");
    let saved: PeerPort = store::read_json(&path, &unbrowse_files::PEER_PORT);
    // Free for both transports on every interface: TCP and QUIC share the port.
    let free = |p: u16| std::net::TcpListener::bind(("0.0.0.0", p)).is_ok() && std::net::UdpSocket::bind(("0.0.0.0", p)).is_ok();
    let fresh = || {
        let mut b = [0u8; 2];
        getrandom::fill(&mut b).expect("the OS gives no randomness");
        PORTS.start + u16::from_be_bytes(b) % (PORTS.end - PORTS.start)
    };
    let named = std::env::var("UNBROWSE_PEER_PORT").ok();
    let (port, new) = choose_port(named.as_deref(), Some(saved.port), free, fresh)?;
    if new {
        store::write_json(&path, &unbrowse_files::PEER_PORT, &PeerPort { port })?;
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
pub(crate) struct Published {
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
    store::write_json(&store::home().join("peer-published.json"), &unbrowse_files::PEER_PUBLISHED, &Published { identity, peer_id: peer.to_string(), addrs: addrs.to_vec() })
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

/// Joins the peer network as the owner's identity, serving the bodies it holds (`share::Served`) and watching for its
/// peers' payers (`watchtower::Watch`), and announces every site the node has listed routes for and every body it
/// serves.
pub async fn start(node: Arc<Node>) -> Result<Net, String> {
    start_serving(node.clone(), Arc::new(crate::share::Served(node))).await
}

/// The same, answering asks for bodies from `bodies`.
pub async fn start_serving<B: unbrowse_net::Bodies>(node: Arc<Node>, bodies: Arc<B>) -> Result<Net, String> {
    let me = format!("{:#x}", chain::owner_address(node.keys.as_ref())?);
    let (identity, anchor, registration) = match erc8004::registry_of(&node.chain) {
        Some(_) => {
            let r = erc8004::ensure(&node.chain, node.keys.as_ref(), &node.info.name).await?;
            (r.agent_id.clone(), r.anchor.0, Some(r))
        }
        None => (me.clone(), anchor(&me), None),
    };
    let registry = registry(&node)?;
    let mut cfg = Config::new(Claim { identity: identity.clone(), index: INDEX });
    // A node in light mode only asks the table (R7.23); it seeds nothing it fetched either (`share::provide`).
    if store::load_settings().light {
        cfg.serve = unbrowse_net::Serve::Client;
    }
    let live = live(&node);
    if live {
        // On a live chain a node listens on every interface, and serves the table once a peer has dialled it back;
        // until then, or if none can, it only asks, and is reached through a relay.
        cfg.listen = unbrowse_net::listen_all(tokio::task::spawn_blocking(peer_port).await.map_err(|e| e.to_string())??);
        cfg.announce = announced(&std::env::var("UNBROWSE_ANNOUNCE").unwrap_or_default());
    } else {
        // The devnet's nodes share one machine: they listen on loopback and every address they listen on is reachable.
        // A node listens where it listened last, here as on a live network (`peer_port`): the peers that knew it hold
        // its address until they find it silent, and the table hands a peer's last address out even after it refuses,
        // so one that came back on a new port would go unfound by every peer that hadn't met it again.
        let port = tokio::task::spawn_blocking(peer_port).await.map_err(|e| e.to_string())??;
        cfg.listen = vec![format!("/ip4/127.0.0.1/tcp/{port}").parse().map_err(|e| format!("{e}"))?];
        cfg.announce_listen = true;
    }
    let identity_name = identity.clone();
    cfg.saved = Some(store::home().join("peer-table.json"));
    cfg.version = crate::update::RUNNING.into();
    cfg.min_peer_version = crate::update::network_minimum();
    let bits = cfg.rules.position_bits;
    let key = tokio::task::spawn_blocking(move || key_for(&identity, anchor, bits)).await.map_err(|e| e.to_string())??;
    let net = Net::start_with(key, cfg, Arc::new(registry), Arc::new(ServedListings(node.clone())), bodies, Arc::new(crate::watchtower::Watch(node.clone()))).await?;
    // Change notices from the nodes on the topics it watches make it read the chain again for their entries.
    crate::share::hear_changes(node.clone(), &net);

    // What was published last stands until the node has seen its addresses again; a devnet's are all known at once.
    let saved: Published = store::read_json(&store::home().join("peer-published.json"), &unbrowse_files::PEER_PUBLISHED);
    let peer = net.peer_id();
    let mut last = if saved.identity == identity_name && saved.peer_id == peer.to_string() { saved.addrs } else { vec![] };
    let started = std::time::Instant::now();
    let target = to_publish(&last, &settled_addresses(&net).await, !live);
    // Whether `last` is on the chain now. The network is running from here on, so a first write that fails is no
    // reason to stop: it is tried again at the next check, as any later one is.
    let mut said = false;
    if target.is_empty() {
        eprintln!("peers: no address another machine could dial yet; the node publishes once it has one");
    } else {
        match publish(&node, &me, registration.as_ref(), &peer, &target).await {
            Ok(()) => said = true,
            Err(e) => eprintln!("peers: couldn't publish where the node is yet, tried again in {}s: {e}", RECHECK.as_secs()),
        }
        last = target;
    }
    {
        let (node, net, me) = (node.clone(), net.clone(), me.clone());
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(RECHECK).await;
                let now: Vec<String> = net.published().await.iter().map(|a| a.to_string()).collect();
                let target = to_publish(&last, &now, !live || started.elapsed() >= SETTLE);
                if target.is_empty() || (said && target == last) {
                    continue;
                }
                // A write that fails is tried again at the next check.
                match publish(&node, &me, registration.as_ref(), &peer, &target).await {
                    Ok(()) => said = true,
                    Err(e) => {
                        said = false;
                        eprintln!("peers: couldn't publish where the node is: {e}");
                    }
                }
                last = target;
            }
        });
    }

    let n = net.clone();
    let seeder = node.clone();
    // The sites of the routes it lists live: what it announces itself a provider of. Read from its own book, never the
    // chain, which learns of a listing only at its first claim (R2.18).
    // And of the routes it keeps, so a seeker finds them while their contributor is offline (spec §103).
    let light = store::load_settings().light;
    let sites: std::collections::BTreeSet<String> = store::load_routes()
        .iter()
        .filter(|r| r.listing.as_ref().is_some_and(|l| l.live) || (r.fetched.is_some() && !light))
        .filter_map(|r| unbrowse_net::site_of(&r.site))
        .collect();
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
        // The bodies it serves, once the handle is the node's: its own routes' and those it fetched (R7.18), with the
        // store brought within its bound first, so nothing it is about to let go is announced.
        for _ in 0..50 {
            if seeder.net.get().is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        crate::share::provide_all(&seeder).await;
        // The sites it lists, keeps or holds routes for: their change notices reach it in seconds.
        crate::share::watch(&seeder).await;
    });
    Ok(net)
}

/// Leaves the peer network cleanly, if the node is on it (`Net::stop`): every record it provides is withdrawn and the
/// peers that may hold them are told, signed, that it is leaving, all within a couple of seconds. Every graceful stop
/// goes through here: a signal asking the node to stop, and an update's hand-over to the next release.
pub async fn leave(node: &Node) {
    if let Some(net) = node.net.get() {
        net.stop().await;
    }
}

/// The node listed or delisted an entry: the next seeker is answered from the chain as it is now.
pub fn listings_changed() {
    KEPT.locked().take();
    OWN_CHANGES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    *OWN.locked() = None;
}

/// Announces a site the node has just listed a route for, and watches it: the node's own notices for it go out on
/// its topic.
pub async fn provide(node: &Node, domain: &str) {
    listings_changed();
    let (Some(net), Some(site)) = (node.net.get(), unbrowse_net::site_of(domain)) else { return };
    if let Err(e) = net.provide(&site).await {
        eprintln!("peers: couldn't announce {site}: {e}");
    }
    crate::share::watch(node).await;
}

/// How many routes the node may hold for others, from the `storage_gb` setting. A held listing is light metadata, so
/// this is a generous per-route estimate rather than a true byte count (the pilot's stand-in; §7 leaves the accounting
/// to the owner, R7.3). The route bodies the node keeps are counted in bytes, against the same setting, by the body
/// store (`share::trim`): a held listing is a line in `held.json`, no body.
fn max_held(storage_gb: f64) -> usize {
    const PER_ROUTE_KB: f64 = 64.0;
    ((storage_gb * 1_000_000.0 / PER_ROUTE_KB) as usize).max(1)
}

/// Held while `held.json` is read, the chain is asked and the list is written back: `hold_tick` and a change notice
/// (`share::recheck_held`) each keep the whole list across chain calls, so one could take back what the other wrote.
/// Only the running node writes that file, so this is a lock of the process, and one a task can wait on: a file's lock
/// held across those calls would stop a runtime thread.
pub static HOLDS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The §6 serving role, run on a tick: when the owner has turned on holding, the node finds other contributors' routes
/// for the sites it already touches, registers as a holder on-chain and stores each so it serves them (earning the
/// serving share when a seeker names it). Over the `storage_gb` bound it drops the oldest; turned off, or in light mode
/// (which serves nothing for others, R1.11), it releases all.
///
/// `held.json` follows the chain: a hold is kept on record until its release is seen on the chain, so a release that
/// failed is tried again next tick, and a route the chain already shows held (a hold whose record a crash lost) is
/// recorded rather than sent again. The first tick after the node starts reconciles the record with the chain.
///
/// The pilot discovers routes for the sites the node already engages — its own routes and what it already holds —
/// rather than by its exact DHT position; holding by position is a follow-up (§26, §53).
pub async fn hold_tick(node: &Arc<Node>) {
    use std::collections::BTreeSet;
    let _one = HOLDS.lock().await;
    /// The owners whose holds this process has reconciled with the chain.
    static RECONCILED: std::sync::Mutex<BTreeSet<Address>> = std::sync::Mutex::new(BTreeSet::new());
    let s = store::load_settings();
    let Ok(me) = chain::owner_address(node.keys.as_ref()) else { return };
    let mut held = store::load_held();
    let mut changed = false;
    if !RECONCILED.locked().contains(&me) {
        match reconcile(node, me, &mut held).await {
            Ok(c) => {
                if c {
                    sut_reachable!("a node's held routes were reconciled with the holds the chain shows");
                }
                changed |= c;
                RECONCILED.locked().insert(me);
            }
            Err(e) => eprintln!("holding: couldn't read the holds on the chain yet: {e}"),
        }
    }
    // A hold with no site to serve it under takes one of the node's places and serves nobody. A listing read later
    // holds it again, with its site.
    let (named, nameless): (Vec<_>, Vec<_>) = held.into_iter().partition(|h| unbrowse_net::site_of(&h.site).is_some());
    held = named;
    if !nameless.is_empty() {
        held.extend(release_all(node, me, nameless).await);
        changed = true;
    }
    if !s.hold_routes || s.light {
        let before = held.len();
        held = release_all(node, me, held).await;
        if held.len() != before || changed {
            store::keep_held(&held);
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
            // Held on the chain already (its record lost): the hold is recorded, not sent again to be refused.
            let on_chain = chain::is_holding(&node.chain, me, &r.entry_id).await.unwrap_or(false);
            if on_chain {
                sut_reachable!("a hold the chain already had was recorded instead of sent again", &serde_json::json!({ "entry": r.entry_id }));
            }
            if !on_chain && chain::hold_entry(&node.chain, node.keys.as_ref(), &r.entry_id, true).await.is_err() {
                continue;
            }
            held.push(store::HeldRoute {
                entry_id: r.entry_id,
                site: site.clone(),
                contributor: r.contributor,
                description: r.description,
                fee: r.fee,
                held_at: store::now(),
            });
            // Kept at once: a hold on the chain is never left without its record by a later step of the tick.
            store::keep_held(&held);
            changed = true;
            store::log_activity(&store::Activity {
                at: store::now(),
                who: "Node".into(),
                site: site.clone(),
                what: "Held a route to serve for others".into(),
                kind: "stake".into(),
                result: "done".into(),
                ms: None,
                unb: None,
                tx: None,
                note: Some("Earns the 5% serving share when a seeker routes through this node".into()),
            });
        }
    }
    // Over the bound: drop the oldest, releasing each on-chain; one whose release fails stays held and on record.
    if held.len() > cap {
        held.sort_by_key(|a| a.held_at);
        let drop = held.len() - cap;
        let over: Vec<store::HeldRoute> = held.drain(0..drop).collect();
        held.extend(release_all(node, me, over).await);
        changed = true;
    }
    if changed {
        store::keep_held(&held);
    }
    // Make this node findable as a provider for the sites it now serves.
    if let Some(net) = node.net.get() {
        for site in held.iter().filter_map(|h| unbrowse_net::site_of(&h.site)).collect::<BTreeSet<_>>() {
            let _ = net.provide(&site).await;
        }
    }
}

/// Releases each hold on the chain. Returns those still held: a release that failed while the chain still shows the
/// hold. One the chain no longer shows held is gone whether or not this release was the one that ended it.
pub(crate) async fn release_all(node: &Node, me: Address, held: Vec<store::HeldRoute>) -> Vec<store::HeldRoute> {
    let mut kept = Vec::new();
    for h in held {
        if let Err(e) = chain::hold_entry(&node.chain, node.keys.as_ref(), &h.entry_id, false).await {
            if chain::is_holding(&node.chain, me, &h.entry_id).await.unwrap_or(true) {
                sut_reachable!("a hold whose release failed stayed on record to be released again", &serde_json::json!({ "entry": h.entry_id }));
                eprintln!("holding: couldn't release {}, tried again next tick: {e}", h.entry_id);
                kept.push(h);
            }
        }
    }
    kept
}

/// Makes `held` what the chain holds for this node: a record the chain doesn't show held is dropped, and a hold the
/// chain shows with no record (a crash between the hold and its record) is recorded, from the entry as listed, so it
/// is served, or released when holding is off. Returns whether `held` changed.
async fn reconcile(node: &Node, me: Address, held: &mut Vec<store::HeldRoute>) -> Result<bool, String> {
    let on_chain = chain::holds_of(&node.chain, me).await?;
    let before = held.len();
    held.retain(|h| h.entry_id.parse::<FixedBytes<32>>().is_ok_and(|id| on_chain.contains(&id)));
    let mut changed = held.len() != before;
    let missing: Vec<FixedBytes<32>> =
        on_chain.iter().filter(|id| !held.iter().any(|h| h.entry_id.parse::<FixedBytes<32>>().ok().as_ref() == Some(*id))).copied().collect();
    if !missing.is_empty() {
        let listed = chain::listed_entries(&node.chain).await?;
        for id in missing {
            let e = listed.iter().find(|e| e.entry_id == id);
            held.push(store::HeldRoute {
                entry_id: format!("{id:#x}"),
                site: e.map(|e| e.domain.clone()).unwrap_or_default(),
                contributor: e.map(|e| format!("{:#x}", e.contributor)).unwrap_or_default(),
                description: e.map(|e| e.description.clone()).unwrap_or_default(),
                fee: e.map(|e| e.fee).unwrap_or_default(),
                held_at: store::now(),
            });
            changed = true;
        }
    }
    Ok(changed)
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

/// Other nodes' signed listings for the site a query names, each kept only once it checks (`listing::verify`): signed
/// by its contributor identity's key and under a posted root; and, once a claim has credited the body's entry, the
/// entry is live, that contributor's, and for that site. Unsigned listings, from nodes that predate signing, are dropped. `checked` says whether
/// enough distinct identities answered to catch one leaving listings out.
pub async fn find_signed(node: &Node, query: &str) -> Option<(Vec<listing::Verified>, bool)> {
    let net = node.net.get()?;
    let site = query.split_whitespace().find_map(|w| unbrowse_net::site_of(w.trim_matches(|c: char| ",;()\"'".contains(c))).filter(|_| w.contains('.')))?;
    let found = net.find(&site).await.ok()?;
    let me = chain::owner_address(node.keys.as_ref()).ok();
    // The owner's wallet's listings are this node's own too, when it lists under the wallet (spec §76.2 item 1).
    let wallet = listing::lister_wallet(&node.chain, node.keys.as_ref()).await.ok();
    let mut out = Vec::new();
    for l in found.listings {
        let Some(p) = l.signed.and_then(|v| serde_json::from_value::<listing::Proven>(v).ok()) else { continue };
        // The listing must be for the entry and site the answer files it under.
        if unbrowse_net::site_of(&p.listing.site).as_deref() != Some(site.as_str()) || format!("{:#x}", p.listing.entry()) != l.entry_id.to_lowercase() {
            continue;
        }
        let Ok(v) = listing::verify(&node.chain, &p).await else { continue };
        if Some(v.contributor) != me && Some(v.contributor) != wallet {
            node.share.saw(&v.proven);
            out.push(v);
        }
    }
    Some((out, found.checked))
}

/// The same listings as routes an agent is shown: the description stays the contributor's words, quoted (R2.25).
pub async fn find(node: &Node, query: &str) -> Option<(Vec<network::NetworkRoute>, bool)> {
    let (found, checked) = find_signed(node, query).await?;
    let routes = found
        .into_iter()
        .filter_map(|v| {
            Some(network::NetworkRoute {
                entry_id: format!("{:#x}", v.entry()),
                domain: unbrowse_net::site_of(&v.proven.listing.site)?,
                description: v.proven.listing.terms.description.clone(),
                contributor: format!("{:#x}", v.contributor),
                fee: v.fee,
            })
        })
        .collect();
    Some((routes, checked))
}

#[cfg(test)]
mod tests;
