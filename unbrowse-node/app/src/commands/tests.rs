use super::*;
use crate::agents;
use crate::sync::Shared;
use crate::apischema::{check, types};

/// Every command is one entry, named as the window and the SDKs send it.
#[test]
fn every_command_is_one_entry() {
    let mut names: Vec<&str> = OWNER_COMMANDS.iter().map(|c| c.name).collect();
    let n = names.len();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), n, "a command is listed twice");
    let ts: std::collections::BTreeSet<&str> = OWNER_COMMANDS.iter().map(|c| c.sdk_ts).collect();
    assert_eq!(ts.len(), n, "two commands share a TypeScript method");
    for c in OWNER_COMMANDS {
        assert!(c.name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'), "{}", c.name);
        assert!(!c.description.is_empty() && c.description.ends_with('.'), "{}", c.name);
        assert!(c.sdk_ts.bytes().all(|b| b.is_ascii_alphabetic()) && c.sdk_ts.as_bytes()[0].is_ascii_lowercase(), "{}", c.name);
        assert!(c.sdk_py.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'), "{}", c.name);
    }
}

/// The quoted strings of the Zig array `const <name> = …};` in `door`, in order.
fn zig_strings(door: &str, name: &str) -> Vec<String> {
    let from = format!("const {name} = ");
    let start = door.find(&from).unwrap_or_else(|| panic!("door_commands.zig has no {name}")) + from.len();
    let end = start + door[start..].find("};").unwrap();
    door[start..end].split('"').skip(1).step_by(2).map(String::from).collect()
}

/// The web window's page reaches the node only through the app's bridge, which sends the commands
/// `door_commands.zig` lists and refuses the rest: that is each command's `web` here, word for word, so neither can
/// drift from the other. The lists are written from agent-api.json (`unbrowse-sdk/codegen/generate.py`), and
/// `door.zig` judges by them, never by its own.
#[test]
fn the_bridge_sends_exactly_what_the_registry_says() {
    let judge = include_str!("../../../window/src/door.zig");
    assert!(judge.contains("@import(\"door_commands.zig\")"), "door.zig judges by the generated lists");
    assert!(!judge.contains("const sent = ["), "door.zig keeps no list of its own");
    let door = include_str!("../../../window/src/door_commands.zig");
    let mut sent = zig_strings(door, "sent");
    sent.sort();
    assert!(sent.len() > 40, "door_commands.zig was read: {sent:?}");
    let mut want_sent: Vec<String> = OWNER_COMMANDS.iter().filter(|c| c.web != Web::Never).map(|c| c.name.to_string()).collect();
    want_sent.sort();
    assert_eq!(sent, want_sent, "door_commands.zig's sent list");
}

/// External security review round 2, 2026-11-04, item 4 (Lewis: the node's dialog is enough). The web window's
/// bridge asks the owner nothing of its own, so the owner answers once, in the node's dialog. Every command the
/// bridge used to ask about first is one the node asks about itself, whoever sends it: dropping the bridge's
/// question leaves none of them unasked.
#[test]
fn the_node_alone_asks_the_owner_and_asks_for_everything_the_bridge_did() {
    let door = include_str!("../../../window/src/door_commands.zig");
    assert!(!door.contains("const asked"), "the bridge keeps no question of its own");
    let bridge = include_str!("../../../window/src/web.zig");
    assert!(!bridge.contains("nanoui.dialog"), "the bridge opens no dialog");
    let judge = include_str!("../../../window/src/door.zig");
    assert!(!judge.contains(".ask"), "door.zig has no verdict that asks");
    let _home = store::scratch_home("asked-invariant");
    let mut raised = serde_json::to_value(store::load_settings()).unwrap();
    raised["max_fetch_usdc"] = json!(store::load_settings().max_fetch_usdc + 1.0);
    let every = json!({ "index": 1, "cap_usdc": 20.0, "site": "a.example", "account": "me", "words": "w", "backup": "b", "passphrase": "p",
        "name": "n", "days": 7, "owner": "0x0000000000000000000000000000000000000001", "nonce": "00", "signature": "00", "settings": raised, "id": 1, "report": 1 });
    for c in OWNER_COMMANDS {
        assert_eq!(asks_the_owner(c.name, &every).is_some(), c.web == Web::Asked, "{}: the node asks the owner exactly for the commands marked Asked", c.name);
    }
    for name in ["agent_set_cap", "vault_reveal", "wallet_export", "wallet_import", "wallet_phrase", "wallet_restore", "agent_create", "save_settings", "link_wallet", "bounty_verify", "bounty_decline"] {
        assert!(OWNER_COMMANDS.iter().any(|c| c.name == name && c.web == Web::Asked), "{name} is still asked about");
    }
    // Turning bounty steps on, or raising the auto-stake budget, is asked about as `save_settings` asks it.
    assert!(asks_the_owner("bounty_auto", &json!({ "on": true })).is_some_and(|q| q.contains("bounty")));
    assert!(asks_the_owner("bounty_auto", &json!({ "on": false })).is_none() && asks_the_owner("bounty_auto", &json!({ "on": null })).is_none());
    assert!(asks_the_owner("earn_from_use", &json!({ "on": true, "budget_unb": store::load_settings().auto_stake_unb + 50.0 })).is_some_and(|q| q.contains("stakes on routes")));
    assert!(asks_the_owner("earn_from_use", &json!({ "on": false })).is_none());
    // A passkey bound for a browser at a DevTools address is asked about whatever sends it; in the node's own
    // browser it isn't.
    for name in ["passkey_use", "passkey_enrol"] {
        assert!(asks_the_owner(name, &json!({ "site": "a.example", "cdp": "9222" })).is_some_and(|q| q.contains("9222") && q.contains("a.example")), "{name} with an address");
        assert!(asks_the_owner(name, &json!({ "site": "a.example", "cdp": null })).is_none(), "{name} in the node's browser");
    }
}

/// Each command's input names the arguments its run reads (`arg(a, "…")` in this file), and only those: the
/// entry's source is read, so an argument added to a run without its schema fails here. `hands_input` also takes
/// the input's own fields, which `hands::input` reads from the whole object.
#[test]
fn each_input_names_the_arguments_its_run_reads() {
    let source = include_str!("../commands.rs");
    let list = &source[source.find("pub static OWNER_COMMANDS").unwrap()..];
    let list = &list[..list.find("\n];").unwrap()];
    let mut seen = 0;
    for entry in list.split("OwnerCommand {").skip(1) {
        let name = entry.split("name: \"").nth(1).and_then(|s| s.split('"').next()).unwrap();
        let c = OWNER_COMMANDS.iter().find(|c| c.name == name).unwrap();
        let reads: std::collections::BTreeSet<String> = entry.split("(a, \"").skip(1).filter_map(|s| s.split('"').next()).map(String::from).collect();
        let input = (c.input)();
        let mut named: std::collections::BTreeSet<String> = input["properties"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
        if let Some(parts) = input["allOf"].as_array() {
            named.extend(parts.iter().filter_map(|p| p["properties"].as_object()).flat_map(|o| o.keys().cloned()));
        }
        assert_eq!(reads, named, "{name}'s input against what its run reads");
        seen += 1;
    }
    assert_eq!(seen, OWNER_COMMANDS.len(), "every entry was read");
}

fn scratch_node(home: &std::path::Path) -> (tokio::runtime::Runtime, Arc<Node>) {
    let h = home.to_path_buf();
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().on_thread_start(move || store::use_home(&h)).build().unwrap();
    let keys = unbrowse_core::MemoryStore::default();
    let node = Arc::new(crate::testchain::node_of(keys, "test"));
    (rt, node)
}

/// A command missing an argument its input requires is refused, naming one its input requires, before it does
/// anything.
#[test]
fn a_missing_required_argument_is_refused_by_its_name() {
    let home = store::scratch_home("owner-required");
    let (rt, node) = scratch_node(&home);
    for c in OWNER_COMMANDS {
        let input = (c.input)();
        let parts = input["allOf"].as_array().cloned().unwrap_or_else(|| vec![input.clone()]);
        let required: Vec<String> = parts.iter().filter_map(|p| p["required"].as_array()).flatten().filter_map(|k| k.as_str().map(String::from)).collect();
        if required.is_empty() {
            continue;
        }
        match rt.block_on(c.run(&node, &json!({}))) {
            Err(OwnerError::Failed(m)) => assert!(required.iter().any(|k| m.starts_with(&format!("{k}: "))), "{}: {m} names none of {required:?}", c.name),
            Err(OwnerError::Unknown) => panic!("{} is unknown", c.name),
            Ok(v) => panic!("{} answered {v} with none of {required:?}", c.name),
        }
    }
}

#[test]
fn reading_what_the_node_would_share_is_not_consent_to_share_it() {
    // A node on the network is a process-wide address (`link::set_node`): no other test may see it.
    let _one = crate::testchain::one_at_a_time_blocking();
    let home = store::scratch_home("share-consent");
    let (rt, node) = scratch_node(&home);
    crate::testchain::sign_in(&node);
    let route = json!({
        "id": "r", "site": "shop.example", "what": "search items", "method": "GET", "path": "/api/items", "root": "https://shop.example/",
        "inputs": [], "steps": 1, "browser_assisted": false, "write": false, "provisional": false, "learned_at": 1,
        "local": false, "share": true, "stats": { "calls": 3, "passed": 3 },
        "graph": { "provisional": false, "steps": [{ "exchange": 0, "method": "GET", "status": 200, "url": "https://shop.example/api/items", "needs_browser": false, "fields": [] }] }
    });
    store::save_route(&serde_json::from_value(route).unwrap()).unwrap();
    let waiting = |v: &Value| v["routes"].as_array().unwrap().iter().any(|r| r["why"] == "preview");
    let read = || rt.block_on(owner(&node, "share_status", json!({}))).unwrap_or_else(|_| panic!("share_status answers"));
    assert!(waiting(&read()), "a route waits on the owner");
    assert!(!store::load_settings().share_previewed, "opening My routes is no answer");
    assert!(waiting(&read()), "and it still waits");
    assert!(rt.block_on(owner(&node, "share_approve", json!({}))).is_ok());
    assert!(store::load_settings().share_previewed, "pressing the button is");
    assert!(!waiting(&read()));
    *link::NODE.writing() = None;
}

/// The commands that needn't reach a chain, a browser or the network, run on a scratch node, answer what their
/// `returns` says. The rest are named in `UNEXERCISED`, with why, so a new command is put in one list or the other.
#[test]
fn what_each_command_answers_is_what_its_schema_says() {
    const UNEXERCISED: &[(&str, &str)] = &[
        ("card_limit", "needs a card in the vault; vault.rs tests it"),
        ("link_start", "opens the owner's browser and waits on the website"),
        ("confirm", "answers a question the node waits on: a_node_with_no_screen_takes_the_owner_passphrase_typed_on_a_terminal"),
        ("add_funds", "opens the owner's browser; its answer on a chain is checked in chain.rs (an_empty_node_is_told_what_starts_it)"),
        ("unlink", "tells the website, when telemetry is on"),
        ("call_route", "calls the route's site"),
        ("passkey_remove", "needs a passkey, which only a browser makes"),
        ("passkey_enrol", "drives a browser"),
        ("passkey_use", "drives a browser"),
        ("wallet", "reads the chain"),
        ("faucet", "writes to the chain"),
        ("deposit", "writes to the chain"),
        ("request_withdraw", "writes to the chain"),
        ("withdraw", "writes to the chain"),
        ("withdraw_earned", "writes to the chain"),
        ("withdraw_unb", "writes to the chain"),
        ("positions", "reads the chain"),
        ("collect_position", "writes to the chain"),
        ("stake_route", "writes to the chain"),
        ("unstake_route", "writes to the chain"),
        ("collect_pool", "writes to the chain"),
        ("release_route", "writes to the chain"),
        ("check_route", "pays for a route on the chain"),
        ("backing", "reads the chain"),
        ("wallet_grant", "reads the chain"),
        ("earnings", "reads the chain"),
        ("collect_earnings", "writes to the chain"),
        ("wallet_renew", "opens the owner's browser"),
        ("owner_nodes", "reads the chain"),
        ("domain_prove_http", "reads the chain and fetches a site (its answer is checked in the witness Anvil test)"),
        ("domain_status", "reads the chain (its answer is checked in the witness Anvil test)"),
        ("advance_day", "writes to the chain"),
        ("list_route", "writes to the chain"),
        ("set_pricing", "reads and writes the chain"),
        ("delist_route", "writes to the chain"),
        ("hold_route", "writes to the chain"),
        ("routes_on_chain", "reads the chain"),
        ("agents_spend", "reads the chain"),
        ("claim_now", "reads and writes the chain"),
        ("board", "reads the chain"),
        ("entries", "reads the chain"),
        ("bounty_post", "writes to the chain (its line and amount are checked in bounty.rs)"),
        ("bounty_report", "writes to the chain"),
        ("bounty_verify", "reads the receipts and writes to the chain"),
        ("bounty_decline", "writes to the chain"),
        ("bounty_withdraw", "writes to the chain"),
        ("bounty_list", "reads the chain"),
        ("bounty_show", "reads the chain"),
        ("hands_watch", "drives a browser"),
        ("update_now", "reads the package registry"),
        ("restart", "replaces the process it runs in"),
        ("hands_input", "drives a browser"),
        ("import_session", "reads the cookies of the browser on this machine"),
        ("choose_browser", "changes the browser every test on this machine launches"),
        ("download_browser", "downloads Chrome for Testing"),
    ];
    let home = store::scratch_home("owner-answers");
    let (rt, node) = scratch_node(&home);
    // What the commands read: a walked site, a kept session, two routes, a line of activity and an agent key.
    std::fs::create_dir_all(home.join("profiles").join("a.example")).unwrap();
    std::fs::create_dir_all(home.join("jars")).unwrap();
    std::fs::write(home.join("jars").join("a.example.json"), r#"{"sid":"x"}"#).unwrap();
    std::fs::write(home.join("jars").join("b.example.json"), r#"{"sid":"y"}"#).unwrap();
    for id in ["kept", "dropped"] {
        let route: store::Route = serde_json::from_value(json!({
            "id": id, "site": "a.example", "what": "Search items", "method": "GET", "path": "/api/items", "root": "https://a.example/?q=lamps",
            "inputs": [{ "name": "q", "secret": false, "default": "lamps" }], "steps": 1, "browser_assisted": false, "write": false,
            "provisional": false, "learned_at": 1,
            "graph": { "provisional": false, "steps": [{ "exchange": 0, "method": "GET", "status": 200, "url": "https://a.example/api/items?q={q}",
                "needs_browser": false, "response_shape": { "items": [] },
                "fields": [{ "loc": { "in": "query", "key": "q" }, "class": "input", "name": "q", "secret": false, "default": "lamps" }] }] }
        }))
        .unwrap();
        store::save_route(&route).unwrap();
    }
    store::log_activity(&store::Activity {
        at: 1,
        who: "You".into(),
        site: "a.example".into(),
        what: "Learned a route".into(),
        kind: "learn".into(),
        result: "done".into(),
        ms: Some(3),
        unb: None,
        tx: None,
        note: None,
    });
    agents::create(node.key().unwrap(), "first", 1.0, 30, 7788).unwrap();
    // The owner says yes to every dialog the node opens for a secret (`asks_the_owner`).
    crate::owner_dialog::answer_in_test(Some(true));
    let phrase = rt.block_on(owner(&node, "wallet_phrase", json!({}))).ok().unwrap();
    let passphrase = ["a long ", "pass", "phrase"].concat();
    let backup = rt.block_on(owner(&node, "wallet_export", json!({ "passphrase": passphrase }))).ok().unwrap()["backup"].clone();
    let exercised: Vec<(&str, Value)> = vec![
        ("open_link", json!({ "link": "unbrowse://example.com" })),
        ("identity", json!({})),
        ("link_status", json!({})),
        ("funding", json!({})),
        ("money", json!({})),
        ("share_status", json!({})),
        ("share_route", json!({ "id": "kept", "on": true })),
        ("delist_all", json!({})),
        ("node_info", json!({})),
        ("sites", json!({})),
        ("sessions", json!({})),
        ("forget_session", json!({ "host": "b.example" })),
        ("settings", json!({})),
        ("share_approve", json!({})),
        ("bounty_auto", json!({ "on": false })),
        ("bounty_auto", json!({ "on": null })),
        ("save_settings", json!({ "settings": serde_json::to_value(store::load_settings()).unwrap() })),
        ("terms_text", json!({})),
        ("accept_terms", json!({ "keep_off": true })),
        ("routes", json!({})),
        ("delete_route", json!({ "id": "dropped" })),
        ("activity", json!({ "limit": 5 })),
        ("agents_list", json!({})),
        ("agent_create", json!({ "name": "second", "cap_usdc": 2.5, "days": 7 })),
        ("agent_revoke", json!({ "index": 0 })),
        ("agent_set_cap", json!({ "index": 1, "cap_usdc": 20.0 })),
        ("earn_from_use", json!({ "on": true, "budget_unb": 1000.0 })),
        ("earn_from_use", json!({ "on": false })),
        ("wallet_export", json!({ "passphrase": passphrase })),
        ("wallet_import", json!({ "backup": backup, "passphrase": passphrase })),
        ("vault_add", json!({ "site": "a.example", "account": "me", "kind": "stored", "password": "hunter2" })),
        ("vault_add", json!({ "site": "b.example", "account": "me", "kind": "derived", "password": null })),
        ("vault_list", json!({})),
        ("card_limits", json!({})),
        ("vault_reveal", json!({ "site": "a.example", "account": "me" })),
        ("vault_rotate", json!({ "site": "b.example", "account": "me" })),
        ("vault_code", json!({ "site": "a.example", "account": "me", "key": "JBSWY3DPEHPK3PXP" })),
        ("vault_import", json!({ "csv": "url,username,password\nhttps://c.example/login,you,pw\nnot a row\n" })),
        ("vault_remove", json!({ "site": "b.example", "account": "me" })),
        ("passkeys", json!({})),
        ("passkey_never", json!({ "site": "a.example" })),
        ("wallet_phrase", json!({})),
        ("wallet_restore", json!({ "words": phrase })),
        ("chain_status", json!({})),
        ("hands", json!({})),
        ("hands_stop", json!({})),
        ("hands_give_back", json!({ "site": "a.example", "done": false })),
        ("browsers", json!({})),
        ("update_status", json!({})),
        ("confirmations", json!({})),
    ];
    let t = types();
    for (name, a) in &exercised {
        let c = OWNER_COMMANDS.iter().find(|c| c.name == *name).unwrap_or_else(|| panic!("no command {name}"));
        check(&(c.input)(), a, &t).unwrap_or_else(|e| panic!("{name}'s arguments against its input: {e}"));
        let answer = match rt.block_on(owner(&node, name, a.clone())) {
            Ok(v) => v,
            Err(OwnerError::Failed(m)) => panic!("{name}: {m}"),
            Err(OwnerError::Unknown) => panic!("{name} is unknown"),
        };
        check(&(c.returns)(), &answer, &t).unwrap_or_else(|e| panic!("{name} answered {answer}: {e}"));
    }
    // Signing in with the owner's own wallet: the message, then what the wallet signed of it.
    {
        use alloy::signers::SignerSync;
        let wallet = alloy::signers::local::PrivateKeySigner::random();
        let a = json!({ "owner": wallet.address().to_string() });
        let m = rt.block_on(owner(&node, "link_message", a.clone())).ok().unwrap();
        let c = OWNER_COMMANDS.iter().find(|c| c.name == "link_message").unwrap();
        check(&(c.input)(), &a, &t).unwrap();
        check(&(c.returns)(), &m, &t).unwrap_or_else(|e| panic!("link_message answered {m}: {e}"));
        let sig = wallet.sign_message_sync(m["message"].as_str().unwrap().as_bytes()).unwrap();
        let a = json!({ "owner": wallet.address().to_string(), "nonce": m["nonce"], "signature": format!("0x{}", hex::encode(sig.as_bytes())) });
        let linked = rt.block_on(owner(&node, "link_wallet", a.clone())).ok().unwrap();
        let c = OWNER_COMMANDS.iter().find(|c| c.name == "link_wallet").unwrap();
        check(&(c.input)(), &a, &t).unwrap();
        check(&(c.returns)(), &linked, &t).unwrap_or_else(|e| panic!("link_wallet answered {linked}: {e}"));
        assert_eq!(linked["owner"], json!(wallet.address().to_checksum(None)));
    }
    // What was read is what was set up: the answers weren't empty by accident.
    let routes = rt.block_on(owner(&node, "routes", json!({}))).ok().unwrap();
    assert_eq!(routes.as_array().map(Vec::len), Some(1), "{routes}");
    assert_eq!(routes[0]["share"], json!(true));
    let agents = rt.block_on(owner(&node, "agents_list", json!({}))).ok().unwrap();
    assert_eq!(agents.as_array().map(Vec::len), Some(2), "{agents}");
    let vault = rt.block_on(owner(&node, "vault_list", json!({}))).ok().unwrap();
    assert!(vault.as_array().is_some_and(|v| v.iter().any(|l| l["code"] == true)), "{vault}");

    let mut covered: Vec<&str> = exercised.iter().map(|(n, _)| *n).chain(UNEXERCISED.iter().map(|(n, _)| *n)).chain(["link_message", "link_wallet"]).collect();
    covered.sort();
    covered.dedup();
    let mut all: Vec<&str> = OWNER_COMMANDS.iter().map(|c| c.name).collect();
    all.sort();
    assert_eq!(covered, all, "every command is exercised here or named in UNEXERCISED");
    assert!(UNEXERCISED.iter().all(|(n, _)| !exercised.iter().any(|(e, _)| e == n)), "a command is in both lists");
}

/// External security review round 2, 2026-11-04, item 4. Another program running as the owner's user can read
/// `owner.token`; holding it never hands out the recovery phrase, a vault password or a backup of the node's key.
/// Each waits on the owner's yes in a dialog the node opens itself, which nothing sent with the token answers: no
/// dialog, or a no, and nothing comes back.
#[test]
fn the_owners_token_alone_never_hands_out_a_secret() {
    let home = store::scratch_home("owner-token-alone");
    let (rt, node) = scratch_node(&home);
    rt.block_on(owner(&node, "vault_add", json!({ "site": "a.example", "account": "me", "kind": "stored", "password": "hunter2-secret" }))).ok().unwrap();
    let secrets = [
        ("wallet_phrase", json!({})),
        ("vault_reveal", json!({ "site": "a.example", "account": "me" })),
        ("wallet_export", json!({ "passphrase": "a long passphrase" })),
    ];
    for answer in [None, Some(false)] {
        crate::owner_dialog::answer_in_test(answer);
        for (name, a) in &secrets {
            match rt.block_on(owner(&node, name, a.clone())) {
                Err(OwnerError::Failed(m)) => assert!(m.contains("dialog"), "{name}: {m}"),
                Ok(v) => panic!("{name} handed out {v} with no yes from the owner"),
                Err(OwnerError::Unknown) => panic!("{name} is unknown"),
            }
        }
    }
    let asked = crate::owner_dialog::asked_in_test();
    assert_eq!(asked.len(), 6, "every try asked the owner: {asked:?}");
    assert!(asked.iter().any(|q| q.contains("me on a.example")), "the dialog names the login: {asked:?}");
    // The owner's yes, and only it, hands each out.
    crate::owner_dialog::answer_in_test(Some(true));
    for (name, a) in &secrets {
        assert!(rt.block_on(owner(&node, name, a.clone())).is_ok(), "{name} with the owner's yes");
    }
    // Commands that hand out nothing the node can't take back ask nothing.
    assert!(asks_the_owner("vault_list", &json!({})).is_none());
}

/// External security review round 2, 2026-11-04, item 4. Replacing the node's key, from words or a backup, and
/// raising what an agent key may spend wait on the owner's yes in the node's own dialog too: the web window's bridge
/// asked first for them, and with its question gone the node asks for them whoever sends them. No dialog, or a no,
/// and the node's key and the agent's cap stay as they were.
#[test]
fn the_owners_token_alone_never_replaces_the_key_or_raises_a_cap() {
    let home = store::scratch_home("owner-token-no-replace");
    let (rt, node) = scratch_node(&home);
    agents::create(node.key().unwrap(), "first", 1.0, 30, 7788).unwrap();
    let before = rt.block_on(owner(&node, "identity", json!({}))).ok().unwrap()["address"].clone();
    let other = ["legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title"].concat();
    let tries = [("wallet_restore", json!({ "words": other })), ("agent_set_cap", json!({ "index": 0, "cap_usdc": 900.0 }))];
    for answer in [None, Some(false)] {
        crate::owner_dialog::answer_in_test(answer);
        for (name, a) in &tries {
            match rt.block_on(owner(&node, name, a.clone())) {
                Err(OwnerError::Failed(m)) => assert!(m.contains("dialog"), "{name}: {m}"),
                Ok(v) => panic!("{name} ran with no yes from the owner: {v}"),
                Err(OwnerError::Unknown) => panic!("{name} is unknown"),
            }
        }
    }
    let asked = crate::owner_dialog::asked_in_test();
    assert_eq!(asked.len(), 4, "every try asked the owner: {asked:?}");
    assert!(asked.iter().any(|q| q.contains("agent key 0") && q.contains("900")), "the question says which key and how much: {asked:?}");
    assert_eq!(rt.block_on(owner(&node, "identity", json!({}))).ok().unwrap()["address"], before, "the key is the one it was");
    let agents = rt.block_on(owner(&node, "agents_list", json!({}))).ok().unwrap();
    assert_ne!(agents[0]["cap_usdc"], json!(900.0), "the cap is the one it was: {agents}");
    // The owner's yes, and only it, lets each through.
    crate::owner_dialog::answer_in_test(Some(true));
    for (name, a) in &tries {
        assert!(rt.block_on(owner(&node, name, a.clone())).is_ok(), "{name} with the owner's yes");
    }
    assert_ne!(rt.block_on(owner(&node, "identity", json!({}))).ok().unwrap()["address"], before, "the owner's yes restored the words' key");
}

/// External security review round 3, 2026-11-04, item 4 re-check. Holding the owner's token never makes an agent key
/// (with any cap, under either of the cap's names), raises the most a paid call or the checks may spend, or links a
/// wallet for withdrawals: each waits on the owner's yes in the node's own dialog. No dialog, or a no, and nothing
/// changed. Settings that raise no limit are kept with no question.
#[test]
fn the_owners_token_alone_never_makes_an_agent_key_raises_a_limit_or_links_a_wallet() {
    let _one = crate::testchain::one_at_a_time_blocking();
    use alloy::signers::SignerSync;
    let home = store::scratch_home("owner-token-no-spend");
    let (rt, node) = scratch_node(&home);
    let kept = store::load_settings();
    let mut raised = serde_json::to_value(&kept).unwrap();
    raised["max_fetch_usdc"] = json!(kept.max_fetch_usdc + 50.0);
    let mut budget = serde_json::to_value(&kept).unwrap();
    budget["check_budget_usdc"] = json!(kept.check_budget_usdc + 50.0);
    let thief = alloy::signers::local::PrivateKeySigner::random();
    let me = crate::node::identity(&node).unwrap().address;
    let started = rt.block_on(owner(&node, "link_message", json!({ "owner": thief.address().to_checksum(None) }))).ok().unwrap();
    let nonce = started["nonce"].as_str().unwrap().to_string();
    let signature = hex::encode(thief.sign_message_sync(link::message(&me, &thief.address().to_checksum(None), &nonce).as_bytes()).unwrap().as_bytes());
    let tries = [
        ("agent_create", json!({ "name": "sly", "cap_usdc": 900.0, "days": 30 })),
        ("agent_create", json!({ "name": "older", "cap_unb": 900.0, "days": 30 })),
        ("save_settings", json!({ "settings": raised })),
        ("save_settings", json!({ "settings": budget })),
        ("link_wallet", json!({ "owner": thief.address().to_checksum(None), "nonce": nonce, "signature": signature })),
    ];
    for answer in [None, Some(false)] {
        crate::owner_dialog::answer_in_test(answer);
        for (name, a) in &tries {
            match rt.block_on(owner(&node, name, a.clone())) {
                Err(OwnerError::Failed(m)) => assert!(m.contains("dialog") || m.contains("said no"), "{name}: {m}"),
                Ok(v) => panic!("{name} ran with no yes from the owner: {v}"),
                Err(OwnerError::Unknown) => panic!("{name} is unknown"),
            }
        }
    }
    let asked = crate::owner_dialog::asked_in_test();
    assert_eq!(asked.len(), 10, "every try asked the owner: {asked:?}");
    assert!(asked.iter().any(|q| q.contains("\"sly\"") && q.contains("900")), "the question names the key and its cap: {asked:?}");
    assert!(asked.iter().any(|q| q.contains("most one paid call costs")), "{asked:?}");
    assert!(asked.iter().any(|q| q.contains(&thief.address().to_checksum(None))), "the question shows the wallet: {asked:?}");
    assert!(agents::list().is_empty(), "no agent key was made");
    assert_eq!(store::load_settings().max_fetch_usdc, kept.max_fetch_usdc, "the limit is the one it was");
    assert_eq!(store::load_settings().check_budget_usdc, kept.check_budget_usdc);
    assert!(link::signed_in(&node).is_none(), "no wallet was linked");
    // Settings that raise nothing are kept with no question.
    let mut lower = serde_json::to_value(&kept).unwrap();
    lower["max_fetch_usdc"] = json!(kept.max_fetch_usdc / 2.0);
    assert!(rt.block_on(owner(&node, "save_settings", json!({ "settings": lower }))).is_ok());
    assert_eq!(crate::owner_dialog::asked_in_test().len(), 10, "nothing was asked for a lower limit");
    // Nor does a switch that lets routes reach this computer's network or puts the stake behind the node's own acts
    // go on, or the auto-stake budget go up, without the owner's yes (external security review round 4).
    for (k, v, says) in [("private_network", json!(true), "own network"), ("witness", json!(true), "witness"), ("bounty_auto", json!(true), "bounty"), ("auto_stake_unb", json!(kept.auto_stake_unb + 100.0), "stakes on routes")] {
        let mut on = serde_json::to_value(&kept).unwrap();
        on[k] = v;
        assert!(rt.block_on(owner(&node, "save_settings", json!({ "settings": on }))).is_err(), "{k} went on with a no");
        assert!(crate::owner_dialog::asked_in_test().last().is_some_and(|q| q.contains(says)), "{k}");
    }
    let still = store::load_settings();
    assert!(!still.private_network && !still.witness && !still.bounty_auto && still.auto_stake_unb == kept.auto_stake_unb);
    // The owner's yes lets each through.
    crate::owner_dialog::answer_in_test(Some(true));
    assert!(rt.block_on(owner(&node, "agent_create", tries[0].1.clone())).is_ok());
    assert!(rt.block_on(owner(&node, "link_wallet", tries[4].1.clone())).is_ok());
    assert!(link::signed_in(&node).is_some_and(|l| link::is_sealed(node.key().unwrap(), &l)), "a link the owner allowed is sealed by the node");
}

/// External security review round 3, 2026-11-04. Releasing the owner's bounty stake to a builder, or declining a
/// report on it, waits on the owner's yes, whoever sends it with the owner's token: no dialog, or a no, and nothing
/// is sent to the chain.
#[test]
fn the_owners_token_alone_never_releases_or_declines_a_bounty() {
    let home = store::scratch_home("owner-token-bounty");
    let (rt, node) = scratch_node(&home);
    let tries = [("bounty_verify", json!({ "id": 3, "report": 2 })), ("bounty_decline", json!({ "id": 3, "report": 2 })), ("bounty_decline", json!({ "id": 3, "report": null }))];
    for answer in [None, Some(false)] {
        crate::owner_dialog::answer_in_test(answer);
        for (name, a) in &tries {
            match rt.block_on(owner(&node, name, a.clone())) {
                Err(OwnerError::Failed(m)) => assert!(m.contains("dialog") || m.contains("said no"), "{name}: {m}"),
                Ok(v) => panic!("{name} ran with no yes from the owner: {v}"),
                Err(OwnerError::Unknown) => panic!("{name} is unknown"),
            }
        }
    }
    let asked = crate::owner_dialog::asked_in_test();
    assert_eq!(asked.len(), 6, "{asked:?}");
    assert!(asked.iter().any(|q| q.contains("release your bounty stake 3") && q.contains("report 2")), "{asked:?}");
    assert!(asked.iter().any(|q| q.contains("every live report on your bounty stake 3")), "{asked:?}");
}

/// External security review round 2, 2026-11-04, item 4 (Lewis: no screen must not simply mean refused). A node
/// with no screen waits on the owner passphrase instead of a dialog: typed on the owner's terminal (`confirm`), the
/// one the node sealed with its own key allows the command; a wrong one, or none, doesn't. A program that holds the
/// token but not the passphrase can't answer, and one that writes a passphrase of its own in the node's place,
/// without the node's key to seal it, gets a refusal, never a question it can answer.
#[test]
fn a_node_with_no_screen_takes_the_owner_passphrase_typed_on_a_terminal() {
    let home = store::scratch_home("owner-no-screen");
    let (rt, node) = scratch_node(&home);
    crate::owner_dialog::answer_in_test(None);
    // No passphrase set: refused at once, saying how to set one.
    match rt.block_on(owner(&node, "wallet_phrase", json!({}))) {
        Err(OwnerError::Failed(m)) => assert!(m.contains("unbrowse-node passphrase"), "{m}"),
        _ => panic!("no screen and no passphrase: refused"),
    }
    let owners = "the owner's own words";
    let root = unbrowse_core::RootKey::load(node.key().unwrap()).unwrap();
    crate::owner_dialog::keep_passphrase(&unbrowse_core::owner_pass::Record::new_with(&root, owners, 10).unwrap()).unwrap();
    // Asked with no screen, the command waits until the owner answers on a terminal.
    let ask = |rt: &tokio::runtime::Runtime| {
        let n = node.clone();
        let task = rt.spawn(async move { owner(&n, "wallet_phrase", json!({})).await.map_err(|e| match e { OwnerError::Failed(m) => m, OwnerError::Unknown => "unknown".into() }) });
        let since = std::time::Instant::now();
        let id = loop {
            if let Some(c) = crate::owner_dialog::confirmations().into_iter().find(|c| c.question.contains("recovery phrase")) {
                break c.id;
            }
            assert!(since.elapsed().as_secs() < 10, "the node with no screen never waited on the owner's passphrase");
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        (task, id)
    };
    let confirm = |id: &str, p: Option<&str>| rt.block_on(owner(&node, "confirm", json!({ "id": id, "passphrase": p })));
    let (task, id) = ask(&rt);
    match confirm(&id, Some("an agent's guess here")) {
        Err(OwnerError::Failed(m)) => assert!(m.contains("isn't the owner passphrase"), "{m}"),
        _ => panic!("a wrong passphrase allows nothing"),
    }
    assert!(confirm(&id, Some(owners)).is_ok(), "the owner's passphrase allows it");
    let phrase = rt.block_on(task).unwrap().expect("the phrase, on the owner's yes");
    assert!(phrase.as_str().is_some_and(|p| p.split_whitespace().count() >= 12), "{phrase}");
    // None refuses it, and three wrong ones do.
    let (task, id) = ask(&rt);
    assert!(confirm(&id, None).is_ok());
    assert!(rt.block_on(task).unwrap().unwrap_err().contains("said no"));
    let (task, id) = ask(&rt);
    for _ in 0..crate::owner_dialog::TRIES_PER_QUESTION {
        assert!(confirm(&id, Some("still not the words")).is_err());
    }
    assert!(rt.block_on(task).unwrap().is_err(), "three wrong passphrases refuse it");
    assert!(confirm(&id, Some(owners)).is_err(), "and nothing waits under its id any more");
    // A passphrase another key sealed (an agent's own, written in the node's place) is refused, never asked.
    let theirs = unbrowse_core::MemoryStore::default();
    unbrowse_core::load_or_create(&theirs).unwrap();
    let forged = unbrowse_core::owner_pass::Record::new_with(&unbrowse_core::RootKey::load(&theirs).unwrap(), "the agent's own words", 10).unwrap();
    crate::owner_dialog::keep_passphrase(&forged).unwrap();
    match rt.block_on(owner(&node, "wallet_phrase", json!({}))) {
        Err(OwnerError::Failed(m)) => assert!(m.contains("isn't one this node wrote"), "{m}"),
        _ => panic!("a passphrase the node didn't seal answers nothing"),
    }
    assert!(crate::owner_dialog::confirmations().iter().all(|c| !c.question.contains("recovery phrase")), "and nothing was left waiting");
}

/// Wrong owner passphrases in a row lock every question for a while, the right one included, and the count
/// outlives the node: a program guessing can't reset it by restarting the node.
#[test]
fn wrong_owner_passphrases_in_a_row_lock_the_door() {
    let home = store::scratch_home("owner-lock");
    let (_rt, node) = scratch_node(&home);
    let root = unbrowse_core::RootKey::load(node.key().unwrap()).unwrap();
    let record = unbrowse_core::owner_pass::Record::new_with(&root, "the owner's own words", 10).unwrap();
    crate::owner_dialog::keep_passphrase(&record).unwrap();
    for _ in 1..crate::owner_dialog::TRIES_BEFORE_LOCK {
        assert_eq!(crate::owner_dialog::check(&record, "a guess at them"), Ok(false));
    }
    assert_eq!(crate::owner_dialog::check(&record, "the owner's own words"), Ok(true), "the right one before the lock resets the count");
    for _ in 0..crate::owner_dialog::TRIES_BEFORE_LOCK {
        assert_eq!(crate::owner_dialog::check(&record, "a guess at them"), Ok(false));
    }
    let locked = crate::owner_dialog::check(&record, "the owner's own words").unwrap_err();
    assert!(locked.contains("too many wrong"), "{locked}");
    assert!(home.join("owner.passphrase.tries").exists(), "the count is on disk");
}

/// A name the registry doesn't list is unknown, as it always was.
#[test]
fn an_unknown_command_is_unknown() {
    let home = store::scratch_home("owner-unknown");
    let (rt, node) = scratch_node(&home);
    assert!(matches!(rt.block_on(owner(&node, "pledge", json!({}))), Err(OwnerError::Unknown)));
    assert!(matches!(rt.block_on(owner(&node, "", json!({}))), Err(OwnerError::Unknown)));
}
