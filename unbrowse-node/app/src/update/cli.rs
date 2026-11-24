//! `unbrowse-node update …` and `restart` from a shell, beside the updater they drive.

use crate::{owner_client, store, update};

/// `unbrowse-node update [channel [stable|canary|auto]]`: checks for a newer release now and, when there is one for the
/// node's channel, the running node restarts into it once no call is under way. With no node running, the release is
/// fetched and checked here, and the node runs it when it next starts. `channel` says or sets the channel the node
/// updates on; `auto` lets a hash of its identity place it (`update::choose`).
pub(crate) fn run(args: &[String]) -> i32 {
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
            let _held = store::settings_held();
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
    match owner_client::ask("update_now", serde_json::json!({}), std::time::Duration::from_secs(600)) {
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
        // No node to ask: check here, and the node runs what this fetched when it starts. A node that refused, or is
        // still checking past the wait, is running, and a second check beside it would fetch the release twice.
        Err(owner_client::Unanswered::NoNode(_)) => {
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
        Err(owner_client::Unanswered::Node(e)) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `unbrowse-node restart`: the running node restarts once no call is under way, into the newest release unpacked
/// here, else the same one, so a setting read at start (the chain, the peer network) takes effect.
pub(crate) fn restart(args: &[String]) -> i32 {
    if !args.is_empty() {
        eprintln!("usage: unbrowse-node restart");
        return 2;
    }
    match owner_client::ask("restart", serde_json::json!({}), std::time::Duration::from_secs(60)) {
        Ok(v) => {
            println!("restarting into {} once no call is under way", v["into"].as_str().unwrap_or(update::RUNNING));
            0
        }
        Err(owner_client::Unanswered::NoNode(_)) => {
            eprintln!("the node isn't running: `unbrowse start` starts it");
            1
        }
        Err(owner_client::Unanswered::Node(e)) => {
            eprintln!("{e}");
            1
        }
    }
}
