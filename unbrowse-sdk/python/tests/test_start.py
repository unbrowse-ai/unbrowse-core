"""Starting the node for a client (``Unbrowse.start``, ``auto_start``), against a stub ``unbrowse-node``: a small program
that answers as the node does (the proof, whoami with no browser) on UNBROWSE_PORT, and ``agent token`` as the node's
CLI does, exiting 3 until its first key is made. The same as the TypeScript package's test/start.test.mjs."""

import shutil
import socket
import stat
import sys
import tempfile
import threading
import time
import unittest
import urllib.request
from unittest import mock
from pathlib import Path

from support import environment

import unbrowse.start as start
from unbrowse import BadRequestError, NodeConnectionError, Unbrowse, UnbrowseNode
from unbrowse.local import DEFAULT_PORT

# The token is made of parts at runtime, as the node derives one; it is no real key.
TOKEN = "-".join(["stub", "agent", format(int(time.time()), "x")])

STUB = f"""#!{sys.executable}
import json, os, signal, sys, threading, time
from http.server import BaseHTTPRequestHandler, HTTPServer
home = os.environ["UNBROWSE_HOME"]
os.makedirs(home, exist_ok=True)
def log(what):
    with open(os.path.join(home, "stub.log"), "a") as f:
        f.write(what + "\\n")
if sys.argv[1:3] == ["agent", "token"]:
    # The first key exists once the node has been up a moment.
    if not os.path.exists(os.path.join(home, "key-made")):
        print("no live agent key yet", file=sys.stderr)
        sys.exit(3)
    print(os.environ["STUB_TOKEN"])
    sys.exit(0)
log("started " + os.environ.get("UNBROWSE_BROWSER", ""))
class H(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path.startswith("/v1/node/proof"):
            return self.send(200, {{"address": "0x1", "signature": "0x2", "agents": []}})
        if self.headers.get("authorization") != "Bearer " + os.environ["STUB_TOKEN"]:
            return self.send(401, {{"error": "unknown, revoked or expired agent key"}})
        if self.path == "/v1/whoami":
            return self.send(200, {{"agent": "agent", "address": "0xabc", "node": "stub", "browser": "missing", "browser_fetch": True}})
        self.send(404, {{"error": "no such route"}})
    def send(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
    def log_message(self, *a):
        pass
def stop(*a):
    log("stopped")
    os._exit(0)
signal.signal(signal.SIGTERM, stop)
server = HTTPServer(("127.0.0.1", int(os.environ["UNBROWSE_PORT"])), H)
threading.Timer(0.3, lambda: open(os.path.join(home, "key-made"), "w").write("1")).start()
server.serve_forever()
"""


def free_port() -> int:
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def answers(port: int) -> bool:
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/v1/node/proof?challenge=00", timeout=1):
            return True
    except OSError:
        return False


@unittest.skipIf(sys.platform == "win32", "the stub is a script with a shebang")
class StartTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.dir = Path(tempfile.mkdtemp(prefix="unbrowse-start-"))
        cls.program = cls.dir / "unbrowse-node"
        cls.program.write_text(STUB)
        cls.program.chmod(cls.program.stat().st_mode | stat.S_IXUSR)

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.dir, ignore_errors=True)

    def home(self, name: str) -> Path:
        h = self.dir / name
        shutil.rmtree(h, ignore_errors=True)
        return h

    def test_start_runs_the_node_with_no_browser_waits_reads_its_token_and_close_stops_it(self):
        port, h = free_port(), self.home("fresh")
        node = Unbrowse.start(program=self.program, home=h, port=port, env={"STUB_TOKEN": TOKEN, "UNBROWSE_BROWSER": str(self.dir / "nowhere")})
        self.assertEqual(node.base_url, f"http://127.0.0.1:{port}")
        self.assertEqual(node.whoami().node, "stub")
        caps = node.capabilities()
        self.assertEqual((caps.browser, caps.fetches_browser, caps.browser_option), ("missing", True, True))
        self.assertIn("nowhere", (h / "stub.log").read_text(), "the node got the environment it was given")
        node.close()
        self.assertFalse(answers(port), "close stopped the node it started")
        self.assertIn("stopped", (h / "stub.log").read_text())
        node.close()

    def test_start_uses_a_node_that_is_running_already_and_close_leaves_it(self):
        port, h = free_port(), self.home("running")
        first = Unbrowse.start(program=self.program, home=h, port=port, env={"STUB_TOKEN": TOKEN})
        with Unbrowse.start(program=self.program, home=h, port=port, env={"STUB_TOKEN": TOKEN}) as second:
            self.assertEqual(second.whoami().node, "stub")
        self.assertEqual((h / "stub.log").read_text().count("started"), 1, "only one node was started")
        self.assertTrue(answers(port), "a node the client didn't start keeps running")
        first.close()
        self.assertFalse(answers(port))

    def test_auto_start_starts_the_node_on_the_first_request(self):
        port, h = free_port(), self.home("auto")
        node = Unbrowse(auto_start={"program": self.program, "home": h, "port": port, "env": {"STUB_TOKEN": TOKEN}})
        self.assertFalse(answers(port), "nothing starts before a request")
        self.assertEqual(node.whoami().agent, "agent")
        node.close()
        self.assertFalse(answers(port))

    def test_with_no_node_running_and_no_node_program_start_says_how_to_get_one(self):
        with environment(UNBROWSE_BIN=str(self.dir / "no-such-folder")), self.assertRaises(NodeConnectionError) as c:
            Unbrowse.start(home=self.home("none"), port=free_port())
        self.assertIn("pip install unbrowse", c.exception.message)
        self.assertIn("UNBROWSE_BIN", c.exception.message)

    def test_a_node_named_by_its_port_gives_its_own_token_not_the_environments(self):
        port, h = free_port(), self.home("by-port")
        first = Unbrowse.start(program=self.program, home=h, port=port, env={"STUB_TOKEN": TOKEN})
        try:
            with environment(UNBROWSE_HOME=str(h), UNBROWSE_AGENT_TOKEN="another-nodes-token", STUB_TOKEN=TOKEN):
                again = start.ensure_node(program=self.program, port=port)
            self.assertEqual((again.url, again.token, again.started), (f"http://127.0.0.1:{port}", TOKEN, None))
        finally:
            first.close()

    def test_a_node_that_exits_before_it_answers_is_said_with_what_it_wrote(self):
        broken = self.dir / "broken-node"
        broken.write_text(f"#!{sys.executable}\nimport sys\nprint('settings written by a newer node', file=sys.stderr)\nsys.exit(1)\n")
        broken.chmod(broken.stat().st_mode | stat.S_IXUSR)
        with self.assertRaises(NodeConnectionError) as c:
            Unbrowse.start(program=broken, home=self.home("broken"), port=free_port(), ready_timeout=10)
        self.assertIn("newer node", c.exception.message)


class FindingTheNode(unittest.TestCase):
    """ensure_node's choices, with the probe and the launch stood in for, so no program runs."""

    def test_a_named_home_or_port_means_that_node_whatever_the_environment_says(self):
        with environment(UNBROWSE_NODE="http://elsewhere:1", UNBROWSE_PORT=None), tempfile.TemporaryDirectory() as home, mock.patch.object(start, "_node_answers", return_value=True):
            self.assertEqual(start.ensure_node(token="t").url, "http://elsewhere:1")
            self.assertEqual(start.ensure_node(port=7801, token="t").url, "http://127.0.0.1:7801")
            self.assertEqual(start.ensure_node(home=home, token="t").url, f"http://127.0.0.1:{DEFAULT_PORT}")
            self.assertEqual(start.ensure_node(home=home, port=7801, base_url="http://given:2/", token="t").url, "http://given:2")

    def test_a_started_node_gets_its_home_and_port_and_env_on_top(self):
        launched = {}

        def launch(program, env, output):
            launched.update(env)
            stub = mock.Mock(exited=False)
            return stub

        with tempfile.TemporaryDirectory() as d:
            program = Path(d, "unbrowse-node")
            program.write_text("")
            answers = iter([False, True])
            with environment(KEEP_ME="1", DROP_ME="1"), mock.patch.object(start, "_node_answers", lambda url: next(answers)), mock.patch.object(start, "_launch", launch):
                found = start.ensure_node(home=d, port=7801, program=program, token="t", env={"DROP_ME": None, "ADDED": "yes"})
        self.assertEqual((launched["UNBROWSE_HOME"], launched["UNBROWSE_PORT"], launched["KEEP_ME"], launched["ADDED"]), (d, "7801", "1", "yes"))
        self.assertNotIn("DROP_ME", launched)
        self.assertEqual((found.url, found.token), ("http://127.0.0.1:7801", "t"))

    def test_the_old_names_still_answer_and_say_what_to_use(self):
        with mock.patch.object(start, "_node_answers", return_value=True), self.assertWarns(DeprecationWarning):
            self.assertEqual(start.bring(port=7801, token="t").url, "http://127.0.0.1:7801")
        started = start.Started(mock.Mock(poll=mock.Mock(return_value=0), stdout=None), __import__("collections").deque(["up"]))
        with self.assertWarns(DeprecationWarning):
            self.assertEqual(started.said(), "up")
        started.stop()

    def test_something_on_the_port_that_isnt_http_reads_as_no_node(self):
        listener = socket.socket()
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)

        def answer_garbage():
            conn, _ = listener.accept()
            conn.recv(1024)
            conn.sendall(b"NOT HTTP\r\n\r\n")
            conn.close()

        threading.Thread(target=answer_garbage, daemon=True).start()
        try:
            self.assertFalse(start._node_answers(f"http://127.0.0.1:{listener.getsockname()[1]}"))
        finally:
            listener.close()

    def test_a_node_program_that_cant_run_is_said_as_unreachable(self):
        with tempfile.TemporaryDirectory() as d:
            program = Path(d, "unbrowse-node")
            program.write_text("")
            with mock.patch.object(start, "_node_answers", return_value=False), mock.patch("subprocess.Popen", side_effect=PermissionError(13, "Permission denied")):
                with self.assertRaisesRegex(NodeConnectionError, "can't run .*Permission denied"):
                    start.ensure_node(home=d, port=7801, program=program, token="t")

    def test_start_takes_exactly_the_options_ensure_node_does_and_the_clients_own(self):
        import inspect

        taken = [p for p in inspect.signature(UnbrowseNode.start).parameters if p != "cls"]
        self.assertEqual(taken, [*start.START_OPTIONS, "timeout", "session"])

    def test_an_auto_start_option_start_doesnt_take_is_refused_when_the_client_is_made(self):
        with self.assertRaisesRegex(TypeError, "prt"):
            UnbrowseNode(auto_start={"prt": 7801})


class AutoStart(unittest.TestCase):
    def test_requests_from_several_threads_start_one_node(self):
        started = []
        nowhere = f"http://127.0.0.1:{free_port()}"

        def slow_start(**opts):
            started.append(opts)
            time.sleep(0.2)
            # A node address nothing answers at: each request then fails as unreachable, after the one start.
            return start.FoundNode(nowhere, "tok", None)

        node = UnbrowseNode(auto_start={"port": free_port()}, timeout=2)

        def ask():
            try:
                node.whoami()
            except NodeConnectionError:
                pass

        with mock.patch("unbrowse.client.ensure_node", slow_start):
            threads = [threading.Thread(target=ask) for _ in range(4)]
            for t in threads:
                t.start()
            for t in threads:
                t.join()
        self.assertEqual(len(started), 1)
        self.assertEqual(node.base_url, nowhere)

    def test_a_start_that_fails_is_tried_again_on_the_next_request(self):
        calls = []

        def failing(**opts):
            calls.append(opts)
            raise BadRequestError("no", 0, "bad_request")

        nowhere = f"http://127.0.0.1:{free_port()}"
        node = UnbrowseNode(auto_start=True, token="t", base_url=nowhere)
        with mock.patch("unbrowse.client.ensure_node", failing):
            for _ in range(2):
                with self.assertRaises(BadRequestError):
                    node.whoami()
        self.assertEqual(calls, [{"base_url": nowhere, "token": "t"}] * 2)


if __name__ == "__main__":
    unittest.main()
