"""`unbrowse`: the one command the package installs. It opens the window and runs the node and its programs, which a
release wheel carries: on a Mac as `unbrowse/Unbrowse.app`, the window with the node and `unb` beside it in
Contents/MacOS; elsewhere the same programs in `unbrowse/bin`. They are kept together because each looks for the next
beside itself. The browser is an add-on the node fetches when a goal first needs it, or `unbrowse browser install`
fetches now: no install downloads it.

  unbrowse app                    open the window (it starts the node when none is running)
  unbrowse start                  run the node without the window
  unbrowse agent|vault|wallet|share|sign-in|max-fetch|auto-stake|bounty ...  the node's own commands
  unbrowse browser install|status|remove|fetch on|off  the browser add-on: get it, see it, take it away, or let the node fetch it
  unbrowse update [channel ...] | unbrowse restart  check for a newer release now, or restart the running node
  unbrowse skill [dir]            put the agent skill in dir (default ~/.claude/skills/unbrowse)
  unbrowse where                  where the programs are
  unbrowse <anything else>        unb: do, browse, search, call, logins, whoami, connect
"""

from __future__ import annotations

import os
import shutil
import subprocess  # nosec B404 - the command's job is running the package's own programs
import sys
from pathlib import Path
from typing import Any, Dict, Iterable, List, Optional, Tuple

from ._deprecated import deprecated
from .programs import WINDOWS, app_bundle, bin_dir, exe, missing_programs_hint, skill_dir
from . import programs as _programs

PROGRAMS = ("unbrowse-node", "unb", "agent-browser")
NODE_COMMANDS = {
    "agent", "auto-stake", "browser", "chain", "bounty", "domain", "earnings", "max-fetch", "money", "network", "nodes", "passkey", "reports", "restart", "session", "share", "sign-in", "telemetry", "terms", "update",
    "vault", "wallet",
}

# macOS's own launcher, by its full path: a program named `open` earlier on PATH isn't it.
_OPEN = "/usr/bin/open"
# `open` hands the app to Launch Services and returns at once; a launcher that hangs is a broken machine.
_OPEN_TIMEOUT_S = 30

USAGE = """usage: unbrowse app | unbrowse start | unbrowse do <goal> [--url <page>] | unbrowse browse <command...> | unbrowse search [words]
       unbrowse call <id> [name=value ...] | unbrowse logins | unbrowse whoami | unbrowse connect
       unbrowse agent new | unbrowse vault ... | unbrowse session ... | unbrowse passkey ... | unbrowse wallet ... | unbrowse max-fetch [usdc] | unbrowse auto-stake [on <unb> | off] | unbrowse bounty post|report|verify|decline|withdraw|list|show ... | unbrowse nodes [grant]
       unbrowse share used|all|off|status | unbrowse share route <id> on|off | unbrowse sign-in [--wallet <address>]
       unbrowse browser [status] | unbrowse browser install [--from <path>] | unbrowse browser remove [--chromium] | unbrowse browser fetch on|off
       unbrowse skill [dir] | unbrowse where
The node runs without a browser: search, call and whoami need none. Learning a page or browsing one needs it, and the
node fetches it then (unless `unbrowse browser fetch off`), or `unbrowse browser install` gets it now."""


class CliError(Exception):
    """A failure the command reports in one line on stderr, exiting with ``status``."""

    def __init__(self, message: str, status: int = 1):
        super().__init__(message)
        self.status = status


def program_for(args: List[str]) -> Tuple[str, List[str]]:
    """Which program a command goes to, and with what."""
    if args and args[0] == "start":
        return "unbrowse-node", args[1:]
    if args and args[0] in NODE_COMMANDS:
        return "unbrowse-node", args
    return "unb", args


def install_skill(to: Optional[str] = None) -> Path:
    """Puts the agent skill in ``to`` (default ``~/.claude/skills/unbrowse``), replacing what was there."""
    source = skill_dir()
    if source is None:
        raise CliError("this package carries no skill")
    dest = Path(to) if to else Path.home() / ".claude" / "skills" / "unbrowse"
    try:
        # Replaced whole: a file an earlier skill of this name left would read as part of this one.
        shutil.rmtree(dest, ignore_errors=True)
        shutil.copytree(source, dest)
    except OSError as e:
        raise CliError(f"can't put the skill in {dest} ({e.strerror or e})") from None
    return dest


def make_programs_runnable(d: Path, programs: Iterable[str]) -> None:
    """Gives the ``programs`` in ``d`` their run mode (``programs.make_runnable``). One whose mode can't be given
    couldn't run either: that's said, as the install's fault, rather than the run failing later with a bare permission
    error."""
    for p in programs:
        f = d / exe(p)
        try:
            _programs.make_runnable(f)
        except OSError as e:
            raise CliError(f"{f} isn't runnable and can't be made so ({e.strerror}): reinstall unbrowse, or set UNBROWSE_BIN") from None


def _open_bundle(app: Path) -> int:
    make_programs_runnable(app / "Contents" / "MacOS", (*PROGRAMS, "unbrowse-window"))
    try:
        # The app the package found, by its own path, through macOS's own launcher.
        return subprocess.call([_OPEN, str(app)], timeout=_OPEN_TIMEOUT_S)  # nosec B603
    except subprocess.TimeoutExpired:
        raise CliError(f"opening {app} didn't return within {_OPEN_TIMEOUT_S} s") from None
    except OSError as e:
        raise CliError(f"can't open {app} ({e.strerror})") from None


def _open_window(d: Optional[Path]) -> int:
    if d is None or not (d / exe("unbrowse-window")).exists():
        raise CliError(f"there's no Unbrowse app here. {missing_programs_hint('The window')}")
    window = d / exe("unbrowse-window")
    make_programs_runnable(d, (*PROGRAMS, "unbrowse-window"))
    # On its own: the window outlives this command, as an app opened from a launcher would, so nothing waits for it.
    try:
        subprocess.Popen([str(window)], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, **_detached())  # nosec B603 - the package's own window
    except OSError as e:
        raise CliError(f"can't open {window} ({e.strerror})") from None
    return 0


def _detached() -> Dict[str, Any]:
    # Popen's options for a process that outlives this one: its own session, or on Windows its own process group. The
    # platform is tested as sys.platform here, not WINDOWS, because that's the form a type checker reads to know the
    # Windows-only flags exist.
    if sys.platform == "win32":
        return {"creationflags": subprocess.DETACHED_PROCESS | subprocess.CREATE_NEW_PROCESS_GROUP}
    return {"start_new_session": True}


def open_app() -> int:
    """Opens the window, which starts the node itself when none is running."""
    app = app_bundle()
    return _open_bundle(app) if app is not None else _open_window(bin_dir())


def run(program: str, args: List[str]) -> int:
    """Runs one of the package's programs with ``args`` in place of this command, and answers its exit code."""
    d = bin_dir()
    path = str(d / exe(program)) if d else (shutil.which(program) or program)
    if d:
        make_programs_runnable(d, PROGRAMS)
    try:
        # Windows has no exec: the program runs as a child for as long as it runs (the node runs until stopped, so
        # nothing times it out), and its exit code is this one's.
        if WINDOWS:
            return subprocess.call([path, *args])  # nosec B603 - the package's own program, with the user's own words
        os.execv(path, [path, *args])  # nosec B606 - exec of the package's own program, with the user's own words
    except OSError as e:
        raise CliError(f"can't run {program} ({e.strerror}). {missing_programs_hint(program)}", 127) from None
    return 0  # not reached: execv replaced this process


def _dispatch(args: List[str]) -> int:
    if not args or args[0] in ("help", "--help", "-h"):
        print(USAGE)
        return 0
    if args[0] == "where":
        d = bin_dir()
        print(d if d else "on PATH")
        return 0
    if args[0] == "app":
        return open_app()
    if args[0] == "skill":
        print(f"the unbrowse skill is in {install_skill(args[1] if len(args) > 1 else None)}")
        return 0
    program, rest = program_for(args)
    return run(program, rest)


def main(argv: Optional[List[str]] = None) -> int:
    """The ``unbrowse`` command: what ``argv`` (default the process's own) asks for, answering the exit code. A failure
    is said in one line on stderr."""
    try:
        return _dispatch(list(sys.argv[1:] if argv is None else argv))
    except CliError as e:
        print(f"unbrowse: {e}", file=sys.stderr)
        return e.status


def make_runnable(d: Path, programs: Iterable[str]) -> None:
    """Deprecated: ``make_programs_runnable``, under the name it had before."""
    deprecated("unbrowse.cli.make_runnable()", "call make_programs_runnable()")
    make_programs_runnable(d, programs)


def route(args: List[str]) -> Tuple[str, List[str]]:
    """Deprecated: ``program_for``, under the name it had before."""
    deprecated("unbrowse.cli.route()", "call program_for()")
    return program_for(args)


def missing(what: str) -> str:
    """Deprecated: ``programs.missing_programs_hint``, under the name it had here before."""
    deprecated("unbrowse.cli.missing()", "call unbrowse.programs.missing_programs_hint()")
    return missing_programs_hint(what)


__all__ = ["main", "program_for", "make_programs_runnable", "install_skill", "open_app", "run", "CliError"]


if __name__ == "__main__":
    sys.exit(main())
