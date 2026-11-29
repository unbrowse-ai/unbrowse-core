"""The agent journey over real MCP stdio, using a captured three-step public read as a fixture."""
import json
import shlex
import sys
from pathlib import Path
import tempfile
import time
import unittest

from test_route_graph import field, route, step, write_home
from test_xray_mcp import Client
from test_wiring import a_body, body_step, hole


class HoleDescriptions(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.home = Path(tmp.name) / "home"
        self.env = {"XDG_STATE_HOME": str(Path(tmp.name) / "state"), "UB_DIR": str(self.home),
                    "XRAY_DESCRIBE_PROGRAM": "", "XRAY_DESCRIBE_ON_CAPTURE": ""}
        self.url = "https://shop.example/"
        steps = [step(8, "GET", self.url, [field("query", "q", "input", name="query", default="private-example")])]
        for n, parent in [(12, 8), (20, 12)]:
            origin = {"exchange": parent, "url": self.url, "at": {"from": "json", "pointer": "/next"}}
            steps.append(step(n, "GET", self.url, [field("query", "cursor", "derived", origin=origin)]))
        self.route = route("catalog", steps, inputs=[{"name": "query", "secret": False, "default": "private-example"}])
        write_home(self.home, [self.route])
        self.client = self.connect()

    def connect(self):
        client = Client(self.env)
        self.addCleanup(client.close)
        return client

    def read(self, client=None):
        client = client or self.client
        self.assertIn("xray_holes", [t["name"] for t in client.ask("tools/list")["result"]["tools"]])
        result, report = client.call("xray_holes", route="catalog")
        self.assertFalse(result.get("isError"), report)
        return report

    def test_passive_descriptions_trace_public_dependencies(self):
        report = self.read()
        self.assertEqual(report["answer_steps"], [1, 2, 3])
        holes = report["holes"]
        self.assertEqual([h["producer_steps"] for h in holes], [[], [1], [2]])
        self.assertIn("query", holes[0]["description"])
        self.assertIn("/next", holes[2]["description"])
        self.assertEqual(holes[2]["link"], {"step": 3, "at": "query:cursor", "is": "from:2:/next"})
        self.assertEqual(holes[0]["link"]["is"], "input:query")
        self.assertTrue(all(h["described_by"] == "capture" for h in holes))
        self.assertNotIn("private-example", json.dumps(report))
        self.assertFalse(Path(self.env["XDG_STATE_HOME"]).exists())

    def test_passive_compiled_alternatives_and_dangling_sources(self):
        read = lambda num: {"op": "read", "step": num, "at": {"from": "json", "pointer": "/next"}}
        self.route['body'] = a_body([body_step('first', []), body_step('second', []),
                                     body_step('items', [hole('query', 'cursor', (0, read('first')), (1, read('second'))),
                                                         hole('query', 'missing', (0, read('absent')))])])
        write_home(self.home, [self.route])
        _, report = self.client.call("xray_holes", route='catalog', representation='body')
        first, missing = report['holes']
        self.assertEqual(report['answer_steps'], [1, 2, 3])
        self.assertEqual(first['producer_steps'], [1, 2])
        self.assertIn('Expr::Read', first['primitives'])
        self.assertTrue(missing['unresolved'])
        self.assertEqual(missing['producer_steps'], [])
        self.assertNotIn('link', first, 'native judge takes graph coordinates')

    def test_passive_proposer_enriches_once_and_human_edits_win(self):
        helper = self.home / 'proposer.py'
        calls = self.home / 'asks'
        helper.write_text("import json, pathlib, sys\n"
                          "ask = json.load(sys.stdin)\n"
                          "with pathlib.Path(sys.argv[1]).open('a') as f: print(json.dumps(ask), file=f)\n"
                          "print(json.dumps({'descriptions': {ask['holes'][0]['id']: 'Search phrase.'}, 'bindings': {ask['holes'][0]['id']: {'input': 'query'}}}))\n")
        self.env['XRAY_DESCRIBE_PROGRAM'] = shlex.join([sys.executable, str(helper), str(calls)])
        client = self.connect()
        report = self.read(client)
        first, *rest = report['holes']
        self.assertEqual((first['description'], first['described_by']), ('Search phrase.', 'proposer'))
        self.assertEqual(report.get('suggested_proposal', {}).get('tool'), 'unbrowse_judge')
        self.assertTrue(all(h['described_by'] == 'capture' for h in rest))
        self.assertNotIn('private-example', calls.read_text())
        args = dict(route='catalog', revision=report['revision'], descriptions={first['id']: 'Words to look up.'})
        self.assertFalse(client.call('xray_describe_holes', **args)[0].get('isError'))
        self.assertEqual(self.read(self.connect())['holes'][0]['description'], 'Words to look up.')
        self.assertEqual(len(calls.read_text().splitlines()), 1)

    def test_a_new_capture_is_described_before_an_agent_inspects_it(self):
        self.env['XRAY_DESCRIBE_ON_CAPTURE'] = '1'
        calls = self.home / 'described'
        helper = self.home / 'background.py'
        helper.write_text("import json, sys, pathlib\n"
                          "ask = json.load(sys.stdin)\n"
                          "with pathlib.Path(sys.argv[1]).open('a') as f: print(ask['route'], file=f)\n"
                          "print(json.dumps({'descriptions': {ask['holes'][0]['id']: 'Public search phrase.'}}))\n")
        self.env['XRAY_DESCRIBE_PROGRAM'] = shlex.join([sys.executable, str(helper), str(calls)])
        worker = self.connect()
        worker.ask('initialize')
        self.route['id'] = 'new-capture'
        write_home(self.home, [self.route])
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            if calls.exists() and 'new-capture' in calls.read_text().splitlines():
                break
            time.sleep(0.05)
        self.assertTrue(calls.exists() and 'new-capture' in calls.read_text().splitlines(), 'a new saved route must reach the proposer without xray_holes')
        # The subprocess writes its receipt just before the server commits its reply.
        while True:
            _, report = worker.call('xray_holes', route='new-capture')
            if report.get('proposer_status') != 'pending' or time.monotonic() >= deadline:
                break
            time.sleep(0.02)
        self.assertEqual(report['holes'][0]['description'], 'Public search phrase.')
        self.assertEqual(calls.read_text().splitlines().count('new-capture'), 1)

    def test_agent_composes_a_native_judge_proposal_from_observed_holes(self):
        self.route['graph']['steps'][0]['response_shape'] = {'items': [{'id': 'string'}]}
        self.route['graph']['steps'][1]['response_shape'] = {'next': 'string'}
        write_home(self.home, [self.route])
        before = self.read()
        def propose(bindings):
            return self.client.call('xray_holes', route='catalog', revision=before['revision'], bindings=bindings)
        valid = {'2.1': {'step': 1, 'pointer': '/items/0/id'}, '3.1': {'step': 2, 'pointer': '/next'}}
        r, got = propose(valid)
        self.assertFalse(r.get('isError'), got)
        self.assertEqual(got.get('proposal'), {'tool': 'unbrowse_judge', 'arguments': {
            'route_id': 'catalog', 'verdict': 'right', 'links': [
                {'step': 2, 'at': 'query:cursor', 'is': 'from:1:/items/0/id'},
                {'step': 3, 'at': 'query:cursor', 'is': 'from:2:/next'}]}})
        for invalid in ({'2.1': {'step': 3, 'pointer': '/next'}}, {'3.1': {'step': 2, 'pointer': '/invented'}},
                        {'1.1': {'input': 'absent'}}):
            self.assertTrue(propose(invalid)[0].get('isError'))
        self.assertNotIn('proposal', self.read())

    def test_an_agent_describes_a_hole_for_the_next_agent(self):
        report = self.read()
        original = (self.home / "routes/catalog.json").read_bytes()
        key = report["holes"][-1]["id"]
        def edit(changes, revision=report["revision"]):
            return self.client.call("xray_describe_holes", route="catalog", revision=revision, descriptions=changes)
        result, _ = edit({key: "Cursor returned by the preceding results page."})
        self.assertFalse(result.get("isError"))
        saved = self.read(self.connect())["holes"][-1]
        self.assertEqual((saved["described_by"], saved["description"]), ("agent", "Cursor returned by the preceding results page."))
        self.assertEqual(saved["producer_steps"], [2])
        self.assertTrue(edit({key: "should roll back", "missing": "invalid"})[0].get("isError"))
        self.assertEqual(self.read()["holes"][-1], saved)
        self.assertEqual(original, (self.home / "routes/catalog.json").read_bytes())
        self.assertFalse(edit({key: None})[0].get("isError"))
        self.assertEqual(self.read()["holes"][-1], report["holes"][-1])
        self.route["graph"]["steps"][-1]["fields"][0]["origin"]["exchange"] = 8
        write_home(self.home, [self.route])
        self.assertTrue(edit({key: "description from old graph"})[0].get("isError"))
        self.assertEqual(self.read()["answer_steps"], [1, 3])
