"""A fake node answering in the shapes app/src/api.rs produces, so the client is checked against the wire format."""

import json
import os
import socket
import sys
import threading
import unittest
import warnings
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "src"))

from unbrowse import (  # noqa: E402
    AuthenticationError,
    BadRequestError,
    BrowserMissingError,
    Capabilities,
    ConflictError,
    Cut,
    NodeConnectionError,
    NodeTimeoutError,
    NodeUnavailableError,
    NotFoundError,
    Route,
    Unbrowse,
    UnbrowseError,
    UnbrowseNode,
    UnprocessableEntityError,
)

TOKEN = "agent-token"
SEEN = []
LAST_SITE = {}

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


def answer(method, path, query, headers, body):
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
    if route == "POST /v1/do":
        goal = body.get("goal")
        # A node from before pages reads past them: "search HN stories" is answered here as such a node would.
        if isinstance(body.get("pages"), list) and goal != "search HN stories":
            pages = [{"url": pg["url"], "how": "called", "ms": 40 + i, "ok": True, "route_id": "coin-price", "data": {"price": i + 1, "goal": pg.get("goal", goal), "inputs": dict(body["inputs"], **pg.get("inputs", {}))}} for i, pg in enumerate(body["pages"])]
            return 200, {"how": "pages", "ms": 95, "count": {"called": len(pages)}, "pages": pages, "fields": {"coin-price": [{"path": "volume", "kind": "number", "example": "12"}]}, "pending": []}
        if not goal:
            return 400, {"error": "say what you want in goal, e.g. 'search Hacker News stories'"}
        call = {"ok": True, "ms": 212, "data": {"hits": [{"title": body["inputs"].get("q", "rust")}]}, "error": None, "paid_unb": None, "possible_commit": False, "retry": "as_is"}
        if goal == "search HN stories":
            return 200, {"how": "called", "route": HN, "result": call}
        if goal == "search HN comments":
            failed = {"route_id": "old-comments", "error": "the site answered 404"}
            return 200, {"how": "learned", "picked_by": "judge", "route": dict(HN, id="hn-comments", what=goal), "result": call, "route_failed": failed}
        if goal == "search flights":
            entry = {"id": "0x" + "b" * 64, "contributor": "0xfed", "fee": 0.02, "listed_as": {"site": "example-air.com", "what": "Search flights"}}
            return 200, {"how": "network", "entry": entry, "result": dict(call, paid_unb=0.02, network={"entry_id": entry["id"], "cached": False})}
        if goal == "search hotels":
            skipped = {"entries": [{"entry_id": "0x" + "c" * 64, "fee_usdc": 0.4}], "max_fetch_usdc": 0.05, "why": "the cheapest costs 0.4 USDC to fetch, over the owner's maximum of 0.05 USDC a fetch"}
            return 200, {"how": "browse", "site": "hotels.example", "page": "- searchbox [ref=e1]", "why": "no call on the page answers the goal", "network_skipped": skipped}
        if goal == "find python libraries":
            offers = {"entries": [{"entry_id": "0x" + "d" * 64, "what": "search PyPI packages", "fee_usdc": 0.01}], "next": "If one does what you asked, call it with unbrowse_call and its entry_id"}
            return 200, {"how": "learned", "picked_by": "the rule", "route": dict(HN, id="pypi", what=goal), "result": call, "network_offers": offers}
        if goal == "a new way":
            return 200, {"how": "teleported", "result": call}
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
        return 200, {"ok": True, "ms": 212, "data": {"hits": [{"title": body["inputs"]["q"]}]}, "error": None, "paid_unb": None, "possible_commit": False, "retry": "as_is"}
    if route == "POST /v1/routes/list-rows/call":
        truncated = {"kept_bytes": 65400, "total_bytes": 2900000, "cuts": [{"at": "/items", "kept": 70, "total": 3000, "unit": "items"}], "whole": "/home/me/.unbrowse/answers/1-list-rows.json", "note": "The answer is 2832 KB, over the 64 KB a reply carries"}
        return 200, {"ok": True, "ms": 90, "data": {"items": []}, "error": None, "paid_usdc": None, "possible_commit": False, "retry": "as_is", "truncated": truncated}
    if route == "POST /v1/routes/post-listing/call":
        return 200, {"ok": False, "ms": 900, "data": None, "error": "the site answered 502", "paid_unb": None, "possible_commit": True, "retry": "check_first"}
    if route == "POST /v1/routes/paused/call":
        return 503, {"error": "the node is paused by its owner"}
    if route == "GET /v1/open":
        return 200, {"link": "unbrowse://example.com", "site": "example.com", "routes": [{"id": "0xe", "remote": True, "contributor": "0xc", "fee": 0.5, "listed_as": {"site": "example.com", "what": "flights"}, "link": "unbrowse://example.com/0xe"}], "unavailable": "no chain", "next": "Nothing was called or paid."}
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
        if body.get("intent") or body.get("bounty"):
            answered = {"route_id": "hn-search", "intent_id": body.get("intent"), "bounty": body.get("bounty"), "report": body.get("report"), "does": body["verdict"] == "right"}
            return 200, {"answered": answered, "next": "Reported for the bounty."}
        hn = {"id": "hn-search", "site": "hn.algolia.com", "what": body.get("what") or "search HN stories", "method": "GET", "path": "/api/v1/search", "write": False, "listed": False, "yours": True, "inputs": [{"name": "q", "default": "rust", "secret": False}]}
        wrong = [{"page": "https://hn.algolia.com/?q=x", "why": body.get("why", "")}] if body["verdict"] == "wrong" and body.get("url") else []
        return 200, {"route": hn, "judged": {"wrong_pages": wrong, "named": bool(body.get("what")), "fields": body.get("fields") or []}, "next": "unbrowse_do with your goal and this url now passes the route over"}
    if route == "POST /v1/browse":
        if body.get("session") == "no-browser":
            return 422, MISSING
        verb, *rest = body["do"]
        # Like the node, a command naming no site acts on the site its own session browsed last.
        site = urlparse(rest[0]).hostname if verb == "open" else (body["site"] or LAST_SITE.get(body.get("session")) or "last.example")
        LAST_SITE[body.get("session")] = site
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


class Handler(BaseHTTPRequestHandler):
    def _handle(self):
        u = urlparse(self.path)
        n = int(self.headers.get("content-length") or 0)
        body = json.loads(self.rfile.read(n)) if n else None
        headers = {k.lower(): v for k, v in self.headers.items()}
        SEEN.append({"method": self.command, "url": self.path, "headers": headers, "body": body})
        status, out = answer(self.command, u.path, parse_qs(u.query), headers, body)
        data = json.dumps(out).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    do_GET = do_POST = _handle

    def log_message(self, *args):
        pass


def last():
    return SEEN[-1]


class ClientTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        cls.base = f"http://127.0.0.1:{cls.server.server_address[1]}"
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def node(self):
        return UnbrowseNode(token=TOKEN, base_url=self.base + "/")

    def test_reads_the_token_and_address_from_the_environment(self):
        env = {"UNBROWSE_NODE": self.base, "UNBROWSE_AGENT_TOKEN": TOKEN}
        old = {k: os.environ.get(k) for k in env}
        os.environ.update(env)
        try:
            who = UnbrowseNode().whoami()
        finally:
            for k, v in old.items():
                os.environ.pop(k, None) if v is None else os.environ.__setitem__(k, v)
        self.assertEqual((who.agent, who.address, who.node), ("claude", "0xabc", "lewis-mac"))
        self.assertEqual(last()["headers"]["authorization"], f"Bearer {TOKEN}")

    def test_whoami_says_whether_the_node_has_its_browser_and_an_older_nodes_reads_as_unknown(self):
        w = self.node().whoami()
        self.assertEqual((w.browser, w.browser_fetch), ("missing", False))
        self.assertEqual(self.node().capabilities(), Capabilities(browser="missing", fetches_browser=False, browser_option=True))
        old = UnbrowseNode(token=OLD_TOKEN, base_url=self.base)
        self.assertEqual((old.whoami().browser, old.whoami().browser_fetch), (None, None))
        self.assertEqual(old.capabilities(), Capabilities(browser="unknown", fetches_browser=False, browser_option=False))

    def test_a_goal_that_needs_the_browser_the_node_lacks_raises_browser_missing_saying_what_and_how(self):
        with self.assertRaises(BrowserMissingError) as c:
            self.node().do("list new arrivals", url="https://shop.example/new")
        e = c.exception
        self.assertIsInstance(e, UnprocessableEntityError)
        self.assertEqual((e.code, e.status, e.browser, e.missing, e.install, e.fetches), ("browser_missing", 422, "missing", ["program", "chromium"], "unbrowse browser install", False))
        self.assertIn("unbrowse browser install", e.message)
        self.assertNotIn("browser", last()["body"], "auto, the default, isn't sent")
        # An older node's 422 names no code: it stays the browser's UnprocessableEntityError it always was.
        with self.assertRaises(UnprocessableEntityError) as c:
            UnbrowseNode(token=OLD_TOKEN, base_url=self.base).do("list new arrivals", url="https://shop.example/new")
        self.assertNotIsInstance(c.exception, BrowserMissingError)
        self.assertEqual(c.exception.code, "unprocessable")

    def test_do_can_keep_a_call_off_the_browser_and_wont_ask_that_of_a_node_that_cant_keep_it(self):
        self.assertEqual(self.node().do("search HN stories", browser="never").how, "called")
        self.assertEqual(last()["body"]["browser"], "never")
        self.node().do("search HN stories", browser="if_present")
        self.assertEqual(last()["body"]["browser"], "if_present")
        with self.assertRaises(BrowserMissingError) as c:
            self.node().do("list new arrivals", url="https://shop.example/new", browser="never")
        self.assertIn("browser: never", c.exception.message)
        before = len(SEEN)
        with self.assertRaises(UnbrowseError) as c:
            UnbrowseNode(token=OLD_TOKEN, base_url=self.base).do("search HN stories", browser="never")
        self.assertEqual(c.exception.code, "unsupported")
        self.assertFalse(any(r["url"].startswith("/v1/do") for r in SEEN[before:]), "nothing was sent to the old node's do")
        with self.assertRaises(ValueError):
            self.node().do("search HN stories", browser="sometimes")

    def test_the_browsers_methods_raise_browser_missing_on_a_node_without_it(self):
        b = self.node().browser(session="no-browser")
        with self.assertRaises(BrowserMissingError) as c:
            b.open("https://shop.example/")
        self.assertEqual(c.exception.install, "unbrowse browser install")
        with self.assertRaises(BrowserMissingError):
            b.snapshot()

    def test_the_token_never_shows_in_repr(self):
        self.assertNotIn(TOKEN, repr(self.node()))

    def test_search_encodes_the_query_and_marks_local_routes_as_not_remote(self):
        routes = self.node().search("hn stories & more")
        self.assertEqual(last()["url"], "/v1/routes?q=hn%20stories%20%26%20more")
        self.assertIsInstance(routes[0], Route)
        self.assertEqual(routes[0].id, "hn-search")
        self.assertFalse(routes[0].remote)
        self.assertEqual(routes[0].inputs[0].name, "q")
        self.assertEqual(routes[0].inputs[0].default, "rust")

    def test_a_file_input_says_it_takes_a_path_and_an_older_node_reads_as_text(self):
        from unbrowse import RouteInput

        reel = Route.of({"id": "post-reel", "site": "photos.example", "what": "post a reel", "inputs": [{"name": "file", "default": None, "secret": False, "kind": "file"}, {"name": "caption", "default": "hi", "secret": False, "kind": "text"}]})
        self.assertTrue(reel.inputs[0].file)
        self.assertEqual(reel.inputs[0].kind, "file")
        self.assertFalse(reel.inputs[1].file)
        self.assertFalse(RouteInput.of({"name": "q", "default": "rust", "secret": False}).file)

    def test_search_returns_network_routes_with_their_fee_and_which_are_over_the_owners_maximum(self):
        over, under = self.node().search("flights")
        self.assertTrue(over.remote)
        self.assertEqual(over.fee, 0.4)
        self.assertEqual(over.contributor, "0xdef")
        self.assertIn("maximum of 0.05 USDC", over.over_max)
        self.assertIsNone(under.over_max)
        self.assertEqual(self.node().search("nothing here"), [])

    def test_do_calls_the_route_that_does_the_goal_sending_nothing_about_payment(self):
        node = self.node()
        r = node.do("search HN stories", url="https://hn.algolia.com/?q=rust", inputs={"q": "tauri", "page": 2})
        self.assertEqual(last()["body"], {"goal": "search HN stories", "url": "https://hn.algolia.com/?q=rust", "inputs": {"q": "tauri", "page": "2"}, "session": node.session})
        self.assertEqual(r.how, "called")
        self.assertEqual(r.route.id, "hn-search")
        self.assertTrue(r.result.ok)
        self.assertEqual(r.result.data, {"hits": [{"title": "tauri"}]})
        self.assertIsNone(r.picked_by)
        self.assertIsNone(r.route_failed)
        self.assertIsNone(r.network_skipped)

    def test_an_older_callers_payment_words_are_dropped_and_said(self):
        with warnings.catch_warnings(record=True) as said:
            warnings.simplefilter("always")
            self.node().do("search HN stories", url="https://hn.algolia.com/?q=rust", pays_usd=3)
            self.assertNotIn("pays_usd", last()["body"])
            self.node().call("hn-search", {"q": "tauri"}, pays=True)
            self.assertEqual(last()["body"], {"inputs": {"q": "tauri"}})
        self.assertEqual([w.category for w in said], [DeprecationWarning, DeprecationWarning])
        self.assertIn("per-fetch maximum", str(said[0].message))

    def test_do_answers_with_another_contributors_route_the_node_paid_for_itself(self):
        r = self.node().do("search flights", url="https://example-air.com/?from=SIN")
        self.assertEqual(r.how, "network")
        self.assertEqual((r.entry.id, r.entry.contributor, r.entry.fee, r.entry.listed_what), ("0x" + "b" * 64, "0xfed", 0.02, "Search flights"))
        self.assertTrue(r.result.ok)
        self.assertEqual(r.result.paid_usdc, 0.02)
        with self.assertWarns(DeprecationWarning):
            self.assertEqual(r.result.paid_unb, 0.02, "the old name still reads the same amount")
        self.assertIsNone(r.route)

    def test_do_says_which_routes_it_passed_over_for_costing_more_than_the_owners_maximum(self):
        r = self.node().do("search hotels", url="https://hotels.example/")
        self.assertEqual(r.how, "browse")
        self.assertEqual([(e.entry_id, e.fee_usdc) for e in r.network_skipped.entries], [("0x" + "c" * 64, 0.4)])
        self.assertEqual(r.network_skipped.max_fetch_usdc, 0.05)
        self.assertIn("over the owner's maximum", r.network_skipped.why)

    def test_do_offers_the_sites_routes_listed_in_other_words(self):
        r = self.node().do("find python libraries", url="https://pypi.org/search/?q=numpy")
        self.assertEqual(r.how, "learned")
        self.assertEqual([(e.entry_id, e.what, e.fee_usdc) for e in r.network_offers.entries], [("0x" + "d" * 64, "search PyPI packages", 0.01)])
        self.assertIn("unbrowse_call", r.network_offers.next)
        self.assertIsNone(self.node().do("search hotels", url="https://hotels.example/").network_offers)

    def test_do_says_when_it_learned_the_route_and_which_route_failed_first(self):
        r = self.node().do("search HN comments", url="https://hn.algolia.com/?q=rust&type=comment")
        self.assertEqual(r.how, "learned")
        self.assertEqual(r.picked_by, "judge")
        self.assertEqual(r.route.id, "hn-comments")
        self.assertEqual((r.route_failed.route_id, r.route_failed.error), ("old-comments", "the site answered 404"))

    def test_do_hands_over_the_page_when_it_needs_hands(self):
        r = self.node().do("send a message", url="https://chat.example.com/")
        self.assertEqual((r.how, r.site, r.why), ("browse", "chat.example.com", "no call on the page answers the goal"))
        self.assertIn("ref=e3", r.page)
        self.assertIsNone(r.route)

    def test_do_without_a_url_or_a_route_or_with_routes_on_two_sites_raises(self):
        with self.assertRaises(UnbrowseError) as e:
            self.node().do("send a message")
        self.assertEqual(e.exception.code, "not_found")
        self.assertIn("give url", e.exception.message)
        with self.assertRaises(UnbrowseError) as e:
            self.node().do("search stories")
        self.assertEqual(e.exception.code, "conflict")

    def test_call_sends_inputs_as_strings_and_nothing_about_payment(self):
        r = self.node().call("hn-search", {"q": "tauri", "page": 2, "tags": True})
        self.assertEqual(last()["body"], {"inputs": {"q": "tauri", "page": "2", "tags": "true"}})
        self.assertTrue(r.ok)
        self.assertEqual(r.data, {"hits": [{"title": "tauri"}]})
        self.assertEqual(r.retry, "as_is")
        self.assertFalse(r.possible_commit)
        self.assertIsNone(r.paid_usdc)
        self.assertIsNone(r.truncated)

    def test_a_call_whose_answer_was_cut_down_says_where_how_much_and_where_the_whole_is(self):
        r = self.node().call("list-rows")
        self.assertIsNotNone(r.truncated)
        self.assertEqual((r.truncated.kept_bytes, r.truncated.total_bytes), (65400, 2900000))
        self.assertEqual(r.truncated.cuts[0], Cut(at="/items", kept=70, total=3000, unit="items"))
        self.assertEqual(r.truncated.whole, "/home/me/.unbrowse/answers/1-list-rows.json")

    def test_a_call_that_does_not_pass_returns_what_to_do_next(self):
        r = self.node().call("post-listing")
        self.assertEqual(last()["body"], {"inputs": {}})
        self.assertFalse(r.ok)
        self.assertTrue(r.possible_commit)
        self.assertEqual(r.retry, "check_first")
        self.assertEqual(r.error, "the site answered 502")

    def test_refusals_raise_with_the_nodes_reason_and_a_code_from_the_status(self):
        with self.assertRaises(UnbrowseError) as e:
            self.node().call("paused")
        self.assertEqual((e.exception.status, e.exception.code, e.exception.message), (503, "unavailable", "the node is paused by its owner"))
        with self.assertRaises(UnbrowseError) as e:
            self.node().call("nope")
        self.assertEqual(e.exception.code, "not_found")
        with self.assertRaises(UnbrowseError) as e:
            UnbrowseNode(token="wrong", base_url=self.base).whoami()
        self.assertEqual(e.exception.code, "unauthorized")
        with self.assertRaises(UnbrowseError) as e:
            self.node().do("")
        self.assertEqual(e.exception.code, "bad_request")

    def test_each_refusal_is_its_own_unbrowse_error_subclass(self):
        cases = [
            (lambda: self.node().call("paused"), NodeUnavailableError, "unavailable"),
            (lambda: self.node().call("nope"), NotFoundError, "not_found"),
            (lambda: UnbrowseNode(token="wrong", base_url=self.base).whoami(), AuthenticationError, "unauthorized"),
            (lambda: self.node().do(""), BadRequestError, "bad_request"),
            (lambda: self.node().do("search stories"), ConflictError, "conflict"),
        ]
        for call, cls, code in cases:
            with self.assertRaises(cls) as e:
                call()
            self.assertIsInstance(e.exception, UnbrowseError)
            self.assertEqual(e.exception.code, code)

    def test_unbrowse_is_unbrowse_node_under_the_familiar_name(self):
        self.assertIs(Unbrowse, UnbrowseNode)
        self.assertIsInstance(Unbrowse(token=TOKEN, base_url=self.base), UnbrowseNode)

    def test_no_token_fails_before_reaching_the_node(self):
        before = len(SEEN)
        old = os.environ.pop("UNBROWSE_AGENT_TOKEN", None)
        try:
            with self.assertRaises(UnbrowseError) as e:
                UnbrowseNode(base_url=self.base).whoami()
        finally:
            if old is not None:
                os.environ["UNBROWSE_AGENT_TOKEN"] = old
        self.assertEqual(e.exception.code, "unauthorized")
        self.assertIn("UNBROWSE_AGENT_TOKEN", e.exception.message)
        self.assertEqual(len(SEEN), before)

    def test_a_node_that_isnt_running_is_unreachable(self):
        s = socket.socket()
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
        s.close()
        with self.assertRaises(UnbrowseError) as e:
            UnbrowseNode(token=TOKEN, base_url=f"http://127.0.0.1:{port}").whoami()
        self.assertEqual((e.exception.code, e.exception.status), ("unreachable", 0))
        self.assertIsInstance(e.exception, NodeConnectionError)
        self.assertNotIsInstance(e.exception, NodeTimeoutError)

    def test_a_node_too_slow_to_answer_times_out(self):
        silent = socket.socket()
        silent.bind(("127.0.0.1", 0))
        silent.listen(1)
        try:
            with self.assertRaises(UnbrowseError) as e:
                UnbrowseNode(token=TOKEN, base_url=f"http://127.0.0.1:{silent.getsockname()[1]}", timeout=0.2).whoami()
            self.assertEqual(e.exception.code, "timeout")
            self.assertIsInstance(e.exception, NodeTimeoutError)
            self.assertIsInstance(e.exception, NodeConnectionError)
        finally:
            silent.close()

    def test_opening_a_link_shows_what_it_names_and_calls_nothing(self):
        p = self.node().open("unbrowse://example.com")
        self.assertEqual(last()["url"], "/v1/open?q=unbrowse%3A%2F%2Fexample.com")
        self.assertEqual((p.site, p.unavailable, p.routes[0].link, p.routes[0].listed_what), ("example.com", "no chain", "unbrowse://example.com/0xe", "flights"))

    def test_logins_are_references_only(self):
        [login] = self.node().logins()
        self.assertEqual((login.ref, login.site), ("vault:example.com:me", "example.com"))

    def test_cards_come_from_the_vault_as_references_never_numbers(self):
        [card] = self.node().cards()
        self.assertEqual(last()["url"], "/v1/logins")
        self.assertEqual((card.label, card.last4, card.number, card.cvv), ("visa", "4242", "vault:card:visa:number", "vault:card:visa:cvv"))

    def test_a_judgment_goes_in_the_apis_names_and_says_what_the_route_now_holds(self):
        r = self.node().judge("hn-search", "wrong", url="https://hn.algolia.com/?q=x#top", why="no stories", what="", fields=[])
        self.assertEqual(last()["url"], "/v1/routes/hn-search/judge")
        # Empty optional fields aren't sent, as the node would read them as given; the route's id rides in the path.
        self.assertEqual(last()["body"], {"verdict": "wrong", "url": "https://hn.algolia.com/?q=x#top", "why": "no stories"})
        self.assertEqual([(w.page, w.why) for w in r.wrong_pages], [("https://hn.algolia.com/?q=x", "no stories")])
        self.assertEqual(r.route.id, "hn-search")
        kept = self.node().judge("hn-search", "right", what="search HN stories by date", fields=["hits[].title"])
        self.assertEqual((kept.named, kept.fields, kept.route.what), (True, ["hits[].title"], "search HN stories by date"))

    def test_a_report_goes_in_the_apis_names_and_comes_back_saying_it_was_scrubbed_and_queued(self):
        r = self.node().report("wrong_data", "returned another repo", "treg", "firecrawl", route_id="r1", url="https://github.com/superdesigndev/treg?tab=1")
        self.assertEqual(last()["url"], "/v1/report")
        self.assertEqual(last()["body"], {"kind": "wrong_data", "summary": "returned another repo", "expected": "treg", "got": "firecrawl", "route_id": "r1", "url": "https://github.com/superdesigndev/treg?tab=1"})
        self.assertEqual((r.report, r.issue, r.new_issue, r.scrubbed), ("queued", None, False, {"query": 1}))
        self.assertEqual(r.contents["url"], "https://github.com/superdesigndev/treg")

    def test_every_primitive_the_node_has_is_reachable_from_the_sdk(self):
        """The node writes agent-api.json from its one list of primitives. Every primitive's SDK methods must exist and
        reach its route: a primitive added to the node fails this until the SDK has it, and says how to call it here."""
        manifest = json.loads((Path(__file__).resolve().parents[3] / "unbrowse-node" / "agent-api.json").read_text())
        node = self.node()
        calls = {
            "search": lambda: node.search("x"),
            "open": lambda: node.open("unbrowse://example.com"),
            "do": lambda: node.do("search HN stories", url="https://hn.algolia.com/?q=x"),
            "browse": lambda: node.browse(["snapshot"]),
            "browser": lambda: node.browser().snapshot(),
            "logins": node.logins,
            "cards": node.cards,
            "call": lambda: node.call("hn-search", {"q": "x"}),
            "whoami": node.whoami,
            "candidates": node.candidates,
            "verify": lambda: node.verify("0x01", "0x02", 1),
            "report": lambda: node.report("wrong_data", "x", "x", "y"),
            "judge": lambda: node.judge("hn-search", "right"),
        }
        for p in manifest["primitives"]:
            for m in p["sdk"]:
                self.assertTrue(callable(getattr(node, m, None)), f"the SDK has no {m}() for {p['tool']}")
                self.assertIn(m, calls, f"add how to call {m}() to this test ({p['tool']})")
                before = len(SEEN)
                try:
                    calls[m]()
                except Exception:
                    pass
                want = p["path"].replace("{id}", "hn-search")
                reached = [(r["method"], urlparse(r["url"]).path) for r in SEEN[before:]]
                self.assertIn((p["method"], want), reached, f"{m}() reaches {p['method']} {want}")

    def test_a_browser_keeps_to_its_site_and_goal_and_gathers_what_it_learned(self):
        b = self.node().browser(goal="send a message")
        opened = b.open("https://chat.example.com/inbox")
        self.assertEqual(last()["body"], {"do": ["open", "https://chat.example.com/inbox"], "site": "", "goal": "send a message", "session": b.session})
        self.assertEqual(b.site, "chat.example.com")
        self.assertEqual(opened.route_for_goal.route_id, "send-message")
        self.assertEqual(b.route_for_goal.route_id, "send-message")

        b.snapshot(interactive=True, depth=3, selector="#main")
        self.assertEqual(last()["body"], {"do": ["snapshot", "-i", "-d", "3", "-s", "#main"], "site": "chat.example.com", "goal": "send a message", "session": b.session})

        b.fill("@e4", "hello there")
        clicked = b.click("@e5")
        b.click("@e5")
        self.assertEqual(clicked.learned[0].route_id, "send-message")
        self.assertEqual(clicked.note, "A route does this now")
        self.assertEqual(len(b.learned), 1, "a route learned twice is listed once")

        b.wait(text="Sent", timeout_ms=5000)
        self.assertEqual(last()["body"]["do"], ["wait", "--text", "Sent", "--timeout", "5000"])
        b.wait(500)
        self.assertEqual(last()["body"]["do"], ["wait", "500"])
        b.find("role", "button", "click", name="Send", exact=True)
        self.assertEqual(last()["body"]["do"], ["find", "role", "button", "click", "--name", "Send", "--exact"])
        b.find("label", "Email", "fill", "me@example.com")
        self.assertEqual(last()["body"]["do"], ["find", "label", "Email", "fill", "me@example.com"])
        b.scroll("down", 400)
        self.assertEqual(last()["body"]["do"], ["scroll", "down", "400"])
        b.attr("@e2", "href")
        self.assertEqual(last()["body"]["do"], ["get", "attr", "@e2", "href"])

    def test_a_browser_asks_the_owner_for_what_only_they_can_do_and_hears_how_it_went(self):
        b = self.node().browser(site="chat.example.com")
        r = b.ask_owner("sign in to the chat", timeout_s=600)
        self.assertEqual(last()["body"], {"do": ["ask_owner", "sign in to the chat", "--timeout", "600"], "site": "chat.example.com", "goal": "", "session": b.session})
        self.assertEqual((r.owner, r.url), ("done", "https://chat.example.com/inbox"))
        b.ask_owner("pass the check")
        self.assertEqual(last()["body"]["do"], ["ask_owner", "pass the check"])
        self.assertIsNone(b.snapshot().owner, "only an ask says how the owner answered")

    def test_a_browser_used_as_a_context_closes_itself(self):
        with self.node().browser() as b:
            b.open("https://shop.example.com/")
        self.assertEqual(last()["body"]["do"], ["close"])
        self.assertEqual(last()["body"]["site"], "shop.example.com")

    def test_each_client_browses_in_its_own_session_so_two_agents_on_one_site_each_drive_their_own_page(self):
        a, b = self.node(), self.node()
        self.assertTrue(a.session and b.session and a.session != b.session, "a session drawn fresh per client")
        a.browser().open("https://shop.example/a")
        b.browser().open("https://news.example/b")
        self.assertEqual(a.browse(["get", "url"]).site, "shop.example", "a's next command acts on a's page")
        self.assertEqual(last()["body"]["session"], a.session)
        a.do("search HN stories")
        self.assertEqual(last()["body"]["session"], a.session, "a page do opens is the client's session's too")
        named = UnbrowseNode(token=TOKEN, base_url=self.base, session="checkout")
        self.assertEqual(named.session, "checkout")
        named.browser(session="other").snapshot()
        self.assertEqual(last()["body"]["session"], "other", "a browser can name its own")

    def test_eval_gives_a_long_script_its_time(self):
        b = self.node().browser(site="shop.example")
        b.eval("document.title")
        self.assertEqual(last()["body"]["do"], ["eval", "document.title"])
        b.eval("await slow()", timeout_ms=120000)
        self.assertEqual(last()["body"]["do"], ["eval", "--timeout", "120000", "await slow()"])

    def test_the_mcp_server_config_points_at_mcp_with_the_token(self):
        self.assertEqual(self.node().mcp_server(), {"type": "http", "url": f"{self.base}/mcp", "headers": {"Authorization": f"Bearer {TOKEN}"}})

    def test_do_pages_asks_for_many_pages_in_one_call_and_answers_each_in_the_clients_names(self):
        r = self.node().do_pages("get a coin's price", ["https://coins.example/btc", {"url": "https://coins.example/eth", "goal": "get ether's price", "inputs": {"days": 7}}], {"currency": "usd"}, fields=["volume"])
        sent = last()["body"]
        self.assertEqual(sent["pages"], [{"url": "https://coins.example/btc"}, {"url": "https://coins.example/eth", "goal": "get ether's price", "inputs": {"days": "7"}}])
        self.assertEqual((sent["inputs"], sent["fields"], "url" in sent), ({"currency": "usd"}, ["volume"], False))
        self.assertEqual([(pg.url, pg.route_id, pg.data["price"]) for pg in r.pages], [("https://coins.example/btc", "coin-price", 1), ("https://coins.example/eth", "coin-price", 2)])
        self.assertEqual(r.pages[1].data["inputs"], {"currency": "usd", "days": "7"})
        self.assertEqual([(f.path, f.kind, f.example) for f in r.fields["coin-price"]], [("volume", "number", "12")])
        self.assertEqual((r.ms, r.pending, r.pages[0].error, r.pages[0].route_failed), (95, [], None, None))

    def test_do_pages_refuses_a_node_that_answers_one_page_as_do_does(self):
        with self.assertRaises(UnbrowseError) as e:
            self.node().do_pages("search HN stories", ["https://hn.algolia.com/?q=x"])
        self.assertEqual(e.exception.code, "unsupported")

    def test_do_pages_wont_ask_a_node_that_cant_keep_a_call_off_the_browser(self):
        before = len(SEEN)
        with self.assertRaises(UnbrowseError) as e:
            UnbrowseNode(token=OLD_TOKEN, base_url=self.base).do_pages("get a coin's price", ["https://coins.example/btc"], browser="never")
        self.assertEqual(e.exception.code, "unsupported")
        self.assertFalse(any(r["url"].startswith("/v1/do") for r in SEEN[before:]))

    def test_a_bounty_is_answered_in_the_nodes_own_record_and_a_judgment_is_never_read_as_one(self):
        a = self.node().answer_bounty("hn-search", "right", intent="0x0i")
        self.assertEqual(last()["body"], {"verdict": "right", "intent": "0x0i"})
        self.assertEqual(a["answered"], {"route_id": "hn-search", "intent_id": "0x0i", "bounty": None, "report": None, "does": True})
        r = self.node().answer_bounty("hn-search", "wrong", bounty=4, report=9)
        self.assertEqual((r["answered"]["bounty"], r["answered"]["report"], r["answered"]["does"]), (4, 9, False))
        with self.assertRaises(UnbrowseError) as e:
            self.node().answer_bounty("hn-search", "right")
        self.assertEqual(e.exception.code, "unsupported")

    def test_auto_start_takes_the_clients_own_options_as_start_does(self):
        n = UnbrowseNode(token=TOKEN, base_url=self.base, auto_start={"timeout": 5, "session": "mine", "program": "/nowhere"})
        self.assertEqual((n.timeout, n.session), (5, "mine"))
        self.assertNotIn("timeout", n._find_options)
        self.assertNotIn("session", n._find_options)

    def test_an_answer_that_isnt_json_is_said_where_it_arrives(self):
        class Page(BaseHTTPRequestHandler):
            def do_GET(self):
                data = b"<html>a captive portal</html>"
                self.send_response(200)
                self.send_header("content-type", "text/html")
                self.send_header("content-length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def log_message(self, *args):
                pass

        page = ThreadingHTTPServer(("127.0.0.1", 0), Page)
        threading.Thread(target=page.serve_forever, daemon=True).start()
        try:
            with self.assertRaises(UnbrowseError) as e:
                UnbrowseNode(token=TOKEN, base_url=f"http://127.0.0.1:{page.server_address[1]}").whoami()
            self.assertEqual((e.exception.code, e.exception.status), ("unsupported", 200))
            self.assertIn("captive", e.exception.body)
        finally:
            page.shutdown()
            page.server_close()

    def test_a_do_answer_this_client_doesnt_know_is_said_never_read_as_a_call(self):
        with self.assertRaises(UnbrowseError) as e:
            self.node().do("a new way")
        self.assertEqual(e.exception.code, "unsupported")
        self.assertIn("teleported", str(e.exception))

    def test_a_timeout_passed_here_wins_over_auto_starts_even_the_default(self):
        n = UnbrowseNode(token=TOKEN, base_url=self.base, timeout=330, auto_start={"timeout": 5})
        self.assertEqual(n.timeout, 330)
        self.assertEqual(UnbrowseNode(token=TOKEN, base_url=self.base).timeout, 330)

    def test_one_message_says_a_token_is_missing_wherever_its_found_missing(self):
        n = UnbrowseNode(base_url=self.base)
        said = []
        for f in (n.whoami, n.mcp_server):
            try:
                f()
            except UnbrowseError as e:
                said.append(str(e))
        self.assertEqual(len(said), 2)
        self.assertEqual(said[0], said[1])
        self.assertIn("Unbrowse app, Wallet, New agent key", said[0])


if __name__ == "__main__":
    unittest.main()
