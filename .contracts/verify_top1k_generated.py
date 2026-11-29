#!/usr/bin/env python3
"""The whole top-1k benchmark is contracts: every task the bank makes is a qualified contract of the bench.

    verify_top1k_generated.py [bench-dir]

1. The bank (`test-banks/popular-sites/top-1000.json`) is generated afresh, with every site's further actions
   (`bench_contracts.py init --actions`), into a scratch bench; its contract names are the bench's, exactly.
2. Every contract of the bench carries how it was seen to fail (`qualified`): none is unproven.
3. The verdict code every contract runs can fail each way it says it can (`test_bench_contracts.py`: no route learned,
   warm slower than its cold, a nonsense value answered, an action's warm slower than its own cold, a wall).

Exit 0 when all three hold; 1 naming what does not. The bench defaults to ~/.unbrowse-bench/top1k-all.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
GATE = ROOT / "test-banks" / "gate"
BANK = ROOT / "test-banks" / "popular-sites" / "top-1000.json"


def names(bench: Path) -> set[str]:
    return {p.stem for p in (bench / ".contracts" / "regressions").glob("*.json")}


def main() -> int:
    bench = Path(sys.argv[1] if len(sys.argv) > 1 else os.path.expanduser("~/.unbrowse-bench/top1k-all"))
    problems: list[str] = []
    if not (bench / ".contracts" / "regressions").is_dir():
        print(f"NOT GENERATED: no bench at {bench}")
        return 1
    with tempfile.TemporaryDirectory(prefix="top1k-gen-") as tmp:
        fresh = Path(tmp) / "bench"
        made = subprocess.run([sys.executable, str(GATE / "bench_contracts.py"), "init", "--bench-dir", str(fresh),
                               "--bank", str(BANK), "--actions"], capture_output=True, text=True)
        if made.returncode != 0:
            print(f"NOT GENERATED: init failed: {(made.stdout + made.stderr)[-400:]}")
            return 1
        want, have = names(fresh), names(bench)
    if want != have:
        problems.append(f"the bench's contracts are not the bank's: {len(want - have)} missing (e.g. {sorted(want - have)[:3]}), "
                        f"{len(have - want)} extra (e.g. {sorted(have - want)[:3]})")
    unproven = [p.stem for p in sorted((bench / ".contracts" / "regressions").glob("*.json")) if "qualified" not in json.loads(p.read_text())]
    if unproven:
        problems.append(f"{len(unproven)} contract(s) never seen to fail (run `bench_contracts.py qualify`): {unproven[:5]}")
    verdicts = subprocess.run([sys.executable, "-m", "unittest", "-q", "test_bench_contracts"], cwd=GATE, capture_output=True, text=True)
    last = (verdicts.stdout + verdicts.stderr).strip().splitlines()[-1:] or [""]
    if verdicts.returncode != 0:
        problems.append(f"the verdict code's own tests fail: {last[0]}")
    print(f"bank: {len(want)} contracts; bench {bench}: {len(have)}, {len(have) - len(unproven)} qualified; verdict tests: {last[0]}")
    for p in problems:
        print(f"BROKEN {p}")
    print("GENERATED" if not problems else "NOT GENERATED")
    return 0 if not problems else 1


if __name__ == "__main__":
    sys.exit(main())
