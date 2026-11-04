"""What the node answers browsing, a report and a judgment."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Dict, List, Mapping, Optional, Union

from .. import _generated as wire
from ._read import text_of
from .route import Route


@dataclass
class LearnedRoute:
    """A route that browsing has learned, as a browse reply names it."""

    route_id: str
    what: str
    inputs: List[str]
    """The names to pass in ``call``'s inputs."""
    write: bool

    @classmethod
    def of(cls, d: wire.LearnedRoute) -> "LearnedRoute":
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
    needs_owner: bool = False
    """The step didn't do what was asked and the page needs the owner: a click that changed nothing, or a page that
    landed on a sign-in instead of the one asked for. ``next`` is the command to send (``["ask_owner", …]``)."""
    next: Optional[List[str]] = None

    @classmethod
    def of(cls, d: wire.BrowseReply) -> "BrowseReply":
        rfg = d.get("route_for_goal")
        return cls(
            site=d.get("site", ""),
            output=d.get("output", ""),
            learned=[LearnedRoute.of(r) for r in d.get("learned") or []],
            route_for_goal=LearnedRoute.of(rfg) if rfg else None,
            note=text_of(d, "note"),
            owner=d.get("owner") if d.get("owner") in ("done", "declined", "no_answer") else None,
            url=text_of(d, "url"),
            needs_owner=d.get("needs_owner") is True,
            next=[x for x in d.get("next") or [] if isinstance(x, str)] or None,
        )


@dataclass
class ReportResult:
    """What the node did with a report. ``report`` is ``sent`` (to the relay, which files or counts the issue),
    ``queued`` (offline: the node sends it later), ``already_sent`` (this problem was reported from this node today),
    ``limited``, ``off`` (the owner turned reports off) or ``refused``."""

    report: str
    issue: Optional[str] = None
    """The GitHub issue, once known."""
    new_issue: bool = False
    why: Optional[str] = None
    fingerprint: str = ""
    """Which problem this is: reports with the same fingerprint share one issue."""
    scrubbed: Dict[str, int] = field(default_factory=dict)
    """What scrubbing took out, by kind: ``{"query": 1, "email": 2}``."""
    contents: Any = None
    """The report as it was (or would be) filed."""

    @classmethod
    def of(cls, d: Union[wire.ReportResult, Mapping[str, Any]]) -> "ReportResult":
        return cls(
            report=str(d.get("report", "")),
            issue=text_of(d, "issue"),
            new_issue=d.get("new_issue") is True,
            why=text_of(d, "why"),
            fingerprint=str(d.get("fingerprint", "")),
            scrubbed=dict(d.get("scrubbed") or {}),
            contents=d.get("contents"),
        )


@dataclass
class WrongPage:
    """A page a route was judged not to do, and why."""

    page: str
    why: str

    @classmethod
    def of(cls, d: Mapping[str, Any]) -> "WrongPage":
        return cls(page=str(d.get("page", "")), why=str(d.get("why", "")))


@dataclass
class JudgeResult:
    """What the route now holds of what agents judged (``judge``), and what to do next."""

    route: Route
    wrong_pages: List[WrongPage] = field(default_factory=list)
    """The pages it was judged not to do: ``do`` for one of them passes it over and learns the page afresh."""
    named: bool = False
    """Whether its name (``route.what``) is an agent's words."""
    fields: List[str] = field(default_factory=list)
    """The default fields an agent chose, if any."""
    writes: bool = False
    """Whether an agent said calling it changes the site, so it is held as a write."""
    next: str = ""

    @classmethod
    def of(cls, d: Union[wire.JudgeResult, Mapping[str, Any]]) -> "JudgeResult":
        j = d.get("judged") or {}
        return cls(
            route=Route.of(d.get("route") or {}),
            wrong_pages=[WrongPage.of(w) for w in j.get("wrong_pages") or []],
            named=j.get("named") is True,
            fields=[str(f) for f in j.get("fields") or []],
            writes=j.get("writes") is True,
            next=str(d.get("next", "")),
        )
