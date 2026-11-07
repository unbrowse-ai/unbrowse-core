"""The order of a release's jobs (REL-02): a tag and a GitHub release say a version is out, and the next run reads its
version from the tag, so nothing is tagged before npm has the release.

    python3 -m unittest discover -s .github/scripts/test -p 'test_*.py'
"""

import pathlib
import unittest

import yaml

RELEASE = pathlib.Path(__file__).resolve().parent.parent.parent / "workflows" / "release.yml"


def needs(jobs: dict, name: str) -> set[str]:
    """Every job `name` waits for, directly or through another."""
    direct = jobs[name].get("needs", [])
    direct = [direct] if isinstance(direct, str) else direct
    return set(direct).union(*(needs(jobs, n) for n in direct)) if direct else set()


class ReleaseOrder(unittest.TestCase):
    def setUp(self):
        self.jobs = yaml.safe_load(RELEASE.read_text())["jobs"]

    def test_nothing_is_tagged_before_npm_has_the_release(self):
        self.assertIn("npm", needs(self.jobs, "release"))
        self.assertNotIn("release", needs(self.jobs, "npm"))

    def test_only_the_last_job_makes_a_tag(self):
        making = [name for name, job in self.jobs.items() if any("gh release create" in s.get("run", "") for s in job.get("steps", []))]
        self.assertEqual(making, ["release"])

    def test_every_job_builds_the_version_npm_can_still_take(self):
        self.assertEqual(self.jobs["version"]["outputs"]["version"], "${{ steps.free.outputs.version }}")
        ids = [s.get("id") for s in self.jobs["version"]["steps"]]
        self.assertLess(ids.index("next"), ids.index("free"))


if __name__ == "__main__":
    unittest.main()
