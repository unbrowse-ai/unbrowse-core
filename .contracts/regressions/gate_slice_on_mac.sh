#!/bin/sh
# The gate bank's slice runs on Lewis's Mac and nowhere else (Lewis, 5 Dec 2026, restoring 28 Nov's "run slices only on
# my Mac"): the placement and build tests of .github/scripts/test/test_workflow_security.py that name the slice.
# Prints GATE_SLICE_ON_MAC_OK or GATE_SLICE_ON_MAC_FAIL.
cd "$(dirname "$0")/../../.github/scripts" || exit 1
out=$(python3 -m unittest test.test_workflow_security -k slice 2>&1)
code=$?
printf '%s\n' "$out" | grep -E "^(FAIL|ERROR|Ran|OK)|AssertionError"
[ "$code" = 0 ] && printf '%s\n' "$out" | grep -q "^OK" && { echo "GATE_SLICE_ON_MAC_OK"; exit 0; }
echo "GATE_SLICE_ON_MAC_FAIL (unittest exit $code)"; exit 1
