#!/usr/bin/env python3
"""Reject mutable action references in workflows and composite actions."""

from pathlib import Path
import json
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
        ref = repo_ref.rsplit("@", 1)[-1] if "@" in repo_ref else ""
        parts = repo_ref.rsplit("@", 1)[0].split("/") if "@" in repo_ref else []
        if len(parts) < 2 or not re.fullmatch(r"[0-9a-fA-F]{40}", ref):
            errors.append(f"{path.relative_to(ROOT)}:{line_number}: cannot verify upstream action reference: {repo_ref}")
            continue
        repo = "/".join(parts[:2])
        # `commits/<sha>` also returns fork-only commits. Require ancestry from upstream's default branch.
        url = f"https://api.github.com/repos/{repo}"
        request = Request(url, headers={"Accept": "application/vnd.github+json", "User-Agent": "unbrowse-pinned-action-check"})
        try:
            with urlopen(request, timeout=15) as response:
                default_branch = json.load(response)["default_branch"]
            compare = Request(f"https://api.github.com/repos/{repo}/compare/{default_branch}...{ref}", headers={"Accept": "application/vnd.github+json", "User-Agent": "unbrowse-pinned-action-check"})
            with urlopen(compare, timeout=15) as response:
                status = json.load(response).get("status")
            if status not in {"behind", "identical"}:
                raise URLError(f"SHA is not reachable from upstream default branch (compare status {status})")
            if len(parts) > 2:
                subpath = "/".join(parts[2:])
                content = Request(f"https://api.github.com/repos/{repo}/contents/{subpath}?ref={ref}", headers={"Accept": "application/vnd.github+json", "User-Agent": "unbrowse-pinned-action-check"})
                with urlopen(content, timeout=15) as response:
                    if response.status != 200:
                        raise URLError("sub-path does not exist at pinned commit")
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
