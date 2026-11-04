"""A fake node answering in the shapes app/src/api/mod.rs produces, so a client is checked against the wire format. Shared by
test_client.py, test_browser.py and test_adapters.py."""

import unittest
from typing import Any, Dict, Optional
from urllib.parse import parse_qs, urlparse

from support import Answer, FakeServer, Recording

TOKEN = "agent-token"

HN = {"id": "hn-search", "site": "hn.algolia.com", "what": "search HN stories", "method": "GET", "path": "/api/v1/search", "write": False, "listed": False, "yours": True, "inputs": [{"name": "q", "default": "rust", "secret": False}]}
SEND = {"route_id": "send-message", "what": "send a message", "inputs": ["text"], "write": True}

# What a node without its browser answers a goal that needs one (app/src/browsers.rs, `Missing::body`), at the status a
# browser that couldn't do it always had.
MISSING = {
    "error": "this needs the node's browser: the node's browser isn't installed (neither its browser program nor a Chromium). To get it, run `unbrowse browser install` on the node's machine, or set UNBROWSE_BROWSER to the browser program",
    "code": "browser_missing",
    "browser": "missing",
    "missing": ["program", "chromium"],
    "install": "unbrowse browser install",
    "fetch": False,
}
# A node from before the browser was optional: whoami says nothing of the browser, and a 422 carries no code.
OLD_TOKEN = "old-node-token"


def answer(method, path, query, headers, body, last_site):
    """What the node answers a request, as app/src/api/mod.rs does. ``last_site`` is each session's last site."""
    old = headers.get("authorization") == f"Bearer {OLD_TOKEN}"
    if headers.get("authorization") != f"Bearer {TOKEN}" and not old:
        return 401, {"error": "unknown, revoked or expired agent key"}
    route = f"{method} {path}"
    if old:
        if route == "GET /v1/whoami":
            return 200, {"agent": "claude", "address": "0xabc", "node": "old-mac"}
        if route == "POST /v1/do":
            return 422, {"error": "the walk failed: no Chrome"}
        return 404, {"error": "no such route"}
    if route == "GET /v1/whoami":
        return 200, {"agent": "claude", "address": "0xabc", "node": "lewis-mac", "browser": "missing", "browser_fetch": False}
    if route == "GET /v1/routes":
        q = query.get("q", [""])[0]
        if q == "nothing here":
            return 200, {"routes": []}
        if q == "flights":
            over = "it costs 0.4 USDC to fetch, over the owner's maximum of 0.05 USDC a fetch, and the node never pays more"
            return 200, {"routes": [
                {"id": "0x" + "a" * 64, "site": "example-air.com", "what": "search flights", "contributor": "0xdef", "fee": 0.4, "remote": True, "over_max": over},
                {"id": "0x" + "b" * 64, "site": "example-air.com", "what": "search flights", "contributor": "0xfed", "fee": 0.02, "remote": True},
            ]}
        return 200, {"routes": [HN]}
    # A node from before pages reads past them, as a session named "before-pages" stands for here.
    if route == "POST /v1/do" and body.get("pages") and body.get("session") != "before-pages":
        # As the node answers several pages: each page's own way, in the order asked, and the fields each route adds.
        pages = [{"url": p["url"], "how": "called", "ms": 7, "ok": True, "route_id": "hn-search", "data": {"goal": p.get("goal") or body["goal"], "inputs": {**body.get("inputs", {}), **p.get("inputs", {})}}} for p in body["pages"]]
        return 200, {"how": "pages", "ms": 30, "count": {"called": len(pages)}, "pages": pages, "fields": {"hn-search": [{"path": "hits[].points", "kind": "number", "example": "3"}]}, "pending": []}
    if route == "GET /v1/verify":
        return 200, {"budget": 5000, "stake": 0, "check_budget": 1.0, "check_spent": 0.0, "risk": "a fraud proof can take it", "routes": [{"route": "0x01", "net_per_unb": 0.002, "entries": ["0x02"]}]}
    if route == "POST /v1/verify":
        return 200, {"route": body["route"], "entry": body["entry"], "staked": body["amount"], "stake_tx": None, "check": None, "note": "staked"}
    if route == "POST /v1/routes/no-json/call":
        return 200, None
    if route == "POST /v1/routes/a-list/call":
        return 200, [1, 2]
    if route == "POST /v1/do":
        goal = body.get("goal")
        if not goal:
            return 400, {"error": "say what you want in goal, e.g. 'search Hacker News stories'"}
        call = {"ok": True, "ms": 212, "data": {"hits": [{"title": body["inputs"].get("q", "rust")}]}, "error": None, "paid_usdc": None, "possible_commit": False, "retry": "as_is"}
        if goal == "search HN stories":
            return 200, {"how": "called", "route": HN, "result": call}
        if goal == "search HN comments":
            failed = {"route_id": "old-comments", "error": "the site answered 404"}
            return 200, {"how": "learned", "picked_by": "judge", "route": dict(HN, id="hn-comments", what=goal), "result": call, "route_failed": failed}
        if goal == "search flights":
            entry = {"id": "0x" + "b" * 64, "contributor": "0xfed", "fee": 0.02, "listed_as": {"site": "example-air.com", "what": "Search flights"}}
            return 200, {"how": "network", "entry": entry, "result": dict(call, paid_usdc=0.02, network={"entry_id": entry["id"], "cached": False})}
        if goal == "search hotels":
            skipped = {"entries": [{"entry_id": "0x" + "c" * 64, "fee_usdc": 0.4}], "max_fetch_usdc": 0.05, "why": "the cheapest costs 0.4 USDC to fetch, over the owner's maximum of 0.05 USDC a fetch"}
            return 200, {"how": "browse", "site": "hotels.example", "page": "- searchbox [ref=e1]", "why": "no call on the page answers the goal", "network_skipped": skipped}
        if goal == "find python libraries":
            offers = {"entries": [{"entry_id": "0x" + "d" * 64, "what": "search PyPI packages", "fee_usdc": 0.01}], "next": "If one does what you asked, call it with unbrowse_call and its entry_id"}
            return 200, {"how": "learned", "picked_by": "the rule", "route": dict(HN, id="pypi", what=goal), "result": call, "network_offers": offers}
        if goal == "search stories":
            return 409, {"error": "routes on hn.algolia.com, news.example do that: give url, a page of the site you mean"}
        # No route does it, so the page is walked: a node without its browser says so, and so does one told never.
        if goal == "list new arrivals":
            if body.get("browser") == "never":
                return 422, dict(MISSING, error="this needs the node's browser, and the call said browser: never. Call a route that does it (unbrowse_search), or let the call use the browser")
            return 422, MISSING
        if not body.get("url"):
            return 404, {"error": "no route does that yet: give url, a page that does it, and the node learns it"}
        return 200, {"how": "browse", "site": "chat.example.com", "page": '- textbox "Message" [ref=e3]', "why": "no call on the page answers the goal", "next": "drive it with unbrowse_browse"}
    if route == "POST /v1/routes/hn-search/call":
        return 200, {"ok": True, "ms": 212, "data": {"hits": [{"title": body["inputs"]["q"]}]}, "error": None, "paid_usdc": None, "possible_commit": False, "retry": "as_is"}
    if route == "POST /v1/routes/list-rows/call":
        truncated = {"kept_bytes": 65400, "total_bytes": 2900000, "cuts": [{"at": "/items", "kept": 70, "total": 3000, "unit": "items"}], "whole": "/home/me/.unbrowse/answers/1-list-rows.json", "note": "The answer is 2832 KB, over the 64 KB a reply carries"}
        return 200, {"ok": True, "ms": 90, "data": {"items": []}, "error": None, "paid_usdc": None, "possible_commit": False, "retry": "as_is", "truncated": truncated}
    if route == "POST /v1/routes/post-listing/call":
        return 200, {"ok": False, "ms": 900, "data": None, "error": "the site answered 502", "paid_usdc": None, "possible_commit": True, "retry": "check_first"}
    if route == "POST /v1/routes/paused/call":
        return 503, {"error": "the node is paused by its owner"}
    if route == "GET /v1/logins":
        card = {f: f"vault:card:visa:{f}" for f in ("number", "expiry", "month", "year", "yy", "cvv", "name")}
        return 200, {"logins": [{"ref": "vault:example.com:me", "site": "example.com"}], "cards": [dict(card, label="visa", last4="4242")]}
    if route == "POST /v1/report":
        if not body.get("kind") or not body.get("summary"):
            return 400, {"error": "unbrowse_report needs kind"}
        return 200, {
            "report": "queued", "why": "the relay didn't answer (offline?); the node keeps it and sends it later", "fingerprint": "1392a3941a151c5e",
            "scrubbed": {"query": 1}, "contents": {"kind": body["kind"], "summary": body["summary"], "url": "https://github.com/superdesigndev/treg", "source": "agent"},
        }
    if route == "POST /v1/routes/hn-search/judge":
        if body.get("verdict") not in ("right", "wrong"):
            return 400, {"error": "verdict is right or wrong"}
        hn = {"id": "hn-search", "site": "hn.algolia.com", "what": body.get("what") or "search HN stories", "method": "GET", "path": "/api/v1/search", "write": False, "listed": False, "yours": True, "inputs": [{"name": "q", "default": "rust", "secret": False}]}
        wrong = [{"page": "https://hn.algolia.com/?q=x", "why": body.get("why", "")}] if body["verdict"] == "wrong" and body.get("url") else []
        return 200, {"route": hn, "judged": {"wrong_pages": wrong, "named": bool(body.get("what")), "fields": body.get("fields") or []}, "next": "unbrowse_do with your goal and this url now passes the route over"}
    if route == "POST /v1/browse":
        if body.get("session") == "no-browser":
            return 422, MISSING
        verb, *rest = body["do"]
        # Like the node, a command naming no site acts on the site its own session browsed last.
        site = urlparse(rest[0]).hostname if verb == "open" else (body["site"] or last_site.get(body.get("session")) or "last.example")
        last_site[body.get("session")] = site
        reply = {"site": site, "output": f"{verb} done"}
        if verb == "click":
            reply["learned"] = [SEND]
            reply["note"] = "A route does this now"
        if verb == "ask_owner":
            reply.update({"output": "The owner did it on the page and gave it back.", "owner": "done", "url": "https://chat.example.com/inbox", "waited_s": 300, "note": "The page is yours again"})
        if verb == "open" and body["goal"] == "send a message":
            reply["route_for_goal"] = SEND
        return 200, reply
    return 404, {"error": "no such route: search, or say what you want with unbrowse_do"}


class _Handler(Recording):
    fake: "FakeNode"

    def handle_request(self, url: Any, headers: Dict[str, str], body: Any) -> None:
        self.reply(*self.fake.answer(self.command, url.path, parse_qs(url.query), headers, body))


class FakeNode(FakeServer):
    """The fake node on a port of its own. ``answer`` is what it answers; a subclass answers more."""

    def __init__(self) -> None:
        # Each browsing session's last site, as the node keeps it.
        self.last_site: Dict[Optional[str], str] = {}
        super().__init__(_Handler)

    def answer(self, method: str, path: str, query: Dict[str, Any], headers: Dict[str, str], body: Any) -> Answer:
        return answer(method, path, query, headers, body, self.last_site)


class AgainstFakeNode(unittest.TestCase):
    """Tests against one fake node for the class, with an agent client for it (``node()``)."""

    fake: FakeNode
    base: str

    @classmethod
    def setUpClass(cls) -> None:
        cls.fake = FakeNode()
        cls.base = cls.fake.base

    @classmethod
    def tearDownClass(cls) -> None:
        cls.fake.close()

    def last(self) -> Dict[str, Any]:
        return self.fake.last()

    def node(self) -> Any:
        from unbrowse import UnbrowseNode

        return UnbrowseNode(token=TOKEN, base_url=self.base + "/")
