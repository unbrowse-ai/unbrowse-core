import unittest
from pathlib import Path

from passed_on_pr import find
from test_passed_on_pr import Api, PUSH, REPO, TREE, artifact, run


class PROAuthProvenance(unittest.TestCase):
    def test_a_successful_pinned_pr_run_does_not_stand_in_for_staging_qa(self):
        workflow = Path(__file__).resolve().parents[1] / "workflows" / "pr-oauth-qa.yml"
        upload = next(line.strip() for line in workflow.read_text().splitlines()
                      if line.strip().startswith("name: gate-bank-slice-"))
        name = upload.removeprefix("name: ").replace("${{ steps.gate.outputs.tree }}", TREE)
        api = Api([artifact(7, name=name)], [run(7)])
        successful_run, _ = find(REPO, *PUSH, TREE, api)
        self.assertIsNone(successful_run)


if __name__ == "__main__":
    unittest.main()
