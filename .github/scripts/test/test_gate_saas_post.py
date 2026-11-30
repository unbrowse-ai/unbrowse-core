#!/usr/bin/env python3
"""Guarantees bench gates exercise and report GET reads, registration/login (auth), and SaaS POST actions,
and that docs/requirements/ is supported and excluded from the public mirror."""

from __future__ import annotations

import json
from pathlib import Path
import sys
import unittest

ROOT = Path(__file__).resolve().parents[3]
SCRIPTS = ROOT / ".github" / "scripts"
GATE = ROOT / "test-banks" / "gate"
for p in (SCRIPTS, GATE):
    if str(p) not in sys.path:
        sys.path.insert(0, str(p))


class GateSaasPostAndRequirementsTest(unittest.TestCase):
    def test_slice_covers_get_auth_and_saas_post_actions(self):
        slice_doc = json.loads((GATE / "slice.json").read_text())
        bank = json.loads((GATE / "bank.json").read_text())
        tasks = {t["id"]: t for t in bank["tasks"]}
        selected = [tasks[tid] for tid in slice_doc["ids"]]
        phases = {t.get("phase", "cold") for t in selected}
        self.assertEqual(phases, {"cold", "warm", "authed", "post"})
        post_tasks = [t for t in selected if t.get("phase") == "post"]
        self.assertGreaterEqual(len(post_tasks), 2, "slice must include at least two SaaS POST tasks")
        for t in post_tasks:
            text = (t.get("task") or "").lower()
            self.assertIn("register", text, f"{t['id']} must exercise registration")
            self.assertIn("log in", text, f"{t['id']} must exercise login")
            self.assertIn("post", text, f"{t['id']} must exercise a POST action")

    def test_run_gate_supports_post_phase_prompt_and_finished_check(self):
        import run_gate

        self.assertTrue(hasattr(run_gate, "PROMPT_POST"), "run_gate must load prompt-post.md")
        self.assertIn("vault:new:", run_gate.PROMPT_POST)
        self.assertIn("POST", run_gate.PROMPT_POST)
        res = {"phase": "post", "answer": {"status": "answered", "answer": "created", "items": [{"title": "Unbrowse bench note"}]}, "trace": [{"tool": "mcp__unbrowse__unbrowse_browse", "result": "{}"}]}
        self.assertIsNone(run_gate.first_outcome(res))
        self.assertTrue(res["needed_hands"], "post phase requires hands/browser")
        self.assertEqual(run_gate.judged_outcome(res, {"meets_check": True, "finished": False}, {}), "unfinished")
        self.assertEqual(run_gate.judged_outcome(res, {"meets_check": True, "finished": True}, {}), "right")

    def test_promotion_gate_reports_action_type_breakdown(self):
        import promotion_gate

        bank = [
            {"id": "t:get", "phase": "cold"},
            {"id": "t:auth", "phase": "authed"},
            {"id": "t:post", "phase": "post"},
        ]
        results = {
            "t:get": {"id": "t:get", "outcome": "right"},
            "t:auth": {"id": "t:auth", "outcome": "right"},
            "t:post": {"id": "t:post", "outcome": "honest_fail"},
        }
        line = promotion_gate.action_breakdown_line(["t:get", "t:auth", "t:post"], bank, results)
        self.assertIn("get 1/1", line)
        self.assertIn("auth 1/1", line)
        self.assertIn("post 0/1", line)

    def test_conflict_free_requirements_dir_exists_and_is_excluded_from_public_tree(self):
        self.assertTrue((ROOT / "docs" / "requirements" / "README.md").is_file())
        exclude = (ROOT / ".github" / "public-tree-exclude").read_text()
        self.assertIn("docs/requirements/", exclude)


if __name__ == "__main__":
    unittest.main()
