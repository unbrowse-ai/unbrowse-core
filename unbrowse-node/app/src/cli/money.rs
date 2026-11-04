//! `unbrowse-node money|earnings|nodes|chain …`: the money, the earnings, the owner's other nodes and the chain.

use crate::cli::owner_call;
use crate::node::{open_identity, root_store};
use crate::{chain, money, store};

/// `unbrowse-node earnings`: what the wallet earned, by where it came from (`earnings::read`), each with what is vesting,
/// withdrawable, withdrawn, withheld into the bond, still to collect and held.
/// `unbrowse-node money`: the balance in dollars, what agents can spend, what starts the node, each agent's daily
/// limit, earnings, and where to add funds (`money`).
pub(crate) fn money_cli() -> i32 {
    match owner_call("money", serde_json::json!({})) {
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
            println!("Earnings: ${} available, ${} on hold; security hold {} UNB points", s(&e["available"]), s(&e["on_hold"]), s(&e["security_hold"]));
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

pub(crate) fn earnings_cli() -> i32 {
    match owner_call("earnings", serde_json::json!({})) {
        Ok(v) => {
            let row = |name: &str, l: &serde_json::Value| {
                let n = |k: &str| l[k].as_f64().unwrap_or(0.0);
                println!(
                    "{name:<16} earned {:>10.6}  vesting {:>10.6}  withdrawable {:>10.6}  withdrawn {:>10.6}  to bond {:>10.6}  to collect {:>10.6}  held {:>10.6}",
                    n("earned"), n("vesting"), n("withdrawable"), n("withdrawn"), n("to_bond"), n("uncollected"), n("held")
                );
            };
            row("from your routes", &v["routes"]);
            row("from serving", &v["serving"]);
            row("from verifying", &v["verifying"]);
            row("from delegating", &v["delegating"]);
            println!("in all: ${} on hold, ${} available to cash out to your account (the Money screen's Cash out)", money::usdc(v["vesting"].as_f64().unwrap_or(0.0)), money::usdc(v["withdrawable"].as_f64().unwrap_or(0.0)));
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `unbrowse-node nodes [grant]`: one wallet owning several nodes (spec §76.1 item 1.7).
/// - `nodes`: the owner's wallet, its deposit, and every key it granted, this node's marked;
/// - `nodes grant`: the calls the owner's wallet sends so this node's agents pay from its deposit, each as a `cast send`
///   line for a wallet of one's own. The node can't send them: a grant is the wallet's own.
pub(crate) fn nodes_cli(args: &[String]) -> i32 {
    let done = (|| -> Result<(), String> {
        match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
            [] => {
                let n = owner_call("owner_nodes", serde_json::json!({}))?;
                println!("your wallet {}: {} USDC in its deposit", n["wallet"].as_str().unwrap_or_default(), n["deposit_usdc"]);
                if let Some(by) = n["renew_by"].as_u64() {
                    println!("its grant to this node's agents runs out at {by} (unix time): `unbrowse-node nodes renew` renews it in one step");
                }
                let keys = n["keys"].as_array().cloned().unwrap_or_default();
                if keys.is_empty() {
                    println!("it has granted no node's key yet: `unbrowse-node nodes grant` says what to send");
                }
                for k in keys {
                    let whose = if k["this_node"] == true { format!("this node, {}", k["name"].as_str().unwrap_or_default()) } else { "another node".into() };
                    let state = if k["revoked"] == true { "revoked".to_string() } else { format!("{} of {} USDC this epoch", k["spent_usdc"], k["cap_usdc"]) };
                    println!("  {} ({whose}): {state}", k["agent"].as_str().unwrap_or_default());
                }
            }
            ["grant"] => {
                let g = owner_call("wallet_grant", serde_json::json!({}))?;
                let calls = g["calls"].as_array().cloned().unwrap_or_default();
                if calls.is_empty() {
                    println!("your wallet {} grants every key on this node; they pay from its deposit ({} USDC)", g["wallet"].as_str().unwrap_or_default(), g["deposit_usdc"]);
                    return Ok(());
                }
                println!("send these from your wallet {} (the node can't: a grant is the wallet's own):", g["wallet"].as_str().unwrap_or_default());
                for c in calls {
                    println!("\n# {}\ncast send {} {} --rpc-url {}", c["what"].as_str().unwrap_or_default(), c["to"].as_str().unwrap_or_default(), c["data"].as_str().unwrap_or_default(), chain::url());
                }
                println!("\nthen fund the wallet's deposit (Settlement's deposit, from the wallet). The node takes the grants at its next pass, within the hour, or at once when you run `unbrowse-node nodes`; a key already paying this epoch moves at the next.");
            }
            ["renew"] => {
                let r = owner_call("wallet_renew", serde_json::json!({}))?;
                match r["url"].as_str() {
                    None => println!("your wallet's grants to this node's keys are current: nothing to renew"),
                    Some(url) => {
                        println!("renew in one step at {url}{}", if r["opened"] == true { " (opened in your browser)" } else { "" });
                        println!("or, from a wallet of your own:");
                        for c in r["calls"].as_array().cloned().unwrap_or_default() {
                            println!("cast send {} {} --rpc-url {}", c["to"].as_str().unwrap_or_default(), c["data"].as_str().unwrap_or_default(), chain::url());
                        }
                    }
                }
            }
            _ => return Err("usage: unbrowse-node nodes [grant | renew]".into()),
        }
        Ok(())
    })();
    match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `unbrowse-node chain …`: which chain the node runs on, from a shell.
///
///   unbrowse-node chain                 the chain, its RPC, and whether its Settlement is deployed
///   unbrowse-node chain <name>          devnet (the node's own Anvil), arc-testnet or arc-mainnet, from the next start
///   unbrowse-node chain deploy          deploys UNB, Settlement and the account delegate to the live chain, signed by
///                                       the owner's key, and writes ~/.unbrowse/networks/<name>.json
///   unbrowse-node chain deploy --pool <usdc> <unb>
///                                       the same, seeding the stand-in pool with that much of each from the owner's
///                                       own (minted where the owner deployed the token): needed beside a network's
///                                       own USDC, whose seed is never assumed
pub(crate) fn chain_cli(args: &[String]) -> i32 {
    let done = match args.first().map(String::as_str) {
        None => chain_show(),
        Some("deploy") if args.len() == 1 => chain_deploy(None),
        Some("deploy") if args.len() == 4 && args[1] == "--pool" => match (args[2].parse::<f64>(), args[3].parse::<f64>()) {
            (Ok(usdc), Ok(unb)) if usdc > 0.0 && unb > 0.0 => chain_deploy(Some(chain::PoolSeed { usdc, unb })),
            _ => Err("--pool takes the USDC and the UNB to seed the pool with, each a number above zero".into()),
        },
        Some(name) if args.len() == 1 && chain::names().contains(&name) => {
            let mut s = store::load_settings();
            s.chain = name.into();
            store::save_settings(&s).map(|_| {
                println!("{name}: the node runs on it from its next start (`unbrowse restart` now)");
                if let Some(env) = std::env::var("UNBROWSE_CHAIN").ok().filter(|e| !e.trim().is_empty() && e != name) {
                    println!("UNBROWSE_CHAIN={env} is set in this shell, and a node started from it runs on {env} instead");
                }
            })
        }
        _ => {
            eprintln!("usage: unbrowse-node chain [{} | deploy [--pool <usdc> <unb>]]", chain::names().join(" | "));
            return 2;
        }
    };
    match done {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// What `chain` says with no argument. It reads the setting and the network's file, never the chain.
pub(crate) fn chain_show() -> Result<(), String> {
    let why = match std::env::var("UNBROWSE_CHAIN").ok().filter(|e| !e.trim().is_empty()) {
        Some(_) => "UNBROWSE_CHAIN",
        None => "the setting",
    };
    match chain::chosen()? {
        chain::Mode::Devnet => println!("devnet ({why}): the node's own Anvil on 127.0.0.1, with test UNB from its faucet"),
        chain::Mode::Live(l) => {
            println!("{} ({why}), chain {}, RPC {}", l.net.name, l.net.chain_id, l.rpc);
            let home = chain::home_network_file(l.net);
            let from = if home.exists() { home.display().to_string() } else { format!("the built-in networks/{}.json", l.net.name) };
            match chain::network_file(l.net)?.deployment {
                Some(d) => println!(
                    "Settlement {:#x}, USDC {:#x}, UNB {:#x}, pool {:#x}, from block {} ({from})",
                    d.settlement, d.usdc, d.unb, d.pool, d.block
                ),
                None => println!("Settlement isn't deployed on {} yet ({from}); the owner deploys it with `unbrowse-node chain deploy`", l.net.name),
            }
        }
    }
    Ok(())
}

/// `chain deploy`: the shared contracts on the live chain, signed by the owner's key, then what to copy into the
/// repository so every node on the network uses them. `seed` is what a stand-in pool is seeded with.
pub(crate) fn chain_deploy(seed: Option<chain::PoolSeed>) -> Result<(), String> {
    let chain::Mode::Live(l) = chain::chosen()? else {
        return Err("`chain deploy` is for a live chain (`unbrowse-node chain arc-testnet` first); the devnet deploys its own contracts when it starts".into());
    };
    let keys = root_store()?;
    let owner = open_identity(keys.as_ref())?.address;
    println!("deploying Settlement, and the tokens and pool the network's file doesn't name, on {} ({}) as {owner}: its gas is paid from that address", l.net.name, l.rpc);
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let (path, file) = rt.block_on(chain::deploy_shared(&l, keys.as_ref(), seed))?;
    let d = file.deployment.as_ref().ok_or("the deployment wasn't recorded")?;
    println!(
        "deployed on {}: Settlement {:#x}, USDC {:#x} ({} decimals), UNB {:#x}, pool {:#x}, in block {}",
        l.net.name, d.settlement, d.usdc, d.usdc_decimals, d.unb, d.pool, d.block
    );
    println!("wrote {}: this node uses it from its next start", path.display());
    println!("for every node on {}, put this in unbrowse-node/app/networks/{}.json:", l.net.name, l.net.name);
    println!("{}", serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?);
    Ok(())
}
