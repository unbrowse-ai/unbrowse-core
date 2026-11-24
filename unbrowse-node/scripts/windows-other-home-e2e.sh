#!/usr/bin/env bash
# UNB-277, bug 1, on a real Windows machine: a node whose home is not the account's profile folder (a service, runas, a
# hub that sets USERPROFILE) finds the Chrome for Testing the browser program downloaded, or says where it looked.
# Windows 11, 22 Nov 2026 (staging c772f210): the program downloaded 205 MB under USERPROFILE, the node looked under
# the profile folder, and said only that fetching failed.
#
#   scripts/windows-other-home-e2e.sh <unbrowse-node.exe> <agent-browser.exe>
set -euo pipefail
node=$1
program=$2
home="${RUNNER_TEMP:-$TEMP}/svc-home-$$"
rm -rf "$home" && mkdir -p "$home"
home_w=$(cygpath -w "$home")
profile_w=$(powershell -NoProfile -Command "[Environment]::GetFolderPath('UserProfile')" | tr -d '\r')
export USERPROFILE="$home_w" UNBROWSE_HOME="$home_w\\.unbrowse" UNBROWSE_SYSTEM_BROWSERS=0
seen=$(powershell -NoProfile -Command "[Environment]::GetFolderPath('UserProfile')" | tr -d '\r')
echo "USERPROFILE=$USERPROFILE; the account's profile folder, as Windows names it under that setting: $seen"
# The check proves nothing on a machine where the two are one folder.
if [ "$seen" = "$home_w" ]; then
  echo "::error::Windows reads the profile folder from USERPROFILE here: the two homes are one, so bug 1 can't happen on this runner"
  exit 1
fi
[ "$seen" = "$profile_w" ] || echo "note: the profile folder moved with the setting ($profile_w before, $seen after)"
if ! said=$("$node" browser install --from "$program" 2>&1); then
  echo "$said"
  echo "::error::the node could not use the Chrome the browser program downloaded under $home_w"
  exit 1
fi
echo "$said"
status=$("$node" browser status --json)
echo "$status"
chromium=$(printf '%s' "$status" | python -c 'import json,sys; print(json.load(sys.stdin).get("chromium") or "")')
case "$chromium" in
  "$home_w\\.agent-browser\\browsers\\"*) echo "OTHER_HOME_OK: the node drives $chromium" ;;
  *) echo "::error::the node's Chromium is '$chromium', not the one downloaded under $home_w\\.agent-browser\\browsers"; exit 1 ;;
esac
rm -rf "$home"
