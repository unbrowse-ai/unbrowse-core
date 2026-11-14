"""The score of a run (rule.json `score`), and the verdict of one run against another (rule.json `rule`).

Both read only the runs' events: O(steps). The rule applied is the baseline's copy, made when it was created.
"""
VERDICTS = {'better': 0, 'same': 0, 'mixed': 3, 'worse': 4, 'blocked': 5, 'incomparable': 6}
WARM = ('second', 'nonsense', 'third', 'row')  # a matrix row's call is warm: it follows the row's learn


def right(run, key, line, judged):
    case = run.meta['cases'][line['case']]
    want = (case.get('expect') or {}).get(line['value']) or ['answered']
    # The agent's reading, where it gave one, is the verdict (gaps.md G9, G12): an answer read as wrong is wrong, and
    # one read as right is right even where the harness's properties could not tell (a page saying it found nothing).
    read = (judged.get(key) or {}).get('read')
    if read:
        return read == 'right'
    return line['outcome'] in want


def browser_of(line):
    b = line.get('browser')
    return b if b is not None else line.get('browser_ran')


def metrics(run, keys=None):
    st = run.state()
    done = {k: v for k, v in st['done'].items() if keys is None or k in keys}
    m = {'steps': len(done), 'right': 0, 'warm_browser': 0, 'over_ceiling': 0, 'new_breaks': 0, 'page_loads': 0,
         'site_requests': 0, 'learns': 0, 'first_reply_ms': 0, 'second_reply_ms': 0, 'usd': 0.0}
    cases = {}
    for k, l in done.items():
        ok = right(run, k, l, st['judged'])
        m['right'] += ok
        c = cases.setdefault(l['case'], {'right': 0, 'steps': 0, 'outcomes': {}})
        c['right'] += ok
        c['steps'] += 1
        c['outcomes'][l['value']] = l['outcome']
        if l['value'] in WARM and browser_of(l):
            m['warm_browser'] += 1
        if l.get('ceiling') is not None and l.get('rung') is not None and l['rung'] > l['ceiling']:
            m['over_ceiling'] += 1
        m['new_breaks'] += l.get('new_breaks') or 0
        m['page_loads'] += l.get('page_loads') or 0
        # A matrix line's own count of requests sent (271acc3e), else the node's sent.jsonl; and what the browser made.
        m['site_requests'] += (l.get('sent') if l.get('sent') is not None else (l.get('site_requests') or 0)) + (l.get('browser_requests') or 0)
        if l.get('how') == 'learned' or l['value'] == 'row' or (l['value'] == 'first' and l['outcome'] != 'node_failed'):
            m['learns'] += 1
        if l.get('timing_void'):
            m['timing_void'] = m.get('timing_void', 0) + 1
        elif l['value'] in ('first', 'row'):
            m['first_reply_ms'] += l.get('ms_first') or l.get('reply_ms') or l.get('ms') or 0
        if l.get('timing_void'):
            pass
        elif l['value'] == 'second' or (l['value'] == 'row' and l.get('ms_second')):
            m['second_reply_ms'] += l.get('ms_second') or l.get('reply_ms') or l.get('ms') or 0
        m['usd'] += l.get('usd') or 0
    learns = max(m['learns'], 1)
    m['page_loads_per_learn'] = round(m['page_loads'] / learns, 2)
    m['site_requests_per_learn'] = round(m['site_requests'] / learns, 2)
    m['usd'] = round(m['usd'], 4)
    return m, cases


def score(run):
    m, cases = metrics(run)
    st = run.state()
    return {'run': run.id, 'arm': run.meta['arm']['name'], 'mode': run.meta['mode'], 'of': len(run.plan()), 'score': m,
            'cases': cases, 'interrupted': [k for k in st['started'] if k not in st['done']]}


def compare(a, b):
    rule = a.meta['rule']
    base = {'a': a.id, 'b': b.id, 'arm_a': a.meta['arm']['name'], 'arm_b': b.meta['arm']['name']}
    if a.meta['mode'] != b.meta['mode']:
        return dict(base, verdict='incomparable', why='one run is %s, the other %s' % (a.meta['mode'], b.meta['mode']))
    if a.meta.get('rule_sha') != b.meta.get('rule_sha'):
        return dict(base, verdict='incomparable', why='the runs were made under different rules (%s, %s)' % (a.meta.get('rule_sha'), b.meta.get('rule_sha')))
    da, db = a.state()['done'], b.state()['done']
    keys = sorted(set(da) & set(db))
    if not keys:
        return dict(base, verdict='incomparable', why='no step finished in both')
    ja, jb = a.state()['judged'], b.state()['judged']
    blocks, recheck = [], []
    by_case = {}
    for k in keys:
        by_case.setdefault(da[k]['case'], []).append(k)
    for case, ks in sorted(by_case.items()):
        ra = all(right(a, k, da[k], ja) for k in ks)
        rb = all(right(b, k, db[k], jb) for k in ks)
        if ra and not rb:
            bad = [k for k in ks if not right(b, k, db[k], jb)]
            blocks.append({'regression': case, 'steps': {k: [da[k]['outcome'], db[k]['outcome']] for k in bad}})
            if a.meta['cases'][case]['kind'] != 'matrix':
                recheck += bad
    for k in keys:
        x, y = da[k], db[k]
        if x['value'] in WARM and browser_of(x) is False and browser_of(y):
            blocks.append({'browser_on_warm': k})
        c = x.get('ceiling')
        if c is not None and (x.get('rung') or 0) <= c < (y.get('rung') or 0):
            blocks.append({'above_ceiling': k, 'rung': [x.get('rung'), y.get('rung')]})
        if (y.get('new_breaks') or 0) > (x.get('new_breaks') or 0):
            blocks.append({'new_break': k, 'breaks': [x.get('new_breaks'), y.get('new_breaks')]})
    ma, _ = metrics(a, set(keys))
    mb, _ = metrics(b, set(keys))
    ahead, behind = [], []
    tol = rule.get('tolerance') or {}
    # A time from a window marked void on either side is no measure: the times are left out of the verdict.
    void = sorted(k for k in keys if da[k].get('timing_void') or db[k].get('timing_void'))
    for name, spec in rule['score'].items():
        if void and name.endswith('_ms'):
            continue
        x, y = ma.get(name), mb.get(name)
        if x is None or y is None or x == y:
            continue
        t = tol.get(name, 0)
        if t and abs(y - x) <= t * max(abs(x), abs(y), 1):
            continue
        good = (y > x) == (spec['better'] == 'higher')
        (ahead if good else behind).append({'score': name, 'a': x, 'b': y})
    if blocks:
        verdict = 'blocked'
    elif ahead and behind:
        verdict = 'mixed'
    elif ahead:
        verdict = 'better'
    elif behind:
        verdict = 'worse'
    else:
        verdict = 'same'
    return dict(base, verdict=verdict, over=len(keys), only_a=sorted(set(da) - set(db)), only_b=sorted(set(db) - set(da)),
                blocks=blocks, recheck=recheck, timing_void=void, ahead=ahead, behind=behind, a_score=ma, b_score=mb, rule=a.meta.get('rule_sha'))
