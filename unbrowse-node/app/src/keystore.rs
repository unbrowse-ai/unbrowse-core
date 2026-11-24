//! Where the node's root key lives (the system's keystore, or a file only this user can read) and which keystore account
//! a home keeps it under. Read once a run and held, so the keystore asks the owner at most once.

use std::sync::Arc;

use unbrowse_core::{load_or_create, FileStore, KeyStore, KeychainStore};

use crate::store;
use crate::sync::Locked;
use crate::DEV;

pub(crate) mod cli;
pub(crate) mod recovery;

pub(crate) const KEYCHAIN_SERVICE: &str = if DEV { "network.unbrowse.node.dev" } else { "network.unbrowse.node" };

pub(crate) const KEYCHAIN_ACCOUNT: &str = "root-key";

/// Holds the first run's lock on this home while the key is made: `first-key.lock`, dropped with the file. Without it,
/// two programs starting for the first time (the node and `unb`, say) each find no key and each make one, and their
/// writes can interleave: the key of one beside the seed words of the other, and one of them running on a key the store
/// no longer holds. A lock that can't be had is no reason to refuse a key, so it is passed over.
fn first_run_lock() -> Option<std::fs::File> {
    let path = store::home().join("first-key.lock");
    std::fs::create_dir_all(store::home()).ok()?;
    let file = std::fs::File::options().create(true).truncate(false).write(true).open(path).ok()?;
    file.lock().ok()?;
    Some(file)
}

/// The root key's identity, making the key on a first run. `load_or_create` looks in the store again once it has the
/// lock, so whoever waited on another's first run takes that key. A key already there needs no lock.
pub(crate) fn first_key(store: &dyn KeyStore) -> Result<unbrowse_core::Identity, String> {
    let _first = matches!(store.get(), Ok(None)).then(first_run_lock);
    load_or_create(store).map_err(|e| e.to_string())
}

/// Where the root key lives: the system's keystore in a release build. A dev build's key is the devnet's test
/// identity, kept in a file only this user can read: the Keychain asks for the login password again after every
/// rebuild of a dev binary, and the first read moves the old Keychain item into the file so the identity stays the
/// same. A Linux machine with no desktop session has no Secret Service to keep the key, so it is kept the same way;
/// once that file exists it is the key, so the identity never moves between the two.
///
/// A file is chosen before a keychain item is made: a home of the node's own (a scratch `UNBROWSE_HOME`, a test's)
/// has no default keychain to make one in, and making one to find that out would refuse a node that never needed it.
pub(crate) fn root() -> Result<Box<dyn KeyStore + Send + Sync>, String> {
    if in_file() {
        let file = if DEV { store::home().join("devnet").join("root.key") } else { store::home().join("root.key") };
        // The old item is taken over only from the owner's own folder: reading it is a convenience, so a keychain
        // that can't be opened here is passed over rather than refusing the file the key is already in.
        let migrate = if takes_keychain_key(&store::home(), &account_home()) {
            match KeychainStore::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT) {
                Ok(keychain) => Some(keychain),
                Err(e) => {
                    eprintln!("unbrowse-node: reading the system's keystore: {e}");
                    None
                }
            }
        } else {
            None
        };
        return Ok(Box::new(FileStore::new(file, migrate)));
    }
    // A node can't always reach the keystore: say what else it can do.
    let hint = keystore_hint(takes_keychain_key(&store::home(), &account_home()));
    // Read once a run and held (`vault.unlock-once`): the system's keystore asks the owner at most once, not on every
    // signature, seal or open. One store a process, so the read that opened the node is the one every later reader
    // has, whichever of them asked for the store.
    static HELD: std::sync::Mutex<std::collections::BTreeMap<String, Arc<unbrowse_core::Remembered<KeychainStore>>>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
    let account = account();
    let mut held = HELD.locked();
    if let Some(store) = held.get(&account) {
        return Ok(Box::new(store.clone()));
    }
    let store = Arc::new(unbrowse_core::Remembered::new(KeychainStore::new(KEYCHAIN_SERVICE, &account).map_err(|e| format!("{e}{hint}"))?));
    held.insert(account, store.clone());
    Ok(Box::new(store))
}

/// What a node that can't reach the system's keystore can do instead. A folder of its own may keep its key in a file
/// when asked. The owner's own folder never does off Linux (a file there could be anyone's), so on a machine with no
/// desktop session (a Windows service, SSH, a hub: Windows 11, 22 Nov 2026) the way is a folder of its own.
pub(crate) fn keystore_hint(the_owners: bool) -> &'static str {
    if the_owners {
        " (on a machine with no desktop session the system's keystore may be out of reach: run the node in a folder of its own with its key in a file, UNBROWSE_HOME=<folder> UNBROWSE_ROOT_KEY_FILE=1)"
    } else {
        " (a node in a folder of its own can keep its key in a file instead: UNBROWSE_ROOT_KEY_FILE=1)"
    }
}

/// This node's keystore account (`keychain_account`), its folder made first: a folder is named as the system resolves
/// it, and one not there yet would be named one way on its first run and another on every run after.
pub(crate) fn account() -> String {
    let home = store::home();
    let _ = unbrowse_files::private::dir_at(&home);
    keychain_account(&home, &account_home())
}

/// Whether a file-kept root key starts from the Keychain's: only in the owner's own data folder. The Keychain item is
/// one per user, not per folder, so a node run in a scratch folder (`UNBROWSE_HOME`) that took it would be the owner's
/// node under a second folder: one identity, two peer keys. It makes a key of its own instead.
pub(crate) fn takes_keychain_key(home: &std::path::Path, user_home: &std::path::Path) -> bool {
    home == user_home.join(".unbrowse")
}

/// Whether the node keeps its root key in a file rather than the system's keystore: a dev build, a node in a folder of
/// its own (a scratch `UNBROWSE_HOME`) that already holds the key's file or whose owner asked for one
/// (`UNBROWSE_ROOT_KEY_FILE=1`), or a Linux machine with the key's file already there or no Secret Service to keep it.
pub(crate) fn in_file() -> bool {
    // Decided once a run: on Linux the answer reads the keystore, and the vault asks on every sign-in. A file is used
    // when one is already there, or when the keystore can't round-trip a secret (it corrupts the key, or is absent) --
    // otherwise the node would write a root key it can never read back, with no way to notice or recover.
    static IN_FILE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *IN_FILE.get_or_init(|| {
        // A folder that isn't the owner's own (`~/.unbrowse`) has a keystore account of its own (`keychain_account`),
        // and may keep its key in itself instead: a machine with no default keychain in that folder refuses the
        // keystore outright. A plain file is a weaker place for a real key, so a release build does that only when
        // asked, or when the file is already there.
        let the_owners = takes_keychain_key(&store::home(), &account_home());
        let asked = std::env::var("UNBROWSE_ROOT_KEY_FILE").is_ok_and(|v| v.trim() == "1");
        let file = store::home().join("root.key");
        let has_file = file.exists();
        let in_file = goes_in_a_file(DEV, the_owners, asked, has_file, cfg!(target_os = "linux"), || cfg!(target_os = "linux") && !KeychainStore::reliable(KEYCHAIN_SERVICE));
        if let Some(warning) = ignored_key_file(DEV, the_owners, has_file, in_file, &file) {
            eprintln!("unbrowse-node: {warning}");
        }
        in_file
    })
}

/// The rule `in_file` decides by. A dev build's key is always a file. A release build's is in the system's
/// keystore, where another process of this user can't simply read or replace it, except: in a folder of the node's
/// own, where a key's file already there (`has_file`) is the key, as is one its owner asked for (`asked`); on Linux,
/// where a file already there is the key in the owner's folder too (it is where a machine with no keystore keeps
/// it); and on a machine with no keystore to keep it (`no_keystore`). In the owner's own folder off Linux the
/// keystore wins over a file: a file there could be anyone's (`ignored_key_file`).
pub(crate) fn goes_in_a_file(dev: bool, the_owners: bool, asked: bool, has_file: bool, linux: bool, no_keystore: impl FnOnce() -> bool) -> bool {
    dev || (!the_owners && (asked || has_file)) || (linux && has_file) || no_keystore()
}

/// What the node says of a root key's file it passes over: in the owner's own folder, where the keystore keeps the
/// key (`goes_in_a_file`), a `root.key` is not the key. Said once a run and by the file's path, so a key an
/// earlier build left there is found rather than lost.
pub(crate) fn ignored_key_file(dev: bool, the_owners: bool, has_file: bool, in_file: bool, file: &std::path::Path) -> Option<String> {
    (!dev && the_owners && has_file && !in_file).then(|| {
        format!(
            "{} is not this node's key and is not read: the key is the one in the system's keystore. Any program of yours can write that file, so it is never taken as the key here. If it holds a key you want (an earlier build kept one there), back it up before you remove it",
            file.display()
        )
    })
}

/// The keystore account a node in `home` keeps its root key under. The owner's own folder (`~/.unbrowse`) keeps the
/// account it always had. The keystore's item is one per account, not per folder, so any other folder gets an account
/// of its own, named for the folder as the system resolves it: a node there is never the owner's node under a second
/// name, and nothing it writes or replaces is an item of the owner's.
pub(crate) fn keychain_account(home: &std::path::Path, user_home: &std::path::Path) -> String {
    if takes_keychain_key(home, user_home) {
        return KEYCHAIN_ACCOUNT.to_string();
    }
    use sha2::Digest;
    let at = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    format!("{KEYCHAIN_ACCOUNT}@{}", hex::encode(&sha2::Sha256::digest(at.to_string_lossy().as_bytes())[..8]))
}

/// The keystore account a restore keeps the key it replaced under: beside the root key's own.
pub(crate) fn replaced_account(account: &str, previous: &str) -> String {
    format!("{account}.replaced.{previous}")
}

/// This user's home as the system has it, not as `$HOME` says: anything can set `$HOME`, and a process that points it at a
/// scratch folder is not the owner's node.
#[cfg(unix)]
pub(crate) fn account_home() -> std::path::PathBuf {
    use std::os::unix::ffi::OsStrExt;
    let mut buf = vec![0u8; 16_384];
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found = std::ptr::null_mut();
    // SAFETY: `pw` and `buf` outlive the call, and `dir` points into `buf`, read before either goes.
    let ok = unsafe { libc::getpwuid_r(libc::getuid(), &mut pw, buf.as_mut_ptr().cast(), buf.len(), &mut found) } == 0 && !found.is_null() && !pw.pw_dir.is_null();
    if !ok {
        return unbrowse_files::private::user_home();
    }
    let dir = unsafe { std::ffi::CStr::from_ptr(pw.pw_dir) };
    std::path::PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes()))
}

#[cfg(not(unix))]
pub(crate) fn account_home() -> std::path::PathBuf {
    unbrowse_files::private::user_home()
}
