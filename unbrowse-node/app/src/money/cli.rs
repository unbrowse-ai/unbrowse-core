//! `unbrowse-node money` and `max-fetch …` from a shell, beside the Money reply they print.

use crate::{money, owner_client, store};

/// `unbrowse-node money`: the balance in dollars, what agents can spend, what starts the node, each agent's daily
/// limit, earnings, and where to add funds (`money`).
pub(crate) fn run() -> i32 {
    match owner_client::call("money", serde_json::json!({})) {
        Ok(v) => {
            let s = |k: &serde_json::Value| k.as_str().unwrap_or("0.00").to_string();
            match v["payments"].as_str() {
                Some("not_open") => println!("Payments aren't open on this network yet."),
                Some("offline") => println!("Payments offline: the node can't reach the network now; it tries again by itself."),
                Some("starting") => println!("Starting: the node is still connecting to the network."),
                _ => {
                    let test = if v["payments"] == "test" { " (test mode)" } else { "" };
                    println!("Balance: ${}{test}", s(&v["balance"]));
                    println!("Available to spend: ${}", s(&v["available_to_spend"]));
                    if s(&v["needed_to_start"]) != "0.00" {
                        println!("Add ${} to start.", s(&v["needed_to_start"]));
                    }
                }
            }
            for a in v["agents"].as_array().into_iter().flatten() {
                println!("  {}: ${} of a ${} daily limit spent today", a["name"].as_str().unwrap_or_default(), s(&a["spent_today"]), s(&a["daily_limit"]));
            }
            let e = &v["earnings"];
            println!("Earnings: ${} ready to take (`unbrowse-node coin` lists your route coins and what their stake earned)", s(&e["available"]));
            if let Some(url) = v["add_funds_url"].as_str() {
                println!("Add funds: {url}");
            }
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `unbrowse-node max-fetch [usdc]`: the most the node pays to fetch one route another contributor lists, or setting
/// it. Agents spend up to it on their own, with nothing to approve; an entry over it is passed over. The running node
/// reads it at every call, so a change holds at once.
pub(crate) fn max_fetch(args: &[String]) -> i32 {
    let _held = store::settings_held();
    let mut s = store::load_settings();
    let said = match args {
        [] => {
            let max = s.max_fetch();
            if max == 0.0 {
                println!("$0: the node pays for no fetch, and uses only free routes and its own");
            } else {
                println!("${}: the most the node pays to fetch one route; a route that costs more is passed over", money::usdc(max));
            }
            return 0;
        }
        [usdc] => match usdc.trim().parse::<f64>().map_err(|_| String::new()).and_then(store::check_max_fetch) {
            Ok(max) => {
                s.max_fetch_usdc = max;
                if max == 0.0 {
                    "$0: from now the node pays for no fetch, and uses only free routes and its own".to_string()
                } else {
                    format!("${}: from now the node pays at most this to fetch one route", money::usdc(max))
                }
            }
            Err(_) => {
                eprintln!("the most the node pays to fetch one route is a sum of dollars, zero or more (e.g. 0.05)");
                return 2;
            }
        },
        _ => {
            eprintln!("usage: unbrowse-node max-fetch [dollars]");
            return 2;
        }
    };
    match store::save_settings(&s) {
        Ok(()) => {
            println!("{said}");
            0
        }
        Err(e) => {
            eprintln!("saving the setting: {e}");
            1
        }
    }
}
