"""The one way both clients reach the node: a request over HTTP, its answer as JSON, and a failure as the
``UnbrowseError`` its status names. The same as the TypeScript package's ``http.ts``."""

from __future__ import annotations

import json
import socket
import urllib.error
import urllib.request
from typing import Any, Dict, NoReturn, Optional

from .errors import CLASSES, CODES, error_for
from .local import loopback

DEFAULT_NODE = loopback()

# do may walk a page, and a call may heal by walking it again: both can take minutes. The owner's calls can too.
DEFAULT_TIMEOUT = 330.0

_SCHEMES = ("http://", "https://")


def node_url(base_url: str) -> str:
    """``base_url`` as the clients keep it, without a trailing slash. Only an http(s) address is a node's: urllib would
    also open ``file:`` and other schemes, so anything else raises ``ValueError`` before a request is made."""
    url = base_url.rstrip("/")
    if not url.lower().startswith(_SCHEMES):
        raise ValueError(f"the node's address is an http:// or https:// URL, not {base_url!r}")
    return url


def parse_json(text: str) -> Any:
    """The text as JSON; None when it's empty or isn't JSON."""
    try:
        return json.loads(text) if text else None
    except ValueError:
        return None


def _refused(e: urllib.error.HTTPError) -> NoReturn:
    """Raises the node's refusal as the error its code (or else its status) names, with the node's reason."""
    text = e.read().decode("utf-8", "replace")
    parsed = parse_json(text)
    said = parsed if isinstance(parsed, dict) else {}
    why = said.get("error") if isinstance(said.get("error"), str) else (text or e.reason)
    # A code the node names (``browser_missing``) says more than the status; a node from before codes names none.
    named = said.get("code")
    code = named if isinstance(named, str) and named in CLASSES else CODES.get(e.code, f"http_{e.code}")
    raise error_for(str(why), e.code, code, parsed if parsed is not None else text) from None


def _unreachable(base_url: str, why: object) -> NoReturn:
    raise error_for(f"couldn't reach the node at {base_url}: is the Unbrowse app running? ({why})", 0, "unreachable") from None


def _timed_out(timeout: Optional[float]) -> NoReturn:
    raise error_for(f"the node didn't answer within {timeout} s", 0, "timeout") from None


def send(base_url: str, token: Optional[str], method: str, path: str, body: Optional[Dict[str, Any]], timeout: Optional[float], raw: bool = False) -> Any:
    """One request to the node: the answer as JSON, or with ``raw`` the open response itself (a stream, a picture),
    which the caller closes. Without a token it goes unsigned, for a proxy in front of the node that signs it."""
    headers = {"authorization": f"Bearer {token}"} if token else {}
    data = None
    if body is not None:
        headers["content-type"] = "application/json"
        data = json.dumps(body).encode()
    req = urllib.request.Request(f"{node_url(base_url)}{path}", data=data, headers=headers, method=method)
    try:
        # The address was checked to be http(s) just above (node_url).
        res = urllib.request.urlopen(req, timeout=timeout)  # nosec B310
        if raw:
            return res
        with res:
            text = res.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        _refused(e)
    except urllib.error.URLError as e:
        if isinstance(e.reason, (socket.timeout, TimeoutError)):
            _timed_out(timeout)
        _unreachable(base_url, e.reason)
    except (socket.timeout, TimeoutError):
        _timed_out(timeout)
    except ConnectionError as e:
        _unreachable(base_url, e)
    return parse_json(text)


__all__ = ["DEFAULT_NODE", "DEFAULT_TIMEOUT", "node_url", "parse_json", "send"]
