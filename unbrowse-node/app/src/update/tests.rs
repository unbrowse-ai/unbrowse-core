use super::*;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::json;

fn tried(name: &str, current: &str) -> PathBuf {
    let dir = scratch(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(CURRENT), current).unwrap();
    dir
}

/// A release that dies as it starts gets its starts and no more: then nothing runs it, `current` no longer names it,
/// and the node stays on what it has. Nothing the bad release could do would have ended the loop.
#[test]
fn a_release_that_never_stays_up_is_given_up_on() {
    let dir = tried("gives-up", "2.0.0");
    assert!(about_to_start(&dir, "2.0.0") && about_to_start(&dir, "2.0.0"));
    assert!(!about_to_start(&dir, "2.0.0"), "the third start is the one that doesn't happen");
    assert_eq!(word_in(&dir, CURRENT), None);
    assert_eq!(word_in(&dir, GAVE_UP).as_deref(), Some("2.0.0"));
    assert!(about_to_start(&dir, "2.0.1"), "a newer release starts on a count of its own");
}

/// Staying up ends the trial: a proved release is started as often as a machine restarts, and counts nothing.
#[test]
fn a_release_that_stayed_up_is_never_counted_again() {
    let dir = tried("proved", "2.0.0");
    assert!(about_to_start(&dir, "2.0.0"));
    prove(&dir, "1.9.0");
    assert_eq!(word_in(&dir, PROVED), None, "what runs now isn't the release on trial");
    prove(&dir, "2.0.0");
    assert_eq!(word_in(&dir, PROVED).as_deref(), Some("2.0.0"));
    for _ in 0..5 {
        assert!(about_to_start(&dir, "2.0.0"));
    }
    assert_eq!(turn_of("2.0.0", Some("2.0.0"), &Trial::default()), Turn::Proved);
    assert_eq!(turn_of("2.0.1", Some("2.0.0"), &Trial { version: "2.0.0".into(), starts: 9 }), Turn::Try(1));
}

/// `current` is what every start reads: halted, or with the channel moved back past it or the owner on another,
/// it stops naming a release this node hasn't run, whichever comes first, a check or a start.
#[test]
fn a_release_the_metadata_took_back_is_no_longer_started() {
    let targets = |stable: &str, canary: Option<&str>, halt: Option<&str>| -> Targets {
        serde_json::from_value(json!({ "_type": "targets", "version": 1, "expires": 9, "min_version": "1.0.0", "channels": { "stable": stable, "canary": canary }, "canary_share": 10, "halt": halt, "releases": {} })).unwrap()
    };
    let knows = |chosen| Place { chosen, seed: Some("0xabc".into()), now: 1 };
    let at_start = Place { chosen: None, seed: None, now: 1 };
    assert!(still_wanted("2.0.0", &targets("2.0.0", None, None), &knows(None)));
    assert!(still_wanted("2.0.0", &targets("2.1.0", None, None), &knows(None)), "the channel went past it: still on the way there");
    assert!(!still_wanted("2.0.0", &targets("1.9.0", None, None), &knows(None)), "moved back");
    assert!(!still_wanted("2.0.0", &targets("2.0.0", None, Some("a bad release")), &knows(None)), "halted");
    assert!(!still_wanted("2.1.0", &targets("2.0.0", Some("2.1.0"), None), &knows(Some(Channel::Stable))), "the owner picked stable");
    assert!(still_wanted("2.1.0", &targets("2.0.0", Some("2.1.0"), None), &at_start), "its place in the rollout isn't known yet");
    assert!(!still_wanted("2.2.0", &targets("2.0.0", Some("2.1.0"), None), &at_start));
    let dir = tried("took-back", "2.0.0");
    forget_unwanted(&dir, &targets("2.0.0", None, None), &knows(None), "1.0.0");
    assert_eq!(word_in(&dir, CURRENT).as_deref(), Some("2.0.0"));
    forget_unwanted(&dir, &targets("1.9.0", None, None), &knows(None), "1.0.0");
    assert_eq!(word_in(&dir, CURRENT), None);
}

/// The node doesn't leave the network for a program that can't start: this is the check it makes while it still can
/// stay. A program it can't start is said, and so is one that starts and fails.
#[cfg(unix)]
#[test]
fn a_release_that_cant_start_is_found_before_the_node_leaves() {
    use std::os::unix::fs::PermissionsExt;
    let dir = scratch("answers");
    std::fs::create_dir_all(&dir).unwrap();
    let program = |name: &str, body: &str, mode: u32| {
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        p
    };
    assert!(answers(&program("fine", "#!/bin/sh\nexit 0\n", 0o755)).is_ok());
    assert!(answers(&program("dies", "#!/bin/sh\nexit 3\n", 0o755)).is_err());
    assert!(answers(&program("not-runnable", "#!/bin/sh\nexit 0\n", 0o644)).is_err());
    assert!(answers(&dir.join("not-there")).is_err());
    assert!(hand_over(&dir.join("not-there")).unwrap_err().contains("couldn't start"), "and a hand-over that fails says so to its caller");
}

/// A restart waits on the owner past where it stops waiting on a call: a call stuck for an hour doesn't hold updates
/// back for good, while a page in the owner's hands is theirs to finish.
#[test]
fn a_restart_waits_for_the_owner_longer_than_for_a_call() {
    let min = |m: u64| Duration::from_secs(m * 60);
    assert!(!waits_on(0, false, min(0)));
    assert!(waits_on(1, false, min(59)));
    assert!(!waits_on(1, false, min(60)), "a stuck call doesn't stop updates");
    assert!(waits_on(0, true, min(61)) && waits_on(1, true, min(61)), "an ask or a held page goes on being waited for");
    assert!(!waits_on(0, true, min(240)));
}

/// A panic in a check used to leave `checking` said for as long as the node ran, with no check ever coming.
#[test]
fn a_check_that_panics_doesnt_stay_checking() {
    let _ = std::panic::catch_unwind(|| {
        let _checking = Checking::started();
        panic!("a pass panics");
    });
    assert!(!status().checking);
}

/// A restart after a new build was copied over the running program starts the new build at the program's path:
/// Linux names the replaced program `<path> (deleted)`, a file that isn't there.
#[test]
fn a_restart_starts_the_program_that_replaced_this_one() {
    let dir = scratch("replaced");
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("unbrowse-node");
    std::fs::write(&exe, b"new build").unwrap();
    assert_eq!(at_its_path(dir.join("unbrowse-node (deleted)")), exe);
    assert_eq!(at_its_path(exe.clone()), exe);
    // A program truly named so is left as it is.
    let odd = dir.join("odd (deleted)");
    std::fs::write(&odd, b"x").unwrap();
    assert_eq!(at_its_path(odd.clone()), odd);
}
use std::io::Write;

/// A test key from a fixed seed. Never a release key: these exist only here and in the script's tests.
fn test_key(seed: u8) -> (SigningKey, String) {
    let k = SigningKey::from_bytes(&[seed; 32]);
    let public = hex::encode(k.verifying_key().to_bytes());
    (k, public)
}

fn key() -> (SigningKey, String) {
    test_key(7)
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

/// A metadata file: `signed`, signed by each of `keys`.
fn sign(signed: &Value, keys: &[&SigningKey]) -> Vec<u8> {
    let bytes = canonical(signed);
    let sigs: Vec<Value> =
        keys.iter().map(|k| json!({ "keyid": hex::encode(k.verifying_key().to_bytes()), "sig": hex::encode(k.sign(&bytes).to_bytes()) })).collect();
    serde_json::to_vec_pretty(&json!({ "signed": signed, "signatures": sigs })).unwrap()
}

const NOW: u64 = 1_800_000_000;
const DAY: u64 = 86_400;

fn role(keys: &[&str], threshold: usize) -> Value {
    json!({ "keys": keys, "threshold": threshold })
}

fn root_json(version: u64, root: Value, targets: Value, timestamp: Value) -> Value {
    json!({ "_type": "root", "version": version, "expires": NOW + 365 * DAY, "roles": { "root": root, "targets": targets, "timestamp": timestamp } })
}

fn targets_json(version: u64, stable: &str, canary: Option<&str>, share: u8, halt: Option<&str>, releases: Value) -> Value {
    json!({ "_type": "targets", "version": version, "expires": NOW + 365 * DAY, "min_version": "13.0.0", "releases": releases,
        "channels": { "stable": stable, "canary": canary }, "canary_share": share, "halt": halt })
}

fn timestamp_json(version: u64, expires: u64, targets: &[u8]) -> Value {
    let t: Value = serde_json::from_slice(targets).unwrap();
    json!({ "_type": "timestamp", "version": version, "expires": expires,
        "targets": { "version": t["signed"]["version"], "sha256": hex::encode(Sha256::digest(targets)) } })
}

/// The metadata package's files, by their path in it.
type Files = BTreeMap<String, Vec<u8>>;

fn reader(files: &Files) -> impl Fn(&str) -> Result<Option<Vec<u8>>, String> + '_ {
    move |p| Ok(files.get(p).cloned())
}

/// Targets and a timestamp for them, signed by `tk` and `sk`.
fn metadata(targets: &Value, tk: &SigningKey, ts_version: u64, expires: u64, sk: &SigningKey) -> Files {
    let t = sign(targets, &[tk]);
    let ts = sign(&timestamp_json(ts_version, expires, &t), &[sk]);
    [("targets.json".to_string(), t), ("timestamp.json".to_string(), ts)].into()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("unbrowse-update-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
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
    let (_, other) = test_key(8);
    assert!(verify(m, &sig, &other).is_err());
    assert!(verify(m, "not hex", &public).is_err());
}

/// What the release writes for nodes from before the metadata (`.github/scripts/sign-manifest.mjs`, signed with the
/// real release key in a dry run of the release on stand-in programs) is what such a node reads with the key it
/// trusts.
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

/// What `.github/scripts/updates.mjs` writes, with test keys, is what the node checks: the same canonical bytes,
/// the same roles. The script's own test (`.github/scripts/test/updates.test.mjs`) writes these files again and
/// fails if they differ.
#[test]
fn the_node_reads_the_metadata_the_release_script_signs() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/updates");
    let files: Files = ["root/2.root.json", "targets.json", "timestamp.json"]
        .iter()
        .map(|p| (p.to_string(), std::fs::read(dir.join(p)).unwrap_or_else(|e| panic!("{p}: {e}"))))
        .collect();
    // The script's test keys: seed 1 the release key the built-in root names, 2 and 3 the new root's root keys,
    // 4 its targets key, 5 its timestamp key.
    let builtin = builtin_root_of(&test_key(1).1);
    let home = scratch("fixture");
    let t = check_metadata(&builtin, &reader(&files), &home, 1_790_000_000).expect("the script's metadata checks");
    assert_eq!(t.channels.canary.as_deref(), Some("13.6.0"));
    assert_eq!(t.channels.stable, "13.5.0");
    assert_eq!(t.canary_share, 10);
    assert!(t.releases["13.6.0"].platforms["linux-x64"].integrity.starts_with("sha512-"));
    assert_eq!(trusted_in(&builtin, &home).root.roles.root.threshold, 2);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn canonical_bytes_sort_every_key_and_drop_space() {
    let v: Value = serde_json::from_str(r#"{ "b": [1, {"z": "é\n", "a": null}], "a": true }"#).unwrap();
    assert_eq!(String::from_utf8(canonical(&v)).unwrap(), r#"{"a":true,"b":[1,{"a":null,"z":"é\n"}]}"#);
}

#[test]
fn versions_compare_as_releases() {
    assert!(newer("13.10.0", "13.9.1"));
    assert!(!newer("13.1.0", "13.1.0"));
    assert!(!newer("0.1.0", "13.0.0"));
    assert!(!newer("garbage", "13.0.0"));
}

/// A timestamp past its expiry is refused, however well signed: a mirror that keeps serving the metadata it had
/// can hold a node back a week at most, and the node says so. A fresh one is taken.
#[test]
fn expired_timestamp_metadata_is_refused() {
    let (k, public) = key();
    let builtin = builtin_root_of(&public);
    let home = scratch("expired");
    let t = targets_json(1, "13.2.0", None, 0, None, json!({}));
    let stale = metadata(&t, &k, 1, NOW - 1, &k);
    let e = check_metadata(&builtin, &reader(&stale), &home, NOW).unwrap_err();
    assert!(e.contains("timestamp expired"), "{e}");
    assert!(trusted_in(&builtin, &home).timestamp.is_none(), "nothing expired is kept");
    let fresh = metadata(&t, &k, 2, NOW + 7 * DAY, &k);
    assert_eq!(check_metadata(&builtin, &reader(&fresh), &home, NOW).unwrap().channels.stable, "13.2.0");
    // The same metadata a week later is stale.
    assert!(check_metadata(&builtin, &reader(&fresh), &home, NOW + 8 * DAY).unwrap_err().contains("timestamp expired"));
    // Targets past their own expiry are refused too, under a fresh timestamp.
    let mut old = t.clone();
    old["version"] = json!(2);
    old["expires"] = json!(NOW - 1);
    assert!(check_metadata(&builtin, &reader(&metadata(&old, &k, 3, NOW + DAY, &k)), &home, NOW).unwrap_err().contains("expired"));
    let _ = std::fs::remove_dir_all(&home);
}

/// A node follows the owner's rotation from the root it trusts: root 2 signed by root 1's key and by its own two of
/// three, naming new targets and timestamp keys. From then on only the new keys sign; what the old key signs is
/// refused, and a root signed by the new keys alone, or out of order, is never taken.
#[test]
fn a_rotated_root_is_followed() {
    let (release, release_pub) = test_key(1);
    let (r1, r1p) = test_key(2);
    let (r2, r2p) = test_key(3);
    let (_, r3p) = test_key(9);
    let (tk, tkp) = test_key(4);
    let (sk, skp) = test_key(5);
    let builtin = builtin_root_of(&release_pub);
    let home = scratch("rotate");
    let t = targets_json(1, "13.2.0", None, 0, None, json!({}));

    let root2 = root_json(2, role(&[&r1p, &r2p, &r3p], 2), role(&[&tkp], 1), role(&[&skp], 1));
    // One of the new root keys isn't enough of them.
    let mut files = metadata(&t, &tk, 1, NOW + DAY, &sk);
    files.insert("root/2.root.json".into(), sign(&root2, &[&release, &r1]));
    assert!(check_metadata(&builtin, &reader(&files), &home, NOW).unwrap_err().contains("by its own keys"));
    // The new keys alone, without root 1's say, aren't either.
    files.insert("root/2.root.json".into(), sign(&root2, &[&r1, &r2]));
    assert!(check_metadata(&builtin, &reader(&files), &home, NOW).unwrap_err().contains("by root 1's keys"));
    // Both: followed, and the new targets and timestamp keys sign from now on.
    files.insert("root/2.root.json".into(), sign(&root2, &[&release, &r1, &r2]));
    check_metadata(&builtin, &reader(&files), &home, NOW).expect("root 2 is followed");
    assert_eq!(trusted_in(&builtin, &home).root.version, 2);

    // The release key signs no more targets: root 2 doesn't name it.
    let mut by_old = metadata(&targets_json(2, "13.3.0", None, 0, None, json!({})), &release, 2, NOW + DAY, &sk);
    by_old.insert("root/2.root.json".into(), files["root/2.root.json"].clone());
    assert!(check_metadata(&builtin, &reader(&by_old), &home, NOW).unwrap_err().contains("targets isn't signed"));

    // Root 3, signed by root 2's keys and its own, follows; one skipping a version doesn't.
    let root3 = root_json(3, role(&[&r1p, &r2p], 2), role(&[&tkp], 1), role(&[&skp], 1));
    let mut later = metadata(&targets_json(3, "13.3.0", None, 0, None, json!({})), &tk, 3, NOW + DAY, &sk);
    later.insert("root/3.root.json".into(), sign(&root3, &[&r1, &r2]));
    check_metadata(&builtin, &reader(&later), &home, NOW).expect("root 3 is followed");
    assert_eq!(trusted_in(&builtin, &home).root.version, 3);
    let skipped = root_json(5, role(&[&r1p, &r2p], 2), role(&[&tkp], 1), role(&[&skp], 1));
    assert!(next_root(&trusted_in(&builtin, &home).root, &sign(&skipped, &[&r1, &r2])).unwrap_err().contains("comes where root 4"));
    let _ = std::fs::remove_dir_all(&home);
}

/// Once a node has checked a timestamp and targets, older ones are refused even when every signature is good: a
/// registry, or someone answering for it, can't roll the metadata back.
#[test]
fn rolled_back_metadata_is_refused() {
    let (k, public) = key();
    let builtin = builtin_root_of(&public);
    let home = scratch("rollback");
    let new = metadata(&targets_json(5, "13.3.0", None, 0, None, json!({})), &k, 5, NOW + DAY, &k);
    check_metadata(&builtin, &reader(&new), &home, NOW).unwrap();
    let old_ts = metadata(&targets_json(5, "13.3.0", None, 0, None, json!({})), &k, 4, NOW + DAY, &k);
    assert!(check_metadata(&builtin, &reader(&old_ts), &home, NOW).unwrap_err().contains("timestamp 4 is older than 5"));
    let old_targets = metadata(&targets_json(4, "13.2.0", None, 0, None, json!({})), &k, 6, NOW + DAY, &k);
    assert!(check_metadata(&builtin, &reader(&old_targets), &home, NOW).unwrap_err().contains("targets 4 are older than 5"));
    // A timestamp whose targets aren't the file served beside it.
    let mut mixed = new.clone();
    mixed.insert("targets.json".into(), sign(&targets_json(5, "13.9.0", None, 0, None, json!({})), &[&k]));
    assert!(check_metadata(&builtin, &reader(&mixed), &home, NOW).unwrap_err().contains("aren't the ones its timestamp names"));
    let _ = std::fs::remove_dir_all(&home);
}

/// A node's place for a release's canary is the same at every check, about the share the targets say, and only
/// grows as the share does.
#[test]
fn a_canary_share_picks_the_same_nodes_and_about_that_many() {
    let t = |share| targets_json(1, "13.2.0", Some("13.3.0"), share, None, json!({}));
    let t10: Targets = serde_json::from_value(t(10)).unwrap();
    let t50: Targets = serde_json::from_value(t(50)).unwrap();
    let at = |seed: String, chosen| Place { chosen, seed: Some(seed), now: NOW };
    let canary_at = |t: &Targets| (0..2000).filter(|i| choose(t, &at(format!("0x{i:040x}"), None)).0 == Channel::Canary).collect::<BTreeSet<_>>();
    let (ten, fifty) = (canary_at(&t10), canary_at(&t50));
    assert!((150..250).contains(&ten.len()), "{} of 2000 at 10%", ten.len());
    assert!(ten.is_subset(&fifty), "raising the share keeps the nodes already on canary");
    assert_eq!(canary_at(&t10), ten, "the same nodes at every check");
    // A node that picked its channel runs it, whatever its hash.
    let some = ten.iter().next().copied().unwrap();
    assert_eq!(choose(&t10, &at(format!("0x{some:040x}"), Some(Channel::Stable))), (Channel::Stable, Some("13.2.0".into())));
    assert_eq!(choose(&t10, &Place { chosen: Some(Channel::Canary), seed: None, now: NOW }), (Channel::Canary, Some("13.3.0".into())));
    // No identity yet and no channel picked: stable.
    assert_eq!(choose(&t10, &Place { chosen: None, seed: None, now: NOW }).0, Channel::Stable);
}

/// A package's files land under the folder, programs runnable; a path that climbs out is refused.
#[test]
fn a_package_unpacks_inside_its_folder_only() {
    let dir = scratch("unpack");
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

/// A release for linux-x64 whose node program holds `node`, and its entry in the targets.
fn release(node: &[u8]) -> (Vec<u8>, Value) {
    let pkg = tgz(&[("package/bin/unbrowse-node", node, 0o755)]);
    let entry = json!({ "platforms": { "linux-x64": { "name": "@unbrowse/linux-x64", "integrity": integrity(&pkg) } } });
    (pkg, entry)
}

/// The metadata package of `files`, as npm serves it.
fn metadata_package(files: &Files) -> Vec<u8> {
    let paths: Vec<(String, Vec<u8>)> = files.iter().map(|(p, b)| (format!("package/{p}"), b.clone())).collect();
    tgz(&paths.iter().map(|(p, b)| (p.as_str(), b.as_slice(), 0o644)).collect::<Vec<_>>())
}

/// The whole check against a registry of its own: the metadata package npm calls latest, checked, then the
/// machine's package for the version this node's channel runs, checked against the targets' integrity, unpacked
/// and named current. A package whose bytes aren't the targets' is refused.
#[test]
fn a_newer_release_is_fetched_checked_and_unpacked() {
    let home = scratch("fetch");
    let versions = home.join("versions");
    let (k, public) = key();
    let builtin = builtin_root_of(&public);
    let (machine, entry) = release(b"the new node");
    let tampered = tgz(&[("package/bin/unbrowse-node", b"someone else's node", 0o755)]);
    let files = metadata(&targets_json(1, "13.2.0", None, 0, None, json!({ "13.2.0": entry })), &k, 1, NOW + DAY, &k);
    let stable = Place { chosen: None, seed: Some("0xabc".into()), now: NOW };

    for (served, ok) in [(tampered, false), (machine.clone(), true)] {
        let reg = serve(vec![(METADATA_PACKAGE, "1.0.1", metadata_package(&files)), ("@unbrowse/linux-x64", "13.2.0", served)]);
        let r = check(&reg, &builtin, "13.1.0", "linux-x64", &versions, &stable);
        if !ok {
            assert!(r.unwrap_err().contains("isn't the package the release made"));
            assert!(!versions.join("13.2.0").exists());
            continue;
        }
        let (v, dir) = r.unwrap().unpacked.expect("an update");
        assert_eq!(v, "13.2.0");
        assert_eq!(std::fs::read(dir.join("bin/unbrowse-node")).unwrap(), b"the new node");
        assert_eq!(std::fs::read_to_string(versions.join("current")).unwrap(), "13.2.0");
    }
    // Already current: nothing to do.
    let reg = serve(vec![(METADATA_PACKAGE, "1.0.1", metadata_package(&files))]);
    assert!(check(&reg, &builtin, "13.2.0", "linux-x64", &versions, &stable).unwrap().unpacked.is_none());
    // Stable moved back to an older release, signed and current: the node doesn't follow it down.
    let back = metadata(&targets_json(2, "13.1.5", None, 0, None, json!({ "13.1.5": release(b"old").1 })), &k, 2, NOW + DAY, &k);
    let reg = serve(vec![(METADATA_PACKAGE, "1.0.2", metadata_package(&back))]);
    assert!(check(&reg, &builtin, "13.2.0", "linux-x64", &versions, &stable).unwrap().unpacked.is_none());
    let _ = std::fs::remove_dir_all(&home);
}

/// A release on canary reaches the nodes on canary and no other: one that picked canary, and those the share
/// draws, unpack it; one on stable keeps to stable's release.
#[test]
fn a_canary_release_reaches_only_canary_nodes() {
    let home = scratch("canary");
    let (k, public) = key();
    let builtin = builtin_root_of(&public);
    let (stable_pkg, stable_entry) = release(b"stable node");
    let (canary_pkg, canary_entry) = release(b"canary node");
    let t = targets_json(1, "13.2.0", Some("13.3.0"), 10, None, json!({ "13.2.0": stable_entry, "13.3.0": canary_entry }));
    let files = metadata(&t, &k, 1, NOW + DAY, &k);
    let reg = serve(vec![
        (METADATA_PACKAGE, "1.0.1", metadata_package(&files)),
        ("@unbrowse/linux-x64", "13.2.0", stable_pkg),
        ("@unbrowse/linux-x64", "13.3.0", canary_pkg),
    ]);
    let targets: Targets = serde_json::from_value(t).unwrap();
    let drawn = (0..1000).map(|i| format!("0x{i:040x}")).find(|s| choose(&targets, &Place { chosen: None, seed: Some(s.clone()), now: NOW }).0 == Channel::Canary).unwrap();
    let left = (0..1000).map(|i| format!("0x{i:040x}")).find(|s| choose(&targets, &Place { chosen: None, seed: Some(s.clone()), now: NOW }).0 == Channel::Stable).unwrap();
    for (name, place, runs) in [
        ("picked-canary", Place { chosen: Some(Channel::Canary), seed: None, now: NOW }, "canary node"),
        ("drawn", Place { chosen: None, seed: Some(drawn), now: NOW }, "canary node"),
        ("picked-stable", Place { chosen: Some(Channel::Stable), seed: None, now: NOW }, "stable node"),
        ("left", Place { chosen: None, seed: Some(left), now: NOW }, "stable node"),
    ] {
        let versions = home.join(name);
        let c = check(&reg, &builtin, "13.1.0", "linux-x64", &versions, &place).unwrap();
        let (_, dir) = c.unpacked.expect("an update");
        assert_eq!(std::fs::read(dir.join("bin/unbrowse-node")).unwrap(), runs.as_bytes(), "{name}");
    }
    let _ = std::fs::remove_dir_all(&home);
}

/// A halt in the targets stops every rollout: no node, on canary or stable, fetches a release while it stands, and
/// lifting it lets them go on.
#[test]
fn a_halt_stops_the_rollout() {
    let home = scratch("halt");
    let versions = home.join("versions");
    let (k, public) = key();
    let builtin = builtin_root_of(&public);
    let (pkg, entry) = release(b"canary node");
    let releases = json!({ "13.2.0": release(b"stable").1, "13.3.0": entry });
    let halted = metadata(&targets_json(2, "13.2.0", Some("13.3.0"), 100, Some("13.3.0 loses calls"), releases.clone()), &k, 2, NOW + DAY, &k);
    let reg = serve(vec![(METADATA_PACKAGE, "1.0.2", metadata_package(&halted)), ("@unbrowse/linux-x64", "13.3.0", pkg.clone())]);
    for chosen in [Some(Channel::Canary), Some(Channel::Stable), None] {
        let c = check(&reg, &builtin, "13.1.0", "linux-x64", &versions, &Place { chosen, seed: Some("0x1".into()), now: NOW }).unwrap();
        assert!(c.unpacked.is_none(), "{chosen:?} fetched a release during a halt");
        assert_eq!(c.targets.halt.as_deref(), Some("13.3.0 loses calls"));
    }
    assert!(!versions.join("current").exists());
    let resumed = metadata(&targets_json(3, "13.2.0", Some("13.3.0"), 100, None, releases), &k, 3, NOW + DAY, &k);
    let reg = serve(vec![(METADATA_PACKAGE, "1.0.3", metadata_package(&resumed)), ("@unbrowse/linux-x64", "13.3.0", pkg)]);
    let c = check(&reg, &builtin, "13.1.0", "linux-x64", &versions, &Place { chosen: Some(Channel::Canary), seed: None, now: NOW }).unwrap();
    assert_eq!(c.unpacked.map(|(v, _)| v).as_deref(), Some("13.3.0"));
    let _ = std::fs::remove_dir_all(&home);
}

/// The network's minimum from the newest metadata checked holds from the start, and moving from the manifest an
/// older release kept never lowers it.
#[test]
fn the_kept_minimum_never_drops() {
    let home = scratch("minimum");
    let (k, public) = key();
    let builtin = builtin_root_of(&public);
    std::fs::create_dir_all(&home).unwrap();
    let m = serde_json::to_vec(&Manifest { version: "13.4.0".into(), min_version: "13.1.0".into(), platforms: BTreeMap::new(), browsers: BTreeMap::new() }).unwrap();
    store::write_json(&home.join(KEPT), &unbrowse_files::KEPT_MANIFEST, &KeptManifest { manifest: hex::encode(&m), sig: hex::encode(k.sign(&m).to_bytes()) }).unwrap();
    assert_eq!(min_version_in(&builtin, &public, &home).as_deref(), Some("13.1.0"));
    // Targets saying 13.0.0 don't lower what the older release knew.
    check_metadata(&builtin, &reader(&metadata(&targets_json(1, "13.4.0", None, 0, None, json!({})), &k, 1, NOW + DAY, &k)), &home, NOW).unwrap();
    assert_eq!(min_version_in(&builtin, &public, &home).as_deref(), Some("13.1.0"));
    // Targets raising it do.
    let mut up = targets_json(2, "13.5.0", None, 0, None, json!({}));
    up["min_version"] = json!("13.4.0");
    check_metadata(&builtin, &reader(&metadata(&up, &k, 2, NOW + DAY, &k)), &home, NOW).unwrap();
    assert_eq!(min_version_in(&builtin, &public, &home).as_deref(), Some("13.4.0"));
    // A half-written file beside the kept one changes nothing.
    std::fs::write(home.join(format!("{TRUST}.1.0.tmp")), b"{\"root\":\"7b").unwrap();
    assert_eq!(min_version_in(&builtin, &public, &home).as_deref(), Some("13.4.0"));
    let _ = std::fs::remove_dir_all(&home);
}

/// The browser add-on of the release a node is comes checked: the package the update metadata names for that
/// release, else (a release the metadata no longer names) the one the release's own signed manifest names. Bytes
/// the release didn't sign, a manifest signed by another key, or a release with no browser are refused.
#[test]
fn the_browser_is_the_one_the_release_signed() {
    let home = scratch("browser-pkg");
    let versions = home.join("versions");
    let (k, public) = key();
    let builtin = builtin_root_of(&public);
    let browser = tgz(&[("package/bin/agent-browser", b"the release's browser", 0o755)]);
    let tampered = tgz(&[("package/bin/agent-browser", b"someone else's browser", 0o755)]);
    let entry = json!({ "platforms": {}, "browsers": { "linux-x64": { "name": "@unbrowse/browser-linux-x64", "integrity": integrity(&browser) } } });
    let files = metadata(&targets_json(1, "13.2.0", None, 0, None, json!({ "13.2.0": entry })), &k, 1, NOW + DAY, &k);

    // Named by the metadata.
    let reg = serve(vec![(METADATA_PACKAGE, "1.0.1", metadata_package(&files)), ("@unbrowse/browser-linux-x64", "13.2.0", browser.clone())]);
    assert_eq!(browser_tarball(&reg, &builtin, &public, "13.2.0", "linux-x64", &versions, NOW).unwrap(), browser);
    let reg = serve(vec![(METADATA_PACKAGE, "1.0.1", metadata_package(&files)), ("@unbrowse/browser-linux-x64", "13.2.0", tampered.clone())]);
    assert!(browser_tarball(&reg, &builtin, &public, "13.2.0", "linux-x64", &versions, NOW).unwrap_err().contains("isn't the package the release made"));

    // A release the metadata doesn't name: its own manifest, signed by the release key.
    let manifest = |key: &SigningKey, browsers: Value| {
        let m = serde_json::to_vec(&json!({ "version": "13.1.0", "min_version": "13.0.0", "platforms": {}, "browsers": browsers })).unwrap();
        let sig = hex::encode(key.sign(&m).to_bytes());
        tgz(&[("package/manifest.json", m.as_slice(), 0o644), ("package/manifest.sig", sig.as_bytes(), 0o644)])
    };
    let named = json!({ "linux-x64": { "name": "@unbrowse/browser-linux-x64", "integrity": integrity(&browser) } });
    let reg = serve(vec![(METADATA_PACKAGE, "1.0.1", metadata_package(&files)), ("unbrowse", "13.1.0", manifest(&k, named.clone())), ("@unbrowse/browser-linux-x64", "13.1.0", browser.clone())]);
    assert_eq!(browser_tarball(&reg, &builtin, &public, "13.1.0", "linux-x64", &versions, NOW).unwrap(), browser);
    let (other, _) = test_key(9);
    let reg = serve(vec![(METADATA_PACKAGE, "1.0.1", metadata_package(&files)), ("unbrowse", "13.1.0", manifest(&other, named)), ("@unbrowse/browser-linux-x64", "13.1.0", browser.clone())]);
    assert!(browser_tarball(&reg, &builtin, &public, "13.1.0", "linux-x64", &versions, NOW).is_err(), "a manifest another key signed");
    let reg = serve(vec![(METADATA_PACKAGE, "1.0.1", metadata_package(&files)), ("unbrowse", "13.1.0", manifest(&k, json!({})))]);
    assert!(browser_tarball(&reg, &builtin, &public, "13.1.0", "linux-x64", &versions, NOW).unwrap_err().contains("no browser for linux-x64"));
    let _ = std::fs::remove_dir_all(&home);
}

/// An install with the browser keeps it across an update into a release that carries none beside its node: the
/// new release's browser package when the targets name one, else a copy of the program it had. One without the
/// browser gets none.
#[test]
fn an_install_with_the_browser_keeps_it_across_an_update() {
    let home = store::scratch_home("carry-browser");
    let dir = home.join("versions/13.2.0");
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::write(dir.join("bin/unbrowse-node"), b"the new node").unwrap();
    let browser = tgz(&[(format!("package/bin/{}", crate::browsers::program_file()).as_str(), b"13.2.0's browser", 0o755)]);
    let entry = json!({ "platforms": {}, "browsers": { "linux-x64": { "name": "@unbrowse/browser-linux-x64", "integrity": integrity(&browser) } } });
    let targets: Targets = serde_json::from_value(targets_json(1, "13.2.0", None, 0, None, json!({ "13.2.0": entry }))).unwrap();
    let alone: Targets = serde_json::from_value(targets_json(1, "13.2.0", None, 0, None, json!({ "13.2.0": { "platforms": {} } }))).unwrap();
    let reg = serve(vec![("@unbrowse/browser-linux-x64", "13.2.0", browser)]);
    let beside = std::env::current_exe().unwrap().with_file_name(crate::browsers::program_file());
    if std::env::var_os("UNBROWSE_BROWSER").is_some() || beside.exists() {
        return;
    }

    // No browser here (none installed, and the engine's own build counts only when it's there): none is fetched.
    if crate::browse::binary().is_err() {
        carry_browser(&reg, &targets, "13.2.0", "linux-x64", &dir);
        assert!(!crate::browsers::addon_program().exists(), "an install without the browser gets none");
    }
    let src = home.join(crate::browsers::program_file());
    std::fs::write(&src, b"13.1.0's browser").unwrap();
    crate::browsers::put_program(&src, "13.1.0").unwrap();
    // The targets name none for the new release: the program it had is kept.
    carry_browser(&reg, &alone, "13.2.0", "linux-x64", &dir);
    assert_eq!(std::fs::read(crate::browsers::addon_program()).unwrap(), b"13.1.0's browser");
    // They name one: it comes checked.
    crate::browsers::put_program(&src, "13.1.0").unwrap();
    carry_browser(&reg, &targets, "13.2.0", "linux-x64", &dir);
    assert_eq!(std::fs::read(crate::browsers::addon_program()).unwrap(), b"13.2.0's browser");
    assert_eq!(crate::browsers::addon_version().as_deref(), Some("13.2.0"));
    let _ = std::fs::remove_dir_all(&home);
}

/// A registry on 127.0.0.1 serving `packages` (name, version, tarball): each version's metadata names its tarball
/// as npm does, and `latest` is the last version listed for a name.
fn serve(packages: Vec<(&'static str, &'static str, Vec<u8>)>) -> String {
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
            let mut body = Vec::new();
            if let Some(i) = path.strip_prefix("/t/") {
                body = packages[i.parse::<usize>().unwrap()].2.clone();
            } else {
                for (i, (name, version, tgz)) in packages.iter().enumerate() {
                    if path == format!("/{}/latest", escaped(name)) {
                        body = format!(r#"{{"version":"{version}"}}"#).into_bytes();
                    } else if path == format!("/{}/{version}", escaped(name)) {
                        body = format!(r#"{{"dist":{{"tarball":"{b}/t/{i}","integrity":"{}"}}}}"#, integrity(tgz)).into_bytes();
                    }
                }
            }
            let status = if body.is_empty() { "404 Not Found" } else { "200 OK" };
            let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = s.write_all(&body);
        }
    });
    base
}
