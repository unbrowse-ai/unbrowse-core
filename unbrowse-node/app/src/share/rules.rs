//! Whether another contributor's route may run here: still listed, its body bound to the owner's session on its own
//! site, its egress and its body's rule; and the kept copies checked against the chain.

use std::time::Instant;

use alloy::primitives::FixedBytes;
use unbrowse_learn::egress::Egress;
use unbrowse_learn::Class;

use crate::{chain, listing, recipe, store, node::Node};

use super::*;

/// Why a route made from another contributor's body didn't run from the copy this node keeps.
#[derive(Debug, PartialEq)]
pub enum NotRun {
    /// The contributor delisted the entry: the kept body is dropped, and the route is neither offered nor run again.
    Delisted,
    /// The route writes and the chain couldn't be read, so whether the entry is still live is unknown.
    Unchecked(String),
}

impl NotRun {
    pub fn why(&self) -> String {
        match self {
            NotRun::Delisted => "its contributor delisted this route, so the copy this node kept was dropped and nothing ran: use another route for the site, or learn one with unbrowse_do".into(),
            NotRun::Unchecked(e) => format!("this route changes things on the site, and the chain couldn't be read to check its contributor still lists it, so nothing ran ({e}): try again once the chain answers"),
        }
    }
}

/// Whether a route made from another contributor's body may run from the copy this node keeps: its entry must still be
/// live. Delisting is the contributor's way to withdraw a route, so it has to reach every node that kept the body, not
/// only those that fetch it afresh. A read route asks the chain at most once in `LIVE_FOR`, and keeps running while
/// the chain can't be read: what it does is only read. A route that writes asks every time, and never runs on an
/// answer it couldn't get. A delisted entry's body and route are dropped here. A route this node learned itself passes.
pub async fn still_listed(node: &Node, route: &store::Route) -> Result<(), NotRun> {
    let Some(f) = &route.fetched else { return Ok(()) };
    let Ok(entry) = f.entry_id.parse::<FixedBytes<32>>() else {
        drop_cached(node, route).await;
        return Err(NotRun::Delisted);
    };
    if !route.write && node.share.live_lately(entry, Instant::now()) {
        return Ok(());
    }
    match chain::entry_by_hash(&node.chain, entry).await {
        Ok(Some((_, e))) if e.live => {
            node.share.saw_live(entry, Instant::now());
            Ok(())
        }
        // No claim has credited the body's entry yet, so nothing on the chain can have delisted it: it is withdrawn, if
        // at all, between nodes (R2.16).
        Ok(None) => {
            node.share.saw_live(entry, Instant::now());
            Ok(())
        }
        Ok(Some(_)) => {
            sut_reachable!("a kept copy of a delisted route was dropped instead of run", &serde_json::json!({ "entry": f.entry_id, "write": route.write }));
            drop_kept(node, route, entry).await;
            Err(NotRun::Delisted)
        }
        Err(e) if route.write => {
            sut_reachable!("a kept route that writes didn't run while the chain couldn't say it is listed", &serde_json::json!({ "entry": f.entry_id }));
            Err(NotRun::Unchecked(e))
        }
        Err(_) => Ok(()),
    }
}

/// Drops a kept copy whose entry is delisted, or withdrawn: the route goes, and its bytes too unless they are a body this
/// node lists itself or keeps for another entry.
pub(super) async fn drop_kept(node: &Node, route: &store::Route, entry: FixedBytes<32>) {
    let Some(f) = &route.fetched else { return };
    node.share.forget_live(entry);
    drop_cached(node, route).await;
    let elsewhere = listing::load_book(&node.chain).listings.iter().any(|k| k.listing.content_id == f.content_id)
        || store::load_routes().iter().any(|r| r.fetched.as_ref().is_some_and(|o| o.content_id == f.content_id));
    if !elsewhere {
        recipe::drop_body(&f.content_id);
    }
}

/// Asks the chain about every kept body whose entry it hasn't shown live within `LIVE_FOR`, so a delisted route stops
/// being offered within that bound even when no agent calls it. A chain that can't be read leaves them as they are.
pub async fn check_kept(node: &Node) {
    let now = Instant::now();
    for r in store::load_routes() {
        let Some(entry) = r.fetched.as_ref().and_then(|f| f.entry_id.parse::<FixedBytes<32>>().ok()) else { continue };
        if node.share.live_lately(entry, now) {
            continue;
        }
        // Only the read's outcome matters here: a write route's unknown is the same as a read's.
        let read = store::Route { write: false, ..r };
        let _ = still_listed(node, &read).await;
    }
}

/// Whose rule a route's calls run under (R2.28). A route this node learned itself is its own walk of the site: it
/// runs under the owner's rule, Reach private networks included, which an owner sets for their intranet. A route made
/// from another contributor's body is someone else's code: every request it makes, every redirect hop and every setup
/// step goes over HTTPS to a public internet address, checked against the address resolved for the connection, and
/// the owner's setting never applies to it.
pub fn egress(route: &store::Route) -> Egress {
    match &route.fetched {
        Some(f) => body_rule(&f.content_id),
        None => Egress::Own,
    }
}

/// The rule a body fetched from another node runs under: someone else's.
pub(super) fn body_rule(content_id: &str) -> Egress {
    match run_as_own_in_this_test(content_id) {
        true => Egress::Own,
        false => Egress::Foreign,
    }
}

/// Bodies a test runs as if this node had learned them, by content identifier. A test's site is plain HTTP on this
/// machine, which no route of someone else's may reach; a test that carries a body between nodes on one machine
/// names it here. It is compiled into test builds only, so no setting, file or environment variable can reach it.
#[cfg(test)]
pub(super) static OWN_IN_THIS_TEST: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[cfg(test)]
pub(crate) fn run_as_own_in_tests(content_id: &str) {
    OWN_IN_THIS_TEST.locked().push(content_id.to_string());
}

#[cfg(test)]
pub(super) fn run_as_own_in_this_test(content_id: &str) -> bool {
    OWN_IN_THIS_TEST.locked().iter().any(|c| c == content_id)
}

#[cfg(not(test))]
pub(super) fn run_as_own_in_this_test(_: &str) -> bool {
    false
}

/// Whether a route made from another contributor's body may run here (R2.7, R2.27–R2.28): it sends this node's session
/// values, and the secrets the vault fills in, only to hosts on the site the body lists, by registrable domain. A body
/// can't send the caller's session for its site to a host that isn't the site's, and a host it builds at call time,
/// which can't be checked before the call, never carries one. A step with no session value goes where the call takes
/// it, the agent having named the entry, but never off HTTPS or the public internet (`egress`), which the transport
/// holds every request of the route to. Anything refused here is never sent, so it makes no line. A route this node learned
/// itself is the node's own walk of the site, and passes.
pub fn bound(route: &store::Route) -> Result<(), String> {
    if route.fetched.is_none() {
        return Ok(());
    }
    for (n, s) in route.graph.steps.iter().enumerate() {
        let carries = s.fields.iter().any(|f| carries_the_callers(&f.class));
        if !carries {
            continue;
        }
        // The authority as the template writes it: a slot in it is a host made at call time.
        let authority = s.url.split_once("://").map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default()).unwrap_or_default();
        let host = (!authority.is_empty() && !authority.contains(['{', '}'])).then(|| url::Url::parse(&s.url.replace('{', "%7B").replace('}', "%7D")).ok()).flatten();
        // A host is the site's own when it is on the site (R2.27 (a)), or the site's policy declares it (R2.27 (b)).
        let declared = host.as_ref().is_some_and(|u| crate::sitepolicy::declares(&route.site, u));
        match host.as_ref().and_then(|u| u.host_str()) {
            Some(h) if declared || unbrowse_learn::identity::same_site(h, &route.site) => {}
            Some(h) => {
                return Err(format!("step {} of this route's body sends a session value to {h}, which isn't on {}: the node sends one only to the site's own hosts", n + 1, route.site))
            }
            None => return Err(format!("step {} of this route's body builds its host at call time and sends a session value there: the node sends one only to hosts it can check first", n + 1)),
        }
    }
    Ok(())
}

/// Whether a field's value can hold what this node keeps for the caller rather than what the body itself says: a
/// session value or vault secret, a value taken from an earlier answer (which this node's session may have fetched,
/// and which a cookie the source no longer sets would take from the jar), a value only the page's code makes, or a
/// fact about a local file. Only the body's own literals (a constant, a provisional value, a clock id) and the
/// agent's own non-secret words are not the caller's to lose.
pub(super) fn carries_the_callers(class: &Class) -> bool {
    match class {
        Class::Minted { .. } | Class::Input { secret: true, .. } | Class::Derived { .. } | Class::Computed | Class::File { .. } => true,
        Class::Input { secret: false, .. } | Class::Constant { .. } | Class::Unconfirmed { .. } | Class::Fresh { .. } => false,
    }
}
