"""What the node answers, as typed values. Field names follow Python; the wire format is the node's snake case."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Dict, List, Optional

try:
    from typing import Literal
except ImportError:  # pragma: no cover
    from typing_extensions import Literal  # type: ignore

Retry = Literal["as_is", "check_first", "never"]
"""What the caller may do with a call that did not pass.

- ``as_is``: nothing that changes the site was sent; run it again as it was.
- ``check_first``: the site may hold the write; look at the site before running it again.
- ``never``: the write landed, or whether it landed is yours to settle; do not send it again.
"""


@dataclass
class RouteInput:
    """One of a route's inputs, by the name the page gave it."""

    name: str
    default: Optional[str] = None
    """The value the walk used, sent when the call leaves this input out."""
    secret: bool = False
    """A password, one-time code or card number: typed by hand, never shown back."""

    @classmethod
    def of(cls, d: Dict[str, Any]) -> "RouteInput":
        return cls(name=d.get("name", ""), default=d.get("default"), secret=d.get("secret") is True)


@dataclass
class Route:
    """A website's own API call, learned once and replayed without a browser.

    Local routes are this node's; network routes (``remote=True``) are served by another node and cost UNB.
    """

    id: str
    """Pass this to ``call``. A local route's name, or a network entry's 0x… hash."""
    site: str
    what: str
    """What the route does, in the words of the goal it was learned for."""
    remote: bool = False
    method: Optional[str] = None
    path: Optional[str] = None
    write: Optional[bool] = None
    """The route changes something on the site (posts, buys, sends). Ask before calling it."""
    listed: Optional[bool] = None
    yours: Optional[bool] = None
    inputs: List[RouteInput] = field(default_factory=list)
    contributor: Optional[str] = None
    """Network routes: the contributing node's address."""
    fee: Optional[float] = None
    """Network routes: the fee per call, in UNB."""

    @classmethod
    def of(cls, d: Dict[str, Any]) -> "Route":
        return cls(
            id=str(d.get("id", "")),
            site=d.get("site", ""),
            what=d.get("what", ""),
            remote=d.get("remote") is True,
            method=d.get("method"),
            path=d.get("path"),
            write=d.get("write"),
            listed=d.get("listed"),
            yours=d.get("yours"),
            inputs=[RouteInput.of(i) for i in d.get("inputs") or []],
            contributor=d.get("contributor"),
            fee=d.get("fee"),
        )


@dataclass
class CallResult:
    """A call's answer. A call that did not pass is still a result, not a raised error: read ``retry``."""

    ok: bool
    ms: int
    data: Any
    """The site's answer, cut down if it is large."""
    error: Optional[str]
    paid_unb: Optional[float]
    """UNB charged for this call (listed and network routes only; a failed call is never charged)."""
    possible_commit: bool
    """The site may now hold something this call wrote. The node never sends a failed write twice."""
    retry: Optional[Retry]
    remote: bool = False

    @classmethod
    def of(cls, d: Dict[str, Any]) -> "CallResult":
        paid = d.get("paid_unb")
        return cls(
            ok=d.get("ok") is True,
            ms=d.get("ms") or 0,
            data=d.get("data"),
            error=d.get("error") if isinstance(d.get("error"), str) else None,
            paid_unb=float(paid) if isinstance(paid, (int, float)) else None,
            possible_commit=d.get("possible_commit") is True,
            retry=d.get("retry"),
            remote=d.get("remote") is True,
        )


@dataclass
class RouteFailure:
    """A route that was tried for the goal and failed, before the node learned from the page afresh."""

    route_id: str
    error: Optional[str]


@dataclass
class DoResult:
    """What ``do`` did, in ``how``:

    - ``"called"``: a route the node had does the goal; ``result`` is the call's.
    - ``"learned"``: the node learned the route from the page just now (``picked_by`` says how) and called it.
    - ``"browse"``: the page needs clicks or typing, and is open in the node's browser. Carry on with
      ``browser(site=...)``; ``page`` is a snapshot of its interactive elements and ``why`` says why loading it wasn't
      enough. The call your steps send becomes the route, and the next ``do`` with this goal calls it.
    """

    how: str
    route: Optional[Route] = None
    result: Optional[CallResult] = None
    picked_by: Optional[str] = None
    site: str = ""
    page: str = ""
    why: str = ""
    route_failed: Optional[RouteFailure] = None

    @classmethod
    def of(cls, d: Dict[str, Any]) -> "DoResult":
        f = d.get("route_failed")
        failed = RouteFailure(route_id=str(f.get("route_id", "")), error=f.get("error") if isinstance(f.get("error"), str) else None) if f else None
        if d.get("how") == "browse":
            return cls(how="browse", site=d.get("site") or "", page=d.get("page") or "", why=d.get("why") or "", route_failed=failed)
        return cls(
            how="learned" if d.get("how") == "learned" else "called",
            route=Route.of(d["route"]),
            result=CallResult.of(d.get("result") or {}),
            picked_by=d.get("picked_by") if isinstance(d.get("picked_by"), str) else None,
            route_failed=failed,
        )


@dataclass
class LearnedRoute:
    """A route that browsing has learned, as a browse reply names it."""

    route_id: str
    what: str
    inputs: List[str]
    """The names to pass in ``call``'s inputs."""
    write: bool

    @classmethod
    def of(cls, d: Dict[str, Any]) -> "LearnedRoute":
        return cls(route_id=d.get("route_id", ""), what=d.get("what", ""), inputs=list(d.get("inputs") or []), write=d.get("write") is True)


@dataclass
class BrowseReply:
    site: str
    """The site the command ran on: one browser per site, in the site's own profile."""
    output: str
    """What the browser printed: a snapshot, a value, a confirmation."""
    learned: List[LearnedRoute] = field(default_factory=list)
    """Routes this browsing has learned so far. Call them instead of clicking through the flow again."""
    route_for_goal: Optional[LearnedRoute] = None
    """On ``open`` with a goal: a route that already does it."""
    note: Optional[str] = None
    owner: Optional[str] = None
    """On ``ask_owner``: ``done`` (the owner did it and gave the page back), ``declined`` or ``no_answer``."""
    url: Optional[str] = None
    """On ``ask_owner``: the page's address once the owner gave it back."""

    @classmethod
    def of(cls, d: Dict[str, Any]) -> "BrowseReply":
        rfg = d.get("route_for_goal")
        return cls(
            site=d.get("site", ""),
            output=d.get("output", ""),
            learned=[LearnedRoute.of(r) for r in d.get("learned") or []],
            route_for_goal=LearnedRoute.of(rfg) if rfg else None,
            note=d.get("note") if isinstance(d.get("note"), str) else None,
            owner=d.get("owner") if d.get("owner") in ("done", "declined", "no_answer") else None,
            url=d.get("url") if isinstance(d.get("url"), str) else None,
        )


@dataclass
class Whoami:
    agent: str
    """The agent key's name."""
    address: str
    """The agent key's address on the chain."""
    node: str
    """The node's name."""


@dataclass
class Login:
    """A saved login, offered as a reference. The node never hands out the value."""

    ref: str
    """``vault:<site>:<account>``"""
    site: str
