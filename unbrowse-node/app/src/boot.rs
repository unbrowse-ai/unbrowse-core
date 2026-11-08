//! What the node runs once it starts: the chain, the peers, the claim loop, and a clean stop.

use std::sync::Arc;

use crate::DEV;
use crate::commands::checks::verify_pass;
use crate::commands::funds::claim_all;
use crate::commands::publish::reprice;
use crate::node::{NodeInfo, Node, host_name, identity};
use crate::rootkey::{open_identity, root_store, keep_opening};
use crate::sync::{Locked, Shared};
use crate::terms::network_on;
use crate::{agents, api, autobounty, autolist, autostake, browse, browsers, chain, health, inflight, leak, learn, link, listing, network, owner_nodes, passkey, peers, report, reserve, rpc, share, sitepolicy, store, sync, telemetry, terms, update, watchtower, witness};

/// How long a boot step that failed waits before it is tried again, at first and at most.
const BOOT_RETRY: std::time::Duration = std::time::Duration::from_secs(2);
const BOOT_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(120);

pub(crate) fn backoff(wait: &mut std::time::Duration) -> std::time::Duration {
    let now = *wait;
    *wait = (*wait * 2).min(BOOT_RETRY_MAX);
    now
}

/// Starts the chain, trying again until it starts: an RPC that doesn't answer yet, or a devnet that can't start yet,
/// is said in the chain's status meanwhile.
pub(crate) async fn start_chain(n: &Arc<Node>) {
    let mut wait = BOOT_RETRY;
    loop {
        match n.chain.start().await {
            Ok(d) => {
                *n.chain_error.locked() = None;
                if let Some(net) = n.chain.network() {
                    let settlement = d.map(|d| format!("Settlement {:#x}", d.settlement)).or_else(|| n.chain.deployed().err()).unwrap_or_default();
                    eprintln!("chain: {} at {}; {settlement}", net.name, chain::url());
                }
                n.events.emit("chain", ());
                return;
            }
            Err(e) => {
                eprintln!("chain: {e}; trying again in {}s", wait.as_secs());
                *n.chain_error.locked() = Some(e);
                n.events.emit("chain", ());
                tokio::time::sleep(backoff(&mut wait)).await;
            }
        }
    }
}

/// Joins the peer network once the identity is unlocked, the owner has acknowledged the current terms and keeps the
/// node on it (joined as soon as they do both), trying again until it has joined.
pub(crate) async fn join_peers(n: Arc<Node>, port: u16) {
    let mut said_off = false;
    let mut said_old = false;
    let mut said_waiting: Option<String> = None;
    let mut wait = BOOT_RETRY;
    loop {
        if !n.unlocked() || !network_on() {
            if terms::standing(&store::load_settings()) == terms::Standing::KeptOff && !said_off {
                eprintln!("peers: off, the owner keeps this node off the peer network (`unbrowse-node network on` joins)");
                said_off = true;
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            continue;
        }
        if update::below_minimum() {
            if !said_old {
                eprintln!("peers: this node is older than the network takes ({}); it joins once it has updated", update::min_version().unwrap_or_default());
                said_old = true;
            }
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            continue;
        }
        if let Ok(me) = identity(&n) {
            link::note_joined(&me.address);
        }
        // Not before it is ready: a node that couldn't be paid or couldn't sign announces and serves nothing.
        if let Err(why) = health::to_join(&n) {
            if said_waiting.as_deref() != Some(why.as_str()) {
                eprintln!("peers: not joining yet, {why}");
                said_waiting = Some(why);
            }
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            continue;
        }
        let Ok(addr) = chain::owner_address(n.keys.as_ref()) else {
            tokio::time::sleep(backoff(&mut wait)).await;
            continue;
        };
        if let Err(e) = network::advertise(&format!("{addr:#x}"), port, &n.info.name) {
            eprintln!("network: couldn't advertise: {e}");
        }
        match peers::start(n.clone()).await {
            Ok(net) => {
                let _ = n.net.set(net);
                *health::JOIN_ERROR.locked() = None;
                return;
            }
            Err(e) => {
                eprintln!("peers: couldn't join the peer network yet, trying again in {}s: {e}", wait.as_secs());
                *health::JOIN_ERROR.locked() = Some(e.to_string());
                // A node that couldn't pay to register its identity tries again at its next retry, or at once when its wallet is funded or linked.
                tokio::select! {
                    _ = tokio::time::sleep(backoff(&mut wait)) => {}
                    _ = link::SIGNED_IN.notified() => wait = BOOT_RETRY,
                    _ = FUNDED.notified() => wait = BOOT_RETRY,
                }
            }
        }
    }
}

/// What the running node took at its start, and can't take back: the peer network's claim, peer key and registration
/// are made once, under the root key of that moment, and whether it seeds. The signer is read live, so a key swapped
/// under it (`wallet restore` from a shell, or the window's) signs at once while the network goes on as the old one.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Took {
    /// The address the node read its key as.
    pub(crate) address: String,
    /// On the peer network, and whether it joined as light.
    pub(crate) joined: Option<bool>,
}

/// Why the running node has to start over, if it does, given what it took, the key now, and the settings now. Only a
/// restart carries a change to any of these through everything that took them: the agents' keys, the swarm, the claims.
fn restart_for(took: &Took, key_now: &str, kept_off: bool, light_now: bool) -> Option<&'static str> {
    if !took.address.eq_ignore_ascii_case(key_now) {
        return Some("the node's key changed, and it goes on the network as the new one");
    }
    match took.joined {
        Some(_) if kept_off => Some("the owner took the node off the peer network"),
        Some(light) if light != light_now => Some("the owner changed how the node takes part in the peer network"),
        _ => None,
    }
}

/// Follows what the running node took at its start, and restarts it, once no call is under way, when that changes.
pub(crate) async fn watch_what_it_took(n: &Arc<Node>) {
    let mut joined = None;
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        let Ok(view) = identity(n) else { continue };
        let Ok(now) = chain::owner_address(n.keys.as_ref()) else { continue };
        let settings = store::load_settings();
        joined = n.peers().map(|_| joined.unwrap_or(settings.light));
        if let Some(why) = restart_for(&Took { address: view.address, joined }, &format!("{now:#x}"), !network_on(), settings.light) {
            eprintln!("node: restarting: {why}");
            match update::restart(n) {
                Ok(_) => return,
                Err(e) => eprintln!("node: couldn't restart ({e}): `unbrowse restart` does it by hand"),
            }
        }
    }
}

/// Claims what is due (`chain::claim_due`), reprices and holds once a minute, whenever the identity is unlocked and
/// Settlement can be used: on the peer network or off it, since what agents paid for is claimed either way (holding
/// does nothing off it, finding no routes to hold). Where Settlement couldn't be used at start, it is looked for again: soon after the RPC didn't
/// answer, rarely after it said there's none.
pub(crate) async fn claim_loop(n: &Arc<Node>) {
    const NONE_DEPLOYED_RETRY: std::time::Duration = std::time::Duration::from_secs(600);
    let mut wait = BOOT_RETRY;
    #[allow(unused_variables, unused_assignments)]
    let mut failed_before = false;
    loop {
        if !n.unlocked() {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            continue;
        }
        if n.chain.deployed().is_err() {
            match n.chain.find_settlement().await {
                Ok(()) => {
                    wait = BOOT_RETRY;
                    n.events.emit("chain", ());
                }
                Err(chain::Missing::Unreachable(_)) => {
                    tokio::time::sleep(backoff(&mut wait)).await;
                    continue;
                }
                // On a live network with no Settlement deployed there is nothing to claim or price.
                Err(chain::Missing::Absent(_)) => {
                    tokio::time::sleep(NONE_DEPLOYED_RETRY).await;
                    continue;
                }
            }
        }
        #[allow(unused_variables)]
        let started = std::time::Instant::now();
        // What became of the writes that must not go twice, and of a write holding back every one after it.
        inflight::pass(&rpc::ProviderBuilder::new().connect_http(chain::url())).await;
        if let Ok(keys) = n.key() {
            if let Err(e) = chain::unstick(keys).await {
                eprintln!("writes: {e}");
            }
        }
        autostake::pass(n).await;
        verify_pass(n).await;
        let claimed = claim_all(n, chain::ClaimWhen::Worth(store::load_settings().claim_gas_share())).await;
        // The claim pass completes once the chain answers again, whatever held up the one before.
        sut_sometimes!(claimed.is_ok() && failed_before, "a claim pass completed after the one before it failed");
        #[allow(unused_assignments)]
        {
            failed_before = claimed.is_err();
        }
        if let Err(e) = claimed {
            eprintln!("claims: {e}");
        }
        // What its agents signed goes to its watchtowers as it grows, so the lines are claimed if this node goes away.
        watchtower::hand_over(n).await;
        if let Err(e) = reprice(n).await {
            eprintln!("pricing: {e}");
        }
        peers::hold_tick(n).await;
        leak::drop_kept_bodies();
        // Domain requests that drew this wallet as a witness, and the node's own (R4.15).
        witness::pass(n).await;
        // The policies of the sites the node's routes call, at most once an epoch (R4.17).
        sitepolicy::refresh_all(&n.chain, store::load_routes().into_iter().map(|r| r.site)).await;
        share::check_kept(n).await;
        share::watch(n).await;
        share::trim(n).await;
        autolist::tick(n).await;
        // Bounty reports, releases and answers the owner's agent judged, and declines before a window ends (spec §88).
        autobounty::pass(n).await;
        // Roots for listings that wait on the reserve's poster, and, on the poster, its root when one is due (R2.20).
        reserve::tick(n).await;
        // Stake that finished cooling off its routes (R6.24), one epoch, comes back with no word from the owner.
        if let Ok(keys) = n.key() {
            match chain::withdraw_unb_due(&n.chain, keys).await {
                Ok(Some(tx)) => eprintln!("stake: UNB that cooled off its routes came back ({tx})"),
                Ok(None) => {}
                Err(e) => eprintln!("stake: {e}"),
            }
        }
        // Which deposit each key pays from, read again each pass: a wallet's deposit that ran dry moves its keys to the
        // node's own within a minute, not at the next hourly upkeep.
        owner_nodes::follow(n).await;
        top_up(n).await;
        // Every chain call it makes is bounded (rpc.rs), so a pass ends even while the chain doesn't answer.
        sut_reachable!("a node's background pass of claims, pricing and holding completed");
        sut_sometimes!(
            started.elapsed() > std::time::Duration::from_secs(120),
            "a background pass completed after the chain held it up for over two minutes",
            &serde_json::json!({ "seconds": started.elapsed().as_secs() })
        );
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}

/// Woken when the node's own top-up deposits: a node that couldn't pay to register its identity (its first top-up)
/// tries to join again at once, so the first top-up also registers it.
pub static FUNDED: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Moves Settlement's USDC the wallet holds into the deposit while the deposit is below the owner's floor, at most once
/// a pass, for an owner who holds USDC of their own. Whether it deposited. It does this even while the owner's wallet
/// grants every key (spec §76.1): a key falls back to the node's own deposit whenever the wallet's can't cover a call
/// (`owner_nodes::pays_from_wallet`), so that deposit is kept filled. The gas the node needs stays in its wallet.
pub async fn top_up(n: &Node) -> bool {
    let Ok(keys) = n.key() else { return false };
    let s = store::load_settings();
    match chain::top_up(&n.chain, keys, s.deposit_floor_usdc, s.gas_reserve_usdc).await {
        Ok(Some(_)) => {
            n.events.emit("activity", ());
            FUNDED.notify_waiters();
            true
        }
        Ok(None) => false,
        Err(e) => {
            // Settlement not deployed yet, or no gas: the next pass asks again.
            if n.chain.deployed().is_ok() {
                eprintln!("deposit: {e}");
            }
            false
        }
    }
}

/// Resolves when the owner or the system asks the node to stop, naming how.
async fn stop_asked() -> &'static str {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let (Ok(mut term), Ok(mut int), Ok(mut hup)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt()), signal(SignalKind::hangup())) else {
            return std::future::pending().await;
        };
        tokio::select! {
            _ = term.recv() => "asked to stop (SIGTERM)",
            _ = int.recv() => "interrupted (SIGINT)",
            _ = hup.recv() => "its terminal closed (SIGHUP)",
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows;
        let (Ok(mut c), Ok(mut close), Ok(mut shutdown)) = (windows::ctrl_c(), windows::ctrl_close(), windows::ctrl_shutdown()) else {
            return std::future::pending().await;
        };
        tokio::select! {
            _ = c.recv() => "interrupted (Ctrl-C)",
            _ = close.recv() => "its console closed",
            _ = shutdown.recv() => "the system is shutting down",
        }
    }
}

/// Runs the node until it is asked to stop: the key opened on a thread of its own, the agent API served, the chain and
/// the peers joined, each retried until it works.
pub fn run() {
    // A newer release unpacked here runs instead of this one.
    update::run_newest();
    // Settings a newer node wrote stop this one from starting: run on the defaults instead, it could turn back on
    // what the owner turned off there.
    if let Err(e) = store::settings_readable() {
        eprintln!("{e}");
        std::process::exit(1);
    }
    passkey::announce();
    autolist::announce();
    terms::announce();
    // The browsers outlive a restart, and so do the pages that hold a secret and the tabs scripts ran in.
    browse::restore_holds();
    browse::find_browsers();
    unbrowse_learn::egress::allow_private(store::load_settings().private_network);
    let rt = tokio::runtime::Runtime::new().expect("runtime");
    rt.block_on(async {
        let keys = match root_store() {
            Ok(k) => k,
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        };
        let port = store::api_port();
        let owner_token = match api::owner_token() {
            Ok(t) => t,
            Err(e) => {
                eprintln!("making the owner's token: {e}");
                std::process::exit(1);
            }
        };
        let node = Arc::new(Node {
            keys,
            identity: std::sync::RwLock::new(None),
            info: NodeInfo { name: host_name(), version: env!("CARGO_PKG_VERSION").into(), api_port: port, dev: DEV },
            walks: learn::Walks::default(),
            chain: chain::Chain::default(),
            chain_error: std::sync::Mutex::new(None),
            events: api::Events::default(),
            net: std::sync::OnceLock::new(),
            share: share::Share::kept(&store::home()),
        });
        // The browser walks and browsing launch, when there is one. None is fetched here: the browser is an add-on,
        // fetched the first time something needs it (`browsers::ensure`) or by `unbrowse browser install`, and the
        // node serves everything else without it.
        browsers::apply();
        update::run(node.clone());
        // The first Keychain read can wait on a macOS dialog for as long as the owner takes, so it runs on its own
        // thread and nothing else holds for it.
        let n = node.clone();
        std::thread::spawn(move || {
            keep_opening(
                || root_store().and_then(|k| open_identity(k.as_ref())),
                |read| {
                    *n.identity.writing() = Some(read);
                    n.events.emit("identity", ());
                },
                std::thread::sleep,
            );
        });
        // Once the key is readable, the node says it started: signed by that key, and naming its owner if linked.
        let n = node.clone();
        tokio::spawn(async move {
            while !n.unlocked() {
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
            if n.unlocked() {
                if let Ok(me) = identity(&n) {
                    link::note_joined(&me.address);
                }
                link::tell(&n, "node_started");
                // The first agent key, made by the node itself so agents connect with no key for the owner to make
                // (`unb connect`); local, no chain write. Then its grants kept current, hourly.
                if let Ok(keys) = n.key() {
                    match agents::ensure_first(keys, n.info.api_port) {
                        Ok(Some(a)) => eprintln!("agents: made the first agent key, {} (`unbrowse connect` registers it with Claude Code)", a.name),
                        Ok(None) => {}
                        Err(e) => eprintln!("agents: couldn't make the first agent key: {e}"),
                    }
                }
                sync::keep_running("agents", move || {
                    let n = n.clone();
                    async move {
                        loop {
                            agents::keep_granted(&n).await;
                            // A copy's credit goes final a week after its first paid use: an hourly look is ample.
                            if let Ok(keys) = n.key() {
                                if let Err(e) = listing::contest(&n.chain, keys).await {
                                    eprintln!("listing: contesting a credit: {e}");
                                }
                            }
                            tokio::select! {
                                _ = tokio::time::sleep(std::time::Duration::from_secs(3_600)) => {}
                                _ = link::SIGNED_IN.notified() => {}
                            }
                        }
                    }
                })
                .await;
            }
        });
        // Pages agents left open close once they go idle, whatever the chain is doing: a node whose chain doesn't answer
        // still runs browsers. Closing one waits on the site's browser, so it stays off the runtime's threads.
        tokio::spawn(async {
            loop {
                tokio::time::sleep(browse::SWEEP_EVERY).await;
                let _ = tokio::task::spawn_blocking(browse::sweep_idle).await;
            }
        });
        // The chain: start it, then claim what agents paid for, once a minute (FR-6b: claimed automatically,
        // batched, always inside the payer's window). Each step that can fail at boot is tried again until it
        // works, so a node that booted while its chain didn't answer comes all the way up once it does.
        let n = node.clone();
        tokio::spawn(async move {
            start_chain(&n).await;
            let peers = n.clone();
            tokio::spawn(sync::keep_running("peers", move || join_peers(peers.clone(), port)));
            let watched = n.clone();
            tokio::spawn(sync::keep_running("what the node took", move || {
                let n = watched.clone();
                async move { watch_what_it_took(&n).await }
            }));
            sync::keep_running("claims", move || {
                let n = n.clone();
                async move { claim_loop(&n).await }
            })
            .await;
        });
        eprintln!("unbrowse-node: agents and the window reach this node at 127.0.0.1:{port}");
        telemetry::start(&node.info.version, DEV);
        report::start(&node.info.version, DEV, &node.info.name);
        // A stop the owner or the system asks for (SIGTERM from a service stop or a logout, SIGINT from the terminal,
        // SIGHUP when it closes) is a clean one: the node tells its peers it is leaving before it goes, so it drops
        // out of every lookup at once rather than when its records lapse. A crash says nothing; the records' short
        // life covers it.
        tokio::select! {
            served = api::serve(node.clone(), port, owner_token) => {
                if let Err(e) = served {
                    eprintln!("agent API: {e}");
                    peers::leave(&node).await;
                    std::process::exit(1);
                }
            }
            why = stop_asked() => {
                eprintln!("unbrowse-node: {why}: leaving the peer network and stopping");
                peers::leave(&node).await;
                std::process::exit(0);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the running node took at its start, changed since: the key under it, or the owner's word on the network. Each
    /// reaches the swarm, the claims and the agents' keys only through a restart.
    #[test]
    fn a_change_to_what_the_node_took_at_its_start_restarts_it() {
        let took = |joined| Took { address: "0xABC".into(), joined };
        assert_eq!(restart_for(&took(Some(false)), "0xabc", false, false), None, "the same key, however it is written");
        assert!(restart_for(&took(Some(false)), "0xdef", false, false).unwrap().contains("key changed"));
        assert!(restart_for(&took(None), "0xdef", false, false).is_some(), "on the network or not: the agents' keys were made from it");
        assert!(restart_for(&took(Some(false)), "0xabc", true, false).unwrap().contains("off the peer network"));
        assert_eq!(restart_for(&took(None), "0xabc", true, false), None, "kept off, and not on it");
        assert!(restart_for(&took(Some(false)), "0xabc", false, true).is_some(), "light from now on");
        assert_eq!(restart_for(&took(None), "0xabc", false, true), None, "it joins light by itself");
    }
}
