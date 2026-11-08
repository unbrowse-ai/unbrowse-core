use super::*;
use alloy::providers::Provider;
use alloy::primitives::{Address, Bytes, FixedBytes};

/// A line whose window closed pays nothing, so it is let go and never counted towards a claim's worth.
#[test]
fn a_line_past_its_window_is_let_go_and_counts_for_nothing() {
    let (open, closed) = by_window(vec![line(1, 5, 0, 10), line(1, 6, 0, 10), line(1, 7, 0, 10)], 7);
    assert_eq!(open.iter().map(|o| o.epoch).collect::<Vec<_>>(), [6, 7], "the last epoch's and this one's");
    assert_eq!(closed.iter().map(|k| k.2).collect::<Vec<_>>(), [5]);
}

/// One tower taking a stream doesn't settle it: the other, away this pass, is asked again on the next.
#[test]
fn a_stream_is_handed_only_once_every_tower_took_it() {
    assert!(handed_to_all(2, 2));
    assert!(!handed_to_all(1, 2), "the second tower has none of it");
    assert!(!handed_to_all(0, 0), "no tower was there to take it");
}

fn line(payer: u8, epoch: u64, index: u64, cumulative: u64) -> PaidLine {
    PaidLine {
        payer: Address::repeat_byte(payer),
        agent: Address::repeat_byte(0xa0),
        epoch,
        cumulative: U256::from(cumulative),
        lines: index + 1,
        passed_lines: index + 1,
        receipts_root: FixedBytes::ZERO,
        signature: Bytes::new(),
        index: U256::from(index),
        entry_id: FixedBytes::repeat_byte(1),
        amount: U256::from(1),
        passed: true,
        holders: vec![],
        bounty: U256::ZERO,
        proof: vec![],
    }
}

/// The payer's node claims first, as the epoch after the voucher's starts; the serving node half way through it;
/// a tower only in its last quarter, with that quarter still to go before the window closes.
#[test]
fn a_tower_claims_only_in_the_last_stretch_of_the_window() {
    let e = 20_000;
    let closes = (e + 2) * EPOCH;
    assert!(!due(e, e * EPOCH + 1), "not in the voucher's own epoch");
    assert!(!due(e, (e + 1) * EPOCH), "nor when the payer's claim goes");
    assert!(!due(e, (e + 1) * EPOCH + EPOCH / 2), "nor when the serving node's does");
    assert!(due(e, closes - TOWER_LEAD), "but in the last stretch");
    const { assert!(TOWER_LEAD >= EPOCH / 8, "with hours left to get the claim in") };
}

/// A hand-over's lines that pay one of this node's own listings are its receipts, kept as its own; the rest are
/// watched for its peers.
#[test]
fn a_handed_line_paying_this_nodes_listing_is_its_receipt() {
    let ours = FixedBytes::repeat_byte(1);
    let theirs = PaidLine { entry_id: FixedBytes::repeat_byte(2), ..line(1, 7, 1, 5) };
    let (own, others) = mine(vec![line(1, 7, 0, 5), theirs], |e| e == ours);
    assert_eq!(own.iter().map(|p| p.line().entryId).collect::<Vec<_>>(), [ours]);
    assert_eq!(others.iter().map(|p| p.line().entryId).collect::<Vec<_>>(), [FixedBytes::repeat_byte(2)]);
}

/// A tower's store is bounded in all and for each payer; a line handed again under a newer voucher replaces the
/// one held, and an older voucher never replaces a newer one.
#[test]
fn a_towers_store_is_bounded_and_keeps_the_newest_voucher() {
    let _home = store::scratch_home("watchtower-store");
    let now = 100;
    keep(vec![line(1, now, 0, 5), line(1, now, 1, 5)], now).unwrap();
    keep(vec![line(1, now, 0, 9)], now).unwrap();
    keep(vec![line(1, now, 1, 2)], now).unwrap();
    let all = held().unwrap();
    assert_eq!(all.iter().map(|o| o.cumulative.to::<u64>()).collect::<Vec<_>>(), [9, 5], "newest voucher kept, an older one ignored");

    let many: Vec<_> = (2..MAX_LINES_PER_PAYER as u64 + 1).map(|i| line(1, now, i, 5)).collect();
    assert!(keep(many, now).unwrap_err().contains("as many lines as it keeps"), "one payer can't fill the store");
    assert_eq!(held().unwrap().len(), 2, "a refused hand-over writes nothing");
    keep(vec![line(2, now, 0, 5)], now).unwrap();
    // Lines whose window has closed are let go as the store changes.
    keep(vec![line(3, now + 2, 0, 5)], now + 2).unwrap();
    assert_eq!(held().unwrap().iter().map(|o| o.payer).collect::<Vec<_>>(), [Address::repeat_byte(3)]);
}

/// A tower pays the gas of a claim that isn't its own only when the lines pay at least as much.
#[test]
fn a_tower_never_pays_more_gas_than_the_lines_pay_out() {
    let lines = vec![line(1, 1, 0, 5)];
    let usdc = |x: U256| x.to::<u64>() as f64 * 0.01;
    // One line paying 0.01 USDC: about 234,000 gas fits at 40 gwei (0.009) and not at 80 (0.019).
    assert!(worth(&lines, 40_000_000_000, usdc));
    assert!(!worth(&lines, 80_000_000_000, usdc));
}

// ---- on a local chain ----

use crate::{chain::ClaimWhen, peers, share, testchain};
use std::path::{Path, PathBuf};

/// One node of the test, with a home and a runtime of its own, as on its own machine.
struct Peer {
    node: Arc<Node>,
    rt: Option<tokio::runtime::Runtime>,
    home: PathBuf,
}

impl Peer {
    fn new(scratch: &Path, name: &str) -> Peer {
        let home = scratch.join(name);
        std::fs::create_dir_all(&home).unwrap();
        let h = home.clone();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().on_thread_start(move || store::use_home(&h)).build().unwrap();
        let keys = unbrowse_core::MemoryStore::default();
        let id = unbrowse_core::load_or_create(&keys).unwrap();
        let node = Arc::new(Node {
            keys: Box::new(keys),
            identity: std::sync::RwLock::new(Some(Ok(crate::node::IdentityView { address: id.address.to_checksum(), created: true }))),
            info: crate::node::NodeInfo { name: name.into(), version: "test".into(), api_port: 1, dev: true },
            walks: crate::learn::Walks::default(),
            chain: chain::Chain::default(),
            chain_error: std::sync::Mutex::new(None),
            events: crate::api::Events::default(),
            net: std::sync::OnceLock::new(),
            share: share::Share::default(),
        });
        Peer { node, rt: Some(rt), home }
    }

    fn on<T: Send + 'static, F: std::future::Future<Output = T> + Send + 'static>(&self, f: impl FnOnce(Arc<Node>) -> F) -> T {
        let rt = self.rt.as_ref().expect("the node is running");
        rt.block_on(rt.spawn(f(self.node.clone()))).unwrap()
    }

    fn me(&self) -> alloy::primitives::Address {
        chain::owner_address(self.node.keys.as_ref()).unwrap()
    }

    fn join(&self) {
        let me = format!("{:#x}", self.me());
        self.on(move |n| async move {
            crate::network::advertise(&me, 1, &n.info.name).unwrap();
            let net = peers::start(n.clone()).await.expect("join");
            n.net.set(net).ok();
        });
    }

    /// The node goes away: its network and everything else it ran stop.
    fn leave(&mut self) {
        self.rt.take().unwrap().shutdown_background();
    }

    /// What the node holds as a tower, read from its own folder.
    fn watching(&self) -> Vec<PaidLine> {
        store::read_json(&self.home.join("devnet").join("watching.json"), &unbrowse_files::WATCHING)
    }
}

/// The devnet the first node made, shared, each node keeping the rest of its chain folder apart.
fn share_devnet(first: &Path, other: &Path) {
    let dir = other.join("devnet");
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["mark.key", "deployment.json", "deployer.key", "network.json"] {
        std::fs::copy(first.join("devnet").join(f), dir.join(f)).unwrap();
    }
}

/// Sets the chain's next block to `at` and mines it.
async fn mine_at(at: u64) {
    let p = ProviderBuilder::new().connect_http(chain::url());
    let _: serde_json::Value = p.raw_request("evm_setNextBlockTimestamp".into(), (at,)).await.unwrap();
    let _: serde_json::Value = p.raw_request("evm_mine".into(), ()).await.unwrap();
}

/// a lists an entry and serves its body; b pays for five uses of it, claims the first three itself, hands its
/// stream to its watchtower c over the peer network as it goes, and is stopped before it claims the last two. c
/// does nothing while the payer's and the server's turns last, then, in the window's last stretch and before it
/// closes, claims the two lines b left: a is paid for all five, once each, and b's deposit pays exactly five fees.
/// A line c is handed with its amount changed is refused by c, and by the contract when sent anyway.
/// `cargo test -p unbrowse-node-app watchtower -- --ignored --nocapture`
#[test]
#[ignore = "needs Anvil"]
fn a_watchtower_claims_what_a_stopped_payer_left_before_the_window_closes() {
    let _one = testchain::one_at_a_time_blocking();
    let scratch = std::env::temp_dir().join(format!("unbrowse-watchtower-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    std::env::set_var("UNBROWSE_NETWORK_DIR", scratch.join("network"));
    std::env::set_var("UNBROWSE_DEVNET_PORT", "8593");
    std::env::set_var("UNBROWSE_DEVNET_FORK", "none");

    let a = Peer::new(&scratch, "a");
    a.on(|n| async move { n.chain.start().await.expect("chain") });
    let mut b = Peer::new(&scratch, "b");
    let c = Peer::new(&scratch, "c");
    for p in [&b, &c] {
        share_devnet(&a.home, &p.home);
        p.on(|n| async move { n.chain.start().await.expect("the same chain") });
    }
    let (a_addr, b_addr) = (a.me(), b.me());
    let b_agent = chain::agent_signer(b.node.keys.as_ref(), 0).unwrap().address();
    let entry = chain::test_entry("route-news");
    a.on(|n| async move {
        let keys = n.keys.as_ref();
        chain::faucet(&n.chain, keys, 300_000.0).await.unwrap();
        chain::set_fee(&n.chain, keys, 0.25, None).await.unwrap();
        chain::list_entry(&n.chain, keys, "route-news", "news.example", "Search news").await.unwrap();
    });
    c.on(|n| async move { chain::faucet(&n.chain, n.keys.as_ref(), 1_000.0).await.unwrap() });
    let epoch = b.on(|n| async move {
        let keys = n.keys.as_ref();
        chain::faucet(&n.chain, keys, 5_000.0).await.unwrap();
        chain::deposit(&n.chain, keys, 1_000.0).await.unwrap();
        let (agent, _) = crate::agents::create(keys, "agent", 100.0, 30, 1).unwrap();
        chain::authorize(&n.chain, keys, agent.index, 100.0, store::now() + 30 * 86_400).await.unwrap();
        chain::current_epoch(&n.chain).await.unwrap()
    });
    b.join();
    c.join();
    b.on(|n| async move {
        for _ in 0..300 {
            if !n.net.get().unwrap().table().await.is_empty() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("b never met c");
    });
    let earned = |p: &Peer| p.on(|n| async move { chain::wallet(&n.chain, n.keys.as_ref()).await.unwrap().withdrawable });
    // b's deposit in Settlement, in USDC units, read through c: b may have gone by then.
    let deposit = || {
        c.on(move |n| async move {
            let d = n.chain.deployed().unwrap();
            let p = ProviderBuilder::new().connect_http(chain::url());
            (chain::LeanSettlement::new(d.settlement, &p).account(b_addr).call().await.unwrap().balance, d)
        })
    };
    let a_before = earned(&a);

    // Three uses, handed over as they are written; b claims them itself.
    let write = |n: usize| {
        b.on(move |_| async move {
            for _ in 0..n {
                chain::add_network_receipt(0, epoch, entry, Some(a_addr), 0.25, true, 0.0, 100.0, 1_000.0).unwrap();
            }
        })
    };
    write(3);
    b.on(|n| async move { hand_over(&n).await });
    assert_eq!(c.watching().len(), 3, "c holds b's three lines");
    b.on(|n| async move { hand_over(&n).await });
    assert_eq!(c.watching().len(), 3, "an unchanged stream isn't handed over again");
    b.on(move |n| async move { chain::claim(&n.chain, n.keys.as_ref(), 0, epoch, ClaimWhen::Now).await.unwrap().expect("b claims its own") });
    // Two more, handed over; then b stops before it claims them.
    write(2);
    b.on(|n| async move { hand_over(&n).await });
    let held = c.watching();
    assert_eq!(held.len(), 5, "c holds all five, the last two under b's newer voucher");

    // A line changed on its way to the tower is refused there, and by the contract when sent anyway.
    let mut tampered = held.iter().find(|o| o.index == U256::from(4)).unwrap().clone();
    tampered.holders = vec![c.me()];
    let refused = c.on({
        let t = tampered.clone();
        move |n| async move { super::hold(&n.chain, vec![t]).await }
    });
    assert!(refused.unwrap_err().contains("isn't in the voucher"), "the tower refuses a changed line");
    let reverted = c.on({
        let t = tampered.clone();
        move |n| async move {
            let d = n.chain.deployed().unwrap();
            let p = ProviderBuilder::new().connect_http(chain::url());
            chain::LeanSettlement::new(d.settlement, &p).claimBatch(vec![t.voucher()], vec![t.signature.clone()], vec![t.line()], vec![t.proof.clone()]).call().await
        }
    });
    assert!(reverted.is_err(), "the contract refuses it: the proof doesn't take the changed line to the signed root");
    b.leave();
    let ((b_deposit, d), a_mid) = (deposit(), earned(&a));
    // a served each line: its 5% serving share, 0.0125 of each 0.25, is paid in full. Its entry's contributor share
    // goes to its route's pool, not to a (docs/STAKE-ROUTES.md rule 1).
    assert!((a_mid - a_before - 3.0 * 0.0125).abs() < 1e-9, "b's own claim paid a for three: {a_before} then {a_mid}");

    // The payer's turn and the server's pass: the tower waits.
    c.on(move |_| async move { mine_at((epoch + 1) * EPOCH + EPOCH / 2 + 60).await });
    assert!(c.on(|n| async move { claim_watched(&n, ClaimWhen::Worth(0.1)).await.unwrap() }).is_none(), "nothing before the last stretch");
    // The last stretch, before the window closes.
    let at = (epoch + 2) * EPOCH - TOWER_LEAD + 60;
    c.on(move |_| async move { mine_at(at).await });
    let tx = c.on(|n| async move { claim_watched(&n, ClaimWhen::Worth(0.1)).await.unwrap() });
    assert!(tx.is_some(), "the tower claims what b left");
    let closes = (epoch + 2) * EPOCH;
    assert!(c.on(|n| async move { chain::chain_time(&n.chain).await.unwrap() }) < closes, "inside the window");
    assert!(c.watching().is_empty(), "the claimed lines and the spent ones are let go");
    assert!(c.on(|n| async move { claim_watched(&n, ClaimWhen::Now).await.unwrap() }).is_none(), "nothing is claimed twice");

    // a's serving shares of the two lines, in full.
    let a_after = earned(&a);
    assert!((a_after - a_mid - 2.0 * 0.0125).abs() < 1e-9, "a is paid for the two lines the tower claimed: {a_mid} then {a_after}");
    let claimed = c.on(move |n| async move {
        let d = n.chain.deployed().unwrap();
        let p = ProviderBuilder::new().connect_http(chain::url());
        chain::LeanSettlement::new(d.settlement, &p).claimedOf(b_addr, b_agent, epoch).call().await.unwrap()
    });
    assert_eq!(claimed, d.fee_units(5.0 * 0.25), "five lines paid under b's agent, each once");
    let (b_after, _) = deposit();
    assert_eq!(b_deposit - b_after, d.fee_units(0.5), "b's deposit paid the two fees the tower claimed");
    assert_eq!(b_after, d.fee_units(1_000.0 - 1.25), "five fees left b's deposit, no more");
    drop(c);
    drop(a);
    let _ = std::fs::remove_dir_all(&scratch);
}
