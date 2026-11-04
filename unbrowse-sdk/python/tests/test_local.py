"""What a client reads from this machine before any request: the node's port, home and address (``local``), and the
address a client accepts (``_http.node_url``)."""

import json
import os
import tempfile
import unittest
from pathlib import Path

from support import environment

from unbrowse import UnbrowseNode, UnbrowseOwner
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




if __name__ == "__main__":
    unittest.main()
