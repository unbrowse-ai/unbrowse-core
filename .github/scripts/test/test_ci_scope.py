"""ci-scope.py: which of CI's long jobs a pull request's changed files reach. A job is left out only where the table
says it can't read the change; everything else runs."""
import importlib.util
import io
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

import yaml

SCRIPT = Path(__file__).parents[1] / "ci-scope.py"
spec = importlib.util.spec_from_file_location("ci_scope", SCRIPT)
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
CI = Path(__file__).parents[2] / "workflows/ci.yml"


def runs(*paths, event="pull_request"):
    return {job for job, (run, _) in module.scope(list(paths), event).items() if run}


class ScopeTest(unittest.TestCase):
    def test_anything_but_a_pull_request_runs_every_job(self):
        for event in ("push", "workflow_dispatch", "schedule"):
            self.assertEqual(runs("papers/README.md", event=event), module.ALL, event)

    def test_no_list_of_changed_files_runs_every_job(self):
        self.assertEqual(runs(), module.ALL)

    def test_a_list_cut_short_runs_every_job(self):
        out = io.StringIO()
        with patch.object(sys, "stdin", io.StringIO("papers/README.md\n")), redirect_stdout(out), redirect_stderr(io.StringIO()):
            module.main(["--event", "pull_request", "--complete", "false"])
        self.assertEqual(set(out.getvalue().split()), {f"{job}=true" for job in module.JOBS})

    def test_a_change_to_the_workflows_runs_every_job(self):
        self.assertEqual(runs(".github/workflows/ci.yml"), module.ALL)
        self.assertEqual(runs(".github/scripts/ci-scope.py"), module.ALL)

    def test_a_path_the_table_does_not_name_runs_every_rust_job(self):
        # The node's tests read docs/ (engine_is_general.rs), test-banks/ (primitives.rs), the telemetry schema
        # (report.rs), and scan the SDKs and plugins (migrate.rs).
        for path in ("docs/GENERALITY.md", "test-banks/popular-sites/run_bank.py", "unbrowse-telemetry/schema.json",
                     "unbrowse-sdk/python/unbrowse/client.py", "integrations/openclaw/index.ts", "skills/unbrowse/SKILL.md",
                     "TERMS.md", "a-folder-made-tomorrow/x.rs"):
            self.assertEqual(runs(path), module.RUST, path)

    def test_the_node_alone_leaves_out_the_contracts_the_window_and_the_engine(self):
        self.assertEqual(runs("unbrowse-node/app/src/main.rs"), {"node", "elsewhere"})

    def test_the_contracts_alone_leave_out_the_rust_jobs(self):
        self.assertEqual(runs("unbrowse-settlement/src/LeanSettlement.sol"), {"settlement"})
        self.assertEqual(runs("unbrowse-settlement/spec/coins/coins.qnt"), {"settlement"})

    def test_what_the_node_embeds_from_the_contracts_runs_both(self):
        self.assertEqual(runs("unbrowse-node/app/contracts/runtime.json"), {"settlement", "node", "elsewhere"})
        self.assertIn("settlement", runs("antithesis/test/check_contract_reads.py"))
        self.assertTrue(module.RUST <= runs("antithesis/Dockerfile"))

    def test_the_window_and_its_icons(self):
        self.assertEqual(runs("unbrowse-node/window/src/main.zig"), {"window", "elsewhere"})
        self.assertEqual(runs("unbrowse-node/app/icons/icon.png"), {"window", "node", "elsewhere"})

    def test_the_browser_reaches_the_node(self):
        self.assertEqual(runs("unbrowse-node/crates/browser/src/lib.rs"), module.RUST)
        self.assertEqual(runs("unbrowse-browser/packages/dashboard/src/app.ts"), module.RUST)

    def test_the_papers_reach_no_long_job(self):
        self.assertEqual(runs("papers/params.toml"), set())

    def test_one_path_that_reaches_a_job_is_enough(self):
        self.assertEqual(runs("papers/params.toml", "unbrowse-settlement/src/Pool.sol", "unbrowse-node/app/src/a.rs"),
                         {"settlement", "node", "elsewhere"})

    def test_every_long_job_in_ci_yml_is_gated_with_a_fallback(self):
        jobs = yaml.safe_load(CI.read_text())["jobs"]
        outputs = jobs["scope"]["outputs"]
        self.assertEqual(set(outputs), set(module.JOBS))
        gated = {name: job for name, job in jobs.items() if "needs.scope" in str(job.get("if", ""))}
        self.assertEqual(set(gated), {"settlement", "coins-spec", "engine", "node", "elsewhere", "window"})
        for name, job in gated.items():
            self.assertEqual(job["needs"], "scope", name)
            # A scope job that failed runs the long job rather than leaving it out.
            self.assertIn("needs.scope.result != 'success'", job["if"], name)
            self.assertIn("!cancelled()", job["if"], name)


if __name__ == "__main__":
    unittest.main()
