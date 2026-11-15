"""The harness's own disk: runs and pinned binaries under `~/.unbrowse-harness/`, held under a stated cap.

  HARNESS_CAP_MB   the cap for runs/ and bin/ together, in MB (default 2048)

What may go, oldest first, until the folder is under the cap:
  1. a pinned binary no run with a step left to run names (a finished run never runs a step again; its run.json keeps
     the binary's hash and the commit its tree stood at, so its provenance stays);
  2. the step folders of a finished run (the homes, walks, replies and logs its steps kept), never of a run with a step
     left, one marked `keep`, or the newest run (`affected` reads its routes by default). The run's run.json and
     events.jsonl stay, so `status`, `score` and `compare`, which read only the log, still work; the score as it was
     is written into the log first (`run.pruned`), since the folders it was read from are gone.
A run is deleted whole only when asked (`harness prune --run <id> --whole`), and never while it has a step left, is
marked `keep`, or a compare names it (a `decision` event with a verdict, in any run's log).

Disk is counted by blocks, each file once: a pin is a hard link, and while its build output exists removing it frees
nothing, which is said.
"""
import json
import os
import shutil

import run as R
import scoped

DEFAULT_CAP_MB = 2048


def cap_mb():
    try:
        return float(os.environ.get('HARNESS_CAP_MB') or DEFAULT_CAP_MB)
    except ValueError:
        return DEFAULT_CAP_MB


def blocks(path, alone=False):
    """Bytes on disk under `path`, each inode once. With `alone`, only files no other link holds: what removing frees."""
    seen, total = set(), 0
    for dirpath, dirs, files in os.walk(path):
        for f in files:
            try:
                st = os.lstat(os.path.join(dirpath, f))
            except OSError:
                continue
            if st.st_ino in seen or (alone and st.st_nlink > 1):
                continue
            seen.add(st.st_ino)
            total += st.st_blocks * 512
    return total


def mb(n):
    return round(n / 1e6, 1)


def runs():
    """Every run, oldest first, with what it holds: (Run, finished, kept)."""
    root = R.runs_root()
    out = []
    for n in sorted(os.listdir(root)) if os.path.isdir(root) else []:
        if not os.path.isfile(os.path.join(root, n, 'run.json')):
            continue
        r = R.Run(os.path.join(root, n))
        st = r.state()
        left = [s for s in r.plan() if s['key'] not in st['done'] and not s.get('hold')]
        kept = any(e.get('text', '').startswith('keep:') for e in st['decisions'])
        out.append((r, not left, kept))
    return out


def compared():
    """Every run a compare names, read from the decisions in every run's log."""
    names = set()
    for r, _, _ in runs():
        for e in r.state()['decisions']:
            if e.get('verdict'):
                names.update(x for x in (e.get('a'), e.get('b')) if x)
    return names


def needed_pins(all_runs):
    """The pins a run with a step left to run names: they are what a `resume` would run."""
    need = set()
    for r, finished, _ in all_runs:
        if finished:
            continue
        for b in (r.meta.get('binaries') or {}).values():
            if b and b.get('pinned'):
                need.add(os.path.realpath(os.path.dirname(os.path.dirname(b['pinned']))))
    return need


def size():
    return blocks(R.runs_root()) + blocks(os.path.join(scoped.ROOT, 'bin'))


def prune_run_steps(r, why):
    """Removes a finished run's step folders, writing its score into its log first. Returns the bytes freed."""
    import score
    steps = os.path.join(r.path, 'steps')
    if not os.path.isdir(steps):
        return 0
    freed = blocks(steps, alone=True)
    try:
        snap = score.metrics(r)[0]
    except Exception as e:  # a score that could not be read is said, not invented
        snap = {'error': '%s: %s' % (type(e).__name__, e)}
    r.log('run.pruned', what='steps', why=why, freed_mb=mb(freed), score=snap)
    shutil.rmtree(steps)
    return freed


def prune(cap=None, dry_run=False, only_pins=False):
    """Brings runs/ and bin/ under the cap, oldest first, by the rules above. Says what went and what it freed."""
    cap_bytes = (cap if cap is not None else cap_mb()) * 1e6
    before = size()
    all_runs = runs()
    need = needed_pins(all_runs)
    did = []
    now = before
    folder = os.path.join(scoped.ROOT, 'bin')
    pins = sorted((os.path.getmtime(os.path.join(folder, h)), h) for h in os.listdir(folder)) if os.path.isdir(folder) else []
    for _, h in pins:
        d = os.path.realpath(os.path.join(folder, h))
        if d in need:
            continue
        if not only_pins and now <= cap_bytes:
            break
        freed = blocks(d, alone=True)
        if not dry_run:
            shutil.rmtree(d)
        now -= freed
        did.append({'pin': h, 'freed_mb': mb(freed), 'why': 'no run with a step left names it'})
    if not only_pins:
        newest = all_runs[-1][0].id if all_runs else None
        for r, finished, kept in all_runs:
            if now <= cap_bytes:
                break
            if not finished or kept or r.id == newest or not os.path.isdir(os.path.join(r.path, 'steps')):
                continue
            freed = blocks(os.path.join(r.path, 'steps'), alone=True)
            if not dry_run:
                prune_run_steps(r, 'over the cap of %s MB' % (cap_bytes / 1e6))
            now -= freed
            did.append({'run': r.id, 'what': 'steps', 'freed_mb': mb(freed)})
    return {'cap_mb': cap_bytes / 1e6, 'before_mb': mb(before), 'after_mb': mb(size()) if not dry_run else mb(now),
            'pruned': did, 'dry_run': dry_run}


def prune_one(rid, whole=False, why=None, dry_run=False):
    """Prunes one run when asked: its step folders, or with `whole` the run itself, by the rules above."""
    all_runs = {r.id: (r, f, k) for r, f, k in runs()}
    if rid not in all_runs:
        raise SystemExit('no run %s' % rid)
    r, finished, kept = all_runs[rid]
    if not finished:
        return {'run': rid, 'refused': 'it has a step left to run: resume names it'}
    if kept:
        return {'run': rid, 'refused': 'it is marked keep'}
    if whole and rid in compared():
        return {'run': rid, 'refused': 'a compare names it: its log stays (prune its steps instead)'}
    freed = blocks(r.path, alone=True) if whole else blocks(os.path.join(r.path, 'steps'), alone=True)
    if not dry_run:
        if whole:
            shutil.rmtree(r.path)
        else:
            prune_run_steps(r, why or 'asked')
    return {'run': rid, 'what': 'whole' if whole else 'steps', 'freed_mb': mb(freed), 'dry_run': dry_run}
