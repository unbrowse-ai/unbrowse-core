"""The task gate is run from two workflows — `gate-bank.yml` and a slice job inside `pr-agent-checks.yml` — and both
exec Claude argv against `CLAUDE_BIN` by hand. `CLAUDE_BIN` must be the wrapper, which decides claude or opencode at
run time, or the bank keeps answering on the Claude credential after the switch was flipped.

24 November 2026: the switch reached `gate-bank.yml` but not the slice job in `pr-agent-checks.yml`. Every task in
that slice answered "Credit balance is too low" while the rest of the run was on opencode, and the slice then read as
six tasks "changed" against the promoted baseline. A model that never ran is not a site that changed.
"""
import pathlib
import unittest

import yaml

ROOT = pathlib.Path(__file__).resolve().parents[3]
WORKFLOWS = ROOT / ".github/workflows"


def jobs(path: pathlib.Path):
    return (yaml.safe_load(path.read_text()) or {}).get("jobs") or {}


def bank_running_jobs():
    """Every job that runs the bank's CLI: it prepares runs, execs CLAUDE_BIN, or starts the judges."""
    for path in sorted(WORKFLOWS.glob("*.yml")):
        for name, job in jobs(path).items():
            if not isinstance(job, dict):
                continue
            runs = [str((s or {}).get("run") or "") for s in job.get("steps") or [] if isinstance(s, dict)]
            if any("run_gate.py" in r or "$CLAUDE_BIN" in r for r in runs):
                yield path, name, job


class TheBankRunsThroughTheSwitch(unittest.TestCase):
    def test_every_job_that_runs_the_bank_points_it_at_the_wrapper(self):
        seen = 0
        for path, name, job in bank_running_jobs():
            seen += 1
            claude_bin = str((job.get("env") or {}).get("CLAUDE_BIN") or "")
            where = f"{path.name}: job {name}"
            self.assertIn("agent_cli.py", claude_bin, f"{where} runs the bank on the pinned Claude CLI, not the switch")
        self.assertGreater(seen, 1, "the bank is run from one workflow only: if that changed, say why")

    def test_the_steps_that_run_the_bank_hold_the_key_opencode_needs(self):
        """The clients and the judges are where the credential is; opencode authenticates with OPENCODE_API_KEY, so
        the slice needs it in the same two steps `gate-bank.yml` gives it to."""
        for path, name, job in bank_running_jobs():
            for step in job.get("steps") or []:
                step = step or {}
                run = str(step.get("run") or "")
                if "$CLAUDE_BIN" not in run and "run_gate.py" not in run:
                    continue
                env = step.get("env") or {}
                if not env:
                    continue
                self.assertIn("OPENCODE_API_KEY", env,
                              f"{path.name}: job {name}, step {step.get('name')!r} runs the bank's CLI without the key")

    def test_a_model_session_keeps_the_words_of_one_that_dies(self):
        """A session's stderr is where a CLI that refused says why. Sent to /dev/null, a dead run reads as "opened no
        skill": the model's choice, not its death."""
        for path in sorted(WORKFLOWS.glob("*.yml")):
            for name, job in jobs(path).items():
                if not isinstance(job, dict):
                    continue
                for step in job.get("steps") or []:
                    step = step or {}
                    run = str(step.get("run") or "")
                    if "agent_cli.py" not in run and '"$cli"' not in run:
                        continue
                    self.assertNotIn("2>/dev/null", run,
                                     f"{path.name}: job {name}, step {step.get('name')!r} discards the model CLI's words")

    def test_the_caller_passes_the_switch_s_key_and_the_bank_declares_it(self):
        """A reusable workflow sees only the secrets it declares and is handed: with opencode on, the bank's clients
        and judges authenticate with OPENCODE_API_KEY alone. Undeclared and unpassed, opencode answers "Model
        unavailable" in one second for every task (staging QA 45316072080: nine tasks, all nine)."""
        bank = yaml.safe_load((WORKFLOWS / "gate-bank.yml").read_text())
        # PyYAML reads a bare `on:` as the boolean True (YAML 1.1), the runner as the string "on": take either.
        triggers = bank.get("on") if isinstance(bank.get("on"), dict) else (bank.get(True) or {})
        declared = (triggers.get("workflow_call") or {}).get("secrets") or {}
        self.assertIn("OPENCODE_API_KEY", declared, "gate-bank.yml cannot be handed the switch's key")
        callers = 0
        for path in sorted(WORKFLOWS.glob("*.yml")):
            for name, job in jobs(path).items():
                if not isinstance(job, dict) or "gate-bank.yml" not in str(job.get("uses") or ""):
                    continue
                callers += 1
                self.assertIn("OPENCODE_API_KEY", (job.get("secrets") or {}),
                              f"{path.name}: job {name} calls the bank without the switch's key")
        self.assertGreater(callers, 0, "nothing calls the bank any more; if that changed, say why")


if __name__ == "__main__":
    unittest.main()
