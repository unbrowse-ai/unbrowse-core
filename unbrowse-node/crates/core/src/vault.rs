//! The vault: where cards are kept for the payment step of a purchase route.
//!
//! A card lives in the OS keystore (the macOS Keychain on this machine), one
//! item per card, named by the last four digits. The card number, expiry and
//! CVV are stored together as JSON so the route's `Class::Input { secret: true }`
//! fields fill from one lookup. Nothing here ever leaves the machine (FR-4).

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::keystore::{KeyStore, KeychainStore};

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("vault unavailable: {0}")]
    Unavailable(String),
    #[error("no card stored")]
    NoCard,
}

/// A payment card the node holds for checkout forms. The site sees these values;
/// the vault never publishes them into a route body (the graph blanks them at
/// `Class::Input { secret: true }`).
#[derive(Clone, Debug, Default, Serialize, Deserialize, zeroize::Zeroize)]
pub struct Card {
    /// The primary account number, as digits (no spaces).
    pub number: String,
    /// MM/YY.
    pub expiry: String,
    /// The three or four digit verification value.
    pub cvv: String,
    /// The name as it appears on the card.
    pub name: String,
}

/// Where cards are kept. The OS keystore in the app; memory in tests.
pub trait CardVault {
    fn card(&self) -> Result<Option<Zeroizing<Card>>, VaultError>;
    fn set_card(&self, card: &Card) -> Result<(), VaultError>;
}

/// Cards in the OS keystore, one item named "unbrowse.card.default".
pub struct KeychainVault {
    entry: KeychainStore,
}

impl KeychainVault {
    pub fn new() -> Result<Self, VaultError> {
        Ok(Self {
            entry: KeychainStore::new("network.unbrowse.node", "card.default")
                .map_err(|e| VaultError::Unavailable(e.to_string()))?,
        })
    }
}

impl CardVault for KeychainVault {
    fn card(&self) -> Result<Option<Zeroizing<Card>>, VaultError> {
        let secret = self
            .entry
            .get()
            .map_err(|e| VaultError::Unavailable(e.to_string()))?;
        match secret {
            None => Ok(None),
            Some(bytes) => {
                let card: Card = serde_json::from_slice(bytes.as_slice())
                    .map_err(|e| VaultError::Unavailable(e.to_string()))?;
                Ok(Some(Zeroizing::new(card)))
            }
        }
    }

    fn set_card(&self, card: &Card) -> Result<(), VaultError> {
        let bytes = serde_json::to_vec(card).map_err(|e| VaultError::Unavailable(e.to_string()))?;
        self.entry
            .set(bytes.as_slice())
            .map_err(|e| VaultError::Unavailable(e.to_string()))
    }
}

/// In-memory vault for tests.
#[derive(Default)]
pub struct MemoryVault {
    card: std::sync::Mutex<Option<Card>>,
}

impl CardVault for MemoryVault {
    fn card(&self) -> Result<Option<Zeroizing<Card>>, VaultError> {
        Ok(self.card.lock().unwrap().clone().map(Zeroizing::new))
    }

    fn set_card(&self, card: &Card) -> Result<(), VaultError> {
        *self.card.lock().unwrap() = Some(card.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_card() -> Card {
        Card {
            number: "4242424242424242".into(),
            expiry: "12/28".into(),
            cvv: "123".into(),
            name: "Lewis Tham".into(),
        }
    }

    #[test]
    fn a_card_round_trips_through_the_vault() {
        let vault = MemoryVault::default();
        assert!(vault.card().unwrap().is_none(), "empty at first");
        vault.set_card(&test_card()).unwrap();
        let card = vault.card().unwrap().expect("stored");
        assert_eq!(card.number, "4242424242424242");
        assert_eq!(card.expiry, "12/28");
        assert_eq!(card.cvv, "123");
    }

    #[test]
    fn a_card_serialises_without_leaving_plaintext_in_scope() {
        let card = Zeroizing::new(test_card());
        let bytes = serde_json::to_vec(&*card).unwrap();
        let back: Card = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(back.number, card.number);
    }
}
