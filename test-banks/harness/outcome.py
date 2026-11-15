"""The closed set of outcomes a step can have, the exit code each maps to, and how each is read from what the node, the
matrix's table or the lab's recording already said. Nothing here guesses: where the engine's words do not tell two
outcomes apart the step says `untold` and names the gap (gaps.md) in `gap`.

A step prints exactly one JSON line: {"outcome": ..., "key": ..., evidence...}. The agent reads that line, never a log.
"""
import hashlib
import json
import re

# outcome -> (exit code, what it means). The node's 19 (the audit's item 8, reconciled; docs/NODE-AS-HARNESS.md part 1)
# and the harness's own six, which are about the run, not the reply. Exit 0 is "the site answered"; every other code is
# one outcome. The node writes `outcome` on every reply, errors included (app/src/outcome.rs), and `from_do` reads it;
# the old reader of the node's words (`from_do_text`) runs beside it until `agreement` over every kept run log shows
# the two agree, then it goes.
OUTCOMES = {
    # the node's
    'answered':          (0, 'the site answered the ask'),
    'answered_empty':    (10, 'the site answered, and lists nothing for this value (right for a nonsense value)'),
    'answered_cut':      (22, 'answered, part left out (fields, pages, size): the reply says what and how to ask for it'),
    'still_working':     (23, "the node replied before the caller's wait ended; the work goes on, collected by `ask`"),
    'needs_hands':       (24, 'loading the page answers nothing; it needs clicks or typing (an unread failure too, outcome_from "unread")'),
    'needs_person':      (13, 'a sign-in only the owner can give'),
    'challenge':         (25, 'a check for a person stood in the way'),
    'refused':           (12, "the site's door refused this node"),
    'gone':              (26, "the page isn't there (404/410, an offline or error page)"),
    'not_allowed':       (27, "the address can't be walked (not a URL, excluded, private)"),
    'no_route':          (14, 'nothing kept does it and nothing was learned'),
    'call_failed':       (15, 'a route was called and failed for a reason the node named'),
    'browser_declined':  (28, 'the call declined the browser and only the browser could do it'),
    'browser_missing':   (29, 'the browser the node needs is absent or fetching'),
    'owner_unavailable': (31, 'the step needs the owner and none can be asked'),
    'budget_spent':      (18, "a cap stopped it: the node's (a payment cap, a quota, its wall) or the harness's (the goal's calls, wall time, cost)"),
    'paused':            (32, 'the owner paused the node'),
    'bad_request':       (33, 'the arguments are wrong'),
    'stopped':           (34, 'the agent gave up on the ask (cancelled, hung up)'),
    # the harness's own
    'answered_wrong':    (11, 'the call answered, and a property of the walk says it is not the answer'),
    'not_done':          (35, "the reviewer's reading of a user goal: not done, and the agent said so"),
    'node_failed':       (17, 'the node, or the binary running the step, did not start or died'),
    'no_recording':      (19, 'recorded mode, and no kept walk stands in for this step: a recorded miss, not a guess'),
    'machine_busy':      (21, 'the step did not start: the machine is loaded, or another run drives browsers on it; it stays unfinished'),
    'untold':            (20, "the node's words do not say which outcome this is (see `gap`)"),
}
NODE_OUTCOMES = tuple(list(OUTCOMES)[:19])
# Names the harness wrote before the reconciliation, as the reconciled set reads them (old run logs stay readable).
OLD_NAMES = {'no_route_kept': 'needs_hands', 'timed_out': 'call_failed'}


def canonical(outcome):
    return OLD_NAMES.get(outcome, outcome)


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


# What the node says beside its outcome (app/src/outcome.rs `Said::put`, `failure_body`; the ask layer's `ask`; a
# budget's `spent`), carried as given.
SAID = ('outcome_from', 'next', 'ask', 'spent')


def from_do(status, reply, *, first_hash=None, value_key=None):
    """The outcome of one `/v1/do` ask: the node's own `outcome`, on an answer or an error body alike. A reply without
    one (a binary from before the node said it) is read by its words (`from_do_text`), said as `reader: text`.

    The harness adds one reading of its own over the node's word: a later value whose answer is the first value's did
    not change with the value (`first_hash`; CLAUDE.md: a second value changes the answer), so an `answered` is
    `answered_wrong` there. While the old reader stays, its reading rides beside (`text_reading`, `text_gap`) and
    `agrees` says whether the two agree (`agree`)."""
    reply = reply if isinstance(reply, dict) else {}
    word = reply.get('outcome') if status != 0 else None
    text, tev = from_do_text(status, reply, first_hash=first_hash, value_key=value_key)
    if word is None:
        return text, dict(tev, reader='text')
    ev = {k: v for k, v in tev.items() if k not in ('gap', 'outcome_from')}
    ev.update({k: reply[k] for k in SAID if reply.get(k) not in (None, [], {})})
    if status != 200:
        ev['http'] = status
        if isinstance(reply.get('error'), str):
            ev['why'] = reply['error'][:300]
    ev.update(reader='node', text_reading=text, text_gap=tev.get('gap'))
    if word not in NODE_OUTCOMES:
        # Not one of the 19: the node and this file disagree on the set; said, never guessed.
        return 'untold', dict(ev, said=str(word)[:60], gap='G1', agrees=False)
    o = word
    if word in ('answered', 'answered_cut') and text == 'answered_wrong':
        o, ev['why'] = 'answered_wrong', tev.get('why')
    ev['agrees'] = agree(text, tev.get('gap'), word)
    return o, ev


# Where the old reader's word is one the node now says apart, each fold citing what part 1 split (gaps.md): a text
# reading that named a gap could not tell, and agrees with any outcome that gap stood for.
FOLDS = {
    'refused': {'refused', 'gone', 'not_allowed'},            # one `refused` is three, each with its own next step
    'answered': {'answered', 'answered_cut', 'answered_empty'},  # the node knows a reply it cut, and G12's "found nothing"
    'answered_wrong': {'answered', 'answered_cut'},           # the harness's own reading over the node's answered
}
GAP_FOLDS = {
    'G1': set(NODE_OUTCOMES),                                 # a status or `how` the text did not know
    'G2': {'call_failed', 'challenge', 'refused', 'budget_spent', 'still_working', 'stopped'},  # a timeout: a slow site, a check, a wall
    'G3': {'needs_hands', 'needs_person', 'challenge', 'refused', 'gone'},  # `Hands(String)`: a wall, a sign-in, a check
}


def agree(text, text_gap, node):
    """Whether the old reader's word and the node's are the same reading of one reply."""
    if text == node:
        return True
    if text_gap in GAP_FOLDS and node in GAP_FOLDS[text_gap]:
        return True
    return node in FOLDS.get(text, ())


def agreement(root):
    """The two readers over every kept run under `root` (`~/.unbrowse-harness/runs` by default): each bank step whose
    reply is kept (`steps/<key>/reply.json`) is read both ways again, and each step line that carried both readings is
    read as it was written. Steps whose reply is gone and whose line holds one reading are counted, not compared."""
    import glob
    import os
    out = {'runs': 0, 'compared': 0, 'agreed': 0, 'disagreed': [], 'one_reading': 0, 'not_from_do': 0}
    for ev_file in sorted(glob.glob(os.path.join(root, '*', 'events.jsonl'))):
        run_dir = os.path.dirname(ev_file)
        out['runs'] += 1
        with open(ev_file) as f:
            lines = [json.loads(l) for l in f if l.strip()]
        for e in lines:
            if e.get('ev') != 'step.outcome':
                continue
            key, ln = e.get('key') or '', e.get('line') or {}
            if not key.startswith('bank:') or ln.get('mode') == 'recorded':
                out['not_from_do'] += 1
                continue
            kept = os.path.join(run_dir, 'steps', key.replace('/', '.'), 'reply.json')
            pair = None
            if os.path.isfile(kept):
                r = json.load(open(kept))
                status, reply = r.get('status'), r.get('reply')
                word = reply.get('outcome') if isinstance(reply, dict) and status != 0 else None
                if word is not None:
                    text, tev = from_do_text(status, reply)
                    pair = (text, tev.get('gap'), word)
            elif ln.get('reader') == 'node':
                pair = (ln.get('text_reading'), ln.get('text_gap'), ln.get('outcome'))
            if pair is None:
                out['one_reading'] += 1
                continue
            out['compared'] += 1
            if agree(*pair):
                out['agreed'] += 1
            else:
                out['disagreed'].append({'run': os.path.basename(run_dir), 'key': key, 'text': pair[0], 'gap': pair[1], 'node': pair[2]})
    return out


def from_do_text(status, reply, *, first_hash=None, value_key=None):
    """The old reader: the outcome of one `/v1/do` ask from the HTTP status and the node's words. `first_hash` is the
    first value's answer fingerprint: a later value whose answer is the same did not change with the value (the
    property CLAUDE.md names: a second value changes the answer, a nonsense value finds nothing)."""
    reply = reply if isinstance(reply, dict) else {}
    err = reply.get('error') if isinstance(reply.get('error'), str) else None
    if status == 0:
        return 'node_failed', {'why': err or 'no answer from the node'}
    if status == 502:  # api/goal.rs: Unlearned::Gone
        return 'gone', {'why': err}
    if status == 400:  # api/goal.rs: Unlearned::Unwalkable, and the 400s on arguments: the status alone does not tell
        return 'not_allowed', {'why': err, 'gap': 'G1'}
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
            return 'needs_hands', dict(ev, outcome_from='NEEDS_HANDS')
        if TIMEOUT.search(why):
            # A walk that met a challenge and stopped waiting is said as a timeout too: gaps.md G2.
            ev['gap'] = 'G2'
            return 'untold', ev
        # Unlearned::Hands carries a wall, a sign-in and a challenge in one string: read as the node reads an unread
        # failure, `needs_hands`, until the node says which (gaps.md G3).
        return 'needs_hands', dict(ev, outcome_from='unread', gap='G3')
    if how not in ('learned', 'called', 'network'):
        return 'untold', dict(ev, gap='G1')
    result = reply.get('result') or {}
    ev.update({'ok': result.get('ok'), 'call_ms': result.get('ms'), 'browser': result.get('browser'),
               'fell_back': result.get('fell_back') or None})
    if not result.get('ok'):
        e = result.get('error') or ''
        ev['why'] = e[:300]
        if TIMEOUT.search(e):
            # The node never answers "timed out" as an outcome (that is a client's text): a call whose request to the
            # site timed out is a failed call, and whether a door stood behind it is G2.
            return 'call_failed', dict(ev, gap='G2')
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
        # It passes when the node kept nothing and asked for hands; the verdict does not say which kind (G3).
        if v == 'pass':
            return 'needs_hands', dict(ev, outcome_from='unread', gap='G3')
        return ('answered_wrong' if 'kept a route' in v else 'untold'), ev
    if v == 'pass':
        return 'answered', ev
    why = v[len('fail: '):] if v.startswith('fail: ') else v
    if why.startswith('not learned:'):
        if NEEDS_HANDS in why:
            return 'needs_hands', dict(ev, outcome_from='NEEDS_HANDS')
        return 'needs_hands', dict(ev, outcome_from='unread', gap='G3')
    if 'takes no input for the value' in why:
        return 'answered_wrong', dict(ev, why='the route kept does not take the value')
    if why.startswith('the call failed'):
        return 'call_failed', (dict(ev, gap='G2') if TIMEOUT.search(why) else ev)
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
            return 'no_route', {'why': m.group('why')[:300]}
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
        return 'not_done', ev
    return 'untold', dict(ev, gap='G5')


if __name__ == '__main__':
    import os
    import sys
    if sys.argv[1:2] != ['agree']:
        sys.exit('usage: outcome.py agree [runs folder]   the two readers over every kept run log, as JSON')
    root = sys.argv[2] if len(sys.argv) > 2 else os.path.join(os.environ.get('HARNESS_ROOT') or os.path.expanduser('~/.unbrowse-harness'), 'runs')
    got = agreement(root)
    print(json.dumps(got, indent=1))
    sys.exit(1 if got['disagreed'] else 0)
