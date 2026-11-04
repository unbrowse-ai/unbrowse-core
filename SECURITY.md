# Security

The node holds an owner's root key, their logins and their sessions, and it pays for calls. A flaw here costs people
money or accounts, so please report it privately.

## Reporting

Use GitHub's private reporting: the repository's **Security** tab, then **Report a vulnerability**. Don't open a
public issue, pull request or discussion for it.

Say what you found, how to reproduce it, and what an attacker gets. You'll get a reply within three working days and
updates as it's fixed. Tell us how you'd like to be credited.

## How the node keeps secrets

The node acts for agents with the owner's logins, sessions and money, so an agent that is fooled by a page must
have nothing to give away. We follow the design Meta published for Muse, its personal agent [1]: secrets live in a
store apart from the agent, the agent holds references to them, and the real value goes in only where it is used and
only for the place it belongs to. The node runs on the owner's machine, not in a cloud VM, so some of Muse's parts
have a different shape here, and a few don't apply. Each rule below names what holds it in the code.

| Muse [1] | The node |
|---|---|
| **Credential surrogation.** Credentials go straight to `authd`, out of the agent's reach; the agent sees surrogates, and real values go in at the boundary. | Stored passwords live beside the root key (`vault::Keep`): in the system's keystore (the Keychain, Credential Manager, the Secret Service), or, on a node that keeps its root key in a file (a Linux machine with no desktop session, a dev build), sealed under that key in `vault.sealed.json` with XChaCha20-Poly1305, bound to their login (`app/src/vault.rs`). Derived passwords aren't stored at all (`crates/core/src/derive.rs`). Imports, from the window or a shell, report counts and references, never a value. Agents get `vault:<site>:<account>` references (`GET /v1/logins`, or the `unbrowse_logins` tool on MCP) and never a value. The node types the password itself (`browse::fill_from_vault`), and a route keeps the reference as its secret input, so later calls sign in from the vault (`vault::fill_inputs`). |
| **Injected at the point of need, for the right destination.** | A login goes only into a field whose page **and own frame** are on its site. The browser reads the origin of the field's own document at the moment it types, so another site's frame inside the right page gets nothing (`interaction::fill`, `on_site`). A route sends a login only to its own site. |
| **The agent never sees what it could be talked into handing over.** | Whatever the browser says back (a snapshot, a field's value, a script's answer) has every value the node typed replaced by its reference (`browse::unsaid`), as itself and as an address, markup, a JSON string or base64 carry it. The document a secret went into runs no agent script for as long as the agent is on it (`browse::holds_a_secret`), whatever the page does to its fields: a "show password" button turns the field into a text field with the value still in it. Only a new document lets scripts back. Walk records, routes and the activity log keep references only. |
| **When a person must act, the agent hands over and gets back a result, not the secret.** | A page only the owner can pass goes to them: the agent asks (`ask_owner`) and the window shows the page live; the owner clicks and types on its picture (`app/src/hands.rs`, owner commands only). What they type into a password or code field leaves the walk record before the form sends it and is said as `[typed by the owner]` to the agent (`browse::owner_typed`, `browse::unsaid`); the page runs no agent script while it may hold it. The learner's flow is cut at both ends of the owner's turn, so a sign-in by hand never becomes a route. |
| **One-time passcodes, reset links and magic links are filtered from what the agent reads.** | Codes are filled by reference: `vault:code:<site>:<account>`. The vault keeps the key the site gave for two-step sign-in (`vault code`, or the TOTP column of an imported export), and the node makes the RFC 6238 code when it types it (`crates/core/src/code.rs`). The agent signs in with both steps and holds neither the key nor a code, and the page a code went into runs no agent script. Muse filters codes out of email with fixed rules and a classifier. We don't mask number-shaped text in pages: a price or an order number reads the same as a code, and a false positive costs more than a rare miss. |
| **Sentinel: limits are capabilities, not chat.** | Each agent key has a spending cap and an expiry (`app/src/agents.rs`), enforced before signing and again by the contract. No call waits for the owner: the node pays another contributor's route fee itself, and never more for one fetch than the owner's maximum (`max_fetch_usdc`, `app/src/api/call.rs` `call_entry`), read from the chain at the moment it would pay. Nothing an agent says changes either limit. The owner can pause the node or revoke a key. |
| **Purchases: the exact details are approved each time; cards are single-use.** | Cards are kept beside the root key, as passwords are (`vault::Keep`: the system's keystore, or sealed in `vault.sealed.json`); the index `cards.json` holds a card's label and last four digits only. Only the owner adds one (`unbrowse-node vault card add`, from stdin). Agents fill `vault:card:<label>:<field>` and the node types the value itself (`browse::fill_card`). **Every checkout asks the owner** in the window, showing the card and the site it goes to (`api/browse.rs` `approve_checkout`, `hands::Pay`): the window shows the page live, and the owner reads the amount there, since the node can't read what a checkout costs. One approval covers that card on that page's site for 10 minutes (`browse::CARD_GRANT_SECS`), held in memory only. A card goes only into a field whose page came over https and whose own frame is on the page's site, so a frame from another site inside the checkout gets nothing. A route may keep a card's reference as a secret input; **every call of it asks the owner**, showing the card, the site, what the route does and the values it sends (`api/call.rs` `approve_route_payment`), and the card goes only to the route's own site, encrypted (`vault::fill_inputs`). A route the owner runs from the window (`call_route`) never fills a card: only an agent's call, which waits for the owner, does. The number, the code and the expiry are said as their reference in anything the browser returns to an agent (the number in groups of four too), and the page runs no agent script while the agent is on it. **Open:** cards are the owner's real cards, not single-use ones; a month, a year or a name filled alone is written as itself in the walk record, since naming it would rename every match in the record. |
| **Least privilege: the model never sees API keys.** | Agent keys are derived from the root key and only their addresses leave `crates/core`. The owner's window has its own token, made fresh at each start and readable only by the owner's OS user (`api::owner_token`). A macOS release keeps it in a Keychain item whose access list names the node and the window beside it, each pinned to its code signature (`app/src/macos_keychain.rs`, `api::write_owner_token`), and writes no `owner.token`: another program of the owner's user gets the Keychain's prompt instead of the token. Linux, Windows and dev builds keep `owner.token` (0600), since their keystores hand an item to any program of the same user; `unbrowse-node agent-user` keeps agents out of it there. Revealing a password is an owner command, never an agent's. Since another program running as the same user can read the token, the commands that hand out a secret the node can't take back (`wallet_phrase`, `vault_reveal`, `wallet_export`), replace the node's key (`wallet_restore`, `wallet_import`) or raise an agent key's cap (`agent_set_cap`) also wait on the owner's yes, which the node asks for itself (`app/src/owner_dialog.rs`; see "The owner's yes" below); nothing sent with the token answers it. The web window's bridge asks nothing of its own, so the owner answers once. A same-user program that can press buttons in other windows (any X11 client; on macOS one granted Accessibility), or that reads a file-kept `root.key` (Linux with no working keyring), is not stopped by that; running agents as their own OS user is: `unbrowse-node agent-user install` makes `unbrowse-agent`, which can read none of the owner's folder, keystore or session ([guides/agents-os-user.md](docs/guides/agents-os-user.md)). **Open:** the node's browser's DevTools port on `127.0.0.1` takes no token, so any local user can drive that browser (review item 7, not yet fixed). |
| **Egress: SSRF guards; public hostnames that resolve to private infrastructure are blocked.** | The node's own calls (both replay transports, the judge, the network client) resolve names through one resolver (`crates/learn/src/egress.rs`). A name under a public suffix that answers with a loopback, private or link-local address is refused before anything is sent. The check is in the resolver, so the addresses checked are the ones connected to. A call addressed plainly to a private place (an IP literal, `localhost`) goes there. An intranet whose public names resolve privately needs the owner to turn on **Reach private networks** in Settings. **Open:** pages the node's browser loads resolve in the browser. The engine's fetch-interception mode would pin those too (`unbrowse-browser/core/src/intercept.rs`), but the node's walks don't turn it on yet. |
| **Isolation: a runtime cell; classifiers and taint tracking run outside it.** | Not the node's shape: the agent is a separate program on the owner's machine that reaches the node only through its token-checked API on 127.0.0.1. The node runs no classifiers and no kernel taint tracking; its rules are fixed properties of each request, tested like the code. |

### The root key

The owner's address, every agent key and every derived password are made from one root key, and the Keychain
holds the only copy. The window's Wallet screen shows it as a recovery phrase (BIP-39), to write down and keep off the
machine, and restores from one (`crates/core/src/recovery.rs`). A new node's key is made from 12 seed words at the
standard Ethereum path `m/44'/60'/0'/0/0` (`crates/core/src/seed.rs`), so the same 12 words open the same address in
MetaMask, Rabby or any EVM wallet. The node keeps the words beside the key, in the same store, to show them again. A
node made before seed words keeps its key as it is (its address is its identity on chain) and shows 24 words: the
key's own bytes, which bring back this node only; another wallet reading them derives another address, so its wallet
goes into a wallet app through `wallet export`. A restored node has the same address, agents and passwords. A restore
never drops the key it replaces; that key, and its seed words, are kept in the Keychain under its address first. A
phrase with a wrong word, a count other than 12 or 24, or a failing checksum changes nothing. The phrase is an owner
command: no agent can ask for it, and the shell never prints it (`unbrowse-node wallet restore` reads one from
stdin).

### Website passkeys

**On by default**, off when the owner says (`unbrowse-node passkey off` or `UNBROWSE_PASSKEYS=0`), and never on a
site the owner names (`passkey never <site>`). When the node fills a vault login on a site, it attaches a virtual
authenticator to that site's pages for ten minutes, and a passkey the site offers to make then is kept
(`app/src/passkey.rs`). The node never navigates to a site's settings to make one. So **any site the node signs in to
may get a passkey registered on the owner's account**, and from then on whoever controls the node can sign in as the
owner there without the password or a second factor. A Google (Gmail) account is the highest-value one: it resets
most others. Every enrolment is an activity line (the site and when, no secret), and `passkey list` says whether each
passkey was enrolled `auto` or `manual`. To undo one, `passkey remove <id>` on the node and delete it on the site's
own passkeys page; the site accepts it until then. A credential is sealed in `passkeys.json` with XChaCha20-Poly1305 under a
key derived from the root key and bound to its entry (`crates/core/src/sealed.rs`); it is never written in the
clear, logged, shown to an agent or sent to a peer. It goes only to the virtual authenticator the node attaches to
the browser's pages, and Chrome signs only for a page on the passkey's own site. A credential a site makes when no
enrolment is waiting (no sign-in in the last ten minutes, no `passkey enrol`) is refused. Every sign-in with one is an
activity line. No agent script runs on a site the vault holds a passkey for, or while the owner enrols one
(`passkey::holds_scripts`): a script in the page could have the authenticator, which needs no one present, sign a
challenge of its own and carry the assertion off the node. A passkey is used only when the site's own page asks for
it, from a click. A script on a site in a sign-in's automatic enrolment window closes the window, so nothing made
after it is kept, and the authenticator never comes to a site's browser while a tab an agent script ran in is open.
A passkey the owner imports from a password manager's export (`passkey import`) is sealed the same
way; the export holds its private key in the clear until the owner deletes it. Turning passkeys off, or saying never to a site, takes the authenticator off that site's pages at once.
Automatic enrolment arms only the node's own browser; a browser it doesn't run (`--cdp`) gets passkeys only by the
owner's command. **Open:** any agent with a key can sign the node in to a site with a vault login and so have it
enrolled, then browse it, and the node signs in for it with no prompt to the owner: a passkey is as strong as the
node's weakest agent key. The credential is wiped from the node's own structures after use, but the DevTools
messages that carry it to the browser are not.

### The owner's yes

Some owner commands run only once the owner says yes on this machine, whoever sent them (`commands::asks_the_owner`):
`wallet_phrase`, `vault_reveal`, `wallet_export`, `wallet_restore`, `wallet_import`, `agent_set_cap`, a wallet the
sign-in page answers with (`link_start`), and `unbrowse-node wallet export` of a key the OS keystore keeps.

- **With a screen**, the node opens a native dialog itself (osascript on macOS, zenity or kdialog on Linux, a
  MessageBox on Windows). The web window's bridge sends these commands on and asks nothing itself (`window/src/door.zig`).
- **With no screen** (a server, an SSH session), the node waits two minutes on the **owner passphrase** instead:
  - The owner sets it once on a terminal with `unbrowse-node passphrase`. It needs 10 characters or more.
  - The node keeps only its scrypt hash (2^17, r 8) in `~/.unbrowse/owner.passphrase`, mode 0600, sealed with
    HMAC-SHA256 under a key derived from the root key (`unbrowse_core::owner_pass`). A record the node's key didn't
    seal is refused, so a program that can write the owner's files but can't read the root key can't put a passphrase
    of its own in place.
  - The owner answers with `unbrowse-node confirm` on a terminal. It reads the passphrase from `/dev/tty` (the
    console on Windows) with echo off, never from stdin, and sends it over the owner door (`confirm`).
  - 3 wrong passphrases refuse a question. 5 wrong in a row lock every question for 15 minutes. The count is kept on
    disk (`owner.passphrase.tries`), so a restart doesn't reset it.
  - With no passphrase set, the node refuses and says how to set one.
- **Why a passphrase, not a paired device.** The node has no channel to an owner device it can trust. The sign-in
  relay belongs to whoever serves the site, and a linked wallet is optional and confirmed through this same yes. A
  passphrase in the owner's head needs nothing paired.
- **What it doesn't stop.** A same-user program that reads the owner's keystrokes on the terminal, or reads the root
  key where its store lets this user read it (a file-kept `root.key`, a Linux Secret Service collection, Windows
  Credential Manager). Such a program has the node's wallet already. A same-user program that reads the passphrase file
  can guess offline against the slow hash: choose a long passphrase. Running agents as another OS user (`unbrowse-node agent-user`, [guides/agents-os-user.md](docs/guides/agents-os-user.md)) closes all three.

### The owner's token on macOS

A macOS release keeps the owner's token in the login Keychain, service `network.unbrowse.owner-token`, account the data
folder's path, made in one call with an access list (`SecAccessCreate`) naming two programs: the node, and
`unbrowse-window` beside it. Both read it without a prompt. Any other program gets the Keychain's prompt and nothing
until the owner allows it there. The node replaces the item at each start, with a fresh token and the programs as they
are then.

- **Owner scripts** (the SDKs' owner client) take the token from `UNBROWSE_OWNER_TOKEN`:
  `export UNBROWSE_OWNER_TOKEN=$(unbrowse-node owner-token)`. That command is the node's own program, so it hands the
  token out only on the owner's yes (the dialog, or the owner passphrase).
- **A locked Keychain** (a session over SSH) can't take the item. The node then writes `owner.token` as before and says
  so on stderr.
- **What it doesn't stop.** A same-user program can still run the node's own program: `unbrowse-node`'s shell commands
  that talk to the node (`restart`, `agent cap`, `passkey …`) read the token from the Keychain without a prompt, and each
  secret among them still waits on the owner's yes. It can also stop the node and start one of its own. Only a separate
  OS user closes those (`agent-user`).
- **After an update** the new binaries' signatures differ from those the item names until the node's next start
  replaces it. A window started before then may get the Keychain's prompt once.

### Agents as their own OS user

`unbrowse-node agent-user install` makes the OS user `unbrowse-agent` (`app/src/agent_user.rs`), with no password, no
admin rights and its own group, and gives it an agent key of its own. Its token is written into that user's home,
readable by it alone, from stdin. `agent-user run -- <program>` runs an agent harness as it. `agent-user status` checks,
as that user, that it can neither list the node's folder nor read any file in it, and CI runs install, status, run and
remove for real on macOS, Linux and Windows. Every node start makes `~/.unbrowse`, and everything directly in it, the
owner's alone (`agent_user::keep_folder_private`), so an install from before this closes at its next start.

### Linking a wallet

A wallet the sign-in page answers with (`link_start`) is where withdrawals go, so the node keeps it only once the
owner allows its full address in the node's own question, a dialog or, with no screen, the owner passphrase
(`link::keep_once_confirmed`). The signature
alone can't say the wallet is the owner's: whoever serves the sign-in page (`UNBROWSE_SITE`, or a site that took the
page over) reads its nonce and can sign with a wallet of its own. A wallet the owner names themselves
(`link_message`, `link_wallet`) needs no dialog.

### Certificates

The node's HTTPS clients ask the operating system whether a server's certificate is good
(`crates/learn/src/tls.rs`, `rustls-platform-verifier`). A root list compiled into a binary stays the same until
the binary is rebuilt. That is how the eMudhra intermediates of October 2026, whose private keys could be recovered
from the certificates [2][3], stayed trusted by clients carrying their own roots after every browser had blocked
them. Apple blocked them on 19 October [4]. A client that asks the OS follows a block like that without a new
build.

The Chrome-shaped replay transport speaks BoringSSL, which takes a root list but no verifier, so it keeps Mozilla's
list (`webpki-root-certs`). That list is held at a version without the distrusted root. A test checks that no list
the node carries holds the key of the root those intermediates chain to (`tls::no_bundled_root_holds_a_distrusted_key`).

### Updates

A release node installs only what Unbrowse's release key signed (`unbrowse-node/app/src/update.rs`): the manifest in
the npm package is checked against `manifest.sig` and the Ed25519 public key `RELEASE_KEY`, and each package against
the sha512 the manifest names. So a compromised registry, mirror or certificate can withhold an update but not
install one. Every read from the registry is size-bounded, a package unpacks to files and folders only (a link or a
path outside its folder is refused), and an older signed manifest never lowers the network's `min_version` the node
kept. A build from source never updates itself. More: [docs/guides/updates.md](docs/guides/updates.md).

### What isn't defended

- **Answers.** No one re-runs a call to check what a route answered. The contract pays a line the payer's agent signed
  as passed; a wrong but well-formed answer is the caller's to catch. Forfeiting a bond for provable fraud is written
  and tested (`Bond.forfeit`) but nothing triggers it ([unbrowse-settlement/README.md](unbrowse-settlement/README.md)).
- **The chain.** Settlement is only as sound as the chain it runs on. Calls to routes a node already holds go
  straight to the site and need no chain.
- **Domains.** The contract's admin binds a domain to the owner its escrow pays, by hand, until DNSSEC proofs replace
  it ([MONEY.md](docs/MONEY.md)).

### References

1. Meta, [How We Built Safety Into Muse](https://research.meta.ai/blog/security-and-safety-for-ai-agents-our-approach-with-muse), 8 September 2026.
2. Mozilla, [Protecting Firefox users following the compromise of eMudhra intermediate certificates](https://blog.mozilla.org/security/2026/10/20/protecting-firefox-users-following-the-compromise-of-emudhra-intermediate-certificates/), 20 October 2026.
3. eMudhra, [Statement on Recent Certificate Security Incident](https://emudhra.com/en/post/certificate-security-incident).
4. Apple, [About the compromised eMudhra intermediate CAs](https://support.apple.com/en-us/149555).

## In scope

- **Keys.** Anything that reads the root key, its recovery phrase or an agent key, or signs with one, without the
  owner.
- **The vault.** A password, a one-time code or its key, or a card's number, code or expiry reaching an agent, a
  log, a walk record, a route, or a page or frame on another site; a card filled or sent without the owner's approval.
- **Certificates.** An HTTPS client of the node accepting a certificate the operating system rejects.
- **Egress.** A call of the node's following a public name to an address inside the owner's network while
  Reach private networks is off.
- **The agent API.** A request on 127.0.0.1 that acts without a valid token, an agent acting beyond its key's cap
  or expiry, the node paying more for one route's fetch than the owner's per-fetch maximum, or a page in a browser reaching the node or the web window's server.
- **Sessions.** Cookies or tokens from the jar leaving the node, or a route sending them to a host they weren't
  issued for.
- **The browser.** Capture recording a secret field's value, or a browse command that escapes the site's profile.
- **Settlement contracts.** Funds moved, frozen or minted outside the rules in
  [`unbrowse-settlement/README.md`](unbrowse-settlement/README.md).

## Out of scope

- A site's own security. The node calls a site's API the way its app does; report a site's flaw to that site.
- Findings that need root or the owner's login on the machine already.
- The devnet's Anvil account, whose key is public by design.
