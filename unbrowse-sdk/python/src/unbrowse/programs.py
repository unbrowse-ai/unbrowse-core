"""Where the programs a release wheel carries are on this machine: the node, ``unb``, the browser program and the
window, and the agent skill. A release packs them on a Mac as ``unbrowse/Unbrowse.app`` (the window with the node and
``unb`` beside it in Contents/MacOS) and elsewhere in ``unbrowse/bin``; a wheel without them is the client alone. Both
the ``unbrowse`` command (``cli``) and the client's start (``start``) find them here."""

from __future__ import annotations

import os
import stat
import sys
from pathlib import Path
from typing import Optional, Union

HERE = Path(__file__).resolve().parent
WINDOWS = sys.platform == "win32"


def exe(program: str) -> str:
    """A program's file name here: Windows' end in .exe."""
    return program + ".exe" if WINDOWS else program


def app_bundle() -> Optional[Path]:
    """The Unbrowse app, on a Mac: ``UNBROWSE_APP``, else the one this package carries, else one installed in
    Applications. ``None`` when there is none."""
    env = os.environ.get("UNBROWSE_APP")
    if not env and sys.platform != "darwin":
        return None
    places = [Path(env)] if env else [HERE / "Unbrowse.app", Path("/Applications/Unbrowse.app"), Path.home() / "Applications" / "Unbrowse.app"]
    return next((a for a in places if (a / "Contents" / "MacOS" / "unbrowse-window").exists()), None)


def bin_dir() -> Optional[Path]:
    """Where the programs are: ``UNBROWSE_BIN``, else inside the Unbrowse app (this package's, else an installed one),
    else this package's ``bin``. ``None`` when none has them, and the programs are then looked up on PATH."""
    env = os.environ.get("UNBROWSE_BIN")
    if env:
        return Path(env)
    app = app_bundle()
    dirs = [app / "Contents" / "MacOS"] if app else []
    return next((d for d in [*dirs, HERE / "bin"] if (d / exe("unbrowse-node")).exists()), None)


def node_program(program: Union[str, Path, None] = None) -> Optional[Path]:
    """The ``unbrowse-node`` program on this machine: ``program`` when it's named (None when it isn't there: a program
    asked for by path is never swapped for another), else ``UNBROWSE_BIN``'s, else this package's."""
    if program:
        named = Path(program)
        return named if named.exists() else None
    d = bin_dir()
    found = d / exe("unbrowse-node") if d else None
    return found if found is not None and found.exists() else None


def make_runnable(*files: Path) -> None:
    """Gives each of ``files`` that is there but not runnable its run mode: a wheel may be unpacked without it. Raises
    the ``OSError`` when a mode can't be given, since the program couldn't run either."""
    for f in files:
        if f.exists() and not os.access(f, os.X_OK):
            f.chmod(f.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)


def missing_programs_hint(what: str) -> str:
    """What to say when the programs aren't here."""
    return (
        f"{what} comes in the wheel for this machine, and this one is the client alone. Install unbrowse on a "
        "supported machine (macOS, Linux or Windows as released), or set UNBROWSE_BIN."
    )


def _source_skill() -> Optional[Path]:
    # Run from a source checkout (src/unbrowse inside unbrowse-sdk/python), the skill is the repository's own; an
    # installed package has no src folder above it, and never looks outside itself.
    if HERE.parent.name != "src" or len(HERE.parents) < 4:
        return None
    return HERE.parents[3] / "skills" / "unbrowse"


def skill_dir() -> Optional[Path]:
    """The skill the package carries, else, run from a source checkout, the repository's."""
    for d in (HERE / "skill", _source_skill()):
        if d is not None and (d / "SKILL.md").exists():
            return d
    return None


__all__ = ["HERE", "WINDOWS", "exe", "app_bundle", "bin_dir", "node_program", "make_runnable", "missing_programs_hint", "skill_dir"]
