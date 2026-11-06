# Contributing

Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for how the pieces fit, with diagrams, and [AGENTS.md](AGENTS.md):
the pipeline, and the rules learned building it. When something breaks locally, start with
[docs/TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md). Then
[CLAUDE.md](CLAUDE.md), which every change follows:

**Fixes are general, never written for one site.** A site that breaks is a case of a class. State the fix as a
property of the walk ("a call that sends the walked page's own address is reporting the page"), never as a host,
vendor or path. Site names belong only in tests, as fixtures, and the test is named for the property it checks. Before
you finish, check the fix against a site that isn't the one in front of you.

## Building and testing

Install the toolchain first — Rust, [Foundry](https://getfoundry.sh) (`anvil`), Zig 0.17.0, Bun 1.4.3 and Node 22, the
versions CI pins; the table in the root README's [Run from source](README.md#run-from-source) says which is for what.

Each part builds and tests on its own. CI runs the same commands ([.github/workflows/ci.yml](.github/workflows/ci.yml)).

| Part | Test |
|---|---|
| Browser engine | `cargo test --manifest-path unbrowse-browser/core/Cargo.toml` |
| Browser CLI | `cargo test --manifest-path unbrowse-browser/cli/Cargo.toml` (see [FORK.md](unbrowse-browser/FORK.md) for tests that fail by design) |
| Browser dashboard | `cd unbrowse-browser/packages/dashboard && bun test src` |
| Node | `cd unbrowse-node && sh scripts/apply-tls-patch.sh && cargo test --workspace` (macOS, Linux, Windows) |
| Window | `cd unbrowse-node/window && zig build test` (Zig 0.17; native on macOS, Linux, Windows) |
| Web window | `cd unbrowse-node/app/ui && bun install && bun run build` |
| TypeScript SDK | `cd unbrowse-sdk/typescript && npm ci && npm test` |
| Python SDK | `cd unbrowse-sdk/python && python -m unittest discover -s tests` |
| Settlement | `cd unbrowse-settlement && forge test` |
| Telemetry worker | `cd unbrowse-telemetry && node --test test/*.test.mjs` |

## Writing code

The rules the rest of the code follows, so a change reads like the code around it.

- **Red to green.** A fix starts as a test that fails on `main` for the reason the bug does, named for the property it
  checks (`a_panic_holding_the_pages_never_takes_the_node_down`, never `test_fix_123`). The pull request names the
  test and says it failed before. If the cause can't be shown, say what was found rather than ship a guess.
- **Rules are pure functions.** Pull a decision out of the code that does I/O into a function a test can call with
  plain values (`chain::claim_due`, `chain::check_due`, `build_config::share_mode`). Settings and the environment
  come in as arguments, so a test never reads the machine it runs on. A rule that several programs share (the agent
  API, the reports' scrub) lives as data each of them is tested against (`agent-api.json`,
  `unbrowse-telemetry/schema.json`).
- **Nothing panics on what it was sent.** Anything from a site, a peer, the chain or a file returns an error that says
  what was wrong and what happens next. `expect` is for what the code itself guarantees, and its message says why
  (`expect("checked in v4_pool")`). Locks are taken with `sync::Locked` and `sync::Shared`, which a panic elsewhere
  can't poison, and a loop the node needs for as long as it runs goes through `sync::keep_running`, which starts it
  again after a panic.
- **One file, one part.** A file opens with a `//!` paragraph saying what it holds and why it's built that way. When
  a file holds several parts, split it along them, as `chain.rs` and `api.rs` are, the parent keeping what the parts
  share and `<name>/tests.rs` the tests. Moving code is a commit of its own, with no change in it.
- **Comments say why.** A doc comment says what the item does and the reason for any choice that isn't obvious: the
  incident, measurement or spec rule behind it (`spec §47.2`, `R6.14`, "Lightpanda reports whole seconds"). Don't
  narrate the code.
- **Commits say what changed for the person using it.** The subject is a sentence about behaviour ("A panic in one
  request no longer breaks every later request that shares its state"), not a file list. The body says why, gives
  the evidence (the failing test, the numbers before and after) and ends with its `Release:` trailer.
- **Keep the diff to the change.** Don't reformat code you didn't change (the code isn't run through `rustfmt`), don't
  bundle a refactor with a fix, and keep a pull request small enough to explain in one sentence, about 500 changed
  lines. Say in the description why a larger one couldn't be split.
- **Warnings are errors in CI.** `cargo clippy --workspace --all-targets -- -D warnings` runs on the node. Allow a lint
  where it's wrong for that code, at that item, with the reason beside it; one the whole node chooses against goes in
  `[workspace.lints.clippy]` in `unbrowse-node/Cargo.toml`, with its reason.

## Pull requests

- One change per pull request, with a test that fails without it.
- When the node's agent API changes, change both SDKs and both fake nodes in their tests together
  ([unbrowse-sdk/README.md](unbrowse-sdk/README.md)).
- `unbrowse-browser/` stays a thin patch over agent-browser so upstream rebases cleanly. List each change in
  [FORK.md](unbrowse-browser/FORK.md).
- Never commit a capture, HAR, jar or `.env`: walks carry live cookies and tokens. `.gitignore` keeps them out; check
  fixtures by hand.

## Papers and docs

The papers in [`papers/`](papers/README.md) describe a design, as PDF and, for most, Markdown beside it. They change
through pull requests like the code. Where a paper and the code differ, the code is what runs, and the docs in
[`docs/`](docs/README.md) describe the code: every "built" claim names the file and function that does it, and what
isn't built says so in a line. Write plainly: say what a thing does, read from its own behaviour, with no promise
of returns and no claim the code doesn't make good.

## Review and QA by Claude

Every pull request that isn't a draft gets two more checks, beside CI:

- **Claude review** ([claude-review.yml](.github/workflows/claude-review.yml)) reads the change for bugs and comments
  on the lines concerned. It reads code; it doesn't run it.
- **Claude QA** ([qa.yml](.github/workflows/qa.yml)) runs it. A node built from the pull request starts on a Mac, and
  Claude uses it as an agent would, through its MCP tools, working through
  [.github/qa/checklist.md](.github/qa/checklist.md). It learns and calls a route, browses a page that needs hands,
  signs in from the vault without seeing the password, and tries what the node must refuse. The report goes on the
  pull request, and a failing check fails the job. When a change adds something an agent can do, add a check for it.

Both need a Claude credential as a repository secret (`ANTHROPIC_API_KEY` or `CLAUDE_CODE_OAUTH_TOKEN`) and the Claude
GitHub App; `/install-github-app` in Claude Code sets up both. For a deeper review before a big merge, run
`/code-review ultra <PR#>` from Claude Code.

## Releases

Every commit on `main` that CI passes is released by [release.yml](.github/workflows/release.yml): a `vX.Y.Z` tag
and a GitHub Release with the macOS app (the window with the node, `unb` and the browser inside it), the same four
programs as a tarball for macOS, Linux (x64, arm64) and Windows, both SDK packages, and notes made from the pull
requests since the last release.

The version is semantic. Each commit since the last release asks for a bump with a `Release:` trailer beside its
`Co-Authored-By:` lines, and the release takes the biggest; a commit without one asks for a patch:

| Trailer | When | 1.4.2 becomes |
|---|---|---|
| `Release: major` | A change that breaks the agent API, the SDKs or what the node keeps on disk | 2.0.0 |
| `Release: minor` | Something new that nothing existing has to change for | 1.5.0 |
| `Release: patch` | A fix (the default) | 1.4.3 |
| `Release: none` | Docs, tests or CI alone; when every commit says so, nothing is released | |

To release by hand, run the Release workflow from the Actions tab and pick the bump. The rule lives in
[next-version.sh](.github/scripts/next-version.sh); `sh .github/scripts/next-version.sh` prints what `main` would
release now. The tag is the only place the version changes: the build stamps it into the node, `Unbrowse.app` and
both SDK packages, and the manifests in the tree stay at `0.1.0`.

## Licence

Contributions are licensed under [Apache-2.0](LICENSE), as section 5 of the licence says, with no separate agreement.
