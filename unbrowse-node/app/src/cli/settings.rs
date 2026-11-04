//! `unbrowse-node terms|update|restart|network|auto-stake|max-fetch|browser …`: the owner's standing choices and the
//! node's own upkeep.

use crate::cli::{owner_call, owner_call_within};
use crate::node::{network_on, terms_accepted, TERMS_VERSION};
use crate::owner::{earn_from_use, NEEDS_BUDGET};
use crate::{autostake, browsers, money, store, update};

/// `unbrowse-node terms [accept]`: where the terms are and whether they're acknowledged, or acknowledging them from a
/// shell.
pub(crate) fn terms_cli(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        None => {
            println!("terms {TERMS_VERSION}: TERMS.md and PRIVACY.md in the repository");
            println!("{}", if terms_accepted() { "acknowledged" } else { "not acknowledged yet: `unbrowse-node terms accept` records it" });
            println!("{}", if network_on() { "the node joins the peer network (`unbrowse-node network off` keeps it off)" } else { "the node stays off the peer network (`unbrowse-node network on` joins)" });
            0
        }
        Some("accept") => {
            let mut s = store::load_settings();
            s.terms_accepted = Some(TERMS_VERSION.into());
            match store::save_settings(&s) {
                Ok(()) => {
                    println!("accepted terms {TERMS_VERSION}");
                    0
                }
                Err(e) => {
                    eprintln!("saving the acceptance: {e}");
                    1
                }
            }
        }
        _ => {
            eprintln!("usage: unbrowse-node terms [accept]");
            2
        }
    }
}

/// `unbrowse-node update [channel [stable|canary|auto]]`: checks for a newer release now and, when there is one for the
/// node's channel, the running node restarts into it once no call is under way. With no node running, the release is
/// fetched and checked here, and the node runs it when it next starts. `channel` says or sets the channel the node
/// updates on; `auto` lets a hash of its identity place it (`update::choose`).
pub(crate) fn update_cli(args: &[String]) -> i32 {
    match args {
        [] => {}
        [c] if c == "channel" => {
            match store::load_settings().update_channel {
                Some(c) => println!("{c}: the owner picked it"),
                None => println!("auto: the node's identity places it on stable or, for a share of releases, canary"),
            }
            return 0;
        }
        [c, which] if c == "channel" && (which == "auto" || update::Channel::parse(which).is_some()) => {
            let mut s = store::load_settings();
            s.update_channel = update::Channel::parse(which).map(|c| c.name().to_string());
            return match store::save_settings(&s) {
                Ok(()) => {
                    println!("{which}: the node's next check updates on it (`unbrowse update` checks now)");
                    0
                }
                Err(e) => {
                    eprintln!("saving the setting: {e}");
                    1
                }
            };
        }
        _ => {
            eprintln!("usage: unbrowse-node update [channel [stable|canary|auto]]");
            return 2;
        }
    }
    let said = |s: &update::Status| {
        if let Some(why) = &s.halted {
            println!("the rollout is halted ({why}): the node stays at {}", s.running);
        } else if let Some(v) = &s.ready {
            println!("{v} is ready: the node restarts into it once no call is under way");
        } else {
            println!("up to date: {} on {}", s.running, s.channel.as_deref().unwrap_or("stable"));
        }
    };
    match owner_call_within("update_now", serde_json::json!({}), std::time::Duration::from_secs(600)) {
        Ok(v) => match serde_json::from_value::<serde_json::Value>(v) {
            Ok(v) => {
                let s = update::Status {
                    running: v["running"].as_str().unwrap_or_default().into(),
                    ready: v["ready"].as_str().map(String::from),
                    channel: v["channel"].as_str().map(String::from),
                    halted: v["halted"].as_str().map(String::from),
                    ..Default::default()
                };
                said(&s);
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        },
        // No node to ask: check here, and the node runs what this fetched when it starts.
        Err(e) if e.starts_with("start the node first") || e.starts_with("the node isn't answering") => {
            if !update::released() {
                eprintln!("this node was built from source, so it doesn't update itself");
                return 1;
            }
            match update::check_now(None) {
                Ok(_) => {
                    said(&update::status());
                    if update::status().ready.is_some() {
                        println!("the node isn't running: it runs the new release when it starts (`unbrowse start`)");
                    }
                    0
                }
                Err(e) => {
                    eprintln!("update: {e}");
                    1
                }
            }
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `unbrowse-node restart`: the running node restarts once no call is under way, into the newest release unpacked
/// here, else the same one, so a setting read at start (the chain, the peer network) takes effect.
pub(crate) fn restart_cli(args: &[String]) -> i32 {
    if !args.is_empty() {
        eprintln!("usage: unbrowse-node restart");
        return 2;
    }
    match owner_call("restart", serde_json::json!({})) {
        Ok(v) => {
            println!("restarting into {} once no call is under way", v["into"].as_str().unwrap_or(update::RUNNING));
            0
        }
        Err(e) if e.starts_with("start the node first") || e.starts_with("the node isn't answering") => {
            eprintln!("the node isn't running: `unbrowse start` starts it");
            1
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `unbrowse-node network [on|off|light|full]`: whether the node joins the peer network, or turning that on or off, or
/// light mode on (`light`) or off (`full`). Turning it off, and either mode, take effect when the node next starts;
/// turning it on, as soon as the running node sees it.
pub(crate) fn network_cli(args: &[String]) -> i32 {
    let mut s = store::load_settings();
    let said = match args.first().map(String::as_str) {
        None => {
            let how = if !network_on() {
                "off: the node stays off the peer network"
            } else if s.light {
                "on, light: the node asks the peer network, answers no lookups and seeds no body it fetched"
            } else {
                "on: the node joins the peer network and seeds the route bodies it fetched"
            };
            println!("{how}");
            return 0;
        }
        Some("on") => {
            s.peer_network = true;
            "on: the node joins the peer network"
        }
        Some("off") => {
            s.peer_network = false;
            "off: the node stays off the peer network from its next start (`unbrowse restart` now)"
        }
        // Light mode: the node still finds and fetches other nodes' routes, and serves its own listed routes' bodies.
        Some("light") => {
            s.light = true;
            "light: from its next start the node only asks the peer network and seeds no body it fetched (`unbrowse restart` now)"
        }
        Some("full") => {
            s.light = false;
            "full: from its next start the node answers lookups and seeds the route bodies it fetched (`unbrowse restart` now)"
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

/// `unbrowse-node auto-stake [on <unb> | off | <unb>]`: Earn from routes I use (spec §74): the most UNB of the bond the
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

/// `unbrowse-node browser …`: the browser add-on, from a shell. The node needs it only to learn a page or to browse
/// one by hand; everything else runs without it.
///
///   unbrowse-node browser [status] [--json]          whether the node has its browser, and which parts it lacks
///   unbrowse-node browser install [--from <path>]    the browser program for this machine (from its release, or the
///                                                    program or package at <path>) and, when there's no Chromium,
///                                                    Chrome for Testing
///   unbrowse-node browser remove [--chromium]        the browser program the node installed (and the Chrome for
///                                                    Testing it downloaded)
///   unbrowse-node browser fetch [on|off]             whether the node fetches the browser itself when something needs it
pub(crate) fn browser_cli(args: &[String]) -> i32 {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let said = |r: Result<Vec<String>, String>| match r {
        Ok(lines) => {
            lines.iter().for_each(|l| println!("{l}"));
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    };
    match words.as_slice() {
        [] | ["status"] | ["status", "--json"] | ["--json"] => {
            let v = browsers::view();
            if words.contains(&"--json") {
                println!("{}", serde_json::json!({ "state": v.state, "program": v.program, "chromium": v.using, "fetch": v.fetch, "missing": browsers::lacking(browsers::Need::Hands) }));
                return 0;
            }
            println!("browser: {}", v.state);
            println!("  program: {}", v.program.as_deref().unwrap_or("none"));
            println!("  chromium: {}", v.using.as_deref().unwrap_or("none"));
            println!("  fetches it when needed: {}", if v.fetch { "yes" } else { "no (unbrowse browser fetch on)" });
            if v.state == "missing" {
                println!("The node runs without it: search, call and the owner's commands work. Learning a page needs a Chromium, and browsing one by hand needs both: `{}` gets them.", browsers::INSTALL);
            }
            0
        }
        ["install"] => said(browsers::install(None)),
        ["install", "--from", from] => said(browsers::install(Some(std::path::Path::new(from)))),
        ["remove"] => said(browsers::remove(false)),
        ["remove", "--chromium"] => said(browsers::remove(true)),
        ["fetch"] => {
            println!("{}", if browsers::fetch_allowed() { "on: the node fetches its browser the first time something needs it" } else { "off: a goal that needs the browser answers browser_missing until it's installed" });
            0
        }
        ["fetch", on @ ("on" | "off")] => {
            let mut s = store::load_settings();
            s.fetch_browser = *on == "on";
            match store::save_settings(&s) {
                Ok(()) => {
                    println!("{}", if s.fetch_browser { "on: the node fetches its browser the first time something needs it" } else { "off: the node never fetches its browser by itself" });
                    0
                }
                Err(e) => {
                    eprintln!("saving the setting: {e}");
                    1
                }
            }
        }
        _ => {
            eprintln!("usage: unbrowse-node browser [status [--json] | install [--from <path>] | remove [--chromium] | fetch [on|off]]");
            2
        }
    }
}
