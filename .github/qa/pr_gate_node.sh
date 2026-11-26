#!/bin/sh
set -eu

dir=$1
mkdir -p "$dir"
python3 -I "$PR_GUEST_LAUNCHER" start-gate "$PR_GUEST" "$PORT" "$dir/token" --token-only
printf '%s\n' "$PORT" > "$dir/port"
