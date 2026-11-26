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


AUTH_MODE = "${{ vars.AGENT_AUTH == 'chatgpt' && 'chatgpt' || vars.AGENT_AUTH }}"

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
    def test_no_step_asks_a_model_around_the_wrapper(self):
        """A step that runs Claude's own action asks Claude whatever the switch says: the Bank's Writes did, and died on
        a Claude credential with no use left (45325366642: is_error after 427 ms, one turn) while every wrapped step ran
        on opencode. Every model step goes through agent_cli.py."""
        around = [f"{path.name}: job {job}, step {step.get('name') or step.get('id')!r}"
                  for path in sorted(WORKFLOWS.glob("*.yml"))
                  for job, step, _ in steps_of(yaml.safe_load(path.read_text()) or {})
                  if str(step.get("uses", "")).startswith("anthropics/claude-code-action@")]
        self.assertEqual(around, [], "every model job must run through .github/scripts/agent_cli.py")

    def test_every_step_that_asks_through_the_wrapper_carries_the_switch(self):
        asking = 0
        for path in sorted(WORKFLOWS.glob("*.yml")):
            for job, step, env in steps_of(yaml.safe_load(path.read_text()) or {}):
                run = str(step.get("run") or "")
                # `--which-model` only checks a model name for a step that runs opencode itself (UNB-248); it asks nothing.
                if "agent_cli.py" not in run.replace("agent_cli.py --which-model", ""):
                    continue
                asking += 1
                where = f"{path.name}: job {job}, step {step.get('name')!r}"
                self.assertIn("AGENT_CLI", env, f"{where} asks the model without AGENT_CLI: the wrapper would run claude")
                native_qa = path.name == "pr-agent-checks.yml" and (job, step.get("name")) in {
                    ("qa", "QA"), ("qa", "Run tool choice sessions"), ("skills", "Run skill trigger sessions")}
                self.assertEqual(env["AGENT_CLI"], "codex" if native_qa else "${{ vars.AGENT_CLI }}", where)
                self.assertIn("AGENT_MODEL", env, where)
                self.assertEqual(env.get("AGENT_AUTH"), AUTH_MODE, where)
        self.assertGreater(asking, 0, "no workflow asks through the wrapper any more; say why, not silence")

    def test_pr_qa_skills_and_gate_use_native_codex_with_scoped_fallback(self):
        workflow = yaml.safe_load((WORKFLOWS / "pr-agent-checks.yml").read_text())
        names = {("qa", "QA"), ("qa", "Run tool choice sessions"), ("skills", "Run skill trigger sessions"),
                 ("slice", "The clients"), ("slice", "The judges")}
        for job, step, env in steps_of(workflow):
            entry = (job, step.get("name"))
            if entry not in names:
                continue
            names.remove(entry)
            self.assertEqual(env["AGENT_CLI"], "codex", entry)
            self.assertEqual(step["env"]["OPENCODE_CHATGPT_CREDENTIAL_KEY"],
                             "${{ secrets.OPENCODE_CHATGPT_CREDENTIAL_KEY }}", entry)
            self.assertEqual(step["env"]["OPENCODE_API_KEY"], "${{ secrets.OPENCODE_API_KEY }}", entry)
        self.assertFalse(names)
        for job in ("qa", "skills", "slice"):
            self.assertTrue(any("@openai/codex@0.172.0" in step.get("run", "")
                                for step in workflow["jobs"][job]["steps"]), job)

    def test_a_job_that_asks_installs_opencode_whatever_the_switch_says(self):
        """Claude is tried first and a refusal runs the same job through opencode, so the fallback CLI is installed
        on that job whether or not AGENT_CLI is opencode. An install gated on the variable is absent when the switch
        says claude, and the refusal then stands."""
        gated, missing = [], []
        asking = 0
        for path in sorted(WORKFLOWS.glob("*.yml")):
            for job, body in ((yaml.safe_load(path.read_text()) or {}).get("jobs") or {}).items():
                if not isinstance(body, dict):
                    continue
                steps = [s for s in (body.get("steps") or []) if isinstance(s, dict)]
                asks = any(
                    "agent_cli.py" in str(s.get("run") or "").replace("agent_cli.py --which-model", "") for s in steps
                ) or "agent_cli.py" in str((body.get("env") or {}).get("CLAUDE_BIN") or "")
                if not asks:
                    continue
                asking += 1
                installs = [s for s in steps if "@opencode/cli@2." in str(s.get("run") or "")
                            or (".github/tools/opencode" in str(s.get("run") or "") and "npm" in str(s.get("run") or ""))]
                claude = [s for s in steps if "claude-cli" in str(s.get("run") or "") and "npm" in str(s.get("run") or "")]
                where = f"{path.name}: job {job}"
                if not installs:
                    missing.append(where)
                    continue
                claude_ifs = {str(s.get("if") or "").replace("vars.AGENT_AUTH != 'chatgpt' && ", "")
                             .removesuffix(" && vars.AGENT_CLI != 'opencode'")
                             for s in claude}
                claude_ifs.difference_update({"vars.AGENT_AUTH != 'chatgpt'", "vars.AGENT_CLI != 'opencode'"})
                if claude and not claude_ifs:
                    claude_ifs.add("")
                for step in installs:
                    cond = str(step.get("if") or "")
                    if "AGENT_CLI == 'opencode'" in cond or 'AGENT_CLI == "opencode"' in cond:
                        gated.append(f"{where} step {step.get('name')!r}")
                    elif claude_ifs and cond not in claude_ifs:
                        gated.append(f"{where} step {step.get('name')!r} runs apart from the Claude install ({cond!r})")
        self.assertGreater(asking, 0)
        self.assertEqual(missing, [], "these ask a model and install no opencode for the refusal to fall back to")
        self.assertEqual(gated, [], "these install opencode only when the switch already says opencode, or apart from the Claude install")

    def test_code_review_checks_out_trusted_staging_in_full_before_planning(self):
        steps = load("opencode-review.yml")["jobs"]["review"]["steps"]
        checkouts = [s for s in steps if s.get("uses", "").startswith("actions/checkout@")]
        self.assertEqual(len(checkouts), 2)
        checkout, pull_request = checkouts
        self.assertEqual(checkout["with"]["ref"], "staging")
        self.assertNotIn("sparse-checkout", checkout["with"])
        self.assertFalse(checkout["with"]["persist-credentials"])
        self.assertEqual(pull_request["with"]["path"], "pr")
        plan = next(s for s in steps if s.get("id") == "plan")
        self.assertLess(steps.index(checkout), steps.index(plan))
        self.assertLess(steps.index(plan), steps.index(pull_request))

    def test_code_review_installs_claude_only_when_it_uses_it(self):
        steps = load("opencode-review.yml")["jobs"]["review"]["steps"]
        install = next(s for s in steps if s.get("name") == "Install the pinned Claude CLI")
        picker = next(s for s in steps if s.get("id") == "credential")
        self.assertEqual(install.get("if"), picker.get("if"))
        self.assertIn("vars.AGENT_CLI != 'opencode'", install["if"])

    def test_a_claude_install_failure_allows_the_opencode_step(self):
        installs = 0
        for path in sorted(WORKFLOWS.glob("*.yml")):
            for job, step, _ in steps_of(yaml.safe_load(path.read_text()) or {}):
                if step.get("name") == "Install the pinned Claude CLI":
                    installs += 1
                    self.assertIs(step.get("continue-on-error"), True, (path.name, job))
        self.assertGreater(installs, 0)

    def test_all_model_steps_receive_only_a_step_scoped_oauth_grant(self):
        for path in sorted(WORKFLOWS.glob("*.yml")):
            doc = yaml.safe_load(path.read_text()) or {}
            credentials = ("OPENCODE_CHATGPT_ACCESS_TOKEN", "OPENCODE_CHATGPT_CREDENTIAL_KEY")
            for secret in credentials:
                self.assertNotIn(secret, doc.get("env") or {}, path.name)
            for job in (doc.get("jobs") or {}).values():
                for secret in credentials:
                    self.assertNotIn(secret, job.get("env") or {}, path.name)
            for job, step, env in steps_of(doc):
                run = str(step.get("run") or "")
                if not ("agent_cli.py" in run.replace("agent_cli.py --which-model", "") or
                        '"$CLAUDE_BIN"' in run and "OPENCODE_API_KEY" in (step.get("env") or {})):
                    continue
                self.assertEqual(env.get("AGENT_AUTH"), AUTH_MODE, (path.name, job))
                for secret in credentials:
                    self.assertIn(f"secrets.{secret}", (step.get("env") or {}).get(secret, ""),
                                  (path.name, job, step.get("name")))

    def test_the_console_fallback_key_reaches_each_model_step(self):
        for path in sorted(WORKFLOWS.glob("*.yml")):
            doc = yaml.safe_load(path.read_text()) or {}
            for job, step, _ in steps_of(doc):
                run = str(step.get("run") or "")
                env = step.get("env") or {}
                if "secrets.OPENCODE_CHATGPT_CREDENTIAL_KEY" not in env.get("OPENCODE_CHATGPT_CREDENTIAL_KEY", ""):
                    continue
                if "agent_cli.py" in run.replace("agent_cli.py --check-subscription", "") or '"$CLAUDE_BIN"' in run:
                    self.assertEqual(env.get("OPENCODE_API_KEY"), "${{ secrets.OPENCODE_API_KEY }}",
                                     (path.name, job, step.get("name")))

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

    def test_the_gate_banks_runs_exec_the_wrapper(self):
        """The bank's `.args` files are Claude argv, exec'd against CLAUDE_BIN by hand: that has to be the wrapper,
        which decides claude or opencode at run time and answers in the stream run_gate.py reads either way. The bank
        is run from two places — gate-bank.yml's job and pr-agent-checks.yml's own slice copy — and both exec it."""
        runners = 0
        for path in sorted(WORKFLOWS.glob("*.yml")):
            for job, step, env in steps_of(yaml.safe_load(path.read_text()) or {}):
                claude_bin = (yaml.safe_load(path.read_text()).get("jobs", {}).get(job) or {}).get("env", {}).get("CLAUDE_BIN")
                if not claude_bin:
                    continue
                runners += 1
                self.assertIn("agent_cli.py", str(claude_bin),
                              f"{path.name}: job {job} execs a CLI no switch reaches")
        self.assertGreater(runners, 0, "no job execs a CLAUDE_BIN any more; say why, not silence")

    def test_the_step_that_runs_the_banks_runs_holds_the_key_it_needs(self):
        """The clients and the judges are where the credential is; opencode authenticates with OPENCODE_API_KEY, and
        a run without it dies as 'no-route' before it says anything useful."""
        for path in sorted(WORKFLOWS.glob("*.yml")):
            for job, step, env in steps_of(yaml.safe_load(path.read_text()) or {}):
                run = str(step.get("run") or "")
                if "$CLAUDE_BIN" not in run:
                    continue
                if step.get("env"):
                    self.assertIn("OPENCODE_API_KEY", step["env"],
                                  f"{path.name}: job {job}, step {step.get('name')!r} runs the bank's CLI without the key")

    def test_a_model_session_keeps_the_words_of_one_that_dies(self):
        """A session's stderr is the only place a CLI that died says why: 'Credit balance is too low' lived in the
        QA artifacts, and the parallel session steps threw their stderr away, so a dead session left no words."""
        for path in sorted(WORKFLOWS.glob("*.yml")):
            for job, step, env in steps_of(yaml.safe_load(path.read_text()) or {}):
                run = str(step.get("run") or "")
                if "agent_cli.py" not in run and '"$cli" -p' not in run:
                    continue
                self.assertNotIn("2>/dev/null", run,
                                 f"{path.name}: job {job}, step {step.get('name')!r} throws away the model CLI's words")
    def test_a_caller_hands_the_bank_the_switch_s_key_and_the_bank_declares_it(self):
        """A reusable workflow sees only the secrets it declares and is handed. With opencode on, the bank's clients
        and judges authenticate with OPENCODE_API_KEY alone: undeclared or unpassed, every task failed in about a
        second with "Model unavailable" and read as nine broken sites (staging QA 45316072080)."""
        doc = load("gate-bank.yml")
        triggers = doc.get("on") if isinstance(doc.get("on"), dict) else (doc.get(True) or {})
        declared = ((triggers.get("workflow_call") or {}).get("secrets") or {})
        self.assertIn("OPENCODE_API_KEY", declared, "gate-bank.yml cannot be handed the switch's key")
        callers = 0
        for path in sorted(WORKFLOWS.glob("*.yml")):
            for job_name, job in (yaml.safe_load(path.read_text()) or {}).get("jobs", {}).items():
                if not isinstance(job, dict) or "gate-bank.yml" not in str(job.get("uses") or ""):
                    continue
                callers += 1
                self.assertIn("OPENCODE_API_KEY", (job.get("secrets") or {}),
                              f"{path.name}: job {job_name} calls the bank without the switch's key")
        self.assertGreater(callers, 0, "nothing calls the bank any more; if that changed, say why")


if __name__ == "__main__":
    unittest.main()
