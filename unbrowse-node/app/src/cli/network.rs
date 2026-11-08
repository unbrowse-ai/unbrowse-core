//! The shell's commands over the network: joining it, earning from use, sharing routes, signing in, and the chain.

use crate::cli::{listening_here, owner_call};
use crate::commands::local::NEEDS_BUDGET;
use crate::commands::local::earn_from_use;
use crate::rootkey::{open_identity, root_store};
use crate::{autolist, autostake, build_config, chain, link, money, store, terms};

/// `unbrowse-node network [on|off|light|full]`: whether the node joins the peer network, or turning that on or off, or
/// light mode on (`light`) or off (`full`). Turning it off, and either mode, take effect when the node next starts;
/// turning it on, as soon as the running node sees it.
pub(crate) fn network_cli(args: &[String]) -> i32 {
    let _held = store::settings_held();
    let mut s = store::load_settings();
    let said = match args.first().map(String::as_str) {
        None => {
            let how = match terms::standing(&s) {
                terms::Standing::KeptOff => "off: the node stays off the peer network".into(),
                terms::Standing::TermsDue => format!("waiting: {}", terms::due()),
                terms::Standing::Joins if s.light => "on, light: the node asks the peer network, answers no lookups and seeds no body it fetched".into(),
                terms::Standing::Joins => "on: the node joins the peer network and seeds the route bodies it fetched".to_string(),
            };
            println!("{how}");
            return 0;
        }
        Some("on") => {
            s.peer_network = true;
            if terms::standing(&s) == terms::Standing::TermsDue {
                "on, once the terms are acknowledged (`unbrowse-node terms show`, then `unbrowse-node terms accept`)"
            } else {
                "on: the node joins the peer network"
            }
        }
        Some("off") => {
            s.peer_network = false;
            "off: the node leaves the peer network once no call is under way"
        }
        // Light mode: the node still finds and fetches other nodes' routes, and serves its own listed routes' bodies.
        Some("light") => {
            s.light = true;
            "light: once no call is under way the node restarts, then only asks the peer network and seeds no body it fetched"
        }
        Some("full") => {
            s.light = false;
            "full: once no call is under way the node restarts, then answers lookups and seeds the route bodies it fetched"
        }
        _ => {
            eprintln!("usage: unbrowse-node network [on|off|light|full]");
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

/// `unbrowse-node auto-stake [on <unb> | off | <unb>]`: Earn from routes I use (spec §74): the most UNB the
/// node stakes on the routes its agents pay for, or pick, or setting it. `on` alone is refused: it needs a budget. Turning
/// it on says the risk first.
pub(crate) fn auto_stake_cli(args: &[String]) -> i32 {
    let s = store::load_settings();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let turn = |b: Option<&str>| -> Result<f64, String> {
        let b = match b {
            None => None,
            Some(t) => Some(t.trim().parse::<f64>().map_err(|_| NEEDS_BUDGET.to_string())?),
        };
        earn_from_use(true, b).map(|e| e.budget_unb)
    };
    let said = match a.as_slice() {
        [] => {
            let b = s.auto_stake();
            if b == 0.0 {
                println!("off: the node stakes on no route by its agents' use (unbrowse-node auto-stake on <unb> turns it on with that budget)");
            } else {
                println!("{b} UNB: the most the node stakes on routes its agents use or pick; checks for picked routes spend at most {} USDC an epoch", s.check_budget());
            }
            return 0;
        }
        ["off"] | ["0"] => earn_from_use(false, None).map(|_| 0.0),
        ["on"] => turn(None),
        ["on", unb] | [unb] => turn(Some(unb)),
        _ => {
            eprintln!("usage: unbrowse-node auto-stake [on <unb> | off]");
            return 2;
        }
    };
    match said {
        Ok(0.0) => {
            println!("off: stake by use comes off at the next epoch close, and cools");
            0
        }
        Ok(b) => {
            if s.auto_stake() == 0.0 {
                println!("{}", autostake::RISK);
            }
            println!("{b} UNB: from the next epoch close the node stakes it on the routes its agents use");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            2
        }
    }
}

/// `unbrowse-node max-fetch [usdc]`: the most the node pays to fetch one route another contributor lists, or setting
/// it. Agents spend up to it on their own, with nothing to approve; an entry over it is passed over. The running node
/// reads it at every call, so a change holds at once.
pub(crate) fn max_fetch_cli(args: &[String]) -> i32 {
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

/// `unbrowse-node share …`: which routes the node lists on the network by itself, from a shell.
///
///   unbrowse-node share [status]            the mode, today's listings against the cap, and where each route stands
///   unbrowse-node share used|all|off        list the routes agents keep using (the default), every route, or none
///   unbrowse-node share route <id> on|off   share one route, or keep it off the network (what is listed stays listed)
///   unbrowse-node share per-day <n>         the most routes the node lists by itself in a day
///   unbrowse-node share delist              delist every route this node lists, and keep each off until shared again
///
/// The running node reads the mode on every pass, so a change holds at once. Turning sharing off delists nothing.
pub(crate) fn share_cli(args: &[String]) -> i32 {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match a.as_slice() {
        [] | ["status"] => share_show(),
        [mode] if build_config::share_mode(Some(mode)).is_some() => {
            let mode = build_config::share_mode(Some(mode)).expect("checked");
            let _held = store::settings_held();
            let mut s = store::load_settings();
            s.share_routes = mode;
            // Choosing a mode is the notice's point made: it needn't be shown again.
            s.share_notice_seen = true;
            store::save_settings(&s).map(|_| match mode {
                store::ShareMode::Used => println!(
                    "used: the node lists a route once your agents keep using it (passed on {} days or {} times), the most used first, at most {} a day",
                    autolist::DAYS_EARNED, autolist::RUNS_EARNED, s.list_per_day()
                ),
                store::ShareMode::All => println!("all: the node lists every route it learns once it has run successfully, at most {} a day", s.list_per_day()),
                store::ShareMode::Off => println!("off: the node lists nothing by itself; what is listed stays listed (`unbrowse-node share delist` delists it all)"),
            })
        }
        ["route", id, on @ ("on" | "off")] => share_route_cli(id, *on == "on"),
        ["per-day", n] => match n.trim().parse::<u32>() {
            Ok(n) => {
                let _held = store::settings_held();
                let mut s = store::load_settings();
                s.list_per_day = Some(n);
                store::save_settings(&s).map(|_| println!("from now the node lists at most {n} route{} a day by itself", if n == 1 { "" } else { "s" }))
            }
            Err(_) => Err("the most routes listed a day is a whole number, zero or more".into()),
        },
        ["delist"] => owner_call("delist_all", serde_json::json!({})).map(|v| {
            let n = v.as_array().map(Vec::len).unwrap_or(0);
            println!("delisted {n} route{}; each stays off the network until you share it again", if n == 1 { "" } else { "s" });
        }),
        _ => {
            eprintln!("usage: unbrowse-node share [status | used | all | off | route <id> on|off | per-day <n> | delist]");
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

/// What `share` says with no argument: the running node's view, with what stops it listing now, or the files' when
/// it isn't running.
fn share_show() -> Result<(), String> {
    let v = owner_call("share_status", serde_json::json!({})).or_else(|_| serde_json::to_value(autolist::view()).map_err(|e| e.to_string()))?;
    let mode = v["mode"].as_str().unwrap_or("used");
    let how = match mode {
        "used" => format!("the routes your agents keep using (passed on {} days or {} times), the most used first", autolist::DAYS_EARNED, autolist::RUNS_EARNED),
        "all" => "every route the node learns, once it has run successfully".into(),
        _ => "nothing by itself".into(),
    };
    println!("{mode}: the node lists {how}; {} of {} listings today", v["listed_today"], v["per_day"]);
    if let Some(b) = v["blocked"].as_object() {
        println!("waiting: {}", b.get("message").or(b.get("error")).and_then(|m| m.as_str()).unwrap_or_else(|| b.get("kind").and_then(|k| k.as_str()).unwrap_or("")));
    }
    for r in v["routes"].as_array().into_iter().flatten() {
        let why = match r["why"].as_str().unwrap_or_default() {
            "listed" => "shared".to_string(),
            "below_threshold" => format!("not yet: used on {} of {} days, {} of {} runs", r["days"], r["days_needed"], r["runs"], r["runs_needed"]),
            "cap_reached" => format!("waiting: today's {} listings are made", r["per_day"]),
            "blocked" => "waiting: the node can't list now".into(),
            "queued" => "next to be listed".into(),
            "opted_out" => "kept off by you".into(),
            "off" => "not shared: sharing is off".into(),
            "not_run_yet" => "not yet: it hasn't run successfully".into(),
            "excluded" => format!("not shared: {} is excluded", r["host"].as_str().unwrap_or_default()),
            "not_shareable" => format!("can't be shared: {}", r["reason"].as_str().unwrap_or_default()),
            "failed" => format!("listing failed, tried again later: {}", r["error"].as_str().unwrap_or_default()),
            other => other.to_string(),
        };
        println!("  {}  {} ({})  {why}", r["id"].as_str().unwrap_or_default(), r["what"].as_str().unwrap_or_default(), r["site"].as_str().unwrap_or_default());
    }
    Ok(())
}

/// One route's sharing: the route's record, which the running node changes, or a stopped node keeps until it starts.
/// Turning a route off delists nothing (R2.14a): a listing already made stays listed until the owner delists it (R2.16).
fn share_route_cli(id: &str, on: bool) -> Result<(), String> {
    let route = store::load_route(id).ok_or_else(|| format!("no route {id}"))?;
    let live = route.listing.as_ref().is_some_and(|l| l.live);
    if owner_call("share_route", serde_json::json!({ "id": id, "on": on })).is_err() {
        store::update_route(id, |r| r.share = Some(on))?;
    }
    println!(
        "{id}: {}",
        match (on, live) {
            (true, _) => "shared: the node lists it by itself, even before it has earned it",
            (false, true) => "kept off the network from now on; it stays listed until you delist it (`unbrowse-node share delist`)",
            (false, false) => "kept off the network",
        }
    );
    Ok(())
}

/// `sign-in`: links another wallet to this node, on the website with Privy, or with a wallet of their own. Never needed
/// to join: the node is on the network with its own wallet (spec §86). A linked wallet receives withdrawals, and its
/// deposit can pay for several nodes.
/// - `sign-in` opens the website's sign-in and waits for it;
/// - `sign-in --wallet <address>` prints the message that wallet signs, and its nonce;
/// - `sign-in --wallet <address> --nonce <nonce> --signature <0x…>` links it with what it signed.
///
/// Then it says what linking does and shows which routes the node will share, which the first listing waits for.
pub(crate) fn sign_in_cli(args: &[String]) -> i32 {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = (|| -> Result<(), String> {
        match a.as_slice() {
            [] => {
                let started = owner_call("link_start", serde_json::json!({}))?;
                println!("sign in with email or Google at {}", started["url"].as_str().unwrap_or_default());
                if started["opened"] == true {
                    println!("(opened in your browser)");
                }
                println!("waiting for you to sign in…");
                let mut linked = false;
                for _ in 0..(15 * 60 / 2) {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    let st = owner_call("link_status", serde_json::json!({}))?;
                    if let Some(e) = st["error"].as_str() {
                        return Err(e.to_string());
                    }
                    if let Some(owner) = finished_link(&st) {
                        println!("linked {owner} to this node");
                        linked = true;
                        break;
                    }
                }
                if !linked {
                    return Err("the sign-in wasn't finished in 15 minutes; run `unbrowse-node sign-in` again".into());
                }
            }
            ["--wallet", owner] => {
                let m = owner_call("link_message", serde_json::json!({ "owner": owner }))?;
                println!("sign this message with {} (as a plain message, personal_sign):\n\n{}\n", m["owner"].as_str().unwrap_or(owner), m["message"].as_str().unwrap_or_default());
                println!("then: unbrowse-node sign-in --wallet {} --nonce {} --signature <0x…>", m["owner"].as_str().unwrap_or(owner), m["nonce"].as_str().unwrap_or_default());
                return Ok(());
            }
            ["--wallet", owner, "--nonce", nonce, "--signature", sig] => {
                let st = owner_call("link_wallet", serde_json::json!({ "owner": owner, "nonce": nonce, "signature": sig }))?;
                println!("linked {} to this node", st["owner"].as_str().unwrap_or(owner));
            }
            _ => return Err("usage: unbrowse-node sign-in [--wallet <address> [--nonce <nonce> --signature <0x…>]]".into()),
        }
        println!("{}", link::signed_in_note(store::load_settings().share_routes));
        println!();
        share_show()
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
///   unbrowse-node chain deploy --domain-deposit <usdc> --witness-fee <usdc> --minority-loss <share>
///                                       deploys UNB, Settlement and the route positions to the live chain, signed by
///                                       the owner's key, and writes ~/.unbrowse/networks/<name>.json. The three values
///                                       are the ones the papers leave OPEN (owner), fixed for the deployment's life:
///                                       `domain.deposit`, `domain.witness_fee`, `domain.minority_loss`. Each is
///                                       required; none has a default.
///   unbrowse-node chain deploy … --pool <usdc> <unb>
///                                       the same, seeding the stand-in pool with that much of each from the owner's
///                                       own (minted where the owner deployed the token): needed beside a network's
///                                       own USDC, whose seed is never assumed
pub(crate) fn chain_cli(args: &[String]) -> i32 {
    let done = match args.first().map(String::as_str) {
        None => chain_show(),
        Some("deploy") => deploy_args(&args[1..]).and_then(|(seed, open)| chain_deploy(seed, &open)),
        Some(name) if args.len() == 1 && chain::names().contains(&name) => {
            let _held = store::settings_held();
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
            eprintln!(
                "usage: unbrowse-node chain [{} | deploy --domain-deposit <usdc> --witness-fee <usdc> --minority-loss <share> [--pool <usdc> <unb>]]",
                chain::names().join(" | ")
            );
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
fn chain_show() -> Result<(), String> {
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

/// `chain deploy`'s flags: the pool's seed, if any, and the three open values, each required (`chain::OpenValues`).
fn deploy_args(args: &[String]) -> Result<(Option<chain::PoolSeed>, chain::OpenValues), String> {
    let num = |flag: &str, v: Option<&String>| -> Result<f64, String> {
        v.and_then(|v| v.parse::<f64>().ok()).filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("{flag} takes a number above zero"))
    };
    let (mut seed, mut deposit, mut fee, mut loss) = (None, None, None, None);
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        match flag {
            "--pool" => {
                let (usdc, unb) = (num(flag, args.get(i + 1))?, num(flag, args.get(i + 2))?);
                seed = Some(chain::PoolSeed { usdc, unb });
                i += 3;
                continue;
            }
            "--domain-deposit" => deposit = Some(num(flag, args.get(i + 1))?),
            "--witness-fee" => fee = Some(num(flag, args.get(i + 1))?),
            "--minority-loss" => loss = Some(num(flag, args.get(i + 1))?),
            other => return Err(format!("`chain deploy` doesn't take {other}")),
        }
        i += 2;
    }
    let need = |v: Option<f64>, flag: &str, what: &str| v.ok_or_else(|| format!("`chain deploy` needs {flag}: {what}, which the papers leave OPEN (owner) and has no default"));
    let open = chain::OpenValues {
        domain_deposit: need(deposit, "--domain-deposit", "domain.deposit, an HTTP domain request's deposit, in USDC")?,
        witness_fee: need(fee, "--witness-fee", "domain.witness_fee, each revealing witness's fee, in USDC")?,
        minority_loss: need(loss, "--minority-loss", "domain.minority_loss, the share of an answer deposit a witness off the settled answer loses")?,
    };
    open.units(6)?;
    Ok((seed, open))
}

/// `chain deploy`: the shared contracts on the live chain, signed by the owner's key, then what to copy into the
/// repository so every node on the network uses them. `seed` is what a stand-in pool is seeded with; `open` the values
/// the papers leave to the owner.
fn chain_deploy(seed: Option<chain::PoolSeed>, open: &chain::OpenValues) -> Result<(), String> {
    let chain::Mode::Live(l) = chain::chosen()? else {
        return Err("`chain deploy` is for a live chain (`unbrowse-node chain arc-testnet` first); the devnet deploys its own contracts when it starts".into());
    };
    // The node writes with the key this deploy signs with (claims, stakes, its heartbeat). One of its writes landing
    // between the contracts that name Settlement and Settlement itself takes the nonce Settlement was to go at.
    if listening_here(store::api_port()) {
        return Err("the node is running here, and it writes with the key a deploy signs with: stop it first (quit the app, or stop its service), deploy, then start it again".into());
    }
    let keys = root_store()?;
    let owner = open_identity(keys.as_ref())?.address;
    println!("deploying Settlement, and the tokens and pool the network's file doesn't name, on {} ({}) as {owner}: its gas is paid from that address", l.net.name, l.rpc);
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    let (path, file) = rt.block_on(chain::deploy_shared(&l, keys.as_ref(), seed, open))?;
    let d = file.deployment.as_ref().ok_or("the deployment wasn't recorded")?;
    println!(
        "deployed on {}: Settlement {:#x}, USDC {:#x} ({} decimals), UNB {:#x}, pool {:#x}, bounties {}, in block {}",
        l.net.name,
        d.settlement,
        d.usdc,
        d.usdc_decimals,
        d.unb,
        d.pool,
        d.bounties.map(|b| format!("{b:#x}")).unwrap_or_else(|| "none".into()),
        d.block
    );
    println!("wrote {}: this node uses it from its next start", path.display());
    println!("for every node on {}, put this in unbrowse-node/app/networks/{}.json:", l.net.name, l.net.name);
    println!("{}", serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?);
    Ok(())
}

/// The wallet a sign-in under way has linked, once it has: until it ends, `owner` is the link from before.
fn finished_link(status: &serde_json::Value) -> Option<&str> {
    (status["waiting"] != true).then(|| status["owner"].as_str()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sign-in started on a node already linked: the old wallet is in `owner` the whole time the new page is open, and
    /// reading it as success said "linked" for a wallet the owner was replacing.
    #[test]
    fn a_link_from_before_is_not_the_sign_in_under_way() {
        let status = |owner: Option<&str>, waiting: bool| serde_json::json!({ "owner": owner, "waiting": waiting, "error": null });
        assert_eq!(finished_link(&status(Some("0xold"), true)), None);
        assert_eq!(finished_link(&status(Some("0xnew"), false)), Some("0xnew"));
        assert_eq!(finished_link(&status(None, true)), None);
        assert_eq!(finished_link(&status(None, false)), None);
    }
}
