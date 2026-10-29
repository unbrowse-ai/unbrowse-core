# Unbrowse

Agents use websites without a browser. The node on your machine learns a site's own API call once, from a page its
browser walks, and calls it directly after that: plain HTTP, the way the site's own app talks to it.

A **route** is one learned call: the request, every value it needs traced to where it comes from, and the caller's
values as inputs. An agent says what it wants; the node calls the route that does it, or learns one and calls that.

## What's here

| Directory | What it is | Language |
|---|---|---|
| [`unbrowse-node/`](unbrowse-node) | The node: the agent API (HTTP and MCP on 127.0.0.1), the route learner, the vault, the wallet, and the window | Rust, Zig, TypeScript |
| [`unbrowse-browser/`](unbrowse-browser) | The browser the node learns from: a fork of agent-browser that records every request and typed value | Rust |
| [`unbrowse-sdk/`](unbrowse-sdk) | `unbrowse` for npm and PyPI: the node, its browser, the agent skill and the client in one package | TypeScript, Python |
| [`unbrowse-settlement/`](unbrowse-settlement) | The settlement contracts that pay contributors, sites and the network for each call | Solidity |
| [`skills/`](skills) | Agent skills that teach an agent to use the node | Markdown |

```
agent ── HTTP / MCP ──▶ unbrowse-node ──▶ the site's own API      (a route, plain HTTP)
                            │
                            └── links unbrowse-browser/core ──▶ Chrome   (once, to learn the route)
```

[AGENTS.md](AGENTS.md) explains the pipeline (mint, walk, trace, route, call) and the rules learned building it.
[CLAUDE.md](CLAUDE.md) adds the one rule every change follows: fixes are general, never written for one site.

## Quick start

To use it: `npm install -g unbrowse` (or `pip install unbrowse`) on macOS, Linux or Windows, then `unbrowse app` to open
the window (or `unbrowse start` for the node without it). That brings the app, the node, its browser, `unb`, the agent
skill and the client. To build it:

The node runs on macOS (its keys live in the Keychain). You need Rust, [Foundry](https://getfoundry.sh) (the node
runs a local Anvil chain for payments) and, for the window, Zig 0.17 and Bun. The node browses in Chrome or any other
Chromium browser on the Mac, and downloads Chrome for Testing when there's none (Settings, Browser, picks one).

```bash
# The browser's CLI, which the node runs for browsing by hand
cargo build --release --manifest-path unbrowse-browser/cli/Cargo.toml

# The node. Its TLS stack is BoringSSL patched to match Chrome's handshake, vendored once by a script
cd unbrowse-node
sh scripts/apply-tls-patch.sh
cargo run --bin unbrowse-node

# The window, in another terminal (it starts the node itself if nothing answers)
cd unbrowse-node/window && zig build run
```

Passwords, a site's cookies and passkeys import from the window's Vault or from a shell with no window
(`unbrowse vault import export.csv`, `unbrowse vault session <host>`, `unbrowse passkey import <file>`):
[unbrowse-node/README.md](unbrowse-node/README.md#imports-from-the-window-or-a-shell).

Make an agent key in the window (Wallet, New agent key), then connect an agent:

```bash
claude mcp add --transport http unbrowse http://127.0.0.1:7788/mcp --header "Authorization: Bearer <token>"
```

Each directory's README covers its own build and tests. CI runs all of them ([.github/workflows/ci.yml](.github/workflows/ci.yml)),
and every commit on `main` that passes is released with a semantic version: the app and the SDK packages are on the
[releases page](https://github.com/unbrowse-ai/unbrowse-core/releases) ([CONTRIBUTING.md](CONTRIBUTING.md#releases)).

## Website passkeys (off by default)

A headless browser has no authenticator, so a site that asks for a passkey ("verify it's you") stops an agent until a
person acts. The node can keep a site's passkey in its vault and answer that prompt itself. It is off until you turn
it on (`unbrowse-node passkey on`, or `UNBROWSE_PASSKEYS=1`), and each site is enrolled by hand, once, while you are
signed in there: the node never enrols one on its own. A passkey a password manager exported (Bitwarden, CXF,
KeePassXC) can be imported instead; iCloud Keychain, Google Password Manager, Windows Hello and security keys don't let
one out. The passkey is sealed in the vault under a key derived from the
root key, and it never goes to the network, a peer or a log.

**The risk, plainly: whoever controls your node can sign in as you on every site you enrolled.** That includes any
agent holding one of its keys, since agents drive the node's browser and the node answers the passkey prompt for
them, with no prompt to you and no second factor: the passkey is the second factor. A Google (Gmail) account is the
highest-value target there is: it resets the passwords of most of your other accounts, so a node holding its passkey
can reach them too. Enrol it only on a machine you alone control, check the activity log (every sign-in with a
stored passkey is a line there), and remove the passkey, from the node and from the account's security page, as soon
as you stop needing it. How to enrol and remove one: [unbrowse-node/README.md](unbrowse-node/README.md#website-passkeys-off-by-default).

## Contributing and security

See [CONTRIBUTING.md](CONTRIBUTING.md). Report vulnerabilities privately, as [SECURITY.md](SECURITY.md) describes,
never in a public issue.

## Licence

[Apache-2.0](LICENSE). Copies and forks keep the [NOTICE](NOTICE) file. The licence covers the code, not the name:
a fork ships under its own name ([TRADEMARKS.md](TRADEMARKS.md)).

Third-party code keeps its own licence: agent-browser (Apache-2.0) in `unbrowse-browser/`; forge-std (MIT or
Apache-2.0) and OpenZeppelin (MIT) in `unbrowse-settlement/lib/`.
