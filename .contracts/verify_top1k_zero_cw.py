#!/usr/bin/env python3
"""No answer of the whole top-1k benchmark is confidently wrong, and every passing warm answered without the browser.

    verify_top1k_zero_cw.py [bench-dir]

Reads each contract's evidence (`evidence/<name>.json`, written by `bench_contracts.py exec`). Confidently wrong is
the task gate's worst class (wrong data handed back as an answer): it must be 0. A warm (a site's warm, its third
value, its nonsense twin, an action's warm) that passed must have run with no browser, as its claim says. Every
contract must have run: an unrun one says nothing, so this check cannot pass on a bench nobody ran. Exit 0 when all
hold; 1 naming the confidently wrong, the warms that needed the browser, and how many are unrun.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import sys

RATCHET = "top1k-pass-ratchet"
WARM = ("-warm", "-none", "-again")


def main() -> int:
    bench = Path(sys.argv[1] if len(sys.argv) > 1 else os.path.expanduser("~/.unbrowse-bench/top1k-all"))
    reg = bench / ".contracts" / "regressions"
    if not reg.is_dir():
        print(f"NOT CHECKED: no bench at {bench}")
        return 1
    names = sorted(p.stem for p in reg.glob("*.json") if p.stem != RATCHET)
    cr = bench / ".contract-runs" / "check-results.json"
    history = json.loads(cr.read_text()) if cr.is_file() else {}
    unrun = [n for n in names if n not in history]
    wrong, browsed = [], []
    for n in names:
        path = bench / "evidence" / f"{n}.json"
        if not path.is_file():
            continue
        ev = json.loads(path.read_text())
        if ev.get("outcome") == "confidently_wrong":
            wrong.append(n)
        if n.endswith(WARM) and ev.get("passed") and (ev.get("browsed") or ev.get("warm_browser")):
            browsed.append(n)
    print(f"{len(names)} contracts: {len(names) - len(unrun)} run, {len(unrun)} unrun; confidently wrong {len(wrong)}; "
          f"passing warms that needed the browser {len(browsed)}")
    if wrong:
        print(f"confidently wrong: {wrong[:20]}")
    if browsed:
        print(f"warms that needed the browser: {browsed[:20]}")
    ok = not unrun and not wrong and not browsed
    print("ZERO CONFIDENTLY WRONG" if ok else "NOT CLEAN")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
