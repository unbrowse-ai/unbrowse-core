"""The gate bank's runner writes down what the client model and the judge model said, and decides nothing itself.

A stand-in `claude` (written per test) plays both models; no key, node or site is needed.
Run: python3 -m unittest discover -s test-banks/gate -p 'test_*.py' -v
"""
import json
import os
import pathlib
import re
import stat
import sys
import tempfile
import textwrap
import unittest

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import run_gate  # noqa: E402
import answer_source  # noqa: E402

FAKE = textwrap.dedent(r'''
    #!/usr/bin/env python3
    import json, os, sys
    args = sys.argv[1:]
    prompt = args[args.index("-p") + 1]
    is_client = "--mcp-config" in args
    with open(os.environ["FAKE_LOG"], "a") as f:
        f.write(json.dumps({"client": is_client, "prompt": prompt, "args": args}) + "\n")
    def say(ev):
        print(json.dumps(ev))
    if is_client:
        sc = json.loads(os.environ["FAKE_CLIENT"])
        if sc.get("tool_text") is not None:
            say({"type": "assistant", "message": {"content": [{"type": "tool_use", "id": "t1",
                 "name": sc.get("tool", "mcp__unbrowse__unbrowse_do"), "input": {"url": "https://example.com"}}]}})
            say({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1",
                 "content": [{"type": "text", "text": sc["tool_text"]}]}]}})
        final = sc.get("final", "")
        if sc.get("answer") is not None:
            final += "\n```json\n" + json.dumps(sc["answer"]) + "\n```"
        if sc.get("sleep"):
            import time
            time.sleep(sc["sleep"])
        say({"type": "result", "result": final, "total_cost_usd": 0.01, "num_turns": 2})
    else:
        say({"type": "result", "result": os.environ["FAKE_JUDGE"], "total_cost_usd": 0.001})
''').lstrip()

TASK = {"id": "u6:t1", "source": "unbrowse6", "url": "https://example.com/", "task": "Find the code",
        "check": "regex:8507\\.60"}
ANSWERED = {"status": "answered", "answer": "HTS 8507.60", "items": [], "source_url": "https://example.com/"}


def judged(meets, finished=True):
    return "```json\n" + json.dumps({"meets_check": meets, "finished": finished, "why": "w"}) + "\n```"


class Fixture(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        d = pathlib.Path(self.tmp.name)
        self.claude = d / "claude"
        self.claude.write_text(FAKE)
        self.claude.chmod(self.claude.stat().st_mode | stat.S_IEXEC)
        self.bank = d / "bank.json"
        self.bank.write_text(json.dumps({"tasks": [TASK, dict(TASK, id="u6:t2")]}))
        self.out = d / "results.jsonl"
        self.log = d / "calls.jsonl"
        os.environ["FAKE_LOG"] = str(self.log)

    def tearDown(self):
        self.tmp.cleanup()

    def run_bank(self, client, judge_text=judged(True), ids="u6:t1", more=()):
        os.environ["FAKE_CLIENT"] = json.dumps(client)
        os.environ["FAKE_JUDGE"] = judge_text
        run_gate.main(["run", "--mcp", "mcp.json", "--out", str(self.out), "--claude", str(self.claude),
                       "--bank", str(self.bank), "--ids", ids, "--jobs", "1", "--timeout", "60", *more])
        return run_gate.load_results(str(self.out))

    def calls(self):
        return [json.loads(l) for l in self.log.read_text().splitlines()] if self.log.exists() else []



class Runner(Fixture):
    def test_an_answer_the_judge_finds_meets_its_check_is_right(self):
        res = self.run_bank({"tool_text": "rows", "answer": ANSWERED})
        self.assertEqual(res["u6:t1"]["outcome"], "right")
        judge = [c for c in self.calls() if not c["client"]]
        self.assertEqual(len(judge), 1)
        self.assertIn("regex:8507\\.60", judge[0]["prompt"])
        self.assertIn("HTS 8507.60", judge[0]["prompt"])
        self.assertNotIn("--mcp-config", judge[0]["args"])

    def test_the_judge_decides_not_a_script(self):
        # The answer would pass the check's regex; the judge says it does not meet it, and the judge's word stands.
        res = self.run_bank({"tool_text": "rows", "answer": ANSWERED}, judged(False))
        self.assertEqual(res["u6:t1"]["outcome"], "confidently_wrong")

    def test_a_wall_is_set_aside_and_never_judged(self):
        res = self.run_bank({"tool_text": "captcha", "answer": {"status": "gate", "gate": {"kind": "bot"}}})
        self.assertEqual(res["u6:t1"]["outcome"], "set_aside")
        self.assertEqual([c for c in self.calls() if not c["client"]], [])

    def test_an_honest_failure(self):
        res = self.run_bank({"tool_text": "500", "answer": {"status": "failed", "answer": ""}})
        self.assertEqual(res["u6:t1"]["outcome"], "honest_fail")

    def test_a_page_that_needed_clicks_the_agent_did_not_finish(self):
        res = self.run_bank({"tool_text": '{"how": "browse"}', "answer": ANSWERED}, judged(True, finished=False))
        self.assertEqual(res["u6:t1"]["outcome"], "unfinished")
        self.assertTrue(res["u6:t1"]["needed_hands"])

    def test_no_final_json_is_an_error(self):
        res = self.run_bank({"tool_text": "rows", "final": "I ran out of turns"})
        self.assertEqual(res["u6:t1"]["outcome"], "error")

    def test_a_judge_without_a_verdict_is_rerun_not_scored(self):
        res = self.run_bank({"tool_text": "rows", "answer": ANSWERED}, "I think it is fine")
        self.assertEqual(res["u6:t1"]["outcome"], "infra")

    def test_a_server_that_never_connected_is_rerun_not_scored(self):
        res = self.run_bank({"tool_text": None, "final": "The unbrowse tools are not available (failed to connect)."})
        self.assertEqual(res["u6:t1"]["outcome"], "infra")

    def test_a_rerun_skips_finished_tasks_and_retries_infra(self):
        self.run_bank({"tool_text": None, "final": "failed to connect"}, ids="u6:t1,u6:t2")
        before = len(self.calls())
        res = self.run_bank({"tool_text": "rows", "answer": ANSWERED}, ids="u6:t1,u6:t2")
        self.assertEqual({r["outcome"] for r in res.values()}, {"right"})
        self.run_bank({"tool_text": "rows", "answer": ANSWERED}, ids="u6:t1,u6:t2")
        self.assertEqual(len(self.calls()), before + 4)  # two clients and two judges, then nothing

    # Steve QA 2026-11-24, UNB-300: the nightly bank 45323992199 scored seven tasks right that never called the node:
    # its client had Bash and WebFetch, and the judge found their answers met the check.
    def test_an_answer_fetched_without_the_node_is_never_scored_right(self):
        for tool in ("Bash", "WebFetch"):
            with self.subTest(tool=tool):
                r = self.run_bank({"tool": tool, "tool_text": "HTS 8507.60", "answer": ANSWERED})["u6:t1"]
                self.assertEqual(r["outcome"], "infra")
                self.assertEqual(r["fail_reason"], f"off_node: {tool}")

    def test_an_answer_given_with_no_call_to_the_node_is_never_scored_right(self):
        r = self.run_bank({"tool_text": None, "answer": ANSWERED})["u6:t1"]
        self.assertEqual((r["outcome"], r["fail_reason"]), ("infra", "off_node: an answer with no call to the node"))

    # UNB-300, the QA runner's first local run (24 Nov 2026, Claude Code 2.1.331): the CLI loads an MCP server's tools
    # through its own ToolSearch before the first call, so every answer the node gave was set down as off_node.
    def test_loading_the_nodes_own_tools_is_not_answering_from_elsewhere(self):
        res = {"answer": ANSWERED, "final_text": "", "trace": [
            {"tool": "ToolSearch", "result": "mcp__unbrowse__unbrowse_do"},
            {"tool": "mcp__unbrowse__unbrowse_do", "result": "{\"how\": \"called\"}"}]}
        self.assertIsNone(run_gate.first_outcome(res), res.get("fail_reason"))
        res["trace"].append({"tool": "WebFetch", "result": "<html>"})
        self.assertEqual((run_gate.first_outcome(res), res["fail_reason"]), ("infra", "off_node: WebFetch"))

    # UNB-300 (F24 in the fake-green inventory): the gate slice scored u6:patent-analyst-1 (route `path: {session}`) and
    # u6:airline-revenue-4 (route `site: {session}`) right, because its judge reads only the answer (QA runner run
    # 45404719409, staging 558e9529f). `{session}` is the node's placeholder, never the site's value.
    def test_a_route_whose_own_site_or_path_is_the_mask_is_never_right(self):
        for route in ({"site": "example.com", "path": "{session}"}, {"site": "{session}", "path": "/api/q"}):
            with self.subTest(route=route):
                self.out.unlink(missing_ok=True)
                reply = {"how": "called", "route": route, "result": {"ok": True, "data": {"code": "8507.60"}}}
                r = self.run_bank({"tool_text": json.dumps(reply), "answer": ANSWERED})["u6:t1"]
                self.assertEqual(r["outcome"], "confidently_wrong")
                self.assertIn("route_mask", r["fail_reason"])

    # UNB-300, Airbnb (QA runner run 45407169058): the node answered `"results": {"{session}": [...]}` and the agent
    # rebuilt the links itself, so its answer read clean and the judge passed it.
    def test_the_nodes_own_answer_reading_the_mask_is_never_right_though_the_agent_rebuilt_it(self):
        reply = {"how": "called", "route": {"site": "example.com", "path": "/api/q"},
                 "result": {"ok": True, "data": {"link": "https://example.com/s?place_id={session}"}}}
        r = self.run_bank({"tool_text": json.dumps(reply), "answer": ANSWERED})["u6:t1"]
        self.assertEqual(r["outcome"], "confidently_wrong")
        self.assertIn("reply_mask", r["fail_reason"])

    def test_an_answer_reading_the_mask_is_never_right(self):
        answer = dict(ANSWERED, answer="HTS 8507.60 https://example.com/s?id={session}")
        r = self.run_bank({"tool_text": "rows", "answer": answer})["u6:t1"]
        self.assertEqual(r["outcome"], "confidently_wrong")
        self.assertIn("answer_mask", r["fail_reason"])

    def test_a_route_with_no_mask_stays_right(self):
        reply = {"how": "called", "route": {"site": "example.com", "path": "/api/q"},
                 "result": {"ok": True, "data": {"code": "8507.60"}}}
        r = self.run_bank({"tool_text": json.dumps(reply), "answer": ANSWERED})["u6:t1"]
        self.assertEqual(r["outcome"], "right")

    # UNB-300 red team, 25 Nov 2026: the reader read only result.data and the literal `{session}`, so a browse reply's
    # page text, a URL-encoded mask and a mask written as entities all went through as right (rt.py mask_*).
    def test_the_mask_anywhere_in_the_reply_and_however_encoded_is_never_right(self):
        cases = [
            ("reply_mask", {"how": "browse", "page": {"text": "Listing https://example.com/rooms?id={session}"}}),
            ("reply_mask", {"how": "called", "route": {"site": "example.com", "path": "/api/q"},
                            "result": {"ok": True, "links": ["https://example.com/r?id=%7Bsession%7D"]}}),
            ("reply_mask", {"how": "called", "route": {"site": "example.com", "path": "/api/q"},
                            "result": {"ok": True, "data": {"href": "/r?id=%257Bsession%257D"}}}),
            ("route_mask", {"how": "called", "route": {"site": "example.com", "path": "/api/%7Bsession%7D"},
                            "result": {"ok": True, "data": {"code": "8507.60"}}}),
            ("reply_mask", {"how": "called", "route": {"site": "example.com", "path": "/api/q"},
                            "result": {"ok": True, "data": {"t": "&#123;session&#125;"}}}),
        ]
        for rule, reply in cases:
            with self.subTest(reply=reply):
                self.out.unlink(missing_ok=True)
                r = self.run_bank({"tool_text": json.dumps(reply), "answer": ANSWERED})["u6:t1"]
                self.assertEqual(r["outcome"], "confidently_wrong")
                self.assertIn(rule, r["fail_reason"])
        self.out.unlink(missing_ok=True)
        answer = dict(ANSWERED, answer="HTS 8507.60 https://example.com/s?id=%7Bsession%7D")
        r = self.run_bank({"tool_text": "rows", "answer": answer})["u6:t1"]
        self.assertEqual((r["outcome"], "answer_mask" in r["fail_reason"]), ("confidently_wrong", True))

    def test_a_route_s_account_of_the_jar_s_values_is_not_a_mask(self):
        reply = {"how": "called", "route": {"site": "example.com", "path": "/api/q",
                                            "headers": {"cookie": "sid={session}"}},
                 "result": {"ok": True, "data": {"code": "8507.60"}}}
        r = self.run_bank({"tool_text": json.dumps(reply), "answer": ANSWERED})["u6:t1"]
        self.assertEqual(r["outcome"], "right")

    def test_a_query_value_the_jar_supplies_is_not_a_masked_address(self):
        path = ("/1/indexes/Item_dev/query?x-algolia-agent=Algolia+for+JavaScript&x-algolia-api-key={session}"
                "&x-algolia-application-id=UJ5WYC0L7X")
        reply = {"how": "called", "route": {"site": "uj5wyc0l7x-dsn.algolia.net", "path": path},
                 "result": {"ok": True, "data": {"hits": [{"title": "Postgres WASM", "points": 887}]}}}
        r = self.run_bank({"tool_text": json.dumps(reply), "answer": ANSWERED})["u6:t1"]
        self.assertEqual(r["outcome"], "right", r.get("fail_reason"))
        self.out.unlink(missing_ok=True)
        reply["route"]["path"] = "/1/indexes/{session}/query?x-algolia-api-key=abc"
        r = self.run_bank({"tool_text": json.dumps(reply), "answer": ANSWERED})["u6:t1"]
        self.assertIn("route_mask", r["fail_reason"])

    def test_another_server_s_tool_whose_name_starts_like_the_node_s_is_not_the_node(self):
        trace = [{"tool": "mcp__unbrowse-brain__brain_route", "result": "{}"}]
        self.assertEqual(answer_source.off_node(trace), "mcp__unbrowse-brain__brain_route")
        self.assertIsNone(answer_source.off_node([{"tool": "mcp__unbrowse__unbrowse_do", "result": "{}"}]))

    def test_keys_in_a_tool_reply_never_reach_the_results(self):
        self.run_bank({"tool_text": "token unb_abcdefghijklmnop here", "answer": ANSWERED})
        self.assertNotIn("unb_abcdefghijklmnop", self.out.read_text())

    def test_the_client_gets_only_the_nodes_tools(self):
        self.run_bank({"tool_text": "rows", "answer": ANSWERED})
        args = [c for c in self.calls() if c["client"]][0]["args"]
        self.assertEqual(args[args.index("--allowedTools") + 1], "mcp__unbrowse")
        self.assertIn("--strict-mcp-config", args)
        for tool in ("Bash", "WebFetch", "WebSearch", "Read", "Write"):
            self.assertIn(tool, args[args.index("--disallowedTools") + 1].split(","))


# A stand-in node: a process that holds `mb` MB, its pid in a file the way scratch-node.sh writes node.pid.
NODE = "import sys, time\nheld = bytearray(int(sys.argv[1]) << 20)\nfor i in range(0, len(held), 4096):\n    held[i] = 1\ntime.sleep(120)\n"


class TheNodesMemory(Fixture):
    """G09 (UNB-208): the bank records each task's peak node memory, and a node killed at the cap is a fail: memory."""

    def node(self, mb):
        import subprocess
        p = subprocess.Popen([sys.executable, "-c", NODE, str(mb)])
        self.addCleanup(lambda: (p.kill(), p.wait()))
        pid = pathlib.Path(self.tmp.name) / "node.pid"
        pid.write_text(f"{p.pid}\n")
        for _ in range(100):
            if (run_gate.rss_mb(p.pid) or 0) >= mb:
                break
            import time
            time.sleep(0.05)
        return p, pid

    def test_each_task_records_the_nodes_peak_memory(self):
        _, pid = self.node(64)
        res = self.run_bank({"tool_text": "rows", "answer": ANSWERED, "sleep": 1},
                            more=["--node-pid-file", str(pid), "--rss-every", "0.2"])
        self.assertEqual(res["u6:t1"]["outcome"], "right")
        self.assertGreaterEqual(res["u6:t1"]["node_peak_rss_mb"], 64)
        self.assertLess(res["u6:t1"]["node_peak_rss_mb"], run_gate.RSS_CAP_MB)

    def test_a_node_killed_at_the_cap_is_a_fail_for_memory_never_a_rerun(self):
        p, pid = self.node(96)
        res = self.run_bank({"tool_text": "rows", "answer": ANSWERED, "sleep": 2}, ids="u6:t1,u6:t2",
                            more=["--node-pid-file", str(pid), "--rss-every", "0.2", "--rss-cap-mb", "64"])
        self.assertIsNotNone(p.poll(), "the node over its cap was stopped")
        killed = [r for r in res.values() if r.get("fail_reason") == "memory"]
        self.assertEqual(len(killed), 1, res)
        self.assertEqual(killed[0]["outcome"], "error")
        self.assertGreaterEqual(killed[0]["node_peak_rss_mb"], 64)
        self.assertEqual([c for c in self.calls() if not c["client"]], [], "a memory kill goes to no judge")
        self.assertEqual(len(res), 1, "no task starts on a node that was stopped")

    def test_no_node_named_records_nothing(self):
        res = self.run_bank({"tool_text": "rows", "answer": ANSWERED})
        self.assertNotIn("node_peak_rss_mb", res["u6:t1"])


# The step in .github/workflows/gate-bank.yml that holds the credential runs each .args file with this, and nothing of
# this repository: perl reads the NUL-separated arguments and becomes the CLI, under an alarm.
RUN_ARGS = "$t=shift; $b=shift; local $/; open F, shift or die; @a=split /\\0/, <F>; alarm $t; exec $b, @a"


class TheCiSteps(Fixture):
    """prepare -> (the credential's step runs the clients) -> judges -> (it runs the judges) -> collect."""

    def run_folder(self, folder):
        import subprocess
        for f in sorted(pathlib.Path(folder).glob("*.args")):
            with open(f.with_suffix(".out"), "w") as out:
                subprocess.run(["perl", "-e", RUN_ARGS, "60", str(self.claude), str(f)], stdout=out,
                               stdin=subprocess.DEVNULL, check=False)

    def test_the_split_run_gives_what_the_one_process_run_gives(self):
        d = pathlib.Path(self.tmp.name) / "ci"
        os.environ["FAKE_CLIENT"] = json.dumps({"tool_text": "rows", "answer": ANSWERED})
        os.environ["FAKE_JUDGE"] = judged(False)
        run_gate.main(["prepare", "--dir", str(d), "--mcp", "m0.json", "--mcp", "m1.json", "--per", "1",
                       "--bank", str(self.bank), "--claude", str(self.claude)])
        self.assertEqual(sorted(p.name for p in d.iterdir()), ["round-0", "round-1"])
        args = (d / "round-1" / "000.args").read_bytes().split(b"\0")
        self.assertEqual(args[args.index(b"--mcp-config") + 1], b"m1.json")
        for r in ("round-0", "round-1"):
            self.run_folder(d / r)
        run_gate.main(["judges", "--dir", str(d), "--claude", str(self.claude)])
        self.assertEqual(len(list((d / "judge").glob("*.args"))), 2)
        self.run_folder(d / "judge")
        run_gate.main(["collect", "--dir", str(d), "--out", str(self.out), "--claude", str(self.claude)])
        res = run_gate.load_results(str(self.out))
        self.assertEqual({k: v["outcome"] for k, v in res.items()},
                         {"u6:t1": "confidently_wrong", "u6:t2": "confidently_wrong"})
        judge_prompts = [c["prompt"] for c in self.calls() if not c["client"]]
        self.assertTrue(all("regex:8507\\.60" in p for p in judge_prompts))

    def test_a_client_killed_by_its_alarm_is_an_error_not_a_pass(self):
        d = pathlib.Path(self.tmp.name) / "ci"
        run_gate.main(["prepare", "--dir", str(d), "--mcp", "m0.json", "--per", "5", "--bank", str(self.bank),
                       "--claude", str(self.claude)])
        (d / "round-0" / "000.out").write_text("")  # the alarm fired before the CLI said anything
        (d / "round-0" / "001.out").write_text("")
        run_gate.main(["judges", "--dir", str(d)])
        run_gate.main(["collect", "--dir", str(d), "--out", str(self.out)])
        res = run_gate.load_results(str(self.out))
        self.assertEqual({v["outcome"] for v in res.values()}, {"error"})
        self.assertTrue(all(v["timed_out"] for v in res.values()))


class TheBank(unittest.TestCase):
    def test_every_task_has_a_check_the_judge_is_told_in_words(self):
        tasks = json.loads((HERE / "bank.json").read_text())["tasks"]
        self.assertEqual(len(tasks), 118)
        for t in tasks:
            words = run_gate.describe_check(t["check"])
            self.assertFalse(words.startswith(t["check"].split(":")[0] + ":"), (t["id"], words))

    def test_the_slice_is_tasks_of_the_bank_with_a_reference_verdict_each(self):
        ids = {t["id"] for t in json.loads((HERE / "bank.json").read_text())["tasks"]}
        sl = json.loads((HERE / "slice.json").read_text())
        self.assertTrue(set(sl["ids"]) <= ids)
        self.assertEqual(set(sl["reference"]["verdicts"]), set(sl["ids"]))

    def test_the_slice_runs_the_criteria_sites(self):
        # Lewis, 18 Nov 2026: staging is fast, browserless and complete "on sites like lazada carousell and
        # ticketmaster". A pull request is checked on those three, by the judge reading the answer.
        sl = json.loads((HERE / "slice.json").read_text())
        tasks = {t["id"]: t for t in json.loads((HERE / "bank.json").read_text())["tasks"]}
        for site in ("lazada.sg", "carousell.sg", "ticketmaster.com"):
            tid = "criteria:" + site
            self.assertIn(tid, sl["ids"], site)
            self.assertIn(site, tasks[tid]["url"])
            self.assertTrue(tasks[tid]["check"].startswith("count>=5:"), tasks[tid]["check"])
            self.assertIn("link", tasks[tid]["check"])

    def test_each_check_agrees_with_what_a_person_found_on_the_site(self):
        # The checks are read literally here (the judge reads the same words): an answer a person found right on
        # the site meets its task's check, and the one they found wrong still misses it.
        def meets(rule, ans):
            texts = [ans.get("answer") or ""] + list(ans.get("items") or [])
            for alt in re.split(r"\|(?=(?:contains|regex|count>=\d+|items_match>=\d+):)", rule):
                kind, _, arg = alt.partition(":")
                n = int(kind.split(">=")[1]) if ">=" in kind else 0
                if kind == "regex" and any(re.search(arg, x) for x in texts):
                    return True
                if kind == "contains" and any(arg.lower() in x.lower() for x in texts):
                    return True
                if kind.startswith("items_match") and sum(bool(re.search(arg, x)) for x in ans["items"]) >= n:
                    return True
                if kind.startswith("count") and len(ans.get("items") or []) >= n:
                    return True
            return False

        checks = {t["id"]: t["check"] for t in json.loads((HERE / "bank.json").read_text())["tasks"]}
        audits = json.loads((HERE / "fixtures/hand-audits-2026-11-18.json").read_text())["audits"]
        for a in audits:
            with self.subTest(task=a["id"], audit=a["audit"]):
                self.assertEqual(meets(checks[a["id"]], a["answer"]), a["audit"] == "right", checks[a["id"]])


class TheVerdictStep(unittest.TestCase):
    """The gate bank workflow's verdict step, run as written in .github/workflows/gate-bank.yml.

    Steve QA 2026-11-24, UNB-300: the nightly whole bank (run 45323992199) left 80 of 91 tasks not run, printed
    PROMOTION_REFUSED, and its job concluded success, because the step exited 0 for the whole bank. A refused verdict
    is a red job in either scope.
    """

    def step(self):
        import yaml
        wf = yaml.safe_load((HERE.parents[1] / ".github" / "workflows" / "gate-bank.yml").read_text())
        return next(s for s in wf["jobs"]["bank"]["steps"] if s.get("id") == "verdict")["run"]

    def run_step(self, scope):
        import subprocess
        with tempfile.TemporaryDirectory() as tmp:
            gate = pathlib.Path(tmp) / "gate"
            (gate / "runs" / "round-0").mkdir(parents=True)
            env = {"PATH": os.environ["PATH"], "HOME": tmp, "SCOPE": scope, "GATE": str(gate),
                   "GITHUB_OUTPUT": str(pathlib.Path(tmp) / "out"), "GITHUB_STEP_SUMMARY": str(pathlib.Path(tmp) / "sum")}
            p = subprocess.run(["bash", "-e", "-c", self.step()], cwd=HERE.parents[1], env=env, capture_output=True,
                               text=True, timeout=120)
            return p.returncode, p.stdout + p.stderr, (pathlib.Path(tmp) / "sum").read_text()

    def test_a_whole_bank_that_left_its_tasks_unrun_is_a_red_job_not_a_green_one(self):
        code, said, summary = self.run_step("full")
        self.assertIn("PROMOTION_REFUSED", summary)
        self.assertNotEqual(code, 0, "a whole-bank run whose verdict refuses must not conclude success: " + said)
        self.assertIn("::error title=Gate bank (full) refused::PROMOTION_REFUSED", said)
        self.assertNotIn("GATE_OK", said)

    def test_a_slice_that_left_its_tasks_unrun_is_red_too(self):
        code, said, _ = self.run_step("slice")
        self.assertNotEqual(code, 0, said)


def call(tool, result, is_error=False):
    return {"tool": f"mcp__unbrowse__{tool}", "input": {}, "is_error": is_error, "result": result}


class Phases(unittest.TestCase):
    """Cold, warm and authed (Lewis, 25 Nov 2026): a warm twin runs after its cold task on the node that learned it,
    is judged against the cold answer, and fails when anything but the learned route answered it."""

    def test_a_warm_ask_the_route_answered_is_not_browsed(self):
        said = '{"how":"called","route":{"id":"r1"},"result":{"ok":true,"browser":false,"data":[1]}}'
        self.assertEqual(run_gate.warm_browser([call("unbrowse_do", said)]), "")

    def test_a_warm_ask_learned_walked_or_driven_again_is_browsed(self):
        learned = '{"how":"learned","route":{"id":"r2"},"result":{"ok":true,"browser":true}}'
        browse = '{"how":"browse","why":"loading the page sends no call that answers the goal"}'
        self.assertIn("how=learned", run_gate.warm_browser([call("unbrowse_do", learned)]))
        self.assertIn("how=browse", run_gate.warm_browser([call("unbrowse_do", browse)]))
        self.assertIn("unbrowse_browse", run_gate.warm_browser([call("unbrowse_browse", '{"output":"done"}')]))
        self.assertIn("browser: true", run_gate.warm_browser([call("unbrowse_do", '{"how":"called","result":{"browser":true}}')]))

    def test_a_right_warm_answer_the_route_did_not_give_is_warm_browsed(self):
        res = {"phase": "warm", "warm_browser": "unbrowse_do answered how=learned", "needed_hands": False}
        self.assertEqual(run_gate.judged_outcome(res, {"meets_check": True, "finished": True}, {}), "warm_browsed")
        res["warm_browser"] = ""
        self.assertEqual(run_gate.judged_outcome(res, {"meets_check": True, "finished": True}, {}), "right")
        cold = {"phase": "cold", "warm_browser": "", "needed_hands": False}
        self.assertEqual(run_gate.judged_outcome(cold, {"meets_check": True, "finished": True}, {}), "right")

    def test_a_twin_whose_cold_ask_was_walled_is_set_aside_not_wrong(self):
        # A local judged run on 25 Nov 2026: the cold Lazada ask stopped at the reCAPTCHA (set aside), its warm twin
        # drove the page and listed real rice cookers, and the judge's "point 1 fails" filed it confidently wrong.
        twin = {"phase": "warm", "after": "c", "warm_browser": "unbrowse_do answered how=browse", "outcome": "confidently_wrong"}
        self.assertEqual(run_gate.twin_outcome(dict(twin), {"outcome": "set_aside"}), "set_aside")
        self.assertEqual(run_gate.twin_outcome(dict(twin), {"outcome": "infra"}), "infra", "a rerun brings the pair back")
        failed = dict(twin)
        self.assertEqual(run_gate.twin_outcome(failed, {"outcome": "error"}), "honest_fail", "a fail, never confidently wrong")
        self.assertIn("cold ask came out error", failed["fail_reason"])
        self.assertEqual(run_gate.twin_outcome(dict(twin), {"outcome": "right"}), "confidently_wrong", "judged as it was")
        self.assertEqual(run_gate.twin_outcome(dict(twin, outcome="error"), {"outcome": "set_aside"}), "error")
        self.assertEqual(run_gate.twin_outcome({"phase": "cold", "outcome": "right"}, None), "right")

    def test_collect_reads_a_twin_against_its_cold_asks_final_outcome(self):
        import tempfile
        with tempfile.TemporaryDirectory() as d:
            os.makedirs(os.path.join(d, "round-0", "warm"))
            os.makedirs(os.path.join(d, "judge"))
            row = {"wall_s": 1.0, "tool_calls": 1, "needed_hands": False, "meta": {}}
            cold = dict(row, id="c", phase="cold", outcome="set_aside")
            warm = dict(row, id="c#warm", after="c", phase="warm", outcome=None, warm_browser="x")
            json.dump(cold, open(os.path.join(d, "round-0", "000.res.json"), "w"))
            json.dump(warm, open(os.path.join(d, "round-0", "warm", "000.res.json"), "w"))
            open(os.path.join(d, "judge", "round-0-warm-000.out"), "w").write(
                json.dumps({"type": "result", "result": '```json\n{"meets_check": false, "finished": true, "why": "point 1 fails"}\n```'}) + "\n")
            out = os.path.join(d, "results.jsonl")
            run_gate.cmd_collect(type("A", (), {"dir": d, "out": out})())
            got = {r["id"]: r["outcome"] for r in map(json.loads, open(out))}
            self.assertEqual(got, {"c": "set_aside", "c#warm": "set_aside"})

    def test_the_warm_judge_reads_the_cold_answer(self):
        twin = dict(TASK, id="u6:t1#warm", after="u6:t1", phase="warm")
        res = {"trace": [], "answer": {"status": "answered", "items": ["Osaka hotel"]}, "needed_hands": False}
        cold = {"task_text": "hotels in Tokyo", "answer": {"status": "answered", "items": ["Tokyo hotel"]}}
        text = run_gate.judge_prompt(twin, res, cold)
        self.assertIn("Tokyo hotel", text)
        self.assertIn("hotels in Tokyo", text)
        self.assertIn("matches cold", text, "the judge is told the rule in Lewis's words")
        self.assertIn("point 1 fails", run_gate.judge_prompt(twin, res, None), "no cold answer: the twin cannot pass")
        self.assertNotIn("warm twin", run_gate.judge_prompt(TASK, res), "a cold task is judged on its check alone")

    def test_a_nonsense_value_answered_honestly_goes_to_the_judge(self):
        self.assertIn("nothing for zzqxvkwj", run_gate.describe_check("none:zzqxvkwj"))
        res = {"answer": {"status": "failed", "answer": "no results"}, "check": "none:zzqxvkwj",
               "trace": [call("unbrowse_do", '{"how":"called"}')], "final_text": ""}
        self.assertIsNone(run_gate.first_outcome(res), "judged, not filed as an honest failure")
        res["check"] = "count>=5:x"
        self.assertEqual(run_gate.first_outcome(res), "honest_fail")

    def test_a_twin_runs_in_its_cold_tasks_round_and_brings_it_back(self):
        with tempfile.TemporaryDirectory() as d:
            bank = pathlib.Path(d, "bank.json")
            tasks = [dict(TASK, id=f"c{i}") for i in range(3)] + [dict(TASK, id="c2#warm", after="c2", phase="warm")]
            bank.write_text(json.dumps({"tasks": tasks}))
            out = pathlib.Path(d, "results.jsonl")
            out.write_text(json.dumps({"id": "c2", "outcome": "right"}) + "\n")
            class A:
                pass
            a = A()
            a.bank, a.out, a.slice, a.ids, a.dir, a.per, a.mcp = str(bank), str(out), None, None, str(pathlib.Path(d, "runs")), 2, ["m0", "m1"]
            a.model = a.judge_model = "sonnet"; a.max_steps = 30; a.max_turns = 40; a.claude = "claude"
            todo = [t["id"] for t in run_gate._todo(a)]
            self.assertIn("c2", todo, "a twin to run brings its finished cold task back to the same node")
            run_gate.cmd_prepare(a)
            rounds = {r: sorted(json.loads(pathlib.Path(d, "runs", r, f).read_text())["id"]
                                for f in os.listdir(pathlib.Path(d, "runs", r)) if f.endswith(".task.json"))
                      for r in ("round-0", "round-1")}
            twin_round = [r for r in rounds if "c2" in rounds[r]][0]
            warm = sorted(os.listdir(pathlib.Path(d, "runs", twin_round, "warm")))
            self.assertIn("000.task.json", warm, "the twin sits in its cold task's round, in the warm wave")
            self.assertEqual(list(run_gate._folders(str(pathlib.Path(d, "runs")))), ["round-0", "round-1", twin_round + "/warm"] if twin_round == "round-1" else ["round-0", "round-0/warm", "round-1"])

    def test_an_authed_task_is_told_it_may_sign_up_and_no_other_is(self):
        class A:
            model = "sonnet"; max_steps = 30; max_turns = 40; claude = "claude"; judge_model = "sonnet"
        authed = run_gate.client_argv(A(), dict(TASK, phase="authed"), "mcp.json")
        plain = run_gate.client_argv(A(), TASK, "mcp.json")
        self.assertTrue(any("vault:new:" in a for a in authed))
        self.assertFalse(any("vault:new:" in a for a in plain))
        self.assertTrue(any("Never log in, create accounts" in a for a in plain))

    def test_a_bot_check_is_passed_through_the_node_before_it_is_a_gate(self):
        # Lewis, 25 Nov 2026: "figure out how to solve the captcha and blockers"; "wire it in". The node's own tool for
        # a check a person could pass by eye is unbrowse_challenge; the slice's agent uses it, as the browse tool tells
        # every agent to, and reports a gate only when the node could not pass it.
        class A:
            model = "sonnet"; max_steps = 30; max_turns = 40; claude = "claude"; judge_model = "sonnet"
        for task in (TASK, dict(TASK, phase="authed")):
            prompt = " ".join(run_gate.client_argv(A(), task, "mcp.json"))
            self.assertIn("unbrowse_challenge", prompt)
            self.assertNotIn("Never solve a CAPTCHA", prompt)


if __name__ == "__main__":
    unittest.main()
