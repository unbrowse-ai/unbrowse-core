"""The daily watch on the root's expiry (REL-05) goes red on its own: the timestamp nodes need keeps being signed whatever
it says, and it runs beside no key.

    python3 -m unittest discover -s .github/scripts/test -p 'test_*.py'
"""

import pathlib
import unittest

import yaml

UPDATES = pathlib.Path(__file__).resolve().parent.parent.parent / "workflows" / "updates.yml"


class RootWatch(unittest.TestCase):
    def setUp(self):
        self.jobs = yaml.safe_load(UPDATES.read_text())["jobs"]

    def test_the_daily_run_checks_the_root(self):
        job = self.jobs["root"]
        self.assertTrue(any("updates.mjs root-check" in s.get("run", "") for s in job["steps"]))
        self.assertIn("schedule", job["if"], "a halt run by hand isn't turned red by it")

    def test_a_root_near_its_end_stops_no_signing(self):
        self.assertNotIn("needs", self.jobs["root"])
        for name, job in self.jobs.items():
            self.assertNotIn("root", job.get("needs", []), name)

    def test_it_holds_no_key_and_no_environment(self):
        self.assertNotIn("environment", self.jobs["root"])
        self.assertNotIn("secrets.", yaml.safe_dump(self.jobs["root"]))


if __name__ == "__main__":
    unittest.main()
