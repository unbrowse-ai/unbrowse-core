"""The self-build loop with no site asked: local pages, a stand-in node, and one route deliberately broken.

Why a stand-in: the node's browser never reaches this machine (crates/learn/src/proxy.rs `browser_may_reach`), so a
real node cannot walk a page served here, and the primitive matrix's own site lives inside the Rust test binary
(app/src/primitives.rs). The pages below copy the matrix's search row (a page whose script asks a search call with the
caller's word, answered as records), on five made-up shops. The stand-in node answers `/v1/do` as the engine's contract
says (outcome words of app/src/outcome.rs; route files as the node keeps them; repairs.jsonl rows as learn/repair.rs
writes them, REPAIRS format v1): a call that the site answers 404 or 410 drifted, the ask's walk learns the call the page
makes now, and the old route is retired for it. The engine's own repair is proven by its tests
(learn::tests::a_drift_is_found_while_the_heal_is_held_and_learned_again_only_from_the_asks_own_walk and the lab's
recorded-walk test); this proves the loop: cause, trigger, recheck, keep or revert, its rows, and a rerun that asks
nothing again.

The shops:
  steady  answers as walked                                  -> passed (learned, then called warm)
  moved   its search moved; a route to the old call is kept  -> drifted, repaired by the node, rechecked: kept
  flaky   moved too, and the call the walk learns answers once -> the repair does not hold: reverted, put back
  walled  a check for a person stands in front of its search -> counted apart: wall
  gone    nothing answers at its address                     -> counted apart: gone
"""
import hashlib
import json
import os
import re
import socket
import tempfile
import threading
import time
import urllib.error
import urllib.parse as U
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

GOAL = 'search the shop for products with names and prices'
WORD = 'kettle'


# ------------------------------------------------------------------------------------------------ the pages
class Site(BaseHTTPRequestHandler):
    """Five shops under one local address. Each search page names the call its script makes (`data-calls`), as the
    matrix's search page does with its fetch."""
    calls = {'steady': '/steady/api/search?q={q}', 'moved': '/moved/api/v2/search?q={q}', 'flaky': '/flaky/api/v3/search?q={q}',
             'walled': '/walled/api/search?q={q}'}
    answered_once = set()

    def log_message(self, *a):
        pass

    def send(self, status, body, kind='application/json'):
        raw = body.encode() if isinstance(body, str) else json.dumps(body).encode()
        self.send_response(status)
        self.send_header('content-type', kind)
        self.send_header('content-length', str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    def do_GET(self):
        u = U.urlsplit(self.path)
        shop, _, rest = u.path.strip('/').partition('/')
        q = (U.parse_qs(u.query).get('q') or [''])[0]
        records = {'items': [{'name': '%s %s' % (q, kind), 'price': 10 + n} for n, kind in enumerate(('steel', 'glass', 'travel'))]}
        if rest == 'search' and shop in self.calls:
            return self.send(200, '<!doctype html><main data-calls="%s"><h1>Results for %s</h1></main>' % (self.calls[shop], q), 'text/html')
        if shop == 'walled' and rest.startswith('api/'):
            return self.send(503, '<html><body>Checking your browser before you reach the shop</body></html>', 'text/html')
        if '/%s/%s?q={q}' % (shop, rest) in self.calls.values():
            if shop == 'flaky':
                if q in self.answered_once:  # the call the walk learned answers once, then the site has moved on again
                    return self.send(410, {'error': 'gone'})
                self.answered_once.add(q)
            return self.send(200, records)
        return self.send(410 if rest.startswith('api/') else 404, {'error': 'no such page'})


# ------------------------------------------------------------------------------------------------ the stand-in node
def get(url):
    try:
        with urllib.request.urlopen(url, timeout=10) as r:
            return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()
    except (urllib.error.URLError, OSError) as e:
        return 0, str(e)


class Stand:
    """The node's half, as its contract says it. Routes are files the loop and the x-ray read, as the node keeps them."""

    def __init__(self, home, repair):
        self.home, self.repair = home, repair
        for d in ('routes', 'routes-retired'):
            os.makedirs(os.path.join(home, d), exist_ok=True)

    def path(self, d, rid):
        return os.path.join(self.home, d, '%s.json' % rid)

    def routes(self):
        folder = os.path.join(self.home, 'routes')
        out = []
        for name in sorted(os.listdir(folder)):
            with open(os.path.join(folder, name)) as f:
                out.append(json.load(f))
        return out

    def save(self, r):
        with open(self.path('routes', r['id']), 'w') as f:
            json.dump(r, f, indent=1)

    def log(self, route, cause, action, result, evidence, life, by=None):
        row = {'v': 1, 'at': int(time.time()), 'route': route['id'], 'site': route['site'], 'what': route['what'], 'cause': cause,
               'action': action, 'result': result, 'evidence': evidence, 'life': life}
        if by:
            row['by'] = by
        with open(os.path.join(self.home, 'repairs.jsonl'), 'a') as f:
            f.write(json.dumps(row) + '\n')

    @staticmethod
    def route_of(page, call, site, q):
        rid = hashlib.sha256(('%s|%s|%s' % (site, GOAL, call)).encode()).hexdigest()[:16]
        return {'id': rid, 'site': site, 'what': GOAL, 'method': 'GET', 'root': page, 'learned_at': int(time.time()),
                'inputs': [{'name': 'q', 'default': q}], 'heard': {'probed': True, 'said_back': True}, 'fields': ['items'],
                'stats': {'calls': 0, 'passed': 0},
                'graph': {'page': page, 'steps': [{'exchange': 0, 'method': 'GET', 'status': 200, 'url': call, 'response_shape': {'items': []},
                                                    'fields': [{'loc': {'in': 'query', 'key': 'q'}, 'class': 'input', 'name': 'q', 'default': q}]}]}}

    def walk(self, page, site, q):
        """The ask's walk: load the page and keep the call it makes for the word, where the site answers it."""
        status, html = get(page)
        if status == 0:
            return None, ('gone', 'the page did not load: %s' % html)
        m = re.search(r'data-calls="([^"]+)"', html)
        if not m:
            return None, ('needs_hands', 'loading the page sends no call that answers the goal')
        call = U.urljoin(page, m.group(1))
        status, body = get(call.replace('{q}', U.quote(q)))
        if 'Checking your browser' in body:
            return None, ('challenge', 'a check for a person stood in the way')
        if status != 200:
            return None, ('call_failed', 'the call the page makes answered %d' % status)
        return self.route_of(page, call, site, q), ('answered', json.loads(body))

    def call(self, r, q):
        status, body = get(r['graph']['steps'][0]['url'].replace('{q}', U.quote(q)))
        r['stats']['calls'] += 1
        if status == 200:
            r['stats']['passed'] += 1
            r['stats'].pop('last_error', None)
        else:
            r['stats']['last_error'] = 'step 1 (%s) answered %d' % (r['graph']['steps'][0]['url'], status)
        self.save(r)
        return status, body

    def do(self, ask):
        page, goal = ask['url'], ask['goal']
        u = U.urlsplit(page)
        site = '%s/%s' % (u.netloc, u.path.strip('/').split('/')[0])
        q = (ask.get('inputs') or {}).get('q') or (U.parse_qs(u.query).get('q') or [WORD])[0]
        r = next((r for r in self.routes() if r['site'] == site and r['what'] == goal), None)
        if r:
            status, body = self.call(r, q)
            if status == 200:
                return {'how': 'called', 'outcome': 'answered', 'route': {'id': r['id']}, 'result': {'ok': True, 'data': json.loads(body)}}
            if 'Checking your browser' in body:
                return {'how': 'called', 'outcome': 'challenge', 'route': {'id': r['id']}, 'result': {'ok': False, 'error': 'a check for a person stood in the way'}}
            if status == 0:
                return {'how': 'called', 'outcome': 'gone', 'route': {'id': r['id']}, 'result': {'ok': False, 'error': body}}
            cause = r['stats']['last_error']
            if status not in (404, 410) or not self.repair:
                self.log(r, cause, 'mark_drifted', 'drifted', "the node's own mends are held and no walk learns it again", 'drifted')
                return {'how': 'called', 'outcome': 'call_failed', 'route': {'id': r['id']}, 'result': {'ok': False, 'error': cause}}
            # Drift: the repair begins on the route, and the ask's walk is the one it is learned again from.
            self.log(r, cause, 'relearn_behind', 'begun', 'the call failed as the site answered, and the ask walks its page next', 'relearning')
            new, (outcome, said) = self.walk(r['root'], site, q)
            if not new:
                self.log(r, cause, 'relearn_behind', 'reverted', 'the walk learned nothing: %s' % said, 'drifted')
                return {'how': 'browse', 'outcome': outcome, 'why': said, 'result': {'ok': False, 'error': said}}
            self.save(new)
            os.replace(self.path('routes', r['id']), self.path('routes-retired', r['id']))
            self.log(r, cause, 'relearn_behind', 'kept', 'the walk that answered the ask learned %s' % new['id'], 'retired', by=new['id'])
            return {'how': 'learned', 'outcome': 'answered', 'route': {'id': new['id']}, 'result': {'ok': True, 'data': said}}
        new, (outcome, said) = self.walk(page, site, q)
        if not new:
            return {'how': 'browse', 'outcome': outcome, 'why': said, 'result': {'ok': False, 'error': said}}
        self.save(new)
        return {'how': 'learned', 'outcome': 'answered', 'route': {'id': new['id']}, 'result': {'ok': True, 'data': said}}


def serve(handler):
    server = ThreadingHTTPServer(('127.0.0.1', 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def node_handler(stand, token):
    class Node(BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass

        def do_POST(self):
            if self.headers.get('authorization') != 'Bearer %s' % token or self.path != '/v1/do':
                self.send_response(401)
                self.end_headers()
                return
            ask = json.loads(self.rfile.read(int(self.headers.get('content-length') or 0)) or b'{}')
            raw = json.dumps(stand.do(ask)).encode()
            self.send_response(200)
            self.send_header('content-type', 'application/json')
            self.send_header('content-length', str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)
    return Node


def a_closed_port():
    s = socket.socket()
    s.bind(('127.0.0.1', 0))
    port = s.getsockname()[1]
    s.close()
    return port


def run(out, repair, loop, Node):
    """Serve the shops, put the stand-in node where unbrowse-verify finds a scratch node, break one route, run the loop
    twice, and say what each run did."""
    out = out or tempfile.mkdtemp(prefix='selfbuild-fixture-')
    scratch = os.path.join(out, 'node')
    home = os.path.join(scratch, 'home', 'node')
    stand = Stand(home, repair)
    site = serve(Site)
    base = 'http://127.0.0.1:%d' % site.server_address[1]
    token = hashlib.sha256(os.urandom(16)).hexdigest()
    node = serve(node_handler(stand, token))
    port = node.server_address[1]
    with open(os.path.join(scratch, 'token'), 'w') as f:
        f.write(token)
    state = os.path.join(out, 'ubv-state')
    os.makedirs(os.path.join(state, 'nodes'), exist_ok=True)
    with open(os.path.join(state, 'nodes', '%d.json' % port), 'w') as f:
        json.dump({'port': port, 'dir': scratch, 'home': home, 'pid': os.getpid(), 'stand_in': True}, f)
    # The deliberately broken routes: each was learned before its shop moved its search, so it still asks the old call.
    broken = {}
    for shop in ('moved', 'flaky'):
        r = Stand.route_of('%s/%s/search?q=%s' % (base, shop, WORD), '%s/%s/api/search?q={q}' % (base, shop), '127.0.0.1:%d/%s' % (site.server_address[1], shop), WORD)
        stand.save(r)
        broken[shop] = r['id']
    sites = [{'id': shop, 'url': '%s/%s/search?q=%s' % (base, shop, WORD), 'goal': GOAL, 'again': {'q': 'teapot'}}
             for shop in ('steady', 'moved', 'flaky', 'walled')]
    sites.append({'id': 'gone', 'url': 'http://127.0.0.1:%d/gone/search?q=%s' % (a_closed_port(), WORD), 'goal': GOAL})
    try:
        first = loop(Node(port, {'UBV_STATE': state}), sites, os.path.join(out, 'run'))
        again = loop(Node(port, {'UBV_STATE': state}), sites, os.path.join(out, 'run'))
    finally:
        node.shutdown()
        site.shutdown()
    return {'ok': True, 'stand_in': True, 'out': os.path.join(out, 'run'), 'home': home, 'broken': broken, 'first': first, 'rerun': again}
