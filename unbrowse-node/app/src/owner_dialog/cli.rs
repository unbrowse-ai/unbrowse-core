//! `unbrowse-node passphrase …` and `confirm …` from a shell: the owner passphrase and the terminal yes the dialog falls back to.

use crate::{keystore, owner_client, owner_dialog};

/// `unbrowse-node passphrase`: sets the owner passphrase, or changes it, typed on this terminal. A node with no screen
/// to show a dialog on takes it, typed on a terminal (`unbrowse-node confirm`), as the owner's yes for a command that
/// hands out a secret (`owner_dialog`). Changing it takes the one set now. The node keeps only its slow hash, sealed
/// with the root key, so this reads the key from its store (and makes it on a node that has never started).
pub(crate) fn passphrase(args: &[String]) -> i32 {
    if !args.is_empty() {
        eprintln!("usage: unbrowse-node passphrase   set or change the owner passphrase, typed on this terminal");
        return 2;
    }
    match keystore::root().and_then(|keys| owner_dialog::set_passphrase(keys.as_ref())) {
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
    match owner_dialog::confirm_on_terminal(wait, &|cmd, body| owner_client::call_within(cmd, body, std::time::Duration::from_secs(owner_dialog::WAIT_SECS + 30))) {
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
