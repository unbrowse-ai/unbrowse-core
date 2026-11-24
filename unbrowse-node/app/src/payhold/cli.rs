//! `unbrowse-node checkout …` from a shell: the card checkouts held for the owner (`payhold`).

use crate::{keystore, payhold};

/// `checkout list | done <site> | dismiss <site|all>`: the card checkouts held for the owner, and the owner's say that
/// one is finished or dismissed. A release was asked in the node's own dialog before this runs (`shell_write`).
pub(crate) fn run(args: &[String]) -> i32 {
    // The record is the node's sealed one: read and written with the seal its key makes.
    payhold::seal_from(|| keystore::root().ok().and_then(|k| unbrowse_core::RootKey::load(k.as_ref()).ok()));
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] | ["list"] => match payhold::list() {
            Ok(holds) if holds.is_empty() => {
                println!("no checkout is held");
                0
            }
            Ok(holds) => {
                for h in holds {
                    let hosts = if h.hosts.is_empty() { String::new() } else { format!(" (and {})", h.hosts.join(", ")) };
                    println!("{}{hosts}: held since {} until you say it is finished or dismissed", h.site, h.since);
                    for w in &h.warnings {
                        println!("  warning: {w}");
                    }
                }
                0
            }
            Err(e) => {
                eprintln!("the record of checkouts doesn't read ({e}): every site is held until `unbrowse-node checkout dismiss all`");
                1
            }
        },
        ["done", site] | ["dismiss", site] => match payhold::release(if *site == "all" { "*" } else { site }) {
            Ok(0) => {
                println!("{site} wasn't held");
                0
            }
            Ok(_) => {
                println!("{site}: the checkout is over, and agents may act on the site again");
                0
            }
            Err(e) => {
                eprintln!("{e}");
                1
            }
        },
        _ => {
            eprintln!("usage: unbrowse-node checkout [list] | done <site> | dismiss <site|all>");
            2
        }
    }
}
