# The docs

Every document in this repository that explains Unbrowse, what each is for, who it is for, and the order to read
them in. Each directory's own `README.md` is the detail for that code; the docs here cut across directories.

## Where to start

| You want to | Read, in order |
|---|---|
| Run a node and start earning | the root [README](../README.md#install), then [ONBOARDING.md](ONBOARDING.md), then [CLI.md](CLI.md) when you need a command, and [TROUBLESHOOTING.md](TROUBLESHOOTING.md) when something breaks |
| Understand how it works | [ARCHITECTURE.md](ARCHITECTURE.md), then [AGENTS.md](../AGENTS.md), then [NETWORK.md](NETWORK.md), [SHARING.md](SHARING.md) and [MONEY.md](MONEY.md) |
| Change the code | [CLAUDE.md](../CLAUDE.md) and [AGENTS.md](../AGENTS.md) (the rules), [ARCHITECTURE.md](ARCHITECTURE.md), [TESTING.md](TESTING.md), then the `README.md` of the directory you are changing |
| Run a network or cut a release | [OPERATIONS.md](OPERATIONS.md), then [MONEY.md](MONEY.md) and the contracts' [README](../unbrowse-settlement/README.md) |
| Connect an agent | the root [README](../README.md#connect-an-agent), [CLI.md §4 and §5](CLI.md#5-the-agent-api-and-mcp-tools), and the agent skill [skills/unbrowse/SKILL.md](../skills/unbrowse/SKILL.md) |

## The docs in this folder

| Doc | What it is | For |
|---|---|---|
| [ARCHITECTURE.md](ARCHITECTURE.md) | The map: the pieces, the pipeline from a walked page to a route, the door, keys and the vault, the peer network, the chain, end to end, with diagrams | everyone, first |
| [ONBOARDING.md](ONBOARDING.md) | From install to first earnings: the node's address, the Privy sign-in and wallet link, the sponsored start, and when an owner needs USDC of their own | owners |
| [CLI.md](CLI.md) | Every `unbrowse-node` command, the owner commands, the agent API and MCP tools, `unb`, environment variables and build flags | owners scripting a node, engineers adding a command |
| [NETWORK.md](NETWORK.md) | The peer network: libp2p and its protocols, admission, joining, site keys, listings and bodies, NAT, light mode, what a node publishes, failure behaviour | engineers, node operators |
| [SHARING.md](SHARING.md) | What a route's body is and may never carry, signed listings, automatic sharing and its opt-outs, how a caller pays for and runs another's route, delisting | engineers, owners who want to know what leaves their machine |
| [MONEY.md](MONEY.md) | Every action that needs gas or tokens, measured; where a fee goes; the sponsored start's numbers; decimals; known gaps | owners, operators |
| [OPERATIONS.md](OPERATIONS.md) | The operator's runbook: build flags, releases, deploying a network, the sponsor, the landing site, CI, running a node as a service, go-live checklists | operators |
| [TESTING.md](TESTING.md) | Every test suite and how to run it: cargo, the Anvil tests, forge and gas scripts, the SDKs, the UI, zig, the landing worker, the Antithesis harness | engineers |
| [TROUBLESHOOTING.md](TROUBLESHOOTING.md) | Symptom, cause, fix | owners |

## Elsewhere in the repository

| Doc | What it is |
|---|---|
| [README.md](../README.md) | What Unbrowse is, installing, running from source, connecting an agent, the repository map |
| [AGENTS.md](../AGENTS.md) | The strategy and the pattern: how a walk becomes a route, the door, the network's rules, the anti-patterns |
| [CLAUDE.md](../CLAUDE.md) | The one rule on top: fixes are general, never a site's name |
| [CONTRIBUTING.md](../CONTRIBUTING.md) | How to contribute |
| [SECURITY.md](../SECURITY.md) | How the node keeps secrets, the threat model, and reporting a vulnerability |
| [PRIVACY.md](../PRIVACY.md), [TERMS.md](../TERMS.md), [TRADEMARKS.md](../TRADEMARKS.md) | What leaves the machine and who sees it; the terms; the marks |
| [unbrowse-node/README.md](../unbrowse-node/README.md) | The node: building it, imports, the owner's hands on a page, what never leaves the node, website passkeys |
| [unbrowse-node/crates/net/README.md](../unbrowse-node/crates/net/README.md) | The network crate, in short |
| [unbrowse-node/crates/learn/README.md](../unbrowse-node/crates/learn/README.md), [crates/core/README.md](../unbrowse-node/crates/core/README.md) | The learner; keys |
| [unbrowse-node/window/README.md](../unbrowse-node/window/README.md), [app/ui/README.md](../unbrowse-node/app/ui/README.md) | The native window; the web window |
| [unbrowse-settlement/README.md](../unbrowse-settlement/README.md), [MIGRATION.md](../unbrowse-settlement/MIGRATION.md) | The contracts, and how they came to be as they are |
| [unbrowse-browser/README.md](../unbrowse-browser/README.md), [FORK.md](../unbrowse-browser/FORK.md) | The browser engine the node links, and what the fork changes |
| [unbrowse-sdk/README.md](../unbrowse-sdk/README.md) | The TypeScript and Python clients and the `unbrowse` command |
| [unbrowse-telemetry/README.md](../unbrowse-telemetry/README.md) | The worker that takes nodes' anonymous usage events |
| [skills/README.md](../skills/README.md) | The agent skills |
| [antithesis/](../antithesis) | The Antithesis harness: [antithesis/AGENTS.md](../antithesis/AGENTS.md) for its layout, `antithesis/scratchbook/` for the system analysis and the property catalog |

The landing site (`/link`, the relay, the sponsor, the node log) is the separate `unbrowse-landing` repository, with its
own `README.md`.
