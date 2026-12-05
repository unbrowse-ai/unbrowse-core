#!/usr/bin/env python3
"""Fresh seeds passes on a tree without unbrowse-settlement (staging since #1107 scrubbed the contracts).

The job's steps run in unbrowse-settlement by default. With that folder gone, GitHub can't start bash there and the
night fails ("An error occurred trying to start process '/usr/bin/bash' with working directory
'.../unbrowse-settlement'. No such file or directory", run 47450897127). Every step that would run there, or reads
the contracts, must wait on a check that the folder is present, as coverage.yml's settlement job does.

Prints FRESH_SEEDS_OK, or FRESH_SEEDS_FAIL naming each unguarded step, and exits non-zero on a failure.
"""
import sys
from pathlib import Path

import yaml

root = Path(__file__).resolve().parents[2]
flow = yaml.safe_load((root / ".github/workflows/fresh-seeds.yml").read_text())
job = flow["jobs"]["contracts"]
default_dir = job.get("defaults", {}).get("run", {}).get("working-directory")
steps = job["steps"]

probe = [s for s in steps if s.get("id") == "present"]
bad = []
if not probe:
    bad.append("no step with id `present` checks for unbrowse-settlement")
else:
    p = probe[0]
    if "unbrowse-settlement" in str(p.get("working-directory", default_dir)):
        bad.append("the `present` check itself runs inside unbrowse-settlement")
    if "-d unbrowse-settlement" not in p.get("run", ""):
        bad.append("the `present` check doesn't test for the folder")

for s in steps:
    if s is (probe[0] if probe else None) or str(s.get("uses", "")).startswith("actions/checkout@"):
        continue
    name = s.get("name") or s.get("uses")
    if "steps.present.outputs.ok == 'true'" not in str(s.get("if", "")):
        bad.append(f"step `{name}` runs whether or not unbrowse-settlement is there")

if bad:
    print("FRESH_SEEDS_FAIL: " + "; ".join(bad))
    sys.exit(1)
print(f"FRESH_SEEDS_OK: {len(steps)} steps, all but checkout and the check wait on unbrowse-settlement being there")
