#!/usr/bin/env bash
# What each sponsored step costs: a node's key with no gas delegates to UnbrowseAccount (EIP-7702), and a sponsor
# pays for the writes the key signs, one `execute` each, the way the node's write layer relays them. On a local Anvil
# that forks Arc testnet, so the real ERC-8004 IdentityRegistry's code runs (and mints to a delegated account); every
# transaction goes to the local fork only, which reads the registry's code and state from Arc's public RPC. Settlement,
# its test USDC (Arc's 6 decimals) and the pool are the node's own embedded artifacts. Prints each transaction's
# gasUsed beside what the same write costs sent directly. The figures in docs/MONEY.md §5 come from here.
#
#   bash unbrowse-settlement/script/gas/sponsored-gas.sh
set -euo pipefail
export PATH="$HOME/.foundry/bin:$PATH"
REPO=${REPO:-$(cd "$(dirname "$0")/../../.." && pwd)}
ART=$REPO/unbrowse-node/app/contracts
PORT=${PORT:-8597}; RPC=http://127.0.0.1:$PORT
REG=0x8004A818BFB912233c491871b3d84c89A494BD9e
LAST=$(mktemp -d)
anvil --port $PORT --silent --hardfork prague --fork-url https://rpc.testnet.arc.io &
APID=$!; trap 'kill $APID 2>/dev/null; rm -rf "$LAST"' EXIT
until cast chain-id --rpc-url $RPC >/dev/null 2>&1; do sleep 0.3; done
CHAIN=$(cast chain-id --rpc-url $RPC)

# Fresh keys: Anvil's well-known accounts carry code on Arc testnet, so the fork would run it. The sponsor and the
# deployer are given gas on the fork; the two nodes never are.
new_key() { cast wallet new --json | python3 -c 'import json,sys;print(json.load(sys.stdin)["data"][0]["private_key"])'; }
KS=$(new_key); SPONSOR=$(cast wallet address --private-key $KS)
KN=$(new_key); NODE=$(cast wallet address --private-key $KN)       # relayed through the sponsor
KD=$(new_key); DIRECT=$(cast wallet address --private-key $KD)     # the same writes, paying its own gas
KA=$(new_key); AGENT=$(cast wallet address --private-key $KA)      # NODE's agent key
for a in $SPONSOR $DIRECT; do cast rpc --rpc-url $RPC anvil_setBalance $a 0x56BC75E2D63100000 >/dev/null; done

row() { printf '%-58s %10s %10s\n' "$1" "$2" "$3"; }
ok_gas() { python3 -c 'import json,sys;d=json.load(sys.stdin);assert d["status"]=="0x1",d;print(int(d["gasUsed"],16))'; }
# Each send's receipt is kept as the last one of its kind, for a value read from its logs.
direct() { cast send --rpc-url $RPC --private-key $KD --json "$@" | tee "$LAST/direct" | ok_gas; }
create() { local art=$1; shift; local code; code=$(python3 -c "import json;print(json.load(open('$ART/$art.json'))['bytecode']['object'])")
  local args=""; if [ $# -gt 0 ]; then args=$(cast abi-encode "$@" | sed 's/^0x//'); fi
  cast send --rpc-url $RPC --private-key $KS --json --create "${code}${args}" | python3 -c 'import json,sys;print(json.load(sys.stdin)["contractAddress"])'; }

DELEGATE=$(create UnbrowseAccount)
USDC=$(create USDC "constructor(uint8)" 6)
UNB=$(create UNB)
POOL=$(create UnbPool "constructor(address,address)" $USDC $UNB)
ANCHORS=0x00002b000100000e1000244f660802e06d44b80b8f1d39a95c0b0d7c65d08458e880409bbc683457104237c7f8ec8d00002b000100000e10002497280802683d2d0acb8c9b712a1948b27f741219298d0a450d612c483af444a4c0fb2b16
SET=$(create LeanSettlement "constructor(address,address,uint64,uint256,uint256,uint64,address,address,bytes,uint64)" $USDC $UNB 86400 50000000000000000000000 250000000000000000000000 30 $SPONSOR $POOL $ANCHORS 14)

# One sponsored write: the node signs execute([call]) at its nonce, the sponsor sends it to the node's address.
CALL_T="(address,uint256,bytes)[]"
relay() { # to calldata -> gasUsed
  local calls="[($1,0,$2)]" n dl dig sig
  n=$(cast call --rpc-url $RPC $NODE "nonce()(uint256)" | cut -d' ' -f1)
  dl=$(( $(cast block --rpc-url $RPC latest --field timestamp) + 600 ))
  dig=$(cast call --rpc-url $RPC $NODE "executeDigest($CALL_T,uint256,uint256)(bytes32)" "$calls" $n $dl)
  sig=$(cast wallet sign --no-hash --private-key $KN $dig)
  cast send --rpc-url $RPC --private-key $KS --json $NODE "execute($CALL_T,uint256,bytes)" "$calls" $dl $sig | tee "$LAST/relay" | ok_gas
}
both() { # label to sig args... : the write relayed for NODE, and sent directly by DIRECT
  local label=$1 to=$2 sig=$3; shift 3
  local data; data=$(cast calldata "$sig" "$@")
  row "$label" "$(relay $to $data)" "$(direct $to "$sig" "$@")"
}
row "step" "sponsored" "direct"

# The delegation: one type-4 transaction from the sponsor, to the node, with empty data, carrying the node's signed
# authorization for the delegate at the node's nonce.
AUTH=$(cast wallet sign-auth $DELEGATE --private-key $KN --nonce 0 --chain $CHAIN --rpc-url $RPC)
row "delegate (type-4, sponsor-sent)" "$(cast send --rpc-url $RPC --private-key $KS --json --force --auth $AUTH $NODE | ok_gas)" "-"
lc() { echo "$1" | tr 'A-F' 'a-f'; }
[ "$(lc $(cast code --rpc-url $RPC $NODE))" = "0xef0100$(lc ${DELEGATE#0x})" ] || { echo "the node isn't delegated"; exit 1; }

# The credit (R9.21 to R9.23): a node is granted it only once it holds the 5.00 eligibility deposit, its owner's own
# USDC (minted here from the test USDC's faucet), which the node approves and deposits itself.
for n in $NODE $DIRECT; do cast send --rpc-url $RPC --private-key $KS --json $USDC 'faucet(address,uint256)' $n 5000000 >/dev/null; done
both "approve Settlement for USDC (first deposit only)" $USDC "approve(address,uint256)" $SET $(cast max-uint)
both "deposit 5.00 (the eligibility deposit)" $SET "deposit(uint256)" 5000000
row "approve Settlement for the credit (sponsor, once)" "$(cast send --rpc-url $RPC --private-key $KS --json $USDC 'faucet(address,uint256)' $SPONSOR 1000000000 >/dev/null; cast send --rpc-url $RPC --private-key $KS --json $USDC 'approve(address,uint256)' $SET $(cast max-uint) | ok_gas)" "-"
row "grantCredit 0.10 USDC (sponsor, first for a node)" "$(cast send --rpc-url $RPC --private-key $KS --json $SET 'grantCredit(address,uint256)' $NODE 100000 | ok_gas)" "-"
row "grantCredit (another node)" "$(cast send --rpc-url $RPC --private-key $KS --json $SET 'grantCredit(address,uint256)' $DIRECT 100000 | ok_gas)" "-"

# The identity, as erc8004::ensure and erc8004::publish write it (the shapes identity-gas.sh uses).
enc() { python3 -c 'import sys,string;s=sys.argv[1];print("".join(c if c in string.ascii_letters+string.digits else "".join("%%%02X"%b for b in c.encode()) for c in s))' "$1"; }
hex() { printf '%s' "$1" | xxd -p | tr -d '\n'; }
NAME="office-macmini-m4x"; PEER=12D3KooWD3eckifWpRn9wQpMG9R9hX3sD158z7EqHWmweQAJU5SA
A1=/ip4/192.168.1.23/tcp/41234; A2=/ip4/192.168.1.23/udp/41234/quic-v1; A3=/ip6/fd7a:115c:a1e0::1/tcp/41234
F0=$(python3 -c 'import json,sys;print(json.dumps({"type":"https://eips.ethereum.org/EIPS/eip-8004#registration-v1","name":sys.argv[1],"services":[],"supportedTrust":["reputation","crypto-economic"]},separators=(",",":")))' $NAME)
F1=$(python3 -c 'import json,sys;print(json.dumps({"type":"https://eips.ethereum.org/EIPS/eip-8004#registration-v1","name":sys.argv[1],"services":[{"name":"libp2p","endpoint":sys.argv[2]}],"supportedTrust":["reputation","crypto-economic"]},separators=(",",":")))' $NAME "$A1/p2p/$PEER")
URI0="data:application/json,$(enc "$F0")"; URI1="data:application/json,$(enc "$F1")"
both "register(agentURI) (mints to the delegated account)" $REG "register(string)" "$URI0"
[ "$(cast call --rpc-url $RPC $REG 'balanceOf(address)(uint256)' $NODE | cut -d' ' -f1)" = 1 ] || { echo "the registry minted nothing to the delegated node"; exit 1; }
# Each identity's id, from its Registered event (agentId, the first indexed topic).
REGISTERED=$(cast keccak "Registered(uint256,string,address)")
agent_id() { python3 -c 'import json,sys;print([int(l["topics"][1],16) for l in json.load(open(sys.argv[1]))["logs"] if l["topics"][0]==sys.argv[2]][-1])' "$1" $REGISTERED; }
IDN=$(agent_id "$LAST/relay"); IDD=$(agent_id "$LAST/direct")
md() { # label key value
  local data; data=$(cast calldata "setMetadata(uint256,string,bytes)" $IDN "$2" 0x$(hex "$3"))
  row "$1" "$(relay $REG $data)" "$(direct $REG "setMetadata(uint256,string,bytes)" $IDD "$2" 0x$(hex "$3"))"
}
md "setMetadata unbrowse.registeredAt" unbrowse.registeredAt 12345678
md "setMetadata unbrowse.peerId" unbrowse.peerId "[\"$PEER\"]"
md "setMetadata unbrowse.addrs (3 addresses)" unbrowse.addrs "[[\"$A1\",\"$A2\",\"$A3\"]]"
md "setMetadata unbrowse.version" unbrowse.version 0.1.0
row "setAgentURI (with libp2p endpoint)" "$(relay $REG $(cast calldata 'setAgentURI(uint256,string)' $IDN "$URI1"))" "$(direct $REG 'setAgentURI(uint256,string)' $IDD "$URI1")"

# Settlement: the node's own writes.
entry() { cast keccak "unbrowse/entry/$1"; }
both "setFee 0.01 (first)" $SET "setFee(uint256)" 10000
# An entry or a root is the first lister's or poster's, so the direct node lists and posts its own.
list_both() { # label route-id-suffix description
  row "$1" "$(relay $SET $(cast calldata 'listEntry(bytes32,string,string)' $(entry n$2) shop.example.com "$3"))" "$(direct $SET 'listEntry(bytes32,string,string)' $(entry d$2) shop.example.com "$3")"
}
root_both() { row "$1" "$(relay $SET $(cast calldata 'postRoot(bytes32)' $(cast keccak n$2)))" "$(direct $SET 'postRoot(bytes32)' $(cast keccak d$2))"; }
list_both "listEntry, first route (joins the network)" r1 "Search the catalogue for products by keyword"
root_both "postRoot" root-1
list_both "listEntry, a later route" r2 "Read one product's price and stock"
root_both "postRoot (another root)" root-2
EXP=$(( $(cast block --rpc-url $RPC latest --field timestamp) + 30*86400 ))
row "authorizeAgent (new key, cap 100, 30 days)" "$(relay $SET $(cast calldata 'authorizeAgent(address,uint256,uint64)' $AGENT 100000000 $EXP))" "$(direct $SET 'authorizeAgent(address,uint256,uint64)' $AGENT 100000000 $EXP)"
both "holdRoute" $SET "holdRoute(bytes32)" $(entry r9)
both "releaseHold" $SET "releaseHold(bytes32)" $(entry r9)

# A claim of one credit line the node's agent signed on the other contributor's (DIRECT's) entry: it pays nobody, and
# its USDC goes back to the sponsor that granted the credit (R3.35).
LINE_T="(uint256,bytes32,uint256,bool,address[],bool)"; V_T="(address,address,uint64,uint256,uint64,uint64,bytes32)"
EP=$(cast call --rpc-url $RPC $SET "epoch()(uint64)" | cut -d' ' -f1)
claim_data() { # index entry cumulative
  local line="($1,$2,10000,true,[],true)" leaf v dig sig
  leaf=$(cast call --rpc-url $RPC $SET "lineLeaf($LINE_T)(bytes32)" "$line")
  v="($NODE,$AGENT,$EP,$3,$(($1 + 1)),$(($1 + 1)),$leaf)" # every line so far passed
  dig=$(cast call --rpc-url $RPC $SET "voucherDigest($V_T)(bytes32)" "$v")
  sig=$(cast wallet sign --no-hash --private-key $KA $dig)
  cast calldata "claimBatch($V_T[],bytes[],$LINE_T[],bytes32[][])" "[$v]" "[$sig]" "[$line]" "[[]]"
}
row "claim one credit line (first ever)" "$(relay $SET $(claim_data 0 $(entry dr1) 10000))" "-"
row "claim one credit line (later)" "$(relay $SET $(claim_data 1 $(entry dr1) 20000))" "-"
echo "credit left: $(cast call --rpc-url $RPC $SET 'creditOf(address)(uint256)' $NODE) (6 decimals); node's own gas: $(cast balance --rpc-url $RPC $NODE)"
