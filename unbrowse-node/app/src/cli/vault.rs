//! The shell's commands over the vault: logins, cards, sessions and passkeys.

use crate::cli::{shell_owner_yes, kept_where, read_input, owner_call};
use crate::commands::local::forget_session;
use crate::commands::local::sessions;
use crate::rootkey::{open_identity, root_store, root_in_file, cli_vault_keep};
use crate::{applinks, commands, import, owner_dialog, passkey, vault};

/// `unbrowse-node vault …`: the owner's logins from a shell, with no window: the same ones the window's Vault shows. Nothing here needs the node running. Revealing a password stays in the window: a shell's scrollback
/// and history are no place for one. What a command prints is references and counts, never a secret.
///
///   unbrowse-node vault list
///   unbrowse-node vault add <site> <account>            a derived password, made from the root key, never stored
///   unbrowse-node vault add <site> <account> --stored   the password read from stdin
///   unbrowse-node vault remove <site> <account>
///   unbrowse-node vault rotate <site> <account>         a new derived password; the old one is gone
///   unbrowse-node vault code <site> <account>           the one-time code key read from stdin (otpauth:// or secret)
///   unbrowse-node vault import <export | ->             a browser's or password manager's export: passwords from a
///                                                       CSV or JSON, and passkeys from a JSON that holds them
///
/// A site's cookies are `unbrowse-node session …`.
pub(crate) fn vault_cli(args: &[String]) -> i32 {
    let a = |i: usize| args.get(i).map(String::as_str).unwrap_or_default();
    let done = match (a(0), args.len()) {
        ("list", 1) => {
            for l in vault::list() {
                let code = if l.code { format!("\tvault:code:{}:{}", l.site, l.account) } else { String::new() };
                println!("vault:{}:{}\t{}{code}", l.site, l.account, l.kind);
            }
            for c in vault::cards() {
                println!("vault:card:{}:<field>\tcard ending {}", c.label, c.last4);
            }
            Ok(())
        }
        ("card", 3) if a(1) == "add" => card_add_cli(a(2)),
        ("card", 2) if a(1) == "limits" => cli_vault_keep().map(|k| {
            for l in vault::card_limits(&k) {
                println!("{} on {}: {} a payment, {} a day, {} today", l.card, l.site, l.per_payment, l.per_day, l.spent);
            }
        }),
        ("card", 5 | 6) if a(1) == "limit" => card_limit_cli(a(2), a(3), a(4), args.get(5).map(String::as_str)),
        ("card", 3) if a(1) == "remove" => cli_vault_keep().and_then(|k| vault::remove_card(&k, a(2))).map(|_| println!("removed the card {}", a(2))),
        ("add", 3) => cli_vault_keep().and_then(|k| vault::add(&k, a(1), a(2), "derived", None, "You")).map(|l| println!("added vault:{}:{} (derived)", l.site, l.account)),
        ("add", 4) if a(3) == "--stored" => {
            let mut password = zeroize::Zeroizing::new(String::new());
            match std::io::stdin().read_line(&mut password) {
                Ok(_) => cli_vault_keep()
                    .and_then(|k| vault::add(&k, a(1), a(2), "stored", Some(password.trim_end_matches(['\n', '\r'])), "You").map(|l| (l, k.is_sealed())))
                    .map(|(l, sealed)| println!("added vault:{}:{} ({})", l.site, l.account, kept_where(sealed))),
                Err(e) => Err(format!("couldn't read the password from stdin: {e}")),
            }
        }
        ("remove", 3) => cli_vault_keep().and_then(|k| vault::remove(&k, a(1), a(2))).map(|_| println!("removed {} on {}", a(2), a(1))),
        ("rotate", 3) => vault::rotate(a(1), a(2)).map(|l| println!("rotated vault:{}:{}: the next password is new", l.site, l.account)),
        ("code", 3) => {
            let mut key = zeroize::Zeroizing::new(String::new());
            match std::io::stdin().read_line(&mut key) {
                Ok(_) => cli_vault_keep().and_then(|k| vault::set_code(&k, a(1), a(2), &key, "You")).map(|l| println!("kept the code key: agents fill vault:code:{}:{}", l.site, l.account)),
                Err(e) => Err(format!("couldn't read the key from stdin: {e}")),
            }
        }
        ("import", 2) => read_input(a(1)).and_then(|text| vault_import_cli(&text, a(1))),
        _ => {
            eprintln!("usage: unbrowse-node vault list | add <site> <account> [--stored] | remove <site> <account> | rotate <site> <account> | code <site> <account> | import <export | -> | card add <label> | card remove <label> (a site's cookies: `unbrowse-node session import`)");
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

/// `vault card add <label>`: a card from stdin, one line each: the number, the expiry (MM/YY), the security code and the
/// name on the card. Never from a command line, where it would sit in the shell's history and the process list.
/// `vault card limit <card> <site> <per payment> [per day]`. An agent can reach a shell, so this asks as the window does:
/// a limit lets agents spend without asking.
fn card_limit_cli(card: &str, site: &str, per_payment: &str, per_day: Option<&str>) -> Result<(), String> {
    let n = |v: &str| v.trim().parse::<f64>().map_err(|_| format!("{v} isn't an amount"));
    let (one, day) = (n(per_payment)?, per_day.map(n).transpose()?);
    let day = day.unwrap_or(one);
    let a = serde_json::json!({ "card": card, "site": site, "per_payment": one, "per_day": day });
    if let Some(question) = commands::asks_the_owner("card_limit", &a) {
        let keys = root_store()?;
        shell_owner_yes(keys.as_ref(), root_in_file(), &question)?;
    }
    match vault::set_card_limit(&cli_vault_keep()?, card, site, one, day, "You")? {
        Some(l) => println!("agents may pay up to {} a payment and {} a day with {} on {} without asking; past that they ask", l.per_payment, l.per_day, l.card, l.site),
        None => println!("every payment with {card} on {site} asks again"),
    }
    Ok(())
}

fn card_add_cli(label: &str) -> Result<(), String> {
    let mut lines = Vec::new();
    for what in ["card number", "expiry (MM/YY)", "security code", "name on the card"] {
        if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            eprint!("{what}: ");
        }
        let mut line = zeroize::Zeroizing::new(String::new());
        std::io::stdin().read_line(&mut line).map_err(|e| format!("couldn't read the {what} from stdin: {e}"))?;
        lines.push(line);
    }
    let t = |n: usize| lines[n].trim_end_matches(['\n', '\r']);
    let card = zeroize::Zeroizing::new(unbrowse_core::Card::read(t(0), t(1), t(2), t(3))?);
    let keep = cli_vault_keep()?;
    let c = vault::add_card(&keep, label, &card, "You")?;
    println!("added the card {}, ending {} ({}): agents fill vault:card:{}:number, :expiry, :cvv and :name, and each checkout asks you first", c.label, c.last4, kept_where(keep.is_sealed()), c.label);
    Ok(())
}

/// `vault import`: the logins in an export, and the passkeys a JSON export holds beside them. Says what it kept as
/// counts and references, and what it left out by why.
fn vault_import_cli(text: &str, path: &str) -> Result<(), String> {
    let json = vault::is_json(text);
    let passkeys = if json { passkey::count_in(text) } else { 0 };
    let keep = cli_vault_keep()?;
    let mut apps = applinks::AppSites::new();
    let keys = root_store()?;
    let logins = match vault::import_confirming_apps(&keep, text, "You", &mut |a| apps.site(a), &mut |q| owner_dialog::ask_blocking(keys.as_ref(), &q)) {
        Ok(done) => done,
        // A file of passkeys alone: the passkeys below are all it holds.
        Err(_) if passkeys > 0 => vault::Imported::default(),
        Err(e) => return Err(e),
    };
    let no_logins = logins.added + logins.known == 0 && logins.skipped.is_empty();
    if json && no_logins && passkeys == 0 {
        return Err(format!("nothing to import: no logins in this file, and {}", passkey::NONE_IN_FILE));
    }
    if !(json && no_logins) {
        println!(
            "imported {} logins ({}; {} with a one-time code key); {} already in the vault",
            logins.added,
            kept_where(keep.is_sealed()),
            logins.codes,
            logins.known
        );
        for s in &logins.skipped {
            println!("left out {}: {}", s.count, s.why);
        }
    }
    if passkeys > 0 {
        if passkey::enabled() {
            let keys = root_store()?;
            say_passkeys(&passkey::import(text, keys.as_ref(), "You")?);
        } else {
            println!("left out {passkeys} passkeys: {}", passkey::OFF);
        }
    }
    if path != "-" {
        println!("the export holds every secret in it in plain text: delete {path} now");
    }
    Ok(())
}

fn say_passkeys(done: &passkey::Imported) {
    println!("imported {} passkeys, sealed in the vault; {} already in the vault", done.added.len(), done.known);
    for p in &done.added {
        println!("  passkey {} on {}{}", p.id, p.site, if p.account.is_empty() { String::new() } else { format!(" for {}", p.account) });
    }
    for (why, n) in &done.skipped {
        println!("left out {n}: {why}");
    }
}

fn say_session(k: &import::Kept) {
    let host = &k.host;
    match &k.profile_error {
        None => println!("kept {} cookies for {host}: calls send them, and the node's browser opens the site signed in ({} profile{})", k.cookies, k.profiles, if k.profiles == 1 { "" } else { "s" }),
        Some(e) => println!("kept {} cookies for {host}: calls send them. The node's browser didn't take them ({e}); it signs in from the session the first time a call needs it", k.cookies),
    }
}

/// The node's browser sessions from a shell: the same one-site import the window offers, for scripts and headless
/// machines. Only the one host's cookies are kept, from the owner's browser (opened headless, so it decrypts them) or
/// from a cookie file, as the session calls send and in the node's browser profile for the host (`import.rs`).
///
///   unbrowse-node session list                  the sites the node holds a session for, and how many cookies each
///   unbrowse-node session import <host>         keep this browser's session for <host> as the node's
///   unbrowse-node session import <host> --from <file | ->
///                                               the same from a cookie file you exported (a cookie extension's JSON,
///                                               cookies.txt, a Playwright storage state, a Cookie header)
///   unbrowse-node session forget <host>         drop the node's session for <host>; the next call walks it again
pub(crate) fn session_cli(args: &[String]) -> i32 {
    let a = |i: usize| args.get(i).map(String::as_str).unwrap_or_default();
    let done = match (a(0), args.len()) {
        ("list", 1) => {
            for s in sessions() {
                println!("{}\t{} cookies", s.host, s.cookies);
            }
            Ok(())
        }
        ("import", 2) => import::session(a(1)).map(|k| say_session(&k)),
        ("import", 4) if a(2) == "--from" => read_input(a(3)).and_then(|text| import::session_from(a(1), &text)).map(|k| {
            say_session(&k);
            if a(3) != "-" {
                println!("the cookie file signs in as you: delete {} now", a(3));
            }
        }),
        ("forget", 2) => forget_session(a(1).to_string()).map(|_| println!("dropped the node's session for {}", a(1))),
        _ => {
            eprintln!("usage: unbrowse-node session list | import <host> [--from <cookie file | ->] | forget <host>");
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
pub(crate) fn passkey_cli(args: &[String]) -> i32 {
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
        "import" if args.len() == 2 => read_input(a(1)).and_then(|text| {
            if !passkey::enabled() {
                return Err(passkey::OFF.into());
            }
            let keys = root_store()?;
            open_identity(keys.as_ref())?;
            say_passkeys(&passkey::import(&text, keys.as_ref(), "You")?);
            if a(1) != "-" {
                println!("the export holds each passkey's private key in plain text: delete {} now", a(1));
            }
            Ok(())
        }),
        "enrol" | "enroll" if args.len() >= 2 => {
            let (minutes, wait) = enrol_span(opt("--wait").and_then(|w| w.parse().ok()).unwrap_or(600));
            let before: Vec<String> = passkey::list().into_iter().map(|p| p.id).collect();
            let body = serde_json::json!({ "site": a(1), "cdp": opt("--cdp"), "minutes": minutes });
            owner_call("passkey_enrol", body).and_then(|armed| {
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
            Some(cdp) => owner_call("passkey_use", serde_json::json!({ "site": a(1), "cdp": cdp })).map(|r| {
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
fn enrol_span(asked: u64) -> (u64, u64) {
    let minutes = passkey::enrol_wait_secs(asked).div_ceil(60).max(1);
    (minutes, minutes * 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The command and the node's window on the site are one span, whatever is asked: the command never says nothing was
    /// kept with a passkey still to come, or waits on past a window that closed.
    #[test]
    fn enrolling_waits_exactly_as_long_as_the_site_is_armed() {
        assert_eq!(enrol_span(30), (1, 60));
        assert_eq!(enrol_span(61), (2, 120));
        assert_eq!(enrol_span(600), (10, 600));
        assert_eq!(enrol_span(7200), (30, 1800));
        assert_eq!(enrol_span(0), (1, 60));
    }
}
