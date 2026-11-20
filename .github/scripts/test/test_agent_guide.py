"""The agent guide says push, then watch the run (UNB-235, Lewis 19 Nov 2026), and no longer forbids CI as a first run."""
import pathlib
import re
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[3]


class AgentGuide(unittest.TestCase):
    def setUp(self):
        self.guide = (ROOT / "AGENTS.md").read_text()

    def test_push_then_watch_gives_the_commands(self):
        section = self.guide.split("## Push, then watch the run", 1)[1].split("\n## ", 1)[0]
        for command in ("gh run list --branch", "gh run watch", "--exit-status", "gh run view", "--log-failed",
                        "gh run download", "gh workflow run qa.yml --ref"):
            self.assertIn(command, section)

    def test_the_replaced_rules_are_not_rules_any_more(self):
        rules = [line for line in self.guide.splitlines() if re.match(r"\s*- \*\*", line)]
        for line in rules:
            self.assertNotIn("CI is a gate, never the first run", line)
            self.assertNotIn("No pull request before the change has run", line)
        self.assertNotIn("Don't push to find out", self.guide)


if __name__ == "__main__":
    unittest.main()
