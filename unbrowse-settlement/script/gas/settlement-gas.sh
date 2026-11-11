#!/usr/bin/env bash
# Every Settlement, coin, pool and token write a node sends, on a local Anvil: the whole set deployed by
# script/DeployLean.s.sol (Domains, the five coin contracts, then Settlement), and each write in the shape the node sends
# it. Prints each transaction's gasUsed. Nothing touches a live chain.
#
#   bash unbrowse-settlement/script/gas/settlement-gas.sh
#
# It builds first (FOUNDRY_PROFILE=v4 forge build, then forge build): the deployment reads v4-core's PoolManager from
# out/v4. The devnet's test USDC counts in 18 decimals, as DeployLean's does.
set -euo pipefail
export PATH="$HOME/.foundry/bin:$PATH"
HERE=$(cd "$(dirname "$0")/../.." && pwd)
PORT=${PORT:-8599}
RPC=http://127.0.0.1:$PORT
exec 3>&1

(cd "$HERE" && FOUNDRY_PROFILE=v4 forge build >/dev/null && forge build >/dev/null)

anvil --port $PORT --silent --base-fee 20000000000 --code-size-limit 30000 &
APID=$!
trap 'kill $APID 2>/dev/null' EXIT
until cast chain-id --rpc-url $RPC >/dev/null 2>&1; do sleep 0.2; done

# Anvil's default accounts: 0 deploys, 1 contributes, 3 serves, 4 pays through agent key 5, 6 posts a root for others.
MN="test test test test test test test test test test test junk"
key() { cast wallet private-key --mnemonic "$MN" --mnemonic-index "$1"; }
K0=$(key 0); K1=$(key 1); K3=$(key 3); K4=$(key 4); K5=$(key 5); K6=$(key 6)
addr() { cast wallet address --private-key "$1"; }
A0=$(addr $K0); OWNER=$(addr $K1); SERVER=$(addr $K3); PAYER=$(addr $K4); PAGENT=$(addr $K5)

row() { printf '%-66s %10s\n' "$1" "$2" >&3; }
send() { # label key to sig args...
  local label=$1 k=$2; shift 2
  local j; j=$(cast send --rpc-url $RPC --private-key "$k" --json "$@") || { echo "$label failed" >&2; exit 1; }
  row "$label" "$(echo "$j" | python3 -c 'import json,sys;d=json.load(sys.stdin);assert d["status"]=="0x1",d;print(int(d["gasUsed"],16))')"
}
quiet() { local k=$1; shift; cast send --rpc-url $RPC --private-key "$k" "$@" >/dev/null; }
# An epoch is 86,400 blocks in DeployLean (one a second); time passes as blocks do.
EPOCH=86400
mine() { cast rpc --rpc-url $RPC anvil_mine $(printf '0x%x' $1) 0x1 >/dev/null; }
warp_days() { mine $(( $1 * EPOCH )); }
warp_days 1
E18=000000000000000000
CENT=10000000000000000 # 0.01 USDC in the devnet's 18 decimals

row "== deploy (script/DeployLean.s.sol: tokens, stand-in pool, v4 PoolManager, then the set in order) ==" ""
export DOMAIN_DEPOSIT=100$E18 DOMAIN_WITNESS_FEE=1$E18 DOMAIN_MINORITY_LOSS_BPS=2500
(cd "$HERE" && forge script script/DeployLean.s.sol --rpc-url $RPC --private-key $K0 --broadcast >/dev/null 2>&1) \
  || { echo "DeployLean failed" >&2; exit 1; }
RUN=$HERE/broadcast/DeployLean.s.sol/$(cast chain-id --rpc-url $RPC)/run-latest.json
python3 - "$RUN" >&3 <<'EOF'
import json, sys
run = json.load(open(sys.argv[1]))
for tx, r in zip(run["transactions"], run["receipts"]):
    if tx["transactionType"] == "CREATE":
        print(f'{"deploy " + (tx.get("contractName") or "PoolManager (v4-core, out/v4)"):<66} {int(r["gasUsed"], 16):>10}')
EOF
addr_of() { python3 -c "import json,sys;r=json.load(open('$RUN'));print([t['contractAddress'] for t in r['transactions'] if t['transactionType']=='CREATE' and t.get('contractName')=='$1'][0])"; }
USDC=$(addr_of USDC); UNB=$(addr_of UNB); POOL=$(addr_of UnbPool); SET=$(addr_of LeanSettlement)
COINS=$(addr_of RouteCoins); STAKES=$(addr_of CoinStakes); FETCH=$(addr_of CoinFetch)
LISTINGS=$(cast call --rpc-url $RPC $SET "listings()(address)")

row "== listing: signed listings under roots, credited at the first claim (R2.15, R2.18) ==" ""
L_T="(string,string,string,string,uint64,string,bytes32)"
TERMS='{"description":"a route","price":{"amount":"'$CENT'","currency":"USDC","kind":"detail_fee"},"response":null}'
TERMS_HEX=0x$(printf '%s' "$TERMS" | xxd -p | tr -d '\n')
TERMS_HASH=$(cast keccak "$TERMS")
entry() { cast call --rpc-url $RPC $LISTINGS "entryIdOf(string)(bytes32)" "sha256:body-$1"; }
listing_of() { echo "(\"$1\",\"$2\",\"sha256:body-$1\",\"$(echo $3 | tr A-F a-f)\",1,\"\",$TERMS_HASH)"; }
digest_of() { cast call --rpc-url $RPC $LISTINGS "digest($L_T)(bytes32)" "$1"; }
leaf_of() { cast call --rpc-url $RPC $LISTINGS "leafOf(bytes32)(bytes32)" $(digest_of "$1"); }
sig_of() { cast wallet sign --no-hash --private-key $2 $(digest_of "$1"); }
LR1=$(listing_of r1 shop.example.com $OWNER); LR2=$(listing_of r2 news.example.org $OWNER)
send "setFee 0.01" $K1 $SET "setFee(uint256)" $CENT
send "postRoot (a contributor's own root)" $K1 $SET "postRoot(bytes32)" $(leaf_of "$LR1")
send "postRoot (another's root, R2.20)" $K6 $SET "postRoot(bytes32)" $(leaf_of "$LR2")

row "== a payer: deposit and agent key ==" ""
quiet $K0 $USDC "faucet(address,uint256)" $PAYER 100$E18
send "approve Settlement for USDC (first deposit only)" $K4 $USDC "approve(address,uint256)" $SET $(cast max-uint)
send "deposit 1 USDC (first)" $K4 $SET "deposit(uint256)" 1$E18
send "deposit (a top-up)" $K4 $SET "deposit(uint256)" 1$E18
EXP=$(( $(cast block-number --rpc-url $RPC) + 30*EPOCH ))
send "authorizeAgent (new key, cap 100, 30 days)" $K4 $SET "authorizeAgent(address,uint256,uint64)" $PAGENT 100$E18 $EXP

LINE_T="(uint256,bytes32,uint256,bool,address[],uint256)"
V_T="(address,address,uint64,uint256,uint64,uint64,bytes32)"
SHOWN_T="($L_T,bytes,bytes32,uint256,bytes32[])"
FAILED=0
voucher_of() { # index line cumulative -> $V and its signature $SIG
  local idx=$1 line=$2 cum=$3
  local ep; ep=$(cast call --rpc-url $RPC $SET "epoch()(uint64)" | cut -d" " -f1)
  local leaf; leaf=$(cast call --rpc-url $RPC $SET "lineLeaf($LINE_T)(bytes32)" "$line")
  V="($PAYER,$PAGENT,$ep,$cum,$((idx + 1)),$((idx + 1 - FAILED)),$leaf)"
  SIG=$(cast wallet sign --no-hash --private-key $K5 $(cast call --rpc-url $RPC $SET "voucherDigest($V_T)(bytes32)" "$V"))
}
claim_one() { # label index entry amount holders cumulative [passed]
  local label=$1 idx=$2 ent=$3 amt=$4 holders=$5 cum=$6 passed=${7:-true}
  local line="($idx,$ent,$amt,$passed,$holders,0)"
  voucher_of $idx "$line" $cum
  send "$label" $K4 $SET "claimBatch($V_T[],bytes[],$LINE_T[],bytes32[][])" "[$V]" "[$SIG]" "[$line]" "[[]]"
}
show_and_claim_one() { # label index listing key amount holders cumulative
  local label=$1 idx=$2 l=$3 k=$4 amt=$5 holders=$6 cum=$7
  local cid; cid=$(echo "$l" | cut -d, -f3 | tr -d '"')
  local ent; ent=$(cast call --rpc-url $RPC $LISTINGS "entryIdOf(string)(bytes32)" "$cid")
  local line="($idx,$ent,$amt,true,$holders,0)"
  voucher_of $idx "$line" $cum
  local shown="($l,$(sig_of "$l" $k),$(leaf_of "$l"),0,[])"
  send "$label" $K4 $LISTINGS "showAndClaim($SHOWN_T[],bytes[],$V_T[],bytes[],$LINE_T[],bytes32[][])" "[$shown]" "[$TERMS_HEX]" "[$V]" "[$SIG]" "[$line]" "[[]]"
}

row "== claims (65 route / 30 site / 5 burn) ==" ""
show_and_claim_one "showAndClaim: a body's first line, no coin yet (route share owed to its lister)" 0 "$LR1" $K1 $CENT "[$SERVER]" $CENT
claim_one "claim: a later line, no coin (owed)" 1 $(entry r1) $CENT "[$SERVER]" $((2 * CENT))
show_and_claim_one "showAndClaim: a second body's first line" 2 "$LR2" $K1 $CENT "[$SERVER]" $((3 * CENT))

row "== a coin: launch, the fetch buying it, stake ==" ""
quiet $K0 $UNB "faucet(address,uint256)" $OWNER 1000$E18
send "approve RouteCoins for UNB (first launch only)" $K1 $UNB "approve(address,uint256)" $COINS $(cast max-uint)
DEADLINE=$(( $(cast block --rpc-url $RPC -f timestamp) + 3600 ))
send "launch r1's coin with 100 UNB (the lister's first buy)" $K1 $COINS "launch(bytes32,uint256,uint256,uint256,address)" $(entry r1) 100$E18 0 $DEADLINE $OWNER
COIN=$(cast call --rpc-url $RPC $COINS "coinOf(bytes32)(address)" $(entry r1))
send "approve CoinStakes for the coin" $K1 $COIN "approve(address,uint256)" $STAKES $(cast max-uint)
HELD=$(cast call --rpc-url $RPC $COIN "balanceOf(address)(uint256)" $OWNER | cut -d' ' -f1)
send "stake the lister's coins (a day's exit)" $K1 $STAKES "stake(address,uint256,uint64)" $COIN $HELD 86400
mine 1000 # past the fetch's price window
claim_one "claim: a line that buys r1's coin for the payer, staked (no earlier stake earning)" 3 $(entry r1) $CENT "[$SERVER]" $((4 * CENT))
claim_one "claim: a line that checks the lister (it served its own listing)" 4 $(entry r1) $CENT "[$OWNER]" $((5 * CENT))
warp_days 1
claim_one "claim: a line that pays earlier checked stake and buys" 0 $(entry r1) $CENT "[$SERVER]" $CENT
claim_one "claim: a line on the other body (owed, no coin)" 1 $(entry r2) $CENT "[$SERVER]" $((2 * CENT))
FAILED=6
claim_one "claim: a failed line past the free-failure cap (R4.22)" 8 $(entry r1) $CENT "[]" $((9 * CENT)) false
FAILED=0
send "delistEntry" $K1 $SET "delistEntry(bytes32)" $(entry r2)
send "relistEntry" $K1 $SET "relistEntry(bytes32)" $(entry r2)

row "== payouts ==" ""
send "CoinStakes.claim (the lister's USDC from stake)" $K1 $STAKES "claim(address)" $COIN
send "CoinFetch.withdraw (the lister's coin.split USDC)" $K1 $FETCH "withdraw()"
send "requestUnstake (the lister's lot)" $K1 $STAKES "requestUnstake(address,uint64,uint256)" $COIN 86400 1$E18
send "requestWithdraw" $K4 $SET "requestWithdraw(uint256)" $((50 * CENT))
warp_days 2
send "withdraw the unstaked coins" $K1 $STAKES "withdraw(address,uint64)" $COIN 86400
send "withdraw (two epochs later)" $K4 $SET "withdraw()"
send "revokeAgent" $K4 $SET "revokeAgent(address)" $PAGENT

row "== the burn (R4.6) ==" ""
send "burnBatch (once an epoch, anyone)" $K3 $SET "burnBatch()"

row "== the pool ==" ""
quiet $K0 $USDC "faucet(address,uint256)" $SERVER 1000$E18
quiet $K0 $UNB "faucet(address,uint256)" $SERVER 1000$E18
quiet $K3 $USDC "approve(address,uint256)" $POOL $(cast max-uint)
quiet $K3 $UNB "approve(address,uint256)" $POOL $(cast max-uint)
send "addLiquidity (a later provider)" $K3 $POOL "addLiquidity(uint256,uint256,uint256,address)" 1000$E18 1000$E18 0 $SERVER
SH=$(cast call --rpc-url $RPC $POOL "balanceOf(address)(uint256)" $SERVER | cut -d' ' -f1)
send "removeLiquidity (all of it)" $K3 $POOL "removeLiquidity(uint256,uint256,uint256,address)" $SH 0 0 $SERVER
