"""check_signing_jobs.py against the workflows as they are, and as they were before the external security review round 3,
2026-11-04, when the release key sat in a job that ran `npm ci` and `pip install` beside it.

    python3 -m unittest discover -s .github/scripts/test -p 'test_*.py'
"""

import pathlib
import shutil
import tempfile
import unittest

import check_signing_jobs

HERE = pathlib.Path(__file__).resolve().parent
WORKFLOWS = HERE.parent.parent / "workflows"


class SigningJobs(unittest.TestCase):
    def test_the_workflows_keep_the_keys_in_jobs_of_their_own(self):
        self.assertEqual(check_signing_jobs.problems(WORKFLOWS), [])

    def test_a_key_beside_an_install_or_in_another_workflow_is_caught(self):
        folder = pathlib.Path(tempfile.mkdtemp(prefix="signing-jobs-"))
        shutil.copy(HERE / "fixtures" / "release-before-round-3.yml", folder / "release.yml")
        shutil.copy(HERE / "fixtures" / "updates-before-round-3.yml", folder / "updates.yml")
        (folder / "other.yml").write_text(
            "on: push\njobs:\n  leak:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: echo ${{ secrets.UNBROWSE_RELEASE_KEY }}\n"
        )
        found = "\n".join(check_signing_jobs.problems(folder))
        self.assertIn("release.yml: job sdks uses actions/setup-node", found)
        self.assertIn("release.yml: job sdks runs .github/scripts/pack-sdks.sh", found)
        self.assertIn("updates.yml: job updates installs something", found)
        self.assertIn("other.yml: job leak names a signing key", found)
        self.assertIn("other.yml: job leak reads a signing key outside the release environment", found)


if __name__ == "__main__":
    unittest.main()
