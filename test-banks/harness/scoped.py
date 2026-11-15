"""A scope: a fresh folder under /tmp, a port nobody holds, and every process started for one step or goal, all
stopped and removed when the scope ends, however it ends.

- A signal (TERM, INT, HUP) or an error ends the scope through `close()`, which stops the node, every process whose
  command line names the folder (the node's Chrome and its helpers, a browser program's daemon, a matrix test's
  browsers), copies what the step keeps, and removes the folder. What it did is returned and logged: how many
  processes it stopped, how many it had to kill, how many were left (always 0, or it says so).
- A KILL cannot be caught. Each scope writes a lease (`~/.unbrowse-harness/leases/<name>.json`) naming its owner's pid
  and folder; every harness command first reaps the leases whose owner is gone (`reap()`), so a killed run leaves no
  Chrome behind past the next command.

The folder is short (`/tmp/uh-XXXXXX`): the browser's socket path holds it.
"""
import json
import os
import shutil
import signal
import socket
import subprocess
import tempfile
import time

ROOT = os.environ.get('HARNESS_ROOT') or os.path.expanduser('~/.unbrowse-harness')
OWNER_PORT = 7788


class Stopped(BaseException):
    """A signal ended the step: the scope closes, and the step stays unfinished."""

    def __init__(self, signame):
        super().__init__(signame)
        self.signame = signame


def boot_time():
    """When this machine last started (`kern.boottime`, or /proc's btime): a lease from another boot is dead whatever
    its pid says, since a pid is reused after a restart and the folder it named in /tmp is gone."""
    try:
        out = subprocess.run(['/usr/sbin/sysctl', '-n', 'kern.boottime'], capture_output=True, text=True, timeout=5).stdout
        return int(out.split('sec =')[1].split(',')[0])
    except (OSError, IndexError, ValueError, subprocess.TimeoutExpired):
        pass
    try:
        return int(next(l.split()[1] for l in open('/proc/stat') if l.startswith('btime')))
    except (OSError, StopIteration, ValueError):
        return None


def on_signals():
    """Turns TERM, INT and HUP into `Stopped`, so `finally` blocks run and the scope closes."""
    def raise_stopped(n, _frame):
        for s in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
            signal.signal(s, signal.SIG_IGN)  # one close, not one per signal
        raise Stopped(signal.Signals(n).name)
    for s in (signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        signal.signal(s, raise_stopped)


def free_port(avoid=()):
    """A port nothing listens on, whose next port is free too (the node's devnet takes port + 1). The OS picks it."""
    for _ in range(50):
        with socket.socket() as s:
            s.bind(('127.0.0.1', 0))
            port = s.getsockname()[1]
        if port in avoid or port == OWNER_PORT or port + 1 == OWNER_PORT:
            continue
        try:
            with socket.socket() as s2:
                s2.bind(('127.0.0.1', port + 1))
            return port
        except OSError:
            continue
    raise RuntimeError('no free port pair')


def naming(folder, me=None):
    """The pids of every process whose command line names `folder`, but this one."""
    me = me or os.getpid()
    try:
        out = subprocess.run(['/bin/ps', '-axww', '-o', 'pid=,command='], capture_output=True, text=True, timeout=10).stdout
    except (OSError, subprocess.TimeoutExpired):
        return []
    pids = []
    for row in out.splitlines():
        row = row.strip()
        pid, _, cmd = row.partition(' ')
        if folder in cmd and pid.isdigit() and int(pid) != me:
            pids.append(int(pid))
    return pids


def descendants(root):
    """Every process under `root`, read from the process table at once (a browser outlives its parent otherwise)."""
    try:
        out = subprocess.run(['/bin/ps', '-ax', '-o', 'pid=,ppid='], capture_output=True, text=True, timeout=10).stdout
    except (OSError, subprocess.TimeoutExpired):
        return []
    kids = {}
    for row in out.split('\n'):
        p = row.split()
        if len(p) == 2:
            kids.setdefault(int(p[1]), []).append(int(p[0]))
    seen, todo = [], [root]
    while todo:
        n = todo.pop()
        for k in kids.get(n, []):
            if k not in seen:
                seen.append(k)
                todo.append(k)
    return seen


def alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def stop_all(pids, grace=5.0):
    """TERM, a grace, then KILL for what is left. Returns (stopped, killed)."""
    pids = [p for p in dict.fromkeys(pids) if alive(p)]
    for p in pids:
        try:
            os.kill(p, signal.SIGTERM)
        except OSError:
            pass
    end = time.time() + grace
    while time.time() < end and any(alive(p) for p in pids):
        time.sleep(0.1)
    killed = 0
    for p in pids:
        if alive(p):
            try:
                os.kill(p, signal.SIGKILL)
                killed += 1
            except OSError:
                pass
    # Reap our own children so they do not linger as zombies that `ps` still lists.
    for p in pids:
        try:
            os.waitpid(p, os.WNOHANG)
        except (ChildProcessError, OSError):
            pass
    return len(pids), killed


def browsers_under(folder):
    """The browsers whose profile is inside `folder` (`--user-data-dir=<folder>/...`): the node's own, a walk's, and the
    background tries' (`tmp/unbrowse-node-tries/*/profile`), which outlive the node that started them if nobody stops
    them."""
    try:
        out = subprocess.run(['/bin/ps', '-axww', '-o', 'pid=,command='], capture_output=True, text=True, timeout=10).stdout
    except (OSError, subprocess.TimeoutExpired):
        return []
    mark = '--user-data-dir=' + folder.rstrip('/') + '/'
    return [int(r.split(None, 1)[0]) for r in out.splitlines() if mark in r and r.split(None, 1)[0].isdigit()]


def sweep(folder, roots=()):
    """Stops every process of a scope: the trees under `roots`, then whatever still names the folder. Says how many
    browsers had their profile inside the folder before, and how many are left after (0, or it says so)."""
    before = len(browsers_under(folder))
    pids = []
    for r in roots:
        if r and alive(r):
            pids += descendants(r) + [r]
    pids += naming(folder)
    stopped, killed = stop_all(pids)
    # A second look: a Chrome helper started during the first TERM.
    late = naming(folder)
    if late:
        s2, k2 = stop_all(late, grace=2.0)
        stopped, killed = stopped + s2, killed + k2
    time.sleep(0.2)
    return {'stopped': stopped, 'killed': killed, 'left': len([p for p in naming(folder) if alive(p)]),
            'browsers_before': before, 'browsers_left': len([p for p in browsers_under(folder) if alive(p)])}


class Scope:
    """One step's or one goal's processes and folder. Use as a context manager, or call `close()`."""

    def __init__(self, run_dir=None, key=None, log=None):
        os.makedirs(os.path.join(ROOT, 'leases'), exist_ok=True)
        self.dir = tempfile.mkdtemp(prefix='uh-', dir='/tmp')
        self.run_dir, self.key, self.log = run_dir, key, log or (lambda ev, **kw: None)
        self.roots = []
        self.keep = []  # (source inside the folder, destination) copied before the folder goes
        self.closed = None
        self.lease = os.path.join(ROOT, 'leases', os.path.basename(self.dir) + '.json')
        with open(self.lease, 'w') as f:
            json.dump({'pid': os.getpid(), 'boot': boot_time(), 'dir': self.dir, 'run': run_dir, 'key': key, 'at': time.time()}, f)
        self.log('scope.started', key=key, dir=self.dir)

    def spawn(self, argv, env=None, cwd=None, stdout=None, stderr=None):
        """A process of this scope, in a session of its own so its whole group can be stopped."""
        p = subprocess.Popen(argv, env=env, cwd=cwd or self.dir, stdout=stdout, stderr=stderr, start_new_session=True)
        self.roots.append(p.pid)
        return p

    def own(self, pid):
        if pid:
            self.roots.append(int(pid))

    def close(self, why='done'):
        if self.closed is not None:
            return self.closed
        node_pid = None
        try:
            node_pid = int(open(os.path.join(self.dir, 'node.pid')).read().strip())
        except (OSError, ValueError):
            pass
        swept = sweep(self.dir, self.roots + ([node_pid] if node_pid else []))
        kept = []
        for src, dst in self.keep:
            if os.path.exists(src):
                os.makedirs(os.path.dirname(dst), exist_ok=True)
                copy(src, dst)
                kept.append(os.path.relpath(dst, self.run_dir) if self.run_dir else dst)
        shutil.rmtree(self.dir, ignore_errors=True)
        swept.update({'why': why, 'removed': not os.path.exists(self.dir), 'kept': kept})
        try:
            os.remove(self.lease)
        except OSError:
            pass
        self.closed = swept
        self.log('scope.stopped', key=self.key, **swept)
        return swept

    def __enter__(self):
        return self

    def __exit__(self, kind, exc, tb):
        self.close('done' if kind is None else ('signal ' + exc.signame if isinstance(exc, Stopped) else 'error ' + kind.__name__))
        return False


# Browser profiles and caches never leave the scope: they hold sessions, and they are large.
NOT_KEPT = ('profiles', 'profile', 'browse', 'Cache', 'chrome', 'unbrowse-node-tries', 'dom')


def copy(src, dst):
    if os.path.isdir(src):
        shutil.copytree(src, dst, symlinks=True, dirs_exist_ok=True,
                        ignore=lambda d, names: [n for n in names if n in NOT_KEPT or n.endswith('.sock')])
    else:
        shutil.copy2(src, dst)


def reap(log_for=None):
    """Closes every scope whose owner is gone (a KILLed harness): its processes stopped, its folder removed. Each is
    logged into its own run's events by `log_for(run_dir)` where given. Returns what was reaped."""
    out = []
    folder = os.path.join(ROOT, 'leases')
    for name in sorted(os.listdir(folder)) if os.path.isdir(folder) else []:
        path = os.path.join(folder, name)
        try:
            lease = json.load(open(path))
        except (OSError, ValueError):
            continue
        boot = boot_time()
        other_boot = lease.get('boot') is not None and boot is not None and lease['boot'] != boot
        if alive(lease.get('pid', 0)) and not other_boot:
            continue
        d = lease.get('dir') or ''
        if not d.startswith('/tmp/uh-'):
            continue
        swept = sweep(d)
        shutil.rmtree(d, ignore_errors=True)
        swept.update({'dir': d, 'key': lease.get('key'), 'removed': not os.path.exists(d), 'owner': lease.get('pid'),
                      'why': 'its owner ran before this machine last started' if other_boot else 'its owner is gone'})
        try:
            os.remove(path)
        except OSError:
            pass
        if log_for and lease.get('run'):
            log_for(lease['run'])('scope.reaped', **swept)
        out.append(swept)
    return out


# ------------------------------------------------------------------------------------------------ the machine
# Another run that drives real browsers flakes this one and is flaked by it: a matrix test binary running its rows,
# or another harness step. Read from the process table by what the run is doing, not by who started it.
HEAVY_SIGNS = ('the_matrix_through_the_learner_the_switch_names', 'lab::corpus::')


def ancestors(pid=None):
    """This process and every process above it: a command that started us names what we run, and is not another run."""
    pid = pid or os.getpid()
    try:
        out = subprocess.run(['/bin/ps', '-ax', '-o', 'pid=,ppid='], capture_output=True, text=True, timeout=10).stdout
    except (OSError, subprocess.TimeoutExpired):
        return {pid}
    parent = {}
    for row in out.split('\n'):
        p = row.split()
        if len(p) == 2:
            parent[int(p[0])] = int(p[1])
    chain = {pid}
    while parent.get(pid, 0) > 1 and parent[pid] not in chain:
        pid = parent[pid]
        chain.add(pid)
    return chain


def machine_busy(max_load=None, me=None):
    """Why the machine cannot take a browser-heavy step now, or None: the load average above `max_load` (default the
    number of cores, HARNESS_MAX_LOAD), or another heavy run on it."""
    mine = ancestors(me)
    cores = os.cpu_count() or 1
    limit = float(max_load if max_load is not None else os.environ.get('HARNESS_MAX_LOAD') or cores)
    load = os.getloadavg()[0]
    if load > limit:
        return 'the load average is %.1f, over %.0f (%d cores): a step timed now is not comparable, and its browsers flake' % (load, limit, cores)
    if os.environ.get('HARNESS_OTHERS') == 'ignore':  # the harness's own tests, on a stand-in node that drives no browser
        return None
    try:
        out = subprocess.run(['/bin/ps', '-axww', '-o', 'pid=,command='], capture_output=True, text=True, timeout=10).stdout
    except (OSError, subprocess.TimeoutExpired):
        out = ''
    for row in out.splitlines():
        pid, _, cmd = row.strip().partition(' ')
        if pid.isdigit() and int(pid) not in mine and any(sign in cmd for sign in HEAVY_SIGNS) and '/tmp/uh-' not in cmd:
            return 'another run drives browsers on this machine (pid %s: %s)' % (pid, next(sg for sg in HEAVY_SIGNS if sg in cmd))
    return None


def heavy_prefix():
    """`agentgrid heavy --` where the machine has it: a heavy job waits for a free slot machine-wide."""
    import shutil as sh
    return ['agentgrid', 'heavy', '--'] if sh.which('agentgrid') and not os.environ.get('HARNESS_NO_HEAVY') else []
