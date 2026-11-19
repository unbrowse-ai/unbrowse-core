"""Why a failed ask failed, as one cause of a closed set (xray_why.CAUSES): the word the self-build loop acts on.

The set is closed: every finding, outcome and error the reader maps lands in it, and nothing outside it is said. The
outcome words it reads are the node's own (app/src/outcome.rs), read from the source so the map cannot drift from it.
The route here is made up, on shop.example. Standard library only; no site is asked.

  python3 -I -m unittest discover -s scripts/xray -p 'test_*.py' -v
"""
import importlib.util
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
TOP = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
import xray_why as Y  # noqa: E402

_spec = importlib.util.spec_from_file_location('route_xray', os.path.join(HERE, 'route-xray.py'))
X = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(X)
from test_xray import a_route  # noqa: E402


def node_outcomes():
    """The node's outcome words, as app/src/outcome.rs writes them (snake_case of the enum's variants)."""
    with open(os.path.join(TOP, 'unbrowse-node', 'app', 'src', 'outcome.rs')) as f:
        src = f.read()
    body = src[src.index('pub(crate) enum Outcome {'):]
    body = body[:body.index('\n}')]
    names = re.findall(r'^\s{4}([A-Z][A-Za-z]+),', body, re.M)
    return {re.sub(r'(?<!^)([A-Z])', r'_\1', n).lower() for n in names}


def a_drifted_route():
    """A route whose call moved: its last call failed, the site answering 404 at the old address."""
    r = a_route('r404')
    r['stats'] = {'calls': 3, 'passed': 2, 'last_error': 'step 1 (https://www.shop.example/find?q=lamps) answered 404'}
    return r


class TheSetIsClosed(unittest.TestCase):
    def test_every_cause_a_reader_names_is_in_the_set(self):
        for fid, cause in Y.CAUSE_OF.items():
            self.assertIn(cause, Y.CAUSES, fid)
        for word, cause in Y.CAUSE_OF_OUTCOME.items():
            self.assertIn(cause, Y.CAUSES, word)
        for cause, _ in Y._ERROR_WORDS:
            self.assertIn(cause, Y.CAUSES)

    def test_every_finding_it_maps_is_one_the_xray_finds(self):
        self.assertEqual(set(Y.CAUSE_OF) - set(X.CATALOGUE), set())

    def test_every_outcome_it_maps_is_one_the_node_says(self):
        said = node_outcomes()
        self.assertGreaterEqual(len(said), 19, said)
        self.assertEqual(set(Y.CAUSE_OF_OUTCOME) - said, set())

    def test_each_cause_says_how_a_run_counts_it_and_only_a_failure_is_repaired(self):
        for cause, (counted, repair, meaning) in Y.CAUSES.items():
            self.assertIn(counted, ('apart', 'failure'), cause)
            self.assertIn(repair, (None, 'relearn'), cause)
            self.assertTrue(meaning)
            if counted == 'apart':
                self.assertIsNone(repair, '%s stands in the way of the route; learning it again changes nothing' % cause)

    def test_walls_challenges_and_outages_are_counted_apart(self):
        for cause in ('wall', 'gone', 'session'):
            self.assertEqual(Y.CAUSES[cause][0], 'apart')


class ItReadsTheMostDirectWordFirst(unittest.TestCase):
    def test_the_repair_log_saying_drift_is_drifted(self):
        self.assertEqual(Y.cause_of([], 'call_failed', 'whatever', drifted='410 at /api/search')[0], 'drifted')

    def test_the_nodes_outcome_word(self):
        self.assertEqual(Y.cause_of([], 'challenge')[0], 'wall')
        self.assertEqual(Y.cause_of([], 'gone')[0], 'gone')
        self.assertEqual(Y.cause_of([], 'refused')[0], 'session')
        self.assertEqual(Y.cause_of([], 'answered_empty')[0], 'nothing_found')

    def test_a_failed_calls_error(self):
        self.assertEqual(Y.cause_of([], 'call_failed', 'step 1 answered 404')[0], 'drifted')
        self.assertEqual(Y.cause_of([], 'call_failed', 'answered 429: too many requests')[0], 'session')
        self.assertEqual(Y.cause_of([], 'call_failed', 'connection refused')[0], 'gone')
        self.assertEqual(Y.cause_of([], 'call_failed', 'answered 503: Checking your browser')[0], 'wall')

    def test_a_status_inside_an_address_is_not_what_the_site_answered(self):
        self.assertIsNone(Y.cause_of_error('step 1 (https://www.shop.example/403/find?id=404) could not be read'))

    def test_with_nothing_said_the_route_findings_name_it_a_break_before_a_risk(self):
        findings = [{'id': 'open', 'level': 'risk'}, {'id': 'dangling', 'level': 'break'}]
        self.assertEqual(Y.cause_of(findings, 'call_failed', 'the answer was not the shape it was')[0], 'broken')
        self.assertEqual(Y.cause_of(findings[:1], 'call_failed')[0], 'open_hole')

    def test_nothing_said_is_untold(self):
        self.assertEqual(Y.cause_of([{'id': 'no-fields', 'level': 'note'}], 'call_failed', 'it went wrong')[0], 'untold')


class TheXrayEmitsIt(unittest.TestCase):
    def run_xray(self, route, *flags):
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, 'r.json')
            with open(p, 'w') as f:
                json.dump(route, f)
            r = subprocess.run([sys.executable, '-I', os.path.join(HERE, 'route-xray.py'), p, '--why', *flags], capture_output=True, text=True, timeout=60)
        self.assertEqual(r.returncode, 0, r.stderr)
        return [json.loads(line) for line in r.stdout.splitlines() if line.strip()]

    def test_one_line_per_route_with_its_cause_and_each_findings_cause(self):
        [line] = self.run_xray(a_drifted_route())
        self.assertEqual((line['route'], line['cause'], line['counted'], line['repair']), ('r404', 'drifted', 'failure', 'relearn'))
        self.assertIn('the x-ray', line['read_from'])
        by_id = {f['id']: f['cause'] for f in line['findings']}
        self.assertEqual(by_id.get('open'), 'open_hole')
        self.assertIn('failing', by_id)

    def test_the_replys_outcome_is_read_before_the_route(self):
        [line] = self.run_xray(a_drifted_route(), '--outcome', 'challenge', '--error', 'answered 404')
        self.assertEqual((line['cause'], line['counted']), ('wall', 'apart'))

    def test_no_value_of_the_route_is_in_it(self):
        out = json.dumps(self.run_xray(a_drifted_route()))
        for value in ('1794616694321', 'lamps_box', 'Zk3Qm9Lx2Pv7Rt8Ws4Yb6Nc1'):
            self.assertNotIn(value, out)


if __name__ == '__main__':
    unittest.main()
