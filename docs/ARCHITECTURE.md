# Unbrowse architecture

How a website someone browses becomes a call an agent can make without a browser, and how those calls are found,
served and paid for across a network of nodes.

This is the map. The one-rule strategy and the hard-won pattern are in [AGENTS.md](../AGENTS.md); each directory's
own `README.md` is the detail, and [docs/README.md](README.md) lists every doc and the order to read them in.
Diagrams render on GitHub (Mermaid).

- [1. The idea in one paragraph](#1-the-idea-in-one-paragraph)
- [2. The pieces](#2-the-pieces)
- [3. The pipeline: browse once, call forever](#3-the-pipeline-browse-once-call-forever)
- [4. The door](#4-the-door)
- [5. Runtime: agent, node, site, window](#5-runtime-agent-node-site-window)
- [6. Keys and the vault](#6-keys-and-the-vault)
- [7. The peer network](#7-the-peer-network)
- [8. On chain: the money](#8-on-chain-the-money)
- [9. End to end](#9-end-to-end)

---

## 1. The idea in one paragraph

A **route** is one of a website's own API calls, learned once from a page the node's browser walked, and replayed
after that as plain HTTP — the way the site's own app talks to it. An agent says what it wants; the node calls the
route that does it, learns one from a page when it has none, or opens the page for the owner when only a person can
get past. Nodes find each other's routes through a distributed table keyed by site, serve each other the learned
calls for a fee, and settle those fees on chain.

---

## 2. The pieces

One engine, several consumers. The node links the engine directly — it never drives a browser daemon over a socket
(that boundary was a whole family of bugs; see [AGENTS.md](../AGENTS.md)).

```mermaid
flowchart TB
    subgraph client["Agent side"]
        agent["AI agent / script / CLI"]
        sdk["unbrowse-sdk<br/>TS + Python client, the agent skill"]
    end

    subgraph node["unbrowse-node — the node (127.0.0.1)"]
        api["Agent API<br/>HTTP + MCP :7788"]
        owner["Owner API /owner/*<br/>(the window)"]
        learn["Route learner<br/>unbrowse-learn"]
        vault["Vault<br/>logins, passkeys, sessions"]
        wallet["Wallet<br/>keys, vouchers, claims"]
        win["Window<br/>Zig native / web"]
    end

    engine["unbrowse-browser<br/>agent-browser-core: mint, capture, CDP, TLS"]
    chrome["Chromium<br/>(the owner's, or Chrome for Testing)"]
    site["The website's own API"]

    peers["Other nodes<br/>Kademlia DHT, route bodies"]
    chain["Settlement contracts<br/>Arc / local devnet"]
    tele["Telemetry worker<br/>anonymous usage, bug reports"]
    sponsor["Site's sponsor<br/>pays the gas of the node's own writes"]

    agent --> sdk --> api
    win --> owner
    api --> learn
    learn --> engine --> chrome
    learn -->|replay, plain HTTP| site
    api <-->|find + fetch route bodies| peers
    wallet <--> chain
    wallet -->|"signed writes it can't pay for"| sponsor
    sponsor -->|"execute at the node's address"| chain
    node -.anonymous counts.-> tele
```

| Directory | What it is | Language |
|---|---|---|
| [`unbrowse-node/`](../unbrowse-node) | The node: agent API (HTTP + MCP), route learner, vault, wallet, window | Rust, Zig, TS |
| [`unbrowse-browser/`](../unbrowse-browser) | `agent-browser-core`, a fork that records every request and typed value | Rust |
| [`unbrowse-sdk/`](../unbrowse-sdk) | `unbrowse` for npm + PyPI: the node, its browser, the skill, the client | TS, Python |
| [`unbrowse-settlement/`](../unbrowse-settlement) | The contracts that pay contributors, sites, holders and the network | Solidity |
| [`unbrowse-node/crates/net`](../unbrowse-node/crates/net) | The peer network: Kademlia keyed by site, route bodies by content id | Rust |
| [`unbrowse-telemetry/`](../unbrowse-telemetry) | The worker that takes nodes' anonymous usage events, and files their scrubbed bug reports as public GitHub issues | JavaScript |
| [`skills/`](../skills) | Agent skills that teach an agent to use the node | Markdown |
| [`antithesis/`](../antithesis) | The Antithesis harness: nodes, a chain and a site in containers, with a workload and the properties it checks | Docker, Python, shell |

The site's worker, which serves the owner's sign-in at `/link`, its relay and the sponsor, is a separate repository
(`unbrowse-landing`); the node reaches it at `UNBROWSE_SITE`.

---

## 3. The pipeline: browse once, call forever

`mint → walk → trace → route → call`. The first four happen once, in the browser; `call` is every time after, with no
browser.

```mermaid
sequenceDiagram
    autonumber
    participant A as Agent
    participant N as Node (learner)
    participant B as Browser (agent-browser-core)
    participant S as Site

    A->>N: unbrowse_do("search", url)
    N->>B: mint() — launch Chrome, attach, navigate, settle
    B->>S: the page and every request it makes
    S-->>B: responses (status, headers, bodies)
    B-->>N: MintedSession (cookie jar + widget tokens) + capture log
    Note over N: trace — pair the log into HAR 1.2
    Note over N: route — keep the site's own call,<br/>trace each value to its source,<br/>drop front-door probes and pages
    N-->>A: the site's JSON (first call), and the route is kept

    rect rgb(238,246,238)
    Note over A,S: every later call — no browser
    A->>N: unbrowse_do(same goal, new inputs)
    N->>S: replay the route, Chrome-shaped HTTP, jar values filled
    S-->>N: the site's JSON
    N-->>A: the site's JSON
    end
```

- **mint** — `agent_browser_core::session::mint()` launches Chrome in process, returns a `MintedSession`. A per-site
  profile makes later mints cheaper.
- **walk** — the same call records every exchange into a capture log (subscribe before navigating: the first exchange
  is the page itself).
- **trace** — `walk_har()` pairs the log into HAR 1.2, read as a `Trace`.
- **route** — `build()` keeps the site's own calls and drops the pages and front-door probes; `build_full()` keeps the
  whole sequence up to the goal, for sites whose door lives inside the flow.
- **call** — `RouteClient` replays over a Chrome-shaped transport, drawing session values from the jar. A value the jar
  lacks is omitted, as a browser omits what it does not hold; if the site needs it the call fails and the route is
  re-minted.

---

## 4. The door

A site decides "browser or bot" by reading three things. The route passes all three because it was learned from, and
measured against, a real browser. Gates are read from the walk's own traffic — never a named list of hosts.

```mermaid
flowchart LR
    call["A route's call"] --> L1
    L1["request shape<br/>accept, accept-language,<br/>sec-fetch-*, referer"] --> L2
    L2["session<br/>cookies: clearance,<br/>vendor tokens"] --> L3
    L3["handshake<br/>TLS ClientHello (JA4),<br/>HTTP/2 settings, header casing"] --> ok["the site's own answer"]
```

| Layer | What the site reads | What passes it |
|---|---|---|
| request shape | `accept`, `accept-language`, `sec-fetch-*`, referer | send what a navigation sends, not what a script sends |
| session | cookies: clearance, vendor tokens | the mint's jar, harvested from the browser's own jar |
| handshake | TLS ClientHello (JA4), HTTP/2 settings, header casing | a browser-shaped transport, measured against the browser |

The node's TLS stack is BoringSSL patched to match Chrome's ClientHello, so the handshake a route sends is the one the
minting browser sent. **One identity end to end:** the browser mints under the same user agent the browserless client
later presents.

---

## 5. Runtime: agent, node, site, window

The node listens on `127.0.0.1:7788` and keeps everything under `~/.unbrowse`. Two faces: the **agent API**
(`/v1/*` + MCP `/mcp`, with an agent's token) and the **owner API** (`/owner/*`, with the owner's token — only the
window). The window is native on every platform (Zig on nanoui, GTK on Linux) and speaks to `/owner` directly; on a
Mac, `--web` shows the web window inside it instead, built on the TypeScript SDK's owner client
(`window/src/main.zig`). The owner token is minted fresh on every node start and the window re-reads it per
request. Every command, owner command, agent primitive and environment variable is in [CLI.md](CLI.md).

**At start** (`app/src/main.rs` `main`), in order: a command (`agent`, `vault`, `chain`, …) runs and exits; otherwise
the node runs a newer release unpacked under `~/.unbrowse/versions` instead, if there is one (`update::run_newest`);
picks its browser, downloading Chrome for Testing when there is none; opens the root key on its own thread, since on
macOS the first Keychain read can wait on a dialog; starts the chain, then joins the peer network once the chain, Settlement and the key are ready (`health::to_join`) and
runs the claim loop once a minute; and serves the agent and owner APIs, without waiting for the key or the chain.

**On disk**, under `~/.unbrowse`: `routes/<id>.json` (each route), `activity.jsonl` (the log), `settings.json`,
`agents.json` and `vault.json` (small indexes, no secret in them; `store.rs`), `jars/<host>.json` (each site's session),
`profiles/` (each site's browser profile), `devnet/` (the local chain), `versions/` (unpacked releases) and
`owner.token` (readable only by the owner).

```mermaid
flowchart TB
    subgraph agents["Agents (each with an agent token)"]
        cc["Claude Code / MCP client"]
        scr["script via unbrowse-sdk"]
    end
    subgraph ownerside["Owner (owner token)"]
        zig["Window — native"]
        web["Window — web, --web (macOS)"]
    end

    cc -->|MCP /mcp| api
    scr -->|HTTP /v1/*| api
    zig -->|/owner/*| oapi
    web -->|/owner/*| oapi

    subgraph n["unbrowse-node :7788"]
        api["Agent API"]
        oapi["Owner API"]
        core["learner · vault · wallet · peers"]
        api --> core
        oapi --> core
    end

    core -->|route / learn / hands| sites["websites"]
    core <--> dht["peer network"]
    core <--> ch["chain"]
```

**When only a person can get past** (a login the vault has no entry for, a two-step code, a human check), an agent
calls `unbrowse_browse ["ask_owner", "..."]`. The page shows live in the window's **Browser** screen; the owner clicks
and types on it; the agent carries on, signed in, in the site's own profile. The agent never sees what the owner types,
and the owner's manual sign-in is never turned into a route.

---

## 6. Keys and the vault

Everything secret derives from one 32-byte **root key**. Agent keys, the vault key, and derived passwords are all
computed from it, so nothing per-agent or per-site has to be stored or backed up — any machine with the root key
re-derives them.

```mermaid
flowchart TB
    root["Root key (32 bytes)<br/>= the owner's wallet key"]
    root -->|address_of| addr["Owner address (secp256k1)"]
    root -->|"hash(label, index)"| ak["Agent key N<br/>(caps, expiry, per agent)"]
    root -->|"hash(vault label)"| vk["Vault key"]
    vk -->|"+ site + counter"| pw["Derived password<br/>(never stored; rotate = bump counter)"]
    root -->|BIP-39 entropy, read straight| phrase["24-word recovery phrase"]
    vault["Vault entries<br/>stored logins, code keys, passkeys"]
    vk --> vault
```

Where the root key and the vault's sealed secrets live depends on whether the OS keystore can be trusted:

```mermaid
flowchart TB
    start["Node start (Linux)"] --> q{"root.key file exists,<br/>or keystore can't<br/>round-trip a secret?"}
    q -->|yes| file["File: ~/.unbrowse/root.key (0600)<br/>vault secrets sealed in a file under the root key"]
    q -->|no| ks["OS keystore<br/>(Secret Service / Keychain / Credential Manager)"]
```

The round-trip check writes a probe secret, reads it back and compares: some Linux keyrings *accept* a secret and
return other bytes, which would leave the node holding a key it can't read. When that happens the node keeps the key —
and the vault — in a file instead. macOS/Windows and healthy Linux keyrings keep using the OS keystore.

> **Recovery phrase caveat.** The 24 words are the key's raw bytes written as BIP-39 *entropy* — they restore the key
> into another Unbrowse node, but they are **not** a standard seed phrase: importing them into MetaMask or a hardware
> wallet derives a *different* address. To use the wallet elsewhere, import the raw 32-byte private key.

**Website passkeys** are on by default: when the node signs in with a vault login and the site offers a passkey, the
node keeps it (sealed under the root key) and answers the prompt itself. See the root [README](../README.md) for the
risk and how to turn it off.

---

## 7. The peer network

No node holds the whole map. A node keeps the routes it holds and uses, and finds the rest through a **Kademlia table
keyed by site** (`unbrowse-node/crates/net`, spec §52–§53).

### Identity and position

```mermaid
flowchart TB
    subgraph id["Who a node is"]
        reg["ERC-8004 IdentityRegistry (Arc)<br/>owner = agentId<br/>metadata: unbrowse.peerId, unbrowse.addrs"]
        note["forkless devnet: identity = wallet address,<br/>node ads in a shared folder"]
    end
    reg --> pos["Position in the table<br/>= bits from identity + hash of the<br/>block that registered it"]
    pos --> adm["Admission: a peer counts only if the<br/>registry lists its peerId under the identity<br/>it names AND it sits where that identity must"]
```

- **The key is the site.** Routes are announced and found under `/unbrowse/site/<registrable domain>`, so every page
  and subdomain of a site meets at one key. Ranking by meaning runs on the node, over one site's listings.
- **Positions are fixed, not chosen.** A node's position starts with bits drawn from its identity and the hash of the
  block that registered that identity — unknowable while grinding keys, and the identity can't move it. So no one can
  park a node next to one site's key.
- **One owner is one source.** Several nodes of one identity answering a lookup count once.
- **Checked before an agent sees it.** Each listing must be for the site asked about, and the chain must show it live
  and as that contributor's.

### Finding a site's routes, and fetching a body

A route's **body** (its recipe) is content-addressed. A node **never runs another node's route**: it fetches the body,
verifies the bytes against the content id in the signed listing, then makes it a route of *its own* that runs on its
own node under its own session.

```mermaid
sequenceDiagram
    autonumber
    participant C as Caller node
    participant DHT as Kademlia table
    participant P as Provider node (holder)
    participant Ch as Chain

    C->>DHT: GET_PROVIDERS(/unbrowse/site/example.com)
    DHT-->>C: provider peers (one per identity that counts)
    C->>P: /unbrowse/listings/1 — the site's listings
    P-->>C: signed listings (content ids, fees)
    C->>Ch: check each listing is live and this contributor's
    C->>DHT: find_body_providers(/unbrowse/body/<cid>)
    DHT-->>C: holders (contributor's own first, at most 20)
    C->>P: /unbrowse/body/1 + a body voucher
    P->>Ch: verify the voucher pays this entry's fee
    P-->>C: the body bytes
    Note over C: check bytes == content id (R7.19),<br/>make it a local route, run it
    Note over C: the use's receipt line names P as its server, which earns P the serving share.<br/>Kept only once that line passes, then reused with no new payment while it works
```

Providers that fail or serve mismatched bytes are set aside for that body on a doubling schedule. libp2p carries it
(Kademlia, relay, DCUtR hole-punching over TCP/QUIC). Holding a route on chain (`holdRoute`) isn't needed to be paid
for serving it: since #60 a line pays the server it names (`share.rs`, `api.rs` `bill`).

The whole network, its protocols, their bounds and timeouts, NAT, light mode and what a node does when the chain or a
peer stops answering: [NETWORK.md](NETWORK.md).

### Sharing by itself

The node lists the routes it learns without being asked (`autolist.rs`), within limits set by gas: in the default
`used` mode a route is listed once the node's agents have used it successfully on 3 days or 5 times, the most used
first, at most 2 a minute and 5 a day; `all` lists every route that has run once, 20 a day; `off` lists none. A route
is never listed if it was learned from the owner's own browsing, is another contributor's body, reaches an excluded
site, was kept off by the owner, or its body would carry anything of the session (`recipe::of_route`). What a body
holds, how a listing is signed and checked, and how a caller pays for, keeps and runs one: [SHARING.md](SHARING.md).

---

## 8. On chain: the money

Fees settle on **Arc** (an EVM network) or on a **local devnet** — Anvil, state in `~/.unbrowse/devnet`, that forks Arc
testnet so the ERC-8004 registries sit at their real addresses. On the devnet the node deploys a test USDC, a test UNB,
a stand-in UNB/USDC pool, the **LeanSettlement** contract and the account delegate **UnbrowseAccount**; on a live
network every node shares the contracts named in its network file (`unbrowse-node/app/networks/<name>.json`), which an
operator deploys once with `unbrowse-node chain deploy` ([OPERATIONS.md](OPERATIONS.md)). On Arc, Settlement is built on
Arc's own USDC. On Arc mainnet it is built on Unbrowse's own UNB, which the repository's `arc-mainnet.json` doesn't name:
the operator names it on their own machine with `UNBROWSE_ARC_MAINNET_UNB`, which overrides the file's `existing.unb`
(the general form is `UNBROWSE_<NETWORK>_<USDC|UNB|POOL>`). Fees settle in **USDC**, the one entry bond per wallet
in **UNB** (spec §41). On a live chain the node's key pays its own gas in Arc's native USDC, or the sponsor pays for its
own Unbrowse writes (below); a devnet is only ever cheaper. What each write costs, where a fee goes and how a new owner
starts: [MONEY.md](MONEY.md). Neither Arc network file names a deployment yet.

### Writing to the chain

Every chain call the node makes goes through `app/src/rpc.rs`, which replaces alloy's `ProviderBuilder` under the same
name:

- **Timeouts.** Each request is bounded to 30 s and each connect to 10 s; a sent write is waited on for 60 s
  (`REQUEST_TIMEOUT`, `CONNECT_TIMEOUT`, `RECEIPT_TIMEOUT`). One RPC that never answers can no longer hold a claim pass,
  and every pass after it, for good.
- **Finality.** A write counts once its block is final, not when its receipt arrives (`rpc::finalized`, inside
  `mined!`): the chain's `finalized` block has reached it and it is still the block at its height. A write a reorg
  drops before then is an error, and its caller records nothing. Reads that decide a write already happened (a spent
  line, a hold) are made at the final block (`rpc::SETTLED`). Arc's blocks are final as they are committed, so on Arc
  this costs a read or two; the devnet's Anvil runs with `--slots-in-an-epoch 0` so its blocks are too.
- **The write lock.** The node's key sends one write at a time (`WRITING`), each with the nonce the chain gives it as it
  is sent, so the claim loop, an owner command and an address republish never take the same nonce.
- **The relay.** Before each write on a live network the node checks it can pay that write's own gas estimate at twice
  the gas price (`chain::short_of`). If it can't, and the write is one the sponsor pays for, the key signs it as an
  `UnbrowseAccount` batch and the sponsor sends it (`sponsor::relay`); if not, the write isn't sent and the node says
  where to get gas. This is decided inside `mined!`, so no code that makes a write knows whether it was sponsored.

### The sponsor and `UnbrowseAccount`

A new owner starts with no gas and no USDC, and is never sent USDC to spend as they like. Instead the site's sponsor
(`{site}/sponsor`) grants the node a **fee credit** of 0.50 USDC in Settlement, with no deposit asked, that only
credit lines can spend; a credit line pays nobody and its USDC goes to the platform (`grantCredit`, `creditOf`, never
withdrawn). The sponsor also pays the gas of the node's own Unbrowse writes within a
**budget** per signup. The owner signs up by signing in with Privy at `{site}/link`. The node's key then delegates to
`UnbrowseAccount` under EIP-7702: it keeps its address, its identity and its Settlement roles, and a batch it signs
(`Execute(calls, nonce, deadline)`) runs at its own address when the sponsor submits it. There is no ERC-4337, bundler
or paymaster. The sponsor pays only calls with no value to the identity registry and Settlement on an allowlist (the
identity's writes, listing, the fee, roots, holds, agent keys, claims, vested withdrawals), never one that moves the
node's money in or out (`app/src/sponsor.rs`, `link.rs`). The owner's side: [ONBOARDING.md](ONBOARDING.md); the
numbers: [MONEY.md §5](MONEY.md#5-sponsored-start).

### Decimals and claim timing

Each token counts in its own decimals: Settlement's USDC in what its deployment records (`Deployment.usdc_decimals`, read
from the token: 6 for Arc's USDC as an ERC-20, 18 for a devnet's test USDC unless `UNBROWSE_DEVNET_USDC_DECIMALS` says
otherwise), UNB and the native gas in 18. A fee rounds up; a cap, a deposit or a withdrawal rounds down
([MONEY.md §6](MONEY.md#6-decimals)).

Claims go once they pay for their gas: each minute the payer's node claims an agent's lines for an epoch once their gas
at the chain's price is at most a tenth of what they pay (`claim_gas_share`), once they fill a batch of 40, and whatever
they pay on the first pass after their epoch ends (`chain::claim_due`, `CLAIM_GAS`). A serving node claims the lines
naming it only once their window is half over and the payer hasn't (`chain::claim_owed`)
([MONEY.md §2](MONEY.md#2-every-action-that-needs-funds)).

### The flow

Payers deposit USDC. Their agents sign **running EIP-712 vouchers** off chain: no transaction per call. Each passed
receipt line is claimed straight from the payer's deposit, with its Merkle proof and the agent's signature; there are
no epochs to post and no council to wait for. The payer's node claims its agents' lines once a claim is worth its
gas, and always on the first pass after their epoch ends ([MONEY.md §2](MONEY.md#2-every-action-that-needs-funds)).

```mermaid
sequenceDiagram
    autonumber
    participant Owner as Payer (node's key)
    participant Agent as Agent key
    participant SC as LeanSettlement
    participant Pool as UNB/USDC pool

    Owner->>SC: deposit(USDC)
    Owner->>SC: authorizeAgent(key, cap per epoch, expiry)
    Note over Agent: each paid fetch adds a receipt line,<br/>the agent key signs a running voucher
    Owner->>SC: claim / claimBatch(voucher, signature, lines, proofs)
    SC->>SC: a credit line draws on the fee credit and sends it all to the platform
    SC->>SC: a paid line draws on the deposit and splits 55 / 30 / 5 / 5 / 5
    SC->>Pool: buy UNB for short bonds (the burn share waits in the buffer)
    Anyone->>SC: burnBatch(), once an epoch: buy UNB with the buffer and burn it
    Note over SC: earnings vest 14 epochs, then withdrawVested
```

### The split, per detail fee (spec §47.2)

```mermaid
pie showData
    title Detail fee split
    "Contributor (learned the entry)" : 55
    "Website escrow (per domain)" : 30
    "Platform" : 5
    "Serving nodes (named on the line)" : 5
    "Bought-and-burned (remainder)" : 5
```

| Share | Who | Notes |
|---|---|---|
| 55% | the contributor whose entry served the call | up to half bought as UNB into its bond while the bond is short of its target; the rest vests 14 epochs, then `withdrawVested` |
| 30% | the website, per domain | escrow; released by `releaseEscrow` 14 epochs after the domain proves its wallet with DNSSEC (`claimEscrow`), then paid to it directly |
| 5% | platform | sent at once |
| 5% | the nodes the line names as servers | split equally; never the payer or its own agent keys; withheld and vested like the contributor's |
| 5% | bought-and-burned | the remainder, so the five always sum to the fee; waits in the burn buffer until `burnBatch`, once an epoch, buys UNB through the pool and burns it |

**What the contract enforces:** credits move only against a voucher the payer's agent signed, capped by the key's cap
per epoch and the payer's deposit; a voucher for epoch `e` is claimable in `e` and `e + 1`; a withdrawal waits two
epochs, so a payer can't leave ahead of vouchers it signed; each line is spent once. The split, vesting and bond
parameters are constants; the tokens are fixed per deployment; only the platform may replace the pool. Every action
that costs gas or tokens, what it costs measured, and the sponsored start are in [MONEY.md](MONEY.md). Contract detail in
[`unbrowse-settlement/`](../unbrowse-settlement).

---

## 9. End to end

One agent goal, pulling the pieces together:

```mermaid
flowchart TB
    g["Agent: unbrowse_do(goal, url)"] --> have{"node holds a<br/>route for it?"}
    have -->|yes| callit["replay the route → site JSON"]
    have -->|no| net{"a peer lists one<br/>for this site?"}
    net -->|yes| fetchbody["fetch + verify the body,<br/>pay a body voucher,<br/>make it a local route"]
    fetchbody --> callit
    net -->|no| walk["walk the page in the browser,<br/>learn the route (mint→route)"]
    walk --> door{"door needs a person?"}
    door -->|no| callit
    door -->|yes| ask["ask_owner → window → owner signs in"]
    ask --> callit
    callit --> receipt["paid fetch → receipt line →<br/>running voucher → claim →<br/>55/30/5/5/5 split"]
```

### Under faults: the Antithesis harness

[`antithesis/`](../antithesis) runs nodes, a chain and a site in containers under Antithesis's fault injection, with a
workload that learns, lists, fetches and pays, and checks properties of the network and the money paths. Inside the
node, the `antithesis` Cargo feature (off by default) compiles in the SDK's assertions at the places the harness can't
see from outside (`app/src/antithesis.rs`, `crates/net/src/antithesis.rs`): for example that a network route that
writes never runs for a goal that only reads, and that a fetched body is kept only with a passed line. Without the
feature each assertion is nothing. `antithesis-coverage` adds the coverage runtime. How to build and run it:
[TESTING.md](TESTING.md); the property catalog is in `antithesis/scratchbook/`.

Read next: [AGENTS.md](../AGENTS.md) for the pattern and the operating rules, then the directory you are changing —
each has its own `README.md`.
