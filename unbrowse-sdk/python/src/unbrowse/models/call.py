"""A call's answer: what it did, what it paid, whether it may run again, and how much of the answer it holds."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any, List, Literal, Mapping, Optional, get_args

from .. import _generated as wire
from .._deprecated import deprecated
from ._read import choice_of, int_of, number_of, optional_of, records_of, text_of, texts_of

Retry = wire.Retry
"""What the caller may do with a call that did not pass.

- ``as_is``: nothing that changes the site was sent; run it again as it was.
- ``check_first``: the site may hold the write; look at the site before running it again.
- ``never``: the write landed, or whether it landed is yours to settle; do not send it again.
"""

_RETRIES = get_args(Retry)


@dataclass
class Cut:
    """A list or a text a reply cut: at its JSON pointer in ``data``, ``kept`` of its ``total`` items or characters."""

    at: str
    kept: int
    total: int
    unit: Literal["items", "chars"]
    """``items`` for a list, ``chars`` for a text."""

    @classmethod
    def of(cls, d: Mapping[str, Any]) -> "Cut":
        return cls(at=text_of(d, "at") or "", kept=int_of(d, "kept"), total=int_of(d, "total"), unit="chars" if d.get("unit") == "chars" else "items")


@dataclass
class AnswerField:
    """A field of an answer, by its path (``items[].price``), with the kind of value it holds and one of its values."""

    path: str
    kind: str
    example: Optional[str] = None

    @classmethod
    def of(cls, d: Mapping[str, Any]) -> "AnswerField":
        return cls(path=text_of(d, "path") or "", kind=text_of(d, "kind") or "", example=text_of(d, "example"))

    @classmethod
    def all_of(cls, fields: Any) -> List["AnswerField"]:
        """Each field record in a list the node answered, passing over anything that isn't one."""
        return [cls.of(f) for f in fields if isinstance(f, dict)] if isinstance(fields, list) else []


@dataclass
class AnswerFields:
    """Which of the answer's fields ``data`` holds (``returned``), and every other one by its path (``more``): pass the
    paths you want as ``fields`` on your next call, or ``["*"]`` for the whole answer."""

    returned: List[str]
    more: List[AnswerField]
    more_total: int
    whole: bool

    @classmethod
    def of(cls, d: Optional[Mapping[str, Any]]) -> Optional["AnswerFields"]:
        if not isinstance(d, dict):
            return None
        return cls(returned=texts_of(d, "returned"), more=AnswerField.all_of(d.get("more")), more_total=int_of(d, "more_total"), whole=d.get("whole") is True)


@dataclass
class Truncated:
    """An answer too big for a reply, cut down: where, how much, and where the whole of it is."""

    kept_bytes: int
    total_bytes: int
    cuts: List[Cut]
    whole: Optional[str]
    """The whole answer, as a file on the node's machine, when the node could keep it."""
    note: str

    @classmethod
    def of(cls, d: Optional[Mapping[str, Any]]) -> Optional["Truncated"]:
        if not isinstance(d, dict):
            return None
        return cls(
            kept_bytes=int_of(d, "kept_bytes"),
            total_bytes=int_of(d, "total_bytes"),
            cuts=[Cut.of(c) for c in records_of(d, "cuts")],
            whole=text_of(d, "whole"),
            note=text_of(d, "note") or "",
        )


@dataclass
class CallResult:
    """A call's answer. A call that did not pass is still a result, not a raised error: read ``retry``."""

    ok: bool
    ms: int
    data: Any
    """The site's answer: whole, unless ``truncated`` says what was cut."""
    error: Optional[str]
    paid_usdc: Optional[float]
    """What this call paid, in USDC (listed and network routes only; a failed call, or one from a body already
    fetched, pays nothing)."""
    possible_commit: bool
    """The site may now hold something this call wrote. The node never sends a failed write twice."""
    retry: Optional[Retry]
    """None from a node from before retry, or one that answers a value this client doesn't know."""
    remote: bool = False
    """Always False: every call runs on this node, a network route's body fetched and run here (``DoResult.how ==
    "network"`` and the result's ``network`` say a network route answered). Kept as a field so code that reads or
    passes it still runs."""
    truncated: Optional[Truncated] = None
    """Set when the answer was too big for a reply and was cut down; None when ``data`` is the whole answer."""
    fields: Optional[AnswerFields] = None
    """Which of the answer's fields ``data`` holds, and the rest by path; None from a node from before fields."""

    @property
    def paid_unb(self) -> Optional[float]:
        """Deprecated: the same amount as ``paid_usdc``, which it is despite the name. Kept so code written before fees
        were named for their currency still runs."""
        deprecated("CallResult.paid_unb", "read paid_usdc (the amount is USDC)")
        return self.paid_usdc

    @classmethod
    def of(cls, d: Mapping[str, Any]) -> "CallResult":
        # A node from before the field was named for its currency sends only `paid_unb`; the amount is USDC either way.
        paid = number_of(d, "paid_usdc") if "paid_usdc" in d else number_of(d, "paid_unb")
        return cls(
            ok=d.get("ok") is True,
            ms=int_of(d, "ms"),
            data=d.get("data"),
            error=text_of(d, "error"),
            paid_usdc=paid,
            possible_commit=d.get("possible_commit") is True,
            retry=choice_of(d, "retry", _RETRIES),
            truncated=optional_of(Truncated.of, d, "truncated"),
            fields=optional_of(AnswerFields.of, d, "fields"),
        )
