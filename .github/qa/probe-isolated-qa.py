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
os.umask(0o077)
command = [sys.executable, "-I", str(helper)]
incoming, package, output = sys.argv[1:]
digest = "710e566c9eba38db76a58e5c3895da0b283162cc6ecdba0e8706a934b53bf81c"
archive = Path(incoming).parent / "verified-build.tar"
subprocess.run([*command, "take-artifact", incoming, "node-build.tar", str(archive)], check=True)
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
    raw = subprocess.check_output(
        [*command, "start-qa", str(scratch), "17963", str(config_path), "--sdk-package", package],
        text=True, timeout=540,
    )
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
subprocess.run([*command, "copy-picture", str(scratch), f"steps/{picture}", output], check=True)
assert Path(output).stat().st_size > 10_000
sdk = call(config["qa"], "terminal", {"program": "unbrowse", "args": ["where"], "timeout": 30}, canary)
assert "exit 0" in repr(sdk), repr(sdk)[:700]
print("ISOLATED_QA_OK real QA bootstrap, signed app MCP, terminal MCP, SDK, and native window MCP crossed the guest boundary", flush=True)

gate = private / "gate.json"
try:
    subprocess.run([*command, "start-gate", str(scratch), "17970", str(gate)], check=True, timeout=540)
except subprocess.SubprocessError:
    log = scratch / "gate-17970.log"
    if log.is_file():
        print(log.read_text()[-3000:])
    raise
assert call(json.loads(gate.read_text())["mcpServers"]["unbrowse"], "unbrowse_whoami", {}, canary)
print("ISOLATED_GATE_OK the existing gate bootstrap opened its bank MCP under the guest identity")

if os.environ.get("OPENCODE_CHATGPT_CREDENTIAL_URL"):
    launcher = Path(__file__).resolve().parents[1] / "scripts/agent_cli.py"
    check = subprocess.run(
        [sys.executable, "-I", str(launcher), "-p",
         "Call unbrowse_whoami once, and report whether this node recognizes the QA agent.",
         "--output-format", "stream-json", "--strict-mcp-config", "--mcp-config", str(config_path),
         "--tools", "", "--allowedTools", "mcp__unbrowse__unbrowse_whoami",
         "--max-turns", "4", "--max-budget-usd", "0.25", "--no-session-persistence"],
        text=True, capture_output=True, timeout=180,
    )
    assert check.returncode == 0, check.stderr[-1000:]
    events = [json.loads(line) for line in check.stdout.splitlines() if line.startswith("{")]
    result = next(event for event in events if event["type"] == "result")
    assert result["agent_cli"]["model"] == "openai/gpt-6.2-sol#ultrafast-high"
    assert any(
        block.get("name") == "mcp__unbrowse__unbrowse_whoami"
        for event in events if event["type"] == "assistant"
        for block in event.get("message", {}).get("content", [])
    )
    assert any(
        block["type"] == "tool_result" and block["is_error"] is False
        for event in events if event["type"] == "user"
        for block in event.get("message", {}).get("content", [])
    )
    print("LIVE_SUBSCRIPTION_OK real scoped credential used by OpenCode GPT-6.2 Sol High with Ultrafast requested and a signed guest MCP result")
