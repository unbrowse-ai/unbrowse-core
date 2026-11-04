//! What a running node does on its own: start the chain, join the peer network, and the minute's pass of claims,
//! checks, pricing, holding and upkeep. Each boot step that fails is tried again, backing off, until it works.

use std::collections::HashMap;
use std::sync::Arc;

use crate::sync::Locked;
use crate::node::{network_on, Node};
use crate::node::market::{check_through, claim_all, reprice, run_check};
use crate::{autolist, autostake, chain, health, leak, link, network, owner_nodes, peers, reserve, share, sitepolicy, store, update, watchtower, witness};

/// How long a boot step that failed waits before it is tried again, at first and at most.
pub(crate) const BOOT_RETRY: std::time::Duration = std::time::Duration::from_secs(2);

pub(crate) const BOOT_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(120);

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

/// Joins the peer network once the identity is unlocked and the owner keeps the node on it (joined as soon as they
/// turn it back on), trying again until it has joined.
pub(crate) async fn join_peers(n: Arc<Node>, port: u16) {
    let mut said_off = false;
    let mut said_old = false;
    let mut said_waiting: Option<String> = None;
    let mut wait = BOOT_RETRY;
    loop {
        if !n.unlocked() || !network_on() {
            if !network_on() && !said_off {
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

/// Claims what is due (`chain::claim_due`), reprices and holds once a minute, whenever the identity is unlocked and
/// Settlement can be used: on the peer network or off it, since what agents paid for is claimed either way (holding
/// does nothing off it, finding no routes to hold). Where Settlement couldn't be used at start, it is looked for again: soon after the RPC didn't
/// answer, rarely after it said there's none.
pub(crate) async fn claim_loop(n: &Arc<Node>) {
    const NONE_DEPLOYED_RETRY: std::time::Duration = std::time::Duration::from_secs(600);
    let mut wait = BOOT_RETRY;
    // Whether the last claim pass failed, and when this pass started: only the harness's assertions read them.
    #[cfg(feature = "antithesis")]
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
        #[cfg(feature = "antithesis")]
        let started = std::time::Instant::now();
        autostake::pass(n).await;
        verify_pass(n).await;
        let claimed = claim_all(n, chain::ClaimWhen::Worth(store::load_settings().claim_gas_share())).await;
        // The claim pass completes once the chain answers again, whatever held up the one before.
        #[cfg(feature = "antithesis")]
        {
            sut_sometimes!(claimed.is_ok() && failed_before, "a claim pass completed after the one before it failed");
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
        leak::pass(n).await;
        // Domain requests that drew this wallet as a witness, and the node's own (R4.15).
        witness::pass(n).await;
        // The policies of the sites the node's routes call, at most once an epoch (R4.17).
        sitepolicy::refresh_all(&n.chain, store::load_routes().into_iter().map(|r| r.site)).await;
        share::check_kept(n).await;
        share::watch(n).await;
        share::trim(n).await;
        autolist::tick(n).await;
        // Roots for listings that wait on the reserve's poster, and, on the poster, its root when one is due (R2.20).
        reserve::tick(n).await;
        // A bond that finished unbonding (after leaving, R6.14) comes back with no word from the owner.
        if let Ok(keys) = n.key() {
            match chain::unbond_due(&n.chain, keys).await {
                Ok(Some(tx)) => eprintln!("bond: the unbonding was due and came back ({tx})"),
                Ok(None) => {}
                Err(e) => eprintln!("bond: {e}"),
            }
        }
        // Which deposit each key pays from, read again each pass: a wallet's deposit that ran dry moves its keys to the
        // node's own within a minute, not at the next hourly upkeep.
        owner_nodes::follow(n).await;
        top_up(n).await;
        // Every chain call it makes is bounded (rpc.rs), so a pass ends even while the chain doesn't answer.
        sut_reachable!("a node's background pass of claims, pricing and holding completed");
        #[cfg(feature = "antithesis")]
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

/// The verifier (R6.27): every route this node stakes on is checked once its stake would lapse within the coming
/// epoch, or less often when what the stake earned there since its last check doesn't repay a check's price
/// (`chain::check_due`). Runs with each claim pass.
pub(crate) async fn verify_pass(node: &Arc<Node>) {
    let Ok(epoch) = chain::current_epoch(&node.chain).await else { return };
    for id in store::load_stakes() {
        let Ok(st) = chain::route_stake(&node.chain, match node.key() { Ok(k) => k, Err(_) => return }, &id).await else { continue };
        // The route's entry, by its key: the owner may have named the route by its id or by the key itself.
        let Ok(key) = chain::route_key(&id) else { continue };
        let mut book = autostake::load();
        // Checked through the entry the agent picked, if it picked the route, else one of the route's this node read.
        let through = check_through(node, &book, key);
        // A check pays the fee, never under the listed price (R6.29).
        let price = match share::listing_of(node, through).await {
            Ok(v) => v.fee,
            _ => continue,
        };
        // What this stake can expect from the pool over the next window, from what a unit of stake earned over the last.
        let Ok(pool) = chain::route_pool(&node.chain, key).await else { continue };
        let delta = autostake::window_delta(book.acc.get(&format!("{key:#x}")), epoch, pool.acc);
        let decimals = node.chain.deployed().map(|d| d.usdc_decimals).unwrap_or(18);
        let expected = autostake::expected_take(delta, st.staked, pool.counted, st.counts, decimals);
        if !chain::check_due(&st, epoch, expected, price) {
            if st.lapse != 0 && st.lapse <= epoch + 1 && st.lapse > epoch && book.skipped.get(&id) != Some(&epoch) {
                autostake_skip(&id, expected, price);
                book.skipped.insert(id.clone(), epoch);
                let _ = store::write_json(&store::home().join("auto-stake.json"), &unbrowse_files::AUTO_STAKE, &book);
            }
            continue;
        }
        // A route the agent picked spends the check budget (§74.1 item 5).
        let rk = format!("{key:#x}");
        if book.picks.contains_key(&rk) {
            if !book.check_fits(epoch, price, store::load_settings().check_budget()) {
                continue;
            }
            *book.check_spent.entry(epoch).or_default() += price;
            let _ = store::write_json(&store::home().join("auto-stake.json"), &unbrowse_files::AUTO_STAKE, &book);
        }
        match run_check(node, &id, None, HashMap::new()).await {
            Ok(c) => store::log_activity(&store::Activity {
                at: store::now(),
                who: "verifier".into(),
                site: String::new(),
                what: format!("Checked route {id}"),
                kind: "bond".into(),
                result: "done".into(),
                ms: None,
                unb: None,
                tx: c.claim,
                note: Some(format!("stake counts until epoch {}", c.stake.lapse)),
            }),
            Err(e) => store::log_activity(&store::Activity {
                at: store::now(),
                who: "verifier".into(),
                site: String::new(),
                what: format!("Couldn't check route {id}"),
                kind: "bond".into(),
                result: "failed".into(),
                ms: None,
                unb: None,
                tx: None,
                note: Some(e),
            }),
        }
    }
}

/// Says once, in the activity, that a staked route was left to lapse: a refresh fetch wouldn't repay itself.
pub(crate) fn autostake_skip(id: &str, expected: f64, price: f64) {
    store::log_activity(&store::Activity {
        at: store::now(),
        who: "verifier".into(),
        site: String::new(),
        what: format!("Let route {id} lapse"),
        kind: "bond".into(),
        result: "skipped".into(),
        ms: None,
        unb: None,
        tx: None,
        note: Some(format!("a refresh fetch costs {price} USDC and the next window's expected pool take is {expected:.6}")),
    });
}
