"""The node as its owner sees it: everything the Unbrowse window does, over ``POST /owner/{command}``."""

from __future__ import annotations

import json
import math
import os
import urllib.parse
from typing import Any, Dict, Iterable, Iterator, List, Optional, Tuple, cast

from . import _generated as wire
from ._generated import OwnerCommands
from ._deprecated import deprecated
from ._http import DEFAULT_TIMEOUT, node_failures, node_url, send, warn_if_cleartext
from .errors import AuthenticationError, error_for
from .local import node_address

# ``bounty.minimum``: a bounty stake is a whole number of this many UNB (spec §80, ``Bounties.UNIT``).
BOUNTY_UNIT = 1000


def _is_bounty_amount(amount: object) -> bool:
    if isinstance(amount, bool) or not isinstance(amount, (int, float)):
        return False
    if not math.isfinite(amount) or amount <= 0 or amount != int(amount):
        return False
    return int(amount) % BOUNTY_UNIT == 0


def check_bounty_amount(amount: float) -> None:
    """Raise ``BadRequestError`` unless ``amount`` is a whole, positive number of ``BOUNTY_UNIT`` UNB (1,000, 2,000, …):
    the stake the bounties take. ``bounty_post`` checks it before anything is sent, so the error has status 0."""
    if not _is_bounty_amount(amount):
        raise error_for(f"a bounty stake is a whole number of 1,000 UNB (1,000, 2,000, 3,000, …); {amount} isn't one", 0, "bad_request")


class UnbrowseOwner(OwnerCommands):
    """The node as its owner sees it: routes, agent keys, the vault, settings (the per-fetch maximum agents spend up to
    among them), the wallet and the chain. Records come back as the node's own snake-case dicts, ready to send back
    (``save_settings(settings)``).

    One method per command comes from the node's own list of them (``OwnerCommands``, generated from agent-api.json),
    named as the node names the command (``agents_list``, ``agent_create``); this class adds the live events, a walk's
    picture, and a few helpers.

    ``token`` defaults to ``UNBROWSE_OWNER_TOKEN``: the node writes a fresh one to ``~/.unbrowse/owner.token`` every
    start, which ``unbrowse.local.owner_token()`` reads. With none, requests go unsigned, for a proxy in front of the
    node that signs them; a node that refuses one raises ``AuthenticationError`` saying where the token is. ``base_url`` defaults to ``unbrowse.local.node_address()``: ``UNBROWSE_NODE``, else 127.0.0.1 on the node's port; ``timeout``
    (seconds) to 330.

    The owner's token can do anything on the node, the vault included. Keep it on this machine.
    """

    def __init__(self, token: Optional[str] = None, base_url: Optional[str] = None, timeout: float = DEFAULT_TIMEOUT):
        self.base_url = node_url(base_url or node_address())
        self._token = token or os.environ.get("UNBROWSE_OWNER_TOKEN")
        warn_if_cleartext(self.base_url, self._token)
        self.timeout = timeout

    def __repr__(self) -> str:
        # Never the token.
        return f"UnbrowseOwner(base_url={self.base_url!r})"

    def _send(self, method: str, path: str, body: Optional[Dict[str, Any]], timeout: Optional[float], raw: bool = False) -> Any:
        try:
            return send(self.base_url, self._token, method, path, body, timeout, raw=raw)
        except AuthenticationError as e:
            if self._token:
                raise
            # Unsigned, and no proxy signed it: say where the token is rather than only that the node refused.
            raise error_for(
                f"{e.message}: no owner token was sent. Pass token=, set UNBROWSE_OWNER_TOKEN, or read the node's with unbrowse.local.owner_token()",
                e.status,
                e.code,
                e.body,
            ) from None

    def command(self, name: str, args: Optional[Dict[str, Any]] = None, timeout: Optional[float] = None) -> Any:
        """Any owner command by the node's name for it, with its arguments as the node takes them:
        ``command("activity", {"limit": 50})``. ``timeout`` (seconds) is this request's, else the client's.

        Unlike ``UnbrowseNode.primitive``, the name isn't checked against the manifest first: this is the way to a
        command a newer node has before this client does, and the node answers an unknown one with ``NotFoundError``.
        Some commands answer nothing (None); an answer that isn't JSON raises ``UnbrowseError`` (``bad_gateway``)."""
        return self._send("POST", f"/owner/{urllib.parse.quote(name, safe='')}", args or {}, timeout or self.timeout)

    def address(self) -> str:
        """This node's own address alone: where to send it gas (``identity``)."""
        return self.identity()["address"]

    def agent_create(self, name: str, cap_usdc: Optional[float] = None, days: Optional[int] = None, cap_unb: Optional[float] = None) -> wire.NewAgent:
        """Make an agent key: ``cap_usdc`` is the most it spends a day, in USDC, and ``days`` how long it lasts; both are
        needed. Its setup is answered once. ``cap_unb`` is the same cap under its old name, deprecated: the signature
        takes ``cap_usdc`` as optional only so that code passing ``cap_unb`` instead still runs."""
        if cap_unb is not None:
            deprecated("agent_create(cap_unb=...)", "pass cap_usdc (the amount is USDC)")
        cap = cap_usdc if cap_usdc is not None else cap_unb
        if cap is None or days is None:
            lacking = [n for n, v in (("cap_usdc", cap), ("days", days)) if v is None]
            raise TypeError(f"agent_create() missing required argument{'s' if len(lacking) > 1 else ''}: {' and '.join(lacking)}")
        # The cap goes under its old name too, the one a node from before the rename reads; the amount is USDC either way.
        return super().agent_create(name, cap, days, cap_unb=cap)

    def set_max_fetch(self, usdc: float) -> wire.Settings:
        """Set the most the node pays, in USDC, to fetch one route another contributor lists (0 uses only free routes and
        the node's own). Agents spend up to it on their own; nothing asks the owner."""
        # The settings as the node answers them are the settings it takes back, with the one field changed.
        settings = cast(wire.SaveSettingsSettings, {**self.settings(), "max_fetch_usdc": usdc})
        return self.save_settings(settings)

    def set_auto_stake(self, unb: float) -> wire.Settings:
        """Earn from routes I use (spec §74, §76.1 item 3): ``unb`` is the budget in UNB, the bond's own unit (fees, caps
        and the per-fetch maximum are USDC; stakes are UNB), the most UNB of the bond the node stakes
        on the routes its agents pay for, or pick to verify; 0 turns it off. It starts at 0 and has no default: on with no
        budget is refused, naming the budget, because the node never picks one. The stake is backing: a fraud proof on an
        entry the agents checked through can take it and mark the wallet (``backing()`` lists what it backs, and says so)."""
        self.earn_from_use(unb != 0, unb or None)
        return self.settings()

    def bounty_post(self, intent: str, amount: float) -> wire.BountyDone:
        """Stake ``amount`` UNB from the wallet on ``intent``, a route that doesn't exist yet ("index facebook"): a whole
        number of 1,000 UNB, no fee, no deadline. Only you release it, naming the report that answered it, with your own
        passed paid call to that report's route (``bounty_verify(id, report)``); a declined report never releases. Answer
        each report within 30 epochs (``bounty_verify``, or ``bounty_decline``, which declines through the report named), or
        anyone may burn it. An amount that isn't whole thousands is refused here, before anything reaches the node."""
        check_bounty_amount(amount)
        return super().bounty_post(intent, amount)

    def frame(self, walk: str = "") -> bytes:
        """The latest picture of a walk as JPEG bytes; the newest walk's when ``walk`` is left out."""
        res = self._send("GET", f"/owner/frame?walk={urllib.parse.quote(walk, safe='')}", None, self.timeout, raw=True)
        with res, node_failures(self.base_url, self.timeout):
            return bytes(res.read())

    def events(self) -> Iterator[Tuple[str, Any]]:
        """The node's live events over ``GET /owner/events``, as ``(name, payload)`` pairs, the payload parsed as JSON.

        One connection: ``("open", None)`` comes first, and the pairs end when the node closes it (a restart). Call it
        again then, and refetch what you show, since events sent while the line was down are gone. Close the
        generator to hang up."""
        # No timeout: the line stays open for as long as the node sends. A read that fails is the node's failure too.
        res = self._send("GET", "/owner/events", None, None, raw=True)
        with res, node_failures(self.base_url, None):
            yield "open", None
            yield from sse_events(res)


def sse_events(lines: Iterable[bytes]) -> Iterator[Tuple[str, Any]]:
    """Server-sent events as ``(name, payload)`` pairs, from the lines of the stream: the payload parsed as JSON, or
    the text when it isn't JSON. An event with no name is ``message``; comment lines are passed over."""
    name = "message"
    data: List[str] = []
    for raw in lines:
        line = raw.decode("utf-8", "replace").rstrip("\r\n")
        if not line:
            if data:
                yield name, _payload("\n".join(data))
            name, data = "message", []
            continue
        if line.startswith(":"):
            continue
        field, _, value = line.partition(":")
        value = value[1:] if value.startswith(" ") else value
        if field == "event":
            name = value
        elif field == "data":
            data.append(value)


def _payload(text: str) -> Any:
    try:
        return json.loads(text)
    except ValueError:
        return text


__all__ = ["UnbrowseOwner", "BOUNTY_UNIT", "check_bounty_amount", "sse_events"]
