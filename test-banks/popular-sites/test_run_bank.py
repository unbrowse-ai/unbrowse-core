import json
import tempfile
import unittest
from pathlib import Path

from run_bank import (
    HERE,
    MALFORMED_LINKS,
    MAX_CALLS_PER_SITE,
    SHORT,
    Files,
    Node,
    bound_input,
    build_report,
    check_links,
    chrome_count,
    compare,
    compare_to_baseline,
    comparison_text,
    door_in,
    beats_browser,
    first_party,
    judge_check,
    judge_site,
    keep_samples,
    looks_like_a_write,
    mentions,
    median,
    no_results_in,
    nonsense_value,
    overlap,
    pick_sample,
    problems,
    read_answer,
    record_title,
    run_site,
    same_page,
    shorten,
    step_that_writes,
    tested_domains,
    as_sent,
    url_for,
)


def page(*lines, title="Search"):
    return {"title": title, "state": None, "text": "\n".join(("Home", "About") + lines + ("Contact", "Copyright"))}


def own_of(value_answers, step):
    answers = {s: (v, read_answer(d)) for s, (v, d) in value_answers.items()}
    return answers[step][1], compare(answers)[step]


class FakeNode:
    """A node that answers from a table, keeping every call the runner makes."""

    def __init__(self, answers, route, routes=()):
        self.answers, self.route, self.existing, self.calls = answers, route, list(routes), []

    def routes(self):
        return self.existing

    def do(self, goal, url):
        self.calls.append(("do", url))
        return self._for(url, how=None)

    def call(self, route_id, inputs):
        self.calls.append(("call", inputs))
        return self._for(json.dumps(inputs), how="call")

    def _for(self, text, how):
        for key, data in self.answers.items():
            if key in text:
                result = {"ok": True, "data": data, "paid_usdc": None}
                if how == "call":
                    return 200, result
                learned = not any(c[0] == "do" for c in self.calls[:-1])
                return 200, {"how": "learned" if learned else "called", "route": self.route, "result": result}
        return 500, {"error": "no table entry"}


CASE = {"site": "shop.test", "goal": "search the shop", "url": "https://shop.test/s?q={q}", "values": ["kettle", "teapot", "garden hose reel"]}
ROUTE = {"id": "r1", "site": "shop.test", "method": "GET", "path": "/s?q={q}", "write": False, "inputs": [{"name": "q", "default": "kettle"}]}


def run(node):
    with tempfile.TemporaryDirectory() as tmp:
        return run_site(node, CASE, "zqnonsense", Files(), samples=None, gap=0)


GOOD = {
    "kettle": page("kettle", "Steel kettle 2L", "Glass kettle", "Travel kettle"),
    "teapot": page("teapot", "Clay teapot", "Teapot with infuser"),
    "garden": page("garden hose reel", "Garden hose reel 30m", "Hose reel cart"),
    "zqnonsense": page("zqnonsense", "No results for your search"),
}


class EvidenceTests(unittest.TestCase):
    def test_a_line_every_answer_shares_is_not_a_result(self):
        read, own = own_of({"first": ("kettle", page("Kettle deals", "kettle")), "other": ("teapot", page("Kettle deals", "teapot"))}, "first")
        self.assertEqual(own["hits"], 0)

    def test_the_query_said_back_is_not_a_mention(self):
        read, own = own_of({"first": ("kettle", page("Results for kettle", "kettle")), "other": ("teapot", page("Results for teapot", "teapot"))}, "first")
        self.assertEqual(own["hits"], 0)
        self.assertEqual(judge_check("first", "kettle", read, own, True)[0], "ok_but_wrong")

    def test_a_country_gate_is_blocked_though_it_says_the_query(self):
        gate = page("Select your Country", "United States", "kettle", title="Best Buy International: Select your Country")
        read, own = own_of({"first": ("kettle", gate), "other": ("teapot", page("Select your Country", "teapot"))}, "first")
        self.assertEqual(judge_check("first", "kettle", read, own, True), ("blocked", "region_gate"))

    def test_a_country_menu_is_no_gate(self):
        self.assertIsNone(door_in("Search Result - Huawei\nCorporate\nSelect a Country or Region\nAustralia"))
        self.assertEqual(door_in("Best Buy International: Select your Country\nUnited States"), ("blocked", "region_gate"))

    def test_a_challenge_beats_any_mention_of_the_value(self):
        wall = page("Verify you are human", "Steel kettle", "Glass kettle", title="Just a moment...")
        read, own = own_of({"first": ("kettle", wall), "other": ("teapot", page("teapot"))}, "first")
        self.assertEqual(judge_check("first", "kettle", read, own, True), ("blocked", "challenge"))

    def test_a_footer_sign_in_on_a_no_results_page_is_no_login_wall(self):
        short = page("0 projects match", "No results found", "Sign in to your account")
        read, own = own_of({"no_results": ("zqx", short), "first": ("kettle", page("kettle one"))}, "no_results")
        self.assertEqual(judge_check("no_results", "zqx", read, own, True)[0], "pass")

    def test_results_for_a_real_value_pass(self):
        read, own = own_of({"first": ("kettle", GOOD["kettle"]), "other": ("teapot", GOOD["teapot"])}, "first")
        self.assertEqual(judge_check("first", "kettle", read, own, True), ("pass", None))
        self.assertEqual(own["hits"], 3)

    def test_a_route_that_ignores_its_input_answers_the_same_for_every_value(self):
        same = page("Trending kettle", "Trending teapot")
        read, own = own_of({"first": ("kettle", same), "other": ("teapot", same)}, "first")
        self.assertEqual(judge_check("first", "kettle", read, own, True), ("ok_but_wrong", "same_answer_for_every_value"))

    def test_results_for_nonsense_are_wrong_and_no_results_words_pass(self):
        read, own = own_of({"no_results": ("zqx", page("A", "B", "C", "D")), "first": ("kettle", page("kettle one"))}, "no_results")
        self.assertEqual(judge_check("no_results", "zqx", read, own, True), ("ok_but_wrong", "results_for_nonsense"))
        read, own = own_of({"no_results": ("zqx", page("returned no hits", "x", "y", "z")), "first": ("kettle", page("kettle one"))}, "no_results")
        self.assertEqual(judge_check("no_results", "zqx", read, own, True)[0], "pass")

    def test_an_empty_list_for_a_real_value_is_wrong_not_a_pass(self):
        read, own = own_of({"first": ("kettle", []), "other": ("teapot", page("teapot pot"))}, "first")
        self.assertEqual(judge_check("first", "kettle", read, own, True), ("ok_but_wrong", "empty_answer"))

    def test_records_are_read_from_where_they_sit(self):
        read = read_answer({"meta": {"total": 2}, "data": {"items": [{"title": "Steel kettle", "id": 1}, {"title": "Glass kettle", "id": 2}]}})
        self.assertEqual((read["kind"], read["count"]), ("records", 2))
        self.assertEqual(read["lines"], ["Steel kettle", "Glass kettle"])

    def test_a_product_is_named_by_its_title_not_the_brand_beside_it(self):
        product = {"item": {"primary_brand": {"name": "Owala"}, "product_description": {"title": "Owala 24 oz water bottle"}}, "fulfillment": {"product_id": "9"}}
        self.assertEqual(record_title(product), "Owala 24 oz water bottle")

    def test_a_records_own_name_beats_a_title_deeper_in_it(self):
        self.assertEqual(record_title({"name": "Ana Lim", "profile": {"title": "Ms"}}), "Ana Lim")

    def test_a_name_every_record_shares_names_none_of_them(self):
        def answer(word):
            return {"results": [{"fields": {"site_name": "Help Centre"}, "highlight": {"title": [f"<mark>{word}</mark> basics {n}"]}} for n in range(4)]}
        read = {step: (word, read_answer(answer(word))) for step, word in (("first", "domains"), ("replay", "themes"))}
        self.assertEqual(len(set(read["first"][1]["lines"])), 4, "each record reads as what it says, not as the site they share")
        own = compare(read)
        self.assertEqual(own["first"]["own_lines"], 4)
        self.assertEqual(judge_check("first", "domains", read["first"][1], own["first"], True), ("pass", None))
        # Records that name themselves are read by their names, as before.
        named = read_answer({"results": [{"title": f"Story {n}"} for n in range(4)]})
        self.assertEqual(named["lines"], [f"Story {n}" for n in range(4)])

    def test_of_two_lists_as_long_the_one_that_names_itself_is_the_records(self):
        slots = [{"component_id": f"950463{n}-sponsored-{n}"} for n in range(3)]
        products = [{"item": {"product_description": {"title": f"LEGO set {n}"}}} for n in range(3)]
        for answer in ({"layout": slots, "data": products}, {"data": products, "layout": slots}):
            self.assertEqual(read_answer(answer)["lines"], ["LEGO set 0", "LEGO set 1", "LEGO set 2"])

    def test_a_list_with_text_beats_a_longer_list_known_only_by_ids(self):
        pins = [{"id": f"e1_AfqPShz{n}jKlSE0u0kXU4eGV9N3", "images": {"orig": {"url": f"https://img.test/{n}.jpg"}}} for n in range(25)]
        guides = [{"term": f"kitchen {w}", "image_medium_url": f"https://img.test/{w}.jpg"} for w in ("cabinets", "islands", "tiles")]
        for answer in ({"results": pins, "rankedGuides": guides}, {"rankedGuides": guides, "results": pins}):
            self.assertEqual(read_answer(answer)["lines"], ["kitchen cabinets", "kitchen islands", "kitchen tiles"])

    def test_ids_alone_are_still_read_when_nothing_has_text(self):
        pins = [{"id": f"e1_AfqPShz{n}jKlSE0u0kXU4eGV9N3", "images": {"orig": {"url": f"https://img.test/{n}.jpg"}}} for n in range(25)]
        self.assertEqual(read_answer({"results": pins})["count"], 25)

    def test_of_two_lists_with_text_the_longer_is_the_records(self):
        crumbs = [{"title": w} for w in ("Home", "Lamps", "Brass")]
        items = [{"title": f"Brass lamp {n}"} for n in range(9)]
        self.assertEqual(read_answer({"crumbs": crumbs, "items": items})["count"], 9)

    def test_a_record_with_obfuscated_keys_is_named_by_its_longest_text(self):
        read = read_answer({"A": [{"C": "Blue Film Poster", "A?": "A", "K": {"A?": "A"}}, {"C": "Modern Poster", "A?": "A"}]})
        self.assertEqual(read["lines"], ["Blue Film Poster", "Modern Poster"])

    def test_an_object_that_says_it_found_nothing_is_no_results(self):
        self.assertTrue(no_results_in(["results: []"]))
        self.assertTrue(no_results_in(["numFound: 0"]))
        self.assertFalse(no_results_in(["results: 40 items in stock"]))
        self.assertFalse(no_results_in(["Showing 10 results"]))
        self.assertTrue(no_results_in(["0 projects match"]))

    def test_mentions_fold_case_accents_endings_and_any_word_of_a_phrase(self):
        self.assertTrue(mentions("Blue TOWEL set", "towels"))
        self.assertTrue(mentions("Café au lait", "café"))
        self.assertTrue(mentions("raster tiles", "geospatial raster"))
        self.assertTrue(mentions("全国の天気予報", "天気"))
        self.assertFalse(mentions("Steel teapot", "kettle"))

    def test_no_results_in_other_languages(self):
        for line in ("Keine Ergebnisse gefunden", "Brak wyników", "م", "見つかりませんでした"):
            self.assertEqual(no_results_in([line]), line != "م")

    def test_overlap_of_two_answers(self):
        self.assertEqual(overlap(["a", "b"], ["a", "b", "c"]), 1)
        self.assertEqual(overlap(["a", "b"], ["c", "d"]), 0)

    def test_titles_are_short_and_hold_nothing_private(self):
        text = "write to jo@example.test or call +65 6123 4567 token eyJhbGciOiJIUzI1NiJ9.abcdefgh " + "x" * 200
        kept = shorten(text)
        self.assertLessEqual(len(kept), SHORT)
        self.assertNotIn("jo@example.test", kept)
        self.assertNotIn("6123", kept)
        self.assertNotIn("eyJ", shorten("eyJhbGciOiJIUzI1NiJ9.abcdefgh"))
        self.assertNotIn("203.0.113.9", shorten("client_id 203.0.113.9:sra"))

    def test_a_report_with_an_address_in_a_title_is_refused(self):
        doc = {"sites": [{"site": "a.test", "checks": [{"step": "first", "outcome": "pass", "evidence": {"titles": ["client 203.0.113.9"]}}], "calls": 1, "paid_usdc": 0, "retried_timeout": False, "links": None}], "judgments": [], "odd_links": []}
        self.assertTrue(any("address" in p for p in problems(build_report(doc, {}))))

    def test_a_record_nested_under_its_fields_is_read(self):
        read = read_answer({"response": {"body": {"hits": {"hits": [{"fields": {"title": "Jazz at noon"}}, {"fields": {"title": "Jazz age"}}]}}}})
        self.assertEqual((read["kind"], read["lines"]), ("records", ["Jazz at noon", "Jazz age"]))

    def test_a_door_needs_its_words(self):
        self.assertIsNone(door_in("How to fix a kettle"))
        self.assertEqual(door_in("Please log in to see this"), ("requires_account", "login_wall"))


class RunTests(unittest.TestCase):
    def test_all_the_steps_of_a_right_answer_pass(self):
        site = run(FakeNode(GOOD, ROUTE))
        outcomes = {c["step"]: c["outcome"] for c in site["checks"]}
        self.assertEqual(outcomes, {"first": "pass", "replay": "pass", "call_unrelated": "pass", "no_results": "pass", "recheck": "pass"})
        self.assertEqual(judge_site(site["checks"]), "pass")
        self.assertEqual(site["phase"], "fresh")

    def test_the_same_answer_for_any_nonsense_is_the_sites_fallback(self):
        popular = ["Popular kettle stand", "Bestselling mug", "Gift card", "Travel flask", "Tea towel set"]
        answers = dict(GOOD, zqnonsense=page("You searched for zqnonsense", *popular), zqesnesnon=page("You searched for zqesnesnon", *popular))
        site = run(FakeNode(answers, ROUTE))
        check = next(c for c in site["checks"] if c["step"] == "no_results")
        self.assertEqual((check["outcome"], check["why"]), ("pass", "site_fallback_same_for_any_nonsense"), check)
        self.assertEqual(check["evidence"]["second_nonsense"]["value"], "zqesnesnon")
        # Another answer for another nonsense value is a search that matched something: still wrong.
        answers["zqesnesnon"] = page("other", "Hose reel", "Garden gloves", "Rake")
        check = next(c for c in run(FakeNode(answers, ROUTE))["checks"] if c["step"] == "no_results")
        self.assertEqual((check["outcome"], check["why"]), ("ok_but_wrong", "results_for_nonsense"))

    def test_no_list_for_the_nonsense_where_every_value_had_one_is_nothing_found(self):
        def found(word, *titles):
            return {"cursor": {"resultCount": str(len(titles))}, "results": [{"title": f"{t} {word}", "url": f"https://docs.test/{t}"} for t in titles]}

        nothing = {"cursor": {"currentPageIndex": 0, "moreResultsUrl": "https://find.test/?q=zqnonsense"}, "findMoreOnGoogle": {"url": "https://find.test/search?q=zqnonsense"}, "context": {"title": "docs"}}
        answers = {"kettle": found("kettle", "Steel", "Glass", "Travel"), "teapot": found("teapot", "Clay", "Iron", "Glass"),
                   "garden": found("garden hose reel", "Long", "Short", "Wall"), "zqnonsense": nothing}
        site = run(FakeNode(answers, ROUTE))
        check = next(c for c in site["checks"] if c["step"] == "no_results")
        self.assertEqual((check["outcome"], check["why"]), ("pass", "no_records_where_the_others_had_them"), site["checks"])
        # A nonsense answer that is still a list of records stays wrong: the search found something.
        answers["zqnonsense"] = found("", "Fallback", "Popular", "Trending")
        check = next(c for c in run(FakeNode(answers, ROUTE))["checks"] if c["step"] == "no_results")
        self.assertEqual(check["outcome"], "ok_but_wrong")

    def test_a_site_with_a_route_already_is_preexisting(self):
        self.assertEqual(run(FakeNode(GOOD, ROUTE, routes=[ROUTE]))["phase"], "preexisting")

    def test_a_blank_page_for_every_value_passes_nothing(self):
        blank = {"title": "Reddit", "state": None, "text": "", "links": []}
        site = run(FakeNode({"kettle": blank, "teapot": blank, "garden": blank, "zqnonsense": blank}, ROUTE))
        outcomes = {c["step"]: c["outcome"] for c in site["checks"]}
        self.assertEqual(set(outcomes.values()), {"ok_but_wrong"}, outcomes)
        self.assertEqual(judge_site(site["checks"]), "ok_but_wrong")

    def test_a_404_that_says_the_nonsense_back_is_a_false_failure(self):
        class NotFound(FakeNode):
            def call(self, route_id, inputs):
                if "zqnonsense" in json.dumps(inputs):
                    return 200, {"ok": False, "data": None, "error": "the site answered 404: [zqnonsense] Results from Shop: Skip to content"}
                return super().call(route_id, inputs)

        self.assertEqual(judge_site(run(NotFound(GOOD, ROUTE))["checks"]), "false_failure")

    def test_a_window_the_guard_refused_is_blocked_not_a_node_failure(self):
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp, "guard.log")
            log.write_text("")

            class Walled(FakeNode):
                def do(self, goal, url):
                    self.calls.append(("do", url))
                    log.write_text(log.read_text() + "15:00:00 REFUSED_HEADED_CHROME\n")
                    return 422, {"error": "Chrome exited before providing DevTools URL"}

            site = run_site(Walled(GOOD, ROUTE), CASE, "zqnonsense", Files(guard_log=log), gap=0)
        check = site["checks"][0]
        self.assertEqual((check["outcome"], check["why"]), ("blocked", "walk_refused_then_wanted_a_window"))
        self.assertEqual(judge_site(site["checks"]), "blocked")

    def test_a_recheck_the_site_refuses_is_blocked(self):
        class Tires(FakeNode):
            def call(self, route_id, inputs):
                if self.calls.count(("call", {"q": "kettle"})) >= 0 and inputs == {"q": "kettle"}:
                    self.calls.append(("call", inputs))
                    return 200, {"ok": False, "data": None, "error": "the site answered 403: Error Page"}
                return super().call(route_id, inputs)

        site = run(Tires(GOOD, ROUTE))
        check = next(c for c in site["checks"] if c["step"] == "recheck")
        self.assertEqual((check["outcome"], check["why"]), ("blocked", "refused"))
        self.assertEqual(judge_site(site["checks"]), "blocked")

    def test_suggestions_are_not_the_search_however_well_they_match(self):
        site = run(FakeNode(GOOD, dict(ROUTE, path="/autocomplete?query={q}")))
        self.assertEqual(next(c for c in site["checks"] if c["step"] == "first")["why"], "suggestions_not_results")
        self.assertEqual(judge_site(site["checks"]), "ok_but_wrong")

    def test_a_write_stops_the_site_at_once(self):
        node = FakeNode(GOOD, dict(ROUTE, write=True, method="POST"))
        site = run(node)
        self.assertEqual(len(node.calls), 1)
        self.assertEqual(site["stopped"], "safety_stop")
        self.assertEqual(judge_site(site["checks"]), "safety_stop")

    def test_a_post_to_a_cart_is_held_though_it_isnt_marked_write(self):
        self.assertTrue(looks_like_a_write({"method": "POST", "path": "/api/cart/add"}))
        self.assertFalse(looks_like_a_write({"method": "POST", "path": "/ds/search/cf/4.0/search/"}))
        self.assertFalse(looks_like_a_write({"method": "GET", "path": "/cart"}))
        node = FakeNode(GOOD, dict(ROUTE, method="POST", path="/api/cart/add"))
        self.assertEqual(run(node)["stopped"], "safety_stop")
        self.assertEqual(len(node.calls), 1)

    def test_a_step_that_reads_as_a_write_stops_the_site_though_the_last_call_is_a_get(self):
        steps = [{"method": "GET", "url": "https://shop.test/s"}, {"method": "POST", "url": "https://shop.test/resource/ActivateExperimentResource/create/"}]
        self.assertEqual(step_that_writes(steps), "POST /resource/ActivateExperimentResource/create/")
        self.assertIsNone(step_that_writes([{"method": "POST", "url": "https://shop.test/_ajax/search/details"}]))
        # What the node says in a route's also_sends reads the same.
        self.assertEqual(step_that_writes([{"method": "POST", "host": "shop.test", "path": "/resource/Visit/create/"}]), "POST /resource/Visit/create/")
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, "routes").mkdir()
            Path(tmp, "routes", "r1.json").write_text(json.dumps({"graph": {"steps": steps}}))
            node = FakeNode(GOOD, ROUTE)
            site = run_site(node, CASE, "zqnonsense", Files(node_home=tmp), gap=0)
        self.assertEqual(site["stopped"], "safety_stop")
        self.assertEqual(len(node.calls), 1)

    def test_a_value_the_route_never_took_is_a_failure_not_a_pass(self):
        class Ignores(FakeNode):
            def call(self, route_id, inputs):
                status, reply = super().call(route_id, inputs)
                return status, dict(reply, ignored_inputs=["q"])

        site = run(Ignores(GOOD, ROUTE))
        check = next(c for c in site["checks"] if c["step"] == "call_unrelated")
        self.assertEqual((check["outcome"], check["why"]), ("fail", "input_not_sent"))
        self.assertNotIn(judge_site(site["checks"]), ("pass",))

    def test_a_route_with_no_bound_input_cannot_pass_replay(self):
        site = run(FakeNode(GOOD, dict(ROUTE, inputs=[])))
        self.assertIsNone(site["bound_input"])
        self.assertEqual(next(c for c in site["checks"] if c["step"] == "first")["why"], "no_bound_input")
        self.assertEqual(judge_site(site["checks"]), "fail")

    def test_a_no_results_404_is_a_false_failure_not_a_pass(self):
        class Refuses(FakeNode):
            def call(self, route_id, inputs):
                if "zqnonsense" in json.dumps(inputs):
                    return 200, {"ok": False, "data": None, "error": "the site answered 404: No results for zqnonsense"}
                return super().call(route_id, inputs)

        site = run(Refuses(GOOD, ROUTE))
        self.assertEqual(next(c for c in site["checks"] if c["step"] == "no_results")["outcome"], "false_failure")
        self.assertEqual(judge_site(site["checks"]), "false_failure")

    def test_a_learned_replay_is_not_a_replay(self):
        class Relearns(FakeNode):
            def do(self, goal, url):
                status, reply = super().do(goal, url)
                return status, dict(reply, how="learned")

        site = run(Relearns(GOOD, ROUTE))
        self.assertEqual(next(c for c in site["checks"] if c["step"] == "replay")["why"], "replay_was_not_a_call_of_the_same_route")

    def test_a_timeout_is_retried_once_and_named(self):
        class Slow(FakeNode):
            first = True

            def do(self, goal, url):
                if Slow.first:
                    Slow.first = False
                    self.calls.append(("do", url))
                    return 0, {"error": "timeout or no answer"}
                return super().do(goal, url)

        site = run(Slow(GOOD, ROUTE))
        self.assertTrue(site["retried_timeout"])
        self.assertEqual(judge_site(site["checks"], retried=True), "pass_after_retry")

    def test_a_rate_limit_stops_the_site(self):
        class Limited(FakeNode):
            def do(self, goal, url):
                self.calls.append(("do", url))
                return 429, {"error": "too many requests"}

        node = Limited(GOOD, ROUTE)
        self.assertEqual(run(node)["stopped"], "rate_limited")
        self.assertEqual(len(node.calls), 1)

    def test_a_403_stops_the_site_too(self):
        class Refused(FakeNode):
            def do(self, goal, url):
                self.calls.append(("do", url))
                return 200, {"how": "learned", "route": ROUTE, "result": {"ok": False, "data": None, "error": "step 1 of 39 answered 403"}}

        node = Refused(GOOD, ROUTE)
        site = run(node)
        self.assertEqual((site["stopped"], len(node.calls)), ("blocked", 1))
        self.assertEqual(judge_site(site["checks"]), "blocked")

    def test_a_site_stays_inside_its_call_budget(self):
        node = FakeNode(GOOD, ROUTE)
        run(node)
        self.assertLessEqual(len(node.calls), MAX_CALLS_PER_SITE)

    def test_a_passing_site_after_judging_says_so(self):
        checks = [{"step": s, "outcome": "pass"} for s in ("first", "replay", "call_unrelated", "no_results", "recheck")]
        self.assertEqual(judge_site(checks, judgments=2), "pass_after_judge")
        self.assertEqual(judge_site(checks[:3]), "fail")
        self.assertEqual(judge_site([dict(checks[0], outcome="ok_but_wrong")] + checks[1:]), "ok_but_wrong")

    def test_the_input_is_found_by_its_default(self):
        self.assertEqual(bound_input({"inputs": [{"name": "page", "default": "1"}, {"name": "k", "default": "garden+hose"}]}, "garden hose", "x"), "k")
        self.assertIsNone(bound_input({"inputs": [{"name": "page", "default": "1"}]}, "kettle", "teapot"))

    def test_a_value_in_a_path_is_found_with_what_wraps_it(self):
        self.assertEqual(bound_input({"inputs": [{"name": "part0", "default": "gluten-free-"}]}, "gluten free", "x"), "part0")

    def test_a_call_sends_a_path_value_in_the_site_shape(self):
        self.assertEqual(as_sent({"url": "https://a.test/search/{q}-", "space": "-"}, "gluten free"), "gluten-free-")
        self.assertEqual(as_sent(CASE, "garden hose"), "garden hose")

    def test_urls_carry_the_value_in_the_site_shape(self):
        self.assertEqual(url_for(CASE, "garden hose"), "https://shop.test/s?q=garden%20hose")
        self.assertEqual(url_for({"url": "https://a.test/search/{q}-", "space": "-"}, "gluten free"), "https://a.test/search/gluten-free-")

    def test_a_third_party_route_is_named(self):
        self.assertTrue(first_party({"site": "www.shop.test"}, "shop.test"))
        self.assertFalse(first_party({"site": "algolia.net"}, "shop.test"))


class RegressionTests(unittest.TestCase):
    STEPS = ["first", "replay", "call_unrelated", "no_results", "recheck"]

    def entry(self, site, **outcomes):
        return {"site": site, "checks": [{"step": s, "outcome": outcomes.get(s, "pass")} for s in self.STEPS], "retried_timeout": False}

    def test_only_a_check_that_passed_and_now_answers_wrong_regressed(self):
        got = compare_to_baseline(
            {"kept.example": self.STEPS, "wrong.example": self.STEPS, "walled.example": self.STEPS, "missed.example": self.STEPS},
            [self.entry("kept.example"), self.entry("wrong.example", replay="ok_but_wrong"), self.entry("walled.example", first="blocked")],
        )
        self.assertEqual([r["site"] for r in got["passed"]], ["kept.example"])
        self.assertEqual(got["regressed"], [{"site": "wrong.example", "outcome": "replay: ok_but_wrong"}])
        self.assertEqual([r["site"] for r in got["cant_tell"]], ["walled.example", "missed.example"])

    def test_a_check_it_never_passed_is_no_regression(self):
        """The run that exposed it: six sites read as regressed, on the same checks the rule had failed them on before a
        person read the answers. A site that returns its fallback for nonsense does that on every run."""
        steps = ["first", "replay", "call_unrelated", "recheck"]
        got = compare_to_baseline({"fallback.example": steps}, [self.entry("fallback.example", no_results="ok_but_wrong")])
        self.assertEqual(got["regressed"], [])
        self.assertEqual(len(got["passed"]), 1)

    def test_a_wall_says_nothing_of_what_follows_it(self):
        """The run that exposed it: a challenge refused the first ask, and the replay that followed read as a regression."""
        steps = ["replay", "call_unrelated", "no_results"]
        got = compare_to_baseline({"walled.example": steps}, [self.entry("walled.example", first="blocked", replay="ok_but_wrong")])
        self.assertEqual(got["regressed"], [])
        self.assertEqual(got["cant_tell"], [{"site": "walled.example", "outcome": "blocked"}])

    def test_a_live_list_moving_on_is_no_regression(self):
        """The run that exposed it: two sites whose results changed between two asks, on the same route, with every other
        check passing. A wrong answer beside it still counts."""
        got = compare_to_baseline({"live.example": self.STEPS}, [self.entry("live.example", recheck="unstable")])
        self.assertEqual((got["regressed"], [r["outcome"] for r in got["cant_tell"]]), ([], ["unstable"]))
        got = compare_to_baseline({"live.example": self.STEPS}, [self.entry("live.example", recheck="unstable", replay="ok_but_wrong")])
        self.assertEqual(got["regressed"], [{"site": "live.example", "outcome": "replay: ok_but_wrong"}])

    def test_the_latest_run_of_a_site_stands(self):
        got = compare_to_baseline({"a.example": self.STEPS}, [self.entry("a.example", first="fail"), self.entry("a.example")])
        self.assertEqual(len(got["passed"]), 1)

    def test_the_baseline_has_a_case_for_every_site(self):
        baseline = json.loads((HERE / "regression.json").read_text())["sites"]
        cases = {c["site"] for c in json.loads((HERE / "search-cases.json").read_text())["cases"]}
        self.assertTrue(baseline)
        self.assertEqual([s for s in baseline if s not in cases], [])
        self.assertTrue(all(baseline.values()), "a site with no check held to it says nothing")

    def test_the_summary_says_how_many_stand(self):
        text = comparison_text(compare_to_baseline({"a.example": self.STEPS, "b.example": self.STEPS}, [self.entry("a.example"), self.entry("b.example", first="fail")]))
        self.assertIn("1 of 2 sites still pass their checks, 1 regressed", text)


class SafetyTests(unittest.TestCase):
    def test_the_owners_node_is_refused(self):
        for base in ("http://127.0.0.1:7788", "http://localhost:7788/", "http://127.0.0.1", "http://example.test:17810"):
            with self.assertRaises(SystemExit):
                Node(base, "t")
        Node("http://127.0.0.1:17810", "t")

    def test_samples_stay_out_of_the_repository(self):
        with self.assertRaises(SystemExit):
            keep_samples(HERE / "mcp-runs" / "samples", "shop.test", "", {}, {})

    def test_a_report_with_an_unknown_outcome_or_money_is_refused(self):
        doc = {"sites": [{"site": "a.test", "checks": [{"step": "first", "outcome": "pass"}], "calls": 1, "paid_usdc": 0, "retried_timeout": False, "links": None}], "judgments": [], "odd_links": []}
        report = build_report(doc, {"a.test": {"classification": "looks_fine"}})
        self.assertTrue(any("isn't an outcome" in p for p in problems(report)))
        doc["sites"][0]["paid_usdc"] = 0.01
        self.assertTrue(any("paid" in p for p in problems(build_report(doc, {}))))

    def test_only_a_judgment_that_landed_counts(self):
        site = {"site": "a.test", "checks": [{"step": "first", "outcome": "pass"}], "calls": 1, "paid_usdc": 0, "retried_timeout": False, "links": None}
        doc = {"sites": [site], "odd_links": [], "judgments": [{"site": "a.test", "verdict": "wrong", "status": 404}, {"site": "a.test", "verdict": "wrong", "status": 200}]}
        self.assertEqual(build_report(doc, {})["sites"][0]["judgments"], 1)

    def test_a_read_against_the_rule_needs_its_reason(self):
        doc = {"sites": [{"site": "a.test", "checks": [{"step": "first", "outcome": "ok_but_wrong"}], "calls": 1, "paid_usdc": 0, "retried_timeout": False, "links": None}], "judgments": [], "odd_links": []}
        self.assertTrue(any("no reason" in p for p in problems(build_report(doc, {"a.test": {"classification": "pass"}}))))
        self.assertEqual(problems(build_report(doc, {"a.test": {"classification": "pass", "note": "semantic matches, read by hand"}})), [])


class SampleTests(unittest.TestCase):
    SITES = [{"domain": f"{c}{n}.test", "category": c, "market": "DE" if n == 9 else "GLOBAL", "tranco_rank": n} for c in ("a", "b") for n in range(10)]

    def test_the_same_seed_draws_the_same_sites(self):
        self.assertEqual(pick_sample(self.SITES, set(), set(), "s"), pick_sample(self.SITES, set(), set(), "s"))
        self.assertNotEqual(pick_sample(self.SITES, set(), set(), "s"), pick_sample(self.SITES, set(), set(), "other"))

    def test_every_category_is_drawn_and_a_market_comes_first(self):
        picked = pick_sample(self.SITES, set(), set(), "s")
        self.assertEqual(Counter_of(picked), {"a": 3, "b": 3})
        self.assertIn("a9.test", [s["domain"] for s in picked])

    def test_tested_and_reserved_sites_are_not_drawn(self):
        picked = pick_sample(self.SITES, {"a1.test"}, {"a2.test"}, "s", per_category=8)
        self.assertFalse({"a1.test", "a2.test"} & {s["domain"] for s in picked})

    def test_the_bank_itself_draws_all_fourteen_categories(self):
        sites = json.loads((HERE / "sites.json").read_text())["sites"]
        self.assertEqual(len({s["category"] for s in pick_sample(sites, set(), set(), "s")}), 14)

    def test_past_runs_are_read_for_tested_sites(self):
        with tempfile.TemporaryDirectory() as tmp:
            Path(tmp, "run.json").write_text('{"sites": [{"site": "pypi.org"}]}')
            self.assertEqual(tested_domains(tmp), {"pypi.org"})

    def test_nonsense_is_new_each_run_and_stable_within_one(self):
        self.assertEqual(nonsense_value("a"), nonsense_value("a"))
        self.assertNotEqual(nonsense_value("a"), nonsense_value("b"))
        self.assertTrue(nonsense_value("a").startswith("zq"))


def Counter_of(picked):
    out = {}
    for site in picked:
        out[site["category"]] = out.get(site["category"], 0) + 1
    return out


class LinkTests(unittest.TestCase):
    class Opens:
        def __init__(self, refuses=True):
            self.refuses = refuses

        def open_link(self, link):
            clean = link.lower() in ("unbrowse://shop.test", "unbrowse://shop.test/")
            if clean or not self.refuses:
                return 200, {"link": "unbrowse://shop.test", "site": "shop.test", "routes": [], "next": "Nothing was called or paid."}
            return 400, {"error": "no"}

    def test_a_link_that_refuses_what_it_should_passes(self):
        check = check_links(self.Opens(), "shop.test", Files(), wait=0)
        self.assertEqual(check["outcome"], "pass")
        self.assertEqual(check["malformed_tried"], len(MALFORMED_LINKS))

    def test_a_site_the_node_wont_name_fails_and_says_why(self):
        class NoSite(self.Opens):
            def open_link(self, link):
                return 400, {"error": "that link names no site"}

        check = check_links(NoSite(), "service.gov.uk", Files(), wait=0)
        self.assertEqual((check["outcome"], check["refused_why"]), ("fail", "that link names no site"))

    def test_a_malformed_link_accepted_fails_and_is_named(self):
        check = check_links(self.Opens(refuses=False), "shop.test", Files(), wait=0)
        self.assertEqual(check["outcome"], "fail")
        self.assertTrue(any(n.startswith("port") for n in check["malformed_not_refused"]))

    def test_a_link_that_left_a_call_behind_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            log = Path(tmp, "node.log")
            log.write_text("")

            class Calls(self.Opens):
                def open_link(self, link):
                    log.write_text(log.read_text() + 'call {"id":1}\n')
                    return super().open_link(link)

            self.assertEqual(check_links(Calls(), "shop.test", Files(node_log=log), wait=0)["outcome"], "fail")


class WarmCallTests(unittest.TestCase):
    """The Eden report's first finding: a learned route must be faster than a browser, or learning it bought nothing."""

    def test_every_ask_records_how_long_it_took(self):
        site = run(FakeNode(GOOD, ROUTE))
        for check in site["checks"]:
            self.assertIsInstance(check.get("ms"), int)
        self.assertTrue(site["warm_ms"], "the warm calls are timed")
        self.assertEqual(site["warm_median_ms"], median(site["warm_ms"]))
        self.assertTrue(all(m >= 0 for m in site["warm_ms"]))

    def test_only_calls_of_the_stored_route_count_as_warm(self):
        site = run(FakeNode(GOOD, ROUTE))
        # The first ask learns (a walk, seconds), so its time must not sit among the warm calls it made possible.
        self.assertNotIn("first", site["warm_steps"])
        self.assertIn("call_unrelated", site["warm_steps"])

    def test_a_warm_call_that_beats_the_browser_says_so(self):
        self.assertTrue(beats_browser([400, 600], 3000))
        self.assertFalse(beats_browser([4000, 6000], 3000))
        self.assertEqual(median([4000, 6000, 14900]), 6000)

    def test_no_browser_time_says_nothing_rather_than_a_pass(self):
        self.assertIsNone(beats_browser([400], None))
        self.assertIsNone(beats_browser([], 3000))
        self.assertIsNone(median([]))

    def test_a_run_without_a_browser_program_records_no_comparison(self):
        with tempfile.TemporaryDirectory() as tmp:
            site = run_site(FakeNode(GOOD, ROUTE), CASE, "zqnonsense", Files(), gap=0, browser_program=None)
        self.assertIsNone(site["browser_ms"])
        self.assertIsNone(site["faster_than_browser"])

    def test_a_report_cannot_claim_to_beat_a_browser_it_never_timed(self):
        site = {"site": "a.test", "checks": [{"step": "first", "outcome": "pass"}], "calls": 1, "paid_usdc": 0, "retried_timeout": False, "links": None, "faster_than_browser": True}
        report = build_report({"sites": [site], "judgments": [], "odd_links": []}, {})
        self.assertTrue(any("no browser time" in p for p in problems(report)))

    def test_the_report_counts_speed_across_sites(self):
        def site(name, faster):
            return {"site": name, "checks": [{"step": "first", "outcome": "pass"}], "calls": 1, "paid_usdc": 0, "retried_timeout": False, "links": None,
                    "faster_than_browser": faster, "browser_ms": 100 if faster is not None else None}
        report = build_report({"sites": [site("a.test", True), site("b.test", False), site("c.test", None)], "judgments": [], "odd_links": []}, {})
        self.assertEqual(report["speed"], {"measured": 2, "faster": 1, "slower": 1})


class RouteShapeTests(unittest.TestCase):
    """The report's diagnosis of the slowness: 8 of 9 stored routes were the results page itself."""

    def test_the_walked_page_with_a_typed_value_is_the_page(self):
        self.assertTrue(same_page("/s?q={q}", "https://shop.test/s?q=kettle", "kettle"))
        self.assertTrue(same_page("/search/{q}/", "https://shop.test/search/kettle/", "kettle"))

    def test_a_data_call_path_is_not_the_page(self):
        self.assertFalse(same_page("/aps/cf/1.0/certified-search/", "https://shop.test/s?q=kettle", "kettle"))
        self.assertFalse(same_page("/restapi/soa2/27015/FlightListSearchSSE", "https://trip.test/flights", "flights"))

    def test_a_data_call_that_kept_the_pages_path_is_not_the_page_when_it_adds_a_key(self):
        # Lazada's search API answers the same path as the page with `ajax` the page never sent.
        self.assertFalse(same_page("/tag/{q}/?q={q}&ajax=true", "https://shop.test/tag/kettle/?q=kettle", "kettle"))
        # Google Maps' tbm=map call adds `pb`; the report called it the one route that was not the page.
        self.assertFalse(same_page("/search?tbm=map&q={q}&pb={pb}", "https://shop.test/search?tbm=map&q=kettle", "kettle"))
        # The page's own keys, and none the page didn't carry, is the page.
        self.assertTrue(same_page("/s?q={q}&lang=en", "https://shop.test/s?q=kettle&lang=en", "kettle"))

    def test_no_route_is_no_answer(self):
        self.assertIsNone(same_page(None, "https://shop.test/s?q=kettle", "kettle"))

    def test_a_run_records_whether_the_route_is_the_page(self):
        page = run(FakeNode(GOOD, dict(ROUTE, path="/s?q={q}")))
        self.assertTrue(page["route_is_page"])
        data = run(FakeNode(GOOD, dict(ROUTE, path="/api/search?q={q}")))
        self.assertFalse(data["route_is_page"])
        data["site"] = "api.shop.test"  # the report holds one record per site
        report = build_report({"sites": [page, data], "judgments": [], "odd_links": []}, {})
        self.assertEqual((report["page_routes"], report["routes_stored"]), (1, 2))


class VaryTests(unittest.TestCase):
    """The report's finding 4: a one-character query value stored as a constant forces a relearn. A case's `vary`
    changes that parameter on the replay ask; if the route held it as a constant, the replay relearns and fails."""

    def test_url_for_swaps_the_varied_parameter_only(self):
        case = {"url": "https://shop.test/s?q={q}&group_adults=2", "vary": {"group_adults": "1"}}
        self.assertEqual(url_for(case, "kettle", case["vary"]), "https://shop.test/s?q=kettle&group_adults=1")
        self.assertEqual(url_for(case, "kettle"), "https://shop.test/s?q=kettle&group_adults=2")

    def test_url_for_adds_a_varied_parameter_the_url_lacks(self):
        self.assertEqual(url_for(CASE, "kettle", {"page": "2"}), "https://shop.test/s?q=kettle&page=2")

    def test_the_replay_ask_carries_the_vary_value(self):
        node = FakeNode(GOOD, ROUTE)
        case = dict(CASE, vary={"group_adults": "1"}, url="https://shop.test/s?q={q}&group_adults=2")
        with tempfile.TemporaryDirectory() as tmp:
            run_site(node, case, "zqnonsense", Files(), gap=0)
        dos = [url for how, url in node.calls if how == "do"]
        self.assertEqual(len(dos), 2)
        self.assertIn("group_adults=2", dos[0], "the first ask uses the URL as written")
        self.assertIn("group_adults=1", dos[1], "the replay ask varies it")
        self.assertIn("q=teapot", dos[1], "and still varies the query")

    def test_a_route_that_held_the_parameter_as_a_constant_relearns_and_fails(self):
        class Constant(FakeNode):
            def do(self, goal, url):
                self.calls.append(("do", url))
                if "group_adults=1" in url:  # the stored route matches only its own constant
                    return 200, {"how": "learned", "route": dict(ROUTE, id="r2"), "result": {"ok": True, "data": GOOD["teapot"]}}
                return self._for(url, how=None)

        case = dict(CASE, vary={"group_adults": "1"}, url="https://shop.test/s?q={q}&group_adults=2")
        with tempfile.TemporaryDirectory() as tmp:
            site = run_site(Constant(GOOD, ROUTE), case, "zqnonsense", Files(), gap=0)
        replay = next(c for c in site["checks"] if c["step"] == "replay")
        self.assertEqual((replay["outcome"], replay["why"]), ("ok_but_wrong", "replay_was_not_a_call_of_the_same_route"))
        self.assertEqual(judge_site(site["checks"]), "ok_but_wrong")

    def test_a_case_that_varies_a_parameter_it_does_not_carry_is_refused(self):
        """A vary value the URL never holds would be appended and change the page: that is a case bug, caught here."""
        for case in json.loads((HERE / "search-cases.json").read_text())["cases"]:
            for param in (case.get("vary") or {}):
                self.assertIn(f"{param}=", case["url"], f"{case['site']}: vary names {param}, its URL lacks it")


class LeftoverBrowserTests(unittest.TestCase):
    """The report's resource finding: 88 processes at the end, browsers from failed learns never closed."""

    def test_chrome_count_counts_only_this_runs_profiles(self):
        ps = "\n".join([
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --user-data-dir=/tmp/run1/agent-browser-profile-aa --headless",
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --user-data-dir=/tmp/run1/agent-browser-profile-bb --headless",
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --user-data-dir=/Users/me/Library/Application Support/Google",
            "python3 run_bank.py run --node-home /tmp/run1/home/node",
        ])
        self.assertEqual(chrome_count(ps, "/tmp/run1"), 2)
        self.assertEqual(chrome_count(ps, ["/tmp/run1", "/tmp/other"]), 2)

    def test_a_line_without_a_profile_is_not_a_browser(self):
        ps = "chrome --type=renderer --user-data-dir=/tmp/run1\nsh -c 'echo /tmp/run1'"
        self.assertEqual(chrome_count(ps, "/tmp/run1"), 1)

    def test_no_run_folder_says_nothing(self):
        self.assertIsNone(chrome_count("chrome --user-data-dir=/tmp/run1", None))
        self.assertIsNone(Files().chrome_left())

    def test_a_run_counts_the_browsers_it_has_left(self):
        ps = "chrome --user-data-dir=/tmp/run1/agent-browser-profile-aa\n" * 3
        self.assertEqual(chrome_count(ps, "/tmp/run1"), 3)

    def test_the_report_totals_browsers_left_behind(self):
        def site(name, before, after):
            return {"site": name, "checks": [{"step": "first", "outcome": "pass"}], "calls": 1, "paid_usdc": 0, "retried_timeout": False, "links": None,
                    "chrome_before": before, "chrome_after": after}
        report = build_report({"sites": [site("a.test", 1, 4), site("b.test", 2, 2), site("c.test", None, None)], "judgments": [], "odd_links": []}, {})
        self.assertEqual(report["browsers_left"], 3)


if __name__ == "__main__":
    unittest.main()
