#!/bin/sh
# Connects Codex to the Unbrowse node without the plugin.
#
# - Adds the node's MCP server to $CODEX_HOME/config.toml (default ~/.codex/config.toml) as [mcp_servers.unbrowse]:
#   `unbrowse mcp`, which signs each message with the token and never sends it (npm install -g unbrowse puts it on PATH).
#   The file is only appended to. If it already names an unbrowse server, it is left alone.
#   The token is never written: Codex reads it from UNBROWSE_AGENT_TOKEN.
# - Copies the skills into ~/.agents/skills, where Codex reads a user's skills. A folder already there under a skill's
#   name that isn't this copy is moved aside (to <name>.before-unbrowse-<time>), never deleted.
#
# Safe to run again. UNBROWSE_NODE, when set, is the node's address (default http://127.0.0.1:7788): http:// or
# https://, a host and an optional port, nothing else.
set -eu

case "${1:-}" in
  -h | --help)
    sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//'
    exit 0
    ;;
  "") ;;
  *)
    echo "install.sh: takes no arguments" >&2
    exit 2
    ;;
esac

here=$(cd "$(dirname "$0")" && pwd)
codex_home=${CODEX_HOME:-$HOME/.codex}
config="$codex_home/config.toml"
skills_to="$HOME/.agents/skills"
node=${UNBROWSE_NODE:-http://127.0.0.1:7788}
node=${node%/}

# The address goes into config.toml as a TOML string, through sed: only a plain address may, never a quote, a
# backslash, a newline or anything sed or TOML reads as more than text.
nl='
'
case "$node" in
  *"$nl"*) bad=1 ;;
  http://?* | https://?*) bad=$(printf '%s' "${node#*://}" | LC_ALL=C tr -d 'A-Za-z0-9.:[]-') ;;
  *) bad=1 ;;
esac
if [ -n "$bad" ]; then
  echo "install.sh: UNBROWSE_NODE is http://host[:port] or https://host[:port], and nothing else; nothing was written" >&2
  exit 2
fi

# ---- the MCP server ----

# Whether config.toml already declares the unbrowse server, in any of TOML's spellings:
# [mcp_servers.unbrowse] and its sub-tables, unbrowse = {…} under [mcp_servers], or mcp_servers.unbrowse.… at the top.
has_unbrowse() {
  awk '
    { line = $0; sub(/^[ \t]+/, "", line) }
    line ~ /^\[/ {
      table = line; sub(/#.*/, "", table); gsub(/[ \t"\047]/, "", table)
      if (table ~ /^\[mcp_servers\.unbrowse[].]/) found = 1
      next
    }
    {
      key = line; gsub(/[ \t"\047]/, "", key)
      if (table == "" && key ~ /^mcp_servers\.unbrowse[.=]/) found = 1
      if (table == "[mcp_servers]" && key ~ /^unbrowse[.=]/) found = 1
      if (table == "" && key ~ /^mcp_servers=/ && key ~ /unbrowse/) found = 1
    }
    END { exit found ? 0 : 1 }
  ' "$1"
}

# mcp_servers written as an inline table can't take another server from a [mcp_servers.unbrowse] header.
inline_servers() {
  awk '
    { line = $0; sub(/^[ \t]+/, "", line) }
    line ~ /^\[/ { seen = 1 }
    !seen && line ~ /^mcp_servers[ \t]*=/ { found = 1 }
    END { exit found ? 0 : 1 }
  ' "$1"
}

block=$(sed "s|\"http://127.0.0.1:7788\"|\"$node\"|" "$here/mcp-server.toml")

mkdir -p "$codex_home"
[ -f "$config" ] || : > "$config"

if has_unbrowse "$config"; then
  echo "config: $config already has an unbrowse MCP server; left as it is"
elif inline_servers "$config"; then
  echo "install.sh: $config sets mcp_servers inline; add this table to it by hand:" >&2
  echo "$block" >&2
  exit 1
else
  candidate=$(mktemp)
  trap 'rm -f "$candidate"' EXIT
  cat "$config" > "$candidate"
  # A file that doesn't end in a newline would run into the new table.
  if [ -s "$candidate" ] && [ "$(tail -c 1 "$candidate" | od -An -c | tr -d ' ')" != '\n' ]; then
    echo >> "$candidate"
  fi
  [ -s "$candidate" ] && echo >> "$candidate"
  echo "$block" >> "$candidate"
  # Python 3.11+ can read TOML: check the result parses before writing it. Without it, the checks above stand.
  if command -v python3 > /dev/null 2>&1 && python3 -c 'import tomllib' 2> /dev/null; then
    if ! python3 -c 'import sys, tomllib; tomllib.load(open(sys.argv[1], "rb"))' "$candidate" 2> /dev/null; then
      echo "install.sh: $config would not parse with the unbrowse table added; nothing written. Add this by hand:" >&2
      echo "$block" >&2
      exit 1
    fi
  fi
  # Written in place, so the file keeps its owner and mode.
  cat "$candidate" > "$config"
  echo "config: added [mcp_servers.unbrowse] (unbrowse mcp, to the node at $node) to $config"
fi

# ---- the skills ----

mkdir -p "$skills_to"
for skill in "$here"/plugins/unbrowse/skills/*/; do
  name=$(basename "$skill")
  target="$skills_to/$name"
  if [ -d "$target" ] && [ ! -L "$target" ] && diff -r "$skill" "$target" > /dev/null 2>&1; then
    echo "skill: $target is this copy already"
    continue
  fi
  # Whatever is there (the user's own skill of that name, an edited or older copy) is kept, moved aside.
  if [ -e "$target" ] || [ -L "$target" ]; then
    kept="$target.before-unbrowse-$(date +%Y%m%d%H%M%S)"
    n=0
    while [ -e "$kept" ] || [ -L "$kept" ]; do
      n=$((n + 1))
      kept="$target.before-unbrowse-$(date +%Y%m%d%H%M%S)-$n"
    done
    mv "$target" "$kept"
    echo "skill: kept what was at $target as $kept"
  fi
  cp -R "$skill" "$target"
  echo "skill: $target"
done

if [ -z "${UNBROWSE_AGENT_TOKEN:-}" ]; then
  cat << EOF

UNBROWSE_AGENT_TOKEN isn't set here. Codex hands it to \`unbrowse mcp\`, which signs each request with it, so set it where Codex starts
(your shell profile, for example). \`unbrowse agent token\` prints the token of the key the node made on its first run;
\`unbrowse agent new codex\` makes a key of Codex's own and prints its setup once:

  export UNBROWSE_AGENT_TOKEN=<token>
EOF
fi
