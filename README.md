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
| [`unbrowse-telemetry/`](unbrowse-telemetry) | The worker that takes nodes' anonymous usage events ([what is sent](#usage-telemetry)) | JavaScript |
| [`skills/`](skills) | Agent skills that teach an agent to use the node | Markdown |

```
agent ── HTTP / MCP ──▶ unbrowse-node ──▶ the site's own API      (a route, plain HTTP)
                            │
                            └── links unbrowse-browser/core ──▶ Chrome   (once, to learn the route)
```

[AGENTS.md](AGENTS.md) explains the pipeline (mint, walk, trace, route, call) and the rules learned building it.
[CLAUDE.md](CLAUDE.md) adds the one rule every change follows: fixes are general, never written for one site.

## Usage telemetry

The node tells Unbrowse how it is used, so we can show the network is used and fix what breaks. It is on by default
in a release (a build from source sends nothing unless `UNBROWSE_TELEMETRY=1`), it says so when it starts, and one
command turns it off:

```bash
unbrowse-node telemetry off      # kept in ~/.unbrowse/telemetry.json; `unbrowse-node telemetry` shows the state
UNBROWSE_TELEMETRY=0             # in the environment: off, whatever the file says
```

**What is sent**, in batches to `telemetry.unbrowse.ai` ([`unbrowse-telemetry/`](unbrowse-telemetry)), and nothing else:

| Field | What it is |
|---|---|
| `event` | `node_start` (the node started) or `tool_call` (an agent called a tool) |
| `version`, `os` | the node's version, and `macos`, `linux` or `windows` |
| `install_id` | a random id drawn once for this install, tied to nothing else: not your identity, wallet, machine or name |
| `tool` | which agent tool or API route: `unbrowse_do`, `unbrowse_call`, `/v1/routes/{id}/call`, … (never which route) |
| `outcome`, `error_class` | `ok`, `failed` (the site's call failed) or `error` (the node refused it), and a coarse class: `not_found`, `forbidden`, `site`, … |
| `duration_ms` | how long the call took |

**Never sent:** URLs, sites or host names, page content, requests or answers, route ids, goals or inputs, cookies,
passwords, passkeys, vault entries, keys, wallet addresses, user or machine names, or your IP address. Every field and
value is checked against a fixed list before it is queued, and again by the worker, which refuses a batch with any
other field or anything that looks like an address. The worker keeps each event and the hour it arrived; it never
reads or keeps the caller's IP address.

Telemetry never slows the node: an event is queued without waiting, a full queue drops it, and a batch the worker
doesn't take within a few seconds is dropped, never retried. With the worker down, everything works the same.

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

Make an agent key in the window (Wallet, New agent key), then connect an agent:

```bash
claude mcp add --transport http unbrowse http://127.0.0.1:7788/mcp --header "Authorization: Bearer <token>"
```

Each directory's README covers its own build and tests. CI runs all of them ([.github/workflows/ci.yml](.github/workflows/ci.yml)),
and every commit on `main` that passes is released with a semantic version: the app and the SDK packages are on the
[releases page](https://github.com/unbrowse-ai/unbrowse-core/releases) ([CONTRIBUTING.md](CONTRIBUTING.md#releases)).

## Contributing and security

See [CONTRIBUTING.md](CONTRIBUTING.md). Report vulnerabilities privately, as [SECURITY.md](SECURITY.md) describes,
never in a public issue.

## Licence

[Apache-2.0](LICENSE). Copies and forks keep the [NOTICE](NOTICE) file. The licence covers the code, not the name:
a fork ships under its own name ([TRADEMARKS.md](TRADEMARKS.md)).

Third-party code keeps its own licence: agent-browser (Apache-2.0) in `unbrowse-browser/`; forge-std (MIT or
Apache-2.0) and OpenZeppelin (MIT) in `unbrowse-settlement/lib/`.
