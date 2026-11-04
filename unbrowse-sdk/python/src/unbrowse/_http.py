"""The one way both clients reach the node: a request over HTTP, its answer as JSON, and a failure as the
``UnbrowseError`` its status names. The same as the TypeScript package's ``http.ts``."""

from __future__ import annotations

import http.client
import json
import socket
import urllib.error
import urllib.parse
import urllib.request
import warnings
from contextlib import contextmanager
from typing import Any, Dict, Iterable, Iterator, List, Literal, Optional, Tuple, overload

from .errors import CLASSES, CODES, UnbrowseError, error_for
from .local import DEFAULT_NODE

# do may walk a page, and a call may heal by walking it again: both can take minutes. The owner's calls can too.
DEFAULT_TIMEOUT = 330.0

_SCHEMES = ("http://", "https://")
_THIS_MACHINE = ("127.0.0.1", "::1", "localhost")


def node_url(base_url: str) -> str:
    """``base_url`` as the clients keep it, without a trailing slash. Only an http(s) address is a node's: urllib would
    also open ``file:`` and other schemes, so anything else raises ``ValueError`` before a request is made."""
    url = base_url.rstrip("/")
    if not url.lower().startswith(_SCHEMES):
        raise ValueError(f"the node's address is an http:// or https:// URL, not {base_url!r}")
    return url


def warn_if_cleartext(base_url: str, token: Optional[str]) -> None:
    """Warns when a token would cross the network unencrypted: plain http to a host that isn't this machine. A node on
    this machine is the usual case, and a node elsewhere should sit behind https."""
    parts = urllib.parse.urlsplit(base_url)
    if token and parts.scheme == "http" and parts.hostname not in _THIS_MACHINE:
        warnings.warn(f"the token goes to {parts.hostname} over plain http, so anyone on the way can read it: use https for a node on another machine", UserWarning, stacklevel=3)


def parse_json(text: str) -> Any:
    """The text as JSON; None when it's empty or isn't JSON."""
    try:
        return json.loads(text) if text else None
    except ValueError:
        return None


def _refusal(e: urllib.error.HTTPError) -> UnbrowseError:
    """The node's refusal as the error its code (or else its status) names, with the node's reason."""
    text = e.read().decode("utf-8", "replace")
    parsed = parse_json(text)
    said = parsed if isinstance(parsed, dict) else {}
    why = said.get("error") if isinstance(said.get("error"), str) else (text or e.reason)
    # A code the node names (``browser_missing``) says more than the status; a node from before codes names none.
    named = said.get("code")
    code = named if isinstance(named, str) and named in CLASSES else CODES.get(e.code, f"http_{e.code}")
    return error_for(str(why), e.code, code, parsed if parsed is not None else text)


def _unreachable(base_url: str, why: object) -> UnbrowseError:
    return error_for(f"couldn't reach the node at {base_url}: is the Unbrowse app running? ({why})", 0, "unreachable")


def _timed_out(timeout: Optional[float]) -> UnbrowseError:
    return error_for(f"the node didn't answer within {timeout} s", 0, "timeout")


@contextmanager
def node_failures(base_url: str, timeout: Optional[float]) -> Iterator[None]:
    """Turns what can go wrong talking to the node into its ``UnbrowseError``: a refusal by the error its status names,
    no answer in time as ``timeout``, and a connection that fails or breaks off (refused, reset, a malformed or cut-off
    answer) as ``unreachable``. ``send`` runs inside it, and so does reading a raw answer (a picture, a stream)."""
    try:
        yield
    except urllib.error.HTTPError as e:
        raise _refusal(e) from None
    except urllib.error.URLError as e:
        if isinstance(e.reason, (socket.timeout, TimeoutError)):
            raise _timed_out(timeout) from None
        raise _unreachable(base_url, e.reason) from None
    except (socket.timeout, TimeoutError):
        raise _timed_out(timeout) from None
    except (ConnectionError, http.client.HTTPException) as e:
        raise _unreachable(base_url, e) from None


@overload
def send(base_url: str, token: Optional[str], method: str, path: str, body: Optional[Dict[str, Any]], timeout: Optional[float], raw: Literal[False] = ...) -> Any: ...


@overload
def send(base_url: str, token: Optional[str], method: str, path: str, body: Optional[Dict[str, Any]], timeout: Optional[float], raw: Literal[True]) -> http.client.HTTPResponse: ...


def send(base_url: str, token: Optional[str], method: str, path: str, body: Optional[Dict[str, Any]], timeout: Optional[float], raw: bool = False) -> Any:
    """One request to the node: the answer as JSON (None for an empty answer or JSON's null), or with ``raw`` the open
    response itself (a stream, a picture), which the caller reads inside ``node_failures`` and closes. An answer that
    isn't JSON raises ``UnbrowseError`` (``bad_gateway``).

    Without a token it goes unsigned. Only the owner's client sends that, for a proxy in front of the node that signs
    it; the agent client refuses first (``errors.no_token``), since an agent key is always its own."""
    headers = {"authorization": f"Bearer {token}"} if token else {}
    data = None
    if body is not None:
        headers["content-type"] = "application/json"
        data = json.dumps(body).encode()
    req = urllib.request.Request(f"{node_url(base_url)}{path}", data=data, headers=headers, method=method)
    with node_failures(base_url, timeout):
        # The address was checked to be http(s) just above (node_url).
        res = urllib.request.urlopen(req, timeout=timeout)  # nosec B310
        if raw:
            return res
        with res:
            text = res.read().decode("utf-8", "replace")
    if not text.strip():
        return None
    try:
        return json.loads(text)
    except ValueError:
        raise error_for(f"the node answered {method} {path} with something that isn't JSON: {text[:200]!r}", 0, "bad_gateway", text) from None


def sse_events(lines: Iterable[bytes]) -> Iterator[Tuple[str, Any]]:
    """Server-sent events as ``(name, payload)`` pairs, from the lines of the stream: the payload parsed as JSON, or
    the text when it isn't JSON. An event with no name is ``message``; comment lines are passed over."""
    name = "message"
    data: List[str] = []
    for raw in lines:
        line = raw.decode("utf-8", "replace").rstrip("\r\n")
        if not line:
            if data:
                text = "\n".join(data)
                parsed = parse_json(text)
                yield name, parsed if parsed is not None or text == "null" else text
            name, data = "message", []
            continue
        if line.startswith(":"):
            continue
        field, _, value = line.partition(":")
        value = value[1:] if value.startswith(" ") else value
        if field == "event":
            name = value
        elif field == "data":
            data.append(value)


__all__ = ["DEFAULT_NODE", "DEFAULT_TIMEOUT", "node_url", "warn_if_cleartext", "node_failures", "parse_json", "send", "sse_events"]
