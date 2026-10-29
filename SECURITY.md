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
| **Credential surrogation.** Credentials go straight to `authd`, out of the agent's reach; the agent sees surrogates, and real values go in at the boundary. | Logins live in the macOS Keychain (`app/src/vault.rs`); derived passwords aren't stored at all (`crates/core/src/derive.rs`). Agents get `vault:<site>:<account>` references (`GET /v1/logins`) and never a value. The node types the password itself (`browse::fill_from_vault`), and a route keeps the reference as its secret input, so later calls sign in from the vault (`vault::fill_inputs`). |
| **Injected at the point of need, for the right destination.** | A login goes only into a field whose page **and own frame** are on its site. The browser reads the origin of the field's own document at the moment it types, so another site's frame inside the right page gets nothing (`interaction::fill`, `on_site`). A route sends a login only to its own site. |
| **The agent never sees what it could be talked into handing over.** | Whatever the browser says back (a snapshot, a field's value, a script's answer) has every value the node typed replaced by its reference (`browse::unsaid`). While a page may still hold one, it runs no agent script (`browse::holds_a_secret`). Walk records, routes and the activity log keep references only. |
| **When a person must act, the agent hands over and gets back a result, not the secret.** | A page only the owner can pass goes to them: the agent asks (`ask_owner`) and the window shows the page live; the owner clicks and types on its picture (`app/src/hands.rs`, owner commands only). What they type into a password or code field leaves the walk record before the form sends it and is said as `[typed by the owner]` to the agent (`browse::owner_typed`, `browse::unsaid`); the page runs no agent script while it may hold it. The learner's flow is cut at both ends of the owner's turn, so a sign-in by hand never becomes a route. |
| **One-time passcodes, reset links and magic links are filtered from what the agent reads.** | Codes are filled by reference: `vault:code:<site>:<account>`. The vault keeps the key the site gave for two-step sign-in (`vault code`, or the TOTP column of an imported export), and the node makes the RFC 6238 code when it types it (`crates/core/src/code.rs`). The agent signs in with both steps and holds neither the key nor a code, and the page a code went into runs no agent script. Muse filters codes out of email with fixed rules and a classifier. We don't mask number-shaped text in pages: a price or an order number reads the same as a code, and a false positive costs more than a rare miss. |
| **Sentinel: approvals are capabilities, not chat.** | Each agent key has a spending cap, an expiry and an approval threshold (`app/src/agents.rs`). A payment over the threshold, or of an amount the node can't read, waits for the owner in the window, not in the agent's conversation (`crates/core/src/approval.rs`). An approval is for one request and expires. The owner can pause the node or revoke a key. |
| **Purchases: the exact details are approved each time; cards are single-use.** | The card vault (`crates/core/src/vault.rs`) keeps cards in the Keychain, but nothing fills a card yet. When card filling exists, it will follow Muse: every checkout with a stored card asks the owner, showing the merchant and the amount. |
| **Least privilege: the model never sees API keys.** | Agent keys are derived from the root key and only their addresses leave `crates/core`. The owner's window has its own token, made fresh at each start and readable only by the owner (`api::owner_token`). Revealing a password is an owner command, never an agent's. |
| **Egress: SSRF guards; public hostnames that resolve to private infrastructure are blocked.** | The node's own calls (both replay transports, the judge, the network client) resolve names through one resolver (`crates/learn/src/egress.rs`). A name under a public suffix that answers with a loopback, private or link-local address is refused before anything is sent. The check is in the resolver, so the addresses checked are the ones connected to. A call addressed plainly to a private place (an IP literal, `localhost`) goes there. An intranet whose public names resolve privately needs the owner to turn on **Reach private networks** in Settings. **Open:** pages the node's browser loads resolve in the browser. The engine's fetch-interception mode would pin those too (`unbrowse-browser/core/src/intercept.rs`), but the node's walks don't turn it on yet. |
| **Isolation: a runtime cell; classifiers and taint tracking run outside it.** | Not the node's shape: the agent is a separate program on the owner's machine that reaches the node only through its token-checked API on 127.0.0.1. The node runs no classifiers and no kernel taint tracking; its rules are fixed properties of each request, tested like the code. |

### The root key

The owner's address, every agent key and every derived password are made from one root key, and the Keychain
holds the only copy. The window's Wallet screen shows it as a 24-word recovery phrase (BIP-39), to write down and keep
off the machine, and restores from one (`crates/core/src/recovery.rs`). The words are the key's own bytes, so writing
them out changes nothing: a restored node has the same address, agents and passwords. A restore never drops the key it
replaces; that key is kept in the Keychain under its address first. A phrase with a wrong word, a wrong count or a
failing checksum changes nothing. The phrase is an owner command: no agent can ask for it, and the shell never prints
it (`unbrowse-node wallet restore` reads one from stdin). It is not a hardware wallet's phrase: another wallet that
reads these words derives other addresses.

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

### References

1. Meta, [How We Built Safety Into Muse](https://research.meta.ai/blog/security-and-safety-for-ai-agents-our-approach-with-muse), 8 September 2026.
2. Mozilla, [Protecting Firefox users following the compromise of eMudhra intermediate certificates](https://blog.mozilla.org/security/2026/10/20/protecting-firefox-users-following-the-compromise-of-emudhra-intermediate-certificates/), 20 October 2026.
3. eMudhra, [Statement on Recent Certificate Security Incident](https://emudhra.com/en/post/certificate-security-incident).
4. Apple, [About the compromised eMudhra intermediate CAs](https://support.apple.com/en-us/149555).

## In scope

- **Keys.** Anything that reads the root key, its recovery phrase or an agent key, or signs with one, without the
  owner.
- **The vault.** A password, a one-time code or its key reaching an agent, a log, a walk record, a route, or a page
  or frame on another site.
- **Certificates.** An HTTPS client of the node accepting a certificate the operating system rejects.
- **Egress.** A call of the node's following a public name to an address inside the owner's network while
  Reach private networks is off.
- **The agent API.** A request on 127.0.0.1 that acts without a valid token, an agent acting beyond its key's cap,
  expiry or approval threshold, or a page in a browser reaching the node or the web window's server.
- **Sessions.** Cookies or tokens from the jar leaving the node, or a route sending them to a host they weren't
  issued for.
- **The browser.** Capture recording a secret field's value, or a browse command that escapes the site's profile.
- **Settlement contracts.** Funds moved, frozen or minted outside the rules in
  [`unbrowse-settlement/README.md`](unbrowse-settlement/README.md).

## Out of scope

- A site's own security. The node calls a site's API the way its app does; report a site's flaw to that site.
- Findings that need root or the owner's login on the machine already.
- The devnet's Anvil account, whose key is public by design.
