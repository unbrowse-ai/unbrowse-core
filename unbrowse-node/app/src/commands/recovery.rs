//! The owner's commands over the root key: its recovery phrase and its encrypted backup, shown and restored.

use crate::node::St;
use crate::rekey::{RestoreView, restore_root, BackupView, export_root, import_root, log_key_event};
use crate::rootkey::open_identity;
use crate::sync::Shared;

/// The node's recovery phrase, for the owner to write down and keep off this machine: 12 seed words for a node made
/// from them, which open this node's wallet in any wallet app, or 24 words for an older node, which bring back this
/// node only (its wallet goes into a wallet app through `wallet export`). The word count says which. Shown in the
/// window on the owner's ask; no agent can ask for it, and the shell never prints it.
pub(crate) fn wallet_phrase(node: St) -> Result<String, String> {
    let phrase = unbrowse_core::recovery::phrase(node.key()?).map_err(|e| e.to_string())?;
    log_key_event(match phrase {
        unbrowse_core::recovery::Phrase::Seed(_) => "Showed the recovery phrase (12 seed words)",
        unbrowse_core::recovery::Phrase::Key(_) => "Showed the recovery phrase (24 words of an older key)",
    });
    Ok(phrase.words().to_string())
}

/// Brings back the root key its words make: 12 seed words, or an older node's 24 words. The key it replaces is kept
/// in the Keychain first.
pub(crate) fn wallet_restore(node: St, words: String) -> Result<RestoreView, String> {
    let keys = node.key()?;
    let done = restore_root(keys, &words)?;
    *node.identity.writing() = Some(open_identity(keys));
    Ok(done)
}

/// An encrypted backup of the node's key (spec §76.1 item 1.4): the root key, which is the node's wallet with its
/// identity, deposit, stake and earnings, under the owner's passphrase, as an Ethereum keystore file that also opens in
/// any wallet that imports one. Shown to the owner only: no agent can ask for it.
pub(crate) fn wallet_export(node: St, passphrase: String) -> Result<BackupView, String> {
    let root = unbrowse_core::RootKey::load(node.key()?).map_err(|e| e.to_string())?;
    let v = export_root(&root, &passphrase)?;
    log_key_event("Exported an encrypted backup of the node's key");
    Ok(v)
}

/// Brings back the key an encrypted backup holds, on this machine or a new one, keeping the key it replaces. The node
/// is that node from here: its wallet, identity, deposit and agent keys. Its owner signs in again, since a sign-in names
/// the key it was made for.
pub(crate) fn wallet_import(node: St, backup: String, passphrase: String) -> Result<RestoreView, String> {
    let keys = node.key()?;
    let done = import_root(keys, &backup, &passphrase)?;
    *node.identity.writing() = Some(open_identity(keys));
    Ok(done)
}
