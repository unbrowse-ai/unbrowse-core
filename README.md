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

To use it, install the latest [release](https://github.com/unbrowse-ai/unbrowse-core/releases):

- **Any machine with Node 20.3+:** `npm install -g unbrowse`, then `unbrowse app` opens the window (or `unbrowse start`
  runs the node without it). npm fetches the programs for the machine it installs on: macOS (Apple silicon and Intel),
  Linux (x64 and arm64, glibc 2.35 or later) and Windows (x64). That brings the app, the node, its browser, `unb`, the
  agent skill and the client. `pip install` with the release's wheel for your machine does the same.
- **macOS, without npm:** `Unbrowse-<version>-macos-<arch>.zip` is the app. It is signed ad hoc, not notarized: run
  `xattr -dr com.apple.quarantine Unbrowse.app` once before the first launch.
- **Linux or Windows, without npm:** `unbrowse-<version>-linux-<arch>.tar.gz` or `unbrowse-<version>-windows-x64.zip`
  holds the node, `unb`, the browser and the window in one folder, with a README that says how to start them. Check
  the download against the release's `SHA256SUMS`.

Every install needs Foundry's Anvil (`foundryup`): the node runs a local chain for payments. A release build keeps
itself up to date.

To build it:

The node runs on macOS, Linux and Windows (its root key lives in the system's keystore; [unbrowse-node](unbrowse-node#build-and-run) says where). You need Rust, [Foundry](https://getfoundry.sh) (the node
runs a local Anvil chain for payments) and, for the window, Zig 0.17 and Bun. The node browses in Chrome or any other
Chromium browser on the machine, and downloads Chrome for Testing when there's none (Settings, Browser, picks one).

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

## When a page needs you

Some pages only you can get past: a sign-in your vault has no login for, a two-step code, a check that wants a
person. An agent asks with `unbrowse_browse ["ask_owner", "sign in to LinkedIn"]`, and the app's **Browser** screen
shows you that page live: click and type on the picture as if it were the page, then press **Done, give it back**.
You can open Browser any time without being asked. Agents never see what you type, and the session stays in the
site's profile, so the agent carries on signed in
([unbrowse-node/README.md](unbrowse-node/README.md#the-owners-hands-on-a-page)).

## Website passkeys (on by default)

A headless browser has no authenticator, so a site that asks for a passkey ("verify it's you") stops an agent until a
person acts. The node keeps a site's passkey in its vault and answers that prompt itself. **This is on by default.**
When the node signs in to a site with a vault login and the site then offers to make a passkey (its "add a passkey?"
prompt after sign-in, or one it makes on its own), the node accepts it and keeps it, with no step from you. A site
that never offers one gets none: the node doesn't go into a site's settings to make one. The passkey is sealed in the
vault under a key derived from the root key, and it never goes to the network, a peer or a log. The node says so the
first time it starts, and `unbrowse-node passkey list` shows every passkey it holds and whether it was enrolled
automatically (`auto`) or by you (`manual`).

**The risk, plainly: any site the node signs in to may get a passkey registered on your account, and whoever
controls your node can then sign in as you there.** That includes any agent holding one of its keys, since agents
drive the node's browser and the node answers the passkey prompt for them, with no prompt to you and no second
factor: the passkey is the second factor. A Google (Gmail) account is the highest-value target there is: it resets
the passwords of most of your other accounts, so a node holding its passkey can reach them too. Keep the node on a
machine you alone control, and check the activity log (every enrolment and every sign-in with a stored passkey is a
line there).

**To opt out:** `unbrowse-node passkey off` (or `UNBROWSE_PASSKEYS=0`) for every site, or `unbrowse-node passkey never
<site>` for one (`passkey allow <site>` undoes it); `passkey never google.com` is the one to consider first. To delete
a passkey: `unbrowse-node passkey remove <id>`, then on the site's account page (security, passkeys) delete it there
too, or the site keeps accepting it; on Google that is `https://myaccount.google.com/signinoptions/passkeys`. More:
[unbrowse-node/README.md](unbrowse-node/README.md#website-passkeys-on-by-default).

## Contributing and security

See [CONTRIBUTING.md](CONTRIBUTING.md). Report vulnerabilities privately, as [SECURITY.md](SECURITY.md) describes,
never in a public issue.

## Terms and privacy

Running a node is governed by the [Terms of Service](TERMS.md) and [Privacy Policy](PRIVACY.md). Like a BitTorrent
client, the node is a tool you run: routes travel straight between nodes run by independent people, Unbrowse doesn't
host or control them, and what your node shares, serves and calls is your responsibility. The node stays off the peer
network until you accept the current terms, in the window's welcome screen or with `unbrowse-node terms accept`.

## Licence

[Apache-2.0](LICENSE). Copies and forks keep the [NOTICE](NOTICE) file. The licence covers the code, not the name:
a fork ships under its own name ([TRADEMARKS.md](TRADEMARKS.md)).

Third-party code keeps its own licence: agent-browser (Apache-2.0) in `unbrowse-browser/`; forge-std (MIT or
Apache-2.0) and OpenZeppelin (MIT) in `unbrowse-settlement/lib/`.
