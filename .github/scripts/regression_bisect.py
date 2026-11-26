"""A task that flips from right to not right on staging is bisected with the QA runner, and the first bad commit is
named on its pull request and on the ticket (UNB-300 (g)).

  regression_bisect.py flips --results results.jsonl --repo OWNER/NAME --sha SHA [--runs 20] [--max-tasks 2]
      the bank tasks not right in results.jsonl that were right on the newest earlier staging run that ran them
      (gate-bank.yml and qa.yml runs on staging, their gate-bank-* artifacts); prints a JSON list of
      {"task", "good", "bad"} for a matrix
  regression_bisect.py plan --good G --bad B [--max 8]
      the first-parent commits after G up to B, at most --max of them (evenly taken, B always among them), with G
      itself first so it is judged again on this run's runner; prints a JSON list of {"sha"}
  regression_bisect.py verdict --task T --commits '<plan JSON>' --results-dir D [--md out.md] [--json out.json]
      reads each commit's qa-runner-<sha>/results.jsonl and names the first bad commit, or says why there is none
  regression_bisect.py comment --verdict out.json --repo OWNER/NAME --ticket UNB-n
      the verdict on the first bad commit's pull request (gh) and on the ticket (Linear's API, LINEAR_API_KEY); a
      comment that could not be left is a red step, never a quiet one

A single run cannot tell a flake from a regression (IMDb, c93b7af0e, QA runner run 45459516917): the good end is judged
again, and a verdict stands only when the good end is right and the bad end is not, on this run. A sequence that goes
right, wrong, right has no one boundary (ESPN on staging, 25 Nov 2026), and the verdict says so instead of naming one.
"""
import argparse
import io
import json
import os
import pathlib
import subprocess
import sys
import urllib.request
import zipfile

LINEAR_API = "https://api.linear.app/graphql"


def outcomes(lines):
    """id -> the outcome or class of its last line in a results.jsonl (the runner writes `class`, the gate `outcome`)."""
    out = {}
    for line in lines:
        if not line.strip():
            continue
        r = json.loads(line)
        out[r["id"]] = r.get("class") or r.get("outcome")
    return out


def find_flips(now, earlier, max_tasks=2):
    """now: id -> outcome on this run. earlier: [(sha, {id: outcome})], newest first. A flip is a task not right now
    whose newest earlier verdict was right; good is that run's commit."""
    flips = []
    for tid, out in sorted(now.items()):
        if out == "right":
            continue
        for sha, seen in earlier:
            if tid in seen:
                if seen[tid] == "right":
                    flips.append({"task": tid, "good": sha})
                break
    return flips[:max_tasks]


def plan(commits, good, limit=8):
    """commits: first-parent commits after good, oldest first, ending with bad. At most `limit`, evenly taken, the last
    always kept; good first."""
    if not commits:
        return [good]
    if len(commits) > limit:
        step = len(commits) / limit
        picked = sorted({int(i * step) for i in range(limit - 1)} | {len(commits) - 1})
        commits = [commits[i] for i in picked]
    return [good] + commits


def verdict(task, commits, results):
    """commits: oldest first, the good end first. results: sha -> class or None (no result). Returns a dict."""
    seq = [(sha, results.get(sha)) for sha in commits]
    v = {"task": task, "sequence": [{"sha": s, "class": c} for s, c in seq], "first_bad": None, "last_good": None}
    # infra and not_run are no verdict on that commit, never a bad one.
    missing = [s for s, c in seq if c in (None, "infra", "not_run")]
    if missing:
        v["why"] = (f"no runner verdict for {len(missing)} commit(s) ({', '.join(m[:9] for m in missing)}: no result, "
                    "infra or not run): no first bad commit can be named")
        return v
    if seq[0][1] != "right":
        v["why"] = (f"the good end {seq[0][0][:9]} is {seq[0][1]} on this run's runner, not right: a flake or a site "
                    "that moved, not a regression any commit made")
        return v
    if seq[-1][1] == "right":
        v["why"] = f"the bad end {seq[-1][0][:9]} is right on this run's runner: the red verdict was a flake"
        return v
    first = next(i for i, (_, c) in enumerate(seq) if c != "right")
    if any(c == "right" for _, c in seq[first:]):
        v["why"] = ("right and not right alternate across these commits, so no one commit turned it: "
                    + " ".join(f"{s[:9]}={c}" for s, c in seq))
        return v
    v["first_bad"], v["last_good"] = seq[first][0], seq[first - 1][0]
    v["why"] = f"right on {seq[first - 1][0][:9]}, {seq[first][1]} from {seq[first][0][:9]} on"
    return v


def markdown(v, gaps=None):
    lines = [f"### Regression bisect: `{v['task']}`", ""]
    if v["first_bad"]:
        apart = (gaps or {}).get(v["first_bad"], 0)
        lines.append(f"**First bad commit: `{v['first_bad']}`** ({v['why']})."
                     + (f" {apart} unjudged commit(s) sit between it and the last good one: the first bad is among "
                        "them or is it." if apart else ""))
    else:
        lines.append(f"**No first bad commit named:** {v['why']}.")
    lines += ["", "| commit | runner class |", "|---|---|"]
    lines += [f"| `{x['sha'][:12]}` | {x['class'] or 'no result'} |" for x in v["sequence"]]
    return "\n".join(lines) + "\n"


def gh(*args, raw=False):
    p = subprocess.run(["gh", *args], capture_output=True, check=True)
    return p.stdout if raw else json.loads(p.stdout or b"null")


def git_lines(*args):
    return subprocess.run(["git", *args], capture_output=True, text=True, check=True).stdout.splitlines()


def first_parent_history(sha):
    return git_lines("rev-list", "--first-parent", sha, "--")


def earlier_results(repo, sha, runs=20):
    """[(head_sha, {id: outcome})] of the gate bank on staging's earlier runs, newest first."""
    ancestors = set(first_parent_history(sha)[1:])
    out, seen = [], 0
    for wf in ("qa.yml", "gate-bank.yml"):
        listed = gh("api", f"repos/{repo}/actions/workflows/{wf}/runs?branch=staging&status=completed&per_page={runs}")
        for run in listed.get("workflow_runs") or []:
            if run["head_sha"] not in ancestors or run["event"] not in ("push", "schedule"):
                continue
            arts = gh("api", f"repos/{repo}/actions/runs/{run['id']}/artifacts?per_page=100")
            for art in arts.get("artifacts") or []:
                if not art["name"].startswith("gate-bank-") or art.get("expired"):
                    continue
                blob = gh("api", f"repos/{repo}/actions/artifacts/{art['id']}/zip", raw=True)
                with zipfile.ZipFile(io.BytesIO(blob)) as z:
                    if "results.jsonl" in z.namelist():
                        lines = z.read("results.jsonl").decode().splitlines()
                        out.append((run["created_at"], run["head_sha"], outcomes(lines)))
            seen += 1
            if seen >= 2 * runs:
                break
    out.sort(key=lambda r: r[0], reverse=True)
    return [(s, o) for _, s, o in out]


def cmd_flips(a):
    now = outcomes(pathlib.Path(a.results).read_text().splitlines()) if os.path.exists(a.results) else {}
    flips = find_flips(now, earlier_results(a.repo, a.sha, a.runs), a.max_tasks)
    for f in flips:
        f["bad"] = a.sha
    print(json.dumps(flips))
    return 0


def cmd_plan(a):
    good, = git_lines("rev-parse", "--verify", "--end-of-options", f"{a.good}^{{commit}}")
    bad, = git_lines("rev-parse", "--verify", "--end-of-options", f"{a.bad}^{{commit}}")
    history = first_parent_history(bad)
    if good not in history[1:]:
        print(f"{a.good} is not a first-parent ancestor of {a.bad}", file=sys.stderr)
        return 1
    commits = list(reversed(history[:history.index(good)]))
    picked = plan(commits, good, a.max)
    gaps, prev = {}, 0
    for sha in picked[1:]:
        i = commits.index(sha)
        gaps[sha] = i - prev
        prev = i + 1
    print(json.dumps([{"sha": s, "unjudged_before": gaps.get(s, 0)} for s in picked]))
    return 0


def cmd_verdict(a):
    commits = json.loads(a.commits)
    results = {}
    for c in commits:
        path = pathlib.Path(a.results_dir) / f"{a.artifact_prefix}{c['sha']}" / "results.jsonl"
        results[c["sha"]] = outcomes(path.read_text().splitlines()).get(a.task) if path.exists() else None
    v = verdict(a.task, [c["sha"] for c in commits], results)
    md = markdown(v, {c["sha"]: c.get("unjudged_before", 0) for c in commits})
    print(md)
    if a.md:
        pathlib.Path(a.md).write_text(md)
    if a.json:
        pathlib.Path(a.json).write_text(json.dumps(dict(v, markdown=md)))
    return 0


def linear_comment(ticket, body, key):
    def ask(query, variables):
        req = urllib.request.Request(LINEAR_API, json.dumps({"query": query, "variables": variables}).encode(),
                                     {"Content-Type": "application/json", "Authorization": key})
        with urllib.request.urlopen(req, timeout=30) as r:
            got = json.loads(r.read())
        if got.get("errors"):
            raise RuntimeError(json.dumps(got["errors"])[:300])
        return got["data"]
    issue = ask("query($id: String!) { issue(id: $id) { id } }", {"id": ticket})["issue"]["id"]
    ask("mutation($i: String!, $b: String!) { commentCreate(input: {issueId: $i, body: $b}) { success } }",
        {"i": issue, "b": body})


def cmd_comment(a):
    v = json.loads(pathlib.Path(a.verdict).read_text())
    body = v["markdown"] + f"\n_Bisected by the QA runner in run {os.environ.get('GITHUB_SERVER_URL', '')}/" \
                           f"{a.repo}/actions/runs/{os.environ.get('GITHUB_RUN_ID', '?')} (UNB-300 (g))._\n"
    failed = []
    if v.get("first_bad"):
        pulls = gh("api", f"repos/{a.repo}/commits/{v['first_bad']}/pulls")
        if pulls:
            subprocess.run(["gh", "pr", "comment", str(pulls[0]["number"]), "--repo", a.repo, "--body", body], check=True)
            print(f"commented on pull request #{pulls[0]['number']}")
        else:
            failed.append(f"no pull request merged {v['first_bad'][:9]}")
    key = os.environ.get("LINEAR_API_KEY", "")
    if not key:
        failed.append(f"no LINEAR_API_KEY secret: {a.ticket} was not told")
    else:
        try:
            linear_comment(a.ticket, body, key)
            print(f"commented on {a.ticket}")
        except Exception as e:  # noqa: BLE001  (any refusal is reported, never swallowed)
            failed.append(f"Linear refused the comment on {a.ticket}: {e}")
    for f in failed:
        print(f"::error title=Regression bisect::{f}")
    return 1 if failed else 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    f = sub.add_parser("flips")
    f.add_argument("--results", required=True)
    f.add_argument("--repo", required=True)
    f.add_argument("--sha", required=True)
    f.add_argument("--runs", type=int, default=20)
    f.add_argument("--max-tasks", type=int, default=2)
    p = sub.add_parser("plan")
    p.add_argument("--good", required=True)
    p.add_argument("--bad", required=True)
    p.add_argument("--max", type=int, default=8)
    v = sub.add_parser("verdict")
    v.add_argument("--task", required=True)
    v.add_argument("--commits", required=True)
    v.add_argument("--results-dir", required=True)
    v.add_argument("--artifact-prefix", default="qa-runner-")
    v.add_argument("--md")
    v.add_argument("--json")
    c = sub.add_parser("comment")
    c.add_argument("--verdict", required=True)
    c.add_argument("--repo", required=True)
    c.add_argument("--ticket", required=True)
    a = ap.parse_args(argv)
    return {"flips": cmd_flips, "plan": cmd_plan, "verdict": cmd_verdict, "comment": cmd_comment}[a.cmd](a)


if __name__ == "__main__":
    sys.exit(main())
