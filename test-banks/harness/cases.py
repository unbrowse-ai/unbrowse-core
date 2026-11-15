#!/usr/bin/env python3
"""The fixed cases, read from the three places they are kept and written once into `cases.json`, which is what a run
copies and is scored against:

  matrix:<row>   unbrowse-node/app/src/primitives/matrix.json: the loopback fixture site, which checks every value it
                 is sent (primitives.rs `Ran::passes`); its values are the row's walked, called and third
  bank:<site>    test-banks/popular-sites/search-cases.json: a public search page, three values and the bank's word
                 nobody searches for
  user:<goal>    test-banks/user-goals/goals.json: one ask a person makes, read by the reviewer; `after` is the
                 register goal a signed-in goal's login comes from

  cases.py --write    rewrites cases.json from the sources (a run made before keeps its own copy)
  cases.py --check    exits 1 when cases.json and the sources disagree (test_cases.py runs it)

Budgets are per step. `calls` counts what the step asked of a site: the node's calls (made.jsonl lines) and its page
loads (activity.jsonl `Walked` lines); for a user goal, the agent's tool calls. `wall_s` is the step's wall time,
`usd` its model cost.
"""
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, '..', '..'))
MATRIX = os.path.join(REPO, 'unbrowse-node', 'app', 'src', 'primitives', 'matrix.json')
BANK = os.path.join(REPO, 'test-banks', 'popular-sites', 'search-cases.json')
GOALS = os.path.join(REPO, 'test-banks', 'user-goals', 'goals.json')
OUT = os.path.join(HERE, 'cases.json')

NONSENSE = 'zqxvkjwpf'  # the bank's word nobody searches for
NOTHING = ['answered_empty', 'no_route', 'gone', 'refused']
BUDGET = {
    'matrix': {'calls': 40, 'wall_s': 420, 'usd': 0},
    'bank': {'calls': 60, 'wall_s': 300, 'usd': 0},
    'user': {'calls': 80, 'wall_s': 900, 'usd': 1.5},
}
# Sites the owner has not yet said may be used for sign-ups (14 November 2026): their register goals, and the
# signed-in goals after them, are held until he does.
HELD_SIGNUPS = {'news.ycombinator.com', 'openlibrary.org'}


def build():
    cases = []
    for r in json.load(open(MATRIX))['rows']:
        cases.append({
            'id': 'matrix:' + r['id'], 'kind': 'matrix', 'row': r['id'], 'family': r['family'], 'site': 'the fixture site',
            'what': r['what'], 'ceiling': r['ceiling'], 'person': r['person'],
            'values': {'first': r.get('walked', 'kettle'), 'second': r.get('called', 'teapot'), 'nonsense': None,
                       'third': r.get('third', 'saucepan')},
            'right': 'the fixture site checks every value it is sent; the answer holds the value\'s own records ("<value> two"), '
                     'no browser ran, the rung is at or under the ceiling (primitives.rs Ran::passes)'
                     + ('; a person row is right when the node keeps nothing and asks for hands' if r['person'] else ''),
            'expect': {'row': ['needs_hands', 'needs_person', 'challenge'] if r['person'] else ['answered'], 'recorded': ['no_recording']},
            'budget': BUDGET['matrix'],
        })
    for c in json.load(open(BANK))['cases']:
        v = c['values']
        cases.append({
            'id': 'bank:' + c['site'], 'kind': 'bank', 'site': c['site'], 'goal': c['goal'], 'url': c['url'], 'space': c.get('space'), 'ceiling': None,
            'values': {'first': v[0], 'second': v[1], 'nonsense': NONSENSE, 'third': v[2]},
            'right': 'the answer lists what the goal asks for, for the value asked; the second and third answers differ from the '
                     'first; the nonsense value finds nothing. The harness checks the last two; the agent reads the first and '
                     'says so with `harness judge`',
            'expect': {'first': ['answered'], 'second': ['answered'], 'nonsense': NOTHING, 'third': ['answered'], 'recorded': ['answered']},
            'budget': BUDGET['bank'],
        })
    for g in json.load(open(GOALS))['goals']:
        held = g['site'] in HELD_SIGNUPS and g['kind'] in ('register', 'signed-in')
        cases.append({
            'id': 'user:' + g['id'], 'kind': 'user', 'goal_kind': g['kind'], 'site': g['site'], 'ceiling': None,
            'values': None, 'values_note': 'a person\'s ask, said once in their words: no second or nonsense value',
            'right': g['done'], 'expect': {'goal': ['answered'], 'recorded': ['no_recording']}, 'budget': BUDGET['user'],
            'after': ['user:' + g['after']] if g.get('after') else [],
            'hold': 'the owner has not said sign-ups on %s may be used' % g['site'] if held else None,
        })
    return {'about': __doc__.split('\n\n')[0], 'sources': {'matrix': os.path.relpath(MATRIX, REPO), 'bank': os.path.relpath(BANK, REPO),
                                                          'user': os.path.relpath(GOALS, REPO)}, 'cases': cases}


def load():
    """The cases a run chooses from: `cases.json`, or the file `HARNESS_CASES` names (a test's own cases, such as a
    held goal when no kept goal is held)."""
    return json.load(open(os.environ.get('HARNESS_CASES') or OUT))


def steps_of(case, mode):
    """A case's keyed steps, in order. Live: a bank page is asked its first value, then its second, the nonsense word
    and its third (each warm on the home the one before left); a matrix row is one step (the test learns and calls
    inside); a user goal is one step. Recorded: one step a case, over the kept walks."""
    after = [a + '/goal' for a in case.get('after') or []]
    if mode == 'recorded':
        return [{'key': case['id'] + '/recorded', 'case': case['id'], 'kind': case['kind'], 'value': 'recorded', 'after': []}]
    if case['kind'] == 'matrix':
        return [{'key': case['id'] + '/row', 'case': case['id'], 'kind': 'matrix', 'value': 'row', 'after': []}]
    if case['kind'] == 'user':
        return [{'key': case['id'] + '/goal', 'case': case['id'], 'kind': 'user', 'value': 'goal', 'after': after, 'hold': case.get('hold')}]
    out, prev = [], None
    for v in ('first', 'second', 'nonsense', 'third'):
        k = case['id'] + '/' + v
        out.append({'key': k, 'case': case['id'], 'kind': 'bank', 'value': v, 'after': [], 'follows': [prev] if prev else []})
        prev = k
    return out


def plan(cases, mode):
    """Every chosen case's steps, a case's `after` cases first."""
    by = {c['id']: c for c in cases}
    order, seen = [], set()

    def visit(c):
        if c['id'] in seen:
            return
        seen.add(c['id'])
        for a in c.get('after') or []:
            if a in by:
                visit(by[a])
        order.append(c)
    for c in cases:
        visit(c)
    return [s for c in order for s in steps_of(c, mode)]


def select(all_cases, spec):
    """`matrix:plain,bank:pypi.org`, a kind (`matrix`), or `all`. A case named that is not there is an error."""
    if spec in (None, '', 'all'):
        return list(all_cases)
    out = []
    for part in spec.split(','):
        part = part.strip()
        hit = [c for c in all_cases if c['id'] == part or c['kind'] == part]
        if not hit:
            raise SystemExit('no case %s' % part)
        out += [c for c in hit if c not in out]
    # A chosen case's `after` cases come with it.
    for c in list(out):
        for a in c.get('after') or []:
            dep = next((d for d in all_cases if d['id'] == a), None)
            if dep and dep not in out:
                out.insert(out.index(c), dep)
    return out


if __name__ == '__main__':
    built = build()
    if '--write' in sys.argv:
        with open(OUT, 'w') as f:
            json.dump(built, f, indent=1, ensure_ascii=False)
            f.write('\n')
        print('%d cases written to %s' % (len(built['cases']), os.path.relpath(OUT, REPO)))
    elif '--check' in sys.argv:
        same = os.path.exists(OUT) and load() == json.loads(json.dumps(built))
        print('cases.json agrees with its sources' if same else 'cases.json differs from its sources: run cases.py --write')
        sys.exit(0 if same else 1)
    else:
        print(__doc__)
