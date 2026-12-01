#!/usr/bin/env python3
"""L3 behavioral witness for chrome-cap: runs targeted Rust unit & behavioral tests across browser, learn, and app."""
from __future__ import annotations

import pathlib
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
NODE_MANIFEST = ROOT / "unbrowse-node" / "Cargo.toml"
BROWSER_MANIFEST = ROOT / "unbrowse-node" / "crates" / "browser" / "Cargo.toml"

TESTS = [
    (BROWSER_MANIFEST, "agent-browser-core", ["--lib"], "mint_slot_caps_concurrent_launches"),
    (NODE_MANIFEST, "unbrowse-learn", ["--lib"], "in_process_resource_or_timeout_failure_does_not_spawn_program_storm"),
    (NODE_MANIFEST, "unbrowse-learn", ["--lib"], "closing_a_walk_removes_its_program_session_record"),
    (NODE_MANIFEST, "unbrowse-node-app", ["--bin", "unbrowse-node"], "open_site_browsers_evict_lru_past_cap_while_protecting_active"),
    (NODE_MANIFEST, "unbrowse-node-app", ["--bin", "unbrowse-node"], "raise_nofile_limit_lifts_soft_limit_toward_target"),
]


def main() -> int:
    for manifest, pkg, target_args, filt in TESTS:
        cmd = [
            "cargo",
            "test",
            "--locked",
            "--manifest-path",
            str(manifest),
            "-p",
            pkg,
            *target_args,
            filt,
            "--",
            "--nocapture",
        ]
        print(f"RUN: {' '.join(cmd)}", flush=True)
        r = subprocess.run(cmd, cwd=str(ROOT), capture_output=True, text=True, check=False)
        sys.stdout.write(r.stdout)
        sys.stderr.write(r.stderr)
        if r.returncode != 0:
            print(f"FAIL: {pkg} {filt} exited {r.returncode}", file=sys.stderr)
            return 1
        if f"{filt} ... ok" not in r.stdout:
            print(f"FAIL: {pkg} {filt} did not run and pass!", file=sys.stderr)
            return 1
    print("CHROME_CAP_BEHAVIORAL_OK all 5 behavioral checks passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
