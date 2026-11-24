"""What a workflow job is handed is what it uses: the scripts it runs and the secrets it reads.

Two ways a job runs with something missing and fails on it, both read from the workflow files themselves:

- a step runs a script from the repository before any checkout put it there: a job starts with an empty work tree
  (Code review 45318046756: "can't open file .github/scripts/review_plan.py");
- a called workflow reads a secret its `workflow_call` never declared, or its caller never passed: it reads as empty,
  with no error (QA 45316072080, the gate bank's slice: OPENCODE_API_KEY empty, nine tasks "error" in 0.7 s each);
- a full checkout lands in a folder a sparse checkout already made: the repository is reused and stays sparse, so the
  tree holds only the sparse paths (Code review 45382763749: `.github/tools/opencode` absent, `npm ci` "can only
  install with an existing package-lock.json");
- a `run:` written as a plain scalar over several lines ending in `\`: YAML folds the lines into one, the shell reads
  `\ ` as an escaped space glued to the next word, and the script never gets that option (Code review 45383859947:
  "code_review.py: error: the following arguments are required: --diff");
- a step that gives a tool a home of its own (`HOME:`) but not its config folder: a runner that sets
  `XDG_CONFIG_HOME` wins, the tool reads the runner's config and not the one placed for it (Code review
  45385630392: opencode watched /home/runner/.config/opencode, `Agent not found: "review"`).
"""
from __future__ import annotations

import pathlib
import re
import unittest

import yaml

ROOT = pathlib.Path(__file__).resolve().parents[3]
WORKFLOWS = ROOT / ".github" / "workflows"

# A script of the repository's that a step runs: `python3 .github/scripts/x.py`, `sh .github/qa/x.sh`,
# `"$GITHUB_WORKSPACE/.github/scripts/x.py"`. A path in a comment, an echo or a heredoc is not a run.
RUNS = re.compile(r"(?:^|[\s\"'/}])(\.github/(?:scripts|qa)/[\w./-]+\.(?:py|sh|mjs|js))")
GIVEN = {"GITHUB_TOKEN"}


def load(path: pathlib.Path) -> dict:
    doc = yaml.safe_load(path.read_text()) or {}
    # YAML reads a bare `on:` as True.
    if True in doc and "on" not in doc:
        doc["on"] = doc.pop(True)
    return doc


def run_lines(text: str) -> list[str]:
    lines = []
    for line in text.splitlines():
        code = line.split(" #", 1)[0].strip()
        if not code or code.startswith("#") or code.startswith("echo ") or code.startswith("printf "):
            continue
        lines.append(code)
    return lines


def scripts_run_before_a_checkout(doc: dict) -> list[str]:
    """Each script a step runs, by the folder it is run from (`plan/.github/scripts/x.py` is the checkout at plan/),
    against what the checkouts before it put there: a whole tree at a folder, or a sparse checkout's own paths."""
    problems = []
    for name, job in (doc.get("jobs") or {}).items():
        if "uses" in job:
            continue
        whole: set[str] = set()
        sparse: set[str] = set()
        for step in job.get("steps") or []:
            if not isinstance(step, dict):
                continue
            uses = str(step.get("uses", ""))
            if uses.startswith("actions/checkout@"):
                w = step.get("with") or {}
                at = str(w.get("path") or "").strip().strip("/")
                at = "" if at in ("", ".") else at + "/"
                paths = w.get("sparse-checkout")
                if paths:
                    sparse |= {at + p.strip() for p in str(paths).split() if p.strip()}
                else:
                    whole.add(at)
                continue
            if "" in whole or "run" not in step or step.get("working-directory"):
                continue
            for line in run_lines(str(step["run"])):
                for m in RUNS.finditer(line):
                    # The folders written before `.github/`, unless they follow a variable (`$GITHUB_WORKSPACE/`).
                    before = re.search(r"(?:^|[^\w.$/{}-])((?:[\w.-]+/)+)$", line[:m.start(1)])
                    script = (before.group(1) if before else "") + m.group(1)
                    if any(script.startswith(w) for w in whole if w):
                        continue
                    if not any(script == p or script.startswith(p.rstrip("/") + "/") for p in sparse):
                        problems.append(f"job {name}: step {step.get('name') or step.get('id') or '?'} runs "
                                        f"{script} before a checkout put it there")
    return problems

def full_checkouts_over_a_sparse_one(doc: dict) -> list[str]:
    """A full checkout into the folder a sparse checkout of the same job already made. actions/checkout reuses that
    repository and keeps `core.sparseCheckout`, so the "full" tree holds only the sparse paths. Each checkout that is
    sparse wants a folder of its own."""
    problems = []
    for name, job in (doc.get("jobs") or {}).items():
        sparse_at: set[str] = set()
        for step in job.get("steps") or []:
            if not isinstance(step, dict) or not str(step.get("uses", "")).startswith("actions/checkout@"):
                continue
            w = step.get("with") or {}
            where = str(w.get("path") or ".").strip().strip("/") or "."
            if w.get("sparse-checkout"):
                sparse_at.add(where)
            elif where in sparse_at:
                problems.append(f"job {name}: a full checkout into {where!r} lands over a sparse one, and stays sparse")
    return problems


def runs_whose_continuations_were_folded(doc: dict) -> list[str]:
    """A `run:` that reaches the shell as one line still holding a `\` before a space: its line breaks were folded
    away, so each continuation became an escaped space inside an argument. A block (`run: |`) keeps the breaks."""
    problems = []
    for name, job in (doc.get("jobs") or {}).items():
        for step in job.get("steps") or []:
            run = step.get("run") if isinstance(step, dict) else None
            if isinstance(run, str) and "\n" not in run.strip() and re.search(r"\\ +\S", run):
                problems.append(f"job {name}: step {step.get('name') or step.get('id') or '?'} folds its `\\` lines into one")
    return problems


def homes_the_runner_overrides(doc: dict) -> list[str]:
    """A step that sets `HOME` for a tool and leaves `XDG_CONFIG_HOME` to the runner: where the runner sets it, the
    tool's config is read from there and the config placed under the new home is never seen."""
    problems = []
    for name, job in (doc.get("jobs") or {}).items():
        for step in job.get("steps") or []:
            env = (step.get("env") or {}) if isinstance(step, dict) else {}
            if "HOME" in env and "XDG_CONFIG_HOME" not in env:
                problems.append(f"job {name}: step {step.get('name') or step.get('id') or '?'} sets HOME, not XDG_CONFIG_HOME")
    return problems


def secrets_read(node) -> set[str]:
    return set(re.findall(r"secrets\.([A-Za-z_][A-Za-z0-9_]*)", yaml.safe_dump(node)))


def called_secrets_unwired(called: dict[str, dict], callers: dict[str, dict]) -> list[str]:
    problems = []
    for file, doc in called.items():
        call = (doc.get("on") or {}).get("workflow_call") or {}
        declared = set((call.get("secrets") or {}).keys())
        missing = secrets_read(doc.get("jobs") or {}) - declared - GIVEN
        if missing:
            problems.append(f"{file}: reads {sorted(missing)} that its workflow_call doesn't declare")
        # A job held to the called workflow's own name (`github.workflow == 'Gate bank'`) never runs when it is called:
        # its secrets are not the caller's to pass.
        own = f"github.workflow == '{doc.get('name')}'"
        needed = declared & set().union(*[secrets_read(j) for j in (doc.get("jobs") or {}).values()
                                          if own not in " ".join(str(j.get("if", "")).split())] or [set()])
        for caller, cdoc in callers.items():
            for name, job in (cdoc.get("jobs") or {}).items():
                if str(job.get("uses", "")) != f"./.github/workflows/{file}":
                    continue
                given = job.get("secrets")
                if given == "inherit":
                    continue
                unpassed = needed - set((given or {}).keys()) - GIVEN
                if unpassed:
                    problems.append(f"{caller}: job {name} calls {file} without {sorted(unpassed)}")
    return problems


def summaries_that_fail_on_nothing_to_say(doc: dict) -> list[str]:
    """A `{ ...; } >> "$GITHUB_STEP_SUMMARY"` block whose last command is a bare `[ ... ] && ...`: with nothing to add,
    the test's 1 is the block's status, and under `bash -e` the step fails (Staging autofix 45328137535: "Summary",
    exit 1, when it was asked to do nothing and wrote no summary)."""
    problems = []
    for name, job in (doc.get("jobs") or {}).items():
        for step in job.get("steps") or []:
            if not isinstance(step, dict) or "run" not in step:
                continue
            lines = str(step["run"]).splitlines()
            for i, line in enumerate(lines):
                if not re.match(r'\s*\}\s*>>\s*"?\$GITHUB_STEP_SUMMARY"?', line):
                    continue
                last = next((l.strip() for l in reversed(lines[:i]) if l.strip() and not l.strip().startswith("#")), "")
                if re.match(r"(?:\[|test\s).*&&", last):
                    problems.append(f"job {name}: step {step.get('name') or step.get('id') or '?'} ends its summary with `{last[:60]}`")
    return problems


def a_schedule_cancels_a_push(doc: dict) -> bool:
    """Whether a workflow's scheduled run and a push's run share one group that cancels in progress: the nightly run
    then kills the push's run of the same commit (QA 45328263663, cancelled at 05:01 by the schedule started at 05:00),
    and the push's verdict is never written."""
    on = doc.get("on") or {}
    if not ("push" in on and "schedule" in on):
        return False
    c = doc.get("concurrency")
    if not isinstance(c, dict) or not c.get("cancel-in-progress"):
        return False
    return "github.event_name" not in str(c.get("group", ""))


class WhatAJobIsHandedIsWhatItUses(unittest.TestCase):
    def docs(self) -> dict[str, dict]:
        return {p.name: load(p) for p in sorted(WORKFLOWS.glob("*.y*ml"))}

    def test_no_step_runs_a_script_before_a_checkout_put_it_there(self):
        for file, doc in self.docs().items():
            with self.subTest(workflow=file):
                self.assertEqual(scripts_run_before_a_checkout(doc), [])

    def test_a_called_workflow_declares_every_secret_it_reads_and_its_callers_pass_them(self):
        docs = self.docs()
        called = {f: d for f, d in docs.items() if "workflow_call" in (d.get("on") or {})}
        self.assertIn("gate-bank.yml", called)
        self.assertEqual(called_secrets_unwired(called, docs), [])

    def test_a_summary_with_nothing_to_add_does_not_fail_its_step(self):
        for file, doc in self.docs().items():
            with self.subTest(workflow=file):
                self.assertEqual(summaries_that_fail_on_nothing_to_say(doc), [])
        broken = {"jobs": {"fix": {"steps": [{"name": "Summary", "run": '{\n  echo "Asked: $ACT"\n  [ -f .autofix/summary.md ] && { echo; cat .autofix/summary.md; }\n} >> "$GITHUB_STEP_SUMMARY"\n'}]}}}
        self.assertEqual(len(summaries_that_fail_on_nothing_to_say(broken)), 1, "the reader sees the shape that broke")

    def test_a_scheduled_run_never_cancels_a_pushs(self):
        for file, doc in self.docs().items():
            with self.subTest(workflow=file):
                self.assertFalse(a_schedule_cancels_a_push(doc), "the schedule's run would cancel the push's")
        shared = {"on": {"push": {}, "schedule": [{}]}, "concurrency": {"group": "qa-${{ github.ref }}", "cancel-in-progress": True}}
        self.assertTrue(a_schedule_cancels_a_push(shared), "the reader sees the shape that broke")

    def test_a_full_checkout_never_lands_over_a_sparse_one(self):
        for file, doc in self.docs().items():
            with self.subTest(workflow=file):
                self.assertEqual(full_checkouts_over_a_sparse_one(doc), [])
        broke = {"jobs": {"review": {"steps": [
            {"uses": "actions/checkout@x", "with": {"ref": "staging", "sparse-checkout": ".github/scripts/review_plan.py"}},
            {"run": "python3 -I .github/scripts/review_plan.py"},
            {"uses": "actions/checkout@x", "with": {"ref": "staging"}},
            {"uses": "actions/checkout@x", "with": {"ref": "abc", "path": "pr"}},
        ]}}}
        self.assertEqual(len(full_checkouts_over_a_sparse_one(broke)), 1, "the reader sees the shape that broke")
        broke["jobs"]["review"]["steps"][0]["with"]["path"] = "plan"
        self.assertEqual(full_checkouts_over_a_sparse_one(broke), [], "a sparse checkout in its own folder is fine")

    def test_a_run_keeps_its_line_breaks(self):
        for file, doc in self.docs().items():
            with self.subTest(workflow=file):
                self.assertEqual(runs_whose_continuations_were_folded(doc), [])
        broke = yaml.safe_load('jobs:\n  review:\n    steps:\n      - name: Read the answer\n'
                               '        run: python3 x.py --events e \\\n          --diff review.diff\n')
        self.assertEqual(len(runs_whose_continuations_were_folded(broke)), 1, "the reader sees the shape that broke")
        fixed = yaml.safe_load('jobs:\n  review:\n    steps:\n      - name: Read the answer\n'
                               '        run: |\n          python3 x.py --events e \\\n            --diff review.diff\n')
        self.assertEqual(runs_whose_continuations_were_folded(fixed), [], "a block keeps its breaks")

    def test_a_home_of_its_own_carries_its_config_folder(self):
        for file, doc in self.docs().items():
            with self.subTest(workflow=file):
                self.assertEqual(homes_the_runner_overrides(doc), [])
        broke = {"jobs": {"review": {"steps": [{"name": "Review", "env": {"HOME": "/t/opencode-home"}, "run": "opencode run"}]}}}
        self.assertEqual(len(homes_the_runner_overrides(broke)), 1, "the reader sees the shape that broke")
        broke["jobs"]["review"]["steps"][0]["env"]["XDG_CONFIG_HOME"] = "/t/opencode-home/.config"
        self.assertEqual(homes_the_runner_overrides(broke), [])

    def test_the_readers_catch_what_broke(self):
        """Both readers, on the two workflows as they were when each failed."""
        before_review = {"jobs": {"review": {"steps": [
            {"id": "auth", "run": "echo ok"},
            {"name": "The pull request to review", "run": "python3 -I .github/scripts/review_plan.py --run 1"},
            {"uses": "actions/checkout@x", "with": {"ref": "staging"}},
        ]}}}
        self.assertEqual(len(scripts_run_before_a_checkout(before_review)), 1)
        sparse_first = {"jobs": {"review": {"steps": [
            {"uses": "actions/checkout@x", "with": {"sparse-checkout": ".github/scripts/review_plan.py"}},
            {"run": "python3 -I .github/scripts/review_plan.py --run 1"},
            {"run": "python3 -I .github/scripts/code_review.py"},
        ]}}}
        self.assertEqual(len(scripts_run_before_a_checkout(sparse_first)), 1, "a sparse checkout holds only its paths")
        in_a_folder = {"jobs": {"review": {"steps": [
            {"uses": "actions/checkout@x", "with": {"path": "plan", "sparse-checkout": ".github/scripts/review_plan.py"}},
            {"run": "python3 -I plan/.github/scripts/review_plan.py --run 1"},
            {"run": "python3 -I .github/scripts/review_plan.py --run 1"},
        ]}}}
        self.assertEqual(len(scripts_run_before_a_checkout(in_a_folder)), 1, "a checkout's folder is where its scripts are")
        bank = {"on": {"workflow_call": {"secrets": {"ANTHROPIC_API_KEY": {"required": False}}}},
                "jobs": {"run": {"steps": [{"env": {"K": "${{ secrets.OPENCODE_API_KEY }}",
                                                    "A": "${{ secrets.ANTHROPIC_API_KEY }}"}}]}}}
        qa = {"jobs": {"slice": {"uses": "./.github/workflows/gate-bank.yml",
                                 "secrets": {"ANTHROPIC_API_KEY": "${{ secrets.ANTHROPIC_API_KEY }}"}}}}
        self.assertEqual(len(called_secrets_unwired({"gate-bank.yml": bank}, {"qa.yml": qa})), 1)
        bank["on"]["workflow_call"]["secrets"]["OPENCODE_API_KEY"] = {"required": False}
        self.assertEqual(len(called_secrets_unwired({"gate-bank.yml": bank}, {"qa.yml": qa})), 1,
                         "declared but not passed is still empty")


if __name__ == "__main__":
    unittest.main()
