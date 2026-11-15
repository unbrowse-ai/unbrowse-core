"""The goals an engine diff is worth re-running, and why: everything else is replayed recorded. A full run stays the
rule before a merge (README.md).

  1. The diff's changed lines (`git diff -U0 A..B -- unbrowse-node`) are mapped to the functions that hold them, on each
     side, by the x-ray's own reading of the source (scripts/xray/engine-map.py).
  2. The kinds those functions write or branch on (`Class::`, `Expr::`, `Kind::`, `Held`) are the diff's kinds.
  3. A case is affected by kind when a route its last run kept has a hole of one of those kinds (the x-ray's hole kinds,
     read from the route files the run kept).
  4. A case is affected by its call when a changed function is reached from the call of a route (`run.rs::call`), and by
     its pick when one is reached from the learn's pick: those touch every route, so every case is listed.
  5. A changed function not reached from the roots, whose callers climb to one the map resolves no caller of (a method
     or an entry point: `engine-map.py` reads calls by plain name, so `client.send(..)` is not seen), has a reach
     nobody knows: every case counts, and the line says so. Measured on this tree: 850 of 4,000 functions have no
     resolved caller, and 2,864 of the 2,871 functions outside the roots' reach climb to one. So an engine change
     lists every case unless the map resolves its callers; the kinds still say which cases to read first.
  6. A matrix row is affected when the matrix's runner or fixture site changes (primitives.rs).
  7. A user goal is affected when the tools' text changes (`agent-api.json`, the MCP server): the agent reads it.

Cost: two reads of the engine's source (one a side, O(source)), one pass over the diff, one over the run's routes.
"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile

import run as R

HERE = os.path.dirname(os.path.abspath(__file__))
XRAY = os.path.join(R.REPO, 'scripts', 'xray')
# The engine's two seams every route passes through: what calls a kept route, and what picks one from a walk. Named
# here, once, as the harness's reading of the engine; a root the source no longer has is said, and then every case
# counts as affected.
CALL_ROOTS = ['app/src/run.rs::call']
PICK_ROOTS = ['app/src/learn.rs::pick_and_keep', 'crates/learn/src/lab/compile.rs::learn']
# The matrix's own runner and fixture site: a change there is a change to how every matrix row is run.
MATRIX_FILES = ('app/src/primitives.rs',)
TOOL_TEXT = ('unbrowse-node/agent-api.json', 'unbrowse-node/app/src/api/mcp.rs', 'unbrowse-node/app/src/api.rs')
HUNK = re.compile(r'^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@')


def git(*args):
    return subprocess.run(['git', '-C', R.REPO] + list(args), capture_output=True, text=True, check=True).stdout


def changed_lines(a, b):
    """{file under unbrowse-node/: (lines changed in A, lines changed in B)} and the other files changed."""
    out, other, cur = {}, [], None
    for l in git('diff', '-U0', '%s..%s' % (a, b), '--').splitlines():
        if l.startswith('diff --git'):
            cur = None
            path = l.split(' b/', 1)[1]
            if path.startswith('unbrowse-node/') and path.endswith('.rs') and '/tests/' not in path:
                cur = path[len('unbrowse-node/'):]
                out.setdefault(cur, (set(), set()))
            else:
                other.append(path)
        elif cur and l.startswith('@@'):
            m = HUNK.match(l)
            sa, na, sb, nb = int(m.group(1)), int(m.group(2) or 1), int(m.group(3)), int(m.group(4) or 1)
            out[cur][0].update(range(sa, sa + max(na, 1)))
            out[cur][1].update(range(sb, sb + max(nb, 1)))
    return out, other


def engine_map(ref):
    tmp = tempfile.mkdtemp(prefix='uh-map-')
    try:
        arch = subprocess.run(['git', '-C', R.REPO, 'archive', ref, 'unbrowse-node/crates', 'unbrowse-node/app/src'], capture_output=True, check=True).stdout
        subprocess.run(['tar', '-x', '-C', tmp], input=arch, check=True)
        m = subprocess.run([sys.executable, os.path.join(XRAY, 'engine-map.py'), 'side=' + tmp], capture_output=True, text=True, check=True).stdout
        return json.loads(m)['side']
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


def fns_on(m, lines_by_file, side):
    """The functions of map `m` whose lines hold a changed line of that side: one pass over the functions."""
    hit = []
    for name, f in m['fns'].items():
        lines = lines_by_file.get(f['file'])
        if not lines:
            continue
        span = lines[side]
        if any(f['line'] <= n < f['line'] + max(f.get('lines') or 1, 1) for n in span):
            hit.append(name)
    return hit


def reach(m, roots):
    """Every function reached from `roots`, by the map's callers read backwards: O(functions + calls)."""
    callees = {}
    for name, f in m['fns'].items():
        for c in f.get('callers') or []:
            callees.setdefault(c, []).append(name)
    seen, todo = set(roots), [r for r in roots if r in m['fns']]
    while todo:
        n = todo.pop()
        for c in callees.get(n, []):
            if c not in seen:
                seen.add(c)
                todo.append(c)
    return seen


def climbs_to_unknown(m, name):
    """Whether climbing a function's callers reaches one the map resolves no caller of, other than a root: a method or
    an entry point, read by plain name it is not seen called. Its reach is then not known. A function the map does
    not hold on this side climbs nowhere."""
    fns = m['fns']
    if name not in fns:
        return False
    seen, stack = set(), [name]
    while stack:
        x = stack.pop()
        if x in seen:
            continue
        seen.add(x)
        cs = (fns.get(x) or {}).get('callers') or []
        if not cs and x not in CALL_ROOTS + PICK_ROOTS:
            return True
        stack += [c for c in cs if c in fns]
    return False


def call_hit_all(ma, mb):
    """Every function reached from the roots on either side (memoised per pair of maps)."""
    key = (id(ma), id(mb))
    if key not in _REACHED:
        _REACHED[key] = reach(ma, CALL_ROOTS + PICK_ROOTS) | reach(mb, CALL_ROOTS + PICK_ROOTS)
    return _REACHED[key]


_REACHED = {}


def kinds_of_run(run):
    """{case: set of hole kinds} of the routes each case's steps kept, read with the x-ray's own reader."""
    sys.path.insert(0, XRAY)
    import wiring
    out = {}
    for s in run.plan():
        home = os.path.join(run.step_dir(s['key']), 'after', 'home', 'node')
        if not os.path.isdir(os.path.join(home, 'routes')):
            continue
        rd = wiring.Reader([home])
        ks = out.setdefault(s['case'], set())
        for g in rd.groups():
            for r in rd.read(g):
                for st in r.get('steps') or []:
                    for h in st.get('holes') or []:
                        ks.update(h.get('kinds') or [])
    return out


def affected(rng, run_ref=None):
    a, _, b = rng.partition('..')
    b = b or 'HEAD'
    lines, other = changed_lines(a, b)
    ref = run_ref or R.latest_run()
    run = R.open_run(ref) if ref else None
    out = {'range': '%s..%s' % (a, b), 'run': run.id if run else None, 'rule': 'a full run before a merge; this list is for a candidate'}
    tools = sorted(p for p in other if p in TOOL_TEXT) + sorted('unbrowse-node/' + p for p in lines if 'unbrowse-node/' + p in TOOL_TEXT)
    changed, kinds, missing, unresolved = set(), set(), [], []
    call_hit, pick_hit = [], []
    if lines:
        ma, mb = engine_map(a), engine_map(b)
        for m, side in ((ma, 0), (mb, 1)):
            for f in fns_on(m, lines, side):
                changed.add(f)
                kinds.update(m['fns'][f].get('writes') or [])
                kinds.update(m['fns'][f].get('reads') or [])
        missing = [r for r in CALL_ROOTS + PICK_ROOTS if r not in mb['fns']]
        # A function the map resolves no caller of (a method: `engine-map.py` reads calls by plain name, so
        # `client.send(..)` is not seen) has a reach nobody knows. Not knowing is not "nothing": every case counts.
        unresolved = sorted(f for f in changed if f not in call_hit_all(ma, mb) and (climbs_to_unknown(mb, f) or climbs_to_unknown(ma, f)))
        call_reach, pick_reach = reach(mb, CALL_ROOTS) | reach(ma, CALL_ROOTS), reach(mb, PICK_ROOTS) | reach(ma, PICK_ROOTS)
        call_hit = sorted(changed & call_reach)
        pick_hit = sorted(changed & pick_reach)
        out['reach'] = {'call': len(reach(mb, CALL_ROOTS)), 'pick': len(reach(mb, PICK_ROOTS)), 'functions': len(mb['fns'])}
    out.update({'changed_functions': sorted(changed)[:60], 'changed_count': len(changed), 'kinds': sorted(kinds),
                'touches_call': call_hit[:20], 'touches_pick': pick_hit[:20], 'tool_text': tools, 'roots_missing': missing,
                'reach_unknown': unresolved[:20]})
    if run is None:
        out['affected'] = []
        out['why'] = 'no run to read kept routes from: name one with --run'
        return out
    case_kinds = kinds_of_run(run)
    rows, rest = [], []
    for cid, case in run.meta['cases'].items():
        why = []
        k = sorted(case_kinds.get(cid, set()) & kinds)
        if k:
            why.append('its kept routes hold %s' % ', '.join(k))
        if call_hit and cid in case_kinds:
            why.append('the call of a kept route reaches %s' % ', '.join(call_hit[:3]))
        if pick_hit:
            why.append('the pick reaches %s' % ', '.join(pick_hit[:3]))
        if unresolved:
            why.append('the reach of %s is not known (its callers climb to one the map does not resolve): every case counts' % ', '.join(unresolved[:3]))
        if missing:
            why.append('the engine no longer has %s: every case counts' % ', '.join(missing))
        if case['kind'] == 'matrix' and any(f.split('::')[0] in MATRIX_FILES for f in changed):
            why.append("the matrix's runner changed (%s)" % ', '.join(f for f in sorted(changed) if f.split('::')[0] in MATRIX_FILES)[:200])
        if tools and case['kind'] == 'user':
            why.append('the tools\' text changed (%s)' % ', '.join(tools))
        (rows if why else rest).append({'case': cid, 'why': why} if why else cid)
    out['affected'] = rows
    out['recorded'] = rest
    return out
