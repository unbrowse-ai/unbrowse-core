#!/usr/bin/env python3
"""Trace bench/<scope> commit statuses across recent commits on a branch and pinpoint the last green bench commit."""

from __future__ import annotations

import argparse
import json
import subprocess
import sys


def summarize(rows: list[dict], context: str = "bench/slice") -> dict:
    """Given commits newest-first with their statuses, return the last green commit for `context` and commits since."""
    entries = []
    last_green = None
    commits_since_green = None
    for idx, row in enumerate(rows):
        matched = next((s for s in row.get("statuses") or [] if s.get("context") == context), None)
        entry = {
            "sha": row["sha"],
            "subject": row.get("subject", ""),
            "state": matched.get("state") if matched else "unmeasured",
            "description": matched.get("description", "") if matched else "",
            "target_url": matched.get("target_url", "") if matched else "",
        }
        entries.append(entry)
        if last_green is None and entry["state"] == "success":
            last_green = entry
            commits_since_green = idx
    return {
        "context": context,
        "last_green": last_green,
        "commits_since_green": commits_since_green,
        "entries": entries,
    }


def fetch_commits(repo: str, branch: str, limit: int) -> list[dict]:
    raw = subprocess.check_output(
        ["gh", "api", f"repos/{repo}/commits?sha={branch}&per_page={limit}"],
        text=True,
    )
    commits = json.loads(raw)
    rows = []
    for c in commits:
        sha = c["sha"]
        subject = (c.get("commit", {}).get("message") or "").splitlines()[0]
        st_raw = subprocess.check_output(
            ["gh", "api", f"repos/{repo}/commits/{sha}/status"],
            text=True,
        )
        statuses = json.loads(st_raw).get("statuses") or []
        rows.append({"sha": sha[:10], "subject": subject, "statuses": statuses})
    return rows


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--repo", default="unbrowse-ai/unbrowse-core")
    ap.add_argument("--branch", default="staging")
    ap.add_argument("--context", default="bench/slice")
    ap.add_argument("--limit", type=int, default=20)
    ap.add_argument("--json", action="store_true", dest="as_json")
    args = ap.parse_args(argv)

    rows = fetch_commits(args.repo, args.branch, args.limit)
    out = summarize(rows, context=args.context)
    if args.as_json:
        print(json.dumps(out, indent=2))
        return 0

    lg = out["last_green"]
    if lg:
        print(f"LAST_GREEN {args.context}: {lg['sha']} ({out['commits_since_green']} commits behind {args.branch}) — {lg['description']} {lg['target_url']}")
    else:
        print(f"LAST_GREEN {args.context}: none in last {args.limit} commits on {args.branch}")
    for e in out["entries"]:
        print(f"  {e['sha']}  [{e['state']:10}]  {e['description'][:60]:60}  {e['subject'][:60]}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
