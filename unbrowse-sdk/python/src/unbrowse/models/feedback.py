"""What the node answers an agent's feedback: a report on Unbrowse itself (``report``) and a judgment of a route's
answer (``judge``)."""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Dict, List, Mapping, Optional, Union

from .. import _generated as wire
from ._read import count_of, record_of, records_of, text_of, texts_of
from .route import Route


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
        scrubbed = record_of(d, "scrubbed")
        return cls(
            report=text_of(d, "report") or "",
            issue=text_of(d, "issue"),
            new_issue=d.get("new_issue") is True,
            why=text_of(d, "why"),
            fingerprint=text_of(d, "fingerprint") or "",
            scrubbed={k: count_of(scrubbed, k) for k in scrubbed},
            contents=d.get("contents"),
        )


@dataclass
class WrongPage:
    """A page a route was judged not to do, and why."""

    page: str
    why: str

    @classmethod
    def of(cls, d: Mapping[str, Any]) -> "WrongPage":
        return cls(page=text_of(d, "page") or "", why=text_of(d, "why") or "")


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
        j = record_of(d, "judged")
        return cls(
            route=Route.of(record_of(d, "route")),
            wrong_pages=[WrongPage.of(w) for w in records_of(j, "wrong_pages")],
            named=j.get("named") is True,
            fields=texts_of(j, "fields"),
            writes=j.get("writes") is True,
            next=text_of(d, "next") or "",
        )
