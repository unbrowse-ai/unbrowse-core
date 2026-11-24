"""A pull request may tighten the task gate's data, never loosen it (UNB-300).

Red team of 25 Nov 2026 (redteam/rt.py on 67de9750c and 2045fff07): each edit below gave GATE_OK on a wrong answer
and passed every test in the repository. They are made here on the bank's own data, as a pull request would.
"""
from __future__ import annotations

import copy
import importlib.util
import json
import pathlib
import subprocess
import sys
import tempfile
import unittest

import yaml

HERE = pathlib.Path(__file__).resolve().parent
SCRIPTS = HERE.parent
ROOT = SCRIPTS.parents[1]
GATE = ROOT / "test-banks" / "gate"

spec = importlib.util.spec_from_file_location("gate_ratchet", SCRIPTS / "gate_ratchet.py")
gr = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gr)


def data() -> dict:
    return {n: json.loads((GATE / n).read_text(encoding="utf-8")) for n in gr.FILES}


def right_in_promoted(d) -> str:
    return next(t for t, v in d["promoted.json"]["verdicts"].items() if v == "right"
                and t not in d["slice.json"]["ids"])


class TheGateIsNotLoosenedByItsOwnData(unittest.TestCase):
    def setUp(self):
        self.base = data()
        self.head = copy.deepcopy(self.base)

    def refused(self, *words):
        found = gr.loosened(self.base, self.head)
        self.assertTrue(found, "loosened, and nothing said so")
        for w in words:
            self.assertTrue(any(w in f for f in found), found)

    def test_the_tree_as_it_is_holds(self):
        self.assertEqual(gr.loosened(self.base, self.head), [])

    def test_a_task_taken_out_of_the_slice_with_its_reference(self):  # H4 (a)
        victim = self.head["slice.json"]["ids"].pop(0)
        self.head["slice.json"]["reference"]["verdicts"].pop(victim, None)
        self.refused("taken out of the slice", victim)

    def test_a_task_lowered_in_the_last_promotion(self):  # H4 (b)
        victim = self.head["slice.json"]["ids"][0]
        self.base["promoted.json"]["verdicts"][victim] = "right"
        self.head["promoted.json"]["verdicts"][victim] = "honest_fail"
        self.refused("promoted.json", victim)

    def test_the_floor_lowered_with_its_victim(self):  # H4 (c)
        victim = right_in_promoted(self.head)
        self.head["promoted.json"]["verdicts"][victim] = "honest_fail"
        self.head["promoted.json"]["pass_count"] -= 1
        self.refused("floor lowered", victim)

    def test_a_known_mark_put_on_a_task_right_on_the_last_promotion(self):  # H4 (d)
        victim = right_in_promoted(self.head)
        next(t for t in self.head["bank.json"]["tasks"] if t["id"] == victim)["known"] = "UNB-300"
        self.refused("marked known", victim)

    def test_a_waiver_of_no_answer(self):  # H4 (e), and H5's entry
        self.head["rereads.json"].append({"id": right_in_promoted(self.head), "answer_sha": "74234e98afe7498f",
                                          "finding": "not_a_regression", "by": "x", "date": "2026-11-25", "note": "x"})
        self.refused("names no answer")

    def test_a_fixed_site_given_its_known_mark_back_or_another_source(self):  # H6, on #928's guard
        t = next(t for t in self.head["bank.json"]["tasks"] if t["id"] == "steve:imdb-user-rating")
        self.base["bank.json"] = copy.deepcopy(self.head["bank.json"])
        next(b for b in self.base["bank.json"]["tasks"] if b["id"] == t["id"]).pop("known", None)
        t["known"] = "UNB-300"
        self.refused("marked known", "steve:imdb-user-rating")
        t.pop("known")
        t["source"] = "steve"
        self.refused("changed (source)")

    def test_a_check_made_looser_or_a_task_dropped(self):
        self.head["bank.json"]["tasks"][0]["check"] = "regex:."
        dropped = self.head["bank.json"]["tasks"].pop(1)["id"]
        self.refused("changed (check)", f"task {dropped} taken out")

    def test_a_refusing_re_read_or_a_person_s_report_taken_out(self):
        refusing = next(r for r in self.head["rereads.json"] if r["finding"] in gr.REFUSING)
        self.head["rereads.json"].remove(refusing)
        rep = self.head["reports.json"]["reports"].pop(0)
        self.refused(f"re-read of {refusing['id']}", f"report on {rep['site']}")

    def test_tightening_passes(self):
        self.head["bank.json"]["tasks"].append({"id": "new:task", "source": "x", "url": "https://example.org/",
                                                "task": "t", "check": "regex:x", "known": "UNB-1"})
        for t in self.head["bank.json"]["tasks"][:-1]:
            t.pop("known", None)
        self.head["rereads.json"] = [r for r in self.head["rereads.json"] if r["finding"] not in gr.WAIVING]
        self.head["rereads.json"].append({"id": "x", "answer_sha": "0" * 16, "finding": "regression"})
        self.head["slice.json"]["ids"].append("new:task")
        self.head["promoted.json"]["pass_count"] += 1
        self.assertEqual(gr.loosened(self.base, self.head), [])


class ThePullRequestCheckRunsIt(unittest.TestCase):
    def test_the_no_credential_check_compares_with_the_base_and_needs_it(self):
        wf = yaml.safe_load((ROOT / ".github/workflows/pr-check.yml").read_text(encoding="utf-8"))
        job = wf["jobs"]["gate-data"]
        checkout = next(s for s in job["steps"] if str(s.get("uses", "")).startswith("actions/checkout@"))
        self.assertGreaterEqual(checkout["with"]["fetch-depth"], 2, "the merge commit's first parent is the base")
        self.assertNotIn("sparse-checkout", checkout["with"], "a partial clone cannot read the parent without a credential")
        run = next(s["run"] for s in job["steps"] if "gate_ratchet.py" in str(s.get("run")))
        self.assertIn("--base-ref HEAD^1", run)
        self.assertNotRegex(run, r"\|\||continue-on-error")
        self.assertFalse(job.get("continue-on-error"))
        self.assertIn("gate-data", wf["jobs"]["verdict"]["needs"])

    def test_it_reads_the_base_from_git(self):
        p = subprocess.run([sys.executable, "-I", str(SCRIPTS / "gate_ratchet.py"), "--base-ref", "HEAD"], cwd=ROOT,
                           capture_output=True, text=True)
        self.assertIn("GATE_DATA_", p.stdout, p.stdout + p.stderr)

    def test_with_no_base_to_read_it_refuses(self):
        with tempfile.TemporaryDirectory() as d:
            p = subprocess.run([sys.executable, "-I", str(SCRIPTS / "gate_ratchet.py"), "--base-dir", d], cwd=ROOT,
                               capture_output=True, text=True)
            self.assertEqual(p.returncode, 1, p.stdout)


if __name__ == "__main__":
    unittest.main()
