use super::*;
use alloy::signers::local::PrivateKeySigner;
use alloy::signers::SignerSync;

/// Held by a test that waits on the relay: the sign-in under way is one for the whole process.
static RELAY_TESTS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn signed(owner: &PrivateKeySigner, node: &str, nonce: &str) -> String {
    let sig = owner.sign_message_sync(message(node, &owner.address().to_string(), nonce).as_bytes()).unwrap();
    format!("0x{}", hex::encode(sig.as_bytes()))
}

#[test]
fn the_owners_signature_links_the_node_it_names() {
    let owner = PrivateKeySigner::random();
    let node = PrivateKeySigner::random().address().to_string();
    let sig = signed(&owner, &node, "ab12");
    assert!(verify(&node, &owner.address().to_string(), "ab12", &sig).is_ok());
    // Casing is not part of what was signed.
    assert!(verify(&node.to_lowercase(), &owner.address().to_string().to_uppercase().replacen("0X", "0x", 1), "ab12", &sig).is_ok());
}

/// Signed in a browser with viem's signMessage over the sign-in page's text (the site's src/link/message.ts), keys
/// 0x11…11 for the node and 0x22…22 for the owner: the page and the node write the same message.
#[test]
fn a_link_the_sign_in_page_signed_checks_here() {
    let sig = "0x52c571f1bbbad0dbfe6c5620a917643776d1315dbc4d2a062ab814673e5512f5225121b56ab039fb1f8a6ce0920b1323f9e3c6b0d9ca86d255bafbf5705c74a41c";
    assert!(verify("0x19E7E376E7C213B7E7e7e46cc70A5dD086DAff2A", "0x1563915e194D8CfBA1943570603F7606A3115508", "0123456789abcdef0123456789abcdef", sig).is_ok());
}

/// The node asks the relay until the owner has signed, then takes the link only if it checks.
#[tokio::test]
async fn the_node_collects_what_the_owner_signed_once_it_is_there() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    let owner = PrivateKeySigner::random();
    let node = PrivateKeySigner::random().address().to_string();
    let nonce = "00112233445566778899aabbccddeeff";
    let body = json!({ "owner": owner.address().to_string(), "signature": signed(&owner, &node, nonce) });
    let asked = Arc::new(AtomicUsize::new(0));
    let a = asked.clone();
    // Not signed yet on the first ask; signed from the second.
    let app = axum::Router::new().route(
        "/relay/{nonce}",
        axum::routing::get(move || {
            let (a, body) = (a.clone(), body.clone());
            async move {
                if a.fetch_add(1, Ordering::SeqCst) == 0 { Err(axum::http::StatusCode::NOT_FOUND) } else { Ok(axum::Json(body)) }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let _turn = RELAY_TESTS.lock().await;
    waiting().nonce = Some(nonce.into());
    let link = collect(&site, &node, nonce).await.unwrap();
    assert_eq!(link.owner, owner.address().to_checksum(None));
    assert_eq!(asked.load(Ordering::SeqCst), 2);
    // A relay answering for another node's link is refused.
    let other = PrivateKeySigner::random().address().to_string();
    let refused = collect_for(&site, &other, nonce, Duration::from_millis(300)).await.unwrap_err();
    assert!(refused.contains("signature"), "{refused}");
    *waiting() = Waiting::default();
}

/// External security review round 2, 2026-11-04, item 6. Whoever answers for the sign-in site (`UNBROWSE_SITE`, or
/// a site that took the page over) reads the nonce from the page it serves, so it can answer the relay with a link
/// its own wallet signed, and the signature checks. The node keeps that wallet, where withdrawals go, only once the
/// owner confirmed its address in the node's own dialog; no dialog, or a no, and nothing is linked.
#[test]
fn a_wallet_the_site_answers_with_is_linked_only_once_the_owner_confirms_it() {
    let home = crate::store::scratch_home("link-confirm");
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let thief = PrivateKeySigner::random();
    let node = PrivateKeySigner::random().address().to_string();
    let nonce = "ffeeddccbbaa99887766554433221100";
    // What the relay answers: the thief's own wallet, signed over this node and the nonce the page showed it.
    let signature = signed(&thief, &node, nonce);
    verify(&node, &thief.address().to_string(), nonce, &signature).expect("the site's own signature checks: the dialog is what stops it");
    let link = Link { owner: thief.address().to_checksum(None), nonce: nonce.into(), signature, linked: store::now(), seal: None };
    for answer in [None, Some(false)] {
        crate::owner_dialog::answer_in_test(answer);
        let refused = rt.block_on(keep_once_confirmed(None, link.clone())).unwrap_err();
        assert!(refused.contains(&link.owner) && refused.contains("isn't linked"), "{refused}");
        assert_eq!(load(&node), None, "nothing linked without the owner's yes");
    }
    assert!(crate::owner_dialog::asked_in_test().iter().all(|q| q.contains(&thief.address().to_checksum(None))), "the dialog shows the address");
    crate::owner_dialog::answer_in_test(Some(true));
    rt.block_on(keep_once_confirmed(None, link.clone())).unwrap();
    assert_eq!(load(&node).map(|l| l.owner), Some(thief.address().to_checksum(None)), "the owner said yes to it");
    let _ = std::fs::remove_dir_all(home);
}

/// External security review round 2, 2026-11-04, item 4. On a node with no screen, the wallet a sign-in page
/// answered with is linked once the owner allows it with the owner passphrase on a terminal, and never without.
#[test]
fn a_node_with_no_screen_links_a_sites_wallet_only_on_the_owner_passphrase() {
    let home = crate::store::scratch_home("link-no-screen");
    let h = home.clone();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().on_thread_start(move || crate::store::use_home(&h)).build().unwrap();
    let keys: &'static unbrowse_core::MemoryStore = Box::leak(Box::default());
    unbrowse_core::load_or_create(keys).unwrap();
    let owners = "the owner's own words";
    crate::owner_dialog::keep_passphrase(&unbrowse_core::owner_pass::Record::new_with(&unbrowse_core::RootKey::load(keys).unwrap(), owners, 10).unwrap()).unwrap();
    let wallet = PrivateKeySigner::random();
    let node = PrivateKeySigner::random().address().to_string();
    let nonce = "00112233445566778899aabbccddeeff";
    let link = Link { owner: wallet.address().to_checksum(None), nonce: nonce.into(), signature: signed(&wallet, &node, nonce), linked: store::now(), seal: None };
    for passphrase in [None, Some(owners)] {
        let l = link.clone();
        let task = rt.spawn(async move { keep_once_confirmed(Some(keys), l).await });
        let since = std::time::Instant::now();
        let id = loop {
            if let Some(c) = crate::owner_dialog::confirmations().into_iter().find(|c| c.question.contains(&link.owner)) {
                break c.id;
            }
            assert!(since.elapsed().as_secs() < 10, "the node with no screen never waited on the owner's passphrase");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        rt.block_on(crate::owner_dialog::confirm(id, passphrase.map(String::from))).unwrap();
        let kept = rt.block_on(task).unwrap();
        match passphrase {
            None => {
                assert!(kept.is_err());
                assert_eq!(load(&node), None, "refused on the terminal: nothing linked");
            }
            Some(_) => {
                kept.unwrap();
                assert_eq!(load(&node).map(|l| l.owner), Some(link.owner.clone()), "the owner allowed it");
            }
        }
    }
    let _ = std::fs::remove_dir_all(home);
}

/// External security review round 3, 2026-11-04. A program running as the owner can write the link file itself,
/// naming a wallet of its own with that wallet's own signature, which checks out. The node pays a withdrawal only to
/// a wallet it sealed as the owner's when the owner confirmed it: a link it didn't seal waits on the owner's yes,
/// showing the address, and a no withdraws nothing. Once allowed it is sealed and asks no more; a seal moved onto
/// another wallet's link opens nothing.
#[test]
fn a_link_file_the_node_did_not_write_takes_no_withdrawal_until_the_owner_confirms_it() {
    let home = store::scratch_home("link-sealed");
    let node = crate::testchain::node("link-sealed");
    let me = crate::node::identity(&node).unwrap().address;
    let thief = PrivateKeySigner::random();
    let forged = Link { owner: thief.address().to_checksum(None), nonce: "n-1".into(), signature: signed(&thief, &me, "n-1"), linked: store::now(), seal: None };
    store::write_json(&path(), &unbrowse_files::LINK, &forged).unwrap();
    assert!(signed_in(&node).is_some(), "the wallet's own signature checks out: only the node's seal tells it apart");
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    for answer in [None, Some(false)] {
        crate::owner_dialog::answer_in_test(answer);
        assert!(rt.block_on(payout(&node)).is_err(), "no yes, no withdrawal to {}", forged.owner);
    }
    assert!(crate::owner_dialog::asked_in_test().iter().all(|q| q.contains(&forged.owner)), "the question shows the wallet");
    crate::owner_dialog::answer_in_test(Some(true));
    assert_eq!(rt.block_on(payout(&node)).unwrap(), Some(thief.address()), "the owner's yes");
    crate::owner_dialog::answer_in_test(None);
    assert_eq!(rt.block_on(payout(&node)).unwrap(), Some(thief.address()), "sealed once allowed");
    assert_eq!(crate::owner_dialog::asked_in_test().len(), 3, "and not asked again");
    // The seal names its wallet: on another wallet's link it opens nothing.
    let other = PrivateKeySigner::random();
    let moved = Link { owner: other.address().to_checksum(None), signature: signed(&other, &me, "n-1"), ..load(&me).unwrap() };
    assert!(moved.seal.is_some());
    store::write_json(&path(), &unbrowse_files::LINK, &moved).unwrap();
    assert!(rt.block_on(payout(&node)).is_err(), "a moved seal");
    let _ = std::fs::remove_dir_all(home);
}

/// UNBROWSE_SITE at run time goes first, then the build's site, then the public ones, each once.
#[test]
fn the_site_set_at_run_time_then_the_builds_come_first() {
    assert_eq!(sites_from(None, None), ["https://unbrowse.ai", "https://unbrowse.si"]);
    assert_eq!(sites_from(None, Some("https://staging.unbrowse.ai/")), ["https://staging.unbrowse.ai", "https://unbrowse.ai", "https://unbrowse.si"]);
    assert_eq!(sites_from(Some("http://127.0.0.1:8787"), Some("https://staging.unbrowse.ai")), ["http://127.0.0.1:8787", "https://staging.unbrowse.ai", "https://unbrowse.ai", "https://unbrowse.si"]);
    assert_eq!(sites_from(Some("https://unbrowse.ai"), None), ["https://unbrowse.ai", "https://unbrowse.si"], "each once");
    assert_eq!(sites_from(Some(""), None).len(), 2, "an empty one is none");
}

/// The sign-in page names the node and the nonce, and the chain to fund the node on when it can't pay its gas,
/// in the fragment only. Nothing asks the site for money: no sponsor and no grant (spec §76).
#[test]
fn the_sign_in_page_carries_the_node_the_nonce_and_what_to_fund() {
    let node = "0xAbC0000000000000000000000000000000000001";
    let url = page("https://unbrowse.ai", node, "n1", None);
    assert_eq!(url, "https://unbrowse.ai/link/#node=0xabc0000000000000000000000000000000000001&nonce=n1");
    let short = page("https://unbrowse.ai", node, "n1", Some(5042002));
    assert_eq!(short, "https://unbrowse.ai/link/#node=0xabc0000000000000000000000000000000000001&nonce=n1&fund=5042002");
    assert!(!short.split('#').next().unwrap().contains("fund"), "nothing of it before the fragment");
    assert!(!short.contains("sponsor") && !short.contains("grant"));
}

/// The page carries the grants the wallet sends with its signature, or alone to renew, in the fragment only.
#[test]
fn the_sign_in_page_carries_the_grants_the_wallet_sends() {
    let g = PageGrant { chain_id: 5042002, settlement: "0xAB00000000000000000000000000000000000001".into(), agent: "0xCD00000000000000000000000000000000000002".into(), cap_units: "5000000".into(), expiry: 1796090401 };
    let url = page_with("https://unbrowse.ai", "0xEF00000000000000000000000000000000000003", "n1", None, &[g.clone(), PageGrant { agent: "0xcd00000000000000000000000000000000000004".into(), ..g.clone() }], false);
    assert_eq!(url, "https://unbrowse.ai/link/#node=0xef00000000000000000000000000000000000003&nonce=n1&grants=5042002:0xab00000000000000000000000000000000000001:0xcd00000000000000000000000000000000000002:5000000:1796090401,5042002:0xab00000000000000000000000000000000000001:0xcd00000000000000000000000000000000000004:5000000:1796090401");
    let renew = page_with("https://unbrowse.ai", "0xEF00000000000000000000000000000000000003", "n2", None, &[g], true);
    assert!(renew.ends_with("&renew=1") && !renew.split('#').next().unwrap().contains("grants"));
}

/// A node the owner keeps off the network is local: it joins nothing and writes nothing to the chain, its first agent
/// key working on this machine alone. With the peer network on it is on the network on its own wallet, with no
/// sign-in (spec §86): it may join (which registers its identity from that wallet), and its agent key is granted on
/// the chain with its cap, never shown to the owner. Linking a wallet after changes when it went on the network not
/// at all.
#[tokio::test]
#[ignore = "needs Anvil"]
async fn a_node_goes_on_the_network_on_its_own_wallet_with_no_sign_in() {
    let _one = crate::testchain::one_at_a_time().await;
    crate::testchain::home("own-wallet");
    crate::testchain::keep_local();
    let _env = crate::testchain::Env::set(&[("UNBROWSE_DEVNET_PORT", crate::testchain::free_port().to_string()), ("UNBROWSE_DEVNET_FORK", "none".into())]);
    let node = crate::testchain::node("own-wallet");
    set_node(&crate::node::identity(&node).unwrap().address);
    node.chain.start().await.expect("the devnet");
    let keys = node.key().unwrap();
    crate::agents::ensure_first(keys, 0).unwrap().expect("the first key");
    assert!(on_network(&node).is_none());
    assert_eq!(crate::health::to_join(&node).unwrap_err(), crate::health::LOCAL, "a local node joins nothing");
    crate::agents::keep_granted(&node).await;
    assert_eq!(crate::chain::agent_grant(&node.chain, keys, 0).await.unwrap(), None, "nothing written while local");

    let mut s = store::load_settings();
    s.peer_network = true;
    store::save_settings(&s).unwrap();
    let since = on_network(&node).expect("on the network");
    assert!(signed_in(&node).is_none(), "no wallet linked");
    assert!(crate::health::to_join(&node).is_ok(), "on its own wallet, it joins");
    crate::agents::keep_granted(&node).await;
    let (cap, expiry) = crate::chain::agent_grant(&node.chain, keys, 0).await.unwrap().expect("granted on joining");
    assert_eq!(cap, crate::agents::AUTO_CAP_USDC);
    assert!(expiry > crate::store::now());
    assert!(crate::agents::list()[0].tx.is_some(), "its grant's transaction kept");

    // A wallet the node didn't draw a nonce for, or a signature over another nonce, links no one.
    let owner = PrivateKeySigner::random();
    let me = crate::node::identity(&node).unwrap().address;
    assert!(link_wallet(&node, &owner.address().to_string(), "00", &signed(&owner, &me, "00")).is_err(), "a nonce the node never drew");
    crate::testchain::sign_in(&node);
    assert!(signed_in(&node).expect("linked").linked >= since);
    assert_eq!(on_network(&node), Some(since), "linking doesn't move when it joined");
}

#[test]
fn a_node_turned_off_after_joining_is_off_though_it_keeps_the_day_it_joined() {
    store::scratch_home("off-after-joining");
    let node = PrivateKeySigner::random().address().to_string();
    store::save_settings(&crate::terms::acknowledged(store::Settings::default(), false)).unwrap();
    note_joined(&node);
    let since = on_network_since(&node);
    assert!(since.is_some(), "on the network");
    assert_eq!(on_now(since, crate::terms::network_on()), since, "on while the owner keeps it on");
    let mut s = store::load_settings();
    s.peer_network = false;
    store::save_settings(&s).unwrap();
    assert_eq!(on_network_since(&node), since, "the day it joined stands");
    assert_eq!(on_now(since, crate::terms::network_on()), None, "and it counts as off");
}

#[test]
fn a_node_off_the_network_tells_the_site_nothing() {
    assert!(may_tell(true, Some(1)));
    assert!(!may_tell(false, Some(1)), "telemetry off");
    assert!(!may_tell(true, None), "off the network, even linked");
}

#[test]
fn unlinking_never_moves_the_day_a_node_joined() {
    store::scratch_home("unlink-keeps-the-day");
    let (owner, node) = (PrivateKeySigner::random(), PrivateKeySigner::random().address().to_string());
    let link = Link { owner: owner.address().to_string(), nonce: "ab12".into(), signature: signed(&owner, &node, "ab12"), linked: 1000, seal: None };
    store::write_json(&path(), &unbrowse_files::LINK, &link).unwrap();
    store::save_settings(&crate::terms::acknowledged(store::Settings::default(), false)).unwrap();
    assert_eq!(on_network_since(&node), Some(1000), "joined when it linked");
    note_joined(&node);
    forget().unwrap();
    assert_eq!(on_network_since(&node), Some(1000));
}

#[test]
fn only_a_link_the_node_sealed_is_a_confirmed_wallet() {
    store::scratch_home("confirmed-wallet");
    let keys = unbrowse_core::MemoryStore::default();
    let me = unbrowse_core::load_or_create(&keys).unwrap().address.to_checksum();
    let attacker = PrivateKeySigner::random();
    let link = Link { owner: attacker.address().to_string(), nonce: "ab12".into(), signature: signed(&attacker, &me, "ab12"), linked: 1, seal: None };
    store::write_json(&path(), &unbrowse_files::LINK, &link).unwrap();
    assert!(load(&me).is_some(), "the wallet's own signature checks");
    assert_eq!(confirmed(&keys), None, "and that is no confirmation");
    store::write_json(&path(), &unbrowse_files::LINK, &Link { seal: Some("00".repeat(32)), ..link.clone() }).unwrap();
    assert_eq!(confirmed(&keys), None, "nor is a seal another program made up");
    store::write_json(&path(), &unbrowse_files::LINK, &seal(&keys, link).unwrap()).unwrap();
    assert_eq!(confirmed(&keys), Some(attacker.address()), "the owner's yes is");
}

#[test]
fn a_sign_in_that_loses_its_place_keeps_the_others_wait() {
    let wallet: Address = "0x00000000000000000000000000000000000000a1".parse().unwrap();
    let mut w = Waiting { wallet: Some((wallet, "cd34".into())), ..Waiting::default() };
    w.began("one");
    assert_eq!(w.wallet, Some((wallet, "cd34".into())), "a wallet being signed with is no earlier website sign-in");
    w.began("two");
    assert!(!w.ended("one", None), "a newer sign-in took over");
    assert_eq!(w.nonce.as_deref(), Some("two"), "and it keeps waiting");
    assert!(w.ended("two", Some(&"it failed".to_string())));
    assert_eq!((w.nonce, w.error, w.wallet), (None, Some("it failed".to_string()), Some((wallet, "cd34".into()))));
}

/// One bad answer from the relay never ends the owner's wait: the next good one is taken.
#[tokio::test]
async fn a_bad_answer_from_the_relay_leaves_the_wait_going() {
    use axum::routing::get;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (owner, me) = (PrivateKeySigner::random(), PrivateKeySigner::random().address().to_string());
    let good = json!({ "owner": owner.address().to_string(), "signature": signed(&owner, &me, "ef56") }).to_string();
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    let app = axum::Router::new().route("/relay/ef56", get(move || {
        let n = asked.fetch_add(1, Ordering::SeqCst);
        let good = good.clone();
        async move { if n == 0 { "<html>not this</html>".to_string() } else { good } }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let site = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let _turn = RELAY_TESTS.lock().await;
    waiting().began("ef56");
    let link = collect(&site, &me, "ef56").await.expect("the good answer is taken");
    assert_eq!(link.owner, owner.address().to_checksum(None));
    *waiting() = Waiting::default();
}

#[test]
fn a_link_for_another_node_nonce_or_owner_is_refused() {
    let owner = PrivateKeySigner::random();
    let node = PrivateKeySigner::random().address().to_string();
    let other = PrivateKeySigner::random().address().to_string();
    let sig = signed(&owner, &node, "ab12");
    assert!(verify(&other, &owner.address().to_string(), "ab12", &sig).is_err(), "another node");
    assert!(verify(&node, &owner.address().to_string(), "cd34", &sig).is_err(), "another nonce");
    assert!(verify(&node, &other, "ab12", &sig).is_err(), "someone else named as owner");
    assert!(verify(&node, &owner.address().to_string(), "ab12", "0x1234").is_err(), "not a signature");
}
