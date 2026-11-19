#!/bin/sh
# A node of its own for QA, as an agent's machine would have it (UNB-235: the agent QA and the MCP check both start one).
#
#   sh .github/qa/start-node.sh <unbrowse-node> <unb> <home>
#
# An agent key, a login in the vault for the sign-in check, telemetry and reports on but sent to an address nothing
# answers (the node is off the network: no QA run ever files a real issue), and a browser (the node downloads Chrome for
# Testing when the runner has none). Writes, under <home>: token (the agent key, 0600), mcp.json (`unb mcp` signing
# with it, as a shipped setup gives it), chromium (the browser's path), node.log and node.pid. On GitHub it masks the
# token and sets UNBROWSE_HOME, UNB, VAULT_READY and QA_CHROME for later steps. Holds no secret of the workflow's.
set -eu
node=$1 unb=$2 home=$3
mkdir -p "$home"
export UNBROWSE_HOME="$home"
env_out=${GITHUB_ENV:-/dev/null}

if printf 'SuperSecretPassword!\n' | "$node" vault add the-internet.herokuapp.com tomsmith --stored; then
  vault=yes
else
  vault=no
fi
# The setup names the key by its number, never its token: read the token by that number.
index=$("$node" agent new qa 2>/dev/null | grep -o -- '--agent [0-9]*' | head -n 1 | cut -d' ' -f2)
token=$([ -n "$index" ] && "$node" agent token "$index" || true)
[ -n "$token" ] || { echo "::error::couldn't make an agent key"; exit 1; }
[ -z "${GITHUB_ACTIONS:-}" ] || echo "::add-mask::$token"
umask 077
printf '%s' "$token" > "$home/token"

UNBROWSE_TELEMETRY=1 UNBROWSE_TELEMETRY_URL=http://127.0.0.1:9/v1/events \
UNBROWSE_REPORTS=1 UNBROWSE_REPORTS_URL=http://127.0.0.1:9/v1/reports \
  nohup "$node" > "$home/node.log" 2>&1 &
echo $! > "$home/node.pid"

# `unb` signs each request with the token, as every client does: the node takes no bearer token.
for _ in $(seq 60); do
  UNBROWSE_AGENT_TOKEN="$token" "$unb" whoami > /dev/null 2>&1 && break
  sleep 2
done
UNBROWSE_AGENT_TOKEN="$token" "$unb" whoami > /dev/null || { cat "$home/node.log"; exit 1; }

using=
for _ in $(seq 120); do
  using=$("$node" browser status --json | jq -r '.chromium // empty')
  [ -n "$using" ] && break
  sleep 5
done
[ -n "$using" ] || { echo "::error::the node has no browser"; cat "$home/node.log"; exit 1; }
echo "Browsing in $using"
printf '%s' "$using" > "$home/chromium"

jq -n --arg unb "$unb" --arg token "$token" \
  '{mcpServers: {unbrowse: {command: $unb, args: ["mcp"], env: {UNBROWSE_NODE: "http://127.0.0.1:7788", UNBROWSE_AGENT_TOKEN: $token}}}}' \
  > "$home/mcp.json"

{
  echo "UNBROWSE_HOME=$home"
  echo "UNB=$unb"
  echo "VAULT_READY=$vault"
  echo "QA_CHROME=$using"
} >> "$env_out"
