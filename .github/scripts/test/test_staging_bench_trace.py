#!/usr/bin/env python3
"""Guarantees that staging runs finish instead of cancelling each other and stamp a traceable bench/<scope> commit status."""

from pathlib import Path
import sys
import unittest

import yaml

ROOT = Path(__file__).resolve().parents[3]
SCRIPTS = ROOT / ".github" / "scripts"
if str(SCRIPTS) not in sys.path:
    sys.path.insert(0, str(SCRIPTS))


def load_workflow(name: str) -> dict:
    return yaml.safe_load((ROOT / ".github" / "workflows" / name).read_text())


class StagingBenchTraceTest(unittest.TestCase):
    def test_qa_never_cancels_in_flight_staging_runs(self):
        doc = load_workflow("qa.yml")
        self.assertIs(doc["concurrency"]["cancel-in-progress"], False)

    def test_ci_and_coverage_do_not_cancel_staging_pushes(self):
        for name in ("ci.yml", "coverage.yml"):
            doc = load_workflow(name)
            val = str(doc["concurrency"]["cancel-in-progress"])
            self.assertIn("refs/heads/staging", val, f"{name} must not cancel in-flight staging runs")
            self.assertIn("!=", val, f"{name} should still cancel stale PR pushes")

    def test_gate_bank_records_bench_commit_status_on_trusted_branches(self):
        doc = load_workflow("gate-bank.yml")
        jobs = doc["jobs"]
        self.assertIn("record-bench", jobs, "gate-bank.yml must record a durable bench/<scope> commit status")
        job = jobs["record-bench"]
        self.assertEqual(job.get("permissions", {}).get("statuses"), "write")
        cond = str(job.get("if", ""))
        self.assertIn("refs/heads/staging", cond)
        self.assertIn("refs/heads/release/", cond)
        steps_text = "\n".join(str(s.get("run", "")) for s in job.get("steps", []))
        self.assertIn("/statuses/", steps_text)
        self.assertIn("bench/", steps_text)

    def test_bench_history_finds_last_green_commit(self):
        import bench_history

        rows = [
            {"sha": "aaa1111", "subject": "newer broken", "statuses": [{"context": "bench/slice", "state": "failure", "description": "14/20 right, 1 wrong", "target_url": "https://example/3"}]},
            {"sha": "bbb2222", "subject": "no bench", "statuses": []},
            {"sha": "ccc3333", "subject": "good bench", "statuses": [{"context": "bench/slice", "state": "success", "description": "18/20 right, 0 wrong", "target_url": "https://example/2"}]},
            {"sha": "ddd4444", "subject": "older good", "statuses": [{"context": "bench/slice", "state": "success", "description": "17/20 right, 0 wrong", "target_url": "https://example/1"}]},
        ]
        summary = bench_history.summarize(rows, context="bench/slice")
        self.assertEqual(summary["last_green"]["sha"], "ccc3333")
        self.assertEqual(summary["last_green"]["target_url"], "https://example/2")
        self.assertEqual(summary["commits_since_green"], 2)


if __name__ == "__main__":
    unittest.main()
