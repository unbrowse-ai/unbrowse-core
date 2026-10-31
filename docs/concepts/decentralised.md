# Decentralised from launch

In the papers Unbrowse has no central server on the path. Nodes find each other and pay each other directly; a
contract on a public chain keeps the ledger; the contracts have no owner and no admin key, and nobody can change a
split after deployment (spec R10.3). This page says how that holds together, and where the code still has a party in
the middle.

## Finding each other

Nodes join a **peer network**: a Kademlia distributed hash table **keyed by site**. Each node announces the sites it
holds listings for under each site's key, its registrable domain. To find routes for a site, a node looks up that key,
gets back the nodes that hold listings for it, and fetches them from at least two different identities (R7.21). A node
finds its first peers from the peers it saved last time, then from identities registered on chain; there is no
bootstrap list (R7.24).

A node that turns off stops being found, as a BitTorrent peer does. Its announcements last an hour and it renews them
every 20 minutes, so one that crashes drops out within the hour; one that stops cleanly sends its peers a signed
goodbye and drops out at once; and a lookup tries the providers that are up first, so it never waits long on one that
is gone (R7.18, [NETWORK.md §4a](../NETWORK.md#4a-going-offline)).

## Who's allowed in

Open peer networks have a classic problem: a malicious node can flood peers or poison the table. Unbrowse admits peers
by **on-chain identity** (ERC-8004), not by address: a peer enters a routing table only if the registry lists its peer
ID under the identity it names, and its position in the table starts with bits fixed by that identity's registration
(R7.25, R7.26). Crowding one site's key with fake peers then costs a paid registration per peer. A peer that can't be
admitted may still ask questions, rate-limited, but never enters a routing table and its records are dropped.

## Changing a network nobody controls

- **Versioned protocols.** Protocol names carry versions, and peers tell each other their release, so old and new nodes
  can run side by side while a change rolls out. A node older than the network's **minimum version** stays off the
  peer network until it updates, and its peers refuse it. That is the closest a decentralised network comes to forcing
  an upgrade.
- **Self-updating nodes.** Released nodes fetch newer releases, check them against Unbrowse's signing key, and restart
  into them. The update path trusts a **signature**, not a server or a certificate authority: whoever answers for the
  package registry can at most withhold an update, never install one.
- **New rules mean a new deployment.** There is no vote and no council; rules change only when users move to a new
  deployment (R10.14).

## If the chain is compromised

- **Settlement is compromised**: ordering and payment are the chain's, and fetching a *new* route needs it to check
  an entry and pay.
- **Calls to routes a node already holds keep working**: they go straight to the site and never touch the chain.
- **The contracts can move** to another chain as a new deployment.

That is said plainly, not called solved.

## In the code today

**Built.**

- The swarm, admission, fixed positions, joining with no bootstrap list, and failure behaviour:
  `unbrowse-node/crates/net` (`admission.rs` `admit`, `position.rs`, `node.rs`) and `app/src/peers.rs`, `erc8004.rs`.
  [NETWORK.md](../NETWORK.md) is the whole story; [§12](../NETWORK.md#12-failure-behaviour) is what happens when the
  chain or a peer stops answering.
- The version gate and signed updates: `app/src/update.rs` (`verify`, `network_minimum`, `below_minimum`), with the
  minimum in `unbrowse-node/MIN_VERSION` ([NETWORK.md §2](../NETWORK.md#2-who-counts-admission),
  [OPERATIONS.md §2](../OPERATIONS.md#2-cutting-a-release)).
- Settlement has no upgrade path and no function that moves a deposit, bond or earnings except to its owner
  (`unbrowse-settlement/src/lean/LeanSettlement.sol`; the [contracts reference](../../unbrowse-settlement/README.md)).
- Arc as the chain: the networks the node knows are in `app/src/arc.rs` and `app/networks/*.json`; fees are Arc's own
  USDC ([ARCHITECTURE.md §8](../ARCHITECTURE.md#8-on-chain-the-money)).

**Differs from the papers.**

- **Two privileged roles in the contract.** The admin, the deployer, binds each domain to the wallet its escrow pays
  (`bindDomain`), on every deployment, live ones included; DNSSEC proofs are meant to replace it (R4.14). The platform
  address may replace the UNB/USDC pool every swap goes through (`setPool`), though only with a pool of the same two
  tokens, and the contract never leaves a balance approved to it. The spec allows neither (R1.10, R10.3).
- **A sponsor in the middle of the start.** A new owner's first three writes' gas comes from a worker on Unbrowse's site, reached
  by signing in with Privy (`app/src/sponsor.rs`, `link.rs`; [ONBOARDING.md §3](../ONBOARDING.md#3-the-sponsored-start)).
  It pays only allowlisted writes signed by the node's own key, and a node with gas of its own never needs it. The spec
  has the rewards reserve pay through a paymaster and any relayer reimbursed from the writer's own funds (R1.7, R9.20).
- **Rate limits are partial.** Bodies are rate-limited per peer (`crates/net/src/body.rs`, `BODY_RATE`), and listings
  answers share 16 slots across all peers (`node.rs`, `MAX_ANSWERING`). Kademlia's own `GET_PROVIDERS` is not limited
  per peer, which R7.18 and R7.26 ask for ([NETWORK.md §13](../NETWORK.md#13-not-built-yet)).
- **The default chain is a devnet.** A fresh install runs its own local Anvil chain, forking Arc testnet so the real
  identity registry is there, unless the release names another (`app/src/build_config.rs`, `UNBROWSE_DEFAULT_CHAIN`,
  unset for releases today; [OPERATIONS.md §1](../OPERATIONS.md#1-build-time-flags)). A devnet's admin is that node's
  own key.

**Not built yet.**

- **Nothing is deployed on Arc testnet or mainnet.** Both network files say `"deployment": null`
  (`unbrowse-node/app/networks/arc-testnet.json`, `arc-mainnet.json`), so the shared ledger the papers describe doesn't
  exist yet, and the sponsor is off until it does.
- DNSSEC domain proofs, and the closed pilot and token gates of spec §11, which are launch steps, not code.
- A real position anchor on a devnet that forks nothing, and receipts sent between machines (they go over HTTP through
  a folder on one machine; [NETWORK.md §13](../NETWORK.md#13-not-built-yet)).

Related: [Identity and the vault](identity-and-vault.md) · [NETWORK.md](../NETWORK.md).
