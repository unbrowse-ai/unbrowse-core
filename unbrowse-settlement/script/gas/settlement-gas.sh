#!/usr/bin/env bash
# Every Settlement, pool and token write a node sends, on a local Anvil: the node's own embedded artifacts, deployed
# in the order chain::deploy_as sends them, and each write in the shape the node sends it. Prints each transaction's
# gasUsed. The figures in docs/MONEY.md come from here. Nothing touches a live chain.
#
#   bash unbrowse-settlement/script/gas/settlement-gas.sh
#   USDC_DECIMALS=6 bash …   the same on a test USDC of Arc's own 6 decimals (the default is the devnet's 18)
set -euo pipefail
export PATH="$HOME/.foundry/bin:$PATH"
REPO=${REPO:-$(cd "$(dirname "$0")/../../.." && pwd)}
ART=$REPO/unbrowse-node/app/contracts
PORT=${PORT:-8599}
RPC=http://127.0.0.1:$PORT
# Rows go to the script's own output, also from inside the $(…) that keeps a new contract's address.
exec 3>&1

anvil --port $PORT --silent --base-fee 20000000000 &
APID=$!
trap 'kill $APID 2>/dev/null' EXIT
until cast chain-id --rpc-url $RPC >/dev/null 2>&1; do sleep 0.2; done

# Anvil's default accounts: 0 deploys (the platform-share recipient, nothing more), 1 contributes, 3 serves, 4 pays
# through agent key 5.
MN="test test test test test test test test test test test junk"
key() { cast wallet private-key --mnemonic "$MN" --mnemonic-index "$1"; }
K0=$(key 0); K1=$(key 1); K3=$(key 3); K4=$(key 4); K5=$(key 5)
addr() { cast wallet address --private-key "$1"; }
A0=$(addr $K0); OWNER=$(addr $K1); SERVER=$(addr $K3); PAYER=$(addr $K4); PAGENT=$(addr $K5)

gas_of() { cast receipt --rpc-url $RPC "$1" gasUsed; }
row() { printf '%-58s %10s\n' "$1" "$2" >&3; }
send() { # label key to sig args...
  local label=$1 k=$2; shift 2
  local tx; tx=$(cast send --rpc-url $RPC --private-key "$k" --json "$@" | python3 -c 'import json,sys;d=json.load(sys.stdin);print(d["transactionHash"]) if d["status"]=="0x1" else sys.exit("reverted: "+json.dumps(d))')
  row "$label" "$(gas_of $tx)"
}
create() { # label artifact [ctor-sig args...] -> prints address
  local label=$1 art=$2; shift 2
  local code; code=$(python3 -c "import json;print(json.load(open('$ART/$art.json'))['bytecode']['object'])")
  local args=""
  if [ $# -gt 0 ]; then args=$(cast abi-encode "$@" | sed 's/^0x//'); fi
  local j; j=$(cast send --rpc-url $RPC --private-key $K0 --json --create "${code}${args}")
  local tx; tx=$(echo "$j" | python3 -c 'import json,sys;print(json.load(sys.stdin)["transactionHash"])')
  row "$label" "$(gas_of $tx)"
  cast receipt --rpc-url $RPC $tx contractAddress
}
warp_days() { cast rpc --rpc-url $RPC evm_increaseTime $(( $1 * 86400 )) >/dev/null; cast rpc --rpc-url $RPC evm_mine >/dev/null; }
E18=000000000000000000
# USDC amounts are whole USDC followed by $EU, in the test USDC's decimals; UNB amounts follow $E18.
USDC_DECIMALS=${USDC_DECIMALS:-18}
EU=$(printf '%0*d' "$USDC_DECIMALS" 0)
# A fee of 0.01 USDC, and of 0.0095 (an auto-reprice), in the USDC's units.
CENT=$(python3 -c "print(10**$USDC_DECIMALS // 100)"); CENT95=$(python3 -c "print(10**$USDC_DECIMALS * 95 // 10000)")
SEED=1000000$E18
SEED_USDC=1000000$EU

row "== deploy (chain::deploy_as, as unbrowse-node chain deploy sends it) ==" ""
USDC=$(create "deploy test USDC" USDC "constructor(uint8)" $USDC_DECIMALS)
UNB=$(create "deploy test UNB" UNB)
POOL=$(create "deploy the stand-in pool" UnbPool "constructor(address,address)" $USDC $UNB)
send "mint the pool's USDC (faucet)" $K0 $USDC "faucet(address,uint256)" $A0 $SEED_USDC
send "mint the pool's UNB (faucet)" $K0 $UNB "faucet(address,uint256)" $A0 $SEED
send "approve the pool's USDC" $K0 $USDC "approve(address,uint256)" $POOL $SEED_USDC
send "approve the pool's UNB" $K0 $UNB "approve(address,uint256)" $POOL $SEED
send "seed the pool (addLiquidity, first)" $K0 $POOL "addLiquidity(uint256,uint256,uint256,address)" $SEED_USDC $SEED 0 $A0
# The IANA root anchors and the 14-epoch escrow wait, as chain::ROOT_ANCHORS and chain::ESCROW_WAIT have them; the
# constructor makes the DNSSEC verifier on them.
ANCHORS=0x00002b000100000e1000244f660802e06d44b80b8f1d39a95c0b0d7c65d08458e880409bbc683457104237c7f8ec8d00002b000100000e10002497280802683d2d0acb8c9b712a1948b27f741219298d0a450d612c483af444a4c0fb2b16
# The route stakes name the Settlement deployed straight after them: the deployer's next contract.
NEXT=$(cast compute-address --nonce $(( $(cast nonce --rpc-url $RPC $A0) + 1 )) $A0 | awk '{print $NF}')
STAKES=$(create "deploy RouteStakes (naming the next contract)" RouteStakes "constructor(address,uint64)" $NEXT 86400)
SET=$(create "deploy LeanSettlement (and its DNSSEC verifier)" LeanSettlement "constructor(address,address,uint64,uint256,uint256,uint64,address,address,bytes,uint64,address,address)" $USDC $UNB 86400 50000$E18 250000$E18 30 $A0 $POOL $ANCHORS 14 0x0000000000000000000000000000000000000000 $STAKES)
[ "$(echo $SET | tr A-F a-f)" = "$(echo $NEXT | tr A-F a-f)" ] || { echo "Settlement isn't where the route stakes expect it" >&2; exit 1; }
DELEGATE=$(create "deploy the account delegate (UnbrowseAccount)" UnbrowseAccount)

row "== a new contributor's first writes (owner key) ==" ""
entry() { cast keccak "unbrowse/entry/$1"; }
send "setFee 0.01 (first, STARTING_FEE)" $K1 $SET "setFee(uint256)" $CENT
send "setFee (auto-reprice, a later change)" $K1 $SET "setFee(uint256)" $CENT95
send "listEntry, first route (joins the network)" $K1 $SET "listEntry(bytes32,string,string)" $(entry r1) "shop.example.com" "Search the catalogue for products by keyword"
send "listEntry, second route" $K1 $SET "listEntry(bytes32,string,string)" $(entry r2) "shop.example.com" "Read one product's price and stock"
send "listEntry, third route, another site" $K1 $SET "listEntry(bytes32,string,string)" $(entry r3) "news.example.org" "Latest headlines in a section"
send "postRoot (first post of a root)" $K1 $SET "postRoot(bytes32)" $(cast keccak root-1)
send "postRoot (another root)" $K1 $SET "postRoot(bytes32)" $(cast keccak root-2)
send "delistEntry" $K1 $SET "delistEntry(bytes32)" $(entry r3)
send "listEntry again after delisting (relist)" $K1 $SET "listEntry(bytes32,string,string)" $(entry r3) "news.example.org" "Latest headlines in a section"
send "holdRoute (another contributor's entry)" $K3 $SET "holdRoute(bytes32)" $(entry r1)
send "releaseHold" $K3 $SET "releaseHold(bytes32)" $(entry r1)
send "holdRoute again" $K3 $SET "holdRoute(bytes32)" $(entry r1)

row "== a payer: deposit, agent key, claims (owner key) ==" ""
send "(devnet) mint USDC to the payer" $K0 $USDC "faucet(address,uint256)" $PAYER 100$EU
send "approve Settlement for USDC (first deposit only)" $K4 $USDC "approve(address,uint256)" $SET $(cast max-uint)
send "deposit 1 USDC (first)" $K4 $SET "deposit(uint256)" 1$EU
send "deposit (a top-up)" $K4 $SET "deposit(uint256)" 1$EU
EXP=$(( $(cast block --rpc-url $RPC latest --field timestamp) + 30*86400 ))
send "authorizeAgent (new key, cap 100, 30 days)" $K4 $SET "authorizeAgent(address,uint256,uint64)" $PAGENT 100$EU $EXP

LINE_T="(uint256,bytes32,uint256,bool,address[])"
V_T="(address,address,uint64,uint256,bytes32)"
claim_one() { # label index entry amount holders cumulative
  local label=$1 idx=$2 ent=$3 amt=$4 holders=$5 cum=$6 to=${7:-send}
  local ep; ep=$(cast call --rpc-url $RPC $SET "epoch()(uint64)" | cut -d" " -f1)
  local line="($idx,$ent,$amt,true,$holders)"
  local leaf; leaf=$(cast call --rpc-url $RPC $SET "lineLeaf($LINE_T)(bytes32)" "$line")
  local v="($PAYER,$PAGENT,$ep,$cum,$leaf)"
  local dig; dig=$(cast call --rpc-url $RPC $SET "voucherDigest($V_T)(bytes32)" "$v")
  local sig; sig=$(cast wallet sign --no-hash --private-key $K5 $dig)
  # One line is a batch of one: claimBatch is the only claim.
  $to "$label" $K4 $SET "claimBatch($V_T[],bytes[],$LINE_T[],bytes32[][])" "[$v]" "[$sig]" "[$line]" "[[]]"
}
quiet() { shift; cast send --rpc-url $RPC --private-key "$1" "${@:2}" >/dev/null; }
# Each claim is a fresh voucher with one line, its own root: the shape of a claim the node sends for one line.
claim_one "claim: first line for a contributor, no server (bond short: withhold via pool, burn via pool)" 0 $(entry r1) $CENT "[]" $CENT
claim_one "claim: a later line, no server" 1 $(entry r1) $CENT "[]" $((2 * CENT))
claim_one "claim: a line naming one server (first for that server)" 2 $(entry r2) $CENT "[$SERVER]" $((3 * CENT))
claim_one "claim: a line naming one server (later)" 3 $(entry r2) $CENT "[$SERVER]" $((4 * CENT))

row "== the route pool (R6.24 to R6.30; contributor, payer, a delegator) ==" ""
# The contributor's bond has a little UNB from withholding: it stakes a thousandth of a UNB of it on r1.
send "stakeOn (first)" $K1 $STAKES "stakeOn(bytes32,uint256)" $(entry r1) 1000000000000000
claim_one "claim: a line that is the contributor's first check (its stake warms)" 4 $(entry r1) $CENT "[]" $((5 * CENT))
warp_days 1
claim_one "claim: a line on a route with counted stake (first of the epoch: warm-up fold, check moved)" 0 $(entry r1) $CENT "[]" $CENT
claim_one "claim: a later line, counted stake" 1 $(entry r1) $CENT "[]" $((2 * CENT))
claim_one "claim: a line on a route with no stake (r2, one server)" 2 $(entry r2) $CENT "[$SERVER]" $((3 * CENT))
warp_days 5
claim_one "claim: the first line after the stake lapsed (lapse bucket fold, the check warms it again)" 0 $(entry r1) $CENT "[]" $CENT
send "collectPool (pool earnings, as a claim)" $K1 $SET "collectPool(bytes32)" $(entry r1)
send "unstakeFrom (all of it; it cools)" $K1 $STAKES "unstakeFrom(bytes32,uint256)" $(entry r1) 1000000000000000
send "(devnet) mint UNB to a delegator" $K0 $UNB "faucet(address,uint256)" $PAYER 10$E18
send "approve the route stakes for UNB (delegator)" $K4 $UNB "approve(address,uint256)" $STAKES $(cast max-uint)
send "delegate 1 UNB (first)" $K4 $STAKES "delegate(address,uint256)" $OWNER 1$E18
send "setCommission" $K1 $STAKES "setCommission(uint256)" 2000
send "undelegate (all of it)" $K4 $STAKES "undelegate(address,uint256,bytes32[])" $OWNER 1$E18 "[]"

send "requestWithdraw" $K4 $SET "requestWithdraw(uint256)" $((50 * CENT))
warp_days 2
send "withdraw (two epochs later)" $K4 $SET "withdraw()"
send "revokeAgent" $K4 $SET "revokeAgent(address)" $PAGENT

row "== the bond (owner key, UNB) ==" ""
send "(devnet) mint UNB to the contributor" $K0 $UNB "faucet(address,uint256)" $OWNER 400000$E18
send "approve Settlement for UNB (first postBond only)" $K1 $UNB "approve(address,uint256)" $SET $(cast max-uint)
send "postBond 300,000 UNB" $K1 $SET "postBond(uint256)" 300000$E18
send "requestUnbond 10,000 UNB (bond above the base)" $K1 $SET "requestUnbond(uint256)" 10000$E18
warp_days 30
send "unbond (30 epochs later)" $K1 $SET "unbond()"
send "release (stake taken off a route, cooled)" $K1 $STAKES "release(bytes32)" $(entry r1)
send "withdrawExit (undelegated UNB, 30 epochs later)" $K4 $STAKES "withdrawExit(address)" $OWNER
send "leave (the whole bond unbonds, its entries leave the live set)" $K1 $SET "leave()"

row "== earnings ==" ""
warp_days 14
send "withdrawVested (contributor)" $K1 $SET "withdrawVested()"
send "withdrawVested (server)" $K3 $SET "withdrawVested()"
# claimEscrow takes a DNSSEC proof signed under the root, which a local chain has no way to get: its gas, against a
# signed test zone, is in `forge test --match-test test_escrow --gas-report`.

row "== the pool ==" ""
send "(devnet) mint USDC to an LP" $K0 $USDC "faucet(address,uint256)" $SERVER 1000$EU
send "(devnet) mint UNB to an LP" $K0 $UNB "faucet(address,uint256)" $SERVER 1000$E18
send "approve the pool's USDC (LP)" $K3 $USDC "approve(address,uint256)" $POOL $(cast max-uint)
send "approve the pool's UNB (LP)" $K3 $UNB "approve(address,uint256)" $POOL $(cast max-uint)
send "addLiquidity (a later provider)" $K3 $POOL "addLiquidity(uint256,uint256,uint256,address)" 1000$EU 1000$E18 0 $SERVER
SH=$(cast call --rpc-url $RPC $POOL "balanceOf(address)(uint256)" $SERVER | cut -d' ' -f1)
send "removeLiquidity (all of it)" $K3 $POOL "removeLiquidity(uint256,uint256,uint256,address)" $SH 0 0 $SERVER
# The pool is fixed at construction: nobody, the deployer included, can name another (R10.3).
