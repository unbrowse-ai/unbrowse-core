
/// A revoke the chain didn't take is kept until it does: it used to be said once in the log, and the key stayed
/// granted on the chain for good.
#[test]
fn a_revoke_the_chain_refused_stays_owed_until_it_is_paid() {
    let _home = store::scratch_home("revokes-owed");
    assert!(revokes_owed().is_empty());
    owe_revoke(3);
    owe_revoke(5);
    owe_revoke(3);
    assert_eq!(revokes_owed(), [3, 5], "kept on disk, once each");
    revoke_paid(3);
    assert_eq!(revokes_owed(), [5]);
}

/// The node's first key is its own in the one write that makes it.
#[test]
fn the_first_key_is_the_nodes_own_in_its_first_write() {
    let _home = store::scratch_home("first-one-write");
    let keys = unbrowse_core::MemoryStore::default();
    unbrowse_core::load_or_create(&keys).unwrap();
    let (a, _) = make(&keys, FIRST, AUTO_CAP_USDC, AUTO_DAYS, 7788, true).unwrap();
    assert!(a.auto && list_strict().unwrap().iter().all(|k| k.auto));
}

use super::*;

/// A key's cap reads under its name and under its old one (`cap_unb`, from before fees were USDC), and is written
/// under both, so a file or a client from before the rename still finds it.
#[test]
fn a_new_root_key_leaves_no_key_naming_the_old_one() {
    store::scratch_home("agents-rekey");
    let keys = unbrowse_core::MemoryStore::default();
    unbrowse_core::load_or_create(&keys).unwrap();
    let a = ensure_first(&keys, 7788).unwrap().unwrap();
    set_tx(a.index, "0xold");
    set_payer(a.index, 1, Some("0x00000000000000000000000000000000000000a1".parse().unwrap())).unwrap();
    let other = unbrowse_core::MemoryStore::default();
    unbrowse_core::load_or_create(&other).unwrap();
    rekey(&other).unwrap();
    let now = list().remove(0);
    assert_ne!(now.address, a.address);
    assert_eq!(now.address, RootKey::load(&other).unwrap().agent(a.index).address.to_checksum());
    assert_eq!((now.tx.clone(), now.pays_from()), (None, None));
}

#[test]
fn a_keys_cap_reads_under_either_name_and_is_written_under_both() {
    let old: Agent = serde_json::from_value(serde_json::json!({ "index": 1, "name": "a", "address": "0x1", "cap_unb": 5.0, "expires": 9, "created": 1, "revoked": false })).unwrap();
    assert_eq!(old.cap_usdc, 5.0);
    let new: Agent = serde_json::from_value(serde_json::json!({ "index": 1, "name": "a", "address": "0x1", "cap_usdc": 7.0, "cap_unb": 7.0, "expires": 9, "created": 1, "revoked": false })).unwrap();
    assert_eq!(new.cap_usdc, 7.0);
    let out = serde_json::to_value(&new).unwrap();
    assert_eq!((out["cap_usdc"].as_f64(), out["cap_unb"].as_f64()), (Some(7.0), Some(7.0)));
}

fn keys() -> unbrowse_core::MemoryStore {
    let keys = unbrowse_core::MemoryStore::default();
    unbrowse_core::load_or_create(&keys).unwrap();
    keys
}

fn token(keys: &dyn KeyStore, a: &Agent) -> String {
    token_of(&RootKey::load(keys).unwrap(), a)
}

/// A node's first run makes its first agent key itself, with no chain write, and never again once any key was made:
/// a node whose owner revoked every key gets none back.
#[test]
fn the_first_run_makes_the_first_agent_key_once() {
    let _home = store::scratch_home("agents-first");
    let keys = keys();
    let a = ensure_first(&keys, 7788).unwrap().expect("the first key");
    assert_eq!((a.index, a.auto, a.tx.clone(), a.name.as_str()), (0, true, None, FIRST), "agent 0, the node's own, nothing on the chain");
    assert!(by_token(&keys, &token(&keys, &a)).is_some(), "its token opens the API at once");
    assert!(ensure_first(&keys, 7788).unwrap().is_none(), "made once");
    revoke(0).unwrap();
    assert!(ensure_first(&keys, 7788).unwrap().is_none(), "a revoked first key isn't made again");
}

/// Which grants are written: a local node renews its own key's expiry and writes nothing; signed in, every live
/// key the chain has no grant for, another cap, or an earlier expiry is granted, and one the owner let lapse is left.
#[test]
fn grants_are_written_where_the_chain_lacks_them_and_the_nodes_own_key_is_renewed() {
    let now = 1_000_000;
    let day = 86_400;
    let mine = Agent { index: 0, name: "mine".into(), address: String::new(), cap_usdc: AUTO_CAP_USDC, expires: now + 2 * day, created: 0, revoked: false, tx: None, salt: None, auto: true, cap_set: false, payers: vec![] };
    let theirs = Agent { index: 1, name: "theirs".into(), expires: now + 20 * day, auto: false, cap_usdc: 10.0, ..mine.clone() };
    let lapsed = Agent { index: 2, name: "lapsed".into(), expires: now - 1, auto: false, ..mine.clone() };
    let gone = Agent { index: 3, name: "gone".into(), revoked: true, ..theirs.clone() };
    let all = [mine.clone(), theirs.clone(), lapsed, gone];
    let seen = |out: Vec<(Agent, bool)>| out.into_iter().map(|(a, w)| (a.index, a.expires, w)).collect::<Vec<_>>();

    // Local: the chain is the record itself, so nothing is written; the node's own key is renewed.
    let local = |a: &Agent| Some(Some((a.cap_usdc, 0)));
    assert_eq!(seen(to_grant(&all, &local, now)), [(0, now + AUTO_DAYS * day, false)]);

    // Signed in, the chain holding no grant: both live keys are granted, at the expiry each has here.
    let none = |_: &Agent| Some(None);
    assert_eq!(seen(to_grant(&all, &none, now)), [(0, now + AUTO_DAYS * day, true), (1, now + 20 * day, true)]);

    // The chain current: nothing to write but the renewal, which the chain then lacks.
    let current = |a: &Agent| Some(Some((a.cap_usdc, a.expires)));
    assert!(to_grant(std::slice::from_ref(&theirs), &current, now).is_empty(), "the owner's key is current");
    let lower = |a: &Agent| Some(Some((a.cap_usdc / 2.0, a.expires)));
    assert_eq!(to_grant(std::slice::from_ref(&theirs), &lower, now).len(), 1, "a lower cap on the chain is raised");

    // A chain that couldn't be read writes nothing, and never takes an unknown grant for a different one.
    let unread = |_: &Agent| None;
    assert_eq!(seen(to_grant(&all, &unread, now)), [(0, now + AUTO_DAYS * day, false)]);
}

/// The automatic key's cap is 5 USDC an epoch (`agent.key_cap`, spec §76.1 item 2). A node made when it was 100 keeps
/// working at 100 until its key's next renewal, which takes the new default, unless the owner set the cap: then the
/// renewal keeps the owner's. The owner's cap is a sum above zero, and the chain is told at the next pass.
#[test]
fn the_automatic_key_is_capped_at_five_and_an_older_cap_comes_down_at_renewal() {
    assert_eq!(AUTO_CAP_USDC, 5.0);
    let now = 1_000_000;
    let day = 86_400;
    let old = Agent { index: 0, name: FIRST.into(), address: String::new(), cap_usdc: 100.0, expires: now + 20 * day, created: 0, revoked: false, tx: None, salt: None, auto: true, cap_set: false, payers: vec![] };
    let chain = |_: &Agent| Some(Some((100.0, now + 20 * day)));
    assert!(to_grant(std::slice::from_ref(&old), &chain, now).is_empty(), "before its renewal an older key keeps its cap and works");
    let due = Agent { expires: now + day, ..old.clone() };
    let chain = |_: &Agent| Some(Some((100.0, now + day)));
    let out = to_grant(std::slice::from_ref(&due), &chain, now);
    assert_eq!(out.iter().map(|(a, w)| (a.cap_usdc, a.expires, *w)).collect::<Vec<_>>(), [(AUTO_CAP_USDC, now + AUTO_DAYS * day, true)], "renewed at the new default, and written");
    let raised = Agent { cap_usdc: 50.0, cap_set: true, ..due };
    let out = to_grant(&[raised], &chain, now);
    assert_eq!(out[0].0.cap_usdc, 50.0, "a cap the owner set is kept at renewal");

    let _home = store::scratch_home("agents-cap");
    let keys = keys();
    let a = ensure_first(&keys, 7788).unwrap().unwrap();
    assert_eq!(a.cap_usdc, AUTO_CAP_USDC, "a fresh node's first key");
    assert!(set_cap(a.index, 0.0).is_err() && set_cap(a.index, f64::NAN).is_err(), "a cap is above zero");
    assert!(set_cap(9, 20.0).is_err(), "no such key");
    let up = set_cap(a.index, 20.0).unwrap();
    assert_eq!((up.cap_usdc, up.cap_set), (20.0, true));
    assert_eq!(list()[0].cap_usdc, 20.0);
    let chain = |_: &Agent| Some(Some((AUTO_CAP_USDC, up.expires)));
    assert!(to_grant(&list(), &chain, store::now())[0].1, "the raised cap is written to the chain");
}

/// A revoked key's token never passes again, even once its index is handed out a second time (its record lost).
#[test]
fn a_revoked_token_never_comes_back_when_its_index_is_reused() {
    let home = store::scratch_home("agents-reuse");
    let keys = keys();
    let (a, setup) = create(&keys, "first", 1.0, 30, 7788).unwrap();
    let old = token(&keys, &a);
    assert!(setup.contains(&old));
    assert_eq!(by_token(&keys, &old).map(|x| x.index), Some(a.index));
    revoke(a.index).unwrap();
    assert!(by_token(&keys, &old).is_none());
    std::fs::remove_file(home.join("agents.json")).unwrap();
    let (b, _) = create(&keys, "second", 1.0, 30, 7788).unwrap();
    assert_eq!(b.index, a.index, "the index is handed out again");
    assert!(by_token(&keys, &old).is_none(), "the revoked token still opens nothing");
    assert_eq!(by_token(&keys, &token(&keys, &b)).map(|x| x.name), Some("second".into()));
    // A key from before salts keeps its token.
    let legacy = Agent { salt: None, ..b.clone() };
    assert_eq!(token(&keys, &legacy), RootKey::load(&keys).unwrap().agent(b.index).api_token());
}

#[test]
fn an_agents_file_that_doesnt_read_lets_no_one_in_and_takes_no_new_key() {
    let home = store::scratch_home("agents-unreadable");
    let keys = keys();
    let (a, _) = create(&keys, "first", 1.0, 30, 7788).unwrap();
    std::fs::write(home.join("agents.json"), "{").unwrap();
    assert!(by_token(&keys, &token(&keys, &a)).is_none());
    assert!(create(&keys, "second", 1.0, 30, 7788).is_err(), "never numbered from an empty list and saved over it");
    assert!(revoke(a.index).is_err());
}

#[test]
fn a_revoke_reaches_every_key_made_under_its_index() {
    let home = store::scratch_home("agents-dup");
    let keys = keys();
    let (a, _) = create(&keys, "first", 1.0, 30, 7788).unwrap();
    let twin = Agent { name: "twin".into(), salt: Some("00".into()), ..a.clone() };
    store::write_json(&home.join("agents.json"), &unbrowse_files::AGENTS, &vec![a.clone(), twin.clone()]).unwrap();
    revoke(a.index).unwrap();
    assert!(by_token(&keys, &token(&keys, &a)).is_none() && by_token(&keys, &token(&keys, &twin)).is_none());
}

/// A key made when keys carried an approval threshold still opens the node: the threshold is read past, and the
/// key's cap, expiry and revocation hold as before.
#[test]
fn an_agents_file_from_before_still_reads() {
    let home = store::scratch_home("agents-old");
    let keys = keys();
    let (a, _) = create(&keys, "first", 1.0, 30, 7788).unwrap();
    let mut old = serde_json::to_value(vec![a.clone()]).unwrap();
    old[0]["approval_usd"] = serde_json::json!(5.0);
    std::fs::write(home.join("agents.json"), old.to_string()).unwrap();
    let read = by_token(&keys, &token(&keys, &a)).expect("the old key still opens the node");
    assert_eq!((read.index, read.cap_usdc, read.expires), (a.index, a.cap_usdc, a.expires));
    let (b, _) = create(&keys, "second", 1.0, 30, 7788).unwrap();
    assert_eq!(b.index, a.index + 1, "a new key is numbered after the old one");
    assert!(!std::fs::read_to_string(home.join("agents.json")).unwrap().contains("approval_usd"), "the threshold is no longer written");
    revoke(a.index).unwrap();
    assert!(by_token(&keys, &token(&keys, &a)).is_none());
}

/// The token comparison agrees with `==` on every pair — a token opens the node exactly when it is the key's —
/// but, unlike `==`, it compares every byte rather than stopping at the first difference, so how long it takes
/// never says where two tokens differ (the owner's token is compared the same way, in `api::window::is_owner`).
#[test]
fn the_token_comparison_agrees_with_equality_and_reads_every_byte() {
    let tok = "unb_0123456789abcdef0123456789abcdef0123456789abcdef";
    assert!(constant_time_eq(tok, tok), "a token equals itself");
    assert!(constant_time_eq("", ""), "two empty tokens agree");
    // One differing byte, at every position: each is refused, and each agrees with `==`.
    for i in 0..tok.len() {
        let mut b = tok.as_bytes().to_vec();
        b[i] = if b[i] == b'0' { b'1' } else { b'0' };
        let diff = String::from_utf8(b).unwrap();
        assert!(!constant_time_eq(&diff, tok), "a difference at byte {i} is caught");
        assert_eq!(constant_time_eq(&diff, tok), diff == tok, "byte {i} agrees with ==");
    }
    // Lengths that differ are refused outright, never compared past the end.
    assert!(!constant_time_eq(tok, &tok[..tok.len() - 1]), "a shorter token is refused");
    assert!(!constant_time_eq("", tok), "empty is refused against a token");
}
