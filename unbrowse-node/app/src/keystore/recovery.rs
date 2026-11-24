//! The root key brought back and taken away: the recovery phrase, a restore from its words, an encrypted backup
//! written and read, and the checks that nothing made under the old key is left behind.

use serde::Serialize;
use unbrowse_core::{FileStore, KeyStore, KeychainStore};

use crate::sync::Shared;
use crate::{agents, keystore, open_identity, passkey, store, vault, DEV, St};

/// The node's recovery phrase, for the owner to write down and keep off this machine: 12 seed words for a node made
/// from them, which open this node's wallet in any wallet app, or 24 words for an older node, which bring back this
/// node only (its wallet goes into a wallet app through `wallet export`). The word count says which. Shown in the
/// window on the owner's ask; no agent can ask for it, and the shell never prints it.
pub(crate) fn phrase(node: St) -> Result<String, String> {
    let phrase = unbrowse_core::recovery::phrase(node.key()?).map_err(|e| e.to_string())?;
    log_key_event(match phrase {
        unbrowse_core::recovery::Phrase::Seed(_) => "Showed the recovery phrase (12 seed words)",
        unbrowse_core::recovery::Phrase::Key(_) => "Showed the recovery phrase (24 words of an older key)",
    });
    Ok(phrase.words().to_string())
}

#[derive(Serialize)]
pub(crate) struct RestoreView {
    pub(crate) address: String,
    /// The address of the key the restore replaced, now kept in the Keychain under its own name.
    pub(crate) previous: Option<String>,
}

/// Brings back the root key its words make: 12 seed words, or an older node's 24 words. The key it replaces is kept
/// in the Keychain first.
pub(crate) fn restore(node: St, words: String) -> Result<RestoreView, String> {
    let keys = node.key()?;
    let done = restore_root(keys, &words)?;
    *node.identity.writing() = Some(open_identity(keys));
    Ok(done)
}

/// Where a restore keeps the key it replaces: beside the root key, in the Keychain or in a file only its owner reads.
pub(crate) fn aside(previous: &unbrowse_core::Address) -> Result<Box<dyn KeyStore>, unbrowse_core::RecoveryError> {
    if keystore::in_file() {
        let dir = if DEV { store::home().join("devnet") } else { store::home() };
        return Ok(Box::new(FileStore::new(dir.join(format!("root.key.replaced.{previous}")), None)));
    }
    Ok(Box::new(KeychainStore::new(keystore::KEYCHAIN_SERVICE, &keystore::replaced_account(&keystore::account(), &previous.to_string()))?))
}

fn restored(done: unbrowse_core::Restored) -> RestoreView {
    match done {
        unbrowse_core::Restored::Same(a) => RestoreView { address: a.to_checksum(), previous: None },
        unbrowse_core::Restored::Replaced { address, previous } => RestoreView { address: address.to_checksum(), previous: Some(previous.to_checksum()) },
    }
}

/// What this home made under its root key and can't have under another, said for the owner. Each of these is derived
/// from or sealed under that key, or signed by it, so a different key doesn't bring them over: it leaves them behind,
/// reading wrong rather than gone. Agent keys aren't among them: each follows the root key (`agents::rekey`), and costs
/// only a new token, so a new install, restoring its owner's key before it has done anything, has none of this.
pub(crate) fn made_under_this_key(derived: usize, sealed: usize, passkeys: usize, listed: usize) -> Vec<String> {
    let said = |n: usize, one: &str, many: &str| match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {many}")),
    };
    [
        said(derived, "login whose password is made from the key", "logins whose passwords are made from the key"),
        said(sealed, "secret sealed under the key", "secrets sealed under the key"),
        said(passkeys, "passkey sealed under the key", "passkeys sealed under the key"),
        said(listed, "route listed under the key", "routes listed under the key"),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Refuses to put `key` in place of a different root key in a home with anything made under the one there: the logins
/// would give other passwords, passkeys and sealed secrets would stop opening, and the node would go on naming the old
/// identity and listings. It fails closed, with nothing changed: the data matters more than the restore, and a home with
/// none of it, or the same key, goes on. The old key is kept aside by a restore, but that is no way back for what the
/// node wrote after it.
pub(crate) fn no_data_left_behind(keys: &dyn KeyStore, key: &[u8; 32]) -> Result<(), String> {
    let current = keys.get().map_err(|e| e.to_string())?;
    if current.is_none_or(|c| c.as_slice() == key.as_slice()) {
        return Ok(());
    }
    let listed = store::load_routes().iter().filter(|r| r.listing.as_ref().is_some_and(|l| l.live)).count();
    let tied = made_under_this_key(vault::list().iter().filter(|l| l.kind == "derived").count(), vault::sealed_count(!keystore::in_file()), passkey::list().len(), listed);
    if tied.is_empty() {
        return Ok(());
    }
    Err(format!(
        "nothing was changed: this is a different key from the one this node runs on, and this node holds {} that would stop working under it. To use that key, stop the node and move its folder ({}) aside, then restore it into a new one",
        tied.join(", "),
        store::home().display()
    ))
}

/// A different key is in place, in a home with nothing made under the old one (`no_data_left_behind`): what the node
/// keeps naming the old key goes by the new one, or is dropped. An agent's token is made from the root key, so a token
/// handed out before stops opening the node: the owner is told, not left to find out from an agent that stopped.
fn after_new_key(keys: &dyn KeyStore, view: &RestoreView) {
    if view.previous.is_some() {
        if let Err(e) = agents::rekey(keys) {
            eprintln!("restoring: the node's agent keys: {e}");
        }
        if agents::list().iter().any(|a| !a.revoked) {
            log_key_event("The node's agents need new tokens: those made under the old key no longer open it (`unbrowse connect`, or `unbrowse-node agent token`)");
        }
    }
}

pub(crate) fn restore_root(keys: &dyn KeyStore, words: &str) -> Result<RestoreView, String> {
    no_data_left_behind(keys, &unbrowse_core::recovery::key_of(words).map_err(|e| e.to_string())?.key)?;
    let view = restored(unbrowse_core::recovery::restore(keys, aside, words).map_err(|e| e.to_string())?);
    after_new_key(keys, &view);
    log_key_event(&match &view.previous {
        Some(p) => format!("Restored the root key from its recovery phrase; the key for {p} is kept beside it"),
        None => "Checked the recovery phrase: it is this node's key".into(),
    });
    Ok(view)
}

#[derive(Serialize)]
pub(crate) struct BackupView {
    /// The address the backup holds: this node's own wallet.
    pub(crate) address: String,
    /// The backup itself, an Ethereum keystore file (JSON), encrypted under the owner's passphrase.
    pub(crate) backup: String,
}

/// An encrypted backup of the node's key (spec §76.1 item 1.4): the root key, which is the node's wallet with its
/// identity, deposit, route coins and earnings, under the owner's passphrase, as an Ethereum keystore file that also opens in
/// any wallet that imports one. Shown to the owner only: no agent can ask for it.
pub(crate) fn export_backup(node: St, passphrase: String) -> Result<BackupView, String> {
    let root = unbrowse_core::RootKey::load(node.key()?).map_err(|e| e.to_string())?;
    let v = export_root(&root, &passphrase)?;
    log_key_event("Exported an encrypted backup of the node's key");
    Ok(v)
}

pub(crate) fn export_root(root: &unbrowse_core::RootKey, passphrase: &str) -> Result<BackupView, String> {
    let backup = unbrowse_core::backup::export(root, passphrase).map_err(|e| e.to_string())?;
    Ok(BackupView { address: root.address().to_checksum(), backup })
}

/// Brings back the key an encrypted backup holds, on this machine or a new one, keeping the key it replaces. The node
/// is that node from here: its wallet, identity, deposit and agent keys. Its owner signs in again, since a sign-in names
/// the key it was made for.
pub(crate) fn import_backup(node: St, backup: String, passphrase: String) -> Result<RestoreView, String> {
    let keys = node.key()?;
    let done = import_root(keys, &backup, &passphrase)?;
    *node.identity.writing() = Some(open_identity(keys));
    Ok(done)
}

pub(crate) fn import_root(keys: &dyn KeyStore, backup: &str, passphrase: &str) -> Result<RestoreView, String> {
    let key = unbrowse_core::backup::key_of(backup, passphrase).map_err(|e| e.to_string())?;
    no_data_left_behind(keys, &key)?;
    let view = restored(unbrowse_core::recovery::restore_key(keys, aside, &key).map_err(|e| e.to_string())?);
    after_new_key(keys, &view);
    log_key_event(&match &view.previous {
        Some(p) => format!("Restored the node's key from its backup; the key for {p} is kept beside it"),
        None => "Restored the node's key from its backup".into(),
    });
    Ok(view)
}

pub(crate) fn log_key_event(what: &str) {
    store::log_activity(&store::Activity {
        at: store::now(),
        who: "You".into(),
        site: String::new(),
        what: what.into(),
        kind: "wallet".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note: None,
    });
}
