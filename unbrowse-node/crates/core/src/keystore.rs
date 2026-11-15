//! Where the root key is kept. In the app this is the OS keystore (the macOS Keychain, Windows' Credential Manager,
//! the Secret Service on Linux), or a file only its owner can read; in tests, memory. A store keeps a second secret
//! beside the key: the entropy of the seed words a new node's key is made from (`seed.rs`), so the node can show them
//! again. The words are kept as safely as the key, in the same kind of store.

use std::sync::Mutex;

use zeroize::Zeroizing;

#[derive(Debug, thiserror::Error)]
pub enum KeystoreError {
    #[error("keystore unavailable: {0}")]
    Unavailable(String),
}

pub trait KeyStore {
    /// The stored secret, or `None` if nothing is stored yet.
    fn get(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError>;
    fn set(&self, secret: &[u8]) -> Result<(), KeystoreError>;
    /// The entropy of the seed words the key was made from, or `None` for a key not made from seed words (a node made
    /// before them, or a key brought back from a backup or from 24 words).
    fn seed(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError>;
    /// Keeps `entropy` as the key's seed words. Empty removes them.
    fn set_seed(&self, entropy: &[u8]) -> Result<(), KeystoreError>;
}

/// One item in the OS keystore, named by service and account.
pub struct KeychainStore {
    entry: keyring::Entry,
    /// The seed words' entropy: a second item, named `<account>.seed`.
    seed: keyring::Entry,
}

impl KeychainStore {
    pub fn new(service: &str, account: &str) -> Result<Self, KeystoreError> {
        let entry = keyring::Entry::new(service, account).map_err(unavailable)?;
        let seed = keyring::Entry::new(service, &format!("{account}.seed")).map_err(unavailable)?;
        Ok(Self { entry, seed })
    }

    /// Removes the item and its seed words. Used by tests; the app never deletes a root key.
    pub fn delete(&self) -> Result<(), KeystoreError> {
        remove(&self.seed)?;
        remove(&self.entry)
    }

    /// Whether this OS keystore stores a secret and hands the same bytes back. Some Linux keyrings accept a secret
    /// but return other bytes (a Secret Service that seals under a key it cannot itself read), which would leave the
    /// node holding a root key it can't use and unable to notice: a corrupt read is not an error. When the keystore
    /// fails this check the node keeps its key in a file instead. The probe writes 32 random bytes under a separate
    /// account, reads them back, and removes them; any error or mismatch means not reliable.
    pub fn reliable(service: &str) -> bool {
        let Ok(probe) = Self::new(service, "round-trip-probe") else { return false };
        let mut want = [0u8; 32];
        if getrandom::fill(&mut want).is_err() {
            return false;
        }
        let ok = probe.set(&want).is_ok() && matches!(probe.get(), Ok(Some(got)) if got.as_slice() == want);
        let _ = probe.delete();
        ok
    }
}

impl KeyStore for KeychainStore {
    fn get(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        read(&self.entry)
    }

    fn set(&self, secret: &[u8]) -> Result<(), KeystoreError> {
        self.entry.set_secret(secret).map_err(unavailable)
    }

    fn seed(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        Ok(read(&self.seed)?.filter(|s| !s.is_empty()))
    }

    fn set_seed(&self, entropy: &[u8]) -> Result<(), KeystoreError> {
        if entropy.is_empty() {
            return remove(&self.seed);
        }
        self.seed.set_secret(entropy).map_err(unavailable)
    }
}

fn read(entry: &keyring::Entry) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
    match entry.get_secret() {
        Ok(secret) => Ok(Some(Zeroizing::new(secret))),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(unavailable(e)),
    }
}

fn remove(entry: &keyring::Entry) -> Result<(), KeystoreError> {
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(unavailable(e)),
    }
}

fn unavailable(e: keyring::Error) -> KeystoreError {
    KeystoreError::Unavailable(e.to_string())
}

/// A file only its owner can read (mode 0600), for a dev build's test identity on a local devnet. A rebuilt dev
/// binary is a new program to the Keychain, which asks for the login password again on every rebuild; a file
/// doesn't. Release builds keep the Keychain. The first read moves an existing Keychain item into the file, so the
/// identity, and every agent token derived from it, stays the same. The seed words' entropy is a second file beside the
/// key, named `<key file>.seed` (`root.key.seed`), kept the same way.
pub struct FileStore {
    path: std::path::PathBuf,
    migrate_from: Option<KeychainStore>,
}

impl FileStore {
    pub fn new(path: std::path::PathBuf, migrate_from: Option<KeychainStore>) -> Self {
        Self { path, migrate_from }
    }
}

impl FileStore {
    fn seed_path(&self) -> std::path::PathBuf {
        let mut name = self.path.file_name().unwrap_or_default().to_os_string();
        name.push(".seed");
        self.path.with_file_name(name)
    }
}

impl KeyStore for FileStore {
    fn get(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        if let Some(found) = read_file(&self.path)? {
            return Ok(Some(found));
        }
        let Some(old) = &self.migrate_from else { return Ok(None) };
        let found = old.get()?;
        if let Some(secret) = &found {
            self.set(secret)?;
        }
        Ok(found)
    }

    fn set(&self, secret: &[u8]) -> Result<(), KeystoreError> {
        write_file(&self.path, secret)
    }

    /// The seed file, or, for a key moved in from the Keychain, the Keychain's seed words when they are that key's.
    fn seed(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        if let Some(found) = read_file(&self.seed_path())? {
            return Ok(Some(found).filter(|s| !s.is_empty()));
        }
        let Some(old) = &self.migrate_from else { return Ok(None) };
        let Some(found) = old.seed()? else { return Ok(None) };
        if old.get()? != self.get()? {
            return Ok(None);
        }
        self.set_seed(&found)?;
        Ok(Some(found))
    }

    fn set_seed(&self, entropy: &[u8]) -> Result<(), KeystoreError> {
        let path = self.seed_path();
        if entropy.is_empty() {
            return match std::fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(KeystoreError::Unavailable(format!("{}: {e}", path.display()))),
            };
        }
        write_file(&path, entropy)
    }
}

/// A secret kept as hex in `path`, or `None` if there is no such file.
fn read_file(path: &std::path::Path) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
    keep_private(path)?;
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let text = Zeroizing::new(text);
            hex::decode(text.trim()).map(|b| Some(Zeroizing::new(b))).map_err(|e| KeystoreError::Unavailable(format!("{}: {e}", path.display())))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(KeystoreError::Unavailable(format!("{}: {e}", path.display()))),
    }
}

/// Holds a key file, and the folder it is in, to this user before it is read: a file another user owns is never read
/// as the root key (someone else could have put it there), and a file or folder others may read is made private
/// again (0600 and 0700). A file that isn't there yet is fine. Windows keeps a file in the user's profile to that user.
pub fn keep_private(path: &std::path::Path) -> Result<(), KeystoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let err = |e: std::io::Error| KeystoreError::Unavailable(format!("{}: {e}", path.display()));
        let meta = match std::fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(err(e)),
        };
        if !meta.file_type().is_file() {
            return Err(KeystoreError::Unavailable(format!("{} isn't a plain file (a link or a folder): the node reads no key through it", path.display())));
        }
        if let Some(me) = this_user() {
            if meta.uid() != me {
                return Err(KeystoreError::Unavailable(format!("{} belongs to another user (uid {}): the node reads no key it didn't write", path.display(), meta.uid())));
            }
        }
        if meta.mode() & 0o077 != 0 {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(err)?;
        }
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            if let Ok(d) = std::fs::metadata(dir) {
                if d.mode() & 0o077 != 0 && this_user() == Some(d.uid()) {
                    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
                }
            }
        }
    }
    Ok(())
}

/// The user this process runs as, without a C call: `/proc/self` belongs to it on Linux; where there is no `/proc`
/// (macOS, the BSDs) a file this process has just made belongs to it.
#[cfg(unix)]
fn this_user() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata("/proc/self").ok().map(|m| m.uid()).or_else(made_file_owner)
}

/// The owner of a file this process makes and removes at once, which is the user it runs as.
#[cfg(unix)]
fn made_file_owner() -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    let nonce: u64 = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos() as u64;
    let path = std::env::temp_dir().join(format!(".unbrowse-whoami-{}-{nonce}", std::process::id()));
    let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).ok()?;
    let uid = file.metadata().ok().map(|m| m.uid());
    drop(file);
    let _ = std::fs::remove_file(&path);
    uid
}

/// Writes `secret` as hex to `path`, through a temporary file only its owner can read.
fn write_file(path: &std::path::Path, secret: &[u8]) -> Result<(), KeystoreError> {
    unbrowse_files::private::write(path, Zeroizing::new(hex::encode(secret)).as_bytes())
        .map_err(|e| KeystoreError::Unavailable(format!("{}: {e}", path.display())))
}

/// In-memory store for tests.
#[derive(Default)]
pub struct MemoryStore {
    secret: Mutex<Option<Zeroizing<Vec<u8>>>>,
    seed: Mutex<Option<Zeroizing<Vec<u8>>>>,
}

impl KeyStore for MemoryStore {
    fn get(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        Ok(self.secret.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone())
    }

    fn set(&self, secret: &[u8]) -> Result<(), KeystoreError> {
        *self.secret.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Zeroizing::new(secret.to_vec()));
        Ok(())
    }

    fn seed(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        Ok(self.seed.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone())
    }

    fn set_seed(&self, entropy: &[u8]) -> Result<(), KeystoreError> {
        *self.seed.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Zeroizing::new(entropy.to_vec())).filter(|s| !s.is_empty());
        Ok(())
    }
}

/// A store whose key is read once a run and then held in memory: the node seals every vault secret under the root key,
/// and a keystore that asks the owner for each read (the Keychain, for a build that isn't granted "Always Allow")
/// would ask on every request. One read of the item is one prompt at most. A key the node itself sets is held as set;
/// one changed by another program is read at the next start. The seed words are read each time they are asked for,
/// which only the owner does.
pub struct Remembered<S> {
    inner: S,
    key: Mutex<Option<Zeroizing<Vec<u8>>>>,
}

impl<S> Remembered<S> {
    pub fn new(inner: S) -> Self {
        Self { inner, key: Mutex::new(None) }
    }
}

impl<S: KeyStore> KeyStore for Remembered<S> {
    fn get(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        let mut held = self.key.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(key) = held.as_ref() {
            return Ok(Some(key.clone()));
        }
        let read = self.inner.get()?;
        held.clone_from(&read);
        Ok(read)
    }

    fn set(&self, secret: &[u8]) -> Result<(), KeystoreError> {
        let mut held = self.key.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        self.inner.set(secret)?;
        *held = Some(Zeroizing::new(secret.to_vec()));
        Ok(())
    }

    fn seed(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        self.inner.seed()
    }

    fn set_seed(&self, entropy: &[u8]) -> Result<(), KeystoreError> {
        self.inner.set_seed(entropy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A store that counts its reads, as the Keychain could ask the owner at each.
    #[derive(Default)]
    struct Counting {
        inner: MemoryStore,
        reads: std::sync::atomic::AtomicUsize,
    }

    impl KeyStore for Counting {
        fn get(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
            self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.inner.get()
        }
        fn set(&self, secret: &[u8]) -> Result<(), KeystoreError> {
            self.inner.set(secret)
        }
        fn seed(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
            self.inner.seed()
        }
        fn set_seed(&self, entropy: &[u8]) -> Result<(), KeystoreError> {
            self.inner.set_seed(entropy)
        }
    }

    /// The root key is read from its item once a run, however many requests use it, and a key the node sets is the one
    /// it holds from then on. No key yet is not held: the first run's key is read once it is made.
    #[test]
    fn the_root_key_is_read_once_a_run() {
        let store = Remembered::new(Counting::default());
        assert!(store.get().unwrap().is_none());
        store.inner.inner.set(&[1u8; 32]).unwrap();
        for _ in 0..50 {
            assert_eq!(store.get().unwrap().unwrap().as_slice(), [1u8; 32]);
        }
        assert_eq!(store.inner.reads.load(std::sync::atomic::Ordering::SeqCst), 2, "once with none there, once for the key");
        store.set(&[2u8; 32]).unwrap();
        assert_eq!(store.get().unwrap().unwrap().as_slice(), [2u8; 32]);
        assert_eq!(store.inner.inner.get().unwrap().unwrap().as_slice(), [2u8; 32], "written through");
        assert_eq!(store.inner.reads.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    #[cfg(unix)]
    fn a_file_store_keeps_its_secret_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("unbrowse-filestore-{}", std::process::id()));
        let store = FileStore::new(dir.join("root.key"), None);
        assert!(store.get().unwrap().is_none());
        store.set(&[1, 2, 3]).unwrap();
        assert_eq!(store.get().unwrap().unwrap().as_slice(), &[1, 2, 3]);
        assert_eq!(std::fs::metadata(dir.join("root.key")).unwrap().permissions().mode() & 0o777, 0o600);
        // The seed words go beside it, kept the same way; empty removes them.
        assert!(store.seed().unwrap().is_none());
        store.set_seed(&[4; 16]).unwrap();
        assert_eq!(store.seed().unwrap().unwrap().as_slice(), &[4; 16]);
        assert_eq!(std::fs::metadata(dir.join("root.key.seed")).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(store.get().unwrap().unwrap().as_slice(), &[1, 2, 3], "the key is untouched");
        store.set_seed(&[]).unwrap();
        assert!(store.seed().unwrap().is_none() && !dir.join("root.key.seed").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Without `/proc` (macOS) the node still knows which user it runs as, so the owner check and the folder
    /// tightening still happen there.
    #[test]
    #[cfg(unix)]
    fn the_user_is_known_without_proc() {
        let made = made_file_owner().expect("a made file has an owner");
        if let Ok(m) = std::fs::metadata("/proc/self") {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(made, m.uid());
        }
        assert_eq!(this_user(), Some(made));
    }

    /// A key file others may read, and its folder, are made private before the key is read: 0600 and 0700. A link
    /// in the key's place is never followed.
    #[test]
    #[cfg(unix)]
    fn a_key_file_others_could_read_is_made_private_before_it_is_read() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("unbrowse-filestore-loose-{}", std::process::id()));
        let store = FileStore::new(dir.join("root.key"), None);
        store.set(&[9, 9]).unwrap();
        std::fs::set_permissions(dir.join("root.key"), std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(store.get().unwrap().unwrap().as_slice(), &[9, 9]);
        assert_eq!(std::fs::metadata(dir.join("root.key")).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        let linked = FileStore::new(dir.join("linked.key"), None);
        std::os::unix::fs::symlink(dir.join("root.key"), dir.join("linked.key")).unwrap();
        assert!(linked.get().is_err(), "a link in a key's place is refused");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Reports this machine's real OS keystore round-trip. Ignored in CI (no keystore there); run by hand on a box
    /// whose keyring is suspect: `cargo test -p unbrowse-core --ignored -- --nocapture`. On a keystore that corrupts
    /// secrets (some Linux KWallet setups) it prints false, which is why the node falls back to a file there.
    #[test]
    #[ignore = "touches this machine's real OS keystore"]
    fn reports_this_machines_keystore_round_trip() {
        // A service of the test's own, never the node's: the probe writes and removes an item under it.
        println!("OS keystore round-trips a secret: {}", KeychainStore::reliable("network.unbrowse.node.test"));
    }
}
