"""Unit tests for the Contract-Graph bench generator and DAG runner (`bench_contracts.py`)."""
from __future__ import annotations

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import textwrap
import unittest

GATE_DIR = Path(__file__).resolve().parent
if str(GATE_DIR) not in sys.path:
    sys.path.insert(0, str(GATE_DIR))

import bench_contracts  # noqa: E402


FAKE_RUNNER_CODE = textwrap.dedent(
    """\
    import argparse, json, pathlib, sys
    ap = argparse.ArgumentParser()
    ap.add_argument("--bench-dir", required=True)
    ap.add_argument("--task-id", required=True)
    args = ap.parse_args()
    log = pathlib.Path(args.bench_dir) / "invoked.log"
    with log.open("a") as f:
        f.write(args.task_id + "\\n")
    tid = args.task_id
    if tid == "top1k:alpha.example":
        out = {"id": tid, "phase": "cold", "outcome": "right", "browsed": True, "tool_calls": 1, "needed_hands": False, "wall_s": 1.2, "meta": {"total_cost_usd": 0.05}, "judge": {"meets_check": True}}
    elif tid == "top1k:alpha.example#warm":
        out = {"id": tid, "after": "top1k:alpha.example", "phase": "warm", "outcome": "right", "browsed": False, "tool_calls": 1, "needed_hands": False, "wall_s": 0.4, "meta": {"total_cost_usd": 0.02}, "judge": {"meets_check": True}}
    elif tid == "top1k:walled.example":
        out = {"id": tid, "phase": "cold", "outcome": "set_aside", "browsed": True, "tool_calls": 1, "needed_hands": True, "wall_s": 0.8, "meta": {"total_cost_usd": 0.03}, "fail_reason": "auth", "judge": {"wall_kind": "auth"}}
    elif tid == "top1k:warmbrowse.example":
        out = {"id": tid, "phase": "cold", "outcome": "right", "browsed": True, "tool_calls": 1, "needed_hands": False, "wall_s": 1.0, "meta": {"total_cost_usd": 0.04}, "judge": {"meets_check": True}}
    elif tid == "top1k:warmbrowse.example#warm":
        out = {"id": tid, "after": "top1k:warmbrowse.example", "phase": "warm", "outcome": "right", "browsed": True, "tool_calls": 2, "needed_hands": False, "wall_s": 2.0, "meta": {"total_cost_usd": 0.05}, "judge": {"meets_check": True}}
    else:
        out = {"id": tid, "phase": "cold", "outcome": "honest_fail", "browsed": True, "tool_calls": 1, "needed_hands": False, "wall_s": 0.5, "meta": {"total_cost_usd": 0.02}}
    print(json.dumps(out))
    """
)


class BenchContractsTests(unittest.TestCase):
    def test_a_gate_the_node_raised_on_its_own_vault_is_an_engine_failure_not_a_wall(self) -> None:
        task = {"id": "top1k:facebook.com"}
        site_wall = {"outcome": "set_aside", "browsed": True, "judge": {"wall_kind": "auth"},
                     "answer": {"status": "gate", "gate": {"kind": "auth", "evidence": "a password form; SMS code asked"}}}
        passed, summary, ev = bench_contracts._evaluate_result(task, site_wall)
        self.assertFalse(passed)
        self.assertEqual(ev["wall_kind"], "auth")
        self.assertTrue(summary.startswith("QUARANTINED_WALL"), summary)

        node_gate = {"outcome": "set_aside", "browsed": True, "judge": {},
                     "answer": {"status": "gate", "gate": {"kind": "auth", "evidence":
                         "each fill returned 'the vault holds no password for <account> on facebook.com: one an older "
                         "build kept in the system's keystore isn't read, so import the login again'"}}}
        passed, summary, ev = bench_contracts._evaluate_result(task, node_gate)
        self.assertFalse(passed)
        self.assertIsNone(ev["wall_kind"], "a node-side vault refusal must not be quarantined as the site's wall")
        self.assertEqual(ev["outcome"], "node_vault_unreadable")
        self.assertIn("the vault holds no password", summary)

    def _write_mini_bank(self, root: Path) -> Path:
        bank = root / "mini-bank.json"
        bank.write_text(
            json.dumps(
                {
                    "schema_version": 1,
                    "cases": [
                        {"site": "alpha.example", "kind": "read", "url": "https://alpha.example/", "goal": "read alpha"},
                        {"site": "walled.example", "kind": "read", "url": "https://walled.example/", "goal": "read walled"},
                        {"site": "warmbrowse.example", "kind": "search", "url": "https://warmbrowse.example/s?q={q}", "goal": "search warmbrowse", "values": ["one", "two"]},
                    ],
                }
            )
        )
        return bank

    def test_site_slug_uniqueness_and_contract_name_format(self) -> None:
        used: set[str] = set()
        s1 = bench_contracts.site_slug("bbc.co.uk", used)
        s2 = bench_contracts.site_slug("bbc-co.uk", used)
        self.assertEqual(s1, "top1k-bbc-co-uk")
        self.assertNotEqual(s1, s2)
        self.assertRegex(s1, r"^[a-z0-9][a-z0-9_-]*$")
        self.assertRegex(s2, r"^[a-z0-9][a-z0-9_-]*$")

    def test_init_and_pooled_dag_run_blocks_warm_on_cold_wall_and_enforces_key1(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bank = self._write_mini_bank(root)
            bench_dir = root / "bench"
            fake = root / "fake_runner.py"
            fake.write_text(FAKE_RUNNER_CODE)

            rc = bench_contracts.main(["init", "--bench-dir", str(bench_dir), "--bank", str(bank)])
            self.assertEqual(rc, 0)

            reg = bench_dir / ".contracts" / "regressions"
            names = sorted(p.stem for p in reg.glob("*.json"))
            self.assertEqual(
                names,
                [
                    "top1k-alpha-example-cold",
                    "top1k-alpha-example-warm",
                    "top1k-walled-example-cold",
                    "top1k-walled-example-warm",
                    "top1k-warmbrowse-example-cold",
                    "top1k-warmbrowse-example-warm",
                ],
            )
            warm_def = json.loads((reg / "top1k-alpha-example-warm.json").read_text())
            self.assertEqual(warm_def["requires"], ["top1k-alpha-example-cold"])
            self.assertEqual(warm_def["uses_evidence_from"], ["top1k-alpha-example-cold"])

            old_env = os.environ.get("BENCH_FAKE_RUNNER")
            os.environ["BENCH_FAKE_RUNNER"] = str(fake)
            try:
                rc = bench_contracts.main(["run", "--bench-dir", str(bench_dir), "--workers", "2", "--per", "2", "--warm-jobs", "2"])
            finally:
                if old_env is None:
                    os.environ.pop("BENCH_FAKE_RUNNER", None)
                else:
                    os.environ["BENCH_FAKE_RUNNER"] = old_env
            self.assertEqual(rc, 0)

            invoked = (bench_dir / "invoked.log").read_text().splitlines()
            # Crucial DAG invariant: walled.example#warm was NEVER invoked!
            self.assertNotIn("top1k:walled.example#warm", invoked)
            self.assertIn("top1k:alpha.example#warm", invoked)

            results = json.loads((bench_dir / ".contract-runs" / "check-results.json").read_text())
            self.assertEqual(results["top1k-alpha-example-cold"]["status"], "PASS")
            self.assertEqual(results["top1k-alpha-example-warm"]["status"], "PASS")
            self.assertEqual(results["top1k-walled-example-cold"]["status"], "FAIL")
            self.assertEqual(results["top1k-walled-example-warm"]["status"], "BLOCKED")
            # Key 1 deterministic check: warm that opened the browser must FAIL even if judge said right!
            self.assertEqual(results["top1k-warmbrowse-example-cold"]["status"], "PASS")
            self.assertEqual(results["top1k-warmbrowse-example-warm"]["status"], "FAIL")

            walled_ev = json.loads((bench_dir / "evidence" / "top1k-walled-example-cold.json").read_text())
            self.assertEqual(walled_ev["wall_kind"], "auth")
            score_md = (bench_dir / "score.md").read_text()
            self.assertIn("Warm calls saved by DAG blocking:** 1", score_md)
            self.assertIn("Recorded model cost:** $0.19", score_md)

    def test_generated_contracts_are_accepted_by_contract_graph_cli(self) -> None:
        contract_py = Path.home() / ".gemini/config/plugins/drive-contract/scripts/contract.py"
        if not contract_py.is_file():
            self.skipTest("contract.py not installed")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bank = self._write_mini_bank(root)
            bench_dir = root / "bench"
            fake = root / "fake_runner.py"
            fake.write_text(FAKE_RUNNER_CODE)
            self.assertEqual(bench_contracts.main(["init", "--bench-dir", str(bench_dir), "--bank", str(bank)]), 0)

            g = subprocess.run(
                [sys.executable, str(contract_py), "--project", str(bench_dir), "graph"],
                capture_output=True,
                text=True,
            )
            self.assertEqual(g.returncode, 0, g.stdout + g.stderr)
            self.assertIn("top1k-alpha-example-warm <- top1k-alpha-example-cold [evidence: top1k-alpha-example-cold]", g.stdout)

            env = dict(os.environ, BENCH_FAKE_RUNNER=str(fake))
            c = subprocess.run(
                [sys.executable, str(contract_py), "--project", str(bench_dir), "check", "top1k-alpha-example-warm"],
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(c.returncode, 0, c.stdout + c.stderr)
            self.assertIn("PASS top1k-alpha-example-cold", c.stdout)
            self.assertIn("PASS top1k-alpha-example-warm", c.stdout)

    def test_early_stop_ignores_quarantined_walls_and_breaks_out_on_engine_failure(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bank = root / "four-bank.json"
            bank.write_text(
                json.dumps(
                    {
                        "schema_version": 1,
                        "cases": [
                            {"site": "walled.example", "kind": "read", "url": "https://walled.example/", "goal": "read walled"},
                            {"site": "warmbrowse.example", "kind": "search", "url": "https://warmbrowse.example/s?q={q}", "goal": "search warmbrowse", "values": ["one", "two"]},
                            {"site": "alpha.example", "kind": "read", "url": "https://alpha.example/", "goal": "read alpha"},
                        ],
                    }
                )
            )
            logins_file = root / "logins.json"
            logins_file.write_text(
                json.dumps(
                    {
                        "logins": [
                            {"site": "www.walled.example", "ref": "vault:walled.example:u1"},
                            {"site": "sub.warmbrowse.example", "ref": "vault:warmbrowse.example:u1"},
                            {"site": "alpha.example", "ref": "vault:alpha.example:u1"},
                            {"site": "not-in-bank.example", "ref": "vault:other:u1"},
                        ]
                    }
                )
            )
            bench_dir = root / "bench"
            fake = root / "fake_runner.py"
            fake.write_text(FAKE_RUNNER_CODE)

            rc = bench_contracts.main(["init", "--bench-dir", str(bench_dir), "--bank", str(bank), "--from-logins-json", str(logins_file)])
            self.assertEqual(rc, 0)
            cfg = json.loads((bench_dir / "bench-config.json").read_text())
            self.assertEqual(list(cfg["slug_by_site"].keys()), ["walled.example", "warmbrowse.example", "alpha.example"])

            old_env = os.environ.get("BENCH_FAKE_RUNNER")
            os.environ["BENCH_FAKE_RUNNER"] = str(fake)
            try:
                # per=1, workers=1 -> runs walled.example (wall -> ignored!), then warmbrowse.example (warm Key1 FAIL -> breakout!), skips alpha.example!
                rc = bench_contracts.main([
                    "run", "--bench-dir", str(bench_dir),
                    "--workers", "1", "--per", "1", "--warm-jobs", "1",
                    "--stop-on-fail", "1",
                ])
            finally:
                if old_env is None:
                    os.environ.pop("BENCH_FAKE_RUNNER", None)
                else:
                    os.environ["BENCH_FAKE_RUNNER"] = old_env

            self.assertEqual(rc, 3)
            invoked = (bench_dir / "invoked.log").read_text().splitlines()
            self.assertIn("top1k:walled.example", invoked)
            self.assertNotIn("top1k:walled.example#warm", invoked)
            self.assertIn("top1k:warmbrowse.example#warm", invoked)
            self.assertNotIn("top1k:alpha.example", invoked)

            breakout = json.loads((bench_dir / "breakout.json").read_text())
            self.assertEqual(breakout["failures"][0]["contract"], "top1k-warmbrowse-example-warm")
            self.assertEqual(breakout["failures"][0]["key1_ok"], False)

    def test_login_mode_excludes_sensitive_sites_and_includes_register_contracts(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bank = root / "bank-mix.json"
            bank.write_text(
                json.dumps(
                    {
                        "schema_version": 1,
                        "cases": [
                            {"site": "github.com", "kind": "search", "url": "https://github.com/search?q={q}", "goal": "search repos", "values": ["rust", "zig"]},
                            {"site": "paypal.com", "kind": "read", "url": "https://paypal.com/", "goal": "read paypal"},
                        ],
                    }
                )
            )
            logins_file = root / "logins.json"
            logins_file.write_text(
                json.dumps(
                    {
                        "logins": [
                            {"site": "github.com", "ref": "vault:github.com:u"},
                            {"site": "paypal.com", "ref": "vault:paypal.com:u"},
                        ]
                    }
                )
            )
            bench_dir = root / "bench-login"
            rc = bench_contracts.main([
                "init",
                "--bench-dir", str(bench_dir),
                "--bank", str(bank),
                "--from-logins-json", str(logins_file),
                "--auth-mode", "login",
                "--use-existing-mcp",
                "--include-register",
            ])
            self.assertEqual(rc, 0)
            cfg = json.loads((bench_dir / "bench-config.json").read_text())
            self.assertEqual(cfg["auth_mode"], "login")
            self.assertTrue(cfg["use_existing_mcp"])
            # paypal.com must be excluded by default; github.com kept with phase=login; 3 register tasks included!
            self.assertIn("top1k:github.com", cfg["tasks_by_id"])
            self.assertEqual(cfg["tasks_by_id"]["top1k:github.com"]["phase"], "login")
            self.assertNotIn("top1k:paypal.com", cfg["tasks_by_id"])
            authed_ids = [tid for tid, t in cfg["tasks_by_id"].items() if t.get("phase") == "authed"]
            self.assertEqual(len(authed_ids), 3)
            # Verify EXISTING_MCP mode in run_gate.claude_cmd omits --strict-mcp-config and keeps mcp__unbrowse
            ns = bench_contracts.types.SimpleNamespace(claude="claude", max_turns=25)
            argv = bench_contracts.run_gate.claude_cmd(ns, "hi", "sys", "sonnet", mcp=bench_contracts.run_gate.EXISTING_MCP)
            self.assertNotIn("--strict-mcp-config", argv)
            self.assertIn("--allowedTools", argv)
            self.assertIn("mcp__unbrowse,mcp__plugin_unbrowse_unbrowse", argv)
            self.assertTrue(bench_contracts.run_gate.is_unbrowse_tool("mcp__plugin_unbrowse_unbrowse__unbrowse_logins"))


if __name__ == "__main__":
    unittest.main()
