"""The node's browser driven by hand (``Browser``): each method's command word by word, against a stub node that keeps
what it was sent, and the whole flow against the fake node (fake_node.py)."""

import unittest

import support  # noqa: F401 - puts this tree's src on the path

from fake_node import TOKEN, AgainstFakeNode
from unbrowse import BrowseReply, Browser, BrowserMissingError, LearnedRoute, UnbrowseNode


class StubNode:
    """Keeps each browse command it's sent, with the request's timeout, and answers what ``replies`` holds next."""

    session = "stub-session"

    def __init__(self, *replies: BrowseReply):
        self.sent = []
        self.replies = list(replies)

    def browse(self, args, site="", goal="", timeout=None, session=None):
        self.sent.append({"do": args, "site": site, "goal": goal, "timeout": timeout, "session": session})
        return self.replies.pop(0) if self.replies else BrowseReply(site=site or "shop.example", output="ok")


SEND = LearnedRoute(route_id="send-message", what="send a message", inputs=["text"], write=True)


class Commands(unittest.TestCase):
    """Each method sends its command and flags in the order the browser program takes them."""

    def browser(self):
        node = StubNode()
        return node, Browser(node, site="shop.example")

    def test_each_method_sends_its_words(self):
        cases = [
            (lambda b: b.snapshot(), ["snapshot"]),
            (lambda b: b.snapshot(interactive=True, compact=True), ["snapshot", "-i", "-c"]),
            (lambda b: b.snapshot(depth=0, selector="#main"), ["snapshot", "-d", "0", "-s", "#main"]),
            (lambda b: b.click("@e1"), ["click", "@e1"]),
            (lambda b: b.dblclick("@e1"), ["dblclick", "@e1"]),
            (lambda b: b.fill("@e2", "hi"), ["fill", "@e2", "hi"]),
            (lambda b: b.type("@e2", "more"), ["type", "@e2", "more"]),
            (lambda b: b.press("Enter"), ["press", "Enter"]),
            (lambda b: b.select("@e3", "SG"), ["select", "@e3", "SG"]),
            (lambda b: b.check("@e4"), ["check", "@e4"]),
            (lambda b: b.uncheck("@e4"), ["uncheck", "@e4"]),
            (lambda b: b.hover("@e5"), ["hover", "@e5"]),
            (lambda b: b.focus("@e5"), ["focus", "@e5"]),
            (lambda b: b.scroll("up"), ["scroll", "up"]),
            (lambda b: b.scroll("down", 0, selector=".list"), ["scroll", "down", "0", "--selector", ".list"]),
            (lambda b: b.scroll_into_view("@e6"), ["scrollintoview", "@e6"]),
            (lambda b: b.upload("@e7", "a.png", "b.png"), ["upload", "@e7", "a.png", "b.png"]),
            (lambda b: b.get("title"), ["get", "title"]),
            (lambda b: b.get("text", "@e1"), ["get", "text", "@e1"]),
            (lambda b: b.is_("visible", "@e1"), ["is", "visible", "@e1"]),
            (lambda b: b.wait(), ["wait"]),
            (lambda b: b.wait("#results", url="**/done", load="networkidle", fn="window.ready"), ["wait", "#results", "--url", "**/done", "--load", "networkidle", "--fn", "window.ready"]),
            (lambda b: b.find("text", "Next", "click"), ["find", "text", "Next", "click"]),
            (lambda b: b.back(), ["back"]),
            (lambda b: b.forward(), ["forward"]),
            (lambda b: b.reload(), ["reload"]),
            (lambda b: b.screenshot(), ["screenshot"]),
            (lambda b: b.screenshot("/tmp/s.png", full=True, annotate=True), ["screenshot", "/tmp/s.png", "--full", "--annotate"]),
            (lambda b: b.run("get", "attr", "@e2", "href"), ["get", "attr", "@e2", "href"]),
            (lambda b: b.close(), ["close"]),
        ]
        for call, words in cases:
            node, b = self.browser()
            call(b)
            self.assertEqual(node.sent[-1]["do"], words)
            self.assertEqual((node.sent[-1]["site"], node.sent[-1]["session"]), ("shop.example", "stub-session"))

    def test_a_command_that_waits_long_asks_the_request_to_wait_longer(self):
        node, b = self.browser()
        b.click("@e1")
        self.assertIsNone(node.sent[-1]["timeout"], "the client's own timeout")
        b.eval("await slow()", timeout_ms=120000)
        self.assertEqual(node.sent[-1]["timeout"], 120 + 60)
        b.ask_owner("sign in")
        self.assertEqual(node.sent[-1]["timeout"], 300 + 30, "the owner has 5 minutes unless told")
        b.ask_owner("sign in", timeout_s=5000)
        self.assertEqual(node.sent[-1]["timeout"], 1800 + 30, "and never more than the node waits")

    def test_a_route_learned_twice_is_listed_once(self):
        node = StubNode(BrowseReply(site="chat.example", output="", learned=[SEND]), BrowseReply(site="chat.example", output="", learned=[SEND]))
        b = Browser(node)
        b.click("@e1")
        b.click("@e1")
        self.assertEqual(b.learned, [SEND])
        self.assertEqual(b.site, "chat.example", "the site the reply names")

    def test_the_route_for_the_goal_holds_until_a_new_page_has_none(self):
        node = StubNode(
            BrowseReply(site="chat.example", output="", route_for_goal=SEND),
            BrowseReply(site="chat.example", output=""),
            BrowseReply(site="chat.example", output=""),
        )
        b = Browser(node, goal="send a message")
        b.open("https://chat.example/inbox")
        self.assertEqual(b.route_for_goal, SEND)
        b.snapshot()
        self.assertEqual(b.route_for_goal, SEND, "a step on the same page keeps it")
        b.open("https://chat.example/settings", goal="change my name")
        self.assertIsNone(b.route_for_goal, "a new page without one clears it")
        self.assertEqual(b.goal, "change my name")

    def test_a_failing_body_is_the_error_seen_even_when_closing_fails_too(self):
        class Failing(StubNode):
            def browse(self, args, **kw):
                if args == ["close"]:
                    raise BrowserMissingError("no browser", 422, "browser_missing")
                return super().browse(args, **kw)

        with self.assertRaisesRegex(RuntimeError, "the body"), self.assertWarnsRegex(RuntimeWarning, "failed too"):
            with Browser(Failing(), site="shop.example"):
                raise RuntimeError("the body")
        with self.assertRaises(BrowserMissingError):
            with Browser(Failing(), site="shop.example"):
                pass

    def test_leaving_a_browser_that_never_opened_a_page_sends_nothing(self):
        node = StubNode()
        with Browser(node):
            pass
        self.assertEqual(node.sent, [])


class AgainstTheNode(AgainstFakeNode):
    def test_the_browsers_methods_raise_browser_missing_on_a_node_without_it(self):
        b = self.node().browser(session="no-browser")
        with self.assertRaises(BrowserMissingError) as c:
            b.open("https://shop.example/")
        self.assertEqual(c.exception.install, "unbrowse browser install")
        with self.assertRaises(BrowserMissingError):
            b.snapshot()

    def test_a_browser_keeps_to_its_site_and_goal_and_gathers_what_it_learned(self):
        b = self.node().browser(goal="send a message")
        opened = b.open("https://chat.example.com/inbox")
        self.assertEqual(self.last()["body"], {"do": ["open", "https://chat.example.com/inbox"], "site": "", "goal": "send a message", "session": b.session})
        self.assertEqual(b.site, "chat.example.com")
        self.assertEqual(opened.route_for_goal.route_id, "send-message")
        self.assertEqual(b.route_for_goal.route_id, "send-message")

        b.snapshot(interactive=True, depth=3, selector="#main")
        self.assertEqual(self.last()["body"], {"do": ["snapshot", "-i", "-d", "3", "-s", "#main"], "site": "chat.example.com", "goal": "send a message", "session": b.session})

        b.fill("@e4", "hello there")
        clicked = b.click("@e5")
        b.click("@e5")
        self.assertEqual(clicked.learned[0].route_id, "send-message")
        self.assertEqual(clicked.note, "A route does this now")
        self.assertEqual(len(b.learned), 1, "a route learned twice is listed once")

        b.wait(text="Sent", timeout_ms=5000)
        self.assertEqual(self.last()["body"]["do"], ["wait", "--text", "Sent", "--timeout", "5000"])
        b.wait(500)
        self.assertEqual(self.last()["body"]["do"], ["wait", "500"])
        b.find("role", "button", "click", name="Send", exact=True)
        self.assertEqual(self.last()["body"]["do"], ["find", "role", "button", "click", "--name", "Send", "--exact"])
        b.find("label", "Email", "fill", "me@example.com")
        self.assertEqual(self.last()["body"]["do"], ["find", "label", "Email", "fill", "me@example.com"])
        b.scroll("down", 400)
        self.assertEqual(self.last()["body"]["do"], ["scroll", "down", "400"])
        b.attr("@e2", "href")
        self.assertEqual(self.last()["body"]["do"], ["get", "attr", "@e2", "href"])

    def test_a_browser_asks_the_owner_for_what_only_they_can_do_and_hears_how_it_went(self):
        b = self.node().browser(site="chat.example.com")
        r = b.ask_owner("sign in to the chat", timeout_s=600)
        self.assertEqual(self.last()["body"], {"do": ["ask_owner", "sign in to the chat", "--timeout", "600"], "site": "chat.example.com", "goal": "", "session": b.session})
        self.assertEqual((r.owner, r.url), ("done", "https://chat.example.com/inbox"))
        b.ask_owner("pass the check")
        self.assertEqual(self.last()["body"]["do"], ["ask_owner", "pass the check"])
        self.assertIsNone(b.snapshot().owner, "only an ask says how the owner answered")

    def test_a_browser_used_as_a_context_closes_itself(self):
        with self.node().browser() as b:
            b.open("https://shop.example.com/")
        self.assertEqual(self.last()["body"]["do"], ["close"])
        self.assertEqual(self.last()["body"]["site"], "shop.example.com")

    def test_each_client_browses_in_its_own_session_so_two_agents_on_one_site_each_drive_their_own_page(self):
        a, b = self.node(), self.node()
        self.assertTrue(a.session and b.session and a.session != b.session, "a session drawn fresh per client")
        a.browser().open("https://shop.example/a")
        b.browser().open("https://news.example/b")
        self.assertEqual(a.browse(["get", "url"]).site, "shop.example", "a's next command acts on a's page")
        self.assertEqual(self.last()["body"]["session"], a.session)
        a.do("search HN stories")
        self.assertEqual(self.last()["body"]["session"], a.session, "a page do opens is the client's session's too")
        named = UnbrowseNode(token=TOKEN, base_url=self.base, session="checkout")
        self.assertEqual(named.session, "checkout")
        named.browser(session="other").snapshot()
        self.assertEqual(self.last()["body"]["session"], "other", "a browser can name its own")

    def test_eval_gives_a_long_script_its_time(self):
        b = self.node().browser(site="shop.example")
        b.eval("document.title")
        self.assertEqual(self.last()["body"]["do"], ["eval", "document.title"])
        b.eval("await slow()", timeout_ms=120000)
        self.assertEqual(self.last()["body"]["do"], ["eval", "--timeout", "120000", "await slow()"])


if __name__ == "__main__":
    unittest.main()
