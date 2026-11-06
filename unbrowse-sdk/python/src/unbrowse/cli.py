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

import os
import re
import shutil
import stat
import subprocess
import sys
from pathlib import Path
from typing import List, Optional, Tuple

HERE = Path(__file__).resolve().parent
PROGRAMS = ("unbrowse-node", "unb", "agent-browser")
NODE_COMMANDS = {
    "agent", "auto-stake", "browser", "chain", "bounty", "domain", "earnings", "max-fetch", "money", "network", "nodes", "passkey", "reports", "restart", "session", "share", "sign-in", "telemetry", "terms", "update",
    "vault", "wallet",
}
WINDOWS = sys.platform == "win32"

USAGE = """usage: unbrowse app | unbrowse start | unbrowse do <goal> [--url <page>] | unbrowse browse <command...> | unbrowse search [words]
       unbrowse call <id> [name=value ...] | unbrowse logins | unbrowse whoami | unbrowse connect
       unbrowse agent new | unbrowse vault ... | unbrowse session ... | unbrowse passkey ... | unbrowse wallet ... | unbrowse max-fetch [usdc] | unbrowse auto-stake [on <unb> | off] | unbrowse bounty post|report|verify|decline|withdraw|list|show ... | unbrowse nodes [grant]
       unbrowse share used|all|off|status | unbrowse share route <id> on|off | unbrowse sign-in [--wallet <address>]
       unbrowse browser [status] | unbrowse browser install [--from <path>] | unbrowse browser remove [--chromium] | unbrowse browser fetch on|off
       unbrowse skill [dir] | unbrowse where
The node runs without a browser: search, call and whoami need none. Learning a page or browsing one needs it, and the
node fetches it then (unless `unbrowse browser fetch off`), or `unbrowse browser install` gets it now."""


def exe(program: str) -> str:
    """A program's file name here: Windows' end in .exe."""
    return program + ".exe" if WINDOWS else program


def app_version(app: Path) -> list:
    """An app's version from its Info.plist (`CFBundleShortVersionString`), as numbers; empty when it has none."""
    try:
        m = re.search(r"<key>CFBundleShortVersionString</key>\s*<string>([^<]*)</string>",
                      (app / "Contents" / "Info.plist").read_text())
    except OSError:
        return []
    return [int(x) for x in re.findall(r"\d+", m.group(1))[:3]] if m else []


def newest_app(places: list) -> Optional[Path]:
    """Of the apps that exist, the newest by version; the earlier one on a tie. An app this package carries can be
    older than one the owner installed or updated in Applications, and running the older one's programs against the
    newer running node fails (its node tries to start a second node on the same port)."""
    def key(v: list) -> list:
        return v + [0] * (3 - len(v))
    best = None
    for a in places:
        if (a / "Contents" / "MacOS" / "unbrowse-window").exists():
            if best is None or key(app_version(a)) > key(app_version(best)):
                best = a
    return best


def app_bundle() -> Optional[Path]:
    """The Unbrowse app, on a Mac: `UNBROWSE_APP`, else the newest of the one this package carries and those
    installed in Applications. `None` when there is none."""
    env = os.environ.get("UNBROWSE_APP")
    if not env and sys.platform != "darwin":
        return None
    if env:
        return newest_app([Path(env)])
    return newest_app([HERE / "Unbrowse.app", Path("/Applications/Unbrowse.app"), Path.home() / "Applications" / "Unbrowse.app"])


def bin_dir() -> Optional[Path]:
    """Where the programs are: `UNBROWSE_BIN`, else inside the Unbrowse app (this package's, else an installed one),
    else this package's `bin`. `None` when none has them, and the programs are then looked up on PATH."""
    env = os.environ.get("UNBROWSE_BIN")
    if env:
        return Path(env)
    app = app_bundle()
    dirs = [app / "Contents" / "MacOS"] if app else []
    return next((d for d in [*dirs, HERE / "bin"] if (d / exe("unbrowse-node")).exists()), None)


def missing(what: str) -> str:
    """What to say when the programs aren't here."""
    return (
        f"{what} comes in the wheel for this machine, and this one is the client alone. Install unbrowse on a "
        "supported machine (macOS, Linux or Windows as released), or set UNBROWSE_BIN."
    )


def skill_dir() -> Optional[Path]:
    """The skill the package carries, else the one in the repository this runs from."""
    repo = [HERE.parents[3] / "skills" / "unbrowse"] if len(HERE.parents) > 3 else []
    for d in [HERE / "skill", *repo]:
        if (d / "SKILL.md").exists():
            return d
    return None


def route(args: List[str]) -> Tuple[str, List[str]]:
    """Which program a command goes to, and with what."""
    if args and args[0] == "start":
        return "unbrowse-node", args[1:]
    if args and args[0] in NODE_COMMANDS:
        return "unbrowse-node", args
    return "unb", args


def install_skill(to: Optional[str] = None) -> Path:
    source = skill_dir()
    if source is None:
        raise SystemExit("unbrowse: this package carries no skill")
    dest = Path(to) if to else Path.home() / ".claude" / "skills" / "unbrowse"
    # Replaced whole: a file an earlier skill of this name left would read as part of this one.
    shutil.rmtree(dest, ignore_errors=True)
    shutil.copytree(source, dest)
    return dest


def make_runnable(d: Path, programs) -> None:
    """A wheel may be unpacked without the programs' mode."""
    for p in programs:
        f = d / exe(p)
        try:
            if f.exists() and not os.access(f, os.X_OK):
                f.chmod(f.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
        except OSError:
            pass


def open_app() -> int:
    """Opens the window, which starts the node itself when none is running."""
    app = app_bundle()
    if app is not None:
        make_runnable(app / "Contents" / "MacOS", (*PROGRAMS, "unbrowse-window"))
        try:
            return subprocess.call(["open", str(app)])
        except OSError as e:
            print(f"unbrowse: can't open {app} ({e.strerror})", file=sys.stderr)
            return 1
    d = bin_dir()
    window = d / exe("unbrowse-window") if d else None
    if window is None or not window.exists():
        print(f"unbrowse: there's no Unbrowse app here. {missing('The window')}", file=sys.stderr)
        return 1
    make_runnable(d, (*PROGRAMS, "unbrowse-window"))
    # On its own: the window outlives this command, as an app opened from a launcher would.
    flags = {"creationflags": subprocess.DETACHED_PROCESS | subprocess.CREATE_NEW_PROCESS_GROUP} if WINDOWS else {"start_new_session": True}
    try:
        subprocess.Popen([str(window)], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, **flags)
    except OSError as e:
        print(f"unbrowse: can't open {window} ({e.strerror})", file=sys.stderr)
        return 1
    return 0


def run(program: str, args: List[str]) -> int:
    d = bin_dir()
    path = str(d / exe(program)) if d else (shutil.which(program) or program)
    if d:
        make_runnable(d, PROGRAMS)
    try:
        # Windows has no exec: the program runs as a child, and its exit code is this one's.
        if WINDOWS:
            return subprocess.call([path, *args])
        os.execv(path, [path, *args])
    except OSError as e:
        print(f"unbrowse: can't run {program} ({e.strerror}). {missing(program)}", file=sys.stderr)
        return 127
    return 0  # not reached: execv replaced this process


def main(argv: Optional[List[str]] = None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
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
    program, rest = route(args)
    return run(program, rest)


if __name__ == "__main__":
    sys.exit(main())
