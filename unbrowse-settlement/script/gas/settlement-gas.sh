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
# through agent key 5, 6 posts the reserve's listing roots (R2.20), 7 contributes with no gas of its own.
MN="test test test test test test test test test test test junk"
key() { cast wallet private-key --mnemonic "$MN" --mnemonic-index "$1"; }
K0=$(key 0); K1=$(key 1); K3=$(key 3); K4=$(key 4); K5=$(key 5); K6=$(key 6); K7=$(key 7)
addr() { cast wallet address --private-key "$1"; }
A0=$(addr $K0); OWNER=$(addr $K1); SERVER=$(addr $K3); PAYER=$(addr $K4); PAGENT=$(addr $K5); RESERVE=$(addr $K6); EARNER=$(addr $K7)

gas_of() { cast receipt --rpc-url $RPC "$1" gasUsed; }
row() { printf '%-58s %10s\n' "$1" "$2" >&3; }
send() { # label key to sig args...
  local label=$1 k=$2; shift 2
  local tx; tx=$(cast send --rpc-url $RPC --private-key "$k" --json "$@" | python3 -c 'import json,sys;d=json.load(sys.stdin);print(d["transactionHash"]) if d.get("status")=="0x1" else sys.exit("reverted: "+json.dumps(d))') || { echo "$label failed" >&2; exit 1; }
  row "$label" "$(gas_of $tx)"
}
quiet() { shift; cast send --rpc-url $RPC --private-key "$1" "${@:2}" >/dev/null; }
create() { # label artifact [ctor-sig args...] -> prints address
  local label=$1 art=$2; shift 2
  local code; code=$(python3 -c "import json;print(json.load(open('$ART/$art.json'))['bytecode']['object'])")
  local args=""
  if [ $# -gt 0 ]; then args=$(cast abi-encode "$@" | sed 's/^0x//'); fi
  local j; j=$(cast send --rpc-url $RPC --private-key $K0 --json --create "${code}${args}") || { echo "$label: deploy reverted" >&2; exit 1; }
  local tx; tx=$(echo "$j" | python3 -c 'import json,sys;d=json.load(sys.stdin);print(d["transactionHash"]) if d.get("status")=="0x1" else sys.exit("deploy reverted: "+json.dumps(d))') || exit 1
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
# The open values (R10.11) the constructors refuse zero of, as the node's devnet stand-ins take them (`DEVNET_OPEN`):
# `fraud.juror_stake` in whole UNB, `domain.deposit` and `domain.witness_fee` in whole USDC, `domain.minority_loss`
# as a share of an answer deposit (0.25, in whole basis points). `chain deploy` takes each from the owner.
JUROR_STAKE=1000$E18
DOMAIN_DEPOSIT=100$EU
DOMAIN_WITNESS_FEE=1$EU
DOMAIN_MINORITY_LOSS_BPS=2500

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
# domain proofs' constructor makes the DNSSEC verifier on them.
ANCHORS=0x00002b000100000e1000244f660802e06d44b80b8f1d39a95c0b0d7c65d08458e880409bbc683457104237c7f8ec8d00002b000100000e10002497280802683d2d0acb8c9b712a1948b27f741219298d0a450d612c483af444a4c0fb2b16
# The leak proof's verifier: SP1's mock shape on a local chain.
VERIFIER=$(create "deploy the mock leak verifier" SP1MockVerifier)
# The route stakes, the domain proofs and the bounties name the Settlement deployed straight after them, the deployer's
# next contract but three (bounties ship in every deployment: R8.11 decided, owner, 4 November 2026).
NEXT=$(cast compute-address --nonce $(( $(cast nonce --rpc-url $RPC $A0) + 3 )) $A0 | awk '{print $NF}')
STAKES=$(create "deploy RouteStakes (naming the contract after next)" RouteStakes "constructor(address,uint64,address,bytes32,uint256)" $NEXT 86400 $VERIFIER 0x$(printf '%064d' 0) $JUROR_STAKE)
DOMAINS=$(create "deploy Domains (and its DNSSEC verifier)" Domains "constructor(address,bytes,uint64,uint64,uint256,uint256,uint256)" $NEXT $ANCHORS 14 86400 $DOMAIN_DEPOSIT $DOMAIN_WITNESS_FEE $DOMAIN_MINORITY_LOSS_BPS)
BOUNTIES=$(create "deploy Bounties" Bounties "constructor(address,address)" $NEXT $UNB)
SET=$(create "deploy LeanSettlement" LeanSettlement "constructor(address,address,uint64,uint64,address,address,address,address,address,address)" $USDC $UNB 86400 30 $A0 $POOL 0x0000000000000000000000000000000000000000 $STAKES $DOMAINS $BOUNTIES)
[ "$(echo $SET | tr A-F a-f)" = "$(echo $NEXT | tr A-F a-f)" ] || { echo "Settlement isn't where the route stakes expect it" >&2; exit 1; }

LISTINGS=$(cast call --rpc-url $RPC $SET "listings()(address)")
FAILS=$(cast call --rpc-url $RPC $SET "failures()(address)")

row "== listing: signed listings under roots, nothing written per listing (R2.15) ==" ""
# A listing is signed and spread; the chain holds only roots, and learns a listing at its first claim, which credits
# the body's entry (`Listings.entryIdOf(contentId)`) to its contributor. Each route's body here is its own content.
L_T="(string,string,string,string,uint64,string,bytes32)"
TERMS='{"description":"a route","price":{"amount":"'$CENT'","currency":"USDC","kind":"detail_fee"},"response":null}'
TERMS_HEX=0x$(printf '%s' "$TERMS" | xxd -p | tr -d '\n')
TERMS_HASH=$(cast keccak "$TERMS")
entry() { cast call --rpc-url $RPC $LISTINGS "entryIdOf(string)(bytes32)" "sha256:body-$1"; }
route() { cast keccak "unbrowse/entry/$1"; }
listing_of() { # route site agent-address -> the Listing tuple
  echo "(\"$1\",\"$2\",\"sha256:body-$1\",\"$(echo $3 | tr A-F a-f)\",1,\"\",$TERMS_HASH)"
}
leaf_of() { # listing -> its leaf
  local d; d=$(cast call --rpc-url $RPC $LISTINGS "digest($L_T)(bytes32)" "$1")
  cast call --rpc-url $RPC $LISTINGS "leafOf(bytes32)(bytes32)" $d
}
sig_of() { # listing key -> the contributor's signature
  local d; d=$(cast call --rpc-url $RPC $LISTINGS "digest($L_T)(bytes32)" "$1")
  cast wallet sign --no-hash --private-key $2 $d
}
# r1 and r2 on one site, r3 on another, each alone under a root of its own (the leaf is the root); s1 a skill, which
# names no site (R4.9); e1 the gasless earner's, under the reserve's root.
LR1=$(listing_of r1 shop.example.com $OWNER); LR2=$(listing_of r2 shop.example.com $OWNER); LR3=$(listing_of r3 news.example.org $OWNER)
LS1=$(listing_of s1 "" $OWNER); LE1=$(listing_of e1 shop.example.com $EARNER)
send "setFee 0.01 (optional: a listing lists its own price)" $K1 $SET "setFee(uint256)" $CENT
send "setFee (auto-reprice, a later change)" $K1 $SET "setFee(uint256)" $CENT95
send "postRoot (a contributor's own root, any number of listings)" $K1 $SET "postRoot(bytes32)" $(leaf_of "$LR1")
send "postRoot (another root)" $K1 $SET "postRoot(bytes32)" $(leaf_of "$LR2")
quiet x $K1 $SET "postRoot(bytes32)" $(leaf_of "$LR3")
quiet x $K1 $SET "postRoot(bytes32)" $(leaf_of "$LS1")
send "postRoot (the reserve's root, R2.20: the earner sends no transaction)" $K6 $SET "postRoot(bytes32)" $(leaf_of "$LE1")
send "holdRoute (another contributor's route)" $K3 $STAKES "holdRoute(bytes32)" $(route r1)
send "releaseHold" $K3 $STAKES "releaseHold(bytes32)" $(route r1)
send "holdRoute again" $K3 $STAKES "holdRoute(bytes32)" $(route r1)

row "== a payer: deposit, agent key, claims (owner key) ==" ""
send "(devnet) mint USDC to the payer" $K0 $USDC "faucet(address,uint256)" $PAYER 100$EU
send "approve Settlement for USDC (first deposit only)" $K4 $USDC "approve(address,uint256)" $SET $(cast max-uint)
send "deposit 1 USDC (first)" $K4 $SET "deposit(uint256)" 1$EU
send "deposit (a top-up)" $K4 $SET "deposit(uint256)" 1$EU
EXP=$(( $(cast block --rpc-url $RPC latest --field timestamp) + 30*86400 ))
send "authorizeAgent (new key, cap 100, 30 days)" $K4 $SET "authorizeAgent(address,uint256,uint64)" $PAGENT 100$EU $EXP

LINE_T="(uint256,bytes32,uint256,bool,address[],uint256)"
V_T="(address,address,uint64,uint256,uint64,uint64,bytes32)"
SHOWN_T="($L_T,bytes,bytes32,uint256,bytes32[])"
# The voucher's counts (R3.13): every line so far and the passed ones. Each claim below is one line under its own
# voucher, so the counts run on with the line's index; FAILED counts the failed ones signed so far.
FAILED=0
voucher_of() { # index line cumulative -> voucher, and its signature in $SIG
  local idx=$1 line=$2 cum=$3
  local ep; ep=$(cast call --rpc-url $RPC $SET "epoch()(uint64)" | cut -d" " -f1)
  local leaf; leaf=$(cast call --rpc-url $RPC $SET "lineLeaf($LINE_T)(bytes32)" "$line")
  V="($PAYER,$PAGENT,$ep,$cum,$((idx + 1)),$((idx + 1 - FAILED)),$leaf)"
  local dig; dig=$(cast call --rpc-url $RPC $SET "voucherDigest($V_T)(bytes32)" "$V")
  SIG=$(cast wallet sign --no-hash --private-key $K5 $dig)
}
claim_one() { # label index entry amount holders cumulative [passed]
  local label=$1 idx=$2 ent=$3 amt=$4 holders=$5 cum=$6 passed=${7:-true}
  local line="($idx,$ent,$amt,$passed,$holders,0)"
  voucher_of $idx "$line" $cum
  # One line is a batch of one: claimBatch is the one claim of lines on credited entries.
  send "$label" $K4 $SET "claimBatch($V_T[],bytes[],$LINE_T[],bytes32[][])" "[$V]" "[$SIG]" "[$line]" "[[]]"
}
show_and_claim_one() { # label index listing key amount holders cumulative sender [terms]
  local label=$1 idx=$2 l=$3 k=$4 amt=$5 holders=$6 cum=$7 from=$8 terms=${9:-$TERMS_HEX}
  local cid; cid=$(echo "$l" | cut -d, -f3 | tr -d '"')
  local ent; ent=$(cast call --rpc-url $RPC $LISTINGS "entryIdOf(string)(bytes32)" "$cid")
  local line="($idx,$ent,$amt,true,$holders,0)"
  voucher_of $idx "$line" $cum
  local shown="($l,$(sig_of "$l" $k),$(leaf_of "$l"),0,[])"
  send "$label" $from $LISTINGS "showAndClaim($SHOWN_T[],bytes[],$V_T[],bytes[],$LINE_T[],bytes32[][])" "[$shown]" "[$terms]" "[$V]" "[$SIG]" "[$line]" "[[]]"
}
# Each claim is a fresh voucher with one line, its own root: the shape of a claim the node sends for one line. The
# first claim of a body's lines carries its signed listing and credits its entry (R2.18), joining its contributor.
show_and_claim_one "showAndClaim: first line of a body, its contributor joins (it lists: half withheld via the pool, staked on r1)" 0 "$LR1" $K1 $CENT "[]" $CENT $K4
claim_one "claim: a later line, no server" 1 $(entry r1) $CENT "[]" $((2 * CENT))
show_and_claim_one "showAndClaim: first line of a second body, naming one server" 2 "$LR2" $K1 $CENT "[$SERVER]" $((3 * CENT)) $K4
claim_one "claim: a line naming one server (later)" 3 $(entry r2) $CENT "[$SERVER]" $((4 * CENT))
show_and_claim_one "showAndClaim: a gasless earner's first line, sent by the payer (§76 item 2)" 4 "$LE1" $K7 $CENT "[]" $((5 * CENT)) $K4
show_and_claim_one "showAndClaim: a skill's first line (90/5/5, R4.9)" 5 "$LS1" $K1 $CENT "[]" $((6 * CENT)) $K4
claim_one "claim: a later skill line" 6 $(entry s1) $CENT "[]" $((7 * CENT))
# Free failures (R4.20): a fresh payer fails free 5 times; the voucher counting a sixth failed line charges one.
FAILED=6
claim_one "claim: a failed line past the free-failure cap (R4.22)" 13 $(entry r1) $CENT "[]" $((14 * CENT)) false
FAILED=6
show_and_claim_one "showAndClaim: a third body's first line (r3)" 14 "$LR3" $K1 $CENT "[]" $((15 * CENT)) $K4
send "delistEntry" $K1 $SET "delistEntry(bytes32)" $(entry r3)
send "relistEntry (after delisting)" $K1 $SET "relistEntry(bytes32)" $(entry r3)
FAILED=0
# The route pool's claims below run in an epoch of their own, from a voucher's first line.
warp_days 1

row "== the route pool (R6.24 to R6.30; contributor, payer, a delegator) ==" ""
# The contributor's bond is the UNB withheld from its claims, staked on their routes; it stakes a thousandth of a UNB
# more on r1, a top-up from its wallet (R6.23).
send "(devnet) mint UNB to the contributor" $K0 $UNB "faucet(address,uint256)" $OWNER 400000$E18
send "approve Settlement for UNB (top-ups)" $K1 $UNB "approve(address,uint256)" $SET $(cast max-uint)
send "stakeOn (first, a top-up)" $K1 $STAKES "stakeOn(bytes32,uint256)" $(route r1) 1000000000000000
claim_one "claim: a line that is the contributor's first check (its stake warms)" 4 $(entry r1) $CENT "[]" $((5 * CENT))
warp_days 1
claim_one "claim: a line on a route with counted stake (first of the epoch: warm-up fold, check moved)" 0 $(entry r1) $CENT "[]" $CENT
claim_one "claim: a later line, counted stake" 1 $(entry r1) $CENT "[]" $((2 * CENT))
claim_one "claim: a line on r2, one server (its withheld stake there)" 2 $(entry r2) $CENT "[$SERVER]" $((3 * CENT))
warp_days 5
claim_one "claim: the first line after the stake lapsed (lapse bucket fold, the check warms it again)" 0 $(entry r1) $CENT "[]" $CENT
send "collectPool (pool earnings, as a claim)" $K1 $SET "collectPool(bytes32)" $(route r1)
send "unstakeFrom (the top-up; it cools)" $K1 $STAKES "unstakeFrom(bytes32,uint256)" $(route r1) 1000000000000000
send "(devnet) mint UNB to a delegator" $K0 $UNB "faucet(address,uint256)" $PAYER 10$E18
send "approve the route stakes for UNB (delegator)" $K4 $UNB "approve(address,uint256)" $STAKES $(cast max-uint)
# Every route the contributor may have stake counting on, strictly ascending, as `delegate` and `undelegate` take them.
OWNED=$(for r in r1 r2 r3 s1; do route $r; done | sort | paste -sd, -)
send "delegate 1 UNB (first)" $K4 $STAKES "delegate(address,string,uint256,bytes32[])" $OWNER $(echo $OWNER | tr A-F a-f) 1$E18 "[$OWNED]"
send "setCommission" $K1 $STAKES "setCommission(uint256)" 2000
send "undelegate (all of it)" $K4 $STAKES "undelegate(address,uint256,bytes32[])" $OWNER 1$E18 "[$OWNED]"

send "requestWithdraw" $K4 $SET "requestWithdraw(uint256)" $((50 * CENT))
warp_days 2
send "withdraw (two epochs later)" $K4 $SET "withdraw()"
send "revokeAgent" $K4 $SET "revokeAgent(address)" $PAGENT

row "== the bond (owner key, UNB) ==" ""
# The bond is stake on routes only, from zero, with no price (spec §85): no postBond and no requestUnbond. Stake taken
# off a route cools 30 epochs, then leaves the bond and is the wallet's to withdraw (`unbond(amount)`).
warp_days 30
send "release (stake taken off a route, cooled: it leaves the bond)" $K1 $STAKES "release(bytes32)" $(route r1)
send "unbond (own UNB out of the bond, no second wait)" $K1 $SET "unbond(uint256)" 1000000000000000
send "withdrawExit (undelegated UNB, 30 epochs later)" $K4 $STAKES "withdrawExit(address)" $OWNER
send "stakeOn (again, to leave with it cooling)" $K1 $STAKES "stakeOn(bytes32,uint256)" $(route r1) 1000000000000000
send "unstakeFrom (it cools)" $K1 $STAKES "unstakeFrom(bytes32,uint256)" $(route r1) 1000000000000000
# Leaving needs every stake off its routes (R6.14): the halves withheld from its claims are on the routes they came from.
for r in r1 r2 r3 s1; do
  ON=$(cast call --rpc-url $RPC $STAKES "stakeOf(bytes32,address)(uint256,bool,uint256)" $(route $r) $OWNER | head -1 | cut -d' ' -f1)
  if [ "$ON" != "0" ]; then quiet - $K1 $STAKES "unstakeFrom(bytes32,uint256)" $(route $r) $ON; fi
done
send "leave, stake still cooling (its entries leave the live set)" $K1 $SET "leave()"
warp_days 30
send "release (30 epochs after leaving)" $K1 $STAKES "release(bytes32)" $(route r1)
for r in r2 r3 s1; do quiet - $K1 $STAKES "release(bytes32)" $(route $r); done
FREE=$(cast call --rpc-url $RPC $SET "bondOf(address)(uint256,uint256,uint256,uint256,bool,bool)" $OWNER | sed -n 3p | cut -d' ' -f1)
send "unbond (30 epochs after leaving: all its own UNB)" $K1 $SET "unbond(uint256)" $FREE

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
