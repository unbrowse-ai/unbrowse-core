#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
export CARGO_PROFILE_DEV_DEBUG="${CARGO_PROFILE_DEV_DEBUG:-line-tables-only}"
export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"

cargo test --locked --manifest-path "$ROOT/unbrowse-node/Cargo.toml" -p unbrowse-core --lib \
  age_store::tests::concurrent_first_run_age_stores_preserve_one_sealed_identity_and_key

cargo test --locked --manifest-path "$ROOT/unbrowse-node/Cargo.toml" -p unbrowse-node-app --bin unb -- --exact \
  tests::first_run_helpers_cover_version_help_token_fallback_do_poll_terms_and_browser_fetch

cargo test --locked --manifest-path "$ROOT/unbrowse-node/Cargo.toml" -p unbrowse-node-app --bin unbrowse-node -- --exact \
  tests::running_release_node_using_age_keystore_blocks_shell_key_replacement

cargo test --locked --manifest-path "$ROOT/unbrowse-node/Cargo.toml" -p unbrowse-node-app --test cli_node -- --exact \
  connect_dry_run_changes_nothing_and_a_wrong_word_gets_the_usage

(cd "$ROOT/unbrowse-sdk/python" && python3 -m unittest tests.test_cli_main.Cli.test_help_all_prints_usage_and_returns_0)
(cd "$ROOT/unbrowse-sdk/typescript" && npm run build && node --test test/cli-run.test.mjs test/cli-skill.test.mjs test/npm-install.test.mjs)
python3 "$ROOT/.contracts/regressions/simple-mode-core.py"
ZIG_BIN=""
if command -v zig >/dev/null 2>&1; then
  ZIG_BIN="$(command -v zig)"
elif [ -x "$HOME/.local/zig/zig" ]; then
  ZIG_BIN="$HOME/.local/zig/zig"
fi
if [ -n "$ZIG_BIN" ]; then
  (cd "$ROOT/unbrowse-node/window" && "$ZIG_BIN" build test)
fi

echo "NOV27_CLI_KEYSTORE_WINDOW_OK: all Batch 3 regression checks passed"
