#!/usr/bin/env bash
# A local stand-in for Antithesis's fault injector, for runs without a tenant (antithesis/local/soak.sh). It is not
# deterministic and finds no rare interleavings; it makes the faults the property catalog is written against happen:
#
#   partition   a node, the chain or the shop drops every packet (netem loss 100%) for 10-90 s
#   slow        a node or the chain answers late (netem delay 300-1500 ms, jitter) for 30-120 s
#   pause       a node or the chain is frozen (SIGSTOP via podman pause) for 5-60 s
#   crash       a node is killed (SIGKILL) and started again
#   chain       Anvil is killed and started again (it reloads state saved up to a second before: helper_chain
#               `rolled_back` keeps the checks from judging across that)
#
# Runs until NEMESIS_STOP (a file) exists, then heals everything and exits; SIGTERM heals too. Needs podman (rootless
# works: faults enter a container's network namespace with `podman unshare nsenter`) and the host's tc with netem.
#
#   NEMESIS_SEED   seeds the fault sequence (default: the time)      NEMESIS_GAP   seconds between faults (default 20)
set -u
STOP=${NEMESIS_STOP:-/tmp/unbrowse-nemesis.stop}
GAP=${NEMESIS_GAP:-20}
RANDOM=${NEMESIS_SEED:-$(date +%s)}
NODES=(unbrowse-node-1 unbrowse-node-2 unbrowse-node-3)
NET_TARGETS=(unbrowse-node-1 unbrowse-node-2 unbrowse-node-3 unbrowse-chain unbrowse-site)
PAUSE_TARGETS=(unbrowse-node-1 unbrowse-node-2 unbrowse-node-3 unbrowse-chain)

say() { echo "nemesis $(date -u +%T) $*"; }
pick() { local a=("$@"); echo "${a[RANDOM % ${#a[@]}]}"; }
between() { echo $(( $1 + RANDOM % ($2 - $1 + 1) )); }

netns() {  # runs a command in container $1's network namespace
  local pid; pid=$(podman inspect -f '{{.State.Pid}}' "$1" 2>/dev/null) || return 1
  [ "${pid:-0}" -gt 0 ] || return 1
  shift
  podman unshare nsenter -t "$pid" -n "$@"
}
dev_of() { netns "$1" ip -o link | awk -F': ' '$2!="lo"{print $2; exit}' | cut -d@ -f1; }
netem() { local d; d=$(dev_of "$1") && [ -n "$d" ] && netns "$1" tc qdisc replace dev "$d" root netem "${@:2}"; }
unnetem() { local d; d=$(dev_of "$1") && [ -n "$d" ] && netns "$1" tc qdisc del dev "$d" root 2>/dev/null; true; }

heal() {
  for c in "${NET_TARGETS[@]}"; do unnetem "$c"; done
  for c in "${PAUSE_TARGETS[@]}"; do
    [ "$(podman inspect -f '{{.State.Status}}' "$c" 2>/dev/null)" = paused ] && podman unpause "$c" >/dev/null
  done
  for c in "${NET_TARGETS[@]}"; do
    [ "$(podman inspect -f '{{.State.Status}}' "$c" 2>/dev/null)" = exited ] && podman start "$c" >/dev/null
  done
  say healed
}
trap 'heal; exit 0' TERM INT

# Sleeps up to $1 seconds, stopping early when told to stop; returns 1 if told.
hold() { local i; for ((i = 0; i < $1; i++)); do [ -e "$STOP" ] && return 1; sleep 1; done; }

say "seed ${NEMESIS_SEED:-time} gap ${GAP}s"
while [ ! -e "$STOP" ]; do
  hold "$(between $((GAP / 2)) $GAP)" || break
  case $(pick partition partition slow pause crash crash chain) in
    partition) c=$(pick "${NET_TARGETS[@]}"); t=$(between 10 90)
      netem "$c" loss 100% && say "partition $c ${t}s" && { hold "$t"; unnetem "$c"; say "rejoin $c"; } ;;
    slow) c=$(pick "${NET_TARGETS[@]}"); t=$(between 30 120); ms=$(between 300 1500)
      netem "$c" delay "${ms}ms" "$((ms / 3))ms" && say "slow $c ${ms}ms ${t}s" && { hold "$t"; unnetem "$c"; say "fast $c"; } ;;
    pause) c=$(pick "${PAUSE_TARGETS[@]}"); t=$(between 5 60)
      podman pause "$c" >/dev/null 2>&1 && say "pause $c ${t}s" && { hold "$t"; podman unpause "$c" >/dev/null 2>&1; say "resume $c"; } ;;
    crash) c=$(pick "${NODES[@]}")
      podman kill -s KILL "$c" >/dev/null 2>&1 && say "crash $c" && { hold "$(between 2 20)"; podman start "$c" >/dev/null 2>&1; say "start $c"; } ;;
    chain) podman kill -s KILL unbrowse-chain >/dev/null 2>&1 && say "crash unbrowse-chain" && { hold "$(between 2 10)"; podman start unbrowse-chain >/dev/null 2>&1; say "start unbrowse-chain"; } ;;
  esac
done
heal
