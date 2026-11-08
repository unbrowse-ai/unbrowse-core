"""The node as its owner sees it: everything the Unbrowse window does, over ``POST /owner/{command}``."""

from __future__ import annotations

import json
import math
import os
import urllib.parse
import warnings
from typing import Any, Callable, Dict, Iterator, Optional, Tuple, Union

from . import _generated as wire
from ._generated import OwnerCommands
from ._http import DEFAULT_NODE, DEFAULT_TIMEOUT, error_for, send, unreachable

# ``bounty.minimum``: a bounty stake is a whole number of this many UNB (spec §80, ``Bounties.UNIT``).
BOUNTY_UNIT = wire.BOUNTY_UNIT


def check_bounty_amount(amount: float) -> None:
    """Raise ``BadRequestError`` unless ``amount`` is a whole, positive number of ``BOUNTY_UNIT`` UNB (1,000, 2,000, …):
    the stake the bounties take. ``bounty_post`` checks it before anything is sent."""
    number = isinstance(amount, (int, float)) and not isinstance(amount, bool) and math.isfinite(amount)
    if not number or amount <= 0 or amount % BOUNTY_UNIT != 0:
        unit = f"{BOUNTY_UNIT:,}"
        raise error_for(f"a bounty stake is a whole number of {unit} UNB ({unit}, {BOUNTY_UNIT * 2:,}, {BOUNTY_UNIT * 3:,}, …); {amount} isn't one", 0, "bad_request")


class UnbrowseOwner(OwnerCommands):
    """The node as its owner sees it: routes, agent keys, the vault, settings (the per-fetch maximum agents spend up to
    among them), the wallet and the chain. Records come back as the node's own snake-case dicts, ready to send back
    (``save_settings(settings)``).

    One method per command comes from the node's own list of them (``OwnerCommands``, generated from agent-api.json),
    named as the node names the command (``agents_list``, ``agent_create``); this class adds the live events, a walk's
    picture, and a few helpers.

    ``token`` is the owner's token, or how to read it, and defaults to ``UNBROWSE_OWNER_TOKEN``. The node writes a fresh
    one to ``~/.unbrowse/owner.token`` every start, so a token held as text is refused from its next start: pass
    ``unbrowse.local.owner_token`` itself, not what it answers, and each request reads the file. With none, requests go
    unsigned, for a proxy in front of the node that signs them. ``base_url`` defaults to ``UNBROWSE_NODE``, then
    http://127.0.0.1:7788; ``timeout`` (seconds) to 330.

    The owner's token can do anything on the node, the vault included. Keep it on this machine.
    """

    def __init__(self, token: Union[str, Callable[[], Optional[str]], None] = None, base_url: Optional[str] = None, timeout: float = DEFAULT_TIMEOUT):
        self.base_url = (base_url or os.environ.get("UNBROWSE_NODE") or DEFAULT_NODE).rstrip("/")
        self._given = token or os.environ.get("UNBROWSE_OWNER_TOKEN")
        self.timeout = timeout

    @property
    def _token(self) -> Optional[str]:
        return self._given() if callable(self._given) else self._given

    def __repr__(self) -> str:
        # Never the token.
        return f"UnbrowseOwner(base_url={self.base_url!r})"

    def command(self, name: str, args: Optional[Dict[str, Any]] = None) -> Any:
        """Any owner command by the node's name for it, with its arguments as the node takes them:
        ``command("activity", {"limit": 50})``."""
        return send(self.base_url, self._token, "POST", f"/owner/{urllib.parse.quote(name, safe='')}", args or {}, self.timeout)

    def address(self) -> str:
        """This node's own address alone: where to send it gas (``identity``)."""
        return self.identity()["address"]

    # The generated method takes (name, cap_usdc, days) positionally; this one also takes the cap's old name.
    def agent_create(self, name: str, cap_usdc: Optional[float] = None, days: Optional[int] = None, cap_unb: Optional[float] = None) -> wire.NewAgent:  # type: ignore[override]
        """Make an agent key: ``cap_usdc`` is the most it spends a day, in USDC, and ``days`` how long it lasts. Its setup
        is answered once. ``cap_unb`` is the same cap under its old name, deprecated."""
        if cap_unb is not None:
            warnings.warn("agent_create(cap_unb=...) is deprecated: pass cap_usdc (the amount is USDC)", DeprecationWarning, stacklevel=2)
        cap = cap_usdc if cap_usdc is not None else cap_unb
        if cap is None or days is None:
            raise TypeError("agent_create needs name, cap_usdc and days")
        # The cap goes under its old name too, the one a node from before the rename reads; the amount is USDC either way.
        return self.command("agent_create", {"name": name, "cap_usdc": cap, "cap_unb": cap, "days": days})

    def set_max_fetch(self, usdc: float) -> wire.Settings:
        """Set the most the node pays, in USDC, to fetch one route another contributor lists (0 uses only free routes and
        the node's own). Agents spend up to it on their own; nothing asks the owner."""
        settings = self.settings()
        settings["max_fetch_usdc"] = usdc
        return self.save_settings(settings)

    def set_auto_stake(self, unb: float) -> wire.Settings:
        """Earn from routes I use (spec §74, §76.1 item 3): ``unb`` is the budget, the most UNB the node stakes
        on the routes its agents pay for, or pick to verify; 0 turns it off. It starts at 0 and has no default: on with no
        budget is refused, naming the budget, because the node never picks one. Nothing can take the stake: its only risk
        is a route losing its demand (``backing()`` lists what it backs, and says so)."""
        self.earn_from_use(unb != 0, None if unb == 0 else unb)
        return self.settings()

    def bounty_post(self, intent: str, amount: float) -> wire.BountyDone:
        """Stake ``amount`` UNB from the wallet on ``intent``, a route that doesn't exist yet ("index facebook"): a whole
        number of 1,000 UNB, no fee, no deadline. Only you release it, by a named call: ``bounty_verify(id, report)``
        makes your next passed paid call to that report's route name the stake and the report, and the stake is released
        when that call is claimed (spec §84); a declined report never releases. Answer each report within 30 epochs (a
        named call, or ``bounty_decline``, which declines the report named, or every live report in one batch), or anyone
        may burn it. An amount that isn't whole thousands is refused here, before anything reaches the node."""
        check_bounty_amount(amount)
        return super().bounty_post(intent, amount)

    def frame(self, walk: str = "") -> bytes:
        """The latest picture of a walk as JPEG bytes; the newest walk's when ``walk`` is left out."""
        res = send(self.base_url, self._token, "GET", f"/owner/frame?walk={urllib.parse.quote(walk, safe='')}", None, self.timeout, raw=True)
        try:
            with res:
                return res.read()
        except OSError as e:  # timeouts and resets included
            # The picture stopped part way: said as any request that got no answer is.
            raise unreachable(self.base_url, e, self.timeout) from None

    def events(self) -> Iterator[Tuple[str, Any]]:
        """The node's live events over ``GET /owner/events``, as ``(name, payload)`` pairs, the payload parsed as JSON.

        One connection: ``("open", None)`` comes first, and the pairs end when the node closes it (a restart). Call it
        again then, and refetch what you show, since events sent while the line was down are gone. The restarted node
        has a fresh token, so that takes a client that reads its token (``token=owner_token``): with one held as text
        the call raises ``AuthenticationError``. Close the generator to hang up."""
        # No timeout: the line stays open for as long as the node sends.
        res = send(self.base_url, self._token, "GET", "/owner/events", None, None, raw=True)
        with res:
            yield "open", None
            name, data = "message", []
            for line in self._lines(res):
                if not line:
                    if data:
                        text = "\n".join(data)
                        try:
                            payload: Any = json.loads(text)
                        except ValueError:
                            payload = text
                        yield name, payload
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

    def _lines(self, res: Any) -> Iterator[str]:
        """The stream's lines, as text. A line that breaks part way is said as any request that got no answer is."""
        try:
            for raw in res:
                yield raw.decode("utf-8", "replace").rstrip("\r\n")
        except OSError as e:  # timeouts and resets included
            raise unreachable(self.base_url, e, None) from None
