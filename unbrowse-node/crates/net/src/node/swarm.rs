//! The swarm's loop: the commands the handle sends it, the events its protocols raise, and the answers it makes
//! to peers that ask for listings, bodies and change notices.

use super::*;

pub(super) async fn run<R: Registry, L: Listings, B: Bodies, T: Towers>(
    mut swarm: Swarm<Behaviour>,
    mut st: State,
    registry: Arc<R>,
    listings: Arc<L>,
    bodies: Arc<B>,
    towers: Arc<T>,
    mut rx: mpsc::Receiver<Cmd>,
    itx: mpsc::UnboundedSender<Inner>,
    mut irx: mpsc::UnboundedReceiver<Inner>,
) {
    let mut every = tokio::time::interval_at(tokio::time::Instant::now() + REANNOUNCE_EVERY, REANNOUNCE_EVERY);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The table is checked a few times in each `check_after`, so a peer is pinged soon after it falls silent.
    let check_every = (st.check_after / 4).max(Duration::from_millis(250));
    let mut check = tokio::time::interval_at(tokio::time::Instant::now() + check_every, check_every);
    check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = every.tick() => {
                let size = table_of(&mut swarm).len();
                if size > 0 && size < st.k && !st.stopping {
                    reannounce(&mut swarm, &mut st);
                }
            }
            _ = check.tick() => check_table(&mut swarm, &mut st),
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { break };
                if !command(&mut swarm, &mut st, cmd) {
                    break;
                }
            }
            Some(inner) = irx.recv() => match inner {
                Inner::Judged(peer, claim, verdict) => judged(&mut swarm, &mut st, &itx, peer, claim, verdict),
                Inner::Reannounce => {
                    st.reannouncing = false;
                    if !st.stopping {
                        reannounce(&mut swarm, &mut st);
                    }
                }
                Inner::Unread(peer) => unread(&mut st, &itx, peer),
                Inner::Enough(id) => {
                    if let Some((found, reply)) = st.finding.remove(&id) {
                        let _ = reply.send(found);
                        if let Some(mut q) = swarm.behaviour_mut().kad.query_mut(&id) {
                            q.finish();
                        }
                    }
                }
                Inner::AskAgain(peer) => {
                    if swarm.is_connected(&peer) && st.standing(&peer).is_none() {
                        if st.unread.contains_key(&peer) {
                            sut_reachable!("a peer the registry couldn't be read for was asked again", &serde_json::json!({ "peer": peer.to_string() }));
                        }
                        ask_who(&mut swarm, &mut st, peer);
                    }
                }
                Inner::Answer(channel, slot, ls) => {
                    // None: the answer couldn't be made in time. The channel goes unanswered, so the asker hears no
                    // answer at all rather than an empty one, which would count this node as a source with nothing.
                    if let Some(ls) = ls {
                        let answer = ListingsAnswer { listings: fit(ls), refused: None };
                        sut_always!(
                            answer.listings.len() <= MAX_LISTINGS_PER_SOURCE && serde_json::to_vec(&answer).map_or(0, |v| v.len() as u64) <= MAX_ANSWER_BYTES,
                            "a listings answer a node sends fits the bound its asker reads",
                            &serde_json::json!({ "listings": answer.listings.len() })
                        );
                        let _ = swarm.behaviour_mut().listings.send_response(channel, answer);
                    }
                    let now = Instant::now();
                    let payers = &st.payers;
                    if let Some((slot, (channel, ask))) = st.listings_slots.done(slot, now, |p| payers.rank(p, now)) {
                        answer_listings(&itx, &listings, slot, channel, ask);
                    }
                }
                Inner::Body(channel, slot, answer) => {
                    let now = Instant::now();
                    // A body served is one paid for: the node serves none unless the payment checks.
                    if matches!(answer, BodyAnswer::Ok { .. }) {
                        st.payers.paid(slot.peer, now);
                    }
                    let _ = swarm.behaviour_mut().body.send_response(channel, answer);
                    let payers = &st.payers;
                    if let Some((slot, (channel, ask))) = st.body_slots.done(slot, now, |p| payers.rank(p, now)) {
                        answer_body(&itx, &bodies, slot, channel, ask);
                    }
                }
                Inner::Waited(true, ticket) => {
                    if let Some((channel, _)) = st.listings_slots.expire(ticket) {
                        refuse_listings(&mut swarm, &mut st, channel, budget::BUSY);
                    }
                }
                Inner::Waited(false, ticket) => {
                    if let Some((channel, _)) = st.body_slots.expire(ticket) {
                        refuse_body(&mut swarm, &mut st, channel, budget::BUSY);
                    }
                }
                Inner::Tower(channel, answer) => {
                    st.tower.answered();
                    let _ = swarm.behaviour_mut().tower.send_response(channel, answer);
                }
                Inner::Vouched(id, from, source, change, s) => vouched(&mut swarm, &mut st, id, from, source, change, s),
            },
            event = swarm.select_next_some() => match event {
                SwarmEvent::Behaviour(BehaviourEvent::Tower(e)) => {
                    let itx = itx.clone();
                    tower::event(&mut swarm.behaviour_mut().tower, &mut st.tower, &towers, move |c, a| { let _ = itx.send(Inner::Tower(c, a)); }, e);
                }
                event => event_of(&mut swarm, &mut st, &registry, &listings, &bodies, &itx, event),
            },
        }
    }
}

/// Carries out a command; false once the swarm is to end.
pub(super) fn command(swarm: &mut Swarm<Behaviour>, st: &mut State, cmd: Cmd) -> bool {
    let kad = &mut swarm.behaviour_mut().kad;
    match cmd {
        Cmd::Provide(_, reply) if st.stopping => {
            let _ = reply.send(Err("the node is leaving the network".into()));
        }
        Cmd::Provide(key, reply) => match kad.start_providing(key) {
            Ok(q) => {
                st.load.announced += 1;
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
        Cmd::Admit(peer, addrs, reply) => admit_now(swarm, st, peer, addrs, reply),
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
        Cmd::HandOver(peer, addrs, handed, reply) => {
            for a in addrs {
                swarm.add_peer_address(peer, a);
            }
            let id = swarm.behaviour_mut().tower.send_request(&peer, handed);
            st.tower.handing.insert(id, reply);
        }
        Cmd::Dial(peer, addrs) => {
            let _ = match peer {
                // A connected peer isn't dialled again: AutoNAT takes any failed dial to a peer it is dialling back,
                // a refused one included, as the dial-back failing.
                Some(p) if swarm.is_connected(&p) => Ok(()),
                Some(p) => swarm.dial(DialOpts::peer_id(p).condition(PeerCondition::Disconnected).addresses(addrs).allocate_new_port().build()),
                None => addrs.into_iter().try_for_each(|a| swarm.dial(DialOpts::unknown_peer_id().address(a).allocate_new_port().build())),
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
        Cmd::Live(peers, reply) => {
            let _ = reply.send(peers.into_iter().map(|p| (p, st.live(swarm, &p))).collect());
        }
        Cmd::Connect(peer, addrs, reply) => {
            if swarm.is_connected(&peer) {
                let _ = reply.send(Reached::Yes);
                return true;
            }
            let waiting = st.connecting.entry(peer).or_default();
            waiting.retain(|w| !w.is_closed());
            waiting.push(reply);
            let dial = DialOpts::peer_id(peer).condition(PeerCondition::DisconnectedAndNotDialing).addresses(addrs).extend_addresses_through_behaviour().allocate_new_port().build();
            match swarm.dial(dial) {
                // Already being dialled: the dial under way answers.
                Ok(()) | Err(libp2p::swarm::DialError::DialPeerConditionFalse(_)) => {}
                Err(libp2p::swarm::DialError::NoAddresses) => st.reached(&peer, Reached::NoAddress),
                Err(_) => st.reached(&peer, Reached::No),
            }
        }
        Cmd::Recorded(key, reply) => {
            let q = swarm.behaviour_mut().kad.get_providers(key);
            st.finding.insert(q, (HashSet::new(), reply));
        }
        Cmd::Leave(reply) => leave(swarm, st, reply),
        Cmd::Halt(save, reply) => {
            if save {
                if let Some(path) = st.saved.clone() {
                    save_table(&path, &table_of(swarm));
                }
            }
            let _ = reply.send(());
            return false;
        }
        Cmd::Load(reply) => {
            let _ = reply.send(Load { refused_kad: st.kad_gate.refused(), ..st.load });
        }
        Cmd::Watch(sites, reply) => {
            let want: HashSet<String> = sites.into_iter().collect();
            let gossip = &mut swarm.behaviour_mut().gossip;
            for gone in st.watched.difference(&want) {
                for v in &st.notices {
                    gossip.unsubscribe(&changes::topic_of(gone, *v));
                }
            }
            let mut new = Vec::new();
            for site in want.difference(&st.watched) {
                let mut on = false;
                for v in &st.notices {
                    let topic = changes::topic_of(site, *v);
                    if gossip.subscribe(&topic).is_ok() {
                        let _ = gossip.set_topic_params(topic, changes::topic_score());
                        on = true;
                    }
                }
                if on {
                    new.push(site.clone());
                }
            }
            st.watched = want;
            let _ = reply.send(new);
        }
        Cmd::Publish(change, reply) => {
            // On every version's topic the node speaks: a watcher of the release before hears it on the old one, and
            // one of the release after on the new. It is sent once it reaches a watcher on either.
            let sent = serde_json::to_vec(&change).map_err(|e| e.to_string()).and_then(|bytes| {
                let tried: Vec<Result<(), String>> = st
                    .notices
                    .iter()
                    .map(|v| {
                        swarm.behaviour_mut().gossip.publish(changes::topic_of(&change.site, *v), bytes.clone()).map(|_| ()).map_err(|e| match e {
                            gossipsub::PublishError::NoPeersSubscribedToTopic => "no node that watches the site is connected".to_string(),
                            e => e.to_string(),
                        })
                    })
                    .collect();
                match tried.iter().find_map(|t| t.as_ref().err()) {
                    Some(e) if !tried.iter().any(Result::is_ok) => Err(e.clone()),
                    _ => Ok(()),
                }
            });
            let _ = reply.send(sent);
        }
        Cmd::Lonely(reply) => {
            let gossip = &swarm.behaviour_mut().gossip;
            let lonely = st.watched.iter().filter(|site| watchers_of(gossip, site, &st.notices).is_empty()).cloned().collect();
            let _ = reply.send(lonely);
        }
        Cmd::Watchers(site, reply) => {
            let _ = reply.send(watchers_of(&swarm.behaviour_mut().gossip, &site, &st.notices));
        }
    }
    true
}

/// Sends `what` to the swarm's loop after `wait`.
pub(super) fn later(itx: &mpsc::UnboundedSender<Inner>, wait: Duration, what: Inner) {
    let itx = itx.clone();
    tokio::spawn(async move {
        tokio::time::sleep(wait).await;
        let _ = itx.send(what);
    });
}

/// The connected peers gossipsub knows watch `site`, on any version's topic the node speaks.
pub(super) fn watchers_of(gossip: &gossipsub::Behaviour, site: &str, versions: &[u32]) -> Vec<PeerId> {
    let hashes: Vec<_> = versions.iter().map(|v| changes::topic_of(site, *v).hash()).collect();
    gossip.all_peers().filter(|(_, topics)| hashes.iter().any(|h| topics.contains(&h))).map(|(p, _)| *p).collect()
}

/// A notice came, from `source` by way of `from`. It is read only if it reads (`Change::read`) and its source is within
/// its rate and counts; then it is forwarded and handed to the node. One that doesn't read, or whose source the
/// registry refused, is rejected, which lowers the forwarder's score; one past its source's rate is ignored. A source
/// not yet judged is judged first, and the notice waits for the verdict, at most `JUDGE_WAIT`.
pub(super) fn heard_change(swarm: &mut Swarm<Behaviour>, st: &mut State, itx: &mpsc::UnboundedSender<Inner>, from: PeerId, id: MessageId, message: gossipsub::Message) {
    let Some((change, source)) = Change::read(&message.data, &message.topic, unix_now()).zip(message.source) else {
        swarm.behaviour_mut().gossip.report_message_validation_result(&id, &from, MessageAcceptance::Reject);
        return;
    };
    if !st.change_rate.take(source, Instant::now()) {
        swarm.behaviour_mut().gossip.report_message_validation_result(&id, &from, MessageAcceptance::Ignore);
        return;
    }
    match st.standing(&source) {
        Some(s @ (Standing::Counts(_) | Standing::Refused | Standing::Unreachable)) => vouched(swarm, st, id, from, source, change, s),
        None => {
            let (reply, verdict) = oneshot::channel();
            admit_now(swarm, st, source, vec![], reply);
            let itx = itx.clone();
            tokio::spawn(async move {
                let s = tokio::time::timeout(changes::JUDGE_WAIT, verdict).await.ok().and_then(Result::ok).unwrap_or(Standing::Unreachable);
                let _ = itx.send(Inner::Vouched(id, from, source, change, s));
            });
        }
    }
}

/// What a notice's source stands as decides it: read, forwarded and handed to the node when the source counts; rejected
/// when the registry refused it; ignored when it couldn't be judged or said it is leaving.
pub(super) fn vouched(swarm: &mut Swarm<Behaviour>, st: &mut State, id: MessageId, from: PeerId, source: PeerId, change: Change, s: Standing) {
    let acceptance = match s {
        Standing::Counts(identity) => {
            // Full: the notice is dropped, and the node reads the chain on its own schedule anyway.
            let _ = st.heard.try_send(Heard { change, from: source, identity });
            MessageAcceptance::Accept
        }
        Standing::Refused => MessageAcceptance::Reject,
        Standing::Unreachable => MessageAcceptance::Ignore,
    };
    swarm.behaviour_mut().gossip.report_message_validation_result(&id, &from, acceptance);
}

/// Makes a listings answer in `slot`. One that takes longer than a body's is given up, as the body's is: the slot goes
/// back either way (`Answering`).
pub(super) fn answer_listings<L: Listings>(itx: &mpsc::UnboundedSender<Inner>, listings: &Arc<L>, slot: Slot, channel: ResponseChannel<ListingsAnswer>, ask: ListingsAsk) {
    let (listings, answering) = (listings.clone(), Answering { itx: itx.clone(), channel: Some(channel), slot });
    tokio::spawn(async move {
        let ls = tokio::time::timeout(SERVE_TIMEOUT, listings.site(&ask.site)).await.ok();
        answering.answer(ls);
    });
}

/// Makes a body answer in `slot`, from what the node's store says of the ask.
pub(super) fn answer_body<B: Bodies>(itx: &mpsc::UnboundedSender<Inner>, bodies: &Arc<B>, slot: Slot, channel: ResponseChannel<BodyAnswer>, ask: BodyAsk) {
    let (bodies, serving) = (bodies.clone(), ServingBody { itx: itx.clone(), channel: Some(channel), slot });
    tokio::spawn(async move {
        let served = tokio::time::timeout(SERVE_TIMEOUT, bodies.serve(slot.peer, &ask.content_id, &ask.payment))
            .await
            .unwrap_or_else(|_| Err("the node didn't find the body in time".into()));
        serving.answer(BodyAnswer::of(served));
    });
}

/// Refuses a listings ask at once, saying why.
pub(super) fn refuse_listings(swarm: &mut Swarm<Behaviour>, st: &mut State, channel: ResponseChannel<ListingsAnswer>, why: &str) {
    st.load.refused_listings += 1;
    let answer = ListingsAnswer { listings: vec![], refused: Some(why.to_string()) };
    let _ = swarm.behaviour_mut().listings.send_response(channel, answer);
}

/// Refuses a body ask at once, saying why.
pub(super) fn refuse_body(swarm: &mut Swarm<Behaviour>, st: &mut State, channel: ResponseChannel<BodyAnswer>, why: &str) {
    st.load.refused_bodies += 1;
    let _ = swarm.behaviour_mut().body.send_response(channel, BodyAnswer::refused(why));
}

/// Announces again every record this node provides, a site's or a body's, to the peers closest to its key now.
pub(super) fn reannounce(swarm: &mut Swarm<Behaviour>, st: &mut State) {
    let kad = &mut swarm.behaviour_mut().kad;
    let keys: Vec<RecordKey> = kad.store_mut().provided().map(|r| r.key.clone()).collect();
    for key in keys {
        if kad.start_providing(key).is_ok() {
            st.load.announced += 1;
        }
    }
}

/// The registry couldn't say who a peer is. The peer isn't judged on that: anyone waiting hears it can't be reached now,
/// and it is asked again after a wait that doubles each time in a row, so a registry that is back takes it at once.
pub(super) fn unread(st: &mut State, itx: &mpsc::UnboundedSender<Inner>, peer: PeerId) {
    st.asking.remove(&peer);
    st.tell(&peer, Standing::Unreachable);
    let tries = st.unread.entry(peer).or_insert(0);
    *tries += 1;
    let wait = UNREAD_RETRY.saturating_mul(1 << (*tries - 1).min(16)).min(UNREAD_RETRY_MAX);
    later(itx, wait, Inner::AskAgain(peer));
}

pub(super) fn event_of<R: Registry, L: Listings, B: Bodies>(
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
            st.last_seen.insert(peer_id, Instant::now());
            // A peer that said it was leaving and opens a connection after it said so is back, and is judged afresh
            // like any peer met. Its old connections may not have closed yet: a node that stops and starts again at
            // once can connect before this node has noticed the old connections end, and waiting for them to go
            // would leave it turned away for a record's life.
            st.left.remove(&peer_id);
            st.reached(&peer_id, Reached::Yes);
            recount(swarm, st, &peer_id);
            if st.standing(&peer_id).is_none() {
                ask_who(swarm, st, peer_id);
            }
        }
        // A peer gone before it was judged takes the records held for it. A relay is one only while connected.
        // Nor is it being asked any more: it is asked again when it is next met.
        SwarmEvent::ConnectionClosed { peer_id, num_established: 0, .. } => {
            if !st.left.contains_key(&peer_id) {
                st.last_seen.insert(peer_id, Instant::now());
            }
            st.hop.remove(&peer_id);
            st.asking.remove(&peer_id);
            if st.standing(&peer_id).is_none() || st.unlisted.contains_key(&peer_id) {
                st.held.remove(&peer_id);
            }
            if st.standing(&peer_id).is_none() {
                st.tell(&peer_id, Standing::Unreachable);
            }
        }
        SwarmEvent::OutgoingConnectionError { peer_id: Some(peer), error, .. } => {
            if !swarm.is_connected(&peer) {
                if !st.asking.contains(&peer) {
                    st.tell(&peer, Standing::Unreachable);
                }
                st.reached(&peer, if matches!(error, libp2p::swarm::DialError::NoAddresses) { Reached::NoAddress } else { Reached::No });
                // A silent peer pinged for it that can't be dialled hasn't answered.
                if st.probing.contains_key(&peer) {
                    evict(swarm, st, peer);
                }
            }
        }
        SwarmEvent::Behaviour(BehaviourEvent::Ping(ping::Event { peer, result, .. })) => match result {
            Ok(_) => {
                st.last_seen.insert(peer, Instant::now());
                st.probing.remove(&peer);
            }
            // A release without ping: its connection opening is the only word on it.
            Err(ping::Failure::Unsupported) => {
                st.probing.remove(&peer);
            }
            // No answer on a connection that is open: a peer the table holds, or one admitted, has gone.
            Err(_) => {
                if st.admitted.contains_key(&peer) || st.probing.contains_key(&peer) {
                    evict(swarm, st, peer);
                }
            }
        },
        SwarmEvent::Behaviour(BehaviourEvent::Leaving(request_response::Event::Message { peer, message, .. })) => match message {
            request_response::Message::Request { request, channel, .. } => {
                let me = *swarm.local_peer_id();
                if goodbye_from(&request, &peer, &me, unix_now()) {
                    said_goodbye(swarm, st, peer);
                }
                let _ = swarm.behaviour_mut().leaving.send_response(channel, Left {});
            }
            request_response::Message::Response { request_id, .. } => goodbye_answered(st, request_id, true),
        },
        SwarmEvent::Behaviour(BehaviourEvent::Leaving(request_response::Event::OutboundFailure { request_id, .. })) => {
            goodbye_answered(st, request_id, false);
        }
        SwarmEvent::Behaviour(BehaviourEvent::Identify(identify::Event::Received { peer_id, info, .. })) => {
            // A peer older than the network takes is refused: a change older nodes can't mix with reaches the
            // network as they update, and none stays behind on it.
            // It wins over an admission it had, and over one still being read for it.
            if too_old(&info.agent_version, st.min_peer.as_ref()) {
                st.too_old.insert(peer_id);
                st.asking.remove(&peer_id);
                st.held.remove(&peer_id);
                st.unlisted.remove(&peer_id);
                st.routable.remove(&peer_id);
                drop_records(swarm, st, &peer_id);
                let wait = st.refusal_ttl;
                refuse(swarm, st, &peer_id, wait);
                let _ = swarm.disconnect_peer_id(peer_id);
            } else {
                // A peer refused for its version that comes back new enough is judged again.
                if st.too_old.remove(&peer_id) {
                    st.refused.remove(&peer_id);
                    ask_who(swarm, st, peer_id);
                }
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
            // A reservation that ended (its relay went, or stopped holding it) is replaced now: nothing else may happen
            // to ask for a while, and the relayed address went with it.
            if !st.stopping {
                relay_through(swarm, st);
            }
        }
        SwarmEvent::Behaviour(BehaviourEvent::Hello(request_response::Event::Message { peer, message, .. })) => match message {
            request_response::Message::Request { channel, .. } => {
                let _ = swarm.behaviour_mut().hello.send_response(channel, st.claim.clone());
            }
            // The registry read is bounded: one that hangs, or fails, leaves the peer unjudged (`unread`), never stuck
            // as being asked nor refused as unregistered.
            request_response::Message::Response { response: claim, .. } => {
                let (registry, itx, rules, wait) = (registry.clone(), itx.clone(), st.rules, st.registry_timeout);
                tokio::spawn(async move {
                    match tokio::time::timeout(wait, registry.identity(&claim.identity)).await {
                        Ok(Ok(identity)) => {
                            let verdict = admission::admit(&peer, &claim, identity.as_ref(), rules);
                            // A peer counts under the identity as the registry names it, never as the peer spelled it:
                            // "5" and "0x5" are one identity, and count once.
                            let claim = match (&verdict, &identity) {
                                (Ok(()), Some(i)) => Claim { identity: i.id.clone(), ..claim },
                                _ => claim,
                            };
                            let _ = itx.send(Inner::Judged(peer, claim, verdict));
                        }
                        Ok(Err(_)) | Err(_) => {
                            sut_reachable!("a peer was left unjudged because its registry read failed or timed out", &serde_json::json!({ "peer": peer.to_string() }));
                            let _ = itx.send(Inner::Unread(peer));
                        }
                    }
                });
            }
        },
        SwarmEvent::Behaviour(BehaviourEvent::Hello(request_response::Event::OutboundFailure { peer, .. })) => {
            // Still connected (the ask went out on a connection that closed, or timed out): no word on the peer, so
            // it is asked again later, as one whose identity couldn't be read is. Nothing else would ask it while
            // the connection stands.
            st.asking.remove(&peer);
            st.tell(&peer, Standing::Unreachable);
            if swarm.is_connected(&peer) {
                later(itx, UNREAD_RETRY, Inner::AskAgain(peer));
            } else {
                // Never judged, so nothing it sent is kept.
                st.held.remove(&peer);
            }
        }
        SwarmEvent::Behaviour(BehaviourEvent::Listings(request_response::Event::Message { peer, message, .. })) => match message {
            request_response::Message::Request { request, channel, .. } => {
                // A peer past its budget, or one asking while every slot it may take is busy and as many wait as may,
                // hears so at once, and may ask another provider.
                let now = Instant::now();
                if !st.listings_budget.take(peer, st.counts(&peer), now) {
                    refuse_listings(swarm, st, channel, "too many asks from this peer; ask again later");
                    return;
                }
                let payers = &st.payers;
                match st.listings_slots.ask(peer, (channel, request), now, |p| payers.rank(p, now)) {
                    Asked::Now(slot, (channel, ask)) => answer_listings(itx, listings, slot, channel, ask),
                    Asked::Waiting(ticket, out) => {
                        later(itx, SLOT_WAIT, Inner::Waited(true, ticket));
                        if let Some((channel, _)) = out {
                            refuse_listings(swarm, st, channel, budget::BUSY);
                        }
                    }
                    Asked::Refused((channel, _), why) => refuse_listings(swarm, st, channel, why),
                }
                debug_assert!(st.listings_slots.busy() <= st.slot_count, "listings answers in flight never exceed their slots");
                sut_always_less_than_or_equal_to!(st.listings_slots.busy(), st.slot_count, "listings answers in flight never exceed their slots");
            }
            request_response::Message::Response { request_id, response } => {
                if let Some(reply) = st.fetching.remove(&request_id) {
                    let _ = reply.send(match response.refused {
                        Some(why) => Err(format!("the provider refused: {why}")),
                        None => Ok(response.listings),
                    });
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
                // A peer past its rate, or one asking while every slot it may take is busy and as many wait as may,
                // hears so at once: a refusal costs a byte and tells the caller to try another provider.
                let now = Instant::now();
                if !st.bodies_budget.take(peer, st.counts(&peer), now) {
                    refuse_body(swarm, st, channel, "too many asks from this peer; ask again later");
                    return;
                }
                let payers = &st.payers;
                match st.body_slots.ask(peer, (channel, request), now, |p| payers.rank(p, now)) {
                    Asked::Now(slot, (channel, ask)) => answer_body(itx, bodies, slot, channel, ask),
                    Asked::Waiting(ticket, out) => {
                        later(itx, SLOT_WAIT, Inner::Waited(false, ticket));
                        if let Some((channel, _)) = out {
                            refuse_body(swarm, st, channel, budget::BUSY);
                        }
                    }
                    Asked::Refused((channel, _), why) => refuse_body(swarm, st, channel, why),
                }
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
        SwarmEvent::Behaviour(BehaviourEvent::Kad(e)) => kad_event(swarm, st, itx, e),
        SwarmEvent::Behaviour(BehaviourEvent::Gossip(gossipsub::Event::Message { propagation_source, message_id, message })) => {
            heard_change(swarm, st, itx, propagation_source, message_id, message)
        }
        _ => {}
    }
}

pub(super) fn kad_event(swarm: &mut Swarm<Behaviour>, st: &mut State, itx: &mpsc::UnboundedSender<Inner>, e: kad::Event) {
    match e {
        kad::Event::InboundRequest { request: kad::InboundRequest::AddProvider { record: Some(rec) } } => {
            st.load.add_provider += 1;
            let peer = rec.provider;
            match st.standing(&peer) {
                Some(Standing::Counts(_)) => keep_record(swarm, st, rec),
                // Not listed yet: held, kept if the registry lists it when it is asked again.
                Some(Standing::Refused) if st.unlisted.contains_key(&peer) => hold(&mut st.held, peer, rec),
                Some(_) => {}
                None => {
                    hold(&mut st.held, peer, rec);
                    if swarm.is_connected(&peer) {
                        ask_who(swarm, st, peer);
                    }
                }
            }
        }
        // The table met a peer it doesn't hold (a lookup's answer, a request over a connection). Inserts are by hand,
        // so it holds only peers that count; one that already counts belongs in it, wherever it was left out.
        kad::Event::RoutablePeer { peer, .. } | kad::Event::PendingRoutablePeer { peer, .. } | kad::Event::UnroutablePeer { peer } => {
            if matches!(st.standing(&peer), Some(Standing::Counts(_))) {
                sut_reachable!("a peer that counts and was missing from the table was put back", &serde_json::json!({ "peer": peer.to_string() }));
                into_table(swarm, st, &peer);
            }
        }
        kad::Event::InboundRequest { request: kad::InboundRequest::FindNode { .. } } => st.load.find_node += 1,
        kad::Event::InboundRequest { request: kad::InboundRequest::GetProvider { .. } } => st.load.get_providers += 1,
        kad::Event::OutboundQueryProgressed { result: QueryResult::RepublishProvider(_), .. } => st.load.announced += 1,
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
                            // The table's answer waits on each peer it asks for up to kad's own peer timeout, ten
                            // seconds, and a peer that has gone never answers. Once some providers are known the rest
                            // are waited for a connect timeout, no longer: a live peer answers in far less.
                            if found.is_empty() && !providers.is_empty() {
                                later(itx, st.connect_timeout, Inner::Enough(id));
                            }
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
