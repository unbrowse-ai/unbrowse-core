#!/usr/bin/env python3
"""Reject mutable action references in every repository workflow."""

from pathlib import Path
import re
import sys

ROOT = Path(__file__).resolve().parents[2]
WORKFLOW_DIRS = (ROOT / ".github/workflows", ROOT / "unbrowse-browser/.github/workflows")
PIN = re.compile(r"^[^\s@]+@[0-9a-fA-F]{40}\s+#\s+\S.*$")


def check(path: Path) -> list[str]:
    errors = []
    for line_number, line in enumerate(path.read_text().splitlines(), 1):
        match = re.match(r"^\s*(?:-\s*)?uses:\s*(.*?)\s*$", line)
        if not match:
            continue
        ref = match.group(1)
        if ref.startswith("./"):
            continue
        if not PIN.fullmatch(ref):
            errors.append(f"{path.resolve().relative_to(ROOT) if path.resolve().is_relative_to(ROOT) else path.name}:{line_number}: mutable or invalid uses: {ref}")
    return errors


def main() -> int:
    errors = [error for directory in WORKFLOW_DIRS for path in sorted(directory.glob("*.y*ml")) for error in check(path)]
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print("All workflow actions use immutable commit SHAs or local paths.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
