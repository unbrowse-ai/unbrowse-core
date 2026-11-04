//! `unbrowse-node share|sign-in …`: which routes the node shares, and signing the node in to the owner's account.

use crate::cli::owner_call;
use crate::{autolist, build_config, link, store};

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
pub(crate) fn share_show() -> Result<(), String> {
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
pub(crate) fn share_route_cli(id: &str, on: bool) -> Result<(), String> {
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
                    if st["owner"].is_string() {
                        println!("linked {} to this node", st["owner"].as_str().unwrap_or_default());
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
