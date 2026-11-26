import argparse
import json
import os
import shutil
import subprocess
import sys
import tarfile
import threading
import time
from hashlib import file_digest
from pathlib import Path


def measure(server, pid):
    peak = []
    done = threading.Event()

    def sample():
        while not done.is_set():
            value = subprocess.run(["/bin/ps", "-o", "rss=", "-p", str(pid)],
                                   capture_output=True, text=True).stdout.strip()
            if value.isdigit():
                peak.append(int(value))
            done.wait(0.2)

    thread = threading.Thread(target=sample, daemon=True)
    thread.start()
    messages = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize",
         "params": {"protocolVersion": "2025-11-25", "capabilities": {},
                    "clientInfo": {"name": "first-learn-scorecard", "version": "1"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
            "name": "unbrowse_do", "arguments": {
                "goal": "Find Hacker News stories about SQLite",
                "url": "https://hn.algolia.com/?q=sqlite",
                "wait_ms": 90000,
                "budget_usdc": 0,
            },
        }},
    ]
    start = time.monotonic()
    try:
        result = subprocess.run([server["command"], *server["args"]],
                                input="\n".join(map(json.dumps, messages)) + "\n",
                                env={**os.environ, **server["env"]},
                                capture_output=True, text=True, timeout=110, check=True)
    finally:
        elapsed = round((time.monotonic() - start) * 1000)
        done.set()
        thread.join()
    replies = [json.loads(line) for line in result.stdout.splitlines()]
    reply = next(message["result"] for message in replies if message.get("id") == 2)
    return {"tool_wall_ms": elapsed, "node_peak_rss_mib": round(max(peak) / 1024, 2), "reply": reply}


parser = argparse.ArgumentParser()
parser.add_argument("arm", choices=("staging", "candidate", "session-probe"))
parser.add_argument("incoming", type=Path)
parser.add_argument("digest")
parser.add_argument("out", type=Path)
parser.add_argument("port", nargs="?", type=int, default=17963)
args = parser.parse_args()
if args.arm == 'candidate':
    os.umask(0o077)
helper = Path(__file__).with_name("pr_guest.py").resolve()
cli = [sys.executable, "-I", str(helper)]
archive = args.out / "build.tar"
subprocess.run([*cli, "take-artifact", str(args.incoming), "node-build.tar", str(archive)], check=True)
if args.arm == "session-probe":
    with archive.open("rb") as contents:
        if file_digest(contents, "sha256").hexdigest() != args.digest:
            raise ValueError("the build digest differs from the build job")
    browser = args.out / "agent-browser"
    with tarfile.open(archive, mode="r:") as bundle:
        member = bundle.getmember("unbrowse-browser/cli/target/debug/agent-browser")
        if not member.isfile() or member.sparse is not None or not 0 < member.size < 512 * 1024 * 1024:
            raise ValueError("the browser artifact must be a bounded regular file")
        with bundle.extractfile(member) as source, browser.open("xb") as destination:
            shutil.copyfileobj(source, destination)
    browser.chmod(0o555)
    subprocess.run([sys.executable, "-I", str(helper.with_name("probe-browser-session.py")), str(browser),
                    "--compare-guest", "--out", str(args.out / "result.json")], check=True)
    raise SystemExit(0)
scratch = Path(subprocess.check_output([*cli, "stage", str(archive), args.digest], text=True).strip())
config_path = scratch / "mcp.json"
port = args.port
if args.arm == "staging":
    home = scratch / "ordinary-node"
    env = {**os.environ, "PORT": str(port), "GITHUB_ENV": "/dev/null", "GITHUB_ACTIONS": "",
           "UNBROWSE_BROWSER": str(scratch / "build/agent-browser")}
    subprocess.run(["/bin/sh", str(helper.with_name("probe-staging-start-node.sh")),
                    str(scratch / "build/unbrowse-node"), str(scratch / "build/unb"), str(home)],
                   env=env, check=True, timeout=540, stdout=subprocess.DEVNULL)
    config_path = home / "mcp.json"
    pid = int((home / "node.pid").read_text().strip())
else:
    home = scratch / "guest/node"
    subprocess.run([*cli, "start-qa", str(scratch), str(port), str(config_path)],
                   check=True, timeout=540, stdout=subprocess.DEVNULL)
    pid = int(subprocess.check_output(
        ["/usr/bin/sudo", "-n", "-u", "nobody", "/bin/cat", str(home / "node.pid")], text=True,
    ).strip())
try:
    server = json.loads(config_path.read_text())["mcpServers"]["unbrowse"]
    result = measure(server, pid)
    reply = result["reply"]
    data = reply.get("structuredContent") or json.loads(reply["content"][0]["text"])
    result.update({"arm": args.arm, "build_digest": args.digest,
                   "how": data.get("how"), "outcome": data.get("outcome")})
    (args.out / "result.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps({k: v for k, v in result.items() if k != "reply"}))
    if args.arm == "staging":
        log = (home / "node.log").read_bytes()
    else:
        log = subprocess.check_output(["/usr/bin/sudo", "-n", "-u", "nobody", "/bin/cat", str(home / "node.log")])
    (args.out / "node.log").write_bytes(log)
    assert data.get("how") == "learned", "the selected task did not learn a route on the fresh node"
finally:
    kill = ["/bin/kill", "-TERM", str(pid)]
    if args.arm == "candidate":
        kill = ["/usr/bin/sudo", "-n", "-u", "nobody", *kill]
    subprocess.run(kill, check=False)
