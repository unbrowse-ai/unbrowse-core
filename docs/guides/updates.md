# Updates and versions

A node installed from a release keeps itself current, and the network can require a minimum release. All of it is
`unbrowse-node/app/src/update.rs`; how a release is cut is [OPERATIONS.md §2](../OPERATIONS.md#2-cutting-a-release).

**Today this path doesn't work:** npm has never taken a 13.x publish, so no released node finds an update there, and
each logs `update: the package has no manifest.json` ([OPERATIONS.md §10](../OPERATIONS.md#10-known-gaps)). Until it
does, update by hand from the GitHub release.

## How a node updates

Only a build the release made updates itself (`UNBROWSE_RELEASE` at build time); a node built from source never does.
The owner can turn it off: **Settings**, **Keep up to date** (`auto_update`). Otherwise the node checks when it starts
and every six hours (`update::run`):

1. It reads `unbrowse`'s latest version from npm (`UNBROWSE_REGISTRY`, by default `https://registry.npmjs.org`).
2. It checks the release's `manifest.json` against `manifest.sig`, signed with Unbrowse's Ed25519 release key, whose
   public half is `RELEASE_KEY` in `update.rs`. The manifest names each machine's package and the sha512 npm keeps
   for its tarball.
3. It downloads this machine's package, checks its sha512, and unpacks it into `~/.unbrowse/versions/<version>`.
4. It restarts into it once no call is in flight, waiting an hour at most.

A node started from an older install runs the newest version unpacked there instead (`update::run_newest`).

## What the signature buys

The update trusts the signature on the release, not whoever answered the request. A compromised registry, a mirror,
or a forged TLS certificate can at most withhold an update; it can't install one, since nothing the key didn't sign
is installed. The private half of the key is a secret of the release workflow (`UNBROWSE_RELEASE_KEY`). Other guards:

- every read from the registry is bounded (`MAX_ANSWER`, `MAX_PACKAGE`, `MAX_UNPACKED`, `MAX_MANIFEST`);
- a package unpacks to files and folders only: a link, or a path that would land outside its folder, is refused;
- an older signed manifest never lowers the network's minimum the node has kept.

## The network's minimum version

The manifest carries `min_version`, from [`unbrowse-node/MIN_VERSION`](../../unbrowse-node/MIN_VERSION) (13.0.0 now).
Raising it is how a change older nodes can't mix with reaches all of them:

- a release node older than it stays off the peer network until it updates;
- peers tell each other their release over Identify (`unbrowse/<version>`), and a peer older than the minimum, or one
  that doesn't say, never counts (`crates/net/src/node.rs`, [NETWORK.md §2](../NETWORK.md#2-who-counts-admission)).

## What the window shows

Settings, **Keep up to date**, says where updates stand (`update_status`): the version running and the latest, a
version ready to restart into, a check under way or the last check's error, that a build from source doesn't update
itself, or that the node is older than the network takes.
