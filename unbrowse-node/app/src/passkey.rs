//! Website passkeys in the vault. On unless the owner turns it off (`unbrowse-node passkey off`, Settings `passkeys`,
//! or `UNBROWSE_PASSKEYS=0`, which wins either way), and never on a site the owner names (`passkey never <site>`,
//! Settings `passkeys_never`).
//!
//! A headless browser has no authenticator, so a site that asks for a passkey ("verify it's you") stops an agent
//! until a person acts. When the node signs in to a site (it fills a vault login there), it attaches a virtual
//! authenticator (Chrome's WebAuthn domain, over DevTools) to the site's pages for a while: a passkey the site offers
//! to make then, on its own or through its "add a passkey" prompt, is made on that authenticator and kept in the
//! vault. A site that never offers one gets nothing, and the node never goes looking for a site's settings page. The
//! owner can also enrol one by hand (`passkey enrol <site>`). From then on, whenever the node's browser is on that
//! site, the node attaches the authenticator with the credential loaded, so the site's passkey prompt completes with
//! no one there, and the signature counter goes back into the vault. A site the vault has a login for and no passkey
//! gets no authenticator, only a guard in its pages that refuses a passkey prompt at once, so the site offers its
//! other ways in: the headless browser has no one to answer, and a sign-in that asks for a passkey first would wait for good.
//!
//! What is kept, and where: `passkeys.json` lists each passkey by site, account and a short name. The credential
//! itself (its id, user handle, private key and counter) is sealed (`unbrowse_core::Sealer`, under a key derived from
//! the root key in the Keychain) and never written in the clear, logged, shown, or sent to a peer: nothing here is
//! announced or served, it is this node's alone, like its logins. Only the browser's pages get it, and Chrome checks
//! the passkey's site against the page before it signs. A credential a site makes when no enrolment is waiting (no
//! sign-in just now, no `passkey enrol`) is not kept. Every enrolment, automatic or by hand, and every sign-in with a
//! stored passkey is a line in the activity log (the site and when, nothing more); the list says how each passkey
//! was enrolled.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_browser_core::cdp::client::CdpClient;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use unbrowse_core::{KeyStore, RootKey, Sealer};
use unbrowse_learn::identity::site_of;
use zeroize::Zeroize;

use crate::store::{self, Activity};
use crate::sync::Locked;

/// What an owner is told when passkeys are off.
pub const OFF: &str = "passkeys are off: `unbrowse-node passkey on` turns them back on, unless UNBROWSE_PASSKEYS=0 is set, which wins";

/// What the owner is told the first time the node starts with passkeys on.
pub const NOTICE: &str = "passkeys are on: when this node signs in to a site with a vault login and the site offers to make a passkey, the \
node accepts it and keeps it sealed in the vault, so whoever controls this node can sign in as you there. \
Turn it off with `unbrowse-node passkey off` (or UNBROWSE_PASSKEYS=0), or for one site with `unbrowse-node passkey never <site>`; \
`unbrowse-node passkey list` shows what it holds";

/// How long after a sign-in a passkey the site offers is kept.
const AFTER_SIGN_IN_MINUTES: u64 = 10;

/// How a passkey came into the vault.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    /// The site offered it after the node signed in there.
    Auto,
    /// The owner asked for it (`passkey enrol`). Passkeys kept before automatic enrolment read as this.
    #[default]
    Manual,
}

impl How {
    pub fn name(self) -> &'static str {
        match self {
            How::Auto => "auto",
            How::Manual => "manual",
        }
    }
}

/// One passkey, as `passkeys.json` keeps it: who and where in the clear, the credential sealed.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Passkey {
    /// A short name for it, from its credential id; never the id itself.
    pub id: String,
    /// The site it signs in to: the credential's relying party, as the site named it (`google.com`).
    pub site: String,
    /// The account the site made it for, as the site named it, if it did.
    #[serde(default)]
    pub account: String,
    pub created: u64,
    /// When the node last signed in with it.
    #[serde(default)]
    pub used: Option<u64>,
    /// How it was enrolled.
    #[serde(default)]
    pub how: How,
    /// The credential, sealed, in base64. Never shown: [`View`] is what leaves the node's files.
    sealed: String,
}

/// A passkey as the owner sees it: no credential, no key, no counter.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct View {
    pub id: String,
    pub site: String,
    pub account: String,
    pub created: u64,
    pub used: Option<u64>,
    pub how: How,
}

impl From<&Passkey> for View {
    fn from(p: &Passkey) -> View {
        View { id: p.id.clone(), site: p.site.clone(), account: p.account.clone(), created: p.created, used: p.used, how: p.how }
    }
}

/// The credential, as the browser's virtual authenticator holds it. Lives only in memory and sealed on disk; the
/// strings are wiped when it is dropped.
#[derive(Serialize, Deserialize)]
struct Secret {
    credential_id: String,
    rp_id: String,
    #[serde(default)]
    user_handle: String,
    private_key: String,
    sign_count: u64,
    #[serde(default)]
    resident: bool,
    #[serde(default)]
    user_name: String,
    #[serde(default)]
    backup_eligibility: Option<bool>,
    #[serde(default)]
    backup_state: Option<bool>,
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.credential_id.zeroize();
        self.user_handle.zeroize();
        self.private_key.zeroize();
    }
}

impl Secret {
    /// A credential as DevTools gives it (`WebAuthn.Credential`).
    fn from_cdp(c: &Value) -> Option<Secret> {
        let s = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        let secret = Secret {
            credential_id: s("credentialId"),
            rp_id: s("rpId"),
            user_handle: s("userHandle"),
            private_key: s("privateKey"),
            sign_count: c.get("signCount").and_then(Value::as_u64).unwrap_or(0),
            resident: c.get("isResidentCredential").and_then(Value::as_bool).unwrap_or(false),
            user_name: s("userName"),
            backup_eligibility: c.get("backupEligibility").and_then(Value::as_bool),
            backup_state: c.get("backupState").and_then(Value::as_bool),
        };
        (!secret.credential_id.is_empty() && !secret.rp_id.is_empty() && !secret.private_key.is_empty()).then_some(secret)
    }

    /// The credential as `WebAuthn.addCredential` takes it.
    fn to_cdp(&self) -> Value {
        let mut c = json!({
            "credentialId": self.credential_id,
            "isResidentCredential": self.resident,
            "rpId": self.rp_id,
            "privateKey": self.private_key,
            "signCount": self.sign_count,
        });
        if !self.user_handle.is_empty() {
            c["userHandle"] = json!(self.user_handle);
        }
        if !self.user_name.is_empty() {
            c["userName"] = json!(self.user_name);
        }
        if let Some(b) = self.backup_eligibility {
            c["backupEligibility"] = json!(b);
        }
        if let Some(b) = self.backup_state {
            c["backupState"] = json!(b);
        }
        c
    }
}

/// The short name a credential goes by: the start of its id's hash, so the list names it without holding it.
fn short_id(credential_id: &str) -> String {
    hex::encode(&Sha256::digest(credential_id.as_bytes())[..6])
}

/// Whether a passkey for relying party `rp_id` belongs on `site`: the same registrable site, never a lookalike.
fn fits(rp_id: &str, site: &str) -> bool {
    let s = site_of(rp_id);
    !s.is_empty() && s == site_of(site)
}

/// The site an owner named, as an origin (`https://accounts.google.com`) or a host: its registrable site.
pub fn site_arg(given: &str) -> Result<String, String> {
    let given = given.trim();
    let host = match url::Url::parse(given) {
        Ok(u) if u.host_str().is_some() => u.host_str().unwrap_or_default().to_string(),
        _ => given.trim_start_matches("https://").trim_start_matches("http://").split(['/', ':']).next().unwrap_or_default().to_string(),
    };
    let site = site_of(&host);
    if site.is_empty() || !(site.contains('.') || site == "localhost") {
        return Err("name the site, like google.com or https://accounts.google.com".into());
    }
    Ok(site)
}

/// Whether passkeys are on: `UNBROWSE_PASSKEYS` when it says, else the owner's setting (on unless turned off).
pub fn enabled() -> bool {
    enabled_in(&store::home())
}

/// The owner's settings kept in `dir`.
fn settings_in(dir: &Path) -> store::Settings {
    store::read_json(&dir.join("settings.json"), &unbrowse_files::SETTINGS)
}

fn enabled_in(dir: &Path) -> bool {
    flag(std::env::var("UNBROWSE_PASSKEYS").ok().as_deref(), settings_in(dir).passkeys)
}

/// Whether the node may enrol or use a passkey on `site`: passkeys on, and the site not one the owner said never to.
fn allowed_in(dir: &Path, site: &str) -> Result<(), String> {
    if !enabled_in(dir) {
        return Err(OFF.into());
    }
    if settings_in(dir).passkeys_never.iter().any(|s| fits(s, site)) {
        return Err(format!("passkeys are off for {}: the owner said never (`unbrowse-node passkey allow {}` undoes it)", site_of(site), site_of(site)));
    }
    Ok(())
}

fn flag(env: Option<&str>, setting: bool) -> bool {
    match env.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "true" | "on" | "yes") => true,
        Some("0" | "false" | "off" | "no") => false,
        _ => setting,
    }
}

/// Turns passkeys on or off in the owner's settings.
pub fn set_enabled(on: bool) -> Result<(), String> {
    let _held = store::settings_held();
    let mut s = store::load_settings();
    s.passkeys = on;
    store::save_settings(&s)
}

/// Says never (or, `never` false, no longer never) to passkeys on one site: it is never enrolled on, and its kept
/// passkeys are never used, until the owner allows it again. Says the site, as kept.
pub fn set_never(site: &str, never: bool) -> Result<String, String> {
    set_never_in(&store::home(), site, never)
}

fn set_never_in(dir: &Path, site: &str, never: bool) -> Result<String, String> {
    let site = site_arg(site)?;
    let mut s = settings_in(dir);
    s.passkeys_never.retain(|n| site_of(n) != site);
    if never {
        s.passkeys_never.push(site.clone());
        s.passkeys_never.sort();
    }
    store::write_json(&dir.join("settings.json"), &unbrowse_files::SETTINGS, &s)?;
    Ok(site)
}

/// The sites the owner said never to.
pub fn never() -> Vec<String> {
    store::load_settings().passkeys_never
}

/// Tells the owner, once, that passkeys are on and how to turn them off: the first time the node starts with them on.
pub fn announce() {
    let seen = store::home().join("passkeys.notice");
    if enabled() && !seen.exists() {
        println!("{NOTICE}");
        let _ = std::fs::create_dir_all(store::home());
        let _ = std::fs::write(seen, format!("{}\n", store::now()));
    }
}

/// The sealer for passkeys, from the root key.
pub fn sealer(keys: &dyn KeyStore) -> Result<Sealer, String> {
    Ok(Sealer::from_root(&RootKey::load(keys).map_err(|e| e.to_string())?, "passkey"))
}

// ---- the vault's list ----

fn file(dir: &Path) -> PathBuf {
    dir.join("passkeys.json")
}

/// Every passkey kept in `dir`.
pub fn list_in(dir: &Path) -> Vec<Passkey> {
    store::read_json(&file(dir), &unbrowse_files::PASSKEYS)
}

/// The passkeys this node keeps, as the owner sees them.
pub fn list() -> Vec<View> {
    list_in(&store::home()).iter().map(View::from).collect()
}

/// What a sealed credential is bound to: its entry's site and name.
fn about(p: &Passkey) -> Vec<u8> {
    format!("unbrowse/passkey/v1|{}|{}", p.site, p.id).into_bytes()
}

fn seal_into(sealer: &Sealer, p: &mut Passkey, s: &Secret) -> Result<(), String> {
    let plain = zeroize::Zeroizing::new(serde_json::to_vec(s).map_err(|e| e.to_string())?);
    let sealed = sealer.seal(&about(p), &plain).map_err(|e| e.to_string())?;
    p.sealed = base64::engine::general_purpose::STANDARD.encode(sealed);
    Ok(())
}

fn open(sealer: &Sealer, p: &Passkey) -> Result<Secret, String> {
    let sealed = base64::engine::general_purpose::STANDARD.decode(&p.sealed).map_err(|_| format!("passkey {} is damaged", p.id))?;
    let plain = sealer.open(&about(p), &sealed).map_err(|e| format!("passkey {}: {e}", p.id))?;
    serde_json::from_slice(&plain).map_err(|_| format!("passkey {} is damaged", p.id))
}

/// Keeps a credential in `dir`'s vault, sealed. The same credential again replaces its entry.
fn keep(dir: &Path, sealer: &Sealer, s: &Secret, how: How) -> Result<Passkey, String> {
    let _held = store::hold_file(&file(dir))?;
    let mut all = list_in(dir);
    let id = short_id(&s.credential_id);
    let mut p = Passkey { id: id.clone(), site: s.rp_id.clone(), account: s.user_name.clone(), created: store::now(), used: None, how, sealed: String::new() };
    seal_into(sealer, &mut p, s)?;
    all.retain(|k| k.id != id);
    all.push(p.clone());
    store::write_json(&file(dir), &unbrowse_files::PASSKEYS, &all)?;
    Ok(p)
}

/// The credentials kept in `dir` for `site`, opened.
fn secrets_for(dir: &Path, sealer: &Sealer, site: &str) -> Vec<(Passkey, Secret)> {
    list_in(dir).into_iter().filter(|p| fits(&p.site, site)).filter_map(|p| open(sealer, &p).ok().map(|s| (p, s))).collect()
}

/// Writes a passkey's new signature counter back, sealed, and when it was used.
fn set_count(dir: &Path, sealer: &Sealer, id: &str, count: u64, used: Option<u64>) -> Result<(), String> {
    let _held = store::hold_file(&file(dir))?;
    let mut all = list_in(dir);
    let p = all.iter_mut().find(|p| p.id == id).ok_or("no such passkey")?;
    let mut s = open(sealer, p)?;
    if count > s.sign_count {
        s.sign_count = count;
        seal_into(sealer, p, &s)?;
    }
    if used.is_some() {
        p.used = used;
    }
    store::write_json(&file(dir), &unbrowse_files::PASSKEYS, &all)
}

/// Removes a passkey from `dir`'s vault.
pub fn remove_in(dir: &Path, id: &str) -> Result<View, String> {
    let _held = store::hold_file(&file(dir))?;
    let mut all = list_in(dir);
    let i = all.iter().position(|p| p.id == id.trim()).ok_or("no such passkey: `unbrowse-node passkey list` names them")?;
    let gone = all.remove(i);
    store::write_json(&file(dir), &unbrowse_files::PASSKEYS, &all)?;
    Ok(View::from(&gone))
}

/// Removes a passkey from the vault, and says what is left to do: the site still lists it.
pub fn remove(id: &str, who: &str) -> Result<String, String> {
    let gone = remove_in(&store::home(), id)?;
    note(&store::home(), who, &gone.site, "Removed a stored passkey", None);
    let account = if gone.account.is_empty() { String::new() } else { format!(" for {}", gone.account) };
    Ok(format!(
        "removed passkey {}{account} on {}. The site still lists it: delete it on {}'s account page (security, passkeys) too, or anyone holding a copy could still sign in with it",
        gone.id, gone.site, gone.site
    ))
}

fn note(dir: &Path, who: &str, site: &str, what: &str, note: Option<String>) {
    store::log_activity_in(dir, &Activity {
        at: store::now(),
        who: who.into(),
        site: site.into(),
        what: what.into(),
        kind: "vault".into(),
        result: "done".into(),
        ms: None,
        unb: None,
        tx: None,
        note,
    });
}

// ---- importing ----
//
// A passkey leaves its authenticator only where the authenticator lets it. Password managers that keep passkeys as
// data can export them: Bitwarden in its unencrypted JSON export (`login.fido2Credentials`), any manager that writes
// the FIDO Alliance's Credential Exchange Format (a `passkey` credential), and KeePassXC one at a time (`.passkey`).
// The private key in each is a PKCS#8 key, which the browser's virtual authenticator takes as it is. Platform
// authenticators don't let one out to a file: iCloud Keychain and Google Password Manager hand passkeys only to another
// credential manager app on the same device (the Credential Exchange Protocol), and Windows Hello and security keys
// never release them. For those sites the owner enrols a new passkey for the node instead ([`enrol`]).

/// Where a passkey import's reader finds nothing it can use, and what the owner can do instead.
pub const NONE_IN_FILE: &str = "no passkeys in this file. A passkey comes out of a password manager that exports them: Bitwarden's unencrypted .json export, a FIDO Credential Exchange (CXF) .json, or KeePassXC's .passkey. iCloud Keychain, Google Password Manager, Windows Hello and security keys never let one out to a file: for those sites, enrol a new passkey for the node with `unbrowse-node passkey enrol <site>`";

/// What a passkey import did: the passkeys it kept (no credential, key or counter), and counts of the rest.
#[derive(Debug, Default, Serialize)]
pub struct Imported {
    pub added: Vec<View>,
    /// Already in the vault: the vault's own copy, with its counter, is kept.
    pub known: usize,
    /// Passkeys left out, counted by why.
    pub skipped: Vec<(String, usize)>,
}

/// How many passkeys an export holds, read without a key: to say what an import would take while passkeys are off.
pub fn count_in(text: &str) -> usize {
    let (found, skipped) = read_export(text);
    found.len() + skipped.iter().map(|(_, n)| n).sum::<usize>()
}

/// Imports the passkeys in an export into the vault, sealed like an enrolled one, as the owner's own (`How::Manual`).
/// Not while passkeys are off, and never for a site the owner said never to.
pub fn import(text: &str, keys: &dyn KeyStore, who: &str) -> Result<Imported, String> {
    import_in(&store::home(), &sealer(keys)?, text, who)
}

fn import_in(dir: &Path, sealer: &Sealer, text: &str, who: &str) -> Result<Imported, String> {
    if !enabled_in(dir) {
        return Err(OFF.into());
    }
    if serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}').trim()).is_ok_and(|v| encrypted(&v)) {
        return Err("this export is encrypted: export it again as plain JSON, import it, then delete the file".into());
    }
    let (found, skipped) = read_export(text);
    if found.is_empty() && skipped.is_empty() {
        return Err(NONE_IN_FILE.into());
    }
    let mut done = Imported { skipped, ..Default::default() };
    for s in found {
        if list_in(dir).iter().any(|p| p.id == short_id(&s.credential_id)) {
            done.known += 1;
            continue;
        }
        if allowed_in(dir, &s.rp_id).is_err() {
            let why = "a site you said never to passkeys on (`unbrowse-node passkey allow <site>` undoes it)";
            match done.skipped.iter_mut().find(|(w, _)| w == why) {
                Some((_, n)) => *n += 1,
                None => done.skipped.push((why.into(), 1)),
            }
            continue;
        }
        let p = keep(dir, sealer, &s, How::Manual)?;
        // The site and when, as every passkey line says: no account, no credential.
        note(dir, who, &p.site, "Imported a passkey", None);
        done.added.push(View::from(&p));
    }
    Ok(done)
}

/// The passkeys in an export, whichever manager wrote it, and counts of those left out by why. Every object in the
/// JSON is looked at, so the envelope (Bitwarden's items, CXF's accounts, a lone `.passkey`) doesn't matter: a passkey
/// is known by its fields.
fn read_export(text: &str) -> (Vec<Secret>, Vec<(String, usize)>) {
    let Ok(v) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}').trim()) else { return (Vec::new(), Vec::new()) };
    if encrypted(&v) {
        return (Vec::new(), Vec::new());
    }
    let (mut found, mut skipped) = (Vec::new(), Vec::<(String, usize)>::new());
    let mut each = |c: &Value| {
        let Some(read) = exported(c) else { return };
        match read {
            Ok(s) if !found.iter().any(|f: &Secret| f.credential_id == s.credential_id) => found.push(s),
            Ok(_) => {}
            Err(why) => match skipped.iter_mut().find(|(w, _)| *w == why) {
                Some((_, n)) => *n += 1,
                None => skipped.push((why, 1)),
            },
        }
    };
    walk(&v, &mut each);
    (found, skipped)
}

/// Whether an export is encrypted (Bitwarden's account- or password-protected export): its fields don't read here.
fn encrypted(v: &Value) -> bool {
    v["encrypted"].as_bool() == Some(true) || v["passwordProtected"].as_bool() == Some(true)
}

fn walk(v: &Value, f: &mut impl FnMut(&Value)) {
    match v {
        Value::Object(m) => {
            f(v);
            m.values().for_each(|x| walk(x, f));
        }
        Value::Array(a) => a.iter().for_each(|x| walk(x, f)),
        _ => {}
    }
}

/// One passkey read from an export, if `c` is one: `None` when it isn't a passkey at all, `Err` with why when it is
/// one the node can't use.
fn exported(c: &Value) -> Option<Result<Secret, String>> {
    let s = |k: &str| c.get(k).and_then(Value::as_str).map(str::trim).unwrap_or_default().to_string();
    // Bitwarden: keyValue (base64url PKCS#8), credentialId ("b64.<base64url>" or a UUID), counter and discoverable as strings.
    // CXF: a "passkey" credential with key (base64url PKCS#8). KeePassXC: privateKey (PEM) and relyingParty.
    let (key, credential_id, rp_id, user_name, counter, resident) = if c.get("keyValue").is_some() && c.get("rpId").is_some() {
        if !matches!(s("keyAlgorithm").as_str(), "" | "ECDSA") || !matches!(s("keyCurve").as_str(), "" | "P-256") {
            return Some(Err(UNSUPPORTED.into()));
        }
        let counter = c.get("counter").and_then(|n| n.as_u64().or_else(|| n.as_str().and_then(|t| t.trim().parse().ok()))).unwrap_or(0);
        (b64(&s("keyValue")), bitwarden_id(&s("credentialId")), s("rpId"), s("userName"), counter, s("discoverable") != "false")
    } else if c.get("type").and_then(Value::as_str) == Some("passkey") && c.get("key").is_some() {
        (b64(&s("key")), b64(&s("credentialId")), s("rpId"), s("username"), 0, true)
    } else if c.get("privateKey").is_some() && c.get("relyingParty").is_some() {
        (pem(&s("privateKey")), b64(&s("credentialId")), s("relyingParty"), s("username"), 0, true)
    } else {
        return None;
    };
    let (Some(key), Some(credential_id)) = (key, credential_id) else { return Some(Err("its key or id doesn't read".into())) };
    let rp_id = rp_id.trim_start_matches("https://").trim_end_matches('/').to_ascii_lowercase();
    if site_of(&rp_id).is_empty() || !(rp_id.contains('.') || rp_id == "localhost") {
        return Some(Err("it names no site".into()));
    }
    if !p256(&key) {
        return Some(Err(UNSUPPORTED.into()));
    }
    let user_handle = ["userHandle"].iter().find_map(|k| c.get(*k).and_then(Value::as_str)).and_then(b64).map(|h| STD.encode(h)).unwrap_or_default();
    Some(Ok(Secret {
        credential_id: STD.encode(credential_id),
        rp_id,
        user_handle,
        private_key: STD.encode(&*key),
        sign_count: counter,
        resident,
        user_name,
        // A password manager's passkeys are synced ones: backup-eligible and backed up, as the site saw them made.
        backup_eligibility: Some(true),
        backup_state: Some(true),
    }))
}

const UNSUPPORTED: &str = "not a P-256 key (the browser's authenticator signs with ECDSA P-256 only)";

const STD: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

/// Bytes from base64 in either alphabet, padded or not, as exporters write it.
fn b64(text: &str) -> Option<zeroize::Zeroizing<Vec<u8>>> {
    let clean: String = text.chars().filter(|c| !c.is_whitespace() && *c != '=').map(|c| match c {
        '+' => '-',
        '/' => '_',
        c => c,
    }).collect();
    if clean.is_empty() {
        return None;
    }
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(clean).ok().map(zeroize::Zeroizing::new)
}

/// A Bitwarden credential id: `b64.` and base64url, or a UUID (its 16 bytes), as Bitwarden's clients encode it.
fn bitwarden_id(text: &str) -> Option<zeroize::Zeroizing<Vec<u8>>> {
    if let Some(rest) = text.strip_prefix("b64.") {
        return b64(rest);
    }
    let hex: String = text.chars().filter(|c| *c != '-').collect();
    if hex.len() == 32 {
        if let Ok(bytes) = hex::decode(&hex) {
            return Some(zeroize::Zeroizing::new(bytes));
        }
    }
    b64(text)
}

/// A PEM private key's DER: a PKCS#8 key as it is, a SEC1 EC key wrapped into PKCS#8 for P-256.
fn pem(text: &str) -> Option<zeroize::Zeroizing<Vec<u8>>> {
    let label = text.lines().find_map(|l| l.trim().strip_prefix("-----BEGIN ")?.strip_suffix("-----").map(String::from))?;
    let body: String = text.lines().filter(|l| !l.trim().starts_with("-----")).collect();
    let der = b64(&body)?;
    match label.as_str() {
        "PRIVATE KEY" => Some(der),
        // A SEC1 key names its curve inside; PKCS#8 wraps it with the algorithm in front.
        "EC PRIVATE KEY" if contains(&der, P256) => {
            let mut algo = vec![0x30, (EC_KEY.len() + P256.len()) as u8];
            algo.extend_from_slice(EC_KEY);
            algo.extend_from_slice(P256);
            let mut body = vec![0x02, 0x01, 0x00];
            body.extend_from_slice(&algo);
            body.extend(der_len(0x04, der.len()));
            body.extend_from_slice(&der);
            let mut out = der_len(0x30, body.len());
            out.extend_from_slice(&body);
            Some(zeroize::Zeroizing::new(out))
        }
        _ => None,
    }
}

/// A DER tag and length.
fn der_len(tag: u8, n: usize) -> Vec<u8> {
    match n {
        0..=0x7f => vec![tag, n as u8],
        0x80..=0xff => vec![tag, 0x81, n as u8],
        _ => vec![tag, 0x82, (n >> 8) as u8, n as u8],
    }
}

/// The DER of the EC public key algorithm (1.2.840.10045.2.1) and of the P-256 curve (1.2.840.10045.3.1.7).
const EC_KEY: &[u8] = &[0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
const P256: &[u8] = &[0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];

/// Whether a PKCS#8 key is an EC key on P-256: its algorithm and curve are both named in it.
fn p256(der: &[u8]) -> bool {
    der.first() == Some(&0x30) && contains(der, EC_KEY) && contains(der, P256)
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

// ---- the browser's authenticator ----

/// Where a browser's DevTools answer: the node's own browser for a site, or an address the owner gave.
#[derive(Clone, Debug)]
pub enum Browser {
    /// The node's browser for the site (`browse::cdp_of`): all its pages are the site's.
    Node,
    /// A DevTools address the owner named: `ws://…`, `http://host:port` or a port on 127.0.0.1. Only its pages on the
    /// site get the authenticator.
    At(String),
}

impl Browser {
    fn name(&self) -> String {
        match self {
            Browser::Node => "node".into(),
            Browser::At(a) => a.clone(),
        }
    }
}

/// A browser being watched for one site: its authenticator holds the site's passkeys while the browser runs.
struct Guard {
    site: String,
    at: String,
    /// Until when (ms) a new credential the site makes is kept, and why: a sign-in just now, or an enrolment the
    /// owner asked for.
    armed: Mutex<Option<(u64, How)>>,
    alive: AtomicBool,
    /// Its watcher reached the browser: what a second caller finding this guard waits for.
    up: AtomicBool,
    /// Only refuses passkey prompts, with no authenticator: a site the vault has a login for and no passkey. Nothing
    /// can be made or signed here, and a guard with the authenticator takes over when one is wanted.
    bare: bool,
}

static GUARDS: Mutex<Vec<Arc<Guard>>> = Mutex::new(Vec::new());

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn guard_of(site: &str, at: &str) -> Option<Arc<Guard>> {
    let mut all = GUARDS.locked();
    all.retain(|g| g.alive.load(Ordering::SeqCst));
    all.iter().find(|g| g.site == site && g.at == at).cloned()
}

/// Whether an agent's script waits on `site` in the node's browser: the vault holds a passkey for it there, or the
/// owner is enrolling one. A script runs in the page's own world, where no wrapper of `navigator.credentials` holds
/// (`CredentialsContainer.prototype.get` is always there): it could ask the authenticator, which needs no one present,
/// to sign a challenge of its own, and carry the assertion off the node for a lasting sign-in elsewhere. Passkeys are
/// used only through the node's own flow: the site's page asks, from a click. An automatic enrolment a sign-in opened
/// is closed by the script instead, so a passkey made after it is refused, never kept.
pub fn holds_scripts(site: &str) -> bool {
    holds_scripts_in(&store::home(), site)
}

fn holds_scripts_in(dir: &Path, site: &str) -> bool {
    if allowed_in(dir, site).is_ok() && list_in(dir).iter().any(|p| fits(&p.site, site)) {
        return true;
    }
    let watching: Vec<Arc<Guard>> = {
        let mut all = GUARDS.locked();
        all.retain(|g| g.alive.load(Ordering::SeqCst));
        all.iter().filter(|g| g.at == Browser::Node.name() && fits(&g.site, site)).cloned().collect()
    };
    let mut held = false;
    for g in watching {
        let mut armed = g.armed.locked();
        match *armed {
            Some((until, How::Manual)) if until > now_ms() => held = true,
            Some((_, How::Auto)) => *armed = None,
            _ => {}
        }
    }
    held
}

/// Refuses the node's authenticator to `site`'s browser while a tab an agent's script ran in is open there: what the
/// script left behind (a timer, a listener) could ask the authenticator once it holds a passkey. Asked as a guard starts
/// and again before a passkey goes onto a page: a guard already watching takes one the owner imports or enrols later.
fn no_script_left_behind(site: &str, browser: &Browser) -> Result<(), String> {
    if matches!(browser, Browser::Node) && crate::browse::script_may_have_run_on_any(|s| fits(s, site)) {
        return Err(format!(
            "an agent's script ran in a tab of {}'s browser, and what it left there could ask for a passkey: the node brings no passkey to it until those tabs are closed",
            site_of(site)
        ));
    }
    Ok(())
}

/// Has a guard hold `site`'s passkeys in `browser`, once it is up: the one already watching, or a new one on its own
/// thread for as long as the browser answers.
fn watch(site: &str, browser: &Browser, ws: Option<String>, sealer: Sealer, dir: PathBuf) -> Result<Arc<Guard>, String> {
    watch_as(site, browser, ws, sealer, dir, false)
}

/// [`watch`], or with `bare` a guard that only refuses passkey prompts. A bare guard gives way to one that holds
/// passkeys: it ends on its next tick, and it never had an authenticator to leave behind.
fn watch_as(site: &str, browser: &Browser, ws: Option<String>, sealer: Sealer, dir: PathBuf, bare: bool) -> Result<Arc<Guard>, String> {
    let found = {
        // Registered before it is up, so two browse commands at once start one guard, not two authenticators.
        let mut all = GUARDS.locked();
        all.retain(|g| g.alive.load(Ordering::SeqCst));
        match all.iter().find(|g| g.site == site && g.at == browser.name()).cloned() {
            Some(g) if bare || !g.bare => Ok(g),
            other => {
                if let Some(g) = other {
                    g.alive.store(false, Ordering::SeqCst);
                    all.retain(|g| g.alive.load(Ordering::SeqCst));
                }
                let g = Arc::new(Guard { site: site.to_string(), at: browser.name(), armed: Mutex::new(None), alive: AtomicBool::new(true), up: AtomicBool::new(false), bare });
                all.push(g.clone());
                Err(g)
            }
        }
    };
    let g = match found {
        Ok(g) => return once_up(g),
        Err(g) => g,
    };
    let (ready, up) = std::sync::mpsc::channel();
    let (g2, browser) = (g.clone(), browser.clone());
    std::thread::spawn(move || {
        let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(rt) => rt,
            Err(e) => {
                g2.alive.store(false, Ordering::SeqCst);
                let _ = ready.send(Err(e.to_string()));
                return;
            }
        };
        let done = rt.block_on(run(&g2, &browser, ws, &sealer, &dir, &ready));
        g2.alive.store(false, Ordering::SeqCst);
        // An enrolment the owner asked for ended with its browser: they are told, or they wait on a passkey no one keeps.
        if matches!(g2.armed.locked().take(), Some((until, How::Manual)) if until > now_ms()) {
            note(&dir, "This node", &g2.site, "Stopped waiting to enrol a passkey: its browser went away", None);
        }
        if let Err(e) = done {
            let _ = ready.send(Err(e.clone()));
            eprintln!("passkeys: {}: {e}", g2.site);
        }
    });
    let up = match up.recv_timeout(Duration::from_secs(20)) {
        Ok(Ok(())) => return Ok(g),
        Ok(Err(e)) => e,
        Err(_) => "the browser's DevTools didn't answer".into(),
    };
    g.alive.store(false, Ordering::SeqCst);
    Err(up)
}

/// `g`, once the watcher another caller started has reached the browser, as a guard this caller started itself is
/// returned: a guard that isn't up yet refuses nothing and holds nothing.
fn once_up(g: Arc<Guard>) -> Result<Arc<Guard>, String> {
    let until = Instant::now() + Duration::from_secs(20);
    while !g.up.load(Ordering::SeqCst) {
        if !g.alive.load(Ordering::SeqCst) || Instant::now() >= until {
            return Err("the browser's DevTools didn't answer".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(g)
}

/// Signs in with stored passkeys in the node's browser for `site`, if the vault holds any for it: called around every
/// browse command. A site the vault holds a login for and no passkey gets a bare guard: a site can ask for a passkey
/// before any password (Google does), and the browser has no one to answer, so the sign-in would wait for good. Other
/// sites are left as they are: the guard changes what a page can read of `navigator.credentials`, and only a sign-in
/// needs it. Quiet and cheap when passkeys are off, the site has neither, or the browser is already watched.
pub fn on_browse(site: &str, keys: &dyn KeyStore) {
    let home = store::home();
    if allowed_in(&home, site).is_err() {
        return;
    }
    let holds = list_in(&home).iter().any(|p| fits(&p.site, site));
    match guard_of(site, "node") {
        Some(g) if !(g.bare && holds) => return,
        None if !holds && !has_login(site) => return,
        _ => {}
    }
    if holds {
        if let Err(e) = no_script_left_behind(site, &Browser::Node) {
            return eprintln!("passkeys: {e}");
        }
    }
    let Some(ws) = crate::browse::cdp_of(site) else { return };
    let Ok(sealer) = sealer(keys) else { return };
    if let Err(e) = watch_as(site, &Browser::Node, Some(ws), sealer, home, !holds) {
        eprintln!("passkeys: {site}: {e}");
    }
}

/// Whether the vault holds a login for `site`.
fn has_login(site: &str) -> bool {
    crate::vault::list().into_iter().any(|l| crate::vault::Ref { site: l.site, account: l.account, new: false, code: false }.fits(site))
}

/// Whose sign-in a page just saw: the owner's own act on it, or a vault login an agent filled.
///
/// A passkey signs in as the owner with no password and no second factor, so one an agent could make would be a
/// credential stronger than the agent's own key — and every key on the node as strong as the weakest of them. So only
/// the owner's own act arms an automatic enrolment; an agent's fill arms nothing, and the owner enrols one with
/// `passkey enrol <site>` or from the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignIn {
    Owner,
    Agent,
}

/// A sign-in has just happened on `site` in the node's own browser: for the next few minutes, a passkey the site
/// offers to make is made on the node's authenticator and kept — when the sign-in was the owner's own (`SignIn::Owner`).
/// Nothing happens when passkeys are off, the owner said never to the site, the site offers none, or an agent filled
/// the login (`SignIn::Agent`): returns `None` then.
pub fn signed_in(by: SignIn, site: &str, keys: &dyn KeyStore) -> Option<Armed> {
    if by != SignIn::Owner {
        return None;
    }
    let home = store::home();
    if allowed_in(&home, site).is_err() {
        return None;
    }
    match after_sign_in(site, &Browser::Node, keys, home) {
        Ok(armed) => Some(armed),
        Err(e) => {
            eprintln!("passkeys: {site}: {e}");
            None
        }
    }
}

/// Arms an automatic enrolment on `site` in `browser`, after a sign-in there.
fn after_sign_in(site: &str, browser: &Browser, keys: &dyn KeyStore, dir: PathBuf) -> Result<Armed, String> {
    let site = site_arg(site)?;
    allowed_in(&dir, &site)?;
    let g = start(&site, browser, sealer(keys)?, dir)?;
    Ok(arm(&g, &site, AFTER_SIGN_IN_MINUTES, How::Auto))
}

/// The longest a site stays armed, whatever was asked.
const MOST_ARMED_MINUTES: u64 = 30;

/// How long `passkey enrol --wait` has anything to wait for: past this, nothing is armed and nothing can be kept, and the
/// command would sit out the rest of what it was asked before saying so.
pub fn enrol_wait_secs(asked: u64) -> u64 {
    asked.min(MOST_ARMED_MINUTES * 60)
}

/// Has `g` keep the next passkey its site makes, for `minutes`. A wait already longer stays; one the owner asked for
/// stays the owner's.
fn arm(g: &Guard, site: &str, minutes: u64, how: How) -> Armed {
    let mut armed = g.armed.locked();
    let mut until = now_ms() + minutes.clamp(1, MOST_ARMED_MINUTES) * 60_000;
    let mut how = how;
    if let Some((was, was_how)) = *armed {
        if was > now_ms() {
            until = until.max(was);
            if was_how == How::Manual {
                how = How::Manual;
            }
        }
    }
    *armed = Some((until, how));
    let how = match how {
        How::Manual => format!("on {site}, open the account's security settings and add a passkey (\"Create a passkey\"); the node keeps the one it makes"),
        How::Auto => format!("a passkey {site} offers to make in the next {minutes} minutes is kept"),
    };
    Armed { site: site.to_string(), until, how }
}

/// What an enrolment waits for.
#[derive(Debug, Serialize)]
pub struct Armed {
    pub site: String,
    /// Until when (ms since the epoch) a passkey the site makes is kept.
    pub until: u64,
    pub how: String,
}

/// Arms an enrolment for `site` in `browser` for `minutes`: the next passkey the site makes there is kept. The
/// browser must already be open on the site, signed in; the site's own "add a passkey" flow, driven by the owner or
/// an agent, then makes the credential on the node's authenticator.
pub fn enrol(site: &str, browser: &Browser, minutes: u64, keys: &dyn KeyStore) -> Result<Armed, String> {
    enrol_in(site, browser, minutes, keys, store::home())
}

fn enrol_in(site: &str, browser: &Browser, minutes: u64, keys: &dyn KeyStore, dir: PathBuf) -> Result<Armed, String> {
    let site = site_arg(site)?;
    allowed_in(&dir, &site)?;
    let g = start(&site, browser, sealer(keys)?, dir.clone())?;
    *g.armed.locked() = None;
    let armed = arm(&g, &site, minutes, How::Manual);
    note(&dir, "You", &site, "Waiting to enrol a passkey", None);
    Ok(armed)
}

/// Starts holding `site`'s stored passkeys in `browser`, for a browser the node doesn't run (`Browser::At`); the
/// node's own browser is watched by itself as it browses. Says how many passkeys it holds.
pub fn use_in(site: &str, browser: &Browser, keys: &dyn KeyStore) -> Result<usize, String> {
    hold(site, browser, keys, store::home())
}

fn hold(site: &str, browser: &Browser, keys: &dyn KeyStore, dir: PathBuf) -> Result<usize, String> {
    let site = site_arg(site)?;
    allowed_in(&dir, &site)?;
    let held = list_in(&dir).iter().filter(|p| fits(&p.site, &site)).count();
    if held == 0 {
        return Err(format!("the vault holds no passkey for {site}: enrol one first"));
    }
    start(&site, browser, sealer(keys)?, dir)?;
    Ok(held)
}

fn start(site: &str, browser: &Browser, sealer: Sealer, dir: PathBuf) -> Result<Arc<Guard>, String> {
    no_script_left_behind(site, browser)?;
    let ws = match browser {
        Browser::Node => Some(crate::browse::cdp_of(site).ok_or(format!("open {site} in the node's browser and sign in first: its browser isn't running"))?),
        Browser::At(_) => None,
    };
    watch(site, browser, ws, sealer, dir)
}

/// The DevTools WebSocket for an address the owner gave: on this machine only, since the credential crosses it.
async fn devtools(at: &str) -> Result<String, String> {
    let at = at.trim();
    let bad = || format!("{at} isn't a DevTools address on this machine: give ws://127.0.0.1:…, http://127.0.0.1:port or a port");
    let with_scheme = if at.contains("://") { at.to_string() } else if at.bytes().all(|b| b.is_ascii_digit()) { format!("http://127.0.0.1:{at}") } else { format!("http://{at}") };
    let u = url::Url::parse(&with_scheme).map_err(|_| bad())?;
    if !local(u.host_str().unwrap_or_default()) {
        return Err(format!("{at} is another machine: a passkey goes over DevTools in the clear, so only a browser on this machine gets one"));
    }
    match u.scheme() {
        "ws" => Ok(with_scheme),
        "http" => agent_browser_core::cdp::discovery::discover_cdp_url(u.host_str().unwrap_or_default(), u.port().ok_or_else(bad)?, None).await,
        _ => Err(bad()),
    }
}

/// Whether a DevTools host is this machine.
fn local(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// One page's authenticator.
struct Page {
    session: String,
    authenticator: String,
    /// How many of the site's passkeys the page's script was last told the authenticator holds.
    held: Option<usize>,
    /// The page script's id in the browser, so a new count replaces it.
    script: Option<String>,
}

/// The page function the page script reports each passkey request through.
const BINDING: &str = "__unbrowsePasskey";

/// Test only: drops the next guard sent into a page, as a navigation can.
#[cfg(test)]
static LOSE_NEXT_GUARD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Test only: drops the next binding added to a page, the same way.
#[cfg(test)]
static LOSE_NEXT_BINDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Runs in every page a guard watches, before the site's own scripts. Neither Chrome's virtual authenticator with no
/// credential nor a headless Chrome with no authenticator ever answers a passkey sign-in: with no UI there is no one
/// to pick another way, so the site's "Verifying it's you" waits for good and its "Try another way" does nothing. With none held, such a request
/// fails at once as a person's "cancel" would, and the site offers its other ways in. A passkey the site offers to
/// make, and the autofill kind of sign-in (`mediation: "conditional"`), still go to the authenticator. Each request
/// is reported (its shape, never a secret), so a site that refuses a passkey says what it asked for.
const PAGE_GUARD: &str = r#"(()=>{try{window.__unbrowseHeld=HELD;const c=navigator.credentials;if(!c||c.__unbrowse)return;
const say=o=>{try{window.__unbrowsePasskey&&window.__unbrowsePasskey(JSON.stringify(o))}catch(e){}};
const brief=pk=>{const s=pk.authenticatorSelection||{};return{rp:pk.rpId||(pk.rp&&pk.rp.id),uv:pk.userVerification||s.userVerification,
attachment:s.authenticatorAttachment,residentKey:s.residentKey||s.requireResidentKey,attestation:pk.attestation,hints:pk.hints,
algs:(pk.pubKeyCredParams||[]).map(p=>p.alg),allow:(pk.allowCredentials||[]).length,exclude:(pk.excludeCredentials||[]).length,
extensions:Object.keys(pk.extensions||{})}};
const g=c.get.bind(c),m=c.create.bind(c);
c.get=function(o){const pk=o&&o.publicKey;if(pk&&o.mediation!=='conditional'&&!(window.__unbrowseHeld>0)){
say(Object.assign({op:'get',answer:'refused at once: the node holds no passkey here'},brief(pk)));
return Promise.reject(new DOMException('The operation either timed out or was not allowed.','NotAllowedError'))}
const p=g(o);if(pk)p.then(()=>say(Object.assign({op:'get',answer:'ok'},brief(pk))),e=>say(Object.assign({op:'get',answer:e.name+': '+e.message},brief(pk))));return p};
c.create=function(o){const pk=o&&o.publicKey;const p=m(o);
if(pk)p.then(r=>say(Object.assign({op:'create',answer:'ok'},brief(pk))),e=>say(Object.assign({op:'create',answer:e.name+': '+e.message},brief(pk))));return p};
Object.defineProperty(c,'__unbrowse',{value:true})}catch(e){}})()"#;

struct Watcher<'a> {
    cdp: CdpClient,
    guard: &'a Guard,
    browser: &'a Browser,
    sealer: &'a Sealer,
    dir: &'a Path,
    pages: HashMap<String, Page>,
    /// Each passkey the authenticators hold, by short name: the highest counter seen.
    known: HashMap<String, u64>,
    /// The counter each passkey's last sign-in was logged at.
    heard: HashMap<String, u64>,
    /// Credentials the site made with no enrolment asked for, already refused.
    refused: HashSet<String>,
    /// Credentials an enrolment took that the vault couldn't write, and how each was enrolled. The site holds their
    /// public key and nothing else holds their private key: a page's authenticator can go at any time (another DevTools
    /// session leaving turns it off), so they wait here, off any page's say, and each pass tries again.
    unkept: HashMap<String, (How, Secret)>,
    /// Kept passkeys are being held off the page: a script may have run on the site (`no_script_left_behind`).
    held_off: bool,
}

const EVENTS: &[&str] =
    &["WebAuthn.credentialAdded", "WebAuthn.credentialAsserted", "Target.targetCreated", "Target.targetInfoChanged", "Runtime.bindingCalled"];

async fn run(g: &Guard, browser: &Browser, ws: Option<String>, sealer: &Sealer, dir: &Path, ready: &std::sync::mpsc::Sender<Result<(), String>>) -> Result<(), String> {
    let ws = match (ws, browser) {
        (Some(ws), _) => ws,
        (None, Browser::At(at)) => devtools(at).await?,
        (None, Browser::Node) => return Err("the node's browser isn't running".into()),
    };
    let cdp = CdpClient::connect(&ws).await.map_err(|e| format!("couldn't reach the browser's DevTools: {e}"))?;
    let mut events = cdp.subscribe_methods(EVENTS);
    cdp.send_command("Target.setDiscoverTargets", Some(json!({ "discover": true })), None).await?;
    let mut w = Watcher { cdp, guard: g, browser, sealer, dir, pages: HashMap::new(), known: HashMap::new(), heard: HashMap::new(), refused: HashSet::new(), unkept: HashMap::new(), held_off: false };
    w.reconcile().await?;
    g.up.store(true, Ordering::SeqCst);
    let _ = ready.send(Ok(()));
    let mut tick = tokio::time::interval(Duration::from_millis(750));
    loop {
        tokio::select! {
            e = events.recv() => {
                let Some(e) = e else { break };
                match e.method.as_str() {
                    "WebAuthn.credentialAsserted" => w.asserted(&e.params),
                    // The event carries the credential whole: kept or refused now, before anything can turn the page's
                    // authenticator off and take the credential with it.
                    "WebAuthn.credentialAdded" => w.added(&e.params["credential"]),
                    "Target.targetCreated" | "Target.targetInfoChanged" => w.consider(&e.params["targetInfo"]).await,
                    "Runtime.bindingCalled" if e.params["name"] == BINDING => w.reported(e.params["payload"].as_str().unwrap_or_default()),
                    _ => {}
                }
                if e.method.starts_with("WebAuthn.") && w.reconcile().await.is_err() {
                    break;
                }
            }
            _ = tick.tick() => {
                if w.reconcile().await.is_err() {
                    break;
                }
                w.reassert().await;
            }
        }
    }
    // What the vault never took goes with this watch: the owner hears, since the site still lists it.
    if !w.unkept.is_empty() {
        note(dir, "Node", &g.site, "Lost a new passkey: the vault couldn't keep it before its browser went", Some("the site may list it: delete it on the site's account page, then enrol again".into()));
    }
    let _ = w.cdp.close().await;
    Ok(())
}

impl Watcher<'_> {
    fn site(&self) -> &str {
        &self.guard.site
    }

    /// Attaches the authenticator to a page that should have it: every page of the node's browser for the site (it
    /// is the site's own, so the authenticator is there before the page asks), or a page on the site in another.
    async fn consider(&mut self, t: &Value) {
        let (id, kind, url) = (t["targetId"].as_str().unwrap_or_default(), t["type"].as_str().unwrap_or_default(), t["url"].as_str().unwrap_or_default());
        if kind != "page" || id.is_empty() || self.pages.contains_key(id) {
            return;
        }
        let on_site = url::Url::parse(url).ok().and_then(|u| u.host_str().map(|h| fits(h, self.site()))).unwrap_or(false);
        if matches!(self.browser, Browser::At(_)) && !on_site {
            return;
        }
        if let Ok(page) = self.attach(id).await {
            self.pages.insert(id.to_string(), page);
        }
    }

    async fn attach(&self, target: &str) -> Result<Page, String> {
        let s = self.cdp.send_command("Target.attachToTarget", Some(json!({ "targetId": target, "flatten": true })), None).await?;
        let session = s["sessionId"].as_str().ok_or("no session")?.to_string();
        let authenticator = if self.guard.bare { String::new() } else { self.arm(&session).await? };
        // The page script reports through a binding. A binding is delivered
        // without the runtime domain being enabled — a live test in the browser
        // engine covers exactly that — and that domain is readable from the
        // page, so enabling it would cost more than the binding gains.
        #[cfg(test)]
        let lost = LOSE_NEXT_BINDING.swap(false, std::sync::atomic::Ordering::SeqCst);
        #[cfg(not(test))]
        let lost = false;
        if !lost {
            let _ = self.cdp.send_command("Runtime.addBinding", Some(json!({ "name": BINDING })), Some(&session)).await;
        }
        let mut page = Page { session, authenticator, held: None, script: None };
        let held = list_in(self.dir).iter().filter(|p| fits(&p.site, self.site())).count();
        self.tell(&mut page, held).await;
        Ok(page)
    }

    /// Tells a page's script how many of the site's passkeys the authenticator holds: in the page now, and in every
    /// document it loads next.
    async fn tell(&self, page: &mut Page, held: usize) {
        if page.held == Some(held) {
            return;
        }
        let source = PAGE_GUARD.replace("HELD", &held.to_string());
        if let Some(old) = page.script.take() {
            let _ = self.cdp.send_command("Page.removeScriptToEvaluateOnNewDocument", Some(json!({ "identifier": old })), Some(&page.session)).await;
        }
        if let Ok(r) = self.cdp.send_command("Page.addScriptToEvaluateOnNewDocument", Some(json!({ "source": source })), Some(&page.session)).await {
            page.script = r["identifier"].as_str().map(String::from);
        }
        #[cfg(test)]
        let lost = LOSE_NEXT_GUARD.swap(false, std::sync::atomic::Ordering::SeqCst);
        #[cfg(not(test))]
        let lost = false;
        if !lost {
            let _ = self.cdp.send_command("Runtime.evaluate", Some(json!({ "expression": source })), Some(&page.session)).await;
        }
        page.held = Some(held);
    }

    /// Puts the binding and the guard in every page again. Nothing answers for the sends in `attach` and `tell`: a page in
    /// the middle of a navigation can lose them, and nothing else would send them again. With no guard a site's sign-in
    /// waits for good; with no binding the guard runs but can report nothing. Both do nothing in a page that has them, so
    /// this is safe on every tick, and it keeps the count the guard reads fresh.
    async fn reassert(&self) {
        for page in self.pages.values() {
            let _ = self.cdp.send_command("Runtime.addBinding", Some(json!({ "name": BINDING })), Some(&page.session)).await;
            if let Some(held) = page.held {
                let source = PAGE_GUARD.replace("HELD", &held.to_string());
                let _ = self.cdp.send_command("Runtime.evaluate", Some(json!({ "expression": source })), Some(&page.session)).await;
            }
        }
    }

    /// A passkey request a page reported: its shape and how it ended, for the owner to read when a site refuses one.
    fn reported(&self, payload: &str) {
        let v: Value = serde_json::from_str(payload).unwrap_or_default();
        let (op, answer) = (v["op"].as_str().unwrap_or("?"), v["answer"].as_str().unwrap_or("?"));
        eprintln!("passkeys: {}: {op} -> {answer} {payload}", self.site());
        if op == "create" || answer != "ok" {
            note(self.dir, "Node", self.site(), &format!("Passkey {op} request: {answer}"), Some(payload.chars().take(600).collect()));
        }
    }

    /// Turns on a page's virtual authenticator over `session`, and says its id. Chrome turns a page's authenticators
    /// off whenever any DevTools session on it detaches (another client's included), so this runs again then.
    async fn arm(&self, session: &str) -> Result<String, String> {
        let session = session.to_string();
        self.cdp.send_command("WebAuthn.enable", Some(json!({ "enableUI": false })), Some(&session)).await?;
        let options = json!({
            "protocol": "ctap2",
            "ctap2Version": "ctap2_1",
            "transport": "internal",
            "hasResidentKey": true,
            "hasUserVerification": true,
            "isUserVerified": true,
            "automaticPresenceSimulation": true,
            // What a platform authenticator offers today; a site asking for one of these on its new passkey
            // otherwise gets an authenticator that looks older than any it trusts.
            "hasPrf": true,
            "hasLargeBlob": true,
            "hasCredBlob": true,
            "hasHmacSecret": true,
            // Device-bound: the passkey lives on this node only, and says so (backup eligibility and state off).
            "defaultBackupEligibility": false,
            "defaultBackupState": false,
        });
        let a = self.cdp.send_command("WebAuthn.addVirtualAuthenticator", Some(json!({ "options": options })), Some(&session)).await?;
        Ok(a["authenticatorId"].as_str().ok_or("no authenticator")?.to_string())
    }

    /// A sign-in with a stored passkey, as the browser reports it: one line in the activity log.
    fn asserted(&mut self, p: &Value) {
        let c = &p["credential"];
        let id = short_id(c["credentialId"].as_str().unwrap_or_default());
        if !self.known.contains_key(&id) {
            return;
        }
        let count = c["signCount"].as_u64().unwrap_or(0);
        if count > 0 && self.heard.get(&id).is_some_and(|h| count <= *h) {
            return;
        }
        self.used(&id, count);
    }

    fn added(&mut self, c: &Value) {
        let id = short_id(c["credentialId"].as_str().unwrap_or_default());
        let kept = list_in(self.dir).iter().any(|p| p.id == id);
        if !kept && !self.known.contains_key(&id) && !self.refused.contains(&id) {
            self.new_credential(c, &id);
        }
    }

    fn used(&mut self, id: &str, count: u64) {
        self.heard.insert(id.to_string(), count);
        let now = store::now();
        let _ = set_count(self.dir, self.sealer, id, count, Some(now));
        let site = list_in(self.dir).into_iter().find(|p| p.id == id).map(|p| p.site).unwrap_or_else(|| self.site().to_string());
        note(self.dir, "Node", &site, "Signed in with a stored passkey", None);
    }

    async fn credentials(&self, page: &Page) -> Result<Vec<Value>, String> {
        let r = self.cdp.send_command("WebAuthn.getCredentials", Some(json!({ "authenticatorId": page.authenticator })), Some(&page.session)).await?;
        Ok(r["credentials"].as_array().cloned().unwrap_or_default())
    }

    async fn drop_credential(&self, page: &Page, credential_id: &str) {
        let _ = self
            .cdp
            .send_command("WebAuthn.removeCredential", Some(json!({ "authenticatorId": page.authenticator, "credentialId": credential_id })), Some(&page.session))
            .await;
    }

    /// Brings every page's authenticator in line with the vault, and the vault with what the pages did: a credential
    /// an enrolment was waiting for is kept, one nobody asked for is refused, a sign-in's counter is written back,
    /// a passkey the owner removed leaves the pages, and a kept one the pages lack (or hold at an older counter) is
    /// loaded. Fails only when the browser has gone.
    async fn reconcile(&mut self) -> Result<(), String> {
        if !self.guard.alive.load(Ordering::SeqCst) {
            return Err("a guard with the authenticator took over".into());
        }
        // Passkeys turned off, or the site said never to: the authenticators leave every page, and the watch ends.
        if let Err(e) = allowed_in(self.dir, self.site()) {
            for (_, mut page) in std::mem::take(&mut self.pages) {
                // A page left saying one holds a passkey sends the site's sign-in to nothing, which never answers.
                self.tell(&mut page, 0).await;
                let _ = self
                    .cdp
                    .send_command("WebAuthn.removeVirtualAuthenticator", Some(json!({ "authenticatorId": page.authenticator })), Some(&page.session))
                    .await;
            }
            return Err(e);
        }
        self.keep_unkept();
        let targets = self.cdp.send_command("Target.getTargets", None, None).await?;
        let infos = targets["targetInfos"].as_array().cloned().unwrap_or_default();
        let live: HashSet<String> = infos.iter().filter_map(|t| t["targetId"].as_str().map(String::from)).collect();
        self.pages.retain(|id, _| live.contains(id));
        for t in &infos {
            self.consider(t).await;
        }
        // No authenticator, so nothing to bring in line: the pages have their guard, and `reassert` keeps it there.
        if self.guard.bare {
            return Ok(());
        }
        let kept: HashSet<String> = list_in(self.dir).into_iter().filter(|p| fits(&p.site, self.site())).map(|p| p.id).collect();

        // What each page's authenticator holds now: short name -> (credential id, counter).
        let mut fetched = Vec::new();
        for (target, page) in &self.pages {
            fetched.push((target.clone(), self.credentials(page).await));
        }
        let mut held: HashMap<String, HashMap<String, (String, u64)>> = HashMap::new();
        for (target, creds) in fetched {
            // A page whose authenticator Chrome turned off (another DevTools session left it) is armed again on the
            // same session, empty, and gets its passkeys below. Never a second session: an authenticator left on one
            // the node no longer reads could take a credential unseen. A page that can't be armed is left until its
            // target goes.
            let creds = match creds {
                Ok(c) => c,
                Err(_) => {
                    let session = self.pages[&target].session.clone();
                    let Ok(authenticator) = self.arm(&session).await else { continue };
                    if let Some(p) = self.pages.get_mut(&target) {
                        p.authenticator = authenticator;
                    }
                    Vec::new()
                }
            };
            let mut on = HashMap::new();
            for c in &creds {
                let cid = c["credentialId"].as_str().unwrap_or_default().to_string();
                let count = c["signCount"].as_u64().unwrap_or(0);
                let id = short_id(&cid);
                if !kept.contains(&id) && !self.known.contains_key(&id) && !self.refused.contains(&id) {
                    self.new_credential(c, &id);
                }
                on.insert(id, (cid, count));
            }
            held.insert(target, on);
        }
        let kept: HashSet<String> = list_in(self.dir).into_iter().filter(|p| fits(&p.site, self.site())).map(|p| p.id).collect();

        // Refused, or removed from the vault: off every page.
        for (target, on) in &held {
            let page = &self.pages[target];
            for (id, (cid, _)) in on {
                if !kept.contains(id) && !self.unkept.contains_key(id) {
                    self.drop_credential(page, cid).await;
                }
            }
        }
        self.known.retain(|id, _| kept.contains(id));

        // Counters: the highest any page reached is the passkey's, and the vault's.
        for on in held.values() {
            for (id, (_, count)) in on {
                if !kept.contains(id) {
                    continue;
                }
                let before = self.known.get(id).copied();
                if before.is_some_and(|b| *count > b) {
                    self.known.insert(id.clone(), *count);
                    if self.heard.get(id).is_none_or(|h| count > h) {
                        self.used(id, *count);
                    } else {
                        let _ = set_count(self.dir, self.sealer, id, *count, None);
                    }
                }
            }
        }

        // Loading: every kept passkey on every page, at its latest counter.
        let missing = held.values().any(|on| kept.iter().any(|id| on.get(id).is_none_or(|(_, c)| self.known.get(id).is_some_and(|k| c < k))));
        let left_behind = if missing { no_script_left_behind(self.site(), self.browser).err() } else { None };
        // Said once, not each tick: the passkey waits in the vault until those tabs are closed.
        match &left_behind {
            Some(why) if !self.held_off => eprintln!("passkeys: {why}"),
            _ => {}
        }
        self.held_off = left_behind.is_some();
        if missing && left_behind.is_none() {
            for (p, mut s) in secrets_for(self.dir, self.sealer, self.site()) {
                let count = s.sign_count.max(self.known.get(&p.id).copied().unwrap_or(0));
                s.sign_count = count;
                for (target, page) in &self.pages {
                    let Some(on) = held.get(target) else { continue };
                    let has = on.get(&p.id);
                    if has.is_some_and(|(_, c)| *c >= count) {
                        continue;
                    }
                    if let Some((cid, _)) = has {
                        self.drop_credential(page, cid).await;
                    }
                    let _ = self
                        .cdp
                        .send_command("WebAuthn.addCredential", Some(json!({ "authenticatorId": page.authenticator, "credential": s.to_cdp() })), Some(&page.session))
                        .await
                        .map_err(|_| "the browser refused the passkey".to_string());
                }
                self.known.insert(p.id.clone(), count);
                self.heard.entry(p.id.clone()).or_insert(count);
            }
        }

        // Every page's script learns what the authenticator now holds: the kept passkeys loaded above, so never one that
        // won't open (a page told of that one sends a sign-in to an authenticator with nothing to answer it), or none it
        // can be trusted to hold while they are kept off it.
        let n = if self.held_off { 0 } else { secrets_for(self.dir, self.sealer, self.site()).len() };
        let targets: Vec<String> = self.pages.keys().cloned().collect();
        for t in targets {
            if let Some(mut page) = self.pages.remove(&t) {
                self.tell(&mut page, n).await;
                self.pages.insert(t, page);
            }
        }
        Ok(())
    }

    /// A passkey an enrolment made is in the vault.
    fn enrolled(&mut self, p: &Passkey, count: u64, how: How) {
        self.known.insert(p.id.clone(), count);
        self.heard.insert(p.id.clone(), count);
        match how {
            // The site and when, no account: the list says whose it is.
            How::Auto => note(self.dir, "Node", &p.site, "Enrolled a passkey the site offered after signing in", None),
            How::Manual => {
                let account = if p.account.is_empty() { String::new() } else { format!(" for {}", p.account) };
                note(self.dir, "You", &p.site, &format!("Enrolled a passkey{account}"), None);
            }
        }
    }

    /// Tries the vault again with what it couldn't write. Once kept, a passkey loads onto the pages as any kept one does.
    fn keep_unkept(&mut self) {
        for (id, (how, s)) in std::mem::take(&mut self.unkept) {
            match keep(self.dir, self.sealer, &s, how) {
                Ok(p) => self.enrolled(&p, s.sign_count, how),
                Err(_) => {
                    self.unkept.insert(id, (how, s));
                }
            }
        }
    }

    /// A credential the site just made on the authenticator: kept when an enrolment for this site is waiting (a
    /// sign-in just now, or the owner's), else refused (it leaves the page on this pass, and the owner is told to
    /// delete it on the site).
    fn new_credential(&mut self, c: &Value, id: &str) {
        if self.unkept.contains_key(id) {
            return;
        }
        let armed = self.guard.armed.locked().filter(|(until, _)| now_ms() < *until).map(|(_, how)| how);
        let secret = Secret::from_cdp(c);
        match (secret, armed) {
            (Some(s), Some(how)) if fits(&s.rp_id, self.site()) && allowed_in(self.dir, self.site()).is_ok() => match keep(self.dir, self.sealer, &s, how) {
                Ok(p) => {
                    *self.guard.armed.locked() = None;
                    self.enrolled(&p, s.sign_count, how);
                }
                // The enrolment is spent on this credential: the site already holds its public key.
                Err(e) => {
                    *self.guard.armed.locked() = None;
                    eprintln!("passkeys: {}: couldn't keep the new passkey, and will try again while this browser is open: {e}", self.site());
                    note(self.dir, "Node", self.site(), "Couldn't keep a new passkey yet", Some(format!("keep this browser open: the node is trying again ({e})")));
                    self.unkept.insert(id.to_string(), (how, s));
                }
            },
            _ => {
                self.refused.insert(id.to_string());
                note(
                    self.dir,
                    "Node",
                    self.site(),
                    "Refused a passkey the site made: no enrolment was asked for",
                    Some("the site may list it: delete it on the site's account page".into()),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests;
