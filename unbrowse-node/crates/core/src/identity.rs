//! The root key (PRD US-001, FR-1): a secp256k1 key generated on the device and kept in the
//! keystore. Only its address leaves this module.

use std::fmt;

use k256::elliptic_curve::rand_core::OsRng;
use k256::elliptic_curve::sec1::ToEncodedPoint;
use k256::{PublicKey, SecretKey};
use sha3::{Digest, Keccak256};

use crate::keystore::{KeyStore, KeystoreError};

#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error(transparent)]
    Keystore(#[from] KeystoreError),
    /// Something is stored but it is not a valid key. Never overwritten automatically:
    /// it may be the only copy of someone's key.
    #[error("the stored root key is unreadable; it has been left untouched")]
    CorruptKey,
}

/// A 20-byte wallet address on Arc (an EVM chain).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Address([u8; 20]);

impl Address {
    pub fn from_public_key(key: &PublicKey) -> Self {
        let point = key.to_encoded_point(false);
        let hash = Keccak256::digest(&point.as_bytes()[1..]);
        let mut out = [0u8; 20];
        out.copy_from_slice(&hash[12..]);
        Self(out)
    }

    /// EIP-55 mixed-case checksum form, e.g. `0x7E5F4552091A69125d5DfCb7b8C2659029395Bdf`.
    pub fn to_checksum(&self) -> String {
        let lower = hex::encode(self.0);
        let hash = Keccak256::digest(lower.as_bytes());
        let mut out = String::with_capacity(42);
        out.push_str("0x");
        for (i, c) in lower.chars().enumerate() {
            let nibble = (hash[i / 2] >> (if i % 2 == 0 { 4 } else { 0 })) & 0x0f;
            out.push(if nibble >= 8 { c.to_ascii_uppercase() } else { c });
        }
        out
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_checksum())
    }
}

impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Address({self})")
    }
}

/// The public face of the root key. Holds no secret.
#[derive(Debug, Clone)]
pub struct Identity {
    pub address: Address,
    /// True when this run generated the key; false when it was loaded.
    pub created: bool,
}

/// Loads the root key from the store, or generates and stores one on first run.
pub fn load_or_create(store: &dyn KeyStore) -> Result<Identity, IdentityError> {
    if let Some(bytes) = store.get()? {
        let secret = SecretKey::from_slice(&bytes).map_err(|_| IdentityError::CorruptKey)?;
        return Ok(Identity { address: Address::from_public_key(&secret.public_key()), created: false });
    }
    let secret = SecretKey::random(&mut OsRng);
    store.set(&secret.to_bytes())?;
    Ok(Identity { address: Address::from_public_key(&secret.public_key()), created: true })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keystore::MemoryStore;

    #[test]
    fn address_of_private_key_one() {
        // Well-known vector: private key 0x…01.
        let mut bytes = [0u8; 32];
        bytes[31] = 1;
        let secret = SecretKey::from_slice(&bytes).unwrap();
        let addr = Address::from_public_key(&secret.public_key());
        assert_eq!(addr.to_checksum(), "0x7E5F4552091A69125d5DfCb7b8C2659029395Bdf");
    }

    #[test]
    fn first_run_creates_then_loads_the_same_key() {
        let store = MemoryStore::default();
        let first = load_or_create(&store).unwrap();
        assert!(first.created);
        let second = load_or_create(&store).unwrap();
        assert!(!second.created);
        assert_eq!(first.address, second.address);
    }

    #[test]
    fn two_devices_get_different_keys() {
        let a = load_or_create(&MemoryStore::default()).unwrap();
        let b = load_or_create(&MemoryStore::default()).unwrap();
        assert_ne!(a.address, b.address);
    }

    #[test]
    fn a_corrupt_key_is_reported_not_replaced() {
        let store = MemoryStore::default();
        store.set(&[0u8; 32]).unwrap(); // zero is not a valid secp256k1 key
        assert!(matches!(load_or_create(&store), Err(IdentityError::CorruptKey)));
        assert_eq!(store.get().unwrap().unwrap().as_slice(), &[0u8; 32]);
    }
}
