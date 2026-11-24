#!/bin/bash
# The gate bank's verdict (UNB-208, UNB-300 (b)): the one way a run of the bank becomes a job's conclusion. Every
# workflow that runs the bank (gate-bank.yml, pr-agent-checks.yml) and the fake-green canary (fake_green_canary.py)
# call this, so a verdict reads the same everywhere and the step's exit is the verdict's.
#
#   bank_verdict.sh <slice|full> <gate folder>
#
# The folder holds runs/ (the clients' and judges' output, run_gate.py prepare and judges). Writes results.jsonl,
# score.md and verdict.md there, the verdict to the step summary, and the tree (and ok=true on GATE_OK) to GITHUB_OUTPUT. Exits 0 only when the
# promotion gate printed PROMOTION_OK (and then prints GATE_OK); any refusal, crash or missing verdict exits non-zero.
# Nothing here may swallow a status: the nightly whole bank once exited 0 on PROMOTION_REFUSED (run 45323992199).
set -u

scope=${1:-}
gate=${2:-}
case "$scope" in
  slice) pick=(--slice test-banks/gate/slice.json) ;;
  full) pick=() ;;
  *) echo "::error::bank_verdict.sh: the scope is slice or full, not '$scope'"; exit 2 ;;
esac
[ -n "$gate" ] || { echo "::error::bank_verdict.sh: no gate folder"; exit 2; }

tree=$(git rev-parse 'HEAD^{tree}')
[ -z "${GITHUB_OUTPUT:-}" ] || echo "tree=$tree" >> "$GITHUB_OUTPUT"
mkdir -p "$gate/runs"
: > "$gate/results.jsonl"
rm -f "$gate/verdict.md"

python3 -I test-banks/gate/run_gate.py collect --dir "$gate/runs" --out "$gate/results.jsonl" ||
  { echo "::error title=Gate bank ($scope) has no verdict::reading the runs failed"; exit 1; }
python3 -I test-banks/gate/run_gate.py score --out "$gate/results.jsonl" "${pick[@]}" --md "$gate/score.md" > /dev/null ||
  { echo "::error title=Gate bank ($scope) has no verdict::scoring the runs failed"; exit 1; }
status=0
python3 -I .github/scripts/promotion_gate.py check --tasks-only --bank-results "$gate/results.jsonl" "${pick[@]}" \
  --md "$gate/verdict.md" || status=$?
[ -z "${GITHUB_STEP_SUMMARY:-}" ] ||
  { echo "### Gate bank ($scope), tree \`$tree\`"; cat "$gate/verdict.md" "$gate/score.md" 2>/dev/null; } >> "$GITHUB_STEP_SUMMARY"

# The conclusion is the verdict line, and only that line: an exit 0 without PROMOTION_OK is no verdict.
if [ "$status" = 0 ] && grep -qx 'PROMOTION_OK' "$gate/verdict.md" 2>/dev/null; then
  [ -z "${GITHUB_OUTPUT:-}" ] || echo "ok=true" >> "$GITHUB_OUTPUT"
  echo "GATE_OK scope=$scope tree=${tree::12}"
  exit 0
fi
said=$(grep -m1 -o 'PROMOTION_REFUSED.*' "$gate/verdict.md" 2>/dev/null || echo "the gate exited $status with no verdict")
echo "::error title=Gate bank ($scope) refused::$said"
[ "$status" != 0 ] || status=1
exit "$status"
