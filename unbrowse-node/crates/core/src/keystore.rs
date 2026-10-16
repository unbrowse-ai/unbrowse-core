//! Where the root key is kept. In the app this is the OS keystore (the macOS Keychain);
//! in tests, memory.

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

/// In-memory store for tests.
#[derive(Default)]
pub struct MemoryStore {
    secret: Mutex<Option<Zeroizing<Vec<u8>>>>,
}

impl KeyStore for MemoryStore {
    fn get(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        Ok(self.secret.lock().unwrap().clone())
    }

    fn set(&self, secret: &[u8]) -> Result<(), KeystoreError> {
        *self.secret.lock().unwrap() = Some(Zeroizing::new(secret.to_vec()));
        Ok(())
    }
}
