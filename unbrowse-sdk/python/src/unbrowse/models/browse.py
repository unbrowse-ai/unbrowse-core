"""What the node answers a browse command: what the browser printed, the routes the browsing learned, and how the
owner answered an ``ask_owner``."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, List, Literal, Mapping, Optional, Union, get_args

from .. import _generated as wire
from ._read import choice_of, records_of, text_of, texts_of

OwnerAnswer = Literal["done", "declined", "no_answer"]
"""How the owner answered an ``ask_owner``: did it and gave the page back, declined, or didn't answer in time."""

_OWNER_ANSWERS = get_args(OwnerAnswer)


@dataclass
class LearnedRoute:
    """A route that browsing has learned, as a browse reply names it."""

    route_id: str
    what: str
    inputs: List[str]
    """The names to pass in ``call``'s inputs."""
    write: bool

    @classmethod
    def of(cls, d: Union[wire.LearnedRoute, Mapping[str, Any]]) -> "LearnedRoute":
        return cls(route_id=text_of(d, "route_id") or "", what=text_of(d, "what") or "", inputs=texts_of(d, "inputs"), write=d.get("write") is True)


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
    owner: Optional[OwnerAnswer] = None
    """On ``ask_owner``: ``done`` (the owner did it and gave the page back), ``declined`` or ``no_answer``."""
    url: Optional[str] = None
    """On ``ask_owner``: the page's address once the owner gave it back."""
    needs_owner: bool = False
    """The step didn't do what was asked and the page needs the owner: a click that changed nothing, or a page that
    landed on a sign-in instead of the one asked for. ``next`` is the command to send (``["ask_owner", …]``)."""
    next: Optional[List[str]] = None

    @classmethod
    def of(cls, d: Union[wire.BrowseReply, Mapping[str, Any]]) -> "BrowseReply":
        rfg = d.get("route_for_goal")
        return cls(
            site=text_of(d, "site") or "",
            output=text_of(d, "output") or "",
            learned=[LearnedRoute.of(r) for r in records_of(d, "learned")],
            route_for_goal=LearnedRoute.of(rfg) if isinstance(rfg, dict) and rfg else None,
            note=text_of(d, "note"),
            owner=choice_of(d, "owner", _OWNER_ANSWERS),
            url=text_of(d, "url"),
            needs_owner=d.get("needs_owner") is True,
            next=texts_of(d, "next") or None,
        )
