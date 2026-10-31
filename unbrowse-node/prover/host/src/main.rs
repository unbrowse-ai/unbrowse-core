//! `unbrowse-leak-prover`: proves in zero knowledge that a body leaks a credential (protocol R6.15(b), R6.36).
//!
//! ```text
//! unbrowse-leak-prover vkey
//! unbrowse-leak-prover prove --body <file> --pattern <k> [--mock] --out <file>
//! unbrowse-leak-prover synth --pattern <k> --seed <n> --out <file>
//! ```
//!
//! `synth` writes a made-up recipe-shaped body holding a made-up credential of pattern `k` (`unbrowse_detector::synth`),
//! for tests and devnet drives.
//!
//! `prove` runs the leak program on the body (its private input) and pattern `k`, and writes the proof as JSON: the
//! program's verifying key, the public values `(digest, k, v)`, the proof bytes the fraud court hands its verifier,
//! the cycles the program ran and how long proving took. The body's content identifier is `sha256:` and the digest.
//! Nothing of the body is written.
//!
//! - Without `--mock`: a Groth16 proof, wrapped on this machine (SP1's native gnark), that SP1's Groth16 verifier
//!   contract checks.
//! - With `--mock`: the program is executed, so the statement is still checked, but no proof is made; the proof bytes
//!   are empty, which only SP1's mock verifier accepts. For tests and devnet drives that don't wait for a real proof.

use std::time::Instant;

use serde::Serialize;
use sha2::{Digest, Sha256};
use sp1_sdk::blocking::{ProveRequest, Prover, ProverClient};
use sp1_sdk::{include_elf, Elf, HashableKey, ProvingKey, SP1Stdin};

const LEAK_ELF: Elf = include_elf!("unbrowse-leak-program");

#[derive(Serialize)]
struct Proved {
    system: &'static str,
    vkey: String,
    public_values: String,
    proof: String,
    digest: String,
    content_id: String,
    pattern: u32,
    version: u32,
    detector: &'static str,
    cycles: u64,
    prove_ms: u128,
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn fail(why: impl std::fmt::Display) -> ! {
    eprintln!("unbrowse-leak-prover: {why}");
    std::process::exit(1)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("vkey") => {
            let client = ProverClient::builder().cpu().build();
            let pk = client.setup(LEAK_ELF).unwrap_or_else(|e| fail(e));
            println!("{}", pk.verifying_key().bytes32());
        }
        Some("prove") => prove(&args),
        Some("synth") => {
            let k: u32 = arg(&args, "--pattern").and_then(|k| k.parse().ok()).unwrap_or_else(|| fail("--pattern is needed"));
            let seed: u64 = arg(&args, "--seed").and_then(|k| k.parse().ok()).unwrap_or(1);
            let out = arg(&args, "--out").unwrap_or_else(|| fail("--out is needed"));
            std::fs::write(out, unbrowse_detector::synth::body(k, seed)).unwrap_or_else(|e| fail(e));
        }
        _ => fail("usage: unbrowse-leak-prover vkey | prove --body <file> --pattern <k> [--mock] --out <file>"),
    }
}

fn prove(args: &[String]) {
    let body = std::fs::read(arg(args, "--body").unwrap_or_else(|| fail("--body is needed"))).unwrap_or_else(|e| fail(e));
    let k: u32 = arg(args, "--pattern").and_then(|k| k.parse().ok()).unwrap_or_else(|| fail("--pattern is needed"));
    let out = arg(args, "--out").unwrap_or_else(|| fail("--out is needed"));
    let mock = args.iter().any(|a| a == "--mock");
    // Checked here first: a body the pattern doesn't match makes no proof, and saying so costs nothing.
    if !unbrowse_detector::matches(&body, k) {
        fail(format!("the body doesn't match pattern {k} of {}", unbrowse_detector::VERSION));
    }
    let digest = Sha256::digest(&body);
    let mut stdin = SP1Stdin::new();
    stdin.write_vec(body);
    stdin.write(&k);

    let client = ProverClient::builder().cpu().build();
    let (output, report) = client.execute(LEAK_ELF, stdin.clone()).run().unwrap_or_else(|e| fail(e));
    // A program that halted (the body didn't match) exits non-zero: its public values say nothing, and SP1's verifier
    // refuses any proof of it (`InvalidExitCode`).
    if report.exit_code != 0 {
        fail(format!("the leak program halted (exit code {}): the body doesn't match pattern {k}", report.exit_code));
    }
    let cycles = report.total_instruction_count();
    let pk = client.setup(LEAK_ELF).unwrap_or_else(|e| fail(e));
    let vkey = pk.verifying_key().bytes32().to_string();
    let started = Instant::now();
    let (system, public_values, proof) = if mock {
        ("mock", output.as_slice().to_vec(), Vec::new())
    } else {
        let p = client.prove(&pk, stdin).groth16().run().unwrap_or_else(|e| fail(e));
        client.verify(&p, pk.verifying_key(), None).unwrap_or_else(|e| fail(e));
        ("groth16", p.public_values.as_slice().to_vec(), p.bytes())
    };
    let prove_ms = started.elapsed().as_millis();
    if public_values.len() != 96 || public_values[..32] != digest[..] {
        fail("the program's public values don't name the body's hash");
    }
    let proved = Proved {
        system,
        vkey,
        public_values: format!("0x{}", hex::encode(&public_values)),
        proof: format!("0x{}", hex::encode(&proof)),
        digest: format!("0x{}", hex::encode(digest)),
        content_id: format!("sha256:{}", hex::encode(digest)),
        pattern: k,
        version: unbrowse_detector::VERSION_NUMBER,
        detector: unbrowse_detector::VERSION,
        cycles,
        prove_ms,
    };
    std::fs::write(&out, serde_json::to_vec_pretty(&proved).expect("json")).unwrap_or_else(|e| fail(e));
    eprintln!("unbrowse-leak-prover: {system} proof of pattern {k} in {prove_ms} ms, {cycles} cycles");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The node deploys its court with `program.vkey`: it must be this program's key, or no proof this prover makes
    /// would ever verify.
    #[test]
    fn the_pinned_key_is_this_programs() {
        let client = ProverClient::builder().cpu().build();
        let pk = client.setup(LEAK_ELF).unwrap();
        let pinned = include_str!("../../program.vkey").trim();
        assert_eq!(pk.verifying_key().bytes32(), pinned, "write the new key to prover/program.vkey");
    }

    /// The program commits the body's hash, the pattern and the version, and halts on a body the pattern doesn't
    /// match: executed for every pattern on a made-up credential of its own, and once on a clean body.
    #[test]
    fn the_program_commits_the_hash_pattern_and_version_and_refuses_a_clean_body() {
        let client = ProverClient::builder().cpu().build();
        for k in 1..=14u32 {
            let body = unbrowse_detector::synth::body(k, 1).into_bytes();
            let mut stdin = SP1Stdin::new();
            stdin.write_vec(body.clone());
            stdin.write(&k);
            let (out, report) = client.execute(LEAK_ELF, stdin).run().unwrap_or_else(|e| panic!("pattern {k}: {e}"));
            assert_eq!(report.exit_code, 0, "pattern {k}");
            let v = out.as_slice();
            assert_eq!(&v[..32], &Sha256::digest(&body)[..], "pattern {k}");
            assert_eq!(u32::from_be_bytes(v[60..64].try_into().unwrap()), k);
            assert_eq!(u32::from_be_bytes(v[92..96].try_into().unwrap()), unbrowse_detector::VERSION_NUMBER);
        }
        let clean = br#"{"format":"unbrowse.recipe/1","site":"shop.example","steps":[]}"#.to_vec();
        let mut stdin = SP1Stdin::new();
        stdin.write_vec(clean);
        stdin.write(&5u32);
        // It halts: SP1 reports the halt as a non-zero exit code, and its verifier refuses any proof of such a run.
        let halted = client.execute(LEAK_ELF, stdin).run().map(|(_, report)| report.exit_code != 0).unwrap_or(true);
        assert!(halted, "a clean body proves nothing");
    }
}
