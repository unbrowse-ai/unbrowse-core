//! Leaving the network cleanly, and hearing that a peer has: a signed notice to the peers that may hold this
//! node's records, and what a node forgets of a peer whose notice it reads.

use super::*;

/// The bytes a leaving notice signs: who leaves, whom it tells, and when, after `LEAVING_DOMAIN`.
pub(super) fn leaving_bytes(from: &PeerId, to: &PeerId, at: u64) -> Vec<u8> {
    [LEAVING_DOMAIN, &from.to_bytes(), &to.to_bytes(), &at.to_be_bytes()].concat()
}

pub(super) fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The notice `key`'s node sends `to` when it leaves, at `at`.
pub(super) fn leaving_notice(key: &Keypair, to: &PeerId, at: u64) -> Option<Leaving> {
    let me = key.public().to_peer_id();
    let sig = key.sign(&leaving_bytes(&me, to, at)).ok()?;
    Some(Leaving { key: key.public().encode_protobuf(), to: to.to_string(), at, sig })
}

/// Whether `notice`, which `from` sent this node `me` at `now`, is `from` saying it is leaving: its key is `from`'s,
/// it is addressed to `me`, its time is within `LEAVING_SKEW` of `now`, and `from`'s key signed it. Anything else is
/// a goodbye nobody can vouch for, and changes nothing.
pub(super) fn goodbye_from(notice: &Leaving, from: &PeerId, me: &PeerId, now: u64) -> bool {
    let Ok(key) = PublicKey::try_decode_protobuf(&notice.key) else { return false };
    key.to_peer_id() == *from
        && notice.to.parse::<PeerId>().is_ok_and(|to| to == *me)
        && notice.at.abs_diff(now) <= LEAVING_SKEW
        && key.verify(&leaving_bytes(from, me, notice.at), &notice.sig)
}

/// Leaves: withdraws every record this node provides, so the table announces none again, and tells every peer that
/// counts and was connected within a record's life, connected ones first, that it is leaving. Those are the peers that
/// may hold its records: a record is announced to peers met then, and lasts `provider_ttl`. `reply` hears how many
/// answered, once all have or failed; `Net::stop` waits for it no longer than `goodbye_within`.
pub(super) fn leave(swarm: &mut Swarm<Behaviour>, st: &mut State, reply: oneshot::Sender<usize>) {
    st.stopping = true;
    let kad = &mut swarm.behaviour_mut().kad;
    let provided: Vec<RecordKey> = kad.store_mut().provided().map(|r| r.key.clone()).collect();
    for key in provided {
        kad.stop_providing(&key);
    }
    let mut told: Vec<(Live, PeerId)> = st
        .admitted
        .keys()
        .filter(|p| matches!(st.standing(p), Some(Standing::Counts(_))))
        .map(|p| (st.live(swarm, p), *p))
        .filter(|(live, _)| *live != Live::Unknown)
        .collect();
    told.sort();
    told.truncate(MAX_GOODBYES);
    let at = unix_now();
    for (_, peer) in told {
        let Some(notice) = leaving_notice(&st.key, &peer, at) else { continue };
        st.goodbyes.insert(swarm.behaviour_mut().leaving.send_request(&peer, notice));
    }
    st.heard_goodbye = 0;
    if st.goodbyes.is_empty() {
        let _ = reply.send(0);
    } else {
        st.leave = Some(reply);
    }
}

/// A goodbye this node sent was answered, or failed.
pub(super) fn goodbye_answered(st: &mut State, id: OutboundRequestId, heard: bool) {
    if st.goodbyes.remove(&id) {
        st.heard_goodbye += usize::from(heard);
        if st.goodbyes.is_empty() {
            if let Some(reply) = st.leave.take() {
                let _ = reply.send(st.heard_goodbye);
            }
        }
    }
}

/// `peer` said, and signed, that it is leaving. Every provider record this node holds for it goes, for every key, and
/// it leaves the routing table and its admission: no lookup finds it here, and none counts it, until it connects anew
/// and is admitted again.
pub(super) fn said_goodbye(swarm: &mut Swarm<Behaviour>, st: &mut State, peer: PeerId) {
    st.left.insert(peer, Instant::now());
    unadmit(swarm, st, &peer);
    st.asking.remove(&peer);
    st.held.remove(&peer);
    st.probing.remove(&peer);
    st.last_seen.remove(&peer);
    st.routable.remove(&peer);
    drop_records(swarm, st, &peer);
    st.tell(&peer, Standing::Unreachable);
    st.reached(&peer, Reached::No);
    relay_through(swarm, st);
}
