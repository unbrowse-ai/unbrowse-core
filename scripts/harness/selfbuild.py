#!/usr/bin/env python3
"""The self-build loop: ask each site of a list through a scratch node, and where an ask fails, read why with the
x-ray, let the node learn the route again, ask again, and keep the repair or revert it. One row per decision.

  selfbuild.py run --port P [--sites FILE] [--from N] [--count M] [--out DIR] [--start] [--again failed,reverted,apart]
  selfbuild.py fixture [--out DIR] [--no-repair]

`run` drives a scratch node that skills/verify-unbrowse/scripts/unbrowse-verify started (`--start` starts it; port 7788,
the owner's node, is refused). Every ask is `unbrowse-verify do`, so its evidence is kept where that tool keeps it.

  --sites  a list of sites: the gate bank (test-banks/gate/bank.json, its `tasks`: id, url, task, check) or a JSON
           list of {id, url, goal, inputs?, check?, again?} (`again`: other inputs a repaired route must also answer).
           Default: the gate bank, sites --from 0, --count 5.
  --out    where the run's files go (default ~/.unbrowse-selfbuild/<date>). Never inside a repository: a row names
           its site. Files: decision.tsv (one row per decision), summary.json (the counts), reverted/ (the routes a
           revert took out of the node).
  --again  sites whose last row ended so are asked again on a rerun. A site that passed or was kept never is.

Per site: ask. Answered: `passed` (a route learned on that ask is asked once more, warm, and is held to it too).
Failed: the cause (scripts/xray/route-xray.py --why, one word of xray_why.CAUSES). A wall, a challenge, a door or an
outage is counted apart (`apart:<cause>`), never as a pass or a failure. A cause the engine repairs (`relearn`) is
left to the node: the ask that failed walks its page and the node learns the route again behind the answer
(learn/repair.rs; its own asks stay held). Where its repair log shows no repair, the ask is made once more, as the
trigger. Then the site is asked again: answered by a route, the repair is `kept`; otherwise the node's routes are put
back as they were before the failed ask (`reverted`). A cause nothing repairs ends `failed:<cause>`.

A rerun reads decision.tsv first and asks only the sites with no last row (or one --again names).

`fixture` runs this loop with no site asked: a stand-in node (selfbuild_fixture.py) on local pages, one route
deliberately broken. See scripts/harness/SELFBUILD.md.
"""
import argparse
import datetime as dt
import json
import os
import re
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
VERIFY = os.path.join(REPO, 'skills', 'verify-unbrowse', 'scripts', 'unbrowse-verify')
XRAY = os.path.join(REPO, 'scripts', 'xray', 'route-xray.py')
BANK = os.path.join(REPO, 'test-banks', 'gate', 'bank.json')
OWNER_PORT = 7788
sys.path[:0] = [HERE, os.path.join(REPO, 'scripts', 'xray')]
import xray_why as Y  # noqa: E402  the closed set of causes, read here and nowhere else

COLUMNS = ('ts', 'site', 'phase', 'decision', 'why', 'evidence', 'result')
FINAL = ('passed', 'kept', 'reverted', 'apart', 'failed')
ANSWERED = ('answered', 'answered_cut')
BY_ROUTE = ('called', 'learned', 'network')  # a reply a route made; `browse` is the walk answering without one


class Stop(Exception):
    pass


# ------------------------------------------------------------------------------------------------ the sites
def load_sites(path, start=0, count=None):
    with open(path) as f:
        data = json.load(f)
    if isinstance(data, dict) and 'tasks' in data:  # the gate bank
        sites = [{'id': t['id'], 'url': t['url'], 'goal': t['task'], 'check': t.get('check')} for t in data['tasks']]
    elif isinstance(data, list):
        sites = data
    else:
        raise Stop('%s is neither the gate bank nor a list of sites' % path)
    for s in sites:
        if not (s.get('id') and s.get('url') and s.get('goal')):
            raise Stop('a site needs id, url and goal: %s' % json.dumps(s)[:200])
    return sites[start:start + count if count else None]


def checked(check, data):
    """The site's own check on an answer, where it is one a reader can apply: True, False, or None (none, or one only the
    gate's judge reads: count>=, items_match>=)."""
    if not check:
        return None
    text = json.dumps(data, ensure_ascii=False)
    for alt in re.split(r'\|(?=(?:contains|regex|count>=\d+|items_match>=\d+):)', check):
        kind, _, arg = alt.partition(':')
        if kind == 'regex' and re.search(arg, text):
            return True
        if kind == 'contains' and arg.lower() in text.lower():
            return True
        if kind not in ('regex', 'contains'):
            return None
    return False


# ------------------------------------------------------------------------------------------------ the log
class Log:
    def __init__(self, out):
        self.path = os.path.join(out, 'decision.tsv')
        if not os.path.exists(self.path):
            with open(self.path, 'w') as f:
                f.write('\t'.join(COLUMNS) + '\n')

    def rows(self):
        with open(self.path) as f:
            lines = f.read().splitlines()[1:]
        return [dict(zip(COLUMNS, line.split('\t'))) for line in lines if line]

    def last(self):
        """Each site's last ending, by the log."""
        return {r['site']: r['result'] for r in self.rows() if r['phase'] == 'end'}

    def row(self, site, phase, decision, why, evidence, result):
        clean = lambda v: re.sub(r'[\t\r\n]+', ' ', str(v))[:600]
        with open(self.path, 'a') as f:
            f.write('\t'.join(clean(v) for v in (dt.datetime.now().astimezone().isoformat(timespec='seconds'), site, phase, decision, why, evidence, result)) + '\n')


# ------------------------------------------------------------------------------------------------ the node
class Node:
    """A scratch node as unbrowse-verify recorded it: asked through that tool, its home read for routes and repairs."""

    def __init__(self, port, env=None):
        if port == OWNER_PORT:
            raise Stop("port 7788 is the owner's node: the loop drives scratch nodes only")
        self.port, self.env = port, dict(os.environ, **(env or {}))
        state = os.path.join(self.env.get('UBV_STATE', os.path.expanduser('~/.local/state/unbrowse-verify')), 'nodes', '%d.json' % port)
        try:
            with open(state) as f:
                self.home = json.load(f)['home']
        except (OSError, ValueError, KeyError):
            raise Stop('no scratch node recorded on port %d (%s): start one with --start, or unbrowse-verify start --port %d' % (port, state, port))
        self.asks = 0

    def ask(self, site, inputs=None):
        self.asks += 1
        argv = [sys.executable, VERIFY, 'do', '--port', str(self.port), '--url', site['url'], '--goal', site['goal'], '--max-chars', '2000']
        inputs = inputs if inputs is not None else site.get('inputs')
        if inputs:
            argv += ['--inputs', json.dumps(inputs)]
        r = subprocess.run(argv, capture_output=True, text=True, env=self.env, timeout=900)
        try:
            said = json.loads(r.stdout)
        except ValueError:
            raise Stop('unbrowse-verify do said no JSON (exit %d): %s' % (r.returncode, (r.stderr or r.stdout)[-600:]))
        reply = {}
        if said.get('evidence'):
            with open(said['evidence']) as f:
                reply = json.load(f).get('reply') or {}
        reply = reply if isinstance(reply, dict) else {}
        result = reply.get('result') if isinstance(reply.get('result'), dict) else {}
        route = reply.get('route') if isinstance(reply.get('route'), dict) else {}
        error = said.get('error') if said.get('error') not in (None, said.get('outcome')) else None
        return {'outcome': said.get('outcome') or ('node_failed' if not said.get('http_status') else None), 'how': said.get('how'),
                'route': said.get('route_id') or route.get('id'), 'data': result.get('data'), 'evidence': said.get('evidence'),
                'error': str(error or result.get('error') or reply.get('why') or '')[:400], 'ok': bool(said.get('ok'))}

    def repairs(self):
        try:
            with open(os.path.join(self.home, 'repairs.jsonl')) as f:
                return [json.loads(line) for line in f if line.strip()]
        except OSError:
            return []

    def route_file(self, rid):
        for d in ('routes', 'routes-retired'):
            p = os.path.join(self.home, d, '%s.json' % rid)
            if rid and re.fullmatch(r'[A-Za-z0-9-]+', rid) and os.path.exists(p):
                return p
        return None

    def snapshot(self):
        snap = {}
        for d in ('routes', 'routes-retired'):
            folder = os.path.join(self.home, d)
            for name in sorted(os.listdir(folder)) if os.path.isdir(folder) else []:
                with open(os.path.join(folder, name), 'rb') as f:
                    snap[(d, name)] = f.read()
        return snap

    def put_back(self, snap, aside):
        """The node's routes as they were at `snap`: what was added since is moved to `aside`, what changed or went is
        written back. The node reads its routes from these files at each call (store::load_route)."""
        moved, restored = [], []
        now = self.snapshot()
        for (d, name), body in now.items():
            if (d, name) not in snap:
                os.makedirs(os.path.join(aside, d), exist_ok=True)
                shutil.move(os.path.join(self.home, d, name), os.path.join(aside, d, name))
                moved.append('%s/%s' % (d, name))
        for (d, name), body in snap.items():
            if now.get((d, name)) != body:
                os.makedirs(os.path.join(self.home, d), exist_ok=True)
                with open(os.path.join(self.home, d, name), 'wb') as f:
                    f.write(body)
                restored.append('%s/%s' % (d, name))
        return moved, restored


# ------------------------------------------------------------------------------------------------ why it failed
def why(node, reply, rows):
    """The one cause of a failed ask, read at this boundary from route-xray.py --why (JSON), or, with no route to read,
    from the same reader over what the reply said. Returns (cause, read_from)."""
    drifted = next((r.get('cause') for r in rows if r.get('route') == reply['route'] and r.get('action') == 'relearn_behind' and r.get('result') == 'begun'), None)
    drifted = drifted or next((r.get('cause') for r in rows if r.get('route') == reply['route'] and r.get('action') == 'mark_drifted'), None)
    path = node.route_file(reply['route'])
    if not path:
        return Y.cause_of([], reply['outcome'], reply['error'], drifted)
    argv = [sys.executable, '-I', XRAY, path, '--why']
    for flag, value in (('--outcome', reply['outcome']), ('--error', reply['error']), ('--drifted', drifted)):
        if value:
            argv += [flag, value]
    r = subprocess.run(argv, capture_output=True, text=True, timeout=120)
    lines = [json.loads(line) for line in r.stdout.splitlines() if line.strip()]
    if r.returncode != 0 or len(lines) != 1 or lines[0].get('cause') not in Y.CAUSES:
        raise Stop('route-xray --why said no cause for %s (exit %d): %s' % (path, r.returncode, (r.stderr or r.stdout)[-400:]))
    return lines[0]['cause'], lines[0]['read_from']


def answered(reply, check):
    """Answered, by the node's word, and by the site's own check where a reader can apply it."""
    return reply['outcome'] in ANSWERED and checked(check, reply['data']) is not False


# ------------------------------------------------------------------------------------------------ one site
def repaired_behind(node, mark):
    """The route the node found drifted while the ask was answered: relearn behind the answer means the walk answers the
    ask and the repair log is the only word that a route failed. None where the log says nothing since `mark`."""
    begun = [r for r in node.repairs()[mark:] if r.get('action') in ('relearn_behind', 'relearn_in_call', 'mark_drifted')]
    return begun[0] if begun else None


def one(node, log, site, out):
    sid = site['id']
    failed = None
    for n in range(2):
        # What the node held before the ask: its routes (a revert puts them back) and how far its repair log ran.
        ask_snap, mark = node.snapshot(), len(node.repairs())
        reply = node.ask(site)
        behind = repaired_behind(node, mark)
        if not answered(reply, site.get('check')):
            failed = reply
        elif behind:
            # Answered by the walk, and the route that failed before it is the one the repair is about.
            failed = dict(reply, route=behind['route'], outcome='call_failed', how='called', error=behind.get('cause') or '')
        elif reply['how'] == 'learned' and n == 0:
            continue  # a route learned on this ask is held to the warm call too: that is the route the next agent gets
        if failed:
            break
        log.row(sid, 'end', 'answered' + (', then called warm' if n else ''), 'outcome %s, how %s, route %s' % (reply['outcome'], reply['how'], reply['route']),
                reply['evidence'], 'passed')
        return 'passed'
    cause, read_from = why(node, failed, node.repairs()[mark:])
    counted, repair, meaning = Y.CAUSES[cause]
    log.row(sid, 'why', 'cause %s' % cause, '%s (%s)' % (meaning, read_from), failed['evidence'],
            'outcome %s, how %s, route %s' % (failed['outcome'], failed['how'], failed['route']))
    if counted == 'apart':
        log.row(sid, 'end', 'counted apart', meaning, failed['evidence'], 'apart:%s' % cause)
        return 'apart:%s' % cause
    if repair != 'relearn':
        log.row(sid, 'end', 'nothing repairs it', meaning, failed['evidence'], 'failed:%s' % cause)
        return 'failed:%s' % cause
    old = failed['route']
    ended = lambda: [r for r in node.repairs()[mark:] if r.get('route') == old and r.get('result') in ('kept', 'reverted', 'discarded')]
    done = ended()
    if not done:
        # The node made no repair on the ask that failed: ask once more, so its walk is the one the route is learned from.
        node.ask(site)
        done = ended()
    said = done[-1] if done else {}
    log.row(sid, 'repair', 'the node %s' % (('%s %s' % (said.get('action'), said.get('result'))) if said else 'made no repair'),
            said.get('evidence') or 'no row for route %s in repairs.jsonl' % old, os.path.join(node.home, 'repairs.jsonl'),
            'by %s, life %s' % (said.get('by'), said.get('life')) if said else 'none')
    checks = [node.ask(site)] + [node.ask(site, inputs) for inputs in ([site['again']] if site.get('again') else [])]
    held = all(answered(c, site.get('check') if i == 0 else None) and c['how'] in BY_ROUTE and c['route'] for i, c in enumerate(checks))
    evidence = ' '.join(c['evidence'] or '' for c in checks)
    if held and said.get('result') == 'kept':
        how = 'learned the same call again' if said.get('by') == old else '%s replaced %s' % (said.get('by'), old)
        log.row(sid, 'end', 'keep', 'repaired by the node (%s) and the route answers the recheck' % how, evidence, 'kept')
        return 'kept'
    moved, restored = node.put_back(ask_snap, os.path.join(out, 'reverted', re.sub(r'[^A-Za-z0-9_.-]', '_', sid)))
    log.row(sid, 'end', 'revert', 'the recheck: %s; routes put back as before the failed ask (moved aside %s; written back %s)' % (
        ', '.join('%s by %s' % (c['outcome'], c['how']) for c in checks), moved or 'none', restored or 'none'), evidence, 'reverted')
    return 'reverted'


def summary(log, node, out):
    last = log.last()
    counts = {'sites': len(last)}
    for result in last.values():
        head, _, cause = result.partition(':')
        if cause:
            counts.setdefault(head, {}).setdefault(cause, 0)
            counts[head][cause] += 1
        else:
            counts[head] = counts.get(head, 0) + 1
    rows = node.repairs()
    counts['node_repairs'] = {k: sum(1 for r in rows if r.get('result') == k) for k in ('begun', 'kept', 'reverted', 'discarded', 'drifted')}
    counts['asks'] = node.asks
    with open(os.path.join(out, 'summary.json'), 'w') as f:
        json.dump(counts, f, indent=2)
    return counts


def outside_a_repository(out):
    probe = os.path.realpath(out)
    while probe != os.path.dirname(probe):
        if os.path.exists(os.path.join(probe, '.git')):
            raise Stop('refusing to write into a repository (%s): a row names its site. Give --out a folder outside one.' % probe)
        probe = os.path.dirname(probe)


def loop(node, sites, out, again=()):
    os.makedirs(out, exist_ok=True)
    log = Log(out)
    last = log.last()
    for site in sites:
        before = last.get(site['id'])
        if before and (before.split(':')[0] in ('passed', 'kept') or before.split(':')[0] not in again):
            continue
        try:
            last[site['id']] = one(node, log, site, out)
        except subprocess.TimeoutExpired as e:
            log.row(site['id'], 'stopped', 'the ask outlasted its wait', str(e)[:200], '', 'unfinished')
    return summary(log, node, out)


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split('\n')[0])
    sub = p.add_subparsers(dest='cmd', required=True)
    r = sub.add_parser('run')
    r.add_argument('--port', type=int, required=True)
    r.add_argument('--sites', default=BANK)
    r.add_argument('--from', dest='start', type=int, default=0)
    r.add_argument('--count', type=int, default=5)
    r.add_argument('--out', default=os.path.expanduser('~/.unbrowse-selfbuild/%s' % dt.date.today().isoformat()))
    r.add_argument('--start', action='store_true', help='start the scratch node first (unbrowse-verify start)')
    r.add_argument('--again', default='', help='comma list of endings to ask again: failed, reverted, apart')
    f = sub.add_parser('fixture')
    f.add_argument('--out', default=None)
    f.add_argument('--no-repair', action='store_true', help='the stand-in node learns nothing again (the check must then refuse)')
    a = p.parse_args(argv)
    try:
        if a.cmd == 'fixture':
            if a.out:
                outside_a_repository(a.out)
            import selfbuild_fixture
            said = selfbuild_fixture.run(a.out, repair=not a.no_repair, loop=loop, Node=Node)
        else:
            outside_a_repository(a.out)
            if a.start:
                if a.port == OWNER_PORT:
                    raise Stop("port 7788 is the owner's node")
                s = subprocess.run([sys.executable, VERIFY, 'start', '--port', str(a.port)], capture_output=True, text=True, timeout=1000)
                if s.returncode != 0:
                    raise Stop('unbrowse-verify start failed: %s' % s.stdout[-800:])
            sites = load_sites(a.sites, a.start, a.count)
            said = loop(Node(a.port), sites, a.out, tuple(x for x in a.again.split(',') if x))
            said['out'] = a.out
    except Stop as e:
        print(json.dumps({'ok': False, 'error': str(e)}))
        return 1
    print(json.dumps(said))
    return 0


if __name__ == '__main__':
    sys.exit(main())
