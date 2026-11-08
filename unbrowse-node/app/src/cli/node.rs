//! The shell's commands over the node and its install: the browser, money and earnings, nodes, updates, restarts,
//! the owner passphrase and confirmations.

use unbrowse_core::KeyStore;

use crate::cli::{owner_call, owner_call_within, Unanswered, owner_ask};
use crate::rootkey::{open_identity, root_store, root_in_file};
use crate::{browsers, chain, money, owner_dialog, store, tty, update};

const HEADLESS_ON: &str = "on: nothing opens a window; a walk that would need one answers how: browse or says why it can't";
const HEADLESS_OFF: &str = "off: a walk a site refused may open a window, which passes doors a headless browser can't";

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
///   unbrowse-node browser headless [on|off]          whether the node's browser stays headless whatever a site does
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
            let _held = store::settings_held();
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
        ["headless"] => {
            println!("{}", if browsers::headless_only() { HEADLESS_ON } else { HEADLESS_OFF });
            0
        }
        ["headless", on @ ("on" | "off")] => {
            let _held = store::settings_held();
            let mut s = store::load_settings();
            s.headless_only = *on == "on";
            match store::save_settings(&s) {
                Ok(()) => {
                    println!("{}", if s.headless_only { HEADLESS_ON } else { HEADLESS_OFF });
                    0
                }
                Err(e) => {
                    eprintln!("saving the setting: {e}");
                    1
                }
            }
        }
        _ => {
            eprintln!("usage: unbrowse-node browser [status [--json] | install [--from <path>] | remove [--chromium] | fetch [on|off] | headless [on|off]]");
            2
        }
    }
}

/// `unbrowse-node earnings`: what the wallet earned, by where it came from (`earnings::of`), each with what is still to
/// collect, and what it can withdraw now.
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
            println!("Earnings: ${} available; {} UNB points staked on routes", s(&e["available"]), s(&e["staked"]));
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
                println!("{name:<16} earned {:>10.6}  to collect {:>10.6}", n("earned"), n("uncollected"));
            };
            row("from serving", &v["serving"]);
            row("from staking", &v["staking"]);
            row("from positions", &v["positions"]);
            println!(
                "in all: ${} available to cash out to your account (the Money screen's Cash out), ${} cashed out before",
                money::usdc(v["withdrawable"].as_f64().unwrap_or(0.0)),
                money::usdc(v["withdrawn"].as_f64().unwrap_or(0.0))
            );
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
    match owner_ask("update_now", serde_json::json!({}), std::time::Duration::from_secs(600)) {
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
        Err(Unanswered::NoNode(_)) => {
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
        Err(Unanswered::Node(e)) => {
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
    match owner_ask("restart", serde_json::json!({}), std::time::Duration::from_secs(60)) {
        Ok(v) => {
            println!("restarting into {} once no call is under way", v["into"].as_str().unwrap_or(update::RUNNING));
            0
        }
        Err(Unanswered::NoNode(_)) => {
            eprintln!("the node isn't running: `unbrowse start` starts it");
            1
        }
        Err(Unanswered::Node(e)) => {
            eprintln!("{e}");
            1
        }
    }
}

/// `unbrowse-node passphrase`: sets the owner passphrase, or changes it, typed on this terminal. A node with no screen
/// to show a dialog on takes it, typed on a terminal (`unbrowse-node confirm`), as the owner's yes for a command that
/// hands out a secret (`owner_dialog`). Changing it takes the one set now. The node keeps only its slow hash, sealed
/// with the root key, so this reads the key from its store (and makes it on a node that has never started).
pub(crate) fn passphrase_cli(args: &[String]) -> i32 {
    if !args.is_empty() {
        eprintln!("usage: unbrowse-node passphrase   set or change the owner passphrase, typed on this terminal");
        return 2;
    }
    match root_store().and_then(|keys| set_passphrase(keys.as_ref())) {
        Ok(said) => {
            println!("{said}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// The owner passphrase set or changed on this process's terminal, sealed with the key in `keys`.
fn set_passphrase(keys: &dyn KeyStore) -> Result<String, String> {
    if root_in_file() {
        open_identity(keys)?;
    }
    let root = unbrowse_core::RootKey::load(keys).map_err(|e| e.to_string())?;
    let had = owner_dialog::passphrase(keys);
    match &had {
        // Changing it takes the one set now, typed on this terminal.
        Ok(Some(record)) => {
            let now = tty::read_secret("The owner passphrase set now: ")?;
            if !owner_dialog::check(record, &now)? {
                return Err("that isn't the owner passphrase set now: nothing was changed".into());
            }
        }
        // Setting the first one (or one in place of a record the node refuses) is the owner's to do as well: a program
        // running as this user that set one would answer every question the node asks on a terminal. It takes the
        // owner's yes in the dialog, or with no screen a code shown on this terminal and typed back.
        _ => owner_dialog::ask_present(
            "Something on this computer is asking to set the owner passphrase of this Unbrowse node, which answers for you whenever the node can't show a dialog. Allow it only if you ran `unbrowse-node passphrase` yourself just now.",
        )
        .map_err(|e| format!("{e}: no passphrase was set"))?,
    }
    let min = unbrowse_core::owner_pass::MIN_CHARS;
    let new = tty::read_secret(&format!("A new owner passphrase ({min} characters or more; keep it in your head, never in a file an agent reads): "))?;
    let again = tty::read_secret("The same again: ")?;
    if *new != *again {
        return Err("the two didn't match: nothing was changed".into());
    }
    let record = unbrowse_core::owner_pass::Record::new(&root, &new).map_err(|e| e.to_string())?;
    owner_dialog::keep_passphrase(&record)?;
    Ok(match had {
        Ok(Some(_)) => "changed the owner passphrase".into(),
        _ => "set the owner passphrase: on a node with no screen, answer its questions with `unbrowse-node confirm` on this machine's terminal".into(),
    })
}

/// `unbrowse-node confirm [--wait <seconds>]`: answers, on this terminal, the questions a node with no screen waits on
/// the owner's yes for: each is shown, and the owner passphrase typed here allows it; Enter alone refuses it. With
/// nothing waiting, it waits for a question (two minutes, or `--wait`).
pub(crate) fn confirm_cli(args: &[String]) -> i32 {
    let wait = match args {
        [] => owner_dialog::WAIT_SECS,
        [flag, secs] if flag == "--wait" => match secs.parse::<u64>() {
            Ok(s) => s,
            Err(_) => {
                eprintln!("usage: unbrowse-node confirm [--wait <seconds>]");
                return 2;
            }
        },
        _ => {
            eprintln!("usage: unbrowse-node confirm [--wait <seconds>]");
            return 2;
        }
    };
    match confirm_on_terminal(wait, &|cmd, body| owner_call_within(cmd, body, std::time::Duration::from_secs(owner_dialog::WAIT_SECS + 30))) {
        Ok(said) => {
            println!("{said}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// The questions waiting on the node, answered on this terminal, through `call` (the node's owner door).
fn confirm_on_terminal(wait_secs: u64, call: &dyn Fn(&str, serde_json::Value) -> Result<serde_json::Value, String>) -> Result<String, String> {
    tty::say("")?;
    let started = std::time::Instant::now();
    let waiting: Vec<owner_dialog::Confirmation> = loop {
        let v = call("confirmations", serde_json::json!({}))?;
        let list: Vec<owner_dialog::Confirmation> = serde_json::from_value(v).map_err(|e| e.to_string())?;
        if !list.is_empty() {
            break list;
        }
        if started.elapsed().as_secs() >= wait_secs {
            return Ok("nothing is waiting on the owner's yes".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    };
    let mut said = Vec::new();
    for q in waiting {
        tty::say(&format!("\n{}\n({} seconds left)\n", q.question, q.seconds_left))?;
        loop {
            let typed = tty::read_secret("Type the owner passphrase to allow it, or press Enter to refuse: ")?;
            let passphrase = if typed.is_empty() { serde_json::Value::Null } else { serde_json::Value::String(typed.to_string()) };
            match call("confirm", serde_json::json!({ "id": q.id, "passphrase": passphrase })) {
                Ok(v) => {
                    said.push(v.as_str().unwrap_or("answered").to_string());
                    break;
                }
                Err(e) if e.contains("more tries") => tty::say(&format!("{e}\n"))?,
                Err(e) => {
                    said.push(e);
                    break;
                }
            }
        }
    }
    Ok(said.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use unbrowse_core::load_or_create;

    /// External security review round 3, 2026-11-04. A program running as the owner could set the owner passphrase
    /// itself while none was set (the default), then answer every question the node asks on a terminal. Setting the
    /// first one takes the owner's yes too: the dialog, or with no screen a code shown on the terminal and typed back.
    /// A no, a wrong code, or nothing typed, and no passphrase is set.
    #[test]
    fn setting_the_first_owner_passphrase_takes_the_owners_yes() {
        let home = store::scratch_home("passphrase-first");
        let keys = unbrowse_core::MemoryStore::default();
        load_or_create(&keys).unwrap();
        let words = "an agent's own words";
        owner_dialog::answer_in_test(Some(false));
        tty::test::type_in(&[words, words]);
        assert!(set_passphrase(&keys).is_err(), "the owner said no in the dialog");
        assert!(owner_dialog::passphrase(&keys).unwrap().is_none(), "and none is set");
        owner_dialog::answer_in_test(None);
        tty::test::type_in(&["a guess", words, words]);
        assert!(set_passphrase(&keys).is_err(), "no screen, and not the code the terminal showed");
        tty::test::type_in(&[]);
        assert!(set_passphrase(&keys).is_err(), "no screen and no terminal");
        assert!(owner_dialog::passphrase(&keys).unwrap().is_none(), "still none set");
        assert!(owner_dialog::asked_in_test().iter().all(|q| q.contains("set the owner passphrase")), "{:?}", owner_dialog::asked_in_test());
        owner_dialog::answer_in_test(Some(true));
        tty::test::type_in(&["the owner's own words", "the owner's own words"]);
        assert!(set_passphrase(&keys).unwrap().starts_with("set"), "the owner's yes in the dialog");
        let _ = std::fs::remove_dir_all(home);
    }

    /// `unbrowse-node passphrase` sets the passphrase typed twice on the terminal, sealed with the node's key; changing
    /// it takes the one set now. `unbrowse-node confirm` shows each waiting question there and sends what the owner
    /// types to the node, and Enter alone refuses.
    #[test]
    fn the_owner_sets_the_passphrase_and_answers_on_a_terminal() {
        let home = store::scratch_home("shell-passphrase");
        let keys = unbrowse_core::MemoryStore::default();
        load_or_create(&keys).unwrap();
        // Setting the first one takes the owner's yes: with no screen, the code the terminal shows, typed back.
        tty::test::type_in(&["TESTCODE", "the owner's own words", "the owner's own wordz"]);
        assert!(set_passphrase(&keys).unwrap_err().contains("didn't match"));
        tty::test::type_in(&["TESTCODE", "short", "short"]);
        assert!(set_passphrase(&keys).is_err(), "too short");
        tty::test::type_in(&["TESTCODE", "the owner's own words", "the owner's own words"]);
        assert!(set_passphrase(&keys).unwrap().starts_with("set"));
        let record = owner_dialog::passphrase(&keys).unwrap().expect("kept");
        assert_eq!(record.log_n, unbrowse_core::owner_pass::LOG_N, "at the real cost");
        tty::test::type_in(&["a guess at them"]);
        assert!(set_passphrase(&keys).unwrap_err().contains("isn't the owner passphrase"), "changing it takes the one set now");
        // confirm: what the node lists, answered with what is typed.
        let sent = std::cell::RefCell::new(Vec::new());
        let node = |cmd: &str, body: serde_json::Value| -> Result<serde_json::Value, String> {
            sent.borrow_mut().push((cmd.to_string(), body.clone()));
            match cmd {
                "confirmations" => Ok(serde_json::json!([{ "id": "q1", "question": "Show the phrase?", "seconds_left": 99 }, { "id": "q2", "question": "Export the key?", "seconds_left": 98 }])),
                _ if body["passphrase"] == "typo" => Err("that isn't the owner passphrase: 2 more tries for this question".into()),
                _ if body["passphrase"].is_null() => Ok(serde_json::json!("refused")),
                _ => Ok(serde_json::json!("allowed")),
            }
        };
        tty::test::type_in(&["typo", "the owner's own words", ""]);
        assert_eq!(confirm_on_terminal(0, &node).unwrap(), "allowed\nrefused");
        let sent = sent.into_inner();
        assert_eq!(sent.iter().filter(|(c, _)| c == "confirm").map(|(_, b)| b["id"].as_str().unwrap().to_string()).collect::<Vec<_>>(), ["q1", "q1", "q2"]);
        assert!(tty::test::said().iter().any(|t| t.contains("Export the key?")));
        let _ = std::fs::remove_dir_all(home);
    }
}
