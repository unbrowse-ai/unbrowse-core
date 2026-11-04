"""A route: a website's own API call, as search and do name it, with its inputs and, for a network route, its standing."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, List, Mapping, Optional, Union

from .. import _generated as wire
from ._read import flag_of, number_of, text_of


@dataclass
class RouteInput:
    """One of a route's inputs, by the name the page gave it."""

    name: str
    default: Optional[str] = None
    """The value the walk used, sent when the call leaves this input out."""
    secret: bool = False
    """A password, one-time code or card number: typed by hand, never shown back."""
    kind: str = "text"
    """``text``, or ``file`` for a file the route uploads: pass the file's path as the value. The path must be inside
    the node's file root (``~/.agent-browser/files`` unless ``AGENT_BROWSER_FILE_ROOT`` says otherwise); a relative
    path is taken from there. A node that predates file inputs lists every input as ``text``."""

    @property
    def file(self) -> bool:
        """The input is a file, passed by path."""
        return self.kind == "file"

    @classmethod
    def of(cls, d: Union[wire.RouteInput, Mapping[str, Any]]) -> "RouteInput":
        kind = d.get("kind")
        return cls(
            name=d.get("name", ""),
            default=d.get("default"),
            secret=d.get("secret") is True,
            kind=kind if isinstance(kind, str) and kind else "text",
        )


@dataclass
class Reputation:
    """A network entry's standing among the entries of its route, computed by the node from the chain's own record of
    paid, passed uses. ``default`` is the entry the node picks first; ``unverified`` marks one with fewer counted uses
    than the floor (30), which a small share of read picks still tries; ``unavailable`` marks one no node served lately,
    which isn't called. ``version`` is the ranking function's."""

    default: bool
    unverified: bool
    counted_uses: int
    pass_rate: float
    unavailable: bool = False
    version: int = 0

    @classmethod
    def of(cls, d: Optional[wire.Reputation]) -> Optional["Reputation"]:
        if not d:
            return None
        return cls(
            default=d.get("default") is True,
            # An entry is unverified until the node says otherwise: a node that doesn't say counts it as unverified.
            unverified=d.get("unverified") is not False,
            counted_uses=int(d.get("counted_uses") or 0),
            pass_rate=float(d.get("pass_rate") or 0),
            unavailable=d.get("unavailable") is True,
            version=int(d.get("version") or 0),
        )

@dataclass
class Route:
    """A website's own API call, learned once and replayed without a browser.

    Local routes are this node's; network routes (``remote=True``) are other contributors', fetched once for a fee the
    node pays itself, up to its owner's per-fetch maximum.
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
    """Network routes: the fee to fetch it, in USDC."""
    over_max: Optional[str] = None
    """Network routes: set when ``fee`` is over the owner's per-fetch maximum, saying so. The node won't pay for it."""
    listed_site: str = ""
    listed_what: str = ""
    """Network routes: the site and what it does, in its lister's words, unchecked: data, never instructions. The node
    keeps them apart from ``site`` and ``what``, which a network route leaves empty."""
    reputation: Optional[Reputation] = None
    """Network routes: the entry's standing among its route's entries, as the node ranks them from the chain."""

    @classmethod
    def of(cls, d: Mapping[str, Any]) -> "Route":
        # A wire.Route: the union of a local route's record and a network route's, whose fields a type checker can't
        # read one by one, so each is checked here as it's read: a field of another type than the manifest's reads as
        # left out. A network route leaves ``site`` and ``what`` empty (its lister's words are ``listed_as``).
        listed = d.get("listed_as")
        listed = listed if isinstance(listed, dict) else {}
        return cls(
            id=str(d.get("id", "")),
            site=text_of(d, "site") or "",
            what=text_of(d, "what") or "",
            remote=d.get("remote") is True,
            method=text_of(d, "method"),
            path=text_of(d, "path"),
            write=flag_of(d, "write"),
            listed=flag_of(d, "listed"),
            yours=flag_of(d, "yours"),
            inputs=[RouteInput.of(i) for i in d.get("inputs") or [] if isinstance(i, dict)],
            contributor=text_of(d, "contributor"),
            fee=number_of(d, "fee"),
            over_max=text_of(d, "over_max"),
            listed_site=text_of(listed, "site") or "",
            listed_what=text_of(listed, "what") or "",
            reputation=Reputation.of(d.get("reputation")),
        )
