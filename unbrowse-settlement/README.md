# Unbrowse Settlement

Three contracts live here. `src/protocol/UnbSettlement.sol` follows the current protocol spec (Draft 2, `protocol/spec/` in the papers repo) and replaces the other two: `src/lean/LeanSettlement.sol` (spec §27, UNB deposits and per-entry pledges), which the node still runs on its devnet, and `src/Settlement.sol` (Phase 1, epoch posting), described below.

## UnbSettlement

| Spec | What the contract does |
| --- | --- |
| R1.14, R1.16 | Every account is an ERC-8004 `agentId`. Payouts go to `getAgentWallet(agentId)`, so a transferred identity is paid nothing until its new owner sets a wallet. |
| R1.26 to R1.28 | Deposits are USDC. A withdrawal waits 2 epochs, and lines claimed meanwhile are paid first. Epochs are counted in blocks. |
| R1.20 to R1.22 | Agent keys have a cap per epoch and an expiry block. A revoked key's vouchers still pay for the epoch it was revoked in, and none after. |
| R2.17, R2.18 | Anyone posts listing roots. The first claim for a body credits the listing it carries. `correctCredit` moves the credit to a listing in an earlier root. |
| R3.13, R3.14, R3.22, R3.23 | EIP-712 vouchers (`lines`, `passedLines`, `receiptRoot`). Each line is claimed once, within the voucher's `cumulative` and the key's cap, from the payer's deposit. |
| R4.1, R4.9 | A detail line pays 55% to the contributor, 30% to the site's escrow, 5% to its server and 5% to the platform; the burn takes the rest. A skill line pays 90% to its author and 5% to the platform; the burn takes the rest. |
| R4.20 to R4.24 | The payer's record and the refund right: at least 20 lines on 3 sites, 2 epochs old, at most 25% failed. With the right, a failed detail line costs only the serving share, which is burned. Without it, a failed line pays as a passed one. |
| R3.27, R6.14 | Shares vest 14 epochs, then anyone may release them to the agent wallet. |
| R6.1 to R6.7 | One UNB bond per wallet. Its price opens at 250,000 UNB and moves with joins against their 30-epoch mean (at least 20). It falls at most an eighth an epoch and never below 50,000. A bond comes back 30 epochs after leaving. |

Not built, each waiting on something outside the contract: the burn swap (burn shares accrue in `burnable` until the UNB pool exists), withholding claims into the bond (it swaps through the same pool), escrow release and execute prices (DNSSEC domain proofs), fraud proofs and forfeiture (the credential proof is OPEN), relayed writes (the margin is OPEN), and trial credit.

`src/devnet/` holds the devnet stand-ins for USDC (6 decimals) and ERC-8004's Identity Registry. On Arc the contract takes USDC at `0x3600…0000` and Circle's IdentityRegistry.

## Settlement (Phase 1)

The settlement contract for the UNB economy: build step 1 of the Phase 1 spec. Payers deposit UNB as credits. Their agents sign running vouchers off-chain. Once an epoch, the poster redeems the latest voucher per agent and posts Merkle roots that pay the split.

| Share | Who | How it's paid |
| --- | --- | --- |
| 55% | Contributor whose entry served the call | `claim`: 25% at once, 75% linearly over 90 days from epoch end; unvested part can be clawed back |
| 30% | Website, per domain | Escrow; `claimEscrow` once an owner binding is in the domain root |
| 5% | Skill author, if a skill was chosen (else the contributor keeps it) | Same leaf type and vesting as contributors |
| 10% | Network | `claimNetwork` per line item (replays, disputes, storage, audits, operator) |

Nothing is minted or burned. UNB is an existing fixed-supply token from the launchpad.

## What the contract enforces

- Credits move only against a voucher the payer's agent signed (EIP-712). The amount is capped by the agent's lifetime cap and by the wallet's credits.
- Vouchers for epoch `e` redeem only during `e + 1`. Withdrawals wait two epochs, so a payer can't leave ahead of vouchers it has signed. `spendable()` gives route servers the credits net of pending withdrawals.
- While an agent is active, its cap only rises and its expiry can't be cut inside the current epoch. `revokeAgent` takes effect from the next epoch. An expired agent can be re-authorised only after its last epoch has settled.
- Posted totals must sum exactly to what was redeemed. The network gets at most 10% and websites at most 30%; the rest goes to contributors and skill authors. Claims can't exceed an epoch's totals.
- Claims open only after the council co-signs (`approveEpoch`) and the challenge window has passed. The council can void an epoch before claims open. The poster then reposts the roots, and the redemptions stand.
- Disputes post a bond within the window. If the caller was right, the refund comes from the contributor's unvested earnings and the bond is returned. If not, the contributor gets the bond.
- A skill that uses a state-changing route needs a bond. A challenge the author loses forfeits that bond to the challenger.
- Poster, council, arbiter, admin, challenge window and bond sizes change only through a 7-day timelock. The split, the 10% cap and the vesting rules are constants.

## Off-chain (the epoch job, build step 5)

The contract trusts the poster for attribution. Anyone can recompute it from the published data (`dataHash`), and the council can void a bad epoch. The job:

1. Collects each agent's latest voucher and its signed tally.
2. Runs `Split.split(amount, hasSkill)` on every passed tally item. Rounding dust goes to the contributor, so the per-item sums always stay inside the on-chain caps.
3. Builds the leaf types exposed by the contract: `contributorLeaf`, `domainLeaf` (cumulative per domain), `networkLeaf`, `clawbackLeaf`. It uses OpenZeppelin's double-hashed leaves and sorted-pair trees, the same as `test/utils/Merkle.sol`.

## Run

```sh
forge test
forge script script/Deploy.s.sol --rpc-url arc_testnet --broadcast   # needs PRIVATE_KEY, ARC_TESTNET_RPC_URL
```

## Not built yet

- USDC deposits converted to UNB through the in-protocol pool, keeping the swap fee. This waits on the launchpad and pool choice.
- Pro-rating when a voucher is cut by cap or credits. The job must scale that agent's tally items to the redeemed amount.
- A liveness fallback for when the poster never posts roots for redeemed vouchers. Right now those funds stay in the contract.
- Escrow solvency is checked globally (`escrowPaidTotal <= escrowAccrued`), not per root.
- Phase 2: verifier stake, random panels, and the 20% finder share on clawbacks.
- Testing against Arc's Foundry fork and Arc's EVM differences. The build targets `cancun`.

## Licence

[Apache-2.0](../LICENSE). `lib/` vendors forge-std (MIT or Apache-2.0) and OpenZeppelin Contracts (MIT), each with its own licence file.
