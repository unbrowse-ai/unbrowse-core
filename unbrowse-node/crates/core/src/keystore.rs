//! Where the root key is kept. In the app this is the OS keystore (the macOS Keychain, Windows' Credential Manager,
//! the Secret Service on Linux), or a file only its owner can read; in tests, memory.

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
}

/// One item in the OS keystore, named by service and account.
pub struct KeychainStore {
    entry: keyring::Entry,
}

impl KeychainStore {
    pub fn new(service: &str, account: &str) -> Result<Self, KeystoreError> {
        let entry = keyring::Entry::new(service, account).map_err(unavailable)?;
        Ok(Self { entry })
    }

    /// Removes the item. Used by tests; the app never deletes a root key.
    pub fn delete(&self) -> Result<(), KeystoreError> {
        match self.entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(unavailable(e)),
        }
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
        match self.entry.get_secret() {
            Ok(secret) => Ok(Some(Zeroizing::new(secret))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(unavailable(e)),
        }
    }

    fn set(&self, secret: &[u8]) -> Result<(), KeystoreError> {
        self.entry.set_secret(secret).map_err(unavailable)
    }
}

fn unavailable(e: keyring::Error) -> KeystoreError {
    KeystoreError::Unavailable(e.to_string())
}

/// A file only its owner can read (mode 0600), for a dev build's test identity on a local devnet. A rebuilt dev
/// binary is a new program to the Keychain, which asks for the login password again on every rebuild; a file
/// doesn't. Release builds keep the Keychain. The first read moves an existing Keychain item into the file, so the
/// identity, and every agent token derived from it, stays the same.
pub struct FileStore {
    path: std::path::PathBuf,
    migrate_from: Option<KeychainStore>,
}

impl FileStore {
    pub fn new(path: std::path::PathBuf, migrate_from: Option<KeychainStore>) -> Self {
        Self { path, migrate_from }
    }
}

impl KeyStore for FileStore {
    fn get(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        match std::fs::read_to_string(&self.path) {
            Ok(text) => {
                let text = Zeroizing::new(text);
                hex::decode(text.trim()).map(|b| Some(Zeroizing::new(b))).map_err(|e| KeystoreError::Unavailable(format!("{}: {e}", self.path.display())))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let Some(old) = &self.migrate_from else { return Ok(None) };
                let found = old.get()?;
                if let Some(secret) = &found {
                    self.set(secret)?;
                }
                Ok(found)
            }
            Err(e) => Err(KeystoreError::Unavailable(format!("{}: {e}", self.path.display()))),
        }
    }

    fn set(&self, secret: &[u8]) -> Result<(), KeystoreError> {
        use std::io::Write;
        let err = |e: std::io::Error| KeystoreError::Unavailable(format!("{}: {e}", self.path.display()));
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(err)?;
        }
        let tmp = self.path.with_extension("tmp");
        let _ = std::fs::remove_file(&tmp);
        let mut open = std::fs::OpenOptions::new();
        open.write(true).create_new(true);
        // Windows keeps a file in the user's profile to that user already.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
        let mut f = open.open(&tmp).map_err(err)?;
        f.write_all(Zeroizing::new(hex::encode(secret)).as_bytes()).map_err(err)?;
        std::fs::rename(&tmp, &self.path).map_err(err)
    }
}

/// In-memory store for tests.
#[derive(Default)]
pub struct MemoryStore {
    secret: Mutex<Option<Zeroizing<Vec<u8>>>>,
}

impl KeyStore for MemoryStore {
    fn get(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        Ok(self.secret.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone())
    }

    fn set(&self, secret: &[u8]) -> Result<(), KeystoreError> {
        *self.secret.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Zeroizing::new(secret.to_vec()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Reports this machine's real OS keystore round-trip. Ignored in CI (no keystore there); run by hand on a box
    /// whose keyring is suspect: `cargo test -p unbrowse-core --ignored -- --nocapture`. On a keystore that corrupts
    /// secrets (some Linux KWallet setups) it prints false, which is why the node falls back to a file there.
    #[test]
    #[ignore = "touches this machine's real OS keystore"]
    fn reports_this_machines_keystore_round_trip() {
        let service = if cfg!(debug_assertions) { "network.unbrowse.node.dev" } else { "network.unbrowse.node" };
        println!("OS keystore round-trips a secret: {}", KeychainStore::reliable(service));
    }
}
