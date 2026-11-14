#!/usr/bin/env python3
"""The harness's commands. Each prints JSON lines for the agent to read; README.md says what each line holds.

  harness new [--arm A|B|base] [--mode live|recorded] [--cases SEL] [--node P] [--browser P] [--tests P] [--lab P]
              [--signing P] [--note TEXT]                         a run folder; prints {"run": id, ...}
  harness step <run> <key>                                         one keyed step; prints its outcome line
  harness resume <run> [--one]                                     the unfinished steps, from the first, in order
  harness status <run>                                             what is done, what is next, what is held
  harness judge <run> <key> right|wrong --why TEXT                 the agent's reading of an answer
  harness decide <run> TEXT                                        a decision, kept in the run's log
  harness score <run>                                              the run's score (rule.json's fields)
  harness compare <run A> <run B>                                  one typed verdict under the rule
  harness affected <A..B> [--run R]                                the goals worth re-running for an engine diff
  harness reap                                                     closes scopes whose owner was killed
"""
import argparse
import json
import os
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import cases as C  # noqa: E402
import outcome as O  # noqa: E402
import run as R  # noqa: E402
import scoped  # noqa: E402
import steps as S  # noqa: E402


def emit(obj):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + '\n')
    sys.stdout.flush()


def reap():
    return scoped.reap(lambda path: (R.Run(path).log if os.path.isfile(os.path.join(path, 'run.json')) else (lambda *a, **k: None)))


def default_bin(name):
    target = os.environ.get('CARGO_TARGET_DIR')
    if name == 'node':
        return os.environ.get('HARNESS_NODE') or os.path.join(target or os.path.join(R.REPO, 'unbrowse-node', 'target'), 'debug', 'unbrowse-node')
    if name == 'browser':
        return os.environ.get('HARNESS_BROWSER') or os.path.join(target or os.path.join(R.REPO, 'unbrowse-browser', 'cli', 'target'), 'debug', 'agent-browser')
    return os.environ.get('HARNESS_' + name.upper())


def cmd_new(a):
    arms = json.load(open(os.path.join(HERE, 'arms.json')))['arms']
    if a.arm not in arms:
        raise SystemExit('no arm %s; there are %s' % (a.arm, ', '.join(arms)))
    allc = C.load()['cases']
    chosen = C.select(allc, a.cases)
    plan = C.plan(chosen, a.mode)
    kinds = {c['kind'] for c in chosen}
    bins = {}
    for name in ('node', 'browser', 'tests', 'lab'):
        path = getattr(a, name) or default_bin(name)
        needed = (name in ('node', 'browser') and a.mode == 'live' and kinds & {'bank', 'user'}) or (name == 'tests' and a.mode == 'live' and 'matrix' in kinds) \
            or (name == 'lab' and a.mode == 'recorded' and 'bank' in kinds)
        if path and (needed or os.path.isfile(path)):
            bins[name] = R.pin(name, path)
        elif needed:
            raise SystemExit('the %s binary is needed: --%s or HARNESS_%s' % (name, name, name.upper()))
    signing = a.signing or os.environ.get('SIGNING_PROGRAM')
    rule_text = open(os.path.join(HERE, 'rule.json')).read()
    meta = {'mode': a.mode, 'arm': dict(arms[a.arm], name=a.arm), 'note': a.note, 'repo_head': R.repo_head(),
            'binaries': bins, 'signing': signing, 'rule': json.loads(rule_text), 'rule_sha': R.hashlib.sha256(rule_text.encode()).hexdigest()[:12],
            'cases': {c['id']: c for c in chosen}, 'plan': plan}
    run = R.create(meta)
    emit({'run': run.id, 'path': run.path, 'arm': a.arm, 'mode': a.mode, 'steps': len(plan),
          'held': [s['key'] for s in plan if s.get('hold')],
          'binaries': {k: {'head_at_build': v['head_at_build'], 'next_commit_within_10min': v['next_commit_within_10min'], 'sha256': v['sha256'][:12]} for k, v in bins.items()}})
    return 0


def run_step(run, key):
    """One step: a no-op printing its recorded line if it finished; else run it in a scope under its budget."""
    st = run.state()
    if key in st['done']:
        line = dict(st['done'][key], recorded=True)
        emit(line)
        return O.code(line['outcome'])
    step = run.step(key)
    if step is None:
        raise SystemExit('no step %s in run %s' % (key, run.id))
    if step.get('hold'):
        emit({'key': key, 'held': step['hold']})
        return 2
    ok, why = run.ready(step, st['done'])
    if not ok:
        emit({'key': key, 'waiting': why})
        return 2
    case = run.meta['cases'][step['case']]
    budget = case.get('budget') or {}
    arm, bins, mode = run.meta['arm'], dict(run.meta['binaries']), run.meta['mode']
    bins['signing'] = run.meta.get('signing')
    out = run.step_dir(key)
    if os.path.isdir(out):
        R_backup = out + '.interrupted-%d' % int(time.time())
        os.rename(out, R_backup)  # what an interrupted try left is kept beside, never mixed in
    os.makedirs(out)
    prev = run.previous_in_case(key)
    prev_after = os.path.join(run.step_dir(prev['key']), 'after') if prev else None
    first_hash = None
    if step['value'] not in ('first', 'row', 'goal', 'recorded'):
        first_hash = (st['done'].get(step['case'] + '/first') or {}).get('answer')
    with R.Lock():
        started = time.time()
        run.log('step.started', key=key, case=step['case'], value=step['value'], arm=arm['name'], mode=mode, budget=budget)
        scoped.on_signals()
        scope = scoped.Scope(run.path, key, run.log)
        try:
            if mode == 'recorded':
                o, ev = S.recorded(run, step, case, scope, bins, out, budget, started)
            elif step['kind'] == 'bank':
                o, ev = S.bank_live(run, step, case, scope, bins, arm, out, budget, started, prev_after, first_hash)
            elif step['kind'] == 'matrix':
                o, ev = S.matrix(run, step, case, scope, bins, arm, out, budget, started)
            else:
                o, ev = S.user(run, step, case, scope, bins, arm, out, budget, started)
        except S.BudgetSpent as b:
            o, ev = 'budget_spent', {'which': b.which, 'used': b.used, 'cap': b.cap}
        except scoped.Stopped as s:
            swept = scope.close('signal ' + s.signame)
            run.log('step.interrupted', key=key, signal=s.signame, scope=swept)
            emit({'key': key, 'interrupted': s.signame, 'scope': swept, 'resume': 'harness resume %s' % run.id})
            return O.INTERRUPTED_EXIT
        except BaseException as e:
            swept = scope.close('error ' + type(e).__name__)
            run.log('step.error', key=key, error='%s: %s' % (type(e).__name__, e), scope=swept)
            raise
        swept = scope.close('done')
        after = os.path.join(out, 'after')
        counts, diff = S.xray(after, prev_after if prev_after and os.path.isdir(prev_after) else None)
        if diff:
            run.log('xray.diff', key=key, new_breaks=diff['new_breaks'], lines=diff['lines'][-40:])
        rel = os.path.relpath(out, run.path)
        fields = dict(ev)  # the harness's own fields win over a reader's evidence of the same name
        fields.update(key=key, case=step['case'], value=step['value'], arm=arm['name'], mode=mode,
                      ms=int((time.time() - started) * 1000), xray=counts, new_breaks=diff['new_breaks'] if diff else None,
                      ceiling=case.get('ceiling'), scope_left=swept['left'], log=rel)
        line = O.line(o, **fields)
        run.log('step.outcome', key=key, line=line)
        emit(line)
        return O.code(o)


def cmd_step(a):
    reap()
    return run_step(R.open_run(a.run), a.key)


def cmd_resume(a):
    reap()
    run = R.open_run(a.run)
    code = 0
    ran = 0
    while True:
        todo = [s for s, ok, _ in run.next_steps() if ok]
        if not todo:
            break
        code = run_step(run, todo[0]['key'])
        ran += 1
        if code == O.INTERRUPTED_EXIT or a.one:
            break
    if not ran:
        emit(status(run))
    return code


def status(run):
    st = run.state()
    nxt = run.next_steps()
    return {'run': run.id, 'arm': run.meta['arm']['name'], 'mode': run.meta['mode'], 'steps': len(run.plan()), 'done': len(st['done']),
            'outcomes': {k: v['outcome'] for k, v in st['done'].items()},
            'interrupted': [k for k in st['started'] if k not in st['done']],
            'next': next((s['key'] for s, ok, _ in nxt if ok), None),
            'waiting': {s['key']: why for s, ok, why in nxt if not ok}, 'judged': st['judged']}


def cmd_status(a):
    reap()
    emit(status(R.open_run(a.run)))
    return 0


def cmd_judge(a):
    run = R.open_run(a.run)
    if a.key not in run.state()['done']:
        raise SystemExit('%s has no outcome yet' % a.key)
    run.log('step.judged', key=a.key, read=a.read, why=a.why)
    emit({'key': a.key, 'read': a.read})
    return 0


def cmd_decide(a):
    run = R.open_run(a.run)
    run.log('decision', text=a.text)
    emit({'run': run.id, 'decision': a.text})
    return 0


def cmd_score(a):
    import score
    emit(score.score(R.open_run(a.run)))
    return 0


def cmd_compare(a):
    import score
    v = score.compare(R.open_run(a.a), R.open_run(a.b))
    for r in (a.a, a.b):
        R.open_run(r).log('decision', text='compared', verdict=v['verdict'], a=v['a'], b=v['b'])
    emit(v)
    return score.VERDICTS[v['verdict']]


def cmd_affected(a):
    import affected
    out = affected.affected(a.range, a.run)
    emit(out)
    return 0


def cmd_reap(a):
    emit({'reaped': reap()})
    return 0


def main(argv=None):
    ap = argparse.ArgumentParser(prog='harness', description=__doc__.split('\n\n')[0])
    sub = ap.add_subparsers(dest='cmd', required=True)
    n = sub.add_parser('new')
    n.add_argument('--arm', default='A')
    n.add_argument('--mode', choices=('live', 'recorded'), default='live')
    n.add_argument('--cases', default=None)
    for b in ('node', 'browser', 'tests', 'lab', 'signing'):
        n.add_argument('--' + b)
    n.add_argument('--note')
    s = sub.add_parser('step')
    s.add_argument('run')
    s.add_argument('key')
    r = sub.add_parser('resume')
    r.add_argument('run')
    r.add_argument('--one', action='store_true')
    sub.add_parser('status').add_argument('run')
    j = sub.add_parser('judge')
    j.add_argument('run')
    j.add_argument('key')
    j.add_argument('read', choices=('right', 'wrong'))
    j.add_argument('--why', required=True)
    d = sub.add_parser('decide')
    d.add_argument('run')
    d.add_argument('text')
    sub.add_parser('score').add_argument('run')
    c = sub.add_parser('compare')
    c.add_argument('a')
    c.add_argument('b')
    f = sub.add_parser('affected')
    f.add_argument('range')
    f.add_argument('--run')
    sub.add_parser('reap')
    a = ap.parse_args(argv)
    return globals()['cmd_' + a.cmd](a)


if __name__ == '__main__':
    sys.exit(main())
