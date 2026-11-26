#!/usr/bin/env python3
"""Prepare PR-built executables for a trusted macOS QA job.

Only the pinned workflow and its trusted checkout call this helper. The
archive and the processes started from its contents belong to the PR.
"""

import argparse
import base64
import hashlib
import json
import os
import re
import runpy
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path, PurePosixPath


PROGRAMS = {
    "unbrowse-node": "unbrowse-node/target/debug/unbrowse-node",
    "unb": "unbrowse-node/target/debug/unb",
    "agent-browser": "unbrowse-browser/cli/target/debug/agent-browser",
    "unbrowse-window": "unbrowse-node/window/zig-out/bin/unbrowse-window",
}
MAX_PROGRAM_BYTES = 768 * 1024 * 1024
MAX_BUILD_BYTES = len(PROGRAMS) * MAX_PROGRAM_BYTES
MAX_SDK_BYTES = 64 * 1024 * 1024
MAX_SKILL_BYTES = 256 * 1024
ARTIFACT_BYTES = {
    "node-build.tar": MAX_BUILD_BYTES,
    "pr-npm.tgz": MAX_SDK_BYTES,
    "pr-skills.tar": MAX_SDK_BYTES,
}
GUEST = "nobody"
GUEST_PATH = "/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin"
SUDO_ENV = {"PATH": GUEST_PATH}
NODE_TOKEN = re.compile(r"unb_[a-f0-9]{48}")
SKILL_DESCRIPTION = re.compile(r"skills/([a-z0-9][a-z0-9-]{0,63})/SKILL\.md")
QA_ENV = (
    "UNBROWSE_NODE", "UNBROWSE_AGENT_TOKEN", "UNBROWSE_HOME", "UNBROWSE_DEVNET_PORT",
    "UNBROWSE_REPORTS", "UNBROWSE_REPORTS_URL", "UNBROWSE_TELEMETRY", "UNBROWSE_TELEMETRY_URL",
    "AGENT_BROWSER_FILE_ROOT", "QA_CHROME", "QA_FIXTURES", "QA_SHOTS", "QA_WORK", "QA_NPM_CLI", "PORT",
)
PNG = b"\x89PNG\r\n\x1a\n"
MAX_PICTURE_BYTES = 16 * 1024 * 1024
WINDOW_PICTURE = re.compile(r"; picture(?: \([^\r\n)]+\))?: ([^\r\n]+)\Z")
DELAYED_WINDOW_PICTURE = re.compile(r"^the window will be pictured in \S+ s, at ([^\r\n]+): carry on\b")


def staged_program(build, name):
    # The node auto-launches a sibling window. QA opens the separate build through its window tool.
    if name == "unbrowse-window":
        return build / "window" / name
    return build / name


def unpack_build(archive, digest, build):
    """Copy a fixed set of executable contents and assign their own permissions."""
    if not re.fullmatch(r"[a-f0-9]{64}", digest):
        raise ValueError("the build digest must be a lowercase SHA-256")
    if archive.stat().st_size > MAX_BUILD_BYTES:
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
                destination = staged_program(build, program)
                if destination.parent != build:
                    destination.parent.mkdir(mode=0o755)
                    destination.parent.chmod(0o755)
                with tar.extractfile(member) as source, destination.open("xb") as output:
                    shutil.copyfileobj(source, output, length=1024 * 1024)
                destination.chmod(0o555)
    missing = PROGRAMS.keys() - seen
    if missing:
        raise ValueError(f"the build is missing {', '.join(sorted(missing))}")


def user_switch(home, build, overrides=None):
    # sudo receives a small env, and env -i constructs the guest's entire environment.
    guest_env = {
        "PATH": f"{home.parent / 'kit'}:{GUEST_PATH}",
        "HOME": str(home),
        "TMPDIR": str(home / "tmp"),
        "UNBROWSE_BROWSER": str(build / "agent-browser"),
        "QA_PROGRAMS": str(build),
        "QA_WINDOW": str(staged_program(build, "unbrowse-window")),
    }
    guest_env.update({name: os.environ[name] for name in QA_ENV if name in os.environ})
    guest_env.update(overrides or {})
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


def checked_scratch(scratch):
    scratch = scratch.resolve(strict=True)
    information = scratch.stat()
    if (scratch.parent != Path("/private/tmp") or not scratch.name.startswith("unbrowse-pr-guest.")
            or information.st_uid != os.geteuid()
            or stat.S_IMODE(information.st_mode) != 0o755):
        raise ValueError("expected a runner-owned PR build directory")
    return scratch


def run_guest(scratch, program, args):
    scratch = checked_scratch(scratch)
    home, build = scratch / "guest", scratch / "build"
    command = [str(staged_program(build, program)), *args]
    if program == "qa_tools":
        if args:
            command = [sys.executable, "-I", str(scratch / "kit/qa_tools.py"), *args]
        else:
            command = [sys.executable, "-I", str(scratch / "kit/pr_guest.py"), "serve-qa"]
    os.chdir(scratch)
    os.execve("/usr/bin/sudo", [*user_switch(home, build), *command], SUDO_ENV)


def unbrowse_mcp(scratch, port, token, node_home):
    """Make the server command on the trusted side of the boundary."""
    if not NODE_TOKEN.fullmatch(token):
        raise ValueError("the QA node did not produce a valid agent key")
    return {
        "command": sys.executable,
        "args": ["-I", str(Path(__file__).resolve()), "run", str(scratch), "unb", "mcp"],
        "env": {
            "UNBROWSE_HOME": str(node_home),
            "UNBROWSE_NODE": f"http://127.0.0.1:{port}",
            "UNBROWSE_AGENT_TOKEN": token,
        },
    }


def qa_mcp_config(scratch, port, token):
    unbrowse = unbrowse_mcp(scratch, port, token, scratch / "guest/node")
    qa = {
        "command": unbrowse["command"],
        "args": [*unbrowse["args"][:-2], "qa_tools"],
        "env": {**unbrowse["env"], **qa_runtime(scratch)},
    }
    return {"mcpServers": {
        "unbrowse": unbrowse, "qa": qa,
    }}


def qa_runtime(scratch):
    home = scratch / "guest"
    return {
        "QA_FIXTURES": str(scratch / "kit/fixtures"),
        "QA_CHROME": str(home / "qa-chrome"),
        "QA_WORK": str(home / "work"),
        "QA_SHOTS": str(home / "shots"),
        "QA_NPM_CLI": str(home / "npm/package/dist/cli.js"),
    }


def check_port(port):
    if not 1024 <= port <= 65533 or port in (7787, 7788):
        raise ValueError("the QA port must leave room for its devnet and avoid the owner's node")


def guest_kit(scratch):
    kit = scratch / "kit"
    kit.mkdir(mode=0o755, exist_ok=True)
    kit.chmod(0o755)
    return kit


def start_qa(scratch, port, output, sdk_package=None):
    """Run the existing QA bootstrap as the guest and keep its files out of the runner's environment."""
    scratch = checked_scratch(scratch)
    check_port(port)
    kit = guest_kit(scratch)
    sources = Path(__file__).resolve().parent
    for name in ("start-node.sh", "qa_tools.py", "pr_guest.py"):
        shutil.copyfile(sources / name, kit / name)
        (kit / name).chmod(0o644)
    shutil.copytree(sources / "fixtures", kit / "fixtures")
    if sdk_package:
        node = shutil.which("node")
        if not node:
            raise ValueError("the QA SDK needs Node.js")
        (kit / "node").symlink_to(Path(node).resolve())
    home, build = scratch / "guest", scratch / "build"
    switch = user_switch(home, build, {
        "PORT": str(port),
        "AGENT_BROWSER_FILE_ROOT": str(home / "shots"),
        "GITHUB_ENV": str(home / "qa-start.env"),
    })

    def guest(*args, **kwargs):
        return subprocess.run([*switch, *args], cwd=scratch, env=SUDO_ENV, check=True, **kwargs)

    # Never stream guest stdout into a runner step's workflow command parser.
    log = scratch / "qa-bootstrap.log"
    with open(log, "xb", opener=owner_only) as bootstrap:
        guest("/bin/mkdir", "-p", str(home / "shots"), stdout=bootstrap, stderr=bootstrap, timeout=30)
        if sdk_package:
            # The package is PR data. Feed it into a tar process that has already dropped to the guest user.
            sdk_dir = str(home / "npm")
            guest("/bin/mkdir", sdk_dir, stdout=bootstrap, stderr=bootstrap, timeout=30)
            with sdk_package.open("rb") as package:
                guest("/usr/bin/tar", "-xzf", "-", "-C", sdk_dir, stdin=package,
                      stdout=bootstrap, stderr=bootstrap, timeout=30)
            guest("/bin/test", "-f", qa_runtime(scratch)["QA_NPM_CLI"], timeout=10)
        guest("/bin/sh", str(kit / "start-node.sh"), str(build / "unbrowse-node"), str(build / "unb"),
              str(home / "node"), stdout=bootstrap, stderr=bootstrap, timeout=900)
    key = guest("/usr/bin/head", "-c", "64", str(home / "node/token"),
                capture_output=True, text=True, timeout=10).stdout.strip()
    chrome = guest("/usr/bin/head", "-c", "4096", str(home / "node/chromium"),
                   capture_output=True, text=True, timeout=10).stdout.strip()
    if not Path(chrome).is_absolute() or "\n" in chrome:
        raise ValueError("the QA node did not produce a browser path")
    # The path comes from the guest. Resolve it and execute it only inside the guest.
    guest("/bin/ln", "-s", chrome, str(home / "qa-chrome"), timeout=10)
    with open(output, "x", opener=owner_only) as config:
        json.dump(qa_mcp_config(scratch, port, key), config)
    setup = guest("/usr/bin/head", "-c", "8192", str(home / "qa-start.env"),
                  capture_output=True, text=True, timeout=10).stdout.splitlines()
    return {**qa_runtime(scratch), "VAULT_READY": "yes" if "VAULT_READY=yes" in setup else "no"}


def owner_only(path, flags):
    return os.open(path, flags, 0o600)


def start_gate(scratch, port, output, token_only=False):
    """Start a bank scratch node and construct its model-facing MCP config on the runner."""
    scratch = checked_scratch(scratch)
    check_port(port)
    kit = guest_kit(scratch)
    bootstrap = kit / "scratch-node.sh"
    if not bootstrap.exists():
        source = Path(__file__).resolve().parents[2] / "test-banks/popular-sites/scratch-node.sh"
        shutil.copyfile(source, bootstrap)
        bootstrap.chmod(0o644)
        (scratch / "debug").symlink_to(scratch / "build", target_is_directory=True)
    node = shutil.which("node")
    if not node:
        raise ValueError("the gate needs Node.js for its signing sandbox")
    home = scratch / "guest"
    folder = home / f"gate-{port}"
    switch = user_switch(home, scratch / "build", {
        "PORT": str(port),
        "NODE": str(scratch / "debug/unbrowse-node"),
        "BROWSER_PROGRAM": str(scratch / "build/agent-browser"),
        "SIGNING_PROGRAM": str(Path(node).resolve()),
    })
    log = scratch / f"gate-{port}.log"
    with open(log, "xb", opener=owner_only) as evidence:
        subprocess.run([*switch, "/bin/sh", str(bootstrap), str(folder)],
                       cwd=scratch, env=SUDO_ENV, stdout=evidence, stderr=evidence, check=True, timeout=820)
    token = subprocess.check_output([*switch, "/usr/bin/head", "-c", "64", str(folder / "token")],
                                    cwd=scratch, env=SUDO_ENV, text=True, timeout=10).strip()
    config = {"mcpServers": {"unbrowse": unbrowse_mcp(scratch, port, token, folder / "home/node")}}
    with open(output, "x", opener=owner_only) as path:
        if token_only:
            path.write(token + "\n")
        else:
            json.dump(config, path)


def stop_gate(scratch, port):
    scratch = checked_scratch(scratch)
    check_port(port)
    home = scratch / "guest"
    script = 'read -r pid < "$1" || exit 0; case "$pid" in ""|0*|*[!0-9]*) exit 2;; esac; kill "$pid"'
    # The saved PID belongs to the guest. The same identity must send the signal.
    subprocess.run([*user_switch(home, scratch / "build"), "/bin/sh", "-c", script,
                    "stop-gate", str(home / f"gate-{port}/node.pid")],
                   cwd=scratch, env=SUDO_ENV, timeout=10, check=True)


def gate_launch_count(scratch, port):
    scratch = checked_scratch(scratch)
    check_port(port)
    home = scratch / "guest"
    log = home / f"gate-{port}/guard.log"
    return subprocess.check_output([
        *user_switch(home, scratch / "build"), "/usr/bin/awk",
        r"/^chrome_(headless|headed)_launch([[:space:]]|$)/ { n++ } END { print n+0 }",
        str(log),
    ], cwd=scratch, env=SUDO_ENV, text=True, stderr=subprocess.PIPE, timeout=10).strip()


def take_artifact(directory, member, destination):
    """Copy a single blob from an Actions artifact without extracting its paths or modes."""
    expected_size = ARTIFACT_BYTES[member]
    archives = list(directory.iterdir())
    if len(archives) != 1 or not archives[0].is_file() or archives[0].is_symlink():
        raise ValueError("expected one raw Actions artifact blob")
    if archives[0].stat().st_size > expected_size:
        raise ValueError("the Actions artifact blob is too large")
    with zipfile.ZipFile(archives[0]) as bundle:
        entries = bundle.infolist()
        if len(entries) != 1 or entries[0].filename != member:
            raise ValueError(f"the Actions artifact must contain only {member}")
        entry = entries[0]
        if not 0 < entry.file_size <= expected_size or stat.S_ISLNK(entry.external_attr >> 16):
            raise ValueError("the Actions artifact member must be a bounded regular file")
        with bundle.open(entry) as source, open(destination, "xb", opener=owner_only) as output:
            shutil.copyfileobj(source, output, length=1024 * 1024)


def take_skills(archive, directory):
    """Install only Markdown skill descriptions into an otherwise empty project."""
    with tarfile.open(archive, mode="r:") as bundle:
        for member in bundle:
            match = SKILL_DESCRIPTION.fullmatch(member.name)
            if not match:
                continue
            if not member.isfile() or not 0 < member.size <= MAX_SKILL_BYTES or member.sparse is not None:
                raise ValueError("a skill description must be a bounded regular file")
            target = directory / match[1]
            target.mkdir()
            with bundle.extractfile(member) as source, open(target / "SKILL.md", "xb", opener=owner_only) as output:
                shutil.copyfileobj(source, output)
    if not any(directory.iterdir()):
        raise ValueError("the pull request did not supply any skill descriptions")


def read_picture(root, name):
    """Read a bounded, regular PNG as the guest. No directory or file link is followed."""
    path = PurePosixPath(name)
    if path.is_absolute() or ".." in path.parts or path.parent not in (PurePosixPath("."), PurePosixPath("steps")):
        raise ValueError("the picture must be in the QA screenshot directory")
    if path.suffix != ".png":
        raise ValueError("the QA picture must be a PNG")

    directory = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        if path.parent.name:
            steps = os.open(path.parent.name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=directory)
            os.close(directory)
            directory = steps
        fd = os.open(path.name, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW, dir_fd=directory)
        with os.fdopen(fd, "rb") as picture:
            info = os.fstat(picture.fileno())
            if not stat.S_ISREG(info.st_mode) or not len(PNG) <= info.st_size <= MAX_PICTURE_BYTES:
                raise ValueError("the QA picture must be a bounded regular file")
            content = picture.read(MAX_PICTURE_BYTES + 1)
            if len(content) > MAX_PICTURE_BYTES or not content.startswith(PNG):
                raise ValueError("the QA picture must be a bounded PNG")
            return content
    finally:
        os.close(directory)


def picture_block(shots, path):
    name = Path(path).relative_to(shots)
    picture = read_picture(shots, name.as_posix())
    return {"type": "image", "mimeType": "image/png", "data": base64.b64encode(picture).decode("ascii")}


def attach_window_picture(message, reply, shots, scheduled):
    """Attach the window's completed screenshot to its successful tool reply."""
    if message.get("method") != "tools/call" or (message.get("params") or {}).get("name") != "window":
        return
    result = reply.get("result")
    if not result or result.get("isError"):
        return
    blocks = result.get("content", [])
    if len(blocks) != 1 or blocks[0].get("type") != "text":
        return
    text = blocks[0]["text"]
    delayed = DELAYED_WINDOW_PICTURE.search(text)
    if delayed:
        scheduled.add(delayed[1])
        return
    match = WINDOW_PICTURE.search(text)
    if match:
        try:
            blocks.append(picture_block(shots, match[1]))
        except (OSError, ValueError):
            pass


def read_scheduled_picture(message, shots, scheduled):
    path = message["params"].get("arguments", {}).get("path")
    content = []
    try:
        if not isinstance(path, str) or path not in scheduled:
            raise ValueError("no delayed window picture was scheduled at that path")
        content.append(picture_block(shots, path))
        text = f"delayed window picture: {path}"
    except (OSError, ValueError):
        text = "no delayed window picture is available at that path"
    return {"jsonrpc": "2.0", "id": message["id"], "result": {
        "content": [{"type": "text", "text": text}, *content], "isError": not content,
    }}


def serve_qa():
    # This runs in the guest, from the same pinned QA kit as the original MCP server.
    qa = runpy.run_path(str(Path(__file__).with_name("qa_tools.py")))
    steps = qa["SHOTS"]
    scheduled = set()
    window_tool = next(tool for tool in qa["TOOLS"] if tool["name"] == "window")
    properties = window_tool["inputSchema"]["properties"]
    properties["action"]["enum"].append("read_shot")
    properties["path"] = {"type": "string", "description": "Exact path from a delayed window shot in this session."}
    window_tool["description"] += " Use read_shot with path to see a delayed window picture once it has been taken."
    for directory in (steps, qa["WORK"]):
        directory.mkdir(parents=True, exist_ok=True)
    try:
        for line in sys.stdin:
            try:
                message = json.loads(line)
            except ValueError:
                continue
            if not isinstance(message, dict):
                continue
            params = message.get("params") or {}
            if (message.get("id") is not None and message.get("method") == "tools/call"
                    and params.get("name") == "window" and (params.get("arguments") or {}).get("action") == "read_shot"):
                reply = read_scheduled_picture(message, steps.parent, scheduled)
            else:
                reply = qa["handle"](message)
            if reply is not None:
                attach_window_picture(message, reply, steps.parent, scheduled)
                print(json.dumps(reply), flush=True)
    finally:
        qa["window"]({"action": "close"})


def copy_picture(scratch, name, destination):
    scratch = checked_scratch(scratch)
    home = scratch / "guest"
    data = subprocess.check_output([
        *user_switch(home, scratch / "build"), sys.executable, "-I", str(scratch / "kit/pr_guest.py"),
        "read-picture", str(home / "shots"), name,
    ], cwd=scratch, env=SUDO_ENV, timeout=20)
    with open(destination, "xb", opener=owner_only) as output:
        output.write(data)


def copy_node_log(scratch, destination, gate_port=None):
    scratch = checked_scratch(scratch)
    home = scratch / "guest"
    if gate_port is not None:
        check_port(gate_port)
    directory = home / ("node" if gate_port is None else f"gate-{gate_port}")
    log = subprocess.check_output([
        *user_switch(home, scratch / "build"), "/usr/bin/tail", "-c", "8388608", str(directory / "node.log"),
    ], cwd=scratch, env=SUDO_ENV, timeout=20)
    with open(destination, "xb", opener=owner_only) as output:
        output.write(re.sub(rb"\bunb_[A-Za-z0-9_.-]+", b"[redacted]", log))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subcommands = parser.add_subparsers(dest="operation", required=True)
    staging = subcommands.add_parser("stage")
    staging.add_argument("archive", type=Path)
    staging.add_argument("sha256")
    running = subcommands.add_parser("run")
    running.add_argument("scratch", type=Path)
    running.add_argument("program", choices=(*PROGRAMS, "qa_tools"))
    running.add_argument("args", nargs=argparse.REMAINDER)
    subcommands.add_parser("serve-qa")
    starting = subcommands.add_parser("start-qa")
    starting.add_argument("scratch", type=Path)
    starting.add_argument("port", type=int)
    starting.add_argument("mcp_config", type=Path)
    starting.add_argument("--sdk-package", type=Path)
    gate = subcommands.add_parser("start-gate")
    gate.add_argument("scratch", type=Path)
    gate.add_argument("port", type=int)
    gate.add_argument("mcp_config", type=Path)
    gate.add_argument("--token-only", action="store_true")
    stop = subcommands.add_parser("stop-gate")
    stop.add_argument("scratch", type=Path)
    stop.add_argument("port", type=int)
    launch_count = subcommands.add_parser("gate-launch-count")
    launch_count.add_argument("scratch", type=Path)
    launch_count.add_argument("port", type=int)
    artifact = subcommands.add_parser("take-artifact")
    artifact.add_argument("directory", type=Path)
    artifact.add_argument("member", choices=ARTIFACT_BYTES)
    artifact.add_argument("destination", type=Path)
    skills = subcommands.add_parser("take-skills")
    skills.add_argument("archive", type=Path)
    skills.add_argument("directory", type=Path)
    copying = subcommands.add_parser("copy-picture")
    copying.add_argument("scratch", type=Path)
    copying.add_argument("name")
    copying.add_argument("destination", type=Path)
    logging = subcommands.add_parser("copy-node-log")
    logging.add_argument("scratch", type=Path)
    logging.add_argument("destination", type=Path)
    logging.add_argument("--gate-port", type=int)
    reading = subcommands.add_parser("read-picture")
    reading.add_argument("root", type=Path)
    reading.add_argument("name")
    options = parser.parse_args()
    try:
        if options.operation == "stage":
            print(stage(options.archive, options.sha256))
        elif options.operation == "run":
            run_guest(options.scratch, options.program, options.args)
        elif options.operation == "serve-qa":
            serve_qa()
        elif options.operation == "start-qa":
            print(json.dumps(start_qa(options.scratch, options.port, options.mcp_config, options.sdk_package)))
        elif options.operation == "start-gate":
            start_gate(options.scratch, options.port, options.mcp_config, options.token_only)
        elif options.operation == "stop-gate":
            stop_gate(options.scratch, options.port)
        elif options.operation == "gate-launch-count":
            print(gate_launch_count(options.scratch, options.port))
        elif options.operation == "take-artifact":
            take_artifact(options.directory, options.member, options.destination)
        elif options.operation == "take-skills":
            take_skills(options.archive, options.directory)
        elif options.operation == "copy-picture":
            copy_picture(options.scratch, options.name, options.destination)
        elif options.operation == "copy-node-log":
            copy_node_log(options.scratch, options.destination, options.gate_port)
        else:
            sys.stdout.buffer.write(read_picture(options.root, options.name))
    except (ValueError, OSError, subprocess.SubprocessError, tarfile.TarError, zipfile.BadZipFile) as error:
        parser.exit(2, f"pr_guest: {error}\n")


if __name__ == "__main__":
    main()
