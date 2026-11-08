"""The agent's client: what an agent asks the node, and what it answers, as typed values."""

from __future__ import annotations

import os
import threading
import uuid
import warnings
from typing import Any, Dict, List, Literal, Mapping, Optional, Sequence, Union

from . import _generated as wire
from ._generated import primitive_request
from ._http import (  # noqa: F401 - the errors are this module's too, as they were before _http held them
    DEFAULT_NODE,
    DEFAULT_TIMEOUT,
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
    error_for,
    no_agent_token,
    send,
)
from .browser import Browser
from .models import BrowseReply, CallResult, Capabilities, Card, DoResult, JudgeResult, LinkPreview, Login, PagesResult, ReportResult, Route, Whoami
from .start import Started, find_or_start

BrowserUse = Literal["auto", "if_present", "never"]
"""How a call may use the node's browser (``do``'s ``browser``)."""

# What a client keeps for itself of the options ``start`` takes; the rest say how to find or start the node.
_CLIENT_OPTIONS = ("timeout", "session")

Value = Union[str, int, float, bool]


class UnbrowseNode:
    """The Unbrowse node on this machine, as an agent sees it. Say what you want with ``do``: the node calls the route
    that does it, or learns one from the page and calls that.

    When the page needs hands, drive it with ``browser()``; the node learns from every step.

    ``token`` defaults to ``UNBROWSE_AGENT_TOKEN``; ``base_url`` to ``UNBROWSE_NODE``, then http://127.0.0.1:7788;
    ``timeout`` (seconds) to 330.

    ``session`` is the browsing session this client's pages belong to: each session has its own tab in a site's
    browser on the node, so agents browsing the same site at once each read and drive their own page, even on one key.
    It defaults to one drawn fresh for this client; pass the same name to pick up a page another client of yours opened.

    ``auto_start`` (``True``, or the options ``start`` takes as a dict) starts the node on this machine on the first
    request when none answers, as ``Unbrowse.start()`` does; ``close()`` stops it again, and the next request starts it
    again.
    """

    def __init__(
        self,
        token: Optional[str] = None,
        base_url: Optional[str] = None,
        timeout: Optional[float] = None,
        session: Optional[str] = None,
        auto_start: Union[bool, Mapping[str, Any]] = False,
    ):
        given: Dict[str, Any] = dict(auto_start) if isinstance(auto_start, Mapping) else {}
        # The client's own options may come in auto_start too, as start() takes them; the ones passed here win.
        own = {k: given.pop(k) for k in _CLIENT_OPTIONS if k in given}
        named = base_url or os.environ.get("UNBROWSE_NODE")
        self.base_url = (named or DEFAULT_NODE).rstrip("/")
        self._token = token or os.environ.get("UNBROWSE_AGENT_TOKEN")
        self.timeout: float = timeout if timeout is not None else own.get("timeout", DEFAULT_TIMEOUT)
        self.session = session or own.get("session") or uuid.uuid4().hex
        # The node process this client started, which ``close()`` stops.
        self._started: Optional[Started] = None
        self._caps: Optional[Capabilities] = None
        # The node ``_find_options`` found or started, as far as this client has seen, is still there.
        self._found = False
        # One start at a time: a request made during one waits for it, and ``close`` stops what it brought.
        self._starting = threading.Lock()
        # How to find or start the node (``find_or_start``'s options); None when this client never starts one. The
        # address goes to it only when it was named, and a token only when it was given.
        self._find_options: Optional[Dict[str, Any]] = None
        if auto_start:
            self._find_options = dict(given)
            if named:
                self._find_options.setdefault("base_url", named)
            if token:
                self._find_options.setdefault("token", token)

    @classmethod
    def start(
        cls,
        *,
        home: Union[str, os.PathLike, None] = None,
        port: Optional[int] = None,
        program: Union[str, os.PathLike, None] = None,
        token: Optional[str] = None,
        base_url: Optional[str] = None,
        ready_timeout: float = 60.0,
        env: Optional[Mapping[str, Optional[str]]] = None,
        output: Literal["ignore", "inherit"] = "ignore",
        timeout: float = DEFAULT_TIMEOUT,
        session: Optional[str] = None,
    ) -> "UnbrowseNode":
        """The node on this machine, started when none is running: the ``unbrowse-node`` program the package brought
        (or ``UNBROWSE_BIN``'s, or ``program``), with no window, waited for until it answers, and an agent token read
        from it when none is given. No browser is needed: the node serves search, calls and whoami without one.
        ``close()`` stops a node this started and leaves one that was running already. Without a node program, it says
        how to get one. A node that goes away later is brought back as ``auto_start`` does.

        Takes ``home`` (``UNBROWSE_HOME``), ``port`` (``UNBROWSE_PORT``), ``program``, ``token``, ``base_url``,
        ``ready_timeout`` (seconds, 60), ``env`` (more environment for the node), ``output`` (``"ignore"`` or
        ``"inherit"``), and the client's ``timeout`` and ``session``.
        """
        find = dict(home=home, port=port, program=program, token=token, base_url=base_url, ready_timeout=ready_timeout, env=env, output=output)
        found_url, found_token, started = find_or_start(**find)
        node = cls(token=found_token, base_url=found_url, timeout=timeout, session=session)
        node._started, node._find_options, node._found = started, find, True
        return node

    def close(self) -> None:
        """Stops the node this client started (``start``, ``auto_start``); a node that was running already is left. A
        start still running finishes first, so its node is stopped too. A later request starts the node again, as the
        first one did."""
        with self._starting:
            started, self._started = self._started, None
            self._found = False
        if started is not None:
            started.stop()

    def __enter__(self) -> "UnbrowseNode":
        return self

    def __exit__(self, *exc: Any) -> None:
        self.close()

    def _ensure_started(self) -> None:
        """Finds the node, when ``auto_start`` says to: the first time a request needs it, and again once it has gone. A
        node this client started is known gone by its process, so the request waits for the next one. One started
        elsewhere shows only as a request that couldn't reach it (``_request``), which is answered as it failed: it may
        have been a write, and the node that takes the next request is a new one."""
        if self._find_options is None:
            return
        with self._starting:
            if self._found and not (self._started is not None and self._started.exited):
                return
            if self._started is not None:
                # Its process has gone; this takes it off the list of what ends with the script.
                self._started.stop()
                self._started = None
            base_url, token, started = find_or_start(**self._find_options)
            self.base_url, self._token, self._started, self._caps = base_url.rstrip("/"), token, started, None
            self._found = True

    def __repr__(self) -> str:
        # Never the token.
        return f"UnbrowseNode(base_url={self.base_url!r})"

    def _request(self, method: str, path: str, body: Optional[Dict[str, Any]] = None, timeout: Optional[float] = None) -> Any:
        self._ensure_started()
        if not self._token:
            raise no_agent_token()
        try:
            return send(self.base_url, self._token, method, path, body, timeout or self.timeout)
        except UnbrowseError as e:
            if e.code == "unreachable" and self._started is None:
                self._found = False
            raise

    def _primitive(self, tool: str, args: Mapping[str, Any], timeout: Optional[float] = None) -> Any:
        """One agent primitive, as its ``/v1`` route takes it (``_generated.PRIMITIVES``), answering the wire record.
        The framework tools call through here too, so what holds for ``do`` holds for theirs: ``browser="never"`` is
        never sent to a node that can't keep it."""
        if tool == "unbrowse_do" and args.get("browser") == "never":
            self._require_browser_option()
        method, path, body = primitive_request(tool, args)
        answer = self._request(method, path, body, timeout=timeout)
        # Every primitive answers a record; nothing at all came from something else on the node's address.
        if answer is None:
            raise error_for(f"the node answered {tool} with nothing", 0, "unsupported")
        return answer

    def _require_browser_option(self) -> None:
        """Raises unless the node takes ``do``'s ``browser`` option: one from before it reads past it and may open its
        browser."""
        if self._caps is None:
            self._caps = self.capabilities()
        if not self._caps.browser_option:
            raise error_for("this node is from before do's browser option, so it can't keep a call off its browser: update the node, or leave browser unset", 0, "unsupported")

    def _do_args(self, inputs: Optional[Mapping[str, Value]], browser: Optional[BrowserUse], fields: Optional[Sequence[str]]) -> Dict[str, Any]:
        """What ``do`` sends beside its goal and pages: the inputs, the session, and what's asked of the browser and the
        answer."""
        if browser not in (None, "auto", "if_present", "never"):
            raise ValueError(f"browser is auto, if_present or never, not {browser!r}")
        args: Dict[str, Any] = {"inputs": _strings(inputs), "session": self.session}
        if browser in ("if_present", "never"):
            args["browser"] = browser
        if fields:
            args["fields"] = list(fields)
        return args

    def whoami(self) -> Whoami:
        """Which agent key this client holds, and the node it's live on. A cheap way to check the setup."""
        return Whoami.of(self._primitive("unbrowse_whoami", {}))

    def capabilities(self) -> Capabilities:
        """What the node can do now: whether it has its browser (``present``, ``missing``, ``installing``, or
        ``unknown`` for a node from before the browser was optional), whether it fetches it itself when a goal needs
        it, and whether it takes ``do``'s ``browser`` option. Search and calls never need the browser; learning a page
        and driving one do."""
        w = self.whoami()
        return Capabilities(browser=w.browser or "unknown", fetches_browser=w.browser_fetch is True, browser_option=w.browser is not None)

    def candidates(self) -> Dict[str, Any]:
        """Routes this agent could verify to earn from their pools (spec §74), when the owner turned on Earn from routes I
        use: ranked by what a UNB staked there can expect from the pool over the next window, less one check
        (``net_per_unb``), each with the live entries to check through. The entry picked is the one the wallet answers
        for."""
        return self._primitive("unbrowse_verify_candidates", {})

    def verify(self, route: str, entry: str, amount: float) -> Dict[str, Any]:
        """Stakes ``amount`` UNB of the owner's bond on ``route`` and checks it through ``entry``; 0 takes it off."""
        return self._primitive("unbrowse_verify", {"route": route, "entry": entry, "amount": amount})

    def search(self, query: str = "") -> List[Route]:
        """Routes for what you want, by plain words or the site's name.

        This node's and other contributors' (``remote=True``, with their fetch fee; ``over_max`` on one the owner's
        per-fetch maximum rules out), ranked together. An empty query lists every local route.
        """
        r: wire.SearchResult = self._primitive("unbrowse_search", {"query": query})
        return [Route.of(x) for x in r.get("routes") or []]

    def do(
        self,
        goal: str,
        url: Optional[str] = None,
        inputs: Optional[Mapping[str, Value]] = None,
        *,
        browser: Optional[BrowserUse] = None,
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
        _warn_ignored(pays_usd, pays)
        args = {"goal": goal, "url": url or "", **self._do_args(inputs, browser, fields)}
        return DoResult.of(self._primitive("unbrowse_do", args))

    def do_pages(
        self,
        goal: str,
        pages: Sequence[Union[str, Mapping[str, Any]]],
        inputs: Optional[Mapping[str, Value]] = None,
        *,
        browser: Optional[BrowserUse] = None,
        fields: Optional[Sequence[str]] = None,
    ) -> PagesResult:
        """Several pages at once, each done as ``do`` does one url, side by side on the node.

        ``pages`` are urls, or ``{"url": ..., "goal": ..., "inputs": {...}}`` for a page with a goal or inputs of its
        own (they win over the call's). Within a site its first page goes first, so a route learned there answers the
        site's other pages (another coin's, item's or user's) in one call each. Each answer is cut to how it went, its
        time and its data; a page that needs clicks or typing says so (``how == "browse"``) and isn't opened: ask
        ``do`` for it alone. At most 100 pages. ``browser`` and ``fields`` are as for ``do``.
        """
        asked: List[Dict[str, Any]] = []
        for p in pages:
            if isinstance(p, str):
                asked.append({"url": p})
            else:
                page: Dict[str, Any] = {"url": str(p.get("url", ""))}
                if p.get("goal"):
                    page["goal"] = str(p["goal"])
                if p.get("inputs"):
                    page["inputs"] = _strings(p["inputs"])
                asked.append(page)
        args = {"goal": goal, "pages": asked, **self._do_args(inputs, browser, fields)}
        r = self._primitive("unbrowse_do", args)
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
        _warn_ignored(pays_usd, pays)
        args: Dict[str, Any] = {"route_id": route_id, "inputs": _strings(inputs)}
        if fields:
            args["fields"] = list(fields)
        return CallResult.of(self._primitive("unbrowse_call", args))

    def open(self, link: str) -> LinkPreview:
        """What an ``unbrowse://`` link names: a site's routes, or one route, as the network lists them and the chain
        proves them. Nothing is called or paid; ``call`` a route by its id afterwards. A link that isn't one is refused.
        """
        return LinkPreview.of(self._primitive("unbrowse_open", {"link": link}))

    def logins(self) -> List[Login]:
        """Logins saved on the node, as references (``vault:<site>:<account>``). Values never leave the node."""
        r: wire.LoginsResult = self._primitive("unbrowse_logins", {})
        return [Login.of(x) for x in r.get("logins") or []]

    def cards(self) -> List[Card]:
        """Payment cards saved on the node, each by its label and last four digits, with a reference for every field a
        checkout asks for. Fill one into a page with the browser (``fill(target, card.number)``): the node types it,
        and asks the owner to approve the payment first. Card numbers never leave the node."""
        r: wire.LoginsResult = self._primitive("unbrowse_logins", {})
        return [Card.of(x) for x in r.get("cards") or []]

    def report(
        self,
        kind: str,
        summary: str,
        expected: str,
        got: str,
        *,
        route_id: Optional[str] = None,
        goal: Optional[str] = None,
        url: Optional[str] = None,
        tool: Optional[str] = None,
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
        # An optional field left empty is None, which the request leaves out: the node reads it as not given.
        given = {"route_id": route_id, "goal": goal, "url": url, "tool": tool, "error": error}
        args: Dict[str, Any] = {"kind": kind, "summary": summary, "expected": expected, "got": got, **{k: v or None for k, v in given.items()}}
        r: wire.ReportResult = self._primitive("unbrowse_report", args)
        return ReportResult.of(r)

    def judge(
        self,
        route_id: str,
        verdict: str,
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
        args: Dict[str, Any] = {"route_id": route_id, "verdict": verdict, "url": url or None, "why": why or None, "what": what or None, "fields": list(fields) if fields else None, "writes": writes}
        r = self._primitive("unbrowse_judge", args)
        # A judgment names no bounty, so the node answers with the route as it now stands, never a bounty's answer.
        if not isinstance(r, dict) or "route" not in r:
            raise error_for("the node answered a judgment as a bounty's", 0, "unsupported")
        return JudgeResult.of(r)

    def answer_bounty(
        self,
        route_id: str,
        verdict: str,
        *,
        intent: Optional[str] = None,
        bounty: Optional[int] = None,
        report: Optional[int] = None,
    ) -> wire.BountyAnswer:
        """Answer what a call's ``bounties`` asked (spec §88), once each.

        ``intent`` (an ``intent_id`` from ``bounties.judge``) with ``verdict="right"``: this route does that bounty's
        intent, and the node reports it for the bounty, free. ``bounty`` and ``report`` (from ``bounties.release`` or
        ``bounties.owed``) with ``"right"``: the reported route's answer does your owner's bounty, and your next paid call to
        the entry names it, so the bounty is released to the builder once that call is claimed (spec §84): call the entry
        once more. ``"wrong"`` declines that report.
        """
        args: Dict[str, Any] = {"route_id": route_id, "verdict": verdict, "intent": intent, "bounty": bounty, "report": report}
        r = self._primitive("unbrowse_judge", args)
        if not isinstance(r, dict) or "answered" not in r:
            raise error_for("the node answered a bounty's answer as a judgment: is it from before bounties?", 0, "unsupported")
        return r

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
        return BrowseReply.of(self._primitive("unbrowse_browse", dict(browse), timeout=timeout))

    def mcp_server(self) -> Dict[str, Any]:
        """The node as an MCP server (Streamable HTTP), for agent frameworks that take one.

        Every agent tool the node serves (``unbrowse_do``, ``unbrowse_browse``, ``unbrowse_search``, ``unbrowse_call``
        and the rest). Carries the token: keep it out of logs. With ``auto_start`` and no token given, make a request
        first, so the node is started and its token read.
        """
        if not self._token:
            raise no_agent_token()
        return {"type": "http", "url": f"{self.base_url}/mcp", "headers": {"Authorization": f"Bearer {self._token}"}}


def _str(v: Value) -> str:
    # The node takes strings; a bool goes as JavaScript would write it, so both SDKs send the same thing.
    if isinstance(v, bool):
        return "true" if v else "false"
    return str(v)


def _strings(inputs: Optional[Mapping[str, Value]]) -> Dict[str, str]:
    """A route's inputs as the node takes them: every value a string."""
    return {k: _str(v) for k, v in (inputs or {}).items()}


def _warn_ignored(pays_usd: Optional[float], pays: bool) -> None:
    # Code written for nodes that asked what a call pays still runs: the words are dropped, never sent, and said once.
    if pays_usd is not None or pays:
        warnings.warn(
            "pays_usd and pays are no longer used: the node pays a route's fee itself, up to its owner's per-fetch maximum",
            DeprecationWarning,
            stacklevel=3,
        )
