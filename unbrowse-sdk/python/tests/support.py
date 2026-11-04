"""What the tests share: the package's own source on the path (so they test this tree, not an installed copy), the
node's agent-api.json, and a fake node over HTTP that records every request that reaches it.

Each test module imports this first."""

import json
import os
import socket
import sys
import threading
import unittest
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from typing import Any, Dict, Iterator, List, Optional, Tuple, Type
from urllib.parse import urlparse

SRC = Path(__file__).resolve().parent.parent / "src"
if str(SRC) not in sys.path:
    sys.path.insert(0, str(SRC))

# The node writes agent-api.json beside the SDKs in the monorepo; a copy of the SDK without it can't check against it.
MANIFEST = Path(__file__).resolve().parents[3] / "unbrowse-node" / "agent-api.json"


def manifest() -> Dict[str, Any]:
    """The node's agent-api.json; a test that needs it is skipped, saying why, when this SDK sits outside the monorepo."""
    if not MANIFEST.exists():
        raise unittest.SkipTest(f"needs the node's manifest at {MANIFEST}: run the tests from the unbrowse-core monorepo")
    return json.loads(MANIFEST.read_text())


def closed_port() -> int:
    """A port on 127.0.0.1 nothing listens on: one just bound and let go."""
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


@contextmanager
def environment(**names: Optional[str]) -> Iterator[None]:
    """The process's environment with ``names`` set (None takes one out), put back as it was afterwards."""
    old = {k: os.environ.get(k) for k in names}
    try:
        for k, v in names.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
        yield
    finally:
        for k, v in old.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v


class Recording(BaseHTTPRequestHandler):
    """A handler that records each request on its server's ``fake`` before ``handle_request`` answers it."""

    fake: "FakeServer"

    def _handle(self) -> None:
        u = urlparse(self.path)
        n = int(self.headers.get("content-length") or 0)
        body = json.loads(self.rfile.read(n)) if n else None
        headers = {k.lower(): v for k, v in self.headers.items()}
        self.fake.seen.append({"method": self.command, "url": self.path, "headers": headers, "body": body})
        self.handle_request(u, headers, body)

    def handle_request(self, url: Any, headers: Dict[str, str], body: Any) -> None:
        raise NotImplementedError

    def reply(self, status: int, out: Any) -> None:
        data = json.dumps(out).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_POST = _handle

    def log_message(self, *args: Any) -> None:
        pass


class FakeServer:
    """A server on a free port of 127.0.0.1, answering with ``handler``; ``seen`` holds every request, oldest first."""

    def __init__(self, handler: Type[Recording]):
        self.seen: List[Dict[str, Any]] = []
        bound = type(handler.__name__, (handler,), {"fake": self})
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), bound)
        self.base = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def last(self) -> Dict[str, Any]:
        return self.seen[-1]

    def since(self, count: int) -> List[Dict[str, Any]]:
        """The requests after the first ``count``."""
        return self.seen[count:]

    def close(self) -> None:
        self.server.shutdown()
        self.server.server_close()


Answer = Tuple[int, Any]
