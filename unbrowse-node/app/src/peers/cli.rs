//! `unbrowse-node network …` from a shell: whether and how the node joins the peer network.

use crate::{peers, store, terms};

/// `unbrowse-node network [on|off|light|full]`: whether the node joins the peer network, or turning that on or off, or
/// light mode on (`light`) or off (`full`). Turning it off, and either mode, take effect when the node next starts;
/// turning it on, as soon as the running node sees it.
pub(crate) fn run(args: &[String]) -> i32 {
    let _held = store::settings_held();
    let mut s = store::load_settings();
    let said = match args.first().map(String::as_str) {
        None => {
            let how = match terms::standing(&s) {
                terms::Standing::KeptOff => "off: the node stays off the peer network".into(),
                terms::Standing::TermsDue => format!("waiting: {}", terms::due()),
                terms::Standing::Joins if s.light => "on, light: the node asks the peer network, answers no lookups and seeds no body it fetched".into(),
                terms::Standing::Joins if s.serve_kept => "on: the node joins the peer network and seeds the route bodies it fetched".to_string(),
                terms::Standing::Joins => "on: the node joins the peer network and announces only the routes you list".to_string(),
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
        // Serving kept routes: whether the node tells the network which sites' routes it used, by announcing and serving
        // the copies it keeps for others. Off by default.
        Some("kept") if args.len() == 2 && matches!(args[1].as_str(), "on" | "off") => {
            s.serve_kept = args[1] == "on";
            if s.serve_kept {
                "kept on: the node announces and serves the routes it keeps for others, so they are found while their contributors are offline; peers can then see which sites' routes it used"
            } else {
                "kept off: the node announces only the routes you list; using a route says nothing to the network"
            }
        }
        // Where another machine reaches this node: for `unb mcp --peer` (graph `gateway.direct`).
        Some("addrs") => {
            let (peer, addrs) = peers::dial_addresses();
            let Some(peer) = peer else {
                println!("the node hasn't published where it is yet: it does once it has joined the peer network");
                return 0;
            };
            println!("peer {peer}");
            for a in &addrs {
                println!("{a}");
            }
            println!("From another machine: unb mcp --peer {peer}{}", addrs.iter().map(|a| format!(" --addr {a}")).collect::<String>());
            println!("with a key made for the peer network (`unbrowse-node remote peer key`): until there is one, the node takes no MCP over it");
            return 0;
        }
        Some("full") => {
            s.light = false;
            "full: once no call is under way the node restarts, then answers lookups (and seeds the route bodies it fetched, if you serve kept routes)"
        }
        _ => {
            eprintln!("usage: unbrowse-node network [on|off|light|full|kept on|kept off|addrs]");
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
