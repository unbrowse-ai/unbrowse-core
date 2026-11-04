"""What the node answers, as typed values. Field names follow Python; the wire format is the node's snake case.

Each ``of`` reads the node's wire record as a ``Mapping[str, Any]``, field by field through ``_read``, by the names
``wire`` (``from unbrowse import wire``, generated from the node's agent-api.json) gives them; a test checks those names against the
manifest's. A field missing or of another type than the manifest's reads as left out, and the fallbacks are for a node
older than the manifest.

By what they answer: ``route`` (search's routes), ``call`` (a call's answer), ``do`` (what ``do`` did), ``browse`` (a
browse command's reply), ``feedback`` (reports and judgments) and ``account`` (whoami, capabilities, the vault's
references). ``_read`` holds the field readers they all use."""

from .account import BrowserState, Capabilities, Card, Login, Whoami
from .call import AnswerField, AnswerFields, CallResult, Cut, Retry, Truncated
from .do import DoHow, DoResult, NetworkEntry, NetworkOffers, NetworkSkipped, OfferedEntry, PageAnswer, PagesResult, PaymentRefused, RouteFailure, SkippedEntry
from .browse import BrowseReply, LearnedRoute, OwnerAnswer
from .feedback import JudgeResult, ReportResult, WrongPage
from .route import Reputation, Route, RouteInput

__all__ = [
    "BrowserState",
    "Retry",
    "DoHow",
    "OwnerAnswer",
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
