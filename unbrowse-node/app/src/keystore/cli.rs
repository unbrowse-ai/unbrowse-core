//! `unbrowse-node wallet …` from a shell: this node's address, owner and gas, and its key restored, backed up or
//! brought in, each on the owner's yes.

use unbrowse_core::KeyStore;

use crate::{chain, keystore, link, owner_client, owner_dialog, rpc, store};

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
pub(crate) fn run(args: &[String]) -> i32 {
    let (copy, rest): (Vec<&String>, Vec<&String>) = args.iter().partition(|a| *a == "--copy");
    let copy = !copy.is_empty();
    match rest.iter().map(|s| s.as_str()).collect::<Vec<_>>()[..] {
        [] => return show(false, copy),
        ["address"] => return show(true, copy),
        ["export", file] if !copy => return backup(true, file),
        ["import", file] if !copy => return backup(false, file),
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
    match no_node_holds_the_key().and_then(|()| keystore::root()).and_then(|keys| restore_from_shell(keys.as_ref(), keystore::in_file(), &words)) {
        Ok(keystore::recovery::RestoreView { address, previous: Some(p) }) => {
            println!("restored {address}; the key for {p} is kept in the Keychain");
            0
        }
        Ok(keystore::recovery::RestoreView { address, previous: None }) => {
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
/// out only on the owner's yes in the node's own dialog, like `wallet_export`. A key kept in a file (`keystore::in_file`)
/// is open to this user's programs already, and the dialog would guard nothing.
pub(crate) fn shell_export_allowed(keys: &dyn KeyStore, key_in_file: bool) -> Result<(), String> {
    owner_dialog::yes_from_shell(keys, key_in_file, "Something on this computer is asking Unbrowse to write a backup of this node's key, which opens its wallet, to a file. Allow it only if you ran `unbrowse-node wallet export` yourself just now.")
}

/// A shell replaces the node's key only while no node runs here: a running node holds the key it read from the system's
/// keystore from the first read of the run (`vault.unlock-once`), and would go on signing and sealing with the one
/// replaced. A key in a file is read from the file each time, so nothing holds it.
pub(crate) fn no_node_holds_the_key() -> Result<(), String> {
    if !keystore::in_file() && owner_client::listening(store::api_port()) {
        return Err("the node is running here, and holds its key until it stops: stop it first (quit the app, or stop its service), then run this again".into());
    }
    Ok(())
}

/// `wallet restore`, from a shell: the key the words make, in the node's key's place, on the owner's yes.
pub(crate) fn restore_from_shell(keys: &dyn KeyStore, key_in_file: bool, words: &str) -> Result<keystore::recovery::RestoreView, String> {
    owner_dialog::yes_from_shell(keys, key_in_file, "Something on this computer is asking Unbrowse to replace this node's key with the one some recovery words make: the node would then earn and pay as that key. Allow it only if you ran `unbrowse-node wallet restore` yourself just now.")?;
    keystore::recovery::restore_root(keys, words)
}

/// `wallet import <file>`, from a shell: the key in a backup, in the node's key's place, on the owner's yes.
pub(crate) fn import_from_shell(keys: &dyn KeyStore, key_in_file: bool, backup: &str, passphrase: &str) -> Result<keystore::recovery::RestoreView, String> {
    owner_dialog::yes_from_shell(keys, key_in_file, "Something on this computer is asking Unbrowse to replace this node's key with the one in a backup: the node would then earn and pay as that key. Allow it only if you ran `unbrowse-node wallet import` yourself just now.")?;
    keystore::recovery::import_root(keys, backup, passphrase)
}

/// `wallet export <file>` and `wallet import <file>`, from a shell. An import into a running node's store acts as a
/// `wallet restore` does (`run`). The passphrase is the first line on stdin, so it is never an
/// argument a shell's history keeps. An export never writes over a file, and only its owner can read what it writes.
fn backup(export: bool, file: &str) -> i32 {
    eprintln!("{}", if export { "the backup's passphrase (at least 10 characters), then Enter:" } else { "the backup's passphrase, then Enter:" });
    let mut line = zeroize::Zeroizing::new(String::new());
    if let Err(e) = std::io::stdin().read_line(&mut line) {
        eprintln!("couldn't read the passphrase from stdin: {e}");
        return 1;
    }
    let pass = line.trim_end_matches(['\n', '\r']);
    let path = std::path::Path::new(file);
    if export {
        if let Err(e) = keystore::root().and_then(|keys| shell_export_allowed(keys.as_ref(), keystore::in_file())) {
            eprintln!("{e}");
            return 1;
        }
    }
    let done = keystore::root().and_then(|keys| {
        if export {
            if root_address(keys.as_ref())?.is_none() {
                return Err("this node has no key yet: start it once (`unbrowse-node` or the app) and it makes one".into());
            }
            let root = unbrowse_core::RootKey::load(keys.as_ref()).map_err(|e| e.to_string())?;
            let v = keystore::recovery::export_root(&root, pass)?;
            unbrowse_files::private::create_new(path, v.backup.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
            keystore::recovery::log_key_event("Exported an encrypted backup of the node's key");
            Ok(format!("wrote an encrypted backup of {} to {file}: keep it, and its passphrase, off this machine", v.address))
        } else {
            no_node_holds_the_key()?;
            let backup = std::fs::read_to_string(path).map_err(|e| format!("{file}: {e}"))?;
            Ok(match import_from_shell(keys.as_ref(), keystore::in_file(), &backup, pass)? {
                keystore::recovery::RestoreView { address, previous: Some(p) } => format!("restored {address}; the key for {p} is kept beside it. Sign in again: a sign-in names the key it was made for"),
                keystore::recovery::RestoreView { address, previous: None } => format!("restored {address}"),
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

/// The address of the root key in `keys`, if it has one: read, never made, so a look at the address never creates a
/// key. Nothing of the key leaves this function but its address.
pub(crate) fn root_address(keys: &dyn KeyStore) -> Result<Option<String>, String> {
    if keys.get().map_err(|e| e.to_string())?.is_none() {
        return Ok(None);
    }
    let id = keystore::first_key(keys)?;
    Ok(Some(id.address.to_checksum()))
}

/// `wallet` and `wallet address` (`run`).
pub(crate) fn show(bare: bool, copy: bool) -> i32 {
    let me = match keystore::root().and_then(|k| root_address(k.as_ref())) {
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
pub(crate) fn wallet_lines(me: &str) -> Vec<String> {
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

/// Puts `text` on the clipboard with the system's own tool: pbcopy on macOS, wl-copy or xclip on Linux, clip on
/// Windows. Which tool did it, or why none could.
fn copy_to_clipboard(text: &str) -> Result<&'static str, String> {
    let tools: &[(&'static str, &[&str])] = if cfg!(target_os = "macos") {
        &[("pbcopy", &[])]
    } else if cfg!(windows) {
        &[("clip", &[])]
    } else {
        &[("wl-copy", &[]), ("xclip", &["-selection", "clipboard"])]
    };
    copy_with(tools, text)
}

pub(crate) fn copy_with(tools: &[(&'static str, &[&str])], text: &str) -> Result<&'static str, String> {
    use std::io::Write;
    for (tool, args) in tools {
        let Ok(mut child) = std::process::Command::new(tool).args(*args).stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() else {
            continue;
        };
        let wrote = child.stdin.take().map(|mut i| i.write_all(text.as_bytes()));
        if matches!(wrote, Some(Ok(()))) && child.wait().is_ok_and(|s| s.success()) {
            return Ok(tool);
        }
    }
    Err(format!("no clipboard tool found (tried {})", tools.iter().map(|(t, _)| *t).collect::<Vec<_>>().join(", ")))
}
