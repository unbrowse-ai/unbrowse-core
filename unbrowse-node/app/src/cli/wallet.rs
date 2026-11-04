//! `unbrowse-node wallet …`: the node's address, its seed words and key backups, and copying to the clipboard.


use unbrowse_core::{load_or_create, KeyStore};

use crate::node::root_store;
use crate::owner::keys::{export_root, import_root, log_key_event, restore_root, RestoreView};
use crate::{chain, link, chain::rpc};

pub(crate) const WALLET_USAGE: &str = "usage: unbrowse-node wallet [--copy]           this node's address, its owner, network and gas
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
/// Run it with the node stopped: a running node keeps the key it started with until it restarts.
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
    match root_store().and_then(|keys| restore_root(keys.as_ref(), &words)) {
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

/// `wallet export <file>` and `wallet import <file>`, from a shell, with the node stopped for an import (a running node
/// keeps the key it started with until it restarts). The passphrase is the first line on stdin, so it is never an
/// argument a shell's history keeps. An export never writes over a file, and only its owner can read what it writes.
pub(crate) fn backup_cli(export: bool, file: &str) -> i32 {
    eprintln!("{}", if export { "the backup's passphrase (at least 10 characters), then Enter:" } else { "the backup's passphrase, then Enter:" });
    let mut line = zeroize::Zeroizing::new(String::new());
    if let Err(e) = std::io::stdin().read_line(&mut line) {
        eprintln!("couldn't read the passphrase from stdin: {e}");
        return 1;
    }
    let pass = line.trim_end_matches(['\n', '\r']);
    let path = std::path::Path::new(file);
    let done = root_store().and_then(|keys| {
        if export {
            if root_address(keys.as_ref())?.is_none() {
                return Err("this node has no key yet: start it once (`unbrowse-node` or the app) and it makes one".into());
            }
            let root = unbrowse_core::RootKey::load(keys.as_ref()).map_err(|e| e.to_string())?;
            let v = export_root(&root, pass)?;
            create_private(path, v.backup.as_bytes())?;
            log_key_event("Exported an encrypted backup of the node's key");
            Ok(format!("wrote an encrypted backup of {} to {file}: keep it, and its passphrase, off this machine", v.address))
        } else {
            let backup = std::fs::read_to_string(path).map_err(|e| format!("{file}: {e}"))?;
            Ok(match import_root(keys.as_ref(), &backup, pass)? {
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

/// Writes a new file only its owner can read; one already there is never written over.
pub(crate) fn create_private(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let mut f = o.open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(bytes).map_err(|e| e.to_string())
}

/// The address of the root key in `keys`, if it has one: read, never made, so a look at the address never creates a
/// key. Nothing of the key leaves this function but its address.
pub(crate) fn root_address(keys: &dyn KeyStore) -> Result<Option<String>, String> {
    if keys.get().map_err(|e| e.to_string())?.is_none() {
        return Ok(None);
    }
    let id = load_or_create(keys).map_err(|e| e.to_string())?;
    Ok(Some(id.address.to_checksum()))
}

/// `wallet` and `wallet address` (`wallet_cli`).
pub(crate) fn wallet_show(bare: bool, copy: bool) -> i32 {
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
pub(crate) fn copy_to_clipboard(text: &str) -> Result<&'static str, String> {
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

