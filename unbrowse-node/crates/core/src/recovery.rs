//! The root key written as words (BIP-39), so the owner can keep it off the machine and bring it back. Everything
//! the node has is made from the root key: the owner's address, every agent key, every derived password. The
//! Keychain holds the only copy, so a lost Mac or a wiped Keychain would take all of it.
//!
//! The 32 key bytes are the phrase's entropy, read straight: 24 words, the last of which carries a checksum. Writing
//! the key out changes nothing about it, so addresses and derived passwords stay the same. These are not the words a
//! hardware wallet derives a seed from (BIP-32 paths over a hashed phrase); another wallet that reads them derives
//! other addresses. They bring back this node's key, and nothing else.

use zeroize::Zeroizing;

use crate::derive::RootKey;
use crate::identity::{Address, IdentityError};
use crate::keystore::KeyStore;

#[derive(Debug, thiserror::Error)]
pub enum RecoveryError {
    #[error("{0}")]
    Phrase(String),
    #[error(transparent)]
    Identity(#[from] IdentityError),
    #[error(transparent)]
    Keystore(#[from] crate::keystore::KeystoreError),
}

/// The root key as 24 words.
pub fn phrase(root: &RootKey) -> Zeroizing<String> {
    let words = bip39::Mnemonic::from_entropy(&*root.secret()).expect("32 bytes is a 24-word phrase");
    Zeroizing::new(words.to_string())
}

/// The root key the words write out. Case, extra spaces and line breaks are forgiven; a word off the list, a word
/// count other than 24, or a checksum that doesn't hold is refused, so a mistyped phrase never becomes a new key.
pub fn key_of(words: &str) -> Result<Zeroizing<[u8; 32]>, RecoveryError> {
    let clean = Zeroizing::new(words.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>().join(" "));
    let n = clean.split(' ').filter(|w| !w.is_empty()).count();
    if n != 24 {
        return Err(RecoveryError::Phrase(format!("a recovery phrase is 24 words; this is {n}")));
    }
    let m = bip39::Mnemonic::parse_in_normalized(bip39::Language::English, &clean).map_err(|e| RecoveryError::Phrase(match e {
        bip39::Error::UnknownWord(i) => format!("word {} isn't on the recovery word list", i + 1),
        bip39::Error::InvalidChecksum => "the words don't check out: one of them is wrong or out of place".into(),
        other => other.to_string(),
    }))?;
    let entropy = Zeroizing::new(m.to_entropy());
    let mut out = Zeroizing::new([0u8; 32]);
    out.copy_from_slice(&entropy);
    k256::SecretKey::from_slice(&*out).map_err(|_| RecoveryError::Phrase("those words aren't a key this node can use".into()))?;
    Ok(out)
}

/// What a restore did.
#[derive(Debug, Clone, PartialEq)]
pub enum Restored {
    /// The words are the key already in the store.
    Same(Address),
    /// The store now holds the words' key. The key it held before went to `aside` first, under `previous`.
    Replaced { address: Address, previous: Address },
}

/// Puts the key the words write out into `store`. The key already there is never dropped: it may be the only copy of
/// someone's key, so it goes into `aside` first, and if that fails nothing changes.
pub fn restore(store: &dyn KeyStore, aside: impl FnOnce(&Address) -> Result<Box<dyn KeyStore>, RecoveryError>, words: &str) -> Result<Restored, RecoveryError> {
    restore_key(store, aside, &*key_of(words)?)
}

/// Puts `key` into `store`, as `restore` does with the words' key: the key already there goes into `aside` first. Used
/// by a restore from the encrypted backup too (`backup::key_of`).
pub fn restore_key(store: &dyn KeyStore, aside: impl FnOnce(&Address) -> Result<Box<dyn KeyStore>, RecoveryError>, key: &[u8; 32]) -> Result<Restored, RecoveryError> {
    k256::SecretKey::from_slice(key).map_err(|_| RecoveryError::Phrase("that isn't a key this node can use".into()))?;
    let address = address_of(key);
    if let Some(current) = store.get()? {
        if current.as_slice() == key.as_slice() {
            return Ok(Restored::Same(address));
        }
        let previous = RootKey::load(store)?.address();
        aside(&previous)?.set(&current)?;
        store.set(key)?;
        return Ok(Restored::Replaced { address, previous });
    }
    store.set(key)?;
    Ok(Restored::Same(address))
}

fn address_of(key: &[u8; 32]) -> Address {
    Address::from_public_key(&k256::SecretKey::from_slice(key).expect("checked").public_key())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::load_or_create;
    use crate::keystore::MemoryStore;

    fn node() -> (MemoryStore, RootKey) {
        let store = MemoryStore::default();
        load_or_create(&store).unwrap();
        let root = RootKey::load(&store).unwrap();
        (store, root)
    }

    /// The BIP-39 reference vector for 32 bytes of 0x7f: the words are the key's bytes, read straight.
    #[test]
    fn the_words_are_the_bip39_words_of_the_key() {
        let store = MemoryStore::default();
        store.set(&[0x7f; 32]).unwrap();
        let words = phrase(&RootKey::load(&store).unwrap());
        assert_eq!(
            *words,
            "legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title"
        );
    }

    /// Writing the key out and reading it back is the same key: the same address, agents and passwords.
    #[test]
    fn a_phrase_brings_back_everything_the_key_made() {
        let (_, root) = node();
        let words = phrase(&root);
        let fresh = MemoryStore::default();
        assert_eq!(restore(&fresh, |_| unreachable!("nothing to set aside"), &words).unwrap(), Restored::Same(root.address()));
        let back = RootKey::load(&fresh).unwrap();
        assert_eq!(back.agent(2).api_token(), root.agent(2).api_token());
        assert_eq!(*back.password("github.com", 0, 20), *root.password("github.com", 0, 20));
        // As people write them down: capitals, extra spaces, a line break.
        let messy = words.to_uppercase().replacen(' ', "  \n", 3);
        assert_eq!(*key_of(&messy).unwrap(), *root.secret());
    }

    /// A restore over another key keeps that key first; a wrong phrase changes nothing.
    #[test]
    fn a_restore_never_drops_the_key_it_replaces() {
        let (store, old) = node();
        let (_, new) = node();
        let kept = std::sync::Arc::new(MemoryStore::default());
        let k = kept.clone();
        let done = restore(&store, move |_| Ok(Box::new(SharedStore(k))), &phrase(&new)).unwrap();
        assert_eq!(done, Restored::Replaced { address: new.address(), previous: old.address() });
        assert_eq!(kept.get().unwrap().unwrap().as_slice(), &*old.secret());
        assert_eq!(RootKey::load(&store).unwrap().address(), new.address());

        // Swap two words the checksum catches, and the store keeps its key. One swap in 256 still
        // checks out, so take the first that doesn't.
        let words: Vec<String> = phrase(&old).split(' ').map(String::from).collect();
        let swapped = (1..words.len())
            .map(|j| {
                let mut s = words.clone();
                s.swap(0, j);
                s.join(" ")
            })
            .find(|s| key_of(s).is_err())
            .expect("some swap breaks the checksum");
        assert!(restore(&store, |_| unreachable!(), &swapped).is_err());
        assert!(restore(&store, |_| unreachable!(), "legal winner thank year").is_err(), "too few words");
        assert!(restore(&store, |_| unreachable!(), &format!("{} notaword", words[..23].join(" "))).is_err());
        assert_eq!(RootKey::load(&store).unwrap().address(), new.address());

        // Setting the old key aside fails: nothing changes.
        let failed = restore(&store, |_| Err(RecoveryError::Phrase("no room".into())), &phrase(&old));
        assert!(failed.is_err());
        assert_eq!(RootKey::load(&store).unwrap().address(), new.address());
    }

    struct SharedStore(std::sync::Arc<MemoryStore>);
    impl KeyStore for SharedStore {
        fn get(&self) -> Result<Option<Zeroizing<Vec<u8>>>, crate::keystore::KeystoreError> {
            self.0.get()
        }
        fn set(&self, secret: &[u8]) -> Result<(), crate::keystore::KeystoreError> {
            self.0.set(secret)
        }
    }
}
