# Identity and the vault

## Identity

In the papers a participant is a **wallet**, not a machine. One wallet owns a person's nodes, agent keys, bond and
earnings, and registers exactly one **ERC-8004** identity on Arc. The identity's on-chain metadata names its nodes'
peer IDs and addresses, so other nodes can find them and check who they are. There are no accounts, passwords or user
database; any wallet will do (spec §1.2, R1.12 to R1.15).

The node's **root key** is the seed of everything else secret: agent keys, the vault key and derived passwords are all
computed from it, so nothing per agent or per site has to be stored or backed up. It lives in the system's keystore
(the Keychain on macOS, the Credential Manager on Windows, the Secret Service on Linux) or, on a Linux machine with no
keystore, in a file only its user can read.

### Agent keys

An agent never holds the root key. The owner authorises an **agent key** with a spending **cap** per epoch and an
**expiry**, on chain, and can **revoke** it (R1.20). The agent spends within that cap; the contract pays no line signed
by a key past its cap, after its expiry or after its revocation (R1.22).

## The vault

Many routes need the node to be **signed in** to a site. The vault holds what that takes, so an agent gets a
*reference* to a login, never its value. Cookies, tokens and passwords never leave the owner's nodes (R1.24, R2.2).

- **Sessions**: a site's cookies, kept per host. The first call to a site walks it once and keeps the session; after
  that, calls run signed in.
- **Logins**: a site's username and password. A **derived** password is made from the vault key, the site and a
  counter, and is never stored; a **stored** password lives in the keystore. A login can keep a site's **two-step code
  key**, so an agent fills the one-time code by reference too.
- **Passkeys**: when the node signs in with a vault login and the site offers a passkey, the node keeps it, sealed under
  the root key, and answers the prompt itself.

### Getting a session in

Both ways are the owner's choice and scoped to one site:

- **Walk once**: the node opens the site in its browser, you sign in, and the session is kept.
- **Import a site's session**: the node asks *your own browser* for that one site's cookies (the browser decrypts them;
  the node never reads the cookie store itself) and keeps them as the session.

Neither is a sweep: the node reads one site's cookies, on your word, never every cookie from every browser. A node that
also serves other nodes and joins a peer network should not hold every account you are signed in to.

## In the code today

**Built.**

- The root key and everything derived from it: `unbrowse-node/crates/core/src/derive.rs` (`RootKey::agent`,
  `vault_key`, `password`), the keystore and the file fallback in `keystore.rs`, the 24-word recovery phrase in
  `recovery.rs`. [ARCHITECTURE.md §6](../ARCHITECTURE.md#6-keys-and-the-vault), with the caveat that the phrase is not a
  standard seed phrase.
- The ERC-8004 identity: the node registers one for its key and publishes its peer ID, addresses and version
  (`app/src/erc8004.rs` `ensure`, `publish`); peers are admitted against it
  ([NETWORK.md §2](../NETWORK.md#2-who-counts-admission)).
- Agent keys: `app/src/agents.rs`, `authorizeAgent` / `revokeAgent` on Settlement, each with a token derived from its
  key. The window starts a key at 100 USDC an epoch for 30 days; `unbrowse-node agent new <name> [cap] [days]` at 10
  and 30 ([CLI.md](../CLI.md#agent), [MONEY.md §3](../MONEY.md#3-where-money-flows)).
- The vault, sessions and session import: `app/src/vault.rs`, `jars/<host>.json`, `app/src/import.rs` (`session`,
  `session_from`), passkeys in `app/src/passkey.rs`. The root [README](../../README.md#website-passkeys-on-by-default)
  states the passkey risk and how to turn it off.
- Signing in to Unbrowse's site with Privy and linking the owner's wallet to the node: `app/src/link.rs`
  ([ONBOARDING.md §2](../ONBOARDING.md#2-sign-in-and-link-your-wallet)).

**Differs from the papers.**

- **The node's key is the wallet.** The spec has the person's wallet own the identity and certify each node's peer key
  (R1.12, R1.18). In the code the node's root key is the wallet: it registers the ERC-8004 identity, holds the deposit,
  bond and earnings, and signs every write. The owner's Privy wallet only signs a link to the node, kept off chain in
  `~/.unbrowse/owner.json`; it holds nothing and pays for nothing ([MONEY.md §1](../MONEY.md#1-three-balances)).
- **One identity per node.** A second node of the same owner registers its own identity; each runs as index 0
  (`peers::INDEX`). The spec allows 16 nodes under one identity (R7.22).
- **The keystore, not a passkey, unlocks the root.** The spec derives agent keys from a root the user's passkey unlocks
  (R1.23).
- **No owner confirmation for fees.** The spec asks the owner before a payment over the key's threshold ($25 by
  default) and before one whose amount the node can't read, and declines after 5 minutes (R1.31, R1.32). The code never
  waits for the owner on a fee: the key's cap and `max_fetch_usdc` bound it (`agents.rs`). Paying with a vault card in
  a checkout asks the owner every time (`api.rs`).
- **Key expiry is in unix seconds**, not blocks (R1.20; `Agent::expires`, `AgentKey.expiry` in `LeanSettlement.sol`).
- **The website signs in with Privy**, not with Sign-In with Ethereum (R1.19).

**Not built yet.**

- Proof of personhood (R1.33, R1.34).
- A per-site authorisation for signed-in calls that names the agent, the site, what it may do, a cap and an expiry
  (R1.24): an agent key reaches every site the vault holds.
- A moved identity counting as having left (R6.21).

Related: [Decentralised from launch](decentralised.md) · [SECURITY.md](../../SECURITY.md).
