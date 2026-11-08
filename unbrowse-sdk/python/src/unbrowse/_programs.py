"""Where the programs a release wheel carries are on this machine: on a Mac as ``unbrowse/Unbrowse.app``, the window
with the node and ``unb`` beside it in Contents/MacOS; elsewhere the same programs in ``unbrowse/bin``. The
``unbrowse`` command (``cli.py``) runs them, and ``Unbrowse.start`` (``start.py``) starts the node from here. The same
as the TypeScript package's ``programs.ts``."""

from __future__ import annotations

import os
import re
import stat
import sys
from pathlib import Path
from typing import Iterable, List, Optional, Union

HERE = Path(__file__).resolve().parent
WINDOWS = sys.platform == "win32"


def exe(program: str) -> str:
    """A program's file name here: Windows' end in .exe."""
    return program + ".exe" if WINDOWS else program


def app_version(app: Path) -> List[int]:
    """An app's version from its Info.plist (``CFBundleShortVersionString``), as numbers; empty when it has none."""
    try:
        plist = (app / "Contents" / "Info.plist").read_text()
    except OSError:
        return []
    m = re.search(r"<key>CFBundleShortVersionString</key>\s*<string>([^<]*)</string>", plist)
    return [int(x) for x in re.findall(r"\d+", m.group(1))[:3]] if m else []


def newest_app(places: Iterable[Path]) -> Optional[Path]:
    """Of the apps that exist, the newest by version; the earlier one on a tie. An app this package carries can be
    older than one the owner installed or updated in Applications, and running the older one's programs against the
    newer running node fails (its node tries to start a second node on the same port)."""

    def padded(v: List[int]) -> List[int]:
        return v + [0] * (3 - len(v))

    best: Optional[Path] = None
    for a in places:
        if not (a / "Contents" / "MacOS" / "unbrowse-window").exists():
            continue
        if best is None or padded(app_version(a)) > padded(app_version(best)):
            best = a
    return best


def app_bundle() -> Optional[Path]:
    """The Unbrowse app, on a Mac: ``UNBROWSE_APP``, else the newest of the one this package carries and those
    installed in Applications. ``None`` when there is none."""
    named = os.environ.get("UNBROWSE_APP")
    if named:
        return newest_app([Path(named)])
    if sys.platform != "darwin":
        return None
    return newest_app([HERE / "Unbrowse.app", Path("/Applications/Unbrowse.app"), Path.home() / "Applications" / "Unbrowse.app"])


def bin_dir() -> Optional[Path]:
    """Where the programs are: ``UNBROWSE_BIN``, else inside the Unbrowse app (this package's, else an installed one),
    else this package's ``bin``. ``None`` when none has them, and the programs are then looked up on PATH."""
    named = os.environ.get("UNBROWSE_BIN")
    if named:
        return Path(named)
    app = app_bundle()
    dirs = [app / "Contents" / "MacOS"] if app else []
    return next((d for d in [*dirs, HERE / "bin"] if (d / exe("unbrowse-node")).exists()), None)


def node_program(program: Union[str, Path, None] = None) -> Optional[Path]:
    """The ``unbrowse-node`` program to start: ``program`` when one is named (and ``None`` when it isn't there, rather
    than another in its place), else the one in ``bin_dir()``."""
    if program is not None:
        named = Path(program)
        return named if named.exists() else None
    d = bin_dir()
    found = d / exe("unbrowse-node") if d else None
    return found if found is not None and found.exists() else None


def make_runnable(d: Path, programs: Iterable[str]) -> None:
    """A wheel may be unpacked without the programs' mode."""
    for p in programs:
        f = d / exe(p)
        try:
            if f.exists() and not os.access(f, os.X_OK):
                f.chmod(f.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
        except OSError:
            # Read-only: they keep the mode they came with, and running one says so if that isn't enough.
            continue
