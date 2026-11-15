"""A run is a folder outside the repository: `~/.unbrowse-harness/runs/<id>/` (routes and transcripts name sites).

  run.json       written once at `new`, never changed: the arm, the mode, the plan of keyed steps, the binaries
                 (pinned, with their hash and the commit their tree stood at when built), the rule as it was stated
                 and the cases as they were. A run cannot change its own rule after it starts.
  events.jsonl   append-only, one JSON object a line: every step started, its outcome, each x-ray diff, each scope
                 stopped or reaped, each decision. The state of a run is these lines folded, in order (O(events)).
  steps/<key>/   what a step kept: the node's home after it (no browser profile), its log, its table or transcript.

A step's key is stable (`<case>/<value>`, e.g. `bank:<site>/second`). A finished step (one with an outcome event)
run again is a no-op that prints its recorded outcome; `resume` runs the first unfinished step whose `after` steps
answered, and so on down the plan. A new session picks a run up from this folder alone.
"""
import datetime
import fcntl
import hashlib
import json
import os
import subprocess
import time

import scoped

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.abspath(os.path.join(HERE, '..', '..'))


def runs_root():
    return os.path.join(scoped.ROOT, 'runs')


def now():
    return round(time.time(), 3)


def safe(key):
    return key.replace('/', '.')


class Run:
    def __init__(self, path):
        self.path = path
        self.id = os.path.basename(path)
        with open(os.path.join(path, 'run.json')) as f:
            self.meta = json.load(f)
        self.events_path = os.path.join(path, 'events.jsonl')

    # ---------------------------------------------------------------- the log
    def log(self, ev, **fields):
        row = {'t': now(), 'ev': ev}
        row.update({k: v for k, v in fields.items() if v is not None})
        data = (json.dumps(row, ensure_ascii=False, sort_keys=False) + '\n').encode()
        fd = os.open(self.events_path, os.O_WRONLY | os.O_APPEND | os.O_CREAT, 0o600)
        try:
            os.write(fd, data)  # one write of one line: an interrupted step never leaves half a line
            os.fsync(fd)
        finally:
            os.close(fd)
        return row

    def events(self):
        out = []
        try:
            with open(self.events_path) as f:
                for l in f:
                    l = l.strip()
                    if l:
                        try:
                            out.append(json.loads(l))
                        except ValueError:
                            pass  # a torn last line from a KILL: the step it belonged to has no outcome, so it reruns
        except OSError:
            pass
        return out

    # ---------------------------------------------------------------- the state
    def state(self):
        """The events folded: each key's outcome line, the keys started and never finished, decisions, and the windows
        whose timings are void (the machine was overloaded: counts and outcomes stand, times do not).

        The fold is kept between calls, with the byte offset it has read to: each call reads only what was appended
        since (the log is append-only), so `resume` pays O(new events) a step, not O(events). A line not yet ended by a
        newline (a write cut by a KILL) is left for the next read."""
        f = self.__dict__.setdefault('_fold', {'at': 0, 'done': {}, 'started': {}, 'judged': {}, 'decisions': [], 'void': [], 'read': 0})
        try:
            with open(self.events_path, 'rb') as fh:
                fh.seek(f['at'])
                chunk = fh.read()
        except OSError:
            chunk = b''
        cut = chunk.rfind(b'\n') + 1
        f['at'] += cut
        for raw in chunk[:cut].splitlines():
            try:
                e = json.loads(raw)
            except ValueError:
                continue  # a torn line from a KILL, ended later by the next write: the step it belonged to reruns
            f['read'] += 1
            k = e.get('key')
            if e['ev'] == 'step.started':
                f['started'][k] = e
            elif e['ev'] == 'step.outcome':
                f['done'][k] = dict(e['line'], t_end=e['line'].get('t_end', e['t']))
            elif e['ev'] == 'step.judged':
                f['judged'][k] = {'read': e['read'], 'why': e.get('why')}
            elif e['ev'] == 'decision':
                f['decisions'].append(e)
            elif e['ev'] == 'timing.void':
                f['void'].append((e['from'], e['to']))
        void = f['void']
        done = {k: (dict(l, timing_void=True) if any(a <= l.get('t_end', 0) <= b or a <= l.get('t_start', 0) <= b for a, b in void) else l)
                for k, l in f['done'].items()} if void else dict(f['done'])
        return {'done': done, 'started': dict(f['started']), 'judged': dict(f['judged']), 'decisions': list(f['decisions']), 'void': list(void),
                'events_read': f['read']}

    def plan(self):
        return self.meta['plan']

    def step(self, key):
        return next((s for s in self.plan() if s['key'] == key), None)

    def ready(self, step, done):
        """Whether a step may run: the step of its case it `follows` has finished, and every step it comes `after` (a
        sign-in after its sign-up) has finished and answered."""
        for k in step.get('follows') or []:
            if k not in done:
                return False, 'follows %s, which has not run' % k
        for k in step.get('after') or []:
            line = done.get(k)
            if line is None:
                return False, 'after %s, which has not run' % k
            if line['outcome'] != 'answered':
                return False, 'after %s, which ended %s' % (k, line['outcome'])
        return True, None

    def next_steps(self):
        """The unfinished steps in plan order, each with whether it may run now and why not."""
        st = self.state()
        out = []
        for s in self.plan():
            if s['key'] in st['done']:
                continue
            ok, why = self.ready(s, st['done'])
            if s.get('hold'):
                ok, why = False, 'held: ' + s['hold']
            out.append((s, ok, why))
        return out

    def step_dir(self, key):
        return os.path.join(self.path, 'steps', safe(key))

    def previous_in_case(self, key):
        """The step of the same case before this one, whose home this step starts from."""
        s = self.step(key)
        prev = None
        for t in self.plan():
            if t['key'] == key:
                return prev
            if t['case'] == s['case']:
                prev = t
        return None


def open_run(ref):
    path = ref if os.path.isdir(ref) else os.path.join(runs_root(), ref)
    if not os.path.isfile(os.path.join(path, 'run.json')):
        raise SystemExit('no run at %s' % path)
    return Run(path)


def latest_run(where=None):
    root = runs_root()
    names = sorted(n for n in os.listdir(root) if os.path.isfile(os.path.join(root, n, 'run.json'))) if os.path.isdir(root) else []
    return os.path.join(root, names[-1]) if names else None


def create(meta):
    os.makedirs(runs_root(), exist_ok=True)
    rid = '%s-%s-%s' % (datetime.datetime.now().strftime('%m%d-%H%M%S'), meta['arm']['name'], meta['mode'][0])
    path = os.path.join(runs_root(), rid)
    os.makedirs(path, mode=0o700)
    meta = dict(meta, id=rid, created=now())
    with open(os.path.join(path, 'run.json'), 'w') as f:
        json.dump(meta, f, indent=1, ensure_ascii=False)
    r = Run(path)
    r.log('run.created', arm=meta['arm']['name'], mode=meta['mode'], steps=len(meta['plan']),
          binaries={k: (v or {}).get('head_at_build') for k, v in meta.get('binaries', {}).items()})
    return r


class Busy(Exception):
    """The machine is taken: a step does not start, and stays unfinished."""


class Lock:
    """One heavy run at a time on this machine, across sessions: a held lock names its holder. Any runner that drives
    real browsers (the matrix, a scratch node's drives) can take the same lock with `harness hold -- <command>`."""

    def __init__(self):
        os.makedirs(scoped.ROOT, exist_ok=True)
        self.path = os.path.join(scoped.ROOT, 'lock')

    def __enter__(self):
        self.f = open(self.path, 'a+')
        try:
            fcntl.flock(self.f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            self.f.seek(0)
            held = self.f.read().strip()
            self.f.close()
            raise Busy('another heavy run holds %s (%s): one at a time on this machine' % (self.path, held))
        self.f.seek(0)
        self.f.truncate()
        self.f.write('pid %d since %s\n' % (os.getpid(), time.strftime('%H:%M:%S')))
        self.f.flush()
        return self

    def __exit__(self, *a):
        fcntl.flock(self.f, fcntl.LOCK_UN)
        self.f.close()


# ------------------------------------------------------------------------------------------------ binaries
def sha256(path):
    h = hashlib.sha256()
    with open(path, 'rb') as f:
        for chunk in iter(lambda: f.read(1 << 20), b''):
            h.update(chunk)
    return h.hexdigest()


def tree_of(path):
    probe = os.path.dirname(os.path.realpath(path))
    while probe != '/':
        if os.path.exists(os.path.join(probe, '.git')):
            return probe
        probe = os.path.dirname(probe)
    return None


def head_at(tree, t):
    """The commit the tree's HEAD stood at when a file was written at `t`, from the tree's reflog, and the next commit
    if it came within ten minutes (a build is often made just before the commit of the same tree)."""
    try:
        out = subprocess.run(['git', '-C', tree, 'reflog', '--date=unix', '--format=%H %gd'], capture_output=True, text=True, timeout=20).stdout
    except (OSError, subprocess.TimeoutExpired):
        return None, None
    rows = []
    for l in out.splitlines():
        sha, _, ref = l.partition(' ')
        try:
            rows.append((int(ref.split('{')[1].rstrip('}')), sha[:8]))
        except (IndexError, ValueError):
            pass
    rows.sort()
    before = [r for r in rows if r[0] <= t]
    after = [r for r in rows if t < r[0] <= t + 600]
    return (before[-1][1] if before else None), (after[0][1] if after else None)


def pin(name, path):
    """A binary, hard-linked under the harness's own folder so a rebuild in its tree does not change it mid-run (no
    disk is spent: the link shares the file), with its hash and the commit its tree stood at when it was built."""
    if not path:
        return None
    if not os.path.isfile(path):
        raise SystemExit('no %s at %s' % (name, path))
    digest = sha256(path)
    # Kept under a `debug` folder, as it was built: scratch-node.sh runs only a debug build (a macOS release build
    # takes the owner's Keychain root key).
    folder = os.path.join(scoped.ROOT, 'bin', digest[:12], 'debug')
    os.makedirs(folder, exist_ok=True)
    pinned = os.path.join(folder, os.path.basename(path))
    if not os.path.exists(pinned):
        try:
            os.link(path, pinned)
        except OSError:
            import shutil
            shutil.copy2(path, pinned)
    st = os.stat(path)
    tree = tree_of(path)
    head, next_commit = head_at(tree, st.st_mtime) if tree else (None, None)
    return {'source': path, 'pinned': pinned, 'sha256': digest, 'built': datetime.datetime.fromtimestamp(st.st_mtime).isoformat(timespec='seconds'),
            'tree': tree, 'head_at_build': head, 'next_commit_within_10min': next_commit}


def repo_head():
    try:
        return subprocess.run(['git', '-C', REPO, 'rev-parse', '--short', 'HEAD'], capture_output=True, text=True, timeout=10).stdout.strip()
    except (OSError, subprocess.TimeoutExpired):
        return None
