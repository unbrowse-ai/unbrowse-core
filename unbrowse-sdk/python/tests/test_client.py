"""The agent client against the fake node (fake_node.py), which answers in the node's own shapes."""

import socket
import unittest
import warnings
from urllib.parse import urlparse

from support import environment, manifest

from fake_node import OLD_TOKEN, TOKEN, AgainstFakeNode
from unbrowse import (
 # noqa: E402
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


class ClientTest(AgainstFakeNode):

    def test_reads_the_token_and_address_from_the_environment(self):
        with environment(UNBROWSE_NODE=self.base, UNBROWSE_AGENT_TOKEN=TOKEN):
            who = UnbrowseNode().whoami()
        self.assertEqual((who.agent, who.address, who.node), ("claude", "0xabc", "lewis-mac"))
        self.assertEqual(self.last()["headers"]["authorization"], f"Bearer {TOKEN}")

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
        self.assertNotIn("browser", self.last()["body"], "auto, the default, isn't sent")
        # An older node's 422 names no code: it stays the browser's UnprocessableEntityError it always was.
        with self.assertRaises(UnprocessableEntityError) as c:
            UnbrowseNode(token=OLD_TOKEN, base_url=self.base).do("list new arrivals", url="https://shop.example/new")
        self.assertNotIsInstance(c.exception, BrowserMissingError)
        self.assertEqual(c.exception.code, "unprocessable")

    def test_do_can_keep_a_call_off_the_browser_and_wont_ask_that_of_a_node_that_cant_keep_it(self):
        self.assertEqual(self.node().do("search HN stories", browser="never").how, "called")
        self.assertEqual(self.last()["body"]["browser"], "never")
        self.node().do("search HN stories", browser="if_present")
        self.assertEqual(self.last()["body"]["browser"], "if_present")
        with self.assertRaises(BrowserMissingError) as c:
            self.node().do("list new arrivals", url="https://shop.example/new", browser="never")
        self.assertIn("browser: never", c.exception.message)
        before = len(self.fake.seen)
        with self.assertRaises(UnbrowseError) as c:
            UnbrowseNode(token=OLD_TOKEN, base_url=self.base).do("search HN stories", browser="never")
        self.assertEqual(c.exception.code, "unsupported")
        self.assertFalse(any(r["url"].startswith("/v1/do") for r in self.fake.since(before)), "nothing was sent to the old node's do")
        with self.assertRaises(ValueError):
            self.node().do("search HN stories", browser="sometimes")

    def test_the_token_never_shows_in_repr(self):
        self.assertNotIn(TOKEN, repr(self.node()))

    def test_search_encodes_the_query_and_marks_local_routes_as_not_remote(self):
        routes = self.node().search("hn stories & more")
        self.assertEqual(self.last()["url"], "/v1/routes?q=hn%20stories%20%26%20more")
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
        self.assertEqual(self.last()["body"], {"goal": "search HN stories", "url": "https://hn.algolia.com/?q=rust", "inputs": {"q": "tauri", "page": "2"}, "session": node.session})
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
            self.assertNotIn("pays_usd", self.last()["body"])
            self.node().call("hn-search", {"q": "tauri"}, pays=True)
            self.assertEqual(self.last()["body"], {"inputs": {"q": "tauri"}})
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
        self.assertEqual(self.last()["body"], {"inputs": {"q": "tauri", "page": "2", "tags": "true"}})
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
        self.assertEqual(self.last()["body"], {"inputs": {}})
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
        before = len(self.fake.seen)
        with environment(UNBROWSE_AGENT_TOKEN=None), self.assertRaises(UnbrowseError) as e:
            UnbrowseNode(base_url=self.base).whoami()
        self.assertEqual(e.exception.code, "unauthorized")
        self.assertIn("UNBROWSE_AGENT_TOKEN", e.exception.message)
        self.assertEqual(len(self.fake.seen), before)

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

    def test_logins_are_references_only(self):
        [login] = self.node().logins()
        self.assertEqual((login.ref, login.site), ("vault:example.com:me", "example.com"))

    def test_cards_come_from_the_vault_as_references_never_numbers(self):
        [card] = self.node().cards()
        self.assertEqual(self.last()["url"], "/v1/logins")
        self.assertEqual((card.label, card.last4, card.number, card.cvv), ("visa", "4242", "vault:card:visa:number", "vault:card:visa:cvv"))

    def test_a_judgment_goes_in_the_apis_names_and_says_what_the_route_now_holds(self):
        r = self.node().judge("hn-search", "wrong", url="https://hn.algolia.com/?q=x#top", why="no stories", what="", fields=[])
        self.assertEqual(self.last()["url"], "/v1/routes/hn-search/judge")
        # Empty optional fields aren't sent, as the node would read them as given; the route's id rides in the path.
        self.assertEqual(self.last()["body"], {"verdict": "wrong", "url": "https://hn.algolia.com/?q=x#top", "why": "no stories"})
        self.assertEqual([(w.page, w.why) for w in r.wrong_pages], [("https://hn.algolia.com/?q=x", "no stories")])
        self.assertEqual(r.route.id, "hn-search")
        kept = self.node().judge("hn-search", "right", what="search HN stories by date", fields=["hits[].title"])
        self.assertEqual((kept.named, kept.fields, kept.route.what), (True, ["hits[].title"], "search HN stories by date"))

    def test_a_report_goes_in_the_apis_names_and_comes_back_saying_it_was_scrubbed_and_queued(self):
        r = self.node().report("wrong_data", "returned another repo", "treg", "firecrawl", route_id="r1", url="https://github.com/superdesigndev/treg?tab=1")
        self.assertEqual(self.last()["url"], "/v1/report")
        self.assertEqual(self.last()["body"], {"kind": "wrong_data", "summary": "returned another repo", "expected": "treg", "got": "firecrawl", "route_id": "r1", "url": "https://github.com/superdesigndev/treg?tab=1"})
        self.assertEqual((r.report, r.issue, r.new_issue, r.scrubbed), ("queued", None, False, {"query": 1}))
        self.assertEqual(r.contents["url"], "https://github.com/superdesigndev/treg")

    def test_every_primitive_the_node_has_is_reachable_from_the_sdk(self):
        """The node writes agent-api.json from its one list of primitives. Every primitive's SDK methods must exist and
        reach its route: a primitive added to the node fails this until the SDK has it, and says how to call it here."""
        primitives = manifest()["primitives"]
        node = self.node()
        calls = {
            "search": lambda: node.search("x"),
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
        for p in primitives:
            for m in p["sdk"]:
                self.assertTrue(callable(getattr(node, m, None)), f"the SDK has no {m}() for {p['tool']}")
                self.assertIn(m, calls, f"add how to call {m}() to this test ({p['tool']})")
                before = len(self.fake.seen)
                try:
                    calls[m]()
                except UnbrowseError:
                    pass  # the fake refuses some of these calls; what matters here is that each reached its route
                want = p["path"].replace("{id}", "hn-search")
                reached = [(r["method"], urlparse(r["url"]).path) for r in self.fake.since(before)]
                self.assertIn((p["method"], want), reached, f"{m}() reaches {p['method']} {want}")

    def test_the_mcp_server_config_points_at_mcp_with_the_token(self):
        self.assertEqual(self.node().mcp_server(), {"type": "http", "url": f"{self.base}/mcp", "headers": {"Authorization": f"Bearer {TOKEN}"}})

    def test_do_pages_sends_each_page_as_the_node_takes_it_and_reads_each_answer(self):
        node = self.node()
        r = node.do_pages("price of a coin", ["https://coins.example/btc", {"url": "https://coins.example/eth", "goal": "price of ether", "inputs": {"vs": "usd", "n": 2}}, {"url": "https://coins.example/sol", "goal": "", "inputs": {}}], inputs={"days": 1}, fields=["hits[].points"])
        self.assertEqual(self.last()["body"], {
            "goal": "price of a coin",
            "pages": [{"url": "https://coins.example/btc"}, {"url": "https://coins.example/eth", "goal": "price of ether", "inputs": {"vs": "usd", "n": "2"}}, {"url": "https://coins.example/sol"}],
            "inputs": {"days": "1"},
            "session": node.session,
            "fields": ["hits[].points"],
        })
        self.assertEqual([(p.url, p.how, p.data["goal"]) for p in r.pages], [("https://coins.example/btc", "called", "price of a coin"), ("https://coins.example/eth", "called", "price of ether"), ("https://coins.example/sol", "called", "price of a coin")])
        self.assertEqual((r.count, r.ms, [f.path for f in r.fields["hn-search"]]), ({"called": 3}, 30, ["hits[].points"]))

    def test_do_pages_on_a_node_from_before_pages_says_so_and_never_holds_on_one_without_the_option(self):
        old_pages = UnbrowseNode(token=TOKEN, base_url=self.base, session="before-pages")
        with self.assertRaises(UnbrowseError) as c:
            old_pages.do_pages("search HN stories", ["https://hn.algolia.com/?q=a"])
        self.assertEqual(c.exception.code, "unsupported")
        before = len(self.fake.seen)
        with self.assertRaises(UnbrowseError) as c:
            UnbrowseNode(token=OLD_TOKEN, base_url=self.base).do_pages("search HN stories", ["https://hn.algolia.com/?q=a"], browser="never")
        self.assertEqual(c.exception.code, "unsupported")
        self.assertFalse(any(r["url"].startswith("/v1/do") for r in self.fake.since(before)), "never isn't sent where it can't hold")

    def test_verify_candidates_and_a_stake_come_back_as_the_nodes_records(self):
        node = self.node()
        self.assertEqual(node.candidates()["routes"][0]["entries"], ["0x02"])
        self.assertEqual(self.last()["url"], "/v1/verify")
        v = node.verify("0x01", "0x02", 0)
        self.assertEqual(self.last()["body"], {"route": "0x01", "entry": "0x02", "amount": 0}, "an amount of 0 is sent: it takes the stake off")
        self.assertEqual((v["staked"], v["note"]), (0, "staked"))

    def test_an_answer_that_isnt_json_is_an_unbrowse_error_not_a_crash(self):
        with self.assertRaises(UnbrowseError) as c:
            self.node().call("no-json")
        self.assertEqual((c.exception.code, c.exception.status), ("bad_gateway", 0))

    def test_browser_never_through_the_primitive_door_is_refused_on_a_node_that_cant_keep_it(self):
        before = len(self.fake.seen)
        with self.assertRaises(UnbrowseError) as c:
            UnbrowseNode(token=OLD_TOKEN, base_url=self.base).primitive("unbrowse_do", {"goal": "search HN stories", "browser": "never"})
        self.assertEqual(c.exception.code, "unsupported")
        self.assertFalse(any(r["url"].startswith("/v1/do") for r in self.fake.since(before)))

    def test_a_page_without_a_url_is_refused_before_sending(self):
        for bad in ({"goal": "x"}, None, ("https://a.example",), ""):
            with self.assertRaises(ValueError):
                self.node().do_pages("x", [bad])

    def test_an_answer_that_isnt_a_record_is_an_unbrowse_error(self):
        with self.assertRaises(UnbrowseError) as c:
            self.node().call("a-list")
        self.assertEqual(c.exception.code, "bad_gateway")

    def test_a_token_sent_over_plain_http_to_another_machine_is_warned_about(self):
        with self.assertWarnsRegex(UserWarning, "plain http"):
            UnbrowseNode(token=TOKEN, base_url="http://node.example:7788")
        with warnings.catch_warnings():
            warnings.simplefilter("error")
            UnbrowseNode(token=TOKEN, base_url="https://node.example")
            UnbrowseNode(token=TOKEN, base_url="http://localhost:7788")

    def test_a_primitive_by_name_is_checked_before_anything_is_sent(self):
        node, before = self.node(), len(self.fake.seen)
        with self.assertRaisesRegex(ValueError, "no agent primitive 'unbrowse_scrape'"):
            node.primitive("unbrowse_scrape", {})
        with self.assertRaisesRegex(TypeError, "unbrowse_call needs route_id"):
            node.primitive("unbrowse_call", {"inputs": {}})
        self.assertEqual(len(self.fake.seen), before)
        self.assertEqual(node.primitive("unbrowse_whoami", {})["node"], "lewis-mac")

    def test_the_default_address_follows_the_nodes_port(self):
        from support import environment

        with environment(UNBROWSE_NODE=None, UNBROWSE_PORT="7801"):
            self.assertEqual(UnbrowseNode(token=TOKEN).base_url, "http://127.0.0.1:7801")

if __name__ == "__main__":
    unittest.main()
