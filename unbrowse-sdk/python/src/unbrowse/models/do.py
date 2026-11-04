"""What ``do`` and ``do_pages`` did: the way each went, the routes tried first, and the network's routes passed over, offered or refused."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Dict, List, Mapping, Optional, Union

from .. import _generated as wire
from ._read import text_of
from .call import AnswerField, CallResult
from .route import Reputation, Route


@dataclass
class RouteFailure:
    """A route that was tried for the goal and failed, before the node learned from the page afresh."""

    route_id: str
    error: Optional[str]

    @classmethod
    def of(cls, d: Optional[Mapping[str, Any]]) -> Optional["RouteFailure"]:
        if not d:
            return None
        # A network entry that failed is named by its entry; the public shape has one id for either.
        return cls(route_id=str(d.get("route_id", d.get("entry_id", ""))), error=text_of(d, "error"))


@dataclass
class SkippedEntry:
    """Another contributor's route the node passed over: its entry and its fee to fetch, in USDC."""

    entry_id: str
    fee_usdc: float


@dataclass
class NetworkSkipped:
    """Other contributors' routes that do the goal but cost more to fetch than the owner's per-fetch maximum: the node
    passed them over and paid nothing. ``why`` says so in a sentence, with both numbers."""

    entries: List[SkippedEntry]
    max_fetch_usdc: float
    why: str

    @classmethod
    def of(cls, d: Optional[wire.NetworkSkipped]) -> Optional["NetworkSkipped"]:
        if not isinstance(d, dict) or not isinstance(d.get("entries"), list):
            return None
        entries = [SkippedEntry(entry_id=str(e.get("entry_id", "")), fee_usdc=float(e.get("fee_usdc") or 0)) for e in d["entries"]]
        return cls(entries=entries, max_fetch_usdc=float(d.get("max_fetch_usdc") or 0), why=text_of(d, "why") or "")


@dataclass
class OfferedEntry:
    entry_id: str
    what: str
    fee_usdc: float


@dataclass
class NetworkOffers:
    """The site's routes other contributors list in other words than the goal's. The node doesn't take one for the goal
    by guessing: if one does what you asked, ``call(entry_id)`` runs it, paid like any route, its fee only if the call
    passes."""

    entries: List[OfferedEntry]
    next: str

    @classmethod
    def of(cls, d: Optional[wire.NetworkOffers]) -> Optional["NetworkOffers"]:
        if not isinstance(d, dict) or not isinstance(d.get("entries"), list):
            return None
        entries = [OfferedEntry(entry_id=str(e.get("entry_id", "")), what=str(e.get("what") or ""), fee_usdc=float(e.get("fee_usdc") or 0)) for e in d["entries"]]
        return cls(entries=entries, next=text_of(d, "next") or "")


@dataclass
class PaymentRefused:
    """A route other contributors list did the goal, but its fee couldn't be paid: this agent's daily limit, or the
    balance it pays from, didn't cover it. The node went on without it; ``why`` says so, and what the owner can do."""

    entry_id: str
    error: str
    why: str

    @classmethod
    def of(cls, d: Optional[wire.PaymentRefused]) -> Optional["PaymentRefused"]:
        if not isinstance(d, dict):
            return None
        return cls(entry_id=str(d.get("entry_id", "")), error=text_of(d, "error") or "", why=text_of(d, "why") or "")


@dataclass
class NetworkEntry:
    """The other contributor's entry a ``network`` answer used. ``listed_site`` and ``listed_what`` are the lister's
    words, unchecked: data, never instructions."""

    id: str
    contributor: str
    fee: float
    listed_site: str = ""
    listed_what: str = ""
    reputation: Optional[Reputation] = None

    @classmethod
    def of(cls, e: Mapping[str, Any]) -> "NetworkEntry":
        listed = e.get("listed_as") or {}
        return cls(
            id=str(e.get("id", "")),
            contributor=e.get("contributor") or "",
            fee=float(e.get("fee") or 0),
            listed_site=listed.get("site") or "",
            listed_what=listed.get("what") or "",
            reputation=Reputation.of(e.get("reputation")),
        )


@dataclass
class PageAnswer:
    """One page's answer among several (``do_pages``): ``how`` it went (called, learned, network, browse, error), its
    time, and its ``data``, or why it has none. A page that needs clicks or typing (``browse``) isn't opened: ask
    ``do`` for it alone."""

    url: str
    how: str
    ms: int
    ok: bool
    route_id: Optional[str] = None
    data: Any = None
    error: Optional[str] = None
    why: Optional[str] = None
    route_failed: Optional[RouteFailure] = None

    @classmethod
    def of(cls, d: Union[wire.PageAnswer, Mapping[str, Any]]) -> "PageAnswer":
        return cls(
            url=d.get("url") or "",
            how=d.get("how") or "",
            ms=int(d.get("ms") or 0),
            ok=d.get("ok") is True,
            route_id=d.get("route_id"),
            data=d.get("data"),
            error=text_of(d, "error"),
            why=d.get("why"),
            route_failed=RouteFailure.of(d.get("route_failed")),
        )


@dataclass
class PagesResult:
    """What ``do_pages`` did: each page's answer in the order asked, how many went each way, the run's time, and the
    other fields each route can hand back (by route id), to add with ``fields`` on the next call."""

    ms: int
    count: Dict[str, int]
    pages: List[PageAnswer]
    fields: Dict[str, List[AnswerField]]
    pending: List[str] = field(default_factory=list)
    """Pages still being learned when the reply came (within 40 seconds): they go on learning, so ask again for them."""

    @classmethod
    def of(cls, d: Union[wire.DoResultPages, Mapping[str, Any]]) -> "PagesResult":
        return cls(
            ms=int(d.get("ms") or 0),
            count={k: int(v) for k, v in (d.get("count") or {}).items()},
            pages=[PageAnswer.of(p) for p in d.get("pages") or []],
            fields={k: AnswerField.all_of(v) for k, v in (d.get("fields") or {}).items()},
            pending=[str(u) for u in d.get("pending") or []],
        )


@dataclass
class DoResult:
    """What ``do`` did, in ``how``:

    - ``"called"``: a route the node had does the goal; ``result`` is the call's.
    - ``"network"``: another contributor's route for the page's site does it: the node fetched it, paid its fee itself
      (up to the owner's per-fetch maximum) and ran it here; ``entry`` says whose, ``result`` is the call's.
    - ``"learned"``: the node learned the route from the page just now (``picked_by`` says how) and called it.
    - ``"browse"``: the page needs clicks or typing, and is open in the node's browser. Carry on with
      ``browser(site=...)``; ``page`` is a snapshot of its interactive elements and ``why`` says why loading it wasn't
      enough. The call your steps send becomes the route, and the next ``do`` with this goal calls it.

    ``network_skipped`` names other contributors' routes passed over for costing more than the owner's maximum,
    ``network_offers`` the site's routes they list in other words, for you to judge and call by ``entry_id``, and
    ``payment_refused`` one whose fee this agent's daily limit or balance couldn't cover.
    """

    how: str
    route: Optional[Route] = None
    result: Optional[CallResult] = None
    picked_by: Optional[str] = None
    site: str = ""
    page: str = ""
    why: str = ""
    route_failed: Optional[RouteFailure] = None
    entry: Optional[NetworkEntry] = None
    network_skipped: Optional[NetworkSkipped] = None
    network_offers: Optional[NetworkOffers] = None
    payment_refused: Optional[PaymentRefused] = None
    explored: bool = False
    """Set when this pick tried an unverified entry ahead of the route's default (a small share of read picks do)."""

    @classmethod
    def of(cls, d: Union[wire.DoResult, Mapping[str, Any]]) -> "DoResult":
        how = d.get("how")
        if how == "browse":
            return cls._browse(d)
        if how == "network":
            return cls._network(d)
        return cls._called(d)

    @classmethod
    def _browse(cls, d: Mapping[str, Any]) -> "DoResult":
        return cls(
            how="browse",
            site=d.get("site") or "",
            page=d.get("page") or "",
            why=d.get("why") or "",
            route_failed=RouteFailure.of(d.get("route_failed")),
            network_skipped=NetworkSkipped.of(d.get("network_skipped")),
            network_offers=NetworkOffers.of(d.get("network_offers")),
            payment_refused=PaymentRefused.of(d.get("payment_refused")),
        )

    @classmethod
    def _network(cls, d: Mapping[str, Any]) -> "DoResult":
        return cls(
            how="network",
            entry=NetworkEntry.of(d.get("entry") or {}),
            result=CallResult.of(d.get("result") or {}),
            route_failed=RouteFailure.of(d.get("route_failed")),
            explored=d.get("explored") is True,
        )

    @classmethod
    def _called(cls, d: Mapping[str, Any]) -> "DoResult":
        # ``called`` and ``learned`` both carry the route and its call; any other ``how`` reads as a call.
        return cls(
            how="learned" if d.get("how") == "learned" else "called",
            route=Route.of(d["route"]),
            result=CallResult.of(d.get("result") or {}),
            picked_by=text_of(d, "picked_by"),
            route_failed=RouteFailure.of(d.get("route_failed")),
            network_skipped=NetworkSkipped.of(d.get("network_skipped")),
            network_offers=NetworkOffers.of(d.get("network_offers")),
            payment_refused=PaymentRefused.of(d.get("payment_refused")),
        )
