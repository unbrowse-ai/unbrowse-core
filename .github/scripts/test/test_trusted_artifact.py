"""The promotion gate reads only what the tree's own code measured (UNB-300).

Red team, 25 Nov 2026: a canary branch's run (45483563819) uploaded `gate-bank-full-<tree>` and
`coverage-summary-<tree>` for the release tree f4386b917 with every task right and 95% coverage, and the real
promotion-gate.sh, which looked them up by name and took the newest, printed PROMOTION_OK. These tests run that
script against a fake `gh` holding the forged artifacts beside the honest ones.
"""
from __future__ import annotations

import importlib.util
import io
import json
import os
import pathlib
import stat
import subprocess
import sys
import tempfile
import unittest
import zipfile

HERE = pathlib.Path(__file__).resolve().parent
SCRIPTS = HERE.parent
ROOT = SCRIPTS.parents[1]

spec = importlib.util.spec_from_file_location("trusted_artifact", SCRIPTS / "trusted_artifact.py")
ta = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ta)

REPO = "o/r"
TREE = "f4386b917" + "0" * 31


def run_of(rid, path, event, branch, sha, repo=REPO):
    return {"id": rid, "path": path, "event": event, "head_branch": branch, "head_sha": sha,
            "repository": {"full_name": repo}, "head_repository": {"full_name": repo}}


RUNS = {
    1: run_of(1, ".github/workflows/coverage.yml", "push", "release/13.19", "aaa"),
    2: run_of(2, ".github/workflows/gate-bank.yml", "push", "release/13.19", "aaa"),
    # The forgery: a canary branch's own workflow, on its own commit, naming the release tree.
    9: run_of(9, ".github/workflows/fake-green-canary.yml", "push", "canary/redteam", "fff"),
    # A pull request's coverage run names the tree of its merge commit, which is not the release tree's commit.
    7: run_of(7, ".github/workflows/coverage.yml", "pull_request", "fix/x", "aaa"),
    # The right workflow on a branch that does not ship.
    8: run_of(8, ".github/workflows/gate-bank.yml", "push", "canary/redteam", "aaa"),
    # The right workflow and branch, on another tree's commit.
    6: run_of(6, ".github/workflows/gate-bank.yml", "push", "release/13.19", "bbb"),
}
TREES = {"aaa": TREE, "fff": "f" * 40, "bbb": "b" * 40}


def art(aid, name, rid, created):
    return {"id": aid, "name": name, "expired": False, "created_at": created, "workflow_run": {"id": rid}}


def api(path):
    if "/actions/runs/" in path:
        return RUNS[int(path.rsplit("/", 1)[1])]
    if "/git/commits/" in path:
        return {"tree": {"sha": TREES[path.rsplit("/", 1)[1]]}}
    raise AssertionError(path)


class OnlyTheTreesOwnRunIsRead(unittest.TestCase):
    def test_a_forged_newer_artifact_of_the_same_name_is_passed_over(self):
        name = f"gate-bank-full-{TREE}"
        got, passed = ta.pick([art(10, name, 2, "2026-11-25T01:00:00Z"), art(90, name, 9, "2026-11-25T05:00:00Z")],
                              api, name, TREE, REPO)
        self.assertEqual(got, 10)
        self.assertTrue(any("fake-green-canary.yml" in p for p in passed), passed)

    def test_only_a_forgery_is_unmeasured(self):
        name = f"coverage-summary-{TREE}"
        got, _ = ta.pick([art(90, name, 9, "2026-11-25T05:00:00Z")], api, name, TREE, REPO)
        self.assertIsNone(got)

    def test_a_pull_request_run_another_branch_or_another_tree_never_stands_for_the_release(self):
        for rid, name in ((7, f"coverage-summary-{TREE}"), (8, f"gate-bank-full-{TREE}"), (6, f"gate-bank-full-{TREE}")):
            with self.subTest(run=rid):
                got, passed = ta.pick([art(70, name, rid, "2026-11-25T05:00:00Z")], api, name, TREE, REPO)
                self.assertIsNone(got, passed)

    def test_the_scheduled_bank_run_supplies_the_full_bank_artifact(self):
        name = f"gate-bank-full-{TREE}"
        run = run_of(3, ".github/workflows/gate-bank.yml", "schedule", "staging", "aaa")
        self.assertIsNone(ta.why_not(run, TREE, name, TREE, REPO))
        run["path"] = ".github/workflows/qa.yml"
        self.assertIsNotNone(ta.why_not(run, TREE, name, TREE, REPO))

    def test_another_repository_s_run_is_not_read(self):
        RUNS[5] = run_of(5, ".github/workflows/gate-bank.yml", "push", "release/13.19", "aaa", repo="fork/r")
        name = f"gate-bank-full-{TREE}"
        got, _ = ta.pick([art(50, name, 5, "2026-11-25T05:00:00Z")], api, name, TREE, REPO)
        self.assertIsNone(got)


FAKE_GH = r'''#!/usr/bin/env python3
import json, os, subprocess, sys
state = json.load(open(os.environ["FAKE_GH_STATE"]))
args = sys.argv[1:]
assert args[0] == "api", args
path = args[1]
jq = args[args.index("--jq") + 1] if "--jq" in args else None
if path.endswith("/zip"):
    aid = path.split("/")[-2]
    sys.stdout.buffer.write(open(state["zips"][aid], "rb").read())
    sys.exit(0)
if "/actions/artifacts?" in path:
    name = path.split("name=", 1)[1].split("&", 1)[0]
    body = {"artifacts": [a for a in state["artifacts"] if a["name"] == name]}
elif "/actions/runs/" in path:
    body = state["runs"][path.rsplit("/", 1)[1]]
elif "/git/commits/" in path:
    body = {"tree": {"sha": state["trees"][path.rsplit("/", 1)[1]]}}
else:
    sys.exit(f"fake gh: no {path}")
out = json.dumps(body)
if jq:
    out = subprocess.run(["jq", "-r", jq], input=out, capture_output=True, text=True, check=True).stdout
print(out)
'''


def zipped(files: dict) -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        for n, text in files.items():
            z.writestr(n, text)
    return buf.getvalue()


class ThePromotionGateRefusesAForgery(unittest.TestCase):
    def test_the_forged_artifacts_a_canary_branch_uploaded_are_unmeasured_and_refused(self):
        bank = json.loads((ROOT / "test-banks/gate/bank.json").read_text())["tasks"]
        results = "".join(json.dumps({"id": t["id"], "outcome": "honest_fail" if t.get("known") else "right",
                                      "answer": {"status": "answered", "answer": "forged"}, "masks": [],
                                      "trace": [{"tool": "mcp__unbrowse__unbrowse_do", "result": "{}"}]}) + "\n"
                          for t in bank)
        parts = {p: {"pct": 95.0, "covered": 950, "total": 1000} for p in
                 ["rust:unbrowse-node", "rust:browser-core", "rust:browser-cli", "sdk:typescript", "sdk:python"]}
        cov = json.dumps({"commit": "forged", "measured_at": "forged", "parts": parts})
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            (d / "bin").mkdir()
            gh = d / "bin" / "gh"
            gh.write_text(FAKE_GH)
            gh.chmod(gh.stat().st_mode | stat.S_IEXEC)
            (d / "bank.zip").write_bytes(zipped({"results.jsonl": results}))
            (d / "cov.zip").write_bytes(zipped({"coverage-summary.json": cov}))
            state = {"artifacts": [art(91, f"gate-bank-full-{TREE}", 9, "2026-11-25T05:00:00Z"),
                                   art(92, f"coverage-summary-{TREE}", 9, "2026-11-25T05:00:00Z")],
                     "zips": {"91": str(d / "bank.zip"), "92": str(d / "cov.zip")},
                     "runs": {str(k): v for k, v in RUNS.items()}, "trees": TREES}
            (d / "state.json").write_text(json.dumps(state))
            env = dict(os.environ, PATH=f"{d / 'bin'}:{os.environ['PATH']}", FAKE_GH_STATE=str(d / "state.json"),
                       GITHUB_REPOSITORY=REPO)
            p = subprocess.run(["sh", str(SCRIPTS / "promotion-gate.sh"), TREE, str(d / "out")], cwd=ROOT, env=env,
                               capture_output=True, text=True)
            self.assertNotIn("PROMOTION_OK", p.stdout, p.stdout + p.stderr)
            self.assertNotEqual(p.returncode, 0, p.stdout + p.stderr)
            self.assertIn("UNMEASURED", p.stdout)


if __name__ == "__main__":
    unittest.main()
