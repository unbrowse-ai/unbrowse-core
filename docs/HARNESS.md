# The site harness

How the node learns a site's calls across its requests, its script and its wasm from one walk, and makes every value
it can without a browser. The design is in `unbrowse-ai/unbrowse-graph`; this page maps each behaviour to its node and
to where it is built. It restates no rule: read the node.

Decisions: `decide.site-harness`, `decide.coverage-kpi` (Lewis, 12 November 2026).

| Behaviour | Node | Built in | Plan leaf |
|---|---|---|---|
| recording | `learn.record` | `unbrowse-browser/core/src/session.rs`, `unbrowse-node/crates/learn/src/recording.rs`, `blobs.rs` | 1.2.2, 1.2.3, 1.2.4 |
| lab | `learn.lab` | `unbrowse-node/crates/learn/src/lab/` | 1.3.1 to 1.3.4 |
| derivation | `learn.derivation` | `unbrowse-node/crates/learn/src/derive/` | 1.4.1 to 1.4.3 |
| rung | `learn.rung` | `unbrowse-node/crates/learn/src/rung.rs`, `replay.rs`, `client.rs` | 1.1.2, 1.4.4 |
| reference | `learn.reference` | `unbrowse-node/crates/learn/src/blobs.rs`, `signing.rs` | 1.4.6 |
| isolate | `learn.isolate` | `unbrowse-node/crates/learn/src/isolate/`, `sandbox.rs` | 1.2.1 |
| lifetime | `learn.lifetime` | `unbrowse-node/crates/learn/src/lifetime.rs` | 1.4.5 |
| proposer | `learn.proposer` | `unbrowse-node/crates/learn/src/propose/` | 1.6.1, 1.6.2 |
| matrix | `learn.matrix` | `unbrowse-node/crates/learn/tests/primitives.rs`, `tests/fixtures/primitives/` | 1.5.1 to 1.5.7 |
| door | `learn.door` | `unbrowse-node/crates/learn/src/lab/`, `rung.rs` | 1.5.7 |

`learn.door` is proposed, not chosen: it waits on Lewis.

## The rungs

One number per step of a call (`learn.rung`), lowest first. Coverage without a browser (`decide.coverage-kpi`) counts
calls whose highest rung is 3 or lower.

| Rung | Maker | Browser |
|---|---|---|
| 0 | the walk's own values | no |
| 1 | an expression of standard operations | no |
| 2 | one function of the site's script, or its wasm module | no |
| 3 | the page's whole script | no |
| 4 | a page kept open in the browser | yes |
| 5 | the browser making the step | yes |

## Proving a change

Every gate is a command that prints `HARNESS_GREEN <mode>` only when it passed:

```
node scripts/harness/check.mjs self-test
node scripts/harness/check.mjs cargo-test unbrowse-node unbrowse-learn <test name>...
node scripts/harness/check.mjs graph-nodes docs/HARNESS.md
```
