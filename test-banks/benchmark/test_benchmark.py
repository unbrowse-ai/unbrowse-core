"""The benchmark's own tests (UNB-260): the frozen cohort, the plain-HTTP configuration on a stub site, and how an
attempt's class is decided from the probe and the judge. No live site is asked.

    python3 -m unittest discover -s test-banks/benchmark -p 'test_*.py'
"""
import http.server
import json
import shutil
import tempfile
import threading
import unittest
import urllib.parse
from pathlib import Path

import benchmark
import http_baseline

HERE = Path(__file__).resolve().parent


class Stub(http.server.BaseHTTPRequestHandler):
    """A search page: a list of results that name the term, a no-results page for a word nobody uses, and a wall at /wall."""

    def log_message(self, *args):
        pass

    def do_GET(self):
        parts = urllib.parse.urlsplit(self.path)
        q = urllib.parse.parse_qs(parts.query).get("q", [""])[0]
        if parts.path.startswith("/wall"):
            body = "<html><head><title>Just a moment...</title></head><body>Checking your browser before accessing. Verify you are human.</body></html>"
            self.send_response(403)
        elif q.startswith("zq"):
            body = f"<html><head><title>Search</title></head><body><nav>Home</nav><p>No results found for {q}</p><footer>About</footer></body></html>"
            self.send_response(200)
        else:
            items = "".join(f"<li>{q.title()} item {n}: a thing about {q}, ${n}.99</li>" for n in range(1, 8))
            state = json.dumps({"results": [{"name": f"{q} record {n}", "price": f"${n}.99"} for n in range(1, 8)]})
            body = (f"<html><head><title>Search</title><script type=\"application/json\">{state}</script>"
                    f"<script>var x = 'not data';</script></head><body><nav>Home</nav><ul>{items}</ul><footer>About</footer></body></html>")
            self.send_response(200)
        self.send_header("content-type", "text/html; charset=utf-8")
        self.end_headers()
        self.wfile.write(body.encode())


class StubSite:
    def __enter__(self):
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Stub)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.base = f"http://127.0.0.1:{self.server.server_address[1]}"
        return self

    def __exit__(self, *exc):
        self.server.shutdown()
        self.server.server_close()


def stub_case(base, site="stub.test", path="/search"):
    return {"site": site, "goal": "search the stub", "url": f"{base}{path}?q={{q}}", "values": ["lamp", "kettle", "garden hose"],
            "set": "hard", "right": "Items for each term; a different list per term."}


class CohortTests(unittest.TestCase):
    def setUp(self):
        self.doc = json.loads((HERE / "cohort.json").read_text())
        self.cases = self.doc["cases"]

    def test_the_cohort_is_thirty_hard_sites_and_nine_ordinary_ones_each_once(self):
        self.assertEqual(sum(c["set"] == "hard" for c in self.cases), 30)
        self.assertEqual(sum(c["set"] == "control" for c in self.cases), 9)
        self.assertEqual(len({c["site"] for c in self.cases}), 39)

    def test_every_case_can_be_asked_and_judged(self):
        for c in self.cases:
            self.assertIn("{q}", c["url"], c["site"])
            self.assertEqual(len(c["values"]), 3, c["site"])
            self.assertTrue(c["right"].strip(), c["site"])
            self.assertTrue(c["goal"].strip(), c["site"])

    def test_it_says_when_it_was_frozen_and_from_what(self):
        self.assertRegex(self.doc["frozen"], r"^\d{4}-\d\d-\d\d$")
        self.assertIn("test-banks/popular-sites/staging-hard-sites.json", self.doc["sources"])
        self.assertIn("not a sample of the web", self.doc["about"])

    def test_every_site_lands_in_exactly_one_shard_whatever_the_rotation(self):
        for rotate in (0, 1, 3):
            seen = [s for i in range(10) for s in benchmark.shard(self.cases, i, 10, rotate)]
            self.assertEqual(sorted(seen), sorted(c["site"] for c in self.cases))
        self.assertEqual(set(benchmark.shard(self.cases, 2, 10, 0)), set(benchmark.shard(self.cases, 2, 10, 1)))
        self.assertNotEqual(benchmark.shard(self.cases, 2, 10, 0)[0], benchmark.shard(self.cases, 2, 10, 1)[0])


class HttpBaselineTests(unittest.TestCase):
    def test_a_page_that_holds_the_answer_is_right_by_the_banks_own_rule(self):
        with StubSite() as stub:
            case = stub_case(stub.base)
            doc = http_baseline.run({case["site"]: case}, [case["site"]], "seed-1", gap=0)
        site = doc["sites"][0]
        self.assertEqual({c["step"]: c["outcome"] for c in site["checks"]},
                         {"first": "pass", "replay": "pass", "call_unrelated": "pass", "no_results": "pass", "recheck": "pass"})
        self.assertEqual(benchmark.hard_sites.label(site)[0], "right")
        self.assertTrue(all(c["browser"] is False for c in site["checks"]))

    def test_a_wall_is_walled_not_wrong(self):
        with StubSite() as stub:
            case = stub_case(stub.base, path="/wall")
            doc = http_baseline.run({case["site"]: case}, [case["site"]], "seed-1", gap=0)
        self.assertEqual(benchmark.hard_sites.label(doc["sites"][0])[0], "walled")

    def test_the_json_a_page_carries_is_read_and_its_code_is_not(self):
        page = http_baseline.read_page('<title>T</title><script id="__NEXT_DATA__" type="application/json">{"a": [1]}</script>'
                                       '<script>var secret = 1;</script><p>Visible</p>')
        self.assertEqual(page["state"], [{"a": [1]}])
        self.assertIn("Visible", page["text"])
        self.assertNotIn("secret", page["text"])

    def test_a_value_sent_through_a_dashed_path_comes_back_as_the_cases_value(self):
        case = {"url": "https://x.test/search/{q}-", "space": "-"}
        sent = http_baseline.run_bank.as_sent(case, "gluten free pancakes")
        self.assertEqual(http_baseline.unsend(case, sent), "gluten free pancakes")


def verdict_stream(right_data, wall=False, why="because"):
    text = "```json\n" + json.dumps({"right_data": right_data, "wall": wall, "why": why}) + "\n```"
    return json.dumps({"type": "result", "result": text}) + "\n"


class DecideTests(unittest.TestCase):
    def test_a_class_stands_only_when_the_judge_agrees_on_right_or_not(self):
        yes, no, unsure = {"right_data": True}, {"right_data": False}, {"right_data": None}
        self.assertEqual(benchmark.decide("right", None, yes), ("right", None))
        self.assertEqual(benchmark.decide("walled", None, no), ("walled", None))
        self.assertEqual(benchmark.decide("wrong", None, no), ("wrong", None))
        self.assertIsNone(benchmark.decide("right", None, no)[0])
        self.assertIsNone(benchmark.decide("wrong", None, yes)[0])
        self.assertIsNone(benchmark.decide("right", None, unsure)[0])
        self.assertIsNone(benchmark.decide("right", None, None)[0])
        self.assertIsNone(benchmark.decide(None, "the probe could not tell", yes)[0])
        for cls, judge in (("right", no), ("right", None), (None, yes)):
            self.assertTrue(benchmark.decide(cls, "x", judge)[1], "a null always says why")

    def test_a_right_answer_with_the_browsers_help_counts_only_where_the_browser_was_allowed(self):
        why = "right, but the node's browser ran recheck"
        self.assertEqual(benchmark.probe_class("fallback", "needs a browser", why, {}, {})[0], "right")
        self.assertIsNone(benchmark.probe_class("browserless", "needs a browser", why, {}, {})[0])

    def test_a_held_browser_and_no_right_answer_is_a_need_for_one(self):
        self.assertEqual(benchmark.probe_class("learn-once", "wrong", "", {}, {"held": 1})[0], "needs_browser",
                         "learned once, then the node reached for a browser again")
        walled_first = {"checks": [{"step": "first", "outcome": "blocked"}]}
        self.assertEqual(benchmark.probe_class("learn-once", "walled", "", walled_first, {"held": 3})[0], "walled",
                         "the first ask had the browser: a wall there is the site's")
        self.assertEqual(benchmark.probe_class("browserless", "walled", "", walled_first, {"held": 3})[0], "needs_browser")
        self.assertEqual(benchmark.probe_class("browserless", "wrong", "", {}, {"held": 2})[0], "needs_browser")
        self.assertEqual(benchmark.probe_class("browserless", "walled", "", {}, {"held": 2})[0], "needs_browser",
                         "a walk whose browser never started is no wall of the site's")
        self.assertEqual(benchmark.probe_class("browserless", "walled", "", {}, {"held": 0})[0], "walled")
        self.assertEqual(benchmark.probe_class("fallback", "walled", "", {}, {"held": 0})[0], "walled")
        answered = {"checks": [{"step": "first", "result_ok": True}]}
        self.assertEqual(benchmark.probe_class("fallback", "wrong", "", answered, {"held": 0})[0], "wrong")
        cls, why = benchmark.probe_class("http", "wrong", "", {"checks": [{"step": "first", "result_ok": False, "status": 0}]}, None)
        self.assertIsNone(cls, "errors and timeouts alone are no wrong data")
        self.assertIn("no step came back", why)

    def test_the_verdict_is_read_from_the_judges_stream(self):
        self.assertEqual(benchmark.read_verdict([verdict_stream(True)])["right_data"], True)
        self.assertIsNone(benchmark.read_verdict(['{"type": "result", "result": "no block"}']))
        self.assertIsNone(benchmark.read_verdict([json.dumps({"type": "result", "result": '```json\n{"right_data": "yes"}\n```'})]))


class EndToEndTests(unittest.TestCase):
    """A run with one artifact present (the plain-HTTP run 1 of a stub site standing in for every cohort site) and the
    rest missing: every expected attempt is still in the results, the missing ones null with their reason."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix="bench"))
        self.addCleanup(shutil.rmtree, self.tmp, True)

    def test_every_attempt_is_kept_and_the_checks_pass_on_a_whole_run(self):
        cohort = json.loads((HERE / "cohort.json").read_text())
        with StubSite() as stub:
            stub_doc = http_baseline.run({"s": stub_case(stub.base, "s")}, ["s"], "seed-1", samples=str(self.tmp / "samples-src"), gap=0)
        one = stub_doc["sites"][0]
        art = self.tmp / "bench" / "bench-http-r1"
        (art / "samples").mkdir(parents=True)
        sites = []
        for c in cohort["cases"]:
            sites.append(dict(one, site=c["site"]))
            target = art / "samples" / f"{c['site']}.json"
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(self.tmp / "samples-src" / "s.json", target)
        (art / "reads-bench.json").write_text(json.dumps(dict(stub_doc, sites=sites)))
        judging = self.tmp / "judging"
        self.assertEqual(benchmark.main(["judges", "--bench", str(self.tmp / "bench"), "--dir", str(judging), "--claude", "claude"]), 0)
        args = sorted((judging / "judge").glob("*.args"))
        self.assertEqual(len(args), 39, "only attempts with an answer go to the judge")
        argv = args[0].read_bytes().split(b"\0")
        self.assertEqual(argv[0], b"-p", "the arguments start at the CLI's first flag: the step names the CLI")
        prompt = argv[1].decode()
        self.assertIn("A right answer holds:", prompt)
        self.assertNotIn("pass", prompt.split("What came back")[1].split("Decide two things")[0].lower().replace("passes", ""),
                         "the judge never sees the probe's verdict")
        for n, f in enumerate(args):  # one judge disagrees, one can't tell, the rest agree
            right = False if n == 0 else None if n == 1 else True
            f.with_suffix(".out").write_text(verdict_stream(right))
        out = self.tmp / "latest.json"
        self.assertEqual(benchmark.main(["collect", "--dir", str(judging), "--out", str(out), "--run-id", "1", "--commit", "abc"]), 0)
        results = json.loads(out.read_text())
        self.assertEqual(len(results["attempts"]), 312)
        http = results["summary"]["http"]["all"]
        self.assertEqual(http["n"], 78)
        self.assertEqual(http["counts"]["right"], 37)
        self.assertEqual(http["counts"]["null"], 41, "2 the judge left open, 39 of run 2 never arrived")
        self.assertEqual(results["summary"]["browserless"]["all"]["counts"]["null"], 78)
        missing = next(a for a in results["attempts"] if a["config"] == "fallback")
        self.assertIn("no artifact", missing["null_why"])
        right = next(a for a in results["attempts"] if a["class"] == "right")
        self.assertIsInstance(right["time_to_first_right_ms"], int)
        self.assertTrue(right["judge"]["why"] and right["judge"]["evidence"])
        self.assertEqual(benchmark.check_results(results), [])
        results["attempts"].pop()
        self.assertTrue(benchmark.check_results(results), "a lost attempt fails the check")

    def test_charts_and_readme_come_from_the_results_alone(self):
        results = {"run": {"id": "1", "commit": "abc"}, "summary": benchmark.summarize([]),
                   "cohort": {"path": "c", "frozen": "2026-11-20", "sha256": "0" * 64, "hard": 30, "control": 9},
                   "judge": {"model": "sonnet", "prompt": "judge.md"}, "repeats": 2, "attempts": []}
        for theme in benchmark.THEMES:
            svg = benchmark.outcome_chart(results, theme)
            self.assertTrue(svg.startswith("<svg") and "Did the right data come back?" in svg)
            self.assertIn("no right answer to time", benchmark.timing_chart(results, theme))
        self.assertEqual(benchmark.readme(results), benchmark.readme(json.loads(json.dumps(results))))


if __name__ == "__main__":
    unittest.main()
