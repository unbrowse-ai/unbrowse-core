//! The node keeps itself current. Each release puts `manifest.json` in the `unbrowse` package on npm: the release's
//! version, the oldest version the network still takes (`min_version`, from `MIN_VERSION` in the repository), and each
//! machine's package with the sha512 npm keeps for its tarball. Unbrowse's release key signs it (`manifest.sig`); the
//! key's public half is below, and nothing it hasn't signed is installed.
//!
//! A released node checks when it starts and every six hours. A newer release is fetched from npm, checked against
//! the manifest, unpacked into `~/.unbrowse/versions/<version>` and named in `versions/current`, and the node restarts
//! into it once no call is in flight. A node started from an older install runs the newest version there instead. A
//! node older than the network's `min_version` stays off the peer network, and its peers refuse it, until it runs a
//! release that is new enough: that is how a change the network can't mix with older nodes reaches all of them.
//!
//! The owner can turn updates off (`auto_update`). Only a build the release made updates itself (`UNBROWSE_RELEASE`
//! at build time): a dev build, or one built from source, never does.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};

use crate::store;

/// The public half of Unbrowse's release key (Ed25519).
const RELEASE_KEY: &str = "45e1a25e4ea96bb07b65176cb2d4a2eb754ce8b8eeb4b1b2164ceaf5fce4b0c6";

/// The version this program is.
pub const RUNNING: &str = env!("CARGO_PKG_VERSION");

/// Set on a node this updater started, so it never hands over again at once.
const HANDED_OVER: &str = "UNBROWSE_UPDATED";

/// The most read from the registry at once: its answers about a version, and a whole package. Nothing the registry
/// sends is trusted before the manifest is checked, so nothing it sends may be unbounded either.
const MAX_ANSWER: u64 = 1 << 20;
const MAX_PACKAGE: u64 = 512 << 20;
/// The most a package may hold unpacked, and the manifest and its signature.
const MAX_UNPACKED: u64 = 2 << 30;
const MAX_MANIFEST: u64 = 64 << 10;

/// A release, as its signed manifest says.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    pub version: String,
    pub min_version: String,
    /// By machine (`darwin-arm64`, `linux-x64`, `win32-x64`, …).
    pub platforms: BTreeMap<String, Package>,
}

/// A machine's package on npm and the sha512 of its tarball, as npm writes it (`sha512-<base64>`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Package {
    pub name: String,
    pub integrity: String,
}

/// What the window shows of updates.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Status {
    pub running: String,
    /// Updates run in this build, and the owner hasn't turned them off.
    pub enabled: bool,
    pub latest: Option<String>,
    pub min_version: Option<String>,
    /// This node is older than the network takes.
    pub outdated: bool,
    pub checking: bool,
    /// A newer version unpacked, which the node restarts into once nothing is in flight.
    pub ready: Option<String>,
    pub error: Option<String>,
}

static STATUS: Mutex<Option<Status>> = Mutex::new(None);

pub fn status() -> Status {
    let mut s = STATUS.lock().unwrap().clone().unwrap_or_default();
    s.running = RUNNING.into();
    s.enabled = enabled();
    s.min_version = s.min_version.or_else(min_version);
    s.outdated = below_minimum();
    s
}

fn set(f: impl FnOnce(&mut Status)) {
    let mut s = STATUS.lock().unwrap();
    f(s.get_or_insert_with(Status::default));
}

/// Whether this node updates itself: a released build whose owner hasn't turned updates off.
pub fn enabled() -> bool {
    option_env!("UNBROWSE_RELEASE").is_some() && store::load_settings().auto_update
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

/// Reads a manifest, if `key` signed exactly these bytes (`sig` is the signature in hex).
pub fn verify(manifest: &[u8], sig: &str, key: &str) -> Result<Manifest, String> {
    let key: [u8; 32] = hex::decode(key).ok().and_then(|k| k.try_into().ok()).ok_or("the release key isn't a key")?;
    let key = ed25519_dalek::VerifyingKey::from_bytes(&key).map_err(|e| e.to_string())?;
    let sig = hex::decode(sig.trim()).map_err(|_| "the manifest's signature isn't hex")?;
    let sig = ed25519_dalek::Signature::from_slice(&sig).map_err(|_| "the manifest's signature isn't one")?;
    key.verify_strict(manifest, &sig).map_err(|_| "the manifest isn't signed by Unbrowse's release key")?;
    serde_json::from_slice(manifest).map_err(|e| format!("the manifest can't be read: {e}"))
}

/// npm's integrity string for these bytes.
pub fn integrity(bytes: &[u8]) -> String {
    format!("sha512-{}", base64::engine::general_purpose::STANDARD.encode(Sha512::digest(bytes)))
}

fn versions() -> PathBuf {
    store::home().join("versions")
}

/// The last manifest this node checked, kept so the network's `min_version` holds from the start.
fn kept() -> Option<Manifest> {
    kept_by(RELEASE_KEY, &versions())
}

/// The kept manifest and its signature, in one file: written whole or not at all (`keep`), so the pair is always one
/// release's, and a node stopped mid-write still holds the newest it kept.
#[derive(Serialize, Deserialize)]
struct KeptManifest {
    /// The manifest's bytes as signed, in hex.
    manifest: String,
    sig: String,
}

const KEPT: &str = "kept-manifest.json";

fn kept_by(key: &str, dir: &Path) -> Option<Manifest> {
    let (m, sig) = match std::fs::read(dir.join(KEPT)) {
        Ok(text) => {
            let k: KeptManifest = serde_json::from_slice(&text).ok()?;
            (hex::decode(k.manifest).ok()?, k.sig)
        }
        // Kept by a release before the pair shared a file.
        Err(_) => (std::fs::read(dir.join("manifest.json")).ok()?, std::fs::read_to_string(dir.join("manifest.sig")).ok()?),
    };
    verify(&m, &sig, key).ok()
}

/// The oldest version the network takes, as the newest manifest this node has checked says.
pub fn min_version() -> Option<String> {
    kept().map(|m| m.min_version)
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

/// The newest version unpacked here, if it is newer than this program.
fn waiting() -> Option<(String, PathBuf)> {
    let v = std::fs::read_to_string(versions().join("current")).ok()?.trim().to_string();
    if !newer(&v, RUNNING) {
        return None;
    }
    Some((v.clone(), program(&versions().join(&v))?))
}

/// At start: a newer version unpacked here runs instead of this one.
pub fn run_newest() {
    if !enabled() || std::env::var_os(HANDED_OVER).is_some() {
        return;
    }
    if let Some((v, exe)) = waiting() {
        eprintln!("update: running {v}, the newest here");
        hand_over(&exe);
    }
}

/// Becomes the node at `exe`, with this one's arguments. On Unix it takes this process's place; on Windows it starts
/// on its own and this one ends, and it waits for the port this one leaves.
fn hand_over(exe: &Path) {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(std::env::args_os().skip(1)).env(HANDED_OVER, "1");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let e = cmd.exec();
        eprintln!("update: couldn't start {}: {e}", exe.display());
    }
    #[cfg(windows)]
    match cmd.spawn() {
        Ok(_) => std::process::exit(0),
        Err(e) => eprintln!("update: couldn't start {}: {e}", exe.display()),
    }
}

/// Whether this node was started by an update, and may find its port not yet free.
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

/// A package version's tarball from the registry, checked against the integrity `want` (or npm's own when `None`).
fn tarball(client: &reqwest::blocking::Client, reg: &str, name: &str, version: &str, want: Option<&str>) -> Result<Vec<u8>, String> {
    let meta: serde_json::Value = serde_json::from_slice(&get(client, &format!("{reg}/{}/{version}", name.replace('/', "%2f")), MAX_ANSWER)?)
        .map_err(|e| format!("{name}@{version}: {e}"))?;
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

/// One small file from an npm tarball. The `unbrowse` package is read before its manifest is checked, so the read
/// stops at the manifest's size limit, whatever the archive says it holds.
fn read_file(tgz: &[u8], path: &str) -> Result<Vec<u8>, String> {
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
                return Err(format!("the package's {path} is larger than a manifest"));
            }
            return Ok(out);
        }
    }
    Err(format!("the package has no {path}"))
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

/// Checks npm for a newer release and unpacks it into `versions`. Returns the version unpacked, if there was one.
pub fn check(reg: &str, key: &str, running: &str, machine: &str, versions: &Path) -> Result<Option<(Manifest, PathBuf)>, String> {
    let client = reqwest::blocking::Client::builder().timeout(Duration::from_secs(300)).build().map_err(|e| e.to_string())?;
    let latest: serde_json::Value = serde_json::from_slice(&get(&client, &format!("{reg}/unbrowse/latest"), MAX_ANSWER)?).map_err(|e| e.to_string())?;
    let v = latest["version"].as_str().ok_or("npm's unbrowse has no version")?.to_string();
    // The manifest comes in `unbrowse` itself, which the release publishes last.
    let pkg = tarball(&client, reg, "unbrowse", &v, None)?;
    let m = verify(&read_file(&pkg, "manifest.json")?, &String::from_utf8_lossy(&read_file(&pkg, "manifest.sig")?), key)?;
    if m.version != v {
        return Err(format!("npm's unbrowse {v} carries the manifest of {}", m.version));
    }
    keep(&pkg, &m, key, versions)?;
    set(|s| {
        s.latest = Some(v.clone());
        s.min_version = Some(m.min_version.clone());
    });
    if !newer(&v, running) {
        return Ok(None);
    }
    let p = m.platforms.get(machine).ok_or_else(|| format!("{v} has nothing for {machine}"))?;
    let bytes = tarball(&client, reg, &p.name, &v, Some(&p.integrity))?;
    let dir = versions.join(&v);
    let part = versions.join(format!("{v}.partial"));
    let _ = std::fs::remove_dir_all(&part);
    unpack(&bytes, &part)?;
    if program(&part).is_none() {
        return Err(format!("{} {v} has no node in it", p.name));
    }
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::rename(&part, &dir).map_err(|e| e.to_string())?;
    std::fs::write(versions.join("current"), &v).map_err(|e| e.to_string())?;
    Ok(Some((m, dir)))
}

/// Keeps the newest checked manifest beside the versions. An older one, even signed, never takes its place: a registry
/// (or someone answering for it) that serves an old release can't lower the network's `min_version` here.
fn keep(pkg: &[u8], m: &Manifest, key: &str, versions: &Path) -> Result<(), String> {
    if kept_by(key, versions).is_some_and(|k| newer(&k.version, &m.version)) {
        return Ok(());
    }
    let k = KeptManifest { manifest: hex::encode(read_file(pkg, "manifest.json")?), sig: String::from_utf8_lossy(&read_file(pkg, "manifest.sig")?).into_owned() };
    store::write_json(&versions.join(KEPT), &k)?;
    // The pair as an older release kept it goes: read in place of the file above whenever that is missing, a torn
    // one would hold the minimum back.
    for f in ["manifest.json", "manifest.sig"] {
        let _ = std::fs::remove_file(versions.join(f));
    }
    Ok(())
}

/// Checks now and every six hours; restarts into a newer version once no call is in flight.
pub fn run(node: Arc<crate::Node>) {
    let Some(machine) = platform() else { return };
    // The node leaves the peer network before it hands over, from this thread, on the runtime that runs it.
    let rt = tokio::runtime::Handle::current();
    std::thread::spawn(move || loop {
        if enabled() {
            set(|s| s.checking = true);
            node.events.emit("update", ());
            match check(&registry(), RELEASE_KEY, RUNNING, machine, &versions()) {
                Ok(Some((m, dir))) => {
                    set(|s| {
                        s.checking = false;
                        s.error = None;
                        s.ready = Some(m.version.clone());
                    });
                    node.events.emit("update", ());
                    // Waits for what's in flight, an hour at most.
                    for _ in 0..720 {
                        if IN_FLIGHT.load(Ordering::SeqCst) == 0 {
                            break;
                        }
                        std::thread::sleep(Duration::from_secs(5));
                    }
                    if let Some(exe) = program(&dir) {
                        eprintln!("update: restarting into {}", m.version);
                        // A restart is a clean stop: the peers hear this node is leaving, and the new release is
                        // admitted afresh when it connects.
                        rt.block_on(crate::peers::leave(&node));
                        hand_over(&exe);
                    }
                }
                Ok(None) => set(|s| {
                    s.checking = false;
                    s.error = None;
                }),
                Err(e) => {
                    eprintln!("update: {e}");
                    set(|s| {
                        s.checking = false;
                        s.error = Some(e);
                    });
                }
            }
            node.events.emit("update", ());
        }
        std::thread::sleep(Duration::from_secs(6 * 3600));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::Signer;
    use std::io::Write;

    fn key() -> (ed25519_dalek::SigningKey, String) {
        let k = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        let public = hex::encode(k.verifying_key().to_bytes());
        (k, public)
    }

    fn tgz(files: &[(&str, &[u8], u32)]) -> Vec<u8> {
        tgz_of(files, tar::EntryType::Regular)
    }

    fn tgz_of(files: &[(&str, &[u8], u32)], kind: tar::EntryType) -> Vec<u8> {
        let mut b = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        for (path, data, mode) in files {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(kind);
            h.set_size(data.len() as u64);
            h.set_mode(*mode);
            // Written raw so a test can name a path outside the package, as a hostile tarball would.
            h.as_gnu_mut().unwrap().name[..path.len()].copy_from_slice(path.as_bytes());
            h.set_cksum();
            b.append(&h, *data).unwrap();
        }
        b.into_inner().unwrap().finish().unwrap()
    }

    /// Only the release key's signature over the exact bytes counts: a changed byte or another key is refused.
    #[test]
    fn only_a_manifest_the_release_key_signed_is_read() {
        let (k, public) = key();
        let m = br#"{"version":"13.2.0","min_version":"13.0.0","platforms":{}}"#;
        let sig = hex::encode(k.sign(m).to_bytes());
        assert_eq!(verify(m, &sig, &public).unwrap().version, "13.2.0");
        let mut changed = m.to_vec();
        changed[13] = b'9';
        assert!(verify(&changed, &sig, &public).is_err());
        let (_, other) = (0, hex::encode(ed25519_dalek::SigningKey::from_bytes(&[8u8; 32]).verifying_key().to_bytes()));
        assert!(verify(m, &sig, &other).is_err());
        assert!(verify(m, "not hex", &public).is_err());
    }

    /// What the release writes (`.github/scripts/sign-manifest.mjs`, signed with the real release key in a dry run of
    /// the release on stand-in programs) is what the node reads with the key it trusts.
    #[test]
    fn the_node_reads_the_manifest_the_release_signs() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/release");
        let m = std::fs::read(dir.join("manifest.json")).unwrap();
        let sig = std::fs::read_to_string(dir.join("manifest.sig")).unwrap();
        let read = verify(&m, &sig, RELEASE_KEY).expect("the release key's signature");
        assert_eq!(read.min_version, "13.0.0");
        assert_eq!(read.platforms.len(), 5);
        assert!(read.platforms.values().all(|p| p.name.starts_with("@unbrowse/") && p.integrity.starts_with("sha512-")));
    }

    #[test]
    fn versions_compare_as_releases() {
        assert!(newer("13.10.0", "13.9.1"));
        assert!(!newer("13.1.0", "13.1.0"));
        assert!(!newer("0.1.0", "13.0.0"));
        assert!(!newer("garbage", "13.0.0"));
    }

    /// A package's files land under the folder, programs runnable; a path that climbs out is refused.
    #[test]
    fn a_package_unpacks_inside_its_folder_only() {
        let dir = std::env::temp_dir().join(format!("unbrowse-unpack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        unpack(&tgz(&[("package/bin/unbrowse-node", b"node", 0o755), ("package/LICENSE", b"l", 0o644)]), &dir).unwrap();
        assert!(program(&dir).is_some() || cfg!(windows));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join("bin/unbrowse-node")).unwrap().permissions().mode() & 0o111, 0o111);
        }
        let out = dir.join("escape");
        assert!(unpack(&tgz(&[("package/../escape", b"x", 0o644)]), &dir.join("inner")).is_err());
        assert!(!out.exists());
        // A link could carry a later file anywhere: none is unpacked.
        assert!(unpack(&tgz_of(&[("package/bin/away", b"", 0o777)], tar::EntryType::Symlink), &dir.join("links")).is_err());
        assert!(!dir.join("links/bin/away").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The whole check against a registry of its own: npm's `latest`, the signed manifest in `unbrowse`, the
    /// machine's package checked against the manifest's integrity, unpacked and named current. A package whose
    /// bytes aren't the manifest's is refused.
    #[test]
    fn a_newer_release_is_fetched_checked_and_unpacked() {
        let home = std::env::temp_dir().join(format!("unbrowse-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let versions = home.join("versions");
        let (k, public) = key();
        let machine = tgz(&[("package/bin/unbrowse-node", b"the new node", 0o755)]);
        let tampered = tgz(&[("package/bin/unbrowse-node", b"someone else's node", 0o755)]);
        let manifest = serde_json::to_vec(&Manifest {
            version: "13.2.0".into(),
            min_version: "13.1.0".into(),
            platforms: [("linux-x64".to_string(), Package { name: "@unbrowse/linux-x64".into(), integrity: integrity(&machine) })].into(),
        })
        .unwrap();
        let sig = hex::encode(k.sign(&manifest).to_bytes());
        let unbrowse = tgz(&[("package/manifest.json", &manifest, 0o644), ("package/manifest.sig", sig.as_bytes(), 0o644)]);

        for (served, ok) in [(tampered, false), (machine, true)] {
            let reg = serve("13.2.0", vec![unbrowse.clone(), served]);
            let r = check(&reg, &public, "13.1.0", "linux-x64", &versions);
            if !ok {
                assert!(r.unwrap_err().contains("isn't the package the release made"));
                assert!(!home.join("versions/13.2.0").exists());
                continue;
            }
            let (m, dir) = r.unwrap().expect("an update");
            assert_eq!(m.version, "13.2.0");
            assert_eq!(std::fs::read(dir.join("bin/unbrowse-node")).unwrap(), b"the new node");
            assert_eq!(std::fs::read_to_string(home.join("versions/current")).unwrap(), "13.2.0");
            assert_eq!(kept_by(&public, &versions).unwrap().min_version, "13.1.0");
        }
        // Already current: nothing to do.
        let reg = serve("13.2.0", vec![unbrowse.clone()]);
        assert!(check(&reg, &public, "13.2.0", "linux-x64", &versions).unwrap().is_none());
        // An older release, signed and all, served as the latest: the network's minimum here doesn't drop with it.
        let old = serde_json::to_vec(&Manifest { version: "13.1.5".into(), min_version: "13.0.0".into(), platforms: BTreeMap::new() }).unwrap();
        let old_sig = hex::encode(k.sign(&old).to_bytes());
        let reg = serve("13.1.5", vec![tgz(&[("package/manifest.json", &old, 0o644), ("package/manifest.sig", old_sig.as_bytes(), 0o644)])]);
        assert!(check(&reg, &public, "13.2.0", "linux-x64", &versions).unwrap().is_none());
        assert_eq!(kept_by(&public, &versions).unwrap().min_version, "13.1.0");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The kept manifest and its signature are one file, replaced whole: a write the node was stopped in (the pair as
    /// an older release wrote it, cut short; a file left half-written beside it) leaves the newest kept release's
    /// `min_version` standing, and an older release, signed and all, still can't lower it.
    #[test]
    fn kept_manifest_pair_never_lowers_min_version() {
        let home = std::env::temp_dir().join(format!("unbrowse-update-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let versions = home.join("versions");
        let (k, public) = key();
        let signed = |version: &str, min: &str| {
            let m = serde_json::to_vec(&Manifest { version: version.into(), min_version: min.into(), platforms: BTreeMap::new() }).unwrap();
            let sig = hex::encode(k.sign(&m).to_bytes());
            tgz(&[("package/manifest.json", &m, 0o644), ("package/manifest.sig", sig.as_bytes(), 0o644)])
        };
        let reg = serve("13.2.0", vec![signed("13.2.0", "13.1.0")]);
        assert!(check(&reg, &public, "13.2.0", "linux-x64", &versions).unwrap().is_none());
        assert_eq!(kept_by(&public, &versions).unwrap().min_version, "13.1.0");
        // What a stop mid-write leaves: an emptied manifest beside a signature that no longer matches it, and a
        // half-written file that never took the kept one's place.
        std::fs::write(versions.join("manifest.json"), b"").unwrap();
        std::fs::write(versions.join("manifest.sig"), b"00").unwrap();
        std::fs::write(versions.join(format!("{KEPT}.1.0.tmp")), b"{\"manifest\":\"7b").unwrap();
        assert_eq!(kept_by(&public, &versions).unwrap().min_version, "13.1.0", "the kept pair still reads whole");
        let reg = serve("13.1.5", vec![signed("13.1.5", "13.0.0")]);
        assert!(check(&reg, &public, "13.2.0", "linux-x64", &versions).unwrap().is_none());
        assert_eq!(kept_by(&public, &versions).unwrap().min_version, "13.1.0", "an older release never lowers it");
        // A newer one replaces it, whole.
        let reg = serve("13.3.0", vec![signed("13.3.0", "13.2.0")]);
        assert!(check(&reg, &public, "13.3.0", "linux-x64", &versions).unwrap().is_none());
        assert_eq!(kept_by(&public, &versions).unwrap().min_version, "13.2.0");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A registry of one release on 127.0.0.1: `unbrowse` (whose tarball is `tarballs[0]`) and the machine's package
    /// (`tarballs[1]`), each version's metadata naming its tarball as npm does.
    fn serve(version: &'static str, tarballs: Vec<Vec<u8>>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let b = base.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { continue };
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let line = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or_default().to_string();
                let path = line.split_whitespace().nth(1).unwrap_or_default().to_string();
                let body: Vec<u8> = match path.as_str() {
                    "/unbrowse/latest" => format!(r#"{{"version":"{version}"}}"#).into_bytes(),
                    p if p == format!("/unbrowse/{version}") => format!(r#"{{"dist":{{"tarball":"{b}/t/0","integrity":"{}"}}}}"#, integrity(&tarballs[0])).into_bytes(),
                    p if p == format!("/@unbrowse%2flinux-x64/{version}") => format!(r#"{{"dist":{{"tarball":"{b}/t/1"}}}}"#).into_bytes(),
                    p if p.starts_with("/t/") => tarballs[p[3..].parse::<usize>().unwrap()].clone(),
                    _ => Vec::new(),
                };
                let status = if body.is_empty() { "404 Not Found" } else { "200 OK" };
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(&body);
            }
        });
        base
    }
}
