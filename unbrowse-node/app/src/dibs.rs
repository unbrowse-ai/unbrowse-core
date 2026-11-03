//! Dibs bounties from the owner's side (spec §80): the owner commands `dibs_*` and `unbrowse-node dibs …`, which sends
//! them to the running node. The writes are signed by the node's own key (`chain::dibs`); nothing here writes calldata
//! by hand.
//!
//!   unbrowse-node dibs post <intent…> <amount>     stake UNB, a whole number of 1,000, on a route that doesn't exist yet
//!   unbrowse-node dibs report <dibs id> <route>    report this node's listed route (or an entry id) for a stake
//!   unbrowse-node dibs verify <dibs id> <report>   release it on that report, with your own passed paid call to its route
//!   unbrowse-node dibs decline <dibs id> [report]  decline its reports, every one, or through the one named
//!   unbrowse-node dibs withdraw <dibs id>          ask to withdraw it, then, once the wait is over, take it back
//!   unbrowse-node dibs list [--mine] [--json]      every stake, newest first
//!   unbrowse-node dibs show <dibs id> [--json]     one stake: amount, reports, silence deadline, withdrawal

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

pub async fn post(node: &Arc<Node>, intent: String, amount: f64) -> Result<chain::DibsDone, String> {
    chain::dibs_units(amount)?;
    let r = chain::dibs_post(&node.chain, node.key()?, &intent, amount).await;
    node.events.emit("activity", ());
    r
}

pub async fn report(node: &Arc<Node>, id: u64, route: String) -> Result<chain::DibsDone, String> {
    let entry = entry_of(&route, &store::load_routes())?;
    let r = chain::dibs_report(&node.chain, node.key()?, id, entry).await;
    node.events.emit("activity", ());
    r
}

pub async fn verify(node: &Arc<Node>, id: u64, report: u64) -> Result<chain::DibsDone, String> {
    let r = chain::dibs_verify(&node.chain, node.key()?, id, report).await;
    node.events.emit("activity", ());
    r
}

pub async fn decline(node: &Arc<Node>, id: u64, report: Option<u64>) -> Result<chain::DibsDone, String> {
    let r = chain::dibs_decline(&node.chain, node.key()?, id, report).await;
    node.events.emit("activity", ());
    r
}

pub async fn withdraw(node: &Arc<Node>, id: u64) -> Result<chain::DibsDone, String> {
    let r = chain::dibs_withdraw(&node.chain, node.key()?, id).await;
    node.events.emit("activity", ());
    r
}

pub async fn list(node: &Arc<Node>, mine: bool) -> Result<Vec<chain::DibsView>, String> {
    chain::dibs_list(&node.chain, node.key()?, mine).await
}

pub async fn show(node: &Arc<Node>, id: u64) -> Result<chain::DibsView, String> {
    chain::dibs_show(&node.chain, node.key()?, id).await
}

const USAGE: &str = "usage: unbrowse-node dibs post <intent…> <amount> | dibs report <dibs id> <route> | dibs verify <dibs id> <report id> | dibs decline <dibs id> [report id] | dibs withdraw <dibs id> | dibs list [--mine] [--json] | dibs show <dibs id> [--json]";

/// What a `dibs` command line asks the node: the owner command and its arguments, and whether to print JSON. A usage
/// error, or an amount the bounties would refuse, is said here, before anything reaches the node.
pub fn request(args: &[String]) -> Result<(&'static str, Value, bool), String> {
    let json_out = args.iter().any(|a| a == "--json");
    let words: Vec<&str> = args.iter().map(String::as_str).filter(|a| *a != "--json").collect();
    let id = |w: &str| w.parse::<u64>().map_err(|_| format!("{w} isn't a dibs id (a whole number, as `dibs list` shows)"));
    let (cmd, body) = match words.as_slice() {
        ["post", intent @ .., amount] if !intent.is_empty() => {
            let amount: f64 = amount.replace([',', '_'], "").parse().map_err(|_| format!("{amount} isn't an amount of UNB"))?;
            chain::dibs_units(amount)?;
            ("dibs_post", json!({ "intent": intent.join(" "), "amount": amount }))
        }
        ["report", d, route] => ("dibs_report", json!({ "id": id(d)?, "route": route })),
        ["verify", d, r] => ("dibs_verify", json!({ "id": id(d)?, "report": r.parse::<u64>().map_err(|_| format!("{r} isn't a report id"))? })),
        ["decline", d] => ("dibs_decline", json!({ "id": id(d)?, "report": null })),
        ["decline", d, r] => ("dibs_decline", json!({ "id": id(d)?, "report": r.parse::<u64>().map_err(|_| format!("{r} isn't a report id"))? })),
        ["withdraw", d] => ("dibs_withdraw", json!({ "id": id(d)? })),
        ["list"] => ("dibs_list", json!({ "mine": false })),
        ["list", "--mine"] => ("dibs_list", json!({ "mine": true })),
        ["show", d] => ("dibs_show", json!({ "id": id(d)? })),
        _ => return Err(USAGE.into()),
    };
    Ok((cmd, body, json_out))
}

/// One stake as a few lines a person reads.
pub fn describe(v: &Value) -> String {
    let n = |k: &str| v[k].as_u64().unwrap_or(0);
    let mut out = format!(
        "dibs {} — {} UNB on \"{}\" ({}{})\n  poster {}{}; since epoch {}, now {}\n",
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
        "blocked" => out += &format!("  withdrawal due since epoch {}, blocked until every report is declined\n", n("exit_at")),
        "ready" => out += "  withdrawal ready: `dibs withdraw` takes it back\n",
        _ => {}
    }
    if let Some(e) = v["entry"].as_str() {
        out += &format!("  released to {} (entry {e})\n", v["builder"].as_str().unwrap_or(""));
    }
    for r in v["reports"].as_array().into_iter().flatten() {
        let mark = if r["declined"] == true {
            "declined".to_string()
        } else if r["counted"] == true {
            format!("answer by epoch {}", r["respond_by"].as_u64().unwrap_or(0))
        } else {
            "not counted".to_string()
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
            match cmd {
                "dibs_list" if v.as_array().is_some_and(Vec::is_empty) => println!("No dibs stakes yet."),
                "dibs_list" => v.as_array().into_iter().flatten().for_each(|d| print!("{}", describe(d))),
                "dibs_show" => print!("{}", describe(&v)),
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

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    /// Each command line becomes the owner command it names, with the arguments the registry says it takes.
    #[test]
    fn each_dibs_line_is_its_owner_command() {
        let cases = [
            ("post index facebook 2000", "dibs_post", json!({ "intent": "index facebook", "amount": 2000.0 })),
            ("post index facebook 20,000", "dibs_post", json!({ "intent": "index facebook", "amount": 20000.0 })),
            ("report 3 kept-route", "dibs_report", json!({ "id": 3, "route": "kept-route" })),
            ("verify 3 7", "dibs_verify", json!({ "id": 3, "report": 7 })),
            ("decline 3", "dibs_decline", json!({ "id": 3, "report": null })),
            ("decline 3 7", "dibs_decline", json!({ "id": 3, "report": 7 })),
            ("withdraw 3", "dibs_withdraw", json!({ "id": 3 })),
            ("list", "dibs_list", json!({ "mine": false })),
            ("list --mine", "dibs_list", json!({ "mine": true })),
            ("show 3 --json", "dibs_show", json!({ "id": 3 })),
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
        assert!(request(&words("verify three 7")).unwrap_err().contains("isn't a dibs id"));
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
                "inputs": [], "steps": 1, "browser_assisted": false, "write": false, "provisional": false, "learned_at": 1,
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

    /// What `dibs show` prints says the amount, who answers by when, and the withdrawal.
    #[test]
    fn a_stake_reads_as_its_deadline_and_withdrawal() {
        let v = json!({
            "id": 4, "intent": "index facebook", "intent_id": "0x", "poster": "0xP", "mine": true, "state": "open", "amount": 2000.0,
            "open_on_intent": 2000.0, "since": 3, "epoch": 10, "withdraw": "waiting", "exit_at": 33, "unanswered": 1,
            "silence_deadline": 39, "burnable": false, "entry": null, "route": null, "builder": null,
            "reports": [{ "id": 2, "entry": "0xE", "builder": "0xB", "at": 9, "respond_by": 39, "counted": true, "declined": false }]
        });
        let s = describe(&v);
        for want in ["2000 UNB on \"index facebook\"", "(you)", "silence after epoch 39", "possible from epoch 33", "report 2: entry 0xE by 0xB at epoch 9 — answer by epoch 39"] {
            assert!(s.contains(want), "{want} in {s}");
        }
    }
}
