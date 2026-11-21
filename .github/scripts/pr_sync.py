#!/usr/bin/env python3
"""Keeps every ready pull request into staging merged with staging, so it is always ready to merge (pr-sync.yml).

    pr_sync.py plan --repo owner/name --base staging --remote <url> --push   # merge staging into each PR, push the clean ones
    pr_sync.py start --ref <branch> --head <sha> --base-sha <sha>            # in this checkout: the merge, conflicts left in
    pr_sync.py verify --files a,b                                            # the agent's resolution holds, nothing else moved
    pr_sync.py finish --ref <branch> --files a,b --remote <url>              # commit the resolved merge and push it

A pull request is synced when it is open, ready (not a draft), from a branch of this repository, and not labelled
`no-sync`. Staging is merged in, never rebased onto: the branch may hold commits that aren't ours to rewrite, and a
squash merge into staging flattens the merge commit away. A branch that already holds staging is left alone.

A merge with no conflict is pushed as it is: the pull request's own checks run again against today's staging. A merge
with conflicts is handed to the agent job only when every conflict is text both sides changed (both modified, or both
added); a file one side deleted, a binary file or a submodule is a person's call, and is labelled `needs-deconflict`.

The agent edits the conflicted files and nothing else. `verify` refuses a resolution that leaves a conflict marker,
changes a file that had no conflict, or adds a file. AGENTS.md: a deconflicted merge re-runs the whole scorecard, so a
pushed resolution is labelled `deconflicted` and its pull request is told its scorecard is void.
"""

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile

SKIP_LABEL = "no-sync"
# Left by a resolution the agent couldn't make: the agent isn't asked again until a person clears it or the branch syncs.
HUMAN_LABEL = "needs-deconflict"
# git status --porcelain codes of an unmerged path: both modified and both added are text an agent can resolve.
TEXT_CONFLICTS = {"UU", "AA"}
UNMERGED = {"DD", "AU", "UD", "UA", "DU", "AA", "UU"}
# A bare ======= is a Markdown or RST rule as often as a marker, so the two sides' own lines are what tell.
MARKER = re.compile(r"^(?:<{7}|>{7}|\|{7})(?: |$)", re.M)
IDENTITY = ["-c", "user.name=unbrowse-pr-sync", "-c", "user.email=41898282+github-actions[bot]@users.noreply.github.com"]


def git(cwd, *args, check=True):
    r = subprocess.run(["git", *IDENTITY, *args], cwd=cwd, capture_output=True, text=True)
    if check and r.returncode != 0:
        raise RuntimeError(f"git {' '.join(args)}: {r.stderr.strip() or r.stdout.strip()}")
    return r


def is_ancestor(cwd, older, newer):
    return git(cwd, "merge-base", "--is-ancestor", older, newer, check=False).returncode == 0


def unmerged(cwd):
    """Each unmerged path and its two-letter status (UU, AA, DU, ...)."""
    out = git(cwd, "status", "--porcelain=v1", "-z").stdout
    paths = {}
    for entry in out.split("\0"):
        if len(entry) > 3 and entry[:2] in UNMERGED:
            paths[entry[3:]] = entry[:2]
    return paths


def is_text(path):
    try:
        with open(path, "rb") as f:
            data = f.read()
    except (IsADirectoryError, FileNotFoundError):
        return False
    if b"\0" in data:
        return False
    try:
        data.decode("utf-8")
    except UnicodeDecodeError:
        return False
    return True


def syncable(pr, repo):
    """Whether a pull request (as the REST API lists it) is one this keeps merged with its base."""
    labels = {label.get("name") for label in pr.get("labels") or []}
    head = pr.get("head") or {}
    return (
        pr.get("state") == "open"
        and not pr.get("draft")
        and (head.get("repo") or {}).get("full_name") == repo
        and SKIP_LABEL not in labels
    )


def try_merge(repo_dir, ref, head, base_sha, remote=None):
    """Merges base_sha into the branch at head, in a scratch work tree. Returns what happened:

    {"state": "fresh"}                     the branch already holds the base
    {"state": "merged", "sha": ...}        merged cleanly (pushed to `remote` when one is given)
    {"state": "conflict", "files": [...], "agent": bool, "why": str}
    {"state": "push_refused", "why": str}  the branch moved while this ran; the next run takes it
    """
    if is_ancestor(repo_dir, base_sha, head):
        return {"state": "fresh"}
    with tempfile.TemporaryDirectory(prefix="pr-sync-") as tmp:
        work = os.path.join(tmp, "work")
        git(repo_dir, "worktree", "add", "--detach", work, head)
        try:
            r = git(work, "merge", "--no-ff", "--no-edit", "-m", f"Merge staging into {ref}", base_sha, check=False)
            if r.returncode != 0:
                files = unmerged(work)
                if not files:
                    raise RuntimeError(f"merge failed with no conflict: {r.stderr.strip() or r.stdout.strip()}")
                human = sorted(p for p, code in files.items() if code not in TEXT_CONFLICTS or "," in p or not is_text(os.path.join(work, p)))
                git(work, "merge", "--abort", check=False)
                why = "" if not human else "a person resolves: " + ", ".join(f"{p} ({files[p]})" for p in human)
                return {"state": "conflict", "files": sorted(files), "agent": not human, "why": why}
            sha = git(work, "rev-parse", "HEAD").stdout.strip()
            if remote:
                # A plain push is a fast-forward of the branch: refused if its author pushed meanwhile, never overwriting.
                p = git(work, "push", remote, f"{sha}:refs/heads/{ref}", check=False)
                if p.returncode != 0:
                    return {"state": "push_refused", "why": p.stderr.strip()}
            return {"state": "merged", "sha": sha}
        finally:
            git(repo_dir, "worktree", "remove", "--force", work, check=False)


def start(cwd, ref, head, base_sha):
    """In the checkout at `cwd`: the branch at `head` with base_sha merged in, its conflicts left for the agent.
    Returns the conflicted files."""
    git(cwd, "checkout", "--detach", head)
    r = git(cwd, "merge", "--no-ff", "--no-commit", base_sha, check=False)
    files = unmerged(cwd)
    if r.returncode == 0 or not files:
        raise RuntimeError(f"{ref} merges {base_sha} cleanly now: nothing to resolve")
    return sorted(files)


def verify(cwd, files):
    """Problems with the agent's resolution of `files`: an empty list means it holds."""
    files = set(files)
    problems = []
    for path in sorted(files):
        full = os.path.join(cwd, path)
        if not os.path.exists(full):
            problems.append(f"{path}: removed")
            continue
        with open(full, encoding="utf-8", errors="replace") as f:
            text = f.read()
        if MARKER.search(text):
            problems.append(f"{path}: a conflict marker is left")
    # The work tree against the index: the auto-merged files are staged already, so only an edit made since shows.
    moved = {p for p in git(cwd, "diff", "--name-only", "-z").stdout.split("\0") if p} - files
    for path in sorted(moved):
        problems.append(f"{path}: changed, though it had no conflict")
    added = [p for p in git(cwd, "ls-files", "--others", "--exclude-standard", "-z").stdout.split("\0") if p]
    for path in sorted(added):
        problems.append(f"{path}: added")
    return problems


def finish(cwd, ref, files, remote):
    git(cwd, "add", "--", *files)
    if unmerged(cwd):
        raise RuntimeError("paths are still unmerged")
    message = f"Merge staging into {ref}\n\nConflicts resolved by the pr-sync agent in:\n" + "".join(f"- {f}\n" for f in files)
    git(cwd, "commit", "--no-edit", "-m", message)
    sha = git(cwd, "rev-parse", "HEAD").stdout.strip()
    git(cwd, "push", remote, f"{sha}:refs/heads/{ref}")
    return sha


def list_prs(repo, base):
    out = subprocess.run(
        ["gh", "api", "--paginate", f"repos/{repo}/pulls?state=open&base={base}&per_page=100"],
        capture_output=True, text=True, check=True,
    ).stdout
    # --paginate writes one JSON array per page, back to back.
    prs, dec, i = [], json.JSONDecoder(), 0
    while i < len(out):
        if out[i].isspace():
            i += 1
            continue
        page, i = dec.raw_decode(out, i)
        prs.extend(page)
    return prs


def plan(repo_dir, prs, repo, base_ref, remote=None):
    git(repo_dir, "fetch", "--quiet", "origin", f"+refs/heads/{base_ref}:refs/remotes/origin/{base_ref}")
    base_sha = git(repo_dir, "rev-parse", f"refs/remotes/origin/{base_ref}").stdout.strip()
    results = []
    for pr in prs:
        if not syncable(pr, repo):
            continue
        ref, number = pr["head"]["ref"], pr["number"]
        git(repo_dir, "fetch", "--quiet", "origin", f"+refs/heads/{ref}:refs/pr-sync/{number}")
        head = git(repo_dir, "rev-parse", f"refs/pr-sync/{number}").stdout.strip()
        try:
            outcome = try_merge(repo_dir, ref, head, base_sha, remote)
        except RuntimeError as e:
            outcome = {"state": "error", "why": str(e)}
        labels = sorted(label.get("name") for label in pr.get("labels") or [])
        results.append({"number": number, "ref": ref, "head": head, "base_sha": base_sha, "labels": labels, **outcome})
    return results


def outcome_text(r):
    state = r["state"]
    if state == "fresh":
        return "already holds staging"
    if state == "merged":
        return f"staging merged in, pushed `{r.get('sha', '')[:12]}`"
    if state == "conflict":
        return "conflicts: " + ", ".join(r["files"]) + (" (to the agent)" if r.get("agent") else f" ({r.get('why')})")
    if state == "push_refused":
        return "the branch moved meanwhile; the next run takes it"
    return f"error: {r.get('why')}"


def summary(results):
    lines = ["| PR | branch | result |", "| --- | --- | --- |"]
    lines += [f"| #{r['number']} | `{r['ref']}` | {outcome_text(r)} |" for r in results]
    return "\n".join(lines) + "\n"


def handoff(results):
    """Who takes each pull request next: the agent, a person, or nobody, whose `needs-deconflict` label now goes."""
    agents, people, cleared = [], [], []
    for r in results:
        held = HUMAN_LABEL in r.get("labels", [])
        if r["state"] == "conflict" and r["agent"] and not held:
            agents.append({k: r[k] for k in ("number", "ref", "head", "base_sha")})
        elif r["state"] == "conflict" and not r["agent"] and not held:
            people.append({"number": r["number"], "files": r["files"], "why": r["why"]})
        elif r["state"] in ("fresh", "merged") and held:
            cleared.append(r["number"])
    return agents, people, cleared


def main(argv=None):
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("plan")
    p.add_argument("--repo", required=True)
    p.add_argument("--base", default="staging")
    p.add_argument("--remote", help="where to push a clean merge; omitted, nothing is pushed")
    p.add_argument("--out", required=True)
    s = sub.add_parser("start")
    s.add_argument("--ref", required=True)
    s.add_argument("--head", required=True)
    s.add_argument("--base-sha", required=True)
    v = sub.add_parser("verify")
    v.add_argument("--files", required=True)
    f = sub.add_parser("finish")
    f.add_argument("--ref", required=True)
    f.add_argument("--files", required=True)
    f.add_argument("--remote", required=True)
    a = ap.parse_args(argv)
    cwd = os.getcwd()
    if a.cmd == "plan":
        results = plan(cwd, list_prs(a.repo, a.base), a.repo, a.base, a.remote)
        with open(a.out, "w") as out:
            json.dump(results, out, indent=1)
        sys.stdout.write(summary(results))
        agents, people, cleared = handoff(results)
        if os.environ.get("GITHUB_OUTPUT"):
            with open(os.environ["GITHUB_OUTPUT"], "a") as o:
                o.write(f"agent={json.dumps(agents)}\n")
                o.write(f"people={json.dumps(people)}\n")
                o.write(f"cleared={json.dumps(cleared)}\n")
        return 1 if any(r["state"] == "error" for r in results) else 0
    if a.cmd == "start":
        files = start(cwd, a.ref, a.head, a.base_sha)
        print(",".join(files))
        return 0
    if a.cmd == "verify":
        problems = verify(cwd, [x for x in a.files.split(",") if x])
        for line in problems:
            print(line)
        return 1 if problems else 0
    if a.cmd == "finish":
        print(finish(cwd, a.ref, [x for x in a.files.split(",") if x], a.remote))
        return 0
    return 2


if __name__ == "__main__":
    sys.exit(main())
