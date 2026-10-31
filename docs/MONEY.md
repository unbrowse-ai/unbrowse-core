# Money: where funds are needed and where they flow

What a node pays for, who signs it, what it costs, and where a fee goes once an agent pays it. Written for an owner
running a node and an operator running a network. Every gas figure here was measured, and the last section says how.

The contracts are [`unbrowse-settlement/src/lean/`](../unbrowse-settlement/src/lean): `LeanSettlement.sol`, the
stand-in pool `Pool.sol`, the test tokens, and `UnbrowseAccount.sol`, the EIP-7702 delegate that lets a sponsor pay for
a node's writes (§5). Each one's functions, events and invariants are in the
[contracts reference](../unbrowse-settlement/README.md). The node's side is [`unbrowse-node/app/src/`](../unbrowse-node/app/src):
`chain.rs` (every Settlement write), `erc8004.rs` (the identity), `listing.rs` (listing roots), `peers.rs` (joining
the network, holding) and `main.rs` (the owner commands and the background loop). The map of the whole system is
[ARCHITECTURE.md](ARCHITECTURE.md).

- [1. Three balances](#1-three-balances)
- [2. Every action that needs funds](#2-every-action-that-needs-funds)
- [3. Where money flows](#3-where-money-flows)
- [4. Sharing routes, and what a day of it costs](#4-sharing-routes-and-what-a-day-of-it-costs)
- [5. Sponsored start](#5-sponsored-start)
- [6. Decimals](#6-decimals)
- [7. Known gaps](#7-known-gaps)
- [8. How the numbers were measured](#8-how-the-numbers-were-measured)

---

## 1. Three balances

A node touches three kinds of money. Keep them apart: each comes from somewhere different.

| Balance | What it is | Pays for |
|---|---|---|
| **Gas** | Arc's native coin, which is USDC (18 decimals at the native level) | every transaction the node sends |
| **Settlement USDC** | the fee token named in the Settlement deployment (`Deployment.usdc`) | deposits, fees, claims, escrow |
| **UNB** | the bond token named in the same deployment (`Deployment.unb`): Unbrowse's own UNB on Arc mainnet, a test UNB elsewhere (§6) | the one entry bond per wallet |

All three sit at one address: the node's own key, the root key (`chain::owner_signer`). The code calls it the
*owner* key because it signs as the node's owner. It is not the person's Privy wallet; that wallet only signs the link
in §5 and never pays for anything here.

On Arc, Settlement USDC *is* Arc's own USDC (§6): its ERC-20 interface at `0x3600…0000` reads and moves the native
balance, so the gas and the Settlement USDC in the wallet are one balance, and a deposit moves part of it into
Settlement. Fees are the same money as gas: testnet USDC on arc-testnet, real money on arc-mainnet. On a devnet the fee
token is a test USDC of the devnet's own, apart from the gas.

One more amount is the node's but never in its wallet: its **fee credit** in Settlement (`creditOf`), at most 0.50 USDC
someone put in for it, with no deposit asked, that only credit lines spend, paying nobody: their USDC goes to the
platform (§3, §5). It is not a balance the node can move.

---

## 2. Every action that needs funds

Every write is signed by the node's key. Agent keys sign nothing on chain: they sign the vouchers and receipt lines
off chain (`chain::running_voucher`), and a claim carries that signature to the contract.

**Before each write on a live network**, the node checks that it holds that write's own gas estimate at twice the gas
price (`chain::can_pay`, run as every write is sent, `rpc::mined!`). Below it the write isn't sent and the node says
where to get gas (`chain::needs_gas`). A claim is sized to what the node holds: as many lines as its gas pays for by
the claim model (`chain::claim_fits`), halved while the batch's own estimate is still more, down to one line, so a
short balance sends a smaller claim rather than none. A deposit never moves the gas a full claim batch needs out of
the wallet (`chain::claim_reserve`: 2,496,000 gas at twice the price, **0.125 USDC** at 25 gwei), and the owner is told
when the node holds less than about one ordinary write, 1,000,000 gas (`WRITE_GAS`, `chain::gas_short`). A deploy
checks for 16,000,000 gas (`DEPLOY_GAS`), 0.80 USDC, before its first write.

**Sponsored** marks the writes the sponsor pays for while the node can't (§5): the node's own Unbrowse writes, never
one that moves its money in or out. Sent through the sponsor, a write costs about **19,700 gas more** than the same
write sent directly (the account checks the key's signature, spends its nonce and logs `Executed(nonce)`), and the
account's first one about 38,600 more (its nonce's slot is written for the first time), measured on a fork of Arc testnet (§8). The figures in
the tables are for the write sent directly.

Costs below are at **25 gwei**, the gas price Arc testnet reported on 30 October 2026 (base fee at its 20 gwei floor
plus a 5 gwei tip). 100,000 gas is 0.0025 USDC. "Measured" means a real transaction's `gasUsed` on local Anvil (§8).

### Identity and the peer network

| Action | Call | Gas (measured) | ≈ USDC | When | Sponsored |
|---|---|---:|---:|---|---|
| Register the identity | `IdentityRegistry.register(agentURI)` | 338,938 | 0.0085 | Node, by itself, the first time it joins the peer network (`erc8004::ensure`). Once per owner, ever | yes |
| Record where it was registered | `setMetadata("unbrowse.registeredAt")` | 57,708 | 0.0014 | Node, right after registering | yes |
| Publish the peer ID | `setMetadata("unbrowse.peerId")` | 103,066 | 0.0026 | Node, on joining (`erc8004::publish`) | yes |
| Publish its addresses (3) | `setMetadata("unbrowse.addrs")` | 148,954 | 0.0037 | Node, on joining | yes |
| Publish the client version | `setMetadata("unbrowse.version")` | 57,612 | 0.0014 | Node, on joining, and after each update | yes |
| Publish the libp2p endpoint | `setAgentURI(uri)` | 191,743 | 0.0048 | Node, on joining | yes |
| **First identity, all six** | | **898,021** | **0.0225** | | yes |
| Addresses changed | `setMetadata("unbrowse.addrs")` + `setAgentURI` | 164,208 | 0.0041 | Node, checked every 30 s (`peers::RECHECK`); written only when they change | yes |

A value already on chain isn't written again. A devnet that forks nothing has no registry and writes none of these.

### Listing

| Action | Call | Gas (measured) | ≈ USDC | When | Sponsored |
|---|---|---:|---:|---|---|
| Set the starting fee | `setFee(0.01)` | 45,380 | 0.0011 | Node, before the first listing, if the fee is zero (`main.rs` `list_route`, `STARTING_FEE`) | yes |
| List the first route | `listEntry` (joins the network) | 182,951 | 0.0046 | `list_route`: the owner today; automatic sharing (§4) | yes |
| List a later route | `listEntry` | 108,442 | 0.0027 | the same | yes |
| Post the listing root | `postRoot(root)` | 46,653 | 0.0012 | Node, inside every `list_route` (`listing::publish`) | yes |
| **First route listed** | setFee + listEntry + postRoot | **274,984** | **0.0069** | | yes |
| **Each later route** | listEntry + postRoot | **155,095** | **0.0039** | | yes |
| Delist | `delistEntry` | 26,588 | 0.0007 | Owner (`delist_route`) | yes |
| List again after delisting | `listEntry` + `postRoot` | 114,873 | 0.0029 | Owner | yes |
| Auto-reprice | `setFee(next)` | 28,292 | 0.0007 | Node, at most once an epoch, when auto pricing is on (the default) and a route is listed (`main.rs` `reprice`) | yes |
| Set the fee by hand | `setFee` | 28,292–45,380 | ≤ 0.0011 | Owner (`set_pricing`) | yes |
| Hold another's route | `holdRoute` | 46,208 | 0.0012 | Node, each minute, when `hold_routes` is on (off by default), up to `storage_gb ÷ 64 KB` routes (`peers::hold_tick`) | yes |
| Release a hold | `releaseHold` | 24,783 | 0.0006 | Node, when `hold_routes` is turned off or light mode is on; owner (`hold_route`) | yes |

Listing posts no bond up front (`listEntry` takes none). The first listing joins the network, which fixes the wallet's
bond base price (§3).

### Paying for others' routes

| Action | Call | Gas (measured) | ≈ USDC | Token | When | Sponsored |
|---|---|---:|---:|---|---|---|
| Allow Settlement to take USDC | `USDC.approve(max)` | 46,269 | 0.0012 | | Node, before the first deposit only (`chain::approve`) | no |
| Deposit | `deposit(amount)` | 83,130 first, 48,930 after | 0.0021 / 0.0012 | the amount, Settlement USDC | Owner (window Wallet, `deposit`) | no |
| Ask to withdraw | `requestWithdraw` | 70,363 | 0.0018 | | Owner; it waits 2 epochs (`WITHDRAW_DELAY`) | no |
| Withdraw | `withdraw` | 47,131 | 0.0012 | the amount comes back | Owner, 2 epochs later | no |
| Authorise an agent key | `authorizeAgent(key, cap, expiry)` | 70,072 new; up to 125,891 re-authorising | 0.0018 | | Owner, when making a key (window, or `unbrowse-node agent new`) | yes |
| Revoke an agent key | `revokeAgent` | 31,466 | 0.0008 | | Owner (`agent_revoke`) | yes |
| Claim one line, the first ever for its contributor and server | `claimBatch` of one | 778,426 | 0.019 | the fee, from the deposit | Node, when the claim is due (below); the owner's "Claim now" (`claim_now`) at once | yes |
| Claim one line, later | `claimBatch` of one | 292,179 (a contributor short of its bond, one server) | 0.0073 | the fee | the same | yes |
| Claim one credit line | `claimBatch` of one | 125,086 (31 October 2026) | 0.0031 | the fee, from the fee credit, to the platform; pays nobody | the same | yes |
| Claim 10 lines in one batch | `claimBatch` | 801,715 (80,172 a line) | 0.020 (0.0020 a line) | the fees | the same | yes |
| Claim 20 lines in one batch | `claimBatch` | 1,379,319 (68,966 a line) | 0.034 (0.0017 a line) | the fees | the same | yes |
| Claim 40 lines in one batch | `claimBatch` | 2,549,433 (63,736 a line) | 0.064 (0.0016 a line) | the fees | the same; at most 40 a batch (`CLAIM_BATCH`) | yes |
| Claim 10 lines paying 10 contributors, each short of its bond | `claimBatch` | 1,525,503 | 0.038 | the fees | the same | yes |
| Claim lines this node served | `claimBatch` | as above | | | Node, once the line's window is half over and its payer hasn't claimed it (`chain::claim_owed`) | yes |
| Claim lines a payer handed this node as its watchtower | `claimBatch` | as above | | | Node, in the last quarter of the line's window, if it is still unclaimed and the lines pay at least the gas (`watchtower::claim_watched`) | yes |
| Run the burn batch | `burnBatch` | about 182,000 (forge, isolated, through `UnbPool`; not yet measured on Arc) | 0.0046 | repaid from the burn buffer: 250,000 gas at the base fee, plus 10% | Anyone, once an epoch; the node, from its claim loop (`chain::burn_batch`) | no |

There is one claim, `claimBatch`: a single line is a batch of one. The single-line `claim` was removed on 31 October
2026 because its own copy of the claim's code pushed Settlement past EIP-170's size limit. The claim figures above
were measured on 31 October 2026 with the free-failure cap (below), which adds a call to `FailureCap.count` to every
line: about 22,000 gas to a claim of one line and 4,000 to each line after.

**Failed lines.** A line whose call failed is written at its fee, as a passed one is, and the voucher's total covers
it. While the payer is within the free-failure cap (R4.20 to R4.25), the payer's failed lines over the last 30
voucher epochs at most 25% of its lines there and never fewer than 5, a failed line pays nobody: the contract refuses
to claim it (`LineFailed`), so it never leaves the deposit or the credit. Past the cap a failed line pays as a passed
one, under the same split. Settlement judges this with `FailureCap`, a helper its constructor makes (`failures()`),
from the counts each voucher carries: `lines`, every line so far, and `passedLines`, the passed ones. The node reads
`chargeableFailures` there before a claim and sends only as many failed lines as are past the cap, oldest first
(`chain::claim`); a serving node does the same for the failed lines it holds (`chain::claim_owed`). A failed line
keeps the room its call took under the key's cap and the deposit, so one past the cap can always be paid.

The fee itself never leaves the node as a transaction: an agent's paid fetch adds a line to its running voucher, and
the claim moves the fee from the deposit. A claim is expensive because it buys UNB through the pool, once for the
bond of each earner still short of its target (§3). It does this once however many lines it carries, so a line in a
batch costs a fifth of a claim of one. Its burn share joins the burn buffer without a swap (`burnBatch`, below), and
the figures above were measured that way. The payer's node sends the claims for its own agents' lines, so **the payer pays the claim's gas**.

**When the node claims.** The claim model is `chain::CLAIM_GAS`: 110,000 gas a claim, 58,000 a line and 79,000 for each
wallet it pays (measured, §8). Each minute the node claims an agent's lines for an epoch once their gas, at the chain's
gas price, is at most a tenth of what they pay (`claim_gas_share` in Settings, 0.1), once they fill a batch of 40, and
whatever they pay on the first pass after their epoch ends (`chain::claim_due`). A finished epoch takes no more lines,
so waiting can't make its claim cheaper; claiming then leaves a whole epoch before the window closes. At the default
fee of 0.01 USDC a line never pays for its own claim, so a light day's lines go together just after the day ends. The
owner's "Claim now" sends every line at once. A serving node holds the lines naming it as a backstop: the payer's
claim pays them, and it claims them itself only once their window is half over (`chain::claim_owed`, `SERVED_WAIT`),
dropping each one the payer's claim already paid. Its watchtowers hold the payer's lines too: the node hands each
stream to them as it grows, and a tower claims what is still unclaimed in the last quarter of the window
(`watchtower`, NETWORK.md §14), paying the gas itself, so lines are paid even when the payer's node is gone.

**When a claim counts.** A claim's lines are marked claimed once the block holding the claim is final, not when its
receipt arrives (`rpc::finalized`). A claim whose block a reorg drops first fails, its lines stay open, and the next
pass claims them again. A line the chain shows spent in a block that isn't final yet is neither marked nor sent again
until it is (`rpc::SETTLED`). On Arc a block is final as it is committed, so this adds a read or two to each claim.
The same holds for deposits, withdrawals, the bond, holds and listings: each counts once final.

Claims count toward an earner's bond target when they are made (R6.22), and earnings vest for 14 epochs from the
claim. Waiting moves both: a line is claimed up to one epoch after it is signed (a served line the payer left, up to
an epoch and a half), so it starts vesting, counts toward its earner's target and shows in its contributor's demand
for auto pricing (`paid_since` reads claims) that much later. Batching never withholds less (R6.22).

### Earnings and the bond

| Action | Call | Gas (measured) | ≈ USDC | Token | When | Sponsored |
|---|---|---:|---:|---|---|---|
| Withdraw vested earnings | `withdrawVested` | 92,506 | 0.0023 | earnings, Settlement USDC | Owner (window Wallet, `withdraw_vested`) | yes |
| Allow Settlement to take UNB | `UNB.approve(max)` | 46,269 | 0.0012 | | Node, before the first `postBond` only | no |
| Post UNB to the bond | `postBond(amount)` | 85,683 median; 264,206 measured | 0.0021–0.0066 | the amount, UNB | Owner (`post_bond`). Optional: the bond fills from claims by itself | no |
| Ask to unbond | `requestUnbond(amount)` | 95,128 | 0.0024 | | Owner; only bond above the target can leave | no |
| Unbond | `unbond` | 43,210 | 0.0011 | the amount comes back | Owner, 30 epochs later | no |
| Leave the network | `leave` | 128,267 median in the forge tests; 1,041,051 as the first write after 30 quiet epochs | 0.0032–0.026 | the whole bond, back 30 epochs later | Owner (R6.14). Its entries leave the live set; listing again is a new join | no |
| Prove a domain's wallet | `claimEscrow(domain, proof)` | about 540,000 for a four-set chain (forge, a signed test zone); more for a longer one | 0.0135 | | Anyone, with the domain's DNSSEC proof (R4.14) | no |
| Release a domain's escrow | `releaseEscrow(domain)` | 38,969 median | 0.0010 | the escrow, Settlement USDC, to the proven wallet | Anyone, 14 epochs after the proof (`escrowWait`) | no |

Every write that reads the bond price first closes the epochs since the last write (`_accrue`), up to 120 of them. On
a quiet network the first write of an epoch pays for that: the forge tests' dearest `postBond` and `requestUnbond` ran
to about 2.8 million gas after a long quiet spell.

### The operator's actions

| Action | Call | Gas (measured) | ≈ USDC | When |
|---|---|---:|---:|---|
| Deploy a network's contracts | on Arc testnet: test UNB, the pool, mint UNB, approve both, seed the pool from the deployer's USDC, Settlement on Arc's USDC (its constructor makes the DNSSEC verifier and the free-failure cap), and the account delegate `UnbrowseAccount` (`chain::deploy_as`). On Arc mainnet the test UNB's deploy and mint drop out: the seed's UNB comes from the deployer's own | 11,535,552; Settlement alone is 8,624,605 (31 October 2026) | 0.29 | Operator, once per network, by hand (`unbrowse-node chain deploy --pool <usdc> <unb>`, [OPERATIONS.md](OPERATIONS.md)) |
| Deploy a devnet's contracts | test USDC too, both tokens minted for the seed | 8,727,294 | 0.218 | The devnet, by itself, when it starts |
| Deploy a replacement stand-in pool | `new UnbPool` | 1,241,575 | 0.031 | Operator |
| Add liquidity (first) | `addLiquidity` | 200,046 | 0.0050 | Anyone; the deploy seeds the pool with what `--pool <usdc> <unb>` names, the USDC from the deployer's own (never assumed beside Arc's USDC), and a devnet with 1,000,000 of each |
| Add liquidity (later) | `addLiquidity` | 103,363 | 0.0026 | Anyone |
| Remove liquidity | `removeLiquidity` | 76,223 | 0.0019 | A share holder |
| Mint test tokens | `faucet(to, amount)` | 36,122–70,366 | | Only the token's owner: the devnet's deployer, or whoever deployed it on a live network (`chain::faucet`). Arc's USDC and mainnet's UNB have no faucet |

Nobody can name another pool or bind a domain: the pool is fixed at deployment, and a domain's wallet is proven with
DNSSEC (`claimEscrow`, above). None of the operator's actions is sponsored. The sponsor's own (approving Settlement once, granting each signup its
credit, sending delegations and relays) are in §5.

---

## 3. Where money flows

```mermaid
flowchart TB
    owner["Node's key<br/>(Settlement USDC)"] -->|deposit| dep["Deposit in Settlement<br/>(the payer's balance)"]
    sponsor["Sponsor's wallet"] -->|"grantCredit at signup, no deposit asked (§5)"| credit["Fee credit in Settlement<br/>(the payer's, at most 0.50, credit lines only, never withdrawn)"]
    owner -->|authorizeAgent: cap per epoch, expiry| key["Agent key"]
    key -->|"signs a receipt line per paid fetch<br/>and a running voucher (off chain)"| line["Voucher + line<br/>(fee, entry, servers)"]
    line -->|"claim / claimBatch<br/>(sent by the payer's node once worth its gas,<br/>or just after the epoch ends)"| split{"split of the fee"}
    credit -. "a credit line: all of it to the platform, nobody paid" .-> platform
    dep -. "a paid line" .-> split
    split -->|55%| contrib["Contributor<br/>(the entry's lister)"]
    split -->|30%| escrow["Escrow, per domain"]
    split -->|5%| platform["Platform address"]
    split -->|5%, shared equally| servers["Servers the line names"]
    split -->|"5% + unserved share + dust"| burn["Burn"]
    contrib --> earn{"bond short<br/>of its target?"}
    servers --> earn
    earn -->|"up to half, bought as UNB<br/>through the pool"| bond["Earner's UNB bond"]
    earn -->|the rest| vest["Vesting, 14 epochs"]
    vest -->|withdrawVested| wallet["Earner's wallet"]
    bond -->|"requestUnbond above target, or leave,<br/>then unbond after 30 epochs"| wallet
    escrow -->|"releaseEscrow, 14 epochs after a DNSSEC proof"| site["The domain's proven wallet"]
    burn -->|"into the burn buffer"| buffer["Burn buffer in Settlement"]
    buffer -->|"burnBatch, once an epoch, anyone:<br/>at most 0.5% of the pool's USDC,<br/>caller repaid gas + 10%"| gone["UNB bought through the pool<br/>and burned (waits if no swap)"]
```

**A node's own routes are free to its own agents.** A route the node learned itself runs for its agents with no fee,
whether or not the node lists it: no voucher, no receipt line, nothing held under the key's cap, and no chain read for
the fee (`api.rs` `run_route`; R3.12, R3.34). Listing a route lets *other* nodes pay to fetch its body. The only call
that pays is a fetch of another contributor's body on a cache miss; a body already kept runs again for free.

**Deposit and vouchers.** The node's key deposits Settlement USDC (`deposit`) and authorises each agent key with a
cap per epoch and an expiry (`authorizeAgent`). An epoch is 24 hours (`EPOCH`, `epochLength`). Each paid fetch adds a
receipt line to the agent's running voucher: the entry, the fee, and the node that served the body, written with the
line and never changed (`chain::Reserved::network_line`). Before the site is
called, the node checks the line fits under the key's cap and the deposit (`chain::reserve`). A voucher for epoch `e`
can be claimed in `e` and `e + 1` (`CLAIM_WINDOW`). A withdrawal waits two epochs, so every voucher's window closes
before the payer can leave.

**Fee credit** (R9.21, R9.22, R3.35). Anyone may put USDC into a payer's fee credit (`grantCredit(payer, amount)`,
which pulls it from the sender and emits `CreditGranted`), up to 0.50 USDC for the payer's whole life (`creditCap`,
`creditRoomOf`), with no deposit asked; the sponsor does at signup (§5), and checks one signup per person off chain.
Credit pays only lines marked as paid from credit (`Line.credit`, signed by the payer's agent), and such a line pays
nobody: no contributor, website, server, burn or platform share. Its USDC goes to the platform address whole, never
back to whoever granted it (`CreditSpent`, just before the line's `Claimed`). Sent back, it would let any wallet grant
itself credit and fetch for free; sent to the platform, the sponsor's own money returns to Unbrowse, and a wallet that
grants itself credit has only handed its USDC over. The node's earnings, paid-demand count and leaderboard leave credit
lines out (`chain::claimed_lines`). Every other line is paid from the deposit alone. So what a serving node can count on
for a paid line is `spendable`, the deposit net of pending withdrawals, and it knows from the line it is sent whether it
will be paid. Credit can't be withdrawn or moved. The contract's USDC is
always its deposits, credits, escrow, vesting and burn buffer, to the unit (`Invariants.t.sol`).

**The claim and the split** (`_claim`, `LeanSettlement.sol`). Anyone may send a claim; it pays whom the line names, never
the sender. Each fee splits:

- **55% to the contributor**, the wallet that listed the entry.
- **30% to the website's escrow**, kept per domain in its canonical form. A site proves the wallet it is paid to with
  a DNSSEC proof of a TXT record at `_unbrowse.<domain>` reading `wallet=0x…` (`claimEscrow`, R4.14); 14 epochs later
  (`escrowWait`, OPEN in the spec) `releaseEscrow` pays it what accrued, and later shares go to that wallet as they are
  claimed. Each host proves its own name. Until a domain proves, its escrow stays in the contract; nothing expires it
  (R4.16, OPEN).
- **5% to the platform**, sent at once to the platform address (the deployer, on a node's own deploy).
- **5% to the servers** the line names, split equally among the distinct ones. A server that is the payer, the agent,
  or any key the payer has authorised is paid nothing, so a payer can't name itself to win the share back. Holding a
  route on chain (`holdRoute`) is not needed to be paid.
- **The rest is burned**: the 5% burn share, the servers' share when none qualifies, and rounding dust, so the five
  parts always sum to the fee. A claim adds it to the burn buffer (`burnBuffer`, `BurnBuffered`) and swaps nothing for it. Once an
  epoch anyone may call `burnBatch` (R4.6): it swaps the buffer for UNB through the pool, at most 0.5% of the pool's
  USDC reserve at a time, and burns the UNB (UNB can burn its own; a token that can't is sent to `0x…dEaD`). What the cap leaves waits for a later epoch. The caller is repaid from the buffer for 250,000 gas at the
  block's base fee, plus the 10% relayer margin (R1.7); on Arc the gas is USDC, so no price enters it. A batch that
  can't swap reverts with the reason, so nothing moves and the epoch's batch is still to run. `BurnBatched` reports
  each batch, and `nextBurnEpoch` is the first epoch the next may run in. No USDC is ever sent to `0x…dEaD`. The node
  runs it from its claim loop when it is due, at a point in the epoch's first half drawn from its address
  (`chain::burn_batch`), and never through the sponsor.

**The contributor's and servers' shares** go through the same steps (`_withhold`, `_vest`):

1. **Withholding into the bond.** Each wallet has one entry bond in UNB. Its target is at least its base price, the
   network's join price when it first listed, folded down to the lowest epoch close since. The price opens at 250,000
   UNB and never falls below 50,000 (`BOND_OPEN`, `BOND_FLOOR`). While a wallet's bond is short of its target, up to
   half of each claim is swapped for UNB through the pool and added to the bond, never more than the shortfall costs.
   A swap that would move the pool more than 1% isn't made; the claim is then paid in full and an event says why.
2. **Vesting.** The rest vests for 14 epochs (`VEST_EPOCHS`). Until then a fraud proof could claw it back.
3. **Withdrawing.** `withdrawVested` pays every vested claim out in Settlement USDC.

**Unbonding and leaving.** Bond above the target can leave on request: `requestUnbond` starts it, and `unbond` pays
it out 30 epochs later (`UNBOND`, longer than vesting, so a late fraud still finds the bond). To take the rest, a wallet
leaves (`leave`, R6.14): its entries leave the live set and its whole bond, posted and withheld, comes back 30 epochs
later; its vesting claims go on vesting. Listing again is a new join at the price then. Delisting releases nothing:
the one bond stands behind every entry.

**What the node pays by itself, and what the owner sets.**

| By itself | Bounded by | The owner sets it with |
|---|---|---|
| Another contributor's fee for a route body | `max_fetch_usdc`, 0.05 USDC a fetch by default; a dearer route is passed over. A body already paid for is reused with no new payment | Settings, or `unbrowse-node max-fetch <usdc>` (0 pays for nothing) |
| An agent's fees in an epoch, for fetches of other contributors' bodies (the node's own routes count nothing) | the key's cap (`capPerEpoch`), and its expiry | When making the key: the window starts at 100 an epoch and 30 days; `agent new <name> [cap] [days]` at 10 and 30 |
| All fees together | the deposit for paid lines; the fee credit only for credit lines | `deposit`, `request_withdraw`; the credit is granted at signup (§5) |
| Its own fee | auto pricing: up a tenth after a busier epoch, down after a quieter one, between floor 0.0001 and ceiling 1.0 USDC | `set_pricing` (fee, auto, floor, ceiling) |
| Gas for identity writes, claims, repricing, holds, automatic listing | what the node holds; each write is sent only if the node can pay its own estimate, and a deposit always leaves the gas for a full claim batch (§2). While the node can't, the sponsor pays the sponsored ones up to the node's budget (§5) | Topping up gas (§5); when the node claims (`claim_gas_share`) |

**The currencies are fixed per deployment.** Fees are USDC and the bond is UNB (spec §41): on Arc mainnet, Arc's USDC
and Unbrowse's own UNB (§6). The contract holds both
tokens as `immutable`: a deployment never changes them, so a bond held in one UNB is never owed in another. The pool
is the one place the two meet. It is fixed at deployment, like everything else in Settlement (R9.27, R10.3): nobody
can name another, so a real pool comes with a new deployment. Settlement never leaves a balance approved to the pool.

---

## 4. Sharing routes, and what a day of it costs

Each listing costs gas (§2), so automatic sharing spends where it pays. `share_routes` has three modes:

- **`used`** (the default): the node lists only routes its agents keep using. A route has to have run successfully on
  3 different days, or 5 times (`DAYS_EARNED`, `RUNS_EARNED`). The most used go first, at most 5 listings a day.
- **`all`** (opt-in): every learned route is listed after its first successful run, at most 20 a day.
- **`off`**: nothing is listed. Turning sharing off delists nothing; `delist_route` delists one route, `delist_all`
  every one.

In every mode a route is listed at most 2 per minute's pass (`PER_TICK`). It is never listed if the owner set it
`share: false`, if it reaches an excluded site, or if its body would carry anything of the session. The owner can set
a different daily number (`list_per_day`).

**What a listing costs.** The first route is 274,984 gas (0.0069 USDC). Each later one is 155,095 gas (0.0039 USDC),
a `listEntry` and a `postRoot`.

| Mode | A day at the cap | A typical day (assumed) |
|---|---|---|
| `used` | 5 listings: 775,475 gas, **0.019 USDC** | 1–2 routes earn their listing: 0.004–0.008 USDC |
| `all` | 20 listings: 3,101,900 gas, **0.078 USDC** | 10 new routes learned: 0.039 USDC |
| `off` | 0 | 0 |

The day at the cap is measured. The typical day is an assumption about how many routes a node learns. Add up to
0.0007 USDC a day for auto-repricing once anything is listed.

**What a day's claims cost the payer.** A day of light use: an agent makes 20 paid fetches spread over the day, at
0.01 USDC each, 0.20 USDC in all.

| | Claims | Gas | ≈ USDC | Share of what they pay |
|---|---|---:|---:|---:|
| Before: each line claimed within a minute | 20 claims of one line | 6,429,120 | 0.161 | 80% |
| Now: one claim after the day ends | 1 claim of 20 lines | 1,409,205 | 0.035 | 18% |
| Now, the lines paying 20 different contributors | 1 claim of 20 lines | about 2,929,000 | 0.073 | 37% |

The first two rows are measured, one contributor short of its bond and one server; the third is the claim model's.
The gas per line falls from 321,456 to 70,460.

---

## 5. Sponsored start

A new owner on a live network holds no gas and no USDC, so the node can't register its identity, list, claim, or pay
for anyone's route. It is never sent USDC to spend as it likes. The platform pays for two things instead, and neither
can leave as money:

- **A fee credit**, put into Settlement for the node (`grantCredit`, §3): 0.50 USDC, with no deposit asked. Only
  credit lines spend it, and they pay nobody: their USDC goes to the platform. Nothing withdraws it, neither the node
  nor the sponsor.
- **A gas budget**: the sponsor pays the gas of the node's own Unbrowse writes, the ones marked *sponsored* in §2, up
  to a budget per signup for the node's whole life.

There is no ERC-4337, no bundler and no paymaster. Arc's Osaka baseline includes EIP-7702, so the node's own key (its
EOA, `chain::owner_signer`) delegates to a small contract, `UnbrowseAccount`, deployed once per network beside
Settlement (`Deployment.delegate`). The key keeps its address, so its ERC-8004 identity, its Settlement roles and every
receipt it signed are unchanged; only who pays for the transaction changes.

**How it runs.** The sponsor is the site's worker (`unbrowse-landing` `worker/sponsor.js`, at `{site}/sponsor`, where
the site is `UNBROWSE_SITE`, `link::sites`). Its endpoints and settings are in the landing repository's `README.md`.

```mermaid
sequenceDiagram
    participant N as Node's key
    participant P as Link page and Privy
    participant W as Sponsor worker
    participant C as Arc
    N->>P: opens site/link/ with node, nonce and sponsor in the fragment
    P->>P: owner signs in, the owner wallet signs the link
    P->>N: the signature, through the site's relay
    P->>W: POST /sponsor/v1/signup with the Privy tokens and the link signature
    W->>C: grantCredit(node, credit) from the sponsor's wallet
    W-->>P: the credit and the gas budget
    N->>W: GET /sponsor/v1/terms
    N->>W: POST /sponsor/v1/delegate with a 7702 authorization for the delegate
    W->>C: one type-4 transaction to the node, paid from its budget
    loop each write the node can't pay for
        N->>W: POST /sponsor/v1/relay, an Execute signed by the node's key
        W->>C: execute(calls, deadline, signature) at the node's address
        W-->>N: the transaction and the budget left
    end
```

1. The node is on a live chain, can't pay gas, and has a site. Linking opens
   `{site}/link/#node=<node address>&nonce=<nonce>&sponsor=<chain id>`. The part after `#` never reaches a server log.
2. The owner signs in with Privy and their wallet signs the link, which goes back to the node through the site's relay
   as linking does today. Because `sponsor` is set, the page then posts `POST /sponsor/v1/signup` with the owner's
   Privy access token, their identity token and the link signature. The worker checks the access token, the identity
   token (the owner wallet must be one of that user's) and the link signature, in that order, then takes the signup:
   **one per Privy user, one per node address and one per owner wallet, ever**, 3 a day per caller address by default
   (`SPONSOR_SIGNUPS_PER_IP_PER_DAY`; the address is kept only as a keyed hash for the day), and up to a daily cap. It grants the node its credit from the sponsor's wallet (`Settlement.grantCredit(node, credit)`,
   having approved Settlement once) and records the node's gas budget. The page shows both. The node never sees the
   Privy tokens.
3. The node reads `GET /sponsor/v1/terms` (the chain, `delegate`, `settlement`, `registry`, the credit and budget, the
   allowlist), signs a 7702 authorization for `delegate` at its key's current nonce, and posts it to
   `POST /sponsor/v1/delegate`. The worker sends one type-4 transaction carrying it, to the node's address with empty
   data, and pays for it from the node's budget. Asked again once the node's code is `0xef0100 ‖ delegate`, it answers
   `already`.
4. Each write the node can't pay for (`chain::can_pay`) whose target and selector are on the allowlist, the node signs
   as an EIP-712 `Execute(Call[] calls,uint256 nonce,uint256 deadline)` at `UnbrowseAccount.nonce()`, in the domain
   `{name: "UnbrowseAccount", version: "1", chainId, verifyingContract: <the node>}`, and posts to
   `POST /sponsor/v1/relay`, at most 16 calls a relay (`MAX_CALLS`). The worker checks every call (no value, to
   Settlement or the registry, an allowlisted selector), that the node signed up and is delegated, that the signature is the node's at its current nonce and the
   deadline is within the hour, simulates the batch (`eth_estimateGas`), holds its estimate at the current gas price
   against the node's budget and the day's cap, and sends `execute(calls, deadline, signature)` to the node's address.
   Once mined, the budget is charged the receipt's `gasUsed × effectiveGasPrice`. One relay per node is in flight at a
   time. The answers: 402 out of budget, with the numbers; 403 not allowed, naming the selector; 409 a nonce or a
   deadline problem.
5. A write that isn't on the allowlist still needs the node's own gas, and the node says so.

`UnbrowseAccount` runs a signed batch only when the account's own key signed exactly it (low-s only), on this chain,
for this account, at its current nonce, before its deadline. It spends the nonce before the first call and reverts the
whole batch with the first call's reason. The account itself (a transaction the key sends to its own address) may run
calls unsigned. It holds no state but that nonce, in an ERC-7201 slot (`unbrowse.account.v1`), answers ERC-1271 for
its own key, and takes ERC-721 and ERC-1155 safe transfers and the native coin. That matters: once the key has code,
the ERC-8004 registry's `register` mints to it with a safe mint, which would revert without `onERC721Received`. It was
checked against Arc testnet's real registry on a fork (§8).

**What the sponsor pays for.** Calls with no value, to two contracts only, with these selectors (`GET
/sponsor/v1/terms` lists them as `{to, selector, name}`):

| Contract | Write | Selector |
|---|---|---|
| ERC-8004 IdentityRegistry (`arc::Network::identity`) | `register(string)` | `0xf2c298be` |
| | `setMetadata(uint256,string,bytes)` | `0x466648da` |
| | `setAgentURI(uint256,string)` | `0x0af28bd3` |
| Settlement | `setFee(uint256)` | `0x69fe0e2d` |
| | `listEntry(bytes32,string,string)` | `0xef5403bf` |
| | `delistEntry(bytes32)` | `0x8fe3b9aa` |
| | `postRoot(bytes32)` | `0x9301ee64` |
| | `holdRoute(bytes32)` | `0x76b8501a` |
| | `releaseHold(bytes32)` | `0x9335c28f` |
| | `authorizeAgent(address,uint256,uint64)` | `0x7e066725` |
| | `revokeAgent(address)` | `0x7da6ac0d` |
| | `claimBatch(Voucher[],bytes[],Line[],bytes32[][])`, `Voucher` with its `lines` and `passedLines` counts, `Line` with its `credit` flag | `0x2f2f0edd` |
| | `withdrawVested()` | `0x0ea0783c` |

Never `deposit`, `requestWithdraw`, `withdraw`, `postBond`, `requestUnbond`, `unbond`, `claimEscrow`, `grantCredit`, the
operator's writes, or any token's `transfer` or `approve`. `authorizeAgent` is on it because without an agent key the
credit can pay nothing: the node signs its fees with one.

**What each sponsored step costs**, measured on a fork of Arc testnet (§8), the sponsor's own transactions too, by
`sponsored-gas.sh` on 30 October 2026:

| Step | Gas, sponsored | Gas, sent directly |
|---|---:|---:|
| Delegation: one type-4 transaction, sponsor-sent | 46,067 | |
| Sponsor approves Settlement for the credit, once ever | 46,269 | |
| Grant a signup's credit (`grantCredit`), the first for a node | 83,225 | |
| Grant another node's credit | 66,125 | |
| `register` (the account's first sponsored write) | 377,529 | 338,938 |
| `setMetadata` `unbrowse.registeredAt` | 77,439 | 57,708 |
| `setMetadata` `unbrowse.peerId` | 122,827 | 103,066 |
| `setMetadata` `unbrowse.addrs` (3) | 168,764 | 148,954 |
| `setMetadata` `unbrowse.version` | 77,355 | 57,612 |
| `setAgentURI` | 211,682 | 191,743 |
| `setFee`, first | 65,002 | 45,366 |
| `listEntry`, the first route (joins the network) | 202,768 | 165,883 |
| `listEntry`, a later route | 128,259 | 108,486 |
| `postRoot` | 66,333 | 46,697 |
| `authorizeAgent` | 89,737 | 70,068 |
| `holdRoute` / `releaseHold` | 65,888 / 44,451 | 46,252 / 24,827 |
| A claim of one line, paid from the credit, no swap, the first ever for its earners | 425,341 | |
| A claim of one line, paid from the credit, no swap, later | 207,285 | |

A sponsored write costs what it costs sent directly plus about 19,700 gas (the account's first, 38,600).

These were measured before 31 October 2026, when the credit asked for a deposit and a credit-paid claim still paid
every share. `sponsored-gas.sh` forks Arc testnet, so it needs the network and wasn't re-run for this change. On a
plain local Anvil (`settlement-gas.sh`, 31 October 2026), the first grant of the 0.50 credit takes 88,619 gas (162,091
with the old granter queue) and a claim of one credit line 108,674, since it pays nobody and swaps nothing.

**What the default terms buy.** `CREDIT_USDC` 0.5, `BUDGET_USDC` 0.25 per signup for its whole life, and a
`DAILY_CAP_USDC` (100) on what a day gives out in credit and gas together. At 25 gwei the budget is 10,000,000 gas.
A typical first few days, sponsored (§2's figures plus 19,700 a transaction, the first 38,600):

| Start | Gas, sponsored |
|---|---:|
| Delegation | 46,067 |
| Identity: register and the five metadata writes (measured) | 1,035,608 |
| One agent key authorised | 89,772 |
| Five routes listed, a day at the `used` cap | 1,112,064 |
| Ten lines in one claim, the first for its earners | 1,242,003 |
| Two address changes republished | 407,216 |
| Three auto-reprices | 143,976 |
| **Total** | **4,076,706** |

That is 0.102 USDC, so the start leaves about 5,920,000 gas, **0.148 USDC**: about 30 more listings (194,500 each),
or four more claims of 20 lines (1,340,300 each), or about four more days of light use (a listing or two and one
20-line claim a day). The credit is 50 fetches at the suggested fee (`STARTING_FEE`, 0.01 USDC), or 10 at the default
most the node pays for one (`max_fetch_usdc`, 0.05); each body is paid for once and then reused for free. A busier gas
price buys proportionally less. Once the budget is spent, a relay answers 402 and the node needs gas of its own; the
credit lasts until fees spend it.

**Not sponsored**, so they need the node's own gas: a deposit and its approval, asking to withdraw and withdrawing,
posting the bond, asking to unbond and unbonding, paying a domain's escrow, any token transfer, and every write once
the budget is spent. None of them is needed to start: a node that lists and claims runs on the sponsor alone until the
budget is spent. Paying fees from its credit waits on the node writing credit lines (§7). There is no UNB in the
start: the bond fills from withheld claims.

**Configuration.** The worker's `vars` (`SPONSOR_CHAIN_ID`, `SPONSOR_RPC_URL`, `SPONSOR_SETTLEMENT`, `SPONSOR_DELEGATE`,
`SPONSOR_REGISTRY`, `CREDIT_USDC`, `BUDGET_USDC`, `DAILY_CAP_USDC`, `SPONSOR_SIGNUPS_PER_IP_PER_DAY`) and the secret
`SPONSOR_KEY`, the sponsor's wallet, which holds native USDC for the gas and Settlement's USDC for the credit (one
balance on Arc). `unbrowse-node chain deploy` prints the Settlement and delegate addresses to set. With no key, or a
contract unnamed, the terms say `enabled: false` and every write answers 503. `GET /sponsor/v1/node/<address>` says
whether a node signed up and is delegated, and what its budget has left. The old start grant's `/faucet/*` answers
410. One site sponsors one chain: the node refuses terms that don't name its own network's chain, delegate,
Settlement and registry (`sponsor::Terms::check`). The site's vars name Arc mainnet now, with Settlement and the
delegate empty, so it is off until mainnet is deployed. Turning it on, funding it and the Privy setting it needs are in
[OPERATIONS.md](OPERATIONS.md) §4.

**Topping up afterwards.**

- **Gas:** send native USDC to the node's address. On Arc testnet it comes free from Circle's faucet,
  https://faucet.circle.com (`arc::ARC_TESTNET.faucet`). A node with gas of its own pays its writes itself; the sponsor
  is only for writes it can't pay.
- **Deposit:** an owner who holds USDC deposits it (window Wallet, "Add to deposit"), and the node tops its deposit up
  from its wallet by itself while it is below `deposit_floor_usdc` (`chain::top_up`), never moving USDC it doesn't
  have and always keeping `gas_reserve_usdc` for gas. R9.21 has fees spend the credit first; the node doesn't yet
  (§7). Earnings come back to the wallet through `withdrawVested` and can be deposited again. Only a test USDC, on a
  devnet, is minted by its deployer (`chain::faucet`).
- **Not given at all:** the bond. It fills from withheld claims by itself, and listing needs none up front.

---

## 6. Decimals

Each token is counted in its own decimals. Settlement's USDC counts in what its deployment records
(`Deployment.usdc_decimals`, read from the token's `decimals()` when it is deployed and again when a node takes it):
6 for Arc's own USDC as an ERC-20, 18 for a devnet's test USDC. UNB counts in 18, and so does the native gas (Arc's gas
is USDC, 18 decimals at the native level). The helpers name their unit: `usdc_units` and `usdc_fee_units`, `usdc_f`
(or `Deployment::usdc_units`, `fee_units`, `usdc_f`), `unb_units` and `unb_f`, `gas_units` and `gas_f`. A sum turns
into units from the decimal it is written as, never by multiplying a float.

Rounding never goes past the owner's own setting. A fee rounds up, so a contributor is never paid less than it set. A
cap, a deposit, a withdrawal or the most the node pays for a fetch rounds down, so no more moves or is allowed than
the owner said. Receipt lines hold the fee as whole USDC as the chain said it, so a line's units are that fee's
exactly. A voucher's total is the sum of its lines' units, and a receipt file an 18-decimal devnet kept before decimals
were recorded makes the same lines it always did.

Both `arc-testnet.json` and `arc-mainnet.json` name Arc's USDC, `0x3600…0000`, under `existing.usdc`
(`unbrowse-node/app/networks/`; mainnet's address and decimals were read from its RPC). Neither file names a UNB. On
mainnet the bond is Unbrowse's own UNB, 18 decimals, and the operator names it on the deploying machine with
`UNBROWSE_ARC_MAINNET_UNB`, which overrides the network file's `existing.unb` (the general form is
`UNBROWSE_<NETWORK>_<USDC|UNB|POOL>`, `chain::network_file`). So
`unbrowse-node chain deploy` on mainnet, with that set, builds Settlement and a stand-in pool on Arc's USDC and
Unbrowse's UNB ([OPERATIONS.md](OPERATIONS.md) §3). Where no UNB is named, as on arc-testnet, it deploys the test
UNB. How much goes into the pool is set at deploy: `--pool <usdc> <unb>` seeds it with that much of each. A token
the network names comes from the deployer's own balance (on mainnet, both the USDC and the UNB); only a test token is
minted. A deploy beside a named token with no seed, or a seed the deployer doesn't hold, is refused before anything
is sent. A UNB that isn't 18 decimals is refused. Mainnet is not deployed yet.

What that means:

- On Arc, **gas, fees, deposits, claims, escrow and earnings are all the same USDC**: testnet USDC on arc-testnet, real
  money on arc-mainnet.
- A devnet keeps a test USDC of 18 decimals of its own; `UNBROWSE_DEVNET_USDC_DECIMALS=6` makes a new devnet's test
  USDC count as Arc's does.
- The fee token is fixed per deployment. A network with a deployment on a test USDC moves to Arc's only by a new one.

---

## 7. Known gaps

Found while measuring.

- **Withheld UNB is locked until the bond reaches its target.** With the price at 250,000 UNB and small fees, a
  contributor's withheld UNB can't be unbonded for a long time.
- **The claim model leaves out an earner's first claim.** Paying a wallet for the first time ever writes its storage
  fresh, about 170,000 gas more per wallet, once. The model doesn't count it, so the first claim to a new earner
  goes a little later than the share says; the write's own estimate still guards the gas (§2).
- **A claim's batch is one agent's lines for one epoch.** Lines of several agents, or of two epochs, are claimed in
  separate transactions, each paying the call's part. `claimBatch` takes different vouchers, so they could share one.
- **The node writes no credit lines yet.** Every receipt line the node writes is a paid line (`Receipt.credit` is
  always false where `chain::write_line` makes one), so a node's sign-up credit is granted but never spent, and a node
  with no deposit can't pay for another contributor's route (R9.21 says credit is spent before the deposit). The
  contract, the claim and the earnings views already handle credit lines.
- **A voucher's counts are the payer's own word.** The free-failure cap is judged by the `lines` and `passedLines`
  the payer's agent key signs, and the contract can't check them against the lines under the voucher's root. An agent
  that signs a high `passedLines` hides its failures and makes every one free. The spec leaves this to the off-chain
  estimates (Dawid–Skene and the τ gate); the Lean proofs don't cover the counts.
- **A free failure holds room it never spends.** A failed line keeps its fee's room under the key's cap for the epoch
  and the deposit until it is settled, so one past the cap can always be paid. A free one is never claimed, so it
  holds that room until its window closes: an agent whose calls fail often reaches its cap sooner.
- **The budget is charged after the fact.** A relay is let through when its estimate at the current price fits what is
  left, and charged what its receipt says, so the last relay can take the budget a little below zero. A relay that
  reverts on chain (its state changed after the simulation) is charged too.
- **One sponsor object serves every node.** Its checks and sends run one at a time, so many owners relaying at once
  queue behind one another. Waiting for blocks happens outside the queue.

---

## 8. How the numbers were measured

- **Settlement, the pool and the tokens:** `bash unbrowse-settlement/script/gas/settlement-gas.sh`. It starts a local
  Anvil, deploys the node's own embedded artifacts (`unbrowse-node/app/contracts/*.json`) in the order `chain::deploy_as`
  sends them, and sends each write in the shape the node sends it, printing the receipt's `gasUsed`. Claims are signed
  as the node signs them: one line, its own root, the agent key over `voucherDigest`. `USDC_DECIMALS=6` runs it on a
  test USDC of Arc's 6 decimals; every write then costs the same to within about 70 gas (shorter calldata), so the
  figures here hold for both. The deploy on Arc's USDC is the same run without the test USDC's deploy and mint.
- **The identity:** `bash unbrowse-settlement/script/gas/identity-gas.sh`. It starts a local Anvil that forks Arc
  testnet, so the real ERC-8004 IdentityRegistry's code runs, and sends the six writes `erc8004::ensure` and
  `erc8004::publish` make. It uses the node's registration file, percent-encoded as the node does it: 266 bytes to
  register, 425 with the endpoint, and three listen addresses. Every transaction goes to the local fork; the fork only
  reads the registry's code from Arc's RPC.
- **Claims as the node sends them:** `UNBROWSE_DEVNET_FORK=none cargo test -p unbrowse-node-app claim_gas --
  --ignored --nocapture` in `unbrowse-node`. It starts a devnet of its own and has the node claim 1 to 40 lines for an
  entry whose contributor's bond is short, each line naming a server, then 10 lines paying 10 such contributors, and
  prints each receipt's `gasUsed` beside the claim model (`chain::CLAIM_GAS`). It fails if any claim takes more than
  the model or the model is 15% or more above it.
- **Sponsored steps:** `bash unbrowse-settlement/script/gas/sponsored-gas.sh`. It starts a local Anvil at the Prague
  hardfork that forks Arc testnet, so the real ERC-8004 IdentityRegistry runs and mints to a delegated account. It
  deploys the node's embedded artifacts (Settlement on a 6-decimal test USDC, `UnbrowseAccount`), delegates a fresh key
  that is never given gas with a sponsor-sent type-4 transaction, grants it credit, and sends each of the node's writes
  twice: relayed (`execute` signed by the key, sent by the sponsor) and directly by a second fresh key, printing both
  receipts' `gasUsed`. Its claims spend the credit; the pool there holds no liquidity, so they swap nothing. Every
  transaction goes to the local fork only. The first listing relayed costs more than the direct one beside it because
  it was the epoch's first join, which writes a fresh slot; the other pairs differ by the relay's own cost alone. Two
  runs on 30 October 2026 differed by up to 36 gas on a few rows (the fresh keys and signatures change the calldata).
- **The node's own sponsored start:** `cargo test -p unbrowse-node-app a_node_with_no_gas_starts_through_the_sponsor
  -- --ignored --nocapture` in `unbrowse-node` runs a node with no gas through a stand-in sponsor on a local Anvil and
  prints what the sponsor paid; its figures are in [TESTING.md](TESTING.md) §3.
- **The fee credit's own cost:** it adds about 44 gas to every Settlement call (one more function to dispatch past) and
  2,175 to each claim (reading the payer's credit), and Settlement's deploy grew by 95,573 gas; the delegate's deploy
  is 662,757 (`settlement-gas.sh`). §2's other figures were measured before the credit and are low by that much.
- **The free-failure cap's own cost:** the claim rows of §2 and §4 and the deploy were measured with it on 31 October
  2026, by `claim_gas` and `settlement-gas.sh`; the other rows were measured before it.
- **The forge gas report:** `forge test --match-path 'test/lean/*' --gas-report` in `unbrowse-settlement`: 263 tests
  with the delegate's, the fee credit's and the 6-decimal runs, all passing. It gave each function's range (before the
  credit): `listEntry` 26,570–180,219, `claim` up to 2,373,765, `claimBatch` up
  to 4,070,364, `postBond` and `requestUnbond` up to about 2.8 million after a long quiet spell. The 64-line batch is
  `test_claimBatch_64LinesWithAServerFitWellUnderABlock`, which logs 4,345,767.
- **The gas price:** read-only `eth_gasPrice` (25 gwei) and `eth_feeHistory` (base fee 20 gwei in each of the last 20
  blocks) from Arc testnet's RPC on 30 October 2026. No transaction was sent to any live chain.

Gas used depends on the string lengths (domain, description, addresses) and on whether the storage was touched before.
The figures are for the shapes above; a long description or many addresses cost more.
