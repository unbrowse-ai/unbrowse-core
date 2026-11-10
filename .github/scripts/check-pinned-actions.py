#!/usr/bin/env python3
"""Reject mutable action references in workflows and composite actions."""

from pathlib import Path
import re
import sys
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen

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


def action_files() -> list[Path]:
    ignored = {"node_modules", "target", "vendor", ".git"}
    return sorted(path for path in ROOT.rglob("action.y*ml") if not any(part in ignored for part in path.parts))


def check_upstream(path: Path) -> list[str]:
    errors = []
    for line_number, line in enumerate(path.read_text().splitlines(), 1):
        match = re.match(r"^\s*(?:-\s*)?uses:\s*([^\s#]+)", line)
        if not match or match.group(1).startswith("./"):
            continue
        repo_ref = match.group(1)
        repo, ref = repo_ref.split("@", 1) if "@" in repo_ref else ("", "")
        if not re.fullmatch(r"[^/]+/[^/]+", repo) or not re.fullmatch(r"[0-9a-fA-F]{40}", ref):
            continue
        url = f"https://api.github.com/repos/{repo}/commits/{ref}"
        request = Request(url, headers={"Accept": "application/vnd.github+json", "User-Agent": "unbrowse-pinned-action-check"})
        try:
            with urlopen(request, timeout=15) as response:
                if response.status != 200:
                    raise URLError(f"HTTP {response.status}")
        except (HTTPError, URLError, TimeoutError) as error:
            errors.append(f"{path.relative_to(ROOT)}:{line_number}: {repo}@{ref} does not resolve upstream: {error}")
    return errors


def main() -> int:
    verify_upstream = "--verify-upstream" in sys.argv[1:]
    files = [path for directory in WORKFLOW_DIRS for path in sorted(directory.glob("*.y*ml"))] + action_files()
    files = sorted(set(files))
    errors = [error for path in files for error in check(path)]
    if verify_upstream:
        errors.extend(error for path in files for error in check_upstream(path))
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    print("All actions use immutable commit SHAs or local paths." + ("; upstream SHAs verified." if verify_upstream else ""))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
