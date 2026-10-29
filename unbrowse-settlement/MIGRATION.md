# Economy migration to §41 + §47 (USDC rail, per-wallet bond, holder serving)

Target: `unbrowse-papers` **staging**, authoritative where it and prose differ being `formal/UnbEconomy.lean` (machine-checked). Built as separate, forge-tested, node-wired increments — not one commit. Bounties (§42) are out of scope by the owner's instruction.

## The authority, and one resolved conflict

- **Split:** `formal/UnbEconomy.lean` §1 and spec **§47.2** — **55 / 30 / 5 / 5 / 5** (contributor / website escrow / platform / **holders that served** / buy-and-burn). §41.1's prose still says 60/30/5/5 and holders only on failed lines; §47.2 is newer and is what the proofs encode, so it wins. **Shipped** (this branch's first commit).
- **Currency (§41.1):** prices in dollars, **paid in USDC**; deposits, agent caps, vouchers, receipt lines and claims in USDC; the Settlement holds USDC. **UNB is only** the entry bond, forfeits (burned), the buy-and-burn, and ownership. Holding UNB pays nothing; `payout_ignores_stake`.
- **Bond (§33.2, §38.3, proofs §4):** one per wallet (one ERC-8004 identity), in UNB, network-priced by `bondNext`; capacity `k0 + clean·γ`, stake-independent; vesting 14 epochs; unbonding 30 epochs; forfeit = bond + unvested, burned; **zero-stake start** — while under price, half of each claim is withheld into the bond.

## Increment 1 — the USDC rail (§41.1)  ← in progress

The split stays 55/30/5/5/5; only the **currency** of the fee side moves to USDC. The bond side stays UNB.

**Contract (`LeanSettlement`):**
- Two tokens: `usdc` (fees) and `unb` (bond). Deposits, `requestWithdraw`/`withdraw`, `spendable`, the claim split (site escrow, platform, serving holders, contributor) and `claimEscrow` all in **USDC**. `pledge`/`unpledge`/`release` stay **UNB**.
- Burn share (5% USDC): for the devnet/pilot, sent out of circulation (a dead address); §41.1's "swap for UNB through the pool and burn" (buy-and-burn) is a treasury/mechanism step above the Settlement contract — noted, not in-contract here. The contract keeps `split_conserves`.
- Constructor gains `usdc_`.

**Node (`chain.rs`, economy):** deploy a devnet `USDC` mock (6 decimals, faucet); `deposit`/`claim`/escrow read and move USDC; `faucet` funds USDC for fees and UNB for the bond; `wallet` shows the USDC deposit and earnings and the UNB bond apart. Regenerate `LeanSettlement.json` + add `USDC.json`.

**UI (`window`):** the wallet/overview show USDC for pay (deposit, earned, spendable) and UNB for the bond; the bond alone is a dollar estimate at the pool TWAP (§41.1 "on screen").

**Tests:** `forge test` two-token; node builds; the devnet redeploys (code-hash changes).

## Increment 2 — the per-wallet entry bond (§33.2, proofs §4)

Replace the per-route `pledge`/`listEntry`/`holdRoute` pledges with **one bond per wallet**:
- `bondNext(floor, α, B, J, m)` network pricing; `joinPressure = joins + 10·frauds`; floor $2, start $10, α as §33.2.
- `capacity(k0, γ, clean)` — `$2/day + 0.2·clean`, stake-independent (`capacity_ignores_stake`).
- Vesting 14 epochs (`vested`/`unvested`), unbonding 30, `forfeit = bond + unvested` burned (`forfeit_spares_vested`).
- Zero-stake start: `withheld`/`paidNow` (`withhold_conserves`, pays ≥ half).
- Node + UI follow (bond, capacity, vesting shown).

## Increment 3 — the holder-serving role (§27.8, §47.2 holder share)

The contract already pays serving holders 5% (the receipt `holders` field). Build the node side:
- Opt-in (`hold_routes`), re-add the "Keep my routes available / Relay for others" control as a real switch.
- The node fetches routes near its DHT position, stores them (bounded by `storage_gb`), and serves them over the `listings`/fetch protocol so a seeker's receipt lists it in `holders`.
- Eviction, the `holdRoute` bond (increment 2), and the earnings view.

## Out of scope
Bounties (§42). Buy-and-burn swap mechanics (treasury, above the contract). The §41.4 open items (D-fee3, D-own, bond re-pricing after a crash).
