use std::collections::BTreeSet;
use std::env;
use std::fs;

const RELEASE_KEY: &str = "45e1a25e4ea96bb07b65176cb2d4a2eb754ce8b8eeb4b1b2164ceaf5fce4b0c6";

fn main() {
    println!("cargo:rerun-if-env-changed=UNBROWSE_RELEASE");
    println!("cargo:rerun-if-changed=src/update.rs");
    if env::var("UNBROWSE_RELEASE").as_deref() != Ok("1") {
        return;
    }

    let source = fs::read_to_string("src/update.rs").expect("read updater source");
    let marker = "const OFFLINE_ROOT_KEYS: &[&str] = &[";
    let body = source.split_once(marker).and_then(|(_, rest)| rest.split_once("];" ).map(|(body, _)| body));
    let Some(body) = body else {
        panic!("release builds require the OFFLINE_ROOT_KEYS constant");
    };
    let keys: Vec<_> = body.split('"').skip(1).step_by(2).collect();
    assert!(keys.len() >= 2, "release builds require generated offline root public keys");
    let unique: BTreeSet<_> = keys.iter().collect();
    assert!(keys.iter().all(|key| key.len() == 64 && key.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) && *key != RELEASE_KEY) && unique.len() == keys.len(),
        "offline root keys must be real, distinct public keys, not placeholders or the release key");
}
