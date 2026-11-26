import shutil
import tempfile
import unittest
from pathlib import Path

from passed_on_pr import find
from pr_skill_inputs import verified_key
from skill_trigger import inputs_key
from test_mac_runner import jobs
from test_passed_on_pr import Api, PUSH, REPO, TREE, artifact, run
from test_skill_passed import Repo


class PROAuthProvenance(unittest.TestCase):
    def test_the_model_job_verifies_the_artifact_before_looking_up_a_skill_pass(self):
        workflow = Path(__file__).resolve().parents[1] / "workflows" / "pr-oauth-qa.yml"
        steps = jobs(workflow.read_text())["skills"]["steps"]
        download = next(i for i, step in enumerate(steps) if "name: pr-skills" in step)
        verify = next(i for i, step in enumerate(steps) if "id: inputs" in step)
        lookup = next(i for i, step in enumerate(steps) if "id: passed" in step)
        self.assertLess(download, verify)
        self.assertLess(verify, lookup)
        self.assertNotIn("if:", steps[download])
        self.assertIn('pr_skill_inputs.py "$skills"', steps[verify])
        self.assertIn('echo "key=$verified"', steps[verify])
        self.assertIn('-f ref=refs/heads/staging -f key="$verified"', steps[verify])
        self.assertIn("if: steps.inputs.outputs.staging_pass == 'true'", steps[lookup])
        self.assertIn("key: ${{ steps.inputs.outputs.key }}", steps[lookup])

    def test_the_pinned_gate_keeps_the_cold_and_warm_browser_requirements(self):
        workflow = Path(__file__).resolve().parents[1] / "workflows" / "pr-oauth-qa.yml"
        steps = jobs(workflow.read_text())["slice"]["steps"]
        clients = next(step for step in steps if "name: The clients" in step)
        verdict = next(step for step in steps if "name: The gate's verdict" in step)
        self.assertIn("gate-launch-count", clients)
        self.assertIn('"${f%.args}.chrome-launches.txt"', clients)
        self.assertIn('"$round/warm/chrome-launches.txt"', clients)
        self.assertIn("collect --require-cold-browser", verdict)
        self.assertIn("browser-verdict", verdict)

    def test_a_successful_pinned_pr_run_does_not_stand_in_for_staging_qa(self):
        workflow = Path(__file__).resolve().parents[1] / "workflows" / "pr-oauth-qa.yml"
        upload = next(line.strip() for line in workflow.read_text().splitlines()
                      if line.strip().startswith("name: gate-bank-slice-"))
        name = upload.removeprefix("name: ").replace("${{ steps.gate.outputs.tree }}", TREE)
        api = Api([artifact(7, name=name)], [run(7)])
        successful_run, _ = find(REPO, *PUSH, TREE, api)
        self.assertIsNone(successful_run)


class SkillInputs(unittest.TestCase):
    def setUp(self):
        self.repo = Repo()
        self.addCleanup(shutil.rmtree, self.repo.root)
        self.key = inputs_key(self.repo.root)
        stage = tempfile.TemporaryDirectory()
        self.addCleanup(stage.cleanup)
        self.skills = Path(stage.name) / "skills"
        shutil.copytree(self.repo.root / "skills", self.skills)

    def test_the_exact_git_tree_and_descriptions_can_reuse_the_result(self):
        self.assertEqual(verified_key(self.repo.root, self.skills, self.key), self.key)

    def test_a_key_from_other_inputs_cannot_cover_the_merge_commit(self):
        with self.assertRaisesRegex(ValueError, "key differs"):
            verified_key(self.repo.root, self.skills, "passed-skill-triggers-" + "1" * 64)

    def test_a_matching_key_does_not_cover_a_different_description(self):
        (self.skills / "a/SKILL.md").write_text("different skill description")
        with self.assertRaisesRegex(ValueError, "description in the archive differs"):
            verified_key(self.repo.root, self.skills, self.key)

    def test_a_description_cannot_link_to_a_file_outside_the_archive(self):
        description = self.skills / "a/SKILL.md"
        description.unlink()
        description.symlink_to(self.repo.root / "skills/a/SKILL.md")
        with self.assertRaisesRegex(ValueError, "staged skill descriptions must be regular files"):
            verified_key(self.repo.root, self.skills, self.key)

    def test_a_matching_key_does_not_cover_an_added_or_removed_skill(self):
        (self.skills / "another").mkdir()
        (self.skills / "another/SKILL.md").write_text("added skill description")
        shutil.rmtree(self.skills / "a")
        with self.assertRaisesRegex(ValueError, "different set of descriptions"):
            verified_key(self.repo.root, self.skills, self.key)


if __name__ == "__main__":
    unittest.main()
