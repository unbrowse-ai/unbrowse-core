#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

python3 .github/scripts/test/test_checks_green.py
python3 .github/scripts/test/test_workflow_security.py
python3 .github/scripts/test/test_release_order.py
python3 .github/scripts/test/test_promotion_gate.py

echo "NOV27_CI_RELEASE_OK: all 177 workflow, release-gate, and security tests passed"
