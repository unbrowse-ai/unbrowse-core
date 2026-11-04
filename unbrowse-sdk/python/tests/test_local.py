"""What a client reads from this machine before any request: the node's port, home and address (``local``), the address
a client accepts (``_http.node_url``), the error each code names (``errors``), where the programs and the skill are
(``programs``), and the environment a started node gets (``start``)."""

import json
import os
import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

from support import environment

import unbrowse.programs as programs
import unbrowse.start as start
from unbrowse import BadRequestError, UnbrowseError, UnbrowseNode, UnbrowseOwner, errors
from unbrowse._http import node_url
from unbrowse.local import DEFAULT_PORT, loopback, node_address, node_home, node_port


class Port(unittest.TestCase):
    def settings(self, home, value):
        Path(home, "settings.json").write_text(json.dumps({"api_port": value}))

    def test_the_environment_wins_then_the_settings_then_the_default(self):
        with tempfile.TemporaryDirectory() as home:
            self.settings(home, 7790)
            with environment(UNBROWSE_PORT="7801"):
                self.assertEqual(node_port(home), 7801)
            with environment(UNBROWSE_PORT=None):
                self.assertEqual(node_port(home), 7790)
                os.remove(Path(home, "settings.json"))
                self.assertEqual(node_port(home), DEFAULT_PORT)

    def test_a_value_that_isnt_a_port_is_passed_over(self):
        with tempfile.TemporaryDirectory() as home, environment(UNBROWSE_PORT=None):
            for bad in (True, 0, -1, 70000, "7790", None, 77.5):
                self.settings(home, bad)
                self.assertEqual(node_port(home), DEFAULT_PORT, repr(bad))
            Path(home, "settings.json").write_text("not json")
            self.assertEqual(node_port(home), DEFAULT_PORT)
            Path(home, "settings.json").write_text("[1, 2]")
            self.assertEqual(node_port(home), DEFAULT_PORT, "settings that aren't a record")
            self.settings(home, 7790)
            for bad in ("0", "65536", "port", "-5", ""):
                with environment(UNBROWSE_PORT=bad):
                    self.assertEqual(node_port(home), 7790, repr(bad))

    def test_the_address_is_the_environments_else_this_machine_on_the_port(self):
        with tempfile.TemporaryDirectory() as home, environment(UNBROWSE_PORT=None, UNBROWSE_NODE=None):
            self.settings(home, 7790)
            self.assertEqual(node_address(home), "http://127.0.0.1:7790")
            with environment(UNBROWSE_NODE="http://box:1"):
                self.assertEqual(node_address(home), "http://box:1")
        self.assertEqual(loopback(), f"http://127.0.0.1:{DEFAULT_PORT}")

    def test_the_home_is_the_environments_else_dot_unbrowse(self):
        with environment(UNBROWSE_HOME="/tmp/n"):
            self.assertEqual(node_home(), Path("/tmp/n"))
        with environment(UNBROWSE_HOME=None):
            self.assertEqual(node_home(), Path.home() / ".unbrowse")


class Address(unittest.TestCase):
    def test_only_an_http_address_is_a_nodes(self):
        self.assertEqual(node_url("http://127.0.0.1:7788/"), "http://127.0.0.1:7788")
        self.assertEqual(node_url("HTTPS://node.example"), "HTTPS://node.example")
        for bad in ("file:///etc/passwd", "ftp://x", "127.0.0.1:7788", ""):
            with self.assertRaises(ValueError):
                node_url(bad)
        with self.assertRaises(ValueError):
            UnbrowseNode(token="t", base_url="file:///etc")
        with self.assertRaises(ValueError):
            UnbrowseOwner(token="t", base_url="localhost:7788")


class Errors(unittest.TestCase):
    def test_each_code_names_its_class_and_any_other_is_a_plain_unbrowse_error(self):
        for code, cls in errors.CLASSES.items():
            e = errors.error_for("why", 0, code)
            self.assertIs(type(e), cls)
            self.assertEqual((e.message, e.code, str(e)), ("why", code, "why"))
        for code in ("unsupported", "http_418"):
            self.assertIs(type(errors.error_for("why", 418, code)), UnbrowseError)

    def test_a_client_with_no_token_says_so_with_the_status_the_node_would(self):
        e = errors.no_token()
        self.assertEqual((e.code, e.status, type(e).__name__), ("unauthorized", 401, "AuthenticationError"))

    def test_a_browser_missing_error_without_a_body_reads_as_missing(self):
        e = errors.error_for("no browser", 422, "browser_missing", "plain text")
        self.assertEqual((e.browser, e.missing, e.install, e.fetches), ("missing", [], "unbrowse browser install", False))
        self.assertEqual(errors.error_for("x", 422, "browser_missing", {"browser": "installing"}).browser, "installing")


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
            self.assertEqual(programs.node_program(Path(d, "nowhere")), node, "a named program that isn't there")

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


class StartedEnvironment(unittest.TestCase):
    def test_a_started_node_gets_its_home_and_port_and_env_on_top(self):
        with environment(KEEP_ME="1", DROP_ME="1"):
            env = start._node_env(Path("/tmp/home"), 7801, {"DROP_ME": None, "ADDED": "yes"})
        self.assertEqual((env["UNBROWSE_HOME"], env["UNBROWSE_PORT"], env["KEEP_ME"], env["ADDED"]), ("/tmp/home", "7801", "1", "yes"))
        self.assertNotIn("DROP_ME", env)
        with environment(UNBROWSE_PORT=None):
            self.assertNotIn("UNBROWSE_PORT", start._node_env(Path("/tmp/home"), None, None), "no port named, none set")

    def test_a_named_home_or_port_means_that_node_whatever_the_environment_says(self):
        with environment(UNBROWSE_NODE="http://elsewhere:1", UNBROWSE_PORT=None), tempfile.TemporaryDirectory() as home:
            self.assertEqual(start._node_url(None, None, None, Path(home)), "http://elsewhere:1")
            self.assertEqual(start._node_url(None, 7801, None, Path(home)), "http://127.0.0.1:7801")
            self.assertEqual(start._node_url(home, None, None, Path(home)), f"http://127.0.0.1:{DEFAULT_PORT}")
            self.assertEqual(start._node_url(home, 7801, "http://given:2/", Path(home)), "http://given:2")


class AutoStart(unittest.TestCase):
    def test_requests_from_several_threads_start_one_node(self):
        started = []

        def slow_start(**opts):
            started.append(opts)
            time.sleep(0.2)
            return start.Brought("http://127.0.0.1:9", "tok", None)

        node = UnbrowseNode(auto_start={"port": 9})
        with mock.patch("unbrowse.client.ensure_node", slow_start):
            threads = [threading.Thread(target=node._ensure_started) for _ in range(4)]
            for t in threads:
                t.start()
            for t in threads:
                t.join()
        self.assertEqual(len(started), 1)
        self.assertEqual((node.base_url, node._token), ("http://127.0.0.1:9", "tok"))

    def test_a_start_that_fails_is_tried_again_on_the_next_request(self):
        calls = []

        def failing(**opts):
            calls.append(opts)
            raise BadRequestError("no", 0, "bad_request")

        node = UnbrowseNode(auto_start=True, token="t", base_url="http://127.0.0.1:9")
        with mock.patch("unbrowse.client.ensure_node", failing):
            for _ in range(2):
                with self.assertRaises(BadRequestError):
                    node.whoami()
        self.assertEqual(calls, [{"base_url": "http://127.0.0.1:9", "token": "t"}] * 2)


if __name__ == "__main__":
    unittest.main()
