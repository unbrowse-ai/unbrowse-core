# From install to first earnings

What a new owner does, and what the node does for them, from installing it to the first fee one of their routes
earns. Written for an owner, with the code named so an engineer can follow each step. Installing is in the root
[README](../README.md#install); what each step costs is [MONEY.md](MONEY.md); the commands are [CLI.md](CLI.md).

**Three steps, each only when the owner wants it** (spec §75, R1.35):

1. **Local, with no account.** The node learns routes from the owner's browsing and their agents call them through
   the CLI, SDK and MCP. It joins no network, pays for nothing and lists nothing (`health::LOCAL`), and needs no
   account, no balance and no UNB points. Its first agent key is made for it on its first run (`agents::ensure_first`),
   so `unbrowse connect` works at once: `npm i -g unbrowse && unbrowse connect` on a fresh machine.
2. **Signed in, to use the network** (§2). From the sign-in on, the node joins the peer network, registers itself
   once, sets up its agents' keys with their daily limits and renews them (`agents::keep_granted`), and lists the
   routes it learns from then on by default, after showing the owner which (`share_status`). Routes learned before the
   sign-in stay on the node for good. The owner never names, sees or registers an identity or a key; the window keeps
   them under Advanced. Cash out sends earnings to your account.
3. **Verifying, switched on.** "Earn from routes I use" (Settings, `auto_stake_unb`) is the one switch, because it
   puts part of the security hold at risk. It starts at a budget of 0: turning it on asks the owner for one, and the
   node never picks it (spec §76.1 item 3).

The web window's **Welcome** takes a new owner through the start in three steps: 1. Your node is ready. 2. Sign in
with email or Google. 3. Add $X to start.

- [1. Install and start](#1-install-and-start)
- [2. Sign in and link your wallet](#2-sign-in-and-link-your-wallet)
- [3. Paying your own way](#3-paying-your-own-way)
- [4. First routes, first listing, first earnings](#4-first-routes-first-listing-first-earnings)
- [5. When you need to add funds](#5-when-you-need-to-add-funds)

```mermaid
sequenceDiagram
    autonumber
    participant O as Owner
    participant N as Node
    participant W as Site sign-in and Add funds pages
    participant Ch as Network (Arc)

    O->>N: install, start
    Note over N: makes the root key and agent 0, learns and calls routes locally, pays for nothing
    O->>N: Sign in (window), or unbrowse-node sign-in
    N->>W: open /link/#node=(address)&nonce=(nonce)
    O->>W: sign in with email or Google, which signs the link
    W->>W: relay holds the signature under the nonce
    N->>W: GET /relay/(nonce), checks the signature, keeps the link
    O->>W: Add funds on /fund (card, Apple Pay, bank, or USDC)
    W->>Ch: the money lands at the node's address
    N->>Ch: registers itself once, from the first top-up
    N->>Ch: sets up its agent keys (authorizeAgent)
    Note over N,Ch: every fee is paid from the node's balance, and listed routes earn
```

---

## 1. Install and start

Install a release (`npm install -g unbrowse`, the Mac disk image, or the Linux and Windows archives: the root
[README](../README.md#install)), then open the window (`unbrowse app`) or run the node alone (`unbrowse start`, which
is `unbrowse-node`). The first start makes the **root key** and keeps it in the system's keystore, or in
`~/.unbrowse/root.key` on a machine with no desktop session ([ARCHITECTURE.md §6](ARCHITECTURE.md#6-keys-and-the-vault)).

The root key's address is **the node's address**. It signs everything the node does on the network and pays the
network fees, and it holds the node's balance, its listings and its earnings. It is not your account (§2).

A release runs on Arc testnet unless the repository's variable names another (`UNBROWSE_DEFAULT_CHAIN`,
`build_config.rs`, `.github/workflows/release.yml`). A plain build from source runs in **test mode**, on its own
local devnet, which pays its own fees and needs none of this page's money steps. A node that has run before stays on
its network; `unbrowse-node chain <name>` moves it.

**Seeing and copying the node's address.** The main path never needs it: Add funds sends money to the right place by
itself. When you want it anyway:

| Where | How |
|---|---|
| A shell | `unbrowse-node wallet` prints the address, your linked account, the network and what the address holds there, and how to add more when it's short. `unbrowse-node wallet address` prints the address alone, to pipe. `--copy` on either puts it on the clipboard with `pbcopy`, `wl-copy` or `xclip`, or `clip` (`main.rs` `wallet_cli`, `copy_to_clipboard`). Both read the key store, so they work with no node running, and print nothing secret |
| The web window | Money, Advanced: the Identity panel, with your linked account (`screens/Money.tsx`). It has a copy button (`parts/Address.tsx`) |
| The native window | the sidebar, shortened, with Copy address (`window/src/shell.zig`, `wallet.zig` `shortAddress`); Money's Identity panel (`wallet.zig` `identity`) |

Both windows read it from the `identity` owner command, not the network, so it shows while payments aren't open.

---

## 2. Sign in and link your wallet

The owner signs in with email or Google at the site's `/link` page, in their own browser, and that links the node to
their account: the account signs one message naming the node (`app/src/link.rs`).

1. The node draws a nonce and opens `{site}/link/#node=<address>&nonce=<nonce>` (`link::start`, `link::page`).
   Everything is in the fragment, which never reaches a server's log. The site is the first that answers of
   `UNBROWSE_SITE` at run time, the one the build named, then `https://unbrowse.ai` and `https://unbrowse.si`
   (`link::sites`).
2. The page signs, and puts the signature in the site's relay under the nonce, held for 15 minutes, first write wins.
3. The node polls `GET {site}/relay/<nonce>` every 2 seconds for up to 15 minutes, checks the signature recovers to
   the owner it names, and keeps the link in `~/.unbrowse/owner.json` (`link::collect`). A link signed for another key
   (a restored or replaced root key) doesn't load.

The node holds a signature, never a key: the account stays the owner's. `unlink` forgets the signature; signing in
again links again.

**What the link is for.**

- **The network.** Until it is linked the node is local (`health::LOCAL`): it joins nothing, pays for nothing and
  lists nothing. Linked, it joins, registers itself, sets up its agents' keys and lists by default (`link::linked`).
  Routes learned before the link stay on the node (`Route::local`).
- **Cash out** sends available earnings to your account (`chain::withdraw_vested_to`).
- **Your telemetry account.** While telemetry is on, a linked node tells the site `node_started`, `owner_linked` and
  `owner_unlinked`, each signed by the node's key and carrying the owner's link, so the site counts only events a
  node really sent, under the account that owns it (`link::tell`, `{site}/t`). The account is how Unbrowse knows you,
  in place of an API key. These events name the node's address and your account's address, never a site, route or
  input. A node with no link sends none. [PRIVACY.md](../PRIVACY.md) says the same.

**Where to sign in.** The web window: Welcome ("Sign in") and Settings, "Your account". The native window: Money,
"Sign in". A shell:
`unbrowse-node sign-in`.

**Advanced: the account underneath, and bringing your own.** The account is a wallet Privy keeps for you, and the
message it signs is a plain EIP-191 one, so any wallet signs it on any chain. To use a wallet of your own instead,
`unbrowse-node sign-in --wallet <address>` prints the message and the nonce, and `--nonce … --signature …` signs in
(`link_message`, `link_wallet`):

```
Unbrowse: link this node to my wallet.

Node: <node address, lowercase>
Owner: <owner wallet, lowercase>
Nonce: <32 hex characters the node drew>
```

When the node is on a live network and can't pay its own fees, it adds `&fund=<chain id>` to the sign-in page, which
then offers one USDC transfer to the node from the owner's own wallet, once linked (§3). Withdrawing the deposit
(Advanced) also goes to the linked account (`chain::withdraw_to`).

---

## 3. Paying your own way

There is no sponsor and no free credit (spec §76). The node pays for everything from its own **balance**, one number
in dollars on the Money screen, and nobody is sent money to spend. The first top-up pays for the node's one-time
registration and its network fees too, so the screen shows one amount, "Add $X to start", until the balance can
start the node. Network fees are included in the price: they come out of the same balance.

- **Add funds** (Money) opens the site's `/fund` page, where you add money by card, Apple Pay or bank through
  Circle's Arc Onramp Kit, or send USDC yourself (`link::add_funds`, `link::fund_page`). The node notices the money by
  itself on its next pass and the screen shows it.
- **A node that only earns** needs only what starts it: its one-time registration and its entry saying where it is on
  the network.
- **A node whose agents pay others** keeps enough in its balance for them. Each agent has a **daily limit**; agents
  pay from the node's own balance by default, and paying from your account instead is an Advanced option.
- **Usage is collected automatically.** You never claim anything by hand.

The Money screen never offers to withdraw the balance: what you add is for your agents to spend. Earnings are apart
from it, and Cash out sends what is available to your account (§4).

`unbrowse money` prints the same from a shell: the balance, what starts the node, each agent's daily limit and
what it spent today, earnings, and the link that adds funds (`main.rs` `money_cli`, `money.rs`).

**Not live yet.** Neither Arc network file names a deployment yet (`unbrowse-node/app/networks/arc-testnet.json`,
`arc-mainnet.json`: `"deployment": null`), so the app says "Payments aren't open on this network yet": a node still
learns and calls routes for its agents, and paid routes and earnings start once the operator deploys
([OPERATIONS.md](OPERATIONS.md)).

**Advanced: what the balance is made of.** USDC is what works underneath. The balance is the USDC at the node's
address, plus its deposit in the Settlement contract, plus your account's deposit while it pays for this node's agents
(`money.rs`). On Arc, USDC is also the network's gas, so the same USDC pays both. The node's background pass moves the
USDC its address holds into its deposit, up to `deposit_floor_usdc` (0.5), always leaving the gas it keeps (`main.rs`
`top_up`, `chain::top_up`). A deposit is one call with no approval first: the key signs USDC's EIP-3009 authorisation
for Settlement to pull it (`chain::deposit`). The registration is an ERC-8004 identity in Arc's IdentityRegistry
(`identity_usdc`, 0.05 USDC). `funding` reports each part (`fund_usdc`), and USDC on another chain arrives through
Arc's own CCTP v2 or Gateway (`other_chains`). A write the node can't pay for isn't sent: it says what to add
(`chain::needs_gas`). What each write costs is in [MONEY.md](MONEY.md).

---

## 4. First routes, first listing, first earnings

1. **Connect an agent.** `unbrowse connect` registers agent 0, which the node made on its first run, with Claude
   Code, starting the node first if it isn't running. For another agent, `unbrowse-node agent new <name>` or the
   window's Money, "Add agent". Each key is set up on the network with its daily limit from sign-in on, and
   renewed by the node (`authorizeAgent`). [CLI.md](CLI.md#agent).
2. **Learn routes.** The agent says what it wants with `unbrowse_do` and a page that does it; the node learns the
   route once and calls it after that ([ARCHITECTURE.md §3](ARCHITECTURE.md#3-the-pipeline-browse-once-call-forever)).
3. **Pay for others' routes.** When another node lists a route for the page's site, the node fetches it and pays its
   fee by itself from its balance, up to `max_fetch_usdc` ($0.05)
   ([SHARING.md §3](SHARING.md#3-how-a-caller-finds-pays-for-keeps-and-runs-a-body)).
4. **Join the network.** From sign-in on, the node registers itself once, from its balance, publishes where it is, and
   joins ([NETWORK.md](NETWORK.md)).
5. **List.** From sign-in on, after the node has shown you which routes it will share, in the default `used` mode a
   route is listed once your agents have used it successfully on 3 days or 5 times, at most 5 a day; the first
   listing sets the node's fee to $0.01 ([SHARING.md §4](SHARING.md#4-automatic-sharing)).
6. **Earn.** Another node's agent fetches your route and its use passes, and the usage is collected automatically. The
   fee splits: 55% to you as contributor, 5% to the node that served the route, which is you when you served it. Your
   share shows on Money in three parts: **On hold** for 14 days, then **Available**, which Cash out sends to your
   account; and part of it first fills your **Security hold**, in UNB points, which stands behind the routes you list
   ([MONEY.md §3](MONEY.md#3-where-money-flows)).

**Advanced: the same, in the contract's terms.** The fetching node claims its receipts once a claim is worth its gas,
and always just after the epoch (a day) ends ([MONEY.md §2](MONEY.md#2-every-action-that-needs-funds)). Your share
first fills your UNB bond toward its target (up to half of each claim); the rest vests for 14 epochs, then
`withdrawVested` (the node's own gas) pays it to the node's address and on to your linked wallet in the same write.

---

## 5. When you need to add funds

| When | What to do |
|---|---|
| It signs in on a live network | Money, Add funds: card, Apple Pay, bank or USDC. The screen says how much starts the node ("Add $X to start"); that covers its registration and its network fees. On Arc testnet, test USDC is free from Circle's faucet, https://faucet.circle.com (`arc::ARC_TESTNET.faucet`), sent to the node's address (`unbrowse-node wallet address --copy`); on Arc mainnet it is real money |
| Your agents keep paying fees | Add funds again when the balance runs low. While the deposit is below `deposit_floor_usdc` (0.5), the node moves new money into it itself, once a pass, always leaving `gas_reserve_usdc` (0.25) for network fees (`main.rs` `top_up`, `chain::top_up`). Adding to the deposit by hand is under Advanced |
| You want the earnings | Money, Cash out, once they are available; they go to your account |

In test mode nothing here applies: the local devnet pays its own fees, and test funds (Money, Advanced) are minted
for free.
