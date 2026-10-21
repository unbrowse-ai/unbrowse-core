#!/bin/sh
# Cargo's runner on macOS: sign the node's binaries with the stable "Unbrowse Node Dev" identity, then run.
#
# The Keychain remembers which app may read the node's root key by the app's code signature. An unsigned debug build
# gets a fresh ad-hoc signature on every rebuild, so macOS asks again after each one and the node waits on the dialog.
# Signed with one identity, every rebuild is the same app to the Keychain and "Always Allow" sticks.
#
# Make the identity once with scripts/dev-identity.sh. Signing never holds up a run: without the identity, or if
# signing hasn't finished in five seconds (macOS asking to use the signing key), the binary runs as it was built.
bin="$1"
case "$(basename "$bin")" in
  unbrowse-node-app|unb) ;;
  *) exec "$@" ;;
esac
if security find-identity -p codesigning 2>/dev/null | grep -q '"Unbrowse Node Dev"'; then
  codesign -f -s "Unbrowse Node Dev" "$bin" 2>/dev/null &
  pid=$!
  i=0
  while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 50 ]; do sleep 0.1; i=$((i + 1)); done
  if kill -0 "$pid" 2>/dev/null; then
    kill "$pid" 2>/dev/null
    echo "dev-sign: signing is waiting on macOS; running unsigned, so the Keychain may ask again" >&2
  fi
fi
exec "$@"
