"""What the node answers, as typed values. Field names follow Python; the wire format is the node's snake case.

Each ``of`` reads the node's wire record, typed by ``_generated`` (from the node's agent-api.json), so a type checker
sees a field the node renames or drops; the fallbacks are for a node older than the manifest. A field of another type
than the manifest's reads as left out.

By what they answer: ``route`` (search's routes), ``call`` (a call's answer), ``do`` (what ``do`` did), ``replies``
(browsing, reports, judgments) and ``account`` (whoami, capabilities, the vault's references)."""

from .account import BrowserState, Capabilities, Card, Login, Whoami
from .call import AnswerField, AnswerFields, CallResult, Cut, Retry, Truncated
from .do import DoResult, NetworkEntry, NetworkOffers, NetworkSkipped, OfferedEntry, PageAnswer, PagesResult, PaymentRefused, RouteFailure, SkippedEntry
from .replies import BrowseReply, JudgeResult, LearnedRoute, ReportResult, WrongPage
from .route import Reputation, Route, RouteInput

__all__ = [
    "BrowserState",
    "Retry",
    "RouteInput",
    "Reputation",
    "Route",
    "Cut",
    "AnswerField",
    "AnswerFields",
    "Truncated",
    "CallResult",
    "RouteFailure",
    "SkippedEntry",
    "NetworkSkipped",
    "OfferedEntry",
    "NetworkOffers",
    "PaymentRefused",
    "NetworkEntry",
    "PageAnswer",
    "PagesResult",
    "DoResult",
    "LearnedRoute",
    "BrowseReply",
    "ReportResult",
    "WrongPage",
    "JudgeResult",
    "Whoami",
    "Capabilities",
    "Login",
    "Card",
]
