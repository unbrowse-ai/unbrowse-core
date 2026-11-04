"""Python client for the Unbrowse node on your machine: say what you want from a website and get the site's own answer,
and drive the node's browser by hand when a page needs it. ``UnbrowseOwner`` runs the node as its owner; ``wire`` holds
the node's records as they cross the wire, generated from its agent-api.json. ``wire`` is an attribute of the package
(``from unbrowse import wire``), the generated module under the name it's used by, not a module to import from."""

from . import _generated as wire
from ._generated import OwnerCommands as OwnerCommands  # the generated base UnbrowseOwner extends; import UnbrowseOwner
from .local import DEFAULT_NODE
from .browser import Browser
from .client import BrowserMode, UnbrowseNode
from .errors import (
    AuthenticationError,
    BadRequestError,
    BrowserMissingError,
    ConflictError,
    NodeConnectionError,
    NodeTimeoutError,
    NodeUnavailableError,
    NotFoundError,
    PaymentRequiredError,
    PermissionDeniedError,
    UnbrowseError,
    UnprocessableEntityError,
)
from .models import AnswerField, AnswerFields, BrowseReply, BrowserState, CallResult, Capabilities, Card, Cut, DoResult, JudgeResult, LearnedRoute, Login, NetworkEntry, NetworkOffers, NetworkSkipped, OfferedEntry, PageAnswer, PagesResult, PaymentRefused, ReportResult, Reputation, Retry, Route, RouteFailure, RouteInput, SkippedEntry, Truncated, Whoami, WrongPage
from .owner import BOUNTY_UNIT, UnbrowseOwner, check_bounty_amount

# The familiar name: ``Unbrowse()`` reads UNBROWSE_AGENT_TOKEN and UNBROWSE_NODE, as ``OpenAI()`` reads its key.
Unbrowse = UnbrowseNode

__version__ = "0.1.0"

__all__ = [
    "Unbrowse",
    "UnbrowseNode",
    "UnbrowseOwner",
    "BOUNTY_UNIT",
    "check_bounty_amount",
    "wire",
    "UnbrowseError",
    "BadRequestError",
    "AuthenticationError",
    "PaymentRequiredError",
    "PermissionDeniedError",
    "NotFoundError",
    "ConflictError",
    "UnprocessableEntityError",
    "BrowserMissingError",
    "NodeUnavailableError",
    "NodeConnectionError",
    "NodeTimeoutError",
    "Browser",
    "BrowserMode",
    "BrowserState",
    "DEFAULT_NODE",
    "Route",
    "RouteInput",
    "CallResult",
    "Cut",
    "Truncated",
    "AnswerField",
    "AnswerFields",
    "Retry",
    "DoResult",
    "PageAnswer",
    "PagesResult",
    "RouteFailure",
    "NetworkEntry",
    "NetworkOffers",
    "NetworkSkipped",
    "OfferedEntry",
    "PaymentRefused",
    "Reputation",
    "SkippedEntry",
    "LearnedRoute",
    "BrowseReply",
    "Whoami",
    "Capabilities",
    "JudgeResult",
    "WrongPage",
    "ReportResult",
    "Login",
    "Card",
]
