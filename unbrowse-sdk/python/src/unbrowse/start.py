"""The node on this machine, started for a client when none is running (``Unbrowse.start``, ``auto_start``). The same as
the TypeScript package's ``start``. The node needs no browser for this: it serves search, calls and whoami without one,
and fetches its browser only when a goal needs it (or never, when its owner says so)."""

from __future__ import annotations

import atexit
import os
import subprocess  # nosec B404 - starting the package's own node program is this module's job
import threading
import time
import urllib.error
import urllib.request
from collections import deque
from pathlib import Path
from typing import IO, Any, Deque, Dict, Literal, Mapping, NamedTuple, Optional, Union

from ._deprecated import deprecated
from ._http import node_url
from .errors import error_for, no_token
from .local import loopback, node_address, node_home, node_port
from .programs import node_program

Output = Literal["ignore", "inherit"]
"""Where a started node's output goes: kept for an error that needs it (``ignore``), or to this process's own."""

# How long one readiness probe waits, how often the node is asked whether it's up, and whether it has an agent key yet.
_PROBE_TIMEOUT = 2
_READY_POLL = 0.25
_TOKEN_POLL = 0.5
# ``unbrowse-node agent token`` reads a file and answers: one that takes longer than this is stuck.
_TOKEN_TIMEOUT = 30
# How long a node asked to stop has before it's killed.
_STOP_GRACE = 10
# ``unbrowse-node agent token``'s exit code while the node has made no agent key yet.
_NO_KEY_YET = 3
# How many of its last lines a node that failed to come up shows, of the ones kept.
_KEPT_LINES = 20
_SHOWN_LINES = 8


def _node_answers(base_url: str) -> bool:
    """Whether anything answers HTTP at ``base_url``."""
    try:
        # The address went through node_url, which takes http(s) only.
        with urllib.request.urlopen(f"{base_url}/v1/node/proof?challenge={'00' * 32}", timeout=_PROBE_TIMEOUT):  # nosec B310
            return True
    except urllib.error.HTTPError:
        return True
    except (urllib.error.URLError, OSError):
        return False


class Started:
    """A node this started, which ``stop`` ends."""

    def __init__(self, proc: "subprocess.Popen[bytes]", output: Deque[str]):
        self._proc = proc
        self._output = output
        atexit.register(self._at_exit)

    @property
    def exited(self) -> bool:
        return self._proc.poll() is not None

    def recent_output(self) -> str:
        """The last lines the node wrote (none when its output went to this process's own)."""
        return "\n".join(list(self._output)[-_SHOWN_LINES:])

    def said(self) -> str:
        """Deprecated: ``recent_output``, under the name it had before."""
        deprecated("Started.said()", "call recent_output()")
        return self.recent_output()

    def _at_exit(self) -> None:
        # A script that ends without close() doesn't leave the node it started running.
        if not self.exited:
            self._proc.kill()

    def stop(self) -> None:
        atexit.unregister(self._at_exit)
        if not self.exited:
            self._proc.terminate()
            try:
                self._proc.wait(timeout=_STOP_GRACE)
            except subprocess.TimeoutExpired:
                self._proc.kill()
                self._proc.wait()
        if self._proc.stdout is not None:
            self._proc.stdout.close()


def _pump_output(stream: IO[bytes], into: Deque[str]) -> None:
    """Keeps the node's last lines of output, so a node that fails to come up can say why."""
    for line in iter(stream.readline, b""):
        text = line.decode("utf-8", "replace").strip()
        if text:
            into.append(text)


def _launch(program: Path, env: Mapping[str, str], output: Output) -> Started:
    """Starts the node, which runs until it's stopped: nothing here times it out."""
    kept: Deque[str] = deque(maxlen=_KEPT_LINES)
    if output == "inherit":
        proc = subprocess.Popen([str(program)], env=dict(env), stdin=subprocess.DEVNULL)  # nosec B603 - the package's own node program
        return Started(proc, kept)
    proc = subprocess.Popen([str(program)], env=dict(env), stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)  # nosec B603
    if proc.stdout is not None:
        threading.Thread(target=_pump_output, args=(proc.stdout, kept), daemon=True).start()
    return Started(proc, kept)


def _agent_token(program: Path, env: Mapping[str, str], deadline: float) -> str:
    """Runs ``unbrowse-node agent token`` until the node has made its first agent key, and answers its token."""
    while True:
        try:
            r = subprocess.run([str(program), "agent", "token"], env=dict(env), capture_output=True, text=True, timeout=_TOKEN_TIMEOUT)  # nosec B603
        except subprocess.TimeoutExpired:
            raise error_for(f"couldn't get an agent token from the node: unbrowse-node agent token didn't answer within {_TOKEN_TIMEOUT} s", 401, "unauthorized") from None
        token = r.stdout.strip()
        if r.returncode == 0 and token:
            return token
        # The node makes its first agent key once its key is open.
        if r.returncode != _NO_KEY_YET or time.monotonic() > deadline:
            why = r.stderr.strip() or f"unbrowse-node agent token exited {r.returncode}"
            raise error_for(f"couldn't get an agent token from the node: {why}", 401, "unauthorized")
        time.sleep(_TOKEN_POLL)


class FoundNode(NamedTuple):
    """The node a client talks to (``ensure_node``): its address, a token for it, and the process to stop when this
    started it. Unpacks as ``url, token, started``."""

    url: str
    token: str
    started: Optional[Started]


def _node_url(home: Union[str, Path, None], port: Optional[int], base_url: Optional[str], node_dir: Path) -> str:
    if base_url:
        return node_url(base_url)
    # A home or port named here means that node, whatever UNBROWSE_NODE says; else the address every client uses.
    if home or port:
        return node_url(loopback(port or node_port(node_dir)))
    return node_url(node_address(node_dir))


def _node_env(node_dir: Path, port: Optional[int], env: Optional[Mapping[str, Optional[str]]]) -> Dict[str, str]:
    """This process's environment for the node, with its home and port, and ``env`` on top (None takes a name out)."""
    out: Dict[str, str] = {**os.environ, "UNBROWSE_HOME": str(node_dir), **({"UNBROWSE_PORT": str(port)} if port else {})}
    for k, v in (env or {}).items():
        if v is None:
            out.pop(k, None)
        else:
            out[k] = v
    return out


def _start_and_wait(url: str, found: Optional[Path], node_env: Mapping[str, str], output: Output, deadline: float) -> Started:
    """Starts the node and waits until it answers at ``url``; a node that exits or doesn't answer in time is stopped and
    said, with its last lines."""
    if found is None:
        raise error_for(
            f"no node answers at {url}, and there's no unbrowse-node here to start: install Unbrowse (pip install unbrowse on a "
            "supported machine, or npm install -g unbrowse), or set UNBROWSE_BIN to the folder that holds unbrowse-node",
            0,
            "unreachable",
        )
    started = _launch(found, node_env, output)
    while not _node_answers(url):
        if started.exited or time.monotonic() > deadline:
            started.stop()
            why = started.recent_output()
            raise error_for(f"the node at {found} didn't come up at {url}" + (f":\n{why}" if why else ""), 0, "unreachable")
        time.sleep(_READY_POLL)
    return started


def _token_for(token: Optional[str], own: bool, found: Optional[Path], node_env: Mapping[str, str], deadline: float) -> str:
    """The token to use: the one given, else the environment's for a node this didn't start or name, else one read from
    the node program."""
    # A node this started, or one named here by its home or port, gives its own token: a token in the environment may
    # be another node's.
    tok = token or (None if own else os.environ.get("UNBROWSE_AGENT_TOKEN"))
    if tok:
        return tok
    if found is None:
        raise no_token()
    return _agent_token(found, node_env, deadline)


def ensure_node(
    home: Union[str, Path, None] = None,
    port: Optional[int] = None,
    program: Union[str, Path, None] = None,
    token: Optional[str] = None,
    base_url: Optional[str] = None,
    ready_timeout: float = 60.0,
    env: Optional[Mapping[str, Optional[str]]] = None,
    output: Output = "ignore",
) -> FoundNode:
    """Finds the node a client talks to, starting one when none answers: its address, a token for it, and the process
    to stop when this started it. The options are ``Unbrowse.start``'s; ``START_OPTIONS`` names them."""
    node_dir = Path(home) if home else node_home()
    url = _node_url(home, port, base_url, node_dir)
    deadline = time.monotonic() + ready_timeout
    found = node_program(program)
    node_env = _node_env(node_dir, port, env)
    started = None if _node_answers(url) else _start_and_wait(url, found, node_env, output, deadline)
    try:
        tok = _token_for(token, started is not None or home is not None or port is not None, found, node_env, deadline)
    except Exception:
        if started is not None:
            started.stop()
        raise
    return FoundNode(url, tok, started)


START_OPTIONS = ("home", "port", "program", "token", "base_url", "ready_timeout", "env", "output")
"""The options ``ensure_node`` takes, as ``Unbrowse.start`` and ``auto_start`` pass them."""


def bring(**options: Any) -> FoundNode:
    """Deprecated: ``ensure_node``, under the name it had before."""
    deprecated("unbrowse.start.bring()", "call ensure_node()")
    return ensure_node(**options)


__all__ = ["ensure_node", "FoundNode", "START_OPTIONS", "Started", "bring"]
