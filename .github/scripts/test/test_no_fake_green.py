"""A green that lies is structurally impossible (UNB-300). Each class holds one way staging was green while the answers
were wrong, read from the workflows as written and from the scripts they run; each was red on the workflows of
staging 9d1d9f033 (25 Nov 2026).

  (a) RequiredChecksRanOnThePush        a check skipped or reused from the pull request is not run, and the push red
  (b) TheVerdictIsTheConclusion         a bank's job ends as its verdict: no exit 0 on a refusal
  (f) TheCanary                         planted fake greens (a wrong answer, a run with no node call, a skipped bank)
                                        go red through the real scripts, on every pull request and push
  (g) ARegressionIsBisected             a task that flips from right to not right on staging starts the QA runner's
                                        bisect, which names the first bad commit on its pull request and on the ticket
(c), (d): promotion gate and gate bank tests (test_promotion_gate.py, test-banks/gate/test_run_gate.py); (e):
test-banks/gate/test_reports.py.
"""
import importlib.util
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import unittest

import yaml

ROOT = pathlib.Path(__file__).resolve().parents[3]
WORKFLOWS = ROOT / ".github" / "workflows"
SCRIPTS = ROOT / ".github" / "scripts"


def load(name):
    spec = importlib.util.spec_from_file_location(name, SCRIPTS / f"{name}.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def workflow(name):
    wf = yaml.safe_load((WORKFLOWS / name).read_text(encoding="utf-8"))
    if True in wf:  # YAML 1.1 reads the key `on` as true
        wf["on"] = wf.pop(True)
    return wf


def every_step():
    for path in sorted(WORKFLOWS.glob("*.yml")):
        wf = yaml.safe_load(path.read_text(encoding="utf-8"))
        for jname, job in (wf.get("jobs") or {}).items():
            for i, step in enumerate(job.get("steps") or []):
                yield path.name, jname, i, step


def needs(job):
    n = job.get("needs") or []
    return [n] if isinstance(n, str) else list(n)


class RequiredChecksRanOnThePush(unittest.TestCase):
    """(a) Staging QA 45378123373 (6443f6129, 24 Nov 2026): the push reused its pull request's run, so the build, the
    MCP check, Claude QA and the slice were skipped, and the run was green."""

    def setUp(self):
        self.qa = workflow("qa.yml")
        self.req = load("required_ran")

    def test_a_push_reuses_no_check_from_its_pull_request(self):
        text = (WORKFLOWS / "qa.yml").read_text(encoding="utf-8")
        self.assertFalse("passed_on_pr" in text, "qa.yml looks up a pull request's run to skip this push's checks")
        for name, job in self.qa["jobs"].items():
            cond = str(job.get("if", ""))
            with self.subTest(job=name):
                self.assertNotIn("needs.passed", cond, f"{name} is skipped when a pull request's run passed")
        build = str(self.qa["jobs"]["build"].get("if", ""))
        self.assertNotIn("needs.", build, "the build a push's checks need is skipped on what another job says")
        self.assertIn("github.event_name == 'push'", build)

    def test_the_skill_triggers_report_that_the_sessions_were_scored(self):
        ran = self.qa["jobs"]["skills"]["outputs"]["ran"]
        self.assertIn("steps.auth.outputs.ok == 'true'", ran)
        self.assertIn("steps.score.outcome == 'success'", ran)

    def test_the_skill_score_requires_the_whole_plan(self):
        steps = self.qa["jobs"]["skills"]["steps"]
        score = next(step["run"] for step in steps if step.get("id") == "score")
        self.assertIn('planned=$(wc -l < "$runs/plan.jsonl")', score)
        self.assertIn('$planned > 0 and (.results | length) == $planned', score)
        self.assertLess(score.index("jq -e"), score.index('echo "pass='))

    def test_a_push_is_red_unless_every_required_check_ran(self):
        job = self.qa["jobs"].get("required")
        self.assertIsNotNone(job, "qa.yml has no job that turns a run red when a required check did not run")
        self.assertEqual(str(job.get("if")), "always()", "the required job must run when a job it needs was skipped")
        want = {j for j, _ in self.req.REQUIRED["push"]}
        self.assertLessEqual(want, set(needs(job)), "the required job does not need every required check")
        self.assertLessEqual(want, set(self.qa["jobs"]), "a required check is not a job of qa.yml")
        run = " ".join(str(s.get("run", "")) for s in job["steps"])
        self.assertIn("required_ran.py", run)
        envs = {k: v for s in job["steps"] for k, v in (s.get("env") or {}).items()}
        self.assertIn("${{ toJSON(needs) }}", envs.values())
        # Every flag the script reads is an output the job really has.
        for name, flag in self.req.REQUIRED["push"]:
            if not flag:
                continue
            outputs = self.qa["jobs"][name].get("outputs") or {}
            if "uses" in self.qa["jobs"][name]:
                called = workflow(self.qa["jobs"][name]["uses"].rsplit("/", 1)[1])
                outputs = called["on"]["workflow_call"].get("outputs") or {}
            self.assertIn(flag, outputs, f"{name} has no output {flag}")

    def run_required(self, **changed):
        ok = {j: {"result": "success", "outputs": {f: "true"} if f else {}} for j, f in self.req.REQUIRED["push"]}
        ok.update(changed)
        return self.req.main(["--event", "push", "--needs", json.dumps(ok)])

    def test_the_required_check_is_red_for_a_skipped_a_reused_or_an_unrun_check(self):
        self.assertEqual(self.run_required(), 0)
        for what, plant in {
            "the slice skipped": {"bank": {"result": "skipped", "outputs": {}}},
            "the build skipped as passed on the pull request": {"build": {"result": "skipped", "outputs": {}}},
            "Claude QA with no credential": {"qa": {"result": "success", "outputs": {"ran": "false"}}},
            "skill triggers remembered": {"skills": {"result": "success", "outputs": {"ran": "false"}}},
            "the slice green with no verdict": {"bank": {"result": "success", "outputs": {}}},
            "a cancelled MCP check": {"check": {"result": "cancelled", "outputs": {}}},
            "no report": {"report": None},
        }.items():
            with self.subTest(plant=what):
                self.assertEqual(self.run_required(**plant), 1, what)

    def test_an_event_with_no_required_list_is_never_green(self):
        self.assertEqual(self.req.main(["--event", "pull_request", "--needs", "{}"]), 1)


class TheVerdictIsTheConclusion(unittest.TestCase):
    """(b) Nightly 45323992199 (24 Nov 2026): 80 of 91 tasks not run, PROMOTION_REFUSED, and the job green."""

    # A gate verdict that is read and not obeyed, by design, with why. Nothing else may swallow one.
    REPORTED = {
        ("coverage.yml", "The promotion gate on these numbers"):
            "the coverage table's promotion bar, a report; the ratchet job is the pull request's gate",
        ("release.yml", "The promotion gate"):
            "a dry run or a channel that is not public reads the gate and publishes nothing public; production stops",
    }

    def test_every_bank_verdict_goes_through_the_one_script_and_is_the_steps_exit(self):
        seen = 0
        for wf, job, i, step in every_step():
            run = str(step.get("run", ""))
            if BY_HAND.search(run):
                self.fail(f"{wf} {job} step {i} reads the bank's verdict by hand, not through bank_verdict.sh")
            if "bank_verdict.sh" not in run:
                continue
            seen += 1
            with self.subTest(workflow=wf, job=job):
                self.assertFalse(step.get("continue-on-error"), "the verdict step may not continue on error")
                line = next(l for l in run.splitlines() if "bank_verdict.sh" in l)
                self.assertNotRegex(line, r"\|\||;|&&|\| *tee", "the verdict's status is swallowed or replaced")
                self.assertEqual(run.strip(), line.strip(), "the verdict step does more after the verdict")
        self.assertGreaterEqual(seen, 2, "gate-bank.yml and pr-agent-checks.yml both reach the verdict")

    def test_no_gate_verdict_is_swallowed_except_the_reported_ones(self):
        for wf, job, i, step in every_step():
            run = str(step.get("run", ""))
            if not re.search(r"promotion_gate\.py check|promotion-gate\.sh|bank_verdict\.sh", run):
                continue
            key = (wf, step.get("name"))
            swallowed = bool(re.search(r"(promotion_gate\.py check|promotion-gate\.sh)[^\n]*\|\| *true", run)) or (
                "status=$?" in run and 'exit "$status"' not in run and "exit 1" not in run)
            with self.subTest(workflow=wf, step=key[1]):
                if key in self.REPORTED:
                    continue
                self.assertFalse(swallowed, f"{wf} {job}: a gate verdict's status is dropped")
                self.assertFalse(step.get("continue-on-error"), f"{wf} {job}: a gate verdict continues on error")

    def run_verdict(self, results):
        with tempfile.TemporaryDirectory() as tmp:
            gate = pathlib.Path(tmp) / "gate"
            (gate / "runs" / "round-0").mkdir(parents=True)
            for i, res in enumerate(results):
                (gate / "runs" / "round-0" / f"{i:03}.res.json").write_text(json.dumps(res))
            out = pathlib.Path(tmp) / "out"
            p = subprocess.run(["bash", str(SCRIPTS / "bank_verdict.sh"), "slice", str(gate)], cwd=ROOT,
                               env={"PATH": os.environ["PATH"], "HOME": tmp, "GITHUB_OUTPUT": str(out)},
                               capture_output=True, text=True, timeout=120)
            return p.returncode, p.stdout + p.stderr, out.read_text() if out.exists() else ""

    def test_a_refused_verdict_is_a_failed_step_and_an_ok_one_says_so(self):
        code, said, out = self.run_verdict([])
        self.assertNotEqual(code, 0, said)
        self.assertIn("PROMOTION_REFUSED", said)
        self.assertNotIn("GATE_OK", said)
        self.assertNotIn("ok=true", out)
        ids = json.loads((ROOT / "test-banks/gate/slice.json").read_text())["ids"]
        right = [{"id": i, "outcome": "right", "answer": {"status": "answered", "answer": i}, "masks": [],
                  "trace": [{"tool": "mcp__unbrowse__unbrowse_do", "result": "{}"}], "tool_calls": 1, "wall_s": 1,
                  "needed_hands": False, "meta": {}} for i in ids]
        code, said, out = self.run_verdict(right)
        self.assertEqual(code, 0, said)
        self.assertIn("GATE_OK scope=slice", said)
        self.assertIn("ok=true", out)

    def run_scope(self, scope, runs=(), again=(), kept=(), **env):
        with tempfile.TemporaryDirectory() as tmp:
            gate = pathlib.Path(tmp) / "gate"
            for folder, rows in (("runs", runs), ("again", again)):
                if folder == "runs" or rows:
                    (gate / folder / "round-0").mkdir(parents=True)
                for i, res in enumerate(rows):
                    (gate / folder / "round-0" / f"{i:03}.res.json").write_text(json.dumps(res))
            if kept:
                (gate / "kept.jsonl").write_text("".join(json.dumps(r) + "\n" for r in kept))
            out = pathlib.Path(tmp) / "out"
            p = subprocess.run(["bash", str(SCRIPTS / "bank_verdict.sh"), scope, str(gate)], cwd=ROOT,
                               env={"PATH": os.environ["PATH"], "HOME": tmp, "GITHUB_OUTPUT": str(out), **env},
                               capture_output=True, text=True, timeout=120)
            lines = (gate / "results.jsonl").read_text().splitlines() if (gate / "results.jsonl").exists() else []
            return p.returncode, p.stdout + p.stderr, [json.loads(l) for l in lines]

    @staticmethod
    def row(i, outcome="right"):
        return {"id": i, "outcome": outcome, "answer": {"status": "answered", "answer": i}, "masks": [],
                "trace": [{"tool": "mcp__unbrowse__unbrowse_do", "result": "{}"}], "tool_calls": 1, "wall_s": 1,
                "needed_hands": False, "meta": {}}

    def test_a_task_run_again_reads_as_its_run_again(self):
        # staging's #943 runs a changed verdict again into again/ before the verdict; the one script reads it after
        # runs/, so a task's last line is its result. Read only runs/, the run again was thrown away.
        ids = json.loads((ROOT / "test-banks/gate/slice.json").read_text())["ids"]
        first = [self.row(i) for i in ids[1:]] + [self.row(ids[0], "error")]
        code, said, _ = self.run_scope("slice", runs=first)
        self.assertNotEqual(code, 0, said)
        code, said, _ = self.run_scope("slice", runs=first, again=[self.row(ids[0])])
        self.assertEqual(code, 0, said)
        self.assertIn("GATE_OK scope=slice", said)

    def test_a_resumed_top1k_shard_keeps_what_it_kept_and_no_other_scope_reads_it(self):
        # A shard started again keeps an earlier run's results of the same tree (gate-bank.yml writes kept.jsonl from
        # that run's artifact); the script, which builds the results file alone, starts from them. A slice or a whole
        # bank has no resume, so a kept.jsonl there is never read: a file left in the folder fakes no green.
        kept = [self.row("top1k:a.example"), self.row("top1k:a.example#warm")]
        code, said, results = self.run_scope("top1k", kept=kept, SHARD="0/2", SITES="4")
        self.assertEqual(code, 0, said)
        self.assertIn("TOP1K_SHARD_OK", said)
        self.assertEqual([r["id"] for r in results], ["top1k:a.example", "top1k:a.example#warm"])
        ids = json.loads((ROOT / "test-banks/gate/slice.json").read_text())["ids"]
        code, said, results = self.run_scope("slice", kept=[self.row(i) for i in ids])
        self.assertNotEqual(code, 0, said)
        self.assertEqual(results, [])

    def test_only_the_one_script_writes_the_verdicts_file(self):
        # The rule the step test below holds: a step that collects into results.jsonl, or checks it, reads the verdict
        # by hand. A collect into a scratch file (the run-again pick's first.jsonl) makes no verdict.
        self.assertTrue(BY_HAND.search('python3 -I test-banks/gate/run_gate.py collect --dir "$GATE/runs" --out "$GATE/results.jsonl"'))
        self.assertTrue(BY_HAND.search('python3 -I .github/scripts/promotion_gate.py check --tasks-only --bank-results x'))
        self.assertFalse(BY_HAND.search('python3 -I test-banks/gate/run_gate.py collect --dir "$GATE/runs" --out "$GATE/first.jsonl"'))

    def test_the_bank_says_whether_its_verdict_was_ok_to_the_run_that_called_it(self):
        bank = workflow("gate-bank.yml")
        self.assertEqual(bank["on"]["workflow_call"]["outputs"]["ok"]["value"], "${{ jobs.bank.outputs.ok }}")
        self.assertEqual(bank["jobs"]["bank"]["outputs"]["ok"], "${{ steps.verdict.outputs.ok }}")



# A step that writes the bank's verdicts file or checks it does by hand what only bank_verdict.sh may do.
BY_HAND = re.compile(r"run_gate\.py collect[^\n]*results\.jsonl|promotion_gate\.py check --tasks-only")
GATE_SCRIPT = re.compile(r"bank_verdict\.sh|required_ran\.py|promotion_gate\.py check|promotion-gate\.sh|"
                         r"checks_green\.py|gate_ratchet\.py|trusted_artifact\.py")
# Every step that reaches a gate's verdict, with the `if` of the step and of its job, as written. A verdict step that
# is skipped, or whose job is, passes as green: the red team made pr-agent-checks' verdict step skip on a ready pull
# request (`if: !cancelled() && github.event.pull_request.draft`) and every test passed (25 Nov 2026). A change to
# any of these is a change to this table, in the same diff.
PINNED = {
    ("coverage.yml", "report", "The promotion gate on these numbers"):
        (None, "${{ (github.event_name != 'pull_request' || github.event.pull_request.head.repo.full_name == "
               "github.repository) && (!cancelled()) }}"),
    ("fake-green-canary.yml", "planted", "The gate bank's verdict, as gate-bank.yml reaches it"):
        ("matrix.verdict == 'bank'", "startsWith(github.ref, 'refs/heads/canary/')"),
    ("fake-green-canary.yml", "planted", "The push's required checks, as qa.yml reads them"):
        ("matrix.verdict == 'required'", "startsWith(github.ref, 'refs/heads/canary/')"),
    ("gate-bank.yml", "bank", "The gate's verdict"):
        ("${{ !cancelled() }}", "github.event_name != 'schedule' || github.ref == 'refs/heads/staging'"),
    # The release gate on the top 1,000 sites, every shard together (staging #943, UNB-307).
    ("gate-bank.yml", "top1k", "The gate's verdict on every shard"):
        (None, "${{ !cancelled() && needs.place.outputs.scope == 'top1k' }}"),
    ("pr-agent-checks.yml", "slice", "The gate's verdict"):
        ("${{ !cancelled() }}", "github.event.pull_request.draft == false && "
                                "github.event.pull_request.head.repo.full_name == github.repository"),
    ("pr-check.yml", "gate-data", "Nothing in test-banks/gate loosens the gate"): (None, None),
    ("pr-closed.yml", "red-merge", "Were the checks green at the merge"):
        (None, "github.event.pull_request.merged == true && github.event.pull_request.base.ref == 'staging' && "
               "github.event.pull_request.head.repo.full_name == github.repository"),
    ("promotion-gate.yml", "harness", "The gate refuses staging as measured on 17 November 2026"):
        (None, "(github.event_name != 'pull_request' || github.event.pull_request.head.repo.full_name == "
               "github.repository)"),
    ("promotion-gate.yml", "release", "Every check on the release branch's head is green"):
        (None, "${{ (github.event_name != 'pull_request' || github.event.pull_request.head.repo.full_name == "
               "github.repository) && (github.event_name == 'pull_request' && github.base_ref == 'main') }}"),
    ("promotion-gate.yml", "release", "The promotion gate on the release branch's tree"):
        (None, "${{ (github.event_name != 'pull_request' || github.event.pull_request.head.repo.full_name == "
               "github.repository) && (github.event_name == 'pull_request' && github.base_ref == 'main') }}"),
    ("qa.yml", "required", "Every required check ran and passed"): (None, "always()"),
    ("release.yml", "version", "Every check on this commit is green"):
        ("steps.next.outputs.version != ''",
         "github.event_name == 'workflow_dispatch' && inputs.next_to == '' || github.event_name == 'push' || "
         "github.event.workflow_run.conclusion == 'success' && github.event.workflow_run.event == 'push' && "
         "github.event.workflow_run.head_repository.full_name == github.repository"),
    ("release.yml", "version", "The promotion gate"):
        ("steps.next.outputs.version != '' && (steps.next.outputs.channel == 'production' || inputs.dry_run == true)",
         "github.event_name == 'workflow_dispatch' && inputs.next_to == '' || github.event_name == 'push' || "
         "github.event.workflow_run.conclusion == 'success' && github.event.workflow_run.event == 'push' && "
         "github.event.workflow_run.head_repository.full_name == github.repository"),
}
# A command after which a failed gate still lets the step pass.
SWALLOW = re.compile(r"\|\|\s*(true|:|exit\s+0|echo)(?=[\s;)]|$)|\bset\s+\+e\b|;\s*(true|:|exit\s+0)\s*$")


def all_workflows():
    return {p.name: yaml.safe_load(p.read_text(encoding="utf-8")) for p in sorted(WORKFLOWS.glob("*.yml"))}


def gate_step_problems(workflows):
    """Each way a gate's verdict could be skipped, swallowed or reached by a name the checks cannot see."""
    problems, seen = [], set()
    for wf, doc in workflows.items():
        envs = [("workflow", doc.get("env") or {})]
        for jname, job in (doc.get("jobs") or {}).items():
            envs.append((f"job {jname}", job.get("env") or {}))
            for i, step in enumerate(job.get("steps") or []):
                envs.append((f"job {jname} step {i}", step.get("env") or {}))
                run = str(step.get("run", ""))
                if not GATE_SCRIPT.search(run):
                    continue
                key = (wf, jname, step.get("name"))
                seen.add(key)
                if key not in PINNED:
                    problems.append(f"{wf} {jname} step {step.get('name')!r} reaches a gate and is not pinned")
                    continue
                step_if, job_if = PINNED[key]
                if step.get("if") != step_if:
                    problems.append(f"{wf} {jname} {key[2]!r}: its if is {step.get('if')!r}, not {step_if!r}")
                if job.get("if") != job_if:
                    problems.append(f"{wf} {jname}: the job's if is {job.get('if')!r}, not {job_if!r}")
                if "continue-on-error" in step or "continue-on-error" in job:
                    problems.append(f"{wf} {jname} {key[2]!r}: continue-on-error on the step or its job")
                if "shell" in step:
                    problems.append(f"{wf} {jname} {key[2]!r}: a shell of its own")
                if (wf, key[2]) in TheVerdictIsTheConclusion.REPORTED:
                    continue
                for line in run.replace("\\\n", " ").splitlines():
                    if SWALLOW.search(line) and not line.lstrip().startswith("#"):
                        if GATE_SCRIPT.search(line) or "set +e" in line:
                            problems.append(f"{wf} {jname} {key[2]!r}: a failed gate passes: {line.strip()}")
        for where, env in envs:
            for k, v in env.items():
                if GATE_SCRIPT.search(str(v)):
                    problems.append(f"{wf} {where}: env {k} names a gate script, so a step can run it unseen")
    for key in sorted(set(PINNED) - seen):
        problems.append(f"{key[0]} {key[1]} {key[2]!r}: a pinned gate step is gone or no longer runs its gate")
    return problems


class TheGateStepsArePinned(unittest.TestCase):
    """UNB-300 red team, 25 Nov 2026: four workflow edits made a gate's verdict pass while it refused, and every test in
    .github/scripts/test and .github/qa passed on each (the same mechanism, a swallowed status, turned all seven of the
    canary's plants green in real CI: run 45481523936)."""

    def test_every_gate_step_is_as_pinned(self):
        self.assertEqual(gate_step_problems(all_workflows()), [])

    def mutated(self, wf, job, fn):
        w = all_workflows()
        fn(w[wf]["jobs"][job])
        return gate_step_problems(w)

    def verdict_step(self, job):
        return next(s for s in job["steps"] if "bank_verdict.sh" in str(s.get("run")))

    def test_a_verdict_step_made_to_skip_on_a_ready_pull_request(self):
        got = self.mutated("pr-agent-checks.yml", "slice", lambda j: self.verdict_step(j).update(
            {"if": "${{ !cancelled() && github.event.pull_request.draft }}"}))
        self.assertTrue(any("its if is" in p for p in got), got)

    def test_a_verdict_reached_through_an_env_name_and_swallowed(self):
        def edit(j):
            j.setdefault("env", {})["VERDICT"] = ".github/scripts/bank_verdict.sh"
            step = self.verdict_step(j)
            step["run"] = 'bash "$VERDICT" slice "$GATE" || true'
        got = self.mutated("pr-agent-checks.yml", "slice", edit)
        self.assertTrue(any("names a gate script" in p for p in got), got)
        self.assertTrue(any("gone or no longer runs" in p for p in got), got)

    def test_a_verdict_job_that_continues_on_error(self):
        got = self.mutated("pr-agent-checks.yml", "slice", lambda j: j.update({"continue-on-error": True}))
        self.assertTrue(any("continue-on-error" in p for p in got), got)

    def test_the_required_check_continuing_on_error(self):
        got = self.mutated("qa.yml", "required", lambda j: j["steps"][-1].update({"continue-on-error": True}))
        self.assertTrue(any("continue-on-error" in p for p in got), got)

    def test_a_status_swallowed_after_the_gate(self):
        for tail in (" || true", " || :", " || exit 0", "; true"):
            with self.subTest(tail=tail):
                got = self.mutated("gate-bank.yml", "bank", lambda j: self.verdict_step(j).update(
                    {"run": self.verdict_step(j)["run"].rstrip() + tail}))
                self.assertTrue(any("a failed gate passes" in p for p in got), got)

    def test_the_pull_request_s_verdict_reads_the_slice_s_ok_not_only_its_result(self):
        steps = workflow("pr-agent-checks.yml")["jobs"]["verdict"]["steps"]
        run = next(s["run"] for s in steps if s.get("name") == "Every agent check ran and passed")
        self.assertIn(".slice.outputs.ok == \"true\"", run)
        self.assertEqual(workflow("pr-agent-checks.yml")["jobs"]["slice"]["outputs"]["ok"],
                         "${{ steps.verdict.outputs.ok }}")


class TheCanary(unittest.TestCase):
    """(f) Planted fake greens go red through the pipeline's own scripts, and a pipeline that would let one through is
    caught: the canary runs on every pull request and push (fake-green-canary.yml)."""

    def canary(self, *args):
        p = subprocess.run([sys.executable, "-I", str(SCRIPTS / "fake_green_canary.py"), "check", *args], cwd=ROOT,
                           capture_output=True, text=True, timeout=600)
        return p.returncode, p.stdout + p.stderr

    def test_every_plant_goes_red_and_the_control_stays_green(self):
        code, said = self.canary()
        self.assertEqual(code, 0, said)
        self.assertIn("FAKE_GREEN_CANARY_OK plants=7", said)
        for kind in ("wrong", "masked", "zero_tool", "off_node", "forged_right", "unrun", "skipped_bank"):
            self.assertRegex(said, rf"(?m)^  {kind} +red ")

    def test_the_slice_verdict_requires_the_warm_browser_launch_count(self):
        with tempfile.TemporaryDirectory() as tmp:
            planted = subprocess.run([sys.executable, "-I", str(SCRIPTS / "fake_green_canary.py"),
                                      "plant", "control", tmp], cwd=ROOT, capture_output=True, text=True, check=True)
            self.assertIn("bank_verdict.sh", planted.stdout)
            (pathlib.Path(tmp) / "runs" / "round-0" / "warm" / "chrome-launches.txt").unlink()
            verdict = subprocess.run(["bash", str(SCRIPTS / "bank_verdict.sh"), "slice", tmp], cwd=ROOT,
                                     capture_output=True, text=True, timeout=120)
            self.assertNotEqual(verdict.returncode, 0)
            self.assertNotIn("GATE_OK", verdict.stdout)
            self.assertIn("expected zero warm Chrome launches", (pathlib.Path(tmp) / "verdict.md").read_text())

    def test_a_verdict_that_swallows_its_status_is_caught(self):
        with tempfile.TemporaryDirectory() as tmp:
            # The verdict step as the nightly bank had it before 24 Nov: the full bank exited 0 whatever it found.
            swallow = pathlib.Path(tmp) / "verdict.sh"
            swallow.write_text('bash "$(dirname "$0")/real.sh" "$@"; echo GATE_OK; exit 0\n')
            (pathlib.Path(tmp) / "real.sh").write_text((SCRIPTS / "bank_verdict.sh").read_text())
            code, said = self.canary("--verdict-script", str(swallow))
        self.assertEqual(code, 1, said)
        self.assertIn("FAKE_GREEN_CANARY_MISSED", said)
        self.assertIn("wrong", said.split("FAKE_GREEN_CANARY_MISSED", 1)[1])

    def test_a_required_check_that_takes_skipped_for_passed_is_caught(self):
        with tempfile.TemporaryDirectory() as tmp:
            # The QA report's check before 25 Nov: a skipped job passed it (qa.yml, "QA verdict").
            lax = pathlib.Path(tmp) / "required.py"
            lax.write_text("import json, sys\n"
                           "n = json.loads(sys.argv[sys.argv.index('--needs') + 1])\n"
                           "bad = [k for k, v in n.items() if v['result'] not in ('success', 'skipped')]\n"
                           "print('REQUIRED_RAN' if not bad else 'NOT'); sys.exit(1 if bad else 0)\n")
            code, said = self.canary("--required-script", str(lax))
        self.assertEqual(code, 1, said)
        self.assertIn("skipped_bank", said.split("FAKE_GREEN_CANARY_MISSED", 1)[1])

    def test_the_canary_runs_on_every_pull_request_and_push_and_goes_red_on_purpose_on_its_branch(self):
        wf = workflow("fake-green-canary.yml")
        on = wf["on"]
        self.assertIn("pull_request", on)
        self.assertLessEqual({"staging", "main"}, set(on["push"]["branches"]))
        self.assertIn("canary/**", on["push"]["branches"])
        check = wf["jobs"]["canary"]
        self.assertIn("fake_green_canary.py check", " ".join(str(s.get("run", "")) for s in check["steps"]))
        self.assertNotIn("continue-on-error", json.dumps(check))
        planted = wf["jobs"]["planted"]
        self.assertIn("refs/heads/canary/", str(planted.get("if")))
        kinds = {m["kind"] for m in planted["strategy"]["matrix"]["include"]}
        self.assertEqual(kinds, {"wrong", "masked", "zero_tool", "off_node", "forged_right", "unrun", "skipped_bank"})
        runs = " ".join(str(s.get("run", "")) for s in planted["steps"])
        self.assertIn("bank_verdict.sh", runs)
        self.assertIn("required_ran.py", runs)



class ARegressionIsBisected(unittest.TestCase):
    """(g) A task right on an earlier staging run and not right now is bisected with the QA runner, and the first bad
    commit is said on its pull request and on the ticket. Step 2 of UNB-300 bisected by hand; nothing did it on its own."""

    def setUp(self):
        self.b = load("regression_bisect")

    def test_a_task_that_was_right_on_the_newest_run_that_ran_it_and_is_not_now_is_a_flip(self):
        earlier = [("c3", {"x": "right", "y": "confidently_wrong"}), ("c2", {"x": "right", "y": "right", "z": "right"})]
        now = {"x": "confidently_wrong", "y": "confidently_wrong", "z": "set_aside", "w": "error", "v": "right"}
        self.assertEqual(self.b.find_flips(now, earlier, max_tasks=5),
                         [{"task": "x", "good": "c3"}, {"task": "z", "good": "c2"}])

    def test_the_plan_judges_the_good_end_again_and_keeps_the_bad_end(self):
        commits = [f"c{i}" for i in range(1, 21)]
        picked = self.b.plan(commits, "c0", limit=8)
        self.assertEqual((picked[0], picked[-1], len(picked)), ("c0", "c20", 9))
        self.assertEqual(self.b.plan(["c1", "c2"], "c0"), ["c0", "c1", "c2"])

    def test_the_cli_rejects_a_good_commit_newer_than_bad(self):
        with tempfile.TemporaryDirectory() as tmp:
            subprocess.run(["git", "init", "-q"], cwd=tmp, check=True)
            for title in ("old", "new"):
                subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.com",
                                "-c", "commit.gpgsign=false", "commit", "--allow-empty", "-qm", title], cwd=tmp,
                               check=True)
            current = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=tmp, text=True).strip()
            parent = subprocess.check_output(["git", "rev-parse", "HEAD^"], cwd=tmp, text=True).strip()
            p = subprocess.run([sys.executable, "-I", str(SCRIPTS / "regression_bisect.py"), "plan",
                                "--good", current, "--bad", parent], cwd=tmp, capture_output=True, text=True)
        self.assertNotEqual(p.returncode, 0, p.stdout)
        self.assertIn("first-parent ancestor", p.stderr)

    def test_the_first_bad_commit_is_named_only_when_the_ends_hold_on_this_run(self):
        seq = ["g", "a", "b", "c"]
        v = self.b.verdict("t", seq, {"g": "right", "a": "right", "b": "wrong", "c": "wrong"})
        self.assertEqual((v["first_bad"], v["last_good"]), ("b", "a"))
        for what, got in {
            "the good end not right again": {"g": "wrong", "a": "right", "b": "wrong", "c": "wrong"},
            "the bad end right again (a flake)": {"g": "right", "a": "right", "b": "wrong", "c": "right"},
            "right and wrong alternate": {"g": "right", "a": "wrong", "b": "right", "c": "wrong"},
            "a commit with no verdict": {"g": "right", "a": "infra", "b": "wrong", "c": "wrong"},
            "a commit with no result": {"g": "right", "b": "wrong", "c": "wrong"},
        }.items():
            with self.subTest(what):
                v = self.b.verdict("t", seq, got)
                self.assertIsNone(v["first_bad"], what)
                self.assertTrue(v["why"])

    def test_parallel_bisects_namespace_artifacts_by_task(self):
        workflow_config = workflow("qa-bisect.yml")["jobs"]
        plan = workflow_config["plan"]
        self.assertIn("artifact_prefix", plan["outputs"])
        script = next(s["run"] for s in plan["steps"] if s.get("id") == "plan")
        self.assertIn('printf %s "$TASK" | sha256sum', script)
        self.assertEqual(workflow_config["judge"]["with"]["artifact_prefix"],
                         "${{ needs.plan.outputs.artifact_prefix }}")
        download = next(s for s in workflow_config["verdict"]["steps"]
                        if s.get("uses", "").startswith("actions/download-artifact@"))
        self.assertEqual(download["with"]["pattern"], "${{ needs.plan.outputs.artifact_prefix }}*")

    def test_a_comment_that_could_not_be_left_is_red(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = pathlib.Path(tmp) / "v.json"
            path.write_text(json.dumps({"first_bad": None, "markdown": "no first bad commit"}))
            env = dict(os.environ)
            env.pop("LINEAR_API_KEY", None)
            p = subprocess.run([sys.executable, "-I", str(SCRIPTS / "regression_bisect.py"), "comment", "--verdict",
                                str(path), "--repo", "o/r", "--ticket", "UNB-300"], env=env, capture_output=True, text=True)
        self.assertEqual(p.returncode, 1, p.stdout + p.stderr)
        self.assertIn("no LINEAR_API_KEY", p.stdout)

    def test_credentialed_runner_checks_the_subject_before_building_it(self):
        runner = workflow("qa-runner.yml")
        self.assertNotIn("push", runner["on"])
        steps = runner["jobs"]["judge"]["steps"]
        require_staging = next(s for s in steps if s.get("name") == "Require the staging runner")
        require_subject = next(s for s in steps if s.get("name") == "Require a trusted subject")
        build = next(s for s in steps if s.get("name") == "Build the node and its browser at the commit under test")
        self.assertLess(steps.index(require_staging), steps.index(require_subject))
        self.assertLess(steps.index(require_subject), steps.index(build))
        self.assertEqual(steps[0]["with"]["fetch-depth"], 0)
        for step in (require_staging, require_subject):
            self.assertNotIn("if", step)
        for ref, expected in (("refs/heads/staging", 0), ("refs/heads/qa-runner/test", 1)):
            p = subprocess.run(["bash", "-e", "-c", require_staging["run"]],
                               env=dict(os.environ, GITHUB_REF=ref), capture_output=True)
            self.assertEqual(p.returncode, expected, p.stdout)
        with tempfile.TemporaryDirectory() as tmp:
            commit = ["git", "-c", "user.name=Test", "-c", "user.email=test@example.com",
                      "-c", "commit.gpgsign=false", "commit", "--allow-empty", "-qm"]
            subprocess.run(["git", "init", "-q"], cwd=tmp, check=True)
            subprocess.run([*commit, "approved"], cwd=tmp, check=True)
            subprocess.run(["git", "clone", "-q", ".", "sut"], cwd=tmp, check=True)
            run = ["bash", "-e", "-c", require_subject["run"]]
            self.assertEqual(subprocess.run(run, cwd=tmp, capture_output=True).returncode, 0)
            subprocess.run([*commit, "unapproved"], cwd=pathlib.Path(tmp) / "sut", check=True)
            denied = subprocess.run(run, cwd=tmp, capture_output=True)
            self.assertEqual(denied.returncode, 1)
            self.assertIn(b"only run commits already in staging", denied.stdout)

    def test_the_runner_accepts_the_slices_phase_suffixes(self):
        steps = workflow("qa-runner.yml")["jobs"]["judge"]["steps"]
        target = next(s for s in steps if s.get("id") == "target")
        with tempfile.TemporaryDirectory() as tmp:
            env = dict(os.environ, ASKED="staging", IDS="phases:booking.com#warm,phases:parabank#authed",
                       TASKS="bank", GITHUB_OUTPUT=str(pathlib.Path(tmp) / "out"), GITHUB_ENV=str(pathlib.Path(tmp) / "env"),
                       RUNNER_TEMP=tmp)
            accepted = subprocess.run(["bash", "-e", "-c", target["run"]], env=env, capture_output=True, text=True)
            self.assertEqual(accepted.returncode, 0, accepted.stdout + accepted.stderr)
            self.assertIn(env["IDS"], pathlib.Path(env["GITHUB_ENV"]).read_text())

    def test_a_red_bank_on_staging_starts_the_bisect_and_the_bisect_runs_the_qa_runner(self):
        watch = workflow("regression-watch.yml")
        names = {workflow(n)["name"] for n in ("qa.yml", "gate-bank.yml")}
        run = watch["on"]["workflow_run"]
        self.assertEqual(set(run["workflows"]), names)
        self.assertEqual((run["types"], run["branches"]), (["completed"], ["staging"]))
        self.assertIn("conclusion == 'failure'", watch["jobs"]["flips"]["if"])
        self.assertIn("regression_bisect.py flips", " ".join(str(s.get("run", "")) for s in watch["jobs"]["flips"]["steps"]))
        self.assertEqual(watch["jobs"]["bisect"]["uses"], "./.github/workflows/qa-bisect.yml")
        self.assertIn("UNB-300", watch["jobs"]["bisect"]["with"]["ticket"])
        bisect = workflow("qa-bisect.yml")
        self.assertEqual(bisect["jobs"]["judge"]["uses"], "./.github/workflows/qa-runner.yml")
        self.assertEqual(bisect["jobs"]["judge"]["with"]["ref"], "${{ matrix.c.sha }}")
        self.assertEqual(bisect["jobs"]["judge"]["with"]["tasks"], "bank")
        steps = " ".join(str(s.get("run", "")) for s in bisect["jobs"]["verdict"]["steps"])
        self.assertIn("regression_bisect.py verdict", steps)
        self.assertIn("regression_bisect.py comment", steps)
        self.assertNotIn("continue-on-error", json.dumps(bisect["jobs"]["verdict"]["steps"][-1]))
        runner = workflow("qa-runner.yml")["on"]["workflow_call"]
        self.assertLessEqual({"ref", "ids", "tasks"}, set(runner["inputs"]))
        grant = {"OPENCODE_CHATGPT_ACCESS_TOKEN", "OPENCODE_CHATGPT_CREDENTIAL_KEY"}
        self.assertLessEqual(grant, set(watch["jobs"]["bisect"]["secrets"]))
        self.assertLessEqual(grant, set(bisect["on"]["workflow_call"]["secrets"]))
        self.assertLessEqual(grant, set(bisect["jobs"]["judge"]["secrets"]))
        self.assertLessEqual(grant, set(runner["secrets"]))


if __name__ == "__main__":
    unittest.main()
