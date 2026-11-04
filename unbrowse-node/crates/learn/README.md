# unbrowse-learn

Route learning. The node's browser walks a page once; this crate reads the walk, finds where every value in every
request came from, keeps the call that answers the goal, and replays it as plain HTTP with new inputs.

It links the browser engine (`agent-browser-core` in [`unbrowse-browser/core`](../../../unbrowse-browser/core)) by
path, so a walk is a library call, not a daemon. [AGENTS.md](../../../AGENTS.md) explains the pipeline this crate
implements: mint, walk, trace, route, call.

## Modules

Each stage's modules sit in a folder of `src/` of their own and are named at the crate's root as before
(`unbrowse_learn::trace`, `unbrowse_learn::http`).

| Stage (folder) | Modules | What they do |
|---|---|---|
| `capture` | `walk`, `mint`, `session`, `snapshot` (`snapshot.js`), `upload` | Walk a page in the engine and read the capture log; pass the site's front door so plain calls carry the session it issues; the page's interactive elements, indexed for an agent to drive; the files a walk uploads |
| `values` | `trace`, `slots`, `provenance`, `fresh`, `identity` | The walk as HTTP exchanges plus what was typed; every value a request carries, and where it came from (an earlier response, a cookie, the caller); ids the page makes up per call; which site a host belongs to |
| `route` | `graph`, `schema`, `page`, `judge`, `answer`, `goal`, `fields`, `shown` | The dependency graph from the page to the target call; value-free schemas of its answers; whether an answer is one and holds the goal; a page as an answer when the goal is the page |
| `call` | `client`, `http`, `tls`, `egress`, `files`, `replay`, `ledger`, `verify` | Replay over a Chrome-shaped TLS and HTTP/2 transport, where its calls may land; a clean re-run in a fresh session; what a call did to the site and whether it may run again |
| `door` | `site`, `solver`, `robots`, `decision` | The site's door, robots.txt policy, checks on automated decisions |

## Rules the code follows

- **Gates are read from the walk, never named.** The door is the stretch of the walk from the first page refused or
  served by another site to the site's own page (`Trace::door`). No host lists anywhere in this crate.
- **Secrets are references.** A value typed into a password, code or card field is marked secret by the browser and
  becomes a secret input, never a recorded value.
- **Recorded statuses are expected statuses.** Only an unexpected status fails a call.

## Tests

```bash
cargo test -p unbrowse-learn
```

`tests/` runs the learner against a local fake shop (`tests/common/shop.rs`): learn a flow, then replay it.
`examples/` are probes against live sites, run by hand with a built browser (`cargo run --example site_probe`).
`assets/` holds the measurements behind the transport and the door: Chrome's ClientHello, challenge notes, probes.

The TLS transport needs BoringSSL with Chrome's extensions: run `sh scripts/apply-tls-patch.sh` in `unbrowse-node`
first.

## Licence

[Apache-2.0](../../../LICENSE).
