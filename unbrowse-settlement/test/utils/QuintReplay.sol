// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {IUnbPool} from "../../src/lean/IUnbPool.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {IIdentityRegistry, Listings} from "../../src/lean/Listings.sol";
import {TestZone} from "../lean/fixtures/TestZone.sol";
import {booksFor} from "./Stakes.sol";

/// Replays a trace of the Quint spec (`spec/settlement.qnt`, module `replayable`, turned into steps by
/// `spec/itf-to-steps.mjs`) against the real contracts, one step at a time, and holds the chain to what the model says
/// after each: every account, wallet, escrow, the burn buffer, what vests, the entries and the fee.
///
/// The model's actors are named: `N` the node's deposit and key, `W` the owner's wallet, `C` another contributor, `S` the
/// server the lines name, `platform`; `k1` and `k2` the node's agent keys, authorised by both payers. Entry `e1` is the
/// node's route, listed under `N`'s key or `W`'s (the trace's `lister`); `e2` is `C`'s, listed at the start. No pool is
/// named, so every claim vests whole (R6.9 withholds only through a pool), and no stake is on either route, so the
/// contributor's share is never pooled. Amounts are USDC's smallest units, so the split's rounding is the contract's.
abstract contract QuintReplay is Test {
    /// One step of a trace, with what the model says the chain holds after it. Fields in the order of their keys, as
    /// `vm.parseJson` decodes an object.
    struct Step {
        string agent;
        uint256 atN;
        uint256 atW;
        uint256 balN;
        uint256 balW;
        uint256 burn;
        string e1By;
        bool e1Live;
        string e2By;
        bool e2Live;
        string entry;
        uint256 epoch;
        uint256 escrow1;
        uint256 escrow2;
        uint256 feeN;
        uint256 held;
        uint256 i;
        string kind;
        uint256 line;
        uint256 lineEpoch;
        uint256 n;
        bool ok;
        uint256 penN;
        uint256 penW;
        bool root;
        uint256 usdcC;
        uint256 usdcN;
        uint256 usdcP;
        uint256 usdcS;
        uint256 usdcW;
        uint256 vestedC;
        uint256 vestedN;
        uint256 vestedS;
        uint256 vestedW;
        uint256 vestingC;
        uint256 vestingN;
        uint256 vestingS;
        uint256 vestingW;
        string who;
    }

    uint64 constant EPOCH = 1 days;

    LeanSettlement s;
    Listings L;
    USDC usdc;
    UNB unb;
    /// The contract's epoch the model's epoch 0 stands for.
    uint64 e0;
    string json;
    string lister;

    mapping(bytes32 => address) actor;
    mapping(bytes32 => uint256) keyOf;
    address platform = makeAddr("quint-platform");
    bytes32 e1Id;
    bytes32 e2Id;

    function _id(string memory name) internal pure returns (bytes32) {
        return keccak256(bytes(name));
    }

    function _a(string memory name) internal view returns (address a) {
        a = actor[_id(name)];
        require(a != address(0), string.concat("no actor ", name));
    }

    function _deploy(string memory path) internal {
        json = vm.readFile(path);
        lister = vm.parseJsonString(json, ".lister");
        vm.warp(1_790_000_000);
        vm.roll(1_790_000_000); // epochs count blocks (R1.28); block and clock start level
        unb = new UNB();
        usdc = new USDC(6);
        (RouteStakes books, Domains dm) = booksFor(address(this), EPOCH, TestZone.anchors(), 14);
        s = new LeanSettlement(
            usdc, unb, EPOCH, 30, platform, IUnbPool(address(0)), IIdentityRegistry(address(0)), books, dm, address(0)
        );
        L = s.listings();
        e0 = s.epoch();
        string[6] memory names = ["N", "W", "C", "S", "k1", "k2"];
        for (uint256 i; i < names.length; ++i) {
            uint256 pk = uint256(keccak256(bytes(string.concat("quint-", names[i]))));
            keyOf[_id(names[i])] = pk;
            actor[_id(names[i])] = vm.addr(pk);
        }
        actor[_id("platform")] = platform;
        for (uint256 i; i < 2; ++i) {
            address p = _a(i == 0 ? "N" : "W");
            usdc.faucet(p, 60);
            vm.startPrank(p);
            usdc.approve(address(s), type(uint256).max);
            s.authorizeAgent(_a("k1"), type(uint128).max, 0);
            s.authorizeAgent(_a("k2"), type(uint128).max, 0);
            vm.stopPrank();
        }
        e1Id = L.entryIdOf("quint-route-1");
        e2Id = L.entryIdOf("quint-route-2");
        // C's route is listed from the start, as the model's e2 is.
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = _shown("quint-route-2", "b.example", "C");
        s.postRoot(shown[0].root);
        L.show(shown);
    }

    /// The signed listing of `route` for `site` by `who`'s key, as the only leaf of its root.
    function _shown(string memory route, string memory site, string memory who)
        internal
        view
        returns (Listings.Shown memory)
    {
        Listings.Listing memory l = Listings.Listing(
            route, site, route, vm.toLowercase(vm.toString(_a(who))), 1, "", keccak256('{"description":"a route"}')
        );
        bytes32 d = L.digest(l);
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(keyOf[_id(who)], d);
        return Listings.Shown(l, abi.encodePacked(r, ss, v), L.leafOf(d), 0, new bytes32[](0));
    }

    function _entry(string memory e) internal view returns (bytes32) {
        return keccak256(bytes(e)) == keccak256("e1") ? e1Id : e2Id;
    }

    function _at(uint256 i) internal view returns (Step memory) {
        return abi.decode(vm.parseJson(json, string.concat(".steps[", vm.toString(i), "]")), (Step));
    }

    function _is(string memory a, string memory b) internal pure returns (bool) {
        return keccak256(bytes(a)) == keccak256(bytes(b));
    }

    /// Takes step `i` of the trace on the chain. Steps the model takes only in the node (serving, notes, restarts,
    /// payer moves, refusals) change nothing here.
    function _step(Step memory st) internal {
        (string memory kind, string memory who, uint256 n) = (st.kind, st.who, st.n);
        if (_is(kind, "deposit") || (_is(kind, "topUp") && st.ok)) {
            vm.prank(_a(who));
            s.deposit(n);
        } else if (_is(kind, "requestWithdraw")) {
            vm.prank(_a(who));
            s.requestWithdraw(n);
        } else if (_is(kind, "withdraw")) {
            vm.prank(_a(who));
            s.withdraw();
        } else if (_is(kind, "tick")) {
            vm.roll(vm.getBlockNumber() + n * EPOCH);
            vm.warp(vm.getBlockTimestamp() + n * EPOCH);
        } else if (_is(kind, "claim")) {
            _claim(st, who, n);
        } else if (_is(kind, "cashOut")) {
            vm.prank(_a(who));
            if (!st.ok) vm.expectRevert(LeanSettlement.NothingVested.selector);
            s.withdrawVested();
        } else if (_is(kind, "setFee")) {
            vm.prank(_a(who));
            s.setFee(n);
        } else if (_is(kind, "postRoot") || (_is(kind, "nodePass") && st.ok)) {
            s.postRoot(_shown("quint-route-1", "a.example", lister).root);
        }
        // A pass that delists again, or an owner's delist or relist the chain takes (who is the sender, "" for none).
        if ((_is(kind, "nodePass") || _is(kind, "delist")) && bytes(who).length != 0) {
            vm.prank(_a(who));
            s.delistEntry(e1Id);
        } else if (_is(kind, "relist") && bytes(who).length != 0) {
            vm.prank(_a(who));
            s.relistEntry(e1Id);
        }
    }

    /// One line alone under its own running voucher, its leaf the root: the payer's key signs it, anyone sends it. A
    /// claim that shows e1's listing first shows it (`Listings.show`), as `showAndClaim` would.
    function _claim(Step memory st, string memory payer, uint256 amount) internal {
        if (st.ok) {
            Listings.Shown[] memory shown = new Listings.Shown[](1);
            shown[0] = _shown("quint-route-1", "a.example", lister);
            L.show(shown);
        }
        string memory agent = st.agent;
        address[] memory holders = new address[](1);
        holders[0] = _a("S");
        LeanSettlement.Line memory l = LeanSettlement.Line(st.line, _entry(st.entry), amount, true, holders, 0);
        address p = _a(payer);
        address a = _a(agent);
        uint64 e = e0 + uint64(st.lineEpoch);
        LeanSettlement.Voucher memory v = LeanSettlement.Voucher(p, a, e, s.claimedOf(p, a, e) + amount, 0, 0, s.lineLeaf(l));
        (uint8 sv, bytes32 sr, bytes32 ss) = vm.sign(keyOf[_id(agent)], s.voucherDigest(v));
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        bytes[] memory sigs = new bytes[](1);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        bytes32[][] memory proofs = new bytes32[][](1);
        (vs[0], sigs[0], ls[0], proofs[0]) = (v, abi.encodePacked(sr, ss, sv), l, new bytes32[](0));
        s.claimBatch(vs, sigs, ls, proofs);
    }

    /// The chain is what the model says after step `st`, field by field.
    function _matches(Step memory st) internal view {
        string memory at = string.concat(" after step ", vm.toString(st.i), " (", st.kind, ")");
        assertEq(s.epoch() - e0, st.epoch, string.concat("epoch", at));
        _account("N", st.balN, st.penN, st.atN, at);
        _account("W", st.balW, st.penW, st.atW, at);
        assertEq(usdc.balanceOf(_a("N")), st.usdcN, string.concat("N's USDC", at));
        assertEq(usdc.balanceOf(_a("W")), st.usdcW, string.concat("W's USDC", at));
        assertEq(usdc.balanceOf(_a("C")), st.usdcC, string.concat("C's USDC", at));
        assertEq(usdc.balanceOf(_a("S")), st.usdcS, string.concat("S's USDC", at));
        assertEq(usdc.balanceOf(platform), st.usdcP, string.concat("the platform's USDC", at));
        assertEq(usdc.balanceOf(address(s)), st.held, string.concat("Settlement's USDC", at));
        assertEq(s.escrow(keccak256("a.example")), st.escrow1, string.concat("escrow of a.example", at));
        assertEq(s.escrow(keccak256("b.example")), st.escrow2, string.concat("escrow of b.example", at));
        assertEq(s.burnBuffer(), st.burn, string.concat("burn buffer", at));
        _ring("N", st.vestedN, st.vestingN, at);
        _ring("W", st.vestedW, st.vestingW, at);
        _ring("C", st.vestedC, st.vestingC, at);
        _ring("S", st.vestedS, st.vestingS, at);
        _entryIs(e1Id, "e1", st.e1By, st.e1Live, at);
        _entryIs(e2Id, "e2", st.e2By, st.e2Live, at);
        assertEq(s.feeOf(_a("N")), st.feeN, string.concat("N's fee", at));
        bytes32 root = _shown("quint-route-1", "a.example", lister).root;
        assertEq(s.rootBlock(root) != 0, st.root, string.concat("e1's root posted", at));
    }

    function _account(string memory p, uint256 bal, uint256 pen, uint256 modelAt, string memory at) private view {
        (uint256 balance, uint256 pending, uint64 availableAt) = s.account(_a(p));
        assertEq(balance, bal, string.concat(p, "'s balance", at));
        assertEq(pending, pen, string.concat(p, "'s pending", at));
        assertEq(availableAt, modelAt == 0 ? 0 : e0 + modelAt, string.concat(p, "'s availableAt", at));
    }

    function _ring(string memory w, uint256 vested, uint256 vesting, string memory at) private view {
        assertEq(s.vestedOf(_a(w)), vested, string.concat("vested of ", w, at));
        assertEq(s.vestingOf(_a(w)), vesting, string.concat("vesting of ", w, at));
    }

    function _entryIs(bytes32 id, string memory e, string memory by, bool modelLive, string memory at) private view {
        (address contributor,,, bool live) = s.entry(id);
        assertEq(contributor, bytes(by).length == 0 ? address(0) : _a(by), string.concat(e, "'s contributor", at));
        assertEq(live, modelLive, string.concat(e, " live", at));
    }

    /// The model's own invariants, read from the contracts: no USDC made or lost, Settlement holds exactly what it owes
    /// (`money_is_conserved`), and a pending withdrawal is never more than the balance (`pending_within_balance`).
    function _invariants(uint256 i) internal view {
        string memory at = string.concat(" after step ", vm.toString(i));
        uint256 owed = s.escrow(keccak256("a.example")) + s.escrow(keccak256("b.example")) + s.burnBuffer();
        uint256 outside = usdc.balanceOf(platform);
        string[4] memory es = ["N", "W", "C", "S"];
        for (uint256 k; k < 4; ++k) {
            address w = _a(es[k]);
            owed += s.vestedOf(w) + s.vestingOf(w);
            outside += usdc.balanceOf(w);
            if (k < 2) {
                (uint256 balance, uint256 pending,) = s.account(w);
                owed += balance;
                assertLe(pending, balance, string.concat("pending within balance", at));
            }
        }
        assertEq(usdc.balanceOf(address(s)), owed, string.concat("Settlement holds exactly what it owes", at));
        assertEq(outside + usdc.balanceOf(address(s)), 120, string.concat("no USDC made or lost", at));
    }

    /// Replays the trace at `path` whole: the setup is step 0, then each step is taken and checked.
    function _replay(string memory path) internal {
        _deploy(path);
        uint256 count = vm.parseJsonUint(json, ".count");
        _matches(_at(0));
        for (uint256 i = 1; i < count; ++i) {
            Step memory st = _at(i);
            _step(st);
            _matches(st);
            _invariants(i);
        }
    }
}
