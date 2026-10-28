# Contributing

Read [AGENTS.md](AGENTS.md) first: the pipeline, and the rules learned building it. Then
[CLAUDE.md](CLAUDE.md), which every change follows:

**Fixes are general, never written for one site.** A site that breaks is a case of a class. State the fix as a
property of the walk ("a call that sends the walked page's own address is reporting the page"), never as a host,
vendor or path. Site names belong only in tests, as fixtures, and the test is named for the property it checks. Before
you finish, check the fix against a site that isn't the one in front of you.

## Building and testing

Each part builds and tests on its own. CI runs the same commands ([.github/workflows/ci.yml](.github/workflows/ci.yml)).

| Part | Test |
|---|---|
| Browser engine | `cargo test --manifest-path unbrowse-browser/core/Cargo.toml` |
| Browser CLI | `cargo test --manifest-path unbrowse-browser/cli/Cargo.toml` (see [FORK.md](unbrowse-browser/FORK.md) for tests that fail by design) |
| Node (macOS) | `cd unbrowse-node && sh scripts/apply-tls-patch.sh && cargo test --workspace` |
| Window (macOS) | `cd unbrowse-node/window && zig build test` |
| Web window | `cd unbrowse-node/app/ui && bun install && bun run build` |
| TypeScript SDK | `cd unbrowse-sdk/typescript && npm ci && npm test` |
| Python SDK | `cd unbrowse-sdk/python && python -m unittest discover -s tests` |
| Settlement | `cd unbrowse-settlement && forge test` |

## Pull requests

- One change per pull request, with a test that fails without it.
- When the node's agent API changes, change both SDKs and both fake nodes in their tests together
  ([unbrowse-sdk/README.md](unbrowse-sdk/README.md)).
- `unbrowse-browser/` stays a thin patch over agent-browser so upstream rebases cleanly. List each change in
  [FORK.md](unbrowse-browser/FORK.md).
- Never commit a capture, HAR, jar or `.env`: walks carry live cookies and tokens. `.gitignore` keeps them out; check
  fixtures by hand.

## Licence

Contributions are licensed under [Apache-2.0](LICENSE), as section 5 of the licence says, with no separate agreement.
