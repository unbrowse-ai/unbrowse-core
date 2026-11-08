# unbrowse-learn

Route learning. The node's browser walks a page once; this crate reads the walk, finds where every value in every
request came from, keeps the call that answers the goal, and replays it as plain HTTP with new inputs.

It links the browser engine (`agent-browser-core` in [`unbrowse-browser/core`](../../../unbrowse-browser/core)) by
path, so a walk is a library call, not a daemon. [AGENTS.md](../../../AGENTS.md) explains the pipeline this crate
implements: mint, walk, trace, route, call.

## Modules

| Stage | Modules | What they do |
|---|---|---|
| Walk | `walk`, `mint`, `session`, `setup`, `snapshot` (`snapshot.js`) | Walk a page in the engine and read the capture log; pass the site's front door so plain calls carry the session it issues; keep what a site needed done by hand (a sign-in, a store picked) to run again; index the page's interactive elements for an agent to drive |
| Trace | `trace`, `slots`, `provenance`, `fresh`, `signing`, `upload` | The walk as HTTP exchanges plus what was typed; every value a request carries, and where it came from (an earlier response, a cookie, the caller, the page's own code, an id made up for one call); an upload's chunks as one step |
| Route | `graph`, `paging`, `controls`, `judge` | The dependency graph from the page to the target call; what a call's repeats say about a value (a page token, a filter); the values a server-rendered page takes; the learner's small decisions, answered without an LLM |
| Answer | `answer`, `verify`, `shown`, `goal`, `fields`, `page` | Whether a response is an answer at all; a call that answers the page from one that gates or reports it; whether it says what the page showed and holds the goal's fields; the fields a call hands back; a page as an answer when the goal is the page |
| Call | `client`, `http`, `tls`, `replay`, `sandbox`, `ledger`, `files` | Replay over a Chrome-shaped TLS and HTTP/2 transport that trusts the operating system's roots; a clean re-run in a fresh session; the page's own scripts run again to sign a call; what a call did to the site and whether it may run again; where a route's file inputs may be read from |
| Sessions | `site`, `identity`, `robots`, `decision` | One fetch, browserless first with the walk as the fallback; which site a host belongs to; robots.txt policy; checks on automated decisions |
| Egress | `egress`, `proxy` | Where a call may land: a public name that resolves inside the network is refused; the browser's own loads go through a loopback SOCKS5 proxy that resolves each name through the same rule |

## Rules the code follows

- **Gates are read from the walk, never named.** The door is the stretch of the walk from the first page refused or
  served by another site to the site's own page (`Trace::door`). No host lists anywhere in this crate.
- **Secrets are references.** A value typed into a password, code or card field is marked secret by the browser and
  becomes a secret input, never a recorded value.
- **Recorded statuses are expected statuses.** Only an unexpected status fails a call.
- **The browser resolves through the node's rule, not its own.** Every browser the node launches (`mint`, and the
  CLI `browse` drives) is given a loopback SOCKS5 proxy (`proxy`) that resolves each name through `egress` and refuses
  a public name that answers inside the network before it connects. It is a proxy and not the engine's interception
  because a tunnel leaves the browser's TLS handshake intact, which is what the door reads.

## Tests

```bash
cargo test -p unbrowse-learn
```

`tests/` runs the learner against a local fake shop (`tests/common/shop.rs`): learn a flow, then replay it.
`examples/` are probes run by hand with a built browser: `site_probe` (any site), `tls_probe`, `mint_probe`,
`sign_probe` (what a walk's own code did to a request's signature headers), and `shop` (the test shop, to record a
flow). The `route-probe` binary (`src/bin/route_probe.rs`) builds a route from captured logs and tries its replay.
`assets/` holds the measurements behind the transport and the door: Chrome's ClientHello, challenge notes, probes.

The TLS transport needs BoringSSL with Chrome's extensions: run `sh scripts/apply-tls-patch.sh` in `unbrowse-node`
first.

## Licence

[Apache-2.0](../../../LICENSE).
