"""The `unbrowse` command: which program each command goes to, that it runs the programs it finds with the caller's
arguments and exit code, and that it puts the skill where it's asked."""

import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

from support import SRC

from unittest import mock

from unbrowse.cli import CliError, install_skill, main, make_programs_runnable, program_for


def unbrowse(*args, bin_dir=None):
    env = dict(os.environ, PYTHONPATH=str(SRC))
    if bin_dir:
        env["UNBROWSE_BIN"] = str(bin_dir)
    return subprocess.run([sys.executable, "-m", "unbrowse.cli", *args], env=env, capture_output=True, text=True)


class Cli(unittest.TestCase):
    def test_a_program_that_cant_be_made_runnable_is_said_as_the_installs_fault(self):
        with tempfile.TemporaryDirectory() as d:
            program = Path(d, "unb")
            program.write_text("")
            program.chmod(0o644)
            with mock.patch.object(Path, "chmod", side_effect=PermissionError(1, "Operation not permitted")):
                with self.assertRaisesRegex(CliError, "reinstall unbrowse"):
                    make_programs_runnable(Path(d), ["unb"])
            make_programs_runnable(Path(d), ["unb", "not-there"])
            self.assertTrue(os.access(program, os.X_OK), "given its mode; a program that isn't there is left")

    def test_a_skill_that_cant_be_copied_is_said_as_a_cli_error(self):
        with tempfile.TemporaryDirectory() as d, mock.patch("shutil.copytree", side_effect=PermissionError(13, "Permission denied")):
            with self.assertRaisesRegex(CliError, "can't put the skill in .*Permission denied"):
                install_skill(str(Path(d, "skill")))

    def test_the_old_names_still_answer_and_say_what_to_use(self):
        from unbrowse import cli

        with self.assertWarns(DeprecationWarning):
            self.assertEqual(cli.route(["start"]), ("unbrowse-node", []))
        with self.assertWarns(DeprecationWarning):
            self.assertIn("UNBROWSE_BIN", cli.missing("The window"))
        with tempfile.TemporaryDirectory() as d, self.assertWarns(DeprecationWarning):
            cli.make_runnable(Path(d), ["unb"])

    def test_a_failure_is_one_line_on_stderr_and_its_exit_code(self):
        with mock.patch("unbrowse.cli.install_skill", side_effect=CliError("this package carries no skill")), mock.patch("sys.stderr") as err:
            self.assertEqual(main(["skill"]), 1)
        self.assertIn("unbrowse: this package carries no skill", "".join(c.args[0] for c in err.write.call_args_list))

    def test_start_and_the_nodes_commands_go_to_the_node_the_rest_to_unb(self):
        self.assertEqual(program_for(["start"]), ("unbrowse-node", []))
        self.assertEqual(program_for(["vault", "list"]), ("unbrowse-node", ["vault", "list"]))
        # Bounties are the owner's, signed by the node's key: `unbrowse bounty post "index facebook" 2000`.
        self.assertEqual(program_for(["bounty", "show", "7"]), ("unbrowse-node", ["bounty", "show", "7"]))
        # Imports run on the node from a shell, with no window: passwords under vault, cookies under session, passkeys under passkey.
        self.assertEqual(program_for(["vault", "import", "export.csv"]), ("unbrowse-node", ["vault", "import", "export.csv"]))
        self.assertEqual(program_for(["session", "import", "github.com", "--from", "cookies.txt"]), ("unbrowse-node", ["session", "import", "github.com", "--from", "cookies.txt"]))
        self.assertEqual(program_for(["terms", "accept"]), ("unbrowse-node", ["terms", "accept"]))
        # The browser add-on is the node's to fetch and keep.
        self.assertEqual(program_for(["browser", "install"]), ("unbrowse-node", ["browser", "install"]))
        self.assertEqual(program_for(["browser", "status"]), ("unbrowse-node", ["browser", "status"]))
        self.assertEqual(program_for(["network", "off"]), ("unbrowse-node", ["network", "off"]))
        self.assertEqual(program_for(["share", "all"]), ("unbrowse-node", ["share", "all"]))
        self.assertEqual(program_for(["sign-in"]), ("unbrowse-node", ["sign-in"]))
        # The most the node pays to fetch one route is the owner's setting, shown or set on the node.
        self.assertEqual(program_for(["max-fetch"]), ("unbrowse-node", ["max-fetch"]))
        self.assertEqual(program_for(["max-fetch", "0.1"]), ("unbrowse-node", ["max-fetch", "0.1"]))
        self.assertEqual(program_for(["domain", "prove-http", "shop.example"]), ("unbrowse-node", ["domain", "prove-http", "shop.example"]))
        # The commands the node tells its owner to run.
        self.assertEqual(program_for(["update"]), ("unbrowse-node", ["update"]))
        self.assertEqual(program_for(["update", "channel", "canary"]), ("unbrowse-node", ["update", "channel", "canary"]))
        self.assertEqual(program_for(["restart"]), ("unbrowse-node", ["restart"]))
        # Which chain the node runs on, and deploying the shared contracts to it, are the node's.
        self.assertEqual(program_for(["chain", "arc-testnet"]), ("unbrowse-node", ["chain", "arc-testnet"]))
        self.assertEqual(program_for(["chain", "deploy"]), ("unbrowse-node", ["chain", "deploy"]))
        self.assertEqual(program_for(["passkey", "import", "bitwarden.json"]), ("unbrowse-node", ["passkey", "import", "bitwarden.json"]))
        self.assertEqual(program_for(["do", "search", "--url", "https://x.test"]), ("unb", ["do", "search", "--url", "https://x.test"]))

    def test_runs_the_program_it_finds_with_the_callers_arguments_and_exit_code(self):
        with tempfile.TemporaryDirectory() as d:
            said = Path(d) / "said"
            for p in ("unbrowse-node", "unb"):
                f = Path(d) / p
                f.write_text(f'#!/bin/sh\necho "{p} $*" > "{said}"\nexit 3\n')
                f.chmod(0o644)
            r = unbrowse("call", "hn-search", "q=tauri", bin_dir=d)
            self.assertEqual(r.returncode, 3, r.stderr)
            self.assertEqual(said.read_text().strip(), "unb call hn-search q=tauri")
            unbrowse("start", bin_dir=d)
            self.assertEqual(said.read_text().strip(), "unbrowse-node")

    def test_puts_the_skill_where_its_asked(self):
        with tempfile.TemporaryDirectory() as d:
            to = Path(d) / "unbrowse"
            r = unbrowse("skill", str(to))
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertTrue((to / "SKILL.md").read_text().startswith("---\nname: unbrowse\n"))

    def test_replaces_an_earlier_skill_of_the_same_name_whole(self):
        with tempfile.TemporaryDirectory() as d:
            to = Path(d) / "unbrowse"
            (to / "references").mkdir(parents=True)
            (to / "references" / "old.md").write_text("an earlier skill's page")
            self.assertEqual(unbrowse("skill", str(to)).returncode, 0)
            self.assertFalse((to / "references").exists())
            self.assertTrue((to / "SKILL.md").exists())

    def test_the_programs_run_from_inside_the_app_the_package_brings(self):
        with tempfile.TemporaryDirectory() as d:
            app = Path(d) / "Unbrowse.app"
            macos = app / "Contents" / "MacOS"
            macos.mkdir(parents=True)
            said = Path(d) / "said"
            for p in ("unbrowse-window", "unbrowse-node", "unb"):
                f = macos / p
                f.write_text(f'#!/bin/sh\necho "{p} $*" > "{said}"\nexit 3\n')
                f.chmod(0o644)
            env = dict(os.environ, PYTHONPATH=str(SRC), UNBROWSE_APP=str(app))
            env.pop("UNBROWSE_BIN", None)
            r = subprocess.run([sys.executable, "-m", "unbrowse.cli", "whoami"], env=env, capture_output=True, text=True)
            self.assertEqual(r.returncode, 3, r.stderr)
            self.assertEqual(said.read_text().strip(), "unb whoami")

    def test_unbrowse_app_says_plainly_when_theres_no_app_to_open(self):
        env = dict(os.environ, PYTHONPATH=str(SRC), UNBROWSE_APP="/nonexistent/Unbrowse.app")
        r = subprocess.run([sys.executable, "-m", "unbrowse.cli", "app"], env=env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 1)
        self.assertIn("no Unbrowse app here", r.stderr)

    def test_a_missing_program_is_said_plainly(self):
        r = unbrowse("whoami", bin_dir="/nonexistent/unbrowse-bin")
        self.assertEqual(r.returncode, 127)
        self.assertIn("can't run unb", r.stderr)

    def test_without_an_app_bundle_unbrowse_app_starts_the_window_beside_the_programs(self):
        """As on Linux and Windows: the window in `bin` runs on its own after the command returns."""
        with tempfile.TemporaryDirectory() as d:
            said = Path(d) / "said"
            window = Path(d) / "unbrowse-window"
            window.write_text(f'#!/bin/sh\necho "unbrowse-window $*" > "{said}"\n')
            window.chmod(0o644)
            env = dict(os.environ, PYTHONPATH=str(SRC), UNBROWSE_APP="/nonexistent/Unbrowse.app", UNBROWSE_BIN=d)
            r = subprocess.run([sys.executable, "-m", "unbrowse.cli", "app"], env=env, capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stderr)
            for _ in range(50):
                if said.exists():
                    break
                time.sleep(0.05)
            self.assertEqual(said.read_text().strip(), "unbrowse-window")


if __name__ == "__main__":
    unittest.main()
