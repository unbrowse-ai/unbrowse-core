"""The node on this machine, started for a client when none is running (``Unbrowse.start``, ``auto_start``). The same as
the TypeScript package's ``start``. The node needs no browser for this: it serves search, calls and whoami without one,
and fetches its browser only when a goal needs it (or never, when its owner says so)."""

from __future__ import annotations

import atexit
import os
import subprocess
import threading
import time
import urllib.error
import urllib.request
from collections import deque
from pathlib import Path
from typing import Deque, Dict, Mapping, Optional, Tuple, Union

from ._http import error_for, no_agent_token
from ._programs import make_runnable, node_program
from .local import node_home, node_port


def _node_answers(base_url: str) -> bool:
    """Whether anything answers HTTP at ``base_url``."""
    try:
        with urllib.request.urlopen(f"{base_url}/v1/node/proof?challenge={'00' * 32}", timeout=2):
            return True
    except urllib.error.HTTPError:
        return True
    except (urllib.error.URLError, OSError):
        return False


class Started:
    """A node this started, which ``stop`` ends."""

    def __init__(self, proc: subprocess.Popen, wrote: Deque[str], reader: Optional[threading.Thread] = None):
        self._proc = proc
        self._wrote = wrote
        self._reader = reader
        atexit.register(self._at_exit)

    @property
    def exited(self) -> bool:
        return self._proc.poll() is not None

    def last_lines(self) -> str:
        """The last lines the node wrote, for an error that says why it didn't come up."""
        return "\n".join(list(self._wrote)[-8:])

    def _at_exit(self) -> None:
        # A script that ends without close() doesn't leave the node it started running.
        if not self.exited:
            self._proc.kill()

    def stop(self) -> None:
        atexit.unregister(self._at_exit)
        if not self.exited:
            self._proc.terminate()
            try:
                self._proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self._proc.kill()
                self._proc.wait()
        # The reader reaches the end of what the node wrote before its pipe is closed under it.
        if self._reader is not None:
            self._reader.join(timeout=2)
        if self._proc.stdout is not None:
            self._proc.stdout.close()


def _launch(program: Path, env: Mapping[str, str], output: str) -> Started:
    """Starts ``program`` with no window, keeping the last lines it writes unless its output is ``inherit``."""
    wrote: Deque[str] = deque(maxlen=20)
    if output == "inherit":
        proc = subprocess.Popen([str(program)], env=dict(env), stdin=subprocess.DEVNULL)
        return Started(proc, wrote)
    proc = subprocess.Popen([str(program)], env=dict(env), stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    out = proc.stdout

    def read_lines() -> None:
        for line in iter(out.readline, b""):
            text = line.decode("utf-8", "replace").strip()
            if text:
                wrote.append(text)

    reader = threading.Thread(target=read_lines, daemon=True)
    reader.start()
    return Started(proc, wrote, reader)


def _agent_token(program: Path, env: Mapping[str, str], deadline: float) -> str:
    """Runs ``unbrowse-node agent token`` until the node has made its first agent key, and answers its token."""
    while True:
        try:
            r = subprocess.run([str(program), "agent", "token"], env=dict(env), capture_output=True, text=True, timeout=max(1.0, deadline - time.monotonic()))
        except subprocess.TimeoutExpired:
            raise error_for("couldn't get an agent token from the node: unbrowse-node agent token didn't answer in time", 401, "unauthorized") from None
        token = r.stdout.strip()
        if r.returncode == 0 and token:
            return token
        # 3: no agent key yet; the node makes its first once its key is open.
        if r.returncode != 3 or time.monotonic() > deadline:
            raise error_for(f"couldn't get an agent token from the node: {r.stderr.strip() or f'unbrowse-node agent token exited {r.returncode}'}", 401, "unauthorized")
        time.sleep(0.5)


def find_or_start(
    home: Union[str, Path, None] = None,
    port: Optional[int] = None,
    program: Union[str, Path, None] = None,
    token: Optional[str] = None,
    base_url: Optional[str] = None,
    ready_timeout: float = 60.0,
    env: Optional[Mapping[str, Optional[str]]] = None,
    output: str = "ignore",
) -> Tuple[str, str, Optional[Started]]:
    """Finds the node a client talks to, starting one when none answers: its address, a token for it, and the process
    to stop when this started it."""
    node_dir = Path(home) if home else node_home()
    p = port or node_port(node_dir)
    # A home or port named here is the node to use; else the environment's address, else this machine's on its port.
    named = base_url or (None if home or port else os.environ.get("UNBROWSE_NODE"))
    url = (named or f"http://127.0.0.1:{p}").rstrip("/")
    deadline = time.monotonic() + ready_timeout
    found = node_program(program)
    node_env: Dict[str, str] = {**os.environ, "UNBROWSE_HOME": str(node_dir), **({"UNBROWSE_PORT": str(port)} if port else {})}
    for k, v in (env or {}).items():
        if v is None:
            node_env.pop(k, None)
        else:
            node_env[k] = v
    started: Optional[Started] = None
    if not _node_answers(url):
        if found is None and program is not None:
            raise error_for(f"no node answers at {url}, and there's no node program at {program} to start", 0, "unreachable")
        if found is None:
            raise error_for(
                f"no node answers at {url}, and there's no unbrowse-node here to start: install Unbrowse (pip install unbrowse on a "
                "supported machine, or npm install -g unbrowse), or set UNBROWSE_BIN to the folder that holds unbrowse-node",
                0,
                "unreachable",
            )
        # A wheel may be unpacked without the programs' mode, as the command finds them too.
        make_runnable(found.parent, [found.name[: -len(".exe")] if found.name.endswith(".exe") else found.name])
        try:
            started = _launch(found, node_env, output)
        except OSError as e:
            raise error_for(f"couldn't run the node at {found} ({e.strerror or e})", 0, "unreachable") from None
        while not _node_answers(url):
            gone = started.exited
            if gone and _node_answers(url):
                break
            if gone or time.monotonic() > deadline:
                started.stop()
                why = started.last_lines()
                raise error_for(f"the node at {found} didn't come up at {url}" + (f":\n{why}" if why else ""), 0, "unreachable")
            time.sleep(0.25)
        # Two starters: this one's node lost the port and exited, and what answers is the other's, not this one's to stop.
        if started.exited:
            started.stop()
            started = None
    # A node this started, or one in a home named here, gives its own token: a token in the environment may be another node's.
    own = started is not None or home is not None
    tok: Optional[str] = token or (None if own else os.environ.get("UNBROWSE_AGENT_TOKEN"))
    if not tok and found is not None:
        try:
            tok = _agent_token(found, node_env, deadline)
        except Exception:
            if started is not None:
                started.stop()
            raise
    if not tok:
        raise no_agent_token()
    return url, tok, started


# The name it had before; kept for code that imported it.
bring = find_or_start

__all__ = ["find_or_start", "bring", "node_program", "Started"]
