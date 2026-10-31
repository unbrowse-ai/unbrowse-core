// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {Merkle} from "../utils/Merkle.sol";
import {TestZone} from "./fixtures/TestZone.sol";
import {IIdentityRegistry} from "../../src/lean/Listings.sol";

/// Drives Settlement and its pool the ways the network does: payers deposit and withdraw, two sponsors and a payer of
/// its own grant fee credit, to payers with a deposit and to a new one with none, agents' lines are claimed (paid lines
/// from the deposit, with withholding into bonds that start empty, and credit lines from the credit, paying nobody and
/// sending its USDC to the platform), wallets top up, unbond,
/// leave and list again, earnings vest and are withdrawn, quiet epochs pass, anyone runs the burn batch, and third
/// parties trade and provide liquidity in the pool between all of it.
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
    address public sponsor = makeAddr("inv-sponsor");
    address public sponsor2 = makeAddr("inv-sponsor2");
    /// Payers there to be granted credit and spend it: the main payer, a newcomer with a 5 USDC deposit and an agent
    /// key, and a newcomer with only an agent key and no deposit, as the sponsor finds a new node.
    address[3] public newcomers;
    uint256[3] public newcomerPks = [uint256(0xC1), 0xC2, 0xC3];
    /// Every wallet that can hold a bond or earn: three contributors (two start empty), two holders, and a seeder that
    /// serves bodies but never holds a route on chain (R7.3).
    address[6] public wallets;
    bytes32[3] public entries;
    string[3] public domains = ["a.example", "b.example", "c.example"];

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
    /// The fee credit granted in all, what credit lines spent of it, what of it reached the platform, and how many
    /// claims did. A paid line that drew on credit, a credit line that paid anyone but the platform its USDC or drew on
    /// a deposit, or a withdrawal that moved credit, is a breach.
    uint256 public creditGranted;
    uint256 public creditSpent;
    uint256 public creditToPlatform;
    uint256 public creditClaims;
    bool public creditMisspent;
    bool public creditPaidSomeone;
    bool public withdrawalTookCredit;
    /// Leavings, and the UNB each wallet that left is owed back: its filled bond and unbonding when it left, plus what it
    /// asked to unbond since, due no earlier than `leftUntil`. An unbonding that paid other than that is a breach.
    uint256 public leavings;
    uint256 public rejoins;
    mapping(address => uint256) public owedBack;
    mapping(address => uint64) public leftUntil;
    mapping(address => bool) public hasLeft;
    bool public leftPaidWrong;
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
    /// Burn batches that swapped, and whether one ever swapped over its cap, ran twice in an epoch, or, failing,
    /// moved the buffer.
    uint256 public burnBatches;
    bool public batchOverCap;
    bool public batchTwiceInAnEpoch;
    bool public failedBatchMoved;

    constructor(LeanSettlement s_, UNB unb_, USDC usdc_, UnbPool pool_) {
        (s, unb, usdc, pool) = (s_, unb_, usdc_, pool_);
        ONE = 10 ** usdc_.decimals();
        agent = vm.addr(AGENT_PK);
        string[6] memory names = ["inv-c0", "inv-c1", "inv-c2", "inv-h0", "inv-h1", "inv-seeder"];
        for (uint256 i; i < 6; ++i) {
            wallets[i] = makeAddr(names[i]);
            _approveAll(wallets[i]);
        }
        _approveAll(payer);
        _approveAll(trader);
        _approveAll(lp);
        _approveAll(sponsor);
        _approveAll(sponsor2);
        for (uint256 i; i < 3; ++i) {
            newcomers[i] = i == 0 ? payer : makeAddr(string.concat("inv-newcomer", vm.toString(i)));
            _approveAll(newcomers[i]);
        }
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
            entries[i] = keccak256(abi.encode("inv-entry", i));
            vm.startPrank(wallets[i]);
            s.setFee(ONE);
            s.listEntry(entries[i], domains[i], "a route");
            vm.stopPrank();
            for (uint256 h = 3; h < 5; ++h) {
                vm.prank(wallets[h]);
                s.holdRoute(entries[i]);
            }
        }
        (,, uint256 target,,,,) = s.bondOf(wallets[0]);
        unb.faucet(wallets[0], target);
        vm.prank(wallets[0]);
        s.postBond(target);
        usdc.faucet(payer, 10_000 * ONE);
        vm.prank(payer);
        s.deposit(10_000 * ONE);
        vm.prank(payer);
        s.authorizeAgent(agent, type(uint128).max, 0);
        for (uint256 i = 1; i < 3; ++i) {
            vm.startPrank(newcomers[i]);
            s.authorizeAgent(vm.addr(newcomerPks[i]), type(uint128).max, 0);
            vm.stopPrank();
        }
        usdc.faucet(newcomers[1], 5 * ONE);
        vm.prank(newcomers[1]);
        s.deposit(5 * ONE);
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
        uint256 credit = s.creditOf(p);
        vm.prank(p);
        s.requestWithdraw(bound(amount, 1, room));
        if (s.creditOf(p) != credit) withdrawalTookCredit = true;
    }

    function withdraw(uint256 who) external {
        address p = newcomers[who % 3];
        (, uint256 pending, uint64 at) = s.account(p);
        if (pending == 0 || s.epoch() < at) return;
        uint256 credit = s.creditOf(p);
        vm.prank(p);
        s.withdraw();
        if (s.creditOf(p) != credit) withdrawalTookCredit = true;
    }

    /// A sponsor grants a payer fee credit, as Unbrowse's does at sign-up, or a payer grants itself some: as much of
    /// the room the cap leaves as the fuzzer asks, deposit or none.
    function grantCredit(uint256 who, uint256 by, uint256 amount) external {
        address p = newcomers[who % 3];
        uint256 room = s.creditRoomOf(p);
        if (room == 0) return;
        amount = bound(amount, 1, room);
        by %= 3;
        address from = by == 0 ? sponsor : by == 1 ? sponsor2 : p;
        usdc.faucet(from, amount);
        vm.prank(from);
        s.grantCredit(p, amount);
        creditGranted += amount;
    }

    /// A newcomer's agent signs `n` credit lines on random entries, named as served by random servers, and they are
    /// claimed: the credit pays them, nobody is paid, its USDC goes to the platform, and no granter gets any back.
    function creditClaim(uint256 who, uint256 seed, uint256 n) external {
        uint256 i = who % 3;
        address p = newcomers[i];
        uint256 pk = i == 0 ? AGENT_PK : newcomerPks[i];
        uint256 credit = s.creditOf(p);
        if (credit == 0) return;
        n = bound(n, 1, 4);
        uint64 e = s.epoch();
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](n);
        uint256 total;
        for (uint256 j; j < n; ++j) {
            uint256 r = uint256(keccak256(abi.encode(seed, j)));
            uint256 amount = bound(r >> 128, 0, (credit - total) / (n - j));
            address[] memory hs = new address[]((r >> 8) % 3);
            for (uint256 h; h < hs.length; ++h) {
                hs[h] = wallets[3 + (r >> (16 + 3 * h)) % 3];
            }
            ls[j] = LeanSettlement.Line(_nextIndex[e]++, entries[r % 3], amount, true, hs, true);
            total += amount;
        }
        (uint256 balance,,) = s.account(p);
        uint256 owed = _earnedAndEscrowed();
        uint256 platformHad = usdc.balanceOf(s.platform());
        uint256 poolHad = pool.reserveUsdc();
        uint256 grantersHad = _granters(p);
        _claimAs(p, pk, e, ls, total);
        claims += 1;
        creditClaims += 1;
        creditSpent += total;
        uint256 toPlatform = usdc.balanceOf(s.platform()) - platformHad;
        creditToPlatform += toPlatform;
        (uint256 after_,,) = s.account(p);
        if (s.creditOf(p) != credit - total || after_ != balance) creditMisspent = true;
        if (
            _earnedAndEscrowed() != owed || toPlatform != total || pool.reserveUsdc() != poolHad
                || _granters(p) != grantersHad
        ) creditPaidSomeone = true;
    }

    /// The USDC the sponsors and payer `p`, which may have granted itself credit, hold outside Settlement.
    function _granters(address p) private view returns (uint256) {
        return usdc.balanceOf(sponsor) + usdc.balanceOf(sponsor2) + usdc.balanceOf(p);
    }

    function _earnedAndEscrowed() private view returns (uint256 sum) {
        for (uint256 i; i < 3; ++i) {
            sum += s.escrow(keccak256(bytes(domains[i])));
        }
        for (uint256 i; i < 6; ++i) {
            sum += s.vestingOf(wallets[i]) + s.vestedOf(wallets[i]);
        }
    }

    /// Signs one running voucher over `ls` for payer `p`'s key `pk`, covering `total` more than was claimed, and
    /// counting every line its key signed this epoch and the passed ones, as the node's does.
    function _voucherOver(address p, uint256 pk, uint64 e, LeanSettlement.Line[] memory ls, uint256 total)
        private
        returns (LeanSettlement.Voucher memory v, bytes memory sig, bytes32[] memory leaves)
    {
        leaves = _countLines(p, e, ls);
        v = _countedVoucher(p, vm.addr(pk), e, total, Merkle.root(leaves));
        (uint8 sv, bytes32 sr, bytes32 ss) = vm.sign(pk, s.voucherDigest(v));
        sig = abi.encodePacked(sr, ss, sv);
    }

    /// The leaves of `ls`, adding each line to what payer `p` signed in `e`.
    function _countLines(address p, uint64 e, LeanSettlement.Line[] memory ls)
        private
        returns (bytes32[] memory leaves)
    {
        leaves = new bytes32[](ls.length);
        for (uint256 i; i < ls.length; ++i) {
            leaves[i] = s.lineLeaf(ls[i]);
            _signedLines[p][e] += 1;
            if (!ls[i].passed) _signedFailed[p][e] += 1;
        }
    }

    /// Payer `p`'s voucher from key `a` for `e`, covering `total` more than was claimed, with the counts signed so far.
    function _countedVoucher(address p, address a, uint64 e, uint256 total, bytes32 root)
        private
        view
        returns (LeanSettlement.Voucher memory)
    {
        uint256 lines = _signedLines[p][e];
        return LeanSettlement.Voucher(
            p, a, e, s.claimedOf(p, a, e) + total, uint64(lines), uint64(lines - _signedFailed[p][e]), root
        );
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

    /// Signs `n` lines under a fresh running voucher and claims them in one batch: each on a random entry, of a random
    /// amount, served by a random set of servers: the holders, the seeder that holds nothing, and the payer or its
    /// agent naming themselves. About a third fail. The batch carries every passed line and as many failed ones as the
    /// model says are past the free-failure cap; then one more failed line, which must be refused. Lines the deposit
    /// can't cover are left out. These are paid lines: the payer's credit is never touched.
    function claim(uint256 seed, uint256 n) external {
        n = bound(n, 1, 8);
        uint64 e = s.epoch();
        (uint256 balance,,) = s.account(payer);
        uint256 credit = s.creditOf(payer);
        (LeanSettlement.Line[] memory ls, uint256 total) = _paidLines(seed, n, e, balance);
        if (ls.length == 0) return;
        Signed memory x;
        x.ls = ls;
        (x.v, x.sig, x.leaves) = _voucherOver(payer, AGENT_PK, e, ls, total);
        uint256 before = _contributorsFilled();
        (bool claimed, uint256 paid) = _claimPastTheCap(e, x);
        if (!claimed) return;
        claims += 1;
        (uint256 after_,,) = s.account(payer);
        if (s.creditOf(payer) != credit || after_ != balance - paid) creditMisspent = true;
        if (_contributorsFilled() > before) withheldClaims += 1;
    }

    struct Signed {
        LeanSettlement.Voucher v;
        bytes sig;
        LeanSettlement.Line[] ls;
        bytes32[] leaves;
    }

    /// Up to `n` paid lines the deposit `balance` covers, about a third of them failed.
    function _paidLines(uint256 seed, uint256 n, uint64 e, uint256 balance)
        private
        returns (LeanSettlement.Line[] memory ls, uint256 total)
    {
        ls = new LeanSettlement.Line[](n);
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
            ls[k++] = LeanSettlement.Line(_nextIndex[e]++, entries[r % 3], amount, (r >> 64) % 3 != 0, hs, false);
            total += amount;
        }
        assembly ("memory-safe") {
            mstore(ls, k)
        }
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

    function _contributorsFilled() private view returns (uint256 sum) {
        for (uint256 i; i < 3; ++i) {
            (uint256 f,,,,,,) = s.bondOf(wallets[i]);
            sum += f;
        }
    }

    function topUp(uint256 who, uint256 amount) external {
        address w = wallets[who % 6];
        amount = bound(amount, 1, 20 ether);
        unb.faucet(w, amount);
        vm.prank(w);
        s.postBond(amount);
    }

    function requestUnbond(uint256 who, uint256 amount) external {
        address w = wallets[who % 6];
        (uint256 f,, uint256 t,,,,) = s.bondOf(w);
        if (f <= t) return;
        amount = bound(amount, 1, f - t);
        vm.prank(w);
        try s.requestUnbond(amount) {
            if (hasLeft[w]) {
                owedBack[w] += amount;
                leftUntil[w] = s.epoch() + s.unbondEpochs();
            }
        } catch {} // the target may move up as the request folds it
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

    /// A wallet leaves (R6.14): every entry it listed leaves the live set and its whole bond starts unbonding.
    function leave(uint256 who) external {
        address w = wallets[who % 6];
        (uint256 f,,,, uint256 u,,) = s.bondOf(w);
        vm.prank(w);
        try s.leave() {
            leavings += 1;
            (uint256 f2,,,, uint256 u2, uint64 at,) = s.bondOf(w);
            if (f2 != 0 || u2 != f + u || at != s.epoch() + s.unbondEpochs()) leftPaidWrong = true;
            for (uint256 i; i < 3; ++i) {
                (address c,,, bool live) = s.entry(entries[i]);
                if (c == w && live) leftPaidWrong = true;
            }
            (hasLeft[w], owedBack[w], leftUntil[w]) = (true, u2, at);
        } catch {}
    }

    /// A contributor lists its entry again, after leaving or delisting: a new join, at the price then.
    function relist(uint256 who) external {
        uint256 i = who % 3;
        (,,, bool live) = s.entry(entries[i]);
        if (live) return;
        vm.prank(wallets[i]);
        s.listEntry(entries[i], domains[i], "a route");
        rejoins += 1;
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

    /// Epochs pass with nobody claiming: prices fall, φ ages, vesting and unbonding mature.
    function quiet(uint256 epochs) external {
        vm.warp(block.timestamp + bound(epochs, 1, 20) * EPOCH);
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

    function bonded() external view returns (uint256 sum) {
        for (uint256 i; i < 6; ++i) {
            (uint256 f,,,, uint256 unbonding,,) = s.bondOf(wallets[i]);
            sum += f + unbonding;
        }
    }

    function owedUsdc() external view returns (uint256 sum) {
        sum = s.burnBuffer();
        for (uint256 i; i < 3; ++i) {
            (uint256 balance,,) = s.account(newcomers[i]);
            sum += balance + s.creditOf(newcomers[i]);
        }
        sum += _earnedAndEscrowed();
    }

    function creditLeft() external view returns (uint256 sum) {
        for (uint256 i; i < 3; ++i) {
            sum += s.creditOf(newcomers[i]);
        }
    }

    /// The USDC the sponsors hold: none ever comes back to them, since each faucets exactly what it grants.
    function sponsorsHold() external view returns (uint256) {
        return usdc.balanceOf(sponsor) + usdc.balanceOf(sponsor2);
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
        s = new LeanSettlement(usdc, unb, 1 days, 2 ether, 10 ether, 30, makeAddr("inv-platform"), pool, TestZone.anchors(), 14, IIdentityRegistry(address(0)));
        h = new SettlementHandler(s, unb, usdc, pool);
        unb.transferOwnership(address(h));
        usdc.transferOwnership(address(h));
        h.open();
        targetContract(address(h));
        bytes4[] memory acts = new bytes4[](20);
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
        acts[13] = h.grantCredit.selector;
        acts[14] = h.creditClaim.selector;
        acts[15] = h.leave.selector;
        acts[16] = h.relist.selector;
        acts[17] = h.creditClaim.selector;
        acts[18] = h.burnBatch.selector;
        acts[19] = h.claim.selector; // a third: every run has to carry a payer past the free-failure cap
        targetSelector(FuzzSelector(address(h), acts));
    }

    /// settlement-unb-covers-every-bond: the contract holds at least every wallet's filled bond and its unbonding.
    function invariant_settlementUnbCoversEveryBond() public view {
        assertGe(unb.balanceOf(address(s)), h.bonded());
    }

    /// settlement-usdc-equals-its-liabilities: the contract's USDC is exactly its deposits, fee credit, escrow, vesting
    /// and burn buffer. A withheld share leaves for the pool as it buys the bond, and the buffer leaves only as a batch
    /// buys UNB to burn or repays the batch's caller, so nothing is left over. (Only a transfer nobody asked for, which
    /// no call makes, could leave it above.)
    function invariant_settlementUsdcEqualsItsLiabilities() public view {
        assertEq(usdc.balanceOf(address(s)), h.owedUsdc());
    }

    /// credit-pays-nobody (R3.35, R9.22): every unit of fee credit granted is still a payer's credit or was spent on a
    /// credit line, and every unit spent went to the platform, none back to whoever granted it, the payer itself
    /// included; a credit line paid no contributor, site, server or burn, and touched no deposit; a paid line touched no
    /// credit; no withdrawal moved any.
    function invariant_creditPaysNobodyAndGoesToThePlatform() public view {
        assertEq(h.creditGranted(), h.creditLeft() + h.creditSpent());
        assertEq(h.creditToPlatform(), h.creditSpent());
        assertEq(h.sponsorsHold(), 0);
        assertFalse(h.creditMisspent());
        assertFalse(h.creditPaidSomeone());
        assertFalse(h.withdrawalTookCredit());
    }

    /// R6.14: a wallet that leaves gets back exactly the bond it had filled plus what it had unbonding (and what it asked
    /// to unbond since), `unbondEpochs` after, and never more; its entries are out of the live set when it leaves.
    function invariant_aWalletThatLeavesGetsBackExactlyWhatItHeld() public view {
        assertFalse(h.leftPaidWrong());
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

    /// free-failures-are-never-charged: a failed line is charged only past ρ·max(n, N) over the window, and every one
    /// past it can be.
    function invariant_freeFailuresAreNeverCharged() public view {
        assertFalse(h.freeFailureCharged());
        assertFalse(h.capMismatch());
    }

    /// the-burn-batches-once-an-epoch-within-its-cap (R4.6): a batch swaps at most 0.5% of the pool's USDC reserve,
    /// never twice in one epoch, and one that can't swap moves nothing.
    function invariant_theBurnBatchesOnceAnEpochWithinItsCap() public view {
        assertFalse(h.batchOverCap());
        assertFalse(h.batchTwiceInAnEpoch());
        assertFalse(h.failedBatchMoved());
    }

    function afterInvariant() external view {
        // The run did what it is for: claims were made, and some of them swapped withheld USDC into a bond.
        assertGt(h.claims(), 0);
        assertGt(h.withheldClaims(), 0);
        // And lines named the seeder that holds nothing, and the payer or its agent naming themselves.
        assertGt(h.seeded(), 0);
        assertGt(h.selfNamed(), 0);
        // And credit lines were claimed, and wallets left.
        assertGt(h.creditClaims(), 0);
        assertGt(h.leavings(), 0);
        // And failed lines were charged past the cap, and refused within it.
        assertGt(h.failedCharged(), 0);
        assertGt(h.freeRefused(), 0);
        // And the burn buffer was swapped and burned.
        assertGt(h.burnBatches(), 0);
    }
}

/// Every invariant again, on a USDC of 6 decimals (Arc's own, as an ERC-20) beside UNB's 18.
contract SettlementInvariantsSixDecimals is SettlementInvariants {
    function _usdcDecimals() internal pure override returns (uint8) {
        return 6;
    }
}
