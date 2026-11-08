"""How a client talks to the node: one request, answered as JSON, and the errors a failed one raises. Both clients,
the agent's (``client.py``) and the owner's (``owner.py``), send through here. The same as the TypeScript package's
``http.ts``."""

from __future__ import annotations

import json
import socket
import urllib.error
import urllib.request
from typing import Any, Dict, List, Optional

from . import _generated as wire

DEFAULT_NODE = f"http://127.0.0.1:{wire.DEFAULT_PORT}"

# do may walk a page, and a call may heal by walking it again: both can take minutes.
DEFAULT_TIMEOUT = float(wire.CALL_WAIT_SECS)

# Each status the node answers with, as its code: the first ``ERRORS`` names for it (422 is ``unprocessable`` unless the
# body names ``browser_missing``).
CODES: Dict[int, str] = {}
for code_, status_, _class, _means in wire.ERRORS:
    if status_ > 0:
        CODES.setdefault(status_, code_)


class UnbrowseError(Exception):
    """Why a request failed. ``code`` is read from the HTTP status, since the node answers ``{"error": "<why>"}``, or
    from the code its body names. Each code, its status, its class and what it means are the node's: ``ERRORS``
    (``unbrowse._generated``, from agent-api.json).
    """

    def __init__(self, message: str, status: int, code: str, body: Any = None):
        super().__init__(message)
        self.message = message
        self.status = status
        self.code = code
        self.body = body


# One class per way a request fails, all ``UnbrowseError`` s, so a caller catches what it can handle and lets the rest
# through: ``except AuthenticationError: ...``. ``code`` and ``status`` are the same as before. The connection errors
# carry ``Node`` in their names so they don't hide Python's own ``ConnectionError`` and ``TimeoutError``.


class BadRequestError(UnbrowseError):
    """400: a call the node couldn't run with these inputs."""


class AuthenticationError(UnbrowseError):
    """401: no token, or a key that is unknown, revoked or expired."""


class PaymentRequiredError(UnbrowseError):
    """402: a paid route this key isn't authorised for, past its cap, or over the owner's per-fetch maximum."""


class PermissionDeniedError(UnbrowseError):
    """403: the owner declined, or turned learning off, or excluded the site."""


class NotFoundError(UnbrowseError):
    """404: no such route; or nothing does the goal yet and no ``url`` was given."""


class ConflictError(UnbrowseError):
    """409: routes on more than one site do the goal: give ``url`` to say which."""


class UnprocessableEntityError(UnbrowseError):
    """422: the browser or the learner couldn't do it; the message says why."""


class BrowserMissingError(UnprocessableEntityError):
    """422 with the node's code ``browser_missing``: what was asked needs the node's browser (to learn a page, or to
    drive one by hand), and the node lacks it or the call said ``browser="never"``. Everything else works without it:
    search, calls of routes the node holds or fetches, whoami. ``install`` says how to get it (``unbrowse browser
    install``); ``fetches`` is whether the node fetches it by itself when a goal needs it. Also an
    ``UnprocessableEntityError``, which is what code written before the browser was optional catches."""

    def _field(self, name: str) -> Any:
        return self.body.get(name) if isinstance(self.body, dict) else None

    @property
    def browser(self) -> str:
        """The browser as the node saw it: ``missing``, ``installing`` (fetching it now: try again in a minute) or
        ``present``."""
        b = self._field("browser")
        return b if b in ("present", "installing") else "missing"

    @property
    def missing(self) -> List[str]:
        """The parts missing: ``program`` (the browser program, for driving a page) and ``chromium`` (for any page)."""
        m = self._field("missing")
        return [str(x) for x in m] if isinstance(m, list) else []

    @property
    def install(self) -> str:
        """How to get it, on the node's machine."""
        i = self._field("install")
        return i if isinstance(i, str) else "unbrowse browser install"

    @property
    def fetches(self) -> bool:
        """Whether the node fetches the browser itself the first time a goal needs it."""
        return self._field("fetch") is True


class NodeUnavailableError(UnbrowseError):
    """503: the node is paused by its owner, or waiting for Keychain access."""


class NodeConnectionError(UnbrowseError):
    """Status 0: the node isn't running, or nothing answers at its address."""


class NodeTimeoutError(NodeConnectionError):
    """Status 0: the node didn't answer in time. Also a ``NodeConnectionError``."""


# The classes by their names in ``ERRORS``, then by the code each is raised for.
_BY_NAME = {
    c.__name__: c
    for c in (
        BadRequestError,
        AuthenticationError,
        PaymentRequiredError,
        PermissionDeniedError,
        NotFoundError,
        ConflictError,
        UnprocessableEntityError,
        BrowserMissingError,
        NodeUnavailableError,
        NodeConnectionError,
        NodeTimeoutError,
    )
}

def _classes() -> Dict[str, type]:
    """Each code the node raises a class of its own for, and that class. The generator and this module ship together,
    so a class the table names and this module lacks is a release fault, said plainly."""
    missing = sorted({name for _code, _status, name, _means in wire.ERRORS if name and name not in _BY_NAME})
    if missing:
        raise ImportError(f"unbrowse._generated.ERRORS names error classes this SDK lacks: {', '.join(missing)}")
    return {code: _BY_NAME[name] for code, _status, name, _means in wire.ERRORS if name}


_CLASSES = _classes()


def error_for(message: str, status: int, code: str, body: Any = None) -> UnbrowseError:
    """The error for a failure: the class its ``code`` names, else a plain ``UnbrowseError``."""
    return _CLASSES.get(code, UnbrowseError)(message, status, code, body)


def no_agent_token() -> UnbrowseError:
    """The refusal for a request an agent client would send without its key's token."""
    return error_for("no agent token: pass token= or set UNBROWSE_AGENT_TOKEN (Unbrowse app, Wallet, New agent key)", 401, "unauthorized")


def send(base_url: str, token: Optional[str], method: str, path: str, body: Optional[Dict[str, Any]], timeout: Optional[float], raw: bool = False) -> Any:
    """One request to the node: the answer as JSON, or with ``raw`` the open response itself (a stream, a picture),
    which the caller closes. Without a token it goes unsigned, for a proxy in front of the node that signs it."""
    # The node is reached over HTTP; any other scheme (file:, ftp:) would read something else entirely.
    if not base_url.startswith(("http://", "https://")):
        raise error_for(f"the node's address is http:// or https://, not {base_url!r}", 0, "unreachable")
    headers = {"authorization": f"Bearer {token}"} if token else {}
    data = None
    if body is not None:
        headers["content-type"] = "application/json"
        data = json.dumps(body).encode()
    req = urllib.request.Request(f"{base_url}{path}", data=data, headers=headers, method=method)
    try:
        res = urllib.request.urlopen(req, timeout=timeout)
        if raw:
            return res
        with res:
            status, text = res.status, res.read().decode("utf-8", "replace")
    except urllib.error.HTTPError as e:
        raise refusal(e.code, e.read().decode("utf-8", "replace"), e.reason) from None
    except urllib.error.URLError as e:
        raise unreachable(base_url, e.reason, timeout) from None
    except OSError as e:
        # A socket that timed out or was reset outside urlopen's own wrapping (timeouts and resets are OSErrors).
        raise unreachable(base_url, e, timeout) from None
    try:
        return json.loads(text) if text else None
    except ValueError:
        # The node answers JSON, or nothing. Anything else came from something else on its address (a proxy's page),
        # and reading it as nothing would fail later, far from here.
        raise error_for(f"the node at {base_url} answered {path} with something that isn't JSON", status, "unsupported", text) from None


def refusal(status: int, text: str, reason: str = "") -> UnbrowseError:
    """The error for a refused request: the node's reason, and its code, else the status's."""
    try:
        parsed = json.loads(text) if text else None
    except ValueError:
        parsed = None
    said = parsed if isinstance(parsed, dict) else {}
    why = said["error"] if isinstance(said.get("error"), str) else (text or reason)
    # A code the node names (``browser_missing``) says more than the status; a node from before codes names none.
    named = said.get("code")
    code = named if isinstance(named, str) and named in _CLASSES else CODES.get(status, f"http_{status}")
    return error_for(str(why), status, code, parsed if parsed is not None else text)


def unreachable(base_url: str, why: Any, timeout: Optional[float]) -> UnbrowseError:
    """The error for a request that got no answer: in time (``timeout``), or at all (``unreachable``)."""
    if isinstance(why, (socket.timeout, TimeoutError)):
        return error_for(f"the node didn't answer within {timeout} s", 0, "timeout")
    return error_for(f"couldn't reach the node at {base_url}: is the Unbrowse app running? ({why})", 0, "unreachable")
