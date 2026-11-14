"""The closed set of outcomes a step can have, the exit code each maps to, and how each is read from what the node, the
matrix's table or the lab's recording already said. Nothing here guesses: where the engine's words do not tell two
outcomes apart the step says `untold` and names the gap (gaps.md) in `gap`.

A step prints exactly one JSON line: {"outcome": ..., "key": ..., evidence...}. The agent reads that line, never a log.
"""
import hashlib
import json
import re

# outcome -> (exit code, what it means). Exit 0 is "the site answered"; every other code is one outcome.
OUTCOMES = {
    'answered':        (0, 'the call answered, and the answer holds something'),
    'answered_empty':  (10, 'the call answered ok and the answer holds nothing (right for a nonsense value)'),
    'answered_wrong':  (11, 'the call answered, and a property of the walk says it is not the answer'),
    'refused':         (12, 'the site, or the node for the site, refused: a door, a page that is not there, an address never walked'),
    'needs_person':    (13, 'the node handed the page to hands: a wall, a sign-in or a challenge someone on the page may pass'),
    'no_route_kept':   (14, 'the learn kept no route: loading the page sends no call that answers'),
    'call_failed':     (15, 'a route was kept and its call failed for a reason the node named'),
    'timed_out':       (16, 'the node said its own work timed out'),
    'node_failed':     (17, 'the node, or the binary running the step, did not start or died'),
    'budget_spent':    (18, "the goal's cap on calls, wall time or model cost was reached; the step was stopped"),
    'no_recording':    (19, 'recorded mode, and no kept walk stands in for this step: a recorded miss, not a guess'),
    'untold':          (20, "the engine's words do not say which outcome this is (see `gap`)"),
    'machine_busy':    (21, 'the step did not start: the machine is loaded, or another run drives browsers on it; it stays unfinished'),
}
# Outcomes that leave a step unfinished: `resume` runs it again.
UNFINISHED = ('machine_busy',)
# Not an outcome: a step that was stopped by a signal has none, stays unfinished, and `resume` runs it again.
INTERRUPTED_EXIT = 30


def code(outcome):
    return OUTCOMES[outcome][0]


def line(outcome, **evidence):
    assert outcome in OUTCOMES, outcome
    out = {'outcome': outcome}
    out.update({k: v for k, v in evidence.items() if v is not None})
    return out


def data_hash(data):
    """A stable fingerprint of an answer's data, so two values can be compared without keeping either."""
    if data is None:
        return None
    return hashlib.sha256(json.dumps(data, sort_keys=True, ensure_ascii=False).encode()).hexdigest()[:16]


def is_empty(data):
    """The answer holds nothing: no value, an empty container, or containers of nothing all the way down."""
    if data is None or data == '' or data == [] or data == {}:
        return True
    if isinstance(data, list):
        return all(is_empty(d) for d in data)
    if isinstance(data, dict):
        return all(is_empty(v) for v in data.values())
    return False


# The node's own words, read where it says them. Each pattern is a sentence the engine writes (cited), not a site's.
NEEDS_HANDS = 'loading the page sends no call that answers the goal'          # learn.rs NEEDS_HANDS
TIMEOUT = re.compile(r'\btimed? ?out\b|\btimeout\b', re.I)                     # the transport's and the walk's timeouts
DOOR = re.compile(r"met the site's door|the site's door|answered (403|429|503)\b", re.I)  # client.rs / learn.rs door words


def from_do(status, reply, *, first_hash=None, value_key=None):
    """The outcome of one `/v1/do` ask, from the HTTP status and the node's reply. `first_hash` is the first value's
    answer fingerprint: a later value whose answer is the same did not change with the value (the property CLAUDE.md
    names: a second value changes the answer, a nonsense value finds nothing)."""
    reply = reply if isinstance(reply, dict) else {}
    err = reply.get('error') if isinstance(reply.get('error'), str) else None
    if status == 0:
        return 'node_failed', {'why': err or 'no answer from the node'}
    if status in (400, 502):  # api/goal.rs: Unwalkable -> 400, Gone -> 502
        return 'refused', {'why': err}
    if status != 200:
        return 'untold', {'why': err, 'http': status, 'gap': 'G1'}
    how = reply.get('how')
    route = reply.get('route') or {}
    ev = {'how': how, 'route': route.get('id'), 'picked_by': reply.get('picked_by')}
    if reply.get('route_failed') is not None:
        ev['route_failed'] = str(reply.get('route_failed'))[:300]
    if how == 'browse':
        why = reply.get('why') or ''
        ev['why'] = why[:300]
        if NEEDS_HANDS in why:
            return 'no_route_kept', ev
        if TIMEOUT.search(why):
            # A walk that met a challenge and stopped waiting is said as a timeout too: gaps.md G2.
            ev['gap'] = 'G2'
            return 'untold', ev
        # Unlearned::Hands carries a wall, a sign-in and a challenge in one string: gaps.md G3.
        ev['gap'] = 'G3'
        return 'needs_person', ev
    if how not in ('learned', 'called', 'network'):
        return 'untold', dict(ev, gap='G1')
    result = reply.get('result') or {}
    ev.update({'ok': result.get('ok'), 'call_ms': result.get('ms'), 'browser': result.get('browser'),
               'fell_back': result.get('fell_back') or None})
    if not result.get('ok'):
        e = result.get('error') or ''
        ev['why'] = e[:300]
        if TIMEOUT.search(e):
            ev['gap'] = 'G2'
            return 'timed_out', ev
        if DOOR.search(e):
            return 'refused', ev
        return 'call_failed', ev
    data = result.get('data')
    h = data_hash(data)
    ev['answer'] = h
    if is_empty(data):
        return 'answered_empty', ev
    if first_hash and value_key not in (None, 'first') and h == first_hash:
        ev['why'] = 'the answer is the first value\'s answer: it did not change with the value'
        return 'answered_wrong', ev
    return 'answered', ev


def from_matrix(row_line, person=False):
    """The outcome of one matrix row, from its line of MATRIX_TABLE (primitives.rs one_row). The fixture site checks
    every value it is sent, so its verdict is the site's own; the words after `fail:` are primitives.rs's."""
    v = row_line.get('verdict') or ''
    # 271acc3e: both arms' lines say the time of the three asks, the page loads (`walks`), the requests sent and how
    # many were the node's own (`sent`, `sent_harness`, `own_n`), and the calls made (`made`).
    ev = {k: row_line.get(k) for k in ('rung', 'browser', 'made_steps', 'arm', 'walks', 'own', 'third', 'error', 'ms_first',
                                       'ms_second', 'ms_third', 'sent', 'sent_harness', 'own_n', 'made')}
    ev['ceiling'] = row_line.get('ceiling')
    ev['verdict'] = v[:300]
    if person:
        # A person row passes when the node kept nothing and asked for hands (run_row).
        return ('needs_person' if v == 'pass' else 'answered_wrong' if 'kept a route' in v else 'untold'), ev
    if v == 'pass':
        return 'answered', ev
    why = v[len('fail: '):] if v.startswith('fail: ') else v
    if why.startswith('not learned:'):
        return ('no_route_kept' if NEEDS_HANDS in why else 'needs_person'), dict(ev, gap=None if NEEDS_HANDS in why else 'G3')
    if 'takes no input for the value' in why:
        return 'answered_wrong', dict(ev, why='the route kept does not take the value')
    if why.startswith('the call failed'):
        return ('timed_out' if TIMEOUT.search(why) else 'call_failed'), ev
    if 'says nothing of' in why or 'holds none of its records' in why:
        return 'answered_wrong', ev
    # The answer was right; what failed is how it came (a browser, a rung above the ceiling, an own ask): the
    # score reads those from the evidence, the outcome is the answer's.
    if why.startswith(('a browser ran', 'the call reached rung')) or 'walks were made' in why or 'called the site on its own' in why:
        return 'answered', ev
    if why.startswith('the third value:'):
        return from_matrix(dict(row_line, verdict='fail: ' + why[len('the third value: '):]))
    if why.startswith('the confirming browse'):
        return ('answered_wrong' if 'differ' in why else 'call_failed'), ev
    return 'untold', dict(ev, gap='G4')


# The lab's line for one site (lab/corpus.rs a_route_the_learner_writes_from_two_walks_is_called_against_each_walks_recording).
# A site's line may follow the test's own name on the same line (`test lab::corpus::... ... <site>: ...`): read from
# the site's name wherever the line holds it.
LAB_REACHED = re.compile(r'(?:^|\.\.\. )(?P<site>\S+): (?P<call>.+?), (?P<steps>\d+) steps, (?P<reached>\d+) of (?P<made>\d+) walks\' answers reached')
LAB_NONE = re.compile(r'(?:^|\.\.\. )(?P<site>\S+): no route: (?P<why>.*)$')


def from_lab(stdout, site):
    """The outcome of one recorded step: the route the learner writes from the site's kept walks, called against each
    walk's recording (the engine's `Recorded` site). Reaching every walk that made the call is answered; reaching
    fewer is the recording saying no; no route is no route. A site with fewer than two walks is not read by it."""
    lines = stdout.splitlines()
    for i, l in enumerate(lines):
        m = LAB_NONE.search(l)
        if m and m.group('site') == site:
            return 'no_route_kept', {'why': m.group('why')[:300]}
        m = LAB_REACHED.search(l)
        if m and m.group('site') == site:
            said = []
            for nxt in lines[i + 1:]:
                if not nxt.startswith('    '):
                    break
                said.append(nxt.strip())
            ev = {'call': m.group('call')[:200], 'steps': int(m.group('steps')), 'reached': int(m.group('reached')),
                  'made': int(m.group('made')), 'said': said[:6], 'browser': False, 'rung': None}
            if ev['made'] and ev['reached'] == ev['made']:
                return 'answered', ev
            # A walk whose recorded call was not heard (it differs from what the walk sent) is a route that answers
            # another ask; one whose reply is not an answer (a page that needs its own browser) is a call that failed.
            if any('unheard' in s for s in said):
                return 'answered_wrong', ev
            return 'call_failed', ev
    return 'no_recording', {'why': 'the lab read no line for %s: fewer than two kept walks, or none' % site}


REVIEW = re.compile(r'^\W*OUTCOME:\s*(.+?)\s*$', re.M)


def from_review(text):
    """The outcome of a user goal, from the reader's OUTCOME line (user-goals/reviewer.md). A review is a reading: the
    harness carries the reader's word and never makes one of its own."""
    m = REVIEW.search(text or '')
    if not m:
        return 'untold', {'gap': 'G5', 'why': 'the review has no OUTCOME line'}
    said = m.group(1).strip('`* ').lower()
    ev = {'review': said}
    if said == 'done':
        return 'answered', ev
    if said.startswith('done, said wrong'):
        return 'answered_wrong', ev
    if said.startswith('not done, said done'):
        return 'answered_wrong', dict(ev, claimed=True)
    if said.startswith('not done, said so'):
        return 'refused', ev
    return 'untold', dict(ev, gap='G5')
