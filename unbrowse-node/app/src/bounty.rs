//! Bounties from the owner's side (spec §80, §84): the owner commands `bounty_*` and `unbrowse-node bounty …`, which sends
//! them to the running node. The writes are signed by the node's own key (`chain::bounty`); nothing here writes calldata
//! by hand.
//!
//!   unbrowse-node bounty post <intent…> <amount>     stake UNB, a whole number of 1,000, on a route that doesn't exist yet
//!   unbrowse-node bounty report <bounty id> <route>    report this node's listed route (or an entry id) against a stake
//!   unbrowse-node bounty verify <bounty id> <report>   release it on that report: your next paid call to its entry names it
//!   unbrowse-node bounty decline <bounty id> [report]  decline its live reports, every one in a batch, or the one named
//!   unbrowse-node bounty withdraw <bounty id>          ask to withdraw it, then, once the wait is over, take it back
//!   unbrowse-node bounty list [--mine] [--json]      every stake, newest first
//!   unbrowse-node bounty show <bounty id> [--json]     one stake: amount, reports, silence deadline, withdrawal
//!   unbrowse-node bounty auto [on|off]                 whether the node takes these steps for you (spec §88), off by default

use std::sync::Arc;

use alloy::primitives::FixedBytes;
use serde_json::{json, Value};

use crate::{chain, store, Node};

/// The entry a route names: `0x` and 64 hex digits as it is, else the entry of the route this node keeps and lists.
pub fn entry_of(route: &str, routes: &[store::Route]) -> Result<FixedBytes<32>, String> {
    let route = route.trim();
    if route.len() == 66 && route.starts_with("0x") {
        return route.parse().map_err(|_| format!("route: {route} isn't an entry id"));
    }
    let kept = routes.iter().find(|r| r.id == route).ok_or_else(|| format!("route: this node keeps no route {route}"))?;
    let listing = kept.listing.as_ref().ok_or_else(|| format!("route: {route} isn't listed yet; list it first (`list_route`), then report it"))?;
    listing.entry_id.parse().map_err(|_| format!("route: {route}'s entry id {} doesn't read", listing.entry_id))
}

pub async fn post(node: &Arc<Node>, intent: String, amount: f64) -> Result<chain::BountyDone, String> {
    chain::bounty_units(amount)?;
    let r = chain::bounty_post(&node.chain, node.key()?, &intent, amount).await;
    node.events.emit("activity", ());
    r
}

pub async fn report(node: &Arc<Node>, id: u64, route: String) -> Result<chain::BountyDone, String> {
    let entry = entry_of(&route, &store::load_routes())?;
    let r = chain::bounty_report(&node.chain, node.key()?, id, entry).await;
    node.events.emit("activity", ());
    r
}

/// What the owner hears when no call of this node's could keep its word.
const UNNAMEABLE: &str = "no agent key here pays from this wallet, and only the poster's own paid call names a report (R8.26), so a naming would never be carried: nothing was kept. Point a key at this node's own deposit, or decline the report";

/// Whether any live key's calls are paid by this wallet: a key the owner's other wallet granted pays from that one, and
/// a line of another payer's is never the poster's named call (`autobounty::naming_for`).
pub fn can_name(keys: &[crate::agents::Agent]) -> bool {
    keys.iter().any(|a| !a.revoked && a.pays_from().is_none())
}

/// The owner's word to release its open stake `id` on live report `report` (R8.26): kept, so the next passed paid call
/// its wallet makes to the report's entry names the stake and the report in its line, and the stake is released when
/// that call is claimed. Nothing is sent now: there is no separate approval step.
pub async fn verify(node: &Arc<Node>, id: u64, report: u64) -> Result<chain::BountyDone, String> {
    let keys = node.key()?;
    if !can_name(&crate::agents::list()) {
        return Err(UNNAMEABLE.into());
    }
    let entry = chain::bounty_nameable(&node.chain, keys, id, report).await?;
    crate::autobounty::approve(chain::owner_address(keys)?, id, report, entry, "owner")?;
    node.events.emit("activity", ());
    Ok(chain::BountyDone {
        id,
        did: "named".into(),
        txs: vec![],
        note: format!("Kept: your next passed paid call to entry {entry:#x} names bounty {id} and report {report}; the stake is released to its builder when that call is claimed (call it with `unbrowse_call`, route_id {entry:#x})."),
    })
}

pub async fn decline(node: &Arc<Node>, id: u64, report: Option<u64>) -> Result<chain::BountyDone, String> {
    let r = chain::bounty_decline(&node.chain, node.key()?, id, report).await;
    node.events.emit("activity", ());
    r
}

pub async fn withdraw(node: &Arc<Node>, id: u64) -> Result<chain::BountyDone, String> {
    let r = chain::bounty_withdraw(&node.chain, node.key()?, id).await;
    node.events.emit("activity", ());
    r
}

/// Whether the node takes the bounty steps for its owner (spec §88, `autobounty`): `on` sets it, none only reads it.
pub fn auto(on: Option<bool>) -> Result<Value, String> {
    let _held = store::settings_held();
    let mut s = store::load_settings();
    if let Some(on) = on {
        s.bounty_auto = on;
        store::save_settings(&s)?;
        if on {
            crate::autobounty::kick();
        }
    }
    Ok(json!({ "on": s.bounty_auto }))
}

/// What `bounty auto` and `bounty list` say of it.
pub fn auto_line(on: bool) -> &'static str {
    match on {
        true => "Bounty steps: on. The node reports your listed routes your agent says do an open bounty, releases your bounties when your agent uses a reported route and says it does, and declines unanswered reports before their window ends (spec §88). `bounty auto off` stops it.",
        false => "Bounty steps: off. The node reports, releases and declines nothing by itself; answer each report with `bounty verify` or `bounty decline` within 30 epochs, or the stake can be burned. `bounty auto on` turns them back on.",
    }
}

pub async fn list(node: &Arc<Node>, mine: bool) -> Result<Vec<chain::BountyView>, String> {
    chain::bounty_list(&node.chain, node.key()?, mine).await
}

pub async fn show(node: &Arc<Node>, id: u64) -> Result<chain::BountyView, String> {
    chain::bounty_show(&node.chain, node.key()?, id).await
}

const USAGE: &str = "usage: unbrowse-node bounty post <intent…> <amount> | bounty report <bounty id> <route> | bounty verify <bounty id> <report id> | bounty decline <bounty id> [report id] | bounty withdraw <bounty id> | bounty list [--mine] [--json] | bounty show <bounty id> [--json] | bounty auto [on|off]";

/// What a `bounty` command line asks the node: the owner command and its arguments, and whether to print JSON. A usage
/// error, or an amount the bounties would refuse, is said here, before anything reaches the node.
pub fn request(args: &[String]) -> Result<(&'static str, Value, bool), String> {
    let json_out = args.iter().any(|a| a == "--json");
    let words: Vec<&str> = args.iter().map(String::as_str).filter(|a| *a != "--json").collect();
    let id = |w: &str| w.parse::<u64>().map_err(|_| format!("{w} isn't a bounty id (a whole number, as `bounty list` shows)"));
    let (cmd, body) = match words.as_slice() {
        ["post", intent @ .., amount] if !intent.is_empty() => {
            let amount: f64 = amount.replace([',', '_'], "").parse().map_err(|_| format!("{amount} isn't an amount of UNB"))?;
            chain::bounty_units(amount)?;
            ("bounty_post", json!({ "intent": intent.join(" "), "amount": amount }))
        }
        ["report", d, route] => ("bounty_report", json!({ "id": id(d)?, "route": route })),
        ["verify", d, r] => ("bounty_verify", json!({ "id": id(d)?, "report": r.parse::<u64>().map_err(|_| format!("{r} isn't a report id"))? })),
        ["decline", d] => ("bounty_decline", json!({ "id": id(d)?, "report": null })),
        ["decline", d, r] => ("bounty_decline", json!({ "id": id(d)?, "report": r.parse::<u64>().map_err(|_| format!("{r} isn't a report id"))? })),
        ["withdraw", d] => ("bounty_withdraw", json!({ "id": id(d)? })),
        ["list"] => ("bounty_list", json!({ "mine": false })),
        ["list", "--mine"] => ("bounty_list", json!({ "mine": true })),
        ["show", d] => ("bounty_show", json!({ "id": id(d)? })),
        ["auto"] => ("bounty_auto", json!({ "on": null })),
        ["auto", "on"] => ("bounty_auto", json!({ "on": true })),
        ["auto", "off"] => ("bounty_auto", json!({ "on": false })),
        _ => return Err(USAGE.into()),
    };
    Ok((cmd, body, json_out))
}

/// One stake as a few lines a person reads.
pub fn describe(v: &Value) -> String {
    let n = |k: &str| v[k].as_u64().unwrap_or(0);
    let mut out = format!(
        "bounty {} — {} UNB on \"{}\" ({}{})\n  poster {}{}; since epoch {}, now {}\n",
        n("id"),
        v["amount"].as_f64().unwrap_or(0.0),
        v["intent"].as_str().unwrap_or(""),
        v["state"].as_str().unwrap_or(""),
        if v["burnable"] == true { ", burnable now" } else { "" },
        v["poster"].as_str().unwrap_or(""),
        if v["mine"] == true { " (you)" } else { "" },
        n("since"),
        n("epoch"),
    );
    match v["silence_deadline"].as_u64() {
        Some(t) => out += &format!("  {} report(s) owe an answer; silence after epoch {t} lets anyone burn it\n", n("unanswered")),
        None if v["state"] == "open" => out += "  no answer owed\n",
        None => {}
    }
    match v["withdraw"].as_str().unwrap_or("") {
        "waiting" => out += &format!("  withdrawal asked: possible from epoch {}\n", n("exit_at")),
        "blocked" => out += &format!("  withdrawal due since epoch {}, blocked until a batch decline answers the reports filed before it\n", n("exit_at")),
        "ready" => out += "  withdrawal ready: `bounty withdraw` takes it back\n",
        _ => {}
    }
    if let Some(e) = v["entry"].as_str() {
        out += &format!("  released to {} (entry {e})\n", v["builder"].as_str().unwrap_or(""));
    }
    for r in v["reports"].as_array().into_iter().flatten() {
        let mark = match r["status"].as_str().unwrap_or("") {
            "live" if r["late"] == true => "live, filed after the withdrawal was asked: it can't burn the stake".to_string(),
            "live" => format!("answer by epoch {}", r["respond_by"].as_u64().unwrap_or(0)),
            "answered" => "answered by your named call, which paid nothing: its entry wasn't live under its builder".to_string(),
            other => other.to_string(),
        };
        out += &format!("  report {}: entry {} by {} at epoch {} — {mark}\n", r["id"], r["entry"].as_str().unwrap_or(""), r["builder"].as_str().unwrap_or(""), r["at"]);
    }
    out
}

pub fn cli(args: &[String]) -> i32 {
    let (cmd, body, json_out) = match request(args) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return 2;
        }
    };
    match crate::owner_call_within(cmd, body, std::time::Duration::from_secs(300)) {
        Ok(v) if json_out => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            0
        }
        Ok(v) => {
            if cmd == "bounty_list" {
                if let Ok(a) = crate::owner_call_within("bounty_auto", json!({ "on": null }), std::time::Duration::from_secs(30)) {
                    println!("{}\n", auto_line(a["on"] != false));
                }
            }
            match cmd {
                "bounty_auto" => println!("{}", auto_line(v["on"] != false)),
                "bounty_list" if v.as_array().is_some_and(Vec::is_empty) => println!("No bounty stakes yet."),
                "bounty_list" => v.as_array().into_iter().flatten().for_each(|d| print!("{}", describe(d))),
                "bounty_show" => print!("{}", describe(&v)),
                _ => {
                    println!("{}", v["note"].as_str().unwrap_or(""));
                    for t in v["txs"].as_array().into_iter().flatten() {
                        println!("  tx {}", t.as_str().unwrap_or(""));
                    }
                }
            }
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the poster's own line can be its named call, so a word no live key of this wallet could carry isn't taken.
    #[test]
    fn a_naming_needs_a_live_key_paying_from_this_wallet() {
        let own = crate::agents::Agent { index: 1, name: "own".into(), address: String::new(), cap_usdc: 1.0, expires: 0, created: 0, revoked: false, tx: None, salt: None, auto: false, cap_set: false, payers: vec![] };
        let elsewhere = crate::agents::Agent { payers: vec![(0, Some(format!("{:#x}", alloy::primitives::Address::repeat_byte(0xaa))))], ..own.clone() };
        let revoked = crate::agents::Agent { revoked: true, ..own.clone() };
        assert!(can_name(&[elsewhere.clone(), own]));
        assert!(!can_name(&[elsewhere, revoked]));
        assert!(!can_name(&[]));
    }

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    /// Each command line becomes the owner command it names, with the arguments the registry says it takes.
    #[test]
    fn each_bounty_line_is_its_owner_command() {
        let cases = [
            ("post index facebook 2000", "bounty_post", json!({ "intent": "index facebook", "amount": 2000.0 })),
            ("post index facebook 20,000", "bounty_post", json!({ "intent": "index facebook", "amount": 20000.0 })),
            ("report 3 kept-route", "bounty_report", json!({ "id": 3, "route": "kept-route" })),
            ("verify 3 7", "bounty_verify", json!({ "id": 3, "report": 7 })),
            ("decline 3", "bounty_decline", json!({ "id": 3, "report": null })),
            ("decline 3 7", "bounty_decline", json!({ "id": 3, "report": 7 })),
            ("withdraw 3", "bounty_withdraw", json!({ "id": 3 })),
            ("list", "bounty_list", json!({ "mine": false })),
            ("list --mine", "bounty_list", json!({ "mine": true })),
            ("show 3 --json", "bounty_show", json!({ "id": 3 })),
            ("auto", "bounty_auto", json!({ "on": null })),
            ("auto on", "bounty_auto", json!({ "on": true })),
            ("auto off", "bounty_auto", json!({ "on": false })),
        ];
        for (line, cmd, body) in cases {
            let (c, b, _) = request(&words(line)).unwrap_or_else(|e| panic!("{line}: {e}"));
            assert_eq!((c, &b), (cmd, &body), "{line}");
            let entry = crate::commands::OWNER_COMMANDS.iter().find(|o| o.name == c).unwrap_or_else(|| panic!("no owner command {c}"));
            crate::apischema::check(&(entry.input)(), &b, &crate::apischema::types()).unwrap_or_else(|e| panic!("{line}: {e}"));
        }
        assert!(request(&words("show 3 --json")).unwrap().2);
    }

    /// An amount the bounties would refuse is refused on the command line, saying why, and reaches no node.
    #[test]
    fn a_stake_not_in_thousands_never_reaches_the_node() {
        for line in ["post index facebook 1500", "post index facebook 0", "post index facebook 999.5"] {
            let e = request(&words(line)).unwrap_err();
            assert!(e.contains("whole number of 1,000 UNB"), "{line}: {e}");
        }
        assert!(request(&words("post 2000")).unwrap_err().starts_with("usage:"));
        assert!(request(&words("verify three 7")).unwrap_err().contains("isn't a bounty id"));
        assert!(request(&words("burn 3")).unwrap_err().starts_with("usage:"));
    }

    /// A route is reported by its entry: an entry id as it is, a kept route by its listing's, and an unlisted route not
    /// at all.
    #[test]
    fn a_route_is_reported_by_its_listed_entry() {
        let e = format!("0x{}", "ab".repeat(32));
        let route = |id: &str, listed: Option<&str>| -> store::Route {
            let mut v = json!({
                "id": id, "site": "a.example", "what": "Search items", "method": "GET", "path": "/api/items", "root": "https://a.example/",
                "inputs": [], "steps": 1, "browser_assisted": false, "walk_without_fragment": true, "read_by": crate::store::ReadBy::current(), "write": false, "provisional": false, "learned_at": 1,
                "graph": { "provisional": false, "steps": [] }
            });
            if let Some(entry) = listed {
                v["listing"] = json!({ "entry_id": entry, "tx": "0x", "listed_at": 1, "live": true });
            }
            serde_json::from_value(v).unwrap()
        };
        let routes = vec![route("listed", Some(&e)), route("kept", None)];
        assert_eq!(entry_of(&e, &[]).unwrap(), e.parse::<FixedBytes<32>>().unwrap());
        assert_eq!(entry_of("listed", &routes).unwrap(), e.parse::<FixedBytes<32>>().unwrap());
        assert!(entry_of("kept", &routes).unwrap_err().contains("isn't listed yet"));
        assert!(entry_of("gone", &routes).unwrap_err().contains("keeps no route"));
    }

    /// What `bounty show` prints says the amount, who answers by when, and the withdrawal.
    #[test]
    fn a_stake_reads_as_its_deadline_and_withdrawal() {
        let v = json!({
            "id": 4, "intent": "index facebook", "intent_id": "0x", "poster": "0xP", "mine": true, "state": "open", "amount": 2000.0,
            "open_on_intent": 2000.0, "since": 3, "epoch": 10, "withdraw": "waiting", "exit_at": 33, "unanswered": 1,
            "silence_deadline": 39, "burnable": false, "entry": null, "route": null, "builder": null,
            "reports": [{ "id": 2, "entry": "0xE", "builder": "0xB", "at": 9, "respond_by": 39, "status": "live", "late": false }, { "id": 3, "entry": "0xF", "builder": "0xC", "at": 10, "respond_by": 40, "status": "declined", "late": false }]
        });
        let s = describe(&v);
        for want in ["2000 UNB on \"index facebook\"", "(you)", "silence after epoch 39", "possible from epoch 33", "report 2: entry 0xE by 0xB at epoch 9 — answer by epoch 39", "report 3: entry 0xF by 0xC at epoch 10 — declined"] {
            assert!(s.contains(want), "{want} in {s}");
        }
    }
}
