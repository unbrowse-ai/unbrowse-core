//! The owner's commands on what the node keeps secret: the vault's logins, the root key's seed words, its backup and
//! its restore, and the browser a passkey command acts in.

use serde::Serialize;
use unbrowse_core::{FileStore, KeyStore, KeychainStore};

use crate::sync::Shared;
use crate::node::{open_identity, root_in_file, vault_keep, DEV, KEYCHAIN_ACCOUNT, KEYCHAIN_SERVICE, St};
use crate::{applinks, passkey, store, vault};

pub(crate) fn vault_list() -> Vec<vault::Login> {
    vault::list()
}

/// The vault's store for the window's commands, with the node's key once the Keychain has handed it over.
pub(crate) fn node_vault(node: St) -> Result<vault::Keep, String> {
    vault_keep(node.key().map(|k| k as &dyn KeyStore))
}

/// The window's import. A login saved in an app asks the web which site it belongs to, off the node's async threads.
pub(crate) async fn vault_import(node: St<'_>, text: String) -> Result<vault::Imported, String> {
    let keep = node_vault(node)?;
    tokio::task::spawn_blocking(move || {
        let mut apps = applinks::AppSites::new();
        vault::import(&keep, &text, "You", &mut |a| apps.site(a))
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(crate) fn vault_add(node: St, site: String, account: String, kind: String, password: Option<String>) -> Result<vault::Login, String> {
    vault::add(&node_vault(node)?, &site, &account, &kind, password.as_deref(), "You")
}

pub(crate) fn vault_remove(node: St, site: String, account: String) -> Result<(), String> {
    vault::remove(&node_vault(node)?, &site, &account)
}

pub(crate) fn vault_reveal(node: St, site: String, account: String) -> Result<String, String> {
    vault::reveal(&node_vault(node)?, node.key()?, &site, &account)
}

pub(crate) fn vault_rotate(site: String, account: String) -> Result<vault::Login, String> {
    vault::rotate(&site, &account)
}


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

#[derive(Serialize)]
pub(crate) struct RestoreView {
    pub(crate) address: String,
    /// The address of the key the restore replaced, now kept in the Keychain under its own name.
    pub(crate) previous: Option<String>,
}

/// Brings back the root key its words make: 12 seed words, or an older node's 24 words. The key it replaces is kept
/// in the Keychain first.
pub(crate) fn wallet_restore(node: St, words: String) -> Result<RestoreView, String> {
    let keys = node.key()?;
    let done = restore_root(keys, &words)?;
    *node.identity.writing() = Some(open_identity(keys));
    Ok(done)
}

/// Where a restore keeps the key it replaces: beside the root key, in the Keychain or in a file only its owner reads.
pub(crate) fn aside(previous: &unbrowse_core::Address) -> Result<Box<dyn KeyStore>, unbrowse_core::RecoveryError> {
    if root_in_file() {
        let dir = if DEV { store::home().join("devnet") } else { store::home() };
        return Ok(Box::new(FileStore::new(dir.join(format!("root.key.replaced.{previous}")), None)));
    }
    Ok(Box::new(KeychainStore::new(KEYCHAIN_SERVICE, &format!("{KEYCHAIN_ACCOUNT}.replaced.{previous}"))?))
}

pub(crate) fn restored(done: unbrowse_core::Restored) -> RestoreView {
    match done {
        unbrowse_core::Restored::Same(a) => RestoreView { address: a.to_checksum(), previous: None },
        unbrowse_core::Restored::Replaced { address, previous } => RestoreView { address: address.to_checksum(), previous: Some(previous.to_checksum()) },
    }
}

pub(crate) fn restore_root(keys: &dyn KeyStore, words: &str) -> Result<RestoreView, String> {
    let view = restored(unbrowse_core::recovery::restore(keys, aside, words).map_err(|e| e.to_string())?);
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
/// identity, deposit, bond and earnings, under the owner's passphrase, as an Ethereum keystore file that also opens in
/// any wallet that imports one. Shown to the owner only: no agent can ask for it.
pub(crate) fn wallet_export(node: St, passphrase: String) -> Result<BackupView, String> {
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
pub(crate) fn wallet_import(node: St, backup: String, passphrase: String) -> Result<RestoreView, String> {
    let keys = node.key()?;
    let done = import_root(keys, &backup, &passphrase)?;
    *node.identity.writing() = Some(open_identity(keys));
    Ok(done)
}

pub(crate) fn import_root(keys: &dyn KeyStore, backup: &str, passphrase: &str) -> Result<RestoreView, String> {
    let key = unbrowse_core::backup::key_of(backup, passphrase).map_err(|e| e.to_string())?;
    let view = restored(unbrowse_core::recovery::restore_key(keys, aside, &key).map_err(|e| e.to_string())?);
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

/// The browser a passkey command acts in: the node's own for the site, or a DevTools address the owner named.
pub(crate) fn passkey_browser(cdp: Option<String>) -> passkey::Browser {
    match cdp.filter(|c| !c.trim().is_empty()) {
        Some(c) => passkey::Browser::At(c),
        None => passkey::Browser::Node,
    }
}

#[cfg(test)]
mod tests {
    use unbrowse_core::{load_or_create, FileStore, KeyStore};

    use super::*;
    use crate::cli::wallet::write_private;
    use crate::store;

    /// A backup exported on one machine restores on another (a second data dir): the same address, agent keys and
    /// derived passwords. Into a node that already has a key, the key it replaces is kept beside the root key, never
    /// dropped; a wrong passphrase changes nothing; an export never writes over a file.
    #[test]
    fn a_key_backup_restores_the_same_node_on_a_new_machine() {
        let pass = ["backup ", "pass", "phrase"].concat();
        let old_home = store::scratch_home("backup-from");
        let from = unbrowse_core::MemoryStore::default();
        load_or_create(&from).unwrap();
        let root = unbrowse_core::RootKey::load(&from).unwrap();
        let v = export_root(&root, &pass).unwrap();
        assert_eq!(v.address, root.address().to_checksum());
        let file = old_home.join("node.backup.json");
        write_private(&file, v.backup.as_bytes()).unwrap();
        assert!(write_private(&file, b"{}").is_err(), "an export never writes over a file");
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions()) & 0o777, 0o600);

        // A new machine: a fresh data dir and a key store with nothing in it.
        let _new_home = store::scratch_home("backup-to");
        let to = unbrowse_core::MemoryStore::default();
        let backup = std::fs::read_to_string(&file).unwrap();
        assert!(import_root(&to, &backup, "not the passphrase").is_err());
        assert!(to.get().unwrap().is_none(), "a wrong passphrase changes nothing");
        let done = import_root(&to, &backup, &pass).unwrap();
        assert_eq!((done.address.as_str(), done.previous.as_deref()), (v.address.as_str(), None));
        let back = unbrowse_core::RootKey::load(&to).unwrap();
        assert_eq!(back.agent(0).api_token(), root.agent(0).api_token());
        assert_eq!(*back.password("example.com", 0, 20), *root.password("example.com", 0, 20));

        // Into a node that has a key of its own: that key is kept beside the root key first.
        let other = unbrowse_core::MemoryStore::default();
        let theirs = load_or_create(&other).unwrap().address.to_checksum();
        let done = import_root(&other, &backup, &pass).unwrap();
        assert_eq!(done.previous.as_deref(), Some(theirs.as_str()));
        let kept = FileStore::new(store::home().join("devnet").join(format!("root.key.replaced.{theirs}")), None);
        assert_eq!(kept.get().unwrap().map(|k| unbrowse_core::backup::address_of(&k[..].try_into().unwrap()).unwrap().to_checksum()), Some(theirs));
        assert!(kept.seed().unwrap().is_some(), "the replaced key's seed words are kept beside it");
        assert!(other.seed().unwrap().is_none(), "a backup's key comes with no seed words");
    }

    /// 12 seed words restore the address any wallet app opens with them, over an older node's key, which is kept
    /// beside the root key; the node then shows those 12 words. An older node's 24 words still bring it back.
    #[test]
    fn twelve_seed_words_restore_the_wallet_any_wallet_app_opens() {
        let _home = store::scratch_home("seed-words");
        let keys = unbrowse_core::MemoryStore::default();
        keys.set(&[0x11; 32]).unwrap();
        let older = load_or_create(&keys).unwrap().address.to_checksum();
        let older_words = zeroize::Zeroizing::new(unbrowse_core::recovery::phrase(&keys).unwrap().words().to_string());
        assert_eq!(older_words.split(' ').count(), 24, "an older node shows its 24 words");

        let test_words = "test test test test test test test test test test test junk";
        let done = restore_root(&keys, test_words).unwrap();
        assert_eq!((done.address.as_str(), done.previous.as_deref()), ("0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266", Some(older.as_str())));
        assert_eq!(unbrowse_core::recovery::phrase(&keys).unwrap().words(), test_words);

        let done = restore_root(&keys, &older_words).unwrap();
        assert_eq!(done.address, older);
        assert_eq!(unbrowse_core::recovery::phrase(&keys).unwrap().words(), older_words.as_str());
        let e = restore_root(&keys, "test test test test test test test test test test junk").err().unwrap();
        assert!(e.contains("12 words") && e.contains("24 words") && e.contains("this is 11"), "{e}");
    }
}
