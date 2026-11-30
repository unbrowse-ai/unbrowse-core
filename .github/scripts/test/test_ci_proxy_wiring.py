#!/usr/bin/env python3
"""Guarantees scratch-node.sh forwards optional UNBROWSE_PROXY through clean env, workflows never hardcode proxy
credentials, and the parallel gate slice uses direct Boat + residential Mac shards rather than the SOCKS5 proxy."""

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

    def test_gate_bank_accepts_optional_unbrowse_proxy_for_non_slice_scopes(self):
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
            val = str((s.get("env") or {}).get("UNBROWSE_PROXY", ""))
            self.assertIn("secrets.UNBROWSE_PROXY", val)
            self.assertIn("env.SCOPE == 'slice'", val)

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
