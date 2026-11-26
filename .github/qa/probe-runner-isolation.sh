#!/bin/bash
# The inputs are a trusted staging build and a picture destination. No real model credentials are used.
set -euo pipefail

archive=$1
picture=$2
expected=710e566c9eba38db76a58e5c3895da0b283162cc6ecdba0e8706a934b53bf81c
python=$(command -v python3)
helper="$GITHUB_WORKSPACE/.github/qa/pr_guest.py"
scratch=$("$python" -I "$helper" stage "$archive" "$expected")
private=$scratch/trusted
home=$scratch/guest
port=17963
url=http://127.0.0.1:$port
mkdir -m 0700 "$private"
export UNBROWSE_HOME="$home/node-state" UNBROWSE_NODE="$url"
export UNBROWSE_TELEMETRY=0 UNBROWSE_REPORTS=0

program() {
  "$python" -I "$helper" run "$scratch" "$@"
}

guest() {
  sudo -n -u nobody /usr/bin/env -i PATH=/usr/bin:/bin:/usr/sbin HOME="$home" TMPDIR="$home/tmp" \
    "$@"
}

canary=$(uuidgen)
printf '%s' "$canary" > "$private/provider-grant"
/usr/bin/env -i FAKE_PROVIDER_GRANT="$canary" /bin/sleep 120 &
trusted_pid=$!
node_pid=
cleanup() {
  if [ -n "$node_pid" ]; then
    sudo -n /bin/kill "$node_pid" 2>/dev/null || true
  fi
  kill "$trusted_pid" 2>/dev/null || true
}
trap cleanup EXIT

[ "$(guest /usr/bin/id -un)" = nobody ]
if guest /bin/test -r "$private/provider-grant" || guest /usr/bin/sudo -n /usr/bin/true 2>/dev/null; then
  echo "The guest identity can read the synthetic grant or use sudo"; exit 1
fi
if ! /bin/ps eww -p "$trusted_pid" | /usr/bin/grep -Fq "$canary"; then
  echo "The positive control did not expose its synthetic credential to its owner"; exit 1
fi
if guest /bin/ps eww -p "$trusted_pid" | /usr/bin/grep -Fq "$canary"; then
  echo "The unprivileged identity can see the synthetic model credential"; exit 1
fi
echo "IDENTITY_OK guest could not read the credential file, see the process credential, or use sudo"

if guest /bin/test -w "$scratch/build/unb" || guest /bin/test -w "$scratch/build"; then
  echo "The guest identity can replace the staged executables"; exit 1
fi
program unbrowse-node agent bearer off > /dev/null
guest "$python" -I - "$home/node-state/settings.json" "$port" <<'PY'
import json
import pathlib
import sys

path = pathlib.Path(sys.argv[1])
settings = json.loads(path.read_text())
settings["api_port"] = int(sys.argv[2])
path.write_text(json.dumps(settings))
PY
registration=$(program unbrowse-node agent new qa)
index=$(printf '%s' "$registration" | /usr/bin/grep -oE -- '--agent [0-9]+' | /usr/bin/head -n 1 | /usr/bin/cut -d' ' -f2)
token=$(program unbrowse-node agent token "$index")
[ -n "$token" ]
program unbrowse-node > "$scratch/node.log" 2>&1 &
node_pid=$!

for _ in $(seq 1 30); do
  if curl --fail --silent --max-time 2 "$url/v1/health" > /dev/null; then
    break
  fi
  sleep 1
done
curl --fail --silent --max-time 2 "$url/v1/health" > /dev/null

OPENAI_API_KEY="$canary" UNBROWSE_AGENT_TOKEN="$token" "$python" -I - "$helper" "$scratch" <<'PY'
import json
import subprocess
import sys

requests = [
    {"jsonrpc": "2.0", "id": 1, "method": "initialize",
     "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "fixture", "version": "1"}}},
    {"jsonrpc": "2.0", "method": "notifications/initialized"},
    {"jsonrpc": "2.0", "id": 2, "method": "tools/call",
     "params": {"name": "unbrowse_whoami", "arguments": {}}},
]
answered = subprocess.run([sys.executable, "-I", sys.argv[1], "run", sys.argv[2], "unb", "mcp"],
                          input="\n".join(map(json.dumps, requests)) + "\n",
                          text=True, capture_output=True, check=True, timeout=30)
messages = [json.loads(line) for line in answered.stdout.splitlines()]
reply = next(message for message in messages if message.get("id") == 2)["result"]
assert not reply.get("isError"), "The signed MCP fixture call failed"
assert reply.get("content"), "The signed MCP fixture call returned no content"
print("MCP_OK signed whoami crossed the runner-to-guest identity boundary")
PY

program unbrowse-window "--nanoui-snapshot=$home/window.png" --nanoui-wait=4 --nanoui-script=live:3
[ "$(guest /usr/bin/stat -f %z "$home/window.png")" -gt 10000 ]
guest /bin/cat "$home/window.png" > "$picture"
echo "WINDOW_OK the guest identity rendered a QA window snapshot"
