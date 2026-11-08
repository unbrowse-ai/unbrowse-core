//! Bounties from the owner's side (spec §80): the owner commands `bounty_*` and `unbrowse-node bounty …`, which sends
//! them to the running node. The writes are signed by the node's own key (`chain::bounty`); nothing here writes calldata
//! by hand. A pledge is released by its pledger's own paid use of a route for its site, so there is nothing to report,
//! verify, decline or answer, and nothing for the node to do by itself.
//!
//!   unbrowse-node bounty pledge <site> <amount>  pledge any amount of UNB on a site
//!   unbrowse-node bounty withdraw <site>         take your pledge back, while no route for the site is listed
//!   unbrowse-node bounty list [--mine] [--json]  every pledge, newest first
//!   unbrowse-node bounty show <site> [--json]    one site: its pledges and how many routes for it are listed

use std::sync::Arc;

use serde_json::{json, Value};

use crate::{chain, Node};

pub async fn pledge(node: &Arc<Node>, site: String, amount: f64) -> Result<chain::BountyDone, String> {
    chain::pledge_units(amount)?;
    let r = chain::bounty_pledge(&node.chain, node.key()?, &site, amount).await;
    node.events.emit("activity", ());
    r
}

pub async fn withdraw(node: &Arc<Node>, site: String) -> Result<chain::BountyDone, String> {
    let r = chain::bounty_withdraw(&node.chain, node.key()?, &site).await;
    node.events.emit("activity", ());
    r
}

pub async fn list(node: &Arc<Node>, mine: bool) -> Result<Vec<chain::PledgeView>, String> {
    chain::bounty_list(&node.chain, node.key()?, mine).await
}

pub async fn show(node: &Arc<Node>, site: String) -> Result<chain::SiteBounty, String> {
    chain::bounty_show(&node.chain, node.key()?, &site).await
}

const USAGE: &str = "usage: unbrowse-node bounty pledge <site> <amount> | bounty withdraw <site> | bounty list [--mine] [--json] | bounty show <site> [--json]";

/// What a `bounty` command line asks the node: the owner command and its arguments, and whether to print JSON. A usage
/// error, or an amount the bounties would refuse, is said here, before anything reaches the node.
pub fn request(args: &[String]) -> Result<(&'static str, Value, bool), String> {
    let json_out = args.iter().any(|a| a == "--json");
    let words: Vec<&str> = args.iter().map(String::as_str).filter(|a| *a != "--json").collect();
    let (cmd, body) = match words.as_slice() {
        ["pledge", site, amount] => {
            let amount: f64 = amount.replace([',', '_'], "").parse().map_err(|_| format!("{amount} isn't an amount of UNB"))?;
            chain::pledge_units(amount)?;
            ("bounty_pledge", json!({ "site": site, "amount": amount }))
        }
        ["withdraw", site] => ("bounty_withdraw", json!({ "site": site })),
        ["list"] => ("bounty_list", json!({ "mine": false })),
        ["list", "--mine"] => ("bounty_list", json!({ "mine": true })),
        ["show", site] => ("bounty_show", json!({ "site": site })),
        _ => return Err(USAGE.into()),
    };
    Ok((cmd, body, json_out))
}

/// One pledge as a line a person reads.
pub fn describe(v: &Value) -> String {
    format!(
        "{} UNB on {} — pledger {}{}, released by {}'s use{}\n",
        v["open"].as_f64().unwrap_or(0.0),
        match v["site"].as_str().unwrap_or("") {
            "" => v["site_id"].as_str().unwrap_or(""),
            s => s,
        },
        v["pledger"].as_str().unwrap_or(""),
        if v["mine"] == true { " (you)" } else { "" },
        v["payer"].as_str().unwrap_or(""),
        if v["withdrawable"] == true { "; withdrawable: no route for the site is listed" } else { "" },
    )
}

/// One site's bounty as a few lines a person reads.
pub fn describe_site(v: &Value) -> String {
    let mut out = format!(
        "{}: {} UNB pledged, {} listed route(s) for it\n",
        v["site"].as_str().unwrap_or(""),
        v["open"].as_f64().unwrap_or(0.0),
        v["live_entries"].as_u64().unwrap_or(0)
    );
    for p in v["pledges"].as_array().into_iter().flatten() {
        out += &format!("  {}", describe(p));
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
                "bounty_list" if v.as_array().is_some_and(Vec::is_empty) => println!("No bounties yet."),
                "bounty_list" => v.as_array().into_iter().flatten().for_each(|d| print!("{}", describe(d))),
                "bounty_show" => print!("{}", describe_site(&v)),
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
    fn each_bounty_line_is_its_owner_command() {
        let cases = [
            ("pledge facebook.com 2000", "bounty_pledge", json!({ "site": "facebook.com", "amount": 2000.0 })),
            ("pledge facebook.com 20,000", "bounty_pledge", json!({ "site": "facebook.com", "amount": 20000.0 })),
            ("pledge facebook.com 0.5", "bounty_pledge", json!({ "site": "facebook.com", "amount": 0.5 })),
            ("withdraw facebook.com", "bounty_withdraw", json!({ "site": "facebook.com" })),
            ("list", "bounty_list", json!({ "mine": false })),
            ("list --mine", "bounty_list", json!({ "mine": true })),
            ("show facebook.com --json", "bounty_show", json!({ "site": "facebook.com" })),
        ];
        for (line, cmd, body) in cases {
            let (c, b, _) = request(&words(line)).unwrap_or_else(|e| panic!("{line}: {e}"));
            assert_eq!((c, &b), (cmd, &body), "{line}");
            let entry = crate::commands::OWNER_COMMANDS.iter().find(|o| o.name == c).unwrap_or_else(|| panic!("no owner command {c}"));
            crate::apischema::check(&(entry.input)(), &b, &crate::apischema::types()).unwrap_or_else(|e| panic!("{line}: {e}"));
        }
        assert!(request(&words("show facebook.com --json")).unwrap().2);
    }

    /// An amount the bounties would refuse is refused on the command line, saying why, and reaches no node; the
    /// commands of the report, the auto step and the named call are gone.
    #[test]
    fn a_pledge_of_nothing_never_reaches_the_node() {
        for line in ["pledge facebook.com 0", "pledge facebook.com -5"] {
            let e = request(&words(line)).unwrap_err();
            assert!(e.contains("above nothing"), "{line}: {e}");
        }
        assert!(request(&words("pledge 2000")).unwrap_err().starts_with("usage:"));
        for gone in ["post facebook.com 1000", "report kept-route", "auto on", "auto", "verify 3 7", "decline 3", "burn 3"] {
            assert!(request(&words(gone)).unwrap_err().starts_with("usage:"), "{gone}");
        }
    }

    /// What `bounty show` prints says each pledge and whether it can be withdrawn, and the site's listed routes.
    #[test]
    fn a_site_reads_as_its_pledges() {
        let pledge = json!({
            "site": "facebook.com", "site_id": "0x", "payer": "0xP", "pledger": "0xP", "mine": true, "open": 2000.0, "withdrawable": true
        });
        let v = json!({ "site": "facebook.com", "site_id": "0x", "open": 2000.0, "live_entries": 0, "pledges": [pledge] });
        let s = describe_site(&v);
        for want in ["facebook.com: 2000 UNB pledged, 0 listed route(s)", "2000 UNB on facebook.com", "(you)", "withdrawable"] {
            assert!(s.contains(want), "{want} in {s}");
        }
    }
}
