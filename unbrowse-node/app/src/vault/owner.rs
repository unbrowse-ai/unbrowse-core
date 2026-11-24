//! What the owner does to the vault: the window's Vault commands (`commands::OWNER_COMMANDS`) and `unbrowse-node
//! vault …` from a shell, beside the vault they change.

use crate::{applinks, commands, hands, keychain_logins, keystore, owner_dialog, passkey, store, tty, vault, St};
use unbrowse_core::KeyStore;

/// The vault's store for the window's commands, with the node's key once the Keychain has handed it over.
pub(crate) fn keep(node: St) -> Result<vault::Keep, String> {
    vault::keep(node.key().map(|k| k as &dyn KeyStore))
}

/// The window's import. A login saved in an app asks the web which site it belongs to, off the node's async threads.
pub(crate) async fn import(node: St<'_>, text: String) -> Result<vault::Imported, String> {
    let keep = keep(node)?;
    let n = node.clone();
    let rt = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let mut apps = applinks::AppSites::new();
        // The owner confirms which site each app's logins go to, in the node's own question.
        vault::import_confirming_apps(&keep, &text, "You", &mut |a| apps.site(a), &mut |q| rt.block_on(owner_dialog::ask(n.key().ok(), q)))
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) fn add(node: St, site: String, account: String, kind: String, password: Option<String>) -> Result<vault::Login, String> {
    let login = vault::add(&keep(node)?, &site, &account, &kind, password.as_deref(), "You")?;
    // An agent waiting on the owner for this login (`vault:ask:`) goes on now: the vault holds it.
    hands::login_added(&login.site, &login.account);
    Ok(login)
}

/// The window's card, read as `vault card add` reads one: its security code is kept only while the vault keeps them
/// (`Settings::keep_card_codes`), whatever was sent. Nothing of the card is said back but its label and last four digits.
pub(crate) fn card_add(node: St, label: &str, number: &str, expiry: &str, cvv: Option<&str>, name: &str) -> Result<vault::CardInfo, String> {
    let codes = store::load_settings().keep_card_codes;
    let cvv = cvv.map(str::trim).filter(|c| codes && !c.is_empty());
    let card = zeroize::Zeroizing::new(unbrowse_core::Card::read(number, expiry, cvv, name)?);
    vault::add_card(&keep(node)?, label, &card, codes, "You")
}

pub(crate) fn remove(node: St, site: String, account: String) -> Result<(), String> {
    vault::remove(&keep(node)?, &site, &account)
}

pub(crate) fn reveal(node: St, site: String, account: String) -> Result<String, String> {
    vault::reveal(&keep(node)?, node.key()?, &site, &account).map(|p| p.to_string())
}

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
pub(crate) fn cli(args: &[String]) -> i32 {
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
        ("card", 2 | 3) if a(1) == "codes" => card_codes_cli(args.get(2).map(String::as_str)),
        ("card", 2 | 3) if a(1) == "approver" => card_approver_cli(args.get(2).map(String::as_str)),
        ("card", 2) if a(1) == "limits" => vault::cli_keep().map(|k| {
            for l in vault::card_limits(&k) {
                println!("{} on {}: {} a payment, {} a day, {} today", l.card, l.site, l.per_payment, l.per_day, l.spent);
            }
        }),
        ("card", 5 | 6) if a(1) == "limit" => card_limit_cli(a(2), a(3), a(4), args.get(5).map(String::as_str)),
        ("card", 3) if a(1) == "remove" => vault::cli_keep().and_then(|k| vault::remove_card(&k, a(2), "You")).map(|_| println!("removed the card {}", a(2))),
        ("add", 3) => vault::cli_keep().and_then(|k| vault::add(&k, a(1), a(2), "derived", None, "You")).map(|l| println!("added vault:{}:{} (derived)", l.site, l.account)),
        ("add", 4) if a(3) == "--stored" => {
            let mut password = zeroize::Zeroizing::new(String::new());
            match std::io::stdin().read_line(&mut password) {
                Ok(_) => vault::cli_keep()
                    .and_then(|k| vault::add(&k, a(1), a(2), "stored", Some(password.trim_end_matches(['\n', '\r'])), "You").map(|l| (l, k.is_sealed())))
                    .map(|(l, sealed)| println!("added vault:{}:{} ({})", l.site, l.account, kept_where(sealed))),
                Err(e) => Err(format!("couldn't read the password from stdin: {e}")),
            }
        }
        ("remove", 3) => vault::cli_keep().and_then(|k| vault::remove(&k, a(1), a(2))).map(|_| println!("removed {} on {}", a(2), a(1))),
        ("rotate", 3) => vault::rotate(a(1), a(2)).map(|l| println!("rotated vault:{}:{}: the next password is new", l.site, l.account)),
        ("code", 3) => {
            let mut key = zeroize::Zeroizing::new(String::new());
            match std::io::stdin().read_line(&mut key) {
                Ok(_) => vault::cli_keep().and_then(|k| vault::set_code(&k, a(1), a(2), &key, "You")).map(|l| println!("kept the code key: agents fill vault:code:{}:{}", l.site, l.account)),
                Err(e) => Err(format!("couldn't read the key from stdin: {e}")),
            }
        }
        ("import", 2) => tty::read_input(a(1)).and_then(|text| import_cli(&text, a(1))),
        ("keychain", 1) => {
            let kept = vault::list();
            for s in keychain_logins::listed() {
                let held = if kept.iter().any(|l| l.site == s.server && l.account == s.account) { "in the vault" } else { "not in the vault yet" };
                println!("vault:{}:{}\t{held}", s.server, s.account);
            }
            Ok(())
        }
        ("keychain", 4) if a(1) == "take" => vault::cli_keep()
            .and_then(|k| vault::take_from_login_keychain(&k, a(2), a(3)))
            .map(|l| println!("kept vault:{}:{} from the login keychain (sealed in the vault)", l.site, l.account)),
        _ => {
            eprintln!("usage: unbrowse-node vault list | add <site> <account> [--stored] | keychain [take <site> <account>] (web logins saved in the macOS login keychain: listed, or kept in the vault now; any is kept on its first use anyway) | remove <site> <account> | rotate <site> <account> | code <site> <account> | import <export | -> | card add <label> | card remove <label> | card codes [on | off] (keep cards' security codes, which card rules (PCI DSS) forbid keeping after a payment is authorised; off by default) | card approver [sdk | dialog] (who approves a card payment: the dialog, or also the owner SDK, such as the daemon hub's Telegram bot; dialog by default) (a site's cookies: `unbrowse-node session import`)");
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

/// `vault card add <label>`: a card from stdin, one line each: the number, the expiry (MM/YY), the security code (only
/// while the vault keeps them, `vault card codes on`) and the name on the card. Never from a command line, where it would sit in the shell's history and the process list.
/// `vault card limit <card> <site> <per payment> [per day]`. An agent can reach a shell, so this asks as the window does.
fn card_limit_cli(card: &str, site: &str, per_payment: &str, per_day: Option<&str>) -> Result<(), String> {
    let n = |v: &str| v.trim().parse::<f64>().map_err(|_| format!("{v} isn't an amount"));
    let (one, day) = (n(per_payment)?, per_day.map(n).transpose()?);
    let day = day.unwrap_or(one);
    let a = serde_json::json!({ "card": card, "site": site, "per_payment": one, "per_day": day });
    if let Some(question) = commands::asks_the_owner("card_limit", &a) {
        let keys = keystore::root()?;
        owner_dialog::yes_from_shell(keys.as_ref(), keystore::in_file(), &question)?;
    }
    match vault::set_card_limit(&vault::cli_keep()?, card, site, one, day, "You")? {
        Some(l) => println!("saved per-payment {} and per-day {} limits for {} on {}; card use still asks while charge amounts are unbound", l.per_payment, l.per_day, l.card, l.site),
        None => println!("removed the stored limit for {card} on {site}"),
    }
    Ok(())
}

fn card_add_cli(label: &str) -> Result<(), String> {
    // The security code is asked for only while the owner keeps card security codes (#185).
    let codes = store::load_settings().keep_card_codes;
    let asked: &[&str] = if codes { &["card number", "expiry (MM/YY)", "security code", "name on the card"] } else { &["card number", "expiry (MM/YY)", "name on the card"] };
    let mut lines = Vec::new();
    for what in asked {
        if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
            eprint!("{what}: ");
        }
        let mut line = zeroize::Zeroizing::new(String::new());
        std::io::stdin().read_line(&mut line).map_err(|e| format!("couldn't read the {what} from stdin: {e}"))?;
        lines.push(line);
    }
    let t = |n: usize| lines[n].trim_end_matches(['\n', '\r']);
    let card = zeroize::Zeroizing::new(match codes {
        true => unbrowse_core::Card::read(t(0), t(1), Some(t(2)), t(3))?,
        false => unbrowse_core::Card::read(t(0), t(1), None, t(2))?,
    });
    let keep = vault::cli_keep()?;
    let c = vault::add_card(&keep, label, &card, codes, "You")?;
    let code = if c.code { "and :cvv, and each checkout asks you first" } else { "and each checkout asks you first; the vault keeps no security code, so you type it on the page (`unbrowse-node vault card codes` says how to keep them)" };
    println!("added the card {}, ending {} ({}): agents fill vault:card:{}:number, :expiry, :name {code}", c.label, c.last4, kept_where(keep.is_sealed()), c.label);
    Ok(())
}

/// `vault card codes [on | off]`: whether the vault keeps card security codes (#185), said with what keeping them
/// costs. On is asked about as the window asks, since an agent can reach a shell; off forgets every kept code at once.
fn card_codes_cli(on: Option<&str>) -> Result<(), String> {
    let on = match on {
        None => None,
        Some("on") => Some(true),
        Some("off") => Some(false),
        Some(w) => return Err(format!("{w}: say on or off")),
    };
    if let Some(question) = commands::asks_the_owner("keep_card_codes", &serde_json::json!({ "on": on })) {
        let keys = keystore::root()?;
        owner_dialog::yes_from_shell(keys.as_ref(), keystore::in_file(), &question)?;
    }
    let c = vault::set_keep_codes(&vault::cli_keep()?, on, "You")?;
    if c.on {
        println!("The vault keeps card security codes: `vault card add` asks for one, and agents pay with it where a checkout asks, within your limits. A card added before keeps none: remove it and add it again. `vault card codes off` forgets them all.");
    } else {
        println!("The vault keeps no card security codes: you type one at each checkout. `vault card codes on` keeps them, for agents to pay without you.");
    }
    if !c.forgotten.is_empty() {
        println!("Forgot the security code of {}.", c.forgotten.join(", "));
    }
    println!("{}", vault::KEEPING_CODES_COSTS);
    Ok(())
}

/// `vault card approver [sdk | dialog]`: who approves a card payment an agent waits on (`owner_dialog::PaymentApprover`).
/// `sdk` is asked about in the node's dialog (or by passphrase) every time, even with the key in a file, where the
/// shell's other owner steps ask nothing: it is a standing yes for payments to come, and the owner's own presence is
/// what turns it on, not a token or a shell an agent can reach. `dialog` asks nothing.
fn card_approver_cli(to: Option<&str>) -> Result<(), String> {
    let keys = keystore::root()?;
    if let Some(to) = to {
        if !matches!(to, "sdk" | "dialog") {
            return Err(format!("{to}: say sdk or dialog"));
        }
        if let Some(question) = commands::asks_the_owner("payment_approver", &serde_json::json!({ "approver": to })) {
            owner_dialog::ask_blocking(keys.as_ref(), &question)?;
        }
        owner_dialog::set_payment_approver(keys.as_ref(), to, "You")?;
    }
    match owner_dialog::payment_approver(Some(keys.as_ref())).approver {
        "sdk" => println!("Card payments an agent waits on can be approved through the owner SDK without the dialog (the daemon hub's Telegram bot asks you on your phone). Every other owner question still opens the dialog. `vault card approver dialog` turns it off."),
        _ => println!("Card payments an agent waits on are approved in the node's dialog on this screen, or by passphrase. `vault card approver sdk` lets the owner SDK approve them too (the daemon hub's Telegram bot), after your yes in the dialog."),
    }
    Ok(())
}

/// Where a stored password went, as the owner is told.
pub(crate) fn kept_where(sealed: bool) -> &'static str {
    if sealed { "sealed in the vault under this node's key" } else { "stored in the system's keystore" }
}

/// `vault import`: the logins in an export, and the passkeys a JSON export holds beside them. Says what it kept as
/// counts and references, and what it left out by why.
pub(crate) fn import_cli(text: &str, path: &str) -> Result<(), String> {
    let json = vault::is_json(text);
    let passkeys = if json { passkey::count_in(text) } else { 0 };
    let keep = vault::cli_keep()?;
    let mut apps = applinks::AppSites::new();
    let keys = keystore::root()?;
    let logins = match vault::import_confirming_apps(&keep, text, "You", &mut |a| apps.site(a), &mut |q| owner_dialog::ask_blocking(keys.as_ref(), &q)) {
        Ok(done) => done,
        // A file of passkeys alone: the passkeys below are all it holds.
        Err(_) if passkeys > 0 => vault::Imported::default(),
        Err(e) => return Err(e),
    };
    let no_logins = logins.added + logins.known + logins.restored == 0 && logins.skipped.is_empty();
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
        if logins.restored > 0 {
            println!("restored {} logins the vault couldn't read (an older build kept their passwords in the system's keystore)", logins.restored);
        }
        for s in &logins.skipped {
            println!("left out {}: {}", s.count, s.why);
        }
    }
    if passkeys > 0 {
        if passkey::enabled() {
            let keys = keystore::root()?;
            passkey::cli::say_imported(&passkey::import(text, keys.as_ref(), "You")?);
        } else {
            println!("left out {passkeys} passkeys: {}", passkey::OFF);
        }
    }
    if path != "-" {
        println!("the export holds every secret in it in plain text: delete {path} now");
    }
    Ok(())
}
