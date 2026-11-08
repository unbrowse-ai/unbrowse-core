# unbrowse-core

Everything in the node that touches key material. The window and agents only ever get public values from here, such as
the wallet address.

| Module | What it holds |
|---|---|
| `identity` | The root key: a secp256k1 key made on the device, kept in the OS keystore, and the address it signs as |
| `keystore` | Where the root key lives: the macOS Keychain (`KeychainStore`), a user-only file for dev builds (`FileStore`), memory for tests |
| `derive` | Keys derived from the root key by index (agent keys, the vault key), so none of them is stored |
| `vault` | Cards for the payment step of a purchase route |
| `seed` | Seed words: a new node's root key made the way an EVM wallet makes its first account, so its 12 words open the same address in any wallet app |
| `recovery` | The root key written as words (BIP-39), shown to the owner and brought back from them |
| `backup` | An encrypted backup of the root key under a passphrase the owner chooses, as an Ethereum keystore file |
| `sealed` | Sealing for vault records that sit on disk (a passkey's private key and counter), under a key re-derived from the root key |
| `code` | One-time codes (RFC 6238) made on the node from a site's two-step key, so an agent signs in without holding it |
| `owner_pass` | The owner's passphrase: the owner's yes on a node with no screen to show a dialog on |

Secret buffers are zeroed on drop (`zeroize`).

```bash
cargo test -p unbrowse-core
cargo test -p unbrowse-core -- --ignored   # also the real Keychain (asks macOS for access)
```

## Licence

[Apache-2.0](../../../LICENSE).
