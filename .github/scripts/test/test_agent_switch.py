"""The switch reaches the model: every step that asks through `agent_cli.py` carries `AGENT_CLI`/`AGENT_MODEL`, so the
CLI the repository's variables name is the one that runs, and every opencode install is the 2.x CLI the wrapper's
flags and events belong to.

24 November 2026: `AGENT_CLI=opencode` was set as a repository variable and the workflows installed opencode for it,
but no step passed the variable on. The wrapper falls back to claude without it, and staging's model jobs died on
"Credit balance is too low" — a switch flipped in the settings and never reaching a single job. This reads every
workflow the way the runner would: a step's env is its own, its job's, then the workflow's.
"""
import pathlib
import unittest

import yaml

ROOT = pathlib.Path(__file__).resolve().parents[3]
WORKFLOWS = ROOT / ".github/workflows"

OPENCODE_PIN = "@opencode/cli@2."


def load(name: str) -> dict:
    return yaml.safe_load((WORKFLOWS / name).read_text())


def steps_of(doc: dict):
    """Each step with its job and the env the runner would give it, the workflow's first."""
    wf_env = doc.get("env") or {}
    for job_name, job in (doc.get("jobs") or {}).items():
        if not isinstance(job, dict):
            continue
        job_env = job.get("env") or {}
        for step in job.get("steps") or []:
            if not isinstance(step, dict):
                continue
            env = {**wf_env, **job_env, **(step.get("env") or {})}
            yield job_name, step, env


class TheSwitchReachesEveryModelStep(unittest.TestCase):
    def test_every_step_that_asks_through_the_wrapper_carries_the_switch(self):
        asking = 0
        for path in sorted(WORKFLOWS.glob("*.yml")):
            for job, step, env in steps_of(yaml.safe_load(path.read_text()) or {}):
                if "agent_cli.py" not in str(step.get("run") or ""):
                    continue
                asking += 1
                where = f"{path.name}: job {job}, step {step.get('name')!r}"
                self.assertIn("AGENT_CLI", env, f"{where} asks the model without AGENT_CLI: the wrapper would run claude")
                self.assertEqual(env["AGENT_CLI"], "${{ vars.AGENT_CLI }}", where)
                self.assertIn("AGENT_MODEL", env, where)
        self.assertGreater(asking, 0, "no workflow asks through the wrapper any more; say why, not silence")

    def test_every_opencode_install_is_the_cli_the_wrapper_targets(self):
        """The wrapper answers opencode 2.x's events and passes its `--archived`: a 1.x npm package rejects the flag
        (help text, exit 1), so the pin and the wrapper move together."""
        for path in sorted(WORKFLOWS.glob("*.yml")):
            for job, step, env in steps_of(yaml.safe_load(path.read_text()) or {}):
                run = str(step.get("run") or "")
                if "npm i" not in run and "npm ci" not in run:
                    continue
                self.assertNotIn("opencode-ai@", run,
                                 f"{path.name}: job {job} installs an opencode 1.x package; the wrapper passes 2.x's --archived")
                if OPENCODE_PIN in run:
                    self.assertIn("AGENT_CLI", env, f"{path.name}: job {job} installs opencode but never carries the switch")

    def test_the_gate_banks_runs_exec_the_wrapper_when_the_switch_is_on(self):
        """The bank's `.args` files are Claude argv, exec'd against CLAUDE_BIN by hand: with opencode on, that has to
        be the wrapper, which translates the argv and answers in the stream run_gate.py reads."""
        bank = load("gate-bank.yml")["jobs"]["bank"]
        self.assertIn("agent_cli.py", bank["env"]["CLAUDE_BIN"])
        self.assertIn("vars.AGENT_CLI == 'opencode'", bank["env"]["CLAUDE_BIN"])
        self.assertIn("claude", bank["env"]["CLAUDE_BIN"], "the Claude side of the switch is kept")

    def test_the_step_that_runs_the_banks_runs_holds_the_key_it_needs(self):
        """The clients and the judges are where the credential is; opencode authenticates with OPENCODE_API_KEY, and
        a run without it dies as 'no-route' before it says anything useful."""
        for job, step, env in steps_of(load("gate-bank.yml")):
            run = str(step.get("run") or "")
            if "$CLAUDE_BIN" not in run and "run_gate.py" not in run:
                continue
            if step.get("env"):
                self.assertIn("OPENCODE_API_KEY", step["env"],
                              f"gate-bank.yml: job {job}, step {step.get('name')!r} runs the bank's CLI without the key")


if __name__ == "__main__":
    unittest.main()
