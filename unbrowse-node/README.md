# Unbrowse node

The node on your machine. An agent says what it wants from a website; the node calls the route that does it, or
learns one from the page and calls that. Routes, logins, sessions and keys stay on this machine.

It runs headless. The window (native, or the web window inside it) watches, approves payments, handles the money and
lets the owner use a page the node's browser has open (below); closing it leaves the node working for agents.

## What's here

| Path | What it is |
|---|---|
| [`app/`](app) | The node itself (`unbrowse-node`) and its shell client (`unb`): the agent API, browsing, the vault, running routes, the chain |
| [`app/ui/`](app/ui) | The web window, built on the TypeScript SDK's owner client |
| [`crates/core/`](crates/core) | Keys: the root key in the Keychain, agent keys derived from it, the vault key |
| [`crates/learn/`](crates/learn) | The learner: walk a page, trace every value to its source, build and replay the route |
| [`crates/net/`](crates/net) | The peer network: a Kademlia table keyed by site, who may enter it, where each node sits in it |
| [`window/`](window) | The native window, in Zig on [nanoui](https://github.com/justrach/nanoui) |
| [`scripts/`](scripts) | The TLS patch and macOS dev signing |
| `design/` | Screen mockups |

## Build and run

macOS, Linux and Windows. The root key lives in the system's keystore: the Keychain, Windows' Credential Manager, or
the Secret Service on Linux (on a Linux machine with no desktop session, `~/.unbrowse/root.key`, readable by its user
alone). You need Rust and [Foundry](https://getfoundry.sh) (`~/.foundry/bin/anvil`: the node runs a local chain for
payments). The node walks and browses in a Chromium browser (`app/src/browsers.rs`): the one the owner picked in
Settings, else the Chrome for Testing it downloaded, else Chrome, else any Chromium browser installed here. With none,
it downloads Chrome for Testing when it starts. The window is native everywhere; the web window (`--web`) is the Mac's.

```bash
sh scripts/apply-tls-patch.sh            # once: vendor BoringSSL with Chrome's ClientHello extensions
sh scripts/dev-identity.sh               # optional, once: signs dev builds so Keychain access survives rebuilds
cargo build --release --manifest-path ../unbrowse-browser/cli/Cargo.toml   # the browser the node drives
cargo run --bin unbrowse-node
```

The node listens on `127.0.0.1:7788` and keeps everything under `~/.unbrowse` (`UNBROWSE_HOME` moves it). The first
start creates the root key and asks the Keychain for access.

From a shell, without the window (the programs are `target/release/unbrowse-node` and `target/release/unb` after the
build above; a release install has them on `PATH`):

```bash
unbrowse-node agent new my-agent        # an agent key; prints its setup once
unbrowse-node vault list                # logins, by reference
unbrowse-node vault import export.csv   # a browser's or password manager's export
unbrowse-node session import github.com # keep your browser's session for one site as the node's
unbrowse-node passkey list              # website passkeys (on by default; `passkey off`)
unb connect                             # register agent 0 with Claude Code
```

Installed from npm or PyPI, the same commands are `unbrowse vault …`, `unbrowse session …`, `unbrowse passkey …` and
`unbrowse agent …`.

### What a build starts a fresh install with

Three values are fixed when the node is built (`app/src/build_config.rs`, read with `option_env!`). A plain
`cargo build` sets none of them and behaves as before. The release workflow (`.github/workflows/release.yml`) passes
each from the repository variable of the same name, so going live is setting the variables and cutting a release.

| Flag | What it sets | Unset |
|---|---|---|
| `UNBROWSE_DEFAULT_CHAIN` | the chain a fresh install runs on, by its network file's name: `devnet`, `arc-testnet`, `arc-mainnet` | `devnet` |
| `UNBROWSE_SITE` | the website tried first for the owner's sign-in, its relay, its sponsor (`{site}/sponsor`) and the linked owner's events (`https://…`, no path) | the public sites, `https://unbrowse.ai` then `https://unbrowse.si` |
| `UNBROWSE_SHARE_DEFAULT` | which routes a fresh install lists by itself: `used`, `all` or `off` | `used` |

They are defaults only. A settings file the owner already has keeps what it says: a node that has run before stays on
its chain (`unbrowse-node chain <name>` moves it). `UNBROWSE_CHAIN` and `UNBROWSE_SITE` set at run time still win. A
value the node wouldn't take (a chain it doesn't know, a mode that isn't one, a site that isn't an `https` origin)
fails the build. An empty value counts as unset, since an unset repository variable reaches the build empty.

```bash
UNBROWSE_DEFAULT_CHAIN=arc-testnet UNBROWSE_SHARE_DEFAULT=used cargo build --release --bin unbrowse-node
```

## Imports, from the window or a shell

Everything the window's Vault imports, a shell imports too, with no window open and no node running: on a server,
over SSH, or from a script. Each import prints counts and references (`vault:<site>:<account>`, a passkey's short
name), never a password, a cookie value or a key. Delete the export once it's in: it holds every secret in plain text.

```bash
unbrowse-node vault import export.csv                       # passwords: a browser's or password manager's CSV
unbrowse-node vault import bitwarden.json                   # passwords and passkeys from a JSON export
cat export.csv | unbrowse-node vault import -               # or from stdin
unbrowse-node session import github.com                     # cookies: your browser's session for one host
unbrowse-node session import github.com --from cookies.txt  # cookies: from a file you exported
unbrowse-node session list                                  # the sessions the node holds, by host and cookie count
unbrowse-node session forget github.com                     # drop a host's session
unbrowse-node passkey import bitwarden.json                 # passkeys alone (unless passkeys are off)
```

- **Passwords.** A CSV from Chrome, Edge, Brave, Firefox, Safari, Apple Passwords, 1Password, Bitwarden, LastPass,
  Dashlane, Proton Pass, KeePassXC and the like: the columns are found by what their names say, and a TOTP column
  comes along as the login's one-time code key. A JSON export from Bitwarden (unencrypted) or in the FIDO Credential
  Exchange Format reads too. A login the vault already has keeps the vault's password. Where a password goes: the
  system's keystore when the root key is there (the Keychain, Credential Manager, the Secret Service); on a node that
  keeps its root key in a file (a Linux machine with no desktop session, or a dev build) it is sealed under that key in
  `~/.unbrowse/vault.sealed.json` (XChaCha20-Poly1305, bound to its login), so a headless node imports and signs in
  too. On a Mac over SSH the login Keychain is locked: `security unlock-keychain` first.
- **Cookies.** One host at a time, on your word. Without `--from`, the node reads the browser chosen in Settings: it
  copies that browser's cookie store into a throwaway profile, opens it headless and asks it for its cookies, so the
  browser decrypts them and the node never reads the store itself. With `--from`, it reads a file: a cookie
  extension's JSON export, a Netscape `cookies.txt`, a Playwright or Puppeteer storage state, or a bare `Cookie:`
  header. Either way only the cookies a browser would send to that host are kept (its own and its parent domain's);
  another site's in the same store or file are dropped before anything is written. They become the host's session for
  calls (`~/.unbrowse/jars/<host>.json`) and go into the node's browser profile for the host
  (`~/.unbrowse/profiles/<host>`, and any profile it keeps for another host on the same site), so the first call and
  the first browsed page are both signed in. A session cookie is kept in the profile for 30 days, since the node's
  browser closes between uses. Name the host the site's pages are on (`www.` included, if the site uses it). A
  browser that locks its cookies to itself (Chrome's app-bound encryption on Windows) can't be read in place: export
  its cookies to a file and use `--from`.
- **Passkeys.** Only where a passkey can leave its authenticator. Bitwarden's unencrypted JSON export, a FIDO
  Credential Exchange (CXF) file and KeePassXC's `.passkey` export carry the passkey's private key, and the node
  imports those: sealed in the vault like one you enrolled (`manual` in `passkey list`), used the same way, its counter
carried on. Not while passkeys are off, and never for a site you said `passkey never` to. The browser's
  authenticator signs with ECDSA P-256, which is what these managers make; a key on another curve is counted and left
  out. iCloud Keychain (Apple Passwords), Google Password Manager, Windows Hello and security keys never let a passkey
  out to a file: Apple and Google hand them only to another credential manager app on the same device (the Credential
  Exchange Protocol), which the node isn't. For those sites, enrol a new passkey for the node (`passkey enrol`, below).
  A passkey imported from a manager still works in that manager: the site sees one credential used from two places.

Nothing is imported from another node or a cloud vault: logins, sessions and passkeys are this node's alone and never
cross the peer network. The recovery phrase brings derived passwords back on a new machine (they are made from the
root key); stored passwords, sessions and passkeys move as exports, by the owner.

## The agent API

On 127.0.0.1 only. Every request carries the agent's token from its setup.

| HTTP | MCP tool | What it does |
|---|---|---|
| `POST /v1/do` `{"goal", "url"}` | `unbrowse_do` | Calls the route for the goal, or learns one from `url` and calls it, or opens the page for the agent to drive |
| `POST /v1/browse` `{"do": ["click", "@e3"]}` | `unbrowse_browse` | Drives the node's browser by hand; the node learns a route from the steps. `["ask_owner", "sign in"]` hands the page to the owner and waits until they give it back |
| `GET /v1/routes?q=` | `unbrowse_search` | Routes this node knows and other nodes' routes for the query, ranked together (BM25 over what each does, its site, path and answer's fields) |
| `POST /v1/routes/{id}/call` | `unbrowse_call` | Calls a route with inputs; a call that pays with a vault card waits for the owner |
| `GET /v1/logins` | `unbrowse_logins` | The vault's logins and cards, by reference only |
| `GET /v1/whoami` | `unbrowse_whoami` | The agent's identity |
| `POST /v1/report` `{"kind", "summary", "expected", "got"}` | `unbrowse_report` | Reports a problem with Unbrowse: scrubbed, given the route's shape, and filed by the relay as a public issue on unbrowse-ai/unbrowse (`app/src/report.rs`; the root README's "Bug reports") |

Each row is one entry in `PRIMITIVES` (`app/src/api.rs`): the HTTP route and the MCP tool are both made from it and
run the same code. `agent-api.json` is written from that list, and the tests of `unb` and both SDKs read it, so a
primitive added to the node fails them until each surface has it. Rewrite the file with
`UNBROWSE_WRITE_AGENT_API=1 cargo test -p unbrowse-node-app the_agent_api_manifest_is_current`.

MCP is at `POST /mcp` (Streamable HTTP). The window uses `/owner/*` with the owner's token from
`~/.unbrowse/owner.token`. Clients: [`unbrowse-sdk`](../unbrowse-sdk). Agent instructions:
[`skills/unbrowse`](../skills/unbrowse/SKILL.md).

## The owner's hands on a page

A site's browser runs with no window. When a page needs the owner (a sign-in the vault has no login for, a two-step
code, a check that wants a person), the window's **Browser** screen shows it as a live picture (Chrome's screencast,
a few frames a second, `app/src/hands.rs`). A click on the picture is a click at the same point on the page, and keys
go to the page: text, Enter, Tab, Backspace, the arrows, and Command-V to paste. The owner can open it whenever they
like; an agent can ask for it with `unbrowse_browse ["ask_owner", "<what it needs>"]`, which brings the window
forward and waits (5 minutes, `--timeout` up to 30) until the owner presses **Done, give it back** or **Can't do it**.
The reply says `owner: done | declined | no_answer`, and the page's address.

- Only the owner's window drives the page: the commands are `/owner/hands*`, behind the owner's token. An agent can
  only ask.
- The owner's first click or key takes the page: agents' commands on that site wait until it's given back.
- What the owner types into a password or one-time-code field (or a frame from another site that the page can't
  see into) leaves the walk record before the form can send it, and anything the browser returns to an agent says
  `[typed by the owner]` instead. No agent script runs on that page while it may hold it. Nothing typed is logged.
- The learner's flow ends where the owner took the page and again where they gave it back, so a sign-in done by hand
  never becomes a route. After **Done**, the window offers to keep the login in the vault (the Vault's own form), so
  later sign-ins use its `vault:` reference.
- The cookies the sign-in earned stay in the site's profile: the agent's next step, and its next `unbrowse_do`, are
  signed in.

## What never leaves the node

- **Passwords and one-time codes.** Agents name a login as `vault:<site>:<account>` and its two-step code as
  `vault:code:<site>:<account>`; the node types the password or makes the code itself, only into a field whose page
  and frame are on that login's site. Walk records and routes keep the reference. A stored password is in the
  system's keystore, or sealed in `vault.sealed.json` on a node whose root key is in a file. See
  [`SECURITY.md`](../SECURITY.md#how-the-node-keeps-secrets).
- **Cards.** Agents fill a card's fields as `vault:card:<label>:<field>`; the node types them itself, into a page
  that came over https and a field whose frame is on that page's site. Every checkout asks the owner first, in the
  window, with the page live; every call of a route that pays with a card asks too. The owner adds a card with
  `unbrowse-node vault card add <label>` (from stdin). `cards.json` holds labels and last four digits only.
- **Passkeys.** A website passkey's credential (its id, user handle, private key and counter) is sealed in
  `passkeys.json`; the list shows the site, the account, a short name and how it was enrolled only. It goes only to the browser's
  authenticator, never to an agent, a log, the network or a peer.
- **Sessions.** The window and agents see how many cookies a site holds, never their values.
- **Keys.** Everything that touches key material is in `crates/core`; the window gets public values only.

## Website passkeys (on by default)

A headless browser has no authenticator, so "verify it's you: use your passkey" stops an agent until a person acts.
The node keeps a site's passkey in its vault and answers that prompt itself (`app/src/passkey.rs`). This is on unless
the owner turns it off, and the node says so the first time it starts.

**The risk.** Any site the node signs in to may get a passkey registered on the owner's account, with no step from
the owner. Whoever controls the node can then sign in as the owner there: the owner, anyone with the machine, and
every agent with a key, because agents drive the node's browser and the node answers the passkey prompt for them
with no prompt to the owner. The passkey is the second factor, so it stands in for the password and the second step
together. A Google (Gmail) account is the highest-value target: it resets most other accounts' passwords. Run the
node only on a machine the owner controls, and say `passkey never` to any site an agent shouldn't hold for good.

**Opting out.** `unbrowse-node passkey off` (or `UNBROWSE_PASSKEYS=0`, which wins over the setting) stops all
enrolment and sign-in; kept passkeys stay sealed until removed. `unbrowse-node passkey never <site>` does the same for
one site and its subdomains (Settings `passkeys_never`), and takes the authenticator off its pages at once; `passkey
allow <site>` undoes it. Neither deletes what a site already registered: see *Deleting one* below.

**What it does.**

- *Enrol after a sign-in (automatic).* When the node fills a vault login on a site (`fill <target>
  vault:<site>:<account>`, or a one-time code), it attaches a virtual authenticator to the site's pages in its own
  browser for ten minutes. A passkey the site offers to make in that time, from its "add a passkey?" prompt after
  sign-in (an agent clicks it like any button) or made on its own, is made on that authenticator and kept, marked
  `auto`, with one activity line ("Enrolled a passkey the site offered after signing in", the site and when). The node
  never goes into a site's settings to make one; a site that doesn't offer one gets none. One sign-in keeps one
  passkey.
- *Enrol by hand (once per site, by the owner).* While the node's browser is signed in to the site, `passkey enrol <site>`
  attaches a virtual authenticator to the site's pages (Chrome's WebAuthn domain over DevTools: CTAP2, internal
  transport, resident keys, user verification) and waits. The site's own "add a passkey" flow, done by the owner or
  driven by an agent, makes the credential on it, and the node keeps it. A credential a site makes when no enrolment
  is waiting is refused, removed from the page and logged: the site may list it, so delete it there.
- *Use.* Whenever an agent browses a site the vault holds a passkey for, the node attaches the authenticator with the
  passkey loaded, so `navigator.credentials.get` completes with no one there. Chrome checks the passkey's site
  against the page before it signs. The new signature counter goes back into the vault, and every sign-in is a line in
  the activity log ("Signed in with a stored passkey", the site and when, nothing more).
- *Import.* A passkey a password manager exported (Bitwarden JSON, CXF, KeePassXC `.passkey`) goes in with
  `passkey import <file>` or `vault import <file>`, and is used the same way as an enrolled one. Platform passkeys
  (iCloud Keychain, Google Password Manager, Windows Hello, security keys) can't be exported: enrol one instead. See
  [Imports](#imports-from-the-window-or-a-shell).
- *Storage.* `~/.unbrowse/passkeys.json` lists each passkey by site, account and a short name (from its credential
  id's hash). The credential is sealed with XChaCha20-Poly1305 under a key derived from the root key in the Keychain
  (`crates/core/src/sealed.rs`), bound to its entry. Nothing in it is announced, served or synced: it is this node's
  alone, like its logins.

**Commands.** Enrolling and using need the node running; the rest (importing too) reads and writes the vault.

```bash
unbrowse-node passkey off                                  # or UNBROWSE_PASSKEYS=0; `passkey on` (=1) turns it back on
unbrowse-node passkey never google.com                     # never on this site; `passkey allow google.com` undoes it
unbrowse-node passkey enrol google.com [--wait 600]        # the node's browser for the site, signed in
unbrowse-node passkey list                                 # id, site, account, auto|manual, last used: never the credential
unbrowse-node passkey import bitwarden.json                # a password manager's export of passkeys
unbrowse-node passkey remove <id>                          # then delete it on the site's account page too
unbrowse-node passkey enrol google.com --cdp http://127.0.0.1:9333   # a browser the node doesn't run
unbrowse-node passkey use google.com --cdp http://127.0.0.1:9333     # load it there, while that browser runs
```

The window's commands are `POST /owner/passkeys`, `passkey_enrol` `{site, cdp?, minutes?}`, `passkey_use`
`{site, cdp}`, `passkey_never` `{site, never?}` and `passkey_remove` `{id}`. Agents get no passkey command: they only browse, and the node signs in.

**Deleting one.** `unbrowse-node passkey remove <id>` deletes it from the node. The site still lists it and accepts it
from anyone holding a copy, so delete it on the site's account page too (security, passkeys; on Google,
`https://myaccount.google.com/signinoptions/passkeys`). `passkey list` names the site and account of each.

**Enrolling Google, once, by hand** (if Google didn't offer one after the node signed in).

1. `unbrowse-node passkey on`, if it was turned off.
2. Sign in to Google in the node's browser: have the agent open `https://myaccount.google.com` with
   `unbrowse_browse`, and finish any check in the node's window.
3. `unbrowse-node passkey enrol google.com --wait 600`.
4. In that browser open `https://myaccount.google.com/signinoptions/passkeys`, choose **Create a passkey**, then
   **Continue** (Google may ask for the password first). The command prints `enrolled passkey <id> on google.com for
   <you>@gmail.com`.
5. On the same Google page, rename the new passkey "Unbrowse node", so you can find it to delete it later.

From then on, when Google asks the node's browser to verify it's you, the node answers. To undo it:
`unbrowse-node passkey remove <id>`, and delete "Unbrowse node" on Google's passkeys page.

**Limits.** The node attaches the authenticator around each browse command, so a page that asks for the passkey on
the very first load of a browser that just started may need its "Try again". The learner's own walks don't get
passkeys; browsing does. `--cdp` takes a browser on this machine only (the credential crosses DevTools in the clear), and
anything else driving that browser over DevTools can sign in with the loaded passkey too: treat it as holding it.

## Payments

The node runs Anvil in `~/.unbrowse/devnet`, deploys the test UNB token and the lean Settlement contract
(`app/contracts/`), and signs with the owner's root key. An agent's paid calls are running vouchers signed by its key,
capped by the key's limit. No call waits for the owner: the node pays another contributor's fee for a route by itself,
up to the owner's per-fetch maximum (`max_fetch_usdc` in Settings, 0.05 USDC by default; `unbrowse-node max-fetch
[usdc]` shows or sets it). A route that costs more is passed over as if it weren't offered, and at 0 the node uses only
free routes and its own. A body it has paid for is reused with no new payment. Fees settle in USDC and the per-wallet
entry bond in UNB (spec §41); each detail fee splits 55/30/5/5/5 — contributor, website escrow, platform, serving
holders, buy-and-burn (spec §47.2). The full contracts, and the current economics, are in
[`unbrowse-settlement`](../unbrowse-settlement) ([MIGRATION.md](../unbrowse-settlement/MIGRATION.md)). On a devnet the
faucet mints test USDC and UNB. On Arc, Settlement is built on the network's own USDC (`existing.usdc` in
`app/networks/<name>.json`): the ERC-20 face of the gas, so one balance pays the gas and the deposit. It counts in 6
decimals, and the node counts each token in its own (the deployment records USDC's; UNB and the gas are 18).
`unbrowse-node chain deploy --pool <usdc> <unb>` seeds the stand-in pool beside it from the deployer's own USDC.

On a live network every write costs real gas, paid by the node's own key unless the sponsor pays it (below), and a
write the node can't pay for is never sent from its key. [docs/MONEY.md](../docs/MONEY.md) lists every action that
needs gas or tokens, what each costs (measured), which the node does by itself and which wait for the owner, where a
fee goes, and the sponsored start a new owner gets by signing in.

The node's own address, the key that signs its writes and pays their gas, is what to send gas to:

```bash
unbrowse-node wallet                     # the address, the linked owner wallet, the network and the gas held there
unbrowse-node wallet address --copy      # the address alone, to pipe, and on the clipboard
```

Both read the root key store, so they work with no node running, and print nothing secret. The window shows the same
address with a copy button in the sidebar, the Wallet's Identity panel and the sponsored start.

### Sharing the routes it learns

The node lists the routes it learns on the network by itself (`app/src/autolist.rs`), so other nodes can fetch them
and pay their fee. Listing costs gas, so `share_routes` decides which routes get listed:

- **`used`** (the default) lists a route once the node's agents keep using it: it has passed on 3 different days, or
  5 times. The most used go first.
- **`all`** lists every route once it has run successfully once.
- **`off`** lists nothing by itself.

In every mode a route is listed only after it has run successfully through this node, so a broken recording is never
published. The node also needs Settlement deployed on its chain, an unlocked key and the peer network on. It never
lists a route that reaches an excluded site, one the owner kept off, one learned from the owner's own browsing,
another contributor's body, or one whose body would carry a session value (`recipe::of_route` refuses those). It lists
at most 2 routes a pass (once a minute), and at most `list_per_day` a day: 5 in `used` mode and 20 in `all` mode
unless the owner sets a number. When the key can't pay gas, the node says so once and waits. Turning sharing off
delists nothing.

```bash
unbrowse-node share                      # the mode, today's listings, and why each route waits if it does
unbrowse-node share used|all|off
unbrowse-node share route <id> off       # keep one route off the network, delisting it if listed (`on` shares it)
unbrowse-node share per-day 3
unbrowse-node share delist               # delist every route, each kept off until shared again
```

The window shows the same in Settings ("Share routes I learn") and on Routes, where each route says whether it is
shared, why it waits if it isn't (below the threshold, today's cap reached, no gas), and has a toggle. The first run
with sharing on says so once, on the node's log and in the window.

### Sponsored start

On a live chain a new node's key has no gas to register its identity or list a route, and a new owner is never sent
USDC to spend as they like. Instead the site's sponsor (`{site}/sponsor`) pays the gas of the node's own Unbrowse
actions, and Settlement holds a fee credit for its first route fees (`app/src/sponsor.rs`). The owner signs in with
Privy on the website (`app/src/link.rs`), the same sign-in that links their wallet to the node. When the key can't pay
gas, the page the node opens carries `&sponsor=<chain id>` in its fragment, and after the link is signed it signs the
owner up with the sponsor, which grants the credit. The node never sees the Privy tokens. It then signs an EIP-7702
authorization pointing its key at the network's `UnbrowseAccount` (the delegate its network file names, and no other),
the sponsor submits it, and the node waits up to 10 minutes for the chain to show it. Its key keeps its address, so
its identity, Settlement roles and receipts are unchanged.

From then on, every write the key can't pay for is signed as an `UnbrowseAccount` batch and sent through the sponsor,
inside the write layer (`rpc::mined!`, `sponsor::relay`), when it is one the sponsor's terms list: the identity's
writes, listing, the fee, roots, claims, holds, agent keys and vested withdrawals. Deposits, withdrawals, the bond,
transfers and approvals are never sponsored; they still need the node's own gas, and the node says so without asking
the sponsor. The sponsor pays within a gas budget per sign-up, and says when it's spent.

The credit is spent on route fees before the deposit and can't be withdrawn. The node counts it with the deposit
wherever it checks what agents can spend (`chain::spendable`). An owner who holds USDC of their own can still send it to
the node: while the credit and the deposit together are below `deposit_floor_usdc` (0.5 USDC), the node moves
Settlement's USDC from its wallet into the deposit, once a pass, on a live chain only (`chain::top_up`), and where the
deployment's USDC is the chain's own gas token, it always leaves `gas_reserve_usdc` (0.25 USDC) in the wallet for gas.
On the devnet nothing changes.

```bash
unbrowse-node start-funds                # where the node stands with the sponsor; signs up if it isn't set up yet
```

`funding` (the owner command) shows the fee credit, the gas budget left and whether the key is set up. The window
offers the sign-up where the node needs it: "Get started: sign up for sponsored actions", on the welcome screen and the
overview.

## The peer network

No node holds the whole map. Once its identity is unlocked, the node joins a Kademlia table (`crates/net`) and
announces every site it has listed routes for under that site's key, its registrable domain. Every search with
words also asks the network: a query naming a site asks the table for that site's providers, fetches their listings,
and keeps each listing the chain shows as live and as that contributor's (`app/src/peers.rs`); a query naming no site
falls back to matching every listed entry, the work an index node does. What comes back is ranked with the node's own
routes as one list; the network gets 3 seconds when the node has a route of its own to answer with (15 when it has
none), and a slower answer is left out.

A peer enters the routing table, and its provider records are kept, only if the registry lists its peer ID under the
identity it names and it sits where that identity's node must; several nodes of one identity count as one source.
The registry is Arc's ERC-8004 IdentityRegistry (`app/src/erc8004.rs`): the node registers its owner's identity once,
and its metadata names the node's peer ID and addresses; the block the identity was registered in fixes where its
nodes sit. A new devnet forks Arc testnet, so it uses the real registry. A devnet that forks nothing
(`UNBROWSE_DEVNET_FORK=none`, or offline) has no registry: there the identity is the wallet address and the folder of
node ads in `~/.unbrowse-network` (`UNBROWSE_NETWORK_DIR` moves it) stands in. The design is spec §53 in the papers.

A devnet lives on one machine, so its nodes listen on loopback. On a live chain a node listens on every interface,
TCP and QUIC, on one port it picks once and keeps in `~/.unbrowse/peer-port.json` (`UNBROWSE_PEER_PORT` sets it), and
publishes only addresses another machine could dial: its interface addresses (a LAN or tailnet address counts), those
peers confirmed by dialling it back (AutoNAT), a relayed address when nobody can, and any the owner names in
`UNBROWSE_ANNOUNCE` (comma-separated multiaddrs, such as a forwarded port). It writes them again only when they
change. It serves the table while others reach it and only asks it while they don't; behind a router it is reached
through a relay and hole punching.

## Usage telemetry

On by default in a release build, off in a dev build (`UNBROWSE_TELEMETRY=1` turns it on there). At each start the
node says on stderr whether it is on and how to turn it off. `unbrowse-node telemetry [on | off]` shows or sets the
choice, kept in `~/.unbrowse/telemetry.json` with the random install id; `UNBROWSE_TELEMETRY=0` overrides the file;
`UNBROWSE_TELEMETRY_URL` sends elsewhere. An event is which tool ran, how it ended, how long it took, the version, the
OS and the install id: the full list, and what is never sent, is in the [README](../README.md#usage-telemetry). The
code is `app/src/telemetry.rs`; the worker that takes the events is [`unbrowse-telemetry`](../unbrowse-telemetry).

A node whose owner has linked their wallet (signed in with Privy) also tells the site three events while telemetry is
on: `node_started`, `owner_linked` and `owner_unlinked`. Each is signed by the node's key and carries the owner's link,
so the site counts only events a node really sent, under the wallet that owns it (`link::tell`). These name the node's
address and the owner's wallet, which the owner gave the site by signing in. They never name a site, route or input.
A node with no linked owner sends none.

## Tests

```bash
cargo test --workspace
cargo test -p unbrowse-node-app peers -- --ignored   # two nodes on a local chain find each other's routes by site
```

Tests run their own chain (`UNBROWSE_DEVNET_PORT`) and their own home (`UNBROWSE_HOME`), so they never touch the
owner's data. Tests that need the network are `#[ignore]`d. The passkey test drives a local headless Chrome (Chrome
for Testing from `agent-browser install` will do) against a WebAuthn page it serves itself.

## Licence

[Apache-2.0](../LICENSE).
