# Unbrowse architecture

How a website someone browses becomes a call an agent can make without a browser, and how those calls are found,
served and paid for across a network of nodes.

This is the map. The one-rule strategy and the hard-won pattern are in [AGENTS.md](../AGENTS.md); each directory's
own `README.md` is the detail. Diagrams render on GitHub (Mermaid).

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
    tele["Telemetry worker<br/>anonymous usage"]

    agent --> sdk --> api
    win --> owner
    api --> learn
    learn --> engine --> chrome
    learn -->|replay, plain HTTP| site
    api <-->|find + fetch route bodies| peers
    wallet <--> chain
    node -.anonymous counts.-> tele
```

| Directory | What it is | Language |
|---|---|---|
| [`unbrowse-node/`](../unbrowse-node) | The node: agent API (HTTP + MCP), route learner, vault, wallet, window | Rust, Zig, TS |
| [`unbrowse-browser/`](../unbrowse-browser) | `agent-browser-core`, a fork that records every request and typed value | Rust |
| [`unbrowse-sdk/`](../unbrowse-sdk) | `unbrowse` for npm + PyPI: the node, its browser, the skill, the client | TS, Python |
| [`unbrowse-settlement/`](../unbrowse-settlement) | The contracts that pay contributors, sites, holders and the network | Solidity |
| [`unbrowse-node/crates/net`](../unbrowse-node/crates/net) | The peer network: Kademlia keyed by site, route bodies by content id | Rust |
| [`unbrowse-telemetry/`](../unbrowse-telemetry) | The worker that takes nodes' anonymous usage events | JavaScript |
| [`skills/`](../skills) | Agent skills that teach an agent to use the node | Markdown |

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
window). On Linux the window is a native Zig/GTK app that speaks to `/owner` directly; on macOS the web window uses the
TypeScript SDK's owner client. The owner token is minted fresh on every node start and the window re-reads it per
request.

```mermaid
flowchart TB
    subgraph agents["Agents (each with an agent token)"]
        cc["Claude Code / MCP client"]
        scr["script via unbrowse-sdk"]
    end
    subgraph ownerside["Owner (owner token)"]
        zig["Window — native (Linux)"]
        web["Window — web/SDK (macOS)"]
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
    Note over C: check bytes == content id (R7.19),<br/>keep it, make it a local route
    Note over C: reused with no new payment while it works;<br/>the use's receipt line names P as holder
```

Providers that fail or serve mismatched bytes are set aside for that body on a doubling schedule. libp2p carries it
(Kademlia, relay, DCUtR hole-punching over TCP/QUIC).

---

## 8. On chain: the money

Fees settle on **Arc** (an EVM network) or on a **local devnet** — Anvil, state in `~/.unbrowse/devnet`, that forks Arc
testnet so real USDC and the ERC-8004 registries sit at their real addresses. The node deploys a test UNB token and the
**LeanSettlement** contract on the devnet; on a live network every node shares the contracts named in the network file.
Fees settle in **USDC**, the listing/holding bond in **UNB** (spec §41). On a live chain each signer pays its own gas;
a devnet is only ever cheaper.

### The flow

Payers deposit credits. Their agents sign **running EIP-712 vouchers** off-chain — no transaction per call. Once an
epoch, a poster redeems the latest voucher per agent and posts Merkle roots that pay the split.

```mermaid
sequenceDiagram
    autonumber
    participant Payer
    participant Agent
    participant SC as Settlement contract
    participant Poster as Epoch job (poster)
    participant Council

    Payer->>SC: deposit(UNB/USDC credits)
    Payer->>SC: authorizeAgent(key, cap, expiry)
    Note over Agent: each paid detail fetch adds a receipt line;<br/>the agent key signs a running voucher (cumulative)
    loop during epoch e
        Agent-->>Agent: voucher grows, off chain
    end
    Note over Poster: epoch e closes
    Poster->>Poster: collect latest voucher per agent,<br/>Split.split(amount) per passed line,<br/>build Merkle roots (contributor/domain/network/clawback)
    Poster->>SC: postRoot(roots) for epoch e (redeem in e+1)
    Council->>SC: approveEpoch (co-sign) + challenge window
    Note over SC: claims open only after approval and the window
    SC-->>Agent: contributor claims 25% now, 75% vests over 90 days
    SC-->>Payer: website escrow / platform / holders / burn per the split
```

### The split, per detail fee (spec §47.2)

```mermaid
pie showData
    title Detail fee split
    "Contributor (learned the entry)" : 55
    "Website escrow (per domain)" : 30
    "Platform" : 5
    "Serving holders (§27.8)" : 5
    "Bought-and-burned (remainder)" : 5
```

| Share | Who | Notes |
|---|---|---|
| 55% | the contributor whose entry served the call | 25% at once, 75% vesting linearly over 90 days from epoch end; the unvested part can be clawed back by a won dispute |
| 30% | the website, per domain | escrow; claimed once an owner binding is in the domain root |
| 5% | platform | |
| 5% | the holders that served the body (`§27.8` servedBy) | this is what a node earns for serving a route body |
| 5% | bought-and-burned | the remainder, so the five always sum to the fee; under §41 (USDC fees) it is buy-and-burn |

**What the contract enforces:** credits move only against a voucher the payer's agent signed, capped by the agent's
lifetime cap and the wallet's credits; vouchers for epoch `e` redeem only in `e+1`; withdrawals wait two epochs so a
payer can't leave ahead of vouchers it signed; an agent key binds to one wallet for good, with its own EIP-712 consent;
posted totals must sum exactly to what was redeemed; claims open only after the council co-signs and the challenge
window passes; disputes post a bond. Poster, council, arbiter, windows and bond sizes change only through a 7-day
timelock; the split and vesting are constants. Attribution is off chain and recomputable from the published
`dataHash`, and the council can void a bad epoch before claims open. Detail in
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
    callit --> receipt["paid fetch → receipt line →<br/>running voucher → epoch claim →<br/>55/30/5/5/5 split"]
```

Read next: [AGENTS.md](../AGENTS.md) for the pattern and the operating rules, then the directory you are changing —
each has its own `README.md`.
