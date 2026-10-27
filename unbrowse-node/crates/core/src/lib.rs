//! The Unbrowse node's core. Everything that touches key material lives here; the UI only
//! ever receives public values such as the wallet address.

pub mod approval;
pub mod derive;
pub mod identity;
pub mod keystore;
pub mod vault;

pub use approval::{Action, ApprovalPolicy, UsdCents};
pub use derive::{AgentKey, RootKey};
pub use identity::{load_or_create, Address, Identity, IdentityError};
pub use keystore::{FileStore, KeyStore, KeychainStore, KeystoreError, MemoryStore};
pub use vault::{Card, CardVault, KeychainVault, MemoryVault, VaultError};
