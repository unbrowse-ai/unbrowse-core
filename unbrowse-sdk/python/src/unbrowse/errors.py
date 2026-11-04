"""Why a request failed: ``UnbrowseError`` and one subclass per way it fails, the same names as the TypeScript
package's. Every module that raises one (the clients, the start, the owner's helpers) takes it from here."""

from __future__ import annotations

from typing import Any, Dict, List, Type

# The code for each HTTP status the node answers with; another status is ``http_<status>``.
CODES: Dict[int, str] = {
    400: "bad_request",
    401: "unauthorized",
    402: "payment_required",
    403: "forbidden",
    404: "not_found",
    409: "conflict",
    422: "unprocessable",
    502: "bad_gateway",
    503: "unavailable",
}


class UnbrowseError(Exception):
    """Why a request failed. ``code`` is read from the HTTP status, since the node answers ``{"error": "<why>"}``:

    - ``bad_request`` (400): a call the node couldn't run with these inputs
    - ``unauthorized`` (401): no token, or a key that is unknown, revoked or expired
    - ``payment_required`` (402): a paid route this key isn't authorised for, past its cap, or costing more to fetch
      than the owner's per-fetch maximum (the message names both)
    - ``forbidden`` (403): the owner turned learning off, or excluded the site
    - ``not_found`` (404): no such route; or nothing does the goal yet and no ``url`` was given
    - ``conflict`` (409): routes on more than one site do the goal: give ``url`` to say which
    - ``unprocessable`` (422): the browser or the learner couldn't do it; the message says why
    - ``browser_missing`` (422, named by the node): the goal needs the node's browser and the node has none (or the
      call said ``browser="never"``); ``BrowserMissingError`` says what's missing and how to get it
    - ``unavailable`` (503): the node is paused by its owner, or waiting for Keychain access
    - ``http_<status>``: any other status the node answers with, as a plain ``UnbrowseError``

    A failure found on this side, before or without an HTTP answer, is classed the same way. Its ``status`` is the
    one the node would have answered, or 0 when no answer is meant:

    - ``unauthorized`` (401): the client has no token to send, or couldn't get one from the node it started
    - ``unreachable`` / ``timeout`` (0): the node isn't running, or didn't answer in time
    - ``bad_request`` (0): an argument the client checks before sending (a bounty stake that isn't whole thousands)
    - ``unsupported`` (0): the node is too old for what was asked (``do``'s ``browser="never"``, ``do_pages``), as a
      plain ``UnbrowseError``; updating the node fixes it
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
        ``present``. The node raises this error because the browser is missing, so a body without a known state reads
        as ``missing``."""
        b = self._field("browser")
        if b in ("present", "installing"):
            return str(b)
        return "missing"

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


CLASSES: Dict[str, Type[UnbrowseError]] = {
    "bad_request": BadRequestError,
    "unauthorized": AuthenticationError,
    "payment_required": PaymentRequiredError,
    "forbidden": PermissionDeniedError,
    "not_found": NotFoundError,
    "conflict": ConflictError,
    "unprocessable": UnprocessableEntityError,
    "browser_missing": BrowserMissingError,
    "unavailable": NodeUnavailableError,
    "unreachable": NodeConnectionError,
    "timeout": NodeTimeoutError,
}
"""The class for each code; a code not here (``unsupported``, ``http_<status>``) is a plain ``UnbrowseError``."""


def error_for(message: str, status: int, code: str, body: Any = None) -> UnbrowseError:
    """The error for a failure: the class its ``code`` names, else a plain ``UnbrowseError``."""
    return CLASSES.get(code, UnbrowseError)(message, status, code, body)


def no_token(how: str = "pass token= or set UNBROWSE_AGENT_TOKEN (Unbrowse app, Wallet, New agent key)") -> UnbrowseError:
    """The error for a client with no agent token to send, raised before any request with the status the node would
    answer an unsigned one."""
    return error_for(f"no agent token: {how}", 401, "unauthorized")


__all__ = [
    "CODES",
    "CLASSES",
    "UnbrowseError",
    "BadRequestError",
    "AuthenticationError",
    "PaymentRequiredError",
    "PermissionDeniedError",
    "NotFoundError",
    "ConflictError",
    "UnprocessableEntityError",
    "BrowserMissingError",
    "NodeUnavailableError",
    "NodeConnectionError",
    "NodeTimeoutError",
    "error_for",
    "no_token",
]
