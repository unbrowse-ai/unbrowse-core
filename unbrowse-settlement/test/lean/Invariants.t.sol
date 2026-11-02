// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {booksFor, ascending} from "../utils/Stakes.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {Merkle} from "../utils/Merkle.sol";
import {TestZone} from "./fixtures/TestZone.sol";
import {IIdentityRegistry, Listings} from "../../src/lean/Listings.sol";
import {FraudCourt} from "../../src/lean/FraudCourt.sol";

/// Drives Settlement and its pool the ways the network does: payers deposit and withdraw, agents' lines are claimed
/// from the deposit, with withholding into bonds that start empty, wallets top up, unbond, leave and list again,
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
    /// Leavings, and the UNB each wallet that left is owed back: its filled bond and unbonding when it left, plus what it
    /// asked to unbond since, due no earlier than `leftUntil`. An unbonding that paid other than that is a breach.
    uint256 public leavings;
    uint256 public rejoins;
    mapping(address => uint256) public owedBack;
    mapping(address => uint64) public leftUntil;
    mapping(address => bool) public hasLeft;
    bool public leftPaidWrong;
    /// Leavings made while stake taken off was still cooling.
    uint256 public leftCooling;
    /// The free-failure cap, modelled here apart from the contract: by payer and voucher epoch, the lines and failed
    /// lines its agent signed so far, and for the main payer, by voucher epoch, those a successful claim put on chain
    /// and the failed lines charged. A batch the model says may charge its failed lines that the contract refuses, or a
    /// failed line past the model's excess that the contract charges, is a breach.
    mapping(address => mapping(uint64 => uint256)) private _signedLines;
    mapping(address => mapping(uint64 => uint256)) private _signedFailed;
    mapping(uint64 => uint256) private _recordedLines;
    mapping(uint64 => uint256) private _recordedFailed;
    mapping(uint64 => uint256) private _charged;
    uint256 public failedCharged;
    uint256 public freeRefused;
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
    /// lines and claiming them itself. Delegators (R6.30) delegate to any wallet, take it out and withdraw it.
    address public verifier = makeAddr("inv-verifier");
    uint256 constant VERIFIER_PK = 0xBEEF;
    address[2] public delegators;
    uint256 public checks;
    uint256 public delegations;
    uint256 public exitsWithdrawn;
    /// What delegators' parts lost to rounding in their vaults' running sums: it stays in Settlement, owed to nobody.
    uint256 public vaultDust;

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
        for (uint256 i; i < 2; ++i) {
            delegators[i] = makeAddr(string.concat("inv-delegator", vm.toString(i)));
        }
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
        (, uint256 base,,,,,) = s.bondOf(wallets[0]);
        unb.faucet(wallets[0], base);
        vm.prank(wallets[0]);
        s.postBond(base);
        // It stakes half of it on its own route, so every run has stake that can pass the gate and earn.
        RouteStakes st = s.stakes();
        vm.prank(wallets[0]);
        st.stakeOn(entries[0], base / 2);
        // The verifier bonds, stakes on the second route, and checks it at once.
        unb.faucet(verifier, 20 ether);
        usdc.faucet(verifier, 10_000 * ONE);
        vm.startPrank(verifier);
        s.postBond(20 ether);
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
        for (uint256 i; i < 2; ++i) {
            sum += s.vestingOf(delegators[i]) + s.vestedOf(delegators[i]);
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
        if (p == payer) (_recordedLines[e], _recordedFailed[e]) = (_signedLines[p][e], _signedFailed[p][e]);
    }

    /// The model's count of the main payer's failed lines that may be charged under a voucher for `e` carrying the
    /// signed counts: over the 30 epochs ending with `e`, what claims recorded, `e`'s own raised to what was signed,
    /// less those charged.
    function _modelExcess(uint64 e) private view returns (uint256) {
        (uint256 lines, uint256 failed, uint256 charged) = (_signedLines[payer][e], _signedFailed[payer][e], 0);
        for (uint64 ep = e - 29; ep <= e; ++ep) {
            if (ep != e) (lines, failed) = (lines + _recordedLines[ep], failed + _recordedFailed[ep]);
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

    /// Claims every passed line of `x` and the first failed ones the model says are past the cap, then tries one more
    /// failed line, which must be refused. Says whether a batch was claimed, and what it paid.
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
            try this.claimFor(x.v, x.sig, x.ls, x.leaves, take, c) {}
            catch (bytes memory why) {
                if (bytes4(why) != LeanSettlement.LineFailed.selector) _bubble(why);
                capMismatch = true;
                return (false, 0);
            }
            (_recordedLines[e], _recordedFailed[e]) = (_signedLines[payer][e], _signedFailed[payer][e]);
            _charged[e] += taken;
            failedCharged += taken;
            claimed = true;
        }
        if (spare == type(uint256).max) return (claimed, paid);
        bool[] memory one = new bool[](k);
        one[spare] = true;
        try this.claimFor(x.v, x.sig, x.ls, x.leaves, one, 1) {
            freeFailureCharged = true;
        } catch (bytes memory why) {
            if (bytes4(why) != LeanSettlement.LineFailed.selector) capMismatch = true;
            freeRefused += 1;
        }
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

    function _bubble(bytes memory why) private pure {
        assembly ("memory-safe") {
            revert(add(why, 32), mload(why))
        }
    }

    /// Claims `n` lines in one batch under a fresh running voucher: each on a random entry, of a random amount, served
    /// by a random set of servers: the holders, the seeder that holds nothing, and the payer or its agent naming
    /// themselves. Lines the deposit can't cover are left out.
    /// A run of failed lines under one voucher, more than a fresh window lets go free: the batch charges those the
    /// model says are past the cap (R4.22), and one more is refused (R4.20).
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
            ls[i] = LeanSettlement.Line(_nextIndex[e]++, ids[r % 3], amount, false, new address[](0));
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
            ls[k++] = LeanSettlement.Line(_nextIndex[e]++, on, amount, (r >> 64) % 3 != 0, hs);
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
            (uint256 f,,,,,,) = s.bondOf(wallets[i]);
            sum += f;
        }
    }

    function topUp(uint256 who, uint256 amount) external {
        address w = wallets[who % 6];
        // The two contributors that start empty are topped up only once a claim has withheld into a bond, so every run
        // withholds: a top-up that filled both first would leave nothing for a claim to withhold.
        if (withheldClaims == 0 && (w == wallets[1] || w == wallets[2])) return;
        amount = bound(amount, 1, 20 ether);
        unb.faucet(w, amount);
        vm.prank(w);
        s.postBond(amount);
    }

    function requestUnbond(uint256 who, uint256 amount) external {
        address w = wallets[who % 6];
        (uint256 f, uint256 t, uint256 assigned,,,,) = s.bondOf(w);
        if (assigned > t) t = assigned;
        if (f <= t) return;
        amount = bound(amount, 1, f - t);
        vm.prank(w);
        try s.requestUnbond(amount) {
            if (hasLeft[w]) {
                owedBack[w] += amount;
                leftUntil[w] = s.epoch() + s.unbondEpochs();
            }
        } catch {} // the base may fall as the request folds it, never rise
    }

    function unbond(uint256 who) external {
        address w = wallets[who % 6];
        (,,,, uint256 unbonding, uint64 at,) = s.bondOf(w);
        if (unbonding == 0 || s.epoch() < at) return;
        uint256 held = unb.balanceOf(w);
        vm.prank(w);
        s.unbond();
        if (hasLeft[w]) {
            if (unb.balanceOf(w) - held != owedBack[w] || s.epoch() < leftUntil[w]) leftPaidWrong = true;
            (hasLeft[w], owedBack[w]) = (false, 0);
        }
    }

    /// A wallet leaves (R6.14): every entry it listed leaves the live set and its whole bond starts unbonding. It takes
    /// its stake off every route first, as it must, and waits out the cooling. The first contributor, whose bond `open` filled and staked, stays,
    /// so every run has stake that passes the gate and earns from a pool; the other contributors and the servers leave.
    function leave(uint256 who) external {
        address w = wallets[1 + who % 5];
        // As for top-ups: the contributors that start empty stay until a claim has withheld into a bond.
        if (withheldClaims == 0 && (w == wallets[1] || w == wallets[2])) return;
        _unstakeAll(w);
        // Stake taken off cools for the unbonding delay, and the wallet may leave while it does (R6.24, R6.14): the
        // cooling ends no later than the bond comes back.
        RouteStakes st = s.stakes();
        bool cooling = st.cooling(w) != 0;
        (uint256 f,,,, uint256 u,,) = s.bondOf(w);
        vm.prank(w);
        try s.leave() {
            leavings += 1;
            if (cooling) leftCooling += 1;
            (uint256 f2,, uint256 assigned,, uint256 u2, uint64 at,) = s.bondOf(w);
            if (f2 != 0 || u2 != f + u || at != s.epoch() + s.unbondEpochs()) leftPaidWrong = true;
            if (assigned != st.cooling(w)) leftPaidWrong = true; // nothing counting or frozen goes with it
            for (uint256 i; i < 3; ++i) {
                (address c,,, bool live) = s.entry(ids[i]);
                if (c == w && live) leftPaidWrong = true;
            }
            (hasLeft[w], owedBack[w], leftUntil[w]) = (true, u2, at);
        } catch {}
    }

    /// A contributor lists its entry again, after leaving or delisting: a new join, at the price then.
    function relist(uint256 who) external {
        uint256 i = who % 3;
        (,,, bool live) = s.entry(ids[i]);
        if (live) return;
        vm.prank(wallets[i]);
        s.relistEntry(ids[i]);
        rejoins += 1;
    }

    // ── stake on routes (R6.24 to R6.27)

    /// A wallet assigns part of its free bond to one of the routes: a contributor mostly to its own, where it can pass
    /// the gate, and otherwise to any.
    function stakeOn(uint256 who, uint256 route, uint256 amount) external {
        address w = _staker(who % 7);
        RouteStakes st = s.stakes();
        (uint256 f,, uint256 assigned,,,, bool left) = s.bondOf(w);
        uint256 bond = f + st.delegated(w);
        if (left || bond <= assigned) return;
        amount = bound(amount, 1, bond - assigned);
        bytes32 r = who % 7 < 3 && route % 3 != 0 ? entries[who % 7] : entries[route % 3];
        vm.prank(w);
        st.stakeOn(r, amount);
        stakes += 1;
        (f,, assigned,,,,) = s.bondOf(w);
        if (assigned > f + st.delegated(w)) overAssigned = true;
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
            _collectOne(w, r, earned + st.due(w));
            collections += 1;
        }
        // Delegators collect what they earned.
        for (uint256 i; i < 2; ++i) {
            for (uint256 k; k < 7; ++k) {
                (,, uint256 earned,,) = st.positionOf(_staker(k), delegators[i]);
                if (earned == 0) continue;
                vm.prank(delegators[i]);
                if (s.collectPool(bytes32(uint256(uint160(_staker(k))))) != earned) overAssigned = true;
                collections += 1;
            }
        }
    }

    /// Collecting pays what the view said, less what went to the wallet's delegators, plus what was split before. The
    /// vault's running sum rounds down, so its delegators may be credited a unit or two short.
    function _collectOne(address w, bytes32 r, uint256 expected) private {
        uint256 vault = _vaultEarned(w);
        vm.prank(w);
        uint256 got = s.collectPool(r);
        uint256 split = got + _vaultEarned(w) - vault;
        if (split > expected || split + 4 < expected) overAssigned = true;
        vaultDust += expected - split;
    }

    /// The pool's whole path for the first contributor, as a node runs it: stake on its own route if it has none, a
    /// paid line its entry serves (its check), an epoch close, another paid line, and the collection.
    function earnAndCollect(uint256 amount) external {
        address w = wallets[0];
        RouteStakes st = s.stakes();
        (uint256 staked,,) = st.stakeOf(entries[0], w);
        if (staked == 0) {
            (uint256 f,, uint256 assigned,,,, bool left) = s.bondOf(w);
            if (left || f + st.delegated(w) <= assigned) return;
            vm.prank(w);
            st.stakeOn(entries[0], f + st.delegated(w) - assigned);
        }
        (uint256 balance,,) = s.account(payer);
        amount = bound(amount, ONE / 10, 20 * ONE);
        if (balance < 2 * amount) return;
        _payLine(amount);
        vm.warp(block.timestamp + EPOCH);
        _payLine(amount);
        (,, uint256 earned) = st.stakeOf(entries[0], w);
        if (earned == 0) return;
        _collectOne(w, entries[0], earned + st.due(w));
        collections += 1;
    }

    function _payLine(uint256 amount) private {
        uint64 e = s.epoch();
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(_nextIndex[e]++, ids[0], amount, true, new address[](0));
        _claimAs(payer, AGENT_PK, e, ls, amount);
        claims += 1;
    }

    function _vaultEarned(address w) private view returns (uint256 sum) {
        RouteStakes st = s.stakes();
        for (uint256 i; i < 2; ++i) {
            (,, uint256 earned,,) = st.positionOf(w, delegators[i]);
            sum += earned;
        }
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
        _courtCheck(e, i, LeanSettlement.Line(1_000_000 + _nextIndex[e]++, ids[i], amount, true, new address[](0)));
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

    /// A delegator delegates to one of the wallets (R6.30): the first contributor or the verifier, whose bonds are full.
    /// Delegated UNB counts in a bond, so backing a contributor that starts empty would spare its claims the withholding
    /// that the rest of the handler drives.
    function delegate(uint256 who, uint256 wallet, uint256 amount) external {
        address d = delegators[who % 2];
        address w = wallet % 2 == 0 ? wallets[0] : verifier;
        (uint256 f, uint256 base,,,,, bool left) = s.bondOf(w);
        if (left || (f == 0 && base == 0)) return;
        amount = bound(amount, 1 ether, 50 ether);
        RouteStakes st = s.stakes();
        unb.faucet(d, amount);
        vm.startPrank(d);
        unb.approve(address(st), amount);
        bytes32[] memory rs = new bytes32[](3);
        (rs[0], rs[1], rs[2]) = (entries[0], entries[1], entries[2]);
        // A delegation splits the wallet's earnings first (R6.30), and the vault's running sum rounds down: the unit or
        // two it leaves behind stays in Settlement, as a collection's does.
        uint256 before = this.owedUsdc();
        st.delegate(w, amount, ascending(rs));
        vm.stopPrank();
        uint256 after_ = this.owedUsdc();
        if (before + 4 < after_ || after_ + 4 < before) overAssigned = true;
        if (before > after_) vaultDust += before - after_;
        delegations += 1;
    }

    /// A delegator takes part of its delegation out, trimming the wallet's stake on any route as needed.
    function undelegate(uint256 who, uint256 wallet, uint256 part) external {
        address d = delegators[who % 2];
        address w = _staker(wallet % 7);
        RouteStakes st = s.stakes();
        (uint256 sh,,,,) = st.positionOf(w, d);
        if (sh == 0) return;
        bytes32[] memory rs = new bytes32[](3);
        (rs[0], rs[1], rs[2]) = (entries[0], entries[1], entries[2]);
        vm.prank(d);
        st.undelegate(w, bound(part, 1, sh), rs);
    }

    /// Delegators withdraw UNB that finished leaving.
    function withdrawExit(uint256 who) external {
        address d = delegators[who % 2];
        RouteStakes st = s.stakes();
        for (uint256 k; k < 7; ++k) {
            (,,, uint256 exit, uint64 at) = st.positionOf(_staker(k), d);
            if (exit == 0 || at > s.epoch()) continue;
            vm.prank(d);
            st.withdrawExit(_staker(k));
            exitsWithdrawn += 1;
        }
    }

    function _unstakeAll(address w) private {
        RouteStakes st = s.stakes();
        for (uint256 i; i < 3; ++i) {
            vm.prank(w);
            st.release(entries[i]); // stake taken off before and cooled is free again
            (uint256 staked,,) = st.stakeOf(entries[i], w);
            if (staked == 0) continue;
            vm.prank(w);
            st.unstakeFrom(entries[i], staked);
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
    /// time, so a run's stake keeps being checked across the gaps (a check holds for 4 epochs) and earns as well as lapses.
    function quiet(uint256 epochs) external {
        vm.warp(block.timestamp + bound(epochs, 1, 5) * EPOCH);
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
    }

    function addLiquidity(uint256 amount) external {
        amount = bound(amount, ONE, 100_000 * ONE);
        usdc.faucet(lp, amount);
        unb.faucet(lp, amount * pool.reserveUnb() / pool.reserveUsdc() + 1);
        vm.prank(lp);
        try pool.addLiquidity(amount, type(uint256).max, 0, lp) {} catch {}
    }

    function removeLiquidity(uint256 shares) external {
        uint256 mine = pool.balanceOf(lp);
        if (mine == 0) return;
        vm.prank(lp);
        pool.removeLiquidity(bound(shares, 1, mine), 0, 0, lp);
    }

    // ─────────────────────────────────────────── what the contract owes

    /// The UNB the route stakes hold for delegators: in vaults, and on its way out.
    function delegatedHeld() external view returns (uint256 sum) {
        RouteStakes st = s.stakes();
        for (uint256 k; k < 7; ++k) {
            sum += st.delegated(_staker(k));
            for (uint256 i; i < 2; ++i) {
                (,,, uint256 exit,) = st.positionOf(_staker(k), delegators[i]);
                sum += exit;
            }
        }
    }

    /// Whether delegators' shares are worth more UNB than their vault holds.
    function vaultOverdrawn() external view returns (bool) {
        RouteStakes st = s.stakes();
        for (uint256 k; k < 7; ++k) {
            uint256 sum;
            for (uint256 i; i < 2; ++i) {
                (, uint256 unbOf,,,) = st.positionOf(_staker(k), delegators[i]);
                sum += unbOf;
            }
            if (sum > st.delegated(_staker(k))) return true;
        }
        return false;
    }

    function bonded() external view returns (uint256 sum) {
        for (uint256 i; i < 7; ++i) {
            (uint256 f,,,, uint256 unbonding,,) = s.bondOf(_staker(i));
            sum += f + unbonding;
        }
    }

    function owedUsdc() external view returns (uint256 sum) {
        sum = s.burnBuffer();
        for (uint256 i; i < 3; ++i) {
            (uint256 balance,,) = s.account(newcomers[i]);
            sum += balance;
        }
        (uint256 vb,,) = s.account(verifier);
        sum += vb;
        sum += _earnedAndEscrowed();
        sum += pooled();
        // Split off and not yet collected: due to wallets, and their delegators' parts, rounding dust aside.
        RouteStakes st = s.stakes();
        for (uint256 k; k < 7; ++k) {
            sum += st.due(_staker(k)) + _vaultEarned(_staker(k));
        }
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
    /// stake is more than its bond, own and delegated.
    function stakeBroken() external view returns (bool) {
        RouteStakes st = s.stakes();
        for (uint256 k; k < 7; ++k) {
            (uint256 f,, uint256 assigned,,,,) = s.bondOf(_staker(k));
            uint256 sum;
            for (uint256 i; i < 3; ++i) {
                (uint256 staked,,) = st.stakeOf(entries[i], _staker(k));
                sum += staked;
            }
            if (sum + st.cooling(_staker(k)) != assigned || sum > f + st.delegated(_staker(k))) return true;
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
        (RouteStakes books, Domains dm) = booksFor(address(this), 1 days, TestZone.anchors(), 14);
        s = new LeanSettlement(usdc, unb, 1 days, 2 ether, 10 ether, 30, makeAddr("inv-platform"), pool, IIdentityRegistry(address(0)), books, dm, address(0));
        h = new SettlementHandler(s, unb, usdc, pool);
        unb.transferOwnership(address(h));
        usdc.transferOwnership(address(h));
        h.open();
        targetContract(address(h));
        bytes4[] memory acts = new bytes4[](27);
        acts[0] = h.deposit.selector;
        acts[1] = h.requestWithdraw.selector;
        acts[2] = h.withdraw.selector;
        acts[3] = h.claim.selector;
        acts[4] = h.claim.selector; // claims are what this is about: weight them double
        acts[5] = h.topUp.selector;
        acts[6] = h.requestUnbond.selector;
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
        acts[21] = h.delegate.selector;
        acts[22] = h.undelegate.selector;
        acts[23] = h.withdrawExit.selector;
        acts[24] = h.verify.selector;
        acts[25] = h.earnAndCollect.selector;
        acts[26] = h.failBurst.selector;
        targetSelector(FuzzSelector(address(h), acts));
    }

    /// settlement-unb-covers-every-bond: the contract holds at least every wallet's filled bond and its unbonding.
    function invariant_settlementUnbCoversEveryBond() public view {
        assertGe(unb.balanceOf(address(s)), h.bonded());
    }

    /// settlement-usdc-equals-its-liabilities: the contract's USDC is exactly its deposits, escrow, vesting, burn
    /// buffer and what the route pools hold for their stakers. A withheld share leaves for the pool as it buys the bond, and the buffer leaves only as a batch buys UNB
    /// to burn or repays the batch's caller, so nothing is left over. (Only a transfer nobody asked for, which no call
    /// makes, could leave it above.)
    function invariant_settlementUsdcEqualsItsLiabilities() public view {
        // Exact but for the vaults' rounding: a split rounds the delegators' running sum down, and a later split may
        // give a position back part of a fraction an earlier one left, so `vaultDust` counts at most what is left.
        uint256 held = usdc.balanceOf(address(s));
        uint256 owed = h.owedUsdc();
        assertGe(held, owed, "Settlement holds every USDC it owes");
        assertLe(held - owed, h.vaultDust(), "and no more than the vaults' rounding dust beside it");
    }

    /// R6.14: a wallet that leaves gets back exactly the bond it had filled plus what it had unbonding (and what it asked
    /// to unbond since), `unbondEpochs` after, and never more; its entries are out of the live set when it leaves.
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

    /// stake-stays-within-the-bond (R6.24): what a wallet has assigned is the sum of its route stakes and never more
    /// than its filled bond, and collecting pays exactly what it had earned.
    function invariant_stakeStaysWithinTheBond() public view {
        assertFalse(h.stakeBroken());
        assertFalse(h.overAssigned());
    }

    /// delegation-conserves-unb (R6.30): the route stakes hold exactly the UNB delegated to wallets and on its way
    /// out to delegators, and no vault's shares are worth more than it holds.
    /// free-failures-are-never-charged (R4.20 to R4.25): a failed line is charged only past ρ·max(n, N) over the window,
    /// and every one past it can be.
    function invariant_freeFailuresAreNeverCharged() public view {
        assertFalse(h.freeFailureCharged());
        assertFalse(h.capMismatch());
    }

    function invariant_delegatedUnbIsConserved() public view {
        assertEq(unb.balanceOf(address(s.stakes())), h.delegatedHeld());
        assertFalse(h.vaultOverdrawn());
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
        // And the verifier checked routes, and delegators delegated.
        assertGt(h.checks(), 0, "checks");
        assertGt(h.delegations(), 0, "delegations");
        // And failed lines were charged past the cap, and refused within it; and skill lines were claimed.
        assertGt(h.failedCharged(), 0, "failures charged past the cap");
        assertGt(h.freeRefused(), 0, "free failures refused");
        assertGt(h.skillLines(), 0, "skill lines");
    }
}

/// Every invariant again, on a USDC of 6 decimals (Arc's own, as an ERC-20) beside UNB's 18.
contract SettlementInvariantsSixDecimals is SettlementInvariants {
    function _usdcDecimals() internal pure override returns (uint8) {
        return 6;
    }
}
