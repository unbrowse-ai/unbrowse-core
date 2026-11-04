"""Who the client is and what the node can do (``whoami``, ``capabilities``), and the vault's logins and cards, as references."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any, Literal, Mapping, Optional, Union, get_args

from .. import _generated as wire
from ._read import choice_of, flag_of, text_of

BrowserState = wire.BrowserState
"""Whether the node has its browser, as the node says: ``present``, ``missing`` or ``installing`` (fetching it now)."""

_BROWSER_STATES = get_args(BrowserState)


@dataclass
class Whoami:
    agent: str
    """The agent key's name."""
    address: str
    """The agent key's address on the chain."""
    node: str
    """The node's name."""
    browser: Optional[BrowserState] = None
    """Whether the node has its browser: ``present``, ``missing`` or ``installing``. None from a node from before the
    browser was optional."""
    browser_fetch: Optional[bool] = None
    """Whether the node fetches its browser itself the first time a goal needs it. None from an older node."""

    @classmethod
    def of(cls, d: Union[wire.Whoami, Mapping[str, Any]]) -> "Whoami":
        return cls(
            agent=text_of(d, "agent") or "",
            address=text_of(d, "address") or "",
            node=text_of(d, "node") or "",
            browser=choice_of(d, "browser", _BROWSER_STATES),
            browser_fetch=flag_of(d, "browser_fetch"),
        )


@dataclass
class Capabilities:
    """What the node can do now (``capabilities()``)."""

    browser: Union[BrowserState, Literal["unknown"]]
    """``present``, ``missing``, ``installing``, or ``unknown`` for a node from before the browser was optional (which
    always had one beside it)."""
    fetches_browser: bool
    """Whether the node fetches the browser itself the first time a goal needs it."""
    browser_option: bool
    """Whether the node takes ``do``'s ``browser`` option, and so honours ``"never"``."""


@dataclass
class Login:
    """A saved login, offered as a reference. The node never hands out the value."""

    ref: str
    """``vault:<site>:<account>``"""
    site: str
    code: Optional[str] = None
    """``vault:code:<site>:<account>``, when the vault makes this login's two-step codes."""

    @classmethod
    def of(cls, d: Union[wire.Login, Mapping[str, Any]]) -> "Login":
        return cls(ref=text_of(d, "ref") or "", site=text_of(d, "site") or "", code=text_of(d, "code"))


@dataclass
class Card:
    """A payment card saved on the node: what tells it apart, and a ``vault:card:<label>:<field>`` reference for each
    field a checkout asks for. The node types the card itself, after the owner approves the payment. Every field but
    ``label`` and ``last4`` is a reference, never the value: the number, expiry, cvv and name stay on the node, so
    printing a ``Card`` shows nothing secret."""

    label: str
    last4: str
    number: str
    """``vault:card:<label>:number``"""
    expiry: str
    """``vault:card:<label>:expiry``, which types MM/YY"""
    month: str
    """``vault:card:<label>:month``"""
    year: str
    """``vault:card:<label>:year``, which types YYYY"""
    yy: str
    """``vault:card:<label>:yy``"""
    cvv: str
    """``vault:card:<label>:cvv``"""
    name: str
    """``vault:card:<label>:name``"""

    @classmethod
    def of(cls, d: Union[wire.Card, Mapping[str, Any]]) -> "Card":
        return cls(**{k: text_of(d, k) or "" for k in ("label", "last4", "number", "expiry", "month", "year", "yy", "cvv", "name")})
