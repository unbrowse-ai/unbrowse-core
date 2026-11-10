from pathlib import Path
import unittest

ROOT = Path(__file__).resolve().parents[3]


class WorkflowSecurityTest(unittest.TestCase):
    def test_model_secrets_are_unavailable_to_pull_request_controlled_workflow_code(self):
        workflows = [*sorted((ROOT / ".github/workflows").glob("*.y*ml")), *sorted((ROOT / "unbrowse-browser/.github/workflows").glob("*.y*ml"))]
        secret_markers = ("secrets.ANTHROPIC_API_KEY", "secrets.CLAUDE_CODE_OAUTH_TOKEN", "secrets.MACOS_CERTIFICATE", "secrets.NPM_TOKEN", "secrets.PYPI_TOKEN")
        for workflow in workflows:
            text = workflow.read_text()
            if not any(marker in text for marker in secret_markers):
                continue
            # Secret-bearing automation is restricted to trusted branch/manual events; no PR ref or PR checkout is allowed.
            self.assertNotIn("pull_request:", text, f"{workflow} has secrets and a PR trigger")
            self.assertNotRegex(text, r"(?i)pull_request\.head|refs/pull/|github\.event\.pull_request\.head")
        qa = (ROOT / ".github/workflows/qa.yml").read_text()
        self.assertIn("branches: [staging]", qa)
        self.assertNotIn("pull_request:", qa)

    def test_no_step_with_a_model_secret_runs_pull_request_scripts_or_unlocked_installs(self):
        workflows = [
            *sorted((ROOT / ".github/workflows").glob("*.y*ml")),
            *sorted((ROOT / "unbrowse-browser/.github/workflows").glob("*.y*ml")),
        ]
        secret_names = ("ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN")
        for workflow in workflows:
            for step in workflow.read_text().split("      - ")[1:]:
                if not any(f"secrets.{name}" in step for name in secret_names):
                    continue
                self.assertNotRegex(step, r"(?m)^\s*run:.*(?:test-banks/|\.github/qa/|npm install)", str(workflow))
                self.assertNotIn("npm install", step, str(workflow))
        qa = (ROOT / ".github/workflows/qa.yml").read_text()
        self.assertIn("npm ci --silent --ignore-scripts --prefix .github/tools/claude-cli", qa)
        self.assertIn("name: Run tool choice sessions", qa)
        model_step = qa.split("      - name: Run tool choice sessions\n", 1)[1].split("      - name:", 1)[0]
        self.assertIn("secrets.ANTHROPIC_API_KEY", model_step)
        self.assertNotIn("python3", model_step)
        self.assertNotIn("test-banks/", model_step)

    def test_sdk_polish_dependency_scripts_cannot_read_write_credentials(self):
        workflow = (ROOT / ".github/workflows/sdk-polish.yml").read_text()
        polish = workflow.split("  polish:\n", 1)[1]
        self.assertIn("permissions: {}", workflow)
        self.assertIn("persist-credentials: false", polish)
        self.assertNotRegex(polish, r"(?m)^\s*run:.*\b(?:npm|pnpm|pip|cargo)\s+(?:ci|install|add)\b")
        self.assertNotIn("npm ci", polish)
        self.assertIn("Do not install dependencies", polish)

    def test_release_secret_jobs_use_immutable_action_refs(self):
        from importlib.util import spec_from_file_location

        path = ROOT / ".github/scripts/check-pinned-actions.py"
        spec = spec_from_file_location("check_pinned_actions", path)
        module = __import__("importlib.util").util.module_from_spec(spec)
        spec.loader.exec_module(module)
        workflows = [
            *sorted((ROOT / ".github/workflows").glob("*.y*ml")),
            *sorted((ROOT / "unbrowse-browser/.github/workflows").glob("*.y*ml")),
        ]
        errors = [error for workflow in workflows for error in module.check(workflow)]
        self.assertEqual(errors, [])

    def test_claude_secret_workflows_require_trusted_authors(self):
        claude = (ROOT / ".github/workflows/claude.yml").read_text()
        review = (ROOT / ".github/workflows/claude-review.yml").read_text()
        self.assertIn("github.event.comment.author_association", claude)
        self.assertIn("github.event.review.author_association", claude)
        self.assertIn("github.event.issue.author_association", claude)
        self.assertIn("github.event.pull_request.author_association", review)
        self.assertIn("persist-credentials: false", claude)
        self.assertIn("persist-credentials: false", review)

    def test_qa_does_not_run_secret_bearing_pr_code_from_untrusted_forks(self):
        qa = (ROOT / ".github/workflows/qa.yml").read_text()
        self.assertNotIn("github.event.pull_request.author_association", qa)
        self.assertIn("github.ref == 'refs/heads/staging'", qa)

    def test_release_builds_do_not_restore_shared_caches(self):
        release_workflows = [
            ROOT / ".github/workflows/release.yml",
            ROOT / "unbrowse-browser/.github/workflows/release.yml",
        ]
        for path in release_workflows:
            text = path.read_text()
            self.assertNotIn("actions/cache/restore", text, str(path))
            self.assertNotIn("Swatinem/rust-cache", text, str(path))

    def test_bank_does_not_run_secret_bearing_agent_on_pull_request_code(self):
        bank = (ROOT / ".github/workflows/bank.yml").read_text()
        writes = bank.split("      - name: Writes\n", 1)[1].split("      - name:", 1)[0]
        self.assertIn("if: github.event_name != 'pull_request'", writes)
        self.assertIn('if [ "$EVENT_NAME" != pull_request ]; then', bank)


if __name__ == "__main__":
    unittest.main()
