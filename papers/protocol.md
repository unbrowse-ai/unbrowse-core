# Unbrowse Protocol Specification

**Status:** draft, built from whitepaper Draft 63 and spec §1–§55, §57–§68, §70 to §72 (31 October 2026; §56 and §69 are proposed). Every number in this document is filled in from `protocol/params.toml` when it is built; the source never states one.

## 0. Conventions

**R0.1** This document is normative. Where an essay, paper, page or post disagrees with it, this document wins. The papers in `papers/` explain this specification; whitepaper Draft 63, economy Draft 50 and the proposal paper of 28 October 2026 are frozen history in `archive/`.

**R0.2** MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119. A rule marked *(client)* binds clients and index nodes that follow this specification; the contracts do not enforce it. A rule marked *(contract)* is enforced on-chain.

**R0.3** Parameters are named by key, for example `bond.floor`. Annex A lists every parameter with its value, status, date and the decision it came from. Status is one of: *constant* (fixed in the immutable contracts; a change is a new deployment), *launch* (set for launch; the pilot may tune it), *proposed* (to be fixed before launch), *open* (not set; the owner decides) and *client* (a client or index-node default).

**R0.4** Rule identifiers `R<chapter>.<n>` are stable. A rule that is removed keeps its identifier, marked removed. Decisions are cited by spec section (`notes/unb-spec.md`) until each becomes an Unbrowse Improvement Proposal.

**R0.5** Text under a heading or paragraph marked *Informative* explains; it adds no rule.

**R0.6** Amounts: payments, prices, deposits, claims, capacity and the sponsor's onboarding are in USDC, counted in its smallest unit ($0.000001). Bonds, bounty payouts and burns are in UNB; a forfeit takes the bond in UNB and vesting claims in USDC. No rule converts between them, and no rule reads a price feed.

**R0.7** Time: one epoch is 24 hours, counted in blocks.

*Informative.* Versions. Every file a node keeps carries the version of its format (`"v": n`). A node reads a file an older node wrote by stepping it forward one version at a time, never back, and a file a newer node wrote it refuses, says so, and never writes over. Every wire protocol of a node's own is named with its version (`/unbrowse/<name>/<n>`). When one changes, the release that changes it speaks the new version and the old side by side, newest first, and the release after drops the old one, so two nodes one release apart always talk. Change notices carry their version in their gossipsub topic. A protocol's version changes how a rule is carried, never the rule: a change to a rule is made in this document.


## 1. Roles, accounts and keys

### 1.1 Roles

| Role | Played by | Does | Is paid |
|---|---|---|---|
| Payer (calling agent) | any node, through an agent key | searches, fetches route details, calls the website, rates paid uses | nothing |
| Contributor | any node that lists an entry | learns and lists routes | 55% of each detail fee for its entry, 70% of it to the entry and the rest to the route's pool (R6.25) |
| Skill author | any node that lists a skill | lists derived workflow skills over routes | 90% of each skill call |
| Server | a contributor's node, or a host it names | serves an entry's body to payers, on payment | 5% of each detail fee for a passed line it served |
| Website | the controller of a route's domain | serves its own API, unchanged | 30% of each detail fee on its domain, in escrow; 90% of its own execute price |
| Index node | anyone, optionally | builds a search index from signed listings | nothing from the protocol |
| Relayer | anyone | submits signed protocol writes and pays their gas | gas at cost plus a margin |
| Founder | one disclosed wallet, Unbrowse's | holds the team line as it unlocks, lists routes, judges the first phase of reserve bounties | as any wallet, for work it does |
| Rewards reserve | the minting and rewards allocation, in the utility contract | pays bounty rewards and builders releases, lends partner bonds, posts listing roots | nothing |
| Platform | Unbrowse | writes the open-source code; runs the canaries at first and its core infrastructure (R11.13) | 5% of each detail fee, 5% of each skill call and execute price |

**R1.1** Contributor, skill author, server, relayer and index node are roles a node plays, not separate parties. A node plays any of them under one wallet, one ERC-8004 identity and one reputation, and the same node both pays and earns. (whitepaper §3; spec §8.2)

**R1.2** A payer pays detail fees, skill calls and execute prices from its own USDC deposit by vouchers (R3.13). A wallet that only pays posts no bond. (spec §33.2, §41.1)

**R1.3** A contributor lists entries for free and is paid only when its entry is fetched (R4.1). A wallet that lists needs no bond to list; its entry bond fills from its own payouts under the bond rules. (spec §38.2, §50.1 item two)

**R1.4** A contributor serves its own entries, or names hosts to serve them (R7.1, R7.3). No node is assigned routes and nobody buys a place to serve: a server is paid only through the serving share of the passed lines it served (R7.6). *(client)* (spec §51.1 items 1 and 2)

**R1.5** A website is the relying party: the controller of the domain a route calls. It posts no bond, needs to do nothing for its routes to be usable, and earns whether or not it has heard of the protocol (§4.4). *(contract)* (whitepaper §11; A11)

**R1.6** An index node is optional and charges agents nothing; the protocol sets no fee for it. It builds its index only from signed listings checked against posted roots and recomputes embeddings with the pinned open model. It SHOULD NOT retain an intent beyond answering the query. A client MUST treat an index node as untrusted (R3.7). An ordinary node finds listings by site through the hash table (R7.21) and does not hold the whole registry; index nodes serve intents that name no site. *(client)* (whitepaper §10; spec §25.3, §53.1 item 3)

**R1.7** Anyone may relay. A relayer submits a writer's EIP-712-signed protocol write, pays the gas in USDC, and is reimbursed by the contract in USDC at gas cost plus the relayer margin `m` (10%), from the writer's deposit or from the payout of the writer's claim batch: `W = g·(1 + m)`. No price feed enters `W` and nothing is burned. A write not signed by the writer, with a reused nonce, or without the funds to pay for it is refused, and of two relayers submitting one write only one is paid. The margin is proposed (spec §63). *(contract)* (whitepaper §17, A18; spec §24, §41.1; `Unb.write_fee_covers_gas`, `Unb.relayer_margin`)

**R1.8** The founder's wallet is Unbrowse's. Unbrowse owns the team line (8% of supply) and the treasury (5% and 10%), of which it may move at most what has unlocked (R9.12), plus any UNB the team buys at launch (R9.4a). The founder posts and judges the reserve's bounties in their first phase (12 months). It holds no builders UNB and makes no call to release it: the utility contract releases it with each recorded payout (R9.8). On the network it lists, serves and pays under the same rules as any wallet. (spec §49.1, §51.1 item 5, §68.2; whitepaper §17)

**R1.9** The rewards reserve holds 10% of supply. It pays bounty rewards within their budgets, lends partner bonds, and posts one listing root every 1 hour (R2.20). It never matches earnings. (spec §42.1, §48.1, §38.2, §70.1 item 6; whitepaper §7 constitution)

**R1.10** The platform writes and maintains the open-source client, node and contracts and receives its disclosed share of each payment (R4.1, R4.9). It has no privileged settlement role: no contract function is callable only by it, and claims succeed with every node it runs switched off. It is the canary operator at first, a disclosed role. It also runs Unbrowse's core infrastructure beside the network: the onboarding sponsor and its sign-up page (R9.17), usage telemetry and the release channel. None of it is on the call path, and none of it can move a balance or change a route (R11.13). *(contract)* (whitepaper §17; spec §47.1 item two, §70.1 item 9)

**R1.11** A node in light mode searches, pays and learns, but serves nothing for others. It has the same wallet, identity and vouchers as any node, and while it only pays it posts no bond. (whitepaper §8, §10)

### 1.2 Wallets and identity

**R1.12** One wallet owns a person's nodes, agent keys, entry bond and earnings. The protocol has no accounts, passwords or user database. (spec §10; whitepaper §13)

**R1.13** Any wallet will do, and the protocol treats every kind alike: a passkey smart wallet created by the node app (by default a Circle Modular Wallet on Arc), a wallet the person brings, or an embedded wallet created through Privy on the website. No contract, node or route depends on Privy, and a Privy wallet can be exported or replaced. *(client)* (spec §10; whitepaper §13)

**R1.14** Each wallet registers exactly one ERC-8004 identity (an ERC-721 token with its `agentId`) in Arc's Identity Registry. The token can be transferred, but a bond and a record cannot move with it: a moved identity has left (R6.21). Agents are not registered individually: every call traces from agent key to wallet to identity. (spec §25.4)

**R1.15** The identity's on-chain metadata, set with `setMetadata`, holds its nodes' libp2p peer IDs and addresses under the keys `unbrowse.peerId`, `unbrowse.addrs` and `unbrowse.version`. Its registration file lists, under `services`, each node's libp2p endpoint and optionally an MCP endpoint, and declares `supportedTrust: ["reputation", "crypto-economic"]`. Clients find peers, and the nodes that serve a contributor's entries, from this metadata; there is no bootstrap list. A node joins and admits peers as R7.24 and R7.26 say. *(client)* (spec §25.4; whitepaper §8, §13)

**R1.16** Bonds and deposits are held in the Settlement contract, keyed by `agentId`. Every payout goes to `getAgentWallet(agentId)`. The identity registry holds no money. The protocol does not use ERC-8004's Validation Registry. *(contract)* (spec §25.4; whitepaper §13)

**R1.17** Removed (spec §51). It fixed a node's ring position; there is no ring.

**R1.18** The wallet signs a certificate for each node it owns, binding the node's peer key to the wallet's identity. A node accepts another node as its owner's only on such a certificate. Vault replicas and session records are encrypted to the owner's node keys and never published. *(client)* (whitepaper §8, §13)

**R1.19** The website signs in with a signed message (Sign-In with Ethereum, EIP-4361) from the wallet. *(client)* (whitepaper §13)

*Informative.* Today's site signs in by email link; wallet and Privy sign-in are planned (spec §10).

### 1.3 Agent keys and grants

**R1.20** An agent acts only through an agent key the wallet has granted: `g = (pk_agent, cap, expiry)`. The wallet authorises the grant on-chain against its funded USDC deposit with `authorizeAgent(agent, cap, expiryBlock)`, with the expiry counted in blocks, and may revoke it with `revokeAgent`. *(contract)* (A12; whitepaper §17)

**R1.21** Agent keys are plain signing keys, so the contract and any node check a voucher with one signature recovery. *(contract)* (whitepaper §13)

**R1.22** The contract pays no line from a voucher signed by a key beyond the key's cap, after its expiry, or after its revocation. A server MUST reject such a voucher before releasing a body. *(contract; client for the server check)* (A12; whitepaper §10, §17 step five)

**R1.23** Agent keys are derived on the device from a root secret that the user's passkey unlocks; the vault key is derived from the same root and is never the wallet key. *(client)* (whitepaper §8)

**R1.24** A signed-in call needs an authorisation that names an agent, a site, what the agent may do, a cap and an expiry. It holds on every node the owner runs. Public routes need none. The node holding the session checks the authorisation, makes the call and returns only the result; cookies, tokens and passwords never leave the owner's nodes. *(client)* (whitepaper §8)

**R1.25** A node treats any state-changing request as a write, whatever its label, and holds it to the key's caps. *(client)* (whitepaper §5, §17 step two)

### 1.4 Deposits, withdrawals and time

**R1.26** The Settlement contract holds deposits in USDC, the ERC-20 on Arc, and accepts no native value. *(contract)* (spec §41.1; whitepaper §17)

**R1.27** A withdrawal is paid 2 epochs after it is requested, after the lines claimed against the deposit in that time. What is left of a deposit after a key is revoked is withdrawable on the same delay. The delay is constant. *(contract)* (Annex B; spec §41.1; whitepaper §13)

**R1.28** One epoch is 24 hours, counted in blocks, never in timestamps. Epochs are used only for timing: the withdrawal delay, vesting and unbonding, the free-failure cap's window, and the liveness schedule (R7.12). *(contract)* (spec §26.1; whitepaper §10, §17)

**R1.29** A node funds its deposit from what it earns or from its owner, by card or with USDC on Arc; USDC from another chain MAY come through Circle Gateway or CCTP, and nothing in the protocol depends on either. Paying for calls never touches the pool. The node buys UNB only for an entry bond posted up front or when its owner asks. *(client)* (spec §41.1; whitepaper §10)

**R1.30** The node app shows prices, balances, budgets and caps as exact dollar amounts, and the entry bond in UNB with a dollar estimate at the pool's price that no rule reads. *(client)* (spec §41.1; whitepaper §10)

### 1.5 Confirmations

**R1.31** The node pays route fees, skill calls and execute prices from the deposit without asking, each at most the owner's per-fetch maximum ($0.05 by default, set in the CLI, SDK or app). It asks its owner to confirm in the node app, with the device's passkey or biometric, before: any other payment over the key's confirmation threshold (default $25.00), such as a site's checkout; a payment whose amount the node cannot read; signed-in data moving to another site; and creating the owner's first account on a site. Other writes run within the key's caps without confirmation. *(client)* (Annex B; whitepaper §8)

**R1.32** A confirmation not answered within 5 minutes counts as declined. *(client)* (Annex B)

### 1.6 Proof of personhood

**R1.33** Proof of personhood is optional for every participant. One rule uses it: a failure report, or a bad rating on a paid line, counts in shared reputation only from a payer verified as a person, at most 1 per route per day. (Its use for extra trial credit was removed by spec §70.1 item 6.) *(client)* (spec §38.4 item six, §47.1 item eight, §25.1; whitepaper §10, §17)

**R1.34** Which proofs of personhood count (spec §25.1 names Gitcoin Passport and World ID), and how a verified person is bound to a wallet, is OPEN (owner). (spec §25.1)

*Informative.* The public record shows that some wallet paid for a route, never which person stands behind an agent key. Grants and deposits come from one wallet, so payments by its agents can be linked to it (whitepaper §13).


## 2. Routes, entries and listing

### 2.1 The route record

| Symbol | Field |
|---|---|
| `d` | domain the route calls |
| `m` | HTTP method |
| `u` | endpoint template |
| `θ` | parameter schema |
| `a` | session type: none, cookie or bearer token |
| `v` | version |
| `h` | content hash of the route body |
| `j` | contributor |
| `σ` | response shape: field names and types |

**R2.1** A route entry is the record `e = (d, m, u, θ, a, v, h, j)`. The body that `h` commits to holds what the call needs beyond the mapping: header recipes, the response schema, extraction rules and derivations (R2.9). A route describes how to make a call; it is never a copy of a response. (A1; whitepaper §5)

**R2.2** The session type `a` names the kind of session a call needs. An entry never carries the secret itself: no cookie, token, password or session value. (A1; whitepaper §5)

**R2.3** A route is identified by `id(e) = H(d ∥ m ∥ u ∥ σ)`. Calls to the same endpoint that return the same shape are one route, whatever parameters they use. Nobody owns a route: any number of entries, from any contributors, compete for one route identity. (A2; whitepaper §5)

**R2.4** An entry is named by the content identifier of its body: the hash of the body with a short prefix naming the hash function. The same body always has the same identifier and any change gives a different one. An exact copy has the same identifier and is credited to the earliest listing (R2.18). A changed copy of a body competes as a new entry, listed later than the original. (whitepaper §5, §6, §10; spec §51.3)

**R2.5** Which bytes the content identifier covers is OPEN (owner): the whitepaper names an entry by the hash of its body "normalised so that reordering or reformatting does not change it" (§5), and has clients check the body they are served against the same `h` (§6). The hash `H` of R2.3, the hash in the content identifier, and the normalisation are not specified. (whitepaper §5, §6)

**R2.6** A version never changes once published. A fixed or changed route is a new entry with a new identifier. A contributor's new version of its own entry records the version it supersedes. Caches MAY keep a version indefinitely. (whitepaper §5, §6)

**R2.7** A route body is data, never code. A client refuses a body that carries code, and sends a route's request, and any session value, only to hosts bound to the site the agent asked for (R2.27, R2.28), with only those hosts' cookies. The site of a call is the site the agent's intent names (R3.2's scope stage). *(client)* (whitepaper §13, §17 step two; spec §62)

### 2.2 Learning and publishing

**R2.8** A node learns routes only from its owner's own browsing and from its agents' work for its owner, under the owner's own sign-in. It never runs on another person's credentials. The owner MAY pause indexing or exclude a site at any time. *(client)* (whitepaper §8)

**R2.9** A route is a graph. The node traces every value a call sends to its source: an earlier response, a cookie or stored value, a user input, a generated timestamp or ID, or a computation the page runs. A value the page computes in JavaScript or WebAssembly is stored as a derivation that names the site's script by URL and content hash, its entry function and its inputs, and is recomputed in a sandbox at call time. Only an input that needs a real browser runs as a step in the user's own browser. *(client)* (whitepaper §5)

**R2.10** Before publishing, the node removes cookies, tokens and authorisation headers, replaces concrete values with schema types, turns values tied to the contributor's account into parameters, and discards response bodies. *(client)* (whitepaper §5)

**R2.11** A deterministic, open-source compiler turns the node's recording into the route body, so anyone can recompile a recording and check the result. A recording that contains a credential is rejected before publishing; a published body that contains one is provable fraud. *(client)* (whitepaper §8, §9)

**R2.12** The node re-checks each recording in a cookieless context before publishing, using public hosts only and refusing private and loopback addresses. It checks robots rules before and during a run and applies a per-site rate limit. *(client)* (whitepaper §8)

**R2.13** Routes learned behind a sign-in, and routes that change state, are listed like any other. Another user calls a signed-in route under its own sign-in. *(client)* (whitepaper §5, §13)

**R2.27** A host is bound to a site when one of these holds:
- (a) **Same site.** The host has the site's registrable domain under the Public Suffix List, its private section included, in the version the client release pins. A tenant of a shared host (`x.herokuapp.com`) is its own site and binds no other tenant.
- (b) **Declared by the site.** The site's verified owner lists the host in its site policy (R4.17), which an owner proven only by HTTP witnesses may do only once its binding is seasoned (R4.15 step 6); or the site serves a Related Website Sets file (`/.well-known/related-website-set.json`) that lists it; or a top-level page of the site, served over HTTPS, sends a `Content-Security-Policy` whose `connect-src` names the host exactly. A wildcard or scheme source in `connect-src` binds nothing on its own.
- (c) **Seen by the client's own browser.** The client loads a top-level page of the site in its own browser, cookieless for a public route and under the owner's own sign-in for a signed-in one, and sees a request from the page's main frame to the host succeed. That binds the host for public calls. It binds the host for signed-in calls only if the site's own code made the request: a script served by the site or by a host bound for signed-in calls, or code such a script evaluated. A request made by a third-party script the page loaded, such as an ad, a bot check, a consent manager or a chat or video widget, binds the host for public calls only. Such a binding holds for 30 epochs and is re-checked when it lapses, when a call through the host fails, or when the script that made the request changes. On a shared host whose tenant is in the path, it binds the host and the path prefix seen, never the whole host.

Kinds (a) and (b) bind a host for both public and signed-in calls. A host's own CORS headers bind nothing: the host is the party under test, and `Access-Control-Allow-Origin` is its own claim. Observations published by other nodes bind nothing either. A client MAY use them to choose which hosts to check. *(client)* (spec §62)

**R2.28** A client refuses a call that needs a sign-in to a host not bound to the site for signed-in calls. To a host bound for them only by kind (c), it sends only the session values the site's page was seen sending to that host. To a host not bound at all, it sends a public call only when the agent names the entry, with no session value and no input the agent marks sensitive, and tags the result "host not verified". A host built at call time, from a parameter or an earlier response, is checked as the concrete host before the call. A call the host check refuses is never made, so it makes no line: it is neither a pass nor a failed use, and the client skips the entry for that site until the host is bound. On every call, bound or not, the client checks each redirect hop under R2.27, uses HTTPS only, refuses a host that resolves to a private, loopback, link-local or cloud-metadata address after DNS resolution, and fetches a derivation's script (R2.9) only from the site or a bound host, matching its pinned hash. *(client)* (spec §62)

**R2.29** A client without a browser binds hosts by kinds (a) and (b). It MAY also accept a binding of kind (c) checked by another node of the same owner, shown by that node's certificate (R1.18), and never one checked by another owner's node. *(client)* (spec §62)

*Informative.* Binding needs evidence from the site, the one party an attacker cannot stand in for: its domain, its own declaration, or its own page seen calling the host. Kind (c) carries the host's CORS check with it, since the request only succeeds in the browser if the host accepted the site's origin. Most sites declare nothing, so kind (c) is what binds most APIs on other domains. The measurement in spec §62.7 (`sim/host-binding-2026-10-29/`) found that site declarations name few of the data hosts pages call on other domains, that third-party scripts call most of the rest, and that the signed-in rule still binds the site's own data hosts on almost every page; the sister domains it misses are what site declarations are for.

### 2.3 Listings

**R2.14** A listing is a record signed by its contributor's key, carrying the route identifier, the content identifier of the body, the contributor's `agentId`, the version, the version it supersedes if any, and a commitment to its terms: description, response shape and price schedule (`Listing { routeId, contentId, agentId, version, terms, sig }`). A skill is listed the same way. (whitepaper §6, §17)

**R2.14a** A node shares by default: it lists a route it learned once the route has proved itself, unless its owner opted out. In `used` mode, the default, a route is listed once it has passed on 3 different days or 5 times, at most 5 listings a day. In `all` mode, which the owner opts in to, a route is listed after its first passed run, at most 20 a day. The owner MAY opt out for every route, for a site, or for one route. Turning sharing off delists nothing; delisting is a separate signed withdrawal (R2.16). The node tells its owner once, on first run, that it shares and how to stop. Nothing of the owner's session goes with a listing (R2.10). *(client)* (spec §70.1 item 3)

**R2.15** Listing is free. It writes nothing to the chain per listing, locks nothing and needs no bond. Nodes spread listings between them over the peer-to-peer network, through the hash table by site (R7.9, R7.21). The chain sees only roots (R2.17), where one write covers any number of listings, and a listing itself only at its first claim (R2.18). That keeps sharing free of gas, so a node can share by default (R2.14a). A client checks each listing's signature against its contributor's ERC-8004 identity and ignores a listing with a bad signature or in no posted root. *(client)* (spec §38.2, §50.1 item two, §70.1 item 4; whitepaper §6, §17 step three)

**R2.16** Listings only accumulate; nothing is overwritten or assigned an owner. A listing is live until its contributor signs a withdrawal, its site delists its routes, or a fraud proof ends it. Clients consider only live listings. Republishing restores a withdrawn listing. A fraud proof ends the listing for claims. *(client; contract for fraud)* (whitepaper §6, §17)

### 2.4 Listing roots and priority

**R2.17** Anyone may post the Merkle root of a batch of listing hashes with `postRoot`, at any time, with no bond. A root `R_t` posted at block `t` proves only that each listing under it existed by block `t`. The poster publishes the root's leaf list, which spreads with the listings. *(contract)* (A21; spec §38.2; whitepaper §6)

**R2.18** For a content identifier `c`, the credited listing is the one in the root with the lowest `t` that holds a listing of `c`, ties broken by leaf order. The contract learns of a listing only at claim time: the first claim for `c` carries the listing, its signature and its proof of inclusion in a root, and records the contributor `c` is credited to. Anyone may show, with `correctCredit`, an earlier root holding a listing of `c`; later claims are then paid to that listing's contributor. *(contract)* (A21; whitepaper §6, §10, §17)

**R2.19** A contributor's node posts a root holding its own listing's hash at first listing, before it spreads the listing, so no copy can precede it. Its write fee is repaid to the relayer from the node's first claim batch. A relayer MAY decline to wait for repayment. *(client)* (spec §38.2; whitepaper §6)

**R2.20** The rewards reserve posts one root every 1 hour, so a contributor that will not front the gas waits at most that long before it spreads its listing. Any node MAY post more often at its own cost. (spec §38.2; Annex B)

**R2.21** An identical copy is the same entry, and only its first publisher sets its price. *(client)* (whitepaper §10)

*Informative.* Listing priority (A21) is not machine-checked.

### 2.5 Descriptions and search data

**R2.22** A route's description and examples are written by the contributor's own agent. They are claims: clients use them to find candidates for an intent, never as evidence that a route works. Evidence comes only from paid use and its ratings. *(client)* (whitepaper §5, §10)

**R2.23** A description is at most not set long, a limit published with the ranking function. The limit is OPEN (owner). (Annex B)

**R2.24** Contributors never supply embeddings. Embeddings are computed with a pinned open model from the descriptions and response shapes in the signed listings, and are never stored or published. Recall indexes the response's field names alongside the description. *(client)* (whitepaper §6, §10)

**R2.25** A client passes a description that contains instructions to a model only as quoted data. *(client)* (whitepaper §17 step two)

**R2.26** An index node, or any node that wants the whole registry, MAY start from a registry snapshot published by any index node, checked against the posted roots and their leaf lists, and then follow new listings and roots. An ordinary node needs no snapshot: it finds listings by site (R7.21). *(client)* (spec §25.3, §53.1 item 3; whitepaper §10)


## 3. Calling and paying

### 3.1 Finding an entry

**R3.1** An agent with an intent tries, in order: its own cache and its own routes; the listings for the intent's site, found through the hash table (R7.21), or an index node when the intent names no site, through candidate selection (R3.3); and its own browser, through the node. A route learned in the browser is listed as a new entry (R2.15). *(client)* (whitepaper §3, §10)

**R3.2** Candidate selection runs in four stages: scope (domain or URL match), recall (BM25 and embeddings, merged by reciprocal rank fusion, over routes and skills), rank (the energy score of A9) and tie-break (a judge model, only when the top candidates are close). Candidates below a confidence threshold are dropped. The ranking function is part of this specification and is versioned, so two clients holding the same registry and the same intent rank the same way. *(client)* (whitepaper §10)

**R3.3** Among recalled candidates `C(x)` for intent `x` whose price fits the agent's budget `p̄`, the client picks `r* = argmin_{r ∈ C(x), p_r ≤ p̄} E(x, r)`. The client never pays more than the agent's maximum price. *(client)* (A8, A9)

**R3.4** On every intent, whether or not a working entry exists, an exploration share `ε` of picks (5%) goes to unverified entries (R3.36), in proportion to their contributor's reputation. Exploration picks are made only for payers within the free-failure cap (R4.20), so a failed one costs the payer nothing, and never on an entry that changes state (R1.25) or needs a sign-in. When an intent has no unverified entry, every pick follows R3.3 and R3.8. *(client)* (A8; spec §38.4 item five, §61; Annex B)

**R3.5** No rule reads stake or bonds when ranking or picking an entry or a server. Stake never enters `E`. *(client)* (A8; whitepaper §7 constitution; `Unb.pick_ignores_stake`)

**R3.6** An entry whose wallet has reached its capacity is skipped for paid picks until the next epoch, and the next candidate is chosen. *(client)* (A8, A18; spec §33.2)

**R3.7** A client that queries an index node treats it as untrusted: every candidate MUST come with its signed listing and its proof against a posted root, and the client re-ranks the top candidates itself with the reputation and prices it reads. Querying a second index node, or checking a root's leaf list, catches omissions. The same holds for a site's providers (R7.21). *(client)* (whitepaper §10; spec §53.1 item 2)

**R3.8** Among the entries of one route, the default pick follows the weighted pass rate with an incumbent prior, never volume or pick share. *(client)* (A8; spec §47.1 item seven)

**R3.36** A client shows every live entry of a route, not only the default, with the default first. An entry with fewer than 30 counted uses (R5.18) is tagged unverified. An entry off the ranking (R7.12) is shown as unavailable and is not called. An entry ended by a fraud proof (R6.16), or on a route its site has delisted (R4.17), is not live and is not shown as callable. *(client)* (spec §61)

**R3.37** An agent MAY call an unverified entry by naming it, or on a retry after the default failed. A client calls an unverified entry that changes state (R1.25) only when the agent names it, never as an exploration pick or a retry. Like every entry, an unverified one is called only under R2.28: a call that needs a sign-in goes only to hosts bound to the site (R2.27). Evidence from these uses counts under R5.18 like any other. *(client)* (spec §61)

*Informative.* An agent gains from a route only when `f_r < (1 − p_r)·c_b`: the incremental fee is below the browser discovery cost `c_b` times the probability that a candidate succeeds. Summed over calls, the network cannot earn more than it saves the agents that use it (A10; `Unb.revenue_below_savings`).

### 3.2 Fetching route details

**R3.9** The client reads an entry's content identifier from the contributor-signed listing, checked against a posted root, never from the node that serves the body. It fetches the body from the entry's server (R7.1), checks its hash, and discards a body that does not match. If the server sends no body, the try is a failed use and the client tries the next entry (R3.19, R7.9). *(client)* (whitepaper §6; spec §51.1 items 1 and 3)

**R3.10** To read a body, the client signs a voucher covering the detail fee (and the skill call, if it also fetches a skill), or signs a pay-on-fetch authorisation (R4.30), and presents it to the entry's server, which releases the body on payment (R7.5). If no entry for the intent serves a body, the agent uses the browser and relearns the route (R7.17). *(client)* (spec §51.1 items 1 and 3, §54.1; whitepaper §10)

**R3.11** A server releases a body only against a voucher that covers the fee at the price the entry's schedule gives that payer. Before releasing, it checks through any Arc RPC that the payer has a funded deposit, no pending withdrawal that would empty it, and an authorised, unexpired, unrevoked agent key, and whether the payer is within the free-failure cap (R4.21). *(client)* (whitepaper §10, §17 step five)

**R3.12** The client caches fetched details and reuses them across tasks with no new detail payment while that version works. A detail fee is paid only on a cache miss. *(client)* (spec §11.1; whitepaper §10, §17 step five)

### 3.3 Vouchers and receipt lines

**R3.13** A voucher is an EIP-712 message signed by the agent key: `Voucher { payer, agent, epoch, cumulative, lines, passedLines, receiptRoot, sig }`. `receiptRoot` is a Merkle root over its receipt lines. `lines` and `passedLines` make each payer's failure rate public. Nothing goes on-chain per call. *(contract)* (whitepaper §10, §17; spec §27.8)

**R3.14** A receipt line is `Line { entry, kind, amount, passed, author, domainHash, server, unanswered }`. `kind` is detail, skill or execute. `server` names the node that served the use; `unanswered` marks a request the entry's server did not answer (R7.11). Every payment carries exactly one line. *(contract)* (whitepaper §10, §17; spec §51.3)

**R3.15** A detail fetch is added as a line when it happens; the next voucher marks whether the call passed. A line signed as passed stays claimable whatever later vouchers say. *(contract)* (spec §27.8; whitepaper §10)

**R3.16** How the epoch commit-reveal of pass/fail reports (spec §47.1 item one) applies to the `passed` flag of a receipt line, which a payee must present to claim, is OPEN (owner). (spec §47.1 item one; whitepaper §10)

### 3.4 Pass and fail

**R3.17** The caller's client checks each call mechanically and signs the result into the line. A line passes only if: the status is in the route's declared success codes (`2xx` by default); the final URL is on a host bound to the site (R2.27), with no redirect to a sign-in or challenge host; the response validates strictly against the route's response schema, required fields present; at least one declared result field is non-null, unless the route declares it may be empty; and, for signed-in or state-changing calls, a structural hash of the response (sorted path and type pairs, no values) matches the route's declared shape. Otherwise the line fails. *(client)* (whitepaper §10)

**R3.18** A node MAY ask its decision model whether a response is real content and whether it answers the intent. The model can only turn a pass into a fail. The code check stands if the model is unavailable, and signed-in content never leaves the node for it. *(client)* (whitepaper §10)

**R3.19** If a call fails, the client falls back to the next-best entry for the intent, then the one after, and drives the browser only when no entry works. A try that gets no body is a failed attempt (R7.11). The failed attempt's line is marked failed and pays under R4.22. *(client)* (whitepaper §9, §10)

**R3.20** An execute line is marked passed only for a call that passed its check. *(client)* (whitepaper §17 step five)

**R3.21** Ratings never decide payment; the mechanical check does. For a state-changing route, the caller's client runs the skill's read-back after a delay and folds its result into the rating; there is no refund after the fact. *(client)* (whitepaper §10)

### 3.5 Direct claims

**R3.22** Each payee claims directly with `claim` or `claimBatch`: it submits a receipt line, its Merkle proof and the payer's voucher signature. The contract checks the signature, the agent key's cap and expiry (R1.22) and the proof. A claim for a detail or skill line also carries the entry's signed listing and its proof of inclusion in a posted root (R2.18). *(contract)* (A20; whitepaper §10, §17)

**R3.23** The contract pays a claimable line once, from the payer's deposit, in USDC, split under chapter four's rules, and marks it spent; a claim on a spent line reverts. Whatever order claims arrive in and however often one is repeated, the total paid never exceeds what was signed for and is payable under these rules; payees together never receive more than the deposit; and when the deposit covers what was signed as passed, every payee is paid in full. *(contract)* (A20; `Unb.claimOne_conserves`, `Unb.claims_bounded`, `Unb.claims_within_deposit`, `Unb.spent_line_pays_nothing`, `Unb.spent_forever`, `Unb.covered_lines_paid_in_full`)

**R3.24** A claim is final when it is made. *(contract)* (whitepaper §10)

**R3.25** Each claim updates the payer's record (lines, failed lines, sites, first epoch) and the entry's served and unanswered counts (R7.11). *(contract)* (whitepaper §10, §17)

**R3.26** Lines MAY be claimed in batches through a relayer. The relayer's fee comes out of the batch's payout, so a payee with an empty deposit can claim, and its first batch pays its first write fees. *(contract)* (whitepaper §10, §17; `Unb.fee_from_payout_conserves`)

**R3.27** A payee's share vests 14 epochs before it can be withdrawn. A wallet whose bond is short has part of each claim withheld into its bond under the bond rules. *(contract)* (spec §33.2, §41.1; `Unb.withhold_pays_at_least_half`)

**R3.28** Payees SHOULD claim within 2 epochs of a line being signed: a withdrawal requested by the payer is paid after that delay and only the lines claimed by then are paid ahead of it. *(client)* (whitepaper §10)

### 3.6 Currency and prices

**R3.29** Detail fees, skill calls and execute prices are set in dollars and paid in USDC. Deposits, agent caps, vouchers, receipt lines and claims are in USDC. Nothing is converted and no price feed sits on the payment path. *(contract)* (spec §41.1; R0.6)

**R3.30** Each contributor sets the price of its own entry's details, each skill author the price of its skill call, and each verified site the execute price for its domain. The protocol sets no default price and no floor beyond USDC's smallest unit, $0.000001. (spec §41.1; whitepaper §10)

**R3.31** An entry's price schedule is published with its listing and MAY depend on the payer's public record: its age and its failure rate. Clients rank on the price the schedule gives them; servers release bodies at that price or refuse the payer. *(client)* (whitepaper §10)

**R3.32** A verified site owner MAY set a floor on the detail fee for its routes with `setSitePolicy`; the default client honours it. *(contract stores; client honours)* (whitepaper §11, §17)

**R3.33** The client's suggested detail-fee price is $0.01 a fetch, shown in the app. It is a client default, not a protocol rule; each contributor sets its own. *(client)* (spec §41.1, §38.4 item four; Annex B)

**R3.34** Search is free. Running a route is free unless its site has opted in to an execute price (R4.11). A skill call is paid only when the agent fetches the skill's workflow definition. *(client)* (whitepaper §9, §10)

**R3.35** Removed (owner, 30 October 2026; spec §72). It made a line paid from fee credit pay nobody; there is no fee credit. `Unb.credit_pays_nobody` and `Unb.credit_farming_gains_nothing` are kept as history.

*Informative.* A fee fixed as a count of UNB was considered and rejected: it would move customers' costs with the token (whitepaper §10).


## 4. Fees and the split

### 4.1 The detail-fee split

| Share | Paid to | Symbol |
|---|---|---|
| 55% | the contributor credited for the entry (R2.18) | `φ_c` |
| 30% | the escrow of the route's domain (R4.13) | `φ_s` |
| 5% | the serving share: the node that served the line, often the contributor (R4.3) | `φ_h` |
| 5% | the platform | `φ_q` |
| 5% and the rounding remainder | swapped for UNB and burned (R4.6) | `φ_b` |

**R4.1** A detail line of price `p`, counted in USDC's smallest unit ($0.000001), is split `c(p) = ⌊φ_c·p⌋`, `s(p) = ⌊φ_s·p⌋`, `h(p) = ⌊φ_h·p⌋`, `q(p) = ⌊φ_q·p⌋` and `b(p) = p − c(p) − s(p) − h(p) − q(p)`. *(contract)* (A16; spec §47.2)

**R4.2** The parts add up to the price exactly, the burn is at least `φ_b·p`, and the burn is at least one unit whenever `p` is positive. Rounding costs the contributor less than one unit per line. *(contract)* (A16; `Unb.split_conserves`, `Unb.burn_at_least_twentieth`, `Unb.burn_pos`, `Unb.contrib_rounding`)

**R4.3** The serving share `h(p)` of a passed line is paid to the node the line names as its server (R3.14), often the contributor. On a failed line within the free-failure cap it is paid to nobody; beyond the cap the line pays as a passed line (R4.22). *(contract)* (A16; spec §47.2, §51.1 item 2)

**R4.4** The split is constant: fixed in the immutable contracts, and changed only by a new deployment that users choose to move to. That the website whose API a route calls has a share of every detail fee is permanent. *(contract)* (spec §47.2; whitepaper §7 constitution, §11)

**R4.5** Each share is paid in USDC to `getAgentWallet(agentId)` of its payee, except the website's share, which accrues to its domain's escrow (R4.13), and the burn share (R4.6). On a passed detail line, the contributor share is split between the contributor credited for the entry (R2.18) and the route's pool (R6.25). *(contract)* (spec §25.4, §41.1)

### 4.2 The burn

**R4.6** The burn share is paid in USDC into the contract's burn buffer at claim time. Once per epoch anyone MAY call `burnBatch`, which swaps the buffer for UNB through the routed pool, at most 0.5% of the pool's USDC reserve at a time, and burns the UNB. What the cap leaves stays in the buffer for the next epoch. The caller is reimbursed from the buffer at gas plus the relayer margin (R1.7). The swap pays the pool fee (4% at launch). The burn pays no one; no share is paid for holding UNB. Batching was chosen over a swap at each claim because it is cheaper: one swap an epoch, less gas and less price impact per swap, and a swap that can't run waits in the buffer. *(contract)* (spec §41.1, §47.2, §63, §70.1 item 5; whitepaper §11)

**R4.7** The burn is a buyback funded from fees and is disclosed as one. (spec §41.1)

**R4.8** The burn swap is batched once per epoch and sized against the pool's own reserves (R4.6), so no price feed is read and a claim of a few cents never pays for a swap of its own. Whether the batch also sets a minimum output is OPEN (owner). (spec §41.1, §63)

### 4.3 Skill calls and execute prices

**R4.9** A skill line or an execute line of price `p` is split `⌊φ_a·p⌋` to the skill's author or the site, `⌊φ_p·p⌋` to the platform, and the remainder to the burn, with `φ_a` = 90%, `φ_p` = 5% and the burn at least 5%. The parts add up to the price exactly. This split is constant. *(contract)* (spec §33.1 item two, §47.2; A16; `Unb.call_split_conserves`, `Unb.call_burn_at_least_twentieth`)

**R4.10** A skill call is its own line, paid only when an agent fetches the skill's workflow definition. When no skill is used, nothing is paid for one, and the route's contributor keeps the whole contributor share of 55%, split under R6.25. *(contract)* (whitepaper §9, §11)

**R4.11** Only a site that has proved control of its domain with DNSSEC (R4.14), or by HTTP witnesses with a seasoned binding (R4.15 step 6), MAY set an execute price, with `setSitePolicy`. Its share is paid to its wallet directly, with no escrow. The site enforces the price itself with the receipt rule: it admits agent traffic only with a signed receipt naming a paid execute. *(contract; site for enforcement)* (whitepaper §11, §14, §17)

### 4.4 Website escrow and domain claims

**R4.12** A website needs no bond to receive its share or its execute price. *(contract)* (A11; whitepaper §11)

**R4.13** For each claimed detail line on domain `d`, the contract adds the website's share to that domain's escrow: `E_d ← E_d + Σ_{r: d(r) = d} s(F_r)`. Skill calls are excluded. Escrow accrues whether or not the site has heard of the protocol. *(contract)* (A11; whitepaper §11)

**R4.14** A site owner claims its domain's escrow with `claimEscrow`, by an on-chain DNSSEC proof of a TXT record at `_unbrowse.<domain>` naming its wallet. `escrow.wait` (14 epochs) after a wallet is first proven, the accrued escrow is released to it (`releaseEscrow`) and later shares are paid to it directly. Only a proof signed later than the last one accepted may name another wallet, and the wait starts again for it. The wait is fixed when the contracts deploy. A DNSSEC proof replaces an HTTP binding (R4.15) whatever wallet it names, before that binding seasons or after, and its wait starts from the proof. *(contract)* (A11; spec §27.8; whitepaper §11, §17; Annex B; roadmap item 8)

**R4.15** A domain without DNSSEC proves control by HTTP witnesses: bonded nodes fetch `https://<domain>/.well-known/unbrowse-escrow`, whose line `wallet=0x` and 40 hex digits names the wallet, and say on chain what they found. The contract (`Domains`) holds the deposits, draws the witnesses, counts them, holds and slashes their answer deposits, runs the challenge and pays out. Witnessing never touches a bond: a filled bond only makes a wallet eligible, and only an answer deposit is ever at risk. *(contract; client for the fetch)* (whitepaper §11; roadmap item 8, owner sign-off 2026-11-01)
1. **Request.** Anyone MAY ask for a domain to be bound to a wallet (`requestDomain(domain, wallet)`), the domain in the canonical form a DNSSEC proof uses, with a deposit of `domain.deposit` (2% of `bond.floor`) in UNB. A domain proven with DNSSEC can't be asked for; one bound by HTTP only once its binding has seasoned (step 6), for another wallet; one domain has one open request at a time. The request fixes its seed block, `domain.seed_delay` (8) blocks after the block that holds it.
2. **Draw.** Once the seed block is mined, anyone MAY draw (`draw`). `domain.witnesses` (5) witnesses are drawn by the seed block's hash from the enlisted witnesses as they stood at the request: wallets whose bond is filled to its base price, that haven't left or been marked by a fraud proof, and that hold, and have let `Domains` take, an answer deposit (step 3). The requester, the wallet asked for, and any wallet that is an agent key of either, or has either as its agent key, are never drawn; for a re-check, neither are the first witnesses nor the first requester. A draw that finds too few in `domain.max_probes` (64) tries ends the request with its deposit returned. A seed block whose hash is gone (older than `domain.draw_history`, 8,191 blocks, from EIP-2935) ends it with its deposit burned, so waiting never draws again.
3. **Attest.** Each drawn witness fetches the file and commits to the wallet it found, or to none, within `domain.commit_window` (1 epoch) of the draw, posting an answer deposit of `domain.stake` (10% of `bond.floor`) in UNB from the wallet's own UNB, which `Domains` holds. Its bond must still be filled to its base, and is never taken from. It reveals its answer once every witness has committed or the commit window is over, before `domain.reveal_window` (1 epoch more) ends. A witness that couldn't reach the site gives no answer: it loses nothing and isn't paid. Every witness that reveals is paid `domain.witness_fee` (0.2% of `bond.floor`) from the round's deposit, whatever it found.
4. **Bind.** When `domain.majority` (3) reveals name the wallet asked for, the domain is bound to it by HTTP, its shares are held for `escrow.wait` (14) epochs, the escrow it holds then is recorded as its backlog, and the deposit is returned less the fees. The answer deposits of the witnesses who named it stay held until the binding seasons (step 6); the others are returned at once. When fewer agree, the request fails, the rest of its deposit burns, and every answer deposit is returned. A request whose majority agreed after a DNSSEC proof of the domain binds nothing, and its deposit is returned less the fees.
5. **Challenge.** Until the binding seasons (`domain.seasoning`, 90 epochs from it), anyone MAY pay `domain.recheck` (10% of `bond.floor`) for a re-check by fresh witnesses (`recheck`), drawn and answering as in steps 2 and 3; one at a time, and none once it has seasoned. While one is open, nothing is paid to the bound wallet. If `domain.majority` of its reveals don't name the bound wallet, the binding is overturned: the domain is unbound and its policy cleared, each first witness who named the wallet loses its answer deposit, `fraud.reporter_share` (25%) of what they lose goes to the challenger and the rest is burned, and the challenger has its deposit back less the fees. No bond is touched. Site shares paid to the wallet before an overturn stay paid; later shares follow the new result, and accrue to the escrow while the domain is unbound. Otherwise the binding stands and the challenger's deposit goes to the witnesses: the fees, then equal parts to the first witnesses whose answer deposits are still held. A DNSSEC proof overrides the binding at any time (R4.14).
6. **An HTTP-proven owner.** It is paid the shares earned after its binding: what accrued in the first `escrow.wait` epochs is released to it once they have passed with no re-check open, and later shares are paid to it as lines are claimed. It MAY set a fee floor and delist its routes at once (R4.17). It MAY set an execute price (R4.11) or declare hosts (R2.27 (b)) only once its binding has stood `domain.seasoning` (90) epochs with no re-check open, or after a DNSSEC proof. It is never paid the backlog: that waits for a DNSSEC proof, which makes the domain's wallet a full owner and releases it under R4.14's wait.
7. **Release.** Both proofs release escrow through one function, `releaseEscrow`, and Settlement pays the site share wherever `Domains.payee` names, else into the escrow. The 14-epoch wait (`escrow.wait`) applies to an HTTP binding's shares as to a DNSSEC proof's: a re-check after it no longer holds back what was paid. The answer deposits a bound request still holds are returned (`release`) once nothing can overturn it: the binding has seasoned with no re-check open, or the domain is no longer bound by that request.

*Informative.* Randomness on Arc, read from Arc testnet's and Arc mainnet's public RPC on 1 November 2026: `mixHash`, and so `prevrandao`, is zero in every block sampled; `parentBeaconBlockRoot` equals the parent's hash; blocks come about every 0.51 seconds from proposers seen rotating among about 12 on testnet and 18 on mainnet; and EIP-2935's history contract is deployed. So the seed is the hash of the block 8 after the request: the requester can't know it when it asks, and whoever draws, whenever, draws the same witnesses. The bias left is the proposer's of that one block, which can try orderings of its transactions and pick a hash; using it needs a validator colluding with the claimer. The draw reads the witness list as it stood at the request: a slot never moves, wallets that enlist later are never drawn for it, and a witness leaving the list after seeing the seed only takes itself out.

*Informative.* Independent, on chain, means distinct bonded wallets. A wallet has one bond (R6.1) and enlists once, so identities that share an owner wallet share its one bond and its one place on the list; and no witness is an agent key of the requester's or the wallet's, or has one of them as its key. The off-chain payer audit that links payers (R5.18, R6.13) isn't on chain, so an owner of several wallets, each with its own filled bond, is held back only by the price of those bonds and by the chance of drawing three of five.

*Informative.* A false attestation is handled by the re-check, not as a kind of provable fraud (R6.15). A re-check is a majority's fetch, not a mechanical proof, and a provable fraud forfeits the whole bond and takes the wallet's entries down: too much for an answer a cache, a site's own change or a split network can explain. The penalty is the answer deposit each answer put up, held by `Domains` and never taken from the bond, so witnessing leaves R6.16 and R6.17 as they are: only a fraud proof forfeits a bond. The deposits are in UNB so a failed request costs its maker and a false answer costs its witness, and each is a share of the bond floor so it scales with the network's price of entry.

**R4.16** What happens to escrow that is never claimed, not set, is OPEN (owner). (whitepaper §11; Annex B)

**R4.17** A domain's verified owner, the wallet a DNSSEC proof (R4.14) or an HTTP binding (R4.15) names, MAY, with `setSitePolicy` on `Domains`, set a floor on the detail fee for its routes, set an execute price, delist its routes, or list the hosts its routes call (R2.27): at most 64 entries, each an exact host name in lowercase ASCII (IDNA A-labels), optionally followed by a path prefix beginning with `/`, with no wildcards, as the contract checks. An HTTP-proven owner MAY set the floor and delist at once, and an execute price or hosts only once seasoned (R4.15 step 6). A policy is cleared when its domain's wallet changes or its binding is overturned. The default client honours the floor, the delisting and the hosts: it refuses an entry priced under the floor and says the floor; a delisted site's routes leave the live set (R3.36); a listed host is the site's own (R2.27 (b)). It reads a site's policy at most once an epoch, for each site it uses. *(contract stores; client honours)* (whitepaper §11, §17)

**R4.32** A site MAY delist its routes without proving control of its domain. A client reads the robots rules (RFC 9309) of the host a route calls, and does not call a route whose path a group naming the product token `Unbrowse` disallows. It re-reads them at most 1 epoch apart. Delisting this way needs no wallet and no DNSSEC, takes the route out of the live set for that client, and changes nothing about the site's escrow, whose release still needs a domain proof (R4.14, R4.15). *(client)* (spec §63)

*Informative.* Opting out should cost a site nothing, while releasing money to it needs proof of who controls the domain. Only a group naming `Unbrowse` counts here, not the `*` group: a call is made for a user, as a browser makes it. Learning a route also follows the site's robots rules (R2.12).

**R4.18** A site owner MAY list its own routes like any contributor; when its entries are picked it earns both the contributor's and the website's share. *(contract)* (whitepaper §11)

**R4.19** A contributor's reputation counts a use only on a domain whose escrow was claimed by a wallet other than the contributor's; a use on an unclaimed domain counts for nobody. *(client)* (spec §38.4 item five; A5; `Unb.own_domain_never_counts`, `Unb.unclaimed_domain_never_counts`)

### 4.5 Failed lines are free, within a cap

**R4.20** A failed line pays nobody and costs its payer nothing while the payer is within the free-failure cap: `f_j ≤ ρ·max(n_j, N)`, where, over the last 30 epochs, `n_j` is the payer's paid lines and `f_j` how many of them it marked failed, this one included; `ρ` = 25% and `N` = 20. No record is needed: a fresh payer fails for free at most `ρ·N` times before it has `N` lines. `N` is proposed; `ρ` is constant. *(contract)* (spec §70.1 item 2; `UnbLaunch.free_failure_costs_nothing`, `UnbLaunch.fresh_payer_free_failures`)

**R4.21** The contract keeps each payer's lines and failed lines over the window from the counts its vouchers carry (R3.13), and evaluates the cap at the start of the voucher's epoch, through `failFree(agentId, epoch)`, which servers also read before releasing a body. *(contract)* (spec §70.1 item 2)

**R4.22** A failed detail line beyond the cap pays as a passed line, under this chapter's split. Within the cap the server, the contributor, the website, the platform and the burn are paid nothing. This replaces the earned refund right (spec §38, A23) and the burned serving share on a failed line (spec §51.1 item 2). *(contract)* (spec §70.1 item 2; `UnbLaunch.over_cap_failure_pays_in_full`)

**R4.23** Skill and execute lines follow the same cap: within it a failed line pays nothing; beyond it, it pays as a passed line. *(contract)* (spec §70.1 item 2)

**R4.24** A payer over the cap is still served at the listed price and pays every failed line in full until paid lines bring it back within the cap. The cap is never a ban. A payer pays by voucher, or by an authorisation at fetch (R4.30). *(contract)* (spec §54.1, §70.1 item 2)

**R4.25** Paying for more lines never takes free failures away, and what a payer avoids by marking lines failed is bounded: `f_j·p ≤ ρ·max(n_j, N)·p`. At `ρ` = 25% and `N` = 20, nobody fails for free more than a share `ρ` of its lines once it has `N`, and a fresh payer at most `ρ·N` times. *(contract)* (`UnbLaunch.passed_lines_keep_free`, `UnbLaunch.free_failures_bounded`)

*Informative.* The Lean model takes lines and failures as given. It proves the cap's arithmetic, not the counts the contract reads from vouchers.

### 4.6 The false-fail gate

**R4.26** Each payer's false-fail rate is estimated from public receipts by Dawid–Skene: each payer's error rates are fitted jointly with the latent truth of each route version. Clients and index nodes compute it. *(client)* (spec §47.1 item three)

**R4.27** A server or contributor that applies the gate MAY decline to serve a payer whose estimated false-fail rate is above `τ` = 10%, or that has misreported a canary within the suspension period (`rating.canary_penalty`: not set). `τ` is a client default. The suspension after a canary misreport is OPEN (owner). *(client)* (spec §47.1 items two and three, §70.1 item 2; Annex B)

**R4.28** A server that applies the gate MAY instead serve such a payer only against an authorisation at fetch (R4.30), which can't be marked failed. *(client)* (spec §47.1 item three, §54.2, §70.1 item 2)

**R4.29** The gate is not in the contract. The contract keeps only the cap `ρ` as a backstop: beyond it a failed line pays in full whatever the estimate, and the gate never grants free failures the contract would not. *(contract)* (spec §47.1 item three; `UnbLaunch.fail_backstop_whatever_estimate`, `UnbLaunch.fail_gate_within_cap`, `UnbLaunch.fail_over_tau_pays`)

### 4.7 Paying yourself

*Informative.* A wallet that pays for its own route from a second wallet gets back only the shares it owns. A contributor usually serves its own entries, so a wallet owning the route also gets the serving share back: it loses at least `s + q + b` of every fake fee (spec §51.1; `UnbLaunch.wash_route_and_server`). Owning the route with another node serving it, it loses at least `s + h + q + b`; owning and serving the route and owning the site, `q + b`; and the platform owning all of them still loses `b`, at least one unit a line. Paying yourself is never free (A16; `Unb.wash_route_only`, `Unb.wash_real_site`, `Unb.wash_own_site`, `Unb.wash_own_site_holders`, `Unb.wash_own_everything`, `Unb.wash_never_free`, `Unb.wash_repeated`).

*Informative.* The platform's share pays for the canaries (spec §47.1 item two). The split's shares do not change for it.

### 4.8 Pay on fetch

**R4.30** A payer MAY pay a line at the moment of fetch with a USDC EIP-3009 `receiveWithAuthorization` it signs from its wallet, naming the Settlement contract as payee and the line's price as value. The serving node submits the authorisation with the line through `payOnFetch`. The contract pulls the USDC, pays the line at once in full under this chapter's split, and counts it in the payer's record as a paid line that can't be marked failed. The authorisation's nonce commits to the entry's content identifier, the payer, the server and a per-fetch value, so it pays for one fetch, and its `validBefore` is at most 1 epoch after signing. The payer needs no deposit. *(contract)* (spec §54.1 item 2)

**R4.31** The protocol puts no x402 handshake on any path. An agent's call goes from its own machine to the site with no protocol payment on it; the only paid hop is a fetch between nodes that both run the protocol's client. A site that answers with HTTP status `402` and its own price is outside the protocol, which pays sites their share through escrow (R4.13). (spec §54.1 item 1)


## 5. Reports, ratings and ranking

This chapter fixes what a payer's report of a use counts for, how ratings become reputation, and which entry of a route is its default pick. It does not decide payment: the mechanical check and the free-failure cap do (fees chapter, R4.20 to R4.25). Ratings never decide what a line pays.

| Term | Meaning |
|---|---|
| Report | A payer's pass/fail mark on a receipt line, signed into its voucher. |
| Rating | A payer's signed judgement of whether a paid use answered its intent, recorded as ERC-8004 feedback. |
| Bad rating | A rating on a paid line judging that the use did not answer its intent. Where on `o_k` a rating becomes bad is not specified. |
| Public route | A route whose call needs no sign-in, so a third party can re-run it. |
| Verified person | A payer that holds a proof of personhood (for example World ID or Gitcoin Passport). Optional for every payer. |
| Payer with a record | A payer with at least 20 paid lines over the last 30 epochs (`refund.min_lines`). Each rule that uses it says whether the free-failure cap (R4.20) also applies. The site and age counts of the old refund right were retired by spec §70. |
| Canary | A fetch of a public route whose response is known-good or known-bad, planted on purpose. |
| Shape hash | A structural hash of a response: sorted path and type pairs, no values. |
| Default entry | The entry a client picks for a route when no exploration pick applies. |

### 5.1 Ratings and reputation

**R5.1** Each paid use MAY carry one rating, signed by the payer's agent key and recorded as feedback in the ERC-8004 Reputation Registry. Its `feedbackHash` MUST commit to the receipt line it rates; `tag2` is the route identifier. Clients and index nodes MUST ignore feedback that has no claimed receipt line behind it, so every counted rating cost a detail fee. Whether `tag1` is `verdict` or `rating` is OPEN (owner). *(client)* (spec §25.4, §27.1; whitepaper §10)

**R5.2** The reputation of entry `r` is `ρ_r = Σ_k w(j_k)·δ^(t−t_k)·o_k / Σ_k w(j_k)·δ^(t−t_k)` over the set `K_r` of its revealed ratings and failed lines, each bound to a claimed receipt line. `o_k ∈ [0, 1]` is the rating, and `0` for a failed line. `w(j) = g(age_j, spend_j, spread_j)`, where spread is the number of distinct routes and sites the payer has paid for; `g` is increasing in each argument and zero for a payer with no record. The weight function `g` (not set) and the decay `δ` per epoch (not set) are OPEN (owner); the pilot fits them. An entry with an empty `K_r` is unverified (R3.36) and eligible for exploration (R3.4). *(client)* (whitepaper A5; spec §27.1)

**R5.3** A good rating on a paid line counts in shared reputation from any payer, weighted by `w(j)`. *(client)* (spec §29.1; whitepaper A5)

**R5.4** A failed line, and a bad rating on a paid line, count in shared reputation only from a verified person, at most 1 complaint per verified person per route per day, and only if not void under R5.12. Every other failure or bad rating demotes the entry only in the payer's own client, for 2 hours. *(client)* (spec §38.4, §47.1; `UnbLaunch.bad_needs_verified`, `UnbLaunch.void_bad_never_counts`)

**R5.5** Reputation that travels to a contributor's entries on other sites counts only uses by payers with a record, on domains whose escrow was claimed by a wallet other than the contributor's. A use on a domain whose escrow nobody has claimed counts for nobody until it is claimed. Uses on the contributor's own domain lift only its entries there. *(client)* (spec §38.4; whitepaper §10, A5; `Unb.own_domain_never_counts`, `Unb.unclaimed_domain_never_counts`, `Unb.no_record_never_counts`)

**R5.6** For a state-changing route, a skill names a read-back route. After the delay the skill sets, the caller's client runs the read-back and folds its result into the rating. The read-back never changes what the line paid. Whether a write's receipt line passes only after its read-back confirms (spec §27.8) or the read-back feeds only the rating (whitepaper §10) is OPEN (owner). *(client)* (whitepaper §10)

### 5.2 Hidden reports

**R5.7** Pass/fail reports and ratings for uses in an epoch are committed, as a hash, while that epoch is open, and revealed after it closes. Clients and index nodes MUST count a report or rating in shared reputation only after its epoch closes, only if its reveal matches its commitment, and only the first commitment per receipt line. Where commitments are recorded, and how a payee's claim of a line during its epoch (which shows the line's pass/fail mark) is kept from revealing the report early, are OPEN (owner). *(client)* (spec §47.1; `UnbLaunch.no_reveal_while_open`, `UnbLaunch.reveal_mismatch_rejected`, `UnbLaunch.commit_fixed`, `UnbLaunch.only_first_report_revealed`)

### 5.3 Canaries

**R5.8** 5% of fetches of public routes are canaries. Before each epoch the canary operator commits that epoch's canary set on-chain, and reveals it after the epoch closes, so anyone can check each canary was what it claimed. (spec §47.1)

**R5.9** The canary operator is a disclosed role, the platform at first, and a trust point: it knows which fetches are canaries. Canaries are paid from the platform's share of detail fees (5%); the split does not change. Who runs canaries later is OPEN (owner). (spec §47.1; whitepaper Annex D)

**R5.10** A payer that misreports a canary (passes a known-bad response or fails a known-good one) has its `w(j)` cut and MAY be declined by servers and contributors that apply the gate (R4.27), for a period whose length (not set) is OPEN (owner). *(client)* (spec §47.1; whitepaper A5)

### 5.4 The false-fail gate, as it reads reports

**R5.11** Clients and index nodes estimate each payer's false-fail rate from public receipts by Dawid–Skene: each payer's confusion matrix fitted jointly with the latent truth of each route version. Servers and contributors that apply the gate MAY decline a payer whose estimate is above 10%, or that misreported a canary within R5.10's period. The contract keeps only its free-failure cap (25%), which holds whatever the estimate says; the gate never grants free failures the contract would not. The cap itself is in the fees chapter (R4.20). *(client)* (spec §47.1; `UnbLaunch.fail_backstop_whatever_estimate`, `UnbLaunch.fail_gate_within_cap`, `UnbLaunch.fail_over_tau_pays`)

### 5.5 Rebuttal, declared faults and re-runs

**R5.12** A failure claim or bad rating by payer `j` on version `v` is void when both hold: (a) a payer other than `j`, not flagged by canaries, passed `v` with the same shape hash in the same rebuttal window (not set; OPEN (owner)); and (b) `j` passed `v` earlier. Only hashes are compared, never content, so the rule applies to signed-in routes. Passes by flagged payers never void anything. A void claim or rating does not count in shared reputation. The contributor shows the passes from public receipts. *(client)* (spec §47.1; `UnbLaunch.voids_iff`, `UnbLaunch.no_void_without_pass`, `UnbLaunch.no_void_if_shape_differs`, `UnbLaunch.flagged_passes_never_void`)

**R5.13** R5.12 is used only together with canaries (R5.8), declared faults (R5.14) and re-runs (R5.15). (spec §46.1, §47.1)

*Informative.* A wrong response can carry the same shape hash as a good one, so the rebuttal also voids true catches of subtly wrong data; alone it raised wrong data in simulation (spec §46.1).

**R5.14** A contributor MAY mark its own route version broken. A version marked broken soon after its first failure loses less reputation than one whose breakage payers catch. A site change is a no-fault draw; poisoning is not. How soon counts as soon, and how much less is lost (not set), are OPEN (owner). *(client)* (spec §47.1)

**R5.15** Anyone MAY challenge a public route version by posting an escalation bond. Each counter-challenge doubles the bond (`b_k = b_0·2^k`). Once the bond exceeds the cost of re-running the call, the dispute is settled by re-running it, and the losing side's bond is burned. Signed-in routes cannot be re-run by a third party and are not eligible. The starting bond (not set), its currency (R0.6 puts bonds and burns in UNB; the simulation priced it in USDC), who runs the re-run, and how its result reaches the contract that burns the loser's bond are OPEN (owner). (spec §47.1; whitepaper Annex D; `UnbLaunch.escalationBond`, `UnbLaunch.escalation_reaches_rerun`)

### 5.6 The default entry of a route

**R5.16** Among the entries of one route, each entry `r` has the weighted pass rate `θ̂_r = (a₀ + P_r) / (a₀ + b₀ + P_r + F_r)`, where `P_r` and `F_r` are the decayed, payer-weighted passes and non-passes, and `Beta(a₀, b₀)` is the prior with `a₀` = 2 and `b₀` = 2. Volume and share of picks never enter `θ̂_r`. Whether an entry's weighted evidence is capped, and where (not set), is OPEN (owner). *(client)* (spec §47.1; whitepaper A8)

**R5.17** The incumbent default entry `i` keeps the default until, for a challenger `c`, a one-sided sequential test shows `P(θ_c − θ_i > δ)` at or above 95%, with `δ` = 0.02. Then `c` becomes the default. Otherwise, ties included, the entry with the earlier listing root stays. Adding passes to a challenger never makes it lose a switch it had won, and a better incumbent never makes switching easier. *(client)* (spec §47.1; `UnbLaunch.tie_goes_to_earlier`, `UnbLaunch.passes_never_lose_switch`, `UnbLaunch.higher_incumbent_harder`, `UnbLaunch.shrunkRate_mono`)

**R5.18** Evidence for a switch (`P_c`, `F_c` in R5.17) counts only from payers not linked to the challenger's contributor within 2 hops of the payment graph. Uses whose evidence does not count never change the switch decision. If the pilot measures link recall for self-payers below 50%, switch evidence counts only from exploration picks. *(client)* (spec §47.1; `UnbLaunch.uncounted_uses_change_nothing`)

**R5.19** No hysteresis is applied to `θ̂` or to the switch. *(client)* (spec §46.1, §47.1)

**R5.20** The ranking function, R5.16 to R5.19 included, is part of this specification and is versioned, so two clients with the same registry and intent pick the same default entry. *(client)* (whitepaper §10)

*Informative.* Since spec §61, exploration covers every intent, not only gaps (R3.4), so a challenger collects evidence where a working entry exists, and under R5.18's fallback that evidence still counts. With exploration on gaps only, no better entrant ever took a default in the model (spec §61). The Lean theorems take the confidence bound as an abstract input; that the sequential test is accurate, and that payment-graph links are found, are not proved.

### 5.7 No stake in picks

**R5.21** No rule reads stake or bonds when ranking entries, choosing the default entry, choosing a server or making any pick. Stake buys no pick. Bond assigned to a route earns only a share of that route's pool, paid by the contract from fees the route has already earned (R6.26). This rule is permanent (constitution). *(client)* (spec §27.1, §33.2, §38.4, §71; `Unb.pick_ignores_stake`)

**R5.22** An entry whose wallet has reached its capacity is skipped for paid picks until the next epoch, and the next candidate is picked (R6.12). This is the only way the bond chapter touches a pick, and it reads fees earned, never stake. *(client)* (whitepaper A8)


## 6. The entry bond, capacity and forfeit

| Symbol | Meaning |
|---|---|
| `B_t` | The bond price at the close of epoch `t`, in UNB. |
| `F` | The floor, 50,000 UNB per wallet. |
| `α` | The reaction parameter, 0.125. |
| `n_t`, `f_t` | Bonds posted in epoch `t`; fraud proofs accepted in epoch `t`. |
| `J_t` | Join pressure: `J_t = n_t + w_f·f_t`, with `w_f` = 10. |
| `J̄_t` | Mean of `J` over the last 30 epochs, at least 20. |
| `S_a` | How much of wallet `a`'s bond is filled, in UNB, from zero up to its base price `B_a`, or beyond it by top-up (R6.23). |
| `B_a` | Wallet `a`'s base price (R6.10): the lowest bond price since it joined. |
| `σ_{a,r}` | Stake wallet `a` has assigned to route `r`, in UNB, out of its filled bond (R6.24). |
| `Σ_r` | Counted stake on route `r`: the stake of wallets past the gate and the warm-up (R6.27). |
| `K_a` | Wallet `a`'s capacity: detail fees a day its entries may take, in USDC. |
| `V_a` | Wallet `a`'s clean fees (R6.12). |

### 6.1 One bond per wallet

**R6.1** A wallet that lists routes or skills has 1 refundable entry bond. It covers every agent key and node under the wallet, every entry they list and the serving of those entries. A wallet that only calls routes, and a website receiving its share or execute price, bond nothing. A host or seeder that serves only other wallets' entries needs no bond (R7.3). *(contract)* (spec §33.2, §38.3, §51.1 item 4; whitepaper §9)

**R6.2** The bond is a number of UNB, held in the Settlement contract keyed by the wallet's ERC-8004 `agentId`. No rule converts it to or from dollars, and no rule reads a price feed or a time-weighted price for it. Nothing is scaled after a price fall. *(contract)* (spec §48.1, superseding §47.3; R0.6)

**R6.3** Per-route listing and holding pledges do not exist. A wallet's one bond stands behind all its entries. The wallet MAY assign parts of that bond to routes to earn from their pools (R6.24); assigned or not, it is one bond. *(contract)* (spec §33.1, §33.4, §71)

### 6.2 The price rule

**R6.4** The bond opens at 250,000 UNB. At the close of each epoch the price is `B_t = max(F, B_{t−1}·(1 + α·(J_t − J̄_t)/J̄_t))`, and it never falls more than 12.5% below `B_{t−1}` in one epoch: `B_t ≥ B_{t−1}·(1 − φ)` with `φ` = 12.5%. The price never goes below `F`. *(contract)* (spec §33.2, §48.1, §49.1; whitepaper A18; `UnbLaunch.closePrice_ge_floor`, `UnbLaunch.closePrice_fall_le`, `UnbLaunch.bondNext_fall_le_alpha`, `UnbLaunch.closePrice_eq_formula`)

**R6.5** Within an epoch, each join pays the formula of R6.4 evaluated with `n` = joins so far in the epoch and `f` = frauds proven so far, and never less than the epoch's opening price `B_{t−1}`. More joins or more frauds in the epoch never lower the price a join pays. *(contract)* (spec §33.2; whitepaper §9, A18; `UnbLaunch.joinPrice_ge_floor`, `UnbLaunch.joinPrice_ge_open`, `UnbLaunch.joinPrice_mono_joins`, `UnbLaunch.joinPrice_mono_frauds`, `UnbLaunch.bondNext_mono`)

**R6.6** Each fraud proof accepted in an epoch counts as 10 joins in `J_t`. *(contract)* (spec §33.2; whitepaper A18; `Unb.fraud_raises_pressure`, `UnbLaunch.closePrice_mono_frauds`)

**R6.7** The contract computes the rule in integers, in UNB's smallest unit (UNB decimals: 18), with `α` and the daily fall as fixed-point constants. With `α` no greater than the fall limit, the fall clamp never binds and the close is the formula. *(contract)* (whitepaper A18; `UnbLaunch.closePrice_eq_formula`)

**R6.20** The opening price and the floor were sized for seat capture. With no seats, the bond prices fake identities, listing spam and fraud only. Whether to re-size it is OPEN (owner) (`bond.resize`: not set); the values of R6.4 stand until then. (spec §51.1 item 4, §51.3)

*Informative.* Organic joins are expected below the minimum mean of 20 a day, so the price falls to the floor and sits there; a wave of joins raises the price for itself (spec §49.1; whitepaper §9, modelled).

### 6.3 Paying the bond in

**R6.8** Listing needs no bond. A wallet posts nothing up front. Its bond fills, in order: (a) from bounty UNB it earns; (b) from 50% of each USDC claim, withheld, swapped for UNB through the pool and locked in the bond. Withholding stops once `S_a` reaches the wallet's base price `B_a` (R6.10). Write fees come out of the first claim batch. The wallet MAY top up at any time, with UNB from any address (R6.23). *(contract)* (spec §38.3, §50.1, §71; whitepaper §9)

**R6.9** For a claim `c` while the bond is short, the withheld part is `w = min(⌊s·c⌋, (B_a − S_a)⁺)`, where `s` = 50%. `c − w` is paid out. Paid plus withheld equals the claim; at least `c − ⌊s·c⌋` is paid; nothing is withheld beyond the shortfall; once `S_a` reaches `B_a`, claims are paid in full. The shortfall is read in USDC at the quote of the swap that fills it. Withheld UNB stays the wallet's and is released after unbonding (R6.14). *(contract)* (whitepaper A18; `Unb.withhold_conserves`, `Unb.withhold_pays_at_least_half`, `Unb.withhold_within_shortfall`, `Unb.withheld_never_exceeds_claimed`, `Unb.fill_closed_form`, `Unb.zero_start_reaches_requirement`)

**R6.10** A wallet joins in the epoch its first entry is listed, and its join price is what R6.5 gives a join in that epoch. Its base price `B_a` starts at the join price, and at each epoch close becomes the lower of `B_a` and the close price `B_t`: `B_a ← min(B_a, B_t)`. A wallet's bond fills to `B_a` (R6.8). A price rise therefore never raises what an existing wallet must fill, and a fall lowers it. *(contract)* (spec §58, settling the open item of whitepaper A18; `UnbPool.wave_never_raises_base`, `UnbPool.fall_lowers_fill`)

*Informative.* The join-rate rule prices waves of new identities: spam, fake wallets and fraud. Using the lowest price since joining puts a wave's price on the wallets that join in it. The lower of only the join price and the price now would still charge the first wallets, which joined at the opening price, during a later wave (spec §58.2).

**R6.11** No role needs the bond posted in full: listing starts at zero stake (R6.8), and serving is paid only through the serving share (R7.6). A wallet short of its bond has at stake only what it has filled, its unvested claims and its withheld UNB; fraud by a wallet never paid has no bond to burn. The clause that a key-share seat needed the full bond (spec §50.1) lapsed with spec §51: there are no seats. *(contract)* (spec §38.3, §51.1 item 4)

**R6.22** Retired by spec §71 (31 October 2026): the bond target `T_a`, which grew with a wallet's share of clean fees (spec §57 to §59). Withholding fills only to the base price (R6.8), and stake earns from route pools instead (R6.24 to R6.27). `formal/UnbShare.lean` keeps its theorems as history.

**R6.23** A top-up is the wallet's own signed write (R6.18); the UNB for it MAY come from any address. Once posted, the UNB is the wallet's: it counts in `S_a` like any other stake, a fraud proof forfeits it with the rest of the bond (R6.16), and unbonding (R6.14) releases it to the wallet alone. The contract records no backer. A backer has no claim on the bond, on the wallet's claims or fees, on a pick, on capacity or on any decision, and the contract pays a backer nothing. An arrangement between a backer and a wallet, such as a loan or a share of the wallet's USDC, is private: the protocol neither enforces nor reads it. *(contract)* (spec §60; `UnbShare.backer_part_forfeited`, `UnbShare.topup_never_raises_withholding`, `Unb.capacity_ignores_stake`)

*Informative.* Backed stake does what any stake does: it fills the bond, and, assigned to a route, earns from that route's pool for the wallet, never for the backer (R6.26). A backer bears the wallet's fraud risk for no protocol reward, so it has to judge the wallet by its record, and borrowed stake earns only on routes where the wallet's own entry has passed the gate (R6.27), so it buys no picks. Because a top-up needs the wallet's signature, nobody can fill another wallet's bond unasked.

### 6.4 Capacity

**R6.12** A wallet's entries take paid detail fees up to `K_a = K_0 + γ·V_a` a day, with `K_0` = $2.00 and `γ` = 0.2. `V_a` is the wallet's clean fees to date, counted as the contributor share `c` of the lines its entries served, whatever R6.25 pools: fees from payers that an audit cannot link to the wallet, on lines that passed, counted when they are claimed. A line drops out if it is forfeited by a fraud proof (R6.16) or its payer is later found linked; vesting (R6.14) still holds what the wallet can withdraw. Capacity is per wallet across all its entries. Over the cap, clients skip the wallet's entries for paid picks until the next epoch and pick the next candidate; the entries stay listed. *(client)* (spec §33.2, §48.1, §63; whitepaper A8, A18; `Unb.capacity_monotone`)

**R6.13** Capacity reads no price and no stake: a larger bond buys no capacity, and splitting into many wallets buys no more capacity per bond. What counts as an audit that links payers (KYC, an attestation or link analysis), whether the Settlement contract also refuses claims above capacity, and whether capacity stays now that stake earns from route pools (spec §71.3), are OPEN (owner). (spec §33.2, §33.5, §48.1; `Unb.capacity_ignores_stake`)

### 6.5 Vesting, unbonding and forfeit

**R6.14** Each claim, in USDC, is withdrawable 14 epochs after it is made. Vested claims are never clawed back. A wallet that leaves gets its bond and withheld UNB back 30 epochs after it leaves. `claims.unbond` MUST exceed `claims.vest`, so a fraud found late still finds the bond. *(contract)* (spec §33.2; whitepaper §9, A18; `Unb.vesting_conserves`, `Unb.forfeit_spares_vested`)

**R6.15** Provable fraud is one of: (a) two conflicting statements signed by the same key, such as two different bodies signed under one version; (b) a published body that contains a credential, shown by revealing a body that matches its content identifier on-chain. Anyone MAY submit the proof. An accidental credential leak is fraud, so a node MUST scan a body for secrets before publishing it. How the contract decides mechanically that a body holds a live secret is OPEN (owner); until it is specified, the proof needs the open compiler's output as evidence. A domain witness's false answer is no kind of fraud here: a re-check overturns it and takes only the answer deposit it posted, which `Domains` holds apart from its bond (R4.15 step 5); its bond is never touched. *(contract)* (spec §33.2; whitepaper §9, Annex D)

**R6.16** A fraud proof forfeits the wallet's whole filled bond `S_a`, which is burned, and every claim still vesting on every entry of the wallet; its entries stop being live and the proof stays on its identity. The forfeited USDC is swapped for UNB through the pool and burned; refunding the payers instead is the alternative, OPEN (owner). Nobody is paid for proving fraud. *(contract)* (spec §33.2, §49.1; whitepaper §9, A18; `Unb.forfeit_takes_recent`, `Unb.forfeit_spares_vested`)

**R6.17** Nothing but provable fraud forfeits a bond. Wrong data, silence and overselling are handled by ratings (R5.4) and by taking dark entries off the ranking (R7.12). Whatever is forfeited is burned. This rule is permanent (constitution). *(contract)* (spec §27.1, §38.4, §51.1 item 3; whitepaper §7)

### 6.6 Relayed writes

**R6.18** Posting, topping up and leaving a bond, and claim batches, are protocol writes and MAY be relayed under R1.7. The relayer is reimbursed in USDC at gas plus the relayer margin (10%); no price enters the write fee. *(contract)* (spec §24.3, §41; whitepaper A18; `Unb.write_fee_covers_gas`, `Unb.relayer_margin`)

**R6.19** The write fees for a claim batch come out of that batch's payout; what the payout does not cover waits for the next batch. A wallet with an empty deposit can therefore claim, and its first batch pays its first write fees. *(contract)* (whitepaper §10, A18; `Unb.fee_from_payout_conserves`)

### 6.7 A moved identity

**R6.21** The Settlement contract records the owner of a wallet's identity token, `ownerOf(agentId)`, the first time the wallet posts bond, lists, pays or claims. It checks the owner on every bond, listing-root, claim and payout write. If the owner differs from the recorded one, the identity has moved and the wallet has left (R6.14):
- its entries stop being live;
- its filled bond and withheld UNB unbond over 30 epochs and return to the recorded owner;
- its claims and bounty UNB still vesting vest to the recorded owner, and a fraud proof before they vest still forfeits them (R6.16);
- nothing of its record passes to the new owner: not its clean fees `V_a` or the capacity above `K_0` they bought (R6.12), its paid and failed line counts (R4.20), its rating weight (R5.2) or its delivery record (R8.22). The new owner starts as a new wallet and fills a bond at the current price.

Clients check the owner before ranking an entry. Changing the identity's agent wallet without a change of owner is key rotation and moves nothing. *(contract, client)* (spec §55.1 item 1)

*Informative.* An identity is an ERC-721 token (R1.14), so without this rule a bonded wallet with a good record could be sold, and with it the right to work without paying the join price (R6.5). An owner can still let someone else run its nodes; that operator's fraud burns the owner's bond.

### 6.8 Stake on routes and the route pool

**R6.24** A wallet MAY assign parts of its filled bond `S_a` to routes on which it has an entry, with `stakeOn(route, amount)`, and take them back with `unstakeFrom(route, amount)`, so that `Σ_r σ_{a,r} ≤ S_a`. Moving stake between routes needs no unbonding; only leaving the bond waits for 30 epochs (R6.14). Unassigned bond earns nothing. Assigned stake stays part of the bond: a fraud proof forfeits it with the rest (R6.16) and sets every `σ_{a,r}` to zero. Both writes are protocol writes and MAY be relayed (R6.18). Whether UNB lent as a partner bond (R9.24) may be staked on routes is OPEN (owner). *(contract)* (spec §71.1 item 2; `UnbPool.forfeit_takes_route_stake`)

**R6.25** For each claimed detail line that pays, a passed line or a failed one beyond the free-failure cap (R4.22), the contributor share `c` (R4.1) is split. `e = ⌊φ_e·c⌋`, with `φ_e` = 70%, is paid to the contributor credited for the entry that served the line (R2.18), and `c − e` is added to the pool of the line's route. If no counted stake is on the route when the line is claimed, the entry's wallet is paid all of `c`. A failed line within the free-failure cap pays neither (R4.22). The other shares of R4.1 are unchanged. *(contract)* (spec §71.1 item 3; `UnbPool.pool_split_conserves`, `UnbPool.entry_share_at_least`, `UnbPool.no_stake_all_to_entry`)

**R6.26** A route's pool is paid to the counted stake on it, pro rata, through one running sum per route:
- at each claim, `acc_r ← acc_r + ⌊(c − e)·K / Σ_r⌋`, with `K` the contract's fixed-point scale;
- a wallet's pending pool earnings are `⌊σ_{a,r}·(acc_r − d_{a,r}) / K⌋`, with `d_{a,r}` checkpointed whenever its counted stake on the route changes.

Rounding dust stays in the pool, and the stakers together are never paid more than was pooled. Pool earnings are USDC claims of the wallet: they vest over 14 epochs (R6.14), and a fraud proof forfeits them while they vest (R6.16). They become claims when the wallet collects them (`collectPool(route)`), and vest from then; uncollected earnings are forfeited with the bond too. They are not detail fees, so they count neither toward capacity (R6.12) nor in any payer's record. *(contract)* (spec §71.1 item 4; `UnbPool.pool_payouts_within_pool`, `UnbPool.acc_payouts_within_pool`)

**R6.27** A wallet's stake on a route counts in `Σ_r`, and earns, only while the wallet has an entry on that route that neither a fraud proof, a moved identity nor the wallet's leaving has ended (R6.16, R6.21, R6.14), with at least 20 passed lines claimed (`route_pool.gate`; failed lines never count toward it). Stake added to a route counts from the epoch close after it was added; stake taken off stops counting at once. Stake on a route where the wallet has no such entry is recorded and earns nothing. Whether passed lines from payers linked to the wallet count toward the gate depends on the payer audit, OPEN (owner) (R6.13). *(contract)* (spec §71.1 item 5; `UnbPool.ungated_earns_nothing`)

**R6.28** What any wallet is paid on a line, as the entry that served and as a staker together, is at most the line's contributor share, so paying one's own route still loses money (§4.7). *(contract)* (spec §71; `UnbPool.line_pays_wallet_at_most_contrib`, `UnbPool.wash_pool_never_free`)

*Informative.* Clients still pick by results (R5.17), and no pick reads stake (R5.21). Stake moves money only, and only in the contract, so a peer running any client version picks as before and the rule holds whether or not peers update. Without the warm-up, a wallet could stake just before a large claim batch on a route, take part of its pool and leave. In the model, the pool keeps R6.22's coverage and failed-call rate, locks several times R6.22's UNB, and locks more as usage grows, where R6.22's stayed flat (spec §71.2). Its costs: the pool is a fee share paid to stake, which the legal opinion should cover (R11.9); the gate is cheap to meet with self-paid lines until the payer audit is settled; and Settlement is redeployed.


## 7. Serving

Serving is a market, like listing, and the map is stored peer to peer, the way BitTorrent stores files. Any node that holds an entry's body may serve it, the caller checks the body against its content identifier, and an entry that no node serves loses its picks. There are no holder sets, no key shares, no ring and no seats (spec §51, §52). The network runs no servers, proxies, models or virtual machines on the call path (spec §52.1 item 5). Unbrowse runs core infrastructure beside it: the onboarding sponsor, usage telemetry and releases (R1.10, R11.13; spec §70.1 item 9).

| Term | Meaning |
|---|---|
| Server | The node that serves an entry's body to a payer: the contributor's own node, a host it names, or a seeder. |
| Seeder | A node that holds an entry's body it fetched before and advertises itself as a provider of it (R7.18). |
| Provider record | A signed record in the nodes' distributed hash table saying a node holds a body, by content identifier, or holds listings for a site (R7.21). |
| Site key | `/unbrowse/site/<registrable domain>`: the hash-table key under which nodes advertise a site's listings. |
| Peer | One node in the hash table, with its own libp2p peer ID and position. One identity may run several (R7.22). |
| Dark entry | An entry that was tried in an epoch and served no body in it. |
| Off the ranking | Skipped by every client for picks, defaults and exploration, while staying listed. |

### 7.1 Who serves

**R7.1** Any node that holds an entry's body MAY serve it: the contributor's nodes, found from the contributor's identity metadata (R1.15), a host the contributor names, or a seeder (R7.18). No node is assigned routes, nothing is re-dealt, and no key is split. *(client)* (spec §51.1 item 1, §52.1 item 1)

**R7.2** Removed (spec §51). It fixed a node's ring position; there is no ring.

**R7.3** A host or seeder needs no bond and no record to serve, because it cannot alter what it serves (R7.19). It is paid as a server (R7.6), and a provider that answers nothing is dropped from that entry's providers (R7.20). *(client)* (spec §52.1 items 2 and 4; settles spec §51.3)

**R7.4** The server sees which body a payer fetches. A client MAY fetch through a relay or an index node standing in between. How that is done is OPEN (owner) (`privacy.relay`: not set). *(client)* (spec §51.3)

**R7.5** A server releases a body only on payment: against a voucher covering the detail fee, after checking on-chain that the payer has a funded deposit, no withdrawal pending that would empty it, an authorised agent key, and whether the payer is within the free-failure cap (R4.20); or against a pay-on-fetch authorisation (R4.30), which the server submits before it releases the body. *(client)* (spec §51.1 item 1, §54.1; whitepaper §6, §10)

**R7.6** The node that served a passed line is paid 5% of its fee (R4.3). On a failed line within the free-failure cap nobody is paid; beyond it the line pays as a passed line (R4.22). Serving pays nothing else: there is no cost floor and no top-up. An entry whose fees do not cover serving goes dark, drops off the ranking (R7.12), and its route falls back to the next entry or the browser. (spec §51.1 item 2, §70.1 item 2; `UnbLaunch.free_failure_costs_nothing`)

### 7.2 Re-dealing

**R7.7** Removed (spec §51). It re-dealt keys when a holder set changed; there are no holder sets.

**R7.8** Removed (spec §51). It left open who runs and pays for a re-deal.

### 7.3 Finding a server

**R7.9** A client finds a site's listings through the hash table (R7.21) and an entry's providers from the contributor's metadata and the hash table (R7.18), and asks the fastest for the body. If no provider serves a matching body, the try counts as a failed use and the client tries the next entry for the intent (R3.19). If no entry serves, the agent uses the browser and relearns the route (R7.17). *(client)* (spec §51.1 item 3)

**R7.10** Removed (spec §51). It specified a hash table of nodes caching encrypted bodies; there is no holder lookup.

### 7.4 Liveness

**R7.11** A try that gets no body is a failed use, and its receipt line names the unanswered request. An entry is dark for an epoch in which it was tried and served nothing. Clients detect it from receipts and take the entry off the ranking 1 epoch later. Who reports a dark entry, and how many payers' reports it takes, are OPEN (owner) (`liveness.reports`: not set). How fast detection is in practice is a pilot measure (R11.10). *(client)* (spec §51.1 item 3, §51.3)

**R7.12** On its `k`-th dark epoch an entry is off the ranking for `min(2^(k−1), P)` epochs, with `P` = 32 epochs: one epoch, then two, four and so on, doubling to the cap. Callers skip it and try the next entry. It returns to the ranking when its period ends. Whether dark epochs are counted per entry or per contributor, and whether the count ever resets, are OPEN (owner). *(client)* (spec §51.1 item 3, §50.2; `UnbLaunch.penalty`, `UnbLaunch.penalty_pos`, `UnbLaunch.penalty_le`)

**R7.13** Silence cannot be proved, so going dark never forfeits a bond. It costs the entry its picks, its fees and, through failed uses, its pass rate. *(client)* (spec §38.4, §51.1 item 3)

**R7.16** A default entry that stays dark loses the default. Each try that gets no body is a non-pass in its weighted pass rate (R5.16), so failures only lower that rate, and once it falls more than `δ` below a challenger's bound the challenger becomes the default under R5.17. *(client)* (spec §51.1 item 3; `UnbLaunch.failures_lower_rate`, `UnbLaunch.dark_incumbent_loses`, `UnbLaunch.dark_incumbent_eventually_loses`)

*Informative.* With the one-epoch detection lag, an entry that stays dark is served for `downEpochs 1 30 = 5` of the first month's epochs and `downEpochs 1 365 = 15` of the year's (`UnbLaunch.downEpochs`, `UnbLaunch.downEpochs_le`, `UnbLaunch.down_month`, `UnbLaunch.down_year`). The lag is an input, not proved. In the serving simulation, before the liveness rule was added, the switch test alone took a median of about a month to move a dark default to a challenger at two entries per route; the liveness rule is what makes dark entries drop out at once (spec §51.2, modelled).

### 7.5 Redundancy

**R7.17** Redundancy comes from competing entries for the same route and from relearning. A route that falls back to the browser is relearned and listed again as a new entry (R2.15). Relearning is the product's own fallback, and the network's availability depends on it. *(client)* (spec §51.1 item 3, §51.2)

*Informative.* A contributor going dark on its own entries, by attack, exit or failure, is bounded by competing entries and relearning. An attacker can stop serving only its own entries; that costs callers one epoch per offence, and then the ranking routes around it. With the liveness rule and relearning, the serving simulation served within a third of a percentage point of the superseded holder sets when nobody attacked, and served more calls than they did under a heavy attack (an attacker holding half of the original entries). Without relearning, between a sixth and nearly a third of calls went to the browser. All of this is modelled on assumed inputs, not measured (spec §51.2; `sim/serving-2026-10-28/`).

### 7.6 Founder genesis seats

**R7.14** Removed (spec §51). There are no genesis seats; the builders allocation is in the supply chapter (R9.5).

### 7.7 What secrecy does not promise

**R7.15** The protocol does not promise secrecy. Encryption at rest is not a protocol rule. A paid fetch shows the body, and a payer can pass on a body it paid for, so what one leak shows is what one paid fetch shows. A copy is a later listing: it loses ties to the earliest listing (R2.18, R5.17) and has to work better to be picked. (spec §45.3, §51.3; whitepaper §10)

*Informative.* Under the superseded holder sets any three holders of a set could also rebuild a key and publish a body; that layer bought no real secrecy (spec §45, §51). The Lean seat model (`UnbSeats` in `formal/`) stays in the repository as history and no longer describes the design.

### 7.8 Peer-to-peer storage

**R7.18** A node that holds an entry's body, having fetched and paid for it, MAY seed it by publishing a provider record in the nodes' distributed hash table: the content identifier and the node's identity, signed by the node's key. A record is valid for 1 hour and refreshed every 20 minutes; a node that shuts down publishes a signed goodbye that withdraws its records; a lookup returns at most 20 providers; each node rate-limits provider queries per peer. A record from an unregistered node is ignored. A node in light mode does not seed. *(client)* (spec §26, §52.1 item 1)

**R7.19** A client MUST check every body it is served against the content identifier in the entry's signed listing (R2.4, R2.14). A body that does not match is a failed try of that provider, is never paid, and is never used. So a seeder can serve a recipe but cannot change it. *(client)* (spec §52.1 item 2)

**R7.20** A provider that answers nothing, or serves a body that does not match, is dropped from that entry's providers in the client on the doubling schedule of R7.12, up to 32 epochs. An entry is dark (R7.11) only when none of its providers serves it. *(client)* (spec §52.1 item 4)

*Informative.* The network runs no infrastructure on the call path; Unbrowse's core infrastructure (R11.13) sits beside it and carries no call, body, listing or payment. The agent that meets a site learns the route with its own browser and model during its own task. Nodes are agents' own processes, and a recipe is a small text record. Calls go from the caller's own machine and session to the site. The chain holds pointers and receipts. The serving share pays for each upload, so a popular route can draw many seeders, the way a popular file draws a swarm. Peer-to-peer serving moves the cost of distribution onto the users who already hold the content, and it uses spare capacity their owners already pay for; spec §52.2 gives the literature. (spec §52.1 item 5, §52.2, §70.1 item 9)

### 7.9 Finding peers and sites

**R7.21** Listings are found by site. A node that holds listings for a site, its own or listings it fetched and keeps, MAY publish a provider record under the site's key, `/unbrowse/site/<registrable domain>`, with the registrable domain taken from the public suffix list. Site records follow R7.18's validity, refresh, lookup limit and rate limit. A seeker looks up the site's providers and fetches the site's signed listings from at least 2 of them that belong to distinct identities; several nodes of one identity count as one source. It checks every listing against its contributor's identity and a posted root (R2.15), merges them, and ranks the result itself (R3.2). *(client)* (spec §53.1 items 2 and 3)

**R7.22** A peer is a node, not a wallet. One identity MAY run up to 16 nodes, each with its own peer ID, position, routing table and connections, all listed in the identity's metadata (R1.15). They share the identity's reputation, bond and payouts, and any of them MAY serve the identity's entries (R7.1). *(client)* (spec §53.1 item 1)

**R7.23** The hash table is Kademlia under the protocol name `/unbrowse/kad/1.0.0`, with bucket size and replication 20 and 3 queries in flight per lookup. Lookups run over disjoint paths. A node in light mode, or one that cannot be reached from outside, runs the table in client mode: it queries, stores no records and answers no queries. Nodes behind home routers are reached through circuit relays and hole punching. *(client)* (spec §53.1 items 7 and 8)

**R7.24** A node joins by dialling the peers it saved when it last ran. Only when none answers does it read the identities' metadata on chain (R1.15) and dial registered nodes from it; there is no bootstrap list. After the first contact it looks up its own position, and each reply and each inbound query names more peers. *(client)* (spec §53.1 item 4)

**R7.25** A node's position in the table is `SHA-256(peer ID)`. Its first 16 bits MUST equal those of `H(agentId ‖ registration block hash ‖ i)`, where `i` is the node's index below 16 and the block is the one that registered the identity. A node grinds its key once to meet this. Aiming a position at a chosen key then takes new identity registrations, each a paid write, and moving a node's position takes a new identity. *(client)* (spec §53.1 item 5)

**R7.26** A peer enters a routing table, and its provider records are kept, only if its handshake proves it holds the key behind its peer ID, it names its `agentId`, that identity's metadata lists the peer ID (R1.15), and its position meets R7.25. A node caches the result for an epoch. A peer that fails MAY still send queries, rate-limited; it never enters a routing table and its records are ignored. Admission needs no bond. *(client)* (spec §53.1 item 6)

**R7.27** The table gives hints. A seeker that finds no provider for a site, or no listing that checks, falls back to an index node (R3.7) and then to the browser, which relearns the route (R7.17). *(client)* (spec §53.2)

*Informative.* BitTorrent's DHT has no search either: a client looks up an exact key, the infohash, and the table returns the peers holding it. The site plays the infohash here, because an agent almost always names the site it wants, and ranking by meaning runs on the seeker's own node over one site's listings. No node holds the whole map, so storage grows with what a node holds and uses. R7.25 is BitTorrent's `BEP 42`, which binds a node's ID to its IP address, with the identity's registration in place of the address: without it, a peer ID costs nothing and grinding tens of thousands of keys, seconds of work, puts one among the closest peers to any site's key, where it can hide that site's providers. (spec §53)


## 8. Bounties

This chapter fixes how growing the map is paid. Using the map is paid in USDC (R4.1, R4.9). A bounty pays, in UNB, for a route that does not exist yet: buyers fund it in USDC, the pool turns it into UNB at payout, and the rewards reserve adds to it in two phases. No UNB is minted for it.

| Term | Meaning |
|---|---|
| Intent | The request no entry answers, as the funder states it, with the site if known. |
| Bounty | All funds posted for one intent. |
| Part | One funder's contribution to a bounty: an amount in USDC and its own deadline. |
| Funder | The wallet that posted a part. |
| Builder | The contributor of the entry a part is paid to. |
| Reserve bounty | A bounty posted from the rewards reserve in the first phase (R8.14). |
| Submission | A builder's claim on a reserve bounty: the bounty and the listing root of its entry. |
| First phase, second phase | The two phases of the reserve's bounty rewards (R8.13). |

### 8.1 Buyer-funded bounties

**R8.1** A payer whose request no entry answers MAY post a part for that intent: the intent, the site if known, an amount and a deadline. The amount is in USDC and is held in escrow in the Settlement contract. *(contract)* (spec §42.1; whitepaper §12)

**R8.2** Parts on the same intent stack. Each part keeps its own funder, amount and deadline, and is paid or refunded on its own. *(contract)* (spec §42.1)

**R8.3** A part's deadline MUST lie within not set, and its amount MUST be at least not set. Both are OPEN (owner). *(contract)* (spec §42.3)

**R8.4** A part is paid when its funder first fetches an entry for the intent whose listing was posted after the part, whether or not that use passes. The funder does not judge the result. *(contract)* (spec §42.1; red team S4b)

**R8.5** A paid part goes to the entry with the earliest listing root for that route identifier (R2.18), not to the entry the funder fetched. A copy listed later takes nothing. *(contract)* (spec §42.1; whitepaper A21)

**R8.6** A part not paid by its deadline is refunded to its funder in USDC. Nothing else refunds a part. *(contract)* (spec §42.1)

**R8.7** A funder can have a route mapped, never fetch it, and take its refund at the deadline. The builder bears that risk. Whether to add a non-refundable posting fee or a partial payout on listing is OPEN (owner). (spec §42.3)

**R8.8** At payout the part's USDC is swapped through the pool (R9.27) for UNB, paying the pool fee. For a part of `B` USDC at pool fee `f`, the UNB bought is `x`, worth `⌊B·(1 − f)⌋` at the swap's price. The pool fee on this swap MUST be disclosed to funders. *(contract)* (spec §42.1, §42.3; whitepaper A22; `Unb.bounty_swap_at_launch`)

**R8.9** The UNB bought is split: 90% to the builder, 5% to the platform, and the remainder, at least 5% of `x`, burned. In integers: builder `⌊β_b·x⌋`, platform `⌊β_p·x⌋`, burn `x − ⌊β_b·x⌋ − ⌊β_p·x⌋`, where `β_b` is `bounty.builder` and `β_p` is `bounty.platform`. *(contract)* (spec §42.1, §47.2; whitepaper A22)

**R8.10** Bounty UNB paid to a builder fills that wallet's entry bond before anything else. Only the excess is the builder's to hold, once it vests (R8.11). A wallet short of its bond fills it from bounty UNB first, then from the withheld share of its USDC claims (R6.8). *(contract)* (spec §42.1, §50.1)

**R8.11** Bounty UNB a builder receives beyond its bond vests for 14 epochs, like a claim, before it can be withdrawn: the bounty share (R8.9), a reserve bounty reward (R8.14), the match (R8.17) and a builders release (R9.8). A fraud proof against the wallet forfeits its vesting bounty UNB with the bond, all burned (R6.16). Vested bounty UNB is never clawed back. Whether buyer-funded bounties ship in the first contract deployment is OPEN (owner). *(contract)* (spec §55.1 item 2; whitepaper Annex D)

**R8.12** A wallet that holds UNB MAY post a part like any payer. The part is still posted in USDC (R8.1). (spec §42.1)

### 8.2 The reserve's bounty rewards

**R8.13** The rewards reserve pays bounty rewards in two phases. The first phase runs for 12 months from token launch. The second phase runs from its end until the reserve is spent. *(contract)* (spec §49.1)

**R8.14** In the first phase only the founder MAY post reserve bounties. Each pays 50,000 UNB from the reserve to the posted winner of an accepted route, when the route passes, with the founder as evaluator. *(contract)* (spec §49.1; whitepaper A22)

**R8.15** Reserve bounty rewards paid in one epoch MUST NOT exceed 137,000 UNB. A reserve bounty beyond the epoch's budget is refused. Each accepted route pays its builder one reward. The poster's own wallet is never paid. *(contract)* (spec §49.1; `UnbLaunch.reserve_day_le_budget`, `UnbLaunch.builder_take_once_per_route`, `UnbLaunch.funder_never_paid`)

**R8.16** In the second phase the reserve posts no bounties. It only matches buyer-funded parts as they are paid (R8.17). The match does not apply in the first phase. *(contract)* (spec §49.1; whitepaper A22)

**R8.17** For each paid part, a match `M = ⌊m·x⌋` is added for the builder, where `x` is the UNB the part bought (R8.8) and `m` is 5%. The match is measured on the UNB bought, never on the USDC posted, and needs no price feed. It is paid from the reserve's builders part while it lasts, then from the rest of the reserve; the source changes nothing else. *(contract)* (spec §42.4, §55.1 item 3; whitepaper A22; `Unb.bounty_bought_match_never_profits`, `Unb.bounty_posted_match_leaks`)

**R8.18** `m` MUST NOT exceed the burn share of R8.9, counting the match from every source together. With `m ≤ b`, a funder that is also the builder loses at least the pool fee on every part. With `m > b` it profits. *(contract)* (spec §42.1, §42.4; `UnbDesign.wash_bound`, `Unb.bounty_self_funding_loses`, `Unb.bounty_match_over_burn_profits`)

**R8.19** Matches paid in one epoch MUST NOT exceed the match budget not set. Matches are granted in payout order until the budget is reached, and a part paid after that gets no match. The budget is OPEN (owner). *(contract)* (spec §42.3; whitepaper A22)

**R8.20** Bounty rewards and matches are payment for work not yet done, not earnings. The rule that the reserve never matches earnings (R10.9) stands. *(contract)* (spec §42.1)

### 8.3 Review of reserve bounties

**R8.21** A builder claims a reserve bounty by a submission, which posts nothing up front. A rejected submission costs its builder 10% of the bounty's reward, taken from the builder's next reserve bounty reward and burned. A builder with such a cost still unpaid has at most one submission pending. *(contract)* (spec §49.1, §63)

*Informative.* Review by delivery record (R8.22) is what stops farming in the launch simulation: with it, no farmer wallet won anything even with no deposit and the highest junk acceptance rate modelled. The up-front deposit only made newcomers buy UNB before they could earn any (spec §63). That makes "what counts as a delivery record" load-bearing.

**R8.22** The reviewer considers submissions from builders with a delivery record first. Junk competes only for bounties nobody honest delivered. What counts as a delivery record is not specified. (spec §49.1; whitepaper §12)

**R8.23** Every decision on a submission, accept or reject, is recorded on-chain with a hash of its reason. A decision with no reason recorded is refused. *(contract)* (spec §49.1)

**R8.24** A second reviewer group, drawn from the pilot's named operators (R11.4), joins the review within 12 months of token launch. How the group is named on-chain, and how its decisions combine with the founder's, are OPEN (owner). (spec §49.1)

**R8.25** The founder's role as sole reviewer is a disclosed trust point (R11.13). The proofs do not show that accepted routes are good, or that wallets linked to a funder are detected. (spec §49.3; whitepaper A22)

*Informative.* Without review by record and the deposit, the launch simulation found that one farmer with many wallets took most founder-directed UNB at a small junk-acceptance rate. With both, farming failed in the model (spec §49.1). The match is bounded by the burn because a self-funded bounty must lose money at any pool fee; measured on USDC posted, a funder that is also the platform and the pool's only liquidity provider would profit (spec §42.4).


## 9. Supply, allocation and distribution

This chapter fixes how much UNB exists, who holds it at genesis, and the only ways it leaves each allocation: bounty rewards and releases, partner bonds, the public launch pool, locks and the burn. Amounts here are in UNB unless a rule says USDC (R0.6).

| Term | Meaning |
|---|---|
| Genesis | The single mint of UNB at token launch. It has happened, on Arc mainnet (spec §70.1 item 1). |
| Pool | UNB's public UNB–USDC pool, named in the Settlement contract (R9.27). |
| Public launch pool | The allocation placed on the open market at genesis. |
| Unbrowse | The development company and its team, through disclosed wallets (the founder's and the treasury's). Any investors hold through the team line. |
| Builders part | The indexer-seeding part of the reserve: UNB that may reach only indexers, against judged bounties and as bounty matches. Nobody owns it. |
| Indexer | Any wallet other than Unbrowse's, the reserve's and the pool. |
| Rewards reserve | The minting and rewards allocation, locked in the utility contract: indexer sponsorships in delegated staking (partner bonds), later the bounties Unbrowse runs, and the builders part. |

### 9.1 Supply

**R9.1** Total supply is 1,000,000,000 UNB, minted once at genesis on Arc mainnet. Genesis has happened (spec §70.1 item 1); the token contract has no minter. UNB minted after genesis: 0 UNB. The token's address is not given here for now. *(contract)* (spec §42.1, §49.1a, §70.1 item 1; whitepaper §12; `UnbLaunch.lrun_total`)

**R9.2** UNB's decimals are 18, as the live token has them. Payments are in USDC, so decimals matter only for bonds, bounty payouts, burns and trades. (spec §70.1 item 1; whitepaper Annex B)

### 9.2 Allocation at genesis

**R9.3** Genesis allocates the whole supply, and nothing else is allocated later: *(contract)* (spec §68.2; `UnbLaunch.allocation_sums`)

| Holder | Share of supply | Terms |
|---|---|---|
| Rewards reserve (minting and rewards) | 10% | Locked in the utility contract; R9.5 to R9.9 for its builders part, R9.14 to R9.16 and R9.24 to R9.26 |
| Treasury, first tranche | 5% | Locked 3 months (R9.12) |
| Treasury, second tranche | 10% | Locked 6 months (R9.12) |
| Team (investors inside) | 8% | Locked 3 months (R9.12) |
| Airdrop | 0% | None |
| Public launch pool | 67% | The open market (R9.4). PROPOSED |

**R9.4** The public launch pool went to the open market at genesis and trades in UNB's existing public pool (R9.27). Its LP lock is not set, OPEN (owner). Unbrowse adds its own liquidity pool later; when and how large is not set, OPEN (owner). Unbrowse does not sell from the public launch pool. There is no airdrop. (spec §49.1a, §68.2 items 4-5, §70.1 item 7)

**R9.4a** The team intends to buy up to 7% of supply on the open market at launch. Those buys are not an allocation: they are team-held, from disclosed wallets, disclosed under R11.6, and MUST NOT be presented as outside demand. They count as insider UNB wherever insiders are bounded. (spec §68.2 item 7)

### 9.3 The builders part

**R9.5** The builders part is held apart inside the reserve; how much of the reserve it is is OPEN (spec §68.4). Builders UNB moves only to indexers, as bounty releases and matches. No call moves builders UNB to the pool, to Unbrowse or to any other wallet, and no operation moves UNB into it. *(contract)* (spec §49.1, §51.1 item 5, §68.2 item 1; `UnbLaunch.builders_only_to_indexers`, `UnbLaunch.builders_never_to_pool`, `UnbLaunch.pool_never_from_earmarked`)

**R9.6** Removed (spec §65). It set the founder's own stake at zero inside a founder allocation that was all earmarked for indexers; Unbrowse now owns its team and treasury lines (R9.12).

**R9.7** Removed (spec §65). The team's stake is the team line (spec §68); how it divides between team, company and investors is a cap-table matter, not a protocol rule.

**R9.8** Builders UNB is released to indexers only against judged work, never on a clock: 1 UNB for each UNB of reserve bounty reward paid for a route accepted under review (R8.14, R8.21 to R8.24). Buyer-funded parts release none under this rule; on them the builders part pays only the match (R8.17), within `m ≤ b` (R8.18). The utility contract makes each release with the payout it rides on, recorded under R8.23; nobody calls it by hand. *(contract)* (spec §49.1, §55.1 item 3; `UnbLaunch.demandRelease`, `Unb.bounty_bought_match_never_profits`)

**R9.9** Counting buyer-funded parts for R9.8 would let a builder that funds its own part get back more than it paid (spec §55.2), so they do not count. After the first phase the builders part moves only as matches. Whether judged bounties funded from it continue after the first phase, judged with the second reviewer group (R8.24), is OPEN (owner) (`allocation.builders_after_phase1`: not set). (spec §49.1, §55.3; `Unb.bounty_match_over_burn_profits`)

*Informative.* At the launch simulation's modelled rates, builders releases plus the reserve's own rewards over the simulated four years exceed the 10% line, so the line runs out earlier than simulated; the derived caps are OPEN (spec §68.3).

### 9.4 Genesis seats

**R9.10** Removed (spec §51). No genesis seats are bonded.

**R9.11** Removed (spec §51). It handed genesis seats to indexers one for one; the handover is now measured by the founder's share of listed routes (R11.14).

### 9.5 Unbrowse's lines

**R9.12** The team and treasury lines unlock by locks: a line locked `L` months moves nothing before month `L` and may move all of itself from month `L`, counted from genesis. The team (8%) and the treasury's first tranche (5%) are locked 3 months; the second tranche (10%) is locked 6 months. Nothing unlocks at genesis. Paid volume, price and usage are not inputs. Investor UNB comes out of the team line and unlocks no faster. *(contract)* (spec §68.2; `UnbLaunch.locked_releases_nothing`, `UnbLaunch.team_release_bounds`, `UnbLaunch.treasury1_release_bounds`, `UnbLaunch.treasury2_release_bounds`, `UnbLaunch.launch_schedule_values`, `UnbLaunch.insiders_unlocked_values`, `Unb.vest_ignores_volume`)

**R9.12a** Removed (spec §68). It capped Unbrowse's genesis unlock; nothing unlocks at genesis now.

**R9.13** Removed (spec §66).

### 9.6 Rewards reserve

**R9.14** The reserve releases UNB only for: reserve bounty rewards (R8.14); the bounty match once the builders part is spent (R8.17); partner bonds lent (R9.24); and the listing roots it posts (R2.20). It MUST NOT match contributor, skill or website earnings, and MUST NOT airdrop liquid UNB. *(contract)* (spec §42.1, §48.1, §49.1, §70.1 item 6; whitepaper §12)

**R9.15** Everything the reserve pays out, over any sequence of operations, is at most its allocation, 10% of supply. *(contract)* (whitepaper A22, A26; `UnbLaunch.reserve_outflow_le_allocation`, `UnbLaunch.reserve_rewards_le_reserve`)

**R9.16** The reserve has no time limit. It ends when it is spent. It pays no onboarding (R9.17). Real UNB is never handed out free, in the pilot or after it (R11.4). (spec §42.1, §70.1 items 1 and 6; whitepaper Annex E)

### 9.7 Onboarding

**R9.17** Onboarding is paid by Unbrowse's sponsor, part of its core infrastructure (R11.13), in USDC. The reserve pays none of it. The sponsor checks one sign-up per person off chain, which a contract can't do. *(client)* (spec §70.1 item 6)

**R9.18** The sponsor allows one sign-up per sign-in account, per node address and per owner wallet, ever, and at most 3 a day from one network address. It gives out at most $100.00 a day in gas. *(client)* (spec §70.1 item 6)

**R9.19** Removed (owner, 31 October 2026; spec §70.1 item 6). It granted the reserve's onboarding budgets in order.

**R9.20** The sponsor pays the gas of a new node's own Unbrowse writes (its identity and metadata, listing roots, fee, agent keys, claims and vested withdrawals), up to $0.25 a sign-up for the node's life. It never relays a write that moves the node's money in or out: deposits, withdrawals, transfers or approvals. Later writes are paid by the writer, through a relayer (R1.7). *(client)* (spec §70.1 item 6)

**R9.21** Removed (owner, 30 October 2026; spec §72). It granted each sign-up fee credit in Settlement; the sponsor grants no credit.

**R9.22** Removed (owner, 30 October 2026; spec §72). It made a call paid from fee credit pay nobody.

**R9.23** Removed (owner, 31 October 2026; spec §70.1 item 6). It set an eligibility deposit for trial credits; the one-per-person sign-up replaces it. A contributor that only lists and earns needs no deposit.

### 9.8 Partner bonds

**R9.24** The reserve MAY lend entry bonds only to named partners, under an agreement disclosed before lending starts, with the partner liable for any forfeit. A lent bond stays the reserve's UNB: the agent cannot sell, transfer or withdraw it. No other bond is lent; starter bonds are not part of the protocol. *(contract)* (spec §33.3, §49.2)

**R9.25** Anyone MAY recall a partner bond once its agent has claimed nothing for 14 epochs. *(contract)* (spec §33.3; whitepaper §17)

**R9.26** Partner bonds out at any time MUST NOT exceed 30% of the reserve's allocation at genesis, measured against that allocation and not the remaining balance, so bounty rewards are never blocked while loans sit at the cap. *(contract)* (spec §49.2; `UnbLaunch.loans_within_cap`, `UnbLaunch.unguarded_reward_breaks_cap`)

### 9.9 The pool

**R9.27** The pool is UNB's existing public UNB–USDC pool on Arc, named in the Settlement contract at deployment. A deploy names that pool and seeds none of its own. Every swap the protocol makes goes through it: bond buys, the withheld share of claims, the burn share and bounty payouts. Payments for calls never touch it. *(contract)* (spec §41.1, §70.1 item 7; whitepaper §12)

**R9.28** The pool charges 4% on every swap, paid to liquidity providers in proportion to the liquidity they supply, falling to 3% once the network has 20,000 daily active agents. How daily active agents are counted, and by whom, is not specified. Whether the company instead takes a flat share of UNB volume (D-fee3) is OPEN (owner) (Annex C). (spec §33.1, §35.1, §40.3)

**R9.28a** A trade tax of 4% on UNB trades is PROPOSED. It goes to Unbrowse, to fund the company. Whether it is the fee of R9.28 or on top of it is OPEN (owner). (spec §68.2 item 6)

*Informative.* Buying `k` bonds of `N` UNB at once from a pool holding `x` UNB and `y` USDC costs more than `y·kN/(x − kN)`, however the purchase is split, while nobody else trades in between (`UnbLaunch.accepted_ge_bound`, `UnbLaunch.sybil_bonds_cost`, `UnbLaunch.split_buys_cost`).

### 9.10 The burn

**R9.29** UNB is burned from: the burn share of every detail fee (5%) and of every skill call and execute price (5%), swapped from USDC; the burn share of every bounty payout (R8.9); every bond forfeited for fraud; the UNB bought with unvested claims forfeited for fraud; every rejected submission's deposit (R8.21); and every lost escalation bond (R5.15). Burned UNB is destroyed and paid to nobody. *(contract)* (spec §41.1, §42.1, §47.1, §49.1; `UnbLaunch.lrun_burned`)

**R9.30** Since nothing mints and burns only grow, the unburned supply can only shrink. The burn share of fees is a buyback funded from fees and MUST be disclosed as one; it is not a price support. (spec §41.1; whitepaper §12; `Unb.wash_never_free`)


## 10. What no version may change

This chapter is the constitution: a permanent list, which no deployment of Unbrowse may change, and the redeploy-only parameters, which change only with a new deployment. It also states what the protocol does not have: owners, votes and price feeds.

### 10.1 The permanent list

**R10.1** A deployment that breaks any item of R10.2 to R10.10 is a fork under another name. The reference client MUST NOT move to it. *(client)* (spec §38.4; whitepaper §7)

**R10.2** No UNB is minted after genesis (0 UNB). *(contract)* (whitepaper §7; R9.1)

**R10.3** The contracts have no owner and no admin keys. No function lets any party, Unbrowse included, change a split, the site-escrow rules or a contract after deployment. *(contract)* (whitepaper §7, §17; spec §70.1 items 2 and 6)

**R10.4** A failed call is free: within the free-failure cap (R4.20) a failed line costs its payer nothing, and nobody is paid for a failure. Beyond the cap it pays as a passed line. *(contract)* (whitepaper §7; spec §70.1 item 2; `UnbLaunch.free_failure_costs_nothing`, `UnbLaunch.free_failures_bounded`)

**R10.5** The website whose API a route calls has a share of every detail fee, held in escrow until it claims. *(contract)* (whitepaper §7)

**R10.6** Stake never decides which entry is picked or what a node is paid for serving. Bond a wallet assigns to a route earns a share of that route's pool (R6.26), paid by the contract, and nothing else. *(contract)* *(client)* (whitepaper §7; spec §30.2, §33.2, §71; `Unb.pick_ignores_stake`, `UnbPool.line_pays_wallet_at_most_contrib`)

**R10.7** Unbrowse's team and treasury lines unlock by time only: nothing at genesis, the team and the treasury's first tranche after 3 months, the second tranche after 6 months, never by paid volume. *(contract)* (whitepaper §7; spec §38.4, §68.2; `Unb.vest_ignores_volume`, `UnbLaunch.locked_releases_nothing`, `UnbLaunch.team_release_bounds`)

**R10.8** The reserve's builders part moves only to indexers, never to the pool or to Unbrowse. *(contract)* (whitepaper §7; spec §50.1, §68.2 item 1; `UnbLaunch.builders_never_to_pool`)

**R10.9** The rewards reserve never matches earnings. Bounty rewards and the bounty match are not earnings (R8.20). *(contract)* (whitepaper §7; spec §42.1)

**R10.10** A bond is forfeited only for provable fraud, and what is forfeited is burned. *(contract)* (whitepaper §7; spec §33.2)

### 10.2 Redeploy-only parameters

**R10.11** These are constants of the immutable contracts and change only with a new deployment that users choose to move to: the fee splits (`fees.*`); the withdrawal delay (`time.withdrawal_delay`); the bond's opening price, floor and price rule, all in UNB (`bond.*`); the withheld share (`bond.withheld_share`); the route pool's entry share and gate (`route_pool.*`); partner bonds' loan cap and idle recall (`partner.*`); the bounty deposit, deadline range and minimum (`bounty.deposit`, `bounty.deadline_range`, `bounty.minimum`); the escrow wait (`escrow.wait`); the HTTP domain proof's witnesses, majority, windows, answer deposit, request deposit, fee, re-check, seasoning and draw (`domain.*`); the builders part's release (`allocation.builders_release`); the vesting and unbonding periods (`claims.*`); the free-failure cap `ρ` and its floor `N` (`refund.max_fail_rate`, `refund.min_lines`) and its window (`refund.window`); the relayer margin (R1.7); the reserve's bounty budget and phases (`bounty.phase1`, `bounty.phase1_reward`, `bounty.phase1_daily`); and the bounty split, match rate and match budget (`bounty.builder`, `bounty.burn`, `bounty.platform`, `bounty.match_max`, `bounty.match_daily`). *(contract)* (whitepaper §7, §17; spec §70.1 items 2 and 6)

**R10.12** A redeploy-only parameter whose status is *launch* or *proposed* MAY be tuned in the pilot and is fixed when the mainnet contracts deploy. One whose status is *open* MUST be set before then. (R0.3; whitepaper Annex B)

**R10.13** Everything else, prices included, is set by the market or by each client. (whitepaper §7)

### 10.3 What the protocol does not have

**R10.14** Rules change only by a new deployment that users choose to move to. There is no council, no vote and no party that decides disagreements. UNB carries no vote. (whitepaper §7, §17; spec §70.1 items 2 and 6)

**R10.15** The node and contracts are open source and may be forked by anyone. Unbrowse writes the code and is not a party to the protocol. (whitepaper §7, §14, §17)

**R10.16** Stake neither ranks nor votes. Listing needs no bond, and no role needs the bond posted in full (R6.11). A bond's size buys no rank, no pick, no capacity and no vote. Bond assigned to a route earns from that route's pool (R6.26) and nothing else. *(contract)* *(client)* (spec §30.2, §33.2, §51.1 item 4, §71)

**R10.17** No rule reads a price feed. No oracle or time-weighted price enters any contract or client rule. Bonds and bounty payouts are counted in UNB; payments, deposits, claims and the sponsor's onboarding in USDC; no rule converts between them (R0.6). *(contract)* *(client)* (spec §41.1, §48.1, §70.1 item 6)

### 10.4 Policies outside the protocol

*Informative.* The items below are policies of the project, not rules of the protocol. No contract enforces them.

*Informative.* Lending markets. The project will not list UNB on lending markets, seed them, or provide liquidity there. This is published as policy and disclosed as unenforceable: anyone can list a token. The case modelled for it was renting key-share seats cheaply with borrowed UNB (spec §49.3); there are no seats since spec §51, and borrowed UNB would still make bonds cheap to rent. (spec §50.1)


## 11. Launch

This chapter fixes the order in which the network starts, the gates before it opens to everyone, what the pilot must measure, and what is disclosed about the founder's role while the network is small. The gates are launch rules set by Unbrowse for its own launch, not contract rules.

| Term | Meaning |
|---|---|
| Pilot | The closed, unannounced run of the whole protocol with named operators, before the network opens. |
| Named operators | The node runners admitted to the pilot, each known to Unbrowse and listed in the pilot's published report. |
| Outside wallet | A paying wallet that neither the founder, Unbrowse nor any named operator runs or funds. |
| Token launch | Genesis of UNB on Arc mainnet (R9.1). It has happened (spec §70.1 item 1). |
| Opening | Admitting everyone to the network and announcing it. |

### 11.1 Phases

**R11.1** The network starts in four phases, in this order: the token (done); the closed pilot; the opening; the handover. No phase after the token starts before the one before it has run with real work. (spec §38.4, §50.1, §70.1 item 1)

**R11.2** Removed (owner, 28 October 2026). It described a product outside the protocol.

**R11.3** The pilot runs the whole protocol end to end: settlement, claims, the free-failure cap, serving and the liveness rule, relays, relayed writes, listing roots, bonds, the sponsor's onboarding, partner bonds, the reserve's builders releases and bounty rewards, site escrow, ratings and ranking with fallback. It MAY run on Arc mainnet with the real token, provided Settlement holds only the named operators' and their agents' funds. Contract tests run on Arc testnet. (spec §38.4, §70.1 item 1; whitepaper §18)

**R11.4** The pilot is closed and unannounced. Its full-node operators are named operators. About 1,000 agents take part, most in light mode. Its length is not set, OPEN (owner). Real UNB is not handed out free. (spec §38.4, §70.1 item 1; whitepaper Annex E)

**R11.5** UNB was minted once at genesis (R9.1), before the pilot. The network opens only when all four gates of R11.8 hold, not on a date. The Settlement contract is active from deployment, with no minimum number of operators and no cap on any one operator's share. (spec §50.1, §70.1 item 1; whitepaper §18)

**R11.6** Before the network opens the following MUST be disclosed: how UNB's genesis supply is held against the lines of R9.3, and in which wallets; Unbrowse's team and treasury lines, their locks and wallets; the reserve's wallet in the utility contract; the public pool's terms and its LP lock; the trade tax and its recipient; the team's launch buy (R9.4a), its cap and its wallets; any market maker's terms; the founder's routes and the entries it serves; Unbrowse's core infrastructure (R11.13); and any purchase of UNB by Unbrowse. (whitepaper §17; spec §65.5, §68.2, §70.1 items 1 and 9, §70.4)

**R11.7** The handover runs from the opening. Others' listings take over from the founder's (R11.14), builders UNB is released from the reserve against judged bounties and then as matches (R9.8), a second reviewer group joins the bounty review (R8.24), and founder-judged reserve bounties end with the first phase (R8.13). No contract changes for it. (spec §49.1, §51.1 item 5; whitepaper §12, §18)

### 11.2 Opening gates

**R11.8** The network does not open to everyone until all four hold: (spec §50.1, §70.1 item 1; whitepaper §18)

- (a) in one calendar month of the pilot, at least 50 distinct outside wallets paid for route details, with their paid volume measured from claimed receipts and published;
- (b) the distribution, vesting and settlement contracts audited, with findings published and resolved, and checked against the Lean definitions (`formal/launch_defs.json`);
- (c) a legal opinion covering at least the team, treasury and reserve lines and the buy-and-burn;
- (d) the pilot measures of R11.10 reported, at least the first four.

The token launched before (b) and (c) held. That MUST be disclosed as a risk; both stay gates before the opening. (spec §70.1 item 1)

**R11.9** The legal opinion of R11.8(c) SHOULD also cover the public launch pool, the pool fee, card payments, any market maker's terms, the sponsor's onboarding, the route pool's fee share paid to stake (R6.26) and the reserve's bounty rewards, the trade tax, the team's launch buy, the securities exposure of Unbrowse's team and treasury lines and of the reserve's UNB distributed for work, the public description of UNB's value (spec §67), the token's launch before the gates, and automatic bot-challenge passing. (spec §48.3, §70.1 items 1 and 6; whitepaper §17, §18)

### 11.3 Pilot measures

**R11.10** The pilot measures, and reports: *(client)* (spec §47.4, §50.1, §51.3)

- serving cost per route-month;
- how fast an entry that served nothing is detected and taken off the ranking (R7.11);
- payment-graph link recall for self-payers;
- the semantic check's cost and catch rate;
- whether workers learn to spot canaries;
- the share of failure claims that are false;
- how fast contributors relearn a broken route.

**R11.11** Each measure feeds a parameter in Annex A. A parameter that the measures change is republished, with its new value and source, before the mainnet contracts deploy (R10.12). (spec §47.4)

*Informative.* The pilot's proposed go/no-go criteria, beyond the gates (planted faults leaving the top picks, broken entries losing their calls, the cost of bought ratings, the largest operator's share), are in whitepaper Annex E. They are proposals, not rules.

### 11.4 The founder's trust role

**R11.12** Early on, one operator, the founder included, MAY list and serve most routes, and early ratings come from payers with short records. Both MUST be disclosed. (spec §48.1; whitepaper §17)

**R11.13** The founder is the network's main trust point until the handover is well under way, and this MUST be disclosed as such: (spec §48.3, §49.3, §50.3, §55.1, §70.1 item 9; whitepaper §12, §17)

- sole judge of the reserve's bounties in the first phase (R8.14, R8.25);
- holder of the team line (8%) and the treasury (5% and 10%), all locked at genesis (R9.12), and of up to 7% bought at launch (R9.4a);
- judge of the work that releases builders UNB, since only reviewed reserve bounties release it at the full rate (R9.8);
- operator of Unbrowse's core infrastructure beside the network: the onboarding sponsor and its sign-up page (R9.17), usage telemetry (on by default in a release, off with one command) and the release channel. None of it is on the call path; none of it can move a balance or change a route. (spec §70.1 item 9)

**R11.14** The handover is measured by the founder's share of listed routes. That is a listing share, not a share of paid picks; the pilot measures picks. Slow listing by others slows the handover. Both MUST be disclosed. (spec §51.1 item 5)

*Informative.* In the launch simulation, on the calculator's map-growth path (an assumption about how fast others list), the founder's share of listed routes fell below half at about month two and below a third at about month three (spec §51.1 item 5; `sim/launch-2026-10-27/s51.py`). These are modelled on assumed inputs, not forecasts.


## Annex A. Parameters

Every protocol parameter, with its value, status, the date it was decided and the decision it came from (R0.3).

| Parameter | Value | Status | Since | Decided in | What it is |
|---|---|---|---|---|---|
| `supply.total` | 1,000,000,000 UNB | constant | 2026-10-14 | spec §7, §12 | fixed supply, minted once at genesis (done, Arc mainnet, §70.1 item 1) |
| `supply.minted_after_launch` | 0 UNB | constant | 2026-10-14 | spec §7 constitution | UNB minted after launch |
| `supply.decimals` | 18 | constant | 2026-10-31 | spec §70.1 item 1 | UNB decimals (the live token on Arc mainnet) |
| `allocation.reserve` | 10% | launch | 2026-10-29 | spec §68.2 item 1 | minting and rewards: locked in the utility contract; pays indexer sponsorships in delegated staking (partner bonds), later the bounties Unbrowse runs itself, plus indexer seeding (the old builders allocation's job); replaces the 20% reserve and the 30% builders allocation |
| `allocation.treasury_1` | 5% | launch | 2026-10-29 | spec §68.2 item 2 | treasury, tranche 1: locked 3 months from genesis, then unlocked in full |
| `allocation.treasury_2` | 10% | launch | 2026-10-29 | spec §68.2 item 2 | treasury, tranche 2: locked 6 months from genesis, then unlocked in full |
| `allocation.team` | 8% | launch | 2026-10-29 | spec §68.2 item 3 | team (any investors inside it): locked 3 months from genesis, then unlocked in full |
| `allocation.public_pool` | 67% | proposed | 2026-10-29 | spec §68.2 item 5 | public launch pool / open market: the rest of supply; in UNB's existing public UNB–USDC pool (pool.seeding) |
| `allocation.airdrop` | 0% | launch | 2026-10-29 | spec §68.2 item 4 | no airdrop: a discretionary one was rejected because without a standard rule it would read as the team airdropping to itself |
| `allocation.team_launch_buy_max` | 7% | launch | 2026-10-29 | spec §68.2 item 7 | most of supply the team intends to buy on the open market at launch; not an allocation; team-held, wallets disclosed, never counted as outside demand |
| `allocation.builders_release` | 1 | proposed | 2026-10-28 | spec §49.1, §55.1 item 3, §65, §68.2 item 1 | indexer-seeding UNB released from the minting and rewards line to an indexer per UNB of reserve bounty reward paid for a route accepted under review; buyer-funded parts release none (they get only the match) |
| `allocation.builders_after_phase1` | not set | open | 2026-10-28 | spec §55.3 | whether judged bounties funded from the indexer-seeding part continue after the first phase, judged with the second reviewer group |
| `vesting.lock_short` | 3 months | launch | 2026-10-29 | spec §68.2 items 2-3 | lock on the team line and treasury tranche 1: nothing moves before this month, all of it may after |
| `vesting.lock_long` | 6 months | launch | 2026-10-29 | spec §68.2 item 2 | lock on treasury tranche 2 |
| `time.epoch` | 24 hours | launch | 2026-10-19 | spec §26 | one epoch; timing only |
| `time.withdrawal_delay` | 2 epochs | constant | 2026-10-19 | spec Annex B | delay on deposit withdrawals |
| `fees.contributor` | 55% | constant | 2026-10-27 | spec §47.2 | detail fee: the route's contributor |
| `fees.website` | 30% | constant | 2026-10-27 | spec §47.2 | detail fee: the website's escrow |
| `fees.server` | 5% | constant | 2026-10-28 | spec §47.2, §51.1 item 2 | detail fee: the node that served a passed line (often the contributor); nobody is paid on a failed line within the free-failure cap |
| `fees.burn` | 5% | constant | 2026-10-24 | spec §47.2 | detail fee: swapped for UNB and burned; takes the rounding remainder |
| `fees.platform` | 5% | constant | 2026-10-24 | spec §47.2 | detail fee: platform |
| `fees.skill_author` | 90% | constant | 2026-10-24 | spec §33 | skill call and execute price: author or site |
| `fees.skill_burn` | 5% | constant | 2026-10-24 | spec §33 | skill call and execute price: burn |
| `fees.skill_platform` | 5% | constant | 2026-10-24 | spec §33 | skill call and execute price: platform |
| `fees.smallest_unit` | $0.000001 | constant | 2026-10-27 | spec §41 | USDC's smallest unit; the only price floor |
| `fees.suggested_detail` | $0.01 | client | 2026-10-27 | spec §41 | client's suggested detail-fee price; each contributor sets its own |
| `fees.fetch_authorisation` | 1 epoch | proposed | 2026-10-28 | spec §54 | longest a pay-on-fetch USDC authorisation stays valid after signing (its validBefore) |
| `fees.burn_batch_max_share` | 0.5% | proposed | 2026-10-29 | spec §63 | most of the pool's USDC reserve one burnBatch swaps (R4.6); the rest waits for the next epoch |
| `refund.min_lines` | 20 | proposed | 2026-10-31 | spec §70.1 item 2 | N: the floor of the free-failure cap ρ·max(n, N); a fresh payer fails for free at most ρ·N times |
| `refund.max_fail_rate` | 25% | constant | 2026-10-26 | spec §70.1 item 2 | ρ: failed lines over the window above ρ·max(n, N) pay as passed lines; within it a failed line is free (contract) |
| `refund.window` | 30 epochs | proposed | 2026-10-26 | spec §70.1 item 2 | window over which a payer's paid and failed lines are counted for the free-failure cap |
| `refund.false_fail_gate` | 10% | client | 2026-10-27 | spec §47.1 item 3 | τ: estimated false-fail rate above which servers and contributors may decline to serve a payer |
| `rating.canary_share` | 5% | launch | 2026-10-27 | spec §47.1 item 2 | share of public-route fetches that are canaries |
| `rating.complaints_per_day` | 1 | launch | 2026-10-27 | spec §47.1 item 8 | complaints per verified person per route per day |
| `rating.rebuttal_window` | not set | open | 2026-10-27 | spec §47.1 item 4 | window for the shape-hash rebuttal (the simulation used 6 hours) |
| `rating.escalation_start` | not set | open | 2026-10-27 | spec §47.1 item 6 | starting escalation bond for a re-run |
| `rating.local_demotion` | 2 hours | client | 2026-10-20 | spec §29.1, Annex B | a failure or bad rating that does not count in shared reputation demotes the entry in the payer's own client this long |
| `rating.canary_penalty` | not set | open | 2026-10-27 | spec §47.1, Annex B | how long a payer that misreports a canary has its rating weight cut and MAY be declined by servers applying the gate |
| `rating.declared_fault` | not set | open | 2026-10-27 | spec §47.1, Annex B | how soon after the first failure a declared fault counts, and how much less reputation it loses |
| `rating.payer_weight` | not set | open | 2026-10-20 | spec §27.1, A5, Annex B | g: a payer's rating weight from its age, spend and spread; the pilot fits it |
| `rating.decay` | not set | open | 2026-10-20 | spec A5, Annex B | δ: decay of a rating's weight per epoch; the pilot fits it |
| `ranking.switch_margin` | 0.02 | proposed | 2026-10-27 | spec §47.1 item 7 | δ: pass-rate margin a challenger must show over the default entry |
| `ranking.switch_confidence` | 95% | proposed | 2026-10-27 | spec §47.1 item 7 | confidence of the one-sided sequential test |
| `ranking.prior_a` | 2 | proposed | 2026-10-27 | spec A8 | Beta prior a₀ for the weighted pass rate |
| `ranking.prior_b` | 2 | proposed | 2026-10-27 | spec A8 | Beta prior b₀ |
| `ranking.exploration_share` | 5% | proposed | 2026-10-26 | spec A8, §38.5, Annex B, Annex D, §61 | ε: share of picks given to unverified entries on every intent, only for payers within the free-failure cap (R3.4, §61); the pilot fits it |
| `ranking.unverified_uses` | 30 | proposed | 2026-10-29 | spec §61 | counted uses (R5.18) below which an entry is tagged unverified and can get exploration picks; the pilot fits it |
| `ranking.link_hops` | 2 | proposed | 2026-10-27 | spec §47.1 | switch evidence counts only from payers not linked to the challenger's contributor within this many hops of the payment graph |
| `ranking.link_recall_min` | 50% | proposed | 2026-10-27 | spec §47.1 | if the pilot measures self-payer link recall below this, switch evidence counts only from exploration picks |
| `ranking.evidence_cap` | not set | open | 2026-10-27 | spec A8 | cap on an entry's weighted uses in its pass rate (the simulation used 10) |
| `bond.open` | 250,000 UNB | launch | 2026-10-28 | spec §49.1 item 3 | entry bond's opening price |
| `bond.floor` | 50,000 UNB | launch | 2026-10-28 | spec §49.1 item 3 | entry bond's floor, per wallet |
| `bond.alpha` | 0.125 | launch | 2026-10-24 | spec §33.2 | α: price reaction to the join rate |
| `bond.max_daily_fall` | 12.5% | launch | 2026-10-24 | spec §33.2 | most the bond price can fall in one epoch |
| `bond.join_window` | 30 epochs | launch | 2026-10-24 | spec §33.2 | epochs in the mean join rate J̄ |
| `bond.min_mean_joins` | 20 | launch | 2026-10-24 | spec §33.2 | J̄ is at least this many joins an epoch |
| `bond.fraud_weight` | 10 | launch | 2026-10-24 | spec A18 | each proven fraud counts as this many joins |
| `bond.withheld_share` | 50% | constant | 2026-10-26 | spec §38.3 | share of each USDC claim withheld into the bond while short |
| `bond.per_wallet` | 1 | constant | 2026-10-24 | spec §33 | bonds per wallet, covering all its keys and nodes |
| `bond.resize` | not set | open | 2026-10-28 | spec §51.3 | whether to re-size the bond's floor and opening price, which were sized for seat capture; the values stand until the owner decides |
| `route_pool.entry_share` | 70% | proposed | 2026-10-31 | spec §71.1 item 3 | share of a claimed passed line's contributor share paid to the serving entry's wallet; the rest goes to the route's pool (R6.25) |
| `route_pool.gate` | 20 | proposed | 2026-10-31 | spec §71.1 item 5 | passed lines claimed on a wallet's entry on a route before the wallet's stake there counts and earns from the route's pool (R6.27) |
| `claims.vest` | 14 epochs | proposed | 2026-10-24 | spec §33.2 | claims vest after this many epochs; vested earnings are never clawed back |
| `claims.unbond` | 30 epochs | proposed | 2026-10-24 | spec §33.2 | unbonding delay after a wallet leaves |
| `capacity.base` | $2.00 | proposed | 2026-10-24 | spec §33.2 | fees a day any listing wallet may earn |
| `capacity.clean_share` | 0.2 | proposed | 2026-10-24 | spec §33.2 | γ: added capacity per dollar of clean fees |
| `liveness.penalty_cap` | 32 epochs | launch | 2026-10-28 | spec §51.1 item 3 (the §38.4, §50.2 schedule, now on entries) | longest time an entry that served nothing stays off the ranking (1, 2, 4 … doubling to this) |
| `liveness.detection_lag` | 1 epoch | client | 2026-10-28 | spec §51.1 item 3, §51.3 | epochs before an entry that served nothing is off the ranking; the model assumes the next epoch, the pilot measures it |
| `liveness.reports` | not set | open | 2026-10-28 | spec §51.3 | who reports that an entry served nothing, and how many payers' reports it takes |
| `serving.provider_record` | 1 hour | launch | 2026-10-30 | spec §72 item 3 | a seeder's signed provider record stays valid this long |
| `serving.provider_refresh` | 20 minutes | client | 2026-10-30 | spec §72 item 3 | how often a seeder re-announces its provider records |
| `serving.max_providers` | 20 | launch | 2026-10-28 | spec §26, §52.1 item 1 | providers a hash-table lookup returns, at most |
| `dht.k` | 20 | proposed | 2026-10-28 | spec §53.1 item 8 | Kademlia bucket size, and the number of closest peers that keep each provider record |
| `dht.alpha` | 3 | client | 2026-10-28 | spec §53.1 item 8 | queries a lookup keeps in flight |
| `dht.position_bits` | 16 | proposed | 2026-10-28 | spec §53.1 item 5 | leading bits of a node's table position that its identity's registration fixes |
| `dht.nodes_per_identity` | 16 | proposed | 2026-10-28 | spec §53.1 items 1 and 5 | nodes, each with its own peer ID and position, one identity may run |
| `dht.listing_sources` | 2 | client | 2026-10-28 | spec §53.1 item 2 | providers of distinct identities a seeker fetches a site's listings from |
| `privacy.relay` | not set | open | 2026-10-28 | spec §51.3 | how a payer fetches a body without the server seeing what it fetches (relays or index nodes standing in between) |
| `bounty.builder` | 90% | proposed | 2026-10-27 | spec §42 | bounty payout: builder |
| `bounty.burn` | 5% | proposed | 2026-10-27 | spec §42 | bounty payout: burned |
| `bounty.platform` | 5% | proposed | 2026-10-27 | spec §42 | bounty payout: platform |
| `bounty.match_max` | 5% | proposed | 2026-10-27 | spec §42.4 | reserve match, at most this share of the UNB the bounty bought |
| `bounty.phase1` | 12 months | launch | 2026-10-28 | spec §49.1 item 6 | founder-posted, founder-judged reserve bounties run this long |
| `bounty.phase1_reward` | 50,000 UNB | launch | 2026-10-28 | spec §49.1 item 6 | phase-1 reward per accepted route |
| `bounty.phase1_daily` | 137,000 UNB | open | 2026-10-28 | spec §49.1 item 6, §68.3 | phase-1 reserve spend per day, at most; set when the reserve was 20% (200M); old value kept, OPEN for the owner (§68.3) |
| `bounty.deposit` | 10% | launch | 2026-10-28 | spec §49.1 item 7, §63 | cost of a rejected submission, share of the bounty's reward, taken from the builder's next reserve reward and burned; nothing is posted up front (§63) |
| `bounty.second_reviewers_by` | 12 months | launch | 2026-10-28 | spec §49.1 item 8 | a second reviewer group joins by this month |
| `bounty.match_daily` | not set | open | 2026-10-27 | spec §42.3 | daily match budget |
| `bounty.deadline_range` | not set | open | 2026-10-27 | spec §42.3 | bounty deadline range |
| `bounty.minimum` | not set | open | 2026-10-27 | spec §42.3 | minimum bounty |
| `onboarding.gas_per_signup` | $0.25 | proposed | 2026-10-31 | spec §70.1 item 6 | gas the sponsor pays for a new node's own Unbrowse writes, per sign-up, for the node's life (unbrowse-core value) |
| `onboarding.daily_cap` | $100.00 | proposed | 2026-10-31 | spec §70.1 item 6 | most the sponsor pays out in a day, in gas (unbrowse-core value; the credit was removed, §72) |
| `onboarding.signups_per_address` | 3 | proposed | 2026-10-31 | spec §70.1 item 6 | sign-ups a day from one network address; one per sign-in account, node address and owner wallet, ever (unbrowse-core value) |
| `partner.loan_cap` | 30% | open | 2026-10-24 | spec §49.2, §68.3 | partner bonds lent, at most this share of the reserve's launch allocation; set when the reserve was 200M (60M UNB); old value kept, OPEN for the owner (§68.3) |
| `partner.idle_recall` | 14 epochs | launch | 2026-10-24 | spec §33 | a partner bond idle this long is recalled |
| `pool.fee` | 4% | launch | 2026-10-24 | spec §33 | pool fee per trade |
| `pool.fee_later` | 3% | launch | 2026-10-24 | spec §33 | pool fee from 20,000 daily active agents |
| `pool.fee_later_agents` | 20,000 | launch | 2026-10-24 | spec §33 | daily active agents at which the fee falls |
| `pool.seed_lock` | not set | open | 2026-10-28 | spec §49.1a, §65.5, §68.4 | how long the public launch pool's LP position stays locked; the launchpad's term, not yet written down |
| `pool.seeding` | existing public pool | launch | 2026-10-31 | spec §68.2 item 5, §70.1 items 1 and 7 | where the public launch pool (allocation.public_pool) trades: UNB's existing public UNB–USDC pool on Arc, named in Settlement by setPool; a deploy seeds none of its own |
| `pool.own_lp` | not set | open | 2026-10-29 | spec §68.2 item 5, §68.4 | Unbrowse adds its own liquidity pool after launch; when, and how large |
| `pool.trade_tax` | 4% | proposed | 2026-10-29 | spec §68.2 item 6 | trade tax on every UNB trade (a launch term); goes to Unbrowse (trade_tax_to); whether it is the pool fee above or on top of it is OPEN (§68.4) |
| `pool.trade_tax_to` | Unbrowse | launch | 2026-10-29 | spec §68.2 item 6 | where the trade tax goes: to Unbrowse, to fund the company (owner, 29 Oct 2026 21:33 SGT) |
| `agent.confirm_over` | $25.00 | client | 2026-10-19 | spec Annex B | payments other than network fees above this need a confirmation in the node app |
| `agent.max_fetch` | $0.05 | client | 2026-10-30 | spec §72 item 2 | the owner's maximum for one route fee, skill call or execute price, paid without asking |
| `agent.confirm_timeout` | 5 minutes | client | 2026-10-19 | spec Annex B | an unanswered confirmation counts as declined |
| `launch.gate_payers` | 50 | launch | 2026-10-28 | spec §50.1 item 3 | distinct outside paying wallets in one calendar month before the network opens |
| `launch.pilot_agents` | 1,000 | proposed | 2026-10-19 | spec Annex E | agents in the closed pilot, most in light mode (about) |
| `launch.pilot_length` | not set | open | 2026-10-26 | spec Annex E | length of the closed pilot (whitepaper Annex E sketches eight weeks and lists the length as open) |
| `relay.margin` | 10% | proposed | 2026-10-29 | spec §24.3, §33 (C13), Annex B, §63 | relayer margin over the USDC gas it paid (Draft 51 proposed 10%; the company model counts it as zero) |
| `sharing.days` | 3 | client | 2026-10-31 | spec §70.1 item 3 | different days a learned route must pass on before the node lists it by default (used mode) |
| `sharing.runs` | 5 | client | 2026-10-31 | spec §70.1 item 3 | or passed runs, whichever comes first (used mode) |
| `sharing.list_per_day` | 5 | client | 2026-10-31 | spec §70.1 item 3 | listings a node makes by itself a day in used mode (pacing) |
| `sharing.list_per_day_all` | 20 | client | 2026-10-31 | spec §70.1 item 3 | listings a day in the opt-in all mode (pacing) |
| `listing.reserve_root_interval` | 1 hour | launch | 2026-10-26 | spec §38.2, Annex B | the rewards reserve posts one listing root this often |
| `routes.description_max` | not set | open | 2026-10-19 | spec §25.3, Annex B | description length limit, published with the ranking function |
| `routes.binding_window` | 30 epochs | proposed | 2026-10-29 | spec §62 | how long a host binding seen by the client's own browser holds before it is re-checked (R2.27) |
| `routes.optout_recheck` | 1 epoch | proposed | 2026-10-29 | spec §63 | most time between a client's reads of a host's robots rules for the Unbrowse token (R4.32) |
| `routes.site_hosts_max` | 64 | proposed | 2026-10-29 | spec §62 | most hosts a site's policy may list (R4.17) |
| `escrow.wait` | 14 epochs | proposed | 2026-11-01 | spec A11, §27.8, Annex B; roadmap item 8 | waiting period before a proven domain's escrow is released to its wallet, and how long an HTTP binding's shares are held before they are paid (R4.14, R4.15); fixed at deployment |
| `domain.witnesses` | 5 | proposed | 2026-11-01 | roadmap item 8, owner sign-off 2026-11-01 | witnesses drawn for an HTTP domain request or a re-check (R4.15) |
| `domain.majority` | 3 | proposed | 2026-11-01 | roadmap item 8, owner sign-off 2026-11-01 | reveals naming the wallet that bind it; in a re-check, reveals not naming it that overturn the binding |
| `domain.commit_window` | 1 epoch | proposed | 2026-11-01 | roadmap item 8, owner sign-off 2026-11-01 | time from the draw in which a witness commits to its answer |
| `domain.reveal_window` | 1 epoch | proposed | 2026-11-01 | roadmap item 8, owner sign-off 2026-11-01 | time after the commit window in which a witness reveals it |
| `domain.stake` | 10% of `bond.floor` (5,000 UNB) | proposed | 2026-11-01 | roadmap item 8, owner sign-off 2026-11-01 | a witness's answer deposit: UNB it posts with each answer from its own UNB, held by `Domains`, never taken from the bond; returned at the settle, or, for a witness that named a bound wallet, once the binding seasons; lost only when a re-check overturns the wallet it named, 25% to the challenger and the rest burned |
| `domain.deposit` | 2% of `bond.floor` (1,000 UNB) | proposed | 2026-11-01 | roadmap item 8, owner sign-off 2026-11-01 | an HTTP domain request's anti-spam deposit: returned less the fees when bound, burned less them when the request fails |
| `domain.witness_fee` | 0.2% of `bond.floor` (100 UNB) a reveal | proposed | 2026-11-01 | roadmap item 8, owner sign-off 2026-11-01 | paid from the round's deposit to each witness that reveals an answer |
| `domain.recheck` | 10% of `bond.floor` (5,000 UNB) | proposed | 2026-11-01 | roadmap item 8, owner sign-off 2026-11-01 | a re-check's deposit, as much as one answer deposit |
| `domain.seasoning` | 90 epochs | proposed | 2026-11-01 | roadmap item 8, owner sign-off 2026-11-01 | how long an HTTP binding stands, with no re-check open, before its owner may set an execute price or declare hosts; until then anyone may re-check it, the answer deposits of the witnesses who named it stay held, and no new request may bind the domain to another wallet |
| `domain.seed_delay` | 8 blocks | proposed | 2026-11-01 | roadmap item 8 | blocks between a request and the block whose hash seeds its draw |
| `domain.max_probes` | 64 | proposed | 2026-11-01 | roadmap item 8 | tries one draw makes on the witness list before it ends the round for too few witnesses |
| `domain.draw_history` | 8,191 blocks | proposed | 2026-11-01 | roadmap item 8 | how old a seed block may be when drawn, from EIP-2935's history (about 70 minutes on Arc); older, the request ends and its deposit burns |
| `escrow.unclaimed` | not set | open | 2026-10-20 | spec Annex B | what happens to site escrow that is never claimed |

## Annex B. Lean names

Parameters and the Lean definitions and theorems in `formal/` that use them.

| Parameter | Lean |
|---|---|
| `allocation.reserve` | `UnbLaunch.allocation_sums`, `UnbLaunch.reserve_outflow_le_allocation` |
| `allocation.treasury_1` | `UnbLaunch.treasury1_release_bounds` |
| `allocation.treasury_2` | `UnbLaunch.treasury2_release_bounds` |
| `allocation.team` | `UnbLaunch.team_release_bounds`, `UnbLaunch.launch_schedule_values` |
| `allocation.public_pool` | `UnbLaunch.allocation_sums` |
| `allocation.builders_release` | `UnbLaunch.demandRelease` |
| `vesting.lock_short` | `UnbLaunch.team_release_bounds`, `UnbLaunch.treasury1_release_bounds`, `UnbLaunch.locked_releases_nothing` |
| `vesting.lock_long` | `UnbLaunch.treasury2_release_bounds`, `UnbLaunch.locked_releases_nothing` |
| `fees.contributor` | `Unb.split_conserves` |
| `fees.server` | `UnbLaunch.free_failure_costs_nothing` |
| `refund.min_lines` | `UnbLaunch.fresh_payer_free_failures` |
| `refund.max_fail_rate` | `UnbLaunch.fail_backstop_whatever_estimate`, `UnbLaunch.free_failures_bounded`, `UnbLaunch.over_cap_failure_pays_in_full` |
| `ranking.switch_margin` | `UnbLaunch.passes_never_lose_switch` |
| `ranking.prior_a` | `UnbLaunch.shrunkRate_mono` |
| `bond.floor` | `UnbLaunch.joinPrice_ge_floor`, `UnbLaunch.closePrice_ge_floor` |
| `bond.alpha` | `UnbLaunch.bondNext_fall_le_alpha` |
| `bond.max_daily_fall` | `UnbLaunch.closePrice_fall_le` |
| `bond.fraud_weight` | `UnbLaunch.closePrice_mono_frauds` |
| `bond.withheld_share` | `Unb.withhold_pays_at_least_half` |
| `route_pool.entry_share` | `UnbPool.pool_split_conserves`, `UnbPool.entry_share_at_least` |
| `route_pool.gate` | `UnbPool.ungated_earns_nothing` |
| `liveness.penalty_cap` | `UnbLaunch.penalty`, `UnbLaunch.penalty_le`, `UnbLaunch.downEpochs`, `UnbLaunch.down_month` |
| `liveness.detection_lag` | `UnbLaunch.downEpochs`, `UnbLaunch.down_month` |
| `bounty.match_max` | `UnbDesign.wash_bound`, `Unb.bounty_self_funding_loses` |
| `bounty.phase1_daily` | `UnbLaunch.reserve_day_le_budget` |
| `partner.loan_cap` | `UnbLaunch.loans_within_cap` |

To check every proof and run the Monte Carlo against the same definitions, run `sh formal/run_mc.sh`.

## Annex C. Open items

Nothing here is a rule. Each item is OPEN (owner) until it is set and published; a parameter is set before the mainnet contracts deploy (R10.12).

### C.1 Open parameters

Generated from `protocol/params.toml`: every parameter whose status is *open*.

| Parameter | What it is | Decided in |
|---|---|---|
| `allocation.builders_after_phase1` | whether judged bounties funded from the indexer-seeding part continue after the first phase, judged with the second reviewer group | spec §55.3 |
| `rating.rebuttal_window` | window for the shape-hash rebuttal (the simulation used 6 hours) | spec §47.1 item 4 |
| `rating.escalation_start` | starting escalation bond for a re-run | spec §47.1 item 6 |
| `rating.canary_penalty` | how long a payer that misreports a canary has its rating weight cut and MAY be declined by servers applying the gate | spec §47.1, Annex B |
| `rating.declared_fault` | how soon after the first failure a declared fault counts, and how much less reputation it loses | spec §47.1, Annex B |
| `rating.payer_weight` | g: a payer's rating weight from its age, spend and spread; the pilot fits it | spec §27.1, A5, Annex B |
| `rating.decay` | δ: decay of a rating's weight per epoch; the pilot fits it | spec A5, Annex B |
| `ranking.evidence_cap` | cap on an entry's weighted uses in its pass rate (the simulation used 10) | spec A8 |
| `bond.resize` | whether to re-size the bond's floor and opening price, which were sized for seat capture; the values stand until the owner decides | spec §51.3 |
| `liveness.reports` | who reports that an entry served nothing, and how many payers' reports it takes | spec §51.3 |
| `privacy.relay` | how a payer fetches a body without the server seeing what it fetches (relays or index nodes standing in between) | spec §51.3 |
| `bounty.phase1_daily` | phase-1 reserve spend per day, at most; set when the reserve was 20% (200M); old value kept, OPEN for the owner (§68.3) (candidate: 137,000 UNB) | spec §49.1 item 6, §68.3 |
| `bounty.match_daily` | daily match budget | spec §42.3 |
| `bounty.deadline_range` | bounty deadline range | spec §42.3 |
| `bounty.minimum` | minimum bounty | spec §42.3 |
| `partner.loan_cap` | partner bonds lent, at most this share of the reserve's launch allocation; set when the reserve was 200M (60M UNB); old value kept, OPEN for the owner (§68.3) (candidate: 30%) | spec §49.2, §68.3 |
| `pool.seed_lock` | how long the public launch pool's LP position stays locked; the launchpad's term, not yet written down | spec §49.1a, §65.5, §68.4 |
| `pool.own_lp` | Unbrowse adds its own liquidity pool after launch; when, and how large | spec §68.2 item 5, §68.4 |
| `launch.pilot_length` | length of the closed pilot (whitepaper Annex E sketches eight weeks and lists the length as open) | spec Annex E |
| `routes.description_max` | description length limit, published with the ranking function | spec §25.3, Annex B |
| `escrow.unclaimed` | what happens to site escrow that is never claimed | spec Annex B |

### C.2 D-team: the team's share (settled 29 October 2026)

Settled by spec §68: the team line is 8%, locked 3 months, and the treasury 5% (locked 3 months) and 10% (locked 6 months); nothing unlocks at genesis (R9.12); any investors hold through the team line, a cap-table matter. The team may buy up to 7% on the open market at launch, disclosed (R9.4a). The trade tax goes to Unbrowse; the public launch pool trades in UNB's existing public pool (spec §70.1 item 7). Still OPEN (owner): whether the tax is the pool fee or on top of it, the LP lock, when and how large Unbrowse's own pool is, and the new values of the reserve-derived caps, which shrink with the reserve (spec §68.3, §68.4). (spec §33.5, §40.3, §50.1, §65, §66, §68)

### C.3 D-fee3: the company's share of UNB volume

On 24 October 2026 the owner decided the company takes a flat share of all UNB trading volume as revenue. The pool rule (R9.28) pays its fee to liquidity providers in proportion to the liquidity they supply. The two are not reconciled. Since payments moved to USDC (spec §41), UNB volume comes only from bond buys, burn swaps, bounty swaps, cash-outs and trading, and the company's main income is the platform share of fees. Recorded conflict of interest: a fee on UNB volume must never be a reason to route payments through UNB. Under spec §68.2 item 6 the proposed 4% trade tax goes to Unbrowse, which is such a share; whether it replaces R9.28's fee to liquidity providers is OPEN (owner). (spec §35.1, §40.3, §41.4; CONSOLIDATION.md)

### C.4 Onboarding at the alternative budget (retired 31 October 2026)

Retired by spec §70.1 item 6: the reserve no longer pays onboarding, so it has no onboarding budget to choose between. The sponsor's limits are in R9.18 to R9.21.

### C.5 Open since the token went live (spec §70.4)

- How UNB's genesis supply is held today against the lines of R9.3, and in which wallets; disclosed before the opening (R11.6).
- The pilot's length (`launch.pilot_length`), and whether it runs on testnet before mainnet (R11.3).
- The trade tax's relation to the pool fee; Unbrowse's own liquidity (`pool.own_lp`); the reserve-derived caps (spec §68.3, §68.4).

## Annex D. Documents

*Informative.* These explain this specification; none of them is a source of rules (R0.1).

- **The whitepaper**, "On Indexing the Entire Internet's APIs for Agents" (`papers/whitepaper.md`): the case and the mechanism.
- **The economy companion** (`papers/economy.md`): the two currencies, bounties, the bond, allocation and launch.
- **The selection companion** (`papers/selection.md`): ranking, serving, liveness and the checks that keep the map true.
- **Frozen history** (`archive/`): whitepaper Draft 63, economy Draft 50 and the proposal paper of 28 October 2026.
- **The arXiv paper**, "Mining the Machine Web: A Peer-to-Peer Index of Websites' Internal APIs, Paid by Use, Not Issuance" (`arxiv/main.tex`).
- **`formal/`**: the Lean models and theorems named in this specification, and the Monte Carlo that checks them against independent contract-style references (`formal/README.md`).
- **`sim/`**: the simulations behind the values marked as modelled, among them the launch simulation (`sim/launch-2026-10-27/`) and the rating simulation (`sim/rating-2026-10-27/`).
- **The decision log**, `notes/unb-spec.md`, cited here as "spec §NN" until each decision becomes an Unbrowse Improvement Proposal (R0.4).
