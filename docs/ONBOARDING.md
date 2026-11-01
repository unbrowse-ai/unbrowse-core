# From install to first earnings

What a new owner does, and what the node does for them, from installing it to the first fee one of their routes
earns. Written for an owner, with the code named so an engineer can follow each step. Installing is in the root
[README](../README.md#install); what each step costs is [MONEY.md](MONEY.md); the commands are [CLI.md](CLI.md).

**Three steps, each only when the owner wants it** (spec §75, R1.35):

1. **Local, with no account.** The node learns routes from the owner's browsing and their agents call them through
   the CLI, SDK and MCP. It joins no network, writes nothing to any chain and lists nothing (`health::LOCAL`), and
   needs no wallet, USDC or UNB. Its first agent key is made for it on its first run (`agents::ensure_first`), so
   `unb connect` works at once.
2. **Signed in, to use the network** (§2). From the sign-in on, the node joins the peer network and registers its
   ERC-8004 identity in Arc's IdentityRegistry, grants its agents' capped keys on the chain and renews them
   (`agents::keep_granted`), and lists the routes it learns from then on by default, after showing the owner which
   (`share_status`). Routes learned before the sign-in stay on the node for good. The owner never names, sees or
   registers an identity or a key; the window keeps them under Advanced. Withdrawals go to the owner's wallet.
3. **Verifying, switched on.** "Earn from routes I use" (Settings, `auto_stake_unb`) is the one switch, because it
   puts part of the bond at risk. It starts at a budget of 0: turning it on asks the owner for one, and the node never
   picks it (spec §76.1 item 3).

- [1. Install and start](#1-install-and-start)
- [2. Sign in and link your wallet](#2-sign-in-and-link-your-wallet)
- [3. Paying your own way](#3-paying-your-own-way)
- [4. First routes, first listing, first earnings](#4-first-routes-first-listing-first-earnings)
- [5. When you need your own USDC](#5-when-you-need-your-own-usdc)

```mermaid
sequenceDiagram
    autonumber
    participant O as Owner
    participant N as Node
    participant W as Site /link page
    participant Ch as Arc

    O->>N: install, start
    Note over N: makes the root key and agent 0, learns and calls routes locally, writes nothing to a chain
    O->>N: Sign in (window), or unbrowse-node sign-in
    N->>W: open /link/#node=(address)&nonce=(nonce), with &fund=(chain id) if its key can't pay its gas
    O->>W: sign in with Privy, the wallet signs the link
    W->>W: relay holds the signature under the nonce
    N->>W: GET /relay/(nonce), checks the signature, keeps the link
    O->>Ch: optional: one USDC transfer to the node, offered by the page when fund= is set
    N->>Ch: registers its ERC-8004 identity and says where it is, on its own gas
    N->>Ch: grants its agent keys (authorizeAgent)
    Note over N,Ch: every write is the node's own, paid in USDC on Arc; listed routes earn
```

---

## 1. Install and start

Install a release (`npm install -g unbrowse`, the Mac disk image, or the Linux and Windows archives: the root
[README](../README.md#install)), then open the window (`unbrowse app`) or run the node alone (`unbrowse start`, which
is `unbrowse-node`). The first start makes the **root key** and keeps it in the system's keystore, or in
`~/.unbrowse/root.key` on a machine with no desktop session ([ARCHITECTURE.md §6](ARCHITECTURE.md#6-keys-and-the-vault)).

The root key's address is **the node's address**. It signs every write the node makes and pays their gas, and it
holds the node's Settlement roles: its deposit, its listings, its earnings. It is not your Privy
wallet (§2).

Which chain a fresh install runs on is set when the release is built (`UNBROWSE_DEFAULT_CHAIN`, `build_config.rs`): a
release runs on Arc testnet unless the repository's variable names another (`.github/workflows/release.yml`), and a
plain build from source runs on its own devnet, which pays its own gas and needs none of this page's money steps. A node that has
run before stays on its chain; `unbrowse-node chain <name>` moves it.

**Seeing and copying the node's address.**

| Where | How |
|---|---|
| A shell | `unbrowse-node wallet` prints the address, the linked owner wallet, the network and the gas the address holds there, and where to get gas when it's short. `unbrowse-node wallet address` prints the address alone, to pipe. `--copy` on either puts it on the clipboard with `pbcopy`, `wl-copy` or `xclip`, or `clip` (`main.rs` `wallet_cli`, `copy_to_clipboard`). Both read the key store, so they work with no node running, and print nothing secret |
| The web window | under Advanced: the Wallet's Identity panel, with the linked owner (`screens/Wallet.tsx`), and the "USDC for your node" step on Welcome (`screens/Welcome.tsx`). Each has a copy button (`parts/Address.tsx`) |
| The native window | the sidebar, shortened, with Copy address (`window/src/shell.zig`, `wallet.zig` `shortAddress`); the Wallet's Identity panel (`wallet.zig` `identity`); the "USDC for your node" panel on the overview (`overview.zig` `nodeAddress`) |

Both windows read it from the `identity` owner command, not the chain, so it shows while Settlement isn't deployed.

---

## 2. Sign in and link your wallet

The owner signs in with Privy at the site's `/link` page, in their own browser, and the wallet Privy keeps for them
signs one message naming the node (`app/src/link.rs`). Or the owner brings a wallet of their own and signs the same
message with it: `unbrowse-node sign-in --wallet <address>` prints it and the nonce, and `--nonce … --signature …`
signs in (`link_message`, `link_wallet`). The message is a plain EIP-191 one, so any wallet signs it on any chain:

```
Unbrowse: link this node to my wallet.

Node: <node address, lowercase>
Owner: <owner wallet, lowercase>
Nonce: <32 hex characters the node drew>
```

1. The node draws a nonce and opens `{site}/link/#node=<address>&nonce=<nonce>`, adding `&fund=<chain id>` when it
   is on a live chain and can't pay its gas (`link::start`, `link::page`): the page then offers the owner one USDC
   transfer to the node from their own wallet, once linked (§3). Everything is in the fragment, which never
   reaches a server's log. The site is the first that answers of `UNBROWSE_SITE` at run time, the one the build named,
   then `https://unbrowse.ai` and `https://unbrowse.si` (`link::sites`).
2. The page signs, and puts the signature in the site's relay under the nonce, held for 15 minutes, first write wins.
3. The node polls `GET {site}/relay/<nonce>` every 2 seconds for up to 15 minutes, checks the signature recovers to
   the owner it names, and keeps the link in `~/.unbrowse/owner.json` (`link::collect`). A link signed for another key
   (a restored or replaced root key) doesn't load.

The node holds a signature, never a key: the wallet stays the owner's. `unlink` forgets the signature; signing in
again links again.

**What the link is for.**

- **The network.** Until it is linked the node is local (`health::LOCAL`): it joins nothing, writes nothing to a chain
  and lists nothing. Linked, it joins, registers its identity, grants its agents' keys and lists by default
  (`link::linked`). Routes learned before the link stay on the node (`Route::local`).
- **Withdrawals** go to the linked wallet (`chain::withdraw_to`, `withdraw_vested_to`).
- **Your telemetry account.** While telemetry is on, a linked node tells the site `node_started`, `owner_linked` and
  `owner_unlinked`, each signed by the node's key and carrying the owner's link, so the site counts only events a
  node really sent, under the wallet that owns it (`link::tell`, `{site}/t`). The wallet is your account with
  Unbrowse, in place of an API key. These events name the node's address and your wallet, never a site, route or
  input. A node with no link sends none. [PRIVACY.md](../PRIVACY.md) says the same.

**Where to sign in.** The web window: Welcome ("Sign in") and Settings, "Your wallet". A shell: `unbrowse-node
sign-in`, or `unbrowse-node sign-in --wallet <address>` for a wallet of your own. The native window has no sign-in of
its own yet.

---

## 3. Paying your own way

There is no sponsor and no faucet (spec §76). Every write is paid by the node's own key, in USDC on Arc, which is also
Arc's gas, and nobody is sent USDC to spend. There is no trial credit either: every fee the node pays comes from its
own deposit.

- **A node that only earns** needs a few cents of USDC once, for its identity registration and the metadata saying
  where it is. `funding` says it (`identity_usdc`, 0.05), and the windows show it as "USDC for your node". Opened with
  `fund=`, the sign-in page offers the owner that transfer from their own wallet, which they sign or skip. Listing
  needs no bond.
- **A node whose agents pay others** keeps a deposit. The node's background pass moves the USDC its wallet holds into
  its deposit, up to `deposit_floor_usdc` (0.5), always leaving the gas it keeps (`main.rs` `top_up`,
  `chain::top_up`). A deposit is one call with no approval first: the key signs USDC's EIP-3009 authorisation for
  Settlement to pull it (`chain::deposit`). `funding` says how much to send (`fund_usdc`).
- **USDC on another chain** arrives through Arc's own CCTP v2 or Gateway; `funding` names Arc's CCTP domain,
  TokenMessengerV2 and Gateway minter (`other_chains`).

A write the node can't pay for isn't sent: it says where to get gas (`chain::needs_gas`). What each write costs is in
[MONEY.md](MONEY.md).

**Not live yet.** Neither Arc network file names a deployment yet (`unbrowse-node/app/networks/arc-testnet.json`,
`arc-mainnet.json`: `"deployment": null`), so a live node has no Settlement to list or claim on until the operator
deploys ([OPERATIONS.md](OPERATIONS.md)).

---

## 4. First routes, first listing, first earnings

1. **Connect an agent.** `unb connect` registers agent 0, which the node made on its first run, with Claude Code.
   For another agent, `unbrowse-node agent new <name>` or the window's Wallet, Advanced, "New agent key". Each key is
   granted on the chain (`authorizeAgent`) from sign-in on, and renewed by the node. [CLI.md](CLI.md#agent).
2. **Learn routes.** The agent says what it wants with `unbrowse_do` and a page that does it; the node learns the
   route once and calls it after that ([ARCHITECTURE.md §3](ARCHITECTURE.md#3-the-pipeline-browse-once-call-forever)).
3. **Pay for others' routes.** When another node lists a route for the page's site, the node fetches its body and pays
   its fee by itself, up to `max_fetch_usdc` (0.05 USDC), from its deposit
   ([SHARING.md §3](SHARING.md#3-how-a-caller-finds-pays-for-keeps-and-runs-a-body)).
4. **Join the network.** From sign-in on, the node registers its ERC-8004 identity once, on its own gas, publishes
   where it is, and joins ([NETWORK.md](NETWORK.md)).
5. **List.** From sign-in on, after the node has shown you which routes it will share, in the default `used` mode a
   route is listed once your agents have used it successfully on 3 days or 5 times, at most 5 a day; the first listing sets the node's fee to 0.01 USDC
   ([SHARING.md §4](SHARING.md#4-automatic-sharing)).
6. **Earn.** Another node's agent fetches your body and its use passes. Its node claims the line once a claim is worth
   its gas, and always just after the epoch ends ([MONEY.md §2](MONEY.md#2-every-action-that-needs-funds)), and the
   fee splits: 55% to you as contributor, 5% to
   the node that served the body, which is you when you served it. Your share first fills your UNB bond toward its
   target (up to half of each claim), the rest vests for 14 epochs, then `withdrawVested` (the node's own gas) pays it to the
   node's address and on to your wallet in the same write ([MONEY.md §3](MONEY.md#3-where-money-flows)).

---

## 5. When you need your own USDC

| When | What to do |
|---|---|
| It signs in on a live chain | Send USDC on Arc to the node's address (`unbrowse-node wallet address --copy`), a few cents for its identity, or accept the sign-in page's offer to send it. On Arc testnet it is free from Circle's faucet, https://faucet.circle.com (`arc::ARC_TESTNET.faucet`); on Arc mainnet it is real USDC. Every write (identity, listing, agent keys, claims, holds, withdrawals, the bond) is paid from it |
| Its first deposit, and agents keep paying fees | Hold Settlement's USDC at the node's address (`funding`'s `fund_usdc` says how much to send). While the deposit is below `deposit_floor_usdc` (0.5), the node moves it into the deposit itself, once a pass, always leaving `gas_reserve_usdc` (0.25) for gas (`main.rs` `top_up`, `chain::top_up`). Or deposit by hand: Wallet, "Add to deposit" |
| You want the earnings | `withdrawVested` once they vest, in the window's Wallet; they go to your linked wallet |

On Arc the gas and Settlement's USDC are one balance at `0x3600…0000`, so the same USDC pays both
([MONEY.md §1](MONEY.md#1-three-balances)). On a devnet nothing here applies: it tops up its own gas and its faucet
mints test tokens.
