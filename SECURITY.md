# Security

The node holds an owner's root key, their logins and their sessions, and it pays for calls. A flaw here costs people
money or accounts, so please report it privately.

## Reporting

Use GitHub's private reporting: the repository's **Security** tab, then **Report a vulnerability**. Don't open a
public issue, pull request or discussion for it.

Say what you found, how to reproduce it, and what an attacker gets. You'll get a reply within three working days and
updates as it's fixed. Tell us how you'd like to be credited.

## In scope

- **Keys.** Anything that reads the root key or an agent key, or signs with one, without the owner.
- **The vault.** A password reaching an agent, a log, a walk record, a route, or a page on another site.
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
