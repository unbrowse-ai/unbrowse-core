"""What ``do`` and ``do_pages`` did: the way each went, the routes tried first, and the network's routes passed over, offered or refused."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Dict, List, Literal, Mapping, Optional, Union

from ._read import int_of, number_of, optional_of, record_of, records_of, text_of, texts_of
from .call import AnswerField, CallResult
from .route import Reputation, Route


DoHow = Literal["called", "learned", "network", "browse"]
"""How ``do`` did it (see ``DoResult``)."""


@dataclass
class RouteFailure:
    """A route that was tried for the goal and failed, before the node learned from the page afresh."""

    route_id: str
    error: Optional[str]

    @classmethod
    def of(cls, d: Mapping[str, Any]) -> "RouteFailure":
        # A network entry that failed is named by its entry; the public shape has one id for either.
        return cls(route_id=text_of(d, "route_id") or text_of(d, "entry_id") or "", error=text_of(d, "error"))


@dataclass
class SkippedEntry:
    """Another contributor's route the node passed over: its entry and its fee to fetch, in USDC."""

    entry_id: str
    fee_usdc: float

    @classmethod
    def of(cls, d: Mapping[str, Any]) -> "SkippedEntry":
        return cls(entry_id=text_of(d, "entry_id") or "", fee_usdc=number_of(d, "fee_usdc") or 0.0)


@dataclass
class NetworkSkipped:
    """Other contributors' routes that do the goal but cost more to fetch than the owner's per-fetch maximum: the node
    passed them over and paid nothing. ``why`` says so in a sentence, with both numbers."""

    entries: List[SkippedEntry]
    max_fetch_usdc: float
    why: str

    @classmethod
    def of(cls, d: Mapping[str, Any]) -> Optional["NetworkSkipped"]:
        # A record without its list of entries says nothing was passed over.
        if not isinstance(d.get("entries"), list):
            return None
        entries = [SkippedEntry.of(e) for e in records_of(d, "entries")]
        return cls(entries=entries, max_fetch_usdc=number_of(d, "max_fetch_usdc") or 0.0, why=text_of(d, "why") or "")


@dataclass
class OfferedEntry:
    entry_id: str
    what: str
    fee_usdc: float

    @classmethod
    def of(cls, d: Mapping[str, Any]) -> "OfferedEntry":
        return cls(entry_id=text_of(d, "entry_id") or "", what=text_of(d, "what") or "", fee_usdc=number_of(d, "fee_usdc") or 0.0)


@dataclass
class NetworkOffers:
    """The site's routes other contributors list in other words than the goal's. The node doesn't take one for the goal
    by guessing: if one does what you asked, ``call(entry_id)`` runs it, paid like any route, its fee only if the call
    passes."""

    entries: List[OfferedEntry]
    next: str

    @classmethod
    def of(cls, d: Mapping[str, Any]) -> Optional["NetworkOffers"]:
        # A record without its list of entries offers nothing.
        if not isinstance(d.get("entries"), list):
            return None
        entries = [OfferedEntry.of(e) for e in records_of(d, "entries")]
        return cls(entries=entries, next=text_of(d, "next") or "")


@dataclass
class PaymentRefused:
    """A route other contributors list did the goal, but its fee couldn't be paid: this agent's daily limit, or the
    balance it pays from, didn't cover it. The node went on without it; ``why`` says so, and what the owner can do."""

    entry_id: str
    error: str
    why: str

    @classmethod
    def of(cls, d: Mapping[str, Any]) -> "PaymentRefused":
        return cls(entry_id=text_of(d, "entry_id") or "", error=text_of(d, "error") or "", why=text_of(d, "why") or "")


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
    def of(cls, d: Mapping[str, Any]) -> "NetworkEntry":
        listed = record_of(d, "listed_as")
        return cls(
            id=text_of(d, "id") or "",
            contributor=text_of(d, "contributor") or "",
            fee=number_of(d, "fee") or 0.0,
            listed_site=text_of(listed, "site") or "",
            listed_what=text_of(listed, "what") or "",
            reputation=optional_of(Reputation.of, d, "reputation"),
        )


@dataclass
class PageAnswer:
    """One page's answer among several (``do_pages``): ``how`` it went (called, learned, network, browse, error), its
    time, and its ``data``, or why it has none. A page that needs clicks or typing (``browse``) isn't opened: ask
    ``do`` for it alone."""

    url: str
    how: str
    """``called``, ``learned``, ``network``, ``browse`` or ``error``; a way a newer node names is kept as it sent it."""
    ms: int
    ok: bool
    route_id: Optional[str] = None
    data: Any = None
    error: Optional[str] = None
    why: Optional[str] = None
    route_failed: Optional[RouteFailure] = None

    @classmethod
    def of(cls, d: Mapping[str, Any]) -> "PageAnswer":
        return cls(
            url=text_of(d, "url") or "",
            how=text_of(d, "how") or "",
            ms=int_of(d, "ms"),
            ok=d.get("ok") is True,
            route_id=text_of(d, "route_id"),
            data=d.get("data"),
            error=text_of(d, "error"),
            why=text_of(d, "why"),
            route_failed=optional_of(RouteFailure.of, d, "route_failed"),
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
    def of(cls, d: Mapping[str, Any]) -> "PagesResult":
        counts = record_of(d, "count")
        return cls(
            ms=int_of(d, "ms"),
            count={k: int_of(counts, k) for k in counts},
            pages=[PageAnswer.of(p) for p in records_of(d, "pages")],
            fields={k: AnswerField.all_of(v) for k, v in record_of(d, "fields").items()},
            pending=texts_of(d, "pending"),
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

    how: Union[DoHow, str]
    """One of ``DoHow``; a way a newer node names is kept as it sent it, with the route and result the record holds."""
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
    def of(cls, d: Mapping[str, Any]) -> "DoResult":
        # A wire.DoResult, a union of one record per way do went, read by ``how``.
        how = d.get("how")
        if how == "network":
            return cls(
                how="network",
                entry=NetworkEntry.of(record_of(d, "entry")),
                result=CallResult.of(record_of(d, "result")),
                route_failed=optional_of(RouteFailure.of, d, "route_failed"),
                explored=d.get("explored") is True,
            )
        # What the network passed over, offered or couldn't pay, said beside a browse or a call alike.
        route_failed = optional_of(RouteFailure.of, d, "route_failed")
        skipped = optional_of(NetworkSkipped.of, d, "network_skipped")
        offers = optional_of(NetworkOffers.of, d, "network_offers")
        refused = optional_of(PaymentRefused.of, d, "payment_refused")
        if how == "browse":
            return cls(
                how="browse",
                site=text_of(d, "site") or "",
                page=text_of(d, "page") or "",
                why=text_of(d, "why") or "",
                route_failed=route_failed,
                network_skipped=skipped,
                network_offers=offers,
                payment_refused=refused,
            )
        # ``called`` and ``learned`` carry the route and its call; a way this client doesn't know keeps the node's word
        # and reads whatever route and result the record holds.
        return cls(
            how=how if isinstance(how, str) and how else "called",
            route=optional_of(Route.of, d, "route"),
            result=CallResult.of(record_of(d, "result")),
            picked_by=text_of(d, "picked_by"),
            route_failed=route_failed,
            network_skipped=skipped,
            network_offers=offers,
            payment_refused=refused,
        )
