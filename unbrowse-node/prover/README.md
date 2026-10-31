# The leak prover

An optional add-on to the node (protocol R6.15 (b), R6.36; spec §73.7 item 4). It proves, in zero knowledge, that the
body whose SHA-256 is an entry's content identifier matches pattern `k` of the pinned detector (`unbrowse-detector/1`),
without revealing the body or the credential. The fraud court verifies the proof on chain with SP1's Groth16 verifier
(`fraud.proof_system`).

| Path | What it is |
|---|---|
| `program/` | The zkVM guest (`unbrowse-leak-program`). Private input: the body and `k`. It hashes the body, runs pattern `k` of the detector on exactly those bytes, halts unless it matches, and commits `abi.encode(bytes32 digest, uint32 k, uint32 v)` |
| `host/` | `unbrowse-leak-prover`: `vkey`, `prove --body <file> --pattern <k> [--mock] --out <file>`, and `synth` (a made-up leaking body, for drives) |
| `program.vkey` | The program's verifying key, which the node deploys the court with (`chain::LEAK_PROGRAM`) |

## Why SP1

Chosen on 1 November 2026 between SP1 (v6.10.0) and RISC Zero (3.0.6), on this Mac (Apple M5, 16 GB):

- **What installs and runs here.** Both toolchains install (`sp1up`, `rzup`), and both prove the STARK locally. Only SP1
  can wrap it in a proof a contract can check on this machine: SP1's gnark wrapper builds natively with Go, while
  RISC Zero 3.0's Groth16 step (`risc0-groth16`, `shrink_wrap`) runs only in Docker or on CUDA. Without Groth16, a
  RISC Zero proof can't be verified on chain from a node's own machine, and handing the body to a proving service
  would hand over the credential.
- **On-chain verify gas.** See the measurements below; both systems' Groth16 verifiers are a pairing check of a few
  hundred thousand gas.
- **The Solidity verifier.** SP1's `SP1VerifierGroth16` is generated from the same circuit artifacts the prover uses,
  and its interface (`ISP1Verifier.verifyProof(vkey, publicValues, proof)`) takes the program key and public values
  directly, which is all the court needs.

## Building (release builders only)

The node never needs any of this: a default `cargo build` of `unbrowse-node` doesn't build or link the prover. The
release builds it as an add-on, which a node fetches only when its owner chooses to prove a leak it found. Building it
needs SP1's toolchain v6.10.0 (`sp1up`), Go ≥ 1.24 (SP1's native gnark), and `protoc`.

```bash
cargo build --release                                   # target/release/unbrowse-leak-prover
target/release/unbrowse-leak-prover vkey                # must print program.vkey
cargo test --release                                    # the key, and the program on every pattern
```

A real proof fetches SP1's Groth16 circuit artifacts into `~/.sp1/circuits/groth16/` the first time, and reuses them.

## Measurements (1 November 2026, Apple M5, 10 cores, 16 GB)

MEASUREMENTS
