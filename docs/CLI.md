# Commands and interfaces

Every way to tell the node something: the `unbrowse-node` commands, the owner commands the windows and the SDK send,
the agent API and its MCP tools, `unb`, the environment variables and the build flags. Written for owners scripting a
node and engineers adding a command. Each line is read from the code it names; [§9](#9-how-this-list-was-made) says
how the list was checked against it.

The programs: `unbrowse-node` is the node (`unbrowse-node/app/src/main.rs`); `unb` is the agents' shell client
(`app/src/bin/unb.rs`); `unbrowse`, which npm and PyPI install, opens the window and passes everything else on to
those two (`unbrowse-sdk/typescript/src/cli.ts`).

- [1. Running the node](#1-running-the-node)
- [2. `unbrowse-node` commands](#2-unbrowse-node-commands)
- [3. `unbrowse`, the installed command](#3-unbrowse-the-installed-command)
- [4. `unb`, the agents' shell client](#4-unb-the-agents-shell-client)
- [5. The agent API and MCP tools](#5-the-agent-api-and-mcp-tools)
- [6. Owner commands](#6-owner-commands)
- [7. Environment variables](#7-environment-variables)
- [8. Build flags](#8-build-flags)
- [9. How this list was made](#9-how-this-list-was-made)

---

## 1. Running the node

`unbrowse-node` with no command starts the node: it runs a newer release unpacked under `~/.unbrowse/versions` instead
if there is one, says on stderr whether passkeys, sharing, telemetry and bug reports are on, starts the chain, joins the peer
network once its key is unlocked and its owner has acknowledged the terms (`terms::standing`), runs the background pass once a minute, and serves the agent and owner APIs on
`127.0.0.1:<api_port>` (7788 by default, Settings). It keeps everything under `~/.unbrowse` (`UNBROWSE_HOME` moves
it). It prints, among its log lines:

```
unbrowse-node: agents and the window reach this node at 127.0.0.1:7788
```

To restart it, `unbrowse restart` (below). It answers `GET /v1/health` meanwhile (§5).

Every command below except the node itself runs and exits. Those that change a setting write
`~/.unbrowse/settings.json`; a running node reads most settings again on every pass, and the command says when one
takes effect only at the next start. Those marked **running node** send an owner command (§6) to the node over
`/owner/<cmd>` with the token in `~/.unbrowse/owner.token` (`main.rs` `owner_call`), and say "start the node first"
when it isn't running.

Exit codes: 0 done, 1 failed (the reason on stderr), 2 a usage error (the usage line on stderr). A first word the node
doesn't know is not a usage error: `main()` falls through to starting the node, so a typo, or `agent` without `new`,
starts a node rather than printing usage. Within a command, a subcommand it doesn't know prints the usage line.

### What the node asks of a site, and the switches that bring the old asks back

Since 15 November the node asks a site nothing nobody asked for: browsing is the only fallback. Since 16 November a
route learned from one sighting answers its first new value by its own call, the agent's own ask: its answer, read
whole, is served when it stands by the readers a confirming browse holds it to (it lists something, it is not the
first sighting's answer again, it says the value back by its records, or for a value that names a thing its record
is not the first one's: `learn::confirm::by_its_call`), and that call is the route's second sighting. Only an answer
in doubt is served by the browser, a walk of the agent's own page with the route called once beside it and compared
(`learn/confirm.rs`); a route that is its own page's data (a JSON or a feed address) is never walked for it: its doubt
is said and the page learned again by a plain request. The learner writes routes by
example from those walks (`UNBROWSE_LEARN_BY_EXAMPLE`) and a call runs the body it was learned as
(`UNBROWSE_FILL_BODY`). The A/B behind this is in REBUILD §12. The old behaviour is kept for one release, behind one
scheme (`app/src/learn/own_asks.rs`):

| Family (log name) | What it asks | Default | Back on |
|---|---|---|---|
| `second-look` | a second walk of a just-learned page behind the reply | held | `UNBROWSE_OWN_ASKS=second-look` |
| `nonsense` | a made-up value sent to see whether a call hears its caller | held | `…=nonsense` |
| `shrink` | leave-one-out asks for the least of a chain the site still answers | held | `…=shrink` |
| `try` | the page's controls tried in a browser behind a route | held | `…=try` |
| `paging` | a next page asked to learn how a route reads on | held | `…=paging` |
| `recheck` | the route asked its own value again at call time | held | `…=recheck` |
| `heal` | a failed call's own refetch, sign-in or re-walk | held | `…=heal` |
| `again` | an empty read sent again at once | held | `…=again` |
| `page-values` | the page's other values sent to a route learned without a browser | held | `…=page-values` |
| `rewalk` | the page walked once more when the agent's walk ended before the page asked for anything | **runs** | — |
| `setups` | the owner's own choice on a site (a store, a region, a sign-in) made again where the site asks it again | **runs** | — |

`rewalk` and `setups` run because they serve the agent's own request: a walk that ended before the page asked for
its data has not answered the agent yet, and a choice the owner made is the owner's answer to the site's question, not
a probe. The rule is "nothing nobody asked for", not "never twice". When they run, the node's log says
`   [own-ask] for the agent's request: <family> at <function>`, so the x-ray and the harness do not count them as the
node's own; a held ask says `   [own-ask] held: <family> at <function>`.

- `UNBROWSE_OWN_ASKS=<family>,<family>` asks those families again; `all` asks every one.
- `UNBROWSE_NO_<FAMILY>=0` asks one family again; `=1` holds it whatever else is set (the A/B's names, kept).
- `UNBROWSE_CONFIRM_BY_USE=0` serves a route of one sighting by its call, with no confirming browse.
- `UNBROWSE_CONFIRM_BY_BROWSE=1` is the first new value as it was from 15 November: the browser serves it, the route
  called beside it, before the route's own call is served for it (kept for one release).
- `UNBROWSE_ARM_A=1` is the old node whole: every family asked, no confirming browse. The scratch node's `ARM_A=1`
  and `ARM_B=1`, and the matrix's `MATRIX_ARM=a|b`, run the two arms of the A/B.
- `UNBROWSE_LEARN_BY_EXAMPLE=0` learns by the classifier alone; `UNBROWSE_FILL_BODY=0` builds a call's request the
  old way.

### The runtime a page's code runs in: Node 25 or later

A route at rung 2 (a function cut from the site's script, a decoder of its answer, a stored value a program reads),
and a digest at rung 1 made over a constant of the page's script, run the page's code in the node's sandbox. The
sandbox holds that code only in a runtime that can be denied child processes, the network and its own SQLite: Node 25
or later (`sandbox::permits`; `SIGNING_PROGRAM` names one, else `node` on the path). On an older Node, or none, no
page's code is run at all: the learn says why (`sandbox::Unheld`: "this machine's JavaScript runtime can't be held to
the page's code (no child process, no network): running a page's code needs Node 25 or later", or that there is no
runtime), such a route's call falls to the browser or fails, and no answer is made up. Measured on the matrix with
Node 22: the three signed rows fall to the browser and `cipher-answer` is not learned; no row answers wrongly, and no
page's code runs (`docs/PERFORMANCE.md`).

---

## 2. `unbrowse-node` commands

### agent

| Command | What it does and prints |
|---|---|
| `agent new <name> [cap] [days]` | Makes an agent key derived from the root key, with a spending cap per epoch in USDC (default 5, `agent.key_cap`) and an expiry in days (default 30), and authorises it to pay on the chain (`authorizeAgent`, `chain::authorize`). Prints the key's setup once: the `claude mcp add … /mcp --header "Authorization: Bearer <token>"` line, and `export UNBROWSE_NODE=…` and `export UNBROWSE_AGENT_TOKEN=…` for any other agent or `unb`. If authorising fails it says the key works for free routes. The window's "New agent key" starts at 5 an epoch too |
| `agent token [index]` | Prints the token of a live agent key, alone on its line: `index`, else the key the node made itself. For a program that starts the node and talks to it as that agent (the SDKs' `Unbrowse.start()`); exits 3 while the node hasn't made its first key yet. Reads the root key as `unb connect` does |
| `agent cap <index> <usdc>` | Under Advanced: what an agent key may spend an epoch, above 0 (`agent_set_cap`). The key the node makes for itself starts at 5; the node keeps the owner's cap at every renewal and grants it on the chain at once. Needs the node running |

### chain

| Command | What it does and prints |
|---|---|
| `chain` | The chain the node runs on and why (`UNBROWSE_CHAIN` or the setting), its chain ID and RPC, and the deployment from its network file: Settlement, USDC, UNB, pool and block, or that Settlement isn't deployed. Reads no chain |
| `chain devnet` \| `chain arc-testnet` \| `chain arc-mainnet` | Sets the chain from the next start. Warns when `UNBROWSE_CHAIN` in this shell names another |
| `chain deploy --juror-stake <unb> --domain-deposit <usdc> --witness-fee <usdc> --minority-loss <share> [--pool <usdc> <unb>]` | On a live chain only: deploys Settlement, its route stakes, and the tokens and pool the network file doesn't name, signed and paid by the node's key (`chain::deploy_shared`). The four values are the ones the papers leave OPEN (owner), fixed for the deployment's life and each required, with no default: `fraud.juror_stake` (whole UNB), `domain.deposit` and `domain.witness_fee` (whole USDC; the deposit must cover five fees) and `domain.minority_loss` (a share above 0 and at most 1, in whole basis points); a missing or zero one is refused before anything is sent (`chain::OpenValues`). `--pool` seeds the stand-in pool from the deployer's own balance, required beside a network's own USDC. On Arc mainnet it refuses to deploy its own UNB, pool or USDC, or to seed a pool: `UNBROWSE_ARC_MAINNET_POOL` (and `_UNB`) name the existing ones (`chain::mainnet_guard`, §7). Prints the addresses, writes `~/.unbrowse/networks/<name>.json`, and prints the JSON to put in `unbrowse-node/app/networks/<name>.json`. The runbook is [OPERATIONS.md](OPERATIONS.md) |

### bounty

Bounties (spec §80, `Bounties.sol`): UNB staked on a route that doesn't exist yet, released only by the poster's
own passed paid call to a route a builder reports for it. Every command is **running node**: it sends a `bounty_*` owner
command (§6), and the node signs with its own key, paying the gas; nothing is written by hand. On a network whose
Settlement names no bounties (`LeanSettlement.bounties()` zero, the default deployment) each says so and sends nothing.

| Command | What it does and prints |
|---|---|
| `bounty post <intent…> <amount>` | Stakes `amount` UNB from the node's wallet on the intent (the words before it, `"index facebook"`), approving the bounties first when it must (`bounty_post`). The amount is a whole number of 1,000 UNB (`2000`, `20,000`); anything else is refused here, exit 2, before the node is asked. No fee, no deadline. Prints the stake's id, that each report must be answered within 30 epochs, and the transaction |
| `bounty report <bounty id> <route>` | Reports a route this node lists (its id, or an entry id `0x…` of the wallet's) against that stake, as the answer to its intent (`bounty_report`). Refused for a route not listed yet, a stake that isn't open, or a stake this wallet already holds a live report on. Prints the report's id |
| `bounty verify <bounty id> <report id>` | The owner's word to release its open stake on that live report (`bounty_verify`): the node's next passed paid call from the owner's wallet to the report's entry names the stake and the report in its receipt line, and the stake is released when that line is claimed (spec §84). Nothing is sent now. A body this node keeps is fetched and paid for again for that call, and the node claims the named line itself. Half goes to the builder (5% of the stake burned and 5% to the platform from that half); the rest stays the owner's stake on the route (`unstake_route` takes it off). Refused for a report that isn't live (a declined report never releases) |
| `bounty decline <bounty id> [report id]` | Declines the report named, or with none, every live report on the stake in one batch decline (`bounty_decline`): one transaction, free, final, public, and it stops those reports' silence burn |
| `bounty withdraw <bounty id>` | The first time asks to withdraw (`requestWithdraw`) and prints the epoch it can be done from (30 epochs on); run again then, it takes the UNB back. Refused while a report filed before the ask is unanswered by a batch decline, saying so; reports filed after the ask don't hold it |
| `bounty list [--mine] [--json]` | Every stake on the network, newest first (`--mine`: the owner's own), each with its amount, state, reports, silence deadline and withdrawal (`bounty_list`) |
| `bounty show <bounty id> [--json]` | One stake (`bounty_show`): `--json` prints the `BountyView` record |
| `bounty auto [on\|off]` | Whether the node takes the bounty steps for you (spec §88, `bounty_auto`), off until you turn it on: it reports a route it lists when your agent says the route does an open bounty's intent (skipping an intent whose open stakes all belong to posters with at least 3 declines that are at least 80% of the reports they answered); it releases your bounty when your agent makes a passed paid call to a reported entry and says its answer does the intent, and you allow it in the node's own question, once that call is claimed; it declines a report your agent says doesn't, on your yes too (only the agent the reply asked can answer, after its own call to that entry); it lists an unanswered report with 3 epochs of its window left in your agent's replies (`result.bounties.owed`, never as something to call) and the activity log; and at the window's last epoch it declines what is still unanswered, after trying any release your agent approved, so the stake never burns by silence. `off` stops all of it; the commands above work either way. With no argument it prints the state, which `bounty list` also prints first. The window's Settings has the same switch (Answer bounties for me) |

What the node asks its agent rides on a passed `unbrowse_do` or `unbrowse_call` result as `result.bounties`
(`BountyAsks`: `judge`, `release`, `owed`, `next`), and the agent answers with `unbrowse_judge`: `intent` with verdict
`right` or `wrong` for a route, or `bounty` and `report` for one of the owner's stakes (`unb judge <route> right
--bounty 4 --report 2`). Each is asked once: the node keeps what the agent said in
`~/.unbrowse/<chain>/bounty-auto-<wallet>.json`. On a network whose Settlement names no bounties the node does none of
this and says nothing.

### domain

| Command | What it does and prints |
|---|---|
| `domain prove-http <domain>` | **Running node:** a domain proof by HTTP witnesses (R4.15, `domain_prove_http`). Prints the file to serve at `https://<domain>/.well-known/unbrowse-escrow` (`wallet=0x…`, the node's wallet), whether the site serves it now, which wallet it serves or why it couldn't be read, and the request it would send with its deposit (`deposit_usdc`: USDC, `domain.deposit`, OPEN; 0 until the owner sets it). Sends nothing |
| `domain prove-http <domain> --send` | **Running node:** the same, then sends the request, paying the deposit, and prints its round id; refused while the site doesn't serve this wallet. The node's pass draws and settles the round |
| `domain status <domain>` | **Running node:** the domain's wallet and how it was proven (`dnssec`, `http` or `none`), when its escrow is released, the escrow and the backlog an HTTP proof never releases, whether a re-check is open, whether it is seasoned, and its open or binding round (`domain_status`), as JSON |
| `domain witness` | Whether the node is a domain witness (the `witness` setting, off until you turn it on) |
| `domain witness on` \| `domain witness off` | Turns it on or off from the next pass: off, the node takes itself off the witness list; answers it already gave keep their deposits until they settle or season |

### max-fetch

| Command | What it does and prints |
|---|---|
| `max-fetch` | The most the node pays to fetch one route another contributor lists (`max_fetch_usdc`, 0.05 USDC by default) |
| `max-fetch <usdc>` | Sets it, zero or more; at once. 0 uses only free routes and the node's own, which are always free to its own agents |

### auto-stake

| Command | What it does and prints |
|---|---|
| `auto-stake` | Earn from routes I use (`auto_stake_unb`, spec §74): the most UNB of the bond the node stakes on the routes its agents pay for or pick; off (0) by default |
| `auto-stake on <unb>`, `auto-stake <unb>` | Turns it on with that budget, above 0 (`earn_from_use`). `auto-stake on` with no budget is refused, naming the budget: it starts at 0 and the node never picks one (spec §76.1 item 3). Turning it on prints the risk first: a fraud proof on an entry the agents checked through can take that stake and mark the wallet. From the next epoch close the node stakes by paid use |
| `auto-stake off`, `auto-stake 0` | Turns it off: the stake comes off at the next close, and cools |

### network

| Command | What it does and prints |
|---|---|
| `network` | `off`, `on`, or `on, light`, with what each means |
| `network on` | Joins the peer network as soon as the running node sees it, once the terms are acknowledged |
| `network off` | Stays off the peer network from the next start; claims, staking and witness duties on the chain go on ([NETWORK.md §10](NETWORK.md#10-opting-out)) |
| `network light` \| `network full` | Light mode on or off from the next start: only asks the network, seeds no fetched body ([NETWORK.md §8](NETWORK.md#8-seeding-light-mode-and-the-dark-set)) |

### browser

The browser add-on ([guides/the-browser.md](guides/the-browser.md)). None of these needs the node running.

| Command | What it does and prints |
|---|---|
| `browser [status] [--json]` | `present`, `missing` or `installing`, the browser program and the Chromium in use, and whether the node fetches it when needed; `--json` prints `{state, program, chromium, fetch, missing}` |
| `browser install [--from <path>]` | Fetches what the browser lacks: the program, from the node's own release checked against its signature (or the program or package tarball at `<path>`), then Chrome for Testing when there's no Chromium. Prints each step |
| `browser remove [--chromium]` | Removes the program the node installed (`~/.unbrowse/addons/browser`), and with `--chromium` the Chrome for Testing it downloaded; says what stays |
| `browser fetch [on\|off]` | Whether the node fetches the browser itself the first time a goal needs it (`fetch_browser`, on by default) |
| `browser headless [on\|off]` | Whether the node's browser stays headless whatever a site does (`headless_only`, off by default). On, nothing opens a window, and a walk that would need one answers `how: browse` or says why it can't. `UNBROWSE_HEADLESS=1` or `0` overrides it |

### update and restart

| Command | What it does and prints |
|---|---|
| `update` | **Running node:** checks for a newer release on its channel now, whether or not updates are on, and restarts into it once no call is under way; prints the version ready, "up to date", or that the rollout is halted. With no node running it fetches and checks the release here, and the node runs it at its next start. A build from source refuses ([guides/updates.md](guides/updates.md)) |
| `update channel` | The channel the node updates on: the one the owner picked, or `auto` |
| `update channel stable\|canary\|auto` | Picks it; `auto` lets a hash of the node's identity place it |
| `restart` | **Running node:** restarts once no call is under way, into the newest release unpacked here, else the same one; settings read at start (the chain, the peer network) take effect. Says so when no node runs |

### agent-user

Agents as an OS user of their own, `unbrowse-agent` ([guides/agents-os-user.md](guides/agents-os-user.md)). `install`
and `remove` need the machine's admin: `sudo` on macOS and Linux (they ask for the owner's password), an Administrator
PowerShell on Windows.

| Command | What it does and prints |
|---|---|
| `agent-user install [--agent <index>] [--revoke-found] [--yes]` | Shows its steps and asks first (`--yes` doesn't). Makes the node's folder the owner's alone, a new agent key (or key `index`), the user with no password, no admin rights and a private home, its settings (`UNBROWSE_NODE`, `UNBROWSE_AGENT_TOKEN`) in that home, and on macOS and Linux a sudoers rule letting the owner run programs as it. Lists the owner's files that hold a live agent key's token; `--revoke-found` revokes those keys. Run again, it keeps the user and refreshes the rest |
| `agent-user run -- <program> [args…]` | Runs the program as `unbrowse-agent`, with its settings, and exits with its code |
| `agent-user status` | As `unbrowse-agent`, tries to list the node's folder and read each file in it; prints what it could and exits 1, else says it can read none |
| `agent-user remove [--yes]` | Removes the user, its home and its sudoers rule (and on Windows its kept password). Its agent key works until revoked |

### passphrase and confirm

The owner's yes on a node with no screen ([SECURITY.md](../SECURITY.md#the-owners-yes)). Both read from the terminal
itself (`/dev/tty`, the console on Windows), never stdin.

| Command | What it does and prints |
|---|---|
| `passphrase` | Sets the owner passphrase, 10 characters or more, typed twice; setting the first one takes the owner's yes (the dialog, or with no screen a code shown on the terminal and typed back), and changing it asks for the one set now. The node keeps only its scrypt hash, sealed with the root key, in `~/.unbrowse/owner.passphrase` |
| `confirm [--wait <seconds>]` | **Running node:** shows each question the node waits on the owner's yes for (the recovery phrase, a password, a key backup, a new key, an agent's cap, a wallet to link), and allows it with the owner passphrase typed there, or refuses it on Enter. With nothing waiting it waits two minutes for a question, or `--wait` |

### passkey

Website passkeys, on by default; see the node [README](../unbrowse-node/README.md#website-passkeys-on-by-default) for
the risk. Enrolling and using need the running node; the rest reads and writes the vault directly.

| Command | What it does and prints |
|---|---|
| `passkey on` \| `passkey off` | Turns passkeys on or off. `UNBROWSE_PASSKEYS=0` or `=1` wins over the setting |
| `passkey never <site>` \| `passkey allow <site>` | Never enrol or sign in with one on that site and its subdomains, or allow it again |
| `passkey list` | One line each: id, site, account, `auto` or `manual`, last used. Never the credential |
| `passkey import <export \| ->` | Passkeys from a Bitwarden JSON, a CXF file or KeePassXC `.passkey`, sealed in the vault; says to delete the export |
| `passkey remove <id>` | Deletes it from the node; delete it on the site's account page too |
| `passkey enrol <site> [--cdp <address>] [--wait <seconds>]` | **Running node.** Attaches an authenticator to the site's pages and waits (600 s by default) for the site's own "add a passkey" flow; prints `enrolled passkey <id> on <site> for <account>` |
| `passkey use <site> --cdp <address>` | **Running node.** Loads the site's passkeys into a browser the node doesn't run, while it runs |

### session

| Command | What it does and prints |
|---|---|
| `session list` | Each host the node holds a session for, and its cookie count |
| `session import <host>` | Copies the browser chosen in Settings' cookies for one host into the node's session and its browser profile (`import.rs`); prints the count and how many profiles took them |
| `session import <host> --from <file \| ->` | The same from a cookie file: a cookie extension's JSON, `cookies.txt`, a Playwright or Puppeteer storage state, a `Cookie:` header; says to delete the file |
| `session forget <host>` | Drops the host's session |

### reports

| Command | What it does and prints |
|---|---|
| `reports` | Bug reports on or off, and whether telemetry or `UNBROWSE_REPORTS` set it, what a report holds, and how to stop them |
| `reports on` \| `reports off` | Sets the choice in `~/.unbrowse/reports.json`: off stops a running node at once, on takes the next start. With no choice saved, reports are off. Reports are off whenever telemetry is |

### share

Automatic sharing ([SHARING.md §4](SHARING.md#4-automatic-sharing)).

| Command | What it does and prints |
|---|---|
| `share` \| `share status` | The mode, today's listings against the cap, what stops listing now, and each route's standing (`shared`, `not yet: used on 1 of 3 days, 2 of 5 runs`, `kept off by you` and so on). From the running node, or from the files when it isn't running |
| `share used` \| `share all` \| `share off` | Sets the mode; at once. `off` delists nothing |
| `share route <id> on\|off` | Shares one route (even before it has earned it) or keeps it off the network from now on; what is listed stays listed until delisted (R2.14a) |
| `share per-day <n>` | The most routes the node lists by itself in a day |
| `share delist` | **Running node.** Delists every route this node lists, each kept off until shared again |

### sign-in

| Command | What it does and prints |
|---|---|
| `sign-in` | **Running node.** Links a wallet of the owner's to the node, which is optional: the node joins the network with its own wallet (spec §86), and a linked wallet receives withdrawals and can pay for several nodes. Opens the website's sign-in (email or Google through Privy), waits up to 15 minutes for it, then says what linking does and shows which routes the node will share (the first listing waits for that) |
| `sign-in --wallet <address>` | **Running node.** Starts linking a wallet of the owner's own: prints the message that wallet signs (EIP-191, `personal_sign`, on any chain) and the nonce the node drew for it |
| `sign-in --wallet <address> --nonce <nonce> --signature <0x…>` | **Running node.** Links the wallet with what it signed, then the same as `sign-in` |

### telemetry

| Command | What it does and prints |
|---|---|
| `telemetry` | On or off, and whether `UNBROWSE_TELEMETRY` set it, what it sends, the install id, and how to stop it |
| `telemetry on` \| `telemetry off` | Sets the choice in `~/.unbrowse/telemetry.json`: off stops a running node at once, on takes the next start |

### terms

| Command | What it does and prints |
|---|---|
| `terms` | The terms version (`terms::TERMS_VERSION`), whether it is acknowledged, and whether the node joins the peer network |
| `terms show` | Prints the terms and the privacy policy this node carries |
| `terms accept` | Records the acknowledgement, which the node needs before it joins the network ([NETWORK.md §10](NETWORK.md#10-opting-out)). A running node sees it within a second |

### vault

Logins and cards, with no node running. What it prints is references and counts, never a secret; revealing a
password is the window's alone.

| Command | What it does and prints |
|---|---|
| `vault list` | `vault:<site>:<account>` and its kind for each login (with `vault:code:…` when it has a one-time code key), and `vault:card:<label>:<field>` for each card |
| `vault add <site> <account>` | A derived password, made from the root key and never stored |
| `vault add <site> <account> --stored` | A stored password, read from stdin |
| `vault remove <site> <account>` | Removes the login |
| `vault rotate <site> <account>` | A new derived password; the old one is gone, and the site isn't told |
| `vault code <site> <account>` | The one-time code key from stdin (`otpauth://` or the secret) |
| `vault import <export \| ->` | A browser's or password manager's export: passwords from a CSV or JSON, passkeys from a JSON that holds them. A login saved in an Android app comes in under the website whose `assetlinks.json` names the app, once the owner allows the app-to-site list the node shows (a site claims an app on its own). Prints counts and what it left out; says to delete the export |
| `vault card add <label>` | A card from stdin, one line each: number, expiry (MM/YY), name, and the security code before the name only while the vault keeps codes. Never from the command line |
| `vault card codes [on \| off]` | Whether the vault keeps cards' security codes, off by default. Card rules (PCI DSS) forbid keeping a code after a payment is authorised, even encrypted. Off, you type the code at each checkout; on (asks you first), a card added from then on keeps it and agents pay with it without you. Off forgets every kept code at once |
| `vault card approver [sdk \| dialog]` | Who approves a card payment an agent waits on. `dialog`, the default: the node's dialog on this screen, or the owner passphrase. `sdk` (asks you first, in the dialog, every time): a program holding the owner token approves one named payment with no dialog, for answering on another device such as the daemon hub's Telegram bot. Card payments only; every other owner question still opens the dialog. Any program running as you could then approve a waiting payment, so turn it on only on a machine where you trust what runs as you |
| `vault card limit <card> <site> <per payment> [per day]` | What agents may pay with a card on a site without asking; asks you first. A `<per payment>` of 0 takes the limit away |
| `vault card limits` | Each limit, and what went out today |
| `vault card remove <label>` | Removes the card |

### wallet

| Command | What it does and prints |
|---|---|
| `wallet [--copy]` | The node's address; the linked owner wallet or that it isn't linked; the network; the gas the address holds there (read with a 5 s bound) and, on a live chain when it's short of one write at twice the gas price, where to get gas. With no node running. `--copy` puts the address on the clipboard and says which tool did it |
| `wallet address [--copy]` | The address alone, to pipe |
| `wallet restore` | The root key from its words on stdin: 12 seed words, or an older node's 24 words. For a machine where no one opens the window. Run it with the node stopped. Prints `restored <address>` and where the old key was kept |
| `wallet export <file>` | An encrypted backup of this node's key (spec §76.1 item 1.4), under the passphrase read from the first line of stdin (10 characters or more): an Ethereum keystore file, which any wallet that imports one also opens. Never writes over a file; only its owner can read it |
| `wallet import <file>` | The key in that backup, on this machine or a new one, the passphrase on stdin. Run it with the node stopped. The key it replaces is kept beside the root key; sign in again after, since a sign-in names the key it was made for |
| `nodes` | One wallet owning several nodes (spec §76.1 item 1.7): the owner's wallet, its deposit, and every agent key it granted, this node's marked (`owner_nodes`). A granted key only pays: each node signs its listings with its own wallet's key (issue #184) |
| `nodes renew` | Renews the owner's wallet's grants to this node's keys in one step before they run out (`wallet_renew`, spec §76.2 item 3): opens the sign-in page in its renewal mode, which sends them all from the wallet, and prints the same calls as `cast send` lines. Each runs to its key's expiry, 30 days on; the node never asks for a grant without one. `nodes` says when one is due |
| `money` | The balance in dollars, what agents can spend, what starts the node ("Add $X to start"), each agent's daily limit and what it spent today, earnings, and the page that adds funds (`money`) |
| `earnings` | What the wallet earned, by where it came from (`earnings`): from your routes, serving and verifying, each with what is vesting, withdrawable, withdrawn, withheld into the bond, still to collect and held with frozen stake |
| `nodes grant` | The calls the owner's wallet sends so this node's agent keys pay from its deposit, one `authorizeAgent` each at the key's cap and expiry, as `cast send` lines (`wallet_grant`). The node can't send them: a grant is the wallet's own. Once the chain has them the node names the wallet as payer, from the next voucher epoch a key hasn't begun |

---

## 3. `unbrowse`, the installed command

`unbrowse-sdk/typescript/src/cli.ts`; the Python package installs the same.

| Command | What it does |
|---|---|
| `unbrowse app` | Opens the window, which starts the node when none is running |
| `unbrowse start` | `unbrowse-node`: runs the node without the window. It serves agents at once and stays off the peer network, saying so, until `unbrowse terms accept` |
| `unbrowse agent`, `auto-stake`, `chain`, `bounty`, `max-fetch`, `network`, `passkey`, `reports`, `restart`, `session`, `share`, `sign-in`, `telemetry`, `terms`, `update`, `vault`, `wallet` … | `unbrowse-node <the same>` (`NODE_COMMANDS`) |
| `unbrowse skill [dir]` | Puts the agent skill in `dir` (default `~/.claude/skills/unbrowse`). A global npm install does it by itself when Claude Code is there |
| `unbrowse where` | Where the programs are (`UNBROWSE_BIN`, the app, the platform package, or `PATH`) |
| `unbrowse <anything else>` | `unb <the same>` (§4) |

---

## 4. `unb`, the agents' shell client

`unb` talks to the node's agent API with an agent's token: `UNBROWSE_AGENT_TOKEN`, and `UNBROWSE_NODE` for the node
(default `http://127.0.0.1:7788`). Before it sends the token, it asks the node to prove it is the node the token is for
(`GET /v1/node/proof`), so a process that took the port never sees the token. It prints the node's JSON reply, and
exits 1 when the reply has an `error`.

| Command | Sends |
|---|---|
| `unb do <goal words…> [--url <page>] [name=value …]` | `POST /v1/do` |
| `unb search [words]` | `GET /v1/routes?q=` |
| `unb call <route id> [name=value …]` | `POST /v1/routes/{id}/call` |
| `unb browse <command…> [--site <site>] [--goal <words>]` | `POST /v1/browse` |
| `unb open <unbrowse://link>` | `GET /v1/open?q=` |
| `unb logins` | `GET /v1/logins` |
| `unb whoami` | `GET /v1/whoami` |
| `unb judge <route id> <right\|wrong> [--url <page>] [--why <text>] [--what <words>] [--fields <path,…>] [--writes\|--reads]` | `POST /v1/routes/{id}/judge` (`--writes`: calling it changes the site, so it is held as a write, R1.25; `--reads` takes that back) |
| `unb report <kind> <summary…> --expected <what> --got <what> [--route <id>] [--goal <words>] [--url <page>] [--tool <tool>] [--error <text>]` | `POST /v1/report` |
| `unb connect [agent index]` | Derives agent `index`'s token (default 0) from the root key, checks the agent is live on the node, and runs `claude mcp add --scope user --transport http unbrowse <node>/mcp` with it, so the token never passes through a terminal |

An older script's `--pays-usd` is read past: the node pays a route's fee itself, up to the owner's per-fetch maximum.

`unb browse` takes the page-driving commands only (`app/src/browse.rs` `COMMANDS`): `open`, `goto`, `snapshot`,
`click`, `dblclick`, `fill`, `type`, `press`, `select`, `check`, `uncheck`, `hover`, `focus`, `scroll`,
`scrollintoview`, `upload`, `get`, `is`, `find`, `wait`, `back`, `forward`, `reload`, `eval`, `screenshot`, `close`,
and `ask_owner <what you need> [--timeout <seconds>]`; none picks another browser, profile or session. A vault value
goes in by reference: `fill <ref> vault:<site>:<account>`, `vault:code:<site>:<account>` for its one-time code,
`vault:new:<site>:<account>` for a fresh derived password, `vault:card:<label>:<field>` for a card.

The same surface is a library: `Unbrowse` (also `UnbrowseNode`) in the `unbrowse` package for TypeScript and Python
has `do`, `call`, `search`, `browser()`, `logins`, `cards`, `whoami`, `judge` and `report`, reads the same two variables, and is tested
against the same `agent-api.json` ([unbrowse-sdk/README.md](../unbrowse-sdk/README.md)).

---

## 5. The agent API and MCP tools

On `127.0.0.1` only, each request with an agent's token as `Authorization: Bearer`. Each primitive is one entry in
`PRIMITIVES` (`app/src/api.rs`); the HTTP route and the MCP tool are both made from it and run the same code, and
[`agent-api.json`](../unbrowse-node/agent-api.json) is written from that list
(`UNBROWSE_WRITE_AGENT_API=1 cargo test -p unbrowse-node-app the_agent_api_manifest_is_current`). The tests of `unb`
and both SDKs read that file, so a primitive added fails them until each surface has it.

| HTTP | MCP tool | `unb` | What it does |
|---|---|---|---|
| `POST /v1/do` `{goal, url?, inputs?, session?, browser?}` | `unbrowse_do` | `do` | Calls the route for the goal; else tries other contributors' listings for the page's site; else walks the page and learns one; else opens it for the agent to drive. The reply's `how` is `called`, `network`, `learned` or `browse`. `browser` (`auto`, `if_present`, `never`) says whether it may use the browser; a goal that needs one it can't use answers 422 `browser_missing` ([guides/the-browser.md](guides/the-browser.md#3-browser_missing)) |
| `POST /v1/browse` `{do, site?, goal?, session?}` | `unbrowse_browse` | `browse` | Drives the node's browser by hand, learning from each step. `["ask_owner", "<what>"]` hands the page to the owner and waits (5 minutes, `--timeout` up to 1800 s). Each session (the MCP client's, else `session`) has its own tab in a site's browser |
| `POST /v1/challenge` `{action, url?, site?, session?, x?, y?, to_x?, to_y?, text?, key?, ms?}` | `unbrowse_challenge` | `challenge` | A page that asks for a person, shown as a picture (`image`: a path the node wrote, at `w`×`h` CSS pixels) with its `text` and `asks`. `look` shows it; `click`, `drag`, `type`, `press`, `wait` and `done` take one step and answer the page again. The agent's own model reads the picture; `asks` is the page's own answer |
| `GET /v1/routes?q=` | `unbrowse_search` | `search` | This node's routes and other nodes' for the query, ranked together; a network route is `remote: true` with its fee, `over_max` when over the per-fetch maximum, `site_policy` when its site's own policy refuses it (delisted, or under the site's fee floor, R4.17), and `checked` when more than one owner answered |
| `POST /v1/routes/{id}/call` `{inputs}` | `unbrowse_call` | `call` | Calls a route, or another contributor's entry by id, with inputs |
| `GET /v1/logins` | `unbrowse_logins` | `logins` | The vault's logins and cards, by reference only |
| `GET /v1/whoami` | `unbrowse_whoami` | `whoami` | The agent's identity |
| `GET /v1/verify` | `unbrowse_verify_candidates` | `verify-candidates` | With Earn from routes I use on: listed routes ranked by expected pool take per UNB over the next window, less one check, each with its entries |
| `POST /v1/verify` `{route, entry, amount}` | `unbrowse_verify` | `verify` | Stakes `amount` UNB of the owner's bond on a route and checks it through the entry the agent picks, within the budget and the check budget an epoch; 0 takes it off |
| `POST /v1/routes/{id}/judge` `{verdict, url?, why?, what?, fields?}` | `unbrowse_judge` | `judge` | What the agent saw in a route's answer, kept on the route (`judged`): `wrong` with `url` and `why` sets it aside for that page, so `do` learns the page afresh or opens it for hands (and a learn that finds the same call opens it); `what` renames it, except a route listed on the network; `fields` become its default fields, never chosen again by the node; `right` with `url` takes back a wrong. A learn of the same call keeps all of it. Each judgment is in the owner's activity |
| `POST /v1/report` `{kind, summary, expected, got, route_id?, goal?, url?, tool?, error?}` | `unbrowse_report` | `report` | Reports a problem with Unbrowse itself (`kind`: `wrong_data`, `false_success`, `failed`, `slow`, `confusing`, `other`). The node scrubs it, adds the route's shape and the agent's last error, and sends it to the relay, which files it as a public issue on unbrowse-ai/unbrowse (`app/src/report.rs`; the root README's [Bug reports](../README.md#bug-reports)). The reply's `report` is `sent`, `queued`, `already_sent`, `limited`, `off` or `refused`, with what was scrubbed and the report as filed |

MCP is `POST /mcp`, Streamable HTTP, JSON-RPC: `initialize`, `ping`, `tools/list` (the primitives above) and
`tools/call`.

Four routes are not primitives:

| Route | What it is |
|---|---|
| `GET /v1/health` | Whether the node is alive and whether it is ready: `{alive, ready, checks}`, each of `chain`, `settlement`, `keys`, `identity` and `network` with `ok` and a line saying what it is or why not (`health.rs`). Always 200 while the node answers; `ready` is every check ok. The node joins the peer network, where it announces and serves, only once its chain, Settlement and key are ready. No token needed |
| `GET /v1/node/proof?challenge=<32 bytes, hex>` | The node proving it is the node a client means: the owner's key signs the challenge with the port, and each live agent's token answers it. No token needed |
| `POST /v1/remote/receipt` | A payer's node sends a passed line for a body this node served, to keep and claim (`network::accept_receipt`) |
| `POST /v1/remote/call/{id}` | Retired: answers an older node with the reason. A caller fetches the body and runs it itself now |

Every request must name this node's own host and port (`own_host_only`).

---

## 6. Owner commands

The window and the SDK's owner client send these as `POST /owner/<cmd>` (the route `/owner/{cmd}`) with a JSON body, using the
owner's token from `~/.unbrowse/owner.token`, minted fresh on every node start (`main.rs` `owner`). `GET /owner/events`
is a server-sent event stream of what happens on the node; `GET /owner/frame?walk=` is a walk's latest picture, as a
JPEG. An unknown command is refused.

Some run only on the owner's yes, asked by the node itself whoever sends them: `wallet_phrase`, `vault_reveal`,
`wallet_export`, `wallet_restore`, `wallet_import`, `agent_set_cap`, `agent_create`, `link_wallet`, `wallet_send`, and `save_settings`
when it raises `max_fetch_usdc` or `check_budget_usdc` (`commands::asks_the_owner`). A withdrawal to a linked wallet
the node didn't seal asks too (SECURITY.md, "Linking a wallet"). The node opens a
dialog, or on a node with no screen waits on the owner passphrase (`confirm`).

| Command | Body | What it does |
|---|---|---|
| `identity` | | The node's address, and whether its key was just created |
| `link_status` | | The linked owner, and whether a sign-in is waited on |
| `link_message` | `{owner}` | The message the owner's own wallet signs to sign in, and the nonce the node drew |
| `link_wallet` | `{owner, nonce, signature}` | Signs the owner in with what their wallet signed |
| `link_start` | | Opens the `/link` page in the owner's browser, to link a wallet (optional) ([ONBOARDING.md §2](ONBOARDING.md#2-linking-a-wallet-optional)) |
| `unlink` | | Forgets the owner's signature. The wallet's grants to this node's keys stay on the chain until they run out or the wallet revokes them: only the wallet can |
| `money` | | The Money screen: `balance`, `available_to_spend`, `needed_to_start` (the smallest top-up that starts the node: registration, deposit floor and network fees, less what it holds), `add_funds_url` (`{site}/fund/#node=…&chain=…&min=…&nonce=…`), `payments` (`test`, `open`, `not_open`, `offline`, `starting`), `parts`, each agent's `daily_limit`, `spent_today` and `pays_from`, and `earnings` (`available`, `on_hold` in USDC, `security_hold` in UNB). Every sum a decimal string |
| `add_funds` | | Opens the page that adds funds in the owner's browser; answers `url` and `opened` |
| `funding` | | On a live chain: what the key lacks for gas, what its identity needs once (`identity_usdc`), its deposit and what to send (`fund_usdc`), and Arc's CCTP and Gateway contracts for USDC from another chain (`other_chains`) |
| `share_status` | | What `share` prints, as JSON (`autolist::view`) |
| `share_route` | `{id, on}` | One route shared or kept off; turning it off delists nothing (R2.14a) |
| `delist_all` | | Delists every route this node lists |
| `node_info` | | Name, version, API port, whether a dev build |
| `sites` | | Sites the node has a browser profile or session for |
| `sessions` | | Hosts with a session, and cookie counts |
| `forget_session` | `{host}` | Drops a host's session |
| `settings` | | The settings |
| `save_settings` | `{settings}` | Saves them |
| `routes` | | Every route |
| `delete_route` | `{id}` | Deletes one |
| `call_route` | `{id, inputs?}` | Calls a route as the owner |
| `activity` | `{limit?}` | The newest activity lines |
| `agents_list` | | Agent keys |
| `agent_create` | `{name, cap_usdc, days}` | Makes and authorises an agent key; `cap_usdc` is the most it spends a day, in USDC (`cap_unb`, its old name, is still taken) |
| `agent_revoke` | `{index}` | Revokes one on the chain |
| `vault_list` | | Logins, by reference |
| `vault_add` | `{site, account, kind, password?}` | Adds a login |
| `vault_remove` | `{site, account}` | Removes one |
| `vault_reveal` | `{site, account}` | A stored login's password, for the window only |
| `vault_rotate` | `{site, account}` | A new derived password |
| `vault_code` | `{site, account, key}` | A one-time code key |
| `vault_import` | `{csv}` | An export's text |
| `passkeys` | | Whether passkeys are on, the never list, and the passkeys |
| `passkey_never` | `{site, never?}` | Never, or allowed again |
| `passkey_remove` | `{id}` | Deletes one |
| `passkey_enrol` | `{site, cdp?, minutes?}` | Arms enrolment for `minutes` (10 by default) |
| `passkey_use` | `{site, cdp}` | Loads a site's passkeys into another browser |
| `wallet_phrase` | | The recovery phrase: 12 seed words, which open this node's wallet in any wallet app, or an older node's 24 words, which bring back this node only |
| `confirmations` | | The questions a node with no screen waits on the owner's yes for: `id`, `question`, `seconds_left` |
| `confirm` | `{id, passphrase}` | Allows a waiting question with the owner passphrase, or refuses it with none; 3 wrong refuse it, 5 wrong in a row lock all for 15 minutes. `unbrowse-node confirm` sends it from the terminal |
| `wallet_export` | `passphrase` | An encrypted backup of the node's key (`address`, `backup`: keystore JSON) |
| `wallet_import` | `backup`, `passphrase` | Restores the key the backup holds, keeping the one it replaces |
| `earn_from_use` | `on`, `budget_unb` | Earn from routes I use: on with a budget above 0, or off; on without one is refused by name |
| `agent_set_cap` | `index`, `cap_usdc` | An agent key's cap an epoch, kept at renewal |
| `wallet_grant` | | What the owner's wallet sends so this node's keys pay from its deposit |
| `wallet_send` | `{to, amount}` | Sends USDC from the node's address to `to`, on the owner's yes: the way on for a withdrawal or earnings paid to the node with no linked wallet, which the top-up leaves out of the deposit. Where USDC is the gas, keeps what a full claim batch needs |
| `owner_nodes` | | The owner's wallet, its deposit, every key it granted, and `renew_by` when a grant runs out within a week |
| `wallet_renew` | | Renews the wallet's grants in one step: the page's url, whether it opened, and the calls |
| `earnings` | | Earnings by source: `routes`, `serving`, `verifying`, each `earned`, `vesting`, `withdrawable`, `withdrawn`, `to_bond`, `uncollected`, `held`; and the wallet's `vesting` and `withdrawable` |
| `collect_earnings` | | Collects every route pool with something to collect; the transactions |
| `wallet_restore` | `{words}` | Restores the root key from them |
| `chain_status` | | Whether the chain is up, its error, RPC, network and deployment |
| `wallet` | | Balances, deposit, bond, vesting |
| `faucet` | `{amount}` | Mints test tokens: only the token's owner, so a devnet's |
| `deposit` | `{amount}` | Deposits Settlement USDC |
| `request_withdraw` | `{amount}` | Asks to withdraw; it waits 2 epochs |
| `withdraw` | | Withdraws what is due |
| `withdraw_vested` | | Withdraws vested earnings |
| `stake_route` | `{id, amount}` | Stakes UNB on any route: its own UNB out of the bond first, the rest a top-up from the wallet. The bond is exactly this stake (spec §85); it earns from the route's pool from the epoch after this node checks it, and keeps earning until it is taken off (spec §91). The node's verifier checks the routes it stakes on |
| `unstake_route` | `{id, amount}` | Takes stake off a route at once; it cools for 30 epochs, still reachable by a fraud proof about the route |
| `release_route` | `{id}` | Frees stake that has cooled |
| `check_route` | `{id}` | Checks a staked route now: a paid fetch of another identity's entry, claimed by this node at once |
| `collect_pool` | `{id}` | Collects what the stake on a route earned; it vests, or is burned while the wallet is marked |
| `backing` | | The routes and entries this wallet backs with stake, which the node staked by its agents' use or pick, the budget, and the risk |
| `fraud_commit` | `{proof}` | Commits to a fraud proof (two listings one key signed for one route and version, with different bodies); answers the case's pair id |
| `fraud_reveal` | `{proof}` | Reveals it from the next epoch: convicts the signer and freezes its route's backers for the 7-epoch vote |
| `register_backers` | `{id}` | Freezes every backer of a route an open proof reaches |
| `fraud_close` | `{pair, id}` | Closes a case after its vote and settles the route's frozen backers |
| `mark_broken` | `{id, version}` | Marks a version of this node's route broken, sparing backers of a later proof on it |
| `vote_commit` | `{pair, accidental}` | A juror's committed vote; answers the salt |
| `vote_reveal` | `{pair, accidental, salt}` | Reveals it in the vote's last epoch |

After `fraud_commit` and `vote_commit` the node needs no more commands: each pass (`chain::cases_pass`) reveals the proof
once its delay is over, registers the route's backers while the vote runs, closes the case and settles the backers, and
reveals the vote in its one epoch. It keeps what those steps need in `court.json`, written before the transaction is sent.
It also settles this wallet's own frozen stake once a vote is over, closing the case if nobody has. The commands above
stay for doing a step by hand, and `fraud_close` can be called again to take up backers it couldn't settle.
| `unbond` | | Frees route stake that has cooled and withdraws the wallet's own UNB out of the bond, with no second wait |
| `domain_prove_http` | `{domain, send}` | The file to serve for an HTTP domain proof, whether the site serves it, the deposit; with `send`, the request is sent and tracked (R4.15) |
| `domain_status` | `{domain}` | Who a domain's wallet is and how it was proven, its escrow and backlog, any re-check, whether it is seasoned, and its round |
| `advance_day` | | Devnet only: mines an epoch of blocks, its clock moving with them |
| `list_route` | `{id}` | Lists a route ([SHARING.md §2](SHARING.md#2-signed-listings-under-posted-roots)) |
| `set_pricing` | `{fee, auto, floor, ceiling}` | The node's fee, and auto pricing |
| `delist_route` | `{id}` | Delists one, and keeps it off |
| `hold_route` | `{id, on}` | Holds or releases a route on chain |
| `routes_on_chain` | | Each route's listing, fee, hold and this node's stake as the chain has them |
| `agents_spend` | | Each agent's spend this epoch against its cap |
| `claim_now` | | Claims every line at once, the lines it holds as a watchtower for other payers included |
| `board` | | The leaderboard |
| `bounty_post` | `{intent, amount}` | Stakes UNB (a whole number of 1,000) on an intent no route answers yet; answers a `BountyDone` with the stake's id |
| `bounty_report` | `{id, route}` | Reports a route this node lists, or an entry id of the wallet's, for a stake's intent |
| `bounty_verify` | `{id, report}` | Releases one of the owner's open stakes on the report named, with the owner's own claimed, passed paid call to its entry |
| `bounty_decline` | `{id, report?}` | Declines through one report (it and every one before it), or every report counted |
| `bounty_withdraw` | `{id}` | Asks to withdraw an open stake, or takes it back once the 30 epochs have passed and no counted report is undeclined |
| `bounty_list` | `{mine?}` | Every stake as a `BountyView`: amount, state, reports, `silence_deadline`, `burnable`, `withdraw` (`none`, `waiting`, `blocked`, `ready`, `closed`) and `exit_at` |
| `bounty_show` | `{id}` | One `BountyView` |
| `bounty_auto` | `{on?}` | Whether the node takes the bounty steps for the owner (spec §88): `on` sets it, null reads it; answers `{on}` |
| `hands` | | Pages the owner can take |
| `hands_watch` | `{site}` | Starts the live picture of a site's page |
| `hands_stop` | | Stops it |
| `hands_input` | `{site, …}` | A click or key on the page |
| `hands_give_back` | `{site, done?}` | Gives the page back: done, or can't do it |
| `browsers` | | The browsers found and the one in use |
| `choose_browser` | `{path}` | Picks one |
| `download_browser` | | Fetches what the browser lacks: the program from the node's release, and Chrome for Testing when there's no Chromium |
| `import_session` | `{host}` | `session import <host>` |
| `update_status` | | The running and newest versions, the channel, and any halt |
| `update_now` | | `update`: checks now and restarts into a newer release |
| `restart` | | `restart` |

---

## 7. Environment variables

Read by the node and `unb` at run time. Settings live in `~/.unbrowse/settings.json`; a variable wins over its
setting where both exist.

| Variable | What it does |
|---|---|
| `UNBROWSE_HOME` | Where the node keeps everything, instead of `~/.unbrowse`. A dev build (or a Linux node keeping its key in a file) in any other folder makes a root key of its own; only `~/.unbrowse` takes over the Keychain's |
| `UNBROWSE_ROOT_KEY_FILE` | `1` has a release build in a folder of its own (`UNBROWSE_HOME`) keep its root key in `<home>/root.key`, readable by its user alone, instead of the system's keystore. Unset, a release build's key is in the keystore, under an account of that folder's own (never the one `~/.unbrowse` uses), unless `<home>/root.key` is already there, which is always the key; a dev build's is always a file |
| `UNBROWSE_DOOR_PASS` | `1` lets the node run a refusal page's own scripts in its sandbox to earn the cookie a browser would, on a walk and on a call. Off by default: the page is a site's code, and the sandbox it runs in is not an isolate |
| `UNBROWSE_CHAIN` | The chain, over the `chain` setting: `devnet`, `arc-testnet`, `arc-mainnet` |
| `UNBROWSE_RPC` | A live network's RPC, instead of the one `app/src/arc.rs` names |
| `UNBROWSE_<NETWORK>_<USDC\|UNB\|POOL>` | A token or pool for `chain deploy` to build on, over the network file's `existing` (`UNBROWSE_ARC_MAINNET_UNB` names mainnet's UNB, which the repository's `arc-mainnet.json` doesn't; `chain::network_file`) |
| `UNBROWSE_SITE` | The site tried first for sign-in, its relay and the linked owner's events (`https://…`, no path) |
| `UNBROWSE_DEVNET_PORT` | The devnet's Anvil port (8546) |
| `UNBROWSE_DEVNET_FORK` | What a new devnet forks: `arc-testnet` by default, another network's name, or `none` |
| `UNBROWSE_DEVNET_USDC_DECIMALS` | A new devnet's test USDC decimals (18 by default; 6 counts as Arc's does) |
| `UNBROWSE_DEVNET_EPOCH_SLOTS` | Slots in an epoch of the devnet's Anvil as the node starts it (0 by default, so each block is final as it is made, as Arc's are; more puts the finalized block two epochs behind the head, for tests of reorgs) |
| `UNBROWSE_NETWORK_DIR` | The folder of node ads, instead of `~/.unbrowse-network` |
| `UNBROWSE_PEER_PORT` | The peer port, instead of the saved one ([NETWORK.md §9](NETWORK.md#9-being-reached-nat-relays-addresses-the-peer-port)) |
| `UNBROWSE_ANNOUNCE` | Comma-separated multiaddrs the node is reached at, published first |
| `UNBROWSE_PASSKEYS` | `0` or `1`, over the passkeys setting |
| `UNBROWSE_TELEMETRY` | `0` or `1`, over the telemetry file; a dev build sends only with `1` |
| `UNBROWSE_TELEMETRY_URL` | Where telemetry goes |
| `UNBROWSE_REPORTS` | `0` or `1`, over `reports.json`; reports are off whenever telemetry is, and a dev build sends only with `1` |
| `UNBROWSE_REPORTS_URL` | Where bug reports go (the relay's `/v1/reports`) |
| `UNBROWSE_REGISTRY` | The npm registry updates are read from (`https://registry.npmjs.org`) |
| `UNBROWSE_BROWSER` | The browser program to browse with, when it is there (else the one beside the node, else the one `browser install` put in `~/.unbrowse/addons/browser`) |
| `UNBROWSE_SYSTEM_BROWSERS` | `0` keeps the node off the browsers installed here: only the Chrome for Testing it downloaded |
| `UNBROWSE_PORT` | The port the agent API listens on, over the `api_port` setting (a second node on one machine; a node an SDK starts) |
| `UNBROWSE_CDP` | A DevTools address for walks to use instead of launching a browser |
| `UNBROWSE_NODE`, `UNBROWSE_AGENT_TOKEN` | `unb`'s node and agent token (§4) |
| `UNBROWSE_WRITE_AGENT_API` | `1` makes the manifest test rewrite `agent-api.json` |
| `TYPESAFE_API_KEY`, `TYPESAFE_API_BASE`, `TYPESAFE_MODEL` | The key, endpoint and model of the decision model the learner may ask (`learn.rs` `clef`, `crates/learn/src/judge.rs`); else the Keychain item `network.unbrowse.clef` |
| `UNBROWSE_WALK`, `UNBROWSE_URL`, `UNBROWSE_GOAL` | A test: learn from a recorded walk log (`learn.rs`) |
| `UNBROWSE_MINT_DEBUG`, `UNBROWSE_TLS_DEBUG`, `UNBROWSE_WIRE_DEBUG` | Debug output from the mint, the TLS stack and the wire (`crates/learn`) |
| `UNBROWSE_ALPS_OLD` | Sends ALPS under its old codepoint (`crates/learn/src/http.rs`) |

`unbrowse` reads `UNBROWSE_APP` and `UNBROWSE_BIN` to find the app and the programs (§3).

---

## 8. Build flags

Read with `option_env!` when the node is built (`app/src/build_config.rs`, `update.rs`). A plain `cargo build` sets
none of them. The release workflow passes the first three from the repository variables of the same name; an empty
value counts as unset, and a value the node wouldn't take fails the build.

| Flag | What it sets | Unset |
|---|---|---|
| `UNBROWSE_DEFAULT_CHAIN` | the chain a fresh install runs on | `devnet` |
| `UNBROWSE_SITE` | the site tried first, after `UNBROWSE_SITE` at run time | `https://unbrowse.ai`, then `https://unbrowse.si` |
| `UNBROWSE_SHARE_DEFAULT` | the sharing mode a fresh install starts in: `used`, `all`, `off` | `used` |
| `UNBROWSE_RELEASE` | a release build: it updates itself and holds peers to the network's `min_version` | a dev build: neither |

They are defaults only: a settings file the owner already has keeps what it says. How a release sets them is
[OPERATIONS.md](OPERATIONS.md).

**Cargo features** (`unbrowse-node/app/Cargo.toml`), off by default:

| Feature | What it adds |
|---|---|
| `antithesis` | the Antithesis SDK's assertions at the places the harness can't see from outside (`app/src/antithesis.rs`, `crates/net/src/antithesis.rs`); without it each assertion is nothing |
| `antithesis-coverage` | the above, and the coverage runtime the harness's sanitizer-coverage build links against (`antithesis/Dockerfile`) |

---

## 9. How this list was made

The lists above were read from the code, then checked against it with a script that pulls each surface out of the
source and fails if this page doesn't name it:

| Surface | Read from |
|---|---|
| top-level commands | the `Some("<command>")` checks in `main()` before the node starts |
| subcommands | every `usage: unbrowse-node …` line in `main.rs`, `telemetry.rs` and `report.rs`, `WALLET_USAGE`, and `chain::names` |
| owner commands | the match arms of `pub async fn owner` in `main.rs` |
| agent API | `agent-api.json`, and every `.route("…")` in `api.rs` |
| `unb` | the `Some("<command>")` arms in `bin/unb.rs` |
| environment | every `env::var("…")`, `var_os("…")` and `env("…")` in `app/src` and `crates/*/src` |
| build flags and features | every `option_env!("…")`, and the `[features]` table of `app/Cargo.toml` |

It found 187 names, every one on this page. The script was kept outside the repository; the same reading by hand is:

```bash
cd unbrowse-node/app/src
grep -o 'Some("[a-z-]*")' main.rs | sort -u          # commands, with the match arms of each *_cli
grep -o '"usage: unbrowse-node[^"]*"' main.rs         # every usage line
sed -n '/pub async fn owner(/,/OwnerError::Unknown/p' main.rs | grep -o '^        "[a-z_]*"'
grep -o '\.route("[^"]*"' api.rs; cat ../../agent-api.json
grep -rhoE '(env::var|var_os|env)\("[A-Z_0-9]+"' . ../../crates | sort -u
grep -rhoE 'option_env!\("[A-Z_]+"' . | sort -u
```

The commands in §2 were run against a scratch `UNBROWSE_HOME` on the devnet, and their output read back into the
descriptions.
