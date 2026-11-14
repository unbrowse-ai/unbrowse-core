#!/usr/bin/env python3
"""How every route is wired, drawn live: each hole of each request strung up to the layer its value comes from.

  wiring.py serve  [--home DIR]... [--matrix] [--runs N] [--log node.log] [--port P]   a live page on 127.0.0.1
  wiring.py render [--home DIR]... [--matrix] [--runs N] [--log node.log] [--source] > wiring.html   a snapshot
  wiring.py state  [--home DIR]... [--matrix]                                          the model as JSON

A home is a node's folder (`~/.unbrowse`, a scratch node's) or its `routes/` folder itself (`UNBROWSE_ROUTES`). With
`--matrix`, every matrix scratch home under $TMPDIR (`unbrowse-test-matrix-<row>-<pid>-<n>/`) is read too, one run
(one pid) to a group, newest first; a row's ceiling is read from `unbrowse-node/app/src/primitives/matrix.json`.

It reads route files (`routes/*.json`) and `made.jsonl` and nothing else, standard library only, and asks no site. A
route is requests; each value a request sends is a hole; each hole has ways (`body.steps[].holes[].ways[]`, an
expression and its rung), or, for a route the classifier alone wrote, a class (`graph.steps[].fields[]`). The page
draws each hole on the bottom sheet and a string from it up to the layer its value comes from. Everything is derived
from the files: nothing about a site is typed here.

No secret leaves this file: a cookie or stored value is shown by name, a slot marked secret by name, fixed text over
40 characters, or shaped like a token, by its shape. A program's source is left out of the model; the live page
fetches it from 127.0.0.1 when asked, and `render` writes it only with `--source`.
"""
import argparse, glob, hashlib, html, http.server, json, os, re, subprocess, sys, threading, time, urllib.parse as U

HERE = os.path.dirname(os.path.abspath(__file__))
TOP = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, HERE)
import xray_log as G  # noqa: E402

E = html.escape

# ------------------------------------------------------------------------------------------------ the vocabulary
# The ops of `Expr` (unbrowse-node/crates/route/src/expr.rs, serde tag `op`, snake_case), as they stand on the branches
# that carry the crate today (learn-by-example's successors: converge-learners, gaps-site-code, gaps-vocabulary).
# `known_ops()` adds whatever the checkout's own expr.rs declares, so an op landed since is known without an edit here.
OPS = ('text', 'slot', 'given', 'cookie', 'stored', 'read', 'pick', 'fresh', 'stamp', 'file', 'sent', 'nothing', 'join',
       'slice', 'piece', 'written', 'wrapped', 'unwrapped', 'swap', 'hash', 'hmac', 'program', 'program_reading', 'solve',
       'format', 'lookup')
EXPR_RS = os.path.join(TOP, 'unbrowse-node', 'crates', 'route', 'src', 'expr.rs')

# The layers a value comes from, top to bottom. `page` is a way of rung 3 and up: the bundle, the kept page, the browser.
LAYERS = [
    ('caller', 'The caller', 'what the agent asks for'),
    ('answer', 'Earlier answers', 'a reply an earlier step got'),
    ('session', 'The session', 'cookies in the jar'),
    ('storage', 'Page storage', 'local and session storage'),
    ('clock', 'The clock', 'time and randomness, read anew'),
    ('script', 'The sending script', 'constants, tables, functions'),
    ('page', 'The page', 'bundle (r3), kept page (r4), browser (r5)'),
    ('person', 'A person', 'no route field marks one yet'),
    ('unknown', 'Unknown', 'an op or class this page does not know'),
]
RUNGS = {0: 'walk values', 1: 'a standard operation', 2: "the site's own function, in the sandbox", 3: 'the bundle', 4: 'the kept page', 5: 'the browser'}

# The classifier's classes (unbrowse-node/crates/learn/src/graph.rs `Class`, serde tag `class`): layer and rung.
CLASSES = {'input': ('caller', 0), 'piece': ('caller', 0), 'file': ('caller', 0), 'constant': ('fixed', 0),
           'derived': ('answer', 0), 'minted': ('session', 0), 'fresh': ('clock', 0), 'recipe': ('script', 1),
           'generated': ('script', 2), 'script': ('page', 3), 'computed': ('page', 5), 'unconfirmed': ('open', 0)}

# Where a route says nothing about which headers are its browser's own, a fixed header is folded by this rule: the
# headers the Fetch standard has the browser write itself. Stated in the page's legend.
BROWSER_RULE = ('sec-*', 'accept', 'accept-language', 'accept-encoding', 'user-agent', 'referer', 'origin', 'priority',
                'cache-control', 'pragma', 'upgrade-insecure-requests', 'dnt')

FLAGS = [
    ('open', 'open', 'a hole with no way: nothing the walks show makes it'),
    ('frozen', 'fixed, but it moves', "sent as fixed text, while the route's own sightings show it moved between walks, or the classifier's graph of the same route strings it to a source"),
    ('ceiling', 'above its ceiling', "the last call's rung is above the matrix row's ceiling"),
    ('browser', 'a browser ran', 'the last call ran a browser (made.jsonl)'),
    ('under', 'rung under-reported', "the last call's rung is below the least the body can be filled at: the highest, over its holes, of each hole's cheapest way"),
    ('unknown', 'unknown op', 'an op (or a class) this page does not know is drawn in its own colour, never dropped'),
]


def snake(name):
    return re.sub(r'(?<!^)(?=[A-Z])', '_', name).lower()


def ops_in_source(text):
    """The variant names of `pub enum Expr` in a Rust source, snake_cased as serde writes them."""
    m = re.search(r'pub enum Expr\s*\{', text)
    if not m: return set()
    depth, i, body = 1, m.end(), []
    while i < len(text) and depth:
        c = text[i]
        depth += c == '{'
        depth -= c == '}'
        body.append(c if depth == 1 else ' ' if c not in '{}' else c)
        i += 1
    flat = re.sub(r'\{[^{}]*\}', '{}', re.sub(r'//[^\n]*', '', ''.join(body)))
    return {snake(n) for n in re.findall(r'(?m)^\s*([A-Z][A-Za-z0-9]*)\s*(?:\{|\(|,|$)', flat)}


_KNOWN = None


def known_ops():
    global _KNOWN
    if _KNOWN is None:
        _KNOWN = set(OPS)
        try:
            with open(EXPR_RS) as f: _KNOWN |= ops_in_source(f.read())
        except OSError: pass
    return _KNOWN


# ------------------------------------------------------------------------------------------------ never a secret
def tokenish(s):
    """Shaped like a key, an id or a signature (long, no spaces, digits among letters, or long hex), or holding a word
    that is: `Bearer <token>` is a token."""
    words = str(s).split()
    if len(words) > 1: return any(tokenish(w) for w in words)
    return (len(s) >= 16 and not re.search(r'\s', s) and bool(re.search(r'\d', s)) and bool(re.search(r'[A-Za-z]', s))) or bool(re.fullmatch(r'[0-9a-fA-F]{16,}', s))


def shape(s):
    s = str(s)
    n = len(s)
    if n == 0: return 'empty'
    if re.fullmatch(r'\d+', s): return '%d digits' % n
    if re.fullmatch(r'[0-9a-fA-F]+', s): return '%d hex' % n
    if re.fullmatch(r'[A-Za-z]+', s): return '%d letters' % n
    if tokenish(s): return '%d chars, token-like' % n
    return '%d chars' % n


def fixed(s):
    """Fixed text as it may be shown: up to 40 characters and not shaped like a token, else its shape."""
    s = '' if s is None else str(s)
    if len(s) > 40 or tokenish(s): return '‹%s›' % shape(s)
    return json.dumps(s, ensure_ascii=False)


def cookie_value(s):
    return '‹a cookie value, %d chars›' % len(str(s or ''))


def safe_path(path):
    return '/'.join('‹%s›' % shape(p) if tokenish(p) else p for p in path.split('/'))


def host_path(url):
    try: u = U.urlsplit((url or '').replace('{', '%7B').replace('}', '%7D'))
    except ValueError: return '', ''
    return u.hostname or '', safe_path(U.unquote(u.path or '/'))


# ------------------------------------------------------------------------------------------------ places
def place(at):
    """A body place (`{"in": "query", "key": "q"}`) as words, and its kind."""
    at = at or {}
    kind, key = at.get('in'), at.get('key')
    if kind == 'path': return 'path[%s]' % key, kind
    if kind == 'json': return 'body %s' % key, kind
    if kind == 'part': return 'part %s' % ' '.join(str(k) for k in (key or []) if k), kind
    if kind == 'url': return 'the address', kind
    return '%s %s' % (kind, '' if key is None else key), kind


def graph_place(loc):
    loc = loc or {}
    kind = loc.get('in')
    key = loc.get('key', loc.get('index', loc.get('pointer', loc.get('name'))))
    return place({'in': kind, 'key': key})


def browser_by_rule(label, kind):
    if kind != 'header': return False
    name = label.split(' ', 1)[1].lower() if ' ' in label else ''
    return name.startswith('sec-') or name in BROWSER_RULE


# ------------------------------------------------------------------------------------------------ expressions
class Ctx:
    def __init__(self, secrets=(), step_n=None, mask=False):
        self.secrets, self.step_n, self.mask = set(secrets), step_n or {}, mask
        self.layers, self.sent, self.reads, self.unknown, self.programs, self.rows = [], [], [], [], [], []

    def layer(self, name, why):
        self.layers.append((name, why))


def sent_words(part):
    part = part or {}
    of, key = part.get('of'), part.get('key')
    return '%s%s' % (of, (' ' + str(key)) if key is not None else '')


def at_words(at):
    at = at or {}
    f = at.get('from')
    if f == 'json': return 'json %s' % at.get('pointer')
    if f in ('header', 'set_cookie'): return '%s %s' % (f.replace('_', '-'), at.get('name'))
    if f == 'text': return 'text between markers'
    return str(f)


def evidence_words(ev):
    """What a program's evidence carries, with no value: producer script, sightings, who proposed it, hash."""
    if not isinstance(ev, dict): return []
    out = []
    p = ev.get('producer') or {}
    if p.get('script'):
        h, pth = host_path(p['script'])
        out.append('producer script %s%s%s%s' % (h, pth, (' at %s' % p['at']) if p.get('at') is not None else '', ', in a frame' if p.get('frame') else ''))
    if ev.get('header'): out.append('made for header %s' % ev['header'])
    if ev.get('sightings') is not None: out.append('held to %s sighting(s)%s' % (ev['sightings'], ', exactly' if ev.get('exact') else ''))
    if ev.get('proposed_by'): out.append('proposed by %s' % ev['proposed_by'])
    if ev.get('evidence_hash'): out.append('hash %s' % ev['evidence_hash'])
    for k, v in ev.items():
        if k not in ('producer', 'header', 'sightings', 'exact', 'proposed_by', 'evidence_hash') and isinstance(v, (int, float, bool)): out.append('%s %s' % (k, v))
    return out


def expr(e, ctx, depth=0):
    """(one line, lines of the tree) for an expression, with no value of a secret in either."""
    pad = '  ' * depth
    if not isinstance(e, dict) or 'op' not in e:
        ctx.unknown.append('not an expression')
        ctx.layer('unknown', 'not an expression')
        return 'unknown op ?', [pad + 'unknown op ? (not an expression)']
    op = e.get('op')
    kids = []

    def sub(k, label=None):
        one, tree = expr(e.get(k), ctx, depth + 1)
        kids.append(('  ' * (depth + 1) + label + ':') if label else None)
        kids.extend(tree)
        return one

    def tree(head, extra=()):
        return pad + head, [pad + head] + ['  ' * (depth + 1) + x for x in extra] + [k for k in kids if k]

    if op == 'text':
        s = e.get('is') or ''
        one = 'text %s' % ('‹a cookie value, %d chars›' % len(s) if ctx.mask else fixed(s))
        return one, [pad + one]
    if op in ('slot', 'given'):
        name = e.get('name')
        secret = name in ctx.secrets
        ctx.layer('caller', name)
        ex = '' if secret or e.get('or') is None else ', walked %s' % fixed(e.get('or'))
        one = '%s %s%s%s%s' % (op, name, ' (secret)' if secret else '', ', optional' if e.get('optional') else '', ex)
        return one, [pad + one]
    if op == 'cookie':
        ctx.layer('session', 'cookie ' + str(e.get('name')))
        one = 'cookie %s%s' % (e.get('name'), ', optional' if e.get('optional') else '')
        return one, [pad + one]
    if op == 'stored':
        ctx.layer('storage', '%s %s' % (e.get('area'), e.get('key')))
        one = 'stored %s %s' % (e.get('area'), e.get('key'))
        return one, [pad + one]
    if op == 'read':
        n = ctx.step_n.get(e.get('step'))
        ctx.layer('answer', '%s %s' % (e.get('step'), at_words(e.get('at'))))
        ctx.reads.append({'step': e.get('step'), 'n': n, 'what': at_words(e.get('at'))})
        one = 'read step %s%s, %s' % (e.get('step'), '' if n is None else ' (#%d)' % n, at_words(e.get('at')))
        return one, [pad + one]
    if op == 'pick':
        n = ctx.step_n.get(e.get('step'))
        ctx.layer('answer', '%s %s' % (e.get('step'), e.get('list')))
        ctx.reads.append({'step': e.get('step'), 'n': n, 'what': 'item of %s' % e.get('list')})
        fits = fits_words(e.get('fits'), ctx, depth + 1, kids)
        return tree('pick from step %s list %s the item where %s, take %s' % (e.get('step'), e.get('list'), fits, e.get('take')))
    if op == 'fresh':
        ctx.layer('clock', 'fresh ' + str(e.get('clock')))
        one = 'fresh %s id, read anew each call' % e.get('clock')
        return one, [pad + one]
    if op == 'stamp':
        ctx.layer('clock', 'stamp ' + str(e.get('form')))
        forms = ' '.join(re.findall(r'\{[a-z0-9_]+\}', e.get('form') or '')) or '?'
        one = 'stamp %s' % forms
        return one, [pad + one]
    if op == 'file':
        ctx.layer('caller', 'file ' + str(e.get('slot')))
        one = 'file %s %s' % (e.get('slot'), e.get('fact'))
        return one, [pad + one]
    if op == 'sent':
        w = sent_words(e.get('part'))
        ctx.sent.append(w)
        one = 'sent %s' % w
        return one, [pad + one]
    if op == 'nothing':
        one = 'nothing' + ((' after ' + str(e['after'])) if e.get('after') else '')
        return one, [pad + one]
    if op == 'join':
        parts = []
        for p in e.get('parts') or []:
            one, t = expr(p, ctx, depth + 1)
            parts.append(one)
            kids.extend(t)
        w = e.get('with') or ''
        line = 'join%s(%s)' % ((' with ' + fixed(w)) if w else '', ', '.join(parts[:5]) + (', … %d more' % (len(parts) - 5) if len(parts) > 5 else ''))
        return line, [pad + 'join%s' % ((' with ' + fixed(w)) if w else '')] + kids
    if op == 'slice':
        inner = sub('of')
        return 'slice(%s, %s+%s)' % (inner, e.get('from'), e.get('len')), tree('slice from %s, %s long, of' % (e.get('from'), e.get('len')))[1]
    if op == 'piece':
        inner = sub('of')
        return 'piece #%s split %s of %s' % (e.get('index'), fixed(e.get('split')), inner), tree('piece #%s, split on %s, of' % (e.get('index'), fixed(e.get('split'))))[1]
    if op in ('written', 'wrapped', 'unwrapped'):
        inner = sub('of')
        return '%s %s(%s)' % (op, e.get('how'), inner), tree('%s %s, of' % (op, e.get('how')))[1]
    if op == 'swap':
        was = e.get('was')
        within = sub('within', 'within') if isinstance(e.get('within'), dict) else fixed(e.get('within'))
        now = sub('now', 'now') if isinstance(e.get('now'), dict) else fixed(e.get('now'))
        inside = (' inside ' + str(e['inside'])) if e.get('inside') else ''
        return 'swap %s for %s in %s%s' % (fixed(was), now, within, inside), tree('swap the walked %s%s' % (fixed(was), inside))[1]
    if op in ('hash', 'hmac'):
        ctx.layer('script', '%s %s' % (op, e.get('algo')))
        key = sub('key', 'key') if op == 'hmac' else None
        of = sub('of', 'of')
        one = '%s(%s)' % (('hmac-%s' % e.get('algo')) if op == 'hmac' else e.get('algo'), of + ((', key ' + key) if key else ''))
        return one, tree('%s %s' % (op, e.get('algo')))[1]
    if op in ('program', 'program_reading'):
        ctx.layer('script', op)
        src = e.get('source') or ''
        ev = evidence_words(e.get('evidence'))
        ctx.programs.append({'op': op, 'bytes': len(src.encode()), 'evidence': ev, 'source': src})
        reads = []
        for feed in e.get('reads') or []:
            r = feed.get('read') or {}
            one, t = expr(feed.get('from'), ctx, depth + 2)
            reads.append('%s %s <- %s' % (r.get('of'), r.get('key') or '', one))
        head = '%s, %d bytes of source%s' % (op.replace('_', ' '), len(src.encode()), (' reading ' + '; '.join(reads)) if reads else '')
        return head, [pad + head] + ['  ' * (depth + 1) + 'evidence: ' + x for x in ev]
    if op == 'solve':
        ctx.layer('script', 'solve ' + str(e.get('algo')))
        before = sub('before', 'before')
        after = sub('after', 'after') if isinstance(e.get('after'), dict) else ''
        one = 'solve %s: least count with %s leading zeros over %s + count%s' % (e.get('algo'), e.get('zeros'), before, (' + ' + after) if after else '')
        return one, tree('solve %s, %s leading zero hex digits' % (e.get('algo'), e.get('zeros')))[1]
    if op == 'format':
        inner = sub('of')
        rd, wr = e.get('read') or {}, e.get('write') or {}
        one = 'format %s read as %s %s, written %s' % (inner, rd.get('as'), rd.get('form'), wr.get('form'))
        return one, tree('format: read as %s %s, write %s %s' % (rd.get('as'), rd.get('form'), wr.get('as'), wr.get('form')))[1]
    if op == 'lookup':
        ctx.layer('script', 'a table of %d rows' % len(e.get('rows') or []))
        rows = e.get('rows') or []
        cols = sorted({k for r in rows if isinstance(r, dict) for k in r})
        fits = fits_words(e.get('fits'), ctx, depth + 1, kids)
        one = 'lookup in a table of %d rows (%s) where %s, take %s' % (len(rows), ', '.join(cols), fits, e.get('take'))
        return one, tree(one)[1]
    # An op this page does not draw. Known to the source: drawn generically. Not known: drawn as unknown.
    nested = [(k, v) for k, v in e.items() if k != 'op' and isinstance(v, dict) and 'op' in v]
    for k, v in nested: sub(k, k)
    if op not in known_ops():
        ctx.unknown.append(str(op))
        ctx.layer('unknown', str(op))
        head = 'unknown op %s' % op
    else:
        head = '%s (%s)' % (op, ', '.join(k for k in e if k != 'op'))
    return head, tree(head, ['fields: ' + ', '.join(k for k in e if k != 'op')])[1]


def fits_words(f, ctx, depth, kids):
    f = f or {}
    if isinstance(f.get('is'), dict):
        one, t = expr(f['is'], ctx, depth)
        kids.extend(t)
    else: one = fixed(f.get('is'))
    return '%s %s %s' % (f.get('at'), f.get('when'), one)


# ------------------------------------------------------------------------------------------------ a route, from body
def sig(obj):
    return hashlib.sha1(json.dumps(obj, sort_keys=True, ensure_ascii=False).encode()).hexdigest()[:12]


def from_body(route, body):
    secrets = {s.get('name') for s in body.get('slots') or [] if s.get('secret')}
    steps_in = body.get('steps') or []
    step_n = {s.get('id'): i + 1 for i, s in enumerate(steps_in)}
    answer = body.get('answer') or {}
    # Sightings by step and place: each walk's `from` and shape.
    seen = {}
    for t in body.get('tests') or []:
        for w, sg in enumerate(t.get('sightings') or []):
            for s in sg.get('seen') or []:
                label, _ = place(s.get('at'))
                sh = s.get('shape') or {}
                seen.setdefault((t.get('step'), label), []).append({'walk': w + 1, 'from': s.get('from'), 'shape': '%s %s' % (sh.get('len'), sh.get('of'))})
    tests = {t.get('step'): t for t in body.get('tests') or []}
    steps = []
    for i, s in enumerate(steps_in):
        host, path = host_path(s.get('url'))
        holes = []
        for h in s.get('holes') or []:
            label, kind = place(h.get('at'))
            ways = []
            hole_ctx = None
            for w in h.get('ways') or []:
                ctx = Ctx(secrets, step_n, mask=kind == 'cookie')
                one, tree = expr(w.get('expr'), ctx)
                hole_ctx = hole_ctx or ctx
                ways.append({'rung': w.get('rung', 0), 'line': one.strip(), 'tree': '\n'.join(tree), 'layers': sorted({l for l, _ in ctx.layers}),
                             'unknown': ctx.unknown, 'programs': [{k: v for k, v in p.items() if k != 'source'} for p in ctx.programs],
                             '_sources': [p['source'] for p in ctx.programs]})
            first = hole_ctx or Ctx()
            sightings = seen.get((s.get('id'), label), [])
            pure_text = bool(ways) and ways[0]['line'].startswith('text ') and not first.layers and not first.sent
            layers = []
            for l, why in first.layers:
                if l not in [x['layer'] for x in layers]: layers.append({'layer': l, 'why': why})
            if ways and not layers and not pure_text and ways[0]['rung'] >= 3: layers.append({'layer': 'page', 'why': RUNGS.get(ways[0]['rung'], '')})
            browser_seen = bool(sightings) and all(x['from'] == 'browser' for x in sightings)
            fold = None
            if pure_text and browser_seen: fold = 'sightings'
            elif pure_text and browser_by_rule(label, kind): fold = 'rule'
            holes.append({'place': label, 'in': kind, 'ways': ways, 'layers': layers, 'sent': first.sent, 'reads': first.reads, 'open': bool(h.get('open')) or not ways,
                          'fixed': pure_text, 'fold': fold, 'over': bool(h.get('over')), 'sightings': sightings, 'rung': min((w['rung'] for w in ways), default=None), 'flags': []})
        t = tests.get(s.get('id')) or {}
        steps.append({'id': s.get('id'), 'n': i + 1, 'method': s.get('method'), 'host': host, 'path': path, 'page': bool(s.get('page')), 'writes': bool(s.get('writes')),
                      'on_load': bool(s.get('on_load')), 'sets_cookie': bool(s.get('sets_cookie')), 'answer': s.get('id') == answer.get('step'),
                      'script': host_path((s.get('script') or {}).get('origin'))[0] if s.get('script') else None, 'body': (s.get('body') or {}).get('kind') if isinstance(s.get('body'), dict) else None,
                      'over_scripts': len(t.get('over_scripts') or []), 'walks': len(t.get('sightings') or []), 'holes': holes})
    dec = answer.get('decode')
    plan = body.get('plan') or {}
    return {'by': 'body', 'steps': steps, 'slots': [{'name': s.get('name'), 'secret': bool(s.get('secret')),
                                                     'example': None if s.get('secret') or s.get('example') is None else fixed(s.get('example'))} for s in body.get('slots') or []],
            'answer': {'step': answer.get('step'), 'page': bool(answer.get('page')), 'decode': None if not dec else {'bytes': len((dec.get('source') or '').encode()), 'evidence': evidence_words(dec.get('evidence'))}},
            '_decode_source': (dec or {}).get('source'),
            'plan': {'goal': plan.get('goal'), 'page': ''.join(host_path(plan.get('page'))), 'asked': [{'slot': a.get('slot'), 'by': a.get('by')} for a in plan.get('asked') or []]} if plan else None}


# ------------------------------------------------------------------------------------------------ a route, from graph
def from_graph(route):
    g = route.get('graph') or {}
    steps_in = g.get('steps') or []
    by_exchange = {s.get('exchange'): i + 1 for i, s in enumerate(steps_in)}
    secrets = {f.get('name') for s in steps_in for f in s.get('fields') or [] if f.get('class') == 'input' and f.get('secret')}
    steps = []
    for i, s in enumerate(steps_in):
        host, path = host_path(s.get('url'))
        holes = []
        for f in s.get('fields') or []:
            label, kind = graph_place(f.get('loc'))
            cls = f.get('class') if isinstance(f.get('class'), str) else json.dumps(f.get('class'))[:40]
            layer, rung = CLASSES.get(cls, ('unknown', 0))
            reads, sent, layers, unknown, programs, sources = [], [], [], [], [], []
            if cls == 'input':
                secret = bool(f.get('secret'))
                line = 'input %s%s%s' % (f.get('name'), ' (secret)' if secret else '', '' if secret or f.get('default') is None else ', walked %s' % fixed(f.get('default')))
            elif cls == 'piece': line = 'piece of input %s, %s+%s' % (f.get('input'), f.get('from'), f.get('len'))
            elif cls == 'file': line = 'file %s %s' % (f.get('name'), f.get('of'))
            elif cls == 'constant':
                o = f.get('origin') or {}
                line = 'constant %s%s' % (cookie_value(f.get('value')) if kind == 'cookie' else fixed(f.get('value')), (', seen at exchange %s' % o.get('exchange')) if isinstance(o, dict) and o.get('exchange') is not None else '')
            elif cls == 'derived':
                o = f.get('origin') or {}
                n = by_exchange.get(o.get('exchange'))
                oh, op_ = host_path(o.get('url'))
                what = at_words(o.get('at'))
                reads.append({'step': o.get('exchange'), 'n': n, 'what': what})
                line = 'derived from %s, %s%s' % ('step #%d' % n if n else 'exchange %s (not a step of the route)' % o.get('exchange'), what, (' of %s%s' % (oh, op_)) if not n else '')
            elif cls == 'minted': line = 'minted %s, from the session' % f.get('name')
            elif cls == 'fresh': line = 'fresh %s id, read anew each call' % f.get('clock')
            elif cls == 'recipe':
                r = f.get('recipe') or {}
                parts = []
                for p in r.get('parts') or []:
                    w = '%s %s' % (p.get('part'), p.get('name') or p.get('key') or '')
                    if p.get('part') in ('header', 'query', 'cookie', 'body', 'path', 'method'): sent.append(w.strip())
                    parts.append(w.strip())
                line = 'recipe %s over %s, joined %s' % (r.get('algo'), ', '.join(parts), fixed(r.get('separator') or ''))
            elif cls == 'generated':
                src = f.get('program') or ''
                ev = evidence_words(f.get('evidence'))
                programs.append({'op': 'generated', 'bytes': len(src.encode()), 'evidence': ev})
                sources.append(src)
                line = 'generated program, %d bytes of source' % len(src.encode())
            elif cls == 'script': line = "script: the page's producer, run by the transport"
            elif cls == 'computed': line = "computed: only a browser makes it"
            elif cls == 'unconfirmed': line = 'unconfirmed: seen once, %s, sent as walked' % (cookie_value(f.get('value')) if kind == 'cookie' else fixed(f.get('value')))
            else:
                unknown.append('class ' + cls)
                line = 'unknown class %s' % cls
            if layer not in ('fixed', 'open'):
                why = {'derived': ('#%s %s' % (reads[0]['n'] or reads[0]['step'], reads[0]['what'])) if reads else cls, 'minted': 'cookie %s' % f.get('name') if kind == 'cookie' else 'minted %s' % f.get('name'),
                       'input': 'input %s' % f.get('name')}.get(cls, cls)
                layers.append({'layer': layer, 'why': why})
            pure = cls == 'constant'
            fold = None
            if pure and browser_by_rule(label, kind): fold = 'rule'
            elif pure and kind == 'path': fold = 'address'
            way = {'rung': rung, 'line': line, 'tree': line + ''.join('\n  evidence: ' + e for p in programs for e in p['evidence']), 'layers': [l['layer'] for l in layers], 'unknown': unknown,
                   'programs': programs, '_sources': sources, 'class': cls}
            holes.append({'place': label, 'in': kind, 'ways': [way], 'layers': layers, 'sent': sent, 'reads': reads, 'open': cls == 'unconfirmed', 'fixed': pure, 'fold': fold,
                          'over': False, 'sightings': [], 'rung': rung, 'class': cls, 'flags': []})
        steps.append({'id': s.get('exchange'), 'n': i + 1, 'method': s.get('method'), 'host': host, 'path': path, 'page': bool(s.get('needs_browser')), 'writes': False,
                      'on_load': bool(s.get('on_load')), 'sets_cookie': bool(s.get('sets_cookie')), 'answer': i == len(steps_in) - 1, 'script': None, 'body': None,
                      'over_scripts': 0, 'walks': 0, 'status': s.get('status'), 'holes': holes})
    return {'by': 'graph', 'steps': steps, 'slots': [{'name': i.get('name'), 'secret': i.get('name') in secrets, 'example': None if i.get('name') in secrets or i.get('default') is None else fixed(i.get('default'))}
                                                     for i in route.get('inputs') or [] if isinstance(i, dict)],
            'answer': {'step': len(steps_in), 'page': False, 'decode': None}, 'plan': None}


# ------------------------------------------------------------------------------------------------ flags
def floor_of(model):
    """The least rung the body can be filled at: the highest, over its holes, of each hole's cheapest way."""
    rungs = [h['rung'] for s in model['steps'] for h in s['holes'] if h['rung'] is not None]
    return max(rungs) if rungs else 0


def step_key(s):
    return (str(s.get('method')).upper(), s.get('host'), s.get('path'))


def flag(model, made, ceiling, graph=None):
    """Each flag is a rule read from the files. Returns {flag: count} and marks the holes and the route."""
    counts = {k: 0 for k, _, _ in FLAGS}
    route_flags = []
    gplaces = {}
    if graph:
        for gs in graph['steps']:
            for gh in gs['holes']: gplaces[(step_key(gs), gh['place'])] = gh
    for s in model['steps']:
        for h in s['holes']:
            if h['open']:
                h['flags'].append({'kind': 'open', 'why': 'no way: nothing the walks show makes it' if not h['ways'] else 'marked open: seen with no source, sent as walked'})
            if any(w['unknown'] for w in h['ways']):
                h['flags'].append({'kind': 'unknown', 'why': 'unknown: ' + ', '.join(sorted({u for w in h['ways'] for u in w['unknown']}))})
            if h['fixed'] and model['by'] == 'body':
                # A value the sightings call the browser's own is the browser's to write (a referer carries the page's
                # address, and so the caller's word): it moves, and is not frozen.
                shapes = {(x['from'], x['shape']) for x in h['sightings']}
                if len(shapes) > 1 and h['fold'] != 'sightings':
                    h['flags'].append({'kind': 'frozen', 'why': 'sent as fixed text, and its sightings moved between walks: ' + '; '.join('walk %d %s %s' % (x['walk'], x['from'], x['shape']) for x in h['sightings'])})
                g = gplaces.get((step_key(s), h['place']))
                if g and g.get('class') not in ('constant', 'unconfirmed', None) and g['layers']:
                    h['flags'].append({'kind': 'frozen', 'why': "sent as fixed text, and the classifier's graph of this route has it %s (%s)" % (g['class'], g['ways'][0]['line'])})
            for f in h['flags']: counts[f['kind']] += 1
    if made:
        r = made.get('rung')
        if made.get('browser'):
            counts['browser'] += 1
            route_flags.append({'kind': 'browser', 'why': 'the last call ran a browser'})
        if ceiling and ceiling.get('value') is not None and isinstance(r, int) and r > ceiling['value']:
            counts['ceiling'] += 1
            route_flags.append({'kind': 'ceiling', 'why': 'the last call reached rung %d; its row (%s) has ceiling %d' % (r, ceiling.get('row'), ceiling['value'])})
        fl = floor_of(model)
        if model['by'] == 'body' and isinstance(r, int) and r < fl:
            counts['under'] += 1
            route_flags.append({'kind': 'under', 'why': 'the last call logged rung %d; the body cannot be filled below rung %d' % (r, fl)})
    model['flags'] = route_flags
    model['counts'] = counts
    return counts


# ------------------------------------------------------------------------------------------------ homes
MATRIX_HOME = re.compile(r'^unbrowse-test-matrix-(.+)-(\d+)-(\d+)$')


def routes_dir(home):
    """(the home, its routes folder) for a home or a routes folder given."""
    home = os.path.abspath(os.path.expanduser(home))
    if os.path.isdir(os.path.join(home, 'routes')): return home, os.path.join(home, 'routes')
    return os.path.dirname(home), home


def route_files(rdir):
    try: return sorted(os.path.join(rdir, n) for n in os.listdir(rdir) if n.endswith('.json'))
    except OSError: return []


def stamp_of(paths):
    out = []
    for p in paths:
        try:
            st = os.stat(p)
            out.append((p, st.st_mtime_ns, st.st_size))
        except OSError: out.append((p, 0, 0))
    return out


def matrix_rows():
    """row id -> {ceiling, person, from}: the checkout's matrix.json first, then the other worktrees' (a row may have
    landed on a branch the matrix ran from)."""
    files = [os.path.join(TOP, 'unbrowse-node', 'app', 'src', 'primitives', 'matrix.json')]
    try:
        out = subprocess.run(['git', '-C', TOP, 'worktree', 'list', '--porcelain'], capture_output=True, text=True, timeout=10).stdout
        files += [os.path.join(l[9:], 'unbrowse-node', 'app', 'src', 'primitives', 'matrix.json') for l in out.splitlines() if l.startswith('worktree ')]
    except (OSError, subprocess.SubprocessError): pass
    rows = {}
    for f in files:
        try:
            with open(f) as fh: m = json.load(fh)
        except (OSError, ValueError): continue
        for r in m.get('rows') or []:
            if r.get('id') not in rows: rows[r['id']] = {'value': r.get('ceiling'), 'person': bool(r.get('person')), 'from': os.path.relpath(f, os.path.dirname(TOP)), 'row': r['id']}
    return rows


def matrix_homes(tmp=None):
    tmp = tmp or os.environ.get('TMPDIR') or '/tmp'
    out = []
    try: names = os.listdir(tmp)
    except OSError: return out
    for n in names:
        m = MATRIX_HOME.match(n)
        if m and os.path.isdir(os.path.join(tmp, n, 'routes')): out.append((os.path.join(tmp, n), m.group(1), int(m.group(2)), int(m.group(3))))
    return out


class Reader:
    """Reads homes into groups and caches each route file by (mtime, size)."""

    def __init__(self, homes=(), matrix=False, runs=None, log=None, tmp=None):
        self.homes, self.matrix, self.runs, self.log, self.tmp = list(homes), matrix, runs, log, tmp
        self.cache, self.made_cache, self.rows, self.lock = {}, {}, matrix_rows() if matrix else {}, threading.Lock()

    def groups(self):
        gs = []
        for h in self.homes:
            home, rdir = routes_dir(h)
            gs.append({'key': 'home:' + home, 'title': home.replace(os.path.expanduser('~'), '~'), 'kind': 'home', 'homes': [{'home': home, 'routes': rdir, 'label': os.path.basename(home), 'row': None}]})
        if self.matrix:
            runs = {}
            for home, row, pid, n in matrix_homes(self.tmp):
                runs.setdefault(pid, []).append({'home': home, 'routes': os.path.join(home, 'routes'), 'label': row, 'row': row, 'n': n})
            order = []
            for pid, hs in runs.items():
                newest = max((os.stat(h['routes']).st_mtime for h in hs), default=0)
                hs.sort(key=lambda h: h['n'])
                order.append((newest, pid, hs))
            order.sort(reverse=True)
            for newest, pid, hs in order[:self.runs] if self.runs else order:
                gs.append({'key': 'run:%d' % pid, 'title': 'matrix run %d, %s, %d row(s)' % (pid, time.strftime('%d %b %H:%M', time.localtime(newest)), len(hs)), 'kind': 'matrix', 'pid': pid,
                           'newest': newest, 'homes': hs})
        return gs

    def version(self, group):
        paths = []
        for h in group['homes']:
            paths += route_files(h['routes']) + [os.path.join(h['home'], 'made.jsonl')]
        return sig(stamp_of(paths))

    def made(self, home):
        p = os.path.join(home, 'made.jsonl')
        st = stamp_of([p])[0]
        hit = self.made_cache.get(p)
        if hit and hit[0] == st: return hit[1]
        last = {}
        try:
            with open(p, encoding='utf-8', errors='replace') as f:
                for line in f:
                    try: m = json.loads(line)
                    except ValueError: continue
                    if isinstance(m, dict) and m.get('route'): last[m['route']] = {k: m.get(k) for k in ('ok', 'rung', 'steps', 'browser', 'ms', 'at', 'model_requests')}
        except OSError: pass
        self.made_cache[p] = (st, last)
        return last

    def route(self, path, home, made, ceiling):
        st = stamp_of([path])[0]
        hit = self.cache.get(path)
        if hit and hit[0] == st and hit[1] == (json.dumps(made, sort_keys=True), json.dumps(ceiling, sort_keys=True)): return hit[2]
        try:
            with open(path, encoding='utf-8') as f: r = json.load(f)
        except (OSError, ValueError) as e:
            model = {'key': path, 'file': os.path.basename(path), 'error': 'cannot read: %s' % type(e).__name__, 'steps': [], 'counts': {}, 'flags': []}
            self.cache[path] = (st, None, model)
            return model
        graph = from_graph(r)
        body = r.get('body') if isinstance(r.get('body'), dict) else None
        model = from_body(r, body) if body else graph
        m = made.get(r.get('id'))
        flag(model, m, ceiling, graph if body else None)
        if body:
            flag(graph, None, None)
        model.update({'key': path, 'file': os.path.basename(path), 'home': home['label'], 'row': home.get('row'), 'id': r.get('id'), 'site': r.get('site'), 'what': r.get('what'),
                      'mtime': st[1] / 1e9, 'made': m, 'ceiling': ceiling, 'floor': floor_of(model), 'graph': graph if body else None})
        self.cache[path] = (st, (json.dumps(made, sort_keys=True), json.dumps(ceiling, sort_keys=True)), model)
        return model

    def read(self, group):
        with self.lock:
            out = []
            for h in group['homes']:
                made = self.made(h['home'])
                ceiling = self.rows.get(h['row']) if h.get('row') else None
                if h.get('row') and not ceiling: ceiling = {'value': None, 'row': h['row'], 'from': 'no matrix.json read names this row'}
                for p in route_files(h['routes']): out.append(self.route(p, h, made, ceiling))
            return out

    def source(self, key, step, hole, way, n=0):
        """A program's source, for the live page only."""
        with self.lock:
            hit = self.cache.get(key)
        if not hit: return None
        model = hit[2]
        if step == 'decode': return model.get('_decode_source')
        try: return model['steps'][int(step)]['holes'][int(hole)]['ways'][int(way)]['_sources'][int(n)]
        except (IndexError, KeyError, ValueError, TypeError): return None

    def pick(self):
        if not self.log: return None
        out = []
        for l in G.read(self.log):
            out.append({'walk': l.get('walk'), 'goal': l.get('goal'), 'site': l.get('site'), 'findings': [f for f, _ in G.findings(l)], 'text': G.text(l)})
        return out

    def state(self, group_key=None, all_groups=False, with_source=False):
        gs = self.groups()
        chosen = gs if all_groups else [g for g in gs if g['key'] == group_key][:1] or gs[:1]
        out = {'now': time.time(), 'layers': LAYERS, 'rungs': RUNGS, 'flags': FLAGS, 'rule': BROWSER_RULE, 'known_ops': sorted(known_ops()),
               'groups': [{k: v for k, v in g.items() if k != 'homes'} | {'homes': len(g['homes']), 'version': self.version(g)} for g in gs], 'routes': {}, 'pick': self.pick(), 'with_source': with_source}
        for g in chosen: out['routes'][g['key']] = public(self.read(g), with_source)
        return out


def public(routes, with_source=False):
    """The model with every private field taken out (`_sources`, `_decode_source`), unless sources are asked for."""
    def clean(o):
        if isinstance(o, dict):
            return {k: clean(v) for k, v in o.items() if not k.startswith('_') or (with_source and k in ('_sources', '_decode_source'))}
        if isinstance(o, list): return [clean(v) for v in o]
        return o
    return clean(routes)


# ------------------------------------------------------------------------------------------------ the page
def page(state=None, live=True):
    with open(os.path.join(HERE, 'wiring.html'), encoding='utf-8') as f: tpl = f.read()
    data = json.dumps(state, ensure_ascii=False).replace('</', '<\\/') if state is not None else 'null'
    return tpl.replace('/*STATE*/null', data).replace('/*LIVE*/false', 'true' if live else 'false')


class Handler(http.server.BaseHTTPRequestHandler):
    reader = None

    def log_message(self, *a): pass

    def send(self, code, body, kind='application/json'):
        b = body.encode('utf-8')
        self.send_response(code)
        self.send_header('content-type', kind + '; charset=utf-8')
        self.send_header('cache-control', 'no-store')
        self.send_header('content-length', str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def do_GET(self):
        if self.client_address[0] not in ('127.0.0.1', '::1'): return self.send(403, 'local only', 'text/plain')
        u = U.urlsplit(self.path)
        q = dict(U.parse_qsl(u.query))
        try:
            if u.path == '/': return self.send(200, page(None, True), 'text/html')
            if u.path == '/state': return self.send(200, json.dumps(self.reader.state(q.get('group')), ensure_ascii=False))
            if u.path == '/version':
                return self.send(200, json.dumps({g['key']: self.reader.version(g) for g in self.reader.groups()}))
            if u.path == '/source':
                s = self.reader.source(q.get('route'), q.get('step'), q.get('hole'), q.get('way'), q.get('n', 0))
                return self.send(200 if s is not None else 404, s or 'no such program', 'text/plain')
        except Exception as e:  # a file that breaks the reader is said, never a dead page
            return self.send(500, json.dumps({'error': '%s: %s' % (type(e).__name__, e)}))
        self.send(404, 'not found', 'text/plain')


def stdout_path():
    """Where stdout goes, when it is a file (so `render > page.html` is held to the same rule as --out)."""
    try:
        import stat
        if not stat.S_ISREG(os.fstat(1).st_mode): return None
        if os.path.exists('/proc/self/fd/1'): return os.path.realpath('/proc/self/fd/1')
        import fcntl
        return os.fsdecode(fcntl.fcntl(1, getattr(fcntl, 'F_GETPATH', 50), b'\0' * 1024).rstrip(b'\0'))
    except (OSError, ValueError, ImportError): return None


def repo_of(path):
    probe = os.path.dirname(os.path.realpath(path))
    while probe != os.path.dirname(probe):
        if os.path.exists(os.path.join(probe, '.git')): return probe
        probe = os.path.dirname(probe)
    return None


def main(argv=None):
    ap = argparse.ArgumentParser(prog='wiring.py', description=__doc__.split('\n\n')[0])
    ap.add_argument('what', choices=('serve', 'render', 'state'))
    ap.add_argument('--home', action='append', default=[], help='a node home or its routes folder (repeat for more)')
    ap.add_argument('--matrix', action='store_true', help="also every matrix scratch home under $TMPDIR, a group per run")
    ap.add_argument('--runs', type=int, default=None, help='only the newest N matrix runs (render: default 3)')
    ap.add_argument('--log', help="a node's log (SIGN_DEBUG=1): the pick, as xray_log reads it")
    ap.add_argument('--port', type=int, default=7317)
    ap.add_argument('--out', help='render: the file to write (default stdout). Never inside a repository: a route names its site.')
    ap.add_argument('--source', action='store_true', help="render: write programs' source into the snapshot (collapsed)")
    a = ap.parse_args(argv)
    if not a.home and not a.matrix:
        env = os.environ.get('UNBROWSE_ROUTES')
        a.home = [env] if env else ([os.path.expanduser('~/.unbrowse')] if os.path.isdir(os.path.expanduser('~/.unbrowse/routes')) else [])
        if not a.home:
            print('name a home (--home DIR) or --matrix', file=sys.stderr)
            return 2
    runs = a.runs if a.runs is not None else (3 if a.what == 'render' else None)
    reader = Reader(a.home, a.matrix, runs, a.log)
    if a.what == 'state':
        print(json.dumps(reader.state(all_groups=True), ensure_ascii=False, indent=1))
        return 0
    if a.what == 'render':
        target = a.out or stdout_path()
        if target and repo_of(target):
            print('refusing to write into a repository (%s): a route names its site. Write the page outside one.' % repo_of(target), file=sys.stderr)
            return 2
        text = page(reader.state(all_groups=True, with_source=a.source), live=False)
        if a.out:
            with open(a.out, 'w', encoding='utf-8') as f: f.write(text)
            print(os.path.realpath(a.out))
        else: sys.stdout.write(text)
        return 0
    Handler.reader = reader
    for port in (a.port, 0):
        try:
            srv = http.server.ThreadingHTTPServer(('127.0.0.1', port), Handler)
            break
        except OSError:
            continue
    print('http://127.0.0.1:%d/' % srv.server_address[1], flush=True)
    try: srv.serve_forever()
    except KeyboardInterrupt: pass
    return 0


if __name__ == '__main__':
    sys.exit(main())
