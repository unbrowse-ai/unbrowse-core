#!/bin/sh
# One fresh scratch node per round of tasks, all started now, and each client run's arguments written for the clients'
# step (gate-bank.yml). Each round's node is stopped when its round ends: on 17 Nov 2026 one debug node grew from 57 MB
# to 3.6 GB in 13 minutes of bank tasks (programme 887958, BASELINE.md §4), and a node that big times tasks out.
#
#   start-rounds.sh <runs dir> <node folder prefix> <first port> [run_gate.py's left/prepare options ...]
#
# The first run passes nothing more; the run again (UNB-307) passes `--again <ids file>` and its own folders and ports,
# so its tasks start on nodes that never saw the first run. Reads GATE, SCOPE, SHARD, SITES, CLAUDE_BIN, GITHUB_SHA,
# GITHUB_WORKSPACE and RUNNER_TEMP from the job.
set -eu
runs=$1 nodes=$2 port=$3
shift 3
mkdir -p "$GATE"
case "$SCOPE" in
  slice) set -- "$@" --slice test-banks/gate/slice.json; per=6 ;;
  top1k) set -- "$@" --bank test-banks/popular-sites/top-1000.json --shard "$SHARD" ${SITES:+--first "$SITES"}; per=12 ;;
  *) per=12 ;;
esac
# What is done already: a resumed top1k shard's kept results (gate-bank.yml), else nothing yet.
finished="$GATE/kept.jsonl"
[ -f "$finished" ] || finished="$GATE/results.jsonl"
left=$(python3 -I test-banks/gate/run_gate.py left --out "$finished" "$@")
rounds=$(( (left + per - 1) / per ))
mcps=""
r=0
while [ "$r" -lt "$rounds" ]; do
  dir="$RUNNER_TEMP/$nodes$r"
  PORT=$((port + r)) sh test-banks/popular-sites/scratch-node.sh "$dir" > "$GATE/$nodes-node-$r.log" 2>&1 || { cat "$GATE/$nodes-node-$r.log"; exit 1; }
  token=$(cat "$dir/token")
  echo "::add-mask::$token"
  jq -n --arg unb "$GITHUB_WORKSPACE/unbrowse-node/target/debug/unb" --arg token "$token" --arg node "http://127.0.0.1:$((port + r))" \
    '{mcpServers: {unbrowse: {command: $unb, args: ["mcp"], env: {UNBROWSE_NODE: $node, UNBROWSE_AGENT_TOKEN: $token}}}}' > "$dir/mcp.json"
  rm -f "$dir/token"
  mcps="$mcps --mcp $dir/mcp.json"
  r=$((r + 1))
done
[ "$rounds" -gt 0 ] || { echo "nothing left to run"; mkdir -p "$runs"; exit 0; }
# shellcheck disable=SC2086 # one --mcp per round
python3 -I test-banks/gate/run_gate.py prepare --dir "$runs" $mcps --per "$per" "$@" \
  --out "$finished" --claude "$CLAUDE_BIN" --build "$GITHUB_SHA debug"
echo "$left task(s) in $rounds round(s)"
