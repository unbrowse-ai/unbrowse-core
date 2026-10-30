# From install to first earnings

What a new owner does, and what the node does for them, from installing it to the first fee one of their routes
earns. Written for an owner, with the code named so an engineer can follow each step. Installing is in the root
[README](../README.md#install); what each step costs is [MONEY.md](MONEY.md); the commands are [CLI.md](CLI.md).

- [1. Install and start](#1-install-and-start)
- [2. Sign in and link your wallet](#2-sign-in-and-link-your-wallet)
- [3. The sponsored start](#3-the-sponsored-start)
- [4. First routes, first listing, first earnings](#4-first-routes-first-listing-first-earnings)
- [5. When you need your own USDC](#5-when-you-need-your-own-usdc)

```mermaid
sequenceDiagram
    autonumber
    participant O as Owner
    participant N as Node
    participant W as Site /link page
    participant Sp as Site sponsor
    participant Ch as Arc

    O->>N: install, start
    Note over N: makes the root key and its address, joins nothing yet on a live chain with no gas
    O->>N: Get started, or unbrowse-node start-funds
    N->>W: open /link/#node=(address)&nonce=(nonce)&sponsor=(chain id)
    O->>W: sign in with Privy, the wallet signs the link
    W->>W: relay holds the signature under the nonce
    N->>W: GET /relay/(nonce), checks the signature, keeps the link
    W->>Sp: POST /sponsor/v1/signup with the Privy tokens and the link
    N->>Sp: GET /sponsor/v1/terms, POST /delegate with a 7702 authorization
    Sp->>Ch: type-4 transaction, the node's key now points at UnbrowseAccount
    N->>Sp: relay 1, register; relay 2, its metadata in one batch
    Sp->>Ch: execute(calls) at the node's address, the sponsor's gas
    O->>N: sends 5 USDC of their own, and a little gas
    N->>Sp: relay 3, approve and deposit the 5 USDC, kept as its call deposit
    N->>Sp: POST /sponsor/v1/credit
    Sp->>Ch: grantCredit(node, 0.10 USDC), once the chain shows the deposit
    Note over N,Ch: every later write is the node's own gas; trial credit pays the first fees, and listed routes earn
```

---

## 1. Install and start

Install a release (`npm install -g unbrowse`, the Mac disk image, or the Linux and Windows archives: the root
[README](../README.md#install)), then open the window (`unbrowse app`) or run the node alone (`unbrowse start`, which
is `unbrowse-node`). The first start makes the **root key** and keeps it in the system's keystore, or in
`~/.unbrowse/root.key` on a machine with no desktop session ([ARCHITECTURE.md §6](ARCHITECTURE.md#6-keys-and-the-vault)).

The root key's address is **the node's address**. It signs every write the node makes and pays their gas, and it
holds the node's Settlement roles: its deposit, its fee credit, its listings, its earnings. It is not your Privy
wallet (§2).

Which chain a fresh install runs on is set when the release is built (`UNBROWSE_DEFAULT_CHAIN`, `build_config.rs`): a
plain build runs on its own devnet, which pays its own gas and needs none of this page's money steps. A node that has
run before stays on its chain; `unbrowse-node chain <name>` moves it.

**Seeing and copying the node's address.**

| Where | How |
|---|---|
| A shell | `unbrowse-node wallet` prints the address, the linked owner wallet, the network and the gas the address holds there, and where to get gas when it's short. `unbrowse-node wallet address` prints the address alone, to pipe. `--copy` on either puts it on the clipboard with `pbcopy`, `wl-copy` or `xclip`, or `clip` (`main.rs` `wallet_cli`, `copy_to_clipboard`). Both read the key store, so they work with no node running, and print nothing secret |
| The web window | the sidebar, under the node's name (`app/ui/src/App.tsx`); the Wallet's Identity panel, with the linked owner (`screens/Wallet.tsx`); the sponsored start on Welcome (`screens/Welcome.tsx`). Each has a copy button (`parts/Address.tsx`) |
| The native window | the sidebar, shortened, with Copy address (`window/src/shell.zig`, `wallet.zig` `shortAddress`); the Wallet's Identity panel (`wallet.zig` `identity`); the Sponsored start panel on the overview (`overview.zig` `nodeAddress`) |

Both windows read it from the `identity` owner command, not the chain, so it shows while Settlement isn't deployed.

---

## 2. Sign in and link your wallet

The owner signs in with Privy at the site's `/link` page, in their own browser, and the wallet Privy keeps for them
signs one message naming the node (`app/src/link.rs`):

```
Unbrowse: link this node to my wallet.

Node: <node address, lowercase>
Owner: <owner wallet, lowercase>
Nonce: <32 hex characters the node drew>
```

1. The node draws a nonce and opens `{site}/link/#node=<address>&nonce=<nonce>`, adding `&sponsor=<chain id>` when it
   is on a live chain and can't pay its gas (`link::start`, `link::page`). Everything is in the fragment, which never
   reaches a server's log. The site is the first that answers of `UNBROWSE_SITE` at run time, the one the build named,
   then `https://unbrowse.ai` and `https://unbrowse.si` (`link::sites`).
2. The page signs, and puts the signature in the site's relay under the nonce, held for 15 minutes, first write wins.
3. The node polls `GET {site}/relay/<nonce>` every 2 seconds for up to 15 minutes, checks the signature recovers to
   the owner it names, and keeps the link in `~/.unbrowse/owner.json` (`link::collect`). A link signed for another key
   (a restored or replaced root key) doesn't load.

The node holds a signature, never a key: the wallet stays the owner's. `unlink` forgets the signature; signing in
again links again.

**What the link is for.**

- **The sponsored start** (§3) is signed up for with it: one per Privy user, one per owner wallet.
- **Your telemetry account.** While telemetry is on, a linked node tells the site `node_started`, `owner_linked` and
  `owner_unlinked`, each signed by the node's key and carrying the owner's link, so the site counts only events a
  node really sent, under the wallet that owns it (`link::tell`, `{site}/t`). The wallet is your account with
  Unbrowse, in place of an API key. These events name the node's address and your wallet, never a site, route or
  input. A node with no link sends none. [PRIVACY.md](../PRIVACY.md) says the same.

**Where to sign in.** The web window: Welcome ("Sign in with Privy") and Settings, "Your wallet". The native window
and a shell offer it as part of the sponsored start only (Overview's "Get started", `unbrowse-node start-funds`), so
on a devnet or a node with gas they have no way to link yet.

---

## 3. The sponsored start

On a live chain a new node's key holds no gas, and a new owner is never sent USDC to spend as they like. The protocol
spec gives a new identity two things (R9.20 to R9.23, `app/src/sponsor.rs`; the sponsor is the site's worker,
`{site}/sponsor`):

- **The gas of its first three writes**: registering its node, setting its on-chain metadata, and its first deposit.
  Each is one relayed batch. After those the node pays its own gas for everything.
- **$0.10 of trial credit** in Settlement, once you have funded the node's **$5.00 eligibility deposit** yourself.
  That deposit is your own money and stays the node's call deposit, what your agents' fetches are paid from; you can
  withdraw it like any deposit. The credit pays only route fees, and a fetch it pays pays nobody, so the node serving
  it may decline it.

So getting started is: sign up (no money), let the node register and say where it is on the sponsor's gas, send the
node's address **5 USDC of your own plus a little for gas** (`funding` says how much, `fund_usdc`; on Arc the gas is
USDC too), and the node deposits the 5 and asks for its credit by itself. The amounts are the landing site's
`CREDIT_USDC` and `DEPOSIT_USDC` (`wrangler.jsonc`); what the start costs the sponsor is in
[MONEY.md §5](MONEY.md#5-sponsored-start).

**Signing up.** When the link page was opened with `sponsor=`, it posts `POST /sponsor/v1/signup` once the link is
signed, with the owner's Privy access token and identity token. The worker checks the access token, that the identity
token lists the owner wallet, and the link signature, then takes the signup: **once per Privy user, per node address
and per owner wallet, ever**, a few a day from one caller address. It sends nothing. The node never sees the Privy
tokens.

**Delegating: EIP-7702 to `UnbrowseAccount`.** Arc includes EIP-7702, so the node's own key delegates to a small
contract, `UnbrowseAccount`, deployed once per network beside Settlement. There is no ERC-4337, no bundler and no
paymaster. After the link (`link::start`), the node:

1. reads `GET /sponsor/v1/terms` and refuses terms that name any chain, delegate, Settlement, registry or USDC other
   than its network file's (`Terms::check`);
2. signs a 7702 authorization for that delegate at its key's current nonce and posts it to `/sponsor/v1/delegate`,
   asking again until the sponsor takes it;
3. waits up to 10 minutes in all for the chain to show its code as `0xef0100 ‖ delegate` (`sponsor::delegate`,
   `FUNDS_WAIT`), then wakes everything that waited on gas (`link::FUNDED`, `autolist::retry_now`).

The key keeps its address, so its ERC-8004 identity, its Settlement roles and every receipt it signed are unchanged.
Setting the key up isn't one of the three writes; the sponsor pays for it once.

**The three writes.** In the write layer, as each write is sent (`rpc::mined!`, `rpc::batch`), the node asks whether
it is one of the three the sponsor still owes it (`sponsor::offer`): a registration (`erc8004::ensure`), its metadata
(`erc8004::publish`: the registering block's pointer, its peer ID, addresses and version, and its registration file,
in one batch), or its first deposit (`chain::deposit`: the approval and the deposit, in one batch). Those go to the
sponsor whether or not the node could pay. The node signs an EIP-712 `Execute(Call[] calls, uint256 nonce, uint256
deadline)` at the account's nonce, good for 10 minutes, and posts it to `/sponsor/v1/relay`. The sponsor reads the
batch as one of the three, refuses a kind it already paid, simulates it, checks it against the day's caps, and sends
`execute` to the node's own address. The node counts the write as made only once the receipt shows its own batch ran
there (the account's `Executed(nonce)` event). No code that makes a write knows whether it was sponsored.

**The allowlist.** The sponsor pays only calls with no value, as part of one of the three writes: on the ERC-8004
IdentityRegistry `register`, `setMetadata`, `setAgentURI`; on Settlement's USDC `approve` of Settlement; on Settlement
`deposit`. `GET /sponsor/v1/terms` lists them as `{to, selector, name}`; the selectors are in
[MONEY.md §5](MONEY.md#5-sponsored-start).

**After the three.** Every other write is the node's own gas: listing, pricing, agent keys, claims, holds,
republishing its addresses, a second deposit, withdrawing, the bond. The node refuses one it can't pay itself, saying
where to get gas and that its sponsored writes are used, without asking the sponsor. A write sent and refused by the
sponsor (402 that write is used or costs more than one write may, 403 not one of the three, 409 a nonce or a deadline,
which the node signs again once) is sent by the node itself when it can pay.

**The deposit and the credit.** While the sponsor still owes the node credit, the node's background pass deposits the
eligibility deposit whole, once the wallet holds all of it and the gas it keeps, and no less (`main.rs` `top_up`,
`chain::top_up`): a smaller first deposit would earn nothing. Then it asks `POST /sponsor/v1/credit`
(`sponsor::credit_tick`); the sponsor reads the registry and Settlement itself, and grants the credit, or says why not
(no identity yet, the deposit short, the day's credit given out), and the node asks again ten minutes later.

**Where you stand.** `unbrowse-node start-funds` says it, and signs up when the node isn't set up yet: it opens the
page and waits up to 30 minutes for the link and the delegation (`main.rs` `start_funds_cli`). The `funding` owner
command answers the same for the windows: whether the key can pay, the writes left, the deposit made and to make,
how much to send, the credit offered, owed and held, and why the sponsor last refused. The web window's Welcome shows
it as three steps: the sponsored start, your deposit, the trial credit. The sponsor's own view is
`GET /sponsor/v1/node/<address>`.

**Not live yet.** Neither Arc network file names a deployment yet (`unbrowse-node/app/networks/arc-testnet.json`,
`arc-mainnet.json`: `"deployment": null`), so a live node has no Settlement to list or claim on, and the sponsor stays
off until the operator deploys and sets its contracts ([OPERATIONS.md](OPERATIONS.md)).

---

## 4. First routes, first listing, first earnings

1. **Connect an agent.** `unbrowse-node agent new <name>` makes an agent key and authorises it to pay
   (`authorizeAgent`, the node's own gas), or the window's Wallet, "New agent key". `unb connect` registers agent 0 with Claude
   Code. [CLI.md](CLI.md#agent).
2. **Learn routes.** The agent says what it wants with `unbrowse_do` and a page that does it; the node learns the
   route once and calls it after that ([ARCHITECTURE.md §3](ARCHITECTURE.md#3-the-pipeline-browse-once-call-forever)).
3. **Pay for others' routes.** When another node lists a route for the page's site, the node fetches its body and pays
   its fee by itself, up to `max_fetch_usdc` (0.05 USDC). Trial credit pays the first fees, and pays the server nothing
   ([SHARING.md §3](SHARING.md#3-how-a-caller-finds-pays-for-keeps-and-runs-a-body)).
4. **Join the network.** On the sponsor's gas the first time, the node registers its ERC-8004 identity once, publishes
   where it is, and joins ([NETWORK.md](NETWORK.md)).
5. **List.** In the default `used` mode a route is listed once your agents have used it successfully on 3 days or 5
   times, at most 5 a day; the first listing sets the node's fee to 0.01 USDC
   ([SHARING.md §4](SHARING.md#4-automatic-sharing)).
6. **Earn.** Another node's agent fetches your body and its use passes. Its node claims the line once a claim is worth
   its gas, and always just after the epoch ends ([MONEY.md §2](MONEY.md#2-every-action-that-needs-funds)), and the
   fee splits: 55% to you as contributor, 5% to
   the node that served the body, which is you when you served it. Your share first fills your UNB bond toward its
   target (up to half of each claim), the rest vests for 14 epochs, then `withdrawVested` (the node's own gas) pays it to the
   node's address ([MONEY.md §3](MONEY.md#3-where-money-flows)).

---

## 5. When you need your own USDC

| When | What to do |
|---|---|
| Its three sponsored writes are made | Send native USDC to the node's address (`unbrowse-node wallet address --copy`). On Arc testnet it is free from Circle's faucet, https://faucet.circle.com (`arc::ARC_TESTNET.faucet`); on Arc mainnet it is real USDC. Every write after the three (listing, agent keys, claims, holds, withdrawals, the bond) is paid from it |
| The trial credit | Send the node 5 USDC of your own plus a little gas (`funding`'s `fund_usdc`): it deposits the 5 whole as its call deposit, which stays yours, and then gets 0.10 USDC of trial credit (§3) |
| The credit is spent and agents keep paying fees | Hold Settlement's USDC at the node's address. While the credit and the deposit together are below `deposit_floor_usdc` (0.5), the node moves it into the deposit itself, once a pass, always leaving `gas_reserve_usdc` (0.25) for gas (`main.rs` `top_up`, `chain::top_up`). Or deposit by hand: Wallet, "Add to deposit" |
| You want the earnings | `withdrawVested` once they vest, in the window's Wallet |
| You didn't get the sponsored start | `unbrowse-node start-funds` says why. Each Privy user, node and owner wallet signs up once ever |

On Arc the gas and Settlement's USDC are one balance at `0x3600…0000`, so the same USDC pays both
([MONEY.md §1](MONEY.md#1-three-balances)). On a devnet nothing here applies: it tops up its own gas and its faucet
mints test tokens.
