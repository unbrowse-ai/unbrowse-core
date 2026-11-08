//! Where the root key lives and how it is opened: the system's keystore, or a file only this user can read.

use unbrowse_core::{load_or_create, FileStore, KeyStore, KeychainStore};

use crate::DEV;
use crate::node::IdentityView;
use crate::{link, store, vault};

/// The Keychain item the root key is kept under. A dev build keeps its own, so testing never touches a real identity.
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
fn first_key(store: &dyn KeyStore) -> Result<unbrowse_core::Identity, String> {
    let _first = matches!(store.get(), Ok(None)).then(first_run_lock);
    load_or_create(store).map_err(|e| e.to_string())
}

pub(crate) fn open_identity(store: &dyn KeyStore) -> Result<IdentityView, String> {
    let id = first_key(store)?;
    link::set_node(&id.address.to_checksum());
    Ok(IdentityView { address: id.address.to_checksum(), created: id.created })
}

/// Where the root key lives: the system's keystore in a release build. A dev build's key is the devnet's test
/// identity, kept in a file only this user can read: the Keychain asks for the login password again after every
/// rebuild of a dev binary, and the first read moves the old Keychain item into the file so the identity stays the
/// same. A Linux machine with no desktop session has no Secret Service to keep the key, so it is kept the same way;
/// once that file exists it is the key, so the identity never moves between the two.
pub(crate) fn root_store() -> Result<Box<dyn KeyStore + Send + Sync>, String> {
    let keychain = KeychainStore::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).map_err(|e| e.to_string())?;
    if root_in_file() {
        let file = if DEV { store::home().join("devnet").join("root.key") } else { store::home().join("root.key") };
        let migrate = takes_keychain_key(&store::home(), &account_home()).then_some(keychain);
        return Ok(Box::new(FileStore::new(file, migrate)));
    }
    Ok(Box::new(keychain))
}

/// This user's home as the system has it, not as `$HOME` says: anything can set `$HOME`, and a process that points it at a
/// scratch folder is not the owner's node.
#[cfg(unix)]
fn account_home() -> std::path::PathBuf {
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
fn account_home() -> std::path::PathBuf {
    unbrowse_files::private::user_home()
}

/// Whether a file-kept root key starts from the Keychain's: only in the owner's own data folder. The Keychain item is
/// one per user, not per folder, so a node run in a scratch folder (`UNBROWSE_HOME`) that took it would be the owner's
/// node under a second folder: one identity, two peer keys. It makes a key of its own instead.
fn takes_keychain_key(home: &std::path::Path, user_home: &std::path::Path) -> bool {
    home == user_home.join(".unbrowse")
}

/// Whether the node keeps its root key in a file rather than the system's keystore: a dev build, or a Linux machine
/// with no Secret Service to keep it (and, once that file exists, always there).
pub(crate) fn root_in_file() -> bool {
    // Decided once a run: on Linux the answer reads the keystore, and the vault asks on every sign-in. A file is used
    // when one is already there, or when the keystore can't round-trip a secret (it corrupts the key, or is absent) --
    // otherwise the node would write a root key it can never read back, with no way to notice or recover.
    static IN_FILE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *IN_FILE.get_or_init(|| DEV || (cfg!(target_os = "linux") && (store::home().join("root.key").exists() || !KeychainStore::reliable(KEYCHAIN_SERVICE))))
}

/// Where the vault keeps logins' secrets: beside the root key (`vault::Keep`). Sealing needs the root key; the
/// system's keystore doesn't, so a node still waiting on the Keychain can keep a login there.
pub fn vault_keep(keys: Result<&dyn KeyStore, String>) -> Result<vault::Keep, String> {
    if root_in_file() {
        return vault::Keep::sealed(DEV, keys?, &store::home());
    }
    Ok(vault::Keep::keychain(DEV))
}

/// The vault's store for a command run from a shell: the root key read as the node reads it, made if this is the
/// node's first run, so a headless machine can import before the node has ever started.
pub(crate) fn cli_vault_keep() -> Result<vault::Keep, String> {
    let keys = root_store()?;
    if root_in_file() {
        open_identity(keys.as_ref())?;
    }
    vault_keep(Ok(keys.as_ref()))
}

/// The first and the longest wait between tries of a key store that failed. Reading it can raise a dialog, so a try
/// that fails isn't repeated at the pace of a network that didn't answer.
const KEY_RETRY: std::time::Duration = std::time::Duration::from_secs(60);
const KEY_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(3600);

/// Reads the root key until it opens, saying each try's result as it comes (`said`), with `wait` between tries: a store
/// that failed at boot (a locked Keychain, a keyring not up yet) comes back without a restart, and with it the claims
/// that have a window to be made in.
pub(crate) fn keep_opening(mut open: impl FnMut() -> Result<IdentityView, String>, mut said: impl FnMut(Result<IdentityView, String>), mut wait: impl FnMut(std::time::Duration)) {
    let mut gap = KEY_RETRY;
    loop {
        let read = open();
        let opened = read.is_ok();
        said(read);
        if opened {
            return;
        }
        wait(gap);
        gap = (gap * 2).min(KEY_RETRY_MAX);
    }
}

/// The address of the root key in `keys`, if it has one: read, never made, so a look at the address never creates a
/// key. Nothing of the key leaves this function but its address.
pub(crate) fn root_address(keys: &dyn KeyStore) -> Result<Option<String>, String> {
    if keys.get().map_err(|e| e.to_string())?.is_none() {
        return Ok(None);
    }
    let id = first_key(keys)?;
    Ok(Some(id.address.to_checksum()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two first runs at once make one key, with its own seed words: whoever waited takes the key the other made.
    #[test]
    fn two_first_runs_make_one_key_with_its_words() {
        let home = store::scratch_home("first-key");
        for round in 0..64 {
            let key = home.join(format!("root-{round}.key"));
            let both = std::sync::Barrier::new(2);
            let ids: Vec<String> = std::thread::scope(|s| {
                let run = || {
                    store::use_home(&home);
                    let keys = FileStore::new(key.clone(), None);
                    both.wait();
                    first_key(&keys).unwrap().address.to_checksum()
                };
                let (a, b) = (s.spawn(run), s.spawn(run));
                vec![a.join().unwrap(), b.join().unwrap()]
            });
            assert_eq!(ids[0], ids[1], "round {round}: each run took another key");
            let keys = FileStore::new(key, None);
            let words = keys.seed().unwrap().expect("its seed words");
            let made = unbrowse_core::seed::key_of(&words).unwrap();
            assert_eq!(made.as_slice(), keys.get().unwrap().unwrap().as_slice(), "round {round}: the words make the key beside them");
        }
    }

    fn opened() -> IdentityView {
        IdentityView { address: "0xabc".into(), created: false }
    }

    /// A key store that fails at boot is tried again, further and further apart, until it opens: nothing else ever asks
    /// again, and lines would pass their claim window with the node up and saying nothing.
    #[test]
    fn a_key_store_that_failed_at_boot_is_tried_again_until_it_opens() {
        let (mut tries, mut said, mut waits) = (0, Vec::new(), Vec::new());
        keep_opening(
            || {
                tries += 1;
                if tries < 4 { Err("the keyring isn't up".to_string()) } else { Ok(opened()) }
            },
            |read| said.push(read.is_ok()),
            |gap| waits.push(gap.as_secs()),
        );
        assert_eq!(said, [false, false, false, true], "each try is said, so the window hears the moment it opens");
        assert_eq!(waits, [60, 120, 240]);
    }

    /// The owner's folder takes over the Keychain's root key, so a dev build keeps the owner's identity; a scratch
    /// folder makes its own, so it never runs as the owner's node.
    /// A scratch node that sets `$HOME` to its own folder isn't the owner's node, so it doesn't take the owner's key.
    #[cfg(unix)]
    #[test]
    fn the_owners_home_is_the_systems_word_not_homes() {
        let real = account_home();
        assert!(real.is_absolute() && real.as_os_str().len() > 1, "{real:?}");
        let scratch = std::path::Path::new("/tmp/not-the-owner");
        assert!(!takes_keychain_key(&scratch.join(".unbrowse"), &account_home()), "a home under a scratch $HOME");
        assert!(takes_keychain_key(&real.join(".unbrowse"), &account_home()));
    }

    #[test]
    fn only_the_owners_folder_takes_the_keychains_key() {
        let user = std::path::Path::new("/Users/someone");
        assert!(takes_keychain_key(&user.join(".unbrowse"), user));
        assert!(!takes_keychain_key(std::path::Path::new("/tmp/scratch-node"), user));
        assert!(!takes_keychain_key(&user.join(".unbrowse-b"), user));
    }
}
