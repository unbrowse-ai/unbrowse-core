#!/usr/bin/env python3
"""Prepare PR-built executables for a trusted macOS QA job.

Only the pinned workflow and its trusted checkout call this helper. The
archive and the processes started from its contents belong to the PR.
"""

import argparse
import hashlib
import os
import re
import shutil
import stat
import subprocess
import tarfile
import tempfile
from pathlib import Path, PurePosixPath


PROGRAMS = {
    "unbrowse-node": "unbrowse-node/target/debug/unbrowse-node",
    "unb": "unbrowse-node/target/debug/unb",
    "agent-browser": "unbrowse-browser/cli/target/debug/agent-browser",
    "unbrowse-window": "unbrowse-node/window/zig-out/bin/unbrowse-window",
}
MAX_PROGRAM_BYTES = 768 * 1024 * 1024
GUEST = "nobody"
GUEST_PATH = "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin"
QA_ENV = (
    "UNBROWSE_NODE", "UNBROWSE_AGENT_TOKEN", "UNBROWSE_HOME", "UNBROWSE_DEVNET_PORT",
    "UNBROWSE_REPORTS", "UNBROWSE_REPORTS_URL", "UNBROWSE_TELEMETRY", "UNBROWSE_TELEMETRY_URL",
    "AGENT_BROWSER_FILE_ROOT", "QA_CHROME", "QA_FIXTURES", "QA_SHOTS", "QA_WORK", "PORT",
)


def unpack_build(archive, digest, build):
    """Copy a fixed set of executable contents and assign their own permissions."""
    if not re.fullmatch(r"[a-f0-9]{64}", digest):
        raise ValueError("the build digest must be a lowercase SHA-256")
    if archive.stat().st_size > len(PROGRAMS) * MAX_PROGRAM_BYTES:
        raise ValueError("the build archive is too large")
    paths = {source: name for name, source in PROGRAMS.items()}
    seen = set()
    with archive.open("rb") as stream:
        checksum = hashlib.sha256()
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            checksum.update(chunk)
        if checksum.hexdigest() != digest:
            raise ValueError("the build archive digest differs from the build job")
        stream.seek(0)
        with tarfile.open(fileobj=stream, mode="r:") as tar:
            for member in tar:
                name = PurePosixPath(member.name)
                if name.is_absolute() or ".." in name.parts or not (member.isdir() or member.isfile()):
                    raise ValueError("the build archive contains an unsafe member")
                if member.isdir() or str(name) not in paths:
                    continue
                program = paths[str(name)]
                if program in seen or member.sparse is not None or not 0 < member.size <= MAX_PROGRAM_BYTES:
                    raise ValueError(f"invalid build member for {program}")
                seen.add(program)
                with tar.extractfile(member) as source, (build / program).open("xb") as output:
                    shutil.copyfileobj(source, output, length=1024 * 1024)
                (build / program).chmod(0o555)
    missing = PROGRAMS.keys() - seen
    if missing:
        raise ValueError(f"the build is missing {', '.join(sorted(missing))}")


def user_switch(home, build):
    # sudo receives a small env, and env -i constructs the guest's entire environment.
    guest_env = {
        "PATH": GUEST_PATH,
        "HOME": str(home),
        "TMPDIR": str(home / "tmp"),
        "UNBROWSE_BROWSER": str(build / "agent-browser"),
        "QA_PROGRAMS": str(build),
        "QA_WINDOW": str(build / "unbrowse-window"),
    }
    guest_env.update({name: os.environ[name] for name in QA_ENV if name in os.environ})
    return [
        "/usr/bin/sudo", "-n", "-u", GUEST, "/usr/bin/env", "-i",
        *(f"{name}={value}" for name, value in guest_env.items()),
    ]


def stage(archive, digest):
    scratch = Path(tempfile.mkdtemp(prefix="unbrowse-pr-guest.", dir="/private/tmp"))
    build = scratch / "build"
    home = scratch / "guest"
    try:
        build.mkdir(mode=0o755)
        home.mkdir(mode=0o700)
        (home / "tmp").mkdir(mode=0o700)
        unpack_build(archive, digest, build)
        build.chmod(0o755)
        scratch.chmod(0o755)
        subprocess.run(["/usr/bin/sudo", "-n", "/usr/sbin/chown", "-R", GUEST, str(home)], check=True)
    except BaseException:
        shutil.rmtree(scratch)
        raise
    return scratch


def run_guest(scratch, program, args):
    scratch = scratch.resolve(strict=True)
    information = scratch.stat()
    if (scratch.parent != Path("/private/tmp") or not scratch.name.startswith("unbrowse-pr-guest.")
            or information.st_uid != os.geteuid()
            or stat.S_IMODE(information.st_mode) != 0o755):
        raise ValueError("expected a runner-owned PR build directory")
    home, build = scratch / "guest", scratch / "build"
    command = [str(build / program), *args]
    os.chdir(scratch)
    os.execve("/usr/bin/sudo", [*user_switch(home, build), *command], {"PATH": GUEST_PATH})


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subcommands = parser.add_subparsers(dest="operation", required=True)
    staging = subcommands.add_parser("stage")
    staging.add_argument("archive", type=Path)
    staging.add_argument("sha256")
    running = subcommands.add_parser("run")
    running.add_argument("scratch", type=Path)
    running.add_argument("program", choices=PROGRAMS)
    running.add_argument("args", nargs=argparse.REMAINDER)
    options = parser.parse_args()
    try:
        if options.operation == "stage":
            print(stage(options.archive, options.sha256))
        else:
            run_guest(options.scratch, options.program, options.args)
    except (ValueError, OSError, subprocess.CalledProcessError, tarfile.TarError) as error:
        parser.exit(2, f"pr_guest: {error}\n")


if __name__ == "__main__":
    main()
