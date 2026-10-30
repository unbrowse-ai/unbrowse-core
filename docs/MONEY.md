# Money: where funds are needed and where they flow

What a node pays for, who signs it, what it costs, and where a fee goes once an agent pays it. Written for an owner
running a node and an operator running a network. Every gas figure here was measured, and the last section says how.

The contracts are [`unbrowse-settlement/src/lean/`](../unbrowse-settlement/src/lean): `LeanSettlement.sol`, the
stand-in pool `Pool.sol` and the test tokens. The node's side is [`unbrowse-node/app/src/`](../unbrowse-node/app/src):
`chain.rs` (every Settlement write), `erc8004.rs` (the identity), `listing.rs` (listing roots), `peers.rs` (joining
the network, holding) and `main.rs` (the owner commands and the background loop). The map of the whole system is
[ARCHITECTURE.md](ARCHITECTURE.md).

- [1. Three balances](#1-three-balances)
- [2. Every action that needs funds](#2-every-action-that-needs-funds)
- [3. Where money flows](#3-where-money-flows)
- [4. Sharing routes, and what a day of it costs](#4-sharing-routes-and-what-a-day-of-it-costs)
- [5. The start grant](#5-the-start-grant)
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
| **UNB** | the bond token named in the same deployment (`Deployment.unb`) | the one entry bond per wallet |

All three sit at one address: the node's own key, the root key (`chain::owner_signer`). The code calls it the
*owner* key because it signs as the node's owner. It is not the person's Privy wallet; that wallet only signs the link
in §5 and never pays for anything here.

On Arc, Settlement USDC *is* Arc's own USDC (§6): its ERC-20 interface at `0x3600…0000` reads and moves the native
balance, so the gas and the Settlement USDC in the wallet are one balance, and a deposit moves part of it into
Settlement. Fees are the same money as gas: testnet USDC on arc-testnet, real money on arc-mainnet. On a devnet the fee
token is a test USDC of the devnet's own, apart from the gas.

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
checks for 14,000,000 gas (`DEPLOY_GAS`), 0.70 USDC, before its first write.

Costs below are at **25 gwei**, the gas price Arc testnet reported on 30 October 2026 (base fee at its 20 gwei floor
plus a 5 gwei tip). 100,000 gas is 0.0025 USDC. "Measured" means a real transaction's `gasUsed` on local Anvil (§8).

### Identity and the peer network

| Action | Call | Gas (measured) | ≈ USDC | When |
|---|---|---:|---:|---|
| Register the identity | `IdentityRegistry.register(agentURI)` | 338,938 | 0.0085 | Node, by itself, the first time it joins the peer network (`erc8004::ensure`). Once per owner, ever |
| Record where it was registered | `setMetadata("unbrowse.registeredAt")` | 57,708 | 0.0014 | Node, right after registering |
| Publish the peer ID | `setMetadata("unbrowse.peerId")` | 103,066 | 0.0026 | Node, on joining (`erc8004::publish`) |
| Publish its addresses (3) | `setMetadata("unbrowse.addrs")` | 148,954 | 0.0037 | Node, on joining |
| Publish the client version | `setMetadata("unbrowse.version")` | 57,612 | 0.0014 | Node, on joining, and after each update |
| Publish the libp2p endpoint | `setAgentURI(uri)` | 191,743 | 0.0048 | Node, on joining |
| **First identity, all six** | | **898,021** | **0.0225** | |
| Addresses changed | `setMetadata("unbrowse.addrs")` + `setAgentURI` | 164,208 | 0.0041 | Node, checked every 30 s (`peers::RECHECK`); written only when they change |

A value already on chain isn't written again. A devnet that forks nothing has no registry and writes none of these.

### Listing

| Action | Call | Gas (measured) | ≈ USDC | When |
|---|---|---:|---:|---|
| Set the starting fee | `setFee(0.01)` | 45,380 | 0.0011 | Node, before the first listing, if the fee is zero (`main.rs` `list_route`, `STARTING_FEE`) |
| List the first route | `listEntry` (joins the network) | 182,951 | 0.0046 | `list_route`: the owner today; automatic sharing (§4) |
| List a later route | `listEntry` | 108,442 | 0.0027 | the same |
| Post the listing root | `postRoot(root)` | 46,653 | 0.0012 | Node, inside every `list_route` (`listing::publish`) |
| **First route listed** | setFee + listEntry + postRoot | **274,984** | **0.0069** | |
| **Each later route** | listEntry + postRoot | **155,095** | **0.0039** | |
| Delist | `delistEntry` | 26,588 | 0.0007 | Owner (`delist_route`) |
| List again after delisting | `listEntry` + `postRoot` | 114,873 | 0.0029 | Owner |
| Auto-reprice | `setFee(next)` | 28,292 | 0.0007 | Node, at most once an epoch, when auto pricing is on (the default) and a route is listed (`main.rs` `reprice`) |
| Set the fee by hand | `setFee` | 28,292–45,380 | ≤ 0.0011 | Owner (`set_pricing`) |
| Hold another's route | `holdRoute` | 46,208 | 0.0012 | Node, each minute, when `hold_routes` is on (off by default), up to `storage_gb ÷ 64 KB` routes (`peers::hold_tick`) |
| Release a hold | `releaseHold` | 24,783 | 0.0006 | Node, when `hold_routes` is turned off or light mode is on; owner (`hold_route`) |

Listing posts no bond up front (`listEntry` takes none). The first listing joins the network, which fixes the wallet's
bond base price (§3).

### Paying for others' routes

| Action | Call | Gas (measured) | ≈ USDC | Token | When |
|---|---|---:|---:|---|---|
| Allow Settlement to take USDC | `USDC.approve(max)` | 46,269 | 0.0012 | | Node, before the first deposit only (`chain::approve`) |
| Deposit | `deposit(amount)` | 83,130 first, 48,930 after | 0.0021 / 0.0012 | the amount, Settlement USDC | Owner (window Wallet, `deposit`) |
| Ask to withdraw | `requestWithdraw` | 70,363 | 0.0018 | | Owner; it waits 2 epochs (`WITHDRAW_DELAY`) |
| Withdraw | `withdraw` | 47,131 | 0.0012 | the amount comes back | Owner, 2 epochs later |
| Authorise an agent key | `authorizeAgent(key, cap, expiry)` | 70,072 new; up to 125,891 re-authorising | 0.0018 | | Owner, when making a key (window, or `unbrowse-node agent new`) |
| Revoke an agent key | `revokeAgent` | 31,466 | 0.0008 | | Owner (`agent_revoke`) |
| Claim one line, the first ever for its contributor and server | `claim` | 733,963 | 0.018 | the fee, from the deposit | Node, when the claim is due (below); the owner's "Claim now" (`claim_now`) at once |
| Claim one line, later | `claim` | 299,127 (a contributor short of its bond, one server) | 0.0075 | the fee | the same |
| Claim 10 lines in one batch | `claimBatch` | 780,960 (78,096 a line) | 0.020 (0.0020 a line) | the fees | the same |
| Claim 20 lines in one batch | `claimBatch` | 1,320,635 (66,032 a line) | 0.033 (0.0017 a line) | the fees | the same |
| Claim 40 lines in one batch | `claimBatch` | 2,415,230 (60,381 a line) | 0.060 (0.0015 a line) | the fees | the same; at most 40 a batch (`CLAIM_BATCH`) |
| Claim 10 lines paying 10 contributors, each short of its bond | `claimBatch` | 1,486,761 | 0.037 | the fees | the same |
| Claim lines this node served | `claim` / `claimBatch` | as above | | | Node, once the line's window is half over and its payer hasn't claimed it (`chain::claim_owed`) |

The fee itself never leaves the node as a transaction: an agent's paid fetch adds a line to its running voucher, and
the claim moves the fee from the deposit. A claim is expensive because it buys UNB through the pool: once for the
bond of each earner still short of its target, and once for the burn share (§3). It does each once however many lines
it carries, so a line in a batch costs a fifth of a claim of one. The payer's node sends the claims for its own agents'
lines, so **the payer pays the claim's gas**.

**When the node claims.** The claim model is `chain::CLAIM_GAS`: 100,000 gas a claim, 56,000 a line and 78,000 for each
wallet it pays (measured, §8). Each minute the node claims an agent's lines for an epoch once their gas, at the chain's
gas price, is at most a tenth of what they pay (`claim_gas_share` in Settings, 0.1), once they fill a batch of 40, and
whatever they pay on the first pass after their epoch ends (`chain::claim_due`). A finished epoch takes no more lines,
so waiting can't make its claim cheaper; claiming then leaves a whole epoch before the window closes. At the default
fee of 0.01 USDC a line never pays for its own claim, so a light day's lines go together just after the day ends. The
owner's "Claim now" sends every line at once. A serving node holds the lines naming it as a backstop: the payer's
claim pays them, and it claims them itself only once their window is half over (`chain::claim_owed`, `SERVED_WAIT`),
dropping each one the payer's claim already paid.

Claims count toward an earner's bond target when they are made (R6.22), and earnings vest for 14 epochs from the
claim. Waiting moves both: a line is claimed up to one epoch after it is signed (a served line the payer left, up to
an epoch and a half), so it starts vesting, counts toward its earner's target and shows in its contributor's demand
for auto pricing (`paid_since` reads claims) that much later. Batching never withholds less (R6.22).

### Earnings and the bond

| Action | Call | Gas (measured) | ≈ USDC | Token | When |
|---|---|---:|---:|---|---|
| Withdraw vested earnings | `withdrawVested` | 92,506 | 0.0023 | earnings, Settlement USDC | Owner (window Wallet, `withdraw_vested`) |
| Allow Settlement to take UNB | `UNB.approve(max)` | 46,269 | 0.0012 | | Node, before the first `postBond` only |
| Post UNB to the bond | `postBond(amount)` | 85,683 median; 264,206 measured | 0.0021–0.0066 | the amount, UNB | Owner (`post_bond`). Optional: the bond fills from claims by itself |
| Ask to unbond | `requestUnbond(amount)` | 95,128 | 0.0024 | | Owner; only bond above the target can leave |
| Unbond | `unbond` | 43,210 | 0.0011 | the amount comes back | Owner, 30 epochs later |
| Pay a domain's escrow | `claimEscrow(domain)` | 53,080 | 0.0013 | the escrow, Settlement USDC | Anyone, once the domain is bound |

Every write that reads the bond price first closes the epochs since the last write (`_accrue`), up to 120 of them. On
a quiet network the first write of an epoch pays for that: the forge tests' dearest `postBond` and `requestUnbond` ran
to about 2.8 million gas after a long quiet spell.

### The operator's actions

| Action | Call | Gas (measured) | ≈ USDC | When |
|---|---|---:|---:|---|
| Deploy a network's contracts | on Arc: test UNB, the pool, mint UNB, approve both, seed the pool from the deployer's USDC, Settlement on Arc's USDC (`chain::deploy_as`) | 7,312,341 | 0.183 | Operator, once per network, by hand (`unbrowse-node chain deploy --pool <usdc> <unb>`) |
| Deploy a devnet's contracts | test USDC too, both tokens minted for the seed | 7,968,964 | 0.199 | The devnet, by itself, when it starts |
| Name another pool | `setPool(pool)` | 32,656 | 0.0008 | The platform address only (the deployer) |
| Deploy a replacement stand-in pool | `new UnbPool` | 1,241,575 | 0.031 | Operator |
| Add liquidity (first) | `addLiquidity` | 200,046 | 0.0050 | Anyone; the deploy seeds the pool with what `--pool <usdc> <unb>` names, the USDC from the deployer's own (never assumed beside Arc's USDC), and a devnet with 1,000,000 of each |
| Add liquidity (later) | `addLiquidity` | 103,363 | 0.0026 | Anyone |
| Remove liquidity | `removeLiquidity` | 76,223 | 0.0019 | A share holder |
| Bind a domain to its owner | `bindDomain` | 56,647 | 0.0014 | The admin (the deployer); devnet only by design (DNSSEC replaces it) |
| Mint test tokens | `faucet(to, amount)` | 36,122–70,366 | | Only the token's owner: the devnet's deployer, or whoever deployed it on a live network (`chain::faucet`) |

---

## 3. Where money flows

```mermaid
flowchart TB
    owner["Node's key<br/>(Settlement USDC)"] -->|deposit| dep["Deposit in Settlement<br/>(the payer's balance)"]
    owner -->|authorizeAgent: cap per epoch, expiry| key["Agent key"]
    key -->|"signs a receipt line per paid fetch<br/>and a running voucher (off chain)"| line["Voucher + line<br/>(fee, entry, servers)"]
    line -->|"claim / claimBatch<br/>(sent by the payer's node once worth its gas,<br/>or just after the epoch ends)"| split{"split of the fee"}
    dep -. the fee is drawn from .-> split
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
    bond -->|"requestUnbond above target,<br/>then unbond after 30 epochs"| wallet
    escrow -->|"claimEscrow, once bound"| site["The domain's owner"]
    burn -->|"buys UNB through the pool"| gone["UNB burned<br/>(or USDC to 0x…dEaD if no swap)"]
```

**Deposit and vouchers.** The node's key deposits Settlement USDC (`deposit`) and authorises each agent key with a
cap per epoch and an expiry (`authorizeAgent`). An epoch is 24 hours (`EPOCH`, `epochLength`). Each paid fetch adds a
receipt line to the agent's running voucher: the entry, the fee, and the node that served the body. Before the site is
called, the node checks the line fits under the key's cap and the deposit (`chain::reserve`). A voucher for epoch `e`
can be claimed in `e` and `e + 1` (`CLAIM_WINDOW`). A withdrawal waits two epochs, so every voucher's window closes
before the payer can leave.

**The claim and the split** (`_claim`, `LeanSettlement.sol`). Anyone may send a claim; it pays whom the line names, never
the sender. Each fee splits:

- **55% to the contributor**, the wallet that listed the entry.
- **30% to the website's escrow**, kept per domain in its canonical form. It is paid by `claimEscrow` to the owner bound
  to that domain or its nearest bound parent. Only the admin binds domains today (`bindDomain`, devnet by design).
  Until a domain is bound, its escrow stays in the contract. Unbonding has nothing to do with escrow; nothing expires it.
- **5% to the platform**, sent at once to the platform address (the deployer, on a node's own deploy).
- **5% to the servers** the line names, split equally among the distinct ones. A server that is the payer, the agent,
  or any key the payer has authorised is paid nothing, so a payer can't name itself to win the share back. Holding a
  route on chain (`holdRoute`) is not needed to be paid.
- **The rest is burned**: the 5% burn share, the servers' share when none qualifies, and rounding dust, so the five
  parts always sum to the fee. It buys UNB through the pool, and the UNB is burned (UNB can burn its own). When the
  swap can't be made, the USDC itself goes to `0x…dEaD`.

**The contributor's and servers' shares** go through the same steps (`_withhold`, `_vest`):

1. **Withholding into the bond.** Each wallet has one entry bond in UNB. Its target is at least its base price, the
   network's join price when it first listed, folded down to the lowest epoch close since. The price opens at 250,000
   UNB and never falls below 50,000 (`BOND_OPEN`, `BOND_FLOOR`). While a wallet's bond is short of its target, up to
   half of each claim is swapped for UNB through the pool and added to the bond, never more than the shortfall costs.
   A swap that would move the pool more than 1% isn't made; the claim is then paid in full and an event says why.
2. **Vesting.** The rest vests for 14 epochs (`VEST_EPOCHS`). Until then a fraud proof could claw it back.
3. **Withdrawing.** `withdrawVested` pays every vested claim out in Settlement USDC.

**Unbonding.** Only bond above the target can leave. `requestUnbond` starts it, and `unbond` pays it out 30 epochs
later (`UNBOND`, longer than vesting, so a late fraud still finds the bond). A wallet still short of its target can't
withdraw any of it. Delisting releases nothing: the one bond stands behind every entry.

**What the node pays by itself, and what the owner sets.**

| By itself | Bounded by | The owner sets it with |
|---|---|---|
| Another contributor's fee for a route body | `max_fetch_usdc`, 0.05 USDC a fetch by default; a dearer route is passed over. A body already paid for is reused with no new payment | Settings, or `unbrowse-node max-fetch <usdc>` (0 pays for nothing) |
| An agent's fees in an epoch | the key's cap (`capPerEpoch`), and its expiry | When making the key: the window starts at 100 an epoch and 30 days; `agent new <name> [cap] [days]` at 10 and 30 |
| All fees together | the deposit | `deposit`, `request_withdraw` |
| Its own fee | auto pricing: up a tenth after a busier epoch, down after a quieter one, between floor 0.0001 and ceiling 1.0 USDC | `set_pricing` (fee, auto, floor, ceiling) |
| Gas for identity writes, claims, repricing, holds, automatic listing | what the node holds; each write is sent only if the node can pay its own estimate, and a deposit always leaves the gas for a full claim batch (§2) | Topping up gas (§5); when the node claims (`claim_gas_share`) |

**The currencies are fixed per deployment.** Fees are USDC and the bond is UNB (spec §41). The contract holds both
tokens as `immutable`: a deployment never changes them, so a bond held in one UNB is never owed in another. The pool
is the one place the two meet. It is replaceable: the platform names another with `setPool`, which accepts only a pool
of this contract's own USDC and UNB. Settlement never leaves a balance approved to a pool, so a new pool reaches no
bond.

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
| Before: each line claimed within a minute | 20 claims of one line | 5,982,540 | 0.150 | 75% |
| Now: one claim after the day ends | 1 claim of 20 lines | 1,320,635 | 0.033 | 17% |
| Now, the lines paying 20 different contributors | 1 claim of 20 lines | about 2,858,000 | 0.071 | 36% |

The first two rows are measured, one contributor short of its bond and one server; the third is the claim model's.
The gas per line falls from 299,127 to 66,032.

---

## 5. The start grant

A new owner on a live network holds no gas, so the node can't register its identity, list, or claim. The start grant
pays the minimum to begin, once, through the site's existing sign-in:

1. The node is on a live chain, can't pay gas, and has a site built in (`UNBROWSE_SITE`, a build-time default that can
   still be set at run time). Its welcome screen's "Get started", or `unbrowse-node start-funds`, opens
   `{site}/link/#node=<node address>&nonce=<nonce>&grant=<chain id>`. The part after `#` never reaches a server log.
2. The owner signs in with Privy at **unbrowse.ai/link**. Their Privy wallet signs the link naming the node's address,
   and the page hands that signature back to the node through the site's relay, as linking does today.
3. Because `grant` is set, the page then asks the landing worker's `POST /faucet/v1/grant` to fund the node. The worker
   checks the Privy access token, the identity token (the owner wallet must be one of that user's), and the link
   signature, in that order. Then it records the grant: **one per Privy user, one per node address and one per owner
   wallet, ever**, with a per-IP rate limit and a daily cap on the total paid.
4. The worker pays the **node's address**, the key that signs the node's writes: one amount of native Arc USDC, which
   is the node's gas and, since Settlement runs on Arc's USDC, its deposit too. The page shows what was sent, or why
   not. The node never sees the Privy tokens.
5. The node waits a bounded time for the gas to arrive, then carries on with whatever was waiting on it: the identity,
   then listing.

The amounts, the chain, the RPC and the token are configuration in the worker (`vars`), never constants in the node.
`GET {site}/faucet/v1/terms` says what they are. With no faucet key set, the worker answers 503 and `enabled: false`.

**What it covers.** The grant arrives in the node's wallet, not in Settlement: `deposit` credits whoever sends it, so
the node moves the deposit's share in by itself (`chain::top_up`), an approve and a deposit counted below. The minimum
to start, from the measurements in §2:

| Start | Gas |
|---|---:|
| Identity: register and the five metadata writes | 898,021 |
| One agent key authorised | 70,072 |
| Approve and deposit the grant's USDC | 129,399 |
| Five routes listed, a day at the `used` cap (the first 274,984, four at 155,095) | 895,364 |
| Ten lines in one claim, the first for its earners (733,963 for one line, 54,260 for each more) | 1,222,303 |
| Two address changes republished | 328,416 |
| Three auto-reprices | 84,876 |
| **Total** | **3,628,451** |

At 25 gwei that is 0.091 USDC. On top of it the node keeps the gas for a full claim batch, 0.125 USDC (§2), so the
least that works is **0.22 USDC of gas**.

**Proposed terms.**

- **`gas_usdc` = 0.25.** It covers the start above with about 15% to spare for a busier gas price or more address
  changes. Spent at 25 gwei, it leaves the node 0.16 USDC, more than the 0.125 a full claim batch needs: the start
  plus a few days of `used` sharing and claims.
- **`deposit_usdc` = 0.50.** That is 50 fetches at the suggested fee (`STARTING_FEE`, 0.01 USDC), or 10 at the
  default most the node pays for one (`max_fetch_usdc`, 0.05). Each body is paid for once and then reused for free, so
  it covers the agent's first sites.

**One currency.** On Arc, gas and Settlement's USDC are one balance: Settlement runs on Arc's own USDC (§6). So the
faucet sends the grant as one native amount, 0.75 USDC, with no separate token (`FAUCET_TOKEN` left empty). The node moves its deposit share into Settlement by itself (`chain::top_up`, up to
`deposit_floor_usdc`, 0.5) and always keeps `gas_reserve_usdc` (0.25) in the wallet for gas. Only on a chain whose
Settlement USDC is a separate token does the faucet send the deposit in that token. There is no UNB in the grant: no
start-up action needs UNB, and the bond fills from withheld claims.

Both amounts are configuration. Raise `gas_usdc` with the gas price: the cost scales with it, and so does the reserve.

**Topping up afterwards.**

- **Gas:** send native USDC to the node's address. On Arc testnet it comes free from Circle's faucet,
  https://faucet.circle.com (`arc::ARC_TESTNET.faucet`). When gas runs short the node says how much it has, about how
  much a write needs, and where to get more.
- **Deposit:** the node tops its deposit up from its wallet by itself while it is below `deposit_floor_usdc`; the
  owner can also move more in (window Wallet, "Add to deposit").
  Earnings come back to the wallet through `withdrawVested` and can be deposited again. On Arc the deposit's USDC is
  the gas's, so it comes from the same faucet; a deposit never takes the gas the node keeps for its writes
  (`chain::deposit`). Only a test USDC, on a devnet, is minted by its deployer (`chain::faucet`).
- **Not paid for by the grant:** the bond. It fills from withheld claims by itself, and listing needs none up front.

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
(`unbrowse-node/app/networks/`; mainnet's address and decimals were read from its RPC). So `unbrowse-node chain
deploy` builds Settlement on it, with the test UNB and a stand-in pool beside it. How much goes into the pool is set
at deploy: `--pool <usdc> <unb>` seeds it with that much of each, the USDC from the deployer's own balance and the
UNB minted. A deploy beside Arc's USDC with no seed, or a seed the deployer doesn't hold, is refused before anything
is sent. A UNB that isn't 18 decimals is refused.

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
- **The forge gas report:** `forge test --match-path 'test/lean/*' --gas-report` in `unbrowse-settlement`: 126 tests,
  all passing. It gives each function's range: `listEntry` 26,570–180,219, `claim` up to 2,373,765, `claimBatch` up
  to 4,070,364, `postBond` and `requestUnbond` up to about 2.8 million after a long quiet spell. The 64-line batch is
  `test_claimBatch_64LinesWithAServerFitWellUnderABlock`, which logs 4,345,767.
- **The gas price:** read-only `eth_gasPrice` (25 gwei) and `eth_feeHistory` (base fee 20 gwei in each of the last 20
  blocks) from Arc testnet's RPC on 30 October 2026. No transaction was sent to any live chain.

Gas used depends on the string lengths (domain, description, addresses) and on whether the storage was touched before.
The figures are for the shapes above; a long description or many addresses cost more.
