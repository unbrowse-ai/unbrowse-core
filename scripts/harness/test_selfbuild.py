"""The self-build loop's own tests: what it reads of a site list and a check, that a rerun asks nothing it has an
ending for, that a revert puts the node's routes back byte for byte, and what it refuses. No node, no site.

  python3 -I -m unittest discover -s scripts/harness -p 'test_selfbuild.py' -v
"""
import json
import os
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import selfbuild as S  # noqa: E402


class AHome:
    """A node's home as the loop reads it, with no node behind it."""

    def __init__(self, d):
        self.home = d
        for sub in ('routes', 'routes-retired'):
            os.makedirs(os.path.join(d, sub))

    def put(self, sub, name, body):
        with open(os.path.join(self.home, sub, name), 'w') as f:
            f.write(body)


class Reads(unittest.TestCase):
    def test_the_gate_bank_is_a_site_list(self):
        sites = S.load_sites(S.BANK, 2, 3)
        self.assertEqual(len(sites), 3)
        self.assertTrue(all(s['url'].startswith('http') and s['goal'] and s['check'] for s in sites))

    def test_a_site_without_a_goal_is_refused(self):
        with tempfile.NamedTemporaryFile('w', suffix='.json', delete=False) as f:
            json.dump([{'id': 'a', 'url': 'https://shop.example/'}], f)
        with self.assertRaises(S.Stop):
            S.load_sites(f.name)
        os.unlink(f.name)

    def test_a_check_is_applied_only_where_a_reader_can(self):
        self.assertTrue(S.checked('regex:8507\\.60', {'code': '8507.60.0020'}))
        self.assertFalse(S.checked('contains:2204', {'code': '8507'}))
        self.assertIsNone(S.checked('count>=5', {'items': []}), "count is the gate judge's to read")
        self.assertIsNone(S.checked(None, {}))
        self.assertTrue(S.checked('contains:zz|regex:\\d{4}', {'a': '1234'}))


class Resumes(unittest.TestCase):
    def test_a_rerun_asks_no_site_it_has_an_ending_for_and_never_one_kept_or_passed(self):
        with tempfile.TemporaryDirectory() as out:
            log = S.Log(out)
            for site, result in (('a', 'passed'), ('b', 'kept'), ('c', 'reverted'), ('d', 'apart:wall'), ('e', 'failed:untold')):
                log.row(site, 'end', 'x', 'y', 'z', result)
            log.row('f', 'why', 'cause drifted', 'y', 'z', 'outcome call_failed')
            asked = []

            class Node:
                asks = 0

                def repairs(self):
                    return []

            def ask(node, log, site, out):
                asked.append(site['id'])
                log.row(site['id'], 'end', 'answered', '', '', 'passed')
                return 'passed'

            S.one, real = ask, S.one
            try:
                sites = [{'id': i, 'url': 'https://shop.example/', 'goal': 'g'} for i in 'abcdef']
                S.loop(Node(), sites, out)
                self.assertEqual(asked, ['f'], 'only the site with no ending')
                asked.clear()
                S.loop(Node(), sites, out, again=('reverted', 'apart', 'passed', 'kept'))
                self.assertEqual(asked, ['c', 'd'], 'asked again only as named, and never a pass or a keep')
            finally:
                S.one = real


class Reverts(unittest.TestCase):
    def test_put_back_restores_the_routes_as_they_were_and_moves_the_new_aside(self):
        with tempfile.TemporaryDirectory() as d, tempfile.TemporaryDirectory() as aside:
            h = AHome(d)
            h.put('routes', 'old.json', '{"id":"old","stats":{"calls":1}}')
            node = S.Node.__new__(S.Node)
            node.home = d
            snap = node.snapshot()
            os.replace(os.path.join(d, 'routes', 'old.json'), os.path.join(d, 'routes-retired', 'old.json'))
            h.put('routes', 'new.json', '{"id":"new"}')
            moved, restored = node.put_back(snap, aside)
            self.assertEqual(node.snapshot(), snap)
            self.assertEqual(sorted(moved), ['routes-retired/old.json', 'routes/new.json'])
            self.assertEqual(restored, ['routes/old.json'])
            self.assertTrue(os.path.exists(os.path.join(aside, 'routes', 'new.json')))


class Refuses(unittest.TestCase):
    def test_the_owners_port(self):
        with self.assertRaises(S.Stop):
            S.Node(7788)

    def test_a_node_it_has_no_record_of(self):
        with tempfile.TemporaryDirectory() as state, self.assertRaises(S.Stop):
            S.Node(17999, {'UBV_STATE': state})

    def test_writing_into_a_repository(self):
        with self.assertRaises(S.Stop):
            S.outside_a_repository(os.path.join(HERE, 'out'))
        self.assertEqual(S.main(['run', '--port', '17999', '--out', os.path.join(HERE, 'out')]), 1)


if __name__ == '__main__':
    unittest.main()
