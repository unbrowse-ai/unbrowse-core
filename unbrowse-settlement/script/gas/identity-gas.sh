#!/usr/bin/env bash
# The ERC-8004 identity writes the node sends (erc8004::ensure, erc8004::publish), on a local Anvil that forks Arc
# testnet so the real IdentityRegistry's code runs. Every transaction goes to the local fork only; the fork reads the
# registry's code and state from Arc's public RPC. The figures in docs/MONEY.md come from here.
#
#   bash unbrowse-settlement/script/gas/identity-gas.sh
set -euo pipefail
export PATH="$HOME/.foundry/bin:$PATH"
PORT=8598; RPC=http://127.0.0.1:$PORT
REG=0x8004A818BFB912233c491871b3d84c89A494BD9e
LAST=$(mktemp)
anvil --port $PORT --silent --fork-url https://rpc.testnet.arc.io &
APID=$!; trap 'kill $APID 2>/dev/null; rm -f "$LAST"' EXIT
until cast chain-id --rpc-url $RPC >/dev/null 2>&1; do sleep 0.3; done
# A fresh key: Anvil's well-known accounts carry code on Arc testnet, so the fork would run it.
K=$(cast wallet new --json | python3 -c 'import json,sys;print(json.load(sys.stdin)["data"][0]["private_key"])'); ME=$(cast wallet address --private-key $K)
cast rpc --rpc-url $RPC anvil_setBalance $ME 0x56BC75E2D63100000 >/dev/null
row() { printf '%-58s %10s\n' "$1" "$2"; }
send() { local label=$1; shift; local j; j=$(cast send --rpc-url $RPC --private-key $K --json "$@"); 
  row "$label" "$(echo "$j" | python3 -c 'import json,sys;d=json.load(sys.stdin);assert d["status"]=="0x1",d;print(int(d["gasUsed"],16))')"; echo "$j" > "$LAST"; }
# registration_file(name, None) and (name, Some(endpoint)), percent-encoded as the node does (NON_ALPHANUMERIC).
enc() { python3 -c 'import sys,json,string;s=sys.argv[1];print("".join(c if c in string.ascii_letters+string.digits else "".join("%%%02X"%b for b in c.encode()) for c in s))' "$1"; }
# A host name of the usual length (main.rs names a node after its machine), and a peer ID and addresses of the
# usual shape: two on the LAN, TCP and QUIC, and one on a tailnet.
NAME="office-macmini-m4x"
PEER=12D3KooWD3eckifWpRn9wQpMG9R9hX3sD158z7EqHWmweQAJU5SA
A1=/ip4/192.168.1.23/tcp/41234; A2=/ip4/192.168.1.23/udp/41234/quic-v1; A3=/ip6/fd7a:115c:a1e0::1/tcp/41234
F0=$(python3 -c 'import json,sys;print(json.dumps({"type":"https://eips.ethereum.org/EIPS/eip-8004#registration-v1","name":sys.argv[1],"services":[],"supportedTrust":["reputation","crypto-economic"]},separators=(",",":")))' $NAME)
F1=$(python3 -c 'import json,sys;print(json.dumps({"type":"https://eips.ethereum.org/EIPS/eip-8004#registration-v1","name":sys.argv[1],"services":[{"name":"libp2p","endpoint":sys.argv[2]}],"supportedTrust":["reputation","crypto-economic"]},separators=(",",":")))' $NAME "$A1/p2p/$PEER")
URI0="data:application/json,$(enc "$F0")"; URI1="data:application/json,$(enc "$F1")"
echo "agentURI bytes: register ${#URI0}, with endpoint ${#URI1}"
send "register(agentURI) — ensure" $REG "register(string)" "$URI0"
ID=$(python3 -c 'import json,sys;d=json.load(open(sys.argv[1]));print(int([l for l in d["logs"] if l["address"].lower()=="0x8004a818bfb912233c491871b3d84c89a494bd9e"][-1]["topics"][1],16))' "$LAST")
BLK=$(python3 -c 'import json,sys;print(int(json.load(open(sys.argv[1]))["blockNumber"],16))' "$LAST")
hex() { printf '%s' "$1" | xxd -p | tr -d '\n'; }
send "setMetadata unbrowse.registeredAt — ensure" $REG "setMetadata(uint256,string,bytes)" $ID unbrowse.registeredAt 0x$(hex $BLK)
send "setMetadata unbrowse.peerId — publish" $REG "setMetadata(uint256,string,bytes)" $ID unbrowse.peerId 0x$(hex "[\"$PEER\"]")
ADDRS3="[[\"$A1\",\"$A2\",\"$A3\"]]"
send "setMetadata unbrowse.addrs (3 addresses) — publish" $REG "setMetadata(uint256,string,bytes)" $ID unbrowse.addrs 0x$(hex "$ADDRS3")
send "setMetadata unbrowse.version — publish" $REG "setMetadata(uint256,string,bytes)" $ID unbrowse.version 0x$(hex 0.1.0)
send "setAgentURI (with libp2p endpoint) — publish" $REG "setAgentURI(uint256,string)" $ID "$URI1"
A4=/ip4/203.0.113.9/tcp/41234
send "setMetadata unbrowse.addrs again (addresses changed)" $REG "setMetadata(uint256,string,bytes)" $ID unbrowse.addrs 0x$(hex "[[\"$A4\",\"$A2\",\"$A3\"]]")
send "setAgentURI again (endpoint changed)" $REG "setAgentURI(uint256,string)" $ID "data:application/json,$(enc "${F1/192.168.1.23/203.0.113.9}")"
