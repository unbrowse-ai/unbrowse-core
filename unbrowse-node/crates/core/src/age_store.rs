//! Built-in encrypted fallback keystore backed by the open-source `age` v0.13 format
//! (`https://github.com/str4d/rage`, ChaCha20-Poly1305 STREAM + HMAC-SHA256 header MAC).
//!
//! Used by release builds when the host has no working OS keystore (for example a headless Linux
//! server, container, or VM without Secret Service / D-Bus, or a scratch `UNBROWSE_HOME` asked to
//! keep its key locally). Both the root key and its BIP-39 seed entropy live inside a single
//! authenticated `keystore.age` file (mode `0600`, inside a `0700` folder) instead of plaintext
//! `root.key` / `root.key.seed`.
//!
//! Two unlock modes are supported:
//!
//! - **Passphrase mode (`AgeUnlock::Passphrase`, via `UNBROWSE_KEYSTORE_PASSPHRASE`):** encrypts
//!   `keystore.age` directly with `age::scrypt`. Zero unlocking material is written to disk.
//! - **Automatic machine-sealed mode (`AgeUnlock::MachineSealed`, zero-config default):** generates a
//!   fresh hybrid post-quantum `age::pq::Identity` (ML-KEM-768 + X25519), encrypts `keystore.age` to
//!   its recipient, and seals the identity into `<home>/.keystore.id` (`0600`) with XChaCha20-Poly1305
//!   keyed from a domain-separated SHA-256 KDF over `(machine_id, uid, 32-byte random salt)` with the
//!   binding mode authenticated in AAD.
//!
//! Honest security boundary: machine-sealed mode stops plaintext secret leaks (backups, dotfiles,
//! accidental copies, cross-machine exfiltration, bit-flips/tampering, and other OS users), but like
//! any unattended daemon key without a hardware TPM or human passphrase it does not stop a malicious
//! process already running as the exact same OS user on the exact same machine. Running agents under a
//! separate OS user (`unbrowse-node agent-user install`) or supplying `UNBROWSE_KEYSTORE_PASSPHRASE`
//! closes that boundary.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::{Mutex, OnceLock};

use age::secrecy::{ExposeSecret, SecretString};
use chacha20poly1305::aead::{Aead, KeyInit, Payload as AeadPayload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

use crate::keystore::{is_refusal, keep_private, FileStore, KeyStore, KeystoreError};

/// Default filename for the age-encrypted keystore inside the node's home folder.
pub const KEYSTORE_FILE: &str = "keystore.age";

/// Companion file holding the machine-sealed `age::pq::Identity` in zero-config mode.
pub const SEAL_FILE: &str = ".keystore.id";

const SEAL_NONCE_LEN: usize = 24;
const SEAL_SALT_LEN: usize = 32;
const BINDING_MACHINE_ID: &str = "machine-id";
const BINDING_USER_ONLY: &str = "user-only";

/// How an [`AgeKeyStore`] encrypts and unlocks `keystore.age`.
pub enum AgeUnlock {
    /// Encrypt/decrypt directly with an `age::scrypt` passphrase (`UNBROWSE_KEYSTORE_PASSPHRASE`).
    /// No identity file is written to disk.
    Passphrase {
        passphrase: SecretString,
        /// Optional scrypt `log_n` override (used only in tests; `None` uses `age`'s default).
        work_factor: Option<u8>,
    },
    /// Zero-config automatic mode: encrypt to a generated `age::pq::Identity` (ML-KEM-768 + X25519)
    /// whose secret key is sealed at `seal_path` bound to this machine and OS user.
    MachineSealed {
        seal_path: PathBuf,
        /// Optional machine-id override for deterministic unit testing (`None` reads the real host).
        machine_id_override: Option<Option<String>>,
    },
}

impl AgeUnlock {
    /// Zero-config machine-sealed unlock storing the sealed identity at `seal_path`.
    pub fn machine_sealed(seal_path: PathBuf) -> Self {
        Self::MachineSealed { seal_path, machine_id_override: None }
    }

    /// Hardened passphrase unlock using `age::scrypt` with `age`'s default work factor.
    pub fn passphrase(passphrase: impl Into<String>) -> Self {
        Self::Passphrase { passphrase: SecretString::from(passphrase.into()), work_factor: None }
    }
}

/// Encrypted payload stored inside `keystore.age`, wiped from memory on drop.
#[derive(Default, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct Payload {
    v: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    seed: Option<String>,
}

/// On-disk envelope for the sealed `age::pq::Identity` in machine-sealed mode.
#[derive(Serialize, Deserialize)]
struct SealedId {
    v: u8,
    binding: String,
    salt: String,
    sealed: String,
}

/// An encrypted on-disk [`KeyStore`] backed by `age` v0.13.
pub struct AgeKeyStore {
    path: PathBuf,
    unlock: AgeUnlock,
    /// Optional legacy plaintext `root.key` to migrate into `keystore.age` on first read.
    legacy_file: Option<PathBuf>,
    /// Optional OS keystore to migrate from on first read (unavailable OS keystores are passed over;
    /// explicit owner refusals are preserved).
    migrate_from: Option<Box<dyn KeyStore + Send + Sync>>,
    /// Serializes read-modify-write updates (`set` and `set_seed`) within this process.
    io_lock: Mutex<()>,
}

impl AgeKeyStore {
    /// Creates an `AgeKeyStore` at `path` using `unlock`.
    pub fn new(
        path: PathBuf,
        unlock: AgeUnlock,
        legacy_file: Option<PathBuf>,
        migrate_from: Option<Box<dyn KeyStore + Send + Sync>>,
    ) -> Self {
        Self { path, unlock, legacy_file, migrate_from, io_lock: Mutex::new(()) }
    }

    /// Path to the encrypted `keystore.age` file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read_payload(&self) -> Result<Option<Payload>, KeystoreError> {
        keep_private(&self.path)?;
        let ciphertext = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(KeystoreError::Unavailable(format!("{}: {e}", self.path.display()))),
        };
        let plain = self.decrypt_bytes(&ciphertext)?;
        let payload: Payload = serde_json::from_slice(&plain)
            .map_err(|e| KeystoreError::Unavailable(format!("{}: corrupt keystore payload: {e}", self.path.display())))?;
        if payload.v != 1 {
            return Err(KeystoreError::Unavailable(format!("{}: unsupported keystore version {}", self.path.display(), payload.v)));
        }
        Ok(Some(payload))
    }

    fn write_payload(&self, payload: &Payload) -> Result<(), KeystoreError> {
        keep_private(&self.path)?;
        let plain = Zeroizing::new(
            serde_json::to_vec(payload)
                .map_err(|e| KeystoreError::Unavailable(format!("{}: serialize keystore payload: {e}", self.path.display())))?,
        );
        let ciphertext = self.encrypt_bytes(&plain)?;
        unbrowse_files::private::write(&self.path, &ciphertext)
            .map_err(|e| KeystoreError::Unavailable(format!("{}: {e}", self.path.display())))
    }

    fn encrypt_bytes(&self, plain: &[u8]) -> Result<Vec<u8>, KeystoreError> {
        let encryptor = match &self.unlock {
            AgeUnlock::Passphrase { passphrase, work_factor: None } => age::Encryptor::with_user_passphrase(passphrase.clone()),
            AgeUnlock::Passphrase { passphrase, work_factor: Some(log_n) } => {
                let mut recipient = age::scrypt::Recipient::new(passphrase.clone());
                recipient.set_work_factor(*log_n);
                age::Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))
                    .map_err(|e| KeystoreError::Unavailable(format!("{}: age encryptor setup failed: {e}", self.path.display())))?
            }
            AgeUnlock::MachineSealed { seal_path, machine_id_override } => {
                let identity = load_or_create_sealed_identity(seal_path, machine_id_override.as_ref())?;
                let recipient = identity.to_public();
                age::Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))
                    .map_err(|e| KeystoreError::Unavailable(format!("{}: age encryptor setup failed: {e}", self.path.display())))?
            }
        };
        let mut out = Vec::new();
        let mut writer = encryptor
            .wrap_output(&mut out)
            .map_err(|e| KeystoreError::Unavailable(format!("{}: age encryption failed: {e}", self.path.display())))?;
        writer
            .write_all(plain)
            .map_err(|e| KeystoreError::Unavailable(format!("{}: age write failed: {e}", self.path.display())))?;
        writer
            .finish()
            .map_err(|e| KeystoreError::Unavailable(format!("{}: age finish failed: {e}", self.path.display())))?;
        Ok(out)
    }

    fn decrypt_bytes(&self, ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>, KeystoreError> {
        let decryptor = age::Decryptor::new(ciphertext)
            .map_err(|e| KeystoreError::Unavailable(format!("{}: invalid age keystore header: {e}", self.path.display())))?;
        let mut plain = Zeroizing::new(Vec::new());
        match &self.unlock {
            AgeUnlock::Passphrase { passphrase, .. } => {
                if !decryptor.is_scrypt() {
                    return Err(KeystoreError::Unavailable(format!(
                        "{}: keystore was not encrypted with a passphrase (unset UNBROWSE_KEYSTORE_PASSPHRASE to unlock with the local sealed identity)",
                        self.path.display()
                    )));
                }
                let identity = age::scrypt::Identity::new(passphrase.clone());
                let mut reader = decryptor.decrypt(std::iter::once(&identity as &dyn age::Identity)).map_err(|e| {
                    KeystoreError::Unavailable(format!(
                        "{}: couldn't decrypt keystore with the supplied UNBROWSE_KEYSTORE_PASSPHRASE ({e})",
                        self.path.display()
                    ))
                })?;
                reader
                    .read_to_end(&mut plain)
                    .map_err(|e| KeystoreError::Unavailable(format!("{}: keystore authentication failed or file was modified ({e})", self.path.display())))?;
            }
            AgeUnlock::MachineSealed { seal_path, machine_id_override } => {
                if decryptor.is_scrypt() {
                    return Err(KeystoreError::Unavailable(format!(
                        "{}: keystore is encrypted with a passphrase; set UNBROWSE_KEYSTORE_PASSPHRASE to unlock it",
                        self.path.display()
                    )));
                }
                let identity = load_sealed_identity(seal_path, machine_id_override.as_ref())?
                    .ok_or_else(|| KeystoreError::Unavailable(format!("{}: missing sealed identity file {}", self.path.display(), seal_path.display())))?;
                let mut reader = decryptor.decrypt(std::iter::once(&identity as &dyn age::Identity)).map_err(|e| {
                    KeystoreError::Unavailable(format!("{}: couldn't decrypt keystore with local sealed identity ({e})", self.path.display()))
                })?;
                reader
                    .read_to_end(&mut plain)
                    .map_err(|e| KeystoreError::Unavailable(format!("{}: keystore authentication failed or file was modified ({e})", self.path.display())))?;
            }
        }
        Ok(plain)
    }

    /// Migrates a legacy plaintext `root.key` (and `root.key.seed`) or reachable OS keystore item
    /// into `keystore.age` on first read, verifying read-back before removing plaintext files.
    fn try_migrate(&self) -> Result<Option<Payload>, KeystoreError> {
        if let Some(legacy_path) = &self.legacy_file {
            if legacy_path.exists() {
                let legacy = FileStore::new(legacy_path.clone(), None);
                if let Some(secret) = legacy.get()? {
                    let seed = legacy.seed()?;
                    let payload = Payload {
                        v: 1,
                        key: Some(hex::encode(&*secret)),
                        seed: seed.as_ref().map(|s| hex::encode(&**s)),
                    };
                    self.write_payload(&payload)?;
                    // Verify encrypted read-back matches byte-for-byte before removing plaintext files.
                    let check = self.read_payload()?.ok_or_else(|| {
                        KeystoreError::Unavailable(format!("{}: migrated keystore could not be read back", self.path.display()))
                    })?;
                    if check.key != payload.key || check.seed != payload.seed {
                        return Err(KeystoreError::Unavailable(format!(
                            "{}: migrated keystore read-back mismatch; plaintext {} left untouched",
                            self.path.display(),
                            legacy_path.display()
                        )));
                    }
                    if let Err(e) = std::fs::remove_file(legacy_path) {
                        eprintln!("unbrowse-node: migrated {} into {}, but couldn't remove plaintext file: {e}", legacy_path.display(), self.path.display());
                    }
                    let mut seed_name = legacy_path.file_name().unwrap_or_default().to_os_string();
                    seed_name.push(".seed");
                    let legacy_seed = legacy_path.with_file_name(seed_name);
                    if legacy_seed.exists() {
                        let _ = std::fs::remove_file(&legacy_seed);
                    }
                    eprintln!("unbrowse-node: migrated plaintext {} into age-encrypted {}", legacy_path.display(), self.path.display());
                    return Ok(Some(payload));
                }
            }
        }
        let Some(old) = &self.migrate_from else { return Ok(None) };
        let found = match old.get() {
            Ok(found) => found,
            Err(e) if !is_refusal(&e) => {
                eprintln!("unbrowse-node: passing over unavailable OS keystore while checking for a previous key: {e}");
                None
            }
            Err(e) => return Err(e),
        };
        let Some(secret) = found else { return Ok(None) };
        let seed = match old.seed() {
            Ok(s) => s,
            Err(e) if !is_refusal(&e) => None,
            Err(e) => return Err(e),
        };
        let payload = Payload {
            v: 1,
            key: Some(hex::encode(&*secret)),
            seed: seed.as_ref().map(|s| hex::encode(&**s)),
        };
        self.write_payload(&payload)?;
        Ok(Some(payload))
    }
}

fn decode_hex_field(path: &Path, field: &str, value: &str) -> Result<Zeroizing<Vec<u8>>, KeystoreError> {
    hex::decode(value.trim())
        .map(Zeroizing::new)
        .map_err(|e| KeystoreError::Unavailable(format!("{}: invalid {field} hex: {e}", path.display())))
}

struct StoreLock(std::fs::File);

impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Cross-process OS advisory file lock serializing first-run initialization, migration, and updates to `keystore.age`
/// and `.keystore.id` across concurrent processes sharing the same home directory. Because the lock file is never
/// unlinked and the kernel releases the lock automatically on process exit or crash, stale lockfiles cannot race.
fn acquire_store_lock(store_path: &Path) -> Result<StoreLock, KeystoreError> {
    let lock_path = store_path.with_extension("lock");
    if let Some(parent) = lock_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| KeystoreError::Unavailable(format!("{}: {e}", lock_path.display())))?;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).truncate(false).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let f = opts
        .open(&lock_path)
        .map_err(|e| KeystoreError::Unavailable(format!("{}: {e}", lock_path.display())))?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(StoreLock(f)),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(KeystoreError::Unavailable(format!(
                    "{}: timed out waiting for keystore lock {}",
                    store_path.display(),
                    lock_path.display()
                )));
            }
            Err(e) => {
                return Err(KeystoreError::Unavailable(format!("{}: {e}", lock_path.display())));
            }
        }
    }
}

impl KeyStore for AgeKeyStore {
    fn get(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        let _guard = self.io_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _flock = acquire_store_lock(&self.path)?;
        if let Some(payload) = self.read_payload()? {
            return match payload.key.as_deref() {
                Some(k) if !k.is_empty() => Ok(Some(decode_hex_field(&self.path, "key", k)?)),
                _ => Ok(None),
            };
        }
        let Some(payload) = self.try_migrate()? else { return Ok(None) };
        match payload.key.as_deref() {
            Some(k) if !k.is_empty() => Ok(Some(decode_hex_field(&self.path, "key", k)?)),
            _ => Ok(None),
        }
    }

    fn set(&self, secret: &[u8]) -> Result<(), KeystoreError> {
        let _guard = self.io_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _flock = acquire_store_lock(&self.path)?;
        let mut payload = self.read_payload()?.unwrap_or(Payload { v: 1, key: None, seed: None });
        payload.v = 1;
        payload.key = Some(hex::encode(secret));
        self.write_payload(&payload)
    }

    fn seed(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        let _guard = self.io_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _flock = acquire_store_lock(&self.path)?;
        if let Some(payload) = self.read_payload()? {
            return match payload.seed.as_deref() {
                Some(s) if !s.is_empty() => Ok(Some(decode_hex_field(&self.path, "seed", s)?)),
                _ => Ok(None),
            };
        }
        let Some(payload) = self.try_migrate()? else { return Ok(None) };
        match payload.seed.as_deref() {
            Some(s) if !s.is_empty() => Ok(Some(decode_hex_field(&self.path, "seed", s)?)),
            _ => Ok(None),
        }
    }

    fn set_seed(&self, entropy: &[u8]) -> Result<(), KeystoreError> {
        let _guard = self.io_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _flock = acquire_store_lock(&self.path)?;
        let mut payload = self.read_payload()?.unwrap_or(Payload { v: 1, key: None, seed: None });
        payload.v = 1;
        payload.seed = (!entropy.is_empty()).then(|| hex::encode(entropy));
        self.write_payload(&payload)
    }

    fn init_if_absent(&self, entropy: &[u8], secret: &[u8]) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
        let _guard = self.io_lock.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _flock = acquire_store_lock(&self.path)?;
        if let Some(payload) = self.read_payload()? {
            if let Some(k) = payload.key.as_deref().filter(|k| !k.is_empty()) {
                return Ok(Some(decode_hex_field(&self.path, "key", k)?));
            }
        }
        if let Some(payload) = self.try_migrate()? {
            if let Some(k) = payload.key.as_deref().filter(|k| !k.is_empty()) {
                return Ok(Some(decode_hex_field(&self.path, "key", k)?));
            }
        }
        let payload = Payload {
            v: 1,
            key: Some(hex::encode(secret)),
            seed: (!entropy.is_empty()).then(|| hex::encode(entropy)),
        };
        self.write_payload(&payload)?;
        Ok(None)
    }
}

fn load_or_create_sealed_identity(
    seal_path: &Path,
    machine_id_override: Option<&Option<String>>,
) -> Result<age::pq::Identity, KeystoreError> {
    if let Some(existing) = load_sealed_identity(seal_path, machine_id_override)? {
        return Ok(existing);
    }
    let identity = age::pq::Identity::generate();
    let secret = identity.to_string();
    let (binding, machine_id) = match resolve_machine_id(machine_id_override) {
        Some(id) => (BINDING_MACHINE_ID, id),
        None => {
            eprintln!("unbrowse-node: no host machine-id found; sealing local age keystore identity to current OS user");
            (BINDING_USER_ONLY, String::new())
        }
    };
    let mut salt = [0u8; SEAL_SALT_LEN];
    getrandom::fill(&mut salt).map_err(|e| KeystoreError::Unavailable(format!("random source failed: {e}")))?;
    let mut nonce = [0u8; SEAL_NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(|e| KeystoreError::Unavailable(format!("random source failed: {e}")))?;
    let key = seal_key(binding, &machine_id, &salt);
    let aad = seal_aad(binding);
    let cipher = XChaCha20Poly1305::new((&*key).into());
    let body = cipher
        .encrypt(&XNonce::from(nonce), AeadPayload { msg: secret.expose_secret().as_bytes(), aad: aad.as_bytes() })
        .map_err(|_| KeystoreError::Unavailable(format!("{}: couldn't seal local age identity", seal_path.display())))?;
    let mut sealed = Vec::with_capacity(SEAL_NONCE_LEN + body.len());
    sealed.extend_from_slice(&nonce);
    sealed.extend_from_slice(&body);
    let envelope = SealedId {
        v: 1,
        binding: binding.to_string(),
        salt: hex::encode(salt),
        sealed: hex::encode(sealed),
    };
    let bytes = serde_json::to_vec(&envelope)
        .map_err(|e| KeystoreError::Unavailable(format!("{}: serialize sealed identity: {e}", seal_path.display())))?;
    if let Some(parent) = seal_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| KeystoreError::Unavailable(format!("{}: {e}", seal_path.display())))?;
    }
    // Write the full sealed envelope to a private sibling temp file and publish atomically via `hard_link` so an
    // interrupted write can never leave an empty or partial `.keystore.id` at `seal_path` and never overwrites an
    // existing sealed identity created by another caller.
    let mut rand_suffix = [0u8; 8];
    getrandom::fill(&mut rand_suffix).map_err(|e| KeystoreError::Unavailable(format!("random source failed: {e}")))?;
    let tmp_name = format!(
        ".{}.{}.{}.tmp",
        seal_path.file_name().and_then(|n| n.to_str()).unwrap_or("keystore.id"),
        std::process::id(),
        hex::encode(rand_suffix)
    );
    let tmp_path = seal_path.with_file_name(tmp_name);
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    if let Err(e) = opts.open(&tmp_path).and_then(|mut f| {
        f.write_all(&bytes)?;
        f.sync_all()
    }) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(KeystoreError::Unavailable(format!("{}: {e}", seal_path.display())));
    }
    match std::fs::hard_link(&tmp_path, seal_path) {
        Ok(()) => {
            let _ = std::fs::remove_file(&tmp_path);
            Ok(identity)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let _ = std::fs::remove_file(&tmp_path);
            load_sealed_identity(seal_path, machine_id_override)?.ok_or_else(|| {
                KeystoreError::Unavailable(format!("{}: sealed identity vanished after creation", seal_path.display()))
            })
        }
        Err(e) if matches!(e.kind(), std::io::ErrorKind::Unsupported | std::io::ErrorKind::PermissionDenied) => {
            if let Some(existing) = load_sealed_identity(seal_path, machine_id_override)? {
                let _ = std::fs::remove_file(&tmp_path);
                return Ok(existing);
            }
            if let Err(re) = std::fs::rename(&tmp_path, seal_path) {
                let _ = std::fs::remove_file(&tmp_path);
                return Err(KeystoreError::Unavailable(format!("{}: {re}", seal_path.display())));
            }
            Ok(identity)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp_path);
            Err(KeystoreError::Unavailable(format!("{}: {e}", seal_path.display())))
        }
    }
}

fn load_sealed_identity(
    seal_path: &Path,
    machine_id_override: Option<&Option<String>>,
) -> Result<Option<age::pq::Identity>, KeystoreError> {
    keep_private(seal_path)?;
    let raw = match std::fs::read(seal_path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(KeystoreError::Unavailable(format!("{}: {e}", seal_path.display()))),
    };
    let envelope: SealedId = serde_json::from_slice(&raw)
        .map_err(|e| KeystoreError::Unavailable(format!("{}: corrupt sealed identity: {e}", seal_path.display())))?;
    if envelope.v != 1 {
        return Err(KeystoreError::Unavailable(format!("{}: unsupported sealed identity version {}", seal_path.display(), envelope.v)));
    }
    let machine_id = match envelope.binding.as_str() {
        BINDING_MACHINE_ID => resolve_machine_id(machine_id_override).ok_or_else(|| {
            KeystoreError::Unavailable(format!(
                "{}: sealed identity is bound to a host machine-id, but none is readable here",
                seal_path.display()
            ))
        })?,
        BINDING_USER_ONLY => String::new(),
        other => {
            return Err(KeystoreError::Unavailable(format!(
                "{}: unknown sealed identity binding {other:?}",
                seal_path.display()
            )));
        }
    };
    let salt_bytes = hex::decode(envelope.salt.trim())
        .map_err(|e| KeystoreError::Unavailable(format!("{}: invalid salt hex: {e}", seal_path.display())))?;
    let salt: [u8; SEAL_SALT_LEN] = salt_bytes
        .try_into()
        .map_err(|_| KeystoreError::Unavailable(format!("{}: invalid salt length", seal_path.display())))?;
    let sealed = hex::decode(envelope.sealed.trim())
        .map_err(|e| KeystoreError::Unavailable(format!("{}: invalid sealed hex: {e}", seal_path.display())))?;
    let (nonce, body) = sealed
        .split_first_chunk::<SEAL_NONCE_LEN>()
        .ok_or_else(|| KeystoreError::Unavailable(format!("{}: truncated sealed identity", seal_path.display())))?;
    let key = seal_key(&envelope.binding, &machine_id, &salt);
    let aad = seal_aad(&envelope.binding);
    let cipher = XChaCha20Poly1305::new((&*key).into());
    let plain = cipher
        .decrypt(&XNonce::from(*nonce), AeadPayload { msg: body, aad: aad.as_bytes() })
        .map(Zeroizing::new)
        .map_err(|_| {
            KeystoreError::Unavailable(format!(
                "{}: couldn't unseal local age identity (wrong machine/user or tampered file)",
                seal_path.display()
            ))
        })?;
    let text = Zeroizing::new(
        String::from_utf8(plain.to_vec())
            .map_err(|_| KeystoreError::Unavailable(format!("{}: unsealed identity is not UTF-8", seal_path.display())))?,
    );
    let identity = age::pq::Identity::from_str(text.trim())
        .map_err(|e| KeystoreError::Unavailable(format!("{}: unsealed identity failed to parse: {e}", seal_path.display())))?;
    Ok(Some(identity))
}

fn seal_aad(binding: &str) -> String {
    format!("unbrowse/age-keystore-id/v1|{binding}")
}

fn seal_key(binding: &str, machine_id: &str, salt: &[u8; SEAL_SALT_LEN]) -> Zeroizing<[u8; 32]> {
    let user = current_user_binding();
    let mut h = Sha256::new();
    h.update(b"unbrowse/age-keystore-seal/v1\0");
    h.update(binding.as_bytes());
    h.update(b"\0");
    h.update(machine_id.as_bytes());
    h.update(b"\0");
    h.update(user.as_bytes());
    h.update(b"\0");
    h.update(salt);
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&h.finalize());
    key
}

fn current_user_binding() -> String {
    #[cfg(unix)]
    {
        crate::keystore::this_user().map(|u| format!("uid:{u}")).unwrap_or_else(|| "uid:unknown".into())
    }
    #[cfg(not(unix))]
    {
        std::env::var("USERNAME").unwrap_or_else(|_| "user:unknown".into())
    }
}

fn resolve_machine_id(override_val: Option<&Option<String>>) -> Option<String> {
    if let Some(custom) = override_val {
        return custom.clone().filter(|s| !s.trim().is_empty());
    }
    static HOST_ID: OnceLock<Option<String>> = OnceLock::new();
    HOST_ID.get_or_init(read_host_machine_id).clone()
}

fn read_host_machine_id() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        for p in ["/etc/machine-id", "/var/lib/dbus/machine-id", "/sys/class/dmi/id/product_uuid"] {
            if let Ok(s) = std::fs::read_to_string(p) {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
        None
    }
    #[cfg(target_os = "macos")]
    {
        // Try absolute `/usr/sbin/ioreg` first so restricted subprocess PATHs (`/usr/bin:/bin`) still find it.
        let out = ["/usr/sbin/ioreg", "ioreg"]
            .into_iter()
            .find_map(|bin| {
                std::process::Command::new(bin)
                    .args(["-rd1", "-c", "IOPlatformExpertDevice"])
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
            })?;
        let text = String::from_utf8(out.stdout).ok()?;
        for line in text.lines() {
            if line.contains("IOPlatformUUID") {
                if let Some((_, rhs)) = line.split_once('=') {
                    let val = rhs.trim().trim_matches('"').trim();
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
        }
        None
    }
    #[cfg(target_os = "windows")]
    {
        let sys_root = std::env::var_os("SystemRoot").unwrap_or_else(|| std::ffi::OsString::from(r"C:\Windows"));
        let abs = PathBuf::from(sys_root).join("System32").join("reg.exe");
        let out = [abs.as_os_str(), std::ffi::OsStr::new("reg")]
            .into_iter()
            .find_map(|bin| {
                std::process::Command::new(bin)
                    .args(["query", r"HKLM\SOFTWARE\Microsoft\Cryptography", "/v", "MachineGuid"])
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
            })?;
        let text = String::from_utf8(out.stdout).ok()?;
        for line in text.lines() {
            if line.contains("MachineGuid") {
                if let Some(val) = line.split_whitespace().last() {
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
        }
        None
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::load_or_create;
    use crate::keystore::MemoryStore;

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("unbrowse-agestore-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    struct FailingStore {
        fail: String,
    }

    impl KeyStore for FailingStore {
        fn get(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
            Err(KeystoreError::Unavailable(self.fail.clone()))
        }
        fn set(&self, _: &[u8]) -> Result<(), KeystoreError> {
            Err(KeystoreError::Unavailable(self.fail.clone()))
        }
        fn seed(&self) -> Result<Option<Zeroizing<Vec<u8>>>, KeystoreError> {
            Err(KeystoreError::Unavailable(self.fail.clone()))
        }
        fn set_seed(&self, _: &[u8]) -> Result<(), KeystoreError> {
            Err(KeystoreError::Unavailable(self.fail.clone()))
        }
    }

    #[test]
    fn age_store_round_trips_key_and_seed_encrypted_with_age_pq() {
        let dir = temp_dir("pq-roundtrip");
        let path = dir.join(KEYSTORE_FILE);
        let seal = dir.join(SEAL_FILE);
        let unlock = || AgeUnlock::MachineSealed {
            seal_path: seal.clone(),
            machine_id_override: Some(Some("machine-alpha-001".into())),
        };
        let store = AgeKeyStore::new(path.clone(), unlock(), None, None);
        assert!(store.get().unwrap().is_none());
        assert!(store.seed().unwrap().is_none());

        let created = load_or_create(&store).expect("creates encrypted root key and seed");
        let key_bytes = store.get().unwrap().unwrap();
        let seed_bytes = store.seed().unwrap().unwrap();
        let key_hex = hex::encode(&*key_bytes);
        let seed_hex = hex::encode(&*seed_bytes);

        // Ciphertext on disk must be standard age v1 and contain zero plaintext key/seed bytes.
        let disk = std::fs::read(&path).unwrap();
        assert!(disk.starts_with(b"age-encryption.org/v1\n"), "expected age v1 header");
        let disk_text = String::from_utf8_lossy(&disk);
        assert!(!disk_text.contains(&key_hex), "root key hex leaked into keystore.age");
        assert!(!disk_text.contains(&seed_hex), "seed hex leaked into keystore.age");
        let seal_text = std::fs::read_to_string(&seal).unwrap();
        assert!(!seal_text.contains("AGE-SECRET-KEY-"), "unsealed age identity leaked into .keystore.id");
        assert!(!seal_text.contains(&key_hex), "root key leaked into .keystore.id");

        // Re-open with a fresh store instance on the same machine: identical identity and seed.
        let reopened = AgeKeyStore::new(path.clone(), unlock(), None, None);
        assert_eq!(load_or_create(&reopened).unwrap().address, created.address);
        assert_eq!(reopened.seed().unwrap().unwrap().as_slice(), seed_bytes.as_slice());

        // Clearing seed preserves root key.
        reopened.set_seed(&[]).unwrap();
        assert!(reopened.seed().unwrap().is_none());
        assert_eq!(reopened.get().unwrap().unwrap().as_slice(), key_bytes.as_slice());

        // Cross-machine unseal must fail.
        let other_machine = AgeKeyStore::new(
            path.clone(),
            AgeUnlock::MachineSealed {
                seal_path: seal.clone(),
                machine_id_override: Some(Some("machine-beta-999".into())),
            },
            None,
            None,
        );
        assert!(other_machine.get().is_err(), "copied keystore.age + .keystore.id must not unseal on another machine");

        // Downgrading binding in .keystore.id from machine-id to user-only must fail AAD check.
        let orig_seal = std::fs::read(&seal).unwrap();
        let downgraded = seal_text.replace(BINDING_MACHINE_ID, BINDING_USER_ONLY);
        std::fs::write(&seal, downgraded).unwrap();
        assert!(reopened.get().is_err(), "binding downgrade in .keystore.id must fail AEAD authentication");
        std::fs::write(&seal, &orig_seal).unwrap();
        assert!(reopened.get().is_ok());

        // 1-bit ciphertext tamper in keystore.age must fail authentication.
        let mut tampered = std::fs::read(&path).unwrap();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        std::fs::write(&path, &tampered).unwrap();
        assert!(reopened.get().is_err(), "tampered keystore.age must fail authentication");
        std::fs::write(&path, &disk).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            std::fs::set_permissions(&seal, std::fs::Permissions::from_mode(0o644)).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(reopened.get().is_ok());
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(&seal).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);

            let linked_path = dir.join("linked.age");
            std::os::unix::fs::symlink(&path, &linked_path).unwrap();
            let linked = AgeKeyStore::new(linked_path, unlock(), None, None);
            assert!(linked.get().is_err(), "symlink in keystore.age place must be refused");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn age_store_passphrase_mode_keeps_no_seal_file_and_rejects_wrong_passphrase() {
        let dir = temp_dir("passphrase");
        let path = dir.join(KEYSTORE_FILE);
        let seal = dir.join(SEAL_FILE);
        let pass = |p: &str| AgeUnlock::Passphrase { passphrase: SecretString::from(p.to_string()), work_factor: Some(10) };

        let store = AgeKeyStore::new(path.clone(), pass("correct horse battery staple"), None, None);
        let created = load_or_create(&store).unwrap();
        assert!(path.exists());
        assert!(!seal.exists(), "passphrase mode must never write .keystore.id to disk");

        let disk = std::fs::read(&path).unwrap();
        assert!(disk.starts_with(b"age-encryption.org/v1\n"));
        assert!(String::from_utf8_lossy(&disk).contains("-> scrypt "));

        let right = AgeKeyStore::new(path.clone(), pass("correct horse battery staple"), None, None);
        assert_eq!(load_or_create(&right).unwrap().address, created.address);
        assert!(right.seed().unwrap().is_some());

        let wrong = AgeKeyStore::new(path.clone(), pass("wrong passphrase"), None, None);
        let err = wrong.get().unwrap_err().to_string();
        assert!(err.contains("UNBROWSE_KEYSTORE_PASSPHRASE"), "{err}");

        let machine_mode = AgeKeyStore::new(path.clone(), AgeUnlock::machine_sealed(seal.clone()), None, None);
        let mode_err = machine_mode.get().unwrap_err().to_string();
        assert!(mode_err.contains("UNBROWSE_KEYSTORE_PASSPHRASE"), "{mode_err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn age_store_migrates_legacy_plaintext_root_key_and_removes_plaintext() {
        let dir = temp_dir("legacy-migrate");
        let legacy_path = dir.join("root.key");
        let legacy_seed = dir.join("root.key.seed");
        let legacy_store = FileStore::new(legacy_path.clone(), None);
        let original = load_or_create(&legacy_store).unwrap();
        let orig_key = legacy_store.get().unwrap().unwrap();
        let orig_seed = legacy_store.seed().unwrap().unwrap();
        assert!(legacy_path.exists() && legacy_seed.exists());

        let path = dir.join(KEYSTORE_FILE);
        let seal = dir.join(SEAL_FILE);
        let store = AgeKeyStore::new(
            path.clone(),
            AgeUnlock::MachineSealed { seal_path: seal, machine_id_override: Some(Some("migrate-box".into())) },
            Some(legacy_path.clone()),
            None,
        );
        let migrated = load_or_create(&store).unwrap();
        assert!(!migrated.created, "migration preserves existing identity rather than creating a new one");
        assert_eq!(migrated.address, original.address);
        assert_eq!(store.get().unwrap().unwrap().as_slice(), orig_key.as_slice());
        assert_eq!(store.seed().unwrap().unwrap().as_slice(), orig_seed.as_slice());
        assert!(std::fs::read(&path).unwrap().starts_with(b"age-encryption.org/v1\n"));
        assert!(!legacy_path.exists(), "plaintext root.key must be removed after verified migration");
        assert!(!legacy_seed.exists(), "plaintext root.key.seed must be removed after verified migration");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn age_store_passes_over_unavailable_os_keystore_and_refuses_owner_cancel() {
        // Headless Linux: unavailable OS keystore is passed over cleanly and keystore.age is created.
        let dir = temp_dir("headless");
        let path = dir.join(KEYSTORE_FILE);
        let seal = dir.join(SEAL_FILE);
        let unavailable = FailingStore { fail: "Platform secure storage failure: No DBus session or Secret Service provider found".into() };
        let store = AgeKeyStore::new(
            path.clone(),
            AgeUnlock::MachineSealed { seal_path: seal.clone(), machine_id_override: Some(None) },
            None,
            Some(Box::new(unavailable)),
        );
        assert!(store.get().unwrap().is_none());
        let created = load_or_create(&store).expect("headless node creates encrypted keystore.age");
        assert!(path.exists());
        assert_eq!(load_or_create(&store).unwrap().address, created.address);
        let _ = std::fs::remove_dir_all(&dir);

        // Explicit owner refusal is still refused without creating keystore.age.
        let dir2 = temp_dir("cancel");
        let path2 = dir2.join(KEYSTORE_FILE);
        let seal2 = dir2.join(SEAL_FILE);
        let refused = FailingStore { fail: "User canceled the operation.".into() };
        let store2 = AgeKeyStore::new(
            path2.clone(),
            AgeUnlock::MachineSealed { seal_path: seal2, machine_id_override: Some(Some("mac-host".into())) },
            None,
            Some(Box::new(refused)),
        );
        let err = store2.get().unwrap_err().to_string();
        assert!(err.contains("User canceled"), "{err}");
        assert!(!path2.exists());
        let _ = std::fs::remove_dir_all(&dir2);

        // Reachable OS keystore migrates its key + seed into keystore.age.
        let dir3 = temp_dir("migrate-os");
        let path3 = dir3.join(KEYSTORE_FILE);
        let seal3 = dir3.join(SEAL_FILE);
        let os_mock = MemoryStore::default();
        let orig = load_or_create(&os_mock).unwrap();
        let orig_seed = os_mock.seed().unwrap().unwrap();
        let store3 = AgeKeyStore::new(
            path3.clone(),
            AgeUnlock::MachineSealed { seal_path: seal3, machine_id_override: Some(Some("linux-host".into())) },
            None,
            Some(Box::new(os_mock)),
        );
        let loaded = load_or_create(&store3).unwrap();
        assert!(!loaded.created);
        assert_eq!(loaded.address, orig.address);
        assert_eq!(store3.seed().unwrap().unwrap().as_slice(), orig_seed.as_slice());
        assert!(std::fs::read(&path3).unwrap().starts_with(b"age-encryption.org/v1\n"));
        let _ = std::fs::remove_dir_all(&dir3);
    }

    /// Regression (Nov 27 vs staging, C6): concurrent first-run processes creating `.keystore.id` and `keystore.age`
    /// in the same folder must never clobber `.keystore.id` and brick `keystore.age`; every caller must agree on one
    /// readable key and sealed identity.
    #[test]
    fn concurrent_first_run_age_stores_preserve_one_sealed_identity_and_key() {
        let dir = temp_dir("concurrent-init");
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(6));
        let mut handles = Vec::new();
        for _ in 0..6 {
            let dir = dir.clone();
            let b = barrier.clone();
            handles.push(std::thread::spawn(move || {
                let store = AgeKeyStore::new(
                    dir.join(KEYSTORE_FILE),
                    AgeUnlock::MachineSealed {
                        seal_path: dir.join(SEAL_FILE),
                        machine_id_override: Some(Some("race-host".into())),
                    },
                    None,
                    None,
                );
                b.wait();
                load_or_create(&store)
            }));
        }
        let mut addrs = Vec::new();
        for h in handles {
            let res = h.join().unwrap().expect("concurrent first-run must not brick keystore");
            addrs.push(res.address);
        }
        for a in &addrs {
            assert_eq!(a, &addrs[0], "all concurrent first-run callers must read the same address");
        }
        let check = AgeKeyStore::new(
            dir.join(KEYSTORE_FILE),
            AgeUnlock::MachineSealed {
                seal_path: dir.join(SEAL_FILE),
                machine_id_override: Some(Some("race-host".into())),
            },
            None,
            None,
        );
        assert_eq!(load_or_create(&check).unwrap().address, addrs[0]);
        // No leftover temp seal files remain on disk, and a pre-existing unlocked `.lock` file never blocks or races.
        let leftover_tmps: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftover_tmps.is_empty(), "temp seal files must be cleaned up: {leftover_tmps:?}");
        let _reacquire = acquire_store_lock(&dir.join(KEYSTORE_FILE)).expect("reacquiring persistent flock succeeds");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
