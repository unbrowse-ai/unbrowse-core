"""The QA runner's verdicts (UNB-300): only an answer the node's tools gave, the judge found right and no rule lowered
is right; a task with no result is not run, never right.

  python3 -I qa-runner/test_qa_runner.py
"""
import io
import json
import os
import sys
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import qa_runner as qr  # noqa: E402

MASKED_LINK = "https://www.stays.example/s/Osaka/homes?place_id={session}"


def stream(*calls, inputs=None):
    """A client's stream-json: each (tool, reply) a tool_use and its tool_result."""
    lines = []
    for k, (tool, reply) in enumerate(calls):
        lines.append(json.dumps({"type": "assistant", "message": {"content": [
            {"type": "tool_use", "id": f"t{k}", "name": tool, "input": inputs[k] if inputs else {}}]}}))
        text = reply if isinstance(reply, str) else json.dumps(reply)
        lines.append(json.dumps({"type": "user", "message": {"content": [
            {"type": "tool_result", "tool_use_id": f"t{k}", "content": [{"type": "text", "text": text}]}]}}))
    return lines


def reply(site="www.stays.example", path="/s/{q}/homes", browser=False, data=None):
    return {"how": "called", "route": {"site": site, "path": path},
            "result": {"ok": True, "data": data or {"rows": ["x" * 50] * 200}, "browser": browser}}


def judged(outcome, calls, answer="Five stays", task=None):
    """A result as the gate leaves it (trace from the stream, its outcome), then the runner's reading."""
    lines = stream(*calls)
    trace, _, _ = qr.rg.parse_stream(lines)
    res = {"id": "t", "outcome": outcome, "trace": trace, "answer": {"status": "answered", "answer": answer}}
    return qr.finish(res, task or {}, lines)


class OnlyTheNodesRightAnswerIsRight(unittest.TestCase):
    def test_a_right_answer_from_the_nodes_tools_is_right(self):
        res = judged("right", [("mcp__unbrowse__unbrowse_do", reply())])
        self.assertEqual((res["class"], res["props"]["on_node"], res["props"]["node_calls"]), ("right", True, 1))

    def test_an_answer_another_tool_fetched_is_never_right(self):
        res = judged("right", [("mcp__unbrowse__unbrowse_do", reply()), ("WebFetch", "<html>five stays</html>")])
        self.assertEqual(res["class"], "infra")
        self.assertEqual(res["props"]["other_tools"], ["WebFetch"])

    def test_an_answer_with_no_call_to_the_node_is_never_right(self):
        self.assertEqual(judged("right", [])["class"], "infra")

    def test_a_provider_stop_after_a_node_reply_is_infrastructure(self):
        self.assertEqual(judged("error", [("mcp__unbrowse__unbrowse_do", reply())])["class"], "infra")

    def test_the_mask_in_the_answer_is_wrong_whatever_the_judge_said(self):
        res = judged("right", [("mcp__unbrowse__unbrowse_do", reply())], answer=f"Flat in Sumida-ku {MASKED_LINK}")
        self.assertEqual(res["class"], "wrong")
        self.assertTrue(any(w.startswith("answer_mask") for w in res["why_class"]), res["why_class"])

    def test_a_route_whose_own_site_is_the_mask_is_wrong(self):
        res = judged("right", [("mcp__unbrowse__unbrowse_do", reply(site="{session}"))])
        self.assertEqual((res["class"], res["props"]["route_mask"]), ("wrong", True))

    def test_a_second_value_that_needed_the_browser_is_wrong_where_the_task_asks_browserless(self):
        calls = [("mcp__unbrowse__unbrowse_do", reply(browser=True)), ("mcp__unbrowse__unbrowse_do", reply(browser=True))]
        self.assertEqual(judged("right", calls, task={"second_value_browserless": True})["class"], "wrong")
        self.assertEqual(judged("right", calls)["class"], "right")
        calls[-1] = ("mcp__unbrowse__unbrowse_do", reply(browser=False))
        self.assertEqual(judged("right", calls, task={"second_value_browserless": True})["class"], "right")
        calls[-1] = ("mcp__unbrowse__unbrowse_do", {"how": "called", "route": {"site": "s", "path": "/p"},
                                                     "result": {"ok": True, "data": {}}})
        self.assertEqual(judged("right", calls, task={"second_value_browserless": True})["class"], "wrong")

    def test_a_successful_direct_call_counts_as_the_second_browserless_value(self):
        task = {"second_value_browserless": True}
        calls = [("mcp__unbrowse__unbrowse_do", reply(browser=True)),
                 ("mcp__unbrowse__unbrowse_call", {"ok": True, "browser": False, "data": {"name": "another value"}})]
        res = judged("right", calls, task=task)
        self.assertEqual((res["class"], res["props"]["values_answered"]), ("right", 2))
        calls[1][1]["browser"] = True
        self.assertEqual(judged("right", calls, task=task)["class"], "wrong")

    def test_the_standalone_repeat_tasks_match_the_canonical_queries(self):
        canonical = {task["id"]: task["repeat_search"] for task in
                     qr.load_tasks(str(Path(qr.ROOT) / "test-banks/gate/bank.json")) if task.get("repeat_search")}
        standalone = {task["id"]: task for task in qr.load_tasks()}
        self.assertTrue(canonical)
        self.assertEqual({key: standalone[key]["repeat_search"] for key in canonical}, canonical)

        task = standalone["steve:github-second-search"]
        args = qr.rg.argparse.Namespace(model="fixture", judge_model="fixture", build="fixture")
        cold = dict(reply(site="github.com", browser=True), route={"site": "github.com", "id": "r1"})
        called = {"ok": True, "browser": False}
        calls = [("mcp__unbrowse__unbrowse_do", cold), ("mcp__unbrowse__unbrowse_call", called)]
        for first, expected in (("tokio", "right"), ("serde", "wrong")):
            lines = stream(*calls, inputs=[{"url": f"https://github.com/search?q={first}"},
                                           {"route_id": "r1", "inputs": {"q": "serde"}}])
            res = qr.rg.client_result(task, args, lines, "", False, 1)
            self.assertEqual(qr.finish(dict(res, outcome="right"), task, lines)["class"], expected)

    def test_the_mask_in_the_nodes_own_answer_is_wrong_though_the_agent_rebuilt_the_value(self):
        # Run 45407169058, steve:airbnb-second-search: the node answered `"results":{"{session}":[…]}` and the agent
        # built each link from the listing id, so its own answer read clean.
        masked = reply(data={"results": {"{session}": [{"id": "1"}]}})
        res = judged("right", [("mcp__unbrowse__unbrowse_do", masked)])
        self.assertEqual((res["class"], res["props"]["reply_mask"]), ("wrong", True))
        self.assertTrue(any(w.startswith("reply_mask") for w in res["why_class"]), res["why_class"])
        batch = {"how": "pages", "pages": [{"how": "called", "ok": True, "data": {"link": MASKED_LINK}}]}
        self.assertEqual(judged("right", [("mcp__unbrowse__unbrowse_do", batch)])["class"], "wrong")
        self.assertEqual(judged("right", [("mcp__unbrowse__unbrowse_do", reply())])["class"], "right")

    def test_a_page_read_off_a_snapshot_is_no_route_where_the_task_asks_for_one(self):
        # Run 45407169058, steve:espn-nba-final-scores: the node said `how: browse` ("loading the page sends no call that
        # answers the goal") and the agent read the scores off the page's snapshot.
        page = {"how": "browse", "site": "scores.example", "page": "- region \"Scoreboard\" 117-111", "why": "no call"}
        task = {"answer_by_route": True}
        res = judged("right", [("mcp__unbrowse__unbrowse_do", page)], task=task)
        self.assertEqual(res["class"], "wrong")
        self.assertTrue(any(w.startswith("no_route") for w in res["why_class"]), res["why_class"])
        self.assertEqual(judged("right", [("mcp__unbrowse__unbrowse_do", page)])["class"], "right")
        self.assertEqual(judged("right", [("mcp__unbrowse__unbrowse_do", page), ("mcp__unbrowse__unbrowse_do", reply())],
                                task=task)["class"], "right")

    def test_one_value_asked_never_proves_a_second_without_the_browser(self):
        # Run 45404719409, steve:github-second-search: the agent asked for "serde" alone, one learn through the browser.
        calls = [("mcp__unbrowse__unbrowse_do", reply(browser=False))]
        res = judged("right", calls, task={"second_value_browserless": True})
        self.assertEqual(res["class"], "wrong")
        self.assertTrue(any(w.startswith("browser") for w in res["why_class"]), res["why_class"])

    def test_each_page_of_a_batch_is_a_value_and_a_page_that_does_not_say_browser_proves_nothing(self):
        # Run 45404719409, steve:yahoo-two-prices: both prices came in one `pages` reply, whose entries carry how and
        # ok but not whether the browser answered (pages.rs page_answer).
        batch = {"how": "pages", "count": {"learned": 1, "called": 1}, "pages": [
            {"url": "https://q.example/AAPL/", "how": "learned", "ok": True, "route_id": "r1", "data": {"p": 1}},
            {"url": "https://q.example/MSFT/", "how": "called", "ok": True, "route_id": "r1", "data": {"p": 2}}]}
        res = judged("right", [("mcp__unbrowse__unbrowse_do", batch)], task={"second_value_browserless": True})
        self.assertEqual([r.get("how") for r in res["props"]["replies"]], ["learned", "called"])
        self.assertEqual(res["class"], "wrong")
        batch["pages"][1]["browser"] = False
        self.assertEqual(judged("right", [("mcp__unbrowse__unbrowse_do", batch)],
                                task={"second_value_browserless": True})["class"], "right")

    def test_the_browser_flag_is_read_past_the_gates_cut_of_the_reply(self):
        long = reply(browser=True)
        self.assertGreater(len(json.dumps(long)), 4000)
        res = judged("right", [("mcp__unbrowse__unbrowse_do", long)])
        self.assertIs(res["props"]["browser_last"], True)

    def test_a_rule_never_raises_a_verdict(self):
        for outcome, cls in (("confidently_wrong", "wrong"), ("honest_fail", "wrong"), ("error", "infra"),
                             ("unfinished", "wrong"), ("set_aside", "blocked"), ("infra", "infra")):
            self.assertEqual(judged(outcome, [("mcp__unbrowse__unbrowse_do", reply())])["class"], cls, outcome)


class TheReport(unittest.TestCase):
    def report(self, results):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "results.jsonl")
            with open(path, "w") as f:
                f.write("".join(json.dumps(r) + "\n" for r in results))
            args = qr.argparse.Namespace(results=path, tasks=qr.TASKS, ids="steve:imdb-user-rating,steve:espn-nba-final-scores",
                                         md=os.path.join(d, "r.md"), summary=os.path.join(d, "s.json"), build="test")
            with redirect_stdout(io.StringIO()):
                code = qr.cmd_report(args)
            with open(args.summary) as f:
                return code, json.load(f)

    def test_a_task_with_no_result_is_not_run_and_the_run_is_not_all_right(self):
        res = judged("right", [("mcp__unbrowse__unbrowse_do", reply())])
        res["id"] = "steve:imdb-user-rating"
        code, summary = self.report([res])
        self.assertEqual(summary["counts"]["not_run"], 1)
        self.assertEqual((code, summary["all_right"]), (3, False))

    def test_every_task_right_on_the_nodes_tools_is_the_only_all_right(self):
        rows = []
        for i in ("steve:imdb-user-rating", "steve:espn-nba-final-scores"):
            r = judged("right", [("mcp__unbrowse__unbrowse_do", reply())])
            r["id"] = i
            rows.append(r)
        code, summary = self.report(rows)
        self.assertEqual((code, summary["all_right"], summary["counts"]["right"]), (0, True, 2))
        self.assertEqual(sorted(summary["unexpected"]), ["steve:espn-nba-final-scores", "steve:imdb-user-rating"])


class TheTaskList(unittest.TestCase):
    def test_it_stands_alone_and_says_what_staging_did(self):
        tasks = qr.load_tasks()
        ids = [t["id"] for t in tasks]
        self.assertEqual(len(ids), len(set(ids)))
        for t in tasks:
            for k in ("url", "task", "check", "expect"):
                self.assertIn(k, t, t["id"])
            self.assertTrue(set(t["expect"]["class"]) <= set(qr.CLASSES), t["id"])
            if t["id"].startswith("steve:"):
                self.assertIsInstance(t["expect"]["steve_msg"], int, t["id"])
                self.assertIs(t.get("answer_by_route"), True, t["id"])
                self.assertIn("inferred", t["check"], t["id"])
        # The standalone task list carries the slice's unpaired tasks. The workflow's bisect uses the canonical bank.
        with open(os.path.join(qr.ROOT, "test-banks/gate/bank.json")) as f:
            twins = {t["id"] for t in json.load(f)["tasks"] if t.get("after")}
        with open(os.path.join(qr.ROOT, "test-banks/gate/slice.json")) as f:
            self.assertTrue(set(json.load(f)["ids"]) - twins <= set(ids), "the gate slice is in the runner's own list")

    def test_preparing_a_warm_regression_also_prepares_its_cold_task_on_the_same_node(self):
        bank = str(Path(qr.ROOT) / "test-banks/gate/bank.json")
        cold, warm = "phases:booking.com", "phases:booking.com#warm"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            with redirect_stdout(io.StringIO()):
                self.assertEqual(qr.main(["prepare", "--dir", tmp, "--tasks", bank, "--browser-pairs", "--ids", warm,
                                          "--mcp", "the-same-node.json"]), 0)
            round_dir = root / "round-0"
            self.assertIn(qr.rg.PAIRED_COLD_RULES.encode(), (round_dir / "000.args").read_bytes())
            for task_id, folder, how in ((cold, round_dir, "learned"), (warm, round_dir / "warm", "called")):
                self.assertEqual(json.loads((folder / "000.task.json").read_text())["id"], task_id)
                self.assertIn(b"the-same-node.json", (folder / "000.args").read_bytes())
                node_reply = reply(browser=how == "learned")
                node_reply["how"] = how
                node_reply["route"]["id"] = "the-paired-route"
                raw = stream(("mcp__unbrowse__unbrowse_do", node_reply))
                (folder / "000.out").write_text("\n".join(raw))
                trace, _, _ = qr.rg.parse_stream(raw)
                row = dict(id=task_id, outcome="right", trace=trace, phase="cold" if task_id == cold else "warm")
                if task_id == warm:
                    row["after"] = cold
                (folder / "000.res.json").write_text(json.dumps(row))
            (round_dir / "000.chrome-launches.txt").write_text("1\n")
            warm_evidence = round_dir / "warm" / "chrome-launches.txt"
            out = str(root / "results.jsonl")
            collect = ["collect", "--dir", tmp, "--tasks", bank, "--browser-pairs", "--out", out]
            for launches, expected in (("0\n", "right"), ("1\n", "wrong"), ("missing\n", "infra")):
                with self.subTest(warm_launches=launches):
                    warm_evidence.write_text(launches)
                    Path(out).write_text("")
                    self.assertEqual(qr.main(collect), 0)
                    self.assertEqual([(row["id"], row["class"]) for row in qr.rg.load_results(out).values()],
                                     [(cold, "right"), (warm, expected)])


class LocalResume(unittest.TestCase):
    def test_only_results_from_the_same_build_and_runner_can_resume(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            identity = {"sha": "first", "runner": "fixed-runner", "build": "first debug"}
            self.assertEqual(qr.previous_results(d, identity), {})
            (root / "run.json").write_text(json.dumps(identity))
            results = root / "results.jsonl"
            results.write_text(json.dumps({"id": "t", "node_build": "first debug"}) + "\n")
            self.assertEqual(set(qr.previous_results(d, identity)), {"t"})
            for change in ({"sha": "second", "build": "second debug"}, {"runner": "new-runner"}):
                with self.subTest(change=change), self.assertRaisesRegex(SystemExit, "different build or runner"):
                    qr.previous_results(d, dict(identity, **change))
            results.write_text(json.dumps({"id": "t", "node_build": "second debug"}) + "\n")
            with self.assertRaisesRegex(SystemExit, "include a different build"):
                qr.previous_results(d, identity)
            with results.open("a") as file:
                file.write(json.dumps({"id": "t", "node_build": "first debug"}) + "\n")
            with self.assertRaisesRegex(SystemExit, "include a different build"):
                qr.previous_results(d, identity)

    def test_replacing_a_binary_at_the_same_path_prevents_resume(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            for name in ("unbrowse-node", "unb", "agent-browser"):
                (root / name).write_bytes(name.encode())
            before = qr.binaries_identity(d)
            identity = {"build": "same ref", "binaries_sha256": before}
            (root / "run.json").write_text(json.dumps(identity))
            (root / "results.jsonl").write_text(json.dumps({"id": "t", "node_build": "same ref"}) + "\n")
            (root / "unbrowse-node").write_bytes(b"a different build")
            after = qr.binaries_identity(d)
            self.assertEqual({name for name in before if before[name] != after[name]}, {"unbrowse-node"})
            with self.assertRaisesRegex(SystemExit, "different build or runner"):
                qr.previous_results(d, dict(identity, binaries_sha256=after))


class TheClientReachesTheNodeAsThatCommitsAgentsDid(unittest.TestCase):
    """Run 45430241821 (v13.18.0): every task infra, `unb mcp` did not exist yet, so the client's MCP never started."""

    def write(self, d, name, text):
        path = os.path.join(d, name)
        with open(path, "w") as f:
            f.write(text)
        return path

    def config(self, unb_source):
        with tempfile.TemporaryDirectory() as d:
            src = self.write(d, "unb.rs", unb_source)
            tok = self.write(d, "token", "unb_k\n")
            out = os.path.join(d, "mcp.json")
            with redirect_stdout(io.StringIO()):
                qr.main(["mcp-json", "--unb", "/b/unb", "--unb-source", src, "--node", "http://127.0.0.1:1", "--token-file",
                         tok, "--out", out])
            with open(out) as f:
                return json.load(f)["mcpServers"]["unbrowse"]

    def test_a_commit_whose_unb_serves_the_mcp_is_reached_through_it(self):
        s = self.config('if args.first().map(String::as_str) == Some("mcp") {')
        self.assertEqual((s["command"], s["args"], s["env"]["UNBROWSE_AGENT_TOKEN"]), ("/b/unb", ["mcp"], "unb_k"))

    def test_a_commit_before_unb_mcp_is_reached_at_the_nodes_own_mcp(self):
        s = self.config('.args(["mcp", "add", "--transport", "http", "unbrowse", &format!("{base}/mcp")])')
        self.assertEqual(s, {"type": "http", "url": "http://127.0.0.1:1/mcp", "headers": {"Authorization": "Bearer unb_k"}})


if __name__ == "__main__":
    unittest.main()
