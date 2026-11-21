"""qa_tools.py: QA's terminal runs only the product's listed commands, hands them nothing but the node's own settings,
scrubs keys from what comes back, and pictures and logs every call. No node: fake programs stand in."""
import json
import os
import stat
import sys
import tempfile
import unittest
from pathlib import Path

TMP = Path(tempfile.mkdtemp())
os.environ.update({"QA_SHOTS": str(TMP / "shots"), "QA_WORK": str(TMP / "work"), "QA_FIXTURES": str(TMP / "fixtures"),
                   "QA_PROGRAMS": str(TMP / "bin"), "UNBROWSE_HOME": str(TMP / "home"), "UNBROWSE_NODE": "http://127.0.0.1:7788",
                   "UNBROWSE_AGENT_TOKEN": "agent-token-abcdef123", "CLAUDE_CODE_OAUTH_TOKEN": "sk-ant-oat01-model-credential",
                   "QA_CHROME": str(TMP / "chrome")})  # fmt: skip
sys.path.insert(0, str(Path(__file__).resolve().parent))
import qa_tools  # noqa: E402

# A stand-in for unb and unbrowse-node: prints its words, its environment's names, and any token it was handed.
PROGRAM = """#!/bin/sh
echo "words: $*"
env | cut -d= -f1 | sort | tr '\\n' ' '
echo
echo "token: $UNBROWSE_AGENT_TOKEN"
[ "$1" = vault ] && [ "$2" = add ] && { read -r pw; echo "added, ${#pw} characters"; }
[ "$1" = fail ] && exit 3
exit 0
"""
CHROME = """#!/bin/sh
for a in "$@"; do case $a in --screenshot=*) printf '\\211PNG\\r\\n\\032\\nfake' > "${a#--screenshot=}" ;; esac; done
"""


def setUpModule():
    (TMP / "bin").mkdir()
    (TMP / "fixtures").mkdir()
    (TMP / "home").mkdir()
    (TMP / "fixtures/cookies.txt").write_text("x")
    (TMP / "home/owner.token").write_text("owner-token-zyxwvu987\n")
    for name, text in (("bin/unb", PROGRAM), ("bin/unbrowse-node", PROGRAM), ("chrome", CHROME)):
        path = TMP / name
        path.write_text(text)
        path.chmod(path.stat().st_mode | stat.S_IEXEC)


def call(name, arguments):
    reply = qa_tools.handle({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}})
    result = reply["result"]
    return result["isError"], result["content"][0]["text"]


class TerminalTest(unittest.TestCase):
    def setUp(self):
        os.environ["UNBROWSE_AGENT_TOKEN"] = "agent-token-abcdef123"  # test_mcp_check sets its own in the same process

    def test_a_listed_command_runs_with_only_the_nodes_settings(self):
        err, text = call("terminal", {"program": "unb", "args": ["whoami"]})
        self.assertFalse(err, text)
        self.assertIn("words: whoami", text)
        self.assertIn("[exit 0", text)
        for leaked in ("CLAUDE_CODE_OAUTH_TOKEN", "QA_CHROME", "GITHUB_TOKEN", "sk-ant-oat01"):
            self.assertNotIn(leaked, text)
        self.assertIn("UNBROWSE_NODE", text)
        # The token reaches the program (unb signs with it) but never comes back in the reply.
        self.assertIn("token: [redacted]", text)
        self.assertNotIn("agent-token-abcdef123", text)

    def test_every_call_is_pictured_and_logged(self):
        err, text = call("terminal", {"program": "unbrowse-node", "args": ["network"]})
        self.assertFalse(err, text)
        picture = text.rsplit("picture: ", 1)[1].strip()
        self.assertTrue(qa_tools.is_png(Path(picture)), picture)
        lines = [json.loads(line) for line in (TMP / "shots/steps/steps.jsonl").read_text().splitlines()]
        self.assertTrue(any(line["program"] == "unbrowse-node" and line["command"] == "network" and line["picture"] for line in lines))

    def test_commands_that_print_a_key_or_reach_outside_are_refused(self):
        refused = [
            ("unbrowse-node", ["agent", "token", "1"]),
            ("unbrowse-node", ["wallet", "export"]),
            ("unbrowse-node", ["vault", "rotate", "a", "b"]),
            ("unbrowse-node", ["session", "import", "x.com", "--from", "/etc/passwd"]),
            ("unbrowse-node", ["session", "import", "x.com"]),
            ("unb", ["grant"]),
            ("unb", ["connect"]),
            ("unb", ["mcp"]),
            ("unbrowse", ["skill", "/tmp/elsewhere"]),
            ("sh", ["-c", "id"]),
            ("unb", []),
            ("unb", "whoami"),
        ]
        for program, words in refused:
            err, text = call("terminal", {"program": program, "args": words})
            self.assertTrue(err, f"{program} {words} ran: {text}")
            self.assertIn("refused", text)

    def test_a_fixture_inside_the_folder_is_allowed(self):
        err, text = call("terminal", {"program": "unbrowse-node", "args": ["session", "import", "x.com", "--from", str(TMP / "fixtures/cookies.txt")]})
        self.assertFalse(err, text)
        err, text = call("terminal", {"program": "unbrowse-node", "args": ["session", "import", "x.com", "--from", str(TMP / "fixtures/../home/owner.token")]})
        self.assertTrue(err, text)

    def test_stdin_only_for_a_stored_password_and_never_echoed(self):
        err, text = call("terminal", {"program": "unbrowse-node", "args": ["vault", "add", "qa.example", "me", "--stored"], "stdin": "qa-secret-991"})
        self.assertFalse(err, text)
        self.assertIn("added, 13 characters", text)
        self.assertNotIn("qa-secret-991", text)
        err, text = call("terminal", {"program": "unb", "args": ["do", "x"], "stdin": "anything"})
        self.assertTrue(err, text)

    def test_the_owners_token_is_scrubbed_from_any_reply(self):
        self.assertEqual(qa_tools.scrub("a owner-token-zyxwvu987 b unb_abc.def sk-ant-x1"), "a [redacted] b [redacted] [redacted]")

    def test_the_server_answers_the_mcp_handshake_and_lists_both_tools(self):
        init = qa_tools.handle({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}})
        self.assertEqual(init["result"]["protocolVersion"], "2025-06-18")
        listed = qa_tools.handle({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})
        self.assertEqual({t["name"] for t in listed["result"]["tools"]}, {"terminal", "window"})
        self.assertIsNone(qa_tools.handle({"jsonrpc": "2.0", "method": "notifications/initialized"}))

    def test_the_window_says_plainly_when_it_cannot_run(self):
        os.environ.pop("QA_WINDOW", None)
        err, text = call("window", {"action": "open"})
        self.assertTrue(err)
        self.assertIn("isn't built", text)
        err, text = call("window", {"action": "key", "keys": "ctrl+1"})
        self.assertTrue(err)
        self.assertIn("no window is open", text)


class OwnersScreen(unittest.TestCase):
    """On a person's own Mac (lewis-macbook-pro) the window tool may not type into their apps or picture their screen."""

    def test_only_screen_shortcuts_are_pressed(self):
        for keys in ("cmd+q", "ctrl+w", "ctrl+q", "q", "ctrl+shift+1", "ctrl+10", "cmd+1"):
            with self.subTest(keys=keys):
                self.assertTrue(qa_tools.press(keys).startswith("refused"))
        for keys in ("ctrl+1", "ctrl+0", "escape", "return", "tab", " CTRL+2 "):
            with self.subTest(keys=keys):
                self.assertTrue(qa_tools.KEYS.match(keys.strip().lower()))

    def test_a_mac_key_goes_to_the_qa_window_only(self):
        script = qa_tools.mac_press_script("ctrl+3", 4242)
        self.assertIn("set frontmost of (first process whose unix id is 4242) to true", script)
        self.assertIn("if unix id of (first process whose frontmost is true) is not 4242 then error", script)
        self.assertLess(script.index("then error"), script.index('keystroke "3" using {command down}'))
        self.assertIn("key code 53", qa_tools.mac_press_script("escape", 1))

    def test_a_picture_is_of_the_window_and_never_a_persons_whole_screen(self):
        self.assertEqual(qa_tools.capture_commands("Darwin", 7, "311", True), [["screencapture", "-x", "-o", "-l", "311", "{target}"]])
        self.assertEqual(qa_tools.capture_commands("Darwin", 7, "311", False), [["screencapture", "-x", "-o", "-l", "311", "{target}"]])
        self.assertEqual(qa_tools.capture_commands("Darwin", 7, "", True), [])
        self.assertEqual(qa_tools.capture_commands("Darwin", 7, "", False), [["screencapture", "-x", "{target}"]])

    def test_unknown_runners_count_as_a_persons_screen(self):
        saved = os.environ.pop("QA_OWNERS_SCREEN", None)
        try:
            self.assertTrue(qa_tools.owners_screen())
            os.environ["QA_OWNERS_SCREEN"] = "0"
            self.assertFalse(qa_tools.owners_screen())
        finally:
            os.environ.pop("QA_OWNERS_SCREEN", None)
            if saved is not None:
                os.environ["QA_OWNERS_SCREEN"] = saved


if __name__ == "__main__":
    unittest.main()
