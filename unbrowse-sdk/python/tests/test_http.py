"""The transport's own rules, without a node: how a refusal, a missing answer and an address are read. The client and
owner suites check the same against a fake node."""

import socket
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

from unbrowse import BrowserMissingError, NodeConnectionError, NodeTimeoutError, NotFoundError, UnbrowseError  # noqa: E402
from unbrowse._http import refusal, send, unreachable  # noqa: E402


class RefusalTest(unittest.TestCase):
    def test_the_nodes_reason_and_code_are_read_from_its_body(self):
        e = refusal(422, '{"error": "needs the browser", "code": "browser_missing", "install": "unbrowse browser install"}')
        self.assertIsInstance(e, BrowserMissingError)
        self.assertEqual((e.message, e.status, e.code, e.install), ("needs the browser", 422, "browser_missing", "unbrowse browser install"))

    def test_a_body_without_a_code_takes_the_statuss(self):
        e = refusal(404, '{"error": "no such route"}')
        self.assertIsInstance(e, NotFoundError)
        self.assertEqual(e.code, "not_found")

    def test_a_code_the_node_doesnt_raise_a_class_for_is_the_statuss(self):
        self.assertEqual(refusal(404, '{"error": "x", "code": "constructor"}').code, "not_found")

    def test_a_body_that_isnt_json_is_the_reason_and_an_unknown_status_its_own_code(self):
        e = refusal(418, "<html>teapot</html>", "I'm a teapot")
        self.assertEqual((type(e), e.message, e.code, e.body), (UnbrowseError, "<html>teapot</html>", "http_418", "<html>teapot</html>"))
        self.assertEqual(refusal(500, "", "Server Error").message, "Server Error")


class UnreachableTest(unittest.TestCase):
    def test_a_timeout_is_said_as_one(self):
        e = unreachable("http://127.0.0.1:9", socket.timeout("timed out"), 2.0)
        self.assertIsInstance(e, NodeTimeoutError)
        self.assertIn("within 2.0 s", e.message)

    def test_anything_else_is_unreachable_naming_the_address(self):
        e = unreachable("http://127.0.0.1:9", ConnectionRefusedError("refused"), 2.0)
        self.assertIsInstance(e, NodeConnectionError)
        self.assertNotIsInstance(e, NodeTimeoutError)
        self.assertIn("http://127.0.0.1:9", e.message)


class AddressTest(unittest.TestCase):
    def test_only_an_http_address_is_sent_to(self):
        for base in ("file:///etc", "ftp://example.com", "127.0.0.1:7788"):
            with self.assertRaises(NodeConnectionError, msg=base):
                send(base, None, "GET", "/v1/whoami", None, 1.0)


class EmptyAnswerTest(unittest.TestCase):
    def test_a_primitive_answered_with_nothing_is_refused_not_read_as_empty(self):
        from unbrowse import UnbrowseNode

        node = UnbrowseNode(token="t", base_url="http://127.0.0.1:9")
        node._request = lambda *a, **k: None  # the node answered 200 with an empty body
        for call in (node.search, node.whoami, node.logins):
            with self.assertRaises(UnbrowseError, msg=call.__name__) as e:
                call()
            self.assertEqual(e.exception.code, "unsupported")


if __name__ == "__main__":
    unittest.main()
