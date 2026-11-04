"""Reading the node's records into typed values (``models``): every field in the shape agent-api.json gives it, a node
from before a field, and a field of another type than the manifest's, which reads as left out rather than leaking into
a typed field."""

import unittest
import warnings

import support  # noqa: F401 - puts this tree's src on the path

from unbrowse import models
from unbrowse._deprecated import deprecated
from unbrowse.models._read import flag_of, number_of, optional_of, text_of
from unbrowse.models.account import Card, Whoami
from unbrowse.models.call import AnswerField, AnswerFields, CallResult
from unbrowse.models.do import DoResult, PagesResult, RouteFailure
from unbrowse.models.browse import BrowseReply
from unbrowse.models.feedback import JudgeResult, ReportResult
from unbrowse.models.route import Reputation, Route

CALL = {"ok": True, "ms": 12, "data": {"x": 1}, "error": None, "paid_usdc": 0.02, "possible_commit": False, "retry": "as_is"}
ROUTE = {"id": "hn-search", "site": "hn.algolia.com", "what": "search HN stories", "inputs": [{"name": "q", "default": "rust", "secret": False}]}


class Reading(unittest.TestCase):
    def test_a_field_reads_only_as_its_own_type(self):
        d = {"s": "x", "n": 2, "f": 1.5, "b": True, "none": None}
        self.assertEqual([text_of(d, k) for k in ("s", "n", "missing")], ["x", None, None])
        self.assertEqual([flag_of(d, k) for k in ("b", "n", "none")], [True, None, None])
        self.assertEqual([number_of(d, k) for k in ("n", "f", "b", "s")], [2.0, 1.5, None, None], "a bool is never a number")

    def test_every_model_is_importable_from_the_package_as_before(self):
        for name in models.__all__:
            self.assertTrue(hasattr(models, name), name)

    def test_a_deprecated_name_says_what_to_use_at_the_callers_line(self):
        def old_api():
            deprecated("old_api()", "call new_api()")

        with warnings.catch_warnings(record=True) as said:
            warnings.simplefilter("always")
            old_api()
        self.assertEqual([(w.category, str(w.message)) for w in said], [(DeprecationWarning, "old_api() is deprecated and goes in unbrowse 0.2.0: call new_api()")])
        self.assertEqual(said[0].filename, __file__)


class Routes(unittest.TestCase):
    def test_a_network_route_reads_its_listers_words_apart_from_its_own(self):
        r = Route.of({"id": "0xab", "site": "", "what": "", "remote": True, "fee": 0.4, "contributor": "0xfed", "listed_as": {"site": "air.example", "what": "Search flights"}, "reputation": {"default": True, "unverified": False, "counted_uses": 40, "pass_rate": 0.97}})
        self.assertEqual((r.id, r.site, r.what, r.listed_site, r.listed_what), ("0xab", "", "", "air.example", "Search flights"))
        self.assertEqual((r.remote, r.fee, r.contributor), (True, 0.4, "0xfed"))
        self.assertEqual(r.reputation, Reputation(default=True, unverified=False, counted_uses=40, pass_rate=0.97))

    def test_a_field_of_another_type_reads_as_left_out(self):
        r = Route.of({"id": "r", "site": 3, "what": None, "method": 1, "write": "yes", "fee": True, "listed_as": "not a record", "inputs": ["q", {"name": "page"}]})
        self.assertEqual((r.site, r.what, r.method, r.write, r.fee), ("", "", None, None, None))
        self.assertEqual((r.listed_site, r.listed_what), ("", ""))
        self.assertEqual([i.name for i in r.inputs], ["page"], "an input that isn't a record is passed over")

    def test_an_entry_the_node_says_nothing_about_counts_as_unverified(self):
        self.assertTrue(Reputation.of({"default": False}).unverified)
        self.assertFalse(Reputation.of({"unverified": False}).unverified)
        self.assertIsNone(optional_of(Reputation.of, {"reputation": None}, "reputation"), "no record, no reputation")
        self.assertIsNone(optional_of(Reputation.of, {"reputation": {}}, "reputation"), "an empty record says nothing")


class Calls(unittest.TestCase):
    def test_a_node_from_before_fees_were_named_for_their_currency_reads_the_same_amount(self):
        self.assertEqual(CallResult.of(dict(CALL, paid_usdc=None)).paid_usdc, None)
        old = {k: v for k, v in CALL.items() if k != "paid_usdc"}
        self.assertEqual(CallResult.of(dict(old, paid_unb=0.5)).paid_usdc, 0.5)
        self.assertIsNone(CallResult.of(dict(CALL, paid_usdc="0.02")).paid_usdc, "a paid amount that isn't a number")
        with warnings.catch_warnings(record=True) as said:
            warnings.simplefilter("always")
            self.assertEqual(CallResult.of(CALL).paid_unb, 0.02)
        self.assertEqual([w.category for w in said], [DeprecationWarning])

    def test_an_answers_fields_are_read_by_path_and_others_passed_over(self):
        f = AnswerFields.of({"returned": ["items[].name"], "more": [{"path": "items[].price", "kind": "number", "example": "3"}, "junk", {"path": "items[].url", "kind": "string", "example": 4}], "more_total": 2, "whole": False})
        self.assertEqual(f.more, [AnswerField("items[].price", "number", "3"), AnswerField("items[].url", "string", None)])
        self.assertIsNone(CallResult.of({"ok": True}).fields, "a node from before fields")

    def test_a_call_from_an_empty_record_is_a_failed_call_with_nothing_to_retry(self):
        r = CallResult.of({})
        self.assertEqual((r.ok, r.ms, r.data, r.error, r.retry, r.truncated, r.fields), (False, 0, None, None, None, None, None))


class Do(unittest.TestCase):
    def test_a_way_a_newer_node_names_is_kept_as_it_sent_it(self):
        r = DoResult.of({"how": "replayed", "route": ROUTE, "result": CALL})
        self.assertEqual((r.how, r.route.id, r.result.ok), ("replayed", "hn-search", True))
        self.assertEqual((DoResult.of({}).how, DoResult.of({}).route), ("called", None))

    def test_each_way_do_went_reads_its_own_fields(self):
        called = DoResult.of({"how": "called", "route": ROUTE, "result": CALL})
        self.assertEqual((called.how, called.route.id, called.result.ok), ("called", "hn-search", True))
        learned = DoResult.of({"how": "learned", "route": ROUTE, "result": CALL, "picked_by": "judge"})
        self.assertEqual((learned.how, learned.picked_by), ("learned", "judge"))
        network = DoResult.of({"how": "network", "entry": {"id": "0xb", "contributor": "0xfed", "fee": 0.02}, "result": CALL, "explored": True})
        self.assertEqual((network.how, network.entry.id, network.entry.fee, network.explored, network.route), ("network", "0xb", 0.02, True, None))
        browse = DoResult.of({"how": "browse", "site": "chat.example", "page": "- textbox", "why": "needs hands"})
        self.assertEqual((browse.how, browse.site, browse.result), ("browse", "chat.example", None))

    def test_a_route_that_failed_first_is_named_by_its_route_or_its_entry(self):
        self.assertEqual(RouteFailure.of({"route_id": "old", "error": "404"}), RouteFailure("old", "404"))
        self.assertEqual(RouteFailure.of({"entry_id": "0xe", "error": None}), RouteFailure("0xe", None))
        self.assertIsNone(DoResult.of({"how": "called", "route_failed": None}).route_failed)
        r = DoResult.of({"how": "network", "entry": {}, "result": CALL, "route_failed": {"entry_id": "0xe", "error": "502"}})
        self.assertEqual(r.route_failed, RouteFailure("0xe", "502"))

    def test_pages_read_each_answer_and_the_fields_each_route_can_add(self):
        r = PagesResult.of({
            "how": "pages", "ms": 900, "count": {"called": 1, "error": 1},
            "pages": [
                {"url": "https://a.example/1", "how": "called", "ms": 10, "ok": True, "route_id": "r", "data": [1]},
                {"url": "https://a.example/2", "how": "error", "ms": 5, "ok": False, "error": "502", "route_failed": {"route_id": "r", "error": "502"}},
            ],
            "fields": {"r": [{"path": "price", "kind": "number"}]},
            "pending": ["https://a.example/3"],
        })
        self.assertEqual((r.ms, r.count, r.pending), (900, {"called": 1, "error": 1}, ["https://a.example/3"]))
        self.assertEqual([(p.url, p.how, p.ok) for p in r.pages], [("https://a.example/1", "called", True), ("https://a.example/2", "error", False)])
        self.assertEqual(r.pages[1].route_failed, RouteFailure("r", "502"))
        self.assertEqual(r.fields, {"r": [AnswerField("price", "number", None)]})


class Replies(unittest.TestCase):
    def test_a_browse_reply_keeps_only_an_owner_answer_it_knows(self):
        r = BrowseReply.of({"site": "s", "output": "o", "owner": "maybe", "next": ["ask_owner", 3, "why"], "needs_owner": True})
        self.assertEqual((r.owner, r.next, r.needs_owner), (None, ["ask_owner", "why"], True))
        self.assertIsNone(BrowseReply.of({"site": "s", "output": "o", "next": []}).next)

    def test_a_report_and_a_judgment_from_an_empty_record(self):
        self.assertEqual(ReportResult.of({}), ReportResult(report=""))
        j = JudgeResult.of({"route": ROUTE, "judged": {"wrong_pages": [{"page": "p", "why": "w"}], "named": True}})
        self.assertEqual(([(w.page, w.why) for w in j.wrong_pages], j.named, j.fields), ([("p", "w")], True, []))

    def test_whoami_keeps_only_a_browser_state_it_knows(self):
        self.assertEqual(Whoami.of({"agent": "a", "address": "0x", "node": "n", "browser": "present", "browser_fetch": True}).browser, "present")
        w = Whoami.of({"agent": "a", "address": "0x", "node": "n", "browser": "broken", "browser_fetch": "yes"})
        self.assertEqual((w.browser, w.browser_fetch), (None, None))

    def test_a_card_is_references_only_so_printing_one_shows_nothing_secret(self):
        refs = {f: f"vault:card:visa:{f}" for f in ("number", "expiry", "month", "year", "yy", "cvv", "name")}
        card = Card.of(dict(refs, label="visa", last4="4242"))
        self.assertEqual(card.number, "vault:card:visa:number")
        self.assertIn("vault:card:visa:cvv", repr(card))


if __name__ == "__main__":
    unittest.main()
