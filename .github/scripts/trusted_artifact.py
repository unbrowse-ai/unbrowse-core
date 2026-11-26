#!/usr/bin/env python3
"""Which artifact of this repository the promotion gate may read: the one reader promotion-gate.sh asks (UNB-300).

    trusted_artifact.py --repo R --name coverage-summary-<tree> --tree <tree>
        Prints the id of the newest artifact of that name that the tree's own code made on a branch that ships, or
        nothing (and why, on stderr) when none was. Exit 0 either way: a missing artifact is UNMEASURED, which the
        gate refuses.

An artifact's name is only a name. Any run of any branch may upload `gate-bank-full-<tree>` for a tree it is not, and
the promotion gate once read the newest of that name and printed PROMOTION_OK on a forged results.jsonl uploaded by a
canary branch's run (red team 45483563819, 25 Nov 2026). So an artifact counts only when the run that made it:

  - is a workflow that measures that part (SOURCES below), started by the event that runs it on a branch that ships;
  - ran on a commit whose tree is the tree the name claims: the same tree is the same workflows, bank and judges, so
    the artifact is what that code measured, never what another branch's code wrote under its name;
  - belongs to this repository (not a fork's pull request run).
"""
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys

# name prefix -> the (workflow file, event, branch pattern) runs that measure it for a promotion.
SOURCES = {
    "coverage-summary-": [(".github/workflows/coverage.yml", "push", r"staging|release/.+")],
    "gate-bank-full-": [(".github/workflows/gate-bank.yml", "push", r"release/.+"),
                        (".github/workflows/gate-bank.yml", "schedule", r"staging")],
    "gate-1k-": [(".github/workflows/gate-1k.yml", "push", r"release/.+")],
}


def sources(name: str) -> list[tuple[str, str, str]]:
    for prefix, kinds in SOURCES.items():
        if name.startswith(prefix):
            return kinds
    return []


def why_not(run: dict, tree_of: str | None, name: str, tree: str, repo: str) -> str | None:
    """None when this run may stand for `name`; else why it may not."""
    if not name.endswith(tree):
        return f"the name {name} is not for tree {tree}"
    if (run.get("repository") or {}).get("full_name") != repo or (run.get("head_repository") or {}).get("full_name") != repo:
        return "made by a run of another repository"
    kinds = sources(name)
    if not any(run.get("path") == path and run.get("event") == event and re.fullmatch(branch, run.get("head_branch") or "")
               for path, event, branch in kinds):
        return (f"made by {run.get('path')} on {run.get('event')} of {run.get('head_branch')}, not a run that measures "
                f"it ({'; '.join(f'{p} on {e} of {b}' for p, e, b in kinds) or 'none known'})")
    if tree_of != tree:
        return f"made on commit {str(run.get('head_sha'))[:12]}, whose tree {str(tree_of)[:12]} is not {tree[:12]}"
    return None


def pick(artifacts: list[dict], api, name: str, tree: str, repo: str) -> tuple[int | None, list[str]]:
    """The newest trusted artifact's id, and a line for each one passed over."""
    passed = []
    for art in sorted(artifacts, key=lambda a: a.get("created_at") or "", reverse=True):
        if art.get("expired") or art.get("name") != name:
            continue
        run_id = (art.get("workflow_run") or {}).get("id")
        if not run_id:
            passed.append(f"artifact {art.get('id')}: no run named")
            continue
        run = api(f"repos/{repo}/actions/runs/{run_id}")
        sha = run.get("head_sha")
        tree_of = (api(f"repos/{repo}/git/commits/{sha}").get("tree") or {}).get("sha") if sha else None
        why = why_not(run, tree_of, name, tree, repo)
        if why is None:
            return art["id"], passed
        passed.append(f"artifact {art.get('id')} (run {run_id}): {why}")
    return None, passed


def gh_api(path: str) -> dict:
    out = subprocess.run(["gh", "api", path], capture_output=True, text=True, check=True).stdout
    return json.loads(out)


def main(argv: list[str]) -> int:
    p = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    p.add_argument("--repo", required=True)
    p.add_argument("--name", required=True)
    p.add_argument("--tree", required=True)
    a = p.parse_args(argv)
    listing = gh_api(f"repos/{a.repo}/actions/artifacts?name={a.name}&per_page=100")
    got, passed = pick(listing.get("artifacts") or [], gh_api, a.name, a.tree, a.repo)
    for line in passed:
        print(f"not read: {line}", file=sys.stderr)
    if got is not None:
        print(got)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
