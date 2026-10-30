//! The running network: one libp2p swarm per node, and a handle the node talks to it through.
//!
//! The swarm speaks five protocols on every connection: Kademlia under Unbrowse's own name, so it never joins the
//! public IPFS table; Identify, which swaps listen addresses and says whether a peer serves the table; `hello`, where
//! each side names the identity it runs under; `listings`, where a seeker asks a provider for a site's listings; and
//! `body`, where a caller asks a provider for a route's body by content id, paying for it (see `body`).
//! The routing table takes peers only by hand (`BucketInserts::Manual`) and provider records only through the node
//! (`StoreInserts::FilterBoth`), so both pass the admission check first.
//!
//! Three more find out whether others can reach the node and get it reached when they can't (R7.23): AutoNAT asks
//! connected peers to dial it back, circuit relay v2 lets a node behind a router be reached through a reachable peer,
//! and DCUtR turns a relayed connection into a direct one by punching through both routers at once. A node others
//! reach serves the table and relays for others; one they can't only asks, and holds a reservation on a relay.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use libp2p::identity::Keypair;
use libp2p::kad::store::RecordStore as _;
use libp2p::core::transport::ListenerId;
use libp2p::kad::{self, store::MemoryStore, BucketInserts, GetProvidersOk, Mode, ProviderRecord, QueryId, QueryResult, RecordKey, StoreInserts};
use libp2p::multiaddr::Protocol;
use libp2p::request_response::{self, OutboundRequestId, ProtocolSupport, ResponseChannel};
use libp2p::swarm::dial_opts::{DialOpts, PeerCondition};
use libp2p::swarm::{NetworkBehaviour, SwarmEvent};
use libp2p::{autonat, dcutr, identify, noise, relay, tcp, yamux, Multiaddr, PeerId, StreamProtocol, Swarm};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};

use crate::admission::{self, Claim, Refusal, Registry, Rules};
use crate::body::{self, BodyAnswer, BodyAsk, BodyCodec, Bodies, FetchError, NoBodies, PerPeer, BODY_PROTOCOL, BODY_RATE, BODY_TIMEOUT, MAX_BODY_PROVIDERS, SERVE_TIMEOUT};
use crate::{reach, site};

/// The table's protocol name. A private name keeps Unbrowse peers in their own table.
pub const KAD_PROTOCOL: &str = "/unbrowse/kad/1.0.0";
const IDENTIFY_PROTOCOL: &str = "/unbrowse/id/1.0.0";
const HELLO_PROTOCOL: &str = "/unbrowse/hello/1";
const LISTINGS_PROTOCOL: &str = "/unbrowse/listings/1";
/// Providers whose listings one lookup fetches, at most.
const MAX_SOURCES: usize = 8;
/// Providers one lookup takes from the table and may try to meet, at most: the peers answering a lookup choose who
/// they name, so how much meeting a lookup does is set here, not by them.
const MAX_PROVIDERS: usize = 4 * MAX_SOURCES;
/// Providers met at once.
const ADMITTING: usize = 4;
/// Listings taken from one provider's answer, and from one lookup's answers together, at most.
const MAX_LISTINGS_PER_SOURCE: usize = 32;
const MAX_LISTINGS: usize = 64;
/// The most bytes a listings answer, and a listings or hello request, may hold.
const MAX_ANSWER_BYTES: u64 = 256 * 1024;
const MAX_ASK_BYTES: u64 = 4 * 1024;
/// Listings requests answered at once, from every peer together; one past this is dropped unanswered.
const MAX_ANSWERING: usize = 16;
/// Provider records held for a peer not yet judged, and peers held for, at most. Past either, a record is dropped:
/// the peer announces again once it counts.
const MAX_HELD_PER_PEER: usize = 64;
const MAX_HELD_PEERS: usize = 256;
/// Relays a node others can't reach holds reservations on at once.
const MAX_RELAYS: usize = 2;

/// One route as the network carries it between nodes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Listing {
    pub entry_id: String,
    pub site: String,
    pub description: String,
    pub contributor: String,
    pub fee: f64,
    /// The contributor's signed listing with its proof of inclusion in a posted root, which the network carries as it
    /// is: the node that reads it checks it. Absent from a node that predates signed listings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed: Option<serde_json::Value>,
}

/// Where a node's own listings for a site come from when a seeker asks it.
pub trait Listings: Send + Sync + 'static {
    fn site(&self, site: &str) -> impl Future<Output = Vec<Listing>> + Send;
}

/// Whether the node serves the table for others or only asks it. A node in light mode, or one others can't dial,
/// asks only: it stores no records and answers no lookups.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Serve {
    Server,
    Client,
    /// Serves while others can reach it, asks only while they can't: reachable once AutoNAT has a peer dial it back,
    /// or when its addresses are taken as reachable (`announce_listen`, `announce`).
    Auto,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub listen: Vec<Multiaddr>,
    /// Treat every address the node listens on as reachable (a devnet or a test on one machine). Such a node also
    /// takes a peer's loopback addresses, since its peers share its machine.
    pub announce_listen: bool,
    /// Addresses the owner says the node is reached at (a forwarded port, a public address the node can't see from
    /// inside). They are taken as reachable and published first.
    pub announce: Vec<Multiaddr>,
    /// How soon after starting, and how often until a peer has answered, the node asks a peer to dial it back.
    pub probe: Duration,
    pub claim: Claim,
    pub serve: Serve,
    pub rules: Rules,
    /// Peers per bucket and copies of each record.
    pub k: usize,
    /// Lookups in flight at once.
    pub alpha: usize,
    /// Distinct identities a site's listings must come from before a lookup counts as checked.
    pub listing_sources: usize,
    pub provider_ttl: Duration,
    pub provider_refresh: Duration,
    /// How long an admission stands before the registry is read again.
    pub admission_ttl: Duration,
    /// How long a refusal stands. Shorter: a peer refused because its identity hadn't yet said where it is should
    /// count as soon as it has.
    pub refusal_ttl: Duration,
    /// Where the routing table is saved, so a restart starts from it.
    pub saved: Option<PathBuf>,
    /// This node's release, which Identify tells peers (`unbrowse/<version>`).
    pub version: String,
    /// The oldest release the network takes: an older peer, or one that doesn't say, is refused.
    pub min_peer_version: Option<String>,
}

impl Config {
    /// The protocol's values (spec §53): k = 20, α = 3, two sources, records valid two epochs and refreshed every epoch.
    pub fn new(claim: Claim) -> Config {
        let day = Duration::from_secs(24 * 3600);
        Config {
            listen: vec!["/ip4/0.0.0.0/udp/0/quic-v1".parse().expect("static"), "/ip4/0.0.0.0/tcp/0".parse().expect("static")],
            announce_listen: false,
            announce: vec![],
            probe: Duration::from_secs(15),
            claim,
            serve: Serve::Auto,
            rules: Rules { position_bits: 16, nodes_per_identity: 16 },
            k: 20,
            alpha: 3,
            listing_sources: 2,
            provider_ttl: 2 * day,
            provider_refresh: day,
            admission_ttl: day,
            refusal_ttl: Duration::from_secs(600),
            saved: None,
            version: env!("CARGO_PKG_VERSION").into(),
            min_peer_version: None,
        }
    }
}

/// What a site lookup found.
#[derive(Clone, Debug, Default)]
pub struct Found {
    /// The site's listings, one per entry, only for the site asked about.
    pub listings: Vec<Listing>,
    /// The identities that answered. Several nodes of one identity are one source.
    pub sources: Vec<String>,
    /// Whether enough distinct identities answered to catch one of them leaving listings out.
    pub checked: bool,
}

/// Where a peer stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    Counts(String),
    Refused,
    Unreachable,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Hello {}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ListingsAsk {
    site: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ListingsAnswer {
    listings: Vec<Listing>,
}

#[derive(NetworkBehaviour)]
struct Behaviour {
    kad: kad::Behaviour<MemoryStore>,
    identify: identify::Behaviour,
    hello: request_response::json::Behaviour<Hello, Claim>,
    listings: request_response::json::Behaviour<ListingsAsk, ListingsAnswer>,
    body: request_response::Behaviour<BodyCodec>,
    autonat: autonat::Behaviour,
    relay: relay::Behaviour,
    relay_client: relay::client::Behaviour,
    dcutr: dcutr::Behaviour,
}

/// AutoNAT as the network runs it. A peer may confirm a private address: on a LAN or a tailnet the nodes that dial
/// this one are on that network too. Dial-backs it does for others are few, each to the address the asker is seen at.
fn autonat_config(probe: Duration) -> autonat::Config {
    autonat::Config {
        boot_delay: probe,
        retry_interval: probe,
        // A peer asked once isn't asked again for six probes' time, so a node with few peers waits that long after a
        // dial-back that failed by chance.
        throttle_server_period: 6 * probe,
        only_global_ips: false,
        throttle_clients_global_max: 30,
        throttle_clients_peer_max: 3,
        throttle_clients_period: Duration::from_secs(60),
        ..Default::default()
    }
}

/// The relay a reachable node runs for others: a few reservations and short, small circuits, enough to set up a hole
/// punch or carry one listings answer, not to carry traffic.
fn relay_config() -> relay::Config {
    relay::Config {
        max_reservations: 32,
        max_reservations_per_peer: 2,
        max_circuits: 16,
        max_circuits_per_peer: 2,
        max_circuit_duration: Duration::from_secs(120),
        max_circuit_bytes: 2 * MAX_ANSWER_BYTES,
        ..Default::default()
    }
}

/// What AutoNAT last said about whether others reach the node.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Nat {
    Unknown,
    Public,
    Private,
}

enum Cmd {
    Provide(RecordKey, oneshot::Sender<Result<(), String>>),
    StopProviding(RecordKey),
    Providers(RecordKey, oneshot::Sender<HashSet<PeerId>>),
    Locate(PeerId, oneshot::Sender<Vec<Multiaddr>>),
    Admit(PeerId, Vec<Multiaddr>, oneshot::Sender<Standing>),
    Fetch(PeerId, String, oneshot::Sender<Result<Vec<Listing>, String>>),
    FetchBody(PeerId, Vec<Multiaddr>, BodyAsk, oneshot::Sender<Result<BodyAnswer, request_response::OutboundFailure>>),
    Dial(Option<PeerId>, Vec<Multiaddr>),
    Table(oneshot::Sender<Vec<(PeerId, Vec<Multiaddr>)>>),
    Listening(oneshot::Sender<Vec<Multiaddr>>),
    Published(oneshot::Sender<Vec<Multiaddr>>),
    Bootstrap,
    Save,
}

enum Inner {
    Judged(PeerId, Claim, Result<(), Refusal>),
    Answer(ResponseChannel<ListingsAnswer>, Vec<Listing>),
    Body(ResponseChannel<BodyAnswer>, BodyAnswer),
}

/// The node's handle on its network.
#[derive(Clone)]
pub struct Net {
    tx: mpsc::Sender<Cmd>,
    peer_id: PeerId,
    sources: usize,
}

impl Net {
    /// Starts the network under `key`, which must sit where `cfg.claim` says (see `position::grind`). It serves no
    /// bodies: every ask for one is refused.
    pub async fn start<R: Registry, L: Listings>(key: Keypair, cfg: Config, registry: Arc<R>, listings: Arc<L>) -> Result<Net, String> {
        Net::start_with_bodies(key, cfg, registry, listings, Arc::new(NoBodies)).await
    }

    /// Starts the network as `start` does, answering asks for bodies from `bodies`.
    pub async fn start_with_bodies<R: Registry, L: Listings, B: Bodies>(
        key: Keypair,
        cfg: Config,
        registry: Arc<R>,
        listings: Arc<L>,
        bodies: Arc<B>,
    ) -> Result<Net, String> {
        let peer_id = key.public().to_peer_id();
        let kad_proto = StreamProtocol::new(KAD_PROTOCOL);
        let mut kcfg = kad::Config::new(kad_proto.clone());
        kcfg.set_replication_factor(NonZeroUsize::new(cfg.k).ok_or("k must be positive")?)
            .set_parallelism(NonZeroUsize::new(cfg.alpha).ok_or("alpha must be positive")?)
            .disjoint_query_paths(true)
            .set_kbucket_inserts(BucketInserts::Manual)
            .set_record_filtering(StoreInserts::FilterBoth)
            .set_provider_record_ttl(Some(cfg.provider_ttl))
            .set_provider_publication_interval(Some(cfg.provider_refresh));
        let agent = format!("unbrowse/{}", cfg.version);
        let mut swarm = libp2p::SwarmBuilder::with_existing_identity(key)
            .with_tokio()
            .with_tcp(tcp::Config::default(), noise::Config::new, yamux::Config::default)
            .map_err(|e| e.to_string())?
            .with_quic()
            .with_relay_client(noise::Config::new, yamux::Config::default)
            .map_err(|e| e.to_string())?
            .with_behaviour(|k, relay_client| Behaviour {
                kad: kad::Behaviour::with_config(peer_id, MemoryStore::new(peer_id), kcfg),
                identify: identify::Behaviour::new(identify::Config::new(IDENTIFY_PROTOCOL.into(), k.public()).with_agent_version(agent.clone())),
                hello: request_response::json::Behaviour::with_codec(
                    request_response::json::codec::Codec::default().set_request_size_maximum(MAX_ASK_BYTES).set_response_size_maximum(MAX_ASK_BYTES),
                    [(StreamProtocol::new(HELLO_PROTOCOL), ProtocolSupport::Full)],
                    request_response::Config::default(),
                ),
                listings: request_response::json::Behaviour::with_codec(
                    request_response::json::codec::Codec::default().set_request_size_maximum(MAX_ASK_BYTES).set_response_size_maximum(MAX_ANSWER_BYTES),
                    [(StreamProtocol::new(LISTINGS_PROTOCOL), ProtocolSupport::Full)],
                    request_response::Config::default().with_max_concurrent_streams(MAX_ANSWERING),
                ),
                body: request_response::Behaviour::with_codec(
                    BodyCodec,
                    [(StreamProtocol::new(BODY_PROTOCOL), ProtocolSupport::Full)],
                    request_response::Config::default().with_request_timeout(BODY_TIMEOUT).with_max_concurrent_streams(MAX_ANSWERING),
                ),
                autonat: autonat::Behaviour::new(peer_id, autonat_config(cfg.probe)),
                relay: relay::Behaviour::new(peer_id, relay_config()),
                relay_client,
                dcutr: dcutr::Behaviour::new(peer_id),
            })
            .map_err(|e| e.to_string())?
            .with_swarm_config(|c| c.with_idle_connection_timeout(Duration::from_secs(120)))
            .build();
        // A machine without IPv6, say, can't listen on every address asked for; the node needs one.
        let mut failed = Vec::new();
        for a in &cfg.listen {
            if let Err(e) = swarm.listen_on(a.clone()) {
                failed.push(format!("{a}: {e}"));
            }
        }
        if !cfg.listen.is_empty() && failed.len() == cfg.listen.len() {
            return Err(format!("the node can't listen on any address: {}", failed.join("; ")));
        }
        for a in &cfg.announce {
            swarm.add_external_address(a.clone());
        }

        let (tx, rx) = mpsc::channel(256);
        let (itx, irx) = mpsc::unbounded_channel();
        let state = State::new(&cfg, kad_proto);
        serve_as(&mut swarm, &state);
        tokio::spawn(run(swarm, state, registry.clone(), listings, bodies, rx, itx, irx));
        let net = Net { tx, peer_id, sources: cfg.listing_sources };
        tokio::spawn(join(net.clone(), registry, cfg.saved.clone()));
        Ok(net)
    }

    pub fn peer_id(&self) -> PeerId {
        self.peer_id
    }

    async fn ask<T>(&self, cmd: impl FnOnce(oneshot::Sender<T>) -> Cmd) -> Result<T, String> {
        let (reply, answer) = oneshot::channel();
        self.tx.send(cmd(reply)).await.map_err(|_| "the network has stopped".to_string())?;
        answer.await.map_err(|_| "the network has stopped".to_string())
    }

    /// Announces this node as a provider of a site's listings. Refreshed by the table until the node stops.
    pub async fn provide(&self, site: &str) -> Result<(), String> {
        self.ask(|r| Cmd::Provide(site::site_key(site), r)).await?
    }

    /// Finds a site's listings: its providers from the table, kept only if they count, at most one per identity,
    /// each asked for the site's listings.
    pub async fn find(&self, site: &str) -> Result<Found, String> {
        let providers = self.ask(|r| Cmd::Providers(site::site_key(site), r)).await?;
        let mut by_identity: Vec<(String, PeerId)> = Vec::new();
        for (id, p) in self.counted(providers, MAX_SOURCES).await {
            if !by_identity.iter().any(|(i, _)| *i == id) {
                by_identity.push((id, p));
            }
        }
        let fetched = futures::future::join_all(by_identity.into_iter().take(MAX_SOURCES).map(|(id, p)| async move { (id, self.fetch(p, site).await) })).await;
        let mut found = Found::default();
        let mut seen = HashSet::new();
        for (id, answer) in fetched {
            let Ok(listings) = answer else { continue };
            found.sources.push(id);
            found.listings.extend(kept(listings, site, &mut seen, MAX_LISTINGS - found.listings.len()));
        }
        found.checked = found.sources.len() >= self.sources;
        Ok(found)
    }

    /// The providers from a lookup that count, with the identity each runs under, met a few at a time and no more once
    /// `identities` distinct identities count. This node is never one of them.
    async fn counted(&self, providers: HashSet<PeerId>, identities: usize) -> Vec<(String, PeerId)> {
        let mut standings = futures::stream::iter(providers.into_iter().filter(|p| *p != self.peer_id).take(MAX_PROVIDERS))
            .map(|p| async move { (p, self.admit(p).await) })
            .buffer_unordered(ADMITTING);
        let mut counted = Vec::new();
        let mut distinct = HashSet::new();
        while let Some((p, s)) = standings.next().await {
            if let Standing::Counts(id) = s {
                distinct.insert(id.clone());
                counted.push((id, p));
            }
            if distinct.len() >= identities {
                break;
            }
        }
        counted
    }

    /// Announces this node as a provider of the body named `content_id` (R7.18). The record is refreshed every
    /// `provider_refresh` and lasts `provider_ttl` (an epoch and two, by default) until `stop_providing_body`. Whether
    /// the node may seed at all (it paid for the body, it isn't in light mode) is the node's to decide, not the table's.
    pub async fn provide_body(&self, content_id: &str) -> Result<(), String> {
        self.ask(|r| Cmd::Provide(body::body_key(content_id), r)).await?
    }

    /// Stops announcing this node as a provider of a body. Records already on other peers lapse at their expiry.
    pub async fn stop_providing_body(&self, content_id: &str) -> Result<(), String> {
        self.tx.send(Cmd::StopProviding(body::body_key(content_id))).await.map_err(|_| "the network has stopped".to_string())
    }

    /// Finds the providers of the body named `content_id`: those that count, at most `MAX_BODY_PROVIDERS`. Each
    /// identity's first node comes before any identity's second, so one identity running many nodes can't fill the
    /// list; its other nodes follow, as fallbacks for the same copy. This node is never in it.
    pub async fn find_body_providers(&self, content_id: &str) -> Result<Vec<PeerId>, String> {
        let providers = self.ask(|r| Cmd::Providers(body::body_key(content_id), r)).await?;
        let mut seen = HashSet::new();
        let (mut first, mut more) = (Vec::new(), Vec::new());
        for (id, p) in self.counted(providers, MAX_BODY_PROVIDERS).await {
            if seen.insert(id) {
                first.push(p);
            } else {
                more.push(p);
            }
        }
        first.extend(more);
        first.truncate(MAX_BODY_PROVIDERS);
        Ok(first)
    }

    /// Asks `peer` for the body named `content_id`, paying with `payment`, which the provider's node judges. The body
    /// comes back unchecked: the caller checks it against the content id in the signed listing before using or paying
    /// for it (R7.19).
    pub async fn fetch_body(&self, peer: PeerId, content_id: &str, payment: &[u8]) -> Result<Vec<u8>, FetchError> {
        let ask = BodyAsk { content_id: content_id.to_string(), payment: payment.to_vec() };
        ask.check().map_err(FetchError::Invalid)?;
        if peer == self.peer_id {
            return Err(FetchError::Invalid("a node doesn't fetch from itself".into()));
        }
        let mut answer = self.ask_body(peer, vec![], ask.clone()).await;
        // Not connected and no address for it: ask the table where it is, then try once more.
        if matches!(answer, Err(request_response::OutboundFailure::DialFailure)) {
            let addrs = self.ask(|r| Cmd::Locate(peer, r)).await.unwrap_or_default();
            if !addrs.is_empty() {
                answer = self.ask_body(peer, addrs, ask).await;
            }
        }
        match answer {
            Ok(BodyAnswer::Ok { body }) => Ok(body),
            Ok(BodyAnswer::Refused { reason }) => Err(FetchError::Refused(reason)),
            Err(request_response::OutboundFailure::Io(e)) if body::is_oversized(&e) => Err(FetchError::TooLarge),
            Err(e) => Err(FetchError::Unanswered(e.to_string())),
        }
    }

    async fn ask_body(&self, peer: PeerId, addrs: Vec<Multiaddr>, ask: BodyAsk) -> Result<BodyAnswer, request_response::OutboundFailure> {
        // The protocol times the ask out itself; this only covers a network that has stopped answering its handle.
        match tokio::time::timeout(BODY_TIMEOUT + Duration::from_secs(5), self.ask(|r| Cmd::FetchBody(peer, addrs, ask, r))).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(request_response::OutboundFailure::ConnectionClosed),
            Err(_) => Err(request_response::OutboundFailure::Timeout),
        }
    }

    /// Where a peer stands, meeting it first if need be.
    pub async fn admit(&self, peer: PeerId) -> Standing {
        let wait = Duration::from_secs(10);
        let first = tokio::time::timeout(wait, self.ask(|r| Cmd::Admit(peer, vec![], r))).await;
        match first {
            Ok(Ok(Standing::Unreachable)) | Err(_) => {}
            Ok(Ok(s)) => return s,
            Ok(Err(_)) => return Standing::Unreachable,
        }
        // No address for it yet: ask the table where it is, then try once more.
        let addrs = self.ask(|r| Cmd::Locate(peer, r)).await.unwrap_or_default();
        if addrs.is_empty() {
            return Standing::Unreachable;
        }
        match tokio::time::timeout(wait, self.ask(|r| Cmd::Admit(peer, addrs, r))).await {
            Ok(Ok(s)) => s,
            _ => Standing::Unreachable,
        }
    }

    async fn fetch(&self, peer: PeerId, site: &str) -> Result<Vec<Listing>, String> {
        let site = site.to_string();
        tokio::time::timeout(Duration::from_secs(15), self.ask(|r| Cmd::Fetch(peer, site, r)))
            .await
            .map_err(|_| "the provider didn't answer".to_string())??
    }

    pub async fn dial(&self, addr: Multiaddr) -> Result<(), String> {
        self.tx.send(Cmd::Dial(None, vec![addr])).await.map_err(|_| "the network has stopped".to_string())
    }

    /// Dials a known peer at any of its addresses, one attempt for all of them.
    async fn dial_peer(&self, peer: PeerId, addrs: Vec<Multiaddr>) {
        let _ = self.tx.send(Cmd::Dial(Some(peer), addrs)).await;
    }

    /// The peers in the routing table, with their addresses.
    pub async fn table(&self) -> Vec<(PeerId, Vec<Multiaddr>)> {
        self.ask(Cmd::Table).await.unwrap_or_default()
    }

    pub async fn listening(&self) -> Vec<Multiaddr> {
        self.ask(Cmd::Listening).await.unwrap_or_default()
    }

    /// The addresses the node should publish for others to dial: with `announce_listen`, every address it listens on;
    /// otherwise those `reach::published` keeps from what the owner named, what peers confirmed and its interfaces.
    pub async fn published(&self) -> Vec<Multiaddr> {
        self.ask(Cmd::Published).await.unwrap_or_default()
    }

    pub async fn save(&self) {
        let _ = self.tx.send(Cmd::Save).await;
    }
}

/// The listings one provider's answer adds to a lookup: only for the site asked about (anything else it sends is
/// dropped), each naming an entry id the chain could hold, none already taken, at most `MAX_LISTINGS_PER_SOURCE` and
/// at most `room`.
fn kept(listings: Vec<Listing>, site: &str, seen: &mut HashSet<String>, room: usize) -> Vec<Listing> {
    let entry_id = |id: &str| id.strip_prefix("0x").is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    listings
        .into_iter()
        .filter(|l| l.site == site && entry_id(&l.entry_id))
        .filter(|l| seen.insert(l.entry_id.to_ascii_lowercase()))
        .take(MAX_LISTINGS_PER_SOURCE.min(room))
        .collect()
}

/// Holds a provider record from a peer not yet judged, within the bounds; a record past them is dropped.
fn hold(held: &mut HashMap<PeerId, Vec<ProviderRecord>>, peer: PeerId, rec: ProviderRecord) {
    if !held.contains_key(&peer) && held.len() >= MAX_HELD_PEERS {
        return;
    }
    let recs = held.entry(peer).or_default();
    if recs.len() < MAX_HELD_PER_PEER {
        recs.push(rec);
    }
}

/// First contact: the saved routing table first, the registry's seeds only if none of those peers counts any more,
/// then a lookup of the node's own ID, which fills its buckets. Repeated, with a save, every ten minutes.
async fn join<R: Registry>(net: Net, registry: Arc<R>, saved: Option<PathBuf>) {
    for (peer, addrs) in saved.as_deref().map(load_table).unwrap_or_default() {
        net.dial_peer(peer, addrs).await;
    }
    tokio::time::sleep(Duration::from_secs(3)).await;
    if net.table().await.is_empty() {
        let mut seeds: HashMap<PeerId, Vec<Multiaddr>> = HashMap::new();
        for (peer, addr) in registry.seeds().await {
            if peer != net.peer_id {
                seeds.entry(peer).or_default().push(addr);
            }
        }
        for (peer, addrs) in seeds {
            net.dial_peer(peer, addrs).await;
        }
    }
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        if !net.table().await.is_empty() {
            let _ = net.tx.send(Cmd::Bootstrap).await;
            break;
        }
    }
    loop {
        tokio::time::sleep(Duration::from_secs(600)).await;
        let _ = net.tx.send(Cmd::Bootstrap).await;
        net.save().await;
    }
}

#[derive(Serialize, Deserialize)]
struct SavedPeer {
    peer: String,
    addrs: Vec<String>,
}

fn load_table(path: &std::path::Path) -> Vec<(PeerId, Vec<Multiaddr>)> {
    let Ok(text) = std::fs::read_to_string(path) else { return vec![] };
    let saved: Vec<SavedPeer> = serde_json::from_str(&text).unwrap_or_default();
    saved
        .into_iter()
        .filter_map(|s| Some((s.peer.parse().ok()?, s.addrs.iter().filter_map(|a| a.parse().ok()).collect())))
        .collect()
}

fn save_table(path: &std::path::Path, table: &[(PeerId, Vec<Multiaddr>)]) {
    let saved: Vec<SavedPeer> = table.iter().map(|(p, a)| SavedPeer { peer: p.to_string(), addrs: a.iter().map(|a| a.to_string()).collect() }).collect();
    if let Ok(text) = serde_json::to_string_pretty(&saved) {
        let _ = std::fs::write(path, text);
    }
}

struct State {
    claim: Claim,
    rules: Rules,
    admission_ttl: Duration,
    refusal_ttl: Duration,
    announce_listen: bool,
    announce: Vec<Multiaddr>,
    serve: Serve,
    nat: Nat,
    /// Peers that offer to relay for others, from Identify.
    hop: HashSet<PeerId>,
    /// Relays this node holds a reservation on, by the listener that holds it.
    relays: HashMap<PeerId, ListenerId>,
    kad_proto: StreamProtocol,
    saved: Option<PathBuf>,
    min_peer: Option<semver::Version>,
    admitted: HashMap<PeerId, (String, Instant)>,
    refused: HashMap<PeerId, Instant>,
    /// Peers asked who they are and not yet judged.
    asking: HashSet<PeerId>,
    /// Addresses of peers that serve the table, from Identify.
    routable: HashMap<PeerId, Vec<Multiaddr>>,
    /// Provider records from peers not yet judged.
    held: HashMap<PeerId, Vec<ProviderRecord>>,
    waiting: HashMap<PeerId, Vec<oneshot::Sender<Standing>>>,
    providing: HashMap<QueryId, oneshot::Sender<Result<(), String>>>,
    finding: HashMap<QueryId, (HashSet<PeerId>, oneshot::Sender<HashSet<PeerId>>)>,
    locating: HashMap<QueryId, (PeerId, oneshot::Sender<Vec<Multiaddr>>)>,
    fetching: HashMap<OutboundRequestId, oneshot::Sender<Result<Vec<Listing>, String>>>,
    fetching_bodies: HashMap<OutboundRequestId, oneshot::Sender<Result<BodyAnswer, request_response::OutboundFailure>>>,
    /// Listings requests being answered now.
    answering: usize,
    /// Body asks being answered now, and how often each peer may ask.
    answering_bodies: usize,
    body_rate: PerPeer,
}

impl State {
    fn new(cfg: &Config, kad_proto: StreamProtocol) -> State {
        State {
            claim: cfg.claim.clone(),
            rules: cfg.rules,
            admission_ttl: cfg.admission_ttl,
            refusal_ttl: cfg.refusal_ttl,
            announce_listen: cfg.announce_listen,
            announce: cfg.announce.clone(),
            serve: cfg.serve,
            nat: Nat::Unknown,
            hop: HashSet::new(),
            relays: HashMap::new(),
            kad_proto,
            saved: cfg.saved.clone(),
            min_peer: cfg.min_peer_version.as_deref().and_then(|v| semver::Version::parse(v).ok()),
            admitted: HashMap::new(),
            refused: HashMap::new(),
            asking: HashSet::new(),
            routable: HashMap::new(),
            held: HashMap::new(),
            waiting: HashMap::new(),
            providing: HashMap::new(),
            finding: HashMap::new(),
            locating: HashMap::new(),
            fetching: HashMap::new(),
            fetching_bodies: HashMap::new(),
            answering: 0,
            answering_bodies: 0,
            body_rate: PerPeer::new(BODY_RATE),
        }
    }

    fn standing(&self, peer: &PeerId) -> Option<Standing> {
        if let Some((id, at)) = self.admitted.get(peer) {
            if at.elapsed() < self.admission_ttl {
                return Some(Standing::Counts(id.clone()));
            }
        }
        match self.refused.get(peer) {
            Some(at) if at.elapsed() < self.refusal_ttl => Some(Standing::Refused),
            _ => None,
        }
    }

    fn tell(&mut self, peer: &PeerId, s: Standing) {
        for w in self.waiting.remove(peer).unwrap_or_default() {
            let _ = w.send(s.clone());
        }
    }

    /// Whether others can reach the node directly: AutoNAT found so, or its addresses are taken as reachable.
    fn reachable(&self) -> bool {
        self.announce_listen || !self.announce.is_empty() || self.nat == Nat::Public
    }
}

/// Sets what the node does for others from whether they reach it: it serves the table (unless told which to do) and
/// relays only while reachable, and holds relay reservations only while AutoNAT finds it can't be reached.
fn serve_as(swarm: &mut Swarm<Behaviour>, st: &State) {
    let serves = match st.serve {
        Serve::Server => true,
        Serve::Client => false,
        Serve::Auto => st.reachable(),
    };
    let b = swarm.behaviour_mut();
    b.kad.set_mode(Some(if serves { Mode::Server } else { Mode::Client }));
    // A node in light mode relays for nobody, and one found unreachable from outside can't.
    let relays = st.nat == Nat::Public && st.serve != Serve::Client;
    b.relay.set_status(Some(if relays { relay::Status::Enable } else { relay::Status::Disable }));
}

/// Whether the node should hold relay reservations: AutoNAT tried and nobody could dial it, and no address it has is
/// otherwise taken as reachable.
fn needs_relay(st: &State) -> bool {
    st.nat == Nat::Private && !st.reachable()
}

/// Takes reservations on admitted peers that relay, up to `MAX_RELAYS`, while the node needs them; drops them once it
/// doesn't. A relay is reached at an address another machine could dial, so the relayed address it gives is too.
fn relay_through(swarm: &mut Swarm<Behaviour>, st: &mut State) {
    if !needs_relay(st) {
        for (_, l) in st.relays.drain() {
            swarm.remove_listener(l);
        }
        return;
    }
    let candidates: Vec<PeerId> = st
        .hop
        .iter()
        .filter(|p| !st.relays.contains_key(p) && swarm.is_connected(p) && matches!(st.standing(p), Some(Standing::Counts(_))))
        .copied()
        .collect();
    for peer in candidates {
        if st.relays.len() >= MAX_RELAYS {
            break;
        }
        let direct = |a: &&Multiaddr| reach::dialable(a) && !a.iter().any(|p| p == Protocol::P2pCircuit);
        let Some(addr) = st.routable.get(&peer).and_then(|addrs| addrs.iter().find(direct)).cloned() else { continue };
        if let Ok(l) = swarm.listen_on(addr.with(Protocol::P2p(peer)).with(Protocol::P2pCircuit)) {
            st.relays.insert(peer, l);
        }
    }
}

fn ask_who(swarm: &mut Swarm<Behaviour>, st: &mut State, peer: PeerId) {
    if st.asking.insert(peer) {
        swarm.behaviour_mut().hello.send_request(&peer, Hello {});
    }
}

/// A peer's release, as Identify told it (`unbrowse/<version>`), is older than `min`, or it didn't say.
fn too_old(agent: &str, min: Option<&semver::Version>) -> bool {
    let Some(min) = min else { return false };
    agent.strip_prefix("unbrowse/").and_then(|v| semver::Version::parse(v).ok()).is_none_or(|v| &v < min)
}

fn into_table(swarm: &mut Swarm<Behaviour>, st: &State, peer: &PeerId) {
    for a in st.routable.get(peer).cloned().unwrap_or_default() {
        swarm.behaviour_mut().kad.add_address(peer, a);
    }
}

#[allow(clippy::too_many_arguments)]
async fn run<R: Registry, L: Listings, B: Bodies>(
    mut swarm: Swarm<Behaviour>,
    mut st: State,
    registry: Arc<R>,
    listings: Arc<L>,
    bodies: Arc<B>,
    mut rx: mpsc::Receiver<Cmd>,
    itx: mpsc::UnboundedSender<Inner>,
    mut irx: mpsc::UnboundedReceiver<Inner>,
) {
    loop {
        tokio::select! {
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { break };
                command(&mut swarm, &mut st, cmd);
            }
            Some(inner) = irx.recv() => match inner {
                Inner::Judged(peer, claim, verdict) => judged(&mut swarm, &mut st, peer, claim, verdict),
                Inner::Answer(channel, ls) => {
                    st.answering = st.answering.saturating_sub(1);
                    let _ = swarm.behaviour_mut().listings.send_response(channel, ListingsAnswer { listings: ls });
                }
                Inner::Body(channel, answer) => {
                    st.answering_bodies = st.answering_bodies.saturating_sub(1);
                    let _ = swarm.behaviour_mut().body.send_response(channel, answer);
                }
            },
            event = swarm.select_next_some() => event_of(&mut swarm, &mut st, &registry, &listings, &bodies, &itx, event),
        }
    }
}

fn command(swarm: &mut Swarm<Behaviour>, st: &mut State, cmd: Cmd) {
    let kad = &mut swarm.behaviour_mut().kad;
    match cmd {
        Cmd::Provide(key, reply) => match kad.start_providing(key) {
            Ok(q) => {
                st.providing.insert(q, reply);
            }
            Err(e) => {
                let _ = reply.send(Err(e.to_string()));
            }
        },
        Cmd::StopProviding(key) => kad.stop_providing(&key),
        Cmd::Providers(key, reply) => {
            let q = kad.get_providers(key);
            st.finding.insert(q, (HashSet::new(), reply));
        }
        Cmd::Locate(peer, reply) => {
            let q = kad.get_closest_peers(peer);
            st.locating.insert(q, (peer, reply));
        }
        Cmd::Admit(peer, addrs, reply) => {
            if let Some(s) = st.standing(&peer) {
                let _ = reply.send(s);
                return;
            }
            st.waiting.entry(peer).or_default().push(reply);
            if swarm.is_connected(&peer) {
                ask_who(swarm, st, peer);
            } else if swarm.dial(DialOpts::peer_id(peer).addresses(addrs).extend_addresses_through_behaviour().build()).is_err() {
                st.tell(&peer, Standing::Unreachable);
            }
        }
        Cmd::Fetch(peer, site, reply) => {
            let id = swarm.behaviour_mut().listings.send_request(&peer, ListingsAsk { site });
            st.fetching.insert(id, reply);
        }
        Cmd::FetchBody(peer, addrs, ask, reply) => {
            for a in addrs {
                swarm.add_peer_address(peer, a);
            }
            let id = swarm.behaviour_mut().body.send_request(&peer, ask);
            st.fetching_bodies.insert(id, reply);
        }
        Cmd::Dial(peer, addrs) => {
            let _ = match peer {
                // A connected peer isn't dialled again: AutoNAT takes any failed dial to a peer it is dialling back,
                // a refused one included, as the dial-back failing.
                Some(p) if swarm.is_connected(&p) => Ok(()),
                Some(p) => swarm.dial(DialOpts::peer_id(p).condition(PeerCondition::Disconnected).addresses(addrs).build()),
                None => addrs.into_iter().try_for_each(|a| swarm.dial(a)),
            };
        }
        Cmd::Table(reply) => {
            let _ = reply.send(table_of(swarm));
        }
        Cmd::Listening(reply) => {
            let _ = reply.send(swarm.listeners().cloned().collect());
        }
        Cmd::Published(reply) => {
            let listening: Vec<Multiaddr> = swarm.listeners().cloned().collect();
            let addrs = if st.announce_listen {
                st.announce.iter().chain(&listening).cloned().fold(Vec::new(), |mut out, a| {
                    if !out.contains(&a) {
                        out.push(a);
                    }
                    out
                })
            } else {
                let confirmed: Vec<Multiaddr> = swarm.external_addresses().cloned().collect();
                reach::published(&st.announce, &confirmed, &listening)
            };
            let _ = reply.send(addrs);
        }
        Cmd::Bootstrap => {
            let _ = swarm.behaviour_mut().kad.bootstrap();
        }
        Cmd::Save => {
            if let Some(path) = st.saved.clone() {
                save_table(&path, &table_of(swarm));
            }
        }
    }
}

fn table_of(swarm: &mut Swarm<Behaviour>) -> Vec<(PeerId, Vec<Multiaddr>)> {
    let mut out = Vec::new();
    for bucket in swarm.behaviour_mut().kad.kbuckets() {
        for e in bucket.iter() {
            out.push((*e.node.key.preimage(), e.node.value.iter().cloned().collect()));
        }
    }
    out
}

fn judged(swarm: &mut Swarm<Behaviour>, st: &mut State, peer: PeerId, claim: Claim, verdict: Result<(), Refusal>) {
    st.asking.remove(&peer);
    match verdict {
        Ok(()) => {
            st.admitted.insert(peer, (claim.identity.clone(), Instant::now()));
            st.refused.remove(&peer);
            into_table(swarm, st, &peer);
            for rec in st.held.remove(&peer).unwrap_or_default() {
                let _ = swarm.behaviour_mut().kad.store_mut().add_provider(rec);
            }
            st.tell(&peer, Standing::Counts(claim.identity));
            relay_through(swarm, st);
        }
        Err(_) => {
            st.refused.insert(peer, Instant::now());
            st.admitted.remove(&peer);
            st.held.remove(&peer);
            swarm.behaviour_mut().kad.remove_peer(&peer);
            st.tell(&peer, Standing::Refused);
        }
    }
}

fn event_of<R: Registry, L: Listings, B: Bodies>(
    swarm: &mut Swarm<Behaviour>,
    st: &mut State,
    registry: &Arc<R>,
    listings: &Arc<L>,
    bodies: &Arc<B>,
    itx: &mpsc::UnboundedSender<Inner>,
    event: SwarmEvent<BehaviourEvent>,
) {
    match event {
        SwarmEvent::NewListenAddr { address, .. } => {
            if st.announce_listen {
                swarm.add_external_address(address);
            }
        }
        SwarmEvent::ConnectionEstablished { peer_id, .. } => {
            if st.standing(&peer_id).is_none() {
                ask_who(swarm, st, peer_id);
            }
        }
        // A peer gone before it was judged takes the records held for it. A relay is one only while connected.
        SwarmEvent::ConnectionClosed { peer_id, num_established: 0, .. } => {
            st.hop.remove(&peer_id);
            if st.standing(&peer_id).is_none() {
                st.held.remove(&peer_id);
            }
        }
        SwarmEvent::OutgoingConnectionError { peer_id: Some(peer), .. } => {
            if !swarm.is_connected(&peer) && !st.asking.contains(&peer) {
                st.tell(&peer, Standing::Unreachable);
            }
        }
        SwarmEvent::Behaviour(BehaviourEvent::Identify(identify::Event::Received { peer_id, info, .. })) => {
            // A peer older than the network takes is refused: a change older nodes can't mix with reaches the
            // network as they update, and none stays behind on it.
            if too_old(&info.agent_version, st.min_peer.as_ref()) {
                st.refused.insert(peer_id, Instant::now());
                st.routable.remove(&peer_id);
                swarm.behaviour_mut().kad.remove_peer(&peer_id);
                st.tell(&peer_id, Standing::Refused);
                let _ = swarm.disconnect_peer_id(peer_id);
            } else {
                // A peer's loopback address is this machine, not the peer, unless the network shares one machine.
                let addrs: Vec<Multiaddr> =
                    info.listen_addrs.into_iter().filter(|a| st.announce_listen || reach::dialable(a)).collect();
                if info.protocols.contains(&relay::HOP_PROTOCOL_NAME) {
                    st.hop.insert(peer_id);
                } else {
                    st.hop.remove(&peer_id);
                }
                // Only a peer that serves the table belongs in a routing table; Identify says whether it does. It
                // says again when the peer starts or stops serving.
                if info.protocols.contains(&st.kad_proto) && !addrs.is_empty() {
                    st.routable.insert(peer_id, addrs);
                    if matches!(st.standing(&peer_id), Some(Standing::Counts(_))) {
                        into_table(swarm, st, &peer_id);
                    }
                } else if st.routable.remove(&peer_id).is_some() {
                    swarm.behaviour_mut().kad.remove_peer(&peer_id);
                }
                relay_through(swarm, st);
            }
        }
        SwarmEvent::Behaviour(BehaviourEvent::Autonat(autonat::Event::StatusChanged { new, .. })) => {
            st.nat = match new {
                autonat::NatStatus::Public(_) => Nat::Public,
                autonat::NatStatus::Private => Nat::Private,
                autonat::NatStatus::Unknown => Nat::Unknown,
            };
            // An address a peer once dialed back that nobody reaches now is no longer published. A relayed address
            // goes with its reservation, and one the owner named stays.
            if st.nat != Nat::Public && !st.announce_listen {
                let stale: Vec<Multiaddr> = swarm
                    .external_addresses()
                    .filter(|a| !st.announce.contains(a) && !a.iter().any(|p| p == Protocol::P2pCircuit))
                    .cloned()
                    .collect();
                for a in stale {
                    swarm.remove_external_address(&a);
                }
            }
            serve_as(swarm, st);
            relay_through(swarm, st);
        }
        SwarmEvent::ListenerClosed { listener_id, .. } => {
            st.relays.retain(|_, l| *l != listener_id);
        }
        SwarmEvent::Behaviour(BehaviourEvent::Hello(request_response::Event::Message { peer, message, .. })) => match message {
            request_response::Message::Request { channel, .. } => {
                let _ = swarm.behaviour_mut().hello.send_response(channel, st.claim.clone());
            }
            request_response::Message::Response { response: claim, .. } => {
                let (registry, itx, rules) = (registry.clone(), itx.clone(), st.rules);
                tokio::spawn(async move {
                    let identity = registry.identity(&claim.identity).await;
                    let verdict = admission::admit(&peer, &claim, identity.as_ref(), rules);
                    let _ = itx.send(Inner::Judged(peer, claim, verdict));
                });
            }
        },
        SwarmEvent::Behaviour(BehaviourEvent::Hello(request_response::Event::OutboundFailure { peer, .. })) => {
            st.asking.remove(&peer);
            // Never judged, so nothing it sent is kept.
            st.held.remove(&peer);
            st.tell(&peer, Standing::Unreachable);
        }
        SwarmEvent::Behaviour(BehaviourEvent::Listings(request_response::Event::Message { message, .. })) => match message {
            request_response::Message::Request { request, channel, .. } => {
                // Past the bound the request is dropped: the asker hears nothing and may ask again.
                if st.answering >= MAX_ANSWERING {
                    return;
                }
                st.answering += 1;
                let (listings, itx) = (listings.clone(), itx.clone());
                tokio::spawn(async move {
                    let ls = listings.site(&request.site).await;
                    let _ = itx.send(Inner::Answer(channel, ls));
                });
            }
            request_response::Message::Response { request_id, response } => {
                if let Some(reply) = st.fetching.remove(&request_id) {
                    let _ = reply.send(Ok(response.listings));
                }
            }
        },
        SwarmEvent::Behaviour(BehaviourEvent::Listings(request_response::Event::OutboundFailure { request_id, error, .. })) => {
            if let Some(reply) = st.fetching.remove(&request_id) {
                let _ = reply.send(Err(error.to_string()));
            }
        }
        SwarmEvent::Behaviour(BehaviourEvent::Body(request_response::Event::Message { peer, message, .. })) => match message {
            request_response::Message::Request { request, channel, .. } => {
                // A peer past its rate, or a node already answering as many as it will, hears so at once: a refusal
                // costs a byte and tells the caller to try another provider.
                let busy = if !st.body_rate.take(peer, Instant::now()) {
                    Some("too many asks from this peer; ask again later")
                } else if st.answering_bodies >= MAX_ANSWERING {
                    Some("too many asks at once; ask again later")
                } else {
                    None
                };
                if let Some(reason) = busy {
                    let _ = swarm.behaviour_mut().body.send_response(channel, BodyAnswer::refused(reason));
                    return;
                }
                st.answering_bodies += 1;
                let (bodies, itx) = (bodies.clone(), itx.clone());
                tokio::spawn(async move {
                    let served = tokio::time::timeout(SERVE_TIMEOUT, bodies.serve(peer, &request.content_id, &request.payment))
                        .await
                        .unwrap_or_else(|_| Err("the node didn't find the body in time".into()));
                    let _ = itx.send(Inner::Body(channel, BodyAnswer::of(served)));
                });
            }
            request_response::Message::Response { request_id, response } => {
                if let Some(reply) = st.fetching_bodies.remove(&request_id) {
                    let _ = reply.send(Ok(response));
                }
            }
        },
        SwarmEvent::Behaviour(BehaviourEvent::Body(request_response::Event::OutboundFailure { request_id, error, .. })) => {
            if let Some(reply) = st.fetching_bodies.remove(&request_id) {
                let _ = reply.send(Err(error));
            }
        }
        SwarmEvent::Behaviour(BehaviourEvent::Kad(e)) => kad_event(swarm, st, e),
        _ => {}
    }
}

fn kad_event(swarm: &mut Swarm<Behaviour>, st: &mut State, e: kad::Event) {
    match e {
        kad::Event::InboundRequest { request: kad::InboundRequest::AddProvider { record: Some(rec) } } => {
            let peer = rec.provider;
            match st.standing(&peer) {
                Some(Standing::Counts(_)) => {
                    let _ = swarm.behaviour_mut().kad.store_mut().add_provider(rec);
                }
                Some(_) => {}
                None => {
                    hold(&mut st.held, peer, rec);
                    if swarm.is_connected(&peer) {
                        ask_who(swarm, st, peer);
                    }
                }
            }
        }
        kad::Event::OutboundQueryProgressed { id, result, step, .. } => match result {
            QueryResult::StartProviding(r) => {
                if let Some(reply) = st.providing.remove(&id) {
                    let _ = reply.send(r.map(|_| ()).map_err(|e| e.to_string()));
                }
            }
            QueryResult::GetProviders(r) => {
                let done = match r {
                    Ok(GetProvidersOk::FoundProviders { providers, .. }) => match st.finding.get_mut(&id) {
                        // Enough providers ends the lookup: the answering peers can name more, never make it take them.
                        Some((found, _)) => {
                            found.extend(providers.into_iter().take(MAX_PROVIDERS.saturating_sub(found.len())));
                            step.last || found.len() >= MAX_PROVIDERS
                        }
                        None => step.last,
                    },
                    _ => true,
                };
                if done {
                    if let Some((found, reply)) = st.finding.remove(&id) {
                        let _ = reply.send(found);
                    }
                    if let Some(mut q) = swarm.behaviour_mut().kad.query_mut(&id) {
                        q.finish();
                    }
                }
            }
            QueryResult::GetClosestPeers(r) => {
                if let Some((target, reply)) = st.locating.remove(&id) {
                    let addrs = r.ok().and_then(|ok| ok.peers.into_iter().find(|p| p.peer_id == target)).map(|p| p.addrs).unwrap_or_default();
                    let _ = reply.send(addrs);
                }
            }
            _ => {}
        },
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(id: &str, site: &str) -> Listing {
        Listing { entry_id: id.into(), site: site.into(), description: String::new(), contributor: "0xc".into(), fee: 1.0, signed: None }
    }

    #[test]
    fn a_providers_answer_adds_bounded_listings_once_each() {
        let id = |n: usize| format!("0x{n:064x}");
        let mut seen = HashSet::new();
        let answer: Vec<_> = (0..1000).map(|n| listing(&id(n % 40), "example.com")).collect();
        let got = kept(answer, "example.com", &mut seen, MAX_LISTINGS);
        assert_eq!(got.len(), MAX_LISTINGS_PER_SOURCE, "one provider's share");
        let ids: HashSet<_> = got.iter().map(|l| l.entry_id.clone()).collect();
        assert_eq!(ids.len(), got.len(), "each entry once");
        // Another site's, or an id the chain can't hold, is dropped; one already taken isn't taken again.
        let more = vec![listing(&id(1), "example.com"), listing(&id(99), "other.example"), listing("route-1", "example.com"), listing(&id(500), "example.com")];
        assert_eq!(kept(more, "example.com", &mut seen, 1).iter().map(|l| l.entry_id.clone()).collect::<Vec<_>>(), [id(500)]);
        assert!(kept(vec![listing(&id(501), "example.com")], "example.com", &mut seen, 0).is_empty(), "no room left");
    }

    #[test]
    fn records_held_for_unjudged_peers_are_bounded() {
        let mut held = HashMap::new();
        let rec = |peer: PeerId| ProviderRecord::new(RecordKey::new(&b"site"), peer, vec![]);
        let one = PeerId::random();
        for _ in 0..(MAX_HELD_PER_PEER * 3) {
            hold(&mut held, one, rec(one));
        }
        assert_eq!(held[&one].len(), MAX_HELD_PER_PEER);
        for _ in 0..(MAX_HELD_PEERS * 2) {
            let p = PeerId::random();
            hold(&mut held, p, rec(p));
        }
        assert_eq!(held.len(), MAX_HELD_PEERS);
    }

    /// A peer is refused when it is older than the network takes, or doesn't say which release it is; with no
    /// minimum, every release is taken.
    #[test]
    fn a_peer_older_than_the_network_takes_is_refused() {
        let min = semver::Version::parse("13.2.0").unwrap();
        assert!(!too_old("unbrowse/13.2.0", Some(&min)));
        assert!(!too_old("unbrowse/14.0.0", Some(&min)));
        assert!(too_old("unbrowse/13.1.9", Some(&min)));
        assert!(too_old("rust-libp2p/0.47.0", Some(&min)));
        assert!(!too_old("rust-libp2p/0.47.0", None));
    }
}
