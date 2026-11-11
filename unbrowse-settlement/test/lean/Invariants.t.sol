// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {booksFor} from "../utils/Stakes.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {Merkle} from "../utils/Merkle.sol";
import {TestZone} from "./fixtures/TestZone.sol";
import {IIdentityRegistry, Listings} from "../../src/lean/Listings.sol";
import {FraudCourt} from "../../src/lean/FraudCourt.sol";

/// Drives Settlement and its pool the ways the network does: payers deposit and withdraw, agents' lines are claimed
/// from the deposit, half of every listing wallet's claim withheld and staked on its routes (bonds start at zero and
/// are stake only, spec §85), wallets top up, unstake, withdraw what cooled, leave and list again,
/// earnings vest and are withdrawn, wallets stake on routes, take stake off and collect from the route pools, quiet
/// epochs pass, anyone runs the burn batch, and third parties trade and provide liquidity in the pool between all of it.
contract SettlementHandler is Test {
    uint64 constant EPOCH = 1 days;
    uint256 constant AGENT_PK = 0xA11CE;

    LeanSettlement public s;
    UNB public unb;
    USDC public usdc;
    UnbPool public pool;
    address public agent;
    /// One USDC in the test USDC's own units: amounts below are written in whole USDC and scaled by it.
    uint256 immutable ONE;

    address public payer = makeAddr("inv-payer");
    address public trader = makeAddr("inv-trader");
    address public lp = makeAddr("inv-lp");
    /// The payers that deposit and withdraw: the main payer, and two new to the network, each with a small deposit and
    /// an agent key.
    address[3] public newcomers;
    uint256[3] public newcomerPks = [uint256(0xC1), 0xC2, 0xC3];
    /// Every wallet that can hold a bond or earn: three contributors (two start empty), two holders, and a seeder that
    /// serves bodies but never holds a route on chain (R7.3).
    address[6] public wallets;
    bytes32[3] public entries;
    /// Each route's entry: its content's id, credited from the contributor's signed listing (`Listings.entryIdOf`).
    bytes32[3] public ids;
    /// A skill the second contributor lists, naming no site (R4.9): its lines split 90 / 5 / 5 and reach no escrow.
    bytes32 public skillId;
    uint256 public skillLines;
    string[3] public domains = ["a.example", "b.example", "c.example"];
    /// The routes the entries are listed for: each entry is listEntry's, under its route's key, so its contributor's
    /// signed listing of the route prices it (R6.29).
    string[3] public routeIds = ["inv-route-0", "inv-route-1", "inv-route-2"];
    /// The contributors' owner keys. Their listings list one unit, so every line the verifier pays is a check, as every
    /// one was before checks carried the listing (the price a check is held to is tested on its own, in Listings.t.sol).
    uint256[3] internal _contribPks;

    /// The next unused line index under the current epoch's vouchers.
    mapping(uint64 => uint256) private _nextIndex;
    uint256 public claims;
    uint256 public withheldClaims;
    /// Lines whose named servers included the payer or its agent key, and lines a seeder with no hold record served.
    uint256 public selfNamed;
    uint256 public seeded;
    /// The most gas a withdrawal of vested earnings took, and whether one ever took a claim still vesting.
    uint256 public maxWithdrawGas;
    bool public tookVesting;
    /// Leavings, and withdrawals of UNB out of the bond. A leaving that left stake counting, or an entry live, and a
    /// withdrawal that paid other than the free own UNB asked for, are breaches.
    uint256 public leavings;
    uint256 public rejoins;
    uint256 public unbonds;
    bool public leftPaidWrong;
    /// Leavings made while stake taken off was still cooling.
    uint256 public leftCooling;
    /// The free-failure cap, modelled here apart from the contract: by payer and voucher epoch, the lines and failed
    /// lines its agent signed so far, and for the main payer, by voucher epoch, the failed lines a successful claim put
    /// on chain, its paid lines (passed lines claimed paying at least the fee) and the failed lines charged. A batch the
    /// model says may charge its failed lines that the contract doesn't charge, or a failed line past the model's excess
    /// that the contract charges, is a breach.
    mapping(address => mapping(uint64 => uint256)) private _signedLines;
    mapping(address => mapping(uint64 => uint256)) private _signedFailed;
    mapping(uint64 => uint256) private _recordedFailed;
    mapping(uint64 => uint256) private _paidLines;
    mapping(uint64 => uint256) private _charged;
    /// The value rule (10 November 2026): the paid lines' value, the free failures past the floor's value, and the free
    /// failures, by voucher epoch.
    mapping(uint64 => uint256) private _paidValue;
    mapping(uint64 => uint256) private _freeValue;
    mapping(uint64 => uint256) private _freed;
    uint256 public failedCharged;
    uint256 public freeUnpaid;
    bool public capMismatch;
    bool public freeFailureCharged;
    /// A claim that drew on the deposit other than the lines' total is a breach.
    bool public paidWrong;
    /// Burn batches that swapped, and whether one ever swapped over its cap, ran twice in an epoch, or, failing,
    /// moved the buffer.
    uint256 public burnBatches;
    bool public batchOverCap;
    bool public batchTwiceInAnEpoch;
    bool public failedBatchMoved;
    /// Stake writes that went through, collections from a route pool, and whether a wallet ever had more assigned than
    /// its filled bond.
    uint256 public stakes;
    uint256 public collections;
    bool public overAssigned;
    /// A verifier with no entry (R6.27, R6.29): a bond, a deposit and a key of its own, checking routes by paying for
    /// lines and claiming them itself.
    address public verifier = makeAddr("inv-verifier");
    uint256 constant VERIFIER_PK = 0xBEEF;
    uint256 public checks;

    constructor(LeanSettlement s_, UNB unb_, USDC usdc_, UnbPool pool_) {
        (s, unb, usdc, pool) = (s_, unb_, usdc_, pool_);
        ONE = 10 ** usdc_.decimals();
        agent = vm.addr(AGENT_PK);
        string[6] memory names = ["inv-c0", "inv-c1", "inv-c2", "inv-h0", "inv-h1", "inv-seeder"];
        for (uint256 i; i < 6; ++i) {
            wallets[i] = makeAddr(names[i]);
            if (i < 3) _contribPks[i] = uint256(keccak256(bytes(names[i])));
            _approveAll(wallets[i]);
        }
        _approveAll(payer);
        _approveAll(trader);
        _approveAll(lp);
        for (uint256 i; i < 3; ++i) {
            newcomers[i] = i == 0 ? payer : makeAddr(string.concat("inv-newcomer", vm.toString(i)));
            _approveAll(newcomers[i]);
        }
        _approveAll(verifier);
    }

    /// Every wallet whose stake the invariants read: the six, then the verifier.
    function _staker(uint256 k) private view returns (address) {
        return k < 6 ? wallets[k] : verifier;
    }

    function _approveAll(address a) private {
        vm.startPrank(a);
        usdc.approve(address(s), type(uint256).max);
        unb.approve(address(s), type(uint256).max);
        usdc.approve(address(pool), type(uint256).max);
        unb.approve(address(pool), type(uint256).max);
        vm.stopPrank();
    }

    /// Called once by the test: lists the three entries, has the holders hold them, and fills one contributor's bond.
    function open() external {
        for (uint256 i; i < 3; ++i) {
            entries[i] = keccak256(bytes(string.concat("unbrowse/entry/", routeIds[i])));
            ids[i] = keccak256(bytes(string.concat("unbrowse/content/", routeIds[i])));
            vm.prank(wallets[i]);
            s.setFee(ONE);
            _show(i);
            RouteStakes L = s.stakes();
            for (uint256 h = 3; h < 5; ++h) {
                vm.prank(wallets[h]);
                L.holdRoute(ids[i]);
            }
        }
        _showSkill();
        // The first contributor tops up stake on its own route, so every run has stake that can pass the gate and earn.
        RouteStakes st = s.stakes();
        unb.faucet(wallets[0], 10 ether);
        vm.prank(wallets[0]);
        st.stakeOn(entries[0], 5 ether);
        // The verifier stakes on the second route, and checks it at once.
        unb.faucet(verifier, 20 ether);
        usdc.faucet(verifier, 10_000 * ONE);
        vm.startPrank(verifier);
        st.stakeOn(entries[1], 10 ether);
        s.deposit(10_000 * ONE);
        s.authorizeAgent(vm.addr(VERIFIER_PK), type(uint128).max, 0);
        vm.stopPrank();
        usdc.faucet(payer, 10_000 * ONE);
        vm.prank(payer);
        s.deposit(10_000 * ONE);
        vm.prank(payer);
        s.authorizeAgent(agent, type(uint128).max, 0);
        for (uint256 i = 1; i < 3; ++i) {
            usdc.faucet(newcomers[i], 5 * ONE);
            vm.startPrank(newcomers[i]);
            s.deposit(5 * ONE);
            s.authorizeAgent(vm.addr(newcomerPks[i]), type(uint128).max, 0);
            vm.stopPrank();
        }
    }

    // ─────────────────────────────────────────── actions

    function deposit(uint256 amount) external {
        amount = bound(amount, 1, 5_000 * ONE);
        usdc.faucet(payer, amount);
        vm.prank(payer);
        s.deposit(amount);
    }

    function requestWithdraw(uint256 who, uint256 amount) external {
        address p = newcomers[who % 3];
        uint256 room = s.spendable(p);
        if (room == 0) return;
        vm.prank(p);
        s.requestWithdraw(bound(amount, 1, room));
    }

    function withdraw(uint256 who) external {
        address p = newcomers[who % 3];
        (, uint256 pending, uint64 at) = s.account(p);
        if (pending == 0 || s.epoch() < at) return;
        vm.prank(p);
        s.withdraw();
    }

    function _earnedAndEscrowed() private view returns (uint256 sum) {
        for (uint256 i; i < 3; ++i) {
            sum += s.escrow(keccak256(bytes(domains[i])));
        }
        for (uint256 i; i < 7; ++i) {
            sum += s.vestingOf(_staker(i)) + s.vestedOf(_staker(i));
        }
    }

    /// Signs one running voucher over `ls` for payer `p`'s key `pk`, covering `total` more than was claimed, and
    /// counting every line its key signed this epoch and the passed ones, as the node's does.
    function _voucherOver(address p, uint256 pk, uint64 e, LeanSettlement.Line[] memory ls, uint256 total)
        private
        returns (LeanSettlement.Voucher memory v, bytes memory sig, bytes32[] memory leaves)
    {
        leaves = new bytes32[](ls.length);
        for (uint256 i; i < ls.length; ++i) {
            leaves[i] = s.lineLeaf(ls[i]);
            _signedLines[p][e] += 1;
            if (!ls[i].passed) _signedFailed[p][e] += 1;
        }
        address a = vm.addr(pk);
        uint256 lines = _signedLines[p][e];
        v = LeanSettlement.Voucher(
            p, a, e, s.claimedOf(p, a, e) + total, uint64(lines), uint64(lines - _signedFailed[p][e]), Merkle.root(leaves)
        );
        (uint8 sv, bytes32 sr, bytes32 ss) = vm.sign(pk, s.voucherDigest(v));
        sig = abi.encodePacked(sr, ss, sv);
    }

    /// Claims the lines of `ls` that `take` marks, in one batch under one voucher.
    function _batch(
        LeanSettlement.Voucher memory v,
        bytes memory sig,
        LeanSettlement.Line[] memory ls,
        bytes32[] memory leaves,
        bool[] memory take,
        uint256 c
    ) private {
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](c);
        bytes[] memory sigs = new bytes[](c);
        LeanSettlement.Line[] memory cl = new LeanSettlement.Line[](c);
        bytes32[][] memory proofs = new bytes32[][](c);
        uint256 j;
        for (uint256 i; i < ls.length; ++i) {
            if (!take[i]) continue;
            (vs[j], sigs[j], cl[j], proofs[j]) = (v, sig, ls[i], Merkle.proof(leaves, i));
            j += 1;
        }
        s.claimBatch(vs, sigs, cl, proofs);
    }

    /// Signs one running voucher over `ls` for payer `p`'s key `pk` and claims every line in one batch.
    function _claimAs(address p, uint256 pk, uint64 e, LeanSettlement.Line[] memory ls, uint256 total) private {
        (LeanSettlement.Voucher memory v, bytes memory sig, bytes32[] memory leaves) = _voucherOver(p, pk, e, ls, total);
        bool[] memory take = new bool[](ls.length);
        for (uint256 i; i < ls.length; ++i) {
            take[i] = true;
        }
        _batch(v, sig, ls, leaves, take, ls.length);
        if (p == payer) _recorded(e, ls, take);
    }

    /// Records in the model what a successful claim of the main payer's lines `take` marks put on chain.
    function _recorded(uint64 e, LeanSettlement.Line[] memory ls, bool[] memory take) private {
        _recordedFailed[e] = _signedFailed[payer][e];
        for (uint256 i; i < ls.length; ++i) {
            // Every entry's contributor charges a fee of one USDC (`open`).
            if (take[i] && ls[i].passed && ls[i].amount >= ONE) {
                _paidLines[e] += 1;
                _paidValue[e] += ls[i].amount;
            }
        }
    }

    /// The model's value rule over the 30 epochs ending with `e`: the free failures so far, their value past the
    /// floor, and the paid lines' value of the epochs whose claims have closed.
    function _modelValue(uint64 e) private view returns (uint256 freed, uint256 freeValue, uint256 paidValue) {
        for (uint64 ep = e - 29; ep <= e; ++ep) {
            (freed, freeValue) = (freed + _freed[ep], freeValue + _freeValue[ep]);
            if (ep + 2 <= e) paidValue += _paidValue[ep];
        }
    }

    /// The model's count of the main payer's failed lines that may be charged under a voucher for `e` carrying the
    /// signed counts: over the 30 epochs ending with `e`, the failed lines claims recorded, `e`'s own raised to what was
    /// signed, past a quarter of the paid lines of those epochs whose claims have closed (all but `e` and the one
    /// before), less those charged.
    function _modelExcess(uint64 e) private view returns (uint256) {
        (uint256 lines, uint256 failed, uint256 charged) = (0, _signedFailed[payer][e], 0);
        for (uint64 ep = e - 29; ep <= e; ++ep) {
            if (ep != e) failed += _recordedFailed[ep];
            if (ep + 2 <= e) lines += _paidLines[ep];
            charged += _charged[ep];
        }
        uint256 free = 2500 * (lines > 20 ? lines : 20) / 10_000;
        return failed > free + charged ? failed - free - charged : 0;
    }

    struct Signed {
        LeanSettlement.Voucher v;
        bytes sig;
        LeanSettlement.Line[] ls;
        bytes32[] leaves;
    }

    /// Claims every passed line of `x` and the first failed ones the model says are past the cap, then claims one more
    /// failed line, which must pay nothing. Says whether a batch was claimed, and what it paid.
    function _claimPastTheCap(uint64 e, Signed memory x) private returns (bool claimed, uint256 paid) {
        uint256 k = x.ls.length;
        uint256 m = _modelExcess(e);
        bool[] memory take = new bool[](k);
        uint256 spare = type(uint256).max; // a failed line left out, if any
        (uint256 c, uint256 taken) = (0, 0);
        for (uint256 i; i < k; ++i) {
            if (!x.ls[i].passed) {
                if (taken == m) {
                    if (spare == type(uint256).max) spare = i;
                    continue;
                }
                taken += 1;
            }
            (take[i], c, paid) = (true, c + 1, paid + x.ls[i].amount);
        }
        if (c != 0) {
            uint256 before = s.claimedOf(payer, x.v.agent, e);
            this.claimFor(x.v, x.sig, x.ls, x.leaves, take, c);
            // A failed line the model charges that the contract lets go free pays nothing, so the claim pays less.
            if (s.claimedOf(payer, x.v.agent, e) - before != paid) {
                capMismatch = true;
                return (false, 0);
            }
            _recorded(e, x.ls, take);
            _charged[e] += taken;
            failedCharged += taken;
            claimed = true;
        }
        if (spare == type(uint256).max) return (claimed, paid);
        bool[] memory one = new bool[](k);
        one[spare] = true;
        // Within the count; past the floor's five it is free only while its value is covered by paid use.
        uint256 amt = x.ls[spare].amount;
        (uint256 freed, uint256 fv, uint256 pv) = _modelValue(e);
        bool pastFloor = freed * 10_000 >= 2500 * 20;
        bool valueCharges = pastFloor && (fv + amt) * 10_000 > 1_000 * pv;
        uint256 was = s.claimedOf(payer, x.v.agent, e);
        this.claimFor(x.v, x.sig, x.ls, x.leaves, one, 1);
        bool chargedNow = s.claimedOf(payer, x.v.agent, e) != was;
        if (valueCharges) {
            if (!chargedNow) capMismatch = true;
            (claimed, paid) = (true, paid + amt);
        } else if (chargedNow) {
            freeFailureCharged = true;
        } else {
            freeUnpaid += 1;
            _freed[e] += 1;
            if (pastFloor) _freeValue[e] += amt;
        }
        // A free failure is recorded, so its claim puts the voucher's counts on chain too.
        _recordedFailed[e] = _signedFailed[payer][e];
    }

    /// `_batch` as an external call of the handler's own, so a refusal can be caught.
    function claimFor(
        LeanSettlement.Voucher memory v,
        bytes memory sig,
        LeanSettlement.Line[] memory ls,
        bytes32[] memory leaves,
        bool[] memory take,
        uint256 c
    ) external {
        require(msg.sender == address(this));
        _batch(v, sig, ls, leaves, take, c);
    }

    /// Claims `n` lines in one batch under a fresh running voucher: each on a random entry, of a random amount, served
    /// by a random set of servers: the holders, the seeder that holds nothing, and the payer or its agent naming
    /// themselves. Lines the deposit can't cover are left out.
    /// A run of failed lines under one voucher, more than a fresh window lets go free: the batch charges those the
    /// model says are past the cap (R4.22), and one more pays nothing (R4.20).
    function failBurst(uint256 seed) external {
        uint64 e = s.epoch();
        (uint256 balance,,) = s.account(payer);
        if (balance < 100 * ONE) return;
        uint256 n = 8;
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](n);
        uint256 total;
        for (uint256 i; i < n; ++i) {
            uint256 r = uint256(keccak256(abi.encode(seed, i, "burst")));
            uint256 amount = bound(r >> 128, 1, 10 * ONE);
            ls[i] = LeanSettlement.Line(_nextIndex[e]++, ids[r % 3], amount, false, new address[](0), 0);
            total += amount;
        }
        Signed memory x;
        x.ls = ls;
        (x.v, x.sig, x.leaves) = _voucherOver(payer, AGENT_PK, e, ls, total);
        uint256 before = _contributorsFilled();
        (bool claimed, uint256 paid) = _claimPastTheCap(e, x);
        if (!claimed) return;
        claims += 1;
        (uint256 after_,,) = s.account(payer);
        if (after_ != balance - paid) paidWrong = true;
        // A charged failure is paid like a passed line, withholding included.
        if (_contributorsFilled() > before) withheldClaims += 1;
    }

    function claim(uint256 seed, uint256 n) external {
        n = bound(n, 1, 8);
        uint64 e = s.epoch();
        // A paying node keeps its deposit up, so claims go on all run long (and stake gets past the gate and earns).
        (uint256 balance,,) = s.account(payer);
        if (balance < 1_600 * ONE) {
            usdc.faucet(payer, 10_000 * ONE);
            vm.prank(payer);
            s.deposit(10_000 * ONE);
            (balance,,) = s.account(payer);
        }
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](n);
        uint256 total;
        uint256 k;
        for (uint256 i; i < n; ++i) {
            uint256 r = uint256(keccak256(abi.encode(seed, i)));
            uint256 amount = bound(r >> 128, 1, 200 * ONE);
            if (total + amount > balance) break;
            address[] memory hs = new address[]((r >> 8) % 3);
            for (uint256 h; h < hs.length; ++h) {
                uint256 pick = (r >> (16 + 3 * h)) % 5;
                hs[h] = pick < 3 ? wallets[3 + pick] : pick == 3 ? payer : agent;
                if (pick >= 3) selfNamed += 1;
                if (pick == 2) seeded += 1;
            }
            // About a third fail: free within the payer's cap, charged in full past it (R4.20, R4.22).
            // One line in eight is a skill call.
            bytes32 on = (r >> 96) % 8 == 0 ? skillId : ids[r % 3];
            if (on == skillId) skillLines += 1;
            ls[k++] = LeanSettlement.Line(_nextIndex[e]++, on, amount, (r >> 64) % 3 != 0, hs, 0);
            total += amount;
        }
        if (k == 0) return;
        assembly ("memory-safe") {
            mstore(ls, k)
        }
        Signed memory x;
        x.ls = ls;
        (x.v, x.sig, x.leaves) = _voucherOver(payer, AGENT_PK, e, ls, total);
        uint256 before = _contributorsFilled();
        (bool claimed, uint256 paid) = _claimPastTheCap(e, x);
        if (!claimed) return;
        claims += 1;
        (uint256 after_,,) = s.account(payer);
        if (after_ != balance - paid) paidWrong = true;
        if (_contributorsFilled() > before) withheldClaims += 1;
    }

    function _contributorsFilled() private view returns (uint256 sum) {
        for (uint256 i; i < 3; ++i) {
            (, uint256 f,,,) = s.bondOf(wallets[i]);
            sum += f;
        }
    }

    /// A wallet tops up its bond (R6.23): UNB it sends, staked on a route it names.
    function topUp(uint256 who, uint256 route, uint256 amount) external {
        address w = wallets[who % 6];
        (,,,, bool left) = s.bondOf(w);
        if (left) return;
        amount = bound(amount, 1, 20 ether);
        unb.faucet(w, amount);
        RouteStakes st = s.stakes();
        uint256 before = unb.balanceOf(w);
        vm.prank(w);
        st.stakeOn(entries[route % 3], amount);
        stakes += 1;
        if (before - unb.balanceOf(w) > amount) overAssigned = true;
    }

    /// A wallet frees the stake that has cooled off its routes and withdraws its own UNB out of the bond (R6.24): no
    /// second wait, and never more than its own UNB beyond its stake.
    function unbond(uint256 who, uint256 amount) external {
        address w = wallets[who % 6];
        RouteStakes st = s.stakes();
        for (uint256 i; i < 3; ++i) {
            vm.prank(w);
            st.release(entries[i]);
        }
        (uint256 bond, uint256 f,,,) = s.bondOf(w);
        uint256 free = f > bond ? f - bond : 0;
        if (free == 0) return;
        amount = bound(amount, 1, free);
        uint256 held = unb.balanceOf(w);
        vm.prank(w);
        s.unbond(amount);
        unbonds += 1;
        (, uint256 f2,,,) = s.bondOf(w);
        if (unb.balanceOf(w) - held != amount || f2 != f - amount) leftPaidWrong = true;
    }

    /// A wallet leaves (R6.14): every entry it listed leaves the live set. It takes its stake off every route first, as
    /// it must, and the stake cools there. The first contributor, whose stake `open` put on its route, stays, so every
    /// run has stake that passes the gate and earns from a pool; the other two contributors leave. Servers never list,
    /// so they have nothing to leave (`NotJoined`).
    function leave(uint256 who) external {
        address w = wallets[1 + who % 2];
        _unstakeAll(w);
        RouteStakes st = s.stakes();
        bool cooling = st.cooling(w) != 0;
        vm.prank(w);
        try s.leave() {
            leavings += 1;
            if (cooling) leftCooling += 1;
            (uint256 bond,, uint256 c,, bool left) = s.bondOf(w);
            if (!left || bond != c) leftPaidWrong = true; // nothing counting or frozen goes with it
            for (uint256 i; i < 3; ++i) {
                (address cc,,, bool live) = s.entry(ids[i]);
                if (cc == w && live) leftPaidWrong = true;
            }
        } catch {}
    }

    /// A contributor lists its entry again, after leaving or delisting: a new join, paying nothing.
    function relist(uint256 who) external {
        uint256 i = who % 3;
        (,,, bool live) = s.entry(ids[i]);
        if (live) return;
        vm.prank(wallets[i]);
        s.relistEntry(ids[i]);
        rejoins += 1;
    }

    // ── stake on routes (R6.24 to R6.27)

    /// A wallet stakes on one of the routes what it holds unstaked: a contributor mostly on
    /// its own route, where it can pass the gate, and otherwise on any.
    function stakeOn(uint256 who, uint256 route, uint256 amount) external {
        address w = _staker(who % 7);
        RouteStakes st = s.stakes();
        (uint256 assigned, uint256 f,,, bool left) = s.bondOf(w);
        if (left || f <= assigned) return;
        amount = bound(amount, 1, f - assigned);
        bytes32 r = who % 7 < 3 && route % 3 != 0 ? entries[who % 7] : entries[route % 3];
        uint256 unbBefore = unb.balanceOf(w);
        vm.prank(w);
        st.stakeOn(r, amount);
        stakes += 1;
        if (unb.balanceOf(w) != unbBefore) overAssigned = true; // it had the UNB: nothing more is taken from it
    }

    /// A wallet takes some of its stake off a route.
    function unstakeFrom(uint256 who, uint256 route, uint256 amount) external {
        address w = _staker(who % 7);
        RouteStakes st = s.stakes();
        bytes32 r = entries[route % 3];
        (uint256 staked,,) = st.stakeOf(r, w);
        if (staked == 0) return;
        vm.prank(w);
        st.unstakeFrom(r, bound(amount, 1, staked));
        stakes += 1;
    }

    /// A wallet swaps withheld USDC that waited for one of the routes (a claim whose own swap couldn't be made) and
    /// stakes it there. A swap the pool can't make reverts and the USDC waits.
    function stakeHeld(uint256 who, uint256 route) external {
        address w = _staker(who % 7);
        bytes32 r = entries[route % 3];
        if (s.heldOn(w, r) == 0) return;
        vm.prank(w);
        try s.stakeHeld(r) {
            stakes += 1;
        } catch {}
    }

    /// Withheld USDC waiting, summed over every wallet that can earn.
    function heldSum() external view returns (uint256 sum) {
        for (uint256 i; i < 7; ++i) {
            sum += s.heldOf(_staker(i));
        }
    }

    /// Wallets collect what their stake earned on the routes: a claim, withheld and vested like any other. Each wallet
    /// with anything to collect on a route does, starting from a random one.
    function collect(uint256 seed) external {
        uint256 before = _contributorsFilled();
        _collect(seed);
        // Pool earnings collected are a claim (R6.26), withheld from like any.
        if (_contributorsFilled() > before) withheldClaims += 1;
    }

    function _collect(uint256 seed) private {
        RouteStakes st = s.stakes();
        for (uint256 k; k < 21; ++k) {
            uint256 j = (seed % 21 + k) % 21;
            address w = _staker(j % 7);
            bytes32 r = entries[j / 7];
            (,, uint256 earned) = st.stakeOf(r, w);
            if (earned == 0) continue;
            _collectOne(w, r, earned);
            collections += 1;
        }
    }

    /// Collecting pays exactly what the view said: there is no delegators' part (spec §89). A marked wallet's is burned.
    function _collectOne(address w, bytes32 r, uint256 expected) private {
        bool marked = s.stakes().marked(w);
        vm.prank(w);
        uint256 got = s.collectPool(r);
        if (got != (marked ? 0 : expected)) overAssigned = true;
    }

    /// The pool's whole path for the first contributor, as a node runs it: stake on its own route if it has none, a
    /// paid line its entry serves (its check), an epoch close, another paid line, and the collection.
    function earnAndCollect(uint256 amount) external {
        address w = wallets[0];
        RouteStakes st = s.stakes();
        (uint256 staked,,) = st.stakeOf(entries[0], w);
        if (staked == 0) {
            (,,,, bool left) = s.bondOf(w);
            if (left) return;
            unb.faucet(w, 1 ether);
            vm.prank(w);
            st.stakeOn(entries[0], 1 ether);
        }
        (uint256 balance,,) = s.account(payer);
        amount = bound(amount, ONE / 10, 20 * ONE);
        if (balance < 2 * amount) return;
        _payLine(amount);
        vm.roll(vm.getBlockNumber() + EPOCH);
        _payLine(amount);
        (,, uint256 earned) = st.stakeOf(entries[0], w);
        if (earned == 0) return;
        _collectOne(w, entries[0], earned);
        collections += 1;
    }

    function _payLine(uint256 amount) private {
        uint64 e = s.epoch();
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(_nextIndex[e]++, ids[0], amount, true, new address[](0), 0);
        _claimAs(payer, AGENT_PK, e, ls, amount);
        claims += 1;
    }

    /// The verifier pays for one line on a route and claims it itself through the court, carrying the entry's signed
    /// listing and its terms: its check (R6.29).
    function verify(uint256 route, uint256 amount) external {
        uint64 e = s.epoch();
        amount = bound(amount, 1, 5 * ONE);
        (uint256 balance,,) = s.account(verifier);
        if (balance < amount) return;
        uint256 i = route % 3;
        uint256 before = _contributorsFilled();
        _courtCheck(e, i, LeanSettlement.Line(1_000_000 + _nextIndex[e]++, ids[i], amount, true, new address[](0), 0));
        checks += 1;
        // A check is a claim like any: when it withholds into a contributor's bond, the run has done that too.
        if (_contributorsFilled() > before) withheldClaims += 1;
    }

    /// One line alone under its voucher (its leaf is the root).
    function _voucher(uint64 e, LeanSettlement.Line memory l)
        private
        view
        returns (LeanSettlement.Voucher memory v, bytes memory sig)
    {
        address a = vm.addr(VERIFIER_PK);
        v = LeanSettlement.Voucher(verifier, a, e, s.claimedOf(verifier, a, e) + l.amount, 0, 0, s.lineLeaf(l));
        sig = _signed(VERIFIER_PK, s.voucherDigest(v));
    }

    function _signed(uint256 pk, bytes32 d) private pure returns (bytes memory) {
        (uint8 sv, bytes32 sr, bytes32 ss) = vm.sign(pk, d);
        return abi.encodePacked(sr, ss, sv);
    }

    /// The listing's terms in full, listing one unit.
    function _terms() private pure returns (bytes memory) {
        return '{"description":"a route","price":{"amount":"1","currency":"USDC","kind":"detail_fee"},"response":null}';
    }

    /// Contributor `i`'s signed listing of its route's body, `routeIds[i]`, for its site.
    function _listing(uint256 i) private view returns (Listings.Listing memory l, bytes memory sig) {
        l = Listings.Listing(
            routeIds[i], domains[i], routeIds[i], vm.toLowercase(vm.toString(wallets[i])), 1, "", keccak256(_terms())
        );
        sig = _signed(_contribPks[i], s.listings().digest(l));
    }

    /// The second contributor's skill, listed like a route but naming no site.
    function _showSkill() private {
        Listings.Listing memory l =
            Listings.Listing("inv-skill", "", "inv-skill", vm.toLowercase(vm.toString(wallets[1])), 1, "", keccak256(_terms()));
        Listings L = s.listings();
        bytes32 d = L.digest(l);
        bytes32 leaf = L.leafOf(d);
        s.postRoot(leaf);
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = Listings.Shown(l, _signed(_contribPks[1], d), leaf, 0, new bytes32[](0));
        L.show(shown);
        skillId = L.entryIdOf("inv-skill");
    }

    /// Lists entry `i` as every entry is listed: its signed listing under a posted root, shown (`Listings.show`).
    function _show(uint256 i) private {
        (Listings.Listing memory l, bytes memory sig) = _listing(i);
        Listings L = s.listings();
        bytes32 leaf = L.leafOf(L.digest(l));
        s.postRoot(leaf);
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = Listings.Shown(l, sig, leaf, 0, new bytes32[](0));
        L.show(shown);
    }

    /// The line, submitted through the court's `check` by the verifier that paid it, with entry `i`'s signed listing.
    function _courtCheck(uint64 e, uint256 i, LeanSettlement.Line memory l) private {
        (LeanSettlement.Voucher memory v, bytes memory sig) = _voucher(e, l);
        bytes memory terms = _terms();
        (Listings.Listing memory listing, bytes memory lsig) = _listing(i);
        RouteStakes st = s.stakes();
        bytes memory stakerSig = _signed(uint256(keccak256("inv-verifier")), st.court().payerDigest(verifier, verifier));
        FraudCourt court = st.court();
        vm.prank(verifier);
        court.check(v, sig, l, new bytes32[](0), verifier, stakerSig, listing, lsig, terms);
    }

    /// Takes `w`'s stake off every route it can have stake on: the three, and the skill's, where the withheld half of its
    /// skill lines is staked (R6.8).
    function _unstakeAll(address w) private {
        RouteStakes st = s.stakes();
        for (uint256 i; i < 4; ++i) {
            bytes32 r = i < 3 ? entries[i] : keccak256("unbrowse/entry/inv-skill");
            vm.prank(w);
            st.release(r); // stake taken off before and cooled is free again
            (uint256 staked,,) = st.stakeOf(r, w);
            if (staked == 0) continue;
            vm.prank(w);
            st.unstakeFrom(r, staked);
        }
    }

    function withdrawVested(uint256 who) external {
        address w = wallets[who % 6];
        if (s.vestedOf(w) == 0) return;
        uint256 vesting = s.vestingOf(w);
        vm.prank(w);
        uint256 g = gasleft();
        s.withdrawVested();
        g -= gasleft();
        if (g > maxWithdrawGas) maxWithdrawGas = g;
        if (s.vestingOf(w) != vesting || s.vestedOf(w) != 0) tookVesting = true;
    }

    /// Anyone runs the burn batch, at a base fee up to five times Arc's floor: at most once an epoch, at most 0.5% of the
    /// pool's USDC.
    function burnBatch(uint256 baseFee) external {
        vm.fee(bound(baseFee, 0, 100 gwei));
        uint256 buffer = s.burnBuffer();
        uint256 cap = pool.reserveUsdc() * 50 / 10_000;
        uint256 poolUsdc = pool.reserveUsdc();
        bool due = s.nextBurnEpoch() <= s.epoch();
        try s.burnBatch() {
            if (!due) batchTwiceInAnEpoch = true;
            burnBatches += 1;
            if (pool.reserveUsdc() - poolUsdc > cap) batchOverCap = true;
        } catch {
            if (s.burnBuffer() != buffer || pool.reserveUsdc() != poolUsdc) failedBatchMoved = true;
        }
        vm.fee(0);
    }

    /// Epochs pass with nobody claiming: prices fall, stake warms up, vesting and unbonding mature. At most five at a
    /// time. Checked stake never lapses (spec §91), so a run's stake keeps earning across the gaps.
    function quiet(uint256 epochs) external {
        vm.roll(vm.getBlockNumber() + bound(epochs, 1, 5) * EPOCH);
    }

    /// A third party trades the pool either way, moving the price the next withholding swaps at.
    function trade(bool buyUnb, uint256 amount) external {
        if (buyUnb) {
            amount = bound(amount, 1, pool.reserveUsdc() / 4 + 1);
            usdc.faucet(trader, amount);
            vm.prank(trader);
            try pool.swapUsdcForUnb(amount, 0, trader) {} catch {}
        } else {
            amount = bound(amount, 1, pool.reserveUnb() / 4 + 1);
            unb.faucet(trader, amount);
            vm.prank(trader);
            try pool.swapUnbForUsdc(amount, 0, trader) {} catch {}
        }
        _nextBlock();
    }

    /// A third party's pool activity lands in a block of its own: Settlement's swaps are held to the price a block's
    /// start left (the pool's steady quotes), so what moved it in the same block refuses them (R4.6), and the next
    /// block's withholding swaps at the moved price.
    function _nextBlock() private {
        vm.roll(vm.getBlockNumber() + 1);
    }

    function addLiquidity(uint256 amount) external {
        amount = bound(amount, ONE, 100_000 * ONE);
        usdc.faucet(lp, amount);
        unb.faucet(lp, amount * pool.reserveUnb() / pool.reserveUsdc() + 1);
        vm.prank(lp);
        try pool.addLiquidity(amount, type(uint256).max, 0, lp) {} catch {}
        _nextBlock();
    }

    function removeLiquidity(uint256 shares) external {
        uint256 mine = pool.balanceOf(lp);
        if (mine == 0) return;
        vm.prank(lp);
        pool.removeLiquidity(bound(shares, 1, mine), 0, 0, lp);
        _nextBlock();
    }

    // ── the fraud paths (R6.16, R6.31 to R6.34)

    /// Proofs a conviction opened against a route's backers and not yet settled: their routes and numbers.
    bytes32[] internal _proofRoutes;
    uint32[] internal _proofKs;
    uint256 public convictions;
    uint256 public settledProofs;
    /// Moves what the route stakes hold to burn into Settlement's burn buffer at once, as any later collect would.
    address public flusher = makeAddr("inv-flusher");

    function _flush() private {
        vm.prank(flusher);
        try s.collectPool(entries[0]) {} catch {}
    }

    /// The court convicts a wallet of fraud on one of the routes (`FraudCourt.reveal` lands here): its whole bond, its
    /// claims still vesting and its held USDC are forfeited, and a proof freezes the route's backers that checked it. The
    /// fraudster is a holder, the seeder or the verifier: the contributors keep their own paths (leaving, relisting),
    /// and any wallet may be a backer.
    function convict(uint256 who, uint256 route) external {
        address w = _staker(3 + who % 4);
        RouteStakes st = s.stakes();
        uint256 i = route % 3;
        // A bond large enough to open a proof against the route's backers (`MIN_BACKING_BOND`), when it can still stake.
        (,,,, bool left) = s.bondOf(w);
        if (!left) {
            uint256 x = 1_000e18; // RouteStakes.MIN_BACKING_BOND
            unb.faucet(w, x);
            vm.prank(w);
            st.stakeOn(entries[i], x);
        }
        uint64 e = s.epoch();
        vm.prank(address(st.court()));
        (uint32 k,) = st.convict(w, entries[i], ids[i], e, e + 7);
        convictions += 1;
        if (k != 0) {
            _proofRoutes.push(entries[i]);
            _proofKs.push(k);
            for (uint256 j; j < 7; ++j) {
                st.register(entries[i], _staker(j), k);
            }
        }
        _flush();
    }

    /// The court decides an open proof, spared or not, and anyone settles every backer it froze (`unfreeze`).
    function settleProof(uint256 which, bool spared) external {
        uint256 n = _proofKs.length;
        if (n == 0) return;
        uint256 p = which % n;
        bytes32 r = _proofRoutes[p];
        uint32 k = _proofKs[p];
        RouteStakes st = s.stakes();
        // The court decides only once the proof's vote is over (`FraudCourt.close`): its freeze has ended.
        (, uint64 until,,,,) = st.proofOf(r, k);
        if (s.epoch() < until) vm.roll(uint256(until) * EPOCH);
        vm.prank(address(st.court()));
        st.decide(r, k, spared);
        for (uint256 j; j < 7; ++j) {
            (uint256 frozen,,) = st.frozenOf(r, k, _staker(j));
            if (frozen != 0) st.unfreeze(r, k, _staker(j));
        }
        _proofRoutes[p] = _proofRoutes[n - 1];
        _proofKs[p] = _proofKs[n - 1];
        _proofRoutes.pop();
        _proofKs.pop();
        settledProofs += 1;
        _flush();
    }

    /// Anyone takes a convicted wallet's void record out of a route's books.
    function clearVoid(uint256 who, uint256 route) external {
        RouteStakes st = s.stakes();
        try st.clearVoid(entries[route % 3], _staker(who % 7)) {} catch {}
        _flush();
    }

    /// The USDC the open proofs hold of what their frozen backers had earned: still Settlement's, owed to them or to
    /// the burn as the proof is settled.
    function frozenUsdc() public view returns (uint256 sum) {
        RouteStakes st = s.stakes();
        for (uint256 p; p < _proofKs.length; ++p) {
            for (uint256 j; j < 7; ++j) {
                (, uint256 u,) = st.frozenOf(_proofRoutes[p], _proofKs[p], _staker(j));
                sum += u;
            }
        }
    }

    /// Stake `w` has frozen by the proofs still open.
    function _frozen(address w) private view returns (uint256 sum) {
        RouteStakes st = s.stakes();
        for (uint256 p; p < _proofKs.length; ++p) {
            (uint256 f,,) = st.frozenOf(_proofRoutes[p], _proofKs[p], w);
            sum += f;
        }
    }

    // ─────────────────────────────────────────── what the contract owes

    /// Every wallet's own UNB Settlement holds: its own stake, and what cooled out of the bond.
    function bonded() external view returns (uint256 sum) {
        for (uint256 i; i < 7; ++i) {
            (, uint256 f,,,) = s.bondOf(_staker(i));
            sum += f;
        }
    }

    function owedUsdc() external view returns (uint256 sum) {
        sum = s.burnBuffer() + s.heldBuffer();
        for (uint256 i; i < 3; ++i) {
            (uint256 balance,,) = s.account(newcomers[i]);
            sum += balance;
        }
        (uint256 vb,,) = s.account(verifier);
        sum += vb;
        sum += _earnedAndEscrowed();
        sum += pooled();
        sum += frozenUsdc();
    }

    /// The USDC the route pools hold for their stakers, rounding dust included.
    function pooled() public view returns (uint256 sum) {
        RouteStakes st = s.stakes();
        for (uint256 i; i < 3; ++i) {
            (,,, uint256 held) = st.routePool(entries[i]);
            sum += held;
        }
    }

    /// Whether the stakers of some route are owed more than its pool holds.
    function overPaid() external view returns (bool) {
        RouteStakes st = s.stakes();
        for (uint256 i; i < 3; ++i) {
            (,,, uint256 held) = st.routePool(entries[i]);
            uint256 owed;
            for (uint256 k; k < 7; ++k) {
                (,, uint256 earned) = st.stakeOf(entries[i], _staker(k));
                owed += earned;
            }
            if (owed > held) return true;
        }
        return false;
    }

    /// Whether some wallet's assignment is other than the sum of its stakes and its cooling stake, or its counting
    /// stake is more than the UNB it holds.
    function stakeBroken() external view returns (bool) {
        RouteStakes st = s.stakes();
        for (uint256 k; k < 7; ++k) {
            (uint256 assigned, uint256 f,,,) = s.bondOf(_staker(k));
            uint256 sum;
            // The three routes, and the skill's, where the withheld half of its lines is staked (R6.8).
            for (uint256 i; i < 4; ++i) {
                (uint256 staked,,) = st.stakeOf(i < 3 ? entries[i] : keccak256("unbrowse/entry/inv-skill"), _staker(k));
                sum += staked;
            }
            // Stake a proof froze stays assigned until it is settled; a wallet convicted since lost it with its bond.
            uint256 open_ = sum + st.cooling(_staker(k));
            if (open_ > assigned || assigned > open_ + _frozen(_staker(k)) || assigned > f) return true;
        }
        return false;
    }

    /// What the payer and its agent key were credited: nothing, however often a line named them as its server.
    function selfEarned() external view returns (uint256) {
        return s.vestingOf(payer) + s.vestedOf(payer) + s.vestingOf(agent) + s.vestedOf(agent);
    }
}

contract SettlementInvariants is Test {
    /// The test USDC's decimals; `SettlementInvariantsSixDecimals` runs every invariant on Arc's 6.
    function _usdcDecimals() internal pure virtual returns (uint8) {
        return 18;
    }

    UNB unb;
    USDC usdc;
    UnbPool pool;
    LeanSettlement s;
    SettlementHandler h;

    function setUp() public {
        vm.warp(1_790_000_000);
        vm.roll(1_790_000_000);
        unb = new UNB();
        usdc = new USDC(_usdcDecimals());
        pool = new UnbPool(usdc, unb);
        // A pool a few thousand USDC deep, so claims and trades move it and some swaps are refused.
        uint256 one = 10 ** _usdcDecimals();
        usdc.faucet(address(this), 5_000 * one);
        unb.faucet(address(this), 5_000 ether);
        usdc.approve(address(pool), type(uint256).max);
        unb.approve(address(pool), type(uint256).max);
        pool.addLiquidity(5_000 * one, 5_000 ether, 0, address(this));
        // Settlement swaps through a pool once its price has a mean over a whole window (`UnbPool.WINDOW_BLOCKS`).
        vm.roll(vm.getBlockNumber() + 2 * 900);
        (RouteStakes books, Domains dm) = booksFor(address(this), 1 days, TestZone.anchors(), 14);
        s = new LeanSettlement(usdc, unb, 1 days, 30, makeAddr("inv-platform"), pool, IIdentityRegistry(address(0)), books, dm, address(0));
        h = new SettlementHandler(s, unb, usdc, pool);
        unb.transferOwnership(address(h));
        usdc.transferOwnership(address(h));
        h.open();
        targetContract(address(h));
        bytes4[] memory acts = new bytes4[](31);
        acts[0] = h.deposit.selector;
        acts[1] = h.requestWithdraw.selector;
        acts[2] = h.withdraw.selector;
        acts[3] = h.claim.selector;
        acts[4] = h.claim.selector; // claims are what this is about: weight them double
        acts[5] = h.topUp.selector;
        acts[6] = h.unbond.selector;
        acts[7] = h.unbond.selector;
        acts[8] = h.withdrawVested.selector;
        acts[9] = h.quiet.selector;
        acts[10] = h.trade.selector;
        acts[11] = h.addLiquidity.selector;
        acts[12] = h.removeLiquidity.selector;
        acts[13] = h.leave.selector;
        acts[14] = h.relist.selector;
        acts[15] = h.burnBatch.selector;
        acts[16] = h.stakeOn.selector;
        acts[17] = h.stakeOn.selector;
        acts[18] = h.unstakeFrom.selector;
        acts[19] = h.collect.selector;
        acts[20] = h.verify.selector;
        acts[21] = h.stakeOn.selector;
        acts[22] = h.unstakeFrom.selector;
        acts[23] = h.collect.selector;
        acts[24] = h.verify.selector;
        acts[25] = h.earnAndCollect.selector;
        acts[26] = h.failBurst.selector;
        acts[27] = h.stakeHeld.selector;
        acts[28] = h.convict.selector;
        acts[29] = h.settleProof.selector;
        acts[30] = h.clearVoid.selector;
        targetSelector(FuzzSelector(address(h), acts));
    }

    /// settlement-unb-covers-every-bond: the contract holds at least every wallet's own UNB, staked or cooled out.
    function invariant_settlementUnbCoversEveryBond() public view {
        assertGe(unb.balanceOf(address(s)), h.bonded());
    }

    /// settlement-usdc-equals-its-liabilities: the contract's USDC is exactly its deposits, escrow, vesting, burn
    /// buffer, withheld USDC waiting to be swapped, and what the route pools hold for their stakers. A withheld share
    /// leaves for the pool only as it buys the bond, and the burn buffer leaves only as a batch buys UNB
    /// to burn or repays the batch's caller, so nothing is left over. (Only a transfer nobody asked for, which no call
    /// makes, could leave it above.)
    function invariant_settlementUsdcEqualsItsLiabilities() public view {
        assertEq(usdc.balanceOf(address(s)), h.owedUsdc(), "Settlement holds exactly the USDC it owes");
    }

    /// R6.9: withheld USDC waiting is exactly every wallet's `heldOf`, never paid out and never lost.
    function invariant_heldBufferIsEveryWalletsHeld() public view {
        assertEq(s.heldBuffer(), h.heldSum());
    }

    /// R6.14, R6.24: a wallet leaves with nothing counting and its entries out of the live set, and withdraws exactly the
    /// own UNB that cooled out of its bond, never more.
    function invariant_aWalletThatLeavesGetsBackExactlyWhatItHeld() public view {
        assertFalse(h.leftPaidWrong());
    }

    /// A claim draws on its payer's deposit exactly the lines' total.
    function invariant_aClaimDrawsExactlyItsLinesFromTheDeposit() public view {
        assertFalse(h.paidWrong());
    }

    /// The pool's reserves are its balances: nothing Settlement does leaves it owed or owing.
    function invariant_poolReservesAreItsBalances() public view {
        assertEq(pool.reserveUsdc(), usdc.balanceOf(address(pool)));
        assertEq(pool.reserveUnb(), unb.balanceOf(address(pool)));
    }

    /// Settlement never leaves the pool an allowance to draw on later.
    function invariant_settlementLeavesThePoolNoAllowance() public view {
        assertEq(usdc.allowance(address(s), address(pool)), 0);
    }

    /// serving-share-pays-the-node-that-served: a payer never earns the serving share back by naming itself or its
    /// agent key. (Every other server's share is in `owedUsdc` through its vesting, so the USDC invariant above also
    /// shows a named seeder with no hold record is paid exactly what the split gives it.)
    function invariant_aPayerNeverEarnsTheServingShare() public view {
        assertEq(h.selfEarned(), 0);
    }

    /// vesting-stays-withdrawable: a withdrawal of vested earnings walks one bucket per vest epoch, whatever the
    /// history, and never takes a claim still vesting.
    function invariant_vestingStaysWithdrawable() public view {
        assertLt(h.maxWithdrawGas(), 300_000);
        assertFalse(h.tookVesting());
    }

    /// the-burn-batches-once-an-epoch-within-its-cap (R4.6): a batch swaps at most 0.5% of the pool's USDC reserve,
    /// never twice in one epoch, and one that can't swap moves nothing.
    function invariant_theBurnBatchesOnceAnEpochWithinItsCap() public view {
        assertFalse(h.batchOverCap());
        assertFalse(h.batchTwiceInAnEpoch());
        assertFalse(h.failedBatchMoved());
    }

    /// route-pool-pays-within-the-pool (R6.26, `UnbPool.acc_payouts_within_pool`): on every route, what the stakers
    /// can collect is never more than the pool holds.
    function invariant_routePoolsPayWithinThePool() public view {
        assertFalse(h.overPaid());
    }

    /// stake-is-the-bond (R6.24, spec §85): what a wallet has assigned is the sum of its route stakes and its cooling
    /// stake, its counting stake never more than the UNB it holds, and collecting pays exactly what it
    /// had earned.
    function invariant_stakeStaysWithinTheBond() public view {
        assertFalse(h.stakeBroken());
        assertFalse(h.overAssigned());
    }

    /// free-failures-are-never-charged (R4.20 to R4.25): a failed line is charged only past ρ·max(n, N) over the window,
    /// and every one past it can be.
    function invariant_freeFailuresAreNeverCharged() public view {
        assertFalse(h.freeFailureCharged());
        assertFalse(h.capMismatch());
    }

    /// no-delegation (spec §89): every bond is the wallet's own UNB, held by Settlement; the route stakes hold none.
    function invariant_theRouteStakesHoldNoUnb() public view {
        assertEq(unb.balanceOf(address(s.stakes())), 0);
    }

    function afterInvariant() external view {
        // The run did what it is for: claims were made, and some of them swapped withheld USDC into a bond.
        assertGt(h.claims(), 0, "claims");
        assertGt(h.withheldClaims(), 0, "withheld claims");
        // And lines named the seeder that holds nothing, and the payer or its agent naming themselves.
        assertGt(h.seeded(), 0, "seeded");
        assertGt(h.selfNamed(), 0, "self-named");
        // And wallets left.
        assertGt(h.leavings(), 0, "leavings");
        // And the burn buffer was swapped and burned.
        assertGt(h.burnBatches(), 0, "burn batches");
        // And wallets staked on routes, and some collected from a pool.
        assertGt(h.stakes(), 0, "stake writes");
        assertGt(h.collections(), 0, "collections");
        // And the verifier checked routes.
        assertGt(h.checks(), 0, "checks");
        // And failed lines were charged past the cap, and paid nothing within it; and skill lines were claimed.
        assertGt(h.failedCharged(), 0, "failures charged past the cap");
        assertGt(h.freeUnpaid(), 0, "free failures paid nothing");
        assertGt(h.skillLines(), 0, "skill lines");
        // And the fraud paths ran: wallets were convicted, and proofs against backers were decided and settled.
        assertGt(h.convictions(), 0, "convictions");
        assertGt(h.settledProofs(), 0, "proofs settled");
    }
}

/// Every invariant again, on a USDC of 6 decimals (Arc's own, as an ERC-20) beside UNB's 18.
contract SettlementInvariantsSixDecimals is SettlementInvariants {
    function _usdcDecimals() internal pure override returns (uint8) {
        return 6;
    }
}
