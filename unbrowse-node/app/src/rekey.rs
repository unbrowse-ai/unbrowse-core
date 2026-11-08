//! Putting another root key in place of this one (its recovery phrase, an encrypted backup) and writing one out, never
//! leaving behind what the old key made.

use serde::Serialize;
use unbrowse_core::{FileStore, KeyStore, KeychainStore};

use crate::DEV;
use crate::rootkey::{KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT, root_in_file};
use crate::{agents, passkey, store, vault};

#[derive(Serialize)]
pub(crate) struct RestoreView {
    pub(crate) address: String,
    /// The address of the key the restore replaced, now kept in the Keychain under its own name.
    pub(crate) previous: Option<String>,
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

/// What this home made under its root key and can't have under another, said for the owner. Each of these is derived
/// from or sealed under that key, or signed by it, so a different key doesn't bring them over: it leaves them behind,
/// reading wrong rather than gone. Agent keys aren't among them: each follows the root key (`agents::rekey`), and costs
/// only a new token, so a new install, restoring its owner's key before it has done anything, has none of this.
fn made_under_this_key(derived: usize, sealed: usize, passkeys: usize, listed: usize) -> Vec<String> {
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
fn no_data_left_behind(keys: &dyn KeyStore, key: &[u8; 32]) -> Result<(), String> {
    let current = keys.get().map_err(|e| e.to_string())?;
    if current.is_none_or(|c| c.as_slice() == key.as_slice()) {
        return Ok(());
    }
    let listed = store::load_routes().iter().filter(|r| r.listing.as_ref().is_some_and(|l| l.live)).count();
    let tied = made_under_this_key(vault::list().iter().filter(|l| l.kind == "derived").count(), vault::sealed_count(), passkey::list().len(), listed);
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

// ---- the encrypted backup ----

#[derive(Serialize)]
pub(crate) struct BackupView {
    /// The address the backup holds: this node's own wallet.
    pub(crate) address: String,
    /// The backup itself, an Ethereum keystore file (JSON), encrypted under the owner's passphrase.
    pub(crate) backup: String,
}

pub(crate) fn export_root(root: &unbrowse_core::RootKey, passphrase: &str) -> Result<BackupView, String> {
    let backup = unbrowse_core::backup::export(root, passphrase).map_err(|e| e.to_string())?;
    Ok(BackupView { address: root.address().to_checksum(), backup })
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

#[cfg(test)]
mod tests {
    use super::*;
    use unbrowse_core::load_or_create;
    use crate::rootkey::vault_keep;
    use crate::chain;

    /// A different key never goes in over what the old one made: nothing changes, and the owner is told what is at stake.
    #[test]
    fn a_different_key_is_refused_while_the_home_holds_what_the_old_one_made() {
        store::scratch_home("restore-keeps-the-data");
        let keys = unbrowse_core::MemoryStore::default();
        unbrowse_core::load_or_create(&keys).unwrap();
        let before = chain::owner_address(&keys).unwrap();
        let other = [7u8; 32];
        assert!(no_data_left_behind(&keys, &other).is_ok(), "a home with nothing in it goes on");
        agents::ensure_first(&keys, 7788).unwrap();
        agents::create(&keys, "mine", 1.0, 30, 7788).unwrap();
        assert!(no_data_left_behind(&keys, &other).is_ok(), "nor does an agent key hold it back: it follows the root key");
        let keep = vault_keep(Ok(&keys as &dyn KeyStore)).unwrap();
        vault::add(&keep, "shop.example", "me", "derived", None, "You").unwrap();
        let why = no_data_left_behind(&keys, &other).unwrap_err();
        assert!(why.contains("nothing was changed") && why.contains("1 login"), "{why}");
        let words = "legal winner thank year wave sausage worth useful legal winner thank yellow";
        assert!(restore_root(&keys, words).err().is_some_and(|e| e.contains("nothing was changed")), "the restore itself refuses");
        let same: [u8; 32] = keys.get().unwrap().unwrap().as_slice().try_into().unwrap();
        assert!(no_data_left_behind(&keys, &same).is_ok(), "the same key loses nothing");
        assert_eq!(chain::owner_address(&keys).unwrap(), before);
    }

    #[test]
    fn what_a_key_holds_is_said_by_what_it_is() {
        assert!(made_under_this_key(0, 0, 0, 0).is_empty());
        let said = made_under_this_key(2, 1, 3, 4).join(", ");
        for part in ["2 logins", "1 secret", "3 passkeys", "4 routes"] {
            assert!(said.contains(part), "{said}");
        }
    }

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
        unbrowse_files::private::create_new(&file, v.backup.as_bytes()).unwrap();
        assert!(unbrowse_files::private::create_new(&file, b"{}").is_err(), "an export never writes over a file");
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
