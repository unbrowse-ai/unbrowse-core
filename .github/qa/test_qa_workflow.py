"""qa.yml runs its model jobs on every push to staging and main (UNB-235).

A push has no `inputs`, so `inputs.model` is null there, and GitHub's `==` turns null and false both into 0: the
condition `inputs.model != false` was false on every push, and Claude QA, Skill triggers and the QA report were skipped
while the run still showed green (staging run 44710075088). This evaluates each job's `if:` the way GitHub does, for a
push, the nightly schedule and a dispatch with the model switch on and off.
"""
import math
import re
import unittest
from pathlib import Path

WORKFLOW = Path(__file__).resolve().parents[1] / "workflows/qa.yml"
TOKEN = re.compile(r"\s*(&&|\|\||==|!=|!|\(|\)|'(?:[^']|'')*'|[A-Za-z_][\w.-]*)")


def job_conditions(text):
    """{job id: its `if:` expression}, read from the jobs block without a YAML library (the check's venv has none)."""
    conditions, job = {}, None
    for line in text.split("\njobs:\n", 1)[1].splitlines():
        if re.match(r"^  [A-Za-z_][\w-]*:\s*$", line):
            job = line.strip()[:-1]
        elif job and re.match(r"^    if: ", line):
            conditions[job] = line.split("if: ", 1)[1].strip()
    return conditions


def number(value):
    if value is None:
        return 0
    if isinstance(value, bool):
        return int(value)
    if isinstance(value, str):
        try:
            return float(value.strip()) if value.strip() else 0
        except ValueError:
            return math.nan
    return value


def equal(a, b):
    if isinstance(a, str) and isinstance(b, str):
        return a.lower() == b.lower()
    if type(a) is type(b):
        return a == b
    return number(a) == number(b)


def truthy(value):
    return not (value is None or value is False or value == "" or value == 0 or (isinstance(value, float) and math.isnan(value)))


def evaluate(expression, context):
    """GitHub's expression rules for what qa.yml's conditions use: names, strings, booleans, null, == != ! && ||."""
    tokens, at = [], 0
    while at < len(expression.rstrip()):
        match = TOKEN.match(expression, at)
        if not match:
            raise ValueError(f"cannot read {expression[at:]!r}")
        tokens.append(match.group(1))
        at = match.end()
    tokens.append(None)
    position = [0]

    def peek():
        return tokens[position[0]]

    def take():
        position[0] += 1
        return tokens[position[0] - 1]

    def primary():
        token = take()
        if token == "(":
            value = either()
            assert take() == ")", expression
            return value
        if token == "!":
            return not truthy(primary())
        if token.startswith("'"):
            return token[1:-1].replace("''", "'")
        if token in ("true", "false"):
            return token == "true"
        if token == "null":
            return None
        value = context
        for part in token.split("."):
            value = value.get(part) if isinstance(value, dict) else None
        return value

    def comparison():
        value = primary()
        while peek() in ("==", "!="):
            operator, right = take(), primary()
            value = equal(value, right) if operator == "==" else not equal(value, right)
        return value

    def both():
        value = comparison()
        while peek() == "&&":
            take()
            right = comparison()
            value = right if truthy(value) else value
        return value

    def either():
        value = both()
        while peek() == "||":
            take()
            right = both()
            value = value if truthy(value) else right
        return value

    value = either()
    assert peek() is None, expression
    return truthy(value)


STAGING = "refs/heads/staging"
PUSH = {"github": {"event_name": "push", "ref": STAGING}}
PUSH_MAIN = {"github": {"event_name": "push", "ref": "refs/heads/main"}}
NIGHTLY = {"github": {"event_name": "schedule", "ref": STAGING}}
DISPATCH_ON = {"github": {"event_name": "workflow_dispatch", "ref": STAGING}, "inputs": {"model": True}}
DISPATCH_OFF = {"github": {"event_name": "workflow_dispatch", "ref": STAGING}, "inputs": {"model": False}}


class QaWorkflowTest(unittest.TestCase):
    def setUp(self):
        self.conditions = job_conditions(WORKFLOW.read_text())

    def test_the_evaluator_reads_null_as_false_the_way_github_does(self):
        # The fault this file guards: a push's missing input equals false, so `!= false` skips the job.
        self.assertFalse(evaluate("inputs.model != false", PUSH))
        self.assertTrue(evaluate("inputs.model != false", DISPATCH_ON))
        self.assertTrue(evaluate("github.event_name == 'PUSH'", PUSH))

    def test_the_model_jobs_run_on_every_push_and_the_nightly_run(self):
        for job in ("qa", "skills"):
            for name, context in (("push to staging", PUSH), ("push to main", PUSH_MAIN), ("nightly", NIGHTLY)):
                with self.subTest(job=job, event=name):
                    self.assertTrue(evaluate(self.conditions[job], context), f"{job} is skipped on a {name}: {self.conditions[job]}")

    def test_the_model_switch_turns_the_model_jobs_on_and_off_by_hand(self):
        for job in ("qa", "skills"):
            with self.subTest(job=job):
                self.assertTrue(evaluate(self.conditions[job], DISPATCH_ON))
                self.assertFalse(evaluate(self.conditions[job], DISPATCH_OFF))

    def test_the_mcp_check_runs_on_every_event(self):
        for context in (PUSH, PUSH_MAIN, NIGHTLY, DISPATCH_ON, DISPATCH_OFF):
            self.assertTrue(evaluate(self.conditions["check"], context))


if __name__ == "__main__":
    unittest.main()
