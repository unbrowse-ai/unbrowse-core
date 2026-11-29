#!/usr/bin/env python3
"""Every contract of the whole top-1k benchmark passes on its latest run.

    verify_top1k_all_pass.py [bench-dir]

Reads the bench's own record (`.contract-runs/check-results.json`, written by `bench_contracts.py run`) against its
contracts (`.contracts/regressions/`). A contract passes when its latest status is PASS and its judge did not reject
completion or accuracy. A site's wall (a bot check,
a sign-in, a region) is set aside and counted apart, never as a pass, as the task gate counts it: a contract whose
evidence names a wall is excluded from the total, and so are the twins its wall blocked. Every other contract must
pass; one unrun, failed or blocked by a failed cold is not. Exit 0 only when every one passes; 1 with the counts by
action and phase, and the first failing names.
"""
from __future__ import annotations

import collections
import json
import os
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "test-banks" / "gate"))
from run_gate import explicit_judge_rejection

RATCHET = "top1k-pass-ratchet"


def kind_of(name: str) -> str:
    for action in ("detail", "next", "section"):
        if f"-{action}-" in name:
            return f"{action}-{name.rsplit('-', 1)[1]}"
    return name.rsplit("-", 1)[1]


def main() -> int:
    bench = Path(sys.argv[1] if len(sys.argv) > 1 else os.path.expanduser("~/.unbrowse-bench/top1k-all"))
    reg = bench / ".contracts" / "regressions"
    if not reg.is_dir():
        print(f"NOT PASSING: no bench at {bench}")
        return 1
    names = sorted(p.stem for p in reg.glob("*.json") if p.stem != RATCHET)
    cr = bench / ".contract-runs" / "check-results.json"
    history = json.loads(cr.read_text()) if cr.is_file() else {}
    evidence = lambda n: json.loads((bench / "evidence" / f"{n}.json").read_text()) if (bench / "evidence" / f"{n}.json").is_file() else {}
    walled = {n for n in names if evidence(n).get("wall_kind")}
    # A twin its cold's wall blocked is set aside with it.
    walled |= {n for n in names if history.get(n, {}).get("status") == "BLOCKED"
               and any(n.startswith(w.rsplit("-", 1)[0] + "-") for w in walled)}
    counted = [n for n in names if n not in walled]
    by = collections.defaultdict(collections.Counter)
    failing: list[str] = []
    for n in counted:
        status = history.get(n, {}).get("status", "UNRUN")
        if status == "PASS" and explicit_judge_rejection(evidence(n).get("judge")):
            status = "FAIL"
        by[kind_of(n)][status] += 1
        if status != "PASS":
            failing.append(n)
    for k in sorted(by):
        print(f"  {k:14} {dict(by[k])}")
    print(f"{len(names)} contracts: {len(counted) - len(failing)} pass, {len(failing)} do not, {len(walled)} set aside at a wall")
    if failing:
        print(f"first not passing: {failing[:10]}")
    print("ALL PASS" if not failing else "NOT PASSING")
    return 0 if not failing else 1


if __name__ == "__main__":
    sys.exit(main())
