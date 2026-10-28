"""`unbrowse`: the one command the package installs. It runs the node and fronts its programs, which a release wheel
carries in `unbrowse/bin`: the node, `unb` and the browser, kept together because each looks for the next beside
itself.

  unbrowse start                  run the node
  unbrowse agent|vault|wallet ...  the node's own commands
  unbrowse skill [dir]            put the agent skill in dir (default ~/.claude/skills/unbrowse)
  unbrowse where                  where the programs are
  unbrowse <anything else>        unb: do, browse, search, call, logins, whoami, connect
"""

import os
import shutil
import stat
import sys
from pathlib import Path
from typing import List, Optional, Tuple

HERE = Path(__file__).resolve().parent
PROGRAMS = ("unbrowse-node", "unb", "agent-browser")
NODE_COMMANDS = {"agent", "vault", "wallet"}
APP = Path("/Applications/Unbrowse.app/Contents/MacOS")

USAGE = """usage: unbrowse start | unbrowse do <goal> [--url <page>] | unbrowse browse <command...> | unbrowse search [words]
       unbrowse call <id> [name=value ...] | unbrowse logins | unbrowse whoami | unbrowse connect
       unbrowse agent new | unbrowse vault ... | unbrowse wallet ... | unbrowse skill [dir] | unbrowse where"""


def bin_dir() -> Optional[Path]:
    """Where the programs are: `UNBROWSE_BIN`, else the ones this package carries, else the Unbrowse app. `None` when
    none has them, and the programs are then looked up on PATH."""
    env = os.environ.get("UNBROWSE_BIN")
    if env:
        return Path(env)
    for d in (HERE / "bin", APP):
        if (d / "unbrowse-node").exists():
            return d
    return None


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


def run(program: str, args: List[str]) -> int:
    d = bin_dir()
    path = str(d / program) if d else (shutil.which(program) or program)
    if d:
        # A wheel may be unpacked without the programs' mode.
        for p in PROGRAMS:
            f = d / p
            try:
                if f.exists() and not os.access(f, os.X_OK):
                    f.chmod(f.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
            except OSError:
                pass
    try:
        os.execv(path, [path, *args])
    except OSError as e:
        print(
            f"unbrowse: can't run {program} ({e.strerror}). This package brings it on Apple silicon Macs; elsewhere, "
            "install the Unbrowse app or set UNBROWSE_BIN.",
            file=sys.stderr,
        )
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
    if args[0] == "skill":
        print(f"the unbrowse skill is in {install_skill(args[1] if len(args) > 1 else None)}")
        return 0
    program, rest = route(args)
    return run(program, rest)


if __name__ == "__main__":
    sys.exit(main())
