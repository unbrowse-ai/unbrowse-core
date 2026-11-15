# Signing the Mac app: what it needs, and what it changes for the vault

The second half of the Keychain fix, for the owner to decide. Nothing here is built yet.

## Where things stand

The release app (`/Applications/Unbrowse.app`) is signed **ad hoc**: no team identity, not notarised
(`.github/scripts/package-macos.sh` falls back to `codesign --sign -` when no Developer ID is loaded). macOS ties a
Keychain grant ("Always Allow") to a program's designated requirement, and an ad hoc signature's requirement is the
binary's own hash, so every new build is a stranger to the Keychain.

Since the vault became one item ([ARCHITECTURE.md §6](ARCHITECTURE.md#6-keys-and-the-vault)), the node's Keychain items
are the root key (`network.unbrowse.node` / `root-key`) and its seed words (`root-key.seed`), which only the owner's
recovery screens read. What remains is **one prompt per build**, for the root key, the first time a build reads it.
"Always Allow" on that prompt covers that build; the next build asks again.

## What a stable identity needs

1. **An Apple Developer Program membership** (USD 99 a year) and a **Developer ID Application** certificate from it,
   exported as a `.p12`. The release workflow already loads one: `MACOS_CERTIFICATE` (base64 `.p12`) and
   `MACOS_CERTIFICATE_PASSWORD` in the `release` environment (`.github/workflows/release.yml`, "Load the Developer ID").
2. **The hardened runtime**: `package-macos.sh` already signs with `--options runtime --timestamp` when an identity is
   loaded. Check that nothing the node does needs an entitlement the hardened runtime withholds (it loads no unsigned
   libraries and runs no JIT itself; the browser is a separate download with its own signature).
3. **Notarisation**: `APPLE_ID`, `APPLE_TEAM_ID` and `APPLE_APP_PASSWORD` (an app-specific password), which the script
   already passes to `notarytool submit --wait`, then staples. Without it Gatekeeper still stops the first launch.
4. **The same identifier on every build**: each binary in the bundle (`unbrowse-node`, `unb`, `unbrowse-window`) keeps
   one bundle identifier across releases, so its designated requirement (`identifier X and anchor apple generic and
   certificate leaf[subject.OU] = TEAMID`) stays the same.
5. **Optionally, a keychain access group** (`keychain-access-groups` entitlement, `TEAMID.network.unbrowse.node`), so
   `unbrowse-node` and `unb` share the root key's item with no prompt between them. That needs a provisioning profile
   and the data-protection keychain; the node reads the Keychain through the `keyring` crate's `apple-native` backend,
   so check which keychain that backend writes to before relying on a group. Not needed for the one-item rule: with
   a team signature, one "Always Allow" per program holds across updates.

## What it changes for the one remaining item

- A grant to a Developer ID–signed build is a grant to every later build signed by the same team with the same
  identifier: **"Always Allow" once, and no prompt after an update.**
- The root key's item made by an ad hoc build has an ACL naming that build's hash. The first signed build is asked once
  more (it is a new program to that item); after "Always Allow" the ACL names the signed requirement, and updates are
  silent from then on.
- Items left by earlier nodes, one per secret, are moved lazily either way. A signed build that is granted them would
  move them with fewer prompts, but `vault tidy --yes` removes them so nothing depends on that.

## What it costs

The membership fee, a certificate to keep safe and renew every five years, notarisation on every release (minutes per
build in CI), and an Apple account tied to the project. The owner chooses whether to take it on.
