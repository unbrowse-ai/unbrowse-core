#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
export CARGO_PROFILE_DEV_DEBUG="${CARGO_PROFILE_DEV_DEBUG:-line-tables-only}"
export CARGO_INCREMENTAL="${CARGO_INCREMENTAL:-0}"

cargo test --locked --manifest-path "$ROOT/unbrowse-node/Cargo.toml" \
  -p unbrowse-node-app --bin unbrowse-node -- \
  listing_budget::tests:: \
  rpc::tests::a_write_that_doesnt_fit_the_budget_it_runs_in_is_refused_and_takes_nothing \
  chain::coins::tests::twap_drift_samples_only_for_funded_active_auto_stakes_within_budget

echo "NOV27_CHAIN_BUDGET_OK: all Batch 4 M3/M4 regression tests passed"
