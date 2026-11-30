#!/usr/bin/env python3
"""Guarantees CI bench and QA workflows wire optional secrets.UNBROWSE_PROXY through scratch-node.sh and start-node.sh
without ever hardcoding proxy credentials in the repository."""

from __future__ import annotations

from pathlib import Path
import re
import unittest
import yaml

ROOT = Path(__file__).resolve().parents[3]
WF = ROOT / ".github" / "workflows"


class CiProxyWiringTest(unittest.TestCase):
    def test_scratch_node_forwards_unbrowse_proxy_through_clean_env(self):
        script = (ROOT / "test-banks" / "popular-sites" / "scratch-node.sh").read_text()
        self.assertIn(
            '${UNBROWSE_PROXY:+UNBROWSE_PROXY="$UNBROWSE_PROXY"}',
            script,
            "scratch-node.sh uses env -i and must explicitly forward UNBROWSE_PROXY when set",
        )

    def test_gate_bank_accepts_and_passes_unbrowse_proxy_to_round_nodes(self):
        doc = yaml.safe_load((WF / "gate-bank.yml").read_text())
        call_secrets = (doc.get("on") or doc.get(True) or {}).get("workflow_call", {}).get("secrets", {})
        self.assertIn("UNBROWSE_PROXY", call_secrets)
        self.assertFalse(call_secrets["UNBROWSE_PROXY"].get("required", True))

        start_steps = [
            s
            for job in doc["jobs"].values()
            for s in (job.get("steps") or [])
            if "start-rounds.sh" in str(s.get("run", ""))
        ]
        self.assertEqual(len(start_steps), 2, "expected initial and retry start-rounds.sh steps")
        for s in start_steps:
            self.assertEqual(
                (s.get("env") or {}).get("UNBROWSE_PROXY"),
                "${{ secrets.UNBROWSE_PROXY }}",
                f"step {s.get('name')!r} must pass secrets.UNBROWSE_PROXY",
            )

    def test_qa_and_gate_1k_pass_unbrowse_proxy(self):
        qa = yaml.safe_load((WF / "qa.yml").read_text())
        for job_name in ("bank", "bank-full", "bank-1k"):
            self.assertIn(job_name, qa["jobs"])
            self.assertEqual(
                (qa["jobs"][job_name].get("secrets") or {}).get("UNBROWSE_PROXY"),
                "${{ secrets.UNBROWSE_PROXY }}",
                f"qa.yml job {job_name} must forward UNBROWSE_PROXY",
            )
        qa_steps = qa["jobs"]["qa"]["steps"]
        node_steps = [
            s for s in qa_steps
            if "start-node.sh" in str(s.get("run", "")) or "scratch-node.sh" in str(s.get("run", ""))
        ]
        self.assertGreaterEqual(len(node_steps), 2)
        for s in node_steps:
            self.assertEqual(
                (s.get("env") or {}).get("UNBROWSE_PROXY"),
                "${{ secrets.UNBROWSE_PROXY }}",
                f"qa.yml step {s.get('name')!r} must pass secrets.UNBROWSE_PROXY",
            )

        g1k = yaml.safe_load((WF / "gate-1k.yml").read_text())
        for jname, job in g1k["jobs"].items():
            if "gate-bank.yml" in str(job.get("uses", "")):
                self.assertEqual(
                    (job.get("secrets") or {}).get("UNBROWSE_PROXY"),
                    "${{ secrets.UNBROWSE_PROXY }}",
                    f"gate-1k.yml job {jname} must forward UNBROWSE_PROXY",
                )

    def test_pr_agent_checks_passes_unbrowse_proxy_to_qa_and_slice_nodes(self):
        pr = yaml.safe_load((WF / "pr-agent-checks.yml").read_text())
        for job_name in ("qa", "slice"):
            steps = pr["jobs"][job_name]["steps"]
            node_steps = [
                s for s in steps
                if any(k in str(s.get("run", "")) for k in ("start-node.sh", "scratch-node.sh", "start-rounds.sh"))
            ]
            self.assertGreaterEqual(len(node_steps), 1, f"expected node start step in pr-agent-checks.{job_name}")
            for s in node_steps:
                self.assertEqual(
                    (s.get("env") or {}).get("UNBROWSE_PROXY"),
                    "${{ secrets.UNBROWSE_PROXY }}",
                    f"pr-agent-checks.{job_name} step {s.get('name')!r} must pass secrets.UNBROWSE_PROXY",
                )

    def test_no_hardcoded_proxy_credentials_in_workflows_or_gate(self):
        pattern = re.compile(r"socks5h?://[^/\s'\"]+:[^@\s'\"]+@|rapidproxy\.io", re.IGNORECASE)
        for folder in (WF, ROOT / "test-banks" / "gate", ROOT / "test-banks" / "popular-sites"):
            for path in folder.rglob("*"):
                if path.is_file() and path.suffix in {".yml", ".yaml", ".sh", ".py", ".md", ".json"}:
                    text = path.read_text(errors="replace")
                    self.assertIsNone(
                        pattern.search(text),
                        f"{path.relative_to(ROOT)} must never contain hardcoded proxy credentials or host",
                    )


if __name__ == "__main__":
    unittest.main()
