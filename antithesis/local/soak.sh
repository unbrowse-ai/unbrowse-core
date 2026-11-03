#!/usr/bin/env bash
# The harness run locally, with no Antithesis tenant: brings the topology up, runs the test commands the way a
# timeline composes them while nemesis.sh injects faults, stops the faults, runs the eventually_ and finally_
# commands, and reads back every assertion the SDKs recorded (summarise.py).
#
#   antithesis/local/soak.sh                 from the repo root; Linux amd64, podman (or docker) and Compose v2
#
#   SOAK_MINUTES  driver time with faults (default 20)     FAULTS=0  no nemesis (a fault-free run)
#   BUILD=0       reuse the images already built            NEMESIS_SEED, NEMESIS_GAP  see nemesis.sh
#   OUT           where logs and assertions land (default antithesis/local/out, git-ignored)
#
# Prints ANTITHESIS_LOCAL_SOAK_PASSED when no Always, AlwaysOrUnreachable or Unreachable was violated; otherwise
# ANTITHESIS_LOCAL_SOAK_FAILED with the count, and exits 1. A Sometimes that never came true is listed, not failed:
# it says what the run didn't reach.
set -u
cd "$(dirname "$0")/../.."
HERE=antithesis/local
OUT=${OUT:-$HERE/out}
MIN=${SOAK_MINUTES:-20}
C=(podman compose -f antithesis/config/docker-compose.yaml -f "$HERE/override.yaml")
command -v podman >/dev/null || C=(docker compose -f antithesis/config/docker-compose.yaml -f "$HERE/override.yaml")
T=/opt/antithesis/test/v1/unbrowse
log() { echo "== $(date -u +%FT%TZ) $*"; }

rm -rf "$OUT"; mkdir -p "$OUT/sdk"
if [ "${BUILD:-1}" = 1 ]; then log build; "${C[@]}" build > "$OUT/build.log" 2>&1 || { tail -20 "$OUT/build.log"; log BUILD_FAILED; exit 1; }; fi
"${C[@]}" down -v > /dev/null 2>&1
"${C[@]}" up -d > "$OUT/up.log" 2>&1 || { tail -20 "$OUT/up.log"; log UP_FAILED; exit 1; }
for _ in $(seq 1 120); do
  podman logs unbrowse-workload 2>&1 | grep -q 'workload setup: setup complete' && break
  podman ps -a --format '{{.Names}} {{.Status}}' | grep -qE '^unbrowse-.*Exited' && { log CONTAINER_EXITED; break; }
  sleep 5
done
podman logs unbrowse-workload 2>&1 | grep -q 'setup complete' || { podman logs unbrowse-workload 2>&1 | tail -20; log SETUP_FAILED; "${C[@]}" down -v > /dev/null 2>&1; exit 1; }
log "setup complete"

run() {  # one test command, its assertions to its own file
  podman exec -e "ANTITHESIS_SDK_LOCAL_OUTPUT=/state/sdk-$1.jsonl" unbrowse-workload timeout 900 python3 "$T/$1" >> "$OUT/commands.log" 2>&1
  local rc=$?; [ $rc -ne 0 ] && log "$1 exit $rc"
}

STOP=$(mktemp -u "${TMPDIR:-/tmp}/unbrowse-nemesis.XXXXXX")
if [ "${FAULTS:-1}" = 1 ]; then
  NEMESIS_STOP=$STOP "$HERE/nemesis.sh" > "$OUT/nemesis.log" 2>&1 &
  NEMESIS=$!
  log "faults on (nemesis $NEMESIS)"
fi
end=$(( $(date +%s) + MIN * 60 )); n=0
while [ "$(date +%s)" -lt "$end" ]; do
  pids=(); for d in parallel_driver_call.py parallel_driver_call.py parallel_driver_owner.py; do run "$d" & pids+=($!); done
  wait "${pids[@]}"  # never a bare wait: that would also wait on nemesis, which runs until told to stop
  n=$((n + 1))
  [ $((n % 6)) -eq 0 ] && run singleton_driver_epoch.py
  [ $((n % 3)) -eq 0 ] && run anytime_settlement_invariants.py
  sleep 3
done
if [ -n "${NEMESIS:-}" ]; then touch "$STOP"; wait "$NEMESIS"; rm -f "$STOP"; log "faults off: $(grep -cE 'partition|slow|pause|crash' "$OUT/nemesis.log") faults"; fi
log "$n driver rounds; quiet 60 s"
sleep 60
run eventually_network_recovers.py; run eventually_lines_claimed.py; run finally_settlement_and_bounds.py

for n in 1 2 3; do
  podman cp "unbrowse-node-$n:/data/sdk-node.jsonl" "$OUT/sdk/node-$n.jsonl" 2>/dev/null
  podman logs "unbrowse-node-$n" > "$OUT/node-$n.log" 2>&1
done
podman exec unbrowse-workload sh -c 'ls /state/*.jsonl' | while read -r f; do podman cp "unbrowse-workload:$f" "$OUT/sdk/"; done
podman logs unbrowse-workload > "$OUT/workload.log" 2>&1
"${C[@]}" down -v > /dev/null 2>&1

python3 -I "$HERE/summarise.py" "$OUT/sdk" | tee "$OUT/assertions.txt"
v=$(sed -n 's/^VIOLATIONS=\([0-9]*\).*/\1/p' "$OUT/assertions.txt")
if [ "${v:-1}" = 0 ]; then echo ANTITHESIS_LOCAL_SOAK_PASSED; else echo "ANTITHESIS_LOCAL_SOAK_FAILED violations=${v:-?}"; exit 1; fi
