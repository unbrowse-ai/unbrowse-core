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
from unittest.mock import patch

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
        out = {"id": tid, "phase": "cold", "outcome": "right", "trace": [{"tool": "mcp__unbrowse__unbrowse_walk", "input": {}, "is_error": False, "said": {"route": "r0"}}],  "browsed": True, "tool_calls": 1, "needed_hands": False, "wall_s": 1.2, "meta": {"total_cost_usd": 0.05}, "judge": {"meets_check": True}}
    elif tid == "top1k:alpha.example#warm":
        out = {"id": tid, "after": "top1k:alpha.example", "phase": "warm", "outcome": "right", "browsed": False, "tool_calls": 1, "needed_hands": False, "wall_s": 0.4, "meta": {"total_cost_usd": 0.02}, "judge": {"meets_check": True}}
    elif tid == "top1k:walled.example":
        out = {"id": tid, "phase": "cold", "outcome": "set_aside", "browsed": True, "tool_calls": 1, "needed_hands": True, "wall_s": 0.8, "meta": {"total_cost_usd": 0.03}, "fail_reason": "auth", "judge": {"wall_kind": "auth"}}
    elif tid == "top1k:warmbrowse.example":
        out = {"id": tid, "phase": "cold", "outcome": "right", "trace": [{"tool": "mcp__unbrowse__unbrowse_walk", "input": {}, "is_error": False, "said": {"route": "r0"}}],  "browsed": True, "tool_calls": 1, "needed_hands": False, "wall_s": 1.0, "meta": {"total_cost_usd": 0.04}, "judge": {"meets_check": True}}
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

            rc = bench_contracts.main(["init", "--bench-dir", str(bench_dir), "--bank", str(bank), "--no-nonsense"])
            self.assertEqual(rc, 0)

            reg = bench_dir / ".contracts" / "regressions"
            names = sorted(p.stem for p in reg.glob("*.json"))
            self.assertEqual(
                names,
                [
                    "top1k-alpha-example-cold",
                    "top1k-alpha-example-warm",
                    "top1k-pass-ratchet",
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


def _solve_step() -> dict:
    return {"tool": "mcp__unbrowse__unbrowse_challenge", "input": {"action": "solve"}, "is_error": False, "result": "{}"}


class NativeBenchTests(unittest.TestCase):
    """Lewis, 29 November 2026: "convert the 1k site benchmark into contract drive native and prevent regressions of
    the pass while passing all cold then warm and make sure warm is faster than cold, and that we hook up the solver
    for blockers"."""

    def _bank(self, root: Path, sites: list[str]) -> Path:
        bank = root / "bank.json"
        bank.write_text(json.dumps({"schema_version": 1, "cases": [
            {"site": s, "kind": "search", "url": f"https://{s}/s?q={{q}}", "goal": f"search {s}", "values": ["one", "two"]}
            for s in sites]}))
        return bank

    def _run(self, bench_dir: Path, runner: Path, **env: str) -> int:
        saved = {k: os.environ.get(k) for k in ("BENCH_FAKE_RUNNER", *env)}
        os.environ["BENCH_FAKE_RUNNER"] = str(runner)
        os.environ.update(env)
        try:
            return bench_contracts.main(["run", "--bench-dir", str(bench_dir), "--workers", "1", "--per", "4", "--warm-jobs", "2"])
        finally:
            for k, v in saved.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v

    def _runner(self, root: Path) -> Path:
        """A fake agent: `<site>` cold takes COLD_S, warm WARM_S; a site named in FAIL fails; a site named in WALL
        reports a bot wall, having tried the solver only when SOLVED names it."""
        code = textwrap.dedent("""\
            import argparse, json, os
            ap = argparse.ArgumentParser(); ap.add_argument("--bench-dir"); ap.add_argument("--task-id"); a = ap.parse_args()
            tid = a.task_id; warm = tid.endswith(("#warm", "#again")); site = tid.replace("top1k:", "").replace("#warm", "").replace("#again", "")
            with open(os.path.join(a.bench_dir, "invoked.log"), "a") as f: f.write(tid + "\\n")
            names = lambda k: [s for s in os.environ.get(k, "").split(",") if s]
            out = {"id": tid, "phase": "warm" if warm else "cold", "outcome": "right", "browsed": not warm,
                   "wall_s": float(os.environ.get("WARM_S" if warm else "COLD_S", "0.5" if warm else "2.0")),
                   "judge": {"meets_check": True}, "trace": [], "tool_calls": 1, "needed_hands": False, "meta": {"total_cost_usd": 0.01}}
            none = tid.endswith("#none"); site = site.replace("#none", "")
            if none:
                out.update(phase="warm", browsed=False, wall_s=float(os.environ.get("WARM_S", "0.5")),
                           outcome="confidently_wrong" if site in names("ECHO") else "right")
            if "@" in site and os.environ.get("ACTION_COLD_S") and not warm: out["wall_s"] = float(os.environ["ACTION_COLD_S"])
            if warm or none: out["after"] = "top1k:" + site
            elif not none: out["trace"] = [{"tool": "mcp__unbrowse__unbrowse_walk", "input": {}, "is_error": False, "said": {"route": "r-" + site}}]
            if site in names("LEAK") and not none:
                out["answer"] = {"status": "answered", "items": ["Plans — jar:currentURLplans/"]}
            if site.split("@")[0] in names("FAIL") and not none and ("@" not in site or os.environ.get("FAIL_ACTIONS")):
                out.update(outcome="honest_fail", judge={"why": "no data"})
            if tid in names("INFRA"):
                out.update(outcome="infra", fail_reason="off_node: connected search tool")
            if site in names("WALL") and not warm and not none:
                out.update(outcome="set_aside", judge={"wall_kind": "bot"},
                           answer={"status": "gate", "gate": {"kind": "bot", "evidence": "a reCAPTCHA"}})
                if site in names("SOLVED"):
                    out["trace"] = [{"tool": "mcp__unbrowse__unbrowse_challenge", "input": {"action": "solve"}, "is_error": False, "result": "{}"}]
            print(json.dumps(out))
            """)
        path = root / "runner.py"
        path.write_text(code)
        return path

    def _results(self, bench_dir: Path) -> dict:
        return json.loads((bench_dir / ".contract-runs" / "check-results.json").read_text())

    def test_provider_quota_stops_the_pool_and_resume_retries_the_chain(self) -> None:
        from test_run_gate import FAKE

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench = root / "bench"
            client = root / "claude"
            client.write_text(FAKE)
            client.chmod(0o755)
            calls = root / "calls.jsonl"
            mcp = root / "mcp.json"
            mcp.write_text("{}")
            bank = self._bank(root, ["a.example", "b.example"])
            self.assertEqual(bench_contracts.main([
                "init", "--bench-dir", str(bench), "--bank", str(bank),
                "--mcp-config", str(mcp), "--claude", str(client), "--solver", "none",
            ]), 0)
            run = ["run", "--bench-dir", str(bench), "--workers", "1", "--per", "1", "--resume"]
            refusal = "You've hit your org's monthly spend limit"
            with patch.dict(os.environ, {"FAKE_LOG": str(calls), "FAKE_CLIENT": json.dumps({"final": refusal})}):
                self.assertEqual(bench_contracts.main(run), 4, "the operator must see the provider stop")
                self.assertEqual(len(calls.read_text().splitlines()), 1, "no later site starts")
                history = (bench / ".contract-runs" / "check-results.json")
                self.assertNotIn("top1k-a-example-cold", json.loads(history.read_text()) if history.exists() else {})
                self.assertFalse((bench / "evidence" / "top1k-a-example-cold.json").exists())
                attempt = bench_contracts.run_gate.load_results(str(bench / "results.jsonl"))["top1k:a.example"]
                self.assertEqual(attempt["outcome"], "infra")

                os.environ["FAKE_CLIENT"] = json.dumps({"tool_text": "unavailable", "answer": {"status": "failed"}})
                self.assertEqual(bench_contracts.main(run), 0)
                self.assertEqual(len(calls.read_text().splitlines()), 3)
                self.assertEqual(self._results(bench)["top1k-a-example-cold"]["status"], "FAIL")
                self.assertEqual(self._results(bench)["top1k-a-example-warm"]["status"], "BLOCKED")

    def test_resume_retries_infra_without_repeat_of_settled_failures(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench = root / "bench"
            runner = self._runner(root)
            bank = self._bank(root, ["a.example", "b.example", "c.example", "d.example"])
            self.assertEqual(bench_contracts.main([
                "init", "--bench-dir", str(bench), "--bank", str(bank), "--no-nonsense",
            ]), 0)
            self._run(bench, runner, INFRA="top1k:a.example,top1k:b.example#warm", FAIL="c.example")
            invoked = bench / "invoked.log"
            before = len(invoked.read_text().splitlines())
            with patch.dict(os.environ, {"BENCH_FAKE_RUNNER": str(runner)}):
                self.assertEqual(bench_contracts.main([
                    "run", "--bench-dir", str(bench), "--workers", "1", "--per", "1", "--resume",
                ]), 0)
            self.assertEqual(invoked.read_text().splitlines()[before:], [
                "top1k:a.example", "top1k:a.example#warm", "top1k:b.example", "top1k:b.example#warm",
            ])
            results = self._results(bench)
            self.assertEqual(results["top1k-a-example-warm"]["status"], "PASS")
            self.assertEqual(results["top1k-b-example-warm"]["status"], "PASS")
            self.assertEqual(results["top1k-c-example-cold"]["status"], "FAIL")

    def test_explicit_judge_rejection_invalidates_a_saved_pass(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench = root / "bench"
            runner = self._runner(root)
            self.assertEqual(bench_contracts.main([
                "init", "--bench-dir", str(bench), "--bank", str(self._bank(root, ["a.example", "b.example"])),
                "--no-nonsense",
            ]), 0)
            self._run(bench, runner)
            path = bench / "evidence" / "top1k-a-example-cold.json"
            evidence = json.loads(path.read_text())
            evidence["judge"] = {"meets_check": True, "finished": False, "accurate": False}
            path.write_text(json.dumps(evidence))

            verifier = GATE_DIR.parents[1] / ".contracts" / "verify_top1k_all_pass.py"
            check = subprocess.run([sys.executable, str(verifier), str(bench)], capture_output=True, text=True)
            self.assertEqual(check.returncode, 1, check.stdout + check.stderr)
            self.assertIn("top1k-a-example-cold", check.stdout)

            invoked = bench / "invoked.log"
            before = len(invoked.read_text().splitlines())
            with patch.dict(os.environ, {"BENCH_FAKE_RUNNER": str(runner)}):
                self.assertEqual(bench_contracts.main([
                    "run", "--bench-dir", str(bench), "--workers", "1", "--per", "1", "--resume",
                ]), 0)
            self.assertEqual(invoked.read_text().splitlines()[before:], ["top1k:a.example", "top1k:a.example#warm"])
            check = subprocess.run([sys.executable, str(verifier), str(bench)], capture_output=True, text=True)
            self.assertEqual(check.returncode, 0, check.stdout + check.stderr)

    def test_a_warm_run_no_faster_than_its_cold_run_fails(self) -> None:
        task = {"id": "top1k:a.example#warm", "after": "top1k:a.example"}
        res = {"outcome": "right", "browsed": False, "wall_s": 3.0}
        passed, summary, ev = bench_contracts._evaluate_result(task, res, cold={"wall_s": 2.0, "passed": True})
        self.assertFalse(passed, summary)
        self.assertTrue(summary.startswith("FAIL_SLOWER"), summary)
        self.assertEqual((ev["wall_s"], ev["cold_wall_s"]), (3.0, 2.0))
        passed, summary, ev = bench_contracts._evaluate_result(task, dict(res, wall_s=0.7), cold={"wall_s": 2.0, "passed": True})
        self.assertTrue(passed, summary)
        self.assertIn("faster=2.9x", summary)
        passed, summary, _ = bench_contracts._evaluate_result(task, dict(res, wall_s=0.7), cold=None)
        self.assertFalse(passed, "a warm with no cold timing to beat has not shown it is faster")
        self.assertIn("no cold timing", summary)

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench_dir = root / "bench"
            self.assertEqual(bench_contracts.main(["init", "--bench-dir", str(bench_dir), "--bank", str(self._bank(root, ["a.example"]))]), 0)
            self._run(bench_dir, self._runner(root), COLD_S="1.0", WARM_S="1.5")
            results = self._results(bench_dir)
            self.assertEqual(results["top1k-a-example-cold"]["status"], "PASS")
            self.assertEqual(results["top1k-a-example-warm"]["status"], "FAIL")
            log = (bench_dir / ".contract-runs" / "logs" / "top1k-a-example-warm.log").read_text()
            self.assertIn("FAIL_SLOWER", log)

    def test_every_cold_runs_before_any_warm(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench_dir = root / "bench"
            sites = ["a.example", "b.example", "c.example"]
            self.assertEqual(bench_contracts.main(["init", "--bench-dir", str(bench_dir), "--bank", str(self._bank(root, sites))]), 0)
            self._run(bench_dir, self._runner(root))
            results = self._results(bench_dir)
            colds = [results[f"top1k-{s.replace('.', '-')}-cold"] for s in sites]
            warms = [results[f"top1k-{s.replace('.', '-')}-warm"] for s in sites]
            self.assertTrue(all(r["status"] == "PASS" for r in colds + warms), results)
            invoked = (bench_dir / "invoked.log").read_text().split()
            twin = lambda t: t.endswith(("#warm", "#none"))
            last_cold = max(i for i, t in enumerate(invoked) if not twin(t))
            first_warm = min(i for i, t in enumerate(invoked) if twin(t))
            self.assertLess(last_cold, first_warm, f"a warm ran before every cold had: {invoked}")

    def test_a_site_that_passed_and_now_fails_breaks_the_ratchet(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench_dir = root / "bench"
            runner = self._runner(root)
            self.assertEqual(bench_contracts.main(["init", "--bench-dir", str(bench_dir), "--bank", str(self._bank(root, ["a.example", "b.example"]))]), 0)
            ratchet = json.loads((bench_dir / ".contracts" / "regressions" / "top1k-pass-ratchet.json").read_text())
            self.assertEqual(ratchet["role"], "behavioral")

            self._run(bench_dir, runner, FAIL="b.example")
            floor = json.loads((bench_dir / "pass-floor.json").read_text())
            self.assertEqual(sorted(floor["sites"]), ["a.example"], "a site joins the floor once its cold and warm both passed")
            self.assertEqual(bench_contracts.main(["ratchet", "--bench-dir", str(bench_dir)]), 0)

            self._run(bench_dir, runner, FAIL="a.example")
            floor = json.loads((bench_dir / "pass-floor.json").read_text())
            self.assertIn("a.example", floor["sites"], "the floor only rises: a failing run never removes a site")
            out = subprocess.run([sys.executable, str(GATE_DIR / "bench_contracts.py"), "ratchet", "--bench-dir", str(bench_dir)],
                                 capture_output=True, text=True)
            self.assertEqual(out.returncode, 1, out.stdout + out.stderr)
            self.assertIn("CHANGED top1k:a.example", out.stdout)
            self.assertIn("passes 1 of a floor of 2", out.stdout, "b.example passed this time and joined the floor")

    def test_the_ratchet_is_checked_by_contract_graph_itself(self) -> None:
        contract_py = bench_contracts.contract_graph_script()
        if contract_py is None:
            self.skipTest("contract-graph plugin not installed")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench_dir = root / "bench"
            self.assertEqual(bench_contracts.main(["init", "--bench-dir", str(bench_dir), "--bank", str(self._bank(root, ["a.example"]))]), 0)
            self._run(bench_dir, self._runner(root))
            c = subprocess.run([sys.executable, str(contract_py), "--project", str(bench_dir), "check", "top1k-pass-ratchet"],
                               capture_output=True, text=True)
            self.assertEqual(c.returncode, 0, c.stdout + c.stderr)
            self.assertIn("PASS top1k-pass-ratchet", c.stdout)
            regressions = bench_contracts.contract_graph_module("regressions")
            loaded = regressions.load(bench_dir)
            results = self._results(bench_dir)
            for name in ("top1k-a-example-cold", "top1k-a-example-warm"):
                self.assertEqual(results[name]["definition"], regressions.definition_digest(loaded[name]),
                                 f"{name}: the runner's record must be contract-graph's own")

    def test_a_resumed_run_skips_every_site_already_settled(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench_dir = root / "bench"
            runner = self._runner(root)
            sites = ["a.example", "b.example", "c.example"]
            self.assertEqual(bench_contracts.main(["init", "--bench-dir", str(bench_dir), "--bank", str(self._bank(root, sites))]), 0)
            # A run cut short after a.example (passed) and b.example (failed cold, warm blocked).
            bench_contracts._save_check_results(bench_dir, {
                "top1k-a-example-cold": {"status": "PASS"}, "top1k-a-example-warm": {"status": "PASS"},
                "top1k-a-example-none": {"status": "PASS"},
                "top1k-b-example-cold": {"status": "FAIL"}, "top1k-b-example-warm": {"status": "BLOCKED"},
                "top1k-c-example-cold": {"status": "PASS"},
            })
            saved = os.environ.get("BENCH_FAKE_RUNNER")
            os.environ["BENCH_FAKE_RUNNER"] = str(runner)
            try:
                rc = bench_contracts.main(["run", "--bench-dir", str(bench_dir), "--workers", "1", "--per", "4", "--resume"])
            finally:
                os.environ.pop("BENCH_FAKE_RUNNER") if saved is None else os.environ.__setitem__("BENCH_FAKE_RUNNER", saved)
            self.assertEqual(rc, 0)
            invoked = (bench_dir / "invoked.log").read_text().split()
            self.assertEqual(sorted(invoked), ["top1k:c.example", "top1k:c.example#none", "top1k:c.example#warm"],
                             "settled sites are skipped; a site with a cold but no warm result runs again from its cold")

    def test_a_cold_that_learned_no_route_has_not_met_its_claim(self) -> None:
        task = {"id": "top1k:a.example"}
        kept = {"outcome": "right", "browsed": True, "wall_s": 30.0, "trace": [
            {"tool": "mcp__unbrowse__unbrowse_walk", "input": {}, "is_error": False, "said": {"route": "0123456789abcdef"}}]}
        self.assertEqual(bench_contracts.run_gate.saved_routes(kept), ["0123456789abcdef"])
        passed, summary, ev = bench_contracts._evaluate_result(task, kept)
        self.assertTrue(passed, summary)
        passed, summary, ev = bench_contracts._evaluate_result(task, dict(kept, trace=[]))
        self.assertFalse(passed, "a right answer with no route kept leaves its warm nothing to call")
        self.assertEqual(ev["outcome"], "no_route_learned")
        self.assertTrue(summary.startswith("FAIL_NO_ROUTE"), summary)
        # A route learned when the agent closed the browser with its goal is learned after the answer, so no reply of
        # the trace names it: the node holding one for the site is the route kept.
        passed, summary, ev = bench_contracts._evaluate_result(task, dict(kept, trace=[]), node_routes=["4c24c34de437ab27"])
        self.assertTrue(passed, summary)
        self.assertEqual(ev["saved_routes"], ["4c24c34de437ab27"])
        self.assertEqual(ev["route_from"], "node")

    def test_a_search_site_gets_a_nonsense_twin_that_must_find_nothing(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench_dir = root / "bench"
            bank = self._bank(root, ["a.example", "b.example"])
            data = json.loads(bank.read_text())
            data["cases"].append({"site": "r.example", "kind": "read", "url": "https://r.example/", "goal": "read r"})
            bank.write_text(json.dumps(data))
            self.assertEqual(bench_contracts.main(["init", "--bench-dir", str(bench_dir), "--bank", str(bank)]), 0)
            reg = bench_dir / ".contracts" / "regressions"
            none = json.loads((reg / "top1k-a-example-none.json").read_text())
            self.assertEqual(none["requires"], ["top1k-a-example-cold"])
            cfg = json.loads((bench_dir / "bench-config.json").read_text())
            twin = cfg["tasks_by_id"]["top1k:a.example#none"]
            self.assertTrue(twin["check"].startswith("none:"), twin)
            self.assertIn(twin["value"], twin["url"])
            self.assertFalse((reg / "top1k-r-example-none.json").exists(), "a read has no value to make nonsense of")

            self._run(bench_dir, self._runner(root), ECHO="b.example")
            results = self._results(bench_dir)
            self.assertEqual(results["top1k-a-example-none"]["status"], "PASS")
            self.assertEqual(results["top1k-b-example-none"]["status"], "FAIL", "records served for a nonsense value")
            floor = json.loads((bench_dir / "pass-floor.json").read_text())
            self.assertEqual(sorted(floor["sites"]), ["a.example", "b.example", "r.example"], "a site joins once its cold and warm pass")
            self.assertEqual(floor["sites"]["a.example"]["twins"], ["top1k-a-example-warm", "top1k-a-example-none"])
            self.assertEqual(floor["sites"]["b.example"]["twins"], ["top1k-b-example-warm"], "the floor holds only what passed")
            self.assertEqual(bench_contracts.main(["ratchet", "--bench-dir", str(bench_dir)]), 0, "b's failing nonsense twin never passed")

            self._run(bench_dir, self._runner(root))  # b's nonsense twin passes now, and joins b's floor
            self.assertIn("top1k-b-example-none", json.loads((bench_dir / "pass-floor.json").read_text())["sites"]["b.example"]["twins"])
            self._run(bench_dir, self._runner(root), ECHO="a.example")
            self.assertEqual(bench_contracts.main(["ratchet", "--bench-dir", str(bench_dir)]), 1, "a twin that passed and stopped is CHANGED")

    def _bank_with_values(self, root: Path) -> Path:
        bank = root / "bank.json"
        bank.write_text(json.dumps({"schema_version": 1, "cases": [
            {"site": "a.example", "kind": "search", "url": "https://a.example/s?q={q}", "goal": "search a", "values": ["one", "two", "three"]},
            {"site": "r.example", "kind": "read", "url": "https://r.example/", "goal": "read r's front page"}]}))
        return bank

    def test_every_generated_contract_is_qualified_by_a_failure_it_was_seen_to_have(self) -> None:
        """Lewis, 29 Nov 2026: "turn the entire benchmark into contracts programmatically so that we can ensure they all
        work". A contract counts once it has been seen to fail (drive-contract's `qualified`). `qualify` records it for
        every generated contract: a run the bench saw fail is its pre-work failure, and any other is run once with its
        task's config emptied, which must fail. Afterwards drive-contract's own graph shows no contract unproven."""
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench_dir = root / "bench"
            self.assertEqual(bench_contracts.main(["init", "--bench-dir", str(bench_dir), "--bank", str(self._bank_with_values(root)), "--actions"]), 0)
            self._run(bench_dir, self._runner(root), FAIL="r.example")
            self.assertEqual(bench_contracts.main(["qualify", "--bench-dir", str(bench_dir)]), 0)
            reg = bench_dir / ".contracts" / "regressions"
            defs = {p.stem: json.loads(p.read_text()) for p in reg.glob("*.json")}
            self.assertTrue(all("qualified" in d for d in defs.values()), [n for n, d in defs.items() if "qualified" not in d])
            self.assertEqual(defs["top1k-r-example-cold"]["qualified"]["by"], "pre-work", "the run saw it fail")
            self.assertEqual(defs["top1k-a-example-cold"]["qualified"]["by"], "empty-world", "it passed: its own test fails with its task's config emptied")
            self.assertNotEqual(defs["top1k-a-example-cold"]["qualified"]["exit"], 0)
            script = bench_contracts.contract_graph_script()
            if script is not None:
                graph = subprocess.run([sys.executable, str(script), "--project", str(bench_dir), "graph"], capture_output=True, text=True)
                self.assertNotIn("gate: unproven", graph.stdout, graph.stdout[-600:])

    def test_a_scratch_node_whose_mcp_client_is_missing_is_never_started(self) -> None:
        """The smoke run that exposed it: a bench pointed at a checkout with the node built and no `unb`; every agent's
        MCP server failed to spawn, and each task was spent and recorded as infra."""
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("node", "browser", "scratch.sh"):
                (root / name).write_text("")
            cfg = {"repo_root": str(root), "node": str(root / "node"), "browser": str(root / "browser"),
                   "scratch_script": str(root / "scratch.sh"), "scratch_root": str(root)}
            with self.assertRaises(RuntimeError) as said:
                bench_contracts.start_scratch_node(cfg, 29999, "t")
            self.assertIn("unb", str(said.exception))
            self.assertIn("--unb", str(said.exception))

    def test_each_site_gets_more_actions_than_its_one_task_each_a_chain_of_its_own(self) -> None:
        """Lewis, 29 Nov 2026: "dont just do search, do more actions per site". With --actions a search site also opens
        a result's own page, reads its next page of results and asks a third value; a read site opens an item's page
        and a section from its menu. Each action learns on its own cold and is replayed on its own warm, which depends
        on that cold alone; the third value is a twin of the site's cold."""
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench_dir = root / "bench"
            self.assertEqual(bench_contracts.main(["init", "--bench-dir", str(bench_dir), "--bank", str(self._bank_with_values(root)), "--actions"]), 0)
            reg = bench_dir / ".contracts" / "regressions"
            names = sorted(p.stem for p in reg.glob("top1k-*.json") if p.stem != bench_contracts.RATCHET)
            self.assertEqual(names, sorted([
                "top1k-a-example-cold", "top1k-a-example-warm", "top1k-a-example-none", "top1k-a-example-again",
                "top1k-a-example-detail-cold", "top1k-a-example-detail-warm", "top1k-a-example-next-cold", "top1k-a-example-next-warm",
                "top1k-r-example-cold", "top1k-r-example-warm",
                "top1k-r-example-detail-cold", "top1k-r-example-detail-warm", "top1k-r-example-section-cold", "top1k-r-example-section-warm"]))
            req = lambda n: json.loads((reg / f"{n}.json").read_text()).get("requires")
            self.assertEqual(req("top1k-a-example-detail-warm"), ["top1k-a-example-detail-cold"])
            self.assertEqual(req("top1k-a-example-again"), ["top1k-a-example-cold"])
            self.assertIsNone(req("top1k-a-example-detail-cold"), "an action learns on its own cold")
            tasks = json.loads((bench_dir / "bench-config.json").read_text())["tasks_by_id"]
            again = tasks["top1k:a.example#again"]
            self.assertEqual((again["value"], again["after"]), ("three", "top1k:a.example"))
            detail = tasks["top1k:a.example@detail"]
            self.assertNotIn("after", detail)
            self.assertIn('"one"', detail["task"]) ; self.assertIn("first result", detail["task"])
            self.assertIn("second result", tasks["top1k:a.example@detail#warm"]["task"])
            self.assertEqual(tasks["top1k:a.example@detail#warm"]["after"], "top1k:a.example@detail")
            self.assertTrue(all(t["check"].startswith("count>=") for k, t in tasks.items() if "@" in k), "every action is held to a count")
            self.assertEqual(bench_contracts.site_of_task("top1k:a.example@detail#warm"), "a.example")
            # Without --actions a site has only its task, as the release gate does.
            plain = root / "plain"
            self.assertEqual(bench_contracts.main(["init", "--bench-dir", str(plain), "--bank", str(self._bank_with_values(root))]), 0)
            self.assertFalse(list((plain / ".contracts" / "regressions").glob("*-detail-*.json")))

    def test_an_actions_warm_is_judged_against_its_own_cold_and_a_sites_colds_run_before_its_warms(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench_dir = root / "bench"
            self.assertEqual(bench_contracts.main(["init", "--bench-dir", str(bench_dir), "--bank", str(self._bank_with_values(root)), "--actions"]), 0)
            # The detail cold takes 0.3 s, so its warm (0.5 s) is slower than its own cold, though faster than the site's.
            self._run(bench_dir, self._runner(root), ACTION_COLD_S="0.3")
            results = self._results(bench_dir)
            self.assertEqual(results["top1k-a-example-warm"]["status"], "PASS")
            self.assertEqual(results["top1k-a-example-again"]["status"], "PASS")
            self.assertEqual(results["top1k-a-example-detail-warm"]["status"], "FAIL", "judged against the detail cold's 0.3 s")
            ev = json.loads((bench_dir / "evidence" / "top1k-a-example-detail-warm.json").read_text())
            self.assertEqual(ev["cold_wall_s"], 0.3)
            invoked = (bench_dir / "invoked.log").read_text().split()
            twin = lambda t: t.endswith(("#warm", "#none", "#again"))
            mine = [t for t in invoked if t.startswith("top1k:a.example")]
            self.assertLess(max(i for i, t in enumerate(mine) if not twin(t)), min(i for i, t in enumerate(mine) if twin(t)), mine)
            # Every action runs, whatever the site's own task did; and an action that passes joins its site's floor.
            floor = json.loads((bench_dir / "pass-floor.json").read_text())["sites"]
            self.assertIn("top1k-a-example-detail-cold", floor["a.example"]["twins"])
            self.assertNotIn("top1k-a-example-detail-warm", floor["a.example"]["twins"], "the floor holds only what passed")

    def test_a_reply_with_a_placeholder_or_a_link_that_is_no_address_fails_the_audit(self) -> None:
        task = {"id": "top1k:a.example"}
        walk = {"tool": "mcp__unbrowse__unbrowse_walk", "input": {}, "is_error": False, "said": {"route": "r1"}}
        clean = {"outcome": "right", "browsed": True, "wall_s": 9.0, "trace": [walk],
                 "answer": {"status": "answered", "items": ["Plans — https://a.example/plans/"]}}
        self.assertTrue(bench_contracts._evaluate_result(task, clean)[0])
        leaked = dict(clean, answer={"status": "answered", "items": ["Plans — jar:currentURLplans/"]})
        passed, summary, ev = bench_contracts._evaluate_result(task, leaked)
        self.assertFalse(passed)
        self.assertTrue(summary.startswith("FAIL_AUDIT"), summary)
        self.assertIn("jar:currentURLplans/", " ".join(ev["audit"]))
        relative = {"tool": "mcp__unbrowse__unbrowse_do", "input": {}, "is_error": False, "said": {"how": ["called"]},
                    "result": json.dumps({"how": "called", "result": {"ok": True, "data": {"text": "x", "links": [
                        {"text": "Plans", "url": "https://a.example/plans/"}, {"text": "Docs", "url": "/docs"}]}}})}
        passed, summary, ev = bench_contracts._evaluate_result(task, dict(clean, trace=[walk, relative]))
        self.assertFalse(passed, "a page read's link must be a full address")
        self.assertIn("/docs", " ".join(ev["audit"]))
        templated = {"tool": "mcp__unbrowse__unbrowse_call", "input": {}, "is_error": False,
                     "result": json.dumps({"ok": True, "data": {"searchResults": [
                         {"name": "Galaxy Z Fold8 Case", "pdpURL": "/sg/mobile-accessories/{search}-z-fold8-case/"}]}})}
        passed, summary, ev = bench_contracts._evaluate_result(task, dict(clean, trace=[walk, templated]))
        self.assertFalse(passed, "a route input's placeholder written into the site's own link is no address")
        self.assertIn("{search}", " ".join(ev["audit"]))
        logins = {"tool": "mcp__unbrowse__unbrowse_logins", "input": {}, "is_error": False,
                  "result": json.dumps({"logins": [{"ref": "vault:a.example:me"}]})}
        self.assertTrue(bench_contracts._evaluate_result(task, dict(clean, trace=[walk, logins]))[0],
                        "the vault's own references are what unbrowse_logins is for")
        # A route described by unbrowse_inspect shows its steps with their holes: that is the tool's purpose, and no
        # caller is handed the template as a link. The smoke run that exposed it: roblox.com's third value and nonsense
        # twins, whose agents inspected the search route (`…searchQuery={searchQuery}…`), failed the audit.
        inspect = {"tool": "mcp__unbrowse__unbrowse_inspect", "input": {"route_id": "r1"}, "is_error": False,
                   "result": json.dumps({"route": {"path": "/search-api/omni-search?searchQuery={searchQuery}"},
                                         "steps": [{"url": "https://apis.a.example/search-api/omni-search?searchQuery={searchQuery}"}]})}
        self.assertTrue(bench_contracts._evaluate_result(task, dict(clean, trace=[walk, inspect]))[0],
                        "a route's own steps, as unbrowse_inspect describes them, carry their holes")

    def test_a_floor_site_is_rechecked_later_through_the_ratchet(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bench_dir = root / "bench"
            runner = self._runner(root)
            self.assertEqual(bench_contracts.main(["init", "--bench-dir", str(bench_dir), "--bank", str(self._bank(root, ["a.example"]))]), 0)
            self._run(bench_dir, runner)
            self.assertEqual(sorted(json.loads((bench_dir / "pass-floor.json").read_text())["sites"]), ["a.example"])
            saved = os.environ.get("BENCH_FAKE_RUNNER")
            os.environ["BENCH_FAKE_RUNNER"] = str(runner)
            try:
                before = len((bench_dir / "invoked.log").read_text().split())
                self.assertEqual(bench_contracts.main(["recheck", "--bench-dir", str(bench_dir), "--older-than-hours", "24"]), 0)
                self.assertEqual(len((bench_dir / "invoked.log").read_text().split()), before,
                                 "a site that passed under a day ago is not due")
                os.environ["WARM_S"] = "9.0"  # the warm is now slower than its cold: it no longer passes
                rc = bench_contracts.main(["recheck", "--bench-dir", str(bench_dir), "--older-than-hours", "0"])
            finally:
                os.environ.pop("WARM_S", None)
                os.environ.pop("BENCH_FAKE_RUNNER") if saved is None else os.environ.__setitem__("BENCH_FAKE_RUNNER", saved)
            self.assertEqual(rc, 1, "the recheck runs the ratchet, which fails on the changed site")
            floor = json.loads((bench_dir / "pass-floor.json").read_text())
            self.assertIn("rechecked", floor["sites"]["a.example"])
            self.assertEqual(self._results(bench_dir)["top1k-a-example-warm"]["status"], "FAIL")
            invoked = (bench_dir / "invoked.log").read_text().split()
            self.assertEqual(invoked[-2:], ["top1k:a.example#warm", "top1k:a.example#none"], "the recheck asks the kept route again, cold untouched")

    def test_the_routes_a_node_holds_for_a_site_are_read_from_its_own_listing(self) -> None:
        import http.server, threading
        # The node's reply as `api::route_json` writes it: id, site, what, method, path (no page address).
        listing = {"routes": [
            {"id": "4c24c34de437ab27", "site": "cse.google.com", "what": "On wordpress.org, search wordpress.org for \"plugins\" and list the first 5 results it shows", "method": "GET", "path": "/cse/element/v1"},
            {"id": "aaaabbbbccccdddd", "site": "other.example", "what": "On other.example, read the front page", "method": "GET", "path": "/"},
            {"id": "eeeeffff00001111", "site": "wordpress.org", "what": "a route the owner kept", "method": "GET", "path": "/news/"},
        ]}
        seen = []

        class Node(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                seen.append((self.path, self.headers.get("authorization")))
                body = json.dumps(listing).encode()
                self.send_response(200); self.send_header("content-type", "application/json"); self.end_headers(); self.wfile.write(body)

            def log_message(self, *a):
                pass

        srv = http.server.HTTPServer(("127.0.0.1", 0), Node)
        threading.Thread(target=srv.serve_forever, daemon=True).start()
        try:
            with tempfile.TemporaryDirectory() as tmp:
                mcp = Path(tmp) / "mcp.json"
                mcp.write_text(json.dumps({"mcpServers": {"unbrowse": {"env": {"UNBROWSE_NODE": f"http://127.0.0.1:{srv.server_port}", "UNBROWSE_AGENT_TOKEN": "tok"}}}}))
                self.assertEqual(bench_contracts.routes_on_node(str(mcp), "wordpress.org", wait_s=0), ["4c24c34de437ab27", "eeeeffff00001111"],
                                 "the site's route by its goal on the site, whatever host answers it, or by its site")
                self.assertEqual(bench_contracts.routes_on_node(str(mcp), "nothing.example", wait_s=0), [])
        finally:
            srv.shutdown()
        self.assertTrue(seen and seen[0][0].startswith("/v1/routes") and seen[0][1] == "Bearer tok", seen)

    def test_async_cold_route_evidence_is_shared_with_its_warm(self) -> None:
        from test_run_gate import FAKE, judged

        for learned in (False, True):
            with self.subTest(learned=learned), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                bench = root / "bench"
                client = root / "claude"
                client.write_text(FAKE)
                client.chmod(0o755)
                calls = root / "calls.jsonl"
                mcp = root / "mcp.json"
                mcp.write_text("{}")
                self.assertEqual(bench_contracts.main([
                    "init", "--bench-dir", str(bench), "--bank", str(self._bank(root, ["a.example"])),
                    "--mcp-config", str(mcp), "--claude", str(client), "--solver", "none",
                ]), 0)

                def routes(_mcp, _site, wait_s=0, *, exclude=()):
                    held = ["prior-route"]
                    if calls.exists() and learned:
                        held.append("learned-on-close")
                    return [route for route in held if route not in exclude]

                cold = ["exec", "--bench-dir", str(bench), "--task-id", "top1k:a.example"]
                warm = [*cold[:-1], "top1k:a.example#warm"]
                answer = {"status": "answered", "items": ["a record"]}
                with patch.object(bench_contracts, "routes_on_node", side_effect=routes), patch.dict(os.environ, {
                    "FAKE_LOG": str(calls), "FAKE_JUDGE": judged(True),
                    "FAKE_CLIENT": json.dumps({"tool_text": '{"how":"page"}', "answer": answer, "sleep": 0.4}),
                }):
                    self.assertEqual(bench_contracts.main(cold), 0 if learned else 1,
                                     "a route already present does not establish a cold learn")
                    if learned:
                        evidence = json.loads((bench / "evidence" / "top1k-a-example-cold.json").read_text())
                        self.assertEqual(evidence["saved_routes"], ["learned-on-close"])
                        for route, browser, expected in (
                            ("learned-on-close", False, 0), ("prior-route", False, 1), ("learned-on-close", True, 1),
                        ):
                            os.environ["FAKE_CLIENT"] = json.dumps({
                                "tool_text": json.dumps({
                                    "how": "called",
                                    "result": {"ok": True, "route_id": route, "browser": browser},
                                }),
                                "answer": answer,
                            })
                            self.assertEqual(bench_contracts.main(warm), expected)
                        evidence = json.loads((bench / "evidence" / "top1k-a-example-warm.json").read_text())
                        self.assertIn("browser: true", evidence["warm_browser"])
                        self.assertFalse(evidence["key1_ok"], "the node's browser fallback fails the warm")
                        prompts = [json.loads(line)["prompt"] for line in calls.read_text().splitlines()
                                   if "This warm task" in line]
                        self.assertTrue(prompts)
                        for prompt in prompts:
                            self.assertIn("`learned-on-close`", prompt)
                            self.assertNotIn("`prior-route`", prompt)

    def test_a_nonsense_twin_is_held_to_what_the_site_itself_shows_for_the_word(self) -> None:
        twin = {"id": "top1k:shop.example#none", "after": "top1k:shop.example", "kind": "search", "phase": "warm",
                "value": "zzqxvkwj", "url": "https://shop.example/s?q=zzqxvkwj",
                "task": "Search for zzqxvkwj and give the title and link for each result.", "check": "none:zzqxvkwj"}
        served = {"outcome": "confidently_wrong", "needed_hands": False, "phase": "warm",
                  "answer": {"status": "answered", "items": ["Pricing - /plans", "KV - /kv"]}}
        asked, judged = [], []

        def site_says(items, outcome="right", tools=("unbrowse_browse",)):
            def read(task):
                asked.append(task)
                return {
                    "outcome": outcome, "browsed": "unbrowse_browse" in tools,
                    "answer": {"status": "answered" if items else "failed", "items": items},
                    "trace": [{"tool": f"mcp__unbrowse__{tool}"} for tool in tools],
                }
            return read

        def judge(task, res):
            judged.append(task["check"])
            return {"meets_check": True, "finished": True, "accurate": True, "why": "the same records the site shows"}

        out = bench_contracts.held_to_the_site(twin, dict(served), site_read=site_says(["Pricing - /plans", "KV - /kv"]), judge=judge)
        self.assertEqual(out["outcome"], "right", out)
        self.assertEqual(out["site_said"], ["Pricing - /plans", "KV - /kv"])
        self.assertNotIn("after", asked[0], "the site is asked as a cold read, with its browser")
        self.assertIn("List only the titles", asked[0]["task"])
        self.assertIn("zzqxvkwj", asked[0]["task"])
        self.assertIn("Pricing - /plans", judged[0], "judged against the site's own records")

        asked.clear(); judged.clear()
        out = bench_contracts.held_to_the_site(twin, dict(served), site_read=site_says([]), judge=judge)
        self.assertEqual(out["outcome"], "confidently_wrong", "records where the site itself shows none are the route's own")
        self.assertEqual(judged, [], "nothing to judge against: the first verdict stands")

        out = bench_contracts.held_to_the_site(
            twin, dict(served), site_read=site_says(["Pricing - /plans"], "confidently_wrong"), judge=judge,
        )
        self.assertEqual(out["outcome"], "confidently_wrong", "a rejected reference read cannot promote the warm")
        self.assertEqual(judged, [], "the standard for comparison must first pass its own check")
        self.assertNotIn("site_said", out)

        out = bench_contracts.held_to_the_site(
            twin, dict(served),
            site_read=site_says(["Pricing - /plans"], tools=("unbrowse_browse", "unbrowse_call")), judge=judge,
        )
        self.assertEqual(out["outcome"], "confidently_wrong", "a learned route cannot be its own reference")
        self.assertEqual(judged, [])
        argv = bench_contracts.run_gate.client_argv(
            bench_contracts.types.SimpleNamespace(claude="claude", model="sonnet", max_steps=20, max_turns=20),
            asked[-1], "fake-mcp.json",
        )
        prompt = argv[argv.index("-p") + 1]
        self.assertIn("Use only unbrowse_browse for this reference read", prompt)

        asked.clear()
        honest = {"outcome": "right", "answer": {"status": "answered", "items": []}}
        self.assertIs(bench_contracts.held_to_the_site(twin, honest, site_read=site_says(["x"]), judge=judge), honest)
        self.assertEqual(asked, [], "a twin that served nothing asks the site nothing")

    def test_a_bot_wall_the_solver_never_saw_is_the_engines_failure(self) -> None:
        task = {"id": "top1k:w.example"}
        wall = {"outcome": "set_aside", "browsed": True, "judge": {"wall_kind": "bot"}, "trace": [],
                "answer": {"status": "gate", "gate": {"kind": "bot", "evidence": "a reCAPTCHA"}}}
        passed, summary, ev = bench_contracts._evaluate_result(task, wall, solver=True)
        self.assertFalse(passed)
        self.assertEqual(ev["outcome"], "wall_unsolved")
        self.assertIsNone(ev["wall_kind"], "a captcha nobody handed to the solver is not the site's wall")
        self.assertIn("never asked the solver", summary)

        passed, summary, ev = bench_contracts._evaluate_result(task, dict(wall, trace=[_solve_step()]), solver=True)
        self.assertTrue(summary.startswith("QUARANTINED_WALL"), summary)
        self.assertEqual(ev["solver"], "tried")

        slider = dict(_solve_step(), result='{"asks":true,"said":["solved with the captcha solver failed: no check the '
                      'solver answers is on this page: no widget\'s public key beside a response field it fills"]}')
        passed, summary, ev = bench_contracts._evaluate_result(task, dict(wall, trace=[slider]), solver=True)
        self.assertTrue(summary.startswith("QUARANTINED_WALL"), summary)
        self.assertEqual(ev["solver"], "unsupported", "a wall the solver can't answer yet is counted apart")

        passed, summary, ev = bench_contracts._evaluate_result(task, dict(wall, trace=[_solve_step()]), solver=False)
        self.assertEqual(ev["outcome"], "wall_no_solver", "a node with no solver configured can't have met the wall")
        self.assertIn("no captcha solver", summary)

        auth = dict(wall, judge={"wall_kind": "auth"}, answer={"status": "gate", "gate": {"kind": "auth", "evidence": "SMS code"}})
        passed, summary, ev = bench_contracts._evaluate_result(task, auth, solver=False)
        self.assertTrue(summary.startswith("QUARANTINED_WALL"), "a sign-in wall is not a captcha: no solver needed")

    def test_the_solver_comes_from_the_keychain_and_never_lands_in_the_bench(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bin_dir = root / "bin"
            bin_dir.mkdir()
            security = bin_dir / "security"
            security.write_text("#!/bin/sh\n[ \"$2\" = -s ] && [ \"$3\" = unbrowse-2captcha ] && echo 0123456789abcdef0123456789abcdef\n")
            security.chmod(0o755)
            bench_dir = root / "bench"
            self.assertEqual(bench_contracts.main(["init", "--bench-dir", str(bench_dir), "--bank", str(self._bank(root, ["a.example"])),
                                                   "--solver", "keychain"]), 0)
            cfg = json.loads((bench_dir / "bench-config.json").read_text())
            self.assertEqual(cfg["solver"], "keychain")
            saved = os.environ.get("PATH", "")
            os.environ["PATH"] = f"{bin_dir}:{saved}"
            try:
                env = bench_contracts.solver_env(cfg)
            finally:
                os.environ["PATH"] = saved
            self.assertEqual(env, {"UNBROWSE_CAPTCHA_SOLVER": "https://api.2captcha.com|0123456789abcdef0123456789abcdef"})
            for path in bench_dir.rglob("*"):
                if path.is_file():
                    self.assertNotIn("0123456789abcdef0123456789abcdef", path.read_text(errors="replace"), path)
            self.assertEqual(bench_contracts.solver_env({"solver": "none"}), {})

    def test_scratch_nodes_carry_the_solver_through_their_clean_environment(self) -> None:
        script = (GATE_DIR.parent / "popular-sites" / "scratch-node.sh").read_text()
        start = script.index("in_scratch() {")
        body = script[start:script.index("\n}\n", start) + 3]
        probe = f"dir=/tmp/x home=/tmp/x port=1\n{body}\nin_scratch /usr/bin/env\n"
        for solver, expected in (("https://solver.example|k", True), ("", False)):
            env = {"PATH": "/usr/bin:/bin"}
            if solver:
                env["UNBROWSE_CAPTCHA_SOLVER"] = solver
            out = subprocess.run(["sh", "-c", probe], env=env, capture_output=True, text=True)
            self.assertEqual(out.returncode, 0, out.stderr)
            self.assertEqual(f"UNBROWSE_CAPTCHA_SOLVER={solver}" in out.stdout, expected, out.stdout)


if __name__ == "__main__":
    unittest.main()
