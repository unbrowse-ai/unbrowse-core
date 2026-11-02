//! Whether the node is alive, and whether it is ready, said apart as a probe would read them (`GET /v1/health`). A
//! node that answers is alive. A local node (no sign-in yet) is ready once its root key and identity are: it needs no
//! chain (R1.35). A signed-in one is ready once each part it needs to take part in the network is up: its chain, the
//! Settlement contract on it, its root key, the identity that key makes, and the peer network.
//!
//! The node joins the peer network, where it announces sites and serves bodies, only once its owner has signed in and
//! its chain, Settlement and key are ready (`to_join`): a node no one signed in to is local (R1.35): a node that couldn't be paid, or couldn't sign what it serves, never offers to serve.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::{chain, update, Node};
use crate::sync::Locked;

/// One part of readiness: whether it is up, and what it is or why not, in a line.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Check {
    pub ok: bool,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Health {
    /// Always true in an answer: a node that isn't alive doesn't answer.
    pub alive: bool,
    /// Every check is ok.
    pub ready: bool,
    pub checks: BTreeMap<&'static str, Check>,
}

fn check(r: Result<String, String>) -> Check {
    match r {
        Ok(detail) => Check { ok: true, detail },
        Err(detail) => Check { ok: false, detail },
    }
}

/// The chain answers: the live network's RPC as the chain it is named for, or the devnet started.
fn chain_up(n: &Node) -> Result<String, String> {
    if let Some(e) = n.chain_error.locked().clone() {
        return Err(e);
    }
    match (n.chain.network(), n.chain.deployed()) {
        (Some(net), _) => Ok(format!("{} at {}", net.name, chain::url())),
        (None, Ok(_)) => Ok(format!("the devnet at {}", chain::url())),
        (None, Err(_)) => Err("the chain is still starting".into()),
    }
}

fn settlement(n: &Node) -> Result<String, String> {
    n.chain.deployed().map(|d| format!("Settlement {:#x}", d.settlement))
}

fn keys(n: &Node) -> Result<String, String> {
    n.key().map(|_| "the root key is readable".to_string())
}

fn identity(n: &Node) -> Result<String, String> {
    chain::owner_address(n.key()?).map(|a| format!("{a:#x}"))
}

fn network(n: &Node) -> Result<String, String> {
    if !crate::network_on() {
        return Ok("off: the owner keeps this node off the peer network".into());
    }
    if !signed_in(n) {
        return Ok(LOCAL.into());
    }
    if update::below_minimum() {
        return Err(format!("this node is older than the network takes ({}): it joins once it has updated", update::min_version().unwrap_or_default()));
    }
    if n.net.get().is_some() {
        return Ok("joined".into());
    }
    to_join(n).and(Err("joining".into()))
}

/// What a node whose owner hasn't signed in is: local, and ready as that (R1.35).
pub const LOCAL: &str = "local: the owner hasn't signed in, so routes stay on this node and it joins no network (sign in to share and use others' routes)";

/// Whether the owner has signed in on this node (`link::signed_in`): a local node joins nothing.
fn signed_in(n: &Node) -> bool {
    let Some(me) = n.key().ok().and_then(|k| chain::owner_address(k).ok()) else { return false };
    crate::link::load(&format!("{me:#x}")).is_some()
}

/// What must be ready before the node joins the peer network: the owner's sign-in, its chain, Settlement, and its root key. Else the first
/// that isn't, and why.
pub fn to_join(n: &Node) -> Result<(), String> {
    if !signed_in(n) {
        return Err(LOCAL.into());
    }
    chain_up(n).map_err(|e| format!("waiting for the chain: {e}"))?;
    settlement(n).map_err(|e| format!("waiting for Settlement: {e}"))?;
    keys(n).map_err(|e| format!("waiting for the root key: {e}"))?;
    Ok(())
}

/// Where the node stands now.
pub fn of(n: &Node) -> Health {
    // A local node needs no chain (R1.35): until the owner signs in, the chain and Settlement are said, never awaited.
    let local = !signed_in(n);
    let needed = |r: Result<String, String>| match r {
        Err(e) if local => Ok(format!("not needed until sign-in ({e})")),
        r => r,
    };
    let checks: BTreeMap<&'static str, Check> = [
        ("chain", check(needed(chain_up(n)))),
        ("settlement", check(needed(settlement(n)))),
        ("keys", check(keys(n))),
        ("identity", check(identity(n))),
        ("network", check(network(n))),
    ]
    .into();
    Health { alive: true, ready: checks.values().all(|c| c.ok), checks }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::Shared;
    use crate::{arc, store, testchain};
    use std::sync::Arc;

    /// A node whose chain hasn't started is alive and not ready, and says what it waits for; the key and the identity
    /// it holds are ready already.
    #[test]
    fn a_node_whose_chain_has_not_started_is_alive_but_not_ready() {
        let _home = store::scratch_home("health-start");
        let n = testchain::node("health");
        let h = of(&n);
        assert!(h.alive && h.ready, "a local node needs no chain to be ready: {h:?}");
        assert!(h.checks["chain"].detail.starts_with("not needed until sign-in"), "{h:?}");
        assert!(h.checks["keys"].ok && h.checks["identity"].ok, "{h:?}");
        assert_eq!(to_join(&n).unwrap_err(), LOCAL, "no one signed in: the node is local");
        assert!(h.checks["network"].ok, "local is a node's ready state before sign-in");
        testchain::sign_in(&n);
        let h = of(&n);
        assert!(h.alive && !h.ready, "signed in, it waits for its chain");
        assert!(!h.checks["chain"].ok && !h.checks["settlement"].ok);
        assert!(to_join(&n).unwrap_err().contains("waiting for the chain"));
        // Waiting on the Keychain: not ready on the key either.
        *n.identity.writing() = None;
        assert!(!of(&n).checks["keys"].ok && !of(&n).checks["identity"].ok);
    }

    /// A node on a live network with no Settlement on it: its chain answers, and it is alive but not ready. Its health
    /// says so over its port, and it never joins the peer network, so it announces and serves nothing, until
    /// Settlement is there. `cargo test -p unbrowse-node-app no_settlement -- --ignored` (needs Anvil).
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "needs Anvil"]
    async fn a_node_with_no_settlement_is_alive_but_not_ready_and_does_not_serve() {
        let _one = testchain::one_at_a_time().await;
        let home = testchain::home("health-no-settlement");
        let anvil = testchain::Anvil::start(arc::ARC_TESTNET.chain_id).await;
        let _env = testchain::Env::set(&[("UNBROWSE_CHAIN", "arc-testnet".into()), ("UNBROWSE_RPC", anvil.url())]);
        let n = testchain::node("no-settlement");
        let started = n.clone();
        tokio::time::timeout(std::time::Duration::from_secs(30), crate::start_chain(&started)).await.expect("the chain answers");
        // Signed in: the chain and Settlement are what it needs now.
        testchain::sign_in(&n);

        let h = of(&n);
        assert!(h.alive && !h.ready, "{h:?}");
        assert!(h.checks["chain"].ok, "{h:?}");
        assert!(!h.checks["settlement"].ok, "{h:?}");
        assert!(to_join(&n).unwrap_err().contains("waiting for Settlement"));

        // Over the node's own port, as a probe reads it.
        let port = testchain::free_port();
        let served = n.clone();
        let h2 = home.clone();
        tokio::spawn(async move {
            store::use_home(&h2);
            let _ = crate::api::serve(served, port, "owner".into()).await;
        });
        let url = format!("http://127.0.0.1:{port}/v1/health");
        let mut answer = None;
        for _ in 0..50 {
            if let Ok(r) = reqwest::get(&url).await {
                answer = Some((r.status(), r.json::<serde_json::Value>().await.unwrap()));
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let (status, body) = answer.expect("the node answers its health");
        assert!(status.is_success());
        assert_eq!((body["alive"].clone(), body["ready"].clone()), (serde_json::json!(true), serde_json::json!(false)), "{body}");
        assert_eq!(body["checks"]["settlement"]["ok"], serde_json::json!(false), "{body}");

        // It doesn't join, so nothing is announced or served, however long it waits.
        let joining = Arc::clone(&n);
        assert!(tokio::time::timeout(std::time::Duration::from_secs(5), crate::join_peers(joining, port)).await.is_err(), "join_peers returned");
        assert!(n.net.get().is_none(), "joined the peer network with no Settlement");
        crate::chain::forget_live();
    }
}
