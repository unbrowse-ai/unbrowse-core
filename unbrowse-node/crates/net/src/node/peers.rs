//! What the swarm's loop holds of each peer, and how it judges, keeps and forgets one: admission and refusal,
//! the routing table and the provider records kept for a peer, relaying, and the pings that find a peer gone.

use super::*;

pub(super) struct State {
    /// The node's own key, which signs its leaving notices.
    pub(super) key: Keypair,
    pub(super) claim: Claim,
    pub(super) rules: Rules,
    pub(super) admission_ttl: Duration,
    pub(super) refusal_ttl: Duration,
    pub(super) registry_timeout: Duration,
    pub(super) announce_listen: bool,
    pub(super) announce: Vec<Multiaddr>,
    pub(super) serve: Serve,
    pub(super) nat: Nat,
    /// Peers that offer to relay for others, from Identify.
    pub(super) hop: HashSet<PeerId>,
    /// Relays this node holds a reservation on, by the listener that holds it.
    pub(super) relays: HashMap<PeerId, ListenerId>,
    pub(super) kad_proto: StreamProtocol,
    pub(super) saved: Option<PathBuf>,
    pub(super) min_peer: Option<semver::Version>,
    pub(super) admitted: HashMap<PeerId, (String, Instant)>,
    /// Peers turned away, when, and for how long.
    pub(super) refused: HashMap<PeerId, (Instant, Duration)>,
    /// Peers the registry didn't list under the identity they named, and how many times in a row: each is asked again
    /// while connected, later each time (`UNLISTED_RETRY`).
    pub(super) unlisted: HashMap<PeerId, u32>,
    /// Peers per bucket: a table holding fewer is small, and re-announces on admissions and on `REANNOUNCE_EVERY`.
    pub(super) k: usize,
    /// An announcement of everything the node provides is due shortly.
    pub(super) reannouncing: bool,
    /// Peers asked who they are and not yet judged.
    pub(super) asking: HashSet<PeerId>,
    /// Peers whose identity couldn't be read, and how many times in a row: each is asked again, later each time.
    pub(super) unread: HashMap<PeerId, u32>,
    /// Peers Identify last said are older than the network takes. Such a peer never counts, whatever its admission
    /// said, until Identify says it is new enough.
    pub(super) too_old: HashSet<PeerId>,
    /// Addresses of peers that serve the table, from Identify.
    pub(super) routable: HashMap<PeerId, Vec<Multiaddr>>,
    /// Provider records from peers not yet judged.
    pub(super) held: HashMap<PeerId, Vec<ProviderRecord>>,
    pub(super) waiting: HashMap<PeerId, Vec<oneshot::Sender<Standing>>>,
    pub(super) providing: HashMap<QueryId, oneshot::Sender<Result<(), String>>>,
    pub(super) finding: HashMap<QueryId, (HashSet<PeerId>, oneshot::Sender<HashSet<PeerId>>)>,
    pub(super) locating: HashMap<QueryId, (PeerId, oneshot::Sender<Vec<Multiaddr>>)>,
    pub(super) fetching: HashMap<OutboundRequestId, oneshot::Sender<Result<Vec<Listing>, String>>>,
    pub(super) fetching_bodies: HashMap<OutboundRequestId, oneshot::Sender<Result<BodyAnswer, request_response::OutboundFailure>>>,
    /// How often each peer may ask for listings and for bodies, and the slots answers are made in.
    pub(super) listings_budget: Budget,
    pub(super) bodies_budget: Budget,
    pub(super) listings_slots: Slots<(ResponseChannel<ListingsAnswer>, ListingsAsk)>,
    pub(super) body_slots: Slots<(ResponseChannel<BodyAnswer>, BodyAsk)>,
    /// Who paid this node for bodies lately: they are served first when the slots are full.
    pub(super) payers: Payers,
    /// Slots of each kind there are.
    pub(super) slot_count: usize,
    /// How many Kademlia streams each peer may open, shared with every connection's handler.
    pub(super) kad_gate: KadGate,
    /// The sites whose change notices the node watches, how many notices each source may have read, and where those
    /// read go.
    pub(super) watched: HashSet<String>,
    /// The versions of change notices spoken, newest first: each has its own topic (`changes::topic_of`).
    pub(super) notices: Vec<u32>,
    pub(super) change_rate: PerPeer,
    pub(super) heard: mpsc::Sender<Heard>,
    pub(super) tower: Desk,
    pub(super) provider_ttl: Duration,
    pub(super) connect_timeout: Duration,
    pub(super) check_after: Duration,
    /// How long a peer pinged for being silent has to answer: a dial and a ping.
    pub(super) check_wait: Duration,
    /// When each peer was last seen: a connection opened or closed, or a ping answered.
    pub(super) last_seen: HashMap<PeerId, Instant>,
    /// Peers in the routing table pinged for being silent, and since when.
    pub(super) probing: HashMap<PeerId, Instant>,
    /// Lookups waiting to reach a peer.
    pub(super) connecting: HashMap<PeerId, Vec<oneshot::Sender<Reached>>>,
    /// The keys this node holds a provider record of each peer's under, so a peer that leaves takes every one.
    pub(super) recorded: HashMap<PeerId, HashSet<RecordKey>>,
    /// Peers that said they were leaving, and when. One counts again only once it opens a connection after saying so and
    /// is admitted again.
    pub(super) left: HashMap<PeerId, Instant>,
    /// The node is leaving: it announces nothing more.
    pub(super) stopping: bool,
    /// Goodbyes sent and not yet answered, how many were answered, and who waits on them all.
    pub(super) goodbyes: HashSet<OutboundRequestId>,
    pub(super) heard_goodbye: usize,
    pub(super) leave: Option<oneshot::Sender<usize>>,
    pub(super) load: Load,
}

impl State {
    pub(super) fn new(cfg: &Config, kad_proto: StreamProtocol, key: Keypair, kad_gate: KadGate, heard: mpsc::Sender<Heard>) -> State {
        State {
            key,
            claim: cfg.claim.clone(),
            rules: cfg.rules,
            admission_ttl: cfg.admission_ttl,
            refusal_ttl: cfg.refusal_ttl,
            registry_timeout: cfg.registry_timeout,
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
            unlisted: HashMap::new(),
            k: cfg.k,
            reannouncing: false,
            asking: HashSet::new(),
            unread: HashMap::new(),
            too_old: HashSet::new(),
            routable: HashMap::new(),
            held: HashMap::new(),
            waiting: HashMap::new(),
            providing: HashMap::new(),
            finding: HashMap::new(),
            locating: HashMap::new(),
            fetching: HashMap::new(),
            fetching_bodies: HashMap::new(),
            listings_budget: Budget::new(LISTINGS_RATE, STRANGERS_LISTINGS),
            bodies_budget: Budget::new(BODY_RATE, STRANGERS_BODIES),
            listings_slots: Slots::new(cfg.slots, cfg.slots_per_peer),
            body_slots: Slots::new(cfg.slots, cfg.slots_per_peer),
            payers: Payers::default(),
            slot_count: cfg.slots,
            kad_gate,
            watched: HashSet::new(),
            notices: cfg.speaks.versions(wire::CHANGES).to_vec(),
            change_rate: PerPeer::new(changes::CHANGE_RATE),
            heard,
            tower: Desk::new(),
            provider_ttl: cfg.provider_ttl,
            connect_timeout: cfg.connect_timeout,
            check_after: cfg.check_after,
            check_wait: cfg.connect_timeout + cfg.ping_timeout,
            last_seen: HashMap::new(),
            probing: HashMap::new(),
            connecting: HashMap::new(),
            recorded: HashMap::new(),
            left: HashMap::new(),
            stopping: false,
            goodbyes: HashSet::new(),
            heard_goodbye: 0,
            leave: None,
            load: Load::default(),
        }
    }

    /// How live `peer` is, from the swarm's connections and when it was last seen.
    pub(super) fn live(&self, swarm: &Swarm<Behaviour>, peer: &PeerId) -> Live {
        if swarm.is_connected(peer) {
            Live::Now
        } else if self.last_seen.get(peer).is_some_and(|t| t.elapsed() < self.provider_ttl) {
            Live::Lately
        } else {
            Live::Unknown
        }
    }

    /// Tells those waiting to reach `peer` how it went.
    pub(super) fn reached(&mut self, peer: &PeerId, r: Reached) {
        for w in self.connecting.remove(peer).unwrap_or_default() {
            let _ = w.send(r);
        }
    }

    pub(super) fn standing(&self, peer: &PeerId) -> Option<Standing> {
        // A peer that said it was leaving is gone until it comes back: nothing it was admitted under stands.
        if self.left.contains_key(peer) {
            return Some(Standing::Unreachable);
        }
        if let Some((id, at)) = self.admitted.get(peer) {
            if at.elapsed() < self.admission_ttl {
                // The version gate: a peer Identify reported older than the network takes is never a source.
                sut_always_or_unreachable!(!self.too_old.contains(peer), "a peer Identify found too old never counts", &serde_json::json!({ "peer": peer.to_string() }));
                return Some(Standing::Counts(id.clone()));
            }
        }
        match self.refused.get(peer) {
            Some((at, ttl)) if at.elapsed() < *ttl => Some(Standing::Refused),
            _ => None,
        }
    }

    pub(super) fn counts(&self, peer: &PeerId) -> bool {
        matches!(self.standing(peer), Some(Standing::Counts(_)))
    }

    pub(super) fn tell(&mut self, peer: &PeerId, s: Standing) {
        for w in self.waiting.remove(peer).unwrap_or_default() {
            let _ = w.send(s.clone());
        }
    }

    /// Whether others can reach the node directly: AutoNAT found so, or its addresses are taken as reachable.
    pub(super) fn reachable(&self) -> bool {
        self.announce_listen || !self.announce.is_empty() || self.nat == Nat::Public
    }
}

/// Sets what the node does for others from whether they reach it: it serves the table (unless told which to do) and
/// relays only while reachable, and holds relay reservations only while AutoNAT finds it can't be reached.
pub(super) fn serve_as(swarm: &mut Swarm<Behaviour>, st: &State) {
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
/// otherwise taken as reachable. AutoNAT goes back to not knowing when its probes find nobody to ask, which says
/// nothing new about the node, so reservations already held are kept through that: dropping them would leave a node
/// nobody can dial with no address at all until the next verdict.
pub(super) fn needs_relay(nat: Nat, reachable: bool, holding: bool) -> bool {
    !reachable && (nat == Nat::Private || (nat == Nat::Unknown && holding))
}

/// Takes reservations on admitted peers that relay, up to `MAX_RELAYS`, while the node needs them; drops them once it
/// doesn't. A relay is reached at an address another machine could dial, so the relayed address it gives is too.
pub(super) fn relay_through(swarm: &mut Swarm<Behaviour>, st: &mut State) {
    if !needs_relay(st.nat, st.reachable(), !st.relays.is_empty()) {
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

/// Whether `peer` counts now, told to the Kademlia gate, which gives a peer that counts a bucket of its own, and to
/// gossipsub, where a peer the registry refused scores below the graylist. Called wherever a peer's admission changes,
/// and as it connects.
pub(super) fn recount(swarm: &mut Swarm<Behaviour>, st: &State, peer: &PeerId) {
    let standing = st.standing(peer);
    st.kad_gate.set_counts(*peer, matches!(standing, Some(Standing::Counts(_))));
    let score = if standing == Some(Standing::Refused) { changes::REFUSED_SCORE } else { 0.0 };
    swarm.behaviour_mut().gossip.set_application_score(peer, score);
}

/// Where `peer` stands, told to `reply`: at once if it is known, or once it is judged, meeting it first if need be.
pub(super) fn admit_now(swarm: &mut Swarm<Behaviour>, st: &mut State, peer: PeerId, addrs: Vec<Multiaddr>, reply: oneshot::Sender<Standing>) {
    if let Some(s) = st.standing(&peer) {
        let _ = reply.send(s);
        return;
    }
    st.waiting.entry(peer).or_default().push(reply);
    if swarm.is_connected(&peer) {
        ask_who(swarm, st, peer);
    } else if swarm.dial(DialOpts::peer_id(peer).addresses(addrs).extend_addresses_through_behaviour().allocate_new_port().build()).is_err() {
        st.tell(&peer, Standing::Unreachable);
    }
}

pub(super) fn ask_who(swarm: &mut Swarm<Behaviour>, st: &mut State, peer: PeerId) {
    if st.asking.insert(peer) {
        swarm.behaviour_mut().hello.send_request(&peer, Hello {});
    }
}

/// A peer's release, as Identify told it (`unbrowse/<version>`), is older than `min`, or it didn't say.
pub(super) fn too_old(agent: &str, min: Option<&semver::Version>) -> bool {
    let Some(min) = min else { return false };
    agent.strip_prefix("unbrowse/").and_then(|v| semver::Version::parse(v).ok()).is_none_or(|v| &v < min)
}

pub(super) fn into_table(swarm: &mut Swarm<Behaviour>, st: &State, peer: &PeerId) {
    for a in st.routable.get(peer).cloned().unwrap_or_default() {
        swarm.behaviour_mut().kad.add_address(peer, a);
    }
}

/// Keeps a provider record of a peer that counts, noting its key under the peer.
pub(super) fn keep_record(swarm: &mut Swarm<Behaviour>, st: &mut State, rec: ProviderRecord) {
    let (peer, key) = (rec.provider, rec.key.clone());
    if swarm.behaviour_mut().kad.store_mut().add_provider(rec).is_ok() {
        st.recorded.entry(peer).or_default().insert(key);
    }
}

/// Pings every peer in the routing table that has been silent `check_after`, dialling it if it isn't connected, and
/// drops one that hasn't answered within `check_wait` (`evict`). The table itself never drops a peer that stopped
/// answering: kad keeps a peer's last address and drops a peer only for one waiting to enter a full bucket, which
/// with peers added by hand never happens. Also forgets, past a record's life, what no record can still need.
pub(super) fn check_table(swarm: &mut Swarm<Behaviour>, st: &mut State) {
    let now = Instant::now();
    for (peer, _) in table_of(swarm) {
        if let Some(since) = st.probing.get(&peer) {
            if now.saturating_duration_since(*since) >= st.check_wait {
                evict(swarm, st, peer);
            }
            continue;
        }
        if st.last_seen.get(&peer).is_some_and(|t| now.saturating_duration_since(*t) < st.check_after) {
            continue;
        }
        st.probing.insert(peer, now);
        // A connected peer's ping comes round on its connection; one not connected is pinged as the dial opens.
        if !swarm.is_connected(&peer) {
            let _ = swarm.dial(DialOpts::peer_id(peer).condition(PeerCondition::DisconnectedAndNotDialing).allocate_new_port().build());
        }
    }
    let connected: HashSet<PeerId> = swarm.connected_peers().copied().collect();
    forget_standing(&mut st.refused, &mut st.unlisted, &mut st.unread, &connected, now);
    let ttl = st.provider_ttl;
    st.left.retain(|_, at| now.saturating_duration_since(*at) < ttl);
    st.last_seen.retain(|p, at| connected.contains(p) || now.saturating_duration_since(*at) < ttl);
    let kad = &mut swarm.behaviour_mut().kad;
    st.recorded.retain(|peer, keys| {
        keys.retain(|k| kad.store_mut().providers(k).iter().any(|r| r.provider == *peer && !r.is_expired(now)));
        !keys.is_empty()
    });
}

/// Forgets what no longer says anything of a peer: a refusal past its own wait reads as no refusal already, and what is
/// counted while a peer is connected (`unlisted`, `unread`) is counted afresh when it comes back. A node meets peers for
/// as long as it runs, so kept for good these only grow.
pub(super) fn forget_standing(refused: &mut HashMap<PeerId, (Instant, Duration)>, unlisted: &mut HashMap<PeerId, u32>, unread: &mut HashMap<PeerId, u32>, connected: &HashSet<PeerId>, now: Instant) {
    refused.retain(|_, (at, wait)| now.saturating_duration_since(*at) < *wait);
    unlisted.retain(|p, _| connected.contains(p));
    unread.retain(|p, _| connected.contains(p));
}

/// Takes every provider record this node holds for `peer` out of its store.
pub(super) fn drop_records(swarm: &mut Swarm<Behaviour>, st: &mut State, peer: &PeerId) {
    let kad = &mut swarm.behaviour_mut().kad;
    for key in st.recorded.remove(peer).unwrap_or_default() {
        kad.store_mut().remove_provider(&key, peer);
    }
}

/// A peer in the table that didn't answer a ping: out of the table and its admission, its connection, if any, closed.
/// It is judged again when it is next met.
pub(super) fn evict(swarm: &mut Swarm<Behaviour>, st: &mut State, peer: PeerId) {
    st.probing.remove(&peer);
    unadmit(swarm, st, &peer);
    if swarm.is_connected(&peer) {
        let _ = swarm.disconnect_peer_id(peer);
    }
}

/// Takes `peer` out of its admission and the routing table, and tells the swarm's gates where it now stands. Each way a
/// peer goes (a goodbye, a ping it didn't answer, a refusal) starts here, and says itself what else of the peer it
/// forgets.
pub(super) fn unadmit(swarm: &mut Swarm<Behaviour>, st: &mut State, peer: &PeerId) {
    st.admitted.remove(peer);
    recount(swarm, st, peer);
    swarm.behaviour_mut().kad.remove_peer(peer);
}

/// Turns `peer` away for `wait`: out of its admission and the table, scored as refused, and those waiting on it told.
pub(super) fn refuse(swarm: &mut Swarm<Behaviour>, st: &mut State, peer: &PeerId, wait: Duration) {
    st.refused.insert(*peer, (Instant::now(), wait));
    unadmit(swarm, st, peer);
    st.tell(peer, Standing::Refused);
}

pub(super) fn table_of(swarm: &mut Swarm<Behaviour>) -> Vec<(PeerId, Vec<Multiaddr>)> {
    let mut out = Vec::new();
    for bucket in swarm.behaviour_mut().kad.kbuckets() {
        for e in bucket.iter() {
            out.push((*e.node.key.preimage(), e.node.value.iter().cloned().collect()));
        }
    }
    out
}

pub(super) fn judged(swarm: &mut Swarm<Behaviour>, st: &mut State, itx: &mpsc::UnboundedSender<Inner>, peer: PeerId, claim: Claim, verdict: Result<(), Refusal>) {
    st.asking.remove(&peer);
    #[allow(unused_variables)]
    let retried = st.unread.remove(&peer).is_some();
    // A verdict read before Identify said the peer is too old lands after it: the version wins.
    let verdict = if st.too_old.contains(&peer) { verdict.and(Err(Refusal::TooOld)) } else { verdict };
    match verdict {
        Ok(()) => {
            sut_always!(!st.too_old.contains(&peer), "an admission never lands for a peer already seen too old", &serde_json::json!({ "peer": peer.to_string() }));
            // Admission recovers after a registry stall: a peer whose read failed is judged once the registry answers.
            sut_sometimes!(retried, "a peer was admitted after a registry read for it had failed", &serde_json::json!({ "peer": peer.to_string() }));
            let new = st.admitted.insert(peer, (claim.identity.clone(), Instant::now())).is_none();
            #[allow(unused_variables)]
            let was_unlisted = st.unlisted.remove(&peer).is_some();
            sut_sometimes!(was_unlisted, "a peer turned away as not listed was admitted once the registry listed it", &serde_json::json!({ "peer": peer.to_string() }));
            st.refused.remove(&peer);
            into_table(swarm, st, &peer);
            // What it announced while unjudged, or while not listed yet, is kept now that it counts.
            for rec in st.held.remove(&peer).unwrap_or_default() {
                keep_record(swarm, st, rec);
            }
            st.tell(&peer, Standing::Counts(claim.identity));
            recount(swarm, st, &peer);
            relay_through(swarm, st);
            // A peer this node hadn't counted may have dropped what it announced before: in a small table it may
            // be one of the few the records belong on, so they go out again.
            if new && !st.reannouncing && table_of(swarm).len() < st.k {
                st.reannouncing = true;
                later(itx, REANNOUNCE_AFTER, Inner::Reannounce);
            }
        }
        // The registry doesn't list it under that identity: maybe not yet. It is turned away for a short while and
        // asked again while connected; what it announces meanwhile is held, within the bounds, not dropped.
        Err(Refusal::Unregistered | Refusal::NotItsNode) => {
            let tries = st.unlisted.entry(peer).or_insert(0);
            *tries += 1;
            let wait = UNLISTED_RETRY.saturating_mul(1 << (*tries - 1).min(16)).min(UNLISTED_RETRY_MAX);
            refuse(swarm, st, &peer, wait);
            later(itx, wait, Inner::AskAgain(peer));
        }
        Err(_) => {
            st.unlisted.remove(&peer);
            st.held.remove(&peer);
            // A refused peer's provider records are dropped: it may have counted when it announced them.
            drop_records(swarm, st, &peer);
            let wait = st.refusal_ttl;
            refuse(swarm, st, &peer, wait);
        }
    }
}
