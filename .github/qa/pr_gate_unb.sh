#!/bin/sh
set -eu

port=${UNBROWSE_NODE#http://127.0.0.1:}
case "$port" in '' | *[!0-9]*) exit 2 ;; esac
export UNBROWSE_HOME="$PR_GUEST/guest/gate-$port/home/node"
exec python3 -I "$PR_GUEST_LAUNCHER" run "$PR_GUEST" unb "$@"
