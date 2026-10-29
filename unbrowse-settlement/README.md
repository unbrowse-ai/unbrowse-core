# Unbrowse Settlement (Phase 1)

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
- An agent key binds to a wallet for good, and only with its own consent: the first `authorizeAgent` carries the key's EIP-712 signature naming that wallet (`agentBindingDigest`).
- While an agent is active, its cap only rises and its expiry can't be cut inside the current epoch. `revokeAgent` takes effect from the next epoch. An expired agent can be re-authorised only after its last epoch has settled.
- Posted totals must sum exactly to what was redeemed. The network gets at most 10% and websites at most 30%; the rest goes to contributors and skill authors. Claims can't exceed an epoch's totals.
- Claims open only after the council co-signs (`approveEpoch`) and the challenge window has passed. The council can void an epoch before claims open. The poster then reposts the roots, and the redemptions stand. Domain leaves are cumulative, so `claimEscrow` pays through epoch `n` only once every earlier epoch is settled (opened, or never able to accrue), and only out of what settled epochs accrued: a later leaf can't pay out an epoch the council may still void.
- Disputes post a bond within the window. If the caller was right, the refund comes from the contributor's unvested earnings and the bond is returned. If not, the contributor gets the bond.
- A skill that uses a state-changing route needs a bond. Any number of wallets may challenge it, one challenge each, so no challenger holds the only slot. The arbiter rules on each challenge. The first one it upholds takes the author's bond.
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
- Escrow solvency is checked globally (`escrowPaidTotal <= escrowSettledAccrued`), not per root. An epoch that redeemed vouchers but whose roots are never posted holds every later escrow claim until it is.
- Phase 2: verifier stake, random panels, and the 20% finder share on clawbacks.
- Testing against Arc's Foundry fork and Arc's EVM differences. The build targets `cancun`.

## Licence

[Apache-2.0](../LICENSE). `lib/` vendors forge-std (MIT or Apache-2.0) and OpenZeppelin Contracts (MIT), each with its own licence file.
