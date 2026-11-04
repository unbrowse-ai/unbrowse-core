"""Where the node on this machine keeps what its owner reads: its directory, the owner's token and its port, and the
address it answers at. The same as the TypeScript package's ``unbrowse/local``."""

from __future__ import annotations

import json
import os
from pathlib import Path
from typing import Optional, Union

DEFAULT_PORT = 7788
"""The port a node answers on when neither ``UNBROWSE_PORT`` nor its settings name another."""

_LAST_PORT = 65535


def loopback(port: int = DEFAULT_PORT) -> str:
    """The address of a node on this machine at ``port``."""
    return f"http://127.0.0.1:{port}"


DEFAULT_NODE = loopback()
"""The address of a node on this machine at the default port. A fixed fallback, not this machine's node: that is
``node_address()``, which reads ``UNBROWSE_NODE``, ``UNBROWSE_PORT`` and the node's settings each time."""


def node_home() -> Path:
    """The node's own directory: ``UNBROWSE_HOME``, else ``~/.unbrowse``."""
    return Path(os.environ.get("UNBROWSE_HOME") or Path.home() / ".unbrowse")


def owner_token(home: Union[str, Path, None] = None) -> Optional[str]:
    """The owner's token, read fresh: the node writes a new one (mode 0600) every time it starts, so a token read once
    goes stale on the next restart. None when the node has never run here."""
    try:
        return (Path(home or node_home()) / "owner.token").read_text().strip() or None
    except OSError:
        return None


def _is_port(value: object) -> bool:
    # A bool is an int to Python, never a port.
    return isinstance(value, int) and not isinstance(value, bool) and 0 < value <= _LAST_PORT


def node_port(home: Union[str, Path, None] = None) -> int:
    """The node's port: ``UNBROWSE_PORT``, else ``api_port`` in its settings, else 7788. A value that isn't a port
    (not a number, 0, past 65535) is passed over for the next."""
    named = os.environ.get("UNBROWSE_PORT", "")
    if named.isdigit() and _is_port(int(named)):
        return int(named)
    try:
        port = json.loads((Path(home or node_home()) / "settings.json").read_text()).get("api_port")
    except (OSError, ValueError, AttributeError):
        return DEFAULT_PORT
    return port if _is_port(port) else DEFAULT_PORT


def node_address(home: Union[str, Path, None] = None) -> str:
    """The node's address on this machine: ``UNBROWSE_NODE``, else 127.0.0.1 on its port."""
    return os.environ.get("UNBROWSE_NODE") or loopback(node_port(home))


__all__ = ["DEFAULT_PORT", "DEFAULT_NODE", "loopback", "node_home", "owner_token", "node_port", "node_address"]
