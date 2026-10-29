# unbrowse-net

The node's peer network. No node holds the whole map of routes: a node stores what it holds and what it uses, and
finds the rest through a Kademlia table keyed by site. The design is spec §53 in the papers.

| Module | What it does |
|---|---|
| `site` | The key a site is found under: `/unbrowse/site/<registrable domain>`, so every page and subdomain of a site meets at one key |
| `position` | Where a node sits in the table. A node's position must start with bits drawn from its identity and the hash of the block that registered it, so it can't grind keys to sit next to one site's key |
| `admission` | Which peers count: the registry lists the peer ID under the identity it names, and the peer sits where that identity's node must |
| `node` | The running swarm, and the handle the node uses: `provide` a site, `find` a site's listings |

## How a lookup runs

1. The seeker hashes the site's name and asks the table for the site's providers (`GET_PROVIDERS`).
2. It keeps the providers that count, at most one per identity: several nodes of one owner are one source.
3. It asks each for the site's listings over `/unbrowse/listings/1` and drops any listing for another site.
4. `Found::checked` says whether `listing_sources` distinct identities answered, enough to catch one leaving listings out.

The node checks each listing against the chain before an agent sees it (`app/src/peers.rs`).

## Who gets in

Meeting a peer is not trusting it. On every connection each side names its identity over `/unbrowse/hello/1`. The
routing table takes peers only by hand (`BucketInserts::Manual`) and provider records only through the node
(`StoreInserts::FilterBoth`), so both wait for the verdict:

- the Noise handshake has proved the peer holds its peer ID's key;
- the registry lists that peer ID under the identity it named;
- its index is below `nodes_per_identity`, and its position starts with the identity's target bits.

A peer that fails can still ask questions; it never enters a routing table and its provider records are dropped.

## Joining

The saved routing table first; the registry's seeds only if none of those peers counts any more; then a lookup of the
node's own ID, which fills its buckets. The registry is a trait: the node implements it with ERC-8004 identities and
their metadata (`app/src/erc8004.rs`), and with a folder of node ads on a devnet that forks nothing.

## Being reached

A devnet's nodes share one machine and listen on loopback (`announce_listen`). Elsewhere a node listens on every
interface, and three protocols settle how others reach it:

- AutoNAT asks connected peers to dial it back. A private address counts once a peer dials it: on a LAN or a tailnet
  the nodes that reach it are on that network too. Under `Serve::Auto` a node serves the table while it is reachable
  and only asks it while it isn't; `Serve::Server` and `Serve::Client` fix it.
- Circuit relay v2. A reachable node relays for others, with a few reservations and short, small circuits. A node
  AutoNAT finds unreachable holds reservations on up to two admitted peers that relay, and its relayed address is
  one it publishes.
- DCUtR turns a relayed connection into a direct one by punching through both routers.

What a node publishes (`reach::published`) is what another machine could dial: the addresses its owner names
(`announce`), those peers confirmed, and its interface addresses, never loopback, unspecified or link-local. A peer's
own loopback addresses are dropped too, outside a devnet.

## Not built yet

- A provider that only asks the table (one behind a router) is fetched from only if the seeker already has an
  address for it: the addresses in its provider record last only as long as the lookup.
- Rate limits on provider queries per peer.
- A real anchor without ERC-8004. On a devnet that forks nothing, the folder stand-in draws each node's anchor from
  its address, so a node there is placed but nothing stops an identity from choosing its address.
- One identity with several nodes publishing at once: the node writes index 0 of its identity's metadata.
- Remote calls still go over the contributor's HTTP endpoint, not a libp2p protocol.

```bash
cargo test -p unbrowse-net    # unit tests; six nodes over TCP, one unlisted, one identity with two nodes; two nodes
                              # on every interface reaching each other at the addresses they publish
```

## Licence

[Apache-2.0](../../../LICENSE).
