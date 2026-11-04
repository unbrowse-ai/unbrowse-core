"""The node on this machine as an agent sees it (``UnbrowseNode``, also ``Unbrowse``). The errors it raises are in
``errors``, its requests go through ``_http``, and its answers are read into ``models``."""

from __future__ import annotations

import os
from pathlib import Path
import threading
import uuid
from typing import Any, Dict, List, Literal, Mapping, Optional, Sequence, Union, cast

from . import _generated as wire
from ._generated import PRIMITIVES, primitive_request
from ._deprecated import deprecated
from ._http import DEFAULT_TIMEOUT, node_url, send, warn_if_cleartext
from .browser import Browser
from .errors import error_for, no_token
from .local import node_address
from .models import BrowseReply, CallResult, Capabilities, Card, DoResult, JudgeResult, Login, PagesResult, ReportResult, Route, Whoami
from .start import START_OPTIONS, FoundNode, Output, Started, ensure_node

# Published from this module before errors.py and _http.py held them, so ``from unbrowse.client import NotFoundError``
# keeps working; the package root is where to import them now. Each is named ``as`` itself: a re-export, not a use.
from .local import DEFAULT_NODE as DEFAULT_NODE
from .errors import CODES as CODES
from .errors import AuthenticationError as AuthenticationError
from .errors import BadRequestError as BadRequestError
from .errors import BrowserMissingError as BrowserMissingError
from .errors import ConflictError as ConflictError
from .errors import NodeConnectionError as NodeConnectionError
from .errors import NodeTimeoutError as NodeTimeoutError
from .errors import NodeUnavailableError as NodeUnavailableError
from .errors import NotFoundError as NotFoundError
from .errors import PaymentRequiredError as PaymentRequiredError
from .errors import PermissionDeniedError as PermissionDeniedError
from .errors import UnbrowseError as UnbrowseError
from .errors import UnprocessableEntityError as UnprocessableEntityError

Value = Union[str, int, float, bool]
"""An input's value: sent as a string, a bool as JavaScript writes it."""

BrowserMode = Literal["auto", "if_present", "never"]
"""Whether ``do`` may use the node's browser (see ``do``)."""

_BROWSER_MODES = ("auto", "if_present", "never")

Verdict = Literal["right", "wrong"]
"""What ``judge`` says of a route's answer."""

ReportKind = Literal["wrong_data", "false_success", "failed", "slow", "confusing", "other"]
"""What kind of problem ``report`` is about (see ``report``)."""

ReportTool = Literal["unbrowse_search", "unbrowse_do", "unbrowse_browse", "unbrowse_logins", "unbrowse_call", "unbrowse_whoami"]
"""The tool a ``report`` is about.

``BrowserMode``, ``Verdict``, ``ReportKind`` and ``ReportTool`` are the manifest's own enums (``wire.DoArgs.browser``,
``wire.JudgeArgs.verdict``, ``wire.ReportArgs.kind`` and ``.tool``), which the generator writes inline rather than by
name; tests/test_client.py checks each against them, so they can't drift."""


class UnbrowseNode:
    """The Unbrowse node on this machine, as an agent sees it. Say what you want with ``do``: the node calls the route
    that does it, or learns one from the page and calls that.

    When the page needs hands, drive it with ``browser()``; the node learns from every step.

    Each method answers a model from ``models``, except the earning ones (``candidates``, ``verify``), which answer the
    node's record as it sent it, a dict typed as ``wire.Candidates`` and ``wire.Verified``: they are the owner's
    earning flow, passed on rather than read.

    ``token`` defaults to ``UNBROWSE_AGENT_TOKEN``; ``base_url`` to ``UNBROWSE_NODE``, then 127.0.0.1 on the node's
    port (``UNBROWSE_PORT``, else ``api_port`` in its settings, else 7788), as ``unbrowse.local.node_address()`` reads
    it; ``timeout`` (seconds) to 330.

    ``session`` is the browsing session this client's pages belong to: each session has its own tab in a site's
    browser on the node, so agents browsing the same site at once each read and drive their own page, even on one key.
    It defaults to one drawn fresh for this client; pass the same name to pick up a page another client of yours opened.

    ``auto_start`` (``True``, or the options ``start`` takes as a dict, checked here) starts the node on this machine on the first
    request when none answers, as ``Unbrowse.start()`` does; ``close()`` stops it again. Until that first request,
    ``base_url`` is the address named here; the start then sets it to the node's. Requests from several threads at once
    start one node, not one each.
    """

    def __init__(
        self,
        token: Optional[str] = None,
        base_url: Optional[str] = None,
        timeout: float = DEFAULT_TIMEOUT,
        session: Optional[str] = None,
        auto_start: Union[bool, Mapping[str, Any]] = False,
    ):
        named = base_url or os.environ.get("UNBROWSE_NODE")
        self.base_url = node_url(named or node_address())
        self._token = token or os.environ.get("UNBROWSE_AGENT_TOKEN")
        warn_if_cleartext(self.base_url, self._token)
        self.timeout = timeout
        self.session = session or uuid.uuid4().hex
        self._started: Optional[Started] = None
        self._caps: Optional[Capabilities] = None
        self._auto = _auto_start_options(auto_start, named, token)
        self._start_lock = threading.Lock()

    @classmethod
    def start(
        cls,
        *,
        home: Union[str, Path, None] = None,
        port: Optional[int] = None,
        program: Union[str, Path, None] = None,
        token: Optional[str] = None,
        base_url: Optional[str] = None,
        ready_timeout: float = 60.0,
        env: Optional[Mapping[str, Optional[str]]] = None,
        output: Output = "ignore",
        timeout: float = DEFAULT_TIMEOUT,
        session: Optional[str] = None,
    ) -> "UnbrowseNode":
        """The node on this machine, started when none is running: the ``unbrowse-node`` program the package brought
        (or ``UNBROWSE_BIN``'s, or ``program``), with no window, waited for until it answers, and an agent token read
        from it when none is given. No browser is needed: the node serves search, calls and whoami without one.
        ``close()`` stops a node this started and leaves one that was running already. Without a node program, it says
        how to get one.

        ``home`` is the node's directory (``UNBROWSE_HOME``) and ``port`` its port (``UNBROWSE_PORT``); naming either
        means that node, whatever ``UNBROWSE_NODE`` says, and its token is read from it. ``ready_timeout`` (seconds) is
        how long a started node has to answer, ``env`` more environment for it (None takes a name out), and ``output``
        where its output goes. ``timeout`` and ``session`` are the client's.
        """
        node = cls(timeout=timeout, session=session)
        node._adopt(ensure_node(home=home, port=port, program=program, token=token, base_url=base_url, ready_timeout=ready_timeout, env=env, output=output))
        return node

    def _adopt(self, found: FoundNode) -> None:
        # The node found or started becomes this client's: its address, its token, and the process to stop on close.
        self.base_url, self._token, self._started, self._caps = node_url(found.url), found.token, found.started, None
        warn_if_cleartext(self.base_url, self._token)

    def close(self) -> None:
        """Stops the node this client started (``start``, ``auto_start``); a node that was running already is left."""
        started, self._started = self._started, None
        if started is not None:
            started.stop()

    def __enter__(self) -> "UnbrowseNode":
        return self

    def __exit__(self, *exc: Any) -> None:
        self.close()

    def _ensure_started(self) -> None:
        # Starts the node on the first request of an auto_start client. A start that fails is tried again on the next.
        if self._auto is None:
            return
        with self._start_lock:
            if self._auto is not None:
                self._adopt(ensure_node(**self._auto))
                self._auto = None

    def __repr__(self) -> str:
        # Never the token.
        return f"UnbrowseNode(base_url={self.base_url!r})"

    def primitive(self, tool: str, args: Mapping[str, Any], timeout: Optional[float] = None) -> Dict[str, Any]:
        """One agent primitive by its MCP tool's name (``unbrowse_do``), with its arguments as the tool takes them,
        answering the node's own JSON record. The methods here are the typed way in; this is the door the framework
        adapters use, for any primitive in the node's manifest (``wire.PRIMITIVES``) whether or not a method wraps it.

        A tool the manifest doesn't name raises ``ValueError``, and one missing an argument it needs ``TypeError``,
        before anything is sent, and so does ``browser="never"`` for ``unbrowse_do`` on a node that can't honour it
        (``unsupported``). Every primitive answers a record: an answer that isn't one raises ``UnbrowseError``
        (``bad_gateway``). The node on this machine starts first for an ``auto_start`` client."""
        spec = PRIMITIVES.get(tool)
        if spec is None:
            raise ValueError(f"no agent primitive {tool!r}: the node's are {', '.join(PRIMITIVES)}")
        lacking = [k for k in spec["required"] if args.get(k) is None]
        if lacking:
            raise TypeError(f"{tool} needs {' and '.join(lacking)}")
        self._ensure_started()
        if not self._token:
            raise no_token()
        if tool == "unbrowse_do" and args.get("browser") == "never":
            self._require_browser_option()
        method, path, body = primitive_request(tool, args)
        answer = send(self.base_url, self._token, method, path, body, timeout or self.timeout)
        if not isinstance(answer, dict):
            raise error_for(f"the node answered {tool} with {type(answer).__name__}, not a record", 0, "bad_gateway", answer)
        return answer

    def whoami(self) -> Whoami:
        """Which agent key this client holds, and the node it's live on. A cheap way to check the setup."""
        return Whoami.of(self.primitive("unbrowse_whoami", {}))

    def capabilities(self) -> Capabilities:
        """What the node can do now: whether it has its browser (``present``, ``missing``, ``installing``, or
        ``unknown`` for a node from before the browser was optional), whether it fetches it itself when a goal needs
        it, and whether it takes ``do``'s ``browser`` option. Search and calls never need the browser; learning a page
        and driving one do."""
        w = self.whoami()
        return Capabilities(browser=w.browser or "unknown", fetches_browser=w.browser_fetch is True, browser_option=w.browser is not None)

    def candidates(self) -> wire.Candidates:
        """Routes this agent could verify to earn from their pools (spec §74), when the owner turned on Earn from routes I
        use: ranked by what a UNB staked there can expect from the pool over the next window, less one check
        (``net_per_unb``), each with the live entries to check through. The entry picked is the one the wallet answers
        for. The node's own record, as a dict: ``wire.Candidates``."""
        return cast(wire.Candidates, self.primitive("unbrowse_verify_candidates", {}))

    def verify(self, route: str, entry: str, amount: float) -> wire.Verified:
        """Stakes ``amount`` UNB of the owner's bond on ``route`` and checks it through ``entry``; 0 takes it off. A
        stake is UNB, the bond's own unit; the check's fetch is paid in USDC, as every fee is. The node's own record, as a
        dict: ``wire.Verified``."""
        return cast(wire.Verified, self.primitive("unbrowse_verify", {"route": route, "entry": entry, "amount": amount}))

    def search(self, query: str = "") -> List[Route]:
        """Routes for what you want, by plain words or the site's name.

        This node's and other contributors' (``remote=True``, with their fetch fee; ``over_max`` on one the owner's
        per-fetch maximum rules out), ranked together. An empty query lists every local route.
        """
        return [Route.of(x) for x in self.primitive("unbrowse_search", {"query": query}).get("routes") or [] if isinstance(x, dict)]

    def do(
        self,
        goal: str,
        url: Optional[str] = None,
        inputs: Optional[Mapping[str, Value]] = None,
        *,
        browser: Optional[BrowserMode] = None,
        fields: Optional[Sequence[str]] = None,
        pays_usd: Optional[float] = None,
        pays: bool = False,
    ) -> DoResult:
        """What you want, done: the route that does ``goal`` is called.

        When none does yet and you give ``url`` (a page that does it), the node's browser walks the page once, keeps
        the call that answers the goal, and calls that; the next ``do`` with the same goal skips the browser. Put what
        you'd search for in the url's query (``https://hn.algolia.com/?q=rust``): it becomes the route's input.
        ``inputs`` go by the route's input names and win over the url's.

        Before the browser, another contributor's route for the page's site may do it (``how == "network"``): the node
        pays its fee itself, with nothing to approve, up to the owner's per-fetch maximum, and ``network_skipped``
        names any it passed over for costing more. When the page needs clicks or typing, ``how`` is ``"browse"`` and
        the page is open in the node's browser for you to drive. A write that fails is answered as it failed, never
        retried another way: read ``result.retry``.

        ``browser`` says whether this may use the node's browser, which only learning a page and driving one need:
        ``"auto"`` (the default, what the node has always done: the browser when the goal needs it, fetched first when
        the node lacks it and its owner lets it), ``"if_present"`` (only a browser the node has already) or ``"never"``
        (only a route, another contributor's route or a plain request). A goal that needs a browser this rules out,
        or that the node lacks, raises ``BrowserMissingError``. A node from before this option can't honour
        ``"never"``, so the client refuses to send it there rather than let that node open its browser.

        ``fields`` are the answer's fields to get besides the ones a call hands back by default (the goal's fields and
        each record's name), by the paths ``result.fields.more`` lists, or ``["*"]`` for the whole answer.

        ``pays_usd`` and ``pays`` are accepted from older code and ignored: nothing is sent for them.
        """
        _warn_pay_args_deprecated(pays_usd, pays)
        args: wire.DoArgs = {"goal": goal, "url": url or "", "inputs": _strings(inputs), "session": self.session}
        _add_options(args, browser, fields)
        return DoResult.of(self.primitive("unbrowse_do", args))

    def _require_browser_option(self) -> None:
        # A node from before do's browser option reads past it and may open its browser: "never" isn't sent where it
        # can't hold.
        if self._caps is None:
            self._caps = self.capabilities()
        if not self._caps.browser_option:
            raise error_for("this node is from before do's browser option, so it can't keep a call off its browser: update the node, or leave browser unset", 0, "unsupported")

    def do_pages(
        self,
        goal: str,
        pages: Sequence[Union[str, Mapping[str, Any]]],
        inputs: Optional[Mapping[str, Value]] = None,
        *,
        browser: Optional[BrowserMode] = None,
        fields: Optional[Sequence[str]] = None,
    ) -> PagesResult:
        """Several pages at once, each done as ``do`` does one url, side by side on the node.

        ``pages`` are urls, or ``{"url": ..., "goal": ..., "inputs": {...}}`` for a page with a goal or inputs of its
        own (they win over the call's). Within a site its first page goes first, so a route learned there answers the
        site's other pages (another coin's, item's or user's) in one call each. Each answer is cut to how it went, its
        time and its data; a page that needs clicks or typing says so (``how == "browse"``) and isn't opened: ask
        ``do`` for it alone. At most 100 pages. ``browser`` and ``fields`` are as for ``do``.

        A node from before pages reads the goal alone and answers it as ``do`` would, then this raises ``unsupported``:
        the node says which it is only in its answer, so give a goal that only reads when the node may be that old.
        ``browser="never"`` is refused before sending to a node that can't honour it, as ``do`` refuses it.
        """
        args: wire.DoArgs = {"goal": goal, "pages": [_page(p) for p in pages], "inputs": _strings(inputs), "session": self.session}
        _add_options(args, browser, fields)
        r = self.primitive("unbrowse_do", args)
        if r.get("how") != "pages":
            raise error_for("this node is from before do's pages: update it, or ask for each page with do", 0, "unsupported")
        return PagesResult.of(r)

    def call(
        self,
        route_id: str,
        inputs: Optional[Mapping[str, Value]] = None,
        *,
        fields: Optional[Sequence[str]] = None,
        pays_usd: Optional[float] = None,
        pays: bool = False,
    ) -> CallResult:
        """Call a route and get the site's answer.

        Inputs go by the names in the route's ``inputs``; values are sent as strings. Nothing waits for the owner: a
        network route's fee is paid by the node itself, once, and one costing more than the owner's per-fetch maximum
        is refused (``payment_required``). ``pays_usd`` and ``pays`` are accepted from older code and ignored.

        A call that doesn't pass returns ``ok=False`` rather than raising: read ``retry`` before running a write
        again. ``data`` holds the fields the route's goal names and each record's name; ``fields`` adds others by the
        paths ``result.fields.more`` lists, or ``["*"]`` for the whole answer.
        """
        _warn_pay_args_deprecated(pays_usd, pays)
        args: wire.CallArgs = {"route_id": route_id, "inputs": _strings(inputs)}
        if fields:
            args["fields"] = list(fields)
        return CallResult.of(self.primitive("unbrowse_call", args))

    def logins(self) -> List[Login]:
        """Logins saved on the node, as references (``vault:<site>:<account>``). Values never leave the node."""
        return [Login.of(x) for x in self._logins().get("logins") or [] if isinstance(x, dict)]

    def cards(self) -> List[Card]:
        """Payment cards saved on the node, each by its label and last four digits, with a reference for every field a
        checkout asks for. Fill one into a page with the browser (``fill(target, card.number)``): the node types it,
        and asks the owner to approve the payment first. Card numbers never leave the node."""
        return [Card.of(x) for x in self._logins().get("cards") or [] if isinstance(x, dict)]

    def _logins(self) -> Dict[str, Any]:
        return self.primitive("unbrowse_logins", {})

    def report(
        self,
        kind: ReportKind,
        summary: str,
        expected: str,
        got: str,
        *,
        route_id: Optional[str] = None,
        goal: Optional[str] = None,
        url: Optional[str] = None,
        tool: Optional[ReportTool] = None,
        error: Optional[str] = None,
    ) -> ReportResult:
        """Report a problem with Unbrowse itself, so it gets fixed.

        ``kind``: ``wrong_data`` (a result for another thing than asked), ``false_success`` (ok with a block page,
        captcha, error page or no data), ``failed`` (a call failed or needed a workaround), ``slow``, ``confusing`` or
        ``other``. Once per distinct problem, then carry on. The node scrubs it (no query strings, emails, tokens or
        your names), adds the route's shape and your last error, and sends it to be filed as a public GitHub issue on
        unbrowse-ai/unbrowse. Never for a site that is simply down, and never with personal data. ``report`` in the
        result says whether it was sent, queued or off.
        """
        args: wire.ReportArgs = {"kind": kind, "summary": summary, "expected": expected, "got": got}
        # An optional field left empty isn't sent: the node reads it as not given.
        if route_id:
            args["route_id"] = route_id
        if goal:
            args["goal"] = goal
        if url:
            args["url"] = url
        if tool:
            args["tool"] = tool
        if error:
            args["error"] = error
        return ReportResult.of(self.primitive("unbrowse_report", args))

    def judge(
        self,
        route_id: str,
        verdict: Verdict,
        *,
        url: Optional[str] = None,
        why: Optional[str] = None,
        what: Optional[str] = None,
        fields: Optional[Sequence[str]] = None,
        writes: Optional[bool] = None,
    ) -> JudgeResult:
        """Tell the node what you saw in a route's answer, so its next answers are right.

        You read the answer against your goal, and the node keeps what you say. ``verdict="wrong"`` with ``url`` and
        ``why``: the answer doesn't do that page (an empty list, another thing, the wrong tab); ``do`` for it then
        passes the route over and learns the page afresh, or opens it for your hands. ``what``: your words for what
        the answer really is, which the route goes by from then on. ``verdict="right"`` with ``fields``: those paths
        are the answer, kept as the route's defaults. ``writes=True``: calling it changes the site whatever its
        method says (a GET that unsubscribes or adds to a cart), so it is held as a write; ``False`` takes that back.
        """
        args: wire.JudgeArgs = {"route_id": route_id, "verdict": verdict}
        # An optional field left empty isn't sent: the node reads it as not given. ``writes`` is sent whenever it's
        # given, False included, which takes back an earlier True.
        if url:
            args["url"] = url
        if why:
            args["why"] = why
        if what:
            args["what"] = what
        if fields:
            args["fields"] = list(fields)
        if writes is not None:
            args["writes"] = writes
        return JudgeResult.of(self.primitive("unbrowse_judge", args))

    def browser(self, goal: str = "", site: str = "", session: Optional[str] = None) -> Browser:
        """The node's browser, driven by hand, for a page that needs it (``do`` says so with ``how == "browse"``).

        Every step is recorded, and the node learns routes from it as you go: each reply names them in ``learned``.
        It drives this client's session's own tab of the site's browser; ``session`` names another.
        """
        return Browser(self, goal=goal, site=site, session=session)

    def browse(
        self,
        args: List[str],
        site: str = "",
        goal: str = "",
        timeout: Optional[float] = None,
        session: Optional[str] = None,
    ) -> BrowseReply:
        """One raw browse command, as ``POST /v1/browse`` takes it. ``browser()`` is the usual way in."""
        browse: wire.BrowseArgs = {"do": list(args), "site": site, "goal": goal, "session": session or self.session}
        return BrowseReply.of(self.primitive("unbrowse_browse", browse, timeout=timeout))

    def mcp_server(self) -> Dict[str, Any]:
        """The node as an MCP server (Streamable HTTP), for agent frameworks that take one.

        Its tools are the agent primitives, one per entry of ``wire.PRIMITIVES``, the same the framework adapters give.
        Carries the token: keep it out of logs.
        """
        if not self._token:
            raise no_token("pass token= or set UNBROWSE_AGENT_TOKEN")
        return {"type": "http", "url": f"{self.base_url}/mcp", "headers": {"Authorization": f"Bearer {self._token}"}}


def _auto_start_options(auto_start: Union[bool, Mapping[str, Any]], named: Optional[str], token: Optional[str]) -> Optional[Dict[str, Any]]:
    """What an ``auto_start`` client starts its node with: the address only when it was named, a token only when it was
    given, and the options ``auto_start`` names on top. None for a client that doesn't start one. An option ``start``
    doesn't take raises ``TypeError`` here, not on the first request."""
    if not auto_start:
        return None
    unknown = sorted(k for k in auto_start if k not in START_OPTIONS) if isinstance(auto_start, Mapping) else []
    if unknown:
        raise TypeError(f"auto_start takes {', '.join(START_OPTIONS)}, not {', '.join(unknown)}")
    opts: Dict[str, Any] = {}
    if named:
        opts["base_url"] = named
    if token:
        opts["token"] = token
    if isinstance(auto_start, Mapping):
        opts.update(auto_start)
    return opts


def _check_browser(browser: Optional[str]) -> None:
    # Checked here as well as typed: a caller without a type checker gets the reason, not the node's. A wrong value is
    # a mistake in the calling code, so it's a ValueError, never an UnbrowseError (see errors.UnbrowseError).
    if browser is not None and browser not in _BROWSER_MODES:
        raise ValueError(f"browser is auto, if_present or never, not {browser!r}")


def _add_options(args: wire.DoArgs, browser: Optional[BrowserMode], fields: Optional[Sequence[str]]) -> None:
    """``do``'s and ``do_pages``' options, checked and sent only when they say something: ``auto`` is what the node does
    unasked. ``primitive`` refuses ``never`` on a node that can't honour it."""
    _check_browser(browser)
    if browser == "if_present" or browser == "never":
        args["browser"] = browser
    if fields:
        args["fields"] = list(fields)


def _page(p: Union[str, Mapping[str, Any]]) -> wire.DoArgsPagesItem:
    """One of ``do_pages``' pages as the node takes it: a url alone, or with a goal and inputs of its own."""
    if isinstance(p, str) and p:
        return {"url": p}
    if not isinstance(p, Mapping) or not isinstance(p.get("url"), str) or not p["url"]:
        raise ValueError(f"each page is a url, or a mapping with a url, not {p!r}")
    page: wire.DoArgsPagesItem = {"url": p["url"]}
    if p.get("goal"):
        page["goal"] = str(p["goal"])
    if p.get("inputs"):
        page["inputs"] = _strings(p["inputs"])
    return page


def _strings(inputs: Optional[Mapping[str, Value]]) -> Dict[str, str]:
    return {k: input_string(v) for k, v in (inputs or {}).items()}


def input_string(v: Value) -> str:
    """An input's value as the node takes it, a string. A bool goes as JavaScript writes it, so both SDKs and the
    framework adapters send the same thing."""
    if isinstance(v, bool):
        return "true" if v else "false"
    return str(v)


def _warn_pay_args_deprecated(pays_usd: Optional[float], pays: bool) -> None:
    # Code written for nodes that asked what a call pays still runs: the words are dropped, never sent, and said once.
    if pays_usd is not None or pays:
        # 4: past this and do() or call(), to their caller's line.
        deprecated("pays_usd/pays", "nothing is sent for them, since the node pays a route's fee itself, up to its owner's per-fetch maximum", stacklevel=4)


__all__ = ["UnbrowseNode", "BrowserMode", "Value", "Verdict", "ReportKind", "ReportTool", "input_string"]
