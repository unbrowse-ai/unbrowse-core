"""install.sh against a scratch home: it never deletes a skill folder that was there, and it writes only a plain node
address into config.toml (external security review round 3, 2026-11-04). Python's standard library only.

    python3 -m unittest discover -s integrations/codex -p 'test_*.py'
"""

import os
import pathlib
import subprocess
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent
INSTALL = HERE / "install.sh"


class Install(unittest.TestCase):
    def setUp(self):
        self.home = pathlib.Path(tempfile.mkdtemp(prefix="codex-install-"))
        self.codex = self.home / ".codex"
        self.skills = self.home / ".agents" / "skills"

    def run_install(self, node=None):
        env = {"HOME": str(self.home), "CODEX_HOME": str(self.codex), "PATH": os.environ.get("PATH", "/usr/bin:/bin")}
        if node is not None:
            env["UNBROWSE_NODE"] = node
        return subprocess.run(["sh", str(INSTALL)], env=env, capture_output=True, text=True)

    def test_a_skill_folder_already_there_is_kept_never_deleted(self):
        mine = self.skills / "unbrowse"
        mine.mkdir(parents=True)
        (mine / "SKILL.md").write_text("my own notes\n")
        (mine / "extra.txt").write_text("keep me\n")
        r = self.run_install()
        self.assertEqual(r.returncode, 0, r.stderr)
        kept = [p for p in self.skills.iterdir() if p.name.startswith("unbrowse.before-unbrowse-")]
        self.assertEqual(len(kept), 1, list(self.skills.iterdir()))
        self.assertEqual((kept[0] / "extra.txt").read_text(), "keep me\n")
        self.assertTrue((mine / "SKILL.md").read_text() != "my own notes\n", "the new copy is in place")
        # Run again: the copy is current, so nothing more is moved aside.
        r = self.run_install()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(len([p for p in self.skills.iterdir() if p.name.startswith("unbrowse.before-unbrowse-")]), 1)

    def test_only_a_plain_node_address_goes_into_config(self):
        for hostile in ['http://a"b', "http://a|b", "http://a&b", "http://a\\b", "http://ok\n[mcp_servers.evil]", "file:///etc", "http://", "javascript:x"]:
            with self.subTest(node=hostile):
                r = self.run_install(hostile)
                self.assertNotEqual(r.returncode, 0, f"{hostile!r} was taken")
                config = self.codex / "config.toml"
                self.assertFalse(config.exists() and "evil" in config.read_text())
        r = self.run_install("http://127.0.0.1:9000/")
        self.assertEqual(r.returncode, 0, r.stderr)
        config = (self.codex / "config.toml").read_text()
        self.assertIn('UNBROWSE_NODE = "http://127.0.0.1:9000"', config)

    def test_codex_starts_the_proving_bridge_never_hands_the_token_to_its_own_transport(self):
        r = self.run_install()
        self.assertEqual(r.returncode, 0, r.stderr)
        config = (self.codex / "config.toml").read_text()
        self.assertIn('command = "unbrowse"', config)
        self.assertIn('args = ["mcp", "--agent", "first"]', config)
        self.assertNotIn("UNBROWSE_AGENT_TOKEN", config, "the config names the agent, never its token")
        self.assertNotIn("bearer_token_env_var", config)
        self.assertNotIn("url =", config)


if __name__ == "__main__":
    unittest.main()
