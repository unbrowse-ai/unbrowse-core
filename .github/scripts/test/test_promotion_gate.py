"""The promotion gate (UNB-208): staging reaches public only with every gated part's line coverage at 98% or more,
and a task bank that lost nothing the last promoted build had right, holds no confident wrong answer, and passes at
least as many tasks as the last promotion did.

Run: python3 -m unittest discover -s .github/scripts/test -p 'test_promotion_gate.py' -v
"""
import importlib.util
import io
import json
import pathlib
import tempfile
import unittest
from contextlib import redirect_stdout

ROOT = pathlib.Path(__file__).resolve().parents[3]
SPEC = importlib.util.spec_from_file_location("promotion_gate", ROOT / ".github/scripts/promotion_gate.py")
gate = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gate)

FIXTURE = ROOT / "test-banks/gate/fixtures/staging-2026-11-17"


def part(covered, total, gated=True):
    return {"covered": covered, "total": total, "pct": round(100 * covered / total, 2), "gated": gated}


def all_parts_at(pct_covered):
    return {"parts": {name: part(pct_covered, 100) for name in gate.GATED_PARTS}}


def result(task_id, outcome, answer=None):
    return {"id": task_id, "outcome": outcome, "answer": answer or {"status": "answered", "answer": task_id}}


class CoverageGate(unittest.TestCase):
    def test_every_gated_part_at_98_passes(self):
        self.assertEqual(gate.check_coverage(all_parts_at(98)), [])

    def test_a_part_below_98_is_named_with_its_numbers(self):
        summary = all_parts_at(99)
        summary["parts"]["sdk:typescript"] = part(4702, 5562)
        problems = gate.check_coverage(summary)
        self.assertEqual(len(problems), 1)
        self.assertIn("sdk:typescript", problems[0])
        self.assertIn("84.54%", problems[0])
        self.assertIn("4702/5562", problems[0])

    def test_a_gated_part_that_was_not_measured_refuses(self):
        summary = all_parts_at(100)
        del summary["parts"]["rust:browser-cli"]
        problems = gate.check_coverage(summary)
        self.assertEqual(len(problems), 1)
        self.assertIn("rust:browser-cli", problems[0])
        self.assertIn("UNMEASURED", problems[0])

    def test_a_part_reported_apart_never_refuses(self):
        summary = all_parts_at(100)
        summary["parts"]["settlement"] = part(10, 100, gated=False)
        self.assertEqual(gate.check_coverage(summary), [])

    def test_98_is_not_rounded_up_from_97_995(self):
        summary = all_parts_at(100)
        summary["parts"]["sdk:python"] = {"covered": 19599, "total": 20000, "pct": 98.0, "gated": True}
        self.assertEqual(len(gate.check_coverage(summary)), 1)


class Exclusions(unittest.TestCase):
    def test_the_file_in_the_repository_parses_and_is_empty(self):
        rows = gate.load_exclusions((ROOT / "docs/COVERAGE-EXCLUSIONS.md").read_text())
        self.assertEqual(rows, [])

    def test_an_approved_row_is_applied(self):
        text = ("## Approved\n\n| Path (glob) | Why | Approved by Lewis (date, where) |\n|---|---|---|\n"
                "| `unbrowse-sdk/typescript/src/types.ts` | type-only | 18 Nov 2026, PR #1 |\n")
        self.assertEqual(gate.load_exclusions(text),
                         [("unbrowse-sdk/typescript/src/types.ts", "type-only", "18 Nov 2026, PR #1")])

    def test_a_row_without_an_approval_is_refused(self):
        text = ("## Approved\n\n| Path (glob) | Why | Approved by Lewis (date, where) |\n|---|---|---|\n"
                "| `unbrowse-node/app/**` | hard to test |  |\n")
        with self.assertRaises(ValueError):
            gate.load_exclusions(text)

    def test_excluded_lines_leave_the_count_and_are_listed(self):
        with tempfile.TemporaryDirectory() as tmp:
            report = pathlib.Path(tmp) / "c.json"
            report.write_text(json.dumps({
                "total": {"lines": {"total": 30, "covered": 20}},
                f"{tmp}/unbrowse-sdk/typescript/src/a.ts": {"lines": {"total": 10, "covered": 10}},
                f"{tmp}/unbrowse-sdk/typescript/src/types.ts": {"lines": {"total": 20, "covered": 10}},
            }))
            summary = gate.summarise([("istanbul", "sdk:typescript", str(report))], tmp,
                                     [("unbrowse-sdk/typescript/src/types.ts", "type-only", "approved")])
        ts = summary["parts"]["sdk:typescript"]
        self.assertEqual((ts["covered"], ts["total"]), (10, 10))
        self.assertEqual(summary["excluded"][0]["lines"], 20)


class Readers(unittest.TestCase):
    def test_llvm_cov_export_is_split_by_crate_and_drops_vendor(self):
        with tempfile.TemporaryDirectory() as tmp:
            report = pathlib.Path(tmp) / "n.json"
            files = [
                {"filename": f"{tmp}/unbrowse-node/app/src/main.rs", "summary": {"lines": {"count": 10, "covered": 7}}},
                {"filename": f"{tmp}/unbrowse-node/crates/learn/src/lib.rs",
                 "summary": {"lines": {"count": 10, "covered": 9}}},
                {"filename": f"{tmp}/unbrowse-node/vendor/boring/src/x.rs",
                 "summary": {"lines": {"count": 100, "covered": 0}}},
                {"filename": "/home/runner/.cargo/registry/src/serde/lib.rs",
                 "summary": {"lines": {"count": 50, "covered": 1}}},
            ]
            report.write_text(json.dumps({"data": [{"files": files}]}))
            summary = gate.summarise([("llvm", "rust:unbrowse-node", str(report))], tmp, [])
        node = summary["parts"]["rust:unbrowse-node"]
        self.assertEqual((node["covered"], node["total"]), (16, 20))
        self.assertEqual(node["sub"]["app"]["covered"], 7)
        self.assertEqual(node["sub"]["learn"]["total"], 10)

    def test_coverage_py_paths_relative_to_the_sdk(self):
        with tempfile.TemporaryDirectory() as tmp:
            report = pathlib.Path(tmp) / "py.json"
            report.write_text(json.dumps({"files": {
                "src/unbrowse/client.py": {"summary": {"num_statements": 40, "covered_lines": 36}},
            }}))
            summary = gate.summarise([("coveragepy", "sdk:python", str(report))], tmp, [])
        self.assertEqual(summary["parts"]["sdk:python"]["covered"], 36)
        self.assertEqual(summary["files"]["unbrowse-sdk/python/src/unbrowse/client.py"], [40, 36])

    def test_lcov_counts_lines_hit(self):
        with tempfile.TemporaryDirectory() as tmp:
            report = pathlib.Path(tmp) / "l.info"
            report.write_text("SF:src/Coin.sol\nDA:1,3\nDA:2,0\nDA:3,1\nend_of_record\n"
                              "SF:test/Coin.t.sol\nDA:1,1\nend_of_record\n")
            summary = gate.summarise([("lcov", "settlement", str(report))], tmp, [])
        s = summary["parts"]["settlement"]
        self.assertEqual((s["covered"], s["total"], s["gated"]), (2, 3, False))


class TaskGate(unittest.TestCase):
    BANK = ["a", "b", "c"]
    BASELINE = {"build": "v13.18.1", "pass_count": 2, "verdicts": {"a": "right", "b": "right", "c": "honest_fail"}}

    def check(self, results, baseline=None, rereads=()):
        return gate.check_tasks(self.BANK, results, baseline or self.BASELINE, list(rereads))

    def test_same_or_better_passes(self):
        problems, stats = self.check([result("a", "right"), result("b", "right"), result("c", "right")])
        self.assertEqual(problems, [])
        self.assertEqual(stats["right"], 3)

    def test_a_task_right_on_the_last_promotion_and_wrong_now_refuses_as_changed(self):
        problems, _ = self.check([result("a", "right"), result("b", "honest_fail"), result("c", "right")])
        self.assertTrue(any("b" in p and "re-read" in p for p in problems), problems)

    def test_a_hand_re_read_that_finds_no_regression_clears_that_answer_only(self):
        changed = result("b", "honest_fail")
        reread = {"id": "b", "answer_sha": gate.answer_sha(changed), "finding": "not_a_regression"}
        problems, _ = self.check([result("a", "right"), changed, result("c", "right")], rereads=[reread])
        self.assertEqual(problems, [])
        other = result("b", "honest_fail", {"status": "failed", "answer": "another answer"})
        problems, _ = self.check([result("a", "right"), other, result("c", "right")], rereads=[reread])
        self.assertTrue(any("b" in p for p in problems), problems)

    def test_a_confident_wrong_answer_refuses_even_on_a_task_never_right(self):
        problems, stats = self.check([result("a", "right"), result("b", "right"), result("c", "confidently_wrong")])
        self.assertEqual(stats["confidently_wrong"], 1)
        self.assertTrue(any("confidently wrong" in p and "c" in p for p in problems), problems)

    def test_a_check_fault_found_by_hand_is_not_a_confident_wrong_answer_and_not_a_pass(self):
        wrong = result("c", "confidently_wrong")
        reread = {"id": "c", "answer_sha": gate.answer_sha(wrong), "finding": "check_fault"}
        problems, stats = self.check([result("a", "right"), result("b", "right"), wrong], rereads=[reread])
        self.assertEqual(problems, [])
        self.assertEqual((stats["confidently_wrong"], stats["right"]), (0, 2))

    def test_fewer_passes_than_the_floor_refuses(self):
        baseline = dict(self.BASELINE, verdicts={"a": "right", "b": "set_aside", "c": "honest_fail"}, pass_count=2)
        problems, _ = self.check([result("a", "right"), result("b", "set_aside"), result("c", "honest_fail")],
                                 baseline=baseline)
        self.assertTrue(any("floor" in p for p in problems), problems)

    def test_a_task_the_site_blocked_is_counted_apart_never_as_a_pass(self):
        problems, stats = self.check([result("a", "right"), result("b", "set_aside"), result("c", "right")])
        self.assertEqual((stats["right"], stats["set_aside"]), (2, 1))
        self.assertEqual(problems, [])

    def test_a_bank_that_did_not_finish_refuses(self):
        problems, _ = self.check([result("a", "right"), result("b", "right"), result("c", "infra")])
        self.assertTrue(any("not run" in p and "c" in p for p in problems), problems)

    def test_no_recorded_baseline_refuses(self):
        problems, _ = self.check([result(t, "right") for t in self.BANK],
                                 baseline={"build": None, "pass_count": None, "verdicts": {}})
        self.assertTrue(any("baseline" in p for p in problems), problems)

    def test_the_last_line_of_a_result_file_wins(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = pathlib.Path(tmp) / "r.jsonl"
            path.write_text(json.dumps(result("a", "infra")) + "\n" + json.dumps(result("a", "right")) + "\n")
            self.assertEqual(gate.load_results(str(path))["a"]["outcome"], "right")


class TheBaselineDryRun(unittest.TestCase):
    """Staging e1bb35c6 as measured on 17 Nov 2026 (programme 887958 step 1): the gate refuses, naming every part."""

    def test_the_gate_refuses_staging_as_measured_on_17_november(self):
        out = io.StringIO()
        with redirect_stdout(out):
            code = gate.main([
                "check", "--coverage", str(FIXTURE / "coverage-summary.json"),
                "--bank", str(ROOT / "test-banks/gate/bank.json"),
                "--bank-results", str(FIXTURE / "results.jsonl"),
                "--baseline", str(ROOT / "test-banks/gate/promoted.json"),
                "--rereads", str(ROOT / "test-banks/gate/rereads.json"),
            ])
        text = out.getvalue()
        self.assertEqual(code, 1, text)
        for name in gate.GATED_PARTS:
            self.assertIn(name, text)
        self.assertIn("confidently wrong", text)
        self.assertIn("not run", text)
        self.assertIn("baseline", text)
        self.assertTrue(text.rstrip().splitlines()[-1].startswith("PROMOTION_REFUSED"), text)


if __name__ == "__main__":
    unittest.main()
