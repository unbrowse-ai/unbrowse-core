#!/bin/sh
set -eu
cd "$(dirname "$0")/../unbrowse-node"
case "$1" in
  inspect_traces_an_item_id_to_its_list_step|a_plain_json_cold_keeps_its_evidence_for_judgment|the_agent_can_verify_a_changed_public_binding_on_its_own_cold_capture) ;;
  *) exit 2 ;;
esac
log=$(mktemp)
trap 'rm -f "$log"' EXIT
if ! cargo --config 'profile.test.package.unbrowse-node-app.debug=0' test -p unbrowse-node-app --bin unbrowse-node "api::tests::$1" -- --exact >"$log" 2>&1; then
  cat "$log"; exit 1
fi
cat "$log"
grep -F "test api::tests::$1 ... ok" "$log" >/dev/null
