//! `unbrowse-node wallet`: the node's address, and its key written out or put back from a shell.

use unbrowse_core::KeyStore;

use crate::cli::{shell_owner_yes, copy_to_clipboard};
use crate::rekey::{RestoreView, restore_root, export_root, import_root, log_key_event};
use crate::rootkey::{root_store, root_in_file, root_address};
use crate::{chain, link, rpc};

const WALLET_USAGE: &str = "usage: unbrowse-node wallet [--copy]           this node's address, its owner, network and gas
       unbrowse-node wallet address [--copy]   the address alone, to pipe
       unbrowse-node wallet restore            the 12 or 24 words on stdin (the recovery phrase is shown in the window, never here)
       unbrowse-node wallet export <file>      an encrypted backup of this node's key, under the passphrase on stdin
       unbrowse-node wallet import <file>      the key in that backup, on this machine or a new one; the passphrase on stdin";

/// `unbrowse-node wallet`: this node's own address, the key that signs its writes and pays their gas, read from the
/// root key store with no node running, and never anything secret. `wallet address` prints the address alone, so it
/// pipes; plain `wallet` adds the linked owner wallet, the network and the gas the address holds there (read with a
/// short bound, best effort), and where to get gas when it's short. `--copy` puts the address on the clipboard.
/// `wallet restore`: the root key from its 12 seed words or an older node's 24 words, read from stdin, for a machine
/// where no one opens the window.
/// With a node running it signs as the new key at once, since the key is read where it is kept, and restarts by itself
/// within a minute or so, once no call is under way, so its place on the network follows (`watch_what_it_took`).
pub(crate) fn wallet_cli(args: &[String]) -> i32 {
    let (copy, rest): (Vec<&String>, Vec<&String>) = args.iter().partition(|a| *a == "--copy");
    let copy = !copy.is_empty();
    match rest.iter().map(|s| s.as_str()).collect::<Vec<_>>()[..] {
        [] => return wallet_show(false, copy),
        ["address"] => return wallet_show(true, copy),
        ["export", file] if !copy => return backup_cli(true, file),
        ["import", file] if !copy => return backup_cli(false, file),
        ["restore"] if !copy => {}
        _ => {
            eprintln!("{WALLET_USAGE}");
            return 2;
        }
    }
    let mut words = zeroize::Zeroizing::new(String::new());
    if let Err(e) = std::io::Read::read_to_string(&mut std::io::stdin(), &mut words) {
        eprintln!("couldn't read the words from stdin: {e}");
        return 1;
    }
    match root_store().and_then(|keys| restore_from_shell(keys.as_ref(), root_in_file(), &words)) {
        Ok(RestoreView { address, previous: Some(p) }) => {
            println!("restored {address}; the key for {p} is kept in the Keychain");
            0
        }
        Ok(RestoreView { address, previous: None }) => {
            println!("{address}: that is this node's key already");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// Whether the shell may write a backup of the key: it reads the key from its store with no node and no token, so a
/// key the OS keystore keeps from other programs (the macOS Keychain lets this program read it, and no other) goes
/// out only on the owner's yes in the node's own dialog, like `wallet_export`. A key kept in a file (`root_in_file`)
/// is open to this user's programs already, and the dialog would guard nothing.
fn shell_export_allowed(keys: &dyn KeyStore, key_in_file: bool) -> Result<(), String> {
    shell_owner_yes(keys, key_in_file, "Something on this computer is asking Unbrowse to write a backup of this node's key, which opens its wallet, to a file. Allow it only if you ran `unbrowse-node wallet export` yourself just now.")
}

/// `wallet restore`, from a shell: the key the words make, in the node's key's place, on the owner's yes.
fn restore_from_shell(keys: &dyn KeyStore, key_in_file: bool, words: &str) -> Result<RestoreView, String> {
    shell_owner_yes(keys, key_in_file, "Something on this computer is asking Unbrowse to replace this node's key with the one some recovery words make: the node would then earn and pay as that key. Allow it only if you ran `unbrowse-node wallet restore` yourself just now.")?;
    restore_root(keys, words)
}

/// `wallet import <file>`, from a shell: the key in a backup, in the node's key's place, on the owner's yes.
fn import_from_shell(keys: &dyn KeyStore, key_in_file: bool, backup: &str, passphrase: &str) -> Result<RestoreView, String> {
    shell_owner_yes(keys, key_in_file, "Something on this computer is asking Unbrowse to replace this node's key with the one in a backup: the node would then earn and pay as that key. Allow it only if you ran `unbrowse-node wallet import` yourself just now.")?;
    import_root(keys, backup, passphrase)
}

/// `wallet export <file>` and `wallet import <file>`, from a shell. An import into a running node's store acts as a
/// `wallet restore` does (`wallet_cli`). The passphrase is the first line on stdin, so it is never an
/// argument a shell's history keeps. An export never writes over a file, and only its owner can read what it writes.
fn backup_cli(export: bool, file: &str) -> i32 {
    eprintln!("{}", if export { "the backup's passphrase (at least 10 characters), then Enter:" } else { "the backup's passphrase, then Enter:" });
    let mut line = zeroize::Zeroizing::new(String::new());
    if let Err(e) = std::io::stdin().read_line(&mut line) {
        eprintln!("couldn't read the passphrase from stdin: {e}");
        return 1;
    }
    let pass = line.trim_end_matches(['\n', '\r']);
    let path = std::path::Path::new(file);
    if export {
        if let Err(e) = root_store().and_then(|keys| shell_export_allowed(keys.as_ref(), root_in_file())) {
            eprintln!("{e}");
            return 1;
        }
    }
    let done = root_store().and_then(|keys| {
        if export {
            if root_address(keys.as_ref())?.is_none() {
                return Err("this node has no key yet: start it once (`unbrowse-node` or the app) and it makes one".into());
            }
            let root = unbrowse_core::RootKey::load(keys.as_ref()).map_err(|e| e.to_string())?;
            let v = export_root(&root, pass)?;
            unbrowse_files::private::create_new(path, v.backup.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
            log_key_event("Exported an encrypted backup of the node's key");
            Ok(format!("wrote an encrypted backup of {} to {file}: keep it, and its passphrase, off this machine", v.address))
        } else {
            let backup = std::fs::read_to_string(path).map_err(|e| format!("{file}: {e}"))?;
            Ok(match import_from_shell(keys.as_ref(), root_in_file(), &backup, pass)? {
                RestoreView { address, previous: Some(p) } => format!("restored {address}; the key for {p} is kept beside it. Sign in again: a sign-in names the key it was made for"),
                RestoreView { address, previous: None } => format!("restored {address}"),
            })
        }
    });
    match done {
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

/// `wallet` and `wallet address` (`wallet_cli`).
fn wallet_show(bare: bool, copy: bool) -> i32 {
    let me = match root_store().and_then(|k| root_address(k.as_ref())) {
        Ok(Some(a)) => a,
        Ok(None) => {
            eprintln!("this node has no key yet: start it once (`unbrowse-node` or the app) and it makes one");
            return 1;
        }
        Err(e) => {
            eprintln!("couldn't read this node's key: {e}");
            return 1;
        }
    };
    if bare {
        println!("{me}");
    } else {
        for line in wallet_lines(&me) {
            println!("{line}");
        }
    }
    if copy {
        match copy_to_clipboard(&me) {
            Ok(tool) => eprintln!("copied {me} to the clipboard ({tool})"),
            Err(why) => eprintln!("{why}; copy the address above by hand"),
        }
    }
    0
}

/// What plain `wallet` says, after the address: the linked owner, the network, and the address's gas there.
fn wallet_lines(me: &str) -> Vec<String> {
    let mut out = vec![
        format!("this node's wallet: {me}"),
        "  an Arc wallet made from the node's own key: the node joins the network with it, pays its gas and earns into it,".into(),
        "  with no sign-in. Send USDC on Arc here. `unbrowse-node wallet export` writes it out for another wallet app.".into(),
    ];
    out.push(match link::load(me) {
        Some(l) => format!("linked wallet: {} (withdrawals go there)", l.owner),
        None => "linked wallet: none; the node pays and earns with its own wallet (`unbrowse-node sign-in` links another)".into(),
    });
    let mode = match chain::chosen() {
        Ok(m) => m,
        Err(e) => {
            out.push(format!("network: {e}"));
            return out;
        }
    };
    let (name, rpc) = match &mode {
        chain::Mode::Devnet => ("devnet".to_string(), chain::url()),
        chain::Mode::Live(l) => (l.net.name.to_string(), l.rpc.clone()),
    };
    out.push(format!("network: {name}"));
    let who: alloy::primitives::Address = match me.parse() {
        Ok(a) => a,
        Err(_) => return out,
    };
    let read = async {
        use alloy::providers::Provider;
        let p = rpc::ProviderBuilder::new().connect_http(rpc.clone());
        let have = p.get_balance(who).await.map_err(|e| e.to_string())?;
        let price = crate::chain::gas_price(&p).await?;
        Ok::<_, String>((have, price))
    };
    let got = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())
        .and_then(|rt| rt.block_on(async { tokio::time::timeout(std::time::Duration::from_secs(5), read).await.map_err(|_| "no answer in 5 seconds".to_string()).and_then(|r| r) }));
    match (got, &mode) {
        (Ok((have, price)), mode) => {
            out.push(format!("gas: {} USDC", chain::gas_f(have)));
            let need = alloy::primitives::U256::from(price) * alloy::primitives::U256::from(chain::WRITE_GAS) * alloy::primitives::U256::from(2u64);
            match mode {
                chain::Mode::Live(l) if have < need => out.push(format!("  short of gas: {}; a node that only earns needs about {} USDC once, for its identity", chain::needs_gas(l.net, who, have, need), link::IDENTITY_USDC)),
                chain::Mode::Devnet => out.push("  the devnet tops up its own gas".into()),
                _ => {}
            }
        }
        (Err(e), _) => out.push(format!("gas: couldn't read it from {rpc} ({e})")),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use unbrowse_core::load_or_create;
    use crate::cli::agents::new_agent_key_in;
    use crate::{agents, owner_dialog, store, tty};

    /// External security review round 2, 2026-11-04, item 4. `unbrowse-node wallet export` reads the key from its
    /// store with no node and no token, so another program running as the owner's user could run it: a key the OS
    /// keystore keeps goes out of the shell only on the owner's yes in the node's own dialog.
    #[test]
    fn the_shell_writes_a_backup_of_a_keystore_key_only_on_the_owners_yes() {
        let _home = store::scratch_home("shell-export");
        let keys = unbrowse_core::MemoryStore::default();
        load_or_create(&keys).unwrap();
        owner_dialog::answer_in_test(None);
        assert!(shell_export_allowed(&keys, false).unwrap_err().contains("dialog"), "no screen: no backup");
        owner_dialog::answer_in_test(Some(false));
        assert!(shell_export_allowed(&keys, false).is_err(), "the owner said no");
        owner_dialog::answer_in_test(Some(true));
        assert!(shell_export_allowed(&keys, false).is_ok());
        assert_eq!(owner_dialog::asked_in_test().len(), 3);
        owner_dialog::answer_in_test(None);
        assert!(shell_export_allowed(&keys, true).is_ok(), "a key in a file is this user's to read already");
        assert_eq!(owner_dialog::asked_in_test().len(), 3, "and nothing is asked");
    }

    /// External security review round 3, 2026-11-04. `wallet restore`, `wallet import` and `agent new` change what the
    /// node's key does with no node and no token; with the key in a keystore that keeps it from other programs, each
    /// waits on the owner's yes, as the same commands sent with the owner's token do. No dialog, or a no, and the key is
    /// the one it was and no agent key is made.
    #[test]
    fn the_shell_replaces_the_key_or_makes_an_agent_key_only_on_the_owners_yes() {
        let _home = store::scratch_home("shell-replace");
        let keys = unbrowse_core::MemoryStore::default();
        load_or_create(&keys).unwrap();
        let before = root_address(&keys).unwrap();
        let words = "legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title";
        let other = unbrowse_core::MemoryStore::default();
        load_or_create(&other).unwrap();
        let pass = "a long passphrase here";
        let backup = export_root(&unbrowse_core::RootKey::load(&other).unwrap(), pass).unwrap().backup;
        for answer in [None, Some(false)] {
            owner_dialog::answer_in_test(answer);
            assert!(restore_from_shell(&keys, false, words).is_err(), "restore with {answer:?}");
            assert!(import_from_shell(&keys, false, &backup, pass).is_err(), "import with {answer:?}");
            assert!(new_agent_key_in(&keys, false, "sly", 900.0, 30).is_err(), "agent new with {answer:?}");
        }
        assert_eq!(root_address(&keys).unwrap(), before, "the key is the one it was");
        assert!(agents::list().is_empty(), "no agent key was made");
        let asked = owner_dialog::asked_in_test();
        assert_eq!(asked.len(), 6, "{asked:?}");
        assert!(asked.iter().any(|q| q.contains("\"sly\"") && q.contains("900")), "the question names the key and its cap: {asked:?}");
        owner_dialog::answer_in_test(Some(true));
        assert!(import_from_shell(&keys, false, &backup, pass).is_ok(), "the owner's yes");
        assert_ne!(root_address(&keys).unwrap(), before);
    }

    /// External security review round 2, 2026-11-04, item 4 (Lewis: no screen must not simply mean refused). A shell
    /// with no screen takes the owner passphrase, typed on its own terminal, as the owner's yes for a backup of a
    /// keystore key; a wrong one or none writes nothing, and with no terminal it is refused.
    #[test]
    fn a_shell_with_no_screen_takes_the_owner_passphrase_on_its_terminal() {
        let home = store::scratch_home("shell-no-screen");
        let keys = unbrowse_core::MemoryStore::default();
        load_or_create(&keys).unwrap();
        owner_dialog::answer_in_test(None);
        let owners = "the owner's own words";
        owner_dialog::keep_passphrase(&unbrowse_core::owner_pass::Record::new_with(&unbrowse_core::RootKey::load(&keys).unwrap(), owners, 10).unwrap()).unwrap();
        tty::test::type_in(&[owners]);
        assert!(shell_export_allowed(&keys, false).is_ok(), "the owner's passphrase on the terminal");
        assert!(tty::test::said().iter().any(|t| t.contains("write a backup of this node's key")), "the terminal showed the question");
        tty::test::type_in(&["not them", "nor these", "nor those"]);
        assert!(shell_export_allowed(&keys, false).is_err(), "three wrong ones");
        tty::test::type_in(&[""]);
        assert!(shell_export_allowed(&keys, false).is_err(), "Enter alone refuses");
        tty::test::type_in(&[]);
        assert!(shell_export_allowed(&keys, false).unwrap_err().contains("terminal"), "no terminal: refused");
        let _ = std::fs::remove_dir_all(home);
    }
}
