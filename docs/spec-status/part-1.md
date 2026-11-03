# Spec status, part 1: §0 to §5

Where the code stands against every numbered rule in chapters 0 to 5 of the protocol specification
([`papers/protocol.md`](../../papers/protocol.md), the draft of 29 October 2026): conventions, roles and keys, routes and listing, calling and
paying, fees and the split, and reports and ranking. Chapters 6 to 11 and the annexes are part 2.

The rows were re-checked against unbrowse-core `main` at `f30d4264` on 3 November 2026, first read at `e8f59f82`.
Every "built" below names a code path that was read, not a doc that says so. Where the spec and the code disagree, this
page says what the code does; the spec is not changed here. Rules the papers have since retired (spec §79: no relayer,
no pay on fetch; §78: no ratings) are **n/a**, and say so. Rule texts follow the papers' staging at faa967d.

- [How to read the tables](#how-to-read-the-tables)
- [Counts](#counts)
- [Where the code is](#where-the-code-is)
- [§0 Conventions](#0-conventions)
- [§1 Roles, accounts and keys](#1-roles-accounts-and-keys)
- [§2 Routes, entries and listing](#2-routes-entries-and-listing)
- [§3 Calling and paying](#3-calling-and-paying)
- [§4 Fees and the split](#4-fees-and-the-split)
- [§5 Reports and ranking](#5-reports-and-ranking)
- [What moves the most rules](#what-moves-the-most-rules)

---

## How to read the tables

| Column | What it holds |
|---|---|
| Rule | The spec's identifier, in the spec's order (R2.27 to R2.29 sit after R2.13, R3.36 and R3.37 after R3.8, R4.32 after R4.17, as the spec places them) |
| Says | A few words of what the rule asks |
| Binds | How the spec marks it: *contract*, *client* (clients and index nodes), *site*, or `—` where the spec marks nothing |
| Status | **built**, **partly**, **differs** (built another way), **not built**, **n/a** (launch, governance, a disclosure, an OPEN question or off-chain process the code can't hold) or **unknown** |
| Evidence | `file` `function` or a test name; for **partly** and **differs**, the gap in one line |

A rule that is part OPEN and part binding is judged on its binding part. A rule whose only content is an OPEN question
is **n/a**.

---

## Counts

| Section | Rules | built | partly | differs | not built | n/a | unknown |
|---|---|---|---|---|---|---|---|
| §0 | 7 | 0 | 1 | 2 | 0 | 4 | 0 |
| §1 | 35 | 13 | 8 | 6 | 3 | 5 | 0 |
| §2 | 30 | 16 | 10 | 1 | 1 | 2 | 0 |
| §3 | 37 | 15 | 11 | 3 | 5 | 3 | 0 |
| §4 | 32 | 18 | 4 | 2 | 4 | 4 | 0 |
| §5 | 22 | 6 | 6 | 0 | 8 | 2 | 0 |
| **All** | **163** | **68** | **40** | **14** | **21** | **20** | **0** |

Chapter 5's ranking is built (roadmap item 7, 31 October 2026): every node computes each entry's standing from the
chain's claimed lines, keeps a default per route, and explores unverified entries. Spec §78 removed ratings.
Commit-reveal, rebuttal, declared faults in the ranking and re-runs are not built, and no failure report or canary
reaches the chain yet. Chapter 4's free-failure cap is built (`FailureCap.sol`); its gaps are execute lines, the
false-fail gate and robots delisting. Chapters 1 to 3 are mostly built: listing writes nothing to the chain, a first claim carries the signed
listing, and credit goes to the earliest root. What differs: the contract keys everything by wallet address and counts
epochs by timestamp, and the receipt line carries fewer fields than the spec's.

---

## Where the code is

| Short name | File |
|---|---|
| `LeanSettlement.sol` | [`unbrowse-settlement/src/lean/LeanSettlement.sol`](../../unbrowse-settlement/src/lean/LeanSettlement.sol), the one contract the node deploys |
| `FailureCap.sol`, `Listings.sol`, `FraudCourt.sol`, `Domains.sol` | beside it in [`unbrowse-settlement/src/lean/`](../../unbrowse-settlement/src/lean/): the free-failure cap, listings learned at first claim, fraud proofs, domains |
| contract tests | [`unbrowse-settlement/test/lean/Settlement.t.sol`](../../unbrowse-settlement/test/lean/Settlement.t.sol), [`Invariants.t.sol`](../../unbrowse-settlement/test/lean/Invariants.t.sol) |
| `api/` | [`unbrowse-node/app/src/api/`](../../unbrowse-node/app/src/api/): `do_goal`, `network_goal` (`goal.rs`), `call_entry`, `run_route`, `bill` (`call.rs`), `do_search` (`search.rs`) |
| `chain/` | [`unbrowse-node/app/src/chain/`](../../unbrowse-node/app/src/chain/): receipts, `reserve`, `running_voucher`, `claim`, `check_agent`, `entry_id` |
| `listing.rs` | [`unbrowse-node/app/src/listing.rs`](../../unbrowse-node/app/src/listing.rs): `SignedListing`, `verify`, `publish`, `Book` |
| `recipe.rs` | [`unbrowse-node/app/src/recipe.rs`](../../unbrowse-node/app/src/recipe.rs): `of_route`, `check`, `content_id`, `verify_body`, `into_route` |
| `share.rs` | [`unbrowse-node/app/src/share.rs`](../../unbrowse-node/app/src/share.rs): `fetch`, `release`, `keep`, `bound` |
| `network.rs` | [`unbrowse-node/app/src/network.rs`](../../unbrowse-node/app/src/network.rs): `BodyVoucher`, `verify_body_voucher`, `accept_receipt`, `search_network` |
| `erc8004.rs` | [`unbrowse-node/app/src/erc8004.rs`](../../unbrowse-node/app/src/erc8004.rs): `ensure`, `publish`, `registration_file` |
| `agents.rs`, `derive.rs` | [`unbrowse-node/app/src/agents.rs`](../../unbrowse-node/app/src/agents.rs), [`unbrowse-node/crates/core/src/derive.rs`](../../unbrowse-node/crates/core/src/derive.rs) |
| `learn.rs`, `store.rs`, `run.rs`, `rank.rs`, `main.rs` | the rest of [`unbrowse-node/app/src/`](../../unbrowse-node/app/src) |
| `identity.rs`, `egress.rs`, `http.rs`, `replay.rs`, `verify.rs`, `robots.rs`, `graph.rs`, `ledger.rs` | the learner, [`unbrowse-node/crates/learn/src/`](../../unbrowse-node/crates/learn/src) |

How these fit together is [ARCHITECTURE.md](../ARCHITECTURE.md); the money paths are [MONEY.md](../MONEY.md); listing
and fetching are [SHARING.md](../SHARING.md).

---

## §0 Conventions

| Rule | Says | Binds | Status | Evidence |
|---|---|---|---|---|
| R0.1 | This document is normative and wins | — | **n/a** | How the papers relate to each other |
| R0.2 | RFC 2119 words; *client* and *contract* markings | — | **n/a** | Convention |
| R0.3 | Parameters named by key, values from `protocol/params.toml` | — | **differs** | No `params.toml` exists; values are constants in `LeanSettlement.sol` (`WITHDRAW_DELAY`, `VEST_EPOCHS`, the split) and `chain.rs` (`EPOCH`, `BOND_FLOOR`, `BOND_OPEN`, `UNBOND`). Part 2 compares them with Annex A |
| R0.4 | Rule identifiers are stable | — | **n/a** | Convention |
| R0.5 | Informative text adds no rule | — | **n/a** | Convention |
| R0.6 | Payments in USDC; bonds, bounties and burns in UNB; no conversion, no price feed (the onboarding clause retired, spec §76) | — | **partly** | Fees, deposits, caps and claims are USDC and the bond is UNB (`LeanSettlement.sol` `usdc`, `unb`); no price feed is read (`poolBuy` compares two quotes of the same pool). Gap: the contract does convert, through the pool, for withholding and the burn |
| R0.7 | An epoch is 24 hours, counted in blocks | — | **differs** | `LeanSettlement.sol` `epoch()` is `block.timestamp / epochLength`, with `epochLength` 86,400 s (`chain.rs` `EPOCH`) |

The informative note on versions after R0.7 adds no rule and isn't counted. It is built: every file the node writes
carries its format's version and a newer one is refused and never written over (`unbrowse-files`, `ALL`; tests in
`app/src/formats.rs`), and each wire protocol is offered under every version the node speaks, newest first, with change
notices versioned by topic (`crates/net/src/wire.rs`; tests in `crates/net/tests/versions.rs`). The table's Kademlia
protocol takes one name in libp2p and isn't run side by side.

---

## §1 Roles, accounts and keys

| Rule | Says | Binds | Status | Evidence |
|---|---|---|---|---|
| R1.1 | Contributor, server, relayer, index node are roles of one node, one wallet, one identity, one reputation | — | **partly** | One node key lists (`main.rs` `list_route`), serves (`share.rs` `release`) and pays (`api/call.rs` `call_entry`). Gap: a node relays no one else's writes, plays no index-node role, and has no reputation |
| R1.2 | A payer pays from its own USDC deposit by vouchers and posts no bond | — | **built** | `LeanSettlement.sol` `_claim` draws from the deposit; a wallet joins the bond only when an entry is credited to it (`creditEntry`, `_list`, `_join`) |
| R1.3 | Listing is free; a contributor is paid only when fetched; its bond fills from payouts | — | **built** | Listing writes nothing to the chain (R2.15) and needs no bond up front (`test_listing_needsNoBondUpFront`); withholding fills the bond (`_withhold`, `test_zeroStart_withholdsHalfIntoBond`). A node's own routes are free to its own agents (`api/call.rs` `run_route`, R3.12), so a contributor is paid only when another node fetches its body |
| R1.4 | A contributor serves its entries or names hosts; nobody buys a place; servers paid by the serving share | client | **built** | Bodies served by the contributor and by nodes that kept them (`share.rs` `provide`, `release`); the share pays the servers a line names (`LeanSettlement.sol` `_payHolders`). A contributor names no hosts; any keeper seeds |
| R1.5 | A website posts no bond and earns without knowing the protocol | contract | **built** | `_claim` adds 30% to `escrow[domainHash]` for every claimed line; `test_escrow_sharesAccrueDuringTheWaitAndArePaidDirectlyAfterIt` |
| R1.6 | Index nodes are optional, untrusted, use the pinned model; ordinary nodes find by site | client | **partly** | Finding by site through the table is built (`peers.rs` `find_signed`). Gap: there are no index nodes; a query naming no site is answered by each node reading every `Credited` event itself (`network.rs` `search_network`, `chain/discovery.rs`), with no embeddings |
| R1.7 | Removed (spec §79): no relayer | — | **n/a** | Retired by spec §79. Every write is its writer's, paid by the node's own key in USDC on Arc (`rpc::send_write`); the contract repays only the `burnBatch` caller (R4.6) |
| R1.8 | The founder's wallet holds the team line as it unlocks | — | **n/a** | Allocation and governance (§9, part 2) |
| R1.9 | The rewards reserve holds 10%, pays bounties, posts a root every hour | — | **not built** | No reserve contract. Bounties need none: they are bounty stakes any holder posts (`Bounties.sol`; papers PR #46 retires the reserve's bounty role). There is no onboarding help to pay (spec §76) |
| R1.10 | The platform has no privileged settlement role | contract | **built** | `platform` only receives its share: no function is its alone (`LeanSettlement.sol`). The pool is fixed at construction (`pool`, immutable), and a domain's wallet is proven by DNSSEC or bound by HTTP witnesses (`Domains.sol`), with no admin. Claims need no platform node |
| R1.11 | A light node searches, pays and learns, serves nothing for others, posts no bond while it only pays | — | **partly** | `network light` answers no queries and seeds no fetched body (`main.rs`, `peers.rs` `light_mode_answers_no_queries_on_any_protocol`). Gap: it still serves the bodies of the routes it lists |
| R1.12 | One wallet owns a person's nodes, keys, bond and earnings; no accounts | — | **partly** | Once the owner's wallet grants a node's agent keys, the node pays from the wallet's deposit and lists, serves and earns under the wallet's one identity, so its entries, bond and earnings are the wallet's (`owner_nodes.rs`, `listing::lister`, spec §76.2 item 1). Gap: until the wallet grants them, each node's own root key is its own wallet, with its own deposit, listings, bond and earnings; the owner's Privy wallet is linked to it by a signature only (`link.rs`) |
| R1.13 | Any wallet; the app registers its identity and makes any agent key at sign-in; the owner sees neither | client | **differs** | The protocol wallet is the node's own key, a plain EOA. The owner's wallet, Privy's from the website or one they bring (`link_message`, `link_wallet`, `unbrowse-node sign-in --wallet`), signs the link that signs the node in (`link.rs`); nothing in the node needs Privy. At sign-in the node registers its identity as it joins (`peers::start_serving`) and grants its agents' keys (`agents::keep_granted`), neither shown nor asked about. The window keeps the key, identity and agent keys under Advanced. No Circle wallet |
| R1.14 | One ERC-8004 identity per wallet, registered automatically at sign-in; a moved identity has left; agents not registered | — | **partly** | `erc8004.rs` `ensure` registers once per address in Arc's IdentityRegistry (`arc.rs`) and finds an existing one (`held_by`), when the node joins, which waits for the owner's sign-in (`health::to_join`, `link::SIGNED_IN`); agents are keys under the wallet. Gap: the moved-identity rule (R6.21) isn't built |
| R1.15 | Identity metadata holds peer IDs, addresses, version; registration file lists services; no bootstrap list | client | **built** | `erc8004.rs` `publish` writes `unbrowse.peerId`, `unbrowse.addrs`, `unbrowse.version`; `registration_file` lists the libp2p endpoint and `supportedTrust`. One node per identity is written (index 0); no MCP endpoint (optional) |
| R1.16 | Bonds and deposits keyed by `agentId`; payouts to `getAgentWallet`; no Validation Registry | contract | **differs** | `LeanSettlement.sol` keys `_accounts`, `_bond` and entries by address and pays the address; it never reads the identity registry. The Validation Registry is unused, as the rule asks |
| R1.17 | Removed | — | **n/a** | Removed in the spec |
| R1.18 | The wallet certifies each node's peer key; replicas encrypted to the owner's nodes | client | **not built** | No node certificates; the vault is local to one node |
| R1.19 | The website signs in with Sign-In with Ethereum (EIP-4361) | client | **differs** | Privy sign-in, then the wallet signs a plain three-line link message (`link.rs`), not an EIP-4361 message |
| R1.20 | Grant `(pk, cap, expiry)` by `authorizeAgent` with expiry in blocks; `revokeAgent`; made, renewed and revoked by the app, never shown | contract | **differs** | `authorizeAgent(agent, capPerEpoch, expiry)` and `revokeAgent` are built, with the expiry in unix seconds. The node makes its first agent key on its first run with no chain write (`agents::ensure_first`), grants every live key on the chain from sign-in on and renews its own before it runs out (`agents::keep_granted`, hourly and at sign-in); a local node writes no grant (`agent_create`). The automatic key's cap is `agent.key_cap`, 5 USDC an epoch (`agents::AUTO_CAP_USDC`); an older key at 100 takes 5 at its next renewal unless the owner set a cap, and the owner raises it under Advanced (`agents::set_cap`, `agent cap`). A grant from the owner's wallet against its own deposit is the wallet's to send (`wallet_grant`), since Settlement takes `authorizeAgent` only from the payer |
| R1.21 | Agent keys are plain signing keys, one recovery | contract | **built** | `derive.rs` `RootKey::agent` (secp256k1); `LeanSettlement.sol` `_verify` (`ECDSA.tryRecover`) |
| R1.22 | No line paid past cap, expiry or revocation; a server rejects such a voucher first | contract; client | **built** | Contract built: `_verify`, `_claim` (`test_claim_overCap_rejected`, `test_claim_expiredAtVoucherEpoch_rejected`, `test_revoke_postRevocationVoucherRejected`). The server (`network.rs` `verify_body_voucher`) checks authorised, revoked and expired (`chain/discovery.rs` `check_agent`), and releases no body that would take the bodies it released to the key that epoch past the cap less what claims paid of it (`agent_room`, `spend`; `a_server_releases_no_body_past_the_keys_cap`). A server sees only its own releases, so a key that spent its cap at other servers is caught at the claim |
| R1.23 | Agent and vault keys derived from a root the passkey unlocks; vault key never the wallet key | client | **differs** | Agent and vault keys are derived from the root (`derive.rs` `agent`, `vault_key`), but the root is the wallet key itself, kept in the OS keystore or `root.key`, with no passkey |
| R1.24 | A signed-in call needs an authorisation naming agent, site, action, cap, expiry; secrets never leave | client | **partly** | Secrets stay on the node (`vault.rs` `fill_inputs`, `run.rs` scrubs answers); a key has a money cap and expiry. Gap: no per-site or per-action authorisation, and it holds on one node only |
| R1.25 | Any state-changing request is a write, whatever its label | client | **built** | `ledger.rs` `writes` treats every method but GET and HEAD as a write, except POSTs to query and search endpoints and GraphQL queries; a paid write runs only for a goal that asks for a change (`api/goal.rs` `writes_goal`, `api/call.rs` `call_entry`). A GET that changes state is held as a write once the agent driving it says so (`unbrowse_judge` `writes`, `store::Judged::writes`, kept through relabelling, a relearn and the listed recipe; test `a_route_an_agent_judged_wrong_for_a_page_is_passed_over_there`): the node can't tell from the request, the agent sees what the call did |
| R1.26 | Deposits in USDC, the ERC-20; no native value | contract | **built** | `deposit` pulls the ERC-20, and `depositWithAuthorization` pulls it under USDC's EIP-3009 `receiveWithAuthorization` (Arc's USDC, FiatTokenV2) with no approval, crediting the account the authorisation's nonce names (`test/lean/DepositWithAuthorization.t.sol`); `LeanSettlement.sol` has no payable function and no `receive` |
| R1.27 | A withdrawal is paid 2 epochs after it is asked, after the lines claimed meanwhile; constant | contract | **built** | `requestWithdraw`, `withdraw`, constant `WITHDRAW_DELAY`; `test_deposit_withdraw_waitsTwoEpochs`, `test_claimsDuringDelay_reducePendingWithdrawal`, `test_withdrawal_neverRacesClaims` |
| R1.28 | Epochs counted in blocks, never timestamps | contract | **differs** | `epoch()` reads `block.timestamp` (R0.7) |
| R1.29 | A node funds its deposit by card or USDC; paying never touches the pool; it buys UNB only for a bond | client | **partly** | Deposits from the key's USDC on Arc in one call with no approval, under USDC's EIP-3009 authorisation (`chain/wallet.rs` `deposit`, `LeanSettlement.depositWithAuthorization`), which also lets any wallet fund another account's deposit. By card: the website's `/fund` page (Circle's Arc Onramp Kit) lands USDC at the node's address, which the node deposits, keeping its gas (`link.rs` `fund_page`, `add_funds`; `main.rs` `top_up`). The node buys no UNB itself (`post_bond` takes the owner's). USDC from another chain arrives through Arc's own CCTP v2 or Gateway (`arc.rs` names both), with no bridge of the node's. Gap: the node doesn't drive a CCTP burn itself |
| R1.30 | The app shows exact dollar amounts, and the bond in UNB with a dollar estimate | client | **partly** | `chain/wallet.rs` `wallet` gives USDC amounts and the bond in UNB. Gap: no dollar estimate of the bond |
| R1.31 | The node asks its owner for no confirmation; the agent decides what to ask its user; fees within the key's caps, each at most `agent.max_fetch` | client | **built** | No payment asks the owner: a card filled at a checkout or sent by a route call goes in with no prompt, and the activity log names the card and the page (`api/browse.rs` `do_browse`, `api/call.rs` `run_route`; `browse.rs` `fill_card`). Protocol fees are bounded by `max_fetch_usdc` and the key's cap (`agents.rs`). Signed-in data to another site is refused (`share.rs` `bound`) |
| R1.32 | Removed (spec §72.2): the node asks for no confirmation | | **n/a** | Removed. `hands.rs` `ASK_WAIT` still bounds `ask_owner`, the agent's own request for hands on a page |
| R1.33 | Proof of personhood gates shared bad reports | client | **not built** | No proof of personhood |
| R1.34 | Which proofs count is OPEN | — | **n/a** | OPEN (owner) |
| R1.35 | Three steps: local with no account; signed in to use the network; verifying switched on | client | **built** | Local: the node learns and calls routes with no wallet, chain write or peer network (`health::LOCAL`, `to_join`), its first agent key made for it (`agents::ensure_first`). Signed in (`link::linked`): it joins and registers its identity, grants its agents' keys, lists by default after showing which, and says once that the bond fills from payouts (`autolist::BOND_NOTE`; the window's Welcome and Wallet). Withdrawals go to the owner's wallet in the same write (`chain::withdraw_to`, `withdraw_vested_to`). Verifying: "Earn from routes I use", one switch (Settings, `auto_stake_unb`). There is no sponsor (spec §76): a node that only earns needs a few cents once for its identity (`link::IDENTITY_USDC`), and the sign-in page offers the owner that transfer (`fund=`) |

---

## §2 Routes, entries and listing

| Rule | Says | Binds | Status | Evidence |
|---|---|---|---|---|
| R2.1 | An entry is `(d, m, u, θ, a, v, h, j)`; a body is a recipe, never a response | — | **built** | `recipe.rs` `Recipe` (site, method, endpoint, params, session, response, steps) with `listing.rs` `SignedListing` (version, content id, agent id); `of_route` drops response bodies |
| R2.2 | The session type names the session; no secret is carried | — | **built** | `Recipe.session` is none, cookie or bearer; `recipe.rs` `check`; `a_recording_that_still_carries_a_credential_is_refused` |
| R2.3 | `id = H(d ∥ m ∥ u ∥ σ)`; nobody owns a route; entries compete | — | **differs** | A route id is the first 8 bytes of keccak256 of the method and the concrete URL (`learn.rs` `route_of`); a route's pool key is keccak256 of `unbrowse/entry/` and that id (`chain/listing.rs` `entry_id`, `Listings.routeKeyOf`). No shape in it, and query values in it. On chain an entry is its body's, keccak256 of `unbrowse/content/` and the content id (`Listings.entryIdOf`), so nobody owns a route and entries of one compete |
| R2.4 | An entry is named by its body's content id; a copy is credited to the earliest listing | — | **built** | `recipe.rs` `content_id` is `sha256:` and the hex of the canonical bytes (`the_content_id_is_stable_across_key_order_and_formatting`); the entry is the content id's (`Listings.entryIdOf`, `chain::content_entry_id`), credited to the earliest listing shown (R2.18) |
| R2.5 | Which bytes the content id covers is OPEN | — | **n/a** | OPEN (owner). The code chose canonical JSON with sorted keys (`recipe.rs` `canonical_json`) and SHA-256 |
| R2.6 | A version never changes; a new version records what it supersedes | — | **built** | `listing.rs` `Book::next_version`; `a_changed_body_is_a_new_version_superseding_the_last` |
| R2.7 | A body is data; the request and session go only to hosts bound to the site | client | **partly** | A recipe is JSON data in one format (`recipe.rs` `check`); a fetched body's session values and secrets go only to hosts on its site (`share.rs` `bound`, `a_fetched_body_never_sends_the_session_off_its_site`). Gap: steps that carry no session go anywhere (R2.28), and the site is the listing's, checked against the target step only (`into_route`) |
| R2.8 | Learn only from the owner's browsing and agents' work; pause; exclude a site; local until sign-in, listed by default after | client | **built** | Learning runs in the owner's node (`learn.rs`); `Settings.paused`, `store.rs` `excluded_host`, `run.rs` `call_with`. A route learned before the owner signs in is marked local and never listed, by the plan or by hand (`Route::local`, `store::keep_learned`, `autolist::plan`, `list_route`); from sign-in on routes list by default, after the owner has been shown which (`share_status`, `Waiting::Preview`), and any can be kept private (`share_route`). Routes from the owner's own browsing (`yours`) are listed the same way, as their recipe with placeholders (`recipe::of_route`, spec §72.1) |
| R2.9 | A route is a graph; page-computed values are sandboxed derivations | client | **partly** | Each value is traced to its source (`graph.rs` `Class`: Input, Constant, Derived, Minted, Computed). Gap: a page-computed value is `Computed` and its step runs in a browser tab (`needs_browser`); no derivation is recorded or sandboxed |
| R2.10 | Before publishing, strip credentials, type values, parameterise account values, drop bodies | client | **built** | `recipe.rs` `of_route`; `every_kind_of_personal_value_is_removed_from_the_body`, `a_removed_value_left_elsewhere_refuses_the_route` |
| R2.11 | A deterministic open compiler; a recording with a credential is rejected; a published one is fraud | client | **built** | `of_route` and `canonical` are deterministic and refuse credentials, the pinned detector included (`recipe.rs` `of_route`, `unbrowse_detector`). A published body holding one is provable fraud: `FraudCourt.revealLeak` takes a proof of the detector's run over it (R6.15 (b), `test/lean/Leak.t.sol`) |
| R2.12 | Re-check cookieless before publishing; public hosts only; robots rules; per-site rate limit | client | **partly** | A public name that resolves inside the network is refused (`egress.rs` `check`). Gap: no cookieless re-check (one passing run is enough, `autolist.rs` `plan`); `robots.rs` `allowed` exists and nothing calls it; no per-site rate limit |
| R2.13 | Signed-in and state-changing routes are listed like any other, from sign-in on | client | **built** | `of_route` keeps the session kind for the caller's own session; writes are listed and run for goals that ask for a change (`api/call.rs` `call_entry`). Listing starts at the owner's sign-in (R2.8). Routes from the owner's own browsing are listed too, as their recipe; the owner's session never leaves the node |
| R2.27 | A host is bound by (a) same site, (b) the site's declaration, (c) the client's own browser | client | **partly** | (a) is built: `identity.rs` `same_site` by registrable domain under the public suffix list, private section included, the `psl` crate pinned in `Cargo.lock`. (b) is built for the site policy: a host `Domains.policyOf` lists, exactly and under its path prefix, is the site's own in `share.rs` `bound` (`sitepolicy.rs` `declares`; an HTTP-proven owner lists hosts only once seasoned; tests `a_host_the_sites_policy_declares_may_take_the_session`, `the_node_honours_a_sites_policy_from_the_chain`). Gap: (b) reads no Related Website Sets or CSP; (c) isn't recorded: a route the node learned itself passes `share.rs` `bound` whole |
| R2.28 | Refuse sign-in to unbound hosts; public unbound only when named and tagged; HTTPS only; no private address | client | **partly** | Session values to an off-site or call-time host are refused (`share.rs` `bound`); redirects are followed hop by hop, dropping the session and body across origins (`http.rs` `next_hop`). Every request of a route this node didn't learn itself goes over HTTPS to public addresses only, checked at connect time and on every hop (`egress.rs` `Egress::Foreign`, `share::egress`; `someone_elses_route_goes_over_https_only`), and a refused call makes no line. Gap: a public call to an unbound host isn't tagged "host not verified"; a route the node learned itself may still use plain HTTP or a place addressed plainly (`Egress::Own`) |
| R2.29 | A client without a browser binds by (a) and (b), or a same-owner node's certificate | client | **partly** | A node may run with no browser installed (`update.rs`: an install with no browser gets none; `import.rs` takes its session from a cookie file), and every node binds a fetched body's hosts by (a) and (b) alone (`share.rs` `bound`, R2.27). Gap: no node certificates (R1.18), so no same-owner binding of kind (c) |
| R2.14 | A listing is signed: route, content id, agent id, version, supersedes, terms | — | **built** | `listing.rs` `SignedListing`, `typed::Listing` (EIP-712 under Settlement's domain), `terms_hash`; `a_listing_with_any_field_changed_fails_its_signature` |
| R2.14a | Share by default from sign-in: `used` mode lists after 3 days or 5 passes, 5 a day; `all` mode after a first pass, 20 a day; opt out per route, site or all | client | **built** | `autolist.rs` (`earned`, `DAYS_EARNED` 3, `RUNS_EARNED` 5, `this_pass`), `store.rs` `ShareMode::per_day` (5 used, 20 all); a route's own `share`, an excluded host and `share_routes` off keep routes off, and turning sharing off delists nothing (`delist_route`, `delist_all`). Listing starts at sign-in after the owner was shown which routes (R2.8), and the node tells the owner once, on first run, that it shares |
| R2.15 | Listing is free, writes nothing to the chain; clients check the signature and the root | client | **built** | `main.rs` `list_route` signs and keeps the listing and writes nothing for it: no `listEntry` (Settlement has none) and no `setFee`. The chain learns of a listing at its first claim (`Listings.showAndClaim`, R2.18) and sees only roots, one over every listing still pending (`listing.rs` `post_pending`), or the reserve poster's (R2.20). Checks: `listing.rs` `verify` (signature to the identity's owner or a key it granted, posted root, and once credited, live and the contributor's) |
| R2.16 | Listings accumulate; live until withdrawn, delisted by the site, or ended by fraud | client; contract | **built** | Only live listings count (`listing.rs` `verify`). A withdrawal is `delistEntry` for a credited entry, or a signed withdrawal for one no claim has shown (`listing::sign_withdrawal`, `share::announce_delist`); relisting restores it (`relistEntry`, `main.rs` `list_route`). A site's policy delists its routes (`sitepolicy.rs`, R4.17). A fraud proof ends the contributor's entries for claims (`LeanSettlement.forfeit` ends its tenure; `RouteStakes.forfeitLeak` takes a leaking entry down) |
| R2.17 | Anyone posts a Merkle root with `postRoot`, no bond; the poster publishes the leaf list | contract | **partly** | `postRoot`, `rootBlock`; `test_postRoot_anyoneWithNoBond_recordsTheBlock`, `test_postRoot_postedAgainKeepsItsFirstBlock`. Gap: the leaf list stays in the node's book (`listing.rs` `Posted`); each listing travels with its own proof instead |
| R2.18 | The earliest root credits a content id; `correctCredit` corrects it | contract | **built** | `Listings._offer` credits a content id to the listing in the root posted at the lowest block, ties by leaf index, learned at its first claim (`showAndClaim`); `correctCredit` moves later claims to an earlier listing (`test_correctCredit_movesLaterClaimsToTheEarliestRoot`, `test_inOneRoot_theLowerLeafIsEarlier`, `testFuzz_theCreditEndsOnTheEarliestShown`, `invariant_theEarliestListingShownIsCredited`). The node sends no `correctCredit` of its own. Audit 2026-11-02 (D-3): a credit is final `CREDIT_FINAL_EPOCHS` (7) epochs after a listing first credits the content; after that no earlier root takes it. Spec change, still to be written |
| R2.19 | A node posts a root before it spreads a listing; its fee is repaid from its first claim | client | **partly** | `listing.rs` `publish` keeps the listing unspread until a root holds it: the node's own `postRoot` (`post_pending`), or the reserve's poster's root (R2.20, `reserve.rs`), which costs the node nothing. Gap: a node's own root isn't repaid from a claim |
| R2.20 | The rewards reserve posts a root every hour | — | **partly** | A root poster is built: a node run with `UNBROWSE_RESERVE_POSTER=1` posts one root an hour over the leaves sent to it, only from senders with an ERC-8004 identity, at most 64 each (`reserve.rs` `accept`, `post_due`, `interval`); a node that knows a poster sends its leaves instead of posting (`listing.rs` `post_pending`). Gap: no rewards reserve runs one: the poster pays its own gas (R9.14), and a node uses one only when named (`UNBROWSE_RESERVE_URL`) or advertised on a devnet |
| R2.21 | An identical copy is the same entry; its first publisher sets the price | client | **built** | One body has one content id and one entry (`chain::content_entry_id`, `Listings.entryIdOf`), credited to its earliest listing (R2.18); a later listing of it fails `listing.rs` `verify` as a copy. A use pays at least the credited contributor's fee (`listing::price`) |
| R2.22 | Descriptions are claims for finding candidates, never evidence | client | **built** | Descriptions only match goals (`api/goal.rs` `goal_words`, `rank.rs`); a use passes on the call alone (`run.rs`) |
| R2.23 | The description limit is OPEN | — | **n/a** | OPEN (owner). Nothing sets a limit: a signed listing is at most 7 KiB (`peers::MAX_SIGNED_BYTES`), and agents are shown 300 characters (`api/search.rs` `listed_text`) |
| R2.24 | Contributors supply no embeddings; a pinned model embeds; recall uses field names | client | **partly** | No contributor-supplied embeddings; BM25 indexes field names beside the words (`rank.rs`, `a_route_is_found_by_the_fields_its_answer_holds`). Gap: no embeddings at all |
| R2.25 | A description reaches a model only as quoted data | client | **built** | `api/search.rs` `network_route_json` puts it under `listed_as`, cut and stripped, marked as the lister's words (`a_listers_words_reach_an_agent_marked_as_theirs`) |
| R2.26 | An index node may start from a checked registry snapshot | client | **not built** | No snapshots, no index nodes |

---

## §3 Calling and paying

| Rule | Says | Binds | Status | Evidence |
|---|---|---|---|---|
| R3.1 | Try own routes, then the site's listings, then the browser; list what the browser learns | client | **built** | `api/goal.rs` `do_goal`: `routes_for`, then `network_goal` (`peers.rs` `find_signed` and listings read before), then `learn_page`. A learned route is listed later by automatic sharing (`autolist.rs`) |
| R3.2 | Selection: scope, recall (BM25 and embeddings, RRF), rank (energy), tie-break; versioned | client | **partly** | Scope by the URL's site and BM25 recall in search (`rank.rs` `ranked`). Gap: `do` takes listings whose words equal the goal's (`goal_words`) and tries the cheapest first; no embeddings, fusion, energy score, judge, threshold or version |
| R3.3 | Pick `argmin E` among candidates within budget; never pay over the maximum | client | **partly** | The budget is built: `max_fetch_usdc`, checked in the list and again before paying (`api/goal.rs` `over_max`, `an_entry_over_the_owners_maximum_is_never_paid`). Gap: the cheapest is picked, not the lowest energy |
| R3.4 | 5% of picks explore unverified entries, for payers within the free-failure cap | client | **partly** | `rank::reputation::order`, `EXPLORATION_SHARE`, used by `api/goal.rs` `network_goal`; in proportion to the contributor's pooled pass rate; never for a goal that writes, and only while the payer's next failed line is free (`FailureCap.failFree`, `goal::explores`; tests `unverified_entries_still_get_explored`, `only_a_payer_within_its_free_failures_explores`). Gap: a sign-in is found only once the body is fetched |
| R3.5 | No rule reads stake when ranking or picking | client | **built** | `network_goal`, `rank.rs` and `search_network` read no bond; `bondOf` is read only for the wallet view (`chain/wallet.rs` `wallet`) |
| R3.6 | An entry at capacity is skipped for paid picks | client | **not built** | No capacity (R6.12) |
| R3.7 | An index node is untrusted: candidates come with signed listings and root proofs; re-rank | client | **partly** | Every network candidate `do` tries is a signed listing checked against its root and the chain (`listing.rs` `verify`), and a lookup is "checked" when two identities answered (`peers.rs` `find_signed`). Gap: search for no site reads chain entries, not signed listings (`search_network`) |
| R3.8 | The default pick follows the weighted pass rate with an incumbent prior | client | **built** | `rank::reputation::standings` keeps a default per route (R5.16, R5.17); `network_goal` tries it first; test `the_default_follows_passed_independent_use` |
| R3.36 | Show every live entry, default first; tag unverified; show off-ranking ones as unavailable | client | **built** | Search gives each network route a `reputation` object (`default`, `unverified`, `unavailable`), and the default fills its route's first place (`api/search.rs` `merged`, test `a_routes_entries_reach_an_agent_default_first_and_tagged`); the owner command `entries` lists every route's live entries, default first, in both windows' Leaderboard; a delisted entry isn't callable (`call_entry`), and a site whose policy delists its routes (R4.17) leaves the live set: not picked, refused by `call_entry`, marked `site_policy` in search, left out of `entries` (`sitepolicy.rs`) |
| R3.37 | An unverified entry is called only when named or on retry | client | **not built** | No unverified class |
| R3.9 | Read the content id from the signed listing; check the body's hash; a missing body is a failed use | client | **built** | `share.rs` `fetch` takes the id from the listing and checks bytes (`recipe.rs` `verify_body`); no body writes a failed line and the next entry is tried (`api/call.rs` `call_entry`, `api/goal.rs` `network_goal`) |
| R3.10 | Pay a body with a voucher; else relearn in the browser | client | **differs** | The caller presents a `BodyFetch` (`network.rs` `sign_body_voucher`), a signed ask that moves no money: the fee moves only when the payer later writes a line naming the server, paid if it passed or is past the payer's free-failure cap (R4.22). Falling back to the browser is built (`do_goal`) |
| R3.11 | A server releases only at the schedule's price, after checking deposit, key and the free-failure cap | client | **partly** | `network.rs` `verify_body_voucher`: the voucher names this entry and body at no less than the fee, the key is authorised and live, spendable covers it, the epoch is open, single use, and the key's cap has room (R1.22, `agent_room`); a payer whose backstop claim is overdue, or whose signed counts contradict this server's lines, is refused (`backstop_overdue`, `refused`). The server reads whether the payer's next failure is free (`share.rs` `release`, `chain::fail_free`) and serves either way (R4.24). Gap: one price for every payer |
| R3.12 | Cache fetched details; pay a detail fee only on a miss | client | **built** | A body kept after a passed use runs again with no payment (`share.rs` `keep`, `cached`; `a_call_never_waits_for_the_owner_and_a_cached_body_pays_nothing`). A route the node learned itself is free to its own agents, listed or not: no voucher, no line, nothing held under the cap (`api/call.rs` `run_route`). Only a body fetched from another node is paid, once, on the fetch |
| R3.13 | `Voucher { payer, agent, epoch, cumulative, lines, passedLines, receiptRoot, sig }` | contract | **built** | `Voucher { payer, agent, epoch, cumulative, lines, passedLines, receiptsRoot }` (`LeanSettlement.sol`), signed by the agent key under EIP-712 (`voucherDigest`), the signature beside it in a claim; the counts feed the free-failure cap (`FailureCap.count`, R4.21). Nothing goes on chain per call |
| R3.14 | `Line { entry, kind, amount, passed, author, domainHash, server, unanswered }` | contract | **differs** | `Line { index, entryId, amount, passed, holders[] }`: no kind, author, domain or unanswered field; several servers may be named |
| R3.15 | A line is added at the fetch; the next voucher marks it passed; a passed line stays claimable | contract | **partly** | One line per use is written after the call with its mark (`chain/claims.rs` `Reserved::network_line`), fixed once a voucher covers it (`running_voucher`), and stays claimable in its window (`test_claim_runningVoucher_lineStaysSpent`). Gap: there is no separate mark after the fetch |
| R3.16 | Commit-reveal of the passed flag is OPEN | — | **n/a** | OPEN (owner) |
| R3.17 | A line passes only on status, bound final host, strict schema, a non-null field, a shape hash | client | **partly** | The pass mark is the replay's: status 200 to 399 or as recorded, and a top-level shape likeness (`replay.rs`, `answers_like`). The full check is written and tested in `verify.rs` `verify` (M1 to M4) and not on the pass path |
| R3.18 | A decision model may only turn a pass into a fail | client | **not built** | The judge is used only while learning (`learn.rs` `clef`) |
| R3.19 | On failure try the next entry, then the browser; a no-body try is a failed line | client | **partly** | `network_goal` tries the next candidate, then `do_goal` walks the page; a try with no body writes a failed line (`api/call.rs` `call_entry`, `network_line(entry, None, false)`), free within the payer's free-failure cap and paid in full past it (R4.22). Gap: a failed write stops the fallback (it may have landed) |
| R3.20 | An execute line passes only for a call that passed | client | **not built** | No execute lines |
| R3.21 | The mechanical check decides payment; no ratings (spec §78); a write's read-back runs after a delay | client | **partly** | Payment follows the call's own check (R3.17), and there are no ratings. Gap: no read-back (R5.6) |
| R3.22 | `claim` and `claimBatch` check signature, cap, expiry, proof; a first claim carries the signed listing and root proof; the payer claims as a backstop | contract; client | **built** | `claim`, `claimBatch`, `_verify`, `_claim`; a line on an entry no claim has credited goes through `Listings.showAndClaim` with its signed listing, root and proof (`chain/claims.rs`). The payer's node claims what its payees left once half the window's last epoch has passed (`chain/served.rs` `backstop_due`), and a server refuses a payer whose backstop is overdue (`backstop_overdue`, in `network.rs` `verify_body_voucher`) |
| R3.23 | Each line paid once from the deposit; never more than signed; payees within the deposit | contract | **built** | `spentLine`, `_claimed` against `cumulative` and the cap, `InsufficientDeposit`; `test_claim_double_rejected`, `test_claim_overCumulative_rejected`, `test_claim_insufficientDeposit_rejected`, `invariant_settlementUsdcEqualsItsLiabilities` |
| R3.24 | A claim is final when made | contract | **built** | No path reverses a claim. The node counts a claim once its block is final (`rpc::finalized`); one a reorg drops is claimed again (`a_claim_a_reorg_dropped_is_claimed_again_and_a_final_one_never_again`) |
| R3.25 | Each claim updates the payer's record and the entry's served and unanswered counts | contract | **partly** | Each claim adds its voucher's line and failed-line counts to the payer's tally for the voucher's epoch, summed over its agent keys (`FailureCap.count`, `countsOf`). Gap: no sites or first epoch in the record, and no served or unanswered counts per entry |
| R3.26 | Removed (spec §79): no relayer for claim batches | — | **n/a** | Retired by spec §79. A payee sends its own batch, or the payer claims as the backstop (R3.22), the sender paying its gas |
| R3.27 | A share vests 14 epochs; a short bond has part withheld | contract | **built** | `_withhold` (at most half), `_vest` and `VEST_EPOCHS`; `test_zeroStart_withholdsHalfIntoBond`, `test_claim_earningsVestThenWithdraw` |
| R3.28 | Payees should claim within 2 epochs | client | **differs** | The contract makes it a hard window: a voucher for epoch `e` is claimable only in `e` and `e + 1` (`CLAIM_WINDOW`, `_verify`, `test_claim_window`); a line not claimed by then is never paid. The node claims inside it (`chain/claims.rs` `claim_due`, `chain/served.rs` `claim_owed`), and hands each stream to watchtowers that claim what it left in the window's last quarter when its node is away (`watchtower.rs`, `/unbrowse/tower/1`, the site's `/tower/v1`; any node may submit a payer-signed voucher) |
| R3.29 | Fees, deposits, caps, vouchers and claims in USDC; no conversion or feed on the payment path | contract | **built** | `LeanSettlement.sol` `usdc` throughout `deposit`, `authorizeAgent`, `_claim` |
| R3.30 | Each contributor prices its entry, each author its skill, each site its execute; no floor | — | **partly** | A listing carries its price in its signed terms (`listing.rs` `Price::listed`), and a use pays at least the greater of it and the contributor's `setFee` (`listing::price`); the contract sets no floor. Gap: the node lists every entry at the wallet's one fee, lists no skills, and no execute price is charged (R4.11) |
| R3.31 | A price schedule may depend on the payer's record | client | **not built** | `listing.rs` `Price` is `detail_fee` in USDC, one price |
| R3.32 | A verified site may set a detail-fee floor with `setSitePolicy` | contract; client | **built** | `Domains.setSitePolicy` stores the floor, set by the domain's DNSSEC-proven or HTTP-bound wallet (`test_http_executePriceAndHostsWaitForSeasoningOrDnssec`); the node reads it (`sitepolicy.rs`, at most once an epoch per site) and refuses an entry under it, saying the floor (`api/goal.rs` `network_goal`, `api/call.rs` `call_entry`; tests `a_policy_refuses_entries_under_its_floor_and_every_entry_once_delisted`, `the_node_honours_a_sites_policy_from_the_chain`) |
| R3.33 | The client suggests no price; a node whose owner set none lists at a default | client | **built** | A node whose owner set no price lists at `main.rs` `STARTING_FEE`, 0.01 USDC: spec §77.1's interim default, which stands until the owner decides (`fees.suggested_detail` is OPEN). Auto pricing moves it from there (`set_pricing`) |
| R3.34 | Search is free; running is free unless the site set an execute price | client | **built** | Search pays nothing (`api/search.rs` `do_search`), and running a route pays nothing: a node's own routes are free to its own agents, and a fetched body is paid once, on the fetch (`api/call.rs` `run_route`). No site's execute price is charged yet (R4.11) |
| R3.35 | Removed (trial credit removed by the owner, 2026-10-31) | | **n/a** | Removed. No line is paid from credit: `Line` has no credit flag and Settlement holds none |

---

## §4 Fees and the split

| Rule | Says | Binds | Status | Evidence |
|---|---|---|---|---|
| R4.1 | Split `⌊0.55p⌋`, `⌊0.30p⌋`, `⌊0.05p⌋`, `⌊0.05p⌋`, burn the rest | contract | **built** | `LeanSettlement.sol` `_claim` (`CONTRIB_PCT`, `SITE_PCT`, `PLATFORM_PCT`, `HOLDERS_PCT`); `test_claim_fullSplit_withHolders` |
| R4.2 | The parts sum to the price; the burn is at least 5% and one unit | contract | **built** | The burn is the remainder (`_claim`); `test_claim_roundingDustToBurn`, `invariant_settlementUsdcEqualsItsLiabilities` |
| R4.3 | The serving share goes to the line's server; on a failed line to nobody | contract | **built** | `_payHolders` splits it equally among the distinct servers named, skipping the payer, its agent and its keys; a failed line within its payer's free-failure cap isn't claimable, and one past it pays as a passed line (R4.22). `test_servingSharePaysTheNodeThatServed`, `test_servingShare_aPayerNamingItselfRecoversNothing` |
| R4.4 | The split is constant; the website's share is permanent | contract | **built** | Private constants, no setter |
| R4.5 | Each share paid in USDC to `getAgentWallet(agentId)` | contract | **differs** | Shares go to addresses: the contributor's and servers' vest first (`_earn`, `_vest`), the platform's is sent at once |
| R4.6 | The burn share fills a buffer; `burnBatch` once an epoch swaps at most 0.5% of the pool and burns | contract | **differs** | `LeanSettlement.sol` `_settle` adds each call's burn share to `burnBuffer`; `burnBatch` swaps at most `BURN_BATCH_BPS` (0.5%) of the pool's `reserveUsdc()` once an epoch (`nextBurnEpoch`) and repays its caller from the buffer for `BATCH_GAS` (250,000) at `block.basefee`, plus `BATCH_MARGIN_BPS` (10%). A batch that can't swap reverts, so nothing moves. The node runs it from its claim loop (`chain::burn_batch`). The UNB is burned (`IBurnable.burn`, else sent to `0x…dEaD`). Differs: the caller is repaid for a fixed gas, not what it used. `test_burnBatchSwapsAtMostItsShareOfThePool`, `test_aBurnBatchThatCannotSwapLeavesTheBufferWhole`, `invariant_theBurnBatchesOnceAnEpochWithinItsCap` |
| R4.7 | The burn is a buyback, disclosed as one | — | **n/a** | Disclosure: [MONEY.md](../MONEY.md#3-where-money-flows) calls it bought-and-burned |
| R4.8 | The burn is batched per epoch so a small claim pays no swap of its own | — | **built** | `burnBatch`, sized against the pool's own reserve. No price feed; the minimum out is the pool's own quote (`poolBuy`) and the 1% impact guard (`MAX_IMPACT_BPS`) still applies |
| R4.9 | Skill and execute lines split 90 / 5 / burn | contract | **partly** | A skill line, on an entry whose listing names no site, pays 90% to its author, 5% to the platform and the rest to the burn (`LeanSettlement.sol` `_claim`, `SKILL_AUTHOR_PCT`; `test_skill_aSkillLineSplitsNinetyFiveFive`, `testFuzz_skill_theSplitConserves`). Gap: no execute lines |
| R4.10 | A skill call is its own line | contract | **partly** | A skill is its own entry, listed with no site, and its lines pay no site, server or route pool (`Listings.sol`, `_claim`; `test_skill_aSkillLineIsNoCheck`). Gap: the node lists and fetches no skills (`listing.rs` `publish` refuses a recipe with no site), so no agent pays for one |
| R4.11 | Only a verified site sets an execute price, paid directly | contract; site | **partly** | `Domains.setSitePolicy` stores it, for a DNSSEC-proven wallet or an HTTP-bound one once seasoned (`test_http_aDnssecOwnerSetsAnExecutePriceAndHostsAtOnce`). Gap: no execute line pays it |
| R4.12 | A website needs no bond | contract | **built** | No bond is read for escrow (`_claim`, `Domains.claimEscrow`, `Domains.releaseEscrow`) |
| R4.13 | Each claimed detail line adds the site's share to its domain's escrow | contract | **built** | `escrow[e.domainHash] += site`, the domain in canonical form (`canonicalDomain`); `test_escrow_everySpellingOfAHostKeysOneEscrow` |
| R4.14 | `claimEscrow` by DNSSEC proof; after a wait, escrow and later shares go to the wallet | contract | **built** | `Domains.claimEscrow` checks the proof with `FixedDNSSEC` on the IANA anchors; `escrowWait` (14) epochs later `releaseEscrow` pays the escrow and `payee` sends later shares straight to the wallet; a newer proof alone names another wallet; a proof replaces an HTTP binding (`test_escrow_*`, `test_http_aDnssecProofOverridesAnHttpBindingDuringItsWindow`, `...AfterItsWindow`) Audit 2026-11-02 (D-1): an HTTP binding counts as signed at its bind time, so only a proof signed after it may name another wallet. |
| R4.15 | A domain without DNSSEC proves control by HTTP witnesses: request, draw, commit and reveal, 3 of 5 bind, answer deposits held apart from the bond, a re-check until seasoning, limited powers, the backlog for DNSSEC | contract; client | **built** | `Domains.requestDomain`, `draw`, `commit`, `reveal`, `settle`, `recheck`, `release`; the node's duty and `domain prove-http` (`witness.rs`). `test_http_*`, `testFuzz_http_theDrawNeverPicksTheClaimerTheWalletOrTheirKeys`, `DomainsInvariants`, and the Anvil test `witnesses_bind_a_site_served_on_loopback_and_its_share_is_paid` |
| R4.16 | What happens to unclaimed escrow is OPEN | — | **n/a** | OPEN (owner). Nothing expires it today |
| R4.17 | `setSitePolicy`: floor, execute price, delisting, a host list of up to 64 | contract; client | **built** | `Domains.setSitePolicy` stores all four for the domain's wallet and checks each host (exact, lowercase, a path prefix, no wildcard, at most 64: `test_http_aPolicyListsOnlyExactLowercaseHosts`); an HTTP-bound wallet sets a price or hosts only once seasoned. The node honours the floor, the delisting and the hosts (`sitepolicy.rs`, R3.32, R3.36, R2.27); the execute price is R4.11's. A policy is cleared when its domain's wallet changes or its binding is overturned (`Domains.sol` `delete _policies`, `test_http_anOverturnedOwnersPolicyGoesWithIt`) |
| R4.32 | A site delists by robots rules naming `Unbrowse`, re-read each epoch | client | **not built** | `robots.rs` `allowed` evaluates rules, and no call path reads a site's robots.txt |
| R4.18 | A site owner listing its own routes earns both shares | contract | **built** | The contributor's share and the escrow are paid independently (`_claim`) |
| R4.19 | Reputation counts a use only on a domain someone else claimed | client | **not built** | No reputation |
| R4.20 | The free-failure cap: a failed line is free while `f ≤ ρ·max(n, N)` over 30 epochs, `ρ` 25%, `N` 20 | contract | **built** | `FailureCap.sol` `count`, `_excess`: `FAIL_RATE_BPS` 2,500, `FAIL_MIN_LINES` 20, `FAIL_WINDOW` 30, summed over the payer's agent keys; `test_freeFailure_constantsAreTheSpecs`, `test_freeFailure_aFreshPayerFailsFreeFiveTimesThenPays`, `test_freeFailure_countsLeaveTheWindowAfterThirtyEpochs` |
| R4.21 | The contract keeps each payer's lines and failed lines from its vouchers; `failFree`; servers refuse counts that contradict their lines | contract; client | **built** | `FailureCap.count` adds each voucher's `lines` and `passedLines` once per stream, and `countsOf` and `failFree(payer, epoch)` read them (`test_freeFailure_countsSumOverThePayersAgentKeys`). A server reads `failFree` before releasing a body (`share.rs` `release`) and refuses a payer whose signed counts contradict the lines it holds (`network.rs` `contradicts`, `refuse`; `signed_counts_that_contradict_the_servers_lines_are_caught`). Keyed by address, not `agentId` (R1.16) |
| R4.22 | A failed line past the cap pays as a passed line; within it nobody is paid | contract | **built** | Within the cap `FailureCap.count` reverts `LineFailed`, so nothing moves (`test_freeFailure_withinTheCapIsUnclaimable`); past it `_claim` splits the line as a passed one (`test_freeFailure_pastTheCapPaysAsAPassedLine`). The node writes a failed line at its full amount (`chain/claims.rs` `write_line`) and claims only the failures the cap lets it charge (`chargeable_failures`) |
| R4.23 | Failed skill and execute lines follow the cap | contract | **partly** | A skill's failed lines follow the cap like any (`test_skill_failuresFollowTheCap`). Gap: no execute lines |
| R4.24 | A payer over the cap is still served at the listed price and pays every failed line in full; the cap is never a ban | contract | **built** | A server serves a payer past its cap as any other (`share.rs` `release`), and its failed lines are charged until passed lines bring it back within the cap (`test_freeFailure_morePassedLinesBringAPayerBackWithinTheCap`). A payer pays by voucher only |
| R4.25 | Passed lines never take free failures away; what a payer avoids is bounded by `ρ·max(n, N)·p` | contract | **built** | The free count `ρ·max(n, N)` only grows with lines, and every failure past it can be charged (`FailureCap._excess`; `invariant_freeFailuresAreNeverCharged`, `test_freeFailure_morePassedLinesBringAPayerBackWithinTheCap`) |
| R4.26 | Each payer's false-fail rate by Dawid–Skene | client | **not built** | No estimate |
| R4.27 | Servers that apply the gate refuse the right above `τ` = 10% or after a canary misreport | client | **not built** | No gate |
| R4.28 | Removed (spec §79): no pay on fetch for a gated payer | — | **n/a** | Retired by spec §79. A server that applies the gate declines or serves at the listed price (R4.27) |
| R4.29 | The contract keeps only the cap `ρ` as a backstop | contract | **built** | `FailureCap` holds the cap and nothing of a false-fail gate: past `ρ·max(n, N)` a failed line pays in full whatever any estimate says (`_excess`, `test_freeFailure_pastTheCapPaysAsAPassedLine`) |
| R4.30 | Removed (spec §79): no `payOnFetch` | — | **n/a** | Retired by spec §79. A payer pays only by voucher against a deposit (R1.2, R3.13) |
| R4.31 | No x402 on any path; the only paid hop is between nodes | — | **built** | The paid hop is the body fetch between nodes (`share.rs` `fetch`, `release`); the site call carries no payment (`api/call.rs` `run_route`) |

---

## §5 Reports and ranking

The ranking is built (`app/src/rank/reputation.rs`, read from the chain by `chain::reputation_history`; formula and
parameters in [SHARING.md §7](../SHARING.md#7-which-entry-is-picked-reputation-from-paid-passed-uses)). Every node
computes it from claimed lines up to the finalized block, over closed epochs. There are no ratings (spec §78): the node
writes nothing to the ERC-8004 Reputation Registry (its address is known, `arc.rs`, and unread). No failure report or canary
set has a place on the chain yet.

| Rule | Says | Binds | Status | Evidence |
|---|---|---|---|---|
| R5.1 | Removed (spec §78): no ratings | — | **n/a** | Retired by spec §78. The node writes nothing to the ERC-8004 Reputation Registry; each paid use is checked by the caller and signed pass or fail into its voucher (R3.17) |
| R5.2 | Entry reputation `ρ_r`, weighted by payer and decayed | client | **partly** | `standings`: each counted use weighs `w(j) = g(age, spend, spread)` (`Record::weight`, zero without a record) and decays by `δ = 0.5^(1/7)` an epoch. A failed line claimed past the free-failure cap counts against the entry: `Claimed` carries `passed`, and `chain::reputation_history` records it as a failure (`record_claim`, `a_claimed_failed_line_counts_as_a_failure_not_a_pass`). Gap: a failed line within the cap never reaches the chain, so it counts nowhere but on the payer's own node |
| R5.3 | A passed line counts in shared reputation from any payer, weighted | client | **built** | `rank::reputation::standings` counts each claimed line of a payer the contributor isn't linked to (R5.18), weighted by `Record::weight`; test `the_default_follows_passed_independent_use`. A failed line claimed past the free-failure cap counts as a failure, never as a pass (`Claimed.passed`, R5.2) |
| R5.4 | Failures count in shared reputation only from verified persons; else a local 2-hour demotion | client | **partly** | A failure counts only if `Personhood::verified`, once per person per route per epoch; a use that ran and failed here demotes the entry locally for 2 hours (`demote`, `LOCAL_DEMOTION`); tests `a_failure_counts_only_from_a_verified_person_once_a_route_a_day`, `an_entry_that_failed_here_goes_last_for_two_hours`. Gap: no proof is chosen (`NoProofYet` verifies nobody, R1.34) and failure reports have no channel; R5.12 voiding not built |
| R5.5 | Reputation that travels counts only payers with a record, on domains others claimed | client | **not built** | No reputation |
| R5.6 | A write's skill names a read-back the client runs after a delay; whether it gates the pass is OPEN | client | **not built** | No read-back |
| R5.7 | Reports committed in the epoch, revealed after | client | **not built** | No commit-reveal |
| R5.8 | 5% of public fetches are canaries, committed and revealed | — | **partly** | Client side: a revealed set counts once its epoch closed, from the operator (`platform()`), matching its first commitment (`CanaryReveal::commitment`); a canary line is never a use. Gap: Settlement has no place for commitments or reveals, and no operator runs canaries |
| R5.9 | The canary operator is disclosed, paid from the platform's share | — | **n/a** | Operational role; none runs. Who runs it later is OPEN |
| R5.10 | A canary misreport cuts `w(j)` and the right | client | **partly** | A misreporting payer has no standing for `CANARY_PENALTY` (30 epochs); test `a_payer_that_misreports_a_canary_has_no_standing_for_the_penalty`. Gap: the refund-right refusal (no gate, R5.11) |
| R5.11 | The refund gate reads Dawid–Skene and canaries; the contract keeps 25% | client | **not built** | No gate (R4.26, R4.27); the contract keeps the 25% cap (R4.29) |
| R5.12 | A failure claim is void when another payer passed the same shape | client | **not built** | No rebuttal |
| R5.13 | Rebuttal only with canaries, declared faults and re-runs | — | **not built** | None of the four |
| R5.14 | A contributor may mark its version broken and lose less | client | **partly** | `FraudCourt.markBroken` records a contributor's own version as broken (owner command `mark_broken`), which spares its backers if an equivocation on it is proven later (R6.34, `test_fraud_aVersionMarkedBrokenFirstSparesTheBackers`). Gap: the ranking doesn't read the mark, so a version marked broken loses no less reputation |
| R5.15 | An escalation bond that doubles until a re-run settles it | — | **not built** | No challenges |
| R5.16 | The weighted pass rate `θ̂_r` with a `Beta(2, 2)` prior | client | **built** | `rank::reputation::rate`, `PRIOR_A`, `PRIOR_B`; volume enters only as evidence. The evidence cap is left unset (OPEN) |
| R5.17 | The incumbent keeps the default until a sequential test at 95%, `δ` = 0.02 | client | **built** | `next_default` and `beats` (Beta posteriors on a fixed 5,000-cell grid), replayed every epoch from the chain; ties keep the earlier listing; tests `the_switch_test_is_monotone_and_ties_keep_the_incumbent`, `a_default_that_stops_being_live_hands_over_to_the_best_left` |
| R5.18 | Switch evidence only from payers not linked to the challenger within 2 hops | client | **partly** | Every use, not only switch evidence, counts only from payers the contributor doesn't reach in 2 hops of the payment graph (claimed lines, USDC sent between Settlement's wallets, agent keys: `Graph`, `Links`); test `a_sybil_ring_paying_itself_does_not_move_the_default`. Gap: link recall isn't measured, so the exploration-only fallback isn't built |
| R5.19 | No hysteresis | client | **built** | `next_default` adds none |
| R5.20 | The ranking function is part of the spec and versioned | client | **built** | `rank::reputation::VERSION` (1), sent as `reputation.version`; same chain, same standings whatever the log order (test `every_node_reading_the_chain_gets_the_same_standings_whatever_order_the_logs_came_in`) |
| R5.21 | No rule reads stake in any pick; permanent | client | **built** | As R3.5: no ranking or pick code reads a bond; `rank::reputation` reads claims, keys and USDC sends only |
| R5.22 | An entry at capacity is skipped for paid picks | client | **not built** | No capacity (R6.12) |

---

## What moves the most rules

Six pieces of work account for most of the rules above that aren't built or are built another way. Each is one line
here; the papers explain them.

| Work | Rules it would move |
|---|---|
| Reports on the chain: commit-reveal, rebuttal, and a place for failures and canaries | R1.33, R4.19, R5.2, R5.4 to R5.15 |
| The false-fail gate, and the rest of the payer's record in Settlement | R3.25, R4.26, R4.27 |
| The spec's line fields: kind, author, domain and the unanswered request | R3.14, R7.11 |
| Execute lines, and skills the node lists and fetches | R3.30, R4.9 to R4.11, R4.23 |
| Robots delisting, and host bindings declared by Related Website Sets or CSP (the site policy's floor, delisting and hosts are honoured) | R2.27, R4.32 |
| Identity-keyed accounts and block-counted epochs | R0.7, R1.16, R1.20, R1.28, R4.5 |
