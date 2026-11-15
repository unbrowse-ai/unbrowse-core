"""The harness end to end on a stand-in node (testdata/fake-node.py): a step killed mid-way leaves no process and no
folder behind and resumes from the first unfinished step; a KILL is reaped by the next command; a finished step run
again is a no-op; a budget stops a step; `after` and `hold` keep steps waiting; compare applies the rule."""
import glob
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import cases as C  # noqa: E402
import scoped  # noqa: E402

HARNESS = os.path.join(HERE, 'harness')


def write(path, text):
    with open(path, 'w') as f:
        f.write(text)


class Fake(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix='uht-')
        self.root = os.path.join(self.tmp, 'root')
        d = os.path.join(self.tmp, 'bin', 'debug')
        os.makedirs(d)
        self.node = os.path.join(d, 'unbrowse-node')
        shutil.copy(os.path.join(HERE, 'testdata', 'fake-node.py'), self.node)
        os.chmod(self.node, 0o755)
        self.browser = os.path.join(d, 'agent-browser')
        write(self.browser, '#!/bin/sh\nexit 0\n')
        os.chmod(self.browser, 0o755)
        self.signing = os.path.join(self.tmp, 'signing')
        write(self.signing, '#!/bin/sh\nexit 0\n')
        os.chmod(self.signing, 0o755)
        self.control({})
        self.env = dict(os.environ, HARNESS_NO_HEAVY='1', HARNESS_MAX_LOAD='1000', HARNESS_OTHERS='ignore', HARNESS_ROOT=self.root, CHROME='/usr/bin/true', HARNESS_QUIET_S='1', HARNESS_SETTLE_S='3')

    def tearDown(self):
        for p in scoped.naming(self.tmp):
            os.kill(p, signal.SIGKILL)
        shutil.rmtree(self.tmp, ignore_errors=True)

    def control(self, c):
        write(os.path.join(self.tmp, 'control.json'), json.dumps(c))

    def h(self, *args, check=True):
        p = subprocess.run([HARNESS] + list(args), env=self.env, capture_output=True, text=True, timeout=300)
        lines = [json.loads(l) for l in p.stdout.splitlines() if l.strip()]
        return p.returncode, lines, p.stderr

    def new(self, cases='bank:pypi.org'):
        code, lines, err = self.h('new', '--arm', 'B', '--cases', cases, '--node', self.node, '--browser', self.browser, '--signing', self.signing)
        self.assertEqual(code, 0, err)
        return lines[0]['run'], lines[0]['path']

    def events(self, path):
        return [json.loads(l) for l in open(os.path.join(path, 'events.jsonl'))]

    def scope_dirs(self, path):
        return [e['dir'] for e in self.events(path) if e['ev'] == 'scope.started']

    def wait_started(self, path, key, timeout=120, browsers=0):
        end = time.time() + timeout
        while time.time() < end:
            if any(e['ev'] == 'step.started' and e['key'] == key for e in self.events(path)):
                dirs = self.scope_dirs(path)
                if dirs and len(scoped.naming(dirs[-1] + '/home')) >= 2 and len(scoped.browsers_under(dirs[-1])) >= browsers:  # the node and its browsers are up
                    return dirs[-1]
            time.sleep(0.5)
        self.fail('%s never started' % key)

    def left(self, d):
        return [p for p in scoped.naming(d) if scoped.alive(p)]

    def test_a_step_killed_mid_way_leaves_nothing_and_the_run_resumes_from_it(self):
        rid, path = self.new()
        self.control({'stall_on': 'flask', 'stall_s': 120})  # pypi.org's second value
        p = subprocess.Popen([HARNESS, 'resume', rid], env=self.env, stdout=subprocess.PIPE, text=True)
        d = self.wait_started(path, 'bank:pypi.org/second', browsers=3)  # the node's two, and the try the ask started
        p.send_signal(signal.SIGTERM)
        out, _ = p.communicate(timeout=60)
        self.assertEqual(p.returncode, 30)
        lines = [json.loads(l) for l in out.splitlines()]
        self.assertEqual(lines[0]['outcome'], 'answered')
        self.assertEqual(lines[-1]['interrupted'], 'SIGTERM')
        self.assertEqual(self.left(d), [], 'a process of the scope outlived it')
        self.assertFalse(os.path.exists(d))
        stopped = [e for e in self.events(path) if e['ev'] == 'scope.stopped' and e['key'] == 'bank:pypi.org/second']
        self.assertEqual((stopped[0]['left'], stopped[0]['removed']), (0, True))
        self.assertGreaterEqual(stopped[0]['stopped'], 3)  # the node, its child browser and the detached one
        # No orphaned browser, counted by profile: the node's, the detached one and the background try's under
        # tmp/unbrowse-node-tries/*/profile were all there at the close, and none is left.
        self.assertGreaterEqual(stopped[0]['browsers_before'], 3)
        self.assertEqual(stopped[0]['browsers_left'], 0)
        self.assertEqual(scoped.browsers_under(d), [])
        code, st, _ = self.h('status', rid)
        self.assertEqual(st[0]['interrupted'], ['bank:pypi.org/second'])
        self.assertEqual(st[0]['next'], 'bank:pypi.org/second')
        self.control({})
        code, lines, err = self.h('resume', rid)
        self.assertEqual([l['value'] for l in lines], ['second', 'nonsense', 'third'], err)
        self.assertEqual([l['outcome'] for l in lines], ['answered', 'answered_empty', 'answered'])
        self.assertEqual(lines[0]['home_from'], 'previous step')
        self.assertEqual(lines[0]['how'], 'called')  # warm: the first step's home was carried over
        starts = [e['key'] for e in self.events(path) if e['ev'] == 'step.started']
        self.assertEqual(starts.count('bank:pypi.org/first'), 1)
        code, again, _ = self.h('step', rid, 'bank:pypi.org/first')
        self.assertTrue(again[0]['recorded'])
        self.assertEqual(len([e for e in self.events(path) if e['ev'] == 'step.started']), len(starts))
        code, sc, _ = self.h('score', rid)
        self.assertEqual(sc[0]['score']['right'], 4)
        # The resource audit's fields, on every line, with what could not be read said.
        c = lines[0]['cost']
        self.assertEqual((c['cost.browsers_left'], c['cost.browser_launches']), (0, 0))
        self.assertGreater(c['cost.reply_bytes'], 0)
        self.assertIsNotNone(c['cost.ms_call'])
        self.assertIn('cost.floor_ms_call', lines[0]['cost_unread'])
        self.assertEqual(sc[0]['score']['browsers_left'], 0)

    def test_a_kill_that_cannot_be_caught_is_reaped_by_the_next_command(self):
        rid, path = self.new()
        self.control({'stall_on': 'requests', 'stall_s': 120})
        p = subprocess.Popen([HARNESS, 'resume', rid], env=self.env, stdout=subprocess.DEVNULL)
        d = self.wait_started(path, 'bank:pypi.org/first')
        p.send_signal(signal.SIGKILL)
        p.wait(timeout=30)
        self.assertNotEqual(self.left(d), [])  # nothing could clean up yet
        self.h('status', rid)
        self.assertEqual(self.left(d), [])
        self.assertFalse(os.path.exists(d))
        self.assertTrue(any(e['ev'] == 'scope.reaped' and e['left'] == 0 for e in self.events(path)))

    def test_a_budget_stops_the_step_and_is_its_outcome(self):
        rid, path = self.new()
        meta = json.load(open(os.path.join(path, 'run.json')))
        meta['cases']['bank:pypi.org']['budget'] = {'calls': 100, 'wall_s': 8}
        write(os.path.join(path, 'run.json'), json.dumps(meta))
        self.control({'stall_on': 'requests', 'stall_s': 120})
        code, lines, err = self.h('step', rid, 'bank:pypi.org/first')
        self.assertEqual((lines[0]['outcome'], lines[0].get('which'), code), ('budget_spent', 'wall_s', 18), (lines, err))
        self.assertEqual(lines[0]['scope_left'], 0)

    def test_a_finished_step_leaves_no_browser_of_its_own_tries(self):
        rid, path = self.new()
        code, lines, err = self.h('step', rid, 'bank:pypi.org/first')
        self.assertEqual(lines[0]['outcome'], 'answered', err)
        self.assertEqual(lines[0]['browsers_left'], 0)
        d = self.scope_dirs(path)[-1]
        stopped = [e for e in self.events(path) if e['ev'] == 'scope.stopped'][-1]
        self.assertGreaterEqual(stopped['browsers_before'], 3)
        self.assertEqual(scoped.browsers_under(d), [])

    def test_a_loaded_machine_is_machine_busy_and_the_step_stays_unfinished(self):
        rid, path = self.new()
        self.env['HARNESS_MAX_LOAD'] = '0'
        code, lines, _ = self.h('resume', rid)
        self.assertEqual((lines[0]['outcome'], code), ('machine_busy', 21))
        self.assertIn('load average', lines[0]['why'])
        self.assertFalse(any(e['ev'] == 'scope.started' for e in self.events(path)))
        del self.env['HARNESS_MAX_LOAD']
        code, st, _ = self.h('status', rid)
        self.assertEqual((st[0]['done'], st[0]['next']), (0, 'bank:pypi.org/first'))

    def test_timings_in_a_void_window_are_left_out_of_the_score(self):
        rid, path = self.new()
        self.h('step', rid, 'bank:pypi.org/first')
        code, v, _ = self.h('void', rid, '--why', 'the machine was overloaded')
        self.assertEqual(v[0]['steps'], ['bank:pypi.org/first'])
        code, sc, _ = self.h('score', rid)
        self.assertEqual((sc[0]['score']['timing_void'], sc[0]['score']['first_reply_ms']), (1, 0))

    def test_hold_runs_its_command_holding_the_lock(self):
        mark = os.path.join(self.tmp, 'held')
        code, lines, err = self.h('hold', '--', 'sh', '-c', 'cat %s > %s' % (os.path.join(self.root, 'lock'), mark))
        self.assertEqual(code, 0, err)
        self.assertIn('pid', open(mark).read())  # the lock named its holder while the command ran

    def test_a_held_goal_and_one_after_an_unrun_sign_up_wait(self):
        # No kept goal is held since sign-ups moved to practice sites (goals.json, 15 November), so the held goal is
        # the test's own: a kept register goal on a site the owner has not cleared.
        cs = C.load()
        held = dict(next(c for c in cs['cases'] if c['id'] == 'user:register-practice-bank'))
        held.update(id='user:register-held-site', hold='the owner has not said sign-ups on held.example may be used')
        cs['cases'].append(held)
        write(os.path.join(self.tmp, 'cases.json'), json.dumps(cs))
        self.env['HARNESS_CASES'] = os.path.join(self.tmp, 'cases.json')
        rid, path = self.new('user:signed-in-account-email,user:register-held-site')
        code, st, _ = self.h('status', rid)
        w = st[0]['waiting']
        self.assertIn('after user:register-package-index/goal', w['user:signed-in-account-email/goal'])
        self.assertTrue(w['user:register-held-site/goal'].startswith('held:'))
        self.assertEqual(st[0]['next'], 'user:register-package-index/goal')


class Busy(unittest.TestCase):
    def test_the_command_that_started_us_is_not_another_run(self):
        # A shell whose command line names a heavy test, running the check: its own parent is not another run.
        sign = 'uh-sign-%d' % os.getpid()  # a sign only this test uses, so other runs on the machine do not count
        code = ("import sys; sys.path.insert(0, %r); import scoped; scoped.HEAVY_SIGNS = (%r,); r = scoped.machine_busy(max_load=10**6); "
                "print('busy' if r else 'free')") % (HERE, sign)
        out = subprocess.run(['sh', '-c', 'echo %s >/dev/null; %s -c "%s"' % (sign, sys.executable, code)], capture_output=True, text=True).stdout
        self.assertEqual(out.strip(), 'free')

    def test_another_heavy_run_makes_the_machine_busy(self):
        p = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(30)', 'the_matrix_through_the_learner_the_switch_names'])
        try:
            time.sleep(0.3)
            self.assertIn('another run drives browsers', scoped.machine_busy(max_load=10**6) or '')
        finally:
            p.kill()
            p.wait()


class Prune(unittest.TestCase):
    def test_the_cap_prunes_oldest_first_and_never_what_a_resume_or_a_keep_names(self):
        import prune, run as R
        root = tempfile.mkdtemp(prefix='uhp-')
        old_root = scoped.ROOT
        try:
            scoped.ROOT = root
            os.environ['HARNESS_ROOT'] = root
            cs = {c['id']: c for c in C.load()['cases'] if c['id'] == 'matrix:plain'}
            pins = {}
            for name in ('needed', 'stale'):
                d = os.path.join(root, 'bin', name, 'debug')
                os.makedirs(d)
                write(os.path.join(d, 'bin'), 'x' * 300000)
                pins[name] = os.path.join(d, 'bin')

            def make(pin, finished, mb):
                r = R.create({'mode': 'live', 'arm': {'name': 'A'}, 'rule': {}, 'rule_sha': 'x', 'cases': cs, 'plan': C.plan(list(cs.values()), 'live'),
                              'binaries': {'tests': {'pinned': pins[pin]}}})
                os.makedirs(os.path.join(r.path, 'steps', 'matrix:plain.row'))
                write(os.path.join(r.path, 'steps', 'matrix:plain.row', 'home'), 'y' * int(mb * 1e6))
                if finished:
                    r.log('step.outcome', key='matrix:plain/row', line={'outcome': 'answered', 'case': 'matrix:plain', 'value': 'row', 'key': 'matrix:plain/row'})
                time.sleep(1.1)
                return r
            oldest = make('stale', True, 0.5)
            kept = make('stale', True, 0.5)
            kept.log('decision', text='keep: a baseline')
            unfinished = make('needed', False, 0.5)
            newest = make('stale', True, 0.5)
            got = prune.prune(cap=0.1)
            gone = [d.get('pin') or d.get('run') for d in got['pruned']]
            self.assertEqual(gone, ['stale', oldest.id])  # the stale pin, then the oldest finished run: nothing more can go
            self.assertTrue(os.path.exists(pins['needed']))  # a run with a step left names it
            for r in (kept, unfinished, newest):
                self.assertTrue(os.path.isdir(os.path.join(r.path, 'steps')), r.id)
            self.assertFalse(os.path.isdir(os.path.join(oldest.path, 'steps')))
            self.assertEqual(R.open_run(oldest.path).state()['done']['matrix:plain/row']['outcome'], 'answered')  # the log stays
            oldest.log('decision', text='compared', verdict='same', a=oldest.id, b=newest.id)
            self.assertIn('refused', prune.prune_one(oldest.id, whole=True))
            self.assertIn('refused', prune.prune_one(unfinished.id))
        finally:
            scoped.ROOT = old_root
            os.environ.pop('HARNESS_ROOT', None)
            shutil.rmtree(root, ignore_errors=True)


class Boot(unittest.TestCase):
    def test_a_lease_from_another_boot_is_reaped_though_its_pid_lives(self):
        root = tempfile.mkdtemp(prefix='uhb-')
        try:
            old, scoped.ROOT = scoped.ROOT, root
            os.makedirs(os.path.join(root, 'leases'))
            d = tempfile.mkdtemp(prefix='uh-', dir='/tmp')
            with open(os.path.join(root, 'leases', os.path.basename(d) + '.json'), 'w') as f:
                json.dump({'pid': os.getpid(), 'boot': (scoped.boot_time() or 0) - 3600, 'dir': d, 'key': 'k'}, f)  # alive, but of an earlier boot
            got = scoped.reap()
            self.assertEqual([g['why'] for g in got], ['its owner ran before this machine last started'])
            self.assertFalse(os.path.exists(d))
            self.assertEqual(os.listdir(os.path.join(root, 'leases')), [])
        finally:
            scoped.ROOT = old
            shutil.rmtree(root, ignore_errors=True)


class Rule(unittest.TestCase):
    def run_with(self, root, arm, lines, rule='r1'):
        import run as R
        os.environ['HARNESS_ROOT'] = root
        scoped.ROOT = root
        cs = {c['id']: c for c in C.load()['cases'] if c['id'] in ('bank:pypi.org', 'matrix:plain')}
        r = R.create({'mode': 'live', 'arm': {'name': arm}, 'rule': json.load(open(os.path.join(HERE, 'rule.json'))), 'rule_sha': rule,
                      'cases': cs, 'plan': C.plan(list(cs.values()), 'live'), 'binaries': {}})
        for l in lines:
            r.log('step.outcome', key=l['case'] + '/' + l['value'], line=l)
        time.sleep(1.1)  # run ids are by the second
        return r

    def test_compare(self):
        import score
        root = tempfile.mkdtemp(prefix='uhr-')
        try:
            ok = lambda v, **k: dict({'case': 'bank:pypi.org', 'value': v, 'outcome': 'answered', 'browser': False, 'reply_ms': 1000, 'page_loads': 2}, **k)
            a = self.run_with(root, 'A', [ok('first', page_loads=4), ok('second'), ok('nonsense', outcome='answered_empty'), ok('third')])
            b = self.run_with(root, 'B', [ok('first', page_loads=1), ok('second'), ok('nonsense', outcome='answered_empty'), ok('third')])
            self.assertEqual(score.compare(a, b)['verdict'], 'better')
            c = self.run_with(root, 'B', [ok('first', page_loads=1), ok('second', outcome='answered_wrong'), ok('nonsense', outcome='answered_empty'), ok('third')])
            v = score.compare(a, c)
            self.assertEqual(v['verdict'], 'blocked')
            self.assertEqual(v['recheck'], ['bank:pypi.org/second'])
            d = self.run_with(root, 'B', [ok('first'), ok('second', browser=True)])
            self.assertEqual(score.compare(a, d)['verdict'], 'blocked')
            e = self.run_with(root, 'B', [ok('first')], rule='r2')
            self.assertEqual(score.compare(a, e)['verdict'], 'incomparable')
            f = self.run_with(root, 'B', [ok('first', page_loads=4), ok('second', reply_ms=5000), ok('nonsense', outcome='answered_empty'), ok('third')])
            self.assertEqual(score.compare(a, f)['verdict'], 'worse')
        finally:
            shutil.rmtree(root, ignore_errors=True)


class Cases(unittest.TestCase):
    def test_cases_agree_with_their_sources(self):
        self.assertEqual(subprocess.run([sys.executable, os.path.join(HERE, 'cases.py'), '--check'], capture_output=True).returncode, 0)

    def test_a_sign_in_comes_after_its_sign_up(self):
        cs = C.select(C.load()['cases'], 'user:signed-in-account-email')
        keys = [s['key'] for s in C.plan(cs, 'live')]
        self.assertEqual(keys, ['user:register-package-index/goal', 'user:signed-in-account-email/goal'])

    def test_no_site_name_is_in_the_harness_code(self):
        sites = {c['site'] for c in C.load()['cases'] if c['kind'] != 'matrix'}
        for f in glob.glob(os.path.join(HERE, '*.py')):
            if os.path.basename(f).startswith('test_') or f.endswith('cases.py'):
                continue
            text = open(f).read()
            self.assertEqual([s for s in sites if s in text], [], f)


class Affected(unittest.TestCase):
    def test_functions_on_changed_lines_and_their_reach(self):
        import affected as A
        m = {'fns': {'a.rs::call': {'file': 'a.rs', 'line': 1, 'lines': 5, 'callers': []},
                     'a.rs::send': {'file': 'a.rs', 'line': 10, 'lines': 5, 'callers': ['a.rs::call']},
                     'b.rs::pick': {'file': 'b.rs', 'line': 1, 'lines': 3, 'callers': []}}}
        self.assertEqual(A.fns_on(m, {'a.rs': (set(), {12})}, 1), ['a.rs::send'])
        self.assertEqual(A.reach(m, ['a.rs::call']), {'a.rs::call', 'a.rs::send'})

    def test_a_function_whose_callers_climb_to_an_unresolved_one_has_unknown_reach(self):
        import affected as A
        m = {'fns': {'app/src/run.rs::call': {'callers': []},
                     'h.rs::send': {'callers': []},                 # a method: nobody is seen calling it
                     'h.rs::send_once': {'callers': ['h.rs::send']},
                     'h.rs::line': {'callers': ['app/src/run.rs::call']}}}
        self.assertTrue(A.climbs_to_unknown(m, 'h.rs::send_once'))
        self.assertFalse(A.climbs_to_unknown(m, 'h.rs::line'))   # it climbs to a root, whose reach is known
        self.assertFalse(A.climbs_to_unknown(m, 'gone.rs::f'))


if __name__ == '__main__':
    unittest.main()
