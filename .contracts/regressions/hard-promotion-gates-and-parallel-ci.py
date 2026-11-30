#!/usr/bin/env python3
import pathlib
import subprocess
import sys
import yaml

ROOT = pathlib.Path(__file__).resolve().parents[2]
errors = []

promote_rc = (ROOT / ".github/workflows/promote-rc.yml").read_text(encoding="utf-8")
promo_gate = (ROOT / ".github/workflows/promotion-gate.yml").read_text(encoding="utf-8")
gate_bank = (ROOT / ".github/workflows/gate-bank.yml").read_text(encoding="utf-8")
gate_1k = (ROOT / ".github/workflows/gate-1k.yml").read_text(encoding="utf-8")
coverage = (ROOT / ".github/workflows/coverage.yml").read_text(encoding="utf-8")

for name, text in [
    ("promote-rc.yml", promote_rc),
    ("promotion-gate.yml", promo_gate),
    ("gate-bank.yml", gate_bank),
    ("gate-1k.yml", gate_1k),
    ("coverage.yml", coverage),
]:
    try:
        yaml.safe_load(text)
    except Exception as e:
        errors.append(f"{name}: invalid YAML: {e}")

# 1. Hard promotion gates in promote-rc.yml before merge
if "checks_green.py" not in promote_rc or "promotion-gate.sh" not in promote_rc:
    errors.append("promote-rc.yml must enforce checks_green.py and promotion-gate.sh before merging to main")
if "actions: read" not in promote_rc:
    errors.append("promote-rc.yml must grant actions: read so checks_green.py and promotion-gate.sh can read CI/bench artifacts")

# 2. promotion-gate.yml resolves *-promote branches back to their source release/X.Y commit and verifies tree equality
if "-promote" not in promo_gate:
    errors.append("promotion-gate.yml must resolve release/X.Y-promote branches to their source release/X.Y commit and verify tree equality")

# 3. gate-bank.yml builds node once for top1k shards and gate-1k.yml defaults to 40 shards
gb_data = yaml.safe_load(gate_bank) or {}
if "build-top1k" not in gb_data.get("jobs", {}):
    errors.append("gate-bank.yml must have a shared build-top1k job so top1k shards do not compile Rust N times")
if 'default: "40"' not in gate_1k and "default: '40'" not in gate_1k:
    errors.append("gate-1k.yml should default to 40 parallel shards")

# 4. coverage.yml caches cargo-llvm-cov binary
if "cargo-llvm-cov-${{ runner.os }}" not in coverage:
    errors.append("coverage.yml must cache ~/.cargo/bin/cargo-llvm-cov across runs")

# 5. All repo workflow security & placement tests must pass
for test_file in [
    "test_pinned_actions.py",
    "test_place_jobs.py",
    "test_check_signing_jobs.py",
]:
    res = subprocess.run(
        [sys.executable, "-m", "unittest", "discover", "-s", ".github/scripts/test", "-p", test_file],
        cwd=str(ROOT),
        capture_output=True,
        text=True,
    )
    if res.returncode != 0:
        errors.append(f"{test_file} failed:\n{res.stderr}\n{res.stdout}")

boat_res = subprocess.run(
    [sys.executable, ".github/scripts/test/test_workflow_security.py", "-k", "test_linux_x64_runs_on_boat"],
    cwd=str(ROOT),
    capture_output=True,
    text=True,
)
if boat_res.returncode != 0:
    errors.append(f"test_linux_x64_runs_on_boat failed:\n{boat_res.stderr}\n{boat_res.stdout}")

if errors:
    print("GATES_PARALLEL_FAIL:")
    for e in errors:
        print(f"  - {e}")
    sys.exit(1)

print("GATES_PARALLEL_OK hard promotion gates enforced, top1k build shared across 40 shards, cargo-llvm-cov cached, all workflow security tests green")
