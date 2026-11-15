"""One keyed step, run inside a scope (scoped.py) under its case's budget, and read into one outcome line.

  bank, live       a scratch node is started on the home the case's last step left (its routes, jars and logs, never
                   its browser profiles), asked `/v1/do` once for the step's value, and left to settle (the second
                   look and any own ask behind the reply are the learn's cost) before it is stopped
  bank, recorded   the route the learner writes from the site's kept walks is called against each walk's recording
                   (the lab's test over the engine's `Recorded` site); a site with no two kept walks is `no_recording`
  matrix           the app's test binary runs the row (primitives.rs one_row) with the arm's switches, in the scope
  user             run-goal.sh runs the goal: a headless agent with only the node's tools, then the reader

Every step is polled once a second: wall time, the calls it made, the agent's tool calls. A cap reached stops the
scope and the outcome is `budget_spent`.
"""
import glob
import json
import os
import shutil
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request

import outcome as O
import scoped

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, '..', '..'))
XRAY = os.path.join(REPO, 'scripts', 'xray')
SCRATCH = os.path.join(REPO, 'test-banks', 'popular-sites', 'scratch-node.sh')
RUN_GOAL = os.path.join(REPO, 'test-banks', 'user-goals', 'run-goal.sh')
MATRIX_TEST = 'primitives::one_row::the_matrix_through_the_learner_the_switch_names'
LAB_TEST = 'lab::corpus::a_route_the_learner_writes_from_two_walks_is_called_against_each_walks_recording'
QUIET_S = float(os.environ.get('HARNESS_QUIET_S', 15))     # a node is settled when its files have not moved this long
SETTLE_MAX_S = float(os.environ.get('HARNESS_SETTLE_S', 180))
BUSY_PORTS = {7788, 7967, 7971, 17810}  # the owner's, the x-ray loop's, the user goals' and the bank's defaults


class BudgetSpent(Exception):
    def __init__(self, which, used, cap):
        super().__init__('%s %s of %s' % (which, used, cap))
        self.which, self.used, self.cap = which, used, cap


class Tally:
    """Lines added to a set of files since it was made: each file is read from where it was last read, so a poll costs
    what was written since, not the whole file (O(new bytes), not O(file))."""

    def __init__(self, patterns, match=None):
        self.patterns, self.match, self.at, self.n, self.rows = patterns, match, {}, 0, []

    def poll(self, keep=False):
        for pat in self.patterns:
            for path in glob.glob(pat):
                try:
                    size = os.path.getsize(path)
                    at = self.at.get(path, 0)
                    if size <= at:
                        continue
                    with open(path, 'rb') as f:
                        f.seek(at)
                        chunk = f.read(size - at)
                    cut = chunk.rfind(b'\n') + 1  # only whole lines
                    self.at[path] = at + cut
                    for l in chunk[:cut].splitlines():
                        if self.match is None or self.match in l:
                            self.n += 1
                            if keep:
                                self.rows.append(l)
                except OSError:
                    continue
        return self.n

    def skip_existing(self):
        for pat in self.patterns:
            for path in glob.glob(pat):
                try:
                    self.at[path] = os.path.getsize(path)
                except OSError:
                    pass
        return self


class Watch:
    """What a step asks of sites, counted from the node's own files as they grow."""

    def __init__(self, homes, captures=None, sent=None, tools=None):
        self.made = Tally([os.path.join(h, 'made.jsonl') for h in homes]).skip_existing()
        self.walked = Tally([os.path.join(h, 'activity.jsonl') for h in homes], match=b'"Walked').skip_existing()
        self.sent = Tally([sent] if sent else []).skip_existing()
        self.captured = Tally([os.path.join(captures, '*.jsonl')] if captures else []).skip_existing()
        self.tools = Tally([tools] if tools else [], match=b'"tool_use"').skip_existing()

    def poll(self):
        self.made.poll(keep=True)
        self.walked.poll()
        self.sent.poll()
        self.captured.poll()
        self.tools.poll()
        return self.made.n + self.walked.n

    def moved(self):
        return (self.made.n, self.walked.n, self.sent.n, self.captured.n)

    def evidence(self):
        made = []
        for l in self.made.rows:
            try:
                made.append(json.loads(l))
            except ValueError:
                pass
        return {
            'calls': self.made.n, 'page_loads': self.walked.n, 'site_requests': self.sent.n, 'browser_requests': self.captured.n,
            'rung': max((m.get('rung') or 0 for m in made), default=None), 'browser_ran': any(m.get('browser') for m in made) if made else None,
            'model_requests': sum(m.get('model_requests') or 0 for m in made), 'tool_calls': self.tools.n or None,
        }


def guard(watch, budget, started, kind):
    """Raises BudgetSpent when a cap is reached."""
    used = watch.poll()
    if kind == 'user':
        used = watch.tools.n
    if budget.get('calls') and used > budget['calls']:
        raise BudgetSpent('calls', used, budget['calls'])
    if budget.get('wall_s') and time.time() - started > budget['wall_s']:
        raise BudgetSpent('wall_s', round(time.time() - started), budget['wall_s'])


def wait_proc(proc, watch, budget, started, kind):
    while proc.poll() is None:
        guard(watch, budget, started, kind)
        time.sleep(1)
    watch.poll()
    return proc.returncode


# ------------------------------------------------------------------------------------------------ the node
def node_env(bins, arm, scope, port):
    env = {'PATH': '/usr/bin:/bin:/usr/sbin:/sbin', 'HOME': os.environ.get('HOME', ''),
           'NODE': bins['node']['pinned'], 'BROWSER_PROGRAM': bins['browser']['pinned'], 'PORT': str(port),
           'SIGN_DEBUG': '1', 'SENT_LOG': os.path.join(scope.dir, 'home', 'node', 'sent.jsonl')}
    if bins.get('signing'):
        env['SIGNING_PROGRAM'] = bins['signing']
    env.update(arm.get('scratch') or {})
    return env


def start_node(scope, bins, arm, out):
    port = scoped.free_port(BUSY_PORTS)
    with open(os.path.join(out, 'node-start.txt'), 'w') as f:
        p = scope.spawn(['sh', SCRATCH, scope.dir], env=node_env(bins, arm, scope, port), stdout=f, stderr=subprocess.STDOUT)
        try:
            code = p.wait(timeout=240)
        except subprocess.TimeoutExpired:
            code = None
    try:
        scope.own(open(os.path.join(scope.dir, 'node.pid')).read().strip())
    except OSError:
        pass
    if code != 0:
        tail = open(os.path.join(out, 'node-start.txt')).read()[-400:]
        return None, None, tail
    token = open(os.path.join(scope.dir, 'token')).read().strip()  # never printed, never logged
    return 'http://127.0.0.1:%d' % port, token, None


def ask(base, token, path, body, timeout):
    req = urllib.request.Request(base + path, method='POST', data=json.dumps(body).encode(),
                                 headers={'Authorization': 'Bearer ' + token, 'Content-Type': 'application/json'})
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.status, json.loads(r.read() or b'{}')
    except urllib.error.HTTPError as e:
        text = e.read()
        try:
            return e.code, json.loads(text)
        except ValueError:
            return e.code, {'error': text[:300].decode('utf8', 'replace')}
    except (OSError, ValueError) as e:
        return 0, {'error': 'no answer from the node: %s' % e}


def url_for(case, value):
    text = value.replace(' ', case['space']) if case.get('space') else value
    return case['url'].replace('{q}', urllib.parse.quote(text, safe=case.get('space') or ''))


def keep_home(src_dir, dst):
    """The node's folder as the x-ray reads it (home/node, node.log, the walks), without browser profiles."""
    for rel in ('home/node', 'node.log', 'guard.log', 'tmp/unbrowse-node-walks'):
        s = os.path.join(src_dir, rel)
        if os.path.exists(s):
            scoped.copy(s, os.path.join(dst, rel))


def restore_home(prev_after, scope_dir):
    if prev_after and os.path.isdir(os.path.join(prev_after, 'home', 'node')):
        scoped.copy(os.path.join(prev_after, 'home', 'node'), os.path.join(scope_dir, 'home', 'node'))
        return True
    return False


def bank_live(run, step, case, scope, bins, arm, out, budget, started, prev_after, first_hash):
    restored = restore_home(prev_after, scope.dir)
    base, token, failed = start_node(scope, bins, arm, out)
    if not base:
        return 'node_failed', {'why': failed}
    home = os.path.join(scope.dir, 'home', 'node')
    watch = Watch([home], captures=os.path.join(scope.dir, 'tmp', 'unbrowse-node-walks'), sent=os.path.join(home, 'sent.jsonl'))
    value = case['values'][step['value']]
    got = {}
    t0 = time.time()
    remaining = max(5, budget.get('wall_s', 300) - (t0 - started))
    th = threading.Thread(target=lambda: got.update(r=ask(base, token, '/v1/do', {'goal': case['goal'], 'url': url_for(case, value)}, remaining)), daemon=True)
    th.start()
    while th.is_alive():
        guard(watch, budget, started, 'bank')
        th.join(1)
    reply_ms = int((time.time() - t0) * 1000)
    status, reply = got['r']
    with open(os.path.join(out, 'reply.json'), 'w') as f:
        json.dump({'status': status, 'reply': reply}, f, ensure_ascii=False)
    # The node goes on behind its reply (a second look, a confirming browse, a try): the learn's cost, so wait for it.
    settle0, last, quiet_since = time.time(), None, time.time()
    while time.time() - settle0 < SETTLE_MAX_S:
        guard(watch, budget, started, 'bank')
        now_moved = watch.moved() + (os.path.getsize(os.path.join(scope.dir, 'node.log')) if os.path.exists(os.path.join(scope.dir, 'node.log')) else 0,)
        if now_moved != last:
            last, quiet_since = now_moved, time.time()
        elif time.time() - quiet_since >= QUIET_S:
            break
        time.sleep(1)
    o, ev = O.from_do(status, reply, first_hash=first_hash, value_key=step['value'])
    ev.update(watch.evidence())
    ev.update({'reply_ms': reply_ms, 'settled_s': round(time.time() - settle0), 'home_from': 'previous step' if restored else 'fresh'})
    keep_home(scope.dir, os.path.join(out, 'after'))
    return o, ev


# ------------------------------------------------------------------------------------------------ recorded
def corpus_cases(site):
    roots = [os.environ['UNBROWSE_CORPUS']] if os.environ.get('UNBROWSE_CORPUS') else sorted(glob.glob(os.path.expanduser('~/.unbrowse-corpus/*')))
    found = []
    for root in roots:
        for cj in sorted(glob.glob(os.path.join(root, '*', 'case.json'))):
            try:
                if json.load(open(cj)).get('site') == site:
                    found.append(os.path.dirname(cj))
            except (OSError, ValueError):
                continue
    return found


def recorded(run, step, case, scope, bins, out, budget, started):
    if case['kind'] != 'bank':
        return 'no_recording', {'why': 'a %s case has no kept walk to stand in for it: it runs live (the matrix asks only its loopback fixture)' % case['kind']}
    walks = corpus_cases(case['site'])
    if len(walks) < 2:
        return 'no_recording', {'why': '%d kept walk(s) of %s; the recording needs two' % (len(walks), case['site'])}
    if not bins.get('lab'):
        return 'node_failed', {'why': 'no lab test binary pinned (harness new --lab)'}
    corpus = os.path.join(scope.dir, 'corpus')
    os.makedirs(corpus)
    for i, w in enumerate(walks):
        os.symlink(w, os.path.join(corpus, '%02d-%s' % (i, os.path.basename(w))))
    env = dict(os.environ, UNBROWSE_CORPUS=corpus, TMPDIR=os.path.join(scope.dir, 'tmp'))
    os.makedirs(env['TMPDIR'])
    log = os.path.join(out, 'lab.log')
    watch = Watch([])
    with open(log, 'w') as f:
        p = scope.spawn(scoped.heavy_prefix() + [bins['lab']['pinned'], LAB_TEST, '--exact', '--nocapture', '--test-threads', '1'], env=env, stdout=f, stderr=subprocess.STDOUT)
        code = wait_proc(p, watch, budget, started, 'recorded')
    text = open(log, errors='replace').read()
    o, ev = O.from_lab(text, case['site'])
    ev.update({'walks': len(walks), 'exit': code, 'browser_ran': False, 'calls': 0, 'page_loads': 0, 'site_requests': 0})
    if o == 'no_recording' and code not in (0, None):
        return 'node_failed', {'why': text[-400:], 'exit': code}
    return o, ev


# ------------------------------------------------------------------------------------------------ matrix
def matrix(run, step, case, scope, bins, arm, out, budget, started):
    if not bins.get('tests'):
        return 'node_failed', {'why': 'no app test binary pinned (harness new --tests)'}
    tmp = os.path.join(scope.dir, 'tmp')
    os.makedirs(tmp)
    table = os.path.join(scope.dir, 'table.jsonl')
    env = {k: v for k, v in os.environ.items() if not k.startswith(('UNBROWSE_', 'MATRIX_', 'AGENT_BROWSER_'))}
    sent = os.path.join(tmp, 'sent.jsonl')
    env.update({'TMPDIR': tmp, 'MATRIX_TABLE': table, 'MATRIX_ROWS': case['row'], 'UNBROWSE_SIGN_DEBUG': '1', 'UNBROWSE_SENT_LOG': sent})
    if bins.get('signing'):
        env['SIGNING_PROGRAM'] = bins['signing']
        env['PATH'] = os.path.dirname(bins['signing']) + ':' + env.get('PATH', '')
    env.update(arm.get('matrix') or {})
    homes = os.path.join(tmp, 'unbrowse-test-matrix-*')
    watch = Watch([homes], captures=os.path.join(tmp, 'unbrowse-node-walks'), sent=sent)
    log = os.path.join(out, 'matrix.log')
    with open(log, 'w') as f:
        p = scope.spawn(scoped.heavy_prefix() + [bins['tests']['pinned'], MATRIX_TEST, '--exact', '--ignored', '--nocapture', '--test-threads', '1'], env=env, stdout=f, stderr=subprocess.STDOUT)
        code = wait_proc(p, watch, budget, started, 'matrix')
    rows = [json.loads(l) for l in open(table)] if os.path.exists(table) else []
    row = next((r for r in rows if r.get('row') == case['row']), None)
    after = os.path.join(out, 'after')
    for h in glob.glob(homes):
        scoped.copy(h, os.path.join(after, 'home', 'node'))
    if os.path.exists(log):
        shutil.copy2(log, os.path.join(after, 'node.log')) if os.path.isdir(after) else None
    if row is None:
        return 'node_failed', {'why': open(log, errors='replace').read()[-400:], 'exit': code}
    o, ev = O.from_matrix(row, person=case.get('person'))
    made = watch.evidence()
    ev.update({k: v for k, v in made.items() if k not in ('rung',)})
    return o, ev


# ------------------------------------------------------------------------------------------------ user goals
def user(run, step, case, scope, bins, arm, out, budget, started):
    goal = case['id'].split(':', 1)[1]
    gout = os.path.join(out, 'goal')
    os.makedirs(gout, exist_ok=True)
    port = scoped.free_port(BUSY_PORTS)
    env = dict(os.environ, UG_DIR=os.path.join(scope.dir, 'n'), UG_PORT=str(port), NODE=bins['node']['pinned'],
               BROWSER_PROGRAM=bins['browser']['pinned'], UG_TURNS=str(budget.get('calls') or 60), SIGN_DEBUG='1')
    if budget.get('usd'):
        env['UG_BUDGET_USD'] = str(budget['usd'])
    if bins.get('signing'):
        env['SIGNING_PROGRAM'] = bins['signing']
    env.update(arm.get('scratch') or {})
    watch = Watch([os.path.join(scope.dir, 'n', 'home', 'node')], tools=os.path.join(gout, 'transcript.jsonl'))
    with open(os.path.join(out, 'run-goal.txt'), 'w') as f:
        p = scope.spawn(['sh', RUN_GOAL, goal, gout], env=env, stdout=f, stderr=subprocess.STDOUT)
        code = wait_proc(p, watch, budget, started, 'user')
    review = os.path.join(gout, 'review.md')
    if not os.path.exists(review):
        return 'node_failed', {'why': open(os.path.join(out, 'run-goal.txt'), errors='replace').read()[-400:], 'exit': code}
    o, ev = O.from_review(open(review, errors='replace').read())
    usd = None
    try:
        for l in open(os.path.join(gout, 'transcript.jsonl')):
            e = json.loads(l).get('e', {})
            if e.get('type') == 'result':
                usd = e.get('total_cost_usd')
    except (OSError, ValueError):
        pass
    ev.update(watch.evidence())
    ev['usd'] = usd
    if usd is not None and budget.get('usd') and usd > budget['usd']:
        return 'budget_spent', dict(ev, which='usd', used=usd, cap=budget['usd'])
    return o, ev


# ------------------------------------------------------------------------------------------------ the x-ray
def xray(after, before):
    """The x-ray's counts of the home a step left, and its diff from the home before it (xray.sh diff's reading)."""
    if not os.path.isdir(os.path.join(after, 'home', 'node')):
        return None, None
    sys.path.insert(0, XRAY)
    try:
        import wiring
        snap = wiring.snapshot(after)
        counts = {'routes': len(snap), 'breaks': 0, 'risks': 0, 'notes': 0, 'flags': 0}
        for r in snap.values():
            for f in r['findings']:
                counts[{'break': 'breaks', 'risk': 'risks'}.get(f[1], 'notes')] += 1
            counts['flags'] += len(r['flags'])
        empty = None
        if not before:
            empty = before = os.path.join(after, '..', '.empty')
            os.makedirs(os.path.join(empty, 'home', 'node', 'routes'), exist_ok=True)
        lines, breaks = wiring.diff(before, after)
        if empty:
            shutil.rmtree(empty, ignore_errors=True)
        return counts, {'lines': lines, 'new_breaks': breaks}
    except Exception as e:  # a check that did not run is not a pass: say so
        return {'error': '%s: %s' % (type(e).__name__, e)}, None


# ------------------------------------------------------------------------------------------------ the cost
WARM_VALUES = ('second', 'nonsense', 'third')


def launches_in(after):
    """Browsers launched in a step: the scratch node's guard writes a line for each headless launch it lets through
    (`chrome_headless_launch`, guard.log); a node that keeps launch records writes one a launch under
    `browsers-launched/`. None where neither was kept."""
    guard = os.path.join(after, 'guard.log')
    if os.path.isfile(guard):
        with open(guard, errors='replace') as f:
            return sum(1 for l in f if l.startswith('chrome_headless_launch') or l.startswith('chrome_headed_launch'))
    rec = os.path.join(after, 'home', 'node', 'browsers-launched')
    if os.path.isdir(rec):
        return len(os.listdir(rec))
    return None


def cost(line, step, out):
    """The step's cost under the resource audit's names (docs/PERFORMANCE.md on the x-ray branch, "Budgets as score
    fields"). A field the harness cannot read is None, and `unread` says why: never a guess."""
    after = os.path.join(out, 'after')
    value = step['value']
    reply = os.path.join(out, 'reply.json')
    reply_bytes = None
    if os.path.isfile(reply):
        try:
            reply_bytes = len(json.dumps(json.load(open(reply)).get('reply'), ensure_ascii=False, separators=(',', ':')).encode())
        except (OSError, ValueError):
            pass
    c = {
        'cost.browsers_left': line.get('browsers_left'),
        'cost.browser_launches': launches_in(after),
        'cost.page_loads': line.get('page_loads'),
        'cost.own_asks': line.get('own_n'),
        'cost.site_requests_per_call': line.get('site_requests') if value in WARM_VALUES else None,
        'cost.ms_first_reply': (line.get('reply_ms') if value == 'first' else line.get('ms_first') if value == 'row' else None),
        'cost.floor_ms_first_reply': None,
        'cost.ms_call': (line.get('reply_ms') if value in WARM_VALUES else line.get('ms_third') if value == 'row' else None),
        'cost.floor_ms_call': None,
        'cost.reply_bytes': reply_bytes,
        'cost.tools_bytes': None,
        'cost.rss_mb_idle': None,
        'cost.rss_mb_after_100': None,
    }
    unread = {
        'cost.floor_ms_first_reply': 'the harness times no bare Chrome load of the page',
        'cost.floor_ms_call': 'the harness sends no curl of the warm request',
        'cost.tools_bytes': 'a bank or matrix step makes no MCP session; a user goal\'s transcript holds the list',
        'cost.rss_mb_idle': 'the harness samples no RSS',
        'cost.rss_mb_after_100': 'the harness makes no 100 calls',
    }
    if c['cost.own_asks'] is None and step['kind'] == 'bank':
        unread['cost.own_asks'] = 'the node does not tag its own requests in sent.jsonl apart from the agent\'s (gaps G14)'
    if c['cost.browser_launches'] is None:
        unread['cost.browser_launches'] = 'no guard.log and no browsers-launched records were kept for this step'
    return c, {k: v for k, v in unread.items() if c.get(k) is None}
