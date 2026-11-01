# SP1's verifier contracts (vendored)

SP1's Groth16 verifier for circuit version v6.1.0, the one SP1 v6.10.0 proves with, and its interface, copied unchanged
from [succinctlabs/sp1-contracts](https://github.com/succinctlabs/sp1-contracts) (`contracts/src/v6.1.0/` and
`contracts/src/ISP1Verifier.sol`, MIT). The fraud court checks leak proofs with it (`fraud.proof_system`, R6.15 (b)).

They must match the circuit artifacts the prover uses: `Groth16Verifier.sol` is in SP1's
`~/.sp1/circuits/groth16/v6.1.0/` once a first real proof fetched them, and `VK_ROOT`, `VERIFIER_HASH` must equal
what the prover's proofs carry. A new SP1 circuit version is a new verifier and a new court deployment.
