"""Where the package's programs and its skill are on this machine (``programs``)."""

import tempfile
import unittest
from pathlib import Path
from unittest import mock

from support import environment

import unbrowse.programs as programs


class Programs(unittest.TestCase):
    def test_a_named_program_wins_and_a_missing_one_is_none(self):
        with tempfile.TemporaryDirectory() as d, environment(UNBROWSE_BIN=d):
            self.assertIsNone(programs.node_program())
            node = Path(d, programs.exe("unbrowse-node"))
            node.write_text("")
            self.assertEqual(programs.node_program(), node)
            other = Path(d, "other")
            other.write_text("")
            self.assertEqual(programs.node_program(other), other)
            self.assertIsNone(programs.node_program(Path(d, "nowhere")), "a named program that isn't there is never swapped for another")

    def test_the_skill_is_the_packages_else_a_source_checkouts(self):
        with tempfile.TemporaryDirectory() as root:
            # A skill where a checkout's would be, three folders up, which an installed package must not read.
            installed = Path(root, "lib", "python3", "site-packages", "unbrowse")
            installed.mkdir(parents=True)
            Path(root, "lib", "skills", "unbrowse").mkdir(parents=True)
            Path(root, "lib", "skills", "unbrowse", "SKILL.md").write_text("")
            with mock.patch.object(programs, "HERE", installed):
                self.assertIsNone(programs.skill_dir(), "an installed package never looks outside itself")
            # The monorepo: unbrowse-sdk/python/src/unbrowse, with the skill in skills/ at its root.
            checkout = Path(root, "repo", "unbrowse-sdk", "python", "src", "unbrowse")
            checkout.mkdir(parents=True)
            Path(root, "repo", "skills", "unbrowse").mkdir(parents=True)
            Path(root, "repo", "skills", "unbrowse", "SKILL.md").write_text("")
            with mock.patch.object(programs, "HERE", checkout):
                self.assertEqual(programs.skill_dir(), Path(root, "repo", "skills", "unbrowse"))
            (checkout / "skill").mkdir()
            (checkout / "skill" / "SKILL.md").write_text("")
            with mock.patch.object(programs, "HERE", checkout):
                self.assertEqual(programs.skill_dir(), checkout / "skill", "the packaged skill first")


if __name__ == "__main__":
    unittest.main()
