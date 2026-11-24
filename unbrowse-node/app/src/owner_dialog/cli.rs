//! `unbrowse-node passphrase …` and `confirm …` from a shell: the owner passphrase and the terminal yes the dialog falls back to.

use unbrowse_core::KeyStore;

use crate::{open_identity, owner_call_within, owner_dialog, root_in_file, root_store, tty};

/// `unbrowse-node passphrase`: sets the owner passphrase, or changes it, typed on this terminal. A node with no screen
/// to show a dialog on takes it, typed on a terminal (`unbrowse-node confirm`), as the owner's yes for a command that
/// hands out a secret (`owner_dialog`). Changing it takes the one set now. The node keeps only its slow hash, sealed
/// with the root key, so this reads the key from its store (and makes it on a node that has never started).
pub(crate) fn passphrase(args: &[String]) -> i32 {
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
pub(crate) fn set_passphrase(keys: &dyn KeyStore) -> Result<String, String> {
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
pub(crate) fn confirm(args: &[String]) -> i32 {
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
pub(crate) fn confirm_on_terminal(wait_secs: u64, call: &dyn Fn(&str, serde_json::Value) -> Result<serde_json::Value, String>) -> Result<String, String> {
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
