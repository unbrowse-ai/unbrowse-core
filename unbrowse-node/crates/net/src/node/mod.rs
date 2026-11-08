//! The running network: one libp2p swarm per node, and a handle the node talks to it through.
//!
//! The swarm speaks eight protocols on every connection: Kademlia under Unbrowse's own name, so it never joins the
//! public IPFS table; Identify, which swaps listen addresses and says whether a peer serves the table; `hello`, where
//! each side names the identity it runs under; `listings`, where a seeker asks a provider for a site's listings;
//! `body`, where a caller asks a provider for a route's body by content id, paying for it (see `body`); `tower`,
//! where a node hands a peer the lines it would have claimed, for the peer to claim if it doesn't (see `tower`);
//! `leaving`, where a node that stops says so, signed, to the peers that may hold its records; and ping, which tells a
//! peer that answers from one that has gone.
//! The routing table takes peers only by hand (`BucketInserts::Manual`) and provider records only through the node
//! (`StoreInserts::FilterBoth`), so both pass the admission check first.
//!
//! Every dial the node makes to meet a peer opens a port of its own (`allocate_new_port`), and so does every dial the
//! table and the request protocols make on their own (`dial::OwnPort`). libp2p otherwise dials from
//! the port the node listens on, and two nodes that dial each other at the same moment then open one TCP connection
//! from both ends at once, which both sides take as theirs to secure and neither can: the dials fail on both sides.
//! Nodes that boot together read the registry on the same schedule and dial each other at the same moment on every
//! retry, so they would never meet. With ports of their own, the two dials are two connections, and both succeed.
//! Identify still learns the address a peer sees the node at: it puts the listening port in place of the new one.
//!
//! A node that goes offline stops being found, the way BitTorrent's peers do (BEP 5): its provider records live an
//! hour and it announces them again every 20 minutes, so a node that crashed drops out within the hour; one that stops
//! cleanly withdraws at once (`Net::stop`); lookups try the providers connected now first and dial the rest together
//! with a short timeout (`counted`), so one that has gone costs a lookup that timeout, not a queue of them; and the
//! routing table pings a peer silent past `check_after` and drops it if it doesn't answer (`check_table`).
//!
//! What the node does for its peers is bounded per peer (`budget`, R7.18, R7.26): each peer has a token bucket per
//! protocol, for the listings and bodies it asks for and the Kademlia streams it opens, and a peer past it is refused at
//! once, never left to time out. Listings and bodies are answered in a few slots at a time; when they are all taken,
//! the next free one goes to the peers that pay this node for bodies, and one is kept for a newcomer, as BitTorrent
//! unchokes the peers that reciprocate and gives a stranger a turn.
//!
//! Change notices travel by gossipsub (`changes`): a node watches the sites whose routes it keeps or serves, meets the
//! nodes that provide each one so it is on the site's topic with them, and reads a notice only once its source counts.
//! A notice makes the node read the chain again; it changes nothing by itself.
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
use libp2p::request_response::{self, OutboundRequestId, ResponseChannel};
use libp2p::swarm::dial_opts::{DialOpts, PeerCondition};
use libp2p::swarm::{NetworkBehaviour, SwarmEvent};
use libp2p::identity::PublicKey;
use libp2p::gossipsub::{self, MessageAcceptance, MessageAuthenticity, MessageId};
use libp2p::{autonat, dcutr, identify, noise, ping, relay, tcp, yamux, Multiaddr, PeerId, StreamProtocol, Swarm};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};

use crate::admission::{self, Claim, Refusal, Registry, Rules};
use crate::body::{self, BodyAnswer, BodyAsk, BodyCodec, Bodies, FetchError, NoBodies, BODY_TIMEOUT, MAX_BODY_PROVIDERS, SERVE_TIMEOUT};
use crate::dial::OwnPort;
use crate::budget::{self, Asked, Budget, Gated, KadGate, Payers, PerPeer, Slot, Slots, BODY_RATE, LISTINGS_RATE, SLOT_WAIT, STRANGERS_BODIES, STRANGERS_LISTINGS};
use crate::changes::{self, Change, Heard};
use crate::tower::{self, Desk, HandError, NoTowers, TowerAnswer, TowerCodec, Towers, TOWER_TIMEOUT};
use crate::wire::{self, Speaks};
use crate::{reach, site};

mod leaving;
mod peers;
mod swarm;
use leaving::*;
use peers::*;
use swarm::*;

/// The table's protocol name. A private name keeps Unbrowse peers in their own table.
pub const KAD_PROTOCOL: &str = "/unbrowse/kad/1.0.0";
const IDENTIFY_PROTOCOL: &str = "/unbrowse/id/1.0.0";
/// What a leaving notice's signature covers starts with this, so no signature made for anything else reads as one.
const LEAVING_DOMAIN: &[u8] = b"unbrowse/leaving/1";
/// How far a leaving notice's time may be from the reader's clock. One older is a goodbye from another time.
const LEAVING_SKEW: u64 = 300;
/// Peers a stopping node tells it is leaving, at most.
const MAX_GOODBYES: usize = 64;
/// How long a lookup asks the table where a provider it has no address for is.
const LOCATE_WAIT: Duration = Duration::from_secs(5);
/// Providers whose listings one lookup fetches, at most.
const MAX_SOURCES: usize = 8;
/// Providers one lookup takes from the table and may try to meet, at most: the peers answering a lookup choose who
/// they name, so how much meeting a lookup does is set here, not by them.
const MAX_PROVIDERS: usize = 4 * MAX_SOURCES;
/// Providers met at once: enough that those not connected now are dialled together, so a provider that has gone costs
/// a lookup one connect timeout, not one each.
const ADMITTING: usize = 16;
/// Listings taken from one provider's answer, and from one lookup's answers together, at most.
const MAX_LISTINGS_PER_SOURCE: usize = 32;
const MAX_LISTINGS: usize = 64;
/// The most bytes a listings answer, and a listings or hello request, may hold.
const MAX_ANSWER_BYTES: u64 = 256 * 1024;
const MAX_ASK_BYTES: u64 = 4 * 1024;
/// Streams of one protocol one connection carries at once. Listings and bodies are answered in `Config::slots`, which
/// bound them across connections; this bounds the rest.
const MAX_ANSWERING: usize = 16;
/// Provider records held for a peer not yet judged, and peers held for, at most. Past either, a record is dropped:
/// the peer announces again once it counts.
const MAX_HELD_PER_PEER: usize = 64;
const MAX_HELD_PEERS: usize = 256;
/// Relays a node others can't reach holds reservations on at once.
const MAX_RELAYS: usize = 2;
/// How soon a node that knows nobody tries its saved peers and the registry's seeds again, at first and at most: a
/// node that booted with others, before any of them had said where it is, finds them once they have.
const JOIN_RETRY: Duration = Duration::from_secs(3);
const JOIN_RETRY_MAX: Duration = Duration::from_secs(120);
/// How often a node that has joined looks itself up again, once its early repeats are done (`join`).
const BOOTSTRAP_EVERY: Duration = Duration::from_secs(600);
/// How soon a peer whose identity couldn't be read is asked again, at first and at most.
const UNREAD_RETRY: Duration = Duration::from_secs(5);
const UNREAD_RETRY_MAX: Duration = Duration::from_secs(300);
/// How long a peer the registry doesn't list yet stays turned away, at first and at most, before it is asked again
/// while still connected. A node meets others before its metadata lands (its network starts first), so "not listed"
/// is often "not listed yet": it stands seconds, rising to minutes, never as long as a refusal the registry made.
const UNLISTED_RETRY: Duration = Duration::from_secs(3);
const UNLISTED_RETRY_MAX: Duration = Duration::from_secs(300);
/// How soon after a peer is first admitted the node announces again what it provides, so admissions that come
/// together are one announcement.
const REANNOUNCE_AFTER: Duration = Duration::from_secs(2);
/// How often a node whose table is small announces again what it provides. A young network's peers turn each other
/// away and drop each other's records while they join; the table's own refresh is a day away.
const REANNOUNCE_EVERY: Duration = Duration::from_secs(300);
/// How often a node looks again for the nodes on a watched site's topic, for each site it has none connected on, and
/// how many sites a look covers at most. A site's providers are found through the table and met; once connected,
/// gossipsub swaps what each watches.
const WATCH_EVERY: Duration = Duration::from_secs(15);
const MEET_SITES: usize = 8;
/// Providers of a watched site met, at most, to be on its topic with them.
const MEET_WATCHERS: usize = 4;
/// Sites watched at once, at most: each is a subscription every connected peer hears of.
const MAX_WATCHED: usize = 512;
/// Notices heard and not yet taken by the node, at most; past it one is dropped, and the node reads the chain on its
/// own schedule anyway.
const MAX_HEARD: usize = 256;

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

/// Where a node's own listings for a site come from when a seeker asks it, in the order the node would have a seeker
/// see them: an answer carries as many as fit its bounds, first first (`fit`).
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
    /// How long a provider record lasts, on the peers that hold it, from when it was announced last (R7.18): a node
    /// that went offline without a word drops out of every lookup within this long.
    pub provider_ttl: Duration,
    /// How often the node announces again every record it provides. Well inside `provider_ttl`, so a record lapses
    /// only when its provider has stopped announcing it.
    pub provider_refresh: Duration,
    /// How long a lookup waits to reach a provider it isn't connected to before it counts it gone.
    pub connect_timeout: Duration,
    /// How long a peer in the routing table may be silent before it is pinged; one that doesn't answer within
    /// `ping_timeout` is dropped from the table and its admission.
    pub check_after: Duration,
    pub ping_timeout: Duration,
    /// How long a stopping node spends telling its peers it is leaving (`Net::stop`), at most.
    pub goodbye_within: Duration,
    /// How long an admission stands before the registry is read again.
    pub admission_ttl: Duration,
    /// How long a refusal the registry made stands (a peer placed where its identity's node can't sit, an index past
    /// the identity's nodes, a release too old). A peer the registry doesn't list under its identity is refused only
    /// seconds to minutes (`UNLISTED_RETRY`): its metadata may not have landed yet.
    pub refusal_ttl: Duration,
    /// How long reading a peer's identity from the registry may take. Past it the peer isn't judged, and is asked
    /// again soon: a read that hangs never keeps a peer out for good.
    pub registry_timeout: Duration,
    /// Where the routing table is saved, so a restart starts from it.
    pub saved: Option<PathBuf>,
    /// This node's release, which Identify tells peers (`unbrowse/<version>`).
    pub version: String,
    /// The oldest release the network takes: an older peer, or one that doesn't say, is refused.
    pub min_peer_version: Option<String>,
    /// Listings answers, and body answers, made at once, one of each kept for a newcomer; and how many of those one
    /// peer may hold or wait for (`budget::Slots`).
    pub slots: usize,
    pub slots_per_peer: usize,
    /// The versions of each wire protocol the node speaks, newest first (`wire.rs`): this release's, unless a test
    /// stands up a node of another.
    pub speaks: Speaks,
}

impl Config {
    /// The protocol's values (spec §53, R7.18): k = 20, α = 3, two sources, records valid an hour and refreshed every
    /// 20 minutes.
    pub fn new(claim: Claim) -> Config {
        let day = Duration::from_secs(24 * 3600);
        let minute = Duration::from_secs(60);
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
            provider_ttl: 60 * minute,
            provider_refresh: 20 * minute,
            connect_timeout: Duration::from_secs(3),
            check_after: 5 * minute,
            ping_timeout: Duration::from_secs(10),
            goodbye_within: Duration::from_secs(2),
            admission_ttl: day,
            refusal_ttl: Duration::from_secs(600),
            registry_timeout: Duration::from_secs(30),
            saved: None,
            version: env!("CARGO_PKG_VERSION").into(),
            min_peer_version: None,
            slots: budget::SLOTS,
            slots_per_peer: budget::SLOTS_PER_PEER,
            speaks: Speaks::default(),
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

/// A provider's answer: its listings, or why it won't answer now. A refusal carries no `listings`, so a release that
/// predates refusals reads it as no answer at all, never as a source with nothing.
#[derive(Clone, Debug, Default, Deserialize)]
struct ListingsAnswer {
    #[serde(default)]
    listings: Vec<Listing>,
    #[serde(default)]
    refused: Option<String>,
}

/// An answer on the wire is one or the other: `{"listings": [...]}`, or `{"refused": "..."}`.
impl Serialize for ListingsAnswer {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(untagged)]
        enum Wire<'a> {
            Listings { listings: &'a [Listing] },
            Refused { refused: &'a str },
        }
        match &self.refused {
            Some(refused) => Wire::Refused { refused }.serialize(s),
            None => Wire::Listings { listings: &self.listings }.serialize(s),
        }
    }
}

/// A node saying it is leaving the network, to one peer: its public key, the peer it tells, when, and its signature
/// over the three (`leaving_bytes`). A peer takes it only from the node it names, addressed to itself, and lately, so
/// nobody can say another node's goodbye, nor pass on one a node said to someone else.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Leaving {
    key: Vec<u8>,
    to: String,
    at: u64,
    sig: Vec<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Left {}

/// How much of the table's work a node has done since it started: what it announced, and what peers asked of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Load {
    /// Announcements of a record it provides that went out, its own and the table's periodic ones.
    pub announced: u64,
    /// Requests peers made of it: where the closest peers to a key are, who provides a key, and records to hold.
    pub find_node: u64,
    pub get_providers: u64,
    pub add_provider: u64,
    /// Asks refused for a peer's budget or the slots being full: listings, bodies, and Kademlia streams closed unread.
    pub refused_listings: u64,
    pub refused_bodies: u64,
    pub refused_kad: u64,
}

#[derive(NetworkBehaviour)]
struct Behaviour {
    kad: Gated<OwnPort<kad::Behaviour<MemoryStore>>>,
    identify: identify::Behaviour,
    hello: OwnPort<request_response::json::Behaviour<Hello, Claim>>,
    listings: OwnPort<request_response::json::Behaviour<ListingsAsk, ListingsAnswer>>,
    body: OwnPort<request_response::Behaviour<BodyCodec>>,
    tower: OwnPort<request_response::Behaviour<TowerCodec>>,
    leaving: OwnPort<request_response::json::Behaviour<Leaving, Left>>,
    gossip: gossipsub::Behaviour,
    ping: ping::Behaviour,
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
    HandOver(PeerId, Vec<Multiaddr>, Vec<u8>, tower::Handing),
    Dial(Option<PeerId>, Vec<Multiaddr>),
    Table(oneshot::Sender<Vec<(PeerId, Vec<Multiaddr>)>>),
    Listening(oneshot::Sender<Vec<Multiaddr>>),
    Published(oneshot::Sender<Vec<Multiaddr>>),
    Bootstrap,
    Save,
    /// How live each peer is: connected now, seen within a record's life, or neither.
    Live(Vec<PeerId>, oneshot::Sender<Vec<(PeerId, Live)>>),
    /// Reach a peer, at the addresses given and any the table knows.
    Connect(PeerId, Vec<Multiaddr>, oneshot::Sender<Reached>),
    /// The providers the table records for a key, as it answers, none met or judged.
    Recorded(RecordKey, oneshot::Sender<HashSet<PeerId>>),
    /// Stop providing everything and tell the peers that may hold the records; answered with how many heard.
    Leave(oneshot::Sender<usize>),
    /// End the swarm, saving the routing table first or not.
    Halt(bool, oneshot::Sender<()>),
    Load(oneshot::Sender<Load>),
    /// Watch exactly these sites' topics; answered with the sites newly watched.
    Watch(Vec<String>, oneshot::Sender<Vec<String>>),
    Publish(Change, oneshot::Sender<Result<(), String>>),
    /// The watched sites with no peer on their topic connected.
    Lonely(oneshot::Sender<Vec<String>>),
    /// The connected peers on a site's topic.
    Watchers(String, oneshot::Sender<Vec<PeerId>>),
}

/// How live a peer is, best first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Live {
    Now,
    Lately,
    Unknown,
}

/// What came of reaching a peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reached {
    Yes,
    /// Nothing is known of where it is.
    NoAddress,
    No,
}

enum Inner {
    Judged(PeerId, Claim, Result<(), Refusal>),
    /// Time to announce again everything the node provides.
    Reannounce,
    /// A providers lookup that has found some has waited long enough for the rest.
    Enough(QueryId),
    /// The registry couldn't be read for this peer's identity, in time or at all.
    Unread(PeerId),
    /// Time to ask a peer whose identity couldn't be read again.
    AskAgain(PeerId),
    /// A listings answer, or none when it couldn't be made in time: the asker then hears nothing.
    Answer(ResponseChannel<ListingsAnswer>, Slot, Option<Vec<Listing>>),
    Body(ResponseChannel<BodyAnswer>, Slot, BodyAnswer),
    /// An ask that waited for a slot under this ticket has waited `SLOT_WAIT`: listings (true) or bodies.
    Waited(bool, u64),
    Tower(ResponseChannel<TowerAnswer>, TowerAnswer),
    /// A notice whose source wasn't judged when it came, and the verdict since: its id, who forwarded it, its source.
    Vouched(MessageId, PeerId, PeerId, Change, Standing),
}

/// A listings answer being made. However making it ends (an answer, the timeout, a panic), the slot it holds is given
/// back.
struct Answering {
    itx: mpsc::UnboundedSender<Inner>,
    channel: Option<ResponseChannel<ListingsAnswer>>,
    slot: Slot,
}

impl Answering {
    fn answer(mut self, listings: Option<Vec<Listing>>) {
        if let Some(c) = self.channel.take() {
            let _ = self.itx.send(Inner::Answer(c, self.slot, listings));
        }
    }
}

impl Drop for Answering {
    fn drop(&mut self) {
        if let Some(c) = self.channel.take() {
            let _ = self.itx.send(Inner::Answer(c, self.slot, None));
        }
    }
}

/// A body answer being made, on the same terms as [`Answering`]: however it ends, the slot is given back and the asker
/// is told. A `Bodies` that panics would otherwise take a slot with it, and a few of them leave none.
struct ServingBody {
    itx: mpsc::UnboundedSender<Inner>,
    channel: Option<ResponseChannel<BodyAnswer>>,
    slot: Slot,
}

impl ServingBody {
    fn answer(mut self, answer: BodyAnswer) {
        if let Some(c) = self.channel.take() {
            let _ = self.itx.send(Inner::Body(c, self.slot, answer));
        }
    }
}

impl Drop for ServingBody {
    fn drop(&mut self) {
        if let Some(c) = self.channel.take() {
            let _ = self.itx.send(Inner::Body(c, self.slot, BodyAnswer::of(Err("the node failed making this answer".into()))));
        }
    }
}

/// The node's handle on its network.
#[derive(Clone)]
pub struct Net {
    tx: mpsc::Sender<Cmd>,
    heard: Arc<std::sync::Mutex<Option<mpsc::Receiver<Heard>>>>,
    peer_id: PeerId,
    sources: usize,
    connect_timeout: Duration,
    goodbye_within: Duration,
}

impl Net {
    /// Starts the network under `key`, which must sit where `cfg.claim` says (see `position::grind`). It serves no
    /// bodies: every ask for one is refused.
    pub async fn start<R: Registry, L: Listings>(key: Keypair, cfg: Config, registry: Arc<R>, listings: Arc<L>) -> Result<Net, String> {
        Net::start_with_bodies(key, cfg, registry, listings, Arc::new(NoBodies)).await
    }

    /// Starts the network as `start` does, answering asks for bodies from `bodies`. It watches for no one: every
    /// hand-over of lines is refused.
    pub async fn start_with_bodies<R: Registry, L: Listings, B: Bodies>(
        key: Keypair,
        cfg: Config,
        registry: Arc<R>,
        listings: Arc<L>,
        bodies: Arc<B>,
    ) -> Result<Net, String> {
        Net::start_with(key, cfg, registry, listings, bodies, Arc::new(NoTowers)).await
    }

    /// Starts the network as `start_with_bodies` does, keeping the lines peers hand it in `towers`.
    pub async fn start_with<R: Registry, L: Listings, B: Bodies, T: Towers>(
        key: Keypair,
        cfg: Config,
        registry: Arc<R>,
        listings: Arc<L>,
        bodies: Arc<B>,
        towers: Arc<T>,
    ) -> Result<Net, String> {
        let peer_id = key.public().to_peer_id();
        cfg.speaks.check()?;
        let speaks = cfg.speaks.clone();
        let kad_proto = StreamProtocol::new(KAD_PROTOCOL);
        let mut kcfg = kad::Config::new(kad_proto.clone());
        kcfg.set_replication_factor(NonZeroUsize::new(cfg.k).ok_or("k must be positive")?)
            .set_parallelism(NonZeroUsize::new(cfg.alpha).ok_or("alpha must be positive")?)
            .disjoint_query_paths(true)
            .set_kbucket_inserts(BucketInserts::Manual)
            .set_record_filtering(StoreInserts::FilterBoth)
            .set_provider_record_ttl(Some(cfg.provider_ttl))
            .set_provider_publication_interval(Some(cfg.provider_refresh));
        // The node's own records never lapse on it: the table announces them again every `provider_refresh`, and each
        // peer that takes one holds it `provider_ttl` from then (`kad::Behaviour::provider_received`).
        let signer = key.clone();
        let agent = format!("unbrowse/{}", cfg.version);
        let mut gossip = gossipsub::Behaviour::new(MessageAuthenticity::Signed(key.clone()), changes::config()?)?;
        let (params, thresholds) = changes::score();
        gossip.with_peer_score(params, thresholds)?;
        let gate = KadGate::new();
        let kad_gate = gate.clone();
        let mut swarm = libp2p::SwarmBuilder::with_existing_identity(key)
            .with_tokio()
            .with_tcp(tcp::Config::default(), noise::Config::new, yamux::Config::default)
            .map_err(|e| e.to_string())?
            .with_quic()
            .with_relay_client(noise::Config::new, yamux::Config::default)
            .map_err(|e| e.to_string())?
            .with_behaviour(|k, relay_client| Behaviour {
                kad: Gated::new(OwnPort::new(kad::Behaviour::with_config(peer_id, MemoryStore::new(peer_id), kcfg)), kad_gate),
                identify: identify::Behaviour::new(identify::Config::new(IDENTIFY_PROTOCOL.into(), k.public()).with_agent_version(agent.clone())),
                hello: OwnPort::new(request_response::json::Behaviour::with_codec(
                    request_response::json::codec::Codec::default().set_request_size_maximum(MAX_ASK_BYTES).set_response_size_maximum(MAX_ASK_BYTES),
                    speaks.protocols(wire::HELLO),
                    request_response::Config::default(),
                )),
                listings: OwnPort::new(request_response::json::Behaviour::with_codec(
                    request_response::json::codec::Codec::default().set_request_size_maximum(MAX_ASK_BYTES).set_response_size_maximum(MAX_ANSWER_BYTES),
                    speaks.protocols(wire::LISTINGS),
                    request_response::Config::default().with_max_concurrent_streams(MAX_ANSWERING),
                )),
                body: OwnPort::new(request_response::Behaviour::with_codec(
                    BodyCodec,
                    speaks.protocols(wire::BODY),
                    request_response::Config::default().with_request_timeout(BODY_TIMEOUT).with_max_concurrent_streams(MAX_ANSWERING),
                )),
                tower: OwnPort::new(request_response::Behaviour::with_codec(
                    TowerCodec,
                    speaks.protocols(wire::TOWER),
                    request_response::Config::default().with_request_timeout(TOWER_TIMEOUT).with_max_concurrent_streams(MAX_ANSWERING),
                )),
                leaving: OwnPort::new(request_response::json::Behaviour::with_codec(
                    request_response::json::codec::Codec::default().set_request_size_maximum(MAX_ASK_BYTES).set_response_size_maximum(MAX_ASK_BYTES),
                    speaks.protocols(wire::LEAVING),
                    request_response::Config::default().with_request_timeout(cfg.goodbye_within).with_max_concurrent_streams(MAX_ANSWERING),
                )),
                gossip,
                // Every connection is pinged as it opens and every `check_after` while it stays open: an answer is
                // the peer seen, and none is the peer gone. Ping holds no connection open on its own.
                ping: ping::Behaviour::new(ping::Config::new().with_interval(cfg.check_after).with_timeout(cfg.ping_timeout)),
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
        let (heard_tx, heard_rx) = mpsc::channel(MAX_HEARD);
        let state = State::new(&cfg, kad_proto, signer, gate, heard_tx);
        serve_as(&mut swarm, &state);
        tokio::spawn(run(swarm, state, registry.clone(), listings, bodies, towers, rx, itx, irx));
        let net = Net { tx, heard: Arc::new(std::sync::Mutex::new(Some(heard_rx))), peer_id, sources: cfg.listing_sources, connect_timeout: cfg.connect_timeout, goodbye_within: cfg.goodbye_within };
        tokio::spawn(join(net.clone(), registry, cfg.saved.clone()));
        tokio::spawn(watching(net.clone()));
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
        let fetched = futures::future::join_all(by_identity.into_iter().take(MAX_SOURCES).map(|(id, p)| async move { (id, self.listings_from(p, site).await) })).await;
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

    /// The providers from a lookup that count, with the identity each runs under, live first: those connected now,
    /// then those seen within a record's life, then the rest (`Live`). Those not connected must be reached within
    /// `connect_timeout` to count, and are dialled together, so a provider that has gone costs the lookup that long
    /// once, however many have gone; an admission made while it was up never stands in for reaching it now. No more
    /// are met once `identities` distinct identities count. This node is never one of them.
    async fn counted(&self, providers: HashSet<PeerId>, identities: usize) -> Vec<(String, PeerId)> {
        let providers: Vec<PeerId> = providers.into_iter().filter(|p| *p != self.peer_id).take(MAX_PROVIDERS).collect();
        let mut by_life = self.ask(|r| Cmd::Live(providers, r)).await.unwrap_or_default();
        by_life.sort_by_key(|(_, live)| *live);
        let mut standings = futures::stream::iter(by_life).map(|(p, live)| async move { (p, live, self.meet(p, live).await) }).buffer_unordered(ADMITTING);
        let mut counted = Vec::new();
        let mut distinct = HashSet::new();
        while let Some((p, live, s)) = standings.next().await {
            if let Standing::Counts(id) = s {
                distinct.insert(id.clone());
                counted.push((live, id, p));
            }
            if distinct.len() >= identities {
                break;
            }
        }
        counted.sort_by_key(|(live, _, _)| *live);
        counted.into_iter().map(|(_, id, p)| (id, p)).collect()
    }

    /// Where a provider stands, reaching it first unless it is connected now.
    async fn meet(&self, peer: PeerId, live: Live) -> Standing {
        if live != Live::Now && !self.reach(peer).await {
            return Standing::Unreachable;
        }
        self.admit(peer).await
    }

    /// Whether `peer` can be reached now: dialled at the addresses known for it within `connect_timeout`, or, with
    /// none known, at those the table finds for it.
    async fn reach(&self, peer: PeerId) -> bool {
        let connect = |addrs: Vec<Multiaddr>| tokio::time::timeout(self.connect_timeout, self.ask(move |r| Cmd::Connect(peer, addrs, r)));
        match connect(vec![]).await {
            Ok(Ok(Reached::Yes)) => return true,
            Ok(Ok(Reached::NoAddress)) => {}
            _ => return false,
        }
        let addrs = tokio::time::timeout(LOCATE_WAIT, self.ask(|r| Cmd::Locate(peer, r))).await.ok().and_then(Result::ok).unwrap_or_default();
        !addrs.is_empty() && matches!(connect(addrs).await, Ok(Ok(Reached::Yes)))
    }

    /// The providers the table records for a site, as its peers answer, none met or judged: what a lookup starts from.
    /// A provider that went offline without a word stays here until its records lapse.
    pub async fn recorded_site_providers(&self, site: &str) -> HashSet<PeerId> {
        self.ask(|r| Cmd::Recorded(site::site_key(site), r)).await.unwrap_or_default()
    }

    /// The same, for a body's providers.
    pub async fn recorded_body_providers(&self, content_id: &str) -> HashSet<PeerId> {
        self.ask(|r| Cmd::Recorded(body::body_key(content_id), r)).await.unwrap_or_default()
    }

    /// Leaves the network cleanly, within `goodbye_within` and a moment: stops providing every record, tells every
    /// admitted peer it was connected to within a record's life that it is leaving (signed, so the peer drops its
    /// records and stops counting it at once), saves the routing table and ends the swarm. Every handle on it then
    /// hears the network has stopped. A node that crashes says nothing; its records lapse within `provider_ttl`.
    pub async fn stop(&self) {
        let _ = tokio::time::timeout(self.goodbye_within, self.ask(Cmd::Leave)).await;
        self.halt(true).await;
    }

    /// Ends the swarm at once, telling nobody and saving nothing, as a crash or a pulled cable does: what the others
    /// then see is what they see of a node that went offline without a word.
    pub async fn vanish(&self) {
        self.halt(false).await;
    }

    /// Asks the swarm to end and returns once it has: the loop answers the ask before it lets go of its end of the
    /// channel, so the answer alone doesn't mean `stopped` is true yet.
    async fn halt(&self, save: bool) {
        let ended = async {
            let _ = self.ask(|r| Cmd::Halt(save, r)).await;
            self.tx.closed().await;
        };
        let _ = tokio::time::timeout(Duration::from_secs(2), ended).await;
    }

    /// The table's work this node has done since it started.
    pub async fn load(&self) -> Load {
        self.ask(Cmd::Load).await.unwrap_or_default()
    }

    /// Whether the swarm has ended.
    pub fn stopped(&self) -> bool {
        self.tx.is_closed()
    }

    /// Announces this node as a provider of the body named `content_id` (R7.18). The record is refreshed every
    /// `provider_refresh` and lasts `provider_ttl` (20 minutes and an hour, by default) until `stop_providing_body`. Whether
    /// the node may seed at all (it paid for the body, it isn't in light mode) is the node's to decide, not the table's.
    pub async fn provide_body(&self, content_id: &str) -> Result<(), String> {
        self.ask(|r| Cmd::Provide(body::body_key(content_id), r)).await?
    }

    /// Stops announcing this node as a provider of a body. Records already on other peers lapse within `provider_ttl`.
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

    /// Hands `peer` the bytes of the lines this node would have claimed, for it to claim them if this node doesn't
    /// (see `tower`). The peer's node checks and keeps them; what it says back is its answer.
    pub async fn hand_over(&self, peer: PeerId, handed: Vec<u8>) -> Result<(), HandError> {
        if handed.len() > tower::MAX_HANDED_BYTES {
            return Err(HandError::TooLarge);
        }
        if peer == self.peer_id {
            return Err(HandError::Refused("a node doesn't hand lines to itself".into()));
        }
        let ask = |addrs: Vec<Multiaddr>, handed: Vec<u8>| async move {
            match tokio::time::timeout(TOWER_TIMEOUT + Duration::from_secs(5), self.ask(|r| Cmd::HandOver(peer, addrs, handed, r))).await {
                Ok(Ok(answer)) => answer,
                Ok(Err(_)) => Err(request_response::OutboundFailure::ConnectionClosed),
                Err(_) => Err(request_response::OutboundFailure::Timeout),
            }
        };
        let mut answer = ask(vec![], handed.clone()).await;
        // Not connected and no address for it: ask the table where it is, then try once more.
        if matches!(answer, Err(request_response::OutboundFailure::DialFailure)) {
            let addrs = self.ask(|r| Cmd::Locate(peer, r)).await.unwrap_or_default();
            if !addrs.is_empty() {
                answer = ask(addrs, handed).await;
            }
        }
        tower::heard(answer)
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

    /// Asks one provider for a site's listings, as a lookup does each provider it found. They come back unchecked.
    pub async fn listings_from(&self, peer: PeerId, site: &str) -> Result<Vec<Listing>, String> {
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

    /// Watches exactly these sites' change notices (`changes`), at most `MAX_WATCHED`: the sites whose routes the node
    /// keeps a copy of or serves. Each site newly watched has its providers met at once, so the node is on the site's
    /// topic with the nodes that list it; one with none connected is looked at again every `WATCH_EVERY`.
    pub async fn watch(&self, sites: Vec<String>) -> Result<(), String> {
        let sites: Vec<String> = sites.into_iter().filter_map(|s| site::site_of(&s)).collect::<std::collections::BTreeSet<_>>().into_iter().take(MAX_WATCHED).collect();
        let new = self.ask(|r| Cmd::Watch(sites, r)).await?;
        let net = self.clone();
        tokio::spawn(async move {
            for site in new {
                net.meet_watchers(&site).await;
            }
        });
        Ok(())
    }

    /// Publishes a change notice on its site's topic, signed by this node's key. The nodes that watch the site read the
    /// chain again for the entries it names. With none connected, the site's providers are met first.
    pub async fn publish_change(&self, change: Change) -> Result<(), String> {
        change.check(None, unix_now()).map_err(String::from)?;
        if self.watchers(&change.site).await.is_empty() {
            self.meet_watchers(&change.site).await;
        }
        self.ask(|r| Cmd::Publish(change, r)).await?
    }

    /// The notices this node reads, from sources that count, as they come. There is one such stream: the first call
    /// takes it, and later calls get none.
    pub fn changes(&self) -> Option<mpsc::Receiver<Heard>> {
        self.heard.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take()
    }

    /// The connected peers that watch `site`'s notices.
    pub async fn watchers(&self, site: &str) -> Vec<PeerId> {
        let site = site.to_string();
        self.ask(|r| Cmd::Watchers(site, r)).await.unwrap_or_default()
    }

    /// Meets the providers of `site` that count, at most `MEET_WATCHERS`: the nodes that list routes for it, which
    /// watch it, so this node is on the site's topic with them.
    async fn meet_watchers(&self, site: &str) {
        let Ok(providers) = self.ask(|r| Cmd::Providers(site::site_key(site), r)).await else { return };
        let _ = self.counted(providers, MEET_WATCHERS).await;
    }
}

/// Looks again, every `WATCH_EVERY`, for the nodes on each watched site's topic that has none connected: a node that
/// lists the site may have restarted, or the first meeting found none yet. It ends with the swarm.
async fn watching(net: Net) {
    while !net.stopped() {
        tokio::time::sleep(WATCH_EVERY).await;
        let Ok(lonely) = net.ask(Cmd::Lonely).await else { return };
        for site in lonely.into_iter().take(MEET_SITES) {
            net.meet_watchers(&site).await;
        }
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
        // Once per listing, not per entry: listings of one body are one entry (R2.4) and only accumulate (R2.16), and
        // each contributor's words are what a goal finds its listing by (R2.22). The same listing from two providers
        // is taken once.
        .filter(|l| seen.insert(format!("{}|{}|{}", l.entry_id.to_ascii_lowercase(), l.contributor.to_ascii_lowercase(), l.description)))
        .take(MAX_LISTINGS_PER_SOURCE.min(room))
        .collect()
}

/// What of a node's listings one answer carries: in the order given, as many as fit the bounds the asker reads an answer
/// within, `MAX_LISTINGS_PER_SOURCE` listings and `MAX_ANSWER_BYTES` bytes. One that doesn't fit is left out and the
/// next is tried, so an answer past the bound is never sent whole, to be refused whole by the asker.
fn fit(listings: Vec<Listing>) -> Vec<Listing> {
    // `{"listings":[` and `]}`, and a comma between listings.
    let mut bytes = r#"{"listings":[]}"#.len();
    let mut out = Vec::new();
    for l in listings {
        if out.len() >= MAX_LISTINGS_PER_SOURCE {
            break;
        }
        let Ok(size) = serde_json::to_vec(&l).map(|v| v.len()) else { continue };
        let more = size + usize::from(!out.is_empty());
        if bytes + more <= MAX_ANSWER_BYTES as usize {
            bytes += more;
            out.push(l);
        }
    }
    out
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

/// First contact (`first_contact`), then a lookup of the node's own ID, which fills its buckets. Repeated soon after
/// and then on a doubling wait up to every ten minutes, with a save each time; a node whose table has emptied makes
/// first contact again. The early repeats are what bound how long nodes that boot together take to meet: first
/// contact ends at the first peer that counts, and that peer may not have met the rest yet when it is first asked.
async fn join<R: Registry>(net: Net, registry: Arc<R>, saved: Option<PathBuf>) {
    // It ends with the swarm: a node that has stopped joins nothing.
    while !net.stopped() {
        first_contact(&net, registry.as_ref(), saved.as_deref()).await;
        let _ = net.tx.send(Cmd::Bootstrap).await;
        let mut wait = JOIN_RETRY;
        loop {
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(BOOTSTRAP_EVERY);
            if net.stopped() {
                return;
            }
            if net.table().await.is_empty() {
                break;
            }
            let _ = net.tx.send(Cmd::Bootstrap).await;
            net.save().await;
        }
    }
}

/// Dials the saved routing table first, and the registry's seeds only if none of those peers counts (R7.24), until
/// the table holds a peer. Both are tried again on a doubling wait for as long as it holds none: nodes that boot
/// together each read the registry before the others have said where they are, and a dial or a read that failed
/// once may not fail again.
async fn first_contact<R: Registry>(net: &Net, registry: &R, saved: Option<&std::path::Path>) {
    let mut wait = JOIN_RETRY;
    while !net.stopped() {
        for (peer, addrs) in saved.map(load_table).unwrap_or_default() {
            net.dial_peer(peer, addrs).await;
        }
        if table_within(net, JOIN_RETRY).await {
            return;
        }
        let mut seeds: HashMap<PeerId, Vec<Multiaddr>> = HashMap::new();
        for (peer, addr) in registry.seeds().await {
            if peer != net.peer_id {
                seeds.entry(peer).or_default().push(addr);
            }
        }
        for (peer, addrs) in seeds {
            net.dial_peer(peer, addrs).await;
        }
        if table_within(net, wait).await {
            return;
        }
        wait = (wait * 2).min(JOIN_RETRY_MAX);
    }
}

/// Whether the routing table holds a peer within `wait`.
async fn table_within(net: &Net, wait: Duration) -> bool {
    let until = Instant::now() + wait;
    loop {
        tokio::time::sleep(Duration::from_secs(1).min(wait)).await;
        if !net.table().await.is_empty() {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SavedPeer {
    peer: String,
    addrs: Vec<String>,
}

/// The table saved at `path` (`unbrowse_files::PEER_TABLE`): none when it is missing, doesn't read or a newer node
/// wrote it.
fn load_table(path: &std::path::Path) -> Vec<(PeerId, Vec<Multiaddr>)> {
    let saved: Vec<SavedPeer> = unbrowse_files::PEER_TABLE.read_at(path).ok().flatten().unwrap_or_default();
    saved
        .into_iter()
        .filter_map(|s| Some((s.peer.parse().ok()?, s.addrs.iter().filter_map(|a| a.parse().ok()).collect())))
        .collect()
}

/// Saves the routing table whole or not at all: written beside it and renamed over it, so a node stopped mid-write
/// starts from the last table it saved. An empty table isn't saved: the peers known last time are a better start. A
/// table a newer node saved is never written over.
fn save_table(path: &std::path::Path, table: &[(PeerId, Vec<Multiaddr>)]) {
    if table.is_empty() {
        return;
    }
    let saved: Vec<SavedPeer> = table.iter().map(|(p, a)| SavedPeer { peer: p.to_string(), addrs: a.iter().map(|a| a.to_string()).collect() }).collect();
    let _ = unbrowse_files::PEER_TABLE.write_at(path, &saved);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A node nobody can dial holds reservations, and AutoNAT losing its answer doesn't end them. Only a node reachable
    /// without them, or one that never needed any, goes without.
    #[test]
    fn a_reservation_outlasts_autonat_not_knowing() {
        assert!(needs_relay(Nat::Private, false, false), "found unreachable");
        assert!(needs_relay(Nat::Unknown, false, true), "no new answer: what it holds stays");
        assert!(!needs_relay(Nat::Unknown, false, false), "no answer yet and nothing held: none is taken");
        assert!(!needs_relay(Nat::Public, true, true), "reachable by itself");
        assert!(!needs_relay(Nat::Private, true, true), "an address the owner named");
    }

    /// A node meets peers for as long as it runs: what it counts of each ends with the refusal or the connection.
    #[test]
    fn standing_that_ran_out_is_forgotten() {
        let (here, gone) = (PeerId::random(), PeerId::random());
        let at = Instant::now();
        let now = at + Duration::from_secs(100);
        let mut refused = HashMap::from([(gone, (at, Duration::from_secs(10))), (here, (at, Duration::from_secs(1000)))]);
        let mut unlisted = HashMap::from([(gone, 3), (here, 1)]);
        let mut unread = unlisted.clone();
        forget_standing(&mut refused, &mut unlisted, &mut unread, &HashSet::from([here]), now);
        assert!(refused.contains_key(&here) && !refused.contains_key(&gone), "a refusal lasts its wait");
        assert_eq!((unlisted.len(), unread.len()), (1, 1), "tries end with the connection");
    }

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

    /// Two listings of one body are one entry (R2.4) and both stand (R2.16): an answer keeps each, by its own words
    /// or its own contributor, and still takes a listing two providers both carry once.
    #[test]
    fn listings_that_share_a_body_are_each_kept() {
        let e = format!("0x{:064x}", 7);
        let said = |d: &str, by: &str| Listing { description: d.into(), contributor: by.into(), ..listing(&e, "example.com") };
        let mut seen = HashSet::new();
        let got = kept(vec![said("Look up items", "0xa"), said("Add to cart", "0xa"), said("Look up items", "0xb"), said("Add to cart", "0xA")], "example.com", &mut seen, MAX_LISTINGS);
        let words: Vec<_> = got.iter().map(|l| (l.description.as_str(), l.contributor.as_str())).collect();
        assert_eq!(words, [("Look up items", "0xa"), ("Add to cart", "0xa"), ("Look up items", "0xb")]);
        assert!(kept(vec![said("Add to cart", "0xa")], "example.com", &mut seen, MAX_LISTINGS).is_empty(), "a second provider's copy");
    }

    /// What a node answers always reads within the asker's bounds, keeping the listings it put first.
    #[test]
    fn a_listings_answer_fits_the_bound_its_asker_reads() {
        let id = |n: usize| format!("0x{n:064x}");
        let sized = |n: usize, bytes: usize| Listing { description: "d".repeat(bytes), ..listing(&id(n), "example.com") };
        let size = |ls: &[Listing]| serde_json::to_vec(&ListingsAnswer { listings: ls.to_vec(), refused: None }).unwrap().len() as u64;
        // Many small ones: the count bounds it.
        let got = fit((0..100).map(|n| sized(n, 10)).collect());
        assert_eq!(got.len(), MAX_LISTINGS_PER_SOURCE);
        assert_eq!(got[0].entry_id, id(0));
        // Large ones: the bytes bound it, and the answer is never past them.
        let got = fit((0..48).map(|n| sized(n, 7 * 1024)).collect());
        assert!(size(&got) <= MAX_ANSWER_BYTES && !got.is_empty() && got.len() < 48);
        assert_eq!(got.iter().map(|l| l.entry_id.clone()).collect::<Vec<_>>(), (0..got.len()).map(id).collect::<Vec<_>>(), "the first ones");
        // One that alone is past the bound is left out, and those after it still go.
        let got = fit(vec![sized(0, MAX_ANSWER_BYTES as usize), sized(1, 10)]);
        assert_eq!(got.iter().map(|l| l.entry_id.clone()).collect::<Vec<_>>(), [id(1)]);
        assert!(size(&fit((0..32).map(|n| sized(n, 8 * 1024)).collect())) <= MAX_ANSWER_BYTES);
    }

    /// A refusal carries no listings: a release that predates refusals fails to read it, as no answer, rather than
    /// reading a source with nothing. A refusal and an answer both read back as they were sent.
    #[test]
    fn a_refused_listings_answer_is_never_read_as_an_empty_one() {
        #[derive(Deserialize)]
        struct Before {
            #[allow(dead_code)]
            listings: Vec<Listing>,
        }
        let refused = serde_json::to_vec(&ListingsAnswer { listings: vec![], refused: Some("busy".into()) }).unwrap();
        assert_eq!(refused, br#"{"refused":"busy"}"#);
        assert!(serde_json::from_slice::<Before>(&refused).is_err(), "an older release hears no answer");
        assert_eq!(serde_json::from_slice::<ListingsAnswer>(&refused).unwrap().refused.as_deref(), Some("busy"));
        let empty = serde_json::to_vec(&ListingsAnswer::default()).unwrap();
        assert!(serde_json::from_slice::<Before>(&empty).is_ok(), "an empty answer is still one");
        let back: ListingsAnswer = serde_json::from_slice(&empty).unwrap();
        assert!(back.listings.is_empty() && back.refused.is_none());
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

    /// The saved table is replaced whole: what loads is the last table saved, never a part of one, and an empty table
    /// leaves the last one standing.
    #[test]
    fn the_saved_table_is_replaced_whole() {
        let path = std::env::temp_dir().join(format!("unbrowse-peer-table-{}.json", std::process::id()));
        let table: Vec<(PeerId, Vec<Multiaddr>)> = (0..3).map(|i| (PeerId::random(), vec![format!("/ip4/127.0.0.1/tcp/{}", 4000 + i).parse().unwrap()])).collect();
        save_table(&path, &table);
        assert_eq!(load_table(&path), table);
        save_table(&path, &[]);
        assert_eq!(load_table(&path), table, "an empty table doesn't replace the peers known last");
        save_table(&path, &table[..1]);
        assert_eq!(load_table(&path), table[..1]);
        let left: Vec<_> = std::fs::read_dir(path.parent().unwrap()).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().starts_with(&format!("unbrowse-peer-table-{}.", std::process::id()))).collect();
        assert!(left.iter().all(|e| !e.file_name().to_string_lossy().ends_with(".tmp")), "nothing half-written is left beside it");
        let _ = std::fs::remove_file(&path);
    }

    /// A goodbye counts only from the node it names, signed by that node's key, addressed to the reader, and lately:
    /// one signed by another key, passed on by another peer, addressed elsewhere or from another time changes nothing.
    #[test]
    fn only_a_node_can_say_its_own_goodbye() {
        let (leaver, other) = (Keypair::generate_ed25519(), Keypair::generate_ed25519());
        let (from, by, me, elsewhere) = (leaver.public().to_peer_id(), other.public().to_peer_id(), PeerId::random(), PeerId::random());
        let now = 1_000_000;
        let good = leaving_notice(&leaver, &me, now).unwrap();
        assert!(goodbye_from(&good, &from, &me, now));
        assert!(goodbye_from(&good, &from, &me, now + LEAVING_SKEW), "a clock a little off still reads it");
        assert!(!goodbye_from(&good, &by, &me, now), "passed on by another peer");
        assert!(!goodbye_from(&good, &from, &elsewhere, now), "read by a peer it wasn't addressed to");
        assert!(!goodbye_from(&good, &from, &me, now + LEAVING_SKEW + 1), "from another time");
        // The leaver's key, signed by another: what a peer forging another's goodbye can make.
        let forged = Leaving { sig: other.sign(&leaving_bytes(&from, &me, now)).unwrap(), ..good.clone() };
        assert!(!goodbye_from(&forged, &from, &me, now));
        // A notice altered after signing: its time moved, or its addressee.
        assert!(!goodbye_from(&Leaving { at: now + 1, ..good.clone() }, &from, &me, now));
        assert!(!goodbye_from(&Leaving { to: elsewhere.to_string(), ..good.clone() }, &from, &elsewhere, now));
        assert!(!goodbye_from(&Leaving { key: vec![1, 2, 3], ..good }, &from, &me, now), "a key that isn't one");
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

    /// A peer table saved before files carried versions still seeds a restart; one saved again carries its version,
    /// and one a newer node saved is read as no table and never written over.
    #[test]
    fn a_peer_table_from_before_reads_and_a_newer_one_is_left_alone() {
        let dir = std::env::temp_dir().join(format!("unbrowse-peer-table-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("peer-table.json");
        std::fs::copy(unbrowse_files::fixture(&unbrowse_files::PEER_TABLE), &path).unwrap();
        let table = load_table(&path);
        assert_eq!(table.len(), 1);
        assert_eq!(table[0].1, ["/ip4/127.0.0.1/tcp/47123".parse::<Multiaddr>().unwrap()]);
        save_table(&path, &table);
        let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["v"], unbrowse_files::PEER_TABLE.version());
        assert_eq!(load_table(&path), table);

        let newer = format!(r#"{{"v":{},"items":[]}}"#, unbrowse_files::PEER_TABLE.version() + 1);
        std::fs::write(&path, &newer).unwrap();
        assert!(load_table(&path).is_empty());
        save_table(&path, &table);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer, "never written over");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
