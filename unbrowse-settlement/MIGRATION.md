# Economy migration to §41 + §47 (USDC rail, per-wallet bond, holder serving)

> A record of how the lean contracts reached today's economics, kept as written at each step. All three increments
> are done. What the contracts do now is in [README.md](README.md); where the money goes is in
> [docs/MONEY.md](../docs/MONEY.md). Since this was written: the per-route pledges below are gone (increment 2), the
> buy-and-burn swap runs inside `LeanSettlement` through the pool, the devnet's test USDC counts in 18 decimals (6 on
> Arc and with `UNBROWSE_DEVNET_USDC_DECIMALS=6`), and the `UnbrowseAccount` delegate was added (a fee credit was added too, and removed again on 31 October 2026).

Target: `unbrowse-papers` **staging**, authoritative where it and prose differ being `formal/UnbEconomy.lean` (machine-checked). Built as separate, forge-tested, node-wired increments — not one commit. Bounties (§42) are out of scope by the owner's instruction.

## The authority, and one resolved conflict

- **Split:** `formal/UnbEconomy.lean` §1 and spec **§47.2** — **55 / 30 / 5 / 5 / 5** (contributor / website escrow / platform / **holders that served** / buy-and-burn). §41.1's prose still says 60/30/5/5 and holders only on failed lines; §47.2 is newer and is what the proofs encode, so it wins. **Shipped** (this branch's first commit).
- **Currency (§41.1):** prices in dollars, **paid in USDC**; deposits, agent caps, vouchers, receipt lines and claims in USDC; the Settlement holds USDC. **UNB is only** the entry bond, forfeits (burned), the buy-and-burn, and ownership. Holding UNB pays nothing; `payout_ignores_stake`.
- **Bond (§33.2, §38.3, proofs §4):** one per wallet (one ERC-8004 identity), in UNB, network-priced by `bondNext`; capacity `k0 + clean·γ`, stake-independent; vesting 14 epochs; unbonding 30 epochs; forfeit = bond + unvested, burned; **zero-stake start** — while under price, half of each claim is withheld into the bond.

## Increment 1 — the USDC rail (§41.1) ← done

The split stays 55/30/5/5/5; only the **currency** of the fee side moves to USDC. The bond side stays UNB.

**Contract (`LeanSettlement`):**
- Two tokens: `usdc` (fees) and `unb` (bond). Deposits, `requestWithdraw`/`withdraw`, `spendable`, the claim split (site escrow, platform, serving holders, contributor) and `claimEscrow` all in **USDC**. `pledge`/`unpledge`/`release` stay **UNB**.
- Burn share (5% USDC): bought and burned in-contract now. Settlement names a UNB/USDC pool behind `IUnbPool`, fixed at construction; each claim call adds its burn share to a burn buffer, and `burnBatch`, once an epoch and callable by anyone, buys UNB with at most 0.5% of the pool's USDC reserve from it and burns it (R4.6); withheld USDC buys the bond's UNB at the claim (R6.8, R6.9). With no pool, no liquidity, too much price impact or a misbehaving pool, the claim is paid in full (with an event) and the burn buffer waits (the batch reverts with the reason). `src/lean/Pool.sol` (`UnbPool`) is the stand-in pool. The contract keeps `split_conserves`.
- Constructor gains `usdc_`.

**Node (`chain.rs`, economy):** deploy a devnet `USDC` mock (6 decimals, faucet); `deposit`/`claim`/escrow read and move USDC; `faucet` funds USDC for fees and UNB for the bond; `wallet` shows the USDC deposit and earnings and the UNB bond apart. Regenerate `LeanSettlement.json` + add `USDC.json`.

**UI (`window`):** the wallet/overview show USDC for pay (deposit, earned, spendable) and UNB for the bond; the bond alone is a dollar estimate at the pool TWAP (§41.1 "on screen").

**Tests:** `forge test` two-token; node builds; the devnet redeploys (code-hash changes).

## Increment 2 — the per-wallet entry bond (§6, §33.2, proofs §4, UnbLaunch, UnbShare) ← done

Replaced the per-route `pledge`/`listEntry`/`holdRoute` pledges with **one bond per wallet**, built in slices:
- **Bond math library** — `bondNext`, `closePrice`/`joinPrice` (fall clamp), `basePrice`, `target`/`refFees`/`fillWeight`,
  `capacity`, `withheld`, `forfeit`; forge-fuzzed against the UnbLaunch/UnbShare theorems and Lean's `#eval` vectors.
- **B1** — one bond gating all listings; network price advanced lazily at each epoch close with the 30-epoch J̄ window;
  join-on-first-list fixing the base price; zero-stake start (half of each claim withheld into the bond to target =
  one bond); 30-epoch unbonding; node + UI (`postBond`/`requestUnbond`/`unbond`, the wallet's "Entry bond" panel).
- **B2** — the φ̄ fee-share target (R6.22): per-wallet windowed φ_a, O(1) running Σφ/Σ fillWeight aggregates,
  snapshotted at each epoch close. Trustless stand-in for the global recompute (an unbounded loop or keeper otherwise).
- **B3** — base-price min-since-join (R6.10): a stored close-price series and a lazy per-wallet fold, so a wave's price
  lands on the wave and a later fall lowers an existing wallet's target.

**Pending infrastructure, documented in the contract (not oversight):**
- **Moved identity (R6.21)** — needs the ERC-8004 identity registry's `ownerOf`; until it exists there is no owner to
  check. Lands with that registry.
- **Fraud forfeit (R6.15–16)** — the arithmetic is in `Bond.forfeit` and proved, but *what counts as provable fraud*
  is OPEN (owner) in the spec and no on-chain oracle decides it. Forcing it would require a privileged seize, which the
  immutable contract forbids by design. Lands with the fraud-proof mechanism, never as an admin power.

## Increment 3 — the holder-serving role (§7, §27.8, §47.2 holder share) ← done

The contract already pays serving holders 5% (the receipt `holders` field). Built the node side:
- Opt-in wired to the dormant `hold_routes` setting, with a real "Serve routes for others" switch in Settings.
- A `hold_tick` on the per-minute loop: when on, the node finds other contributors' routes for the sites it engages
  (its own routes, the hosts it has walked, and what it already holds), registers as a holder on-chain
  (`holdRoute`), and stores each (`held.json`) so `ServedListings` serves them — a seeker that routes through the node
  then names it a holder and it earns the serving share. Over the `storage_gb` bound it drops the oldest and releases
  it on-chain; turned off, it releases everything.
- Tests: `max_held` bounds by the setting; the two-node integration test (forked-Arc, `#[ignore]`) holds, serves and
  then releases a peer's route; the contract's holder-payment tests already prove a held route is paid.

**Pilot limitation (documented):** discovery is by the sites the node engages, not by its exact DHT position — holding
by position (a node near a site's key serving it) is a follow-up (§26, §53). Byte accounting is a per-route estimate,
not a true `storage_gb` count (§7 leaves the accounting to the owner, R7.3).

## Out of scope
Bounties (§42). The §41.4 open items (D-fee3, D-own, bond re-pricing after a crash).
