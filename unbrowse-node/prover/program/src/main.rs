//! The leak proof's guest (R6.15(b)). Private input: a body's bytes and a pattern number `k`. It hashes the body with
//! SHA-256, the hash a content identifier names (R2.5), runs pattern `k` of the pinned detector on exactly those bytes,
//! and halts unless it matches. Its public values are what the fraud court reads, ABI-encoded as
//! `(bytes32 digest, uint32 k, uint32 v)`: the body's hash, the pattern, and the detector version. Nothing of the body,
//! and nothing of the credential, is in them.
#![no_main]
sp1_zkvm::entrypoint!(main);

use sha2::{Digest, Sha256};

pub fn main() {
    let body: Vec<u8> = sp1_zkvm::io::read_vec();
    let k: u32 = sp1_zkvm::io::read::<u32>();
    let digest: [u8; 32] = Sha256::digest(&body).into();
    assert!(unbrowse_detector::find_one(&body, k).is_some(), "the body does not match pattern {k}");
    sp1_zkvm::io::commit_slice(&public_values(digest, k, unbrowse_detector::VERSION_NUMBER));
}

/// `abi.encode(bytes32, uint32, uint32)`: three 32-byte words, the numbers right-aligned.
fn public_values(digest: [u8; 32], k: u32, v: u32) -> [u8; 96] {
    let mut out = [0u8; 96];
    out[..32].copy_from_slice(&digest);
    out[60..64].copy_from_slice(&k.to_be_bytes());
    out[92..96].copy_from_slice(&v.to_be_bytes());
    out
}
