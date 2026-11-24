//! `unbrowse-node passkey …` from a shell: passkeys in the vault, and the span an enrolment waits for.

use crate::{keystore, open_identity, owner_client, passkey, tty};

pub(crate) fn say_imported(done: &passkey::Imported) {
    println!("imported {} passkeys, sealed in the vault; {} already in the vault", done.added.len(), done.known);
    for p in &done.added {
        println!("  passkey {} on {}{}", p.id, p.site, if p.account.is_empty() { String::new() } else { format!(" for {}", p.account) });
    }
    for (why, n) in &done.skipped {
        println!("left out {n}: {why}");
    }
}

/// `unbrowse-node passkey …`: website passkeys in the vault (`passkey.rs`), on until the owner turns them off: a site
/// the node signs in to may get one. Enrolling and using one need the running node, whose browser holds the
/// authenticator; the rest reads the vault directly.
///
///   unbrowse-node passkey on | off
///   unbrowse-node passkey never <site> | allow <site>                no passkey on that site, or again
///   unbrowse-node passkey list                                       no credential, key or counter is shown
///   unbrowse-node passkey import <export | ->                        passkeys a password manager exported
///   unbrowse-node passkey remove <id>
///   unbrowse-node passkey enrol <site> [--cdp <address>] [--wait <seconds>]
///   unbrowse-node passkey use <site> --cdp <address>                 a browser the node doesn't run
pub(crate) fn run(args: &[String]) -> i32 {
    let a = |i: usize| args.get(i).map(String::as_str).unwrap_or_default();
    let opt = |name: &str| args.iter().position(|x| x == name).and_then(|i| args.get(i + 1)).cloned();
    let done = match a(0) {
        "on" | "off" => passkey::set_enabled(a(0) == "on").map(|_| {
            if a(0) == "on" {
                println!("passkeys are on: a site this node signs in to with a vault login may get a passkey, which the node keeps and signs in with. Whoever controls this node can sign in as you on those sites. `passkey never <site>` keeps one site out");
            } else {
                println!("passkeys are off: the node no longer enrols or signs in with them (kept ones stay sealed in the vault; `passkey remove <id>` deletes one)");
            }
        }),
        "never" | "allow" if args.len() == 2 => passkey::set_never(a(1), a(0) == "never").map(|site| {
            if a(0) == "never" {
                println!("{site}: the node never enrols a passkey there, nor signs in with one it holds (`passkey list` shows any to remove)");
            } else {
                println!("{site}: passkeys allowed again");
            }
        }),
        "list" if args.len() == 1 => {
            for p in passkey::list() {
                let used = p.used.map(|u| format!("last used {u}")).unwrap_or_else(|| "never used".into());
                println!("{}\t{}\t{}\t{}\t{used}", p.id, p.site, if p.account.is_empty() { "-" } else { &p.account }, p.how.name());
            }
            if !passkey::enabled() {
                println!("({})", passkey::OFF);
            }
            let never = passkey::never();
            if !never.is_empty() {
                println!("(never on: {})", never.join(", "));
            }
            Ok(())
        }
        "remove" if args.len() == 2 => passkey::remove(a(1), "You").map(|m| println!("{m}")),
        "import" if args.len() == 2 => tty::read_input(a(1)).and_then(|text| {
            if !passkey::enabled() {
                return Err(passkey::OFF.into());
            }
            let keys = keystore::root()?;
            open_identity(keys.as_ref())?;
            say_imported(&passkey::import(&text, keys.as_ref(), "You")?);
            if a(1) != "-" {
                println!("the export holds each passkey's private key in plain text: delete {} now", a(1));
            }
            Ok(())
        }),
        "enrol" | "enroll" if args.len() >= 2 => {
            let (minutes, wait) = enrol_span(opt("--wait").and_then(|w| w.parse().ok()).unwrap_or(600));
            let before: Vec<String> = passkey::list().into_iter().map(|p| p.id).collect();
            let body = serde_json::json!({ "site": a(1), "cdp": opt("--cdp"), "minutes": minutes });
            owner_client::call("passkey_enrol", body).and_then(|armed| {
                println!("waiting up to {wait}s: {}", armed["how"].as_str().unwrap_or_default());
                let until = std::time::Instant::now() + std::time::Duration::from_secs(wait);
                while std::time::Instant::now() < until {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    if let Some(p) = passkey::list().into_iter().find(|p| !before.contains(&p.id)) {
                        println!("enrolled passkey {} on {}{}", p.id, p.site, if p.account.is_empty() { String::new() } else { format!(" for {}", p.account) });
                        return Ok(());
                    }
                }
                Err("no passkey was made in time: nothing was kept".into())
            })
        }
        "use" if args.len() >= 2 => match opt("--cdp") {
            Some(cdp) => owner_client::call("passkey_use", serde_json::json!({ "site": a(1), "cdp": cdp })).map(|r| {
                println!("holding {} passkey(s) for {} in that browser while it runs; anything else driving it over DevTools can use them too", r["held"], a(1));
            }),
            None => Err("the node's own browser signs in by itself as it browses; `use` is for another browser: --cdp <address>".into()),
        },
        _ => {
            eprintln!("usage: unbrowse-node passkey on | off | never <site> | allow <site> | list | remove <id> | import <export | -> | enrol <site> [--cdp <address>] [--wait <seconds>] | use <site> --cdp <address>");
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

/// How long `passkey enrol` arms the site, in whole minutes as the node takes it (1 to 30, `passkey::arm`), and how long
/// the command waits, in seconds: the same span. A shorter wait would say nothing was kept while a passkey could still be.
pub(crate) fn enrol_span(asked: u64) -> (u64, u64) {
    let minutes = passkey::enrol_wait_secs(asked).div_ceil(60).max(1);
    (minutes, minutes * 60)
}
