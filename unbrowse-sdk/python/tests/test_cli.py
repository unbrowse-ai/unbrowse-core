"""The `unbrowse` command: which program each command goes to, that it runs the programs it finds with the caller's
arguments and exit code, and that it puts the skill where it's asked."""

import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

SRC = Path(__file__).resolve().parent.parent / "src"
sys.path.insert(0, str(SRC))

from unbrowse.cli import route  # noqa: E402


def unbrowse(*args, bin_dir=None):
    env = dict(os.environ, PYTHONPATH=str(SRC))
    if bin_dir:
        env["UNBROWSE_BIN"] = str(bin_dir)
    return subprocess.run([sys.executable, "-m", "unbrowse.cli", *args], env=env, capture_output=True, text=True)


class Cli(unittest.TestCase):
    def test_start_and_the_nodes_commands_go_to_the_node_the_rest_to_unb(self):
        self.assertEqual(route(["start"]), ("unbrowse-node", []))
        self.assertEqual(route(["vault", "list"]), ("unbrowse-node", ["vault", "list"]))
        # Bounties are the owner's, signed by the node's key: `unbrowse bounty pledge facebook.com 250`.
        self.assertEqual(route(["bounty", "pledge", "facebook.com", "250"]), ("unbrowse-node", ["bounty", "pledge", "facebook.com", "250"]))
        self.assertEqual(route(["bounty", "show", "facebook.com"]), ("unbrowse-node", ["bounty", "show", "facebook.com"]))
        # Imports run on the node from a shell, with no window: passwords under vault, cookies under session, passkeys under passkey.
        self.assertEqual(route(["vault", "import", "export.csv"]), ("unbrowse-node", ["vault", "import", "export.csv"]))
        self.assertEqual(route(["session", "import", "github.com", "--from", "cookies.txt"]), ("unbrowse-node", ["session", "import", "github.com", "--from", "cookies.txt"]))
        self.assertEqual(route(["terms", "accept"]), ("unbrowse-node", ["terms", "accept"]))
        # The browser add-on is the node's to fetch and keep.
        self.assertEqual(route(["browser", "install"]), ("unbrowse-node", ["browser", "install"]))
        self.assertEqual(route(["browser", "status"]), ("unbrowse-node", ["browser", "status"]))
        self.assertEqual(route(["network", "off"]), ("unbrowse-node", ["network", "off"]))
        self.assertEqual(route(["share", "all"]), ("unbrowse-node", ["share", "all"]))
        self.assertEqual(route(["sign-in"]), ("unbrowse-node", ["sign-in"]))
        # The most the node pays to fetch one route is the owner's setting, shown or set on the node.
        self.assertEqual(route(["max-fetch"]), ("unbrowse-node", ["max-fetch"]))
        self.assertEqual(route(["max-fetch", "0.1"]), ("unbrowse-node", ["max-fetch", "0.1"]))
        self.assertEqual(route(["domain", "prove-http", "shop.example"]), ("unbrowse-node", ["domain", "prove-http", "shop.example"]))
        # The commands the node tells its owner to run.
        self.assertEqual(route(["update"]), ("unbrowse-node", ["update"]))
        self.assertEqual(route(["update", "channel", "canary"]), ("unbrowse-node", ["update", "channel", "canary"]))
        self.assertEqual(route(["restart"]), ("unbrowse-node", ["restart"]))
        # Which chain the node runs on, and deploying the shared contracts to it, are the node's.
        self.assertEqual(route(["chain", "arc-testnet"]), ("unbrowse-node", ["chain", "arc-testnet"]))
        self.assertEqual(route(["chain", "deploy"]), ("unbrowse-node", ["chain", "deploy"]))
        self.assertEqual(route(["passkey", "import", "bitwarden.json"]), ("unbrowse-node", ["passkey", "import", "bitwarden.json"]))
        self.assertEqual(route(["do", "search", "--url", "https://x.test"]), ("unb", ["do", "search", "--url", "https://x.test"]))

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



class NewestApp(unittest.TestCase):
    def test_the_newest_app_wins(self):
        from unbrowse.cli import newest_app, app_version
        with tempfile.TemporaryDirectory() as d:
            def app(name, version=None):
                a = Path(d) / name / "Unbrowse.app"
                (a / "Contents" / "MacOS").mkdir(parents=True)
                (a / "Contents" / "MacOS" / "unbrowse-window").write_text("")
                if version:
                    (a / "Contents" / "Info.plist").write_text(
                        f"<plist><dict><key>CFBundleShortVersionString</key><string>{version}</string></dict></plist>")
                return a
            old, cur, none = app("old", "13.0.1"), app("cur", "13.9.0-dev"), app("none")
            self.assertEqual(app_version(cur), [13, 9, 0])
            self.assertEqual(app_version(none), [])
            self.assertEqual(newest_app([old, cur]), cur)
            self.assertEqual(newest_app([cur, old]), cur)
            self.assertEqual(newest_app([none, old]), old)
            self.assertEqual(newest_app([old, Path(d) / "no-such" / "Unbrowse.app"]), old)
            self.assertIsNone(newest_app([]))
