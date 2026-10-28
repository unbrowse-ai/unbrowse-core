"""Python client for the Unbrowse node on your machine: say what you want from a website and get the site's own answer,
and drive the node's browser by hand when a page needs it."""

from .browser import Browser
from .client import DEFAULT_NODE, UnbrowseError, UnbrowseNode
from .models import BrowseReply, CallResult, DoResult, LearnedRoute, Login, Retry, Route, RouteFailure, RouteInput, Whoami

__version__ = "0.1.0"

__all__ = [
    "UnbrowseNode",
    "UnbrowseError",
    "Browser",
    "DEFAULT_NODE",
    "Route",
    "RouteInput",
    "CallResult",
    "Retry",
    "DoResult",
    "RouteFailure",
    "LearnedRoute",
    "BrowseReply",
    "Whoami",
    "Login",
]
