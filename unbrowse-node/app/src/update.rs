//! The node keeps itself current, from metadata shaped after TUF (The Update Framework): three roles, each its own
//! keys and its own file, so no one key, mirror or stale copy decides what a node runs.
//!
//! - **root** names the keys of every role and how many of each must sign (`root/<N>.root.json`). A new root is
//!   signed by enough keys of the one before it and of its own, so a node follows a rotation one version at a time
//!   from the root it trusts. The first root is built in (`builtin_root`): Unbrowse's release key for every role,
//!   until the owner's offline root keys replace it with root 2.
//! - **targets** says what the releases are: each version's package for each machine with the sha512 npm keeps for
//!   it, the oldest version the network takes (`min_version`), the version each channel runs (`stable`, `canary`),
//!   the share of nodes on canary, and a halt that stops every rollout.
//! - **timestamp** is short-lived (a week) and names the one targets file current now, by version and sha256. It is
//!   signed again every day, so a mirror that keeps serving old metadata is caught once its timestamp expires.
//!
//! The three come in the `@unbrowse/updates` package on npm, published again at every release, promotion, halt and
//! daily refresh (`.github/scripts/updates.mjs`). A node keeps the newest of each it checked
//! (`versions/trust.json`) and never takes an older one, so neither the metadata nor the release can be rolled back.
//!
//! Each release goes to canary first, then to stable once promoted. A node is on the channel its owner picks
//! (`update_channel`), else on canary when a stable hash of its identity and the release falls within the canary
//! share: a percentage rollout with no server deciding.
//!
//! A released node checks when it starts and every six hours, and when its owner says so (`unbrowse update`). A newer
//! release is fetched from npm, checked against the metadata, unpacked into `~/.unbrowse/versions/<version>` and
//! named in `versions/current`, and the node restarts into it once no call is in flight. A node started from an older
//! install runs the newest version there instead. A node older than the network's `min_version` stays off the peer
//! network, and its peers refuse it, until it runs a release that is new enough.
//!
//! The owner can turn updates off (`auto_update`). Only a build the release made updates itself (`UNBROWSE_RELEASE`
//! at build time): a dev build, or one built from source, never does.
//!
//! Nodes from before this metadata read a single manifest in the `unbrowse` package, signed by the release key
//! (`Manifest`, `verify`); the release still writes it, so they can update into a node that reads the metadata.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256, Sha512};

use crate::store;
use crate::sync::{Locked, Shared};

/// The public half of Unbrowse's release key (Ed25519): every role of the built-in root.
const RELEASE_KEY: &str = "45e1a25e4ea96bb07b65176cb2d4a2eb754ce8b8eeb4b1b2164ceaf5fce4b0c6";

/// The package on npm the metadata comes in.
pub const METADATA_PACKAGE: &str = "@unbrowse/updates";

/// The version this program is.
pub const RUNNING: &str = env!("CARGO_PKG_VERSION");

/// Set on a node this updater started, so it never hands over again at once.
const HANDED_OVER: &str = "UNBROWSE_UPDATED";

/// The most read from the registry at once: its answers about a version, and a whole package. Nothing the registry
/// sends is trusted before the metadata is checked, so nothing it sends may be unbounded either.
const MAX_ANSWER: u64 = 1 << 20;
const MAX_PACKAGE: u64 = 512 << 20;
/// The most a package may hold unpacked, and any one metadata file.
const MAX_UNPACKED: u64 = 2 << 30;
const MAX_MANIFEST: u64 = 64 << 10;
/// The most roots a node follows in one check: a chain longer than any rotation schedule makes is someone's padding.
const MAX_ROOTS: u64 = 256;

/// A release, as the single signed manifest of nodes before the metadata says.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    pub version: String,
    pub min_version: String,
    /// By machine (`darwin-arm64`, `linux-x64`, `win32-x64`, …).
    pub platforms: BTreeMap<String, Package>,
    /// The browser add-on's package for each machine (`@unbrowse/browser-<machine>`), apart from the node's since the
    /// browser became optional (`browsers.rs`). A release from before has none; a node from before reads past it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub browsers: BTreeMap<String, Package>,
}

/// A machine's package on npm and the sha512 of its tarball, as npm writes it (`sha512-<base64>`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Package {
    pub name: String,
    pub integrity: String,
}

/// A role's keys (Ed25519 public keys in hex, which are also their ids) and how many of them must sign.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Role {
    pub keys: Vec<String>,
    pub threshold: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Roles {
    pub root: Role,
    pub targets: Role,
    pub timestamp: Role,
}

/// Who signs what, from this version on. `expires` is in seconds since 1970, as every file's is.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Root {
    #[serde(rename = "_type")]
    pub kind: String,
    pub version: u64,
    pub expires: u64,
    pub roles: Roles,
}

/// What the releases are and which one each channel runs.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Targets {
    #[serde(rename = "_type")]
    pub kind: String,
    pub version: u64,
    pub expires: u64,
    pub min_version: String,
    /// Each release a channel names, by version.
    pub releases: BTreeMap<String, Release>,
    pub channels: Channels,
    /// The share of nodes that pick no channel which run canary, in percent.
    #[serde(default)]
    pub canary_share: u8,
    /// Why every rollout is stopped, while it is.
    #[serde(default)]
    pub halt: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Release {
    pub platforms: BTreeMap<String, Package>,
    /// The browser add-on's package for each machine, as in the release's manifest ([`Manifest::browsers`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub browsers: BTreeMap<String, Package>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Channels {
    pub stable: String,
    #[serde(default)]
    pub canary: Option<String>,
}

/// The targets file current now, until `expires`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Timestamp {
    #[serde(rename = "_type")]
    pub kind: String,
    pub version: u64,
    pub expires: u64,
    pub targets: Pinned,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Pinned {
    pub version: u64,
    /// The sha256 of the targets file's bytes, in hex.
    pub sha256: String,
}

/// A metadata file: what is signed, and the signatures over its canonical bytes (`canonical`).
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Signed {
    signed: Value,
    signatures: Vec<Signature>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Signature {
    keyid: String,
    sig: String,
}

/// The release channel a node runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Stable,
    Canary,
}

impl Channel {
    pub fn parse(s: &str) -> Option<Channel> {
        match s {
            "stable" => Some(Channel::Stable),
            "canary" => Some(Channel::Canary),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Canary => "canary",
        }
    }
}

/// What the window shows of updates.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Status {
    pub running: String,
    /// Updates run in this build, and the owner hasn't turned them off.
    pub enabled: bool,
    /// The newest release this node's channel runs.
    pub latest: Option<String>,
    pub min_version: Option<String>,
    /// This node is older than the network takes.
    pub outdated: bool,
    pub checking: bool,
    /// A newer version unpacked, which the node restarts into once nothing is in flight.
    pub ready: Option<String>,
    pub error: Option<String>,
    /// The channel this node runs, once it has checked.
    pub channel: Option<String>,
    /// Why the rollout is stopped, while the metadata says it is.
    pub halted: Option<String>,
}

static STATUS: Mutex<Option<Status>> = Mutex::new(None);

pub fn status() -> Status {
    let mut s = STATUS.locked().clone().unwrap_or_default();
    s.running = RUNNING.into();
    s.enabled = enabled();
    s.min_version = s.min_version.or_else(min_version);
    s.outdated = below_minimum();
    s
}

fn set(f: impl FnOnce(&mut Status)) {
    let mut s = STATUS.locked();
    f(s.get_or_insert_with(Status::default));
}

/// Whether this build is one the release made, which alone updates itself.
pub fn released() -> bool {
    option_env!("UNBROWSE_RELEASE").is_some()
}

/// Whether this node updates itself: a released build whose owner hasn't turned updates off.
pub fn enabled() -> bool {
    released() && store::load_settings().auto_update
}

/// This machine, as the packages name it.
pub fn platform() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => Some("darwin-arm64"),
        ("macos", "x86_64") => Some("darwin-x64"),
        ("linux", "x86_64") => Some("linux-x64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        ("windows", "x86_64") => Some("win32-x64"),
        _ => None,
    }
}

fn version(v: &str) -> Option<semver::Version> {
    semver::Version::parse(v.trim()).ok()
}

/// `a` is a later release than `b`.
pub fn newer(a: &str, b: &str) -> bool {
    matches!((version(a), version(b)), (Some(a), Some(b)) if a > b)
}

/// Whether `key` (hex) signed exactly `bytes` with `sig` (hex); an error when the key or the signature isn't one.
fn verify_key(bytes: &[u8], sig: &str, key: &str) -> Result<bool, String> {
    let key: [u8; 32] = hex::decode(key).ok().and_then(|k| k.try_into().ok()).ok_or("the key isn't a key")?;
    let key = ed25519_dalek::VerifyingKey::from_bytes(&key).map_err(|e| e.to_string())?;
    let sig = hex::decode(sig.trim()).map_err(|_| "the signature isn't hex")?;
    let sig = ed25519_dalek::Signature::from_slice(&sig).map_err(|_| "the signature isn't one")?;
    Ok(key.verify_strict(bytes, &sig).is_ok())
}

/// Reads a manifest of the format before the metadata, if `key` signed exactly these bytes (`sig` in hex).
pub fn verify(manifest: &[u8], sig: &str, key: &str) -> Result<Manifest, String> {
    if !verify_key(manifest, sig, key)? {
        return Err("the manifest isn't signed by Unbrowse's release key".into());
    }
    serde_json::from_slice(manifest).map_err(|e| format!("the manifest can't be read: {e}"))
}

/// The bytes a metadata file's signatures are over: its `signed` part as JSON with every object's keys in order and
/// no space, so any program that writes JSON this way signs what the node checks (`.github/scripts/updates.mjs`).
pub fn canonical(v: &Value) -> Vec<u8> {
    fn write(v: &Value, out: &mut Vec<u8>) {
        match v {
            Value::Object(m) => {
                let mut keys: Vec<&String> = m.keys().collect();
                keys.sort();
                out.push(b'{');
                for (i, k) in keys.into_iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    out.extend(serde_json::to_vec(k).expect("a string"));
                    out.push(b':');
                    write(&m[k], out);
                }
                out.push(b'}');
            }
            Value::Array(a) => {
                out.push(b'[');
                for (i, x) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    write(x, out);
                }
                out.push(b']');
            }
            other => out.extend(serde_json::to_vec(other).expect("a value")),
        }
    }
    let mut out = Vec::new();
    write(v, &mut out);
    out
}

/// A metadata file of `kind`, read but not yet checked.
fn read_signed<T: DeserializeOwned>(file: &[u8], kind: &str) -> Result<(Signed, T), String> {
    let s: Signed = serde_json::from_slice(file).map_err(|e| format!("the {kind} metadata can't be read: {e}"))?;
    if s.signed.get("_type").and_then(Value::as_str) != Some(kind) {
        return Err(format!("the {kind} metadata is another role's"));
    }
    let t = serde_json::from_value(s.signed.clone()).map_err(|e| format!("the {kind} metadata can't be read: {e}"))?;
    Ok((s, t))
}

/// Whether at least `role.threshold` of `role`'s keys signed `file`, each counted once.
fn signed_by(file: &Signed, role: &Role, what: &str) -> Result<(), String> {
    let bytes = canonical(&file.signed);
    let mut good = BTreeSet::new();
    for s in &file.signatures {
        let id = s.keyid.to_ascii_lowercase();
        if role.keys.iter().any(|k| k.eq_ignore_ascii_case(&id)) && !good.contains(&id) && verify_key(&bytes, &s.sig, &id) == Ok(true) {
            good.insert(id);
        }
    }
    if role.threshold == 0 || good.len() < role.threshold {
        return Err(format!("the {what} isn't signed by {} of the {} keys that sign it", role.threshold.max(1), role.keys.len()));
    }
    Ok(())
}

/// The root a node trusts before it has checked any: the release key for every role, one signature each. It never
/// expires, since nothing can sign it again; the owner's root 2, signed by the release key and by the root keys it
/// names, takes its place and every root after it expires.
pub fn builtin_root() -> Root {
    builtin_root_of(RELEASE_KEY)
}

fn builtin_root_of(key: &str) -> Root {
    let one = Role { keys: vec![key.to_string()], threshold: 1 };
    Root { kind: "root".into(), version: 1, expires: u64::MAX, roles: Roles { root: one.clone(), targets: one.clone(), timestamp: one } }
}

/// The root after `trusted`, if `file` is it: the very next version, signed by enough of `trusted`'s root keys and of
/// its own.
pub fn next_root(trusted: &Root, file: &[u8]) -> Result<Root, String> {
    let (s, new): (Signed, Root) = read_signed(file, "root")?;
    if new.version != trusted.version + 1 {
        return Err(format!("root {} comes where root {} should", new.version, trusted.version + 1));
    }
    signed_by(&s, &trusted.roles.root, &format!("root {} (by root {}'s keys)", new.version, trusted.version))?;
    signed_by(&s, &new.roles.root, &format!("root {} (by its own keys)", new.version))?;
    Ok(new)
}

/// npm's integrity string for these bytes.
pub fn integrity(bytes: &[u8]) -> String {
    format!("sha512-{}", base64::engine::general_purpose::STANDARD.encode(Sha512::digest(bytes)))
}

fn versions() -> PathBuf {
    store::home().join("versions")
}

/// The newest metadata this node checked: each file whole, as signed, in hex. Written whole or not at all, so a node
/// stopped mid-write still holds the newest it kept.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Kept {
    #[serde(default)]
    root: Option<String>,
    #[serde(default)]
    timestamp: Option<String>,
    #[serde(default)]
    targets: Option<String>,
}

const TRUST: &str = "trust.json";

/// What a node holds as trusted: its newest root, and the newest timestamp and targets that root's keys signed.
#[derive(Clone, Debug)]
pub struct Trusted {
    pub root: Root,
    pub timestamp: Option<Timestamp>,
    pub targets: Option<Targets>,
}

fn unhex(h: &Option<String>) -> Option<Vec<u8>> {
    h.as_deref().and_then(|h| hex::decode(h).ok())
}

/// What this node trusts, from `dir`: the root it kept, if that root is signed by its own keys and newer than the one
/// built in (else the built-in one), and the timestamp and targets it kept, while that root's keys signed them. A file
/// the keys no longer sign (the role's keys rotated) no longer counts, so a rotation away from a stolen key also
/// forgets what that key signed.
fn trusted_in(builtin: &Root, dir: &Path) -> Trusted {
    let k: Kept = store::read_json(&dir.join(TRUST), &unbrowse_files::TRUST);
    let root = unhex(&k.root)
        .and_then(|f| {
            let (s, r): (Signed, Root) = read_signed(&f, "root").ok()?;
            signed_by(&s, &r.roles.root, "kept root").ok()?;
            (r.version > builtin.version).then_some(r)
        })
        .unwrap_or_else(|| builtin.clone());
    let timestamp = unhex(&k.timestamp).and_then(|f| {
        let (s, t): (Signed, Timestamp) = read_signed(&f, "timestamp").ok()?;
        signed_by(&s, &root.roles.timestamp, "kept timestamp").ok().map(|_| t)
    });
    let targets = unhex(&k.targets).and_then(|f| {
        let (s, t): (Signed, Targets) = read_signed(&f, "targets").ok()?;
        signed_by(&s, &root.roles.targets, "kept targets").ok().map(|_| t)
    });
    Trusted { root, timestamp, targets }
}

fn keep_files(dir: &Path, root: Option<&[u8]>, timestamp: Option<&[u8]>, targets: Option<&[u8]>) -> Result<(), String> {
    let mut k: Kept = store::read_json(&dir.join(TRUST), &unbrowse_files::TRUST);
    if let Some(f) = root {
        k.root = Some(hex::encode(f));
    }
    if let Some(f) = timestamp {
        k.timestamp = Some(hex::encode(f));
    }
    if let Some(f) = targets {
        k.targets = Some(hex::encode(f));
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    store::write_json(&dir.join(TRUST), &unbrowse_files::TRUST, &k)
}

/// The manifest a node from before the metadata kept, and its signature, in one file.
#[derive(Serialize, Deserialize)]
pub(crate) struct KeptManifest {
    /// The manifest's bytes as signed, in hex.
    manifest: String,
    sig: String,
}

const KEPT: &str = "kept-manifest.json";

/// The manifest an older release of this node kept, so the network's `min_version` it knew holds until the metadata
/// says more.
fn kept_manifest(key: &str, dir: &Path) -> Option<Manifest> {
    let (m, sig) = match std::fs::read(dir.join(KEPT)) {
        Ok(text) => {
            let k: KeptManifest = unbrowse_files::KEPT_MANIFEST.read_from(&dir.join(KEPT), &text).ok()?;
            (hex::decode(k.manifest).ok()?, k.sig)
        }
        Err(_) => (std::fs::read(dir.join("manifest.json")).ok()?, std::fs::read_to_string(dir.join("manifest.sig")).ok()?),
    };
    verify(&m, &sig, key).ok()
}

/// The oldest version the network takes, as `dir`'s newest checked metadata says: the kept targets', else the higher
/// of that and the manifest an older release kept, so moving to the metadata never lowers it.
fn min_version_in(builtin: &Root, key: &str, dir: &Path) -> Option<String> {
    let from_targets = trusted_in(builtin, dir).targets.map(|t| t.min_version);
    let from_manifest = kept_manifest(key, dir).map(|m| m.min_version);
    match (from_targets, from_manifest) {
        (Some(a), Some(b)) => Some(if newer(&b, &a) { b } else { a }),
        (a, b) => a.or(b),
    }
}

/// The oldest version the network takes, as the newest metadata this node has checked says.
pub fn min_version() -> Option<String> {
    min_version_in(&builtin_root(), RELEASE_KEY, &versions())
}

/// The oldest release a released node takes from its peers. A build the release didn't make (a devnet's) takes any.
pub fn network_minimum() -> Option<String> {
    option_env!("UNBROWSE_RELEASE").and(min_version())
}

/// This node is older than the network takes. A build the release didn't make is never held back.
pub fn below_minimum() -> bool {
    network_minimum().is_some_and(|min| newer(&min, RUNNING))
}

/// The node program in an unpacked version, if it is there.
pub fn program(dir: &Path) -> Option<PathBuf> {
    let exe = format!("unbrowse-node{}", std::env::consts::EXE_SUFFIX);
    [dir.join("Unbrowse.app/Contents/MacOS").join(&exe), dir.join("bin").join(&exe)].into_iter().find(|p| p.is_file())
}

/// The file saying which version a start runs, what a release on trial is called, the release that stayed up, and the
/// release that didn't, all in `versions`.
const CURRENT: &str = "current";
const TRIAL: &str = "trial.json";
const PROVED: &str = "proved";
const GAVE_UP: &str = "gave-up";

/// How many times a release that hasn't stayed up is started before the node stays on the one it has: a start can be
/// cut short by something else (a power cut, a restart of the machine), so one isn't enough to give up on it.
const STARTS_ALLOWED: u32 = 2;

/// How long a release has to stay up to have proved itself.
const PROVEN_AFTER: Duration = Duration::from_secs(120);

/// How long a release gets to answer `--help` before the node goes through with leaving the network for it.
const ANSWERS_WITHIN: Duration = Duration::from_secs(30);

/// A release being tried, and how many times it was started without yet staying up.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Trial {
    version: String,
    starts: u32,
}

/// What a start does with release `v`, given what stayed up here and what is on trial.
#[derive(Debug, PartialEq)]
enum Turn {
    /// It has stayed up here: it runs, and nothing is counted.
    Proved,
    /// It runs, as this many starts of it.
    Try(u32),
    /// It was started as often as a release is: this node stays on what it has.
    GiveUp,
}

fn turn_of(v: &str, proved: Option<&str>, trial: &Trial) -> Turn {
    if proved == Some(v) {
        return Turn::Proved;
    }
    let starts = if trial.version == v { trial.starts } else { 0 };
    if starts >= STARTS_ALLOWED {
        Turn::GiveUp
    } else {
        Turn::Try(starts + 1)
    }
}

/// A one-line file in `versions`, or `None`.
fn word_in(dir: &Path, file: &str) -> Option<String> {
    std::fs::read_to_string(dir.join(file)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Puts `text` at `path` whole: a start that reads it never finds half of it (a crash during a plain write would leave
/// `current` empty or cut short).
fn put_whole(path: &Path, text: &str) -> Result<(), String> {
    let part = path.with_extension("part");
    std::fs::write(&part, text).map_err(|e| e.to_string())?;
    std::fs::rename(&part, path).map_err(|e| e.to_string())
}

/// Notes that release `v` is being started, in `dir`. False when it has had its starts: `give_up` has run, and it isn't
/// to be started.
fn about_to_start(dir: &Path, v: &str) -> bool {
    let trial: Trial = word_in(dir, TRIAL).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    match turn_of(v, word_in(dir, PROVED).as_deref(), &trial) {
        Turn::Proved => true,
        Turn::Try(starts) => {
            let trial = serde_json::to_string(&Trial { version: v.to_string(), starts }).unwrap_or_default();
            if let Err(e) = put_whole(&dir.join(TRIAL), &trial) {
                eprintln!("update: couldn't note the start of {v}: {e}");
            }
            true
        }
        Turn::GiveUp => {
            give_up(dir, v);
            false
        }
    }
}

/// This node stays off release `v`: no start runs it and no check fetches it again, until a newer one comes.
fn give_up(dir: &Path, v: &str) {
    if let Err(e) = put_whole(&dir.join(GAVE_UP), v) {
        eprintln!("update: couldn't note that {v} is given up on: {e}");
    }
    let _ = std::fs::remove_file(dir.join(TRIAL));
    if word_in(dir, CURRENT).as_deref() == Some(v) {
        let _ = std::fs::remove_file(dir.join(CURRENT));
    }
}

/// The node has stayed up as `running`: a release on trial has proved itself.
fn prove(dir: &Path, running: &str) {
    let trial: Option<Trial> = word_in(dir, TRIAL).and_then(|t| serde_json::from_str(&t).ok());
    if trial.is_some_and(|t| t.version == running) {
        if let Err(e) = put_whole(&dir.join(PROVED), running) {
            eprintln!("update: couldn't note that {running} stayed up: {e}");
        }
        let _ = std::fs::remove_file(dir.join(TRIAL));
    }
}

/// Whether the metadata still takes this node to `v`, unpacked and not yet run: not while the rollout is halted, and not
/// past what its channel runs now (a channel moved back, or the owner picked another). Before the key is open a node's
/// place in the rollout isn't known, so the canary may be its release.
fn still_wanted(v: &str, t: &Targets, place: &Place) -> bool {
    let (_, want) = choose(t, place);
    let Some(want) = want else { return false };
    let most = match (place.chosen, &place.seed, &t.channels.canary) {
        (None, None, Some(canary)) if newer(canary, &want) => canary.clone(),
        _ => want,
    };
    !newer(v, &most)
}

/// The newest version unpacked here, if it is newer than this program.
fn waiting() -> Option<(String, PathBuf)> {
    let v = word_in(&versions(), CURRENT)?;
    if !newer(&v, RUNNING) {
        return None;
    }
    Some((v.clone(), program(&versions().join(&v))?))
}

/// At start: a newer version unpacked here runs instead of this one, if what this node last read of the metadata still
/// takes it there and the release has starts left. One that dies as it starts ends here, not in a loop: nothing it
/// runs can stop it, so this program, the one that starts it, keeps the count.
pub fn run_newest() {
    if !enabled() || std::env::var_os(HANDED_OVER).is_some() {
        return;
    }
    let Some((v, exe)) = waiting() else { return };
    let dir = versions();
    if let Some(t) = trusted_in(&builtin_root(), &dir).targets {
        if !still_wanted(&v, &t, &place(None)) {
            eprintln!("update: {v} is unpacked here, and the update metadata no longer takes this node to it");
            let _ = std::fs::remove_file(dir.join(CURRENT));
            return;
        }
    }
    if !about_to_start(&dir, &v) {
        eprintln!("update: {v} didn't stay up in {STARTS_ALLOWED} starts, so this node stays on {RUNNING}");
        return;
    }
    eprintln!("update: running {v}, the newest here");
    if let Err(e) = hand_over(&exe) {
        eprintln!("{e}");
        give_up(&dir, &v);
    }
}

/// Becomes the node at `exe`, with this one's arguments. On Unix it takes this process's place; on Windows it starts
/// on its own and this one ends, and it waits for the port this one leaves. Comes back only when it couldn't.
fn hand_over(exe: &Path) -> Result<(), String> {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(std::env::args_os().skip(1)).env(HANDED_OVER, "1");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let e = cmd.exec();
        Err(format!("update: couldn't start {}: {e}", exe.display()))
    }
    #[cfg(windows)]
    {
        match cmd.spawn() {
            Ok(_) => std::process::exit(0),
            Err(e) => Err(format!("update: couldn't start {}: {e}", exe.display())),
        }
    }
}

/// Whether the program at `exe` starts here at all: a release built for another system, one the system won't run or one
/// that can't find its libraries fails this, while the node is still on the network to stay on.
fn answers(exe: &Path) -> Result<(), String> {
    let mut child = std::process::Command::new(exe)
        .arg("--help")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("{} doesn't start: {e}", exe.display()))?;
    let until = std::time::Instant::now() + ANSWERS_WITHIN;
    loop {
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(s) if s.success() => return Ok(()),
            Some(s) => return Err(format!("{} ended with {s}", exe.display())),
            None if std::time::Instant::now() > until => {
                let _ = child.kill();
                return Err(format!("{} didn't answer", exe.display()));
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Whether this node was started by an update or a restart, and may find its port not yet free.
pub fn handed_over() -> bool {
    std::env::var_os(HANDED_OVER).is_some()
}

/// Agents' calls and the owner's commands under way; a restart waits for none.
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

/// Counts a request while it runs.
pub struct Busy;

impl Busy {
    pub fn enter() -> Busy {
        IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
        Busy
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
    }
}

/// How long a restart waits for calls in flight, and for the owner: an ask or a page in their hands is cut by a restart
/// as a call is, and takes as long as they take.
const CALLS_WAIT: Duration = Duration::from_secs(3600);
const OWNER_WAIT: Duration = Duration::from_secs(4 * 3600);

/// Whether a restart goes on waiting, after `waited`, with `in_flight` calls under way and with the owner asked or
/// holding a page or not.
fn waits_on(in_flight: usize, owner_busy: bool, waited: Duration) -> bool {
    (in_flight > 0 && waited < CALLS_WAIT) || (owner_busy && waited < OWNER_WAIT)
}

/// Says what a restart that didn't happen left the node as: `ready` no longer promises it.
fn say_stayed(why: String) {
    eprintln!("update: {why}");
    set(|s| {
        s.ready = None;
        s.error = Some(why);
    });
}

/// Waits for what's in flight, then becomes the node at `exe`.
/// A restart is a clean stop: the node leaves the peer network first (`peers::leave`, on `rt`, the runtime that runs
/// it), so its peers hear it is going and the program it becomes is admitted afresh when it connects. Leaving can't be
/// undone in a running process, so a release is checked before the node leaves; if starting it still fails, the node
/// starts this same program over, which joins again. Only when that fails too does it stay up off the network, saying so.
fn restart_when_idle(node: &crate::node::Node, rt: &tokio::runtime::Handle, exe: PathBuf, into: String) {
    let started = std::time::Instant::now();
    while waits_on(IN_FLIGHT.load(Ordering::SeqCst), crate::hands::owner_busy(), started.elapsed()) {
        std::thread::sleep(Duration::from_secs(5));
    }
    let (dir, updating) = (versions(), into != RUNNING);
    if updating {
        if let Err(e) = answers(&exe) {
            give_up(&dir, &into);
            say_stayed(format!("{into} wasn't started, so this node stays on {RUNNING}: {e}"));
            return;
        }
        if !about_to_start(&dir, &into) {
            say_stayed(format!("{into} didn't stay up in {STARTS_ALLOWED} starts, so this node stays on {RUNNING}"));
            return;
        }
    }
    eprintln!("update: restarting into {into}");
    rt.block_on(crate::peers::leave(node));
    let Err(failed) = hand_over(&exe) else { return };
    eprintln!("{failed}");
    if updating {
        give_up(&dir, &into);
    }
    let stayed = std::env::current_exe().map_err(|e| e.to_string()).and_then(|me| hand_over(&at_its_path(me))).err().unwrap_or_default();
    say_stayed(format!("the node left the network to restart and couldn't start again ({failed}; {stayed}): restart it to rejoin"));
}

/// This program as it is named on disk now. A program replaced while it runs (a new build copied over it) is named
/// `<path> (deleted)` by Linux: the restart starts what is at `<path>`, the program that replaced it.
fn at_its_path(exe: PathBuf) -> PathBuf {
    match exe.to_str().and_then(|s| s.strip_suffix(" (deleted)")) {
        Some(path) if !exe.exists() => PathBuf::from(path),
        _ => exe,
    }
}

/// The owner's restart: into the newest version unpacked here, else this same program, once no call is in flight.
/// The version it restarts into.
pub fn restart(node: &Arc<crate::node::Node>) -> Result<String, String> {
    let (into, exe) = match waiting().filter(|_| released()) {
        Some(w) => w,
        None => (RUNNING.to_string(), at_its_path(std::env::current_exe().map_err(|e| format!("this node's program: {e}"))?)),
    };
    let (v, node, rt) = (into.clone(), node.clone(), tokio::runtime::Handle::current());
    std::thread::spawn(move || {
        // The reply to the command that asked goes out first.
        std::thread::sleep(Duration::from_millis(300));
        restart_when_idle(&node, &rt, exe, v);
    });
    Ok(into)
}

/// Where the packages are read from: npm, or `UNBROWSE_REGISTRY` (a mirror, or a test's).
fn registry() -> String {
    std::env::var("UNBROWSE_REGISTRY").unwrap_or_else(|_| "https://registry.npmjs.org".into()).trim_end_matches('/').to_string()
}

/// A registry answer of at most `max` bytes.
fn get(client: &reqwest::blocking::Client, url: &str, max: u64) -> Result<Vec<u8>, String> {
    let r = client.get(url).send().map_err(|e| format!("{url}: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("{url}: {}", r.status()));
    }
    let mut out = Vec::new();
    r.take(max + 1).read_to_end(&mut out).map_err(|e| format!("{url}: {e}"))?;
    if out.len() as u64 > max {
        return Err(format!("{url}: larger than any release"));
    }
    Ok(out)
}

fn escaped(name: &str) -> String {
    name.replace('/', "%2f")
}

/// A package version's tarball from the registry, checked against the integrity `want` (or npm's own when `None`).
fn tarball(client: &reqwest::blocking::Client, reg: &str, name: &str, version: &str, want: Option<&str>) -> Result<Vec<u8>, String> {
    let meta: Value = serde_json::from_slice(&get(client, &format!("{reg}/{}/{version}", escaped(name)), MAX_ANSWER)?).map_err(|e| format!("{name}@{version}: {e}"))?;
    let url = meta["dist"]["tarball"].as_str().ok_or_else(|| format!("{name}@{version} has no tarball"))?;
    let bytes = get(client, url, MAX_PACKAGE)?;
    let want = want.or(meta["dist"]["integrity"].as_str()).ok_or_else(|| format!("{name}@{version} has no integrity"))?;
    if integrity(&bytes) != want {
        return Err(format!("{name}@{version} isn't the package the release made"));
    }
    Ok(bytes)
}

/// The files of an npm tarball under `package/`, by their path inside it.
fn files(tgz: &[u8]) -> Result<tar::Archive<flate2::read::GzDecoder<&[u8]>>, String> {
    Ok(tar::Archive::new(flate2::read::GzDecoder::new(tgz)))
}

/// One small file from an npm tarball, if it holds it. The metadata package is read before anything in it is
/// checked, so the read stops at a metadata file's size limit, whatever the archive says it holds.
fn find_file(tgz: &[u8], path: &str) -> Result<Option<Vec<u8>>, String> {
    let mut a = files(tgz)?;
    let mut seen = 0u64;
    for e in a.entries().map_err(|e| e.to_string())? {
        let mut e = e.map_err(|e| e.to_string())?;
        seen += e.size();
        if seen > MAX_UNPACKED {
            return Err("the package is larger than any release".into());
        }
        if e.path().map_err(|e| e.to_string())?.to_string_lossy() == format!("package/{path}") {
            let mut out = Vec::new();
            (&mut e).take(MAX_MANIFEST + 1).read_to_end(&mut out).map_err(|e| e.to_string())?;
            if out.len() as u64 > MAX_MANIFEST {
                return Err(format!("the package's {path} is larger than any metadata"));
            }
            return Ok(Some(out));
        }
    }
    Ok(None)
}

/// Unpacks an npm tarball's `package/` into `into`: files and folders only. A path that would land outside it, a link,
/// or more than a release ever holds is refused.
pub fn unpack(tgz: &[u8], into: &Path) -> Result<(), String> {
    let mut a = files(tgz)?;
    let mut total = 0u64;
    for e in a.entries().map_err(|e| e.to_string())? {
        let mut e = e.map_err(|e| e.to_string())?;
        let kind = e.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) {
            return Err("the package holds something other than files and folders".into());
        }
        total += e.size();
        if total > MAX_UNPACKED {
            return Err("the package is larger than any release".into());
        }
        let path = e.path().map_err(|e| e.to_string())?.into_owned();
        let Ok(rel) = path.strip_prefix("package") else { continue };
        if rel.as_os_str().is_empty() {
            continue;
        }
        if !rel.components().all(|c| matches!(c, std::path::Component::Normal(_))) {
            return Err(format!("the package names {} outside itself", path.display()));
        }
        let to = into.join(rel);
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        e.unpack(&to).map_err(|err| format!("{}: {err}", to.display()))?;
    }
    Ok(())
}

/// Where a node stands for a rollout: the channel its owner picked, if one, and what its place is drawn from (its
/// identity), and the time it checks at.
#[derive(Clone, Debug)]
pub struct Place {
    pub chosen: Option<Channel>,
    pub seed: Option<String>,
    pub now: u64,
}

/// Where, out of 100, a node falls for a release's canary: a hash of its identity and the release, so it is the same
/// at every check of one release, a raised share only adds nodes, and the same nodes aren't every release's canary.
pub fn bucket(seed: &str, release: &str) -> u8 {
    let h = Sha256::digest(format!("unbrowse rollout\0{seed}\0{release}").as_bytes());
    (u64::from_be_bytes(h[..8].try_into().expect("8 bytes")) % 100) as u8
}

/// The channel a node runs under `t`, and the release it should run: canary's for a canary node when it is newer than
/// stable's, else stable's. None while the rollout is halted. A node with no identity yet, and no channel picked, is on
/// stable.
pub fn choose(t: &Targets, place: &Place) -> (Channel, Option<String>) {
    let canary = t.channels.canary.clone().filter(|c| newer(c, &t.channels.stable));
    let channel = match (place.chosen, &canary, &place.seed) {
        (Some(c), _, _) => c,
        (None, Some(c), Some(seed)) if bucket(seed, c) < t.canary_share.min(100) => Channel::Canary,
        _ => Channel::Stable,
    };
    if t.halt.is_some() {
        return (channel, None);
    }
    let want = match channel {
        Channel::Canary => canary.unwrap_or_else(|| t.channels.stable.clone()),
        Channel::Stable => t.channels.stable.clone(),
    };
    (channel, Some(want))
}

/// What a check found: the metadata checked, the channel the node runs and the release it runs there (none while
/// halted), and the version it unpacked, if any.
#[derive(Debug)]
pub struct Checked {
    pub targets: Targets,
    pub channel: Channel,
    pub want: Option<String>,
    pub unpacked: Option<(String, PathBuf)>,
}

/// Checks the metadata from `files` (a file's bytes by its path in the metadata package, `None` when it isn't there)
/// against what `dir` trusts, starting from `builtin`, and keeps what it checked. The newest timestamp and targets it
/// returns are current, signed by the keys the newest root names, and no older than any this node checked before.
pub fn check_metadata(builtin: &Root, files: &dyn Fn(&str) -> Result<Option<Vec<u8>>, String>, dir: &Path, now: u64) -> Result<Targets, String> {
    let held = trusted_in(builtin, dir);
    // Root: one version at a time, each signed by the one before and by itself.
    let mut root = held.root.clone();
    for _ in 0..MAX_ROOTS {
        let Some(f) = files(&format!("root/{}.root.json", root.version + 1))? else { break };
        root = next_root(&root, &f)?;
        keep_files(dir, Some(&f), None, None)?;
    }
    if root.expires <= now {
        return Err(format!("the update metadata's root {} has expired: the owner must sign a new one", root.version));
    }
    // What a role's earlier keys signed no longer counts once they are rotated out.
    let held = trusted_in(builtin, dir);

    let ts_file = files("timestamp.json")?.ok_or("the update metadata has no timestamp")?;
    let (s, ts): (Signed, Timestamp) = read_signed(&ts_file, "timestamp")?;
    signed_by(&s, &root.roles.timestamp, "timestamp")?;
    if let Some(had) = &held.timestamp {
        if ts.version < had.version {
            return Err(format!("the update metadata's timestamp {} is older than {}, which this node already checked", ts.version, had.version));
        }
    }
    if ts.expires <= now {
        return Err(format!("the update metadata's timestamp expired {}s ago: a mirror may be holding back newer releases", now - ts.expires));
    }

    let tg_file = files("targets.json")?.ok_or("the update metadata has no targets")?;
    if hex::encode(Sha256::digest(&tg_file)) != ts.targets.sha256.to_ascii_lowercase() {
        return Err("the update metadata's targets aren't the ones its timestamp names".into());
    }
    let (s, tg): (Signed, Targets) = read_signed(&tg_file, "targets")?;
    if tg.version != ts.targets.version {
        return Err(format!("the timestamp names targets {}, but these are {}", ts.targets.version, tg.version));
    }
    signed_by(&s, &root.roles.targets, "targets")?;
    if let Some(had) = &held.targets {
        if tg.version < had.version {
            return Err(format!("the update metadata's targets {} are older than {}, which this node already checked", tg.version, had.version));
        }
    }
    if tg.expires <= now {
        return Err(format!("the update metadata's targets {} have expired", tg.version));
    }
    keep_files(dir, None, Some(&ts_file), Some(&tg_file))?;
    Ok(tg)
}

/// Checks npm's metadata and, when this node's channel runs a newer release, fetches it, checks it against the
/// metadata and unpacks it into `versions`.
pub fn check(reg: &str, builtin: &Root, running: &str, machine: &str, versions: &Path, place: &Place) -> Result<Checked, String> {
    let client = reqwest::blocking::Client::builder().timeout(Duration::from_secs(300)).build().map_err(|e| e.to_string())?;
    let latest: Value = serde_json::from_slice(&get(&client, &format!("{reg}/{}/latest", escaped(METADATA_PACKAGE)), MAX_ANSWER)?)
        .map_err(|e| format!("{METADATA_PACKAGE}: {e}"))?;
    let v = latest["version"].as_str().ok_or_else(|| format!("npm's {METADATA_PACKAGE} has no version"))?.to_string();
    let pkg = tarball(&client, reg, METADATA_PACKAGE, &v, None)?;
    let targets = check_metadata(builtin, &|p| find_file(&pkg, p), versions, place.now)?;
    let (channel, want) = choose(&targets, place);
    forget_unwanted(versions, &targets, place, running);
    // Never an older release than this one: a channel moved back is a rollback, and isn't followed. Nor one that didn't
    // stay up here: it is fetched again only when a newer one comes.
    let gave_up = word_in(versions, GAVE_UP);
    let Some(next) = want.clone().filter(|w| newer(w, running) && gave_up.as_deref() != Some(w.as_str())) else { return Ok(Checked { targets, channel, want, unpacked: None }) };
    let want_now = want;
    let want = next;
    let release = targets.releases.get(&want).ok_or_else(|| format!("the update metadata names {want} for {} but has no release of it", channel.name()))?;
    let p = release.platforms.get(machine).ok_or_else(|| format!("{want} has nothing for {machine}"))?;
    let bytes = tarball(&client, reg, &p.name, &want, Some(&p.integrity))?;
    let dir = versions.join(&want);
    // Fetched and checked already, waiting on a restart that didn't come: it isn't fetched again.
    if word_in(versions, CURRENT).as_deref() == Some(want.as_str()) && program(&dir).is_some() {
        return Ok(Checked { targets, channel, want: want_now, unpacked: Some((want, dir)) });
    }
    let part = versions.join(format!("{want}.partial"));
    let _ = std::fs::remove_dir_all(&part);
    unpack(&bytes, &part)?;
    if program(&part).is_none() {
        return Err(format!("{} {want} has no node in it", p.name));
    }
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::rename(&part, &dir).map_err(|e| e.to_string())?;
    put_whole(&versions.join(CURRENT), &want)?;
    Ok(Checked { targets, channel, want: want_now, unpacked: Some((want, dir)) })
}

/// A version unpacked and not yet run that the metadata no longer takes this node to isn't what the next start runs.
fn forget_unwanted(versions: &Path, targets: &Targets, place: &Place, running: &str) {
    if word_in(versions, CURRENT).is_some_and(|v| newer(&v, running) && !still_wanted(&v, targets, place)) {
        let _ = std::fs::remove_file(versions.join(CURRENT));
    }
}

/// The browser add-on's package for `machine` in release `version`, fetched and checked: the package the update metadata
/// names for that release (checked as an update is), else, for a release the metadata no longer names, the one its own
/// manifest names (in `unbrowse` of that version, signed by the release key `key`). Either way the tarball's bytes are
/// the ones the release signed for; anything else is refused.
pub fn browser_tarball(reg: &str, builtin: &Root, key: &str, version: &str, machine: &str, versions: &Path, now: u64) -> Result<Vec<u8>, String> {
    let client = reqwest::blocking::Client::builder().timeout(Duration::from_secs(300)).build().map_err(|e| e.to_string())?;
    let from_metadata = || -> Result<Option<Package>, String> {
        let latest: Value = serde_json::from_slice(&get(&client, &format!("{reg}/{}/latest", escaped(METADATA_PACKAGE)), MAX_ANSWER)?)
            .map_err(|e| format!("{METADATA_PACKAGE}: {e}"))?;
        let v = latest["version"].as_str().ok_or_else(|| format!("npm's {METADATA_PACKAGE} has no version"))?.to_string();
        let pkg = tarball(&client, reg, METADATA_PACKAGE, &v, None)?;
        let targets = check_metadata(builtin, &|p| find_file(&pkg, p), versions, now)?;
        Ok(targets.releases.get(version).and_then(|r| r.browsers.get(machine)).cloned())
    };
    let from_manifest = || -> Result<Package, String> {
        let pkg = tarball(&client, reg, "unbrowse", version, None)?;
        let m = find_file(&pkg, "manifest.json")?.ok_or_else(|| format!("unbrowse {version} carries no manifest"))?;
        let sig = find_file(&pkg, "manifest.sig")?.ok_or_else(|| format!("unbrowse {version}'s manifest isn't signed"))?;
        let m = verify(&m, String::from_utf8_lossy(&sig).trim(), key)?;
        if m.version != version {
            return Err(format!("unbrowse {version} carries the manifest of {}", m.version));
        }
        m.browsers.get(machine).cloned().ok_or_else(|| format!("release {version} has no browser for {machine}"))
    };
    let p = match from_metadata() {
        Ok(Some(p)) => p,
        Ok(None) | Err(_) => from_manifest()?,
    };
    tarball(&client, reg, &p.name, version, Some(&p.integrity))
}

/// An install that has the browser keeps it across an update into a release that carries none beside its node (the
/// browser became an add-on, `browsers.rs`): the new release's browser package, fetched and checked against the
/// targets, goes where the node keeps its add-on; if that fails, the program this node drives is copied there, so
/// browsing works after the restart either way. An install with no browser gets none.
fn carry_browser(reg: &str, targets: &Targets, version: &str, machine: &str, dir: &Path) {
    let Some(node) = program(dir) else { return };
    if node.with_file_name(crate::browsers::program_file()).is_file() {
        return;
    }
    let Ok(have) = crate::browse::binary() else { return };
    if crate::browsers::addon_version().as_deref() == Some(version) {
        return;
    }
    let fetched = targets
        .releases
        .get(version)
        .and_then(|r| r.browsers.get(machine))
        .ok_or_else(|| format!("{version} names no browser for {machine}"))
        .and_then(|p| {
            let client = reqwest::blocking::Client::builder().timeout(Duration::from_secs(300)).build().map_err(|e| e.to_string())?;
            tarball(&client, reg, &p.name, version, Some(&p.integrity))
        })
        .and_then(|tgz| crate::browsers::put_package(&tgz, version));
    if let Err(e) = fetched {
        eprintln!("update: {version}'s browser wasn't fetched ({e}); keeping this one's");
        if let Err(e) = crate::browsers::put_program(&have, RUNNING) {
            eprintln!("update: keeping the browser: {e}");
        }
    }
}

/// The browser add-on's package for this machine, of the release this node is.
pub fn browser_package() -> Result<Vec<u8>, String> {
    if !released() {
        return Err("this node was built from source, so no release holds its browser: build it (cargo build --release in unbrowse-browser/cli) and run `unbrowse browser install --from <the program it built>`".into());
    }
    let machine = platform().ok_or("there is no released browser for this machine")?;
    browser_tarball(&registry(), &builtin_root(), RELEASE_KEY, RUNNING, machine, &versions(), store::now())
}

/// The node's place for a rollout: its owner's channel, and its identity once the key is open.
fn place(node: Option<&crate::node::Node>) -> Place {
    let chosen = store::load_settings().update_channel.as_deref().and_then(Channel::parse);
    let seed = node.and_then(|n| n.identity.reading().as_ref()?.as_ref().ok().map(|v| v.address.clone()));
    Place { chosen, seed, now: store::now() }
}

/// A check under way, said in the status for as long as it lasts, a panic in it included.
struct Checking;

impl Checking {
    fn started() -> Checking {
        set(|s| s.checking = true);
        Checking
    }
}

impl Drop for Checking {
    fn drop(&mut self) {
        set(|s| s.checking = false);
    }
}

/// One check, its result said in the status: the version unpacked, if there was a newer one for this node.
pub fn check_now(node: Option<&crate::node::Node>) -> Result<Option<(String, PathBuf)>, String> {
    let machine = platform().ok_or("this machine has no released package")?;
    let checking = Checking::started();
    let r = check(&registry(), &builtin_root(), RUNNING, machine, &versions(), &place(node));
    if let Ok(Checked { unpacked: Some((v, dir)), targets, .. }) = &r {
        carry_browser(&registry(), targets, v, machine, dir);
    }
    drop(checking);
    let gave_up = word_in(&versions(), GAVE_UP);
    set(|s| {
        match &r {
            Ok(c) => {
                s.error = c.want.as_ref().filter(|w| gave_up.as_ref() == Some(*w) && newer(w, RUNNING)).map(|w| format!("{w} didn't start here, so this node stays on {RUNNING} until a newer release"));
                s.ready = c.unpacked.as_ref().map(|(v, _)| v.clone()).or(s.ready.take());
                s.latest = c.want.clone().or(s.latest.take());
                s.min_version = Some(c.targets.min_version.clone());
                s.channel = Some(c.channel.name().into());
                s.halted = c.targets.halt.clone();
            }
            Err(e) => s.error = Some(e.clone()),
        }
    });
    r.map(|c| c.unpacked)
}

/// The owner's `unbrowse update`: checks now, whether or not updates are on, and restarts into a newer release once no
/// call is in flight. A build the release didn't make never updates itself.
pub fn update_now(node: &Arc<crate::node::Node>) -> Result<Status, String> {
    if !released() {
        return Err("this node was built from source, so it doesn't update itself".into());
    }
    let found = check_now(Some(node));
    node.events.emit("update", ());
    if let Some((v, dir)) = found? {
        if let Some(exe) = program(&dir) {
            let (node, rt) = (node.clone(), tokio::runtime::Handle::current());
            std::thread::spawn(move || restart_when_idle(&node, &rt, exe, v));
        }
    }
    Ok(status())
}

/// Checks now and every six hours; restarts into a newer version once no call is in flight.
pub fn run(node: Arc<crate::node::Node>) {
    if platform().is_none() {
        return;
    }
    let rt = tokio::runtime::Handle::current();
    // A release this node was started into proves itself by staying up.
    std::thread::spawn(|| {
        std::thread::sleep(PROVEN_AFTER);
        prove(&versions(), RUNNING);
    });
    std::thread::spawn(move || loop {
        if enabled() {
            // A panic in one pass ends that pass, not the node's updates for as long as it runs.
            let pass = std::panic::AssertUnwindSafe(|| {
                node.events.emit("update", ());
                match check_now(Some(&node)) {
                    Ok(Some((v, dir))) => {
                        node.events.emit("update", ());
                        if let Some(exe) = program(&dir) {
                            restart_when_idle(&node, &rt, exe, v);
                        }
                    }
                    Ok(None) => {}
                    Err(e) => eprintln!("update: {e}"),
                }
                node.events.emit("update", ());
            });
            if std::panic::catch_unwind(pass).is_err() {
                eprintln!("update: a check panicked; the next one runs as usual");
            }
        }
        std::thread::sleep(Duration::from_secs(6 * 3600));
    });
}

#[cfg(test)]
mod tests;
