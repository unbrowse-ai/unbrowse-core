#!/bin/sh
# One goal, one fresh scratch node, one agent that uses Unbrowse as any person's agent would, then one reader.
#
#   sh test-banks/user-goals/run-goal.sh <goal id> [out folder]
#
# The user agent is a headless Claude Code (`claude -p`) that is given the node's MCP server and nothing else: no
# shell, no files, no web of its own, none of this repository's instructions, and no word that it is being tested. It
# gets the goal as a person would say it (goals.json, `ask`). Everything it sends and reads is kept, with the time
# each line arrived (transcript.jsonl). The reader is a second agent (reviewer.md) that reads that record, the node's
# log and what the goal says done looks like, and writes what a person's agent tripped on (review.md).
#
# One goal at a time: never two at once on one node, and no loop over goals in here (AGENTS.md, "Testing against
# sites"). A queue runs this once per goal, each with its own fresh node.
#
# NODE and BROWSER_PROGRAM name the builds under test (scratch-node.sh's own defaults otherwise); UG_DIR the node's
# folder (short, under /tmp) and UG_PORT its port; ALLOW_HEADED=1 lets a walk open a window; RELEASE_BUILD=1 lets NODE
# be a release build, on Linux (scratch-node.sh). UG_IDENTITY names the
# folder that keeps the test identity between runs: the scratch node's root key and its vault's index, so a login an
# agent made by signing up (`vault:new:<site>:<account>`, a password derived from that key and never stored) still
# signs in on a later run. It holds nothing of the owner's and is never inside a repository. UG_MODEL names the user
# agent's model, UG_TURNS its turn limit, UG_BUDGET_USD its cap on model cost (the harness sets
# it from the goal's budget).
set -eu

here=$(cd "$(dirname "$0")" && pwd)
goal=${1:?usage: run-goal.sh <goal id> [out folder]}
dir=${UG_DIR:-/tmp/ug}
port=${UG_PORT:-7971}
identity=${UG_IDENTITY:-$HOME/.unbrowse-user-goals/identity}
out=${2:-$HOME/.unbrowse-user-goals/runs/$(date +%m%d-%H%M%S)-$goal}

case "$dir" in /tmp/?* | /private/tmp/?*) ;; *) echo "UG_DIR must be a short folder under /tmp, not $dir" >&2; exit 1 ;; esac
[ "$port" != 7788 ] || { echo "7788 is the owner's port" >&2; exit 1; }
case "$identity" in "$here"/* | "$(cd "$here/../.." && pwd)"/*) echo "UG_IDENTITY must be outside the repository" >&2; exit 1 ;; esac
# A run's record is the asset: a restart empties /tmp (14 November 2026: three runs' records went that way).
case "$out" in /tmp/* | /private/tmp/* | /var/folders/*) echo "the out folder must outlast a restart: not under /tmp ($out)" >&2; exit 1 ;; esac

mkdir -p "$out"
python3 "$here/goal.py" "$goal" "$out" # writes ask.txt and done.txt, or fails naming the goals there are

stop() {
  [ -f "$dir/node.pid" ] && kill "$(cat "$dir/node.pid")" 2> /dev/null || true
  sleep 1
  # Every browser the node started, by its profile: the site profiles under home, and the ones its background tries
  # open under its temp folder, which a stopped node leaves running. Never the owner's Chrome, whose profile is
  # elsewhere; and the pattern is in no command line of this script's own.
  pkill -f "user-data-dir=$dir/" 2> /dev/null || true
}
# What the identity is: the debug node's root key, and the vault's index and sealed secrets. Never routes, sessions
# or a browser profile: each run learns the site and signs in again, as a new install would.
# A debug build keeps its key under devnet/, a release build (RELEASE_BUILD=1, Linux) beside the vault.
kept="devnet/root.key devnet/root.key.seed root.key root.key.seed vault.json vault.sealed.json"
keep_identity() {
  for f in $kept; do
    [ -f "$dir/home/node/$f" ] || continue
    mkdir -p "$identity/$(dirname "$f")"
    cp -p "$dir/home/node/$f" "$identity/$f"
  done
  chmod -R go-rwx "$identity" 2> /dev/null || true
}
finish() {
  keep_identity
  cp "$dir/node.log" "$out/node.log" 2> /dev/null || true
  cp "$dir/guard.log" "$out/guard.log" 2> /dev/null || true
  stop
}

stop
rm -rf "$dir"
mkdir -p "$dir/home/node"
for f in $kept; do
  [ -f "$identity/$f" ] || continue
  mkdir -p "$dir/home/node/$(dirname "$f")"
  cp -p "$identity/$f" "$dir/home/node/$f"
done
trap finish EXIT
PORT=$port sh "$here/../popular-sites/scratch-node.sh" "$dir" > "$out/node-start.txt" 2>&1 || { cat "$out/node-start.txt" >&2; exit 1; }

# The server is named as a person's is. The key is the scratch node's own, made at this start, and stays in the
# node's folder, which the next run wipes: never in the kept record.
python3 - "$dir" "$port" << 'PY'
import json, sys
d, port = sys.argv[1], sys.argv[2]
token = open(d + '/token').read().strip()
json.dump({'mcpServers': {'unbrowse': {'type': 'http', 'url': 'http://127.0.0.1:%s/mcp' % port,
                                       'headers': {'Authorization': 'Bearer ' + token}}}}, open(d + '/mcp.json', 'w'))
PY
chmod 600 "$dir/mcp.json"

# An empty folder to work in, and only the project's settings read from it (there are none): the owner's own
# CLAUDE.md, memory, skills and hooks would tell the agent things a stranger's agent doesn't know.
mkdir -p "$dir/cwd"
status=0
(cd "$dir/cwd" && claude -p "$(cat "$out/ask.txt")" \
  --mcp-config "$dir/mcp.json" --strict-mcp-config --setting-sources project --tools "" \
  --allowedTools "mcp__unbrowse" --max-turns "${UG_TURNS:-60}" ${UG_MODEL:+--model "$UG_MODEL"} ${UG_BUDGET_USD:+--max-budget-usd "$UG_BUDGET_USD"} \
  --no-session-persistence --output-format stream-json --verbose < /dev/null) 2> "$out/user-agent.err" \
  | python3 "$here/stamp.py" > "$out/transcript.jsonl" || status=$?
echo "user agent ended: $status" >> "$out/node-start.txt"

finish
trap - EXIT
python3 "$here/transcript.py" "$out/transcript.jsonl" > "$out/transcript.md"

# The reader: the record only. It reads; it changes nothing and asks no site anything.
(cd "$out" && claude -p "Read reviewer.md's brief above and review this run. The files are in this folder: ask.txt, done.txt, transcript.md (transcript.jsonl has every reply whole), node.log." \
  --append-system-prompt-file "$here/reviewer.md" --strict-mcp-config --setting-sources project \
  --tools "Read,Grep,Glob" --allowedTools "Read" "Grep" "Glob" --max-turns 40 --no-session-persistence < /dev/null) \
  > "$out/review.md" 2> "$out/reviewer.err" || echo "the reader failed: see $out/reviewer.err" >&2

echo "run kept in $out"
tail -n 12 "$out/review.md"
