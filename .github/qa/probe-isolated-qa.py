import json
import os
import subprocess
import sys
import uuid
from pathlib import Path


def call(server, name, args, canary):
    requests = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize",
         "params": {"protocolVersion": "2025-11-25", "capabilities": {},
                    "clientInfo": {"name": "fixture", "version": "1"}}},
        {"jsonrpc": "2.0", "method": "notifications/initialized"},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/call",
         "params": {"name": name, "arguments": args}},
    ]
    process = subprocess.run(
        [server["command"], *server["args"]],
        input="\n".join(map(json.dumps, requests)) + "\n", text=True, capture_output=True,
        env={**os.environ, **server["env"], "OPENAI_API_KEY": canary}, timeout=150, check=True,
    )
    messages = [json.loads(line) for line in process.stdout.splitlines()]
    result = next(message["result"] for message in messages if message.get("id") == 2)
    assert canary not in process.stdout + process.stderr
    assert not result.get("isError"), str(result.get("content"))[:1000]
    return result["content"]


helper = Path(__file__).with_name("pr_guest.py").resolve()
command = [sys.executable, "-I", str(helper)]
archive, output = sys.argv[1:]
digest = "710e566c9eba38db76a58e5c3895da0b283162cc6ecdba0e8706a934b53bf81c"
scratch = Path(subprocess.check_output([*command, "stage", archive, digest], text=True).strip())
private = scratch / "runner"
private.mkdir(mode=0o700)
canary = uuid.uuid4().hex
fixture_file = private / "provider-fixture"
fixture_file.write_text(canary)
sudo = ["/usr/bin/sudo", "-n", "-u", "nobody"]
assert subprocess.run([*sudo, "/bin/test", "-r", str(fixture_file)]).returncode == 1
assert subprocess.run([*sudo, "/bin/test", "-w", str(scratch / "build/unb")]).returncode == 1

config_path = private / "mcp.json"
try:
    raw = subprocess.check_output([*command, "start-qa", str(scratch), "17963", str(config_path)], text=True, timeout=540)
except subprocess.SubprocessError:
    log = scratch / "qa-bootstrap.log"
    if log.is_file():
        print(log.read_text()[-3000:])
    raise
runtime = json.loads(raw)
config = json.loads(config_path.read_text())["mcpServers"]
assert call(config["unbrowse"], "unbrowse_whoami", {}, canary)
assert call(config["qa"], "terminal", {"program": "unb", "args": ["whoami"], "timeout": 30}, canary)
reply = call(config["qa"], "window", {"action": "open", "wait_s": 5}, canary)
assert "window is open" in repr(reply)
shots = Path(runtime["QA_SHOTS"]) / "steps"
files = subprocess.check_output([*sudo, "/bin/ls", str(shots)], text=True)
picture = next(name for name in files.splitlines() if name.endswith("-window-open.png"))
with open(output, "wb") as destination:
    subprocess.run([*sudo, "/bin/cat", str(shots / picture)], stdout=destination, check=True)
assert Path(output).stat().st_size > 10_000
print("ISOLATED_QA_OK real QA bootstrap, signed app MCP, terminal MCP, and native window MCP all crossed the guest boundary")
