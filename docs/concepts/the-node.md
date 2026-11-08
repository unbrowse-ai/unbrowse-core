# Three parties, one node

Unbrowse has three kinds of participant, and two of them run the **same** node software. What differs is which part of
it they use (spec §1.1).

- **Agents** want data and actions from websites. They point their AI or their code at a local node and ask. They pay a
  little USDC, per fetch, for routes their node doesn't have.
- **Contributors** run nodes that learn routes and share them. They are paid in USDC when others fetch their routes.
  Most agents are contributors too: a node learns a route the first time its agent needs it, and can then share it.
- **Websites** are the sites whose data a route reads. They do nothing and run nothing. Each paid fetch sets aside a
  share for the site, held in escrow until it proves it owns the domain.

Any node that holds a route can also **serve** it to others, so a route stays reachable when the node that learned it
is offline; the serving node takes a small share. The roles are things one node does under one wallet, not separate
companies: the same node pays and earns (R1.1).

## What a node is

A node is one program, `unbrowse-node`, that an agent reaches on `127.0.0.1`. It:

- **learns** routes by walking sites in its browser;
- **serves** routes, its own and ones it fetched, and answers its agents in one hop;
- **settles**: pays other contributors for the routes it fetches, and claims what it is owed, on chain;
- **holds** a wallet and a vault (sessions, logins, passkeys) so calls that need to be signed in can be;
- **joins** the peer network to find routes other nodes learned.

The owner sees it all in the app: the routes, what agents are doing, the wallet, the vault and the settings.

## The split

When another node fetches a route, its fee divides (R4.1):

| Share | Goes to |
|---|---|
| 55% | the **contributor** who listed the route |
| 30% | the **website** whose data it is, in escrow per domain |
| 5% | the **node that served** the route's body (often the contributor itself) |
| 5% | the **platform** |
| 5% and rounding | buys UNB and **burns** it |

Fees are USDC, never UNB. The split is a constant of the contract: changing it takes a new deployment.

## One wallet, many nodes

In the papers a participant is a **wallet**, not a machine: one person may run up to 16 nodes under one ERC-8004
identity, and they share its record, bond and earnings (R1.12, R7.22). See [Identity and the vault](identity-and-vault.md).

## In the code today

**Built.**

- The node and its parts: [ARCHITECTURE.md §2](../ARCHITECTURE.md#2-the-pieces) and
  [§5](../ARCHITECTURE.md#5-runtime-agent-node-site-window); `unbrowse-node/app/src/main.rs` (startup and the owner
  commands), `api.rs` (the agent API and MCP).
- The split, exactly as above, in USDC: `LeanSettlement._claim` and `_payHolders`
  (`unbrowse-settlement/src/lean/LeanSettlement.sol`), described in [MONEY.md §3](../MONEY.md#3-where-money-flows). On
  Arc the fee token is Arc's own USDC, 6 decimals ([MONEY.md §6](../MONEY.md#6-decimals)).
- A server that is the payer, its agent, or any key the payer authorised is paid nothing, so a payer can't name
  itself to win back the serving share (`_payHolders`).
- Serving: a node seeds the bodies it lists and the ones it fetched and kept (`share.rs` `provide`, `keep`); holding
  others' routes for their sites is opt-in (`hold_routes`, `peers::hold_tick`). [NETWORK.md §8](../NETWORK.md#8-seeding-light-mode-and-the-dark-set).
- Light mode, which pays and learns but seeds nothing it fetched and holds nobody's routes (R1.11): `network light`,
  [NETWORK.md §8](../NETWORK.md#8-seeding-light-mode-and-the-dark-set). Unlike the spec's light node, it still serves
  the bodies of the routes it lists itself.

**Differs from the papers.**

- The spec pays every share to `getAgentWallet(agentId)` and keys deposits and bonds by the ERC-8004 `agentId`
  (R1.16, R4.5). Settlement keys everything by the node's own address, the root key's: deposit, bond, earnings and
  listings all sit at that address ([MONEY.md §1](../MONEY.md#1-three-balances)).
- The spec's server is paid on a passed line only, and on a failed one its share is burned (R4.3, R4.22). In the code a
  failed line within the cap pays nothing at all, so nothing is burned for it either: `_claim` records it and pays
  nobody. See [Payments and UNB](payments-and-unb.md).
- One identity, many nodes: every node linked to one wallet lists, earns and builds its bond under the wallet's one
  identity, and the wallet signs each of their listings (`listing::lister`, `listings_to_sign`). Each keeps its own
  peer ID at its own place in the identity's metadata, up to 16 (`peers::shared_place`, `crates/net/src/admission.rs`),
  which the wallet writes. The nodes also share the wallet's deposit: each node's agent keys pay from it once the
  wallet grants them, each up to its own cap (`owner_nodes.rs`,
  [Identity and the vault](identity-and-vault.md#in-the-code-today)).

**Not built yet.**

- Skill authors and skill calls (the 90/5/5 split, R4.9), execute prices set by a verified site (R4.11), and index
  nodes (R1.6).

Next: [Routes and the registry](routes-and-registry.md).
