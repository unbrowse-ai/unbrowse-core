"""The error vocabulary (``errors``): the class each code names, and the errors a client raises before any request."""

import unittest

import support  # noqa: F401 - puts this tree's src on the path

from unbrowse import UnbrowseError
from unbrowse import errors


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


if __name__ == "__main__":
    unittest.main()
