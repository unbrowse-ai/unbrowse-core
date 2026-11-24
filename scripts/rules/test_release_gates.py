"""What the release gates must keep doing (UNB-208, ledger rows G13, G14 and G16), held by reading the workflows and
running the promotion gate's own script on made-up results. Standard library only; nothing is fetched.

G15 (a feature is done only when its gate ledger re-checks all met) is a rule for whoever reports work done, not
something the repository can see: it stays a person's check.
"""
import importlib.util
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]
WORKFLOWS = ROOT / ".github" / "workflows"
GATE = ROOT / ".github" / "scripts" / "promotion_gate.py"
BANK = ROOT / "test-banks" / "gate"
HARD_SITES = ROOT / "test-banks" / "popular-sites" / "hard-sites.json"


def workflow(name):
    return (WORKFLOWS / name).read_text(encoding="utf-8")


def push_branches(text):
    """The branches a workflow's `on: push:` names, and whether the push trigger is narrowed by paths."""
    on = re.search(r"^on:\n((?:[ \t]+.*\n|\n)+)", text, re.M)
    assert on, "the workflow has an on: block"
    block = on.group(1)
    push = re.search(r"^  push:\n((?:    .*\n)*)", block, re.M)
    if not push:
        return [], False
    branches = re.search(r"branches:\s*\[([^\]]*)\]", push.group(1))
    names = [b.strip().strip("\"'") for b in branches.group(1).split(",")] if branches else []
    return names, bool(re.search(r"^\s+paths(?:-ignore)?:", push.group(1), re.M))


def slice_on_a_push_to_staging(workflows):
    """Why the task slice does not run on every push to staging, as sentences; none when it does. It runs there when
    gate-bank.yml takes the push itself, or when a workflow that takes every push to staging calls it for the slice in
    a job a push starts (qa.yml since #760: one run of the slice, in QA's report). What may skip that job on a push is
    held apart, by `what_skips_the_slice_on_a_push`."""
    branches, narrowed = push_branches(workflows["gate-bank.yml"])
    if "staging" in branches:
        return ["gate-bank.yml's push to staging is narrowed by paths"] if narrowed else []
    for name, text in sorted(workflows.items()):
        branches, narrowed = push_branches(text)
        if "staging" not in branches or narrowed:
            continue
        for job in re.split(r"(?m)^  (?=[A-Za-z_][\w-]*:\n)", text.split("\njobs:\n", 1)[-1]):
            if "uses: ./.github/workflows/gate-bank.yml" not in job or not re.search(r"(?m)^      scope: slice$", job):
                continue
            cond = re.search(r"(?m)^    if: (.*)$", job)
            if cond is None or re.match(r"(?:\$\{\{ *)?github\.event_name == 'push' \|\|", cond.group(1)) or cond.group(1).strip() == "github.event_name == 'push'":
                return []
    return ["gate-bank.yml takes no push to staging, and no workflow that takes every push to staging calls it for the slice in a job a push starts"]


def job_block(text, job):
    """One job's lines in a workflow, or '' when it has none."""
    found = re.search(rf"(?ms)^  {re.escape(job)}:\n(.*?)(?=^  [A-Za-z_][\w-]*:\n|\Z)", text.split("\njobs:\n", 1)[-1])
    return found.group(1) if found else ""


def what_skips_the_slice_on_a_push(qa):
    """Why a push to staging could miss the slice, as sentences; none when nothing can (UNB-300 (a), 25 Nov 2026: it
    replaced UNB-166's one skip, a tree that had passed on its pull request). The slice's job needs the build job and
    the place job; the place job has no `if` and no needs; the build job needs nothing, and its `if` takes every push
    and reads no other job's output."""
    problems = []
    bank, build = job_block(qa, "bank"), job_block(qa, "build")
    if re.findall(r"(?m)^    needs: (.*)$", bank) not in (["build"], ["[place, build]"]):
        problems.append("the slice's job needs more, or other, than the build job")
    elif "place" in re.findall(r"(?m)^    needs: (.*)$", bank)[0] and re.search(r"(?m)^    (?:if|needs): ", job_block(qa, "place")):
        problems.append("the place job the slice needs is itself conditional")
    if re.search(r"(?m)^    needs: ", build):
        problems.append("the build job waits on another job")
    cond = re.search(r"(?m)^    if: (.*)$", build)
    if cond and ("needs." in cond.group(1) or not re.match(r"github\.event_name == 'push' \|\|", cond.group(1))):
        problems.append("the build job's `if` can skip a push")
    if "passed_on_pr" in qa:
        problems.append("qa.yml looks up a pull request's run to skip a push's checks")
    return problems


def gate(*args):
    r = subprocess.run([sys.executable, "-I", str(GATE), "check", *args], capture_output=True, text=True, timeout=60)
    return r.returncode, r.stdout


class EveryMergeIsMeasuredAgain(unittest.TestCase):
    """G13: a pull request merged by hand (past its checks) is measured again: every push to staging, whatever made
    it, runs coverage and the task slice on staging's head (UNB-300 (a), 25 Nov 2026: no push reuses its pull request's
    run, replacing UNB-166's skip of 21 Nov); and the release gate reads the numbers of the tree it ships and refuses
    without them."""

    def test_coverage_and_the_task_slice_run_on_every_push_to_staging(self):
        for name in ("coverage.yml", "promotion-gate.yml"):
            branches, narrowed = push_branches(workflow(name))
            self.assertIn("staging", branches, f"{name} runs on a push to staging")
            self.assertFalse(narrowed, f"{name}'s push to staging is not narrowed by paths: a merge touching any file is measured")
        self.assertEqual(slice_on_a_push_to_staging({n.name: n.read_text(encoding="utf-8") for n in WORKFLOWS.glob("*.yml")}), [])

    def test_no_push_to_staging_skips_the_slice(self):
        qa = workflow("qa.yml")
        self.assertEqual(what_skips_the_slice_on_a_push(qa), [])
        # Controls: each way a push could miss the slice is caught.
        build_if = re.search(r"(?m)^  build:\n(?:    .*\n)*?    if: (.*)$", qa).group(1)
        self.assertTrue(what_skips_the_slice_on_a_push(qa.replace(build_if, build_if + " && needs.passed.outputs.hit != 'true'", 1)))
        self.assertTrue(what_skips_the_slice_on_a_push(qa.replace("    name: Build the node once\n", "    name: Build the node once\n    needs: skills\n", 1)))
        self.assertTrue(what_skips_the_slice_on_a_push(qa.replace("    name: Gate bank\n    needs: [place, build]\n", "    name: Gate bank\n    needs: [place, build, skills]\n", 1)))
        self.assertTrue(what_skips_the_slice_on_a_push(qa.replace("  place:\n    name:", "  place:\n    if: false\n    name:", 1)))
        self.assertTrue(what_skips_the_slice_on_a_push(qa + "\n# .github/qa/passed_on_pr.py\n"))

    def test_the_task_slice_check_can_fail(self):
        # Positive and negative controls for the slice's half of the test above, on made-up workflows.
        own = "on:\n  push:\n    branches: [staging]\njobs:\n  bank:\n    runs-on: x\n"
        elsewhere = "on:\n  push:\n    branches: [\"release/**\"]\n  workflow_call:\njobs:\n  bank:\n    runs-on: x\n"
        call = "on:\n  push:\n    branches: [staging, main]\njobs:\n  bank:\n    if: github.event_name == 'push' || inputs.model\n    uses: ./.github/workflows/gate-bank.yml\n    with:\n      scope: slice\n"
        self.assertEqual(slice_on_a_push_to_staging({"gate-bank.yml": own}), [])
        self.assertEqual(slice_on_a_push_to_staging({"gate-bank.yml": elsewhere, "qa.yml": call}), [])
        self.assertTrue(slice_on_a_push_to_staging({"gate-bank.yml": elsewhere}))
        self.assertTrue(slice_on_a_push_to_staging({"gate-bank.yml": elsewhere, "qa.yml": call.replace("[staging, main]", "[main]")}))
        self.assertTrue(slice_on_a_push_to_staging({"gate-bank.yml": elsewhere, "qa.yml": call.replace("scope: slice", "scope: none")}))
        self.assertTrue(slice_on_a_push_to_staging({"gate-bank.yml": elsewhere, "qa.yml": call.replace("github.event_name == 'push' || inputs.model", "inputs.model")}))
        self.assertTrue(slice_on_a_push_to_staging({"gate-bank.yml": elsewhere, "qa.yml": call.replace("    branches: [staging, main]\n", "    branches: [staging, main]\n    paths: [src/**]\n")}))

    def test_the_coverage_of_staging_is_kept_by_its_tree_whatever_part_failed(self):
        cov = workflow("coverage.yml")
        report = cov[cov.index("\n  report:") : cov.index("\n  ratchet:")]
        # The pool's same-repository guard may open the `if` (UNB-166); the report still runs after a part's job fails.
        self.assertRegex(
            report,
            r"\n    if: \$\{\{ (?:\(github\.event_name != 'pull_request' \|\| github\.event\.pull_request\.head\.repo\.full_name"
            r" == github\.repository\) && \()?!cancelled\(\)\)? \}\}",
            "the report runs after a part's job fails",
        )
        self.assertIn("name: coverage-summary-${{ steps.tree.outputs.tree }}", report)
        self.assertIn("retention-days: 90", report)

    def test_the_release_gate_reads_the_tree_it_ships_and_refuses_when_it_was_not_measured(self):
        sh = (ROOT / ".github" / "scripts" / "promotion-gate.sh").read_text(encoding="utf-8")
        self.assertIn('"coverage-summary-$tree"', sh)
        self.assertIn('--coverage "$dir/coverage-summary-$tree/coverage-summary.json"', sh)
        release = workflow("release.yml")
        self.assertIn("promotion-gate.sh", release, "release.yml runs the gate before a tag publishes")
        with tempfile.TemporaryDirectory() as d:
            rc, out = gate("--coverage-only", "--coverage", os.path.join(d, "missing.json"))
        self.assertEqual(rc, 1, out)
        self.assertIn("REFUSE code coverage: no summary at", out)
        self.assertIn("PROMOTION_REFUSED", out)


class EveryPullRequestIsJudgedOnTheBank(unittest.TestCase):
    """G14: a pull request into staging (the Deck-issue ones among them) is judged on real tasks against the best
    reference run: none that was right may stop being right, and no answer may be confidently wrong."""

    def setUp(self):
        self.slice = json.loads((BANK / "slice.json").read_text(encoding="utf-8"))
        self.bank = {t["id"] for t in json.loads((BANK / "bank.json").read_text(encoding="utf-8"))["tasks"]}

    def test_the_slice_is_tasks_of_the_bank_right_or_set_aside_on_its_reference_run(self):
        # A task the site blocked on the reference run (set_aside: a bot check no person or agent could pass) stays in
        # the slice: it runs on every pull request and refuses one that answers it confidently wrong, but it was never
        # right, so it can't be lost (Lewis, 19 Nov 2026: ticketmaster's Kasada wall). At least six must be right.
        ids = self.slice["ids"]
        self.assertGreaterEqual(len(ids), 6)
        self.assertLessEqual(set(ids), self.bank, "every slice task is a bank task")
        verdicts = self.slice["reference"]["verdicts"]
        self.assertEqual({i for i in ids if verdicts.get(i) not in ("right", "set_aside")}, set(), "each slice task is right or set aside on the reference")
        self.assertGreaterEqual(sum(1 for i in ids if verdicts.get(i) == "right"), 6, "the reference got at least six slice tasks right")

    def test_the_deck_runs_the_slice_on_every_pull_request_head_into_staging_and_says_so_on_it(self):
        sh = (BANK / "deck-slice.sh").read_text(encoding="utf-8")
        self.assertIn("CTX=unb-208/task-slice", sh)
        # The run takes only the slice's tasks, and the verdict is judged on the slice against its reference.
        self.assertRegex(sh, r"run_gate\.py[^\n]*(?:\\\n[^\n]*)*?--slice \"\$H/test-banks/gate/slice\.json\"")
        self.assertRegex(sh, r"promotion_gate\.py\" check --tasks-only[^\n]*\\\n\s+--slice \"\$G/slice\.json\"")
        self.assertRegex(sh, r"statuses/\$sha")

    def _judge(self, outcomes):
        with tempfile.TemporaryDirectory() as d:
            res = os.path.join(d, "results.jsonl")
            with open(res, "w") as f:
                for tid, out in outcomes.items():
                    f.write(json.dumps({"id": tid, "outcome": out, "answer": f"answer of {tid}",
                                        "trace": [{"tool": "mcp__unbrowse__unbrowse_do", "result": "{}"}]}) + "\n")
            empty = os.path.join(d, "promoted.json")
            with open(empty, "w") as f:
                json.dump({}, f)
            return gate("--tasks-only", "--bank", str(BANK / "bank.json"), "--bank-results", res, "--slice", str(BANK / "slice.json"),
                        "--baseline", empty, "--rereads", os.path.join(d, "none.json"))

    def test_the_slice_passes_a_pull_request_that_keeps_every_task_right(self):
        rc, out = self._judge({i: "right" for i in self.slice["ids"]})
        self.assertEqual(rc, 0, out)
        self.assertIn("PROMOTION_OK", out)

    def test_one_confidently_wrong_answer_refuses_the_pull_request(self):
        outcomes = {i: "right" for i in self.slice["ids"]}
        outcomes[self.slice["ids"][0]] = "confidently_wrong"
        rc, out = self._judge(outcomes)
        self.assertEqual(rc, 1, out)
        self.assertIn("confidently wrong (must be 0)", out)

    def _right_on_the_reference(self):
        verdicts = self.slice["reference"]["verdicts"]
        return [i for i in self.slice["ids"] if verdicts.get(i) == "right"]

    def _set_aside_on_the_reference(self):
        verdicts = self.slice["reference"]["verdicts"]
        return [i for i in self.slice["ids"] if verdicts.get(i) == "set_aside"]

    def test_a_task_right_on_the_reference_that_is_not_right_now_refuses_the_pull_request(self):
        outcomes = {i: "right" for i in self.slice["ids"]}
        outcomes[self._right_on_the_reference()[-1]] = "honest_fail"
        rc, out = self._judge(outcomes)
        self.assertEqual(rc, 1, out)
        self.assertIn("are not right now: changed", out)

    def test_a_task_set_aside_on_the_reference_is_not_lost_but_never_confidently_wrong(self):
        aside = self._set_aside_on_the_reference()
        if not aside:
            self.skipTest("no slice task is set aside on the reference")
        outcomes = {i: "right" for i in self.slice["ids"]}
        outcomes[aside[0]] = "honest_fail"
        rc, out = self._judge(outcomes)
        self.assertEqual(rc, 0, out)
        outcomes[aside[0]] = "confidently_wrong"
        rc, out = self._judge(outcomes)
        self.assertEqual(rc, 1, out)
        self.assertIn("confidently wrong (must be 0)", out)

    def test_a_slice_task_that_did_not_run_refuses_the_pull_request(self):
        outcomes = {i: "right" for i in self.slice["ids"][1:]}
        rc, out = self._judge(outcomes)
        self.assertEqual(rc, 1, out)
        self.assertIn("not run", out)


def ledger_problems(ledger):
    """What breaks the hard-site ledger's rule, as sentences; none when it holds."""
    problems, sites = [], ledger.get("sites", [])
    names = [s.get("site") for s in sites]
    if len(set(names)) != len(names):
        problems.append("a site is listed twice")
    pinned = [s["site"] for s in sites if s.get("pinned")]
    if len(pinned) != 1:
        problems.append(f"{len(pinned)} sites pinned as the next target; exactly one is")
    for s in sites:
        name = s.get("site")
        if s.get("status") not in ("open", "won"):
            problems.append(f"{name}: status is open or won")
        if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", str(s.get("date", ""))):
            problems.append(f"{name}: no date it was seen")
        won = s.get("won")
        if s.get("status") == "won":
            if s.get("pinned"):
                problems.append(f"{name}: won, so another site is pinned")
            if not isinstance(won, dict) or won.get("browserless") is not True or not won.get("build") or not won.get("run") \
                    or not re.fullmatch(r"\d{4}-\d{2}-\d{2}", str(won.get("date", ""))):
                problems.append(f"{name}: won only with a measured browserless pass (won: date, build, run, browserless true)")
        elif won is not None:
            problems.append(f"{name}: open, yet it names a win")
    return problems


class HardSites(unittest.TestCase):
    """G16: a ledger of the sites Unbrowse can't pass, one pinned as the next target, marked won only on a measured
    browserless pass."""

    def test_the_ledger_holds_its_rule(self):
        ledger = json.loads(HARD_SITES.read_text(encoding="utf-8"))
        self.assertGreater(len(ledger["sites"]), 10)
        self.assertEqual(ledger_problems(ledger), [])

    def test_the_rule_refuses_two_pins_a_pinned_win_and_a_win_with_no_measured_browserless_run(self):
        site = {"site": "a.example", "gate": "DataDome", "status": "open", "pinned": True, "date": "2026-11-19"}
        self.assertEqual(ledger_problems({"sites": [site]}), [])
        self.assertIn("2 sites pinned as the next target; exactly one is", ledger_problems({"sites": [site, {**site, "site": "b.example"}]}))
        won = {**site, "status": "won", "won": {"date": "2026-11-19", "build": "staging 0df04b63", "run": "gate-bank 1", "browserless": True}}
        self.assertIn("a.example: won, so another site is pinned", ledger_problems({"sites": [won]}))
        moved = [{**won, "pinned": False}, {**site, "site": "b.example"}]
        self.assertEqual(ledger_problems({"sites": moved}), [])
        for bad in ({"browserless": False}, {"run": ""}, {"date": "soon"}):
            broken = [{**moved[0], "won": {**moved[0]["won"], **bad}}, moved[1]]
            self.assertTrue(any("measured browserless pass" in p for p in ledger_problems({"sites": broken})), bad)
        self.assertIn("b.example: open, yet it names a win", ledger_problems({"sites": [moved[0], {**moved[1], "won": moved[0]["won"]}]}))


if __name__ == "__main__":
    unittest.main()
