// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {LeanStack} from "../utils/LeanStack.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {Merkle} from "../utils/Merkle.sol";
import {TestZone} from "./fixtures/TestZone.sol";
import {IIdentityRegistry, Listings} from "../../src/lean/Listings.sol";
import {CoinFetch} from "../../src/coins/CoinFetch.sol";

/// Drives Settlement, the coin contracts its claims call and its pool the ways the network does: payers deposit and
/// withdraw, agents' lines are claimed from the deposit and split 65 / 30 / 5 (the route's share to `CoinFetch`, which
/// owes it to the entry's credited contributor while the entry has no coin, `coin.split`; the site's to its domain's
/// escrow; the rest to the burn buffer), contributors withdraw what the fetch owes them, delist and list again, a
/// verifier with no entry pays for lines and claims them itself, claims past a voucher or a deposit are tried and
/// refused, spent lines are tried again, quiet epochs pass, anyone runs the burn batch, and third parties trade and
/// provide liquidity in the pool between all of it.
contract SettlementHandler is Test {
    uint64 constant EPOCH = 1 days;
    uint256 constant AGENT_PK = 0xA11CE;

    LeanSettlement public s;
    UNB public unb;
    USDC public usdc;
    UnbPool public pool;
    CoinFetch public fetch;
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
    /// Every wallet a line names: three contributors, each credited with one entry, two holders, and a seeder, nodes
    /// that serve lines and list nothing.
    address[6] public wallets;
    /// Each route's entry: its content's id, credited from the contributor's signed listing (`Listings.entryIdOf`).
    bytes32[3] public ids;
    string[3] public domains = ["a.example", "b.example", "c.example"];
    /// The routes the entries are listed for: each contributor's signed listing of its route credits it the entry.
    string[3] public routeIds = ["inv-route-0", "inv-route-1", "inv-route-2"];
    /// The contributors' owner keys. Their listings list one unit, and their fee is one USDC.
    uint256[3] internal _contribPks;

    /// The next unused line index under the current epoch's vouchers.
    mapping(uint64 => uint256) private _nextIndex;
    uint256 public claims;
    /// Lines whose named servers included the payer or its agent key.
    uint256 public selfNamed;
    /// Delistings and relistings of the entries.
    uint256 public delistings;
    uint256 public rejoins;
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
    /// A verifier with no entry: a deposit and a key of its own, checking routes by paying for lines its routes'
    /// contributors serve and claiming them itself (`coin.check`).
    address public verifier = makeAddr("inv-verifier");
    uint256 constant VERIFIER_PK = 0xBEEF;
    address public verifierKey;
    uint256 public checks;
    /// The split of every charged line, as the handler reckons it: by contributor, the route's share of the lines on
    /// its entry (`⌊0.65·p⌋` each); by entry, the site's share (`⌊0.30·p⌋`); and the burn's, the rest. And what each
    /// contributor withdrew from the fetch, and what the burn batches took out of the buffer.
    mapping(address => uint256) public routeOf;
    uint256[3] public siteOf;
    uint256 public burnOwed;
    uint256 public burnSpent;
    mapping(address => uint256) public fetchWithdrawnOf;
    uint256 public fetchWithdrawals;
    /// A withdrawal from the fetch that paid other than what it owed, or left some owed.
    bool public fetchPaidWrong;
    /// Spent lines tried again under the voucher that spent them, and whether one ever went through.
    uint256 public respends;
    bool public spentPaidTwice;
    /// Claims tried for more than their voucher signed or their payer's deposit holds, and whether one ever went through
    /// or was refused for another reason.
    uint256 public overreaches;
    bool public overreached;

    constructor(LeanSettlement s_, UNB unb_, USDC usdc_, UnbPool pool_, CoinFetch fetch_) {
        (s, unb, usdc, pool, fetch) = (s_, unb_, usdc_, pool_, fetch_);
        ONE = 10 ** usdc_.decimals();
        agent = vm.addr(AGENT_PK);
        verifierKey = vm.addr(VERIFIER_PK);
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

    function _approveAll(address a) private {
        vm.startPrank(a);
        usdc.approve(address(s), type(uint256).max);
        usdc.approve(address(pool), type(uint256).max);
        unb.approve(address(pool), type(uint256).max);
        vm.stopPrank();
    }

    /// Called once by the test: lists the three entries, and gives the payers and the verifier deposits and keys.
    function open() external {
        for (uint256 i; i < 3; ++i) {
            ids[i] = keccak256(bytes(string.concat("unbrowse/content/", routeIds[i])));
            vm.prank(wallets[i]);
            s.setFee(ONE);
            _show(i);
        }
        usdc.faucet(verifier, 10_000 * ONE);
        vm.startPrank(verifier);
        s.deposit(10_000 * ONE);
        s.authorizeAgent(verifierKey, type(uint128).max, 0);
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
            p,
            a,
            e,
            s.claimedOf(p, a, e) + total,
            uint64(lines),
            uint64(lines - _signedFailed[p][e]),
            Merkle.root(leaves)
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

    /// Adds a charged line's split to the books the invariants read: `⌊0.65·p⌋` to its contributor's route share,
    /// `⌊0.30·p⌋` to its site's escrow, and the rest to the burn.
    function _split(LeanSettlement.Line memory l) private {
        uint256 i = l.entryId == ids[0] ? 0 : l.entryId == ids[1] ? 1 : 2;
        uint256 site = l.amount * 30 / 100;
        uint256 route = l.amount * 65 / 100;
        routeOf[wallets[i]] += route;
        siteOf[i] += site;
        burnOwed += l.amount - site - route;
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
            for (uint256 i; i < k; ++i) {
                if (take[i]) _split(x.ls[i]);
            }
            claimed = true;
            _respend(x, take);
        }
        if (spare == type(uint256).max) return (claimed, paid);
        bool[] memory one = new bool[](k);
        one[spare] = true;
        // Within the count; past the floor's five it is free only while its value is covered by paid use.
        uint256 amt = x.ls[spare].amount;
        (uint256 freed, uint256 fv, uint256 pv) = _modelValue(e);
        bool pastFloor = freed * 10_000 >= 2500 * 20;
        bool valueCharges = pastFloor && (fv + amt) * 10_000 > 500 * pv; // 5% (decide.fail-value-five)
        uint256 was = s.claimedOf(payer, x.v.agent, e);
        this.claimFor(x.v, x.sig, x.ls, x.leaves, one, 1);
        bool chargedNow = s.claimedOf(payer, x.v.agent, e) != was;
        if (chargedNow) _split(x.ls[spare]);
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

    /// Claims the first line `take` marks again, under the voucher that just spent it: it must be refused as spent, and
    /// draw and pay nothing.
    function _respend(Signed memory x, bool[] memory take) private {
        bool[] memory one = new bool[](take.length);
        for (uint256 i; i < take.length; ++i) {
            if (take[i]) {
                one[i] = true;
                break;
            }
        }
        (uint256 balance,,) = s.account(payer);
        uint256 claimed = s.claimedOf(payer, x.v.agent, x.v.epoch);
        try this.claimFor(x.v, x.sig, x.ls, x.leaves, one, 1) {
            spentPaidTwice = true;
        } catch (bytes memory why) {
            if (bytes4(why) == LeanSettlement.LineSpent.selector) respends += 1;
        }
        (uint256 after_,,) = s.account(payer);
        if (after_ != balance || s.claimedOf(payer, x.v.agent, x.v.epoch) != claimed) spentPaidTwice = true;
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
        (bool claimed, uint256 paid) = _claimPastTheCap(e, x);
        if (!claimed) return;
        claims += 1;
        (uint256 after_,,) = s.account(payer);
        if (after_ != balance - paid) paidWrong = true;
    }

    /// Claims `n` lines in one batch under a fresh running voucher: each on a random entry, of a random amount, served
    /// by a random set of servers: the holders, the seeder, and the payer or its agent naming themselves. Lines the
    /// deposit can't cover are left out.
    function claim(uint256 seed, uint256 n) external {
        n = bound(n, 1, 8);
        uint64 e = s.epoch();
        // A paying node keeps its deposit up, so claims go on all run long.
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
            }
            // About a third fail: free within the payer's cap, charged in full past it (R4.20, R4.22).
            ls[k++] = LeanSettlement.Line(_nextIndex[e]++, ids[r % 3], amount, (r >> 64) % 3 != 0, hs, 0);
            total += amount;
        }
        if (k == 0) return;
        assembly ("memory-safe") {
            mstore(ls, k)
        }
        Signed memory x;
        x.ls = ls;
        (x.v, x.sig, x.leaves) = _voucherOver(payer, AGENT_PK, e, ls, total);
        (bool claimed, uint256 paid) = _claimPastTheCap(e, x);
        if (!claimed) return;
        claims += 1;
        (uint256 after_,,) = s.account(payer);
        if (after_ != balance - paid) paidWrong = true;
    }

    /// A claim for more than its voucher signed (the main payer's key signs a cumulative one unit short of its line),
    /// or for more than its payer's deposit holds (a newcomer's key signs a line past its deposit), is refused whole
    /// (`OverCumulative`, `InsufficientDeposit`): nothing is drawn, paid or spent.
    function overreach(uint256 seed, bool pastDeposit) external {
        uint64 e = s.epoch();
        uint256 w = 1 + seed % 2;
        (address p, uint256 pk) = pastDeposit ? (newcomers[w], newcomerPks[w]) : (payer, AGENT_PK);
        (uint256 balance,,) = s.account(p);
        uint256 amount = pastDeposit ? balance + 1 + seed % ONE : bound(seed, 2, 50 * ONE);
        if (amount > balance && !pastDeposit) return;
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(_nextIndex[e]++, ids[seed % 3], amount, true, new address[](0), 0);
        (LeanSettlement.Voucher memory v, bytes memory sig, bytes32[] memory leaves) =
            _voucherOver(p, pk, e, ls, pastDeposit ? amount : amount - 1);
        bool[] memory take = new bool[](1);
        take[0] = true;
        uint256 claimed = s.claimedOf(p, v.agent, e);
        uint256 escrowed = escrowedUsdc();
        (uint256 owed, uint256 buffer) = (fetch.accounted(), s.burnBuffer());
        bytes4 want = pastDeposit ? LeanSettlement.InsufficientDeposit.selector : LeanSettlement.OverCumulative.selector;
        try this.claimFor(v, sig, ls, leaves, take, 1) {
            overreached = true;
        } catch (bytes memory why) {
            if (bytes4(why) != want) overreached = true;
            overreaches += 1;
        }
        (uint256 after_,,) = s.account(p);
        if (
            after_ != balance || s.claimedOf(p, v.agent, e) != claimed || escrowedUsdc() != escrowed
                || fetch.accounted() != owed || s.burnBuffer() != buffer
        ) overreached = true;
    }

    /// A contributor takes its entry out of the live set (R2.16). Lines already signed for it stay claimable, and the
    /// run goes on claiming them.
    function delist(uint256 who) external {
        uint256 i = who % 3;
        (,,, bool live) = s.entry(ids[i]);
        if (!live) return;
        vm.prank(wallets[i]);
        s.delistEntry(ids[i]);
        delistings += 1;
    }

    /// A contributor lists its entry again, after delisting it: a new join, paying nothing.
    function relist(uint256 who) external {
        uint256 i = who % 3;
        (,,, bool live) = s.entry(ids[i]);
        if (live) return;
        vm.prank(wallets[i]);
        s.relistEntry(ids[i]);
        rejoins += 1;
    }

    /// A contributor withdraws what the fetch owes it: the route's share of every line claimed on its entry, which has
    /// no coin (`coin.split`). It is paid exactly what was owed, and owed nothing after.
    function withdrawOwed(uint256 who) external {
        address w = wallets[who % 3];
        uint256 owed = fetch.owedOf(w);
        if (owed == 0) return;
        uint256 held = usdc.balanceOf(w);
        vm.prank(w);
        uint256 got = fetch.withdraw();
        fetchWithdrawals += 1;
        fetchWithdrawnOf[w] += got;
        if (got != owed || usdc.balanceOf(w) - held != owed || fetch.owedOf(w) != 0) fetchPaidWrong = true;
    }

    /// The verifier pays for one line on a route, served by the route's own contributor, and claims it itself: its check
    /// (`coin.check`, noted by `CoinStakes.noteLine`; there is no court, `fraud.none`).
    function verify(uint256 route, uint256 amount) external {
        uint64 e = s.epoch();
        amount = bound(amount, 1, 5 * ONE);
        (uint256 balance,,) = s.account(verifier);
        if (balance < amount) return;
        uint256 i = route % 3;
        address[] memory hs = new address[](1);
        hs[0] = wallets[i];
        LeanSettlement.Line memory l = LeanSettlement.Line(1_000_000 + _nextIndex[e]++, ids[i], amount, true, hs, 0);
        (LeanSettlement.Voucher memory v, bytes memory sig) = _voucher(e, l);
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        bytes[] memory sigs = new bytes[](1);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        (vs[0], sigs[0], ls[0]) = (v, sig, l);
        s.claimBatch(vs, sigs, ls, new bytes32[][](1));
        checks += 1;
        _split(l);
        (uint256 after_,,) = s.account(verifier);
        if (after_ != balance - amount) paidWrong = true;
    }

    /// One line alone under its voucher (its leaf is the root).
    function _voucher(uint64 e, LeanSettlement.Line memory l)
        private
        view
        returns (LeanSettlement.Voucher memory v, bytes memory sig)
    {
        address a = verifierKey;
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

    /// Anyone runs the burn batch, at a base fee up to five times Arc's floor: at most once an epoch, at most 0.5% of the
    /// pool's USDC.
    function burnBatch(uint256 baseFee) external {
        vm.fee(bound(baseFee, 0, 100 gwei));
        uint256 buffer = s.burnBuffer();
        uint256 cap = pool.reserveUsdc() * 50 / 10_000;
        uint256 poolUsdc = pool.reserveUsdc();
        bool due = s.nextBurnEpoch() <= s.epoch();
        try s.burnBatch() returns (uint256 usdcIn, uint256, uint256 reimbursed) {
            if (!due) batchTwiceInAnEpoch = true;
            burnBatches += 1;
            burnSpent += usdcIn + reimbursed;
            if (pool.reserveUsdc() - poolUsdc > cap) batchOverCap = true;
        } catch {
            if (s.burnBuffer() != buffer || pool.reserveUsdc() != poolUsdc) failedBatchMoved = true;
        }
        vm.fee(0);
    }

    /// Epochs pass with nobody claiming: claim windows close, withdrawals mature, the burn batch comes due again. At
    /// most five at a time.
    function quiet(uint256 epochs) external {
        vm.roll(vm.getBlockNumber() + bound(epochs, 1, 5) * EPOCH);
    }

    /// A third party trades the pool either way, moving the price the next burn batch swaps at.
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
    /// block's burn batch swaps at the moved price.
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

    // ─────────────────────────────────────────── what the contracts owe

    /// The USDC Settlement owes: every payer's deposit, the sites' escrow, the burn buffer and the route shares waiting
    /// to be sent on.
    function owedUsdc() external view returns (uint256 sum) {
        sum = s.burnBuffer() + s.heldRoute() + escrowedUsdc();
        for (uint256 i; i < 3; ++i) {
            (uint256 balance,,) = s.account(newcomers[i]);
            sum += balance;
        }
        (uint256 vb,,) = s.account(verifier);
        sum += vb;
    }

    /// The three sites' escrow.
    function escrowedUsdc() public view returns (uint256 sum) {
        for (uint256 i; i < 3; ++i) {
            sum += s.escrow(_site(i));
        }
    }

    /// Entry `i`'s site, as its listing named it.
    function _site(uint256 i) private view returns (bytes32 domainHash) {
        (, domainHash,,) = s.entry(ids[i]);
    }

    /// The route shares of contributor `i`'s entry waiting in Settlement, over both payers that claim.
    function heldFor(uint256 i) public view returns (uint256) {
        return s.routeHeld(keccak256(abi.encode(ids[i], payer))) + s.routeHeld(keccak256(abi.encode(ids[i], verifier)));
    }

    /// Whether some line's split landed other than 65 / 30 / the rest: a contributor's route share is other than what
    /// the fetch owes it, it withdrew and waits in Settlement for it; a site's escrow other than its shares; or the burn
    /// buffer and what the batches spent other than the burn's shares.
    function splitWrong() external view returns (bool) {
        for (uint256 i; i < 3; ++i) {
            address w = wallets[i];
            if (fetch.owedOf(w) + fetchWithdrawnOf[w] + heldFor(i) != routeOf[w]) return true;
            if (s.escrow(_site(i)) != siteOf[i]) return true;
        }
        return s.burnBuffer() + burnSpent != burnOwed;
    }

    /// The route shares owed to the three contributors, all told.
    function routeOwed() external view returns (uint256 sum) {
        for (uint256 i; i < 3; ++i) {
            sum += routeOf[wallets[i]];
        }
    }

    /// What the fetch owes the contributors.
    function fetchOwed() external view returns (uint256 sum) {
        for (uint256 i; i < 3; ++i) {
            sum += fetch.owedOf(wallets[i]);
        }
    }

    /// The USDC every wallet of the run holds, the handler (which runs the burn batch and is repaid for it) included.
    function walletsUsdc() external view returns (uint256 sum) {
        sum = usdc.balanceOf(address(this)) + usdc.balanceOf(trader) + usdc.balanceOf(lp) + usdc.balanceOf(verifier);
        for (uint256 i; i < 3; ++i) {
            sum += usdc.balanceOf(newcomers[i]);
        }
        for (uint256 i; i < 6; ++i) {
            sum += usdc.balanceOf(wallets[i]);
        }
    }

    /// Whether the controller sets are other than the run's keys made them: each payer whose key signed a claimed
    /// voucher one set with that key and linked to it, the payer and the verifier apart, and every wallet that signed no
    /// claimed voucher its own controller (a grant alone links nobody, R1.3).
    function controllersWrong() external view returns (bool) {
        address pa = s.controllerOf(payer);
        address va = s.controllerOf(verifier);
        if (claims != 0 && (s.controllerOf(agent) != pa || !s.linked(payer, agent))) return true;
        if (checks != 0 && (s.controllerOf(verifierKey) != va || !s.linked(verifier, verifierKey))) return true;
        if (pa == va) return true;
        for (uint256 i = 1; i < 3; ++i) {
            address key = vm.addr(newcomerPks[i]);
            if (s.controllerOf(newcomers[i]) != newcomers[i] || s.controllerOf(key) != key) return true;
            if (s.linked(newcomers[i], key)) return true;
        }
        for (uint256 i; i < 6; ++i) {
            if (s.controllerOf(wallets[i]) != wallets[i]) return true;
        }
        return false;
    }
}

contract SettlementInvariants is LeanStack {
    /// The test USDC's decimals; `SettlementInvariantsSixDecimals` runs every invariant on Arc's 6.
    function _usdcDecimals() internal pure virtual returns (uint8) {
        return 18;
    }

    UNB unb;
    USDC usdc;
    UnbPool pool;
    LeanSettlement s;
    Domains dm;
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
        (s, dm) = _deployLean(usdc, unb, pool, 1 days, TestZone.anchors(), 14, IIdentityRegistry(address(0)));
        h = new SettlementHandler(s, unb, usdc, pool, coinFetch);
        unb.transferOwnership(address(h));
        usdc.transferOwnership(address(h));
        h.open();
        targetContract(address(h));
        bytes4[] memory acts = new bytes4[](18);
        acts[0] = h.deposit.selector;
        acts[1] = h.requestWithdraw.selector;
        acts[2] = h.withdraw.selector;
        acts[3] = h.claim.selector;
        acts[4] = h.claim.selector; // claims are what this is about: weight them double
        acts[5] = h.withdrawOwed.selector;
        acts[6] = h.withdrawOwed.selector;
        acts[7] = h.quiet.selector;
        acts[8] = h.trade.selector;
        acts[9] = h.addLiquidity.selector;
        acts[10] = h.removeLiquidity.selector;
        acts[11] = h.delist.selector;
        acts[12] = h.relist.selector;
        acts[13] = h.burnBatch.selector;
        acts[14] = h.verify.selector;
        acts[15] = h.verify.selector;
        acts[16] = h.failBurst.selector;
        acts[17] = h.overreach.selector;
        targetSelector(FuzzSelector(address(h), acts));
    }

    /// settlement-holds-no-unb: there is no bond to hold, so Settlement holds no UNB at all; every unit the burn batch
    /// buys it destroys in the same call (R4.6).
    function invariant_settlementHoldsNoUnb() public view {
        assertEq(unb.balanceOf(address(s)), 0);
    }

    /// settlement-usdc-equals-its-liabilities: the contract's USDC is exactly its deposits, escrow, burn buffer and the
    /// route shares waiting to be sent on (`heldRoute`). The route share leaves for `CoinFetch` within its claim, and
    /// the burn buffer leaves only as a batch buys UNB to burn or repays the batch's caller, so nothing is left over.
    /// (Only a transfer nobody asked for, which no call makes, could leave it above.)
    function invariant_settlementUsdcEqualsItsLiabilities() public view {
        assertEq(usdc.balanceOf(address(s)), h.owedUsdc(), "Settlement holds exactly the USDC it owes");
    }

    /// Route shares waiting in Settlement are exactly every entry and payer's `routeHeld`, never paid out and never
    /// lost.
    function invariant_heldRouteIsEveryPairsHeld() public view {
        assertEq(s.heldRoute(), h.heldFor(0) + h.heldFor(1) + h.heldFor(2));
    }

    /// A claim draws on its payer's deposit exactly the lines' total.
    function invariant_aClaimDrawsExactlyItsLinesFromTheDeposit() public view {
        assertFalse(h.paidWrong());
    }

    /// The pool's reserves are its balances: nothing Settlement or the fetch does leaves it owed or owing.
    function invariant_poolReservesAreItsBalances() public view {
        assertEq(pool.reserveUsdc(), usdc.balanceOf(address(pool)));
        assertEq(pool.reserveUnb(), unb.balanceOf(address(pool)));
    }

    /// Neither Settlement nor the fetch leaves the pool an allowance to draw on later, nor the fetch the stakes one.
    function invariant_settlementLeavesThePoolNoAllowance() public view {
        assertEq(usdc.allowance(address(s), address(pool)), 0);
        assertEq(usdc.allowance(address(coinFetch), address(pool)), 0);
        assertEq(usdc.allowance(address(coinFetch), address(coinStakes)), 0);
    }

    /// the-route-share-is-withdrawn-exactly (`coin.split`): a contributor's withdrawal from the fetch pays exactly what
    /// it was owed, and leaves it owed nothing.
    function invariant_theRouteShareIsWithdrawnExactly() public view {
        assertFalse(h.fetchPaidWrong());
    }

    /// the-burn-batches-once-an-epoch-within-its-cap (R4.6): a batch swaps at most 0.5% of the pool's USDC reserve,
    /// never twice in one epoch, and one that can't swap moves nothing.
    function invariant_theBurnBatchesOnceAnEpochWithinItsCap() public view {
        assertFalse(h.batchOverCap());
        assertFalse(h.batchTwiceInAnEpoch());
        assertFalse(h.failedBatchMoved());
    }

    /// free-failures-are-never-charged (R4.20 to R4.25): a failed line is charged only past ρ·max(n, N) over the window,
    /// and every one past it can be.
    function invariant_freeFailuresAreNeverCharged() public view {
        assertFalse(h.capMismatch());
        assertFalse(h.freeFailureCharged());
    }

    /// every-line-splits-65-30-and-the-rest (R4.1, R4.2): over the run, each contributor's route share (what the fetch
    /// owes it, what it withdrew, and what waits in Settlement for it) is the sum of `⌊0.65·p⌋` over the charged lines on
    /// its entry, each site's escrow the sum of `⌊0.30·p⌋`, and the burn buffer with what the batches spent the rest.
    function invariant_everyLineSplits65To30AndTheRest() public view {
        assertFalse(h.splitWrong());
    }

    /// the-fetch-holds-exactly-what-it-owes: with no coin launched, every unit of route share the fetch holds is owed to
    /// a contributor, and it holds no more; the stakes hold none.
    function invariant_theFetchHoldsExactlyWhatItOwes() public view {
        assertEq(usdc.balanceOf(address(coinFetch)), coinFetch.accounted());
        assertEq(coinFetch.accounted(), h.fetchOwed());
        assertEq(usdc.balanceOf(address(coinStakes)), 0);
    }

    /// conservation-across-the-deployment: every USDC unit of the run is held by Settlement, a coin contract, Domains,
    /// the pool or a wallet of the run. A route share that left Settlement for anywhere else would break it.
    function invariant_theDeploymentHoldsEveryUsdc() public view {
        uint256 sum = usdc.balanceOf(address(s)) + usdc.balanceOf(address(coinFetch))
            + usdc.balanceOf(address(coinStakes)) + usdc.balanceOf(address(coinBounties))
            + usdc.balanceOf(address(coins)) + usdc.balanceOf(address(dm)) + usdc.balanceOf(address(pool))
            + usdc.balanceOf(address(this)) + h.walletsUsdc();
        assertEq(sum, usdc.totalSupply());
    }

    /// spent-lines-never-pay-twice: a line claimed again under the voucher that spent it is refused (`LineSpent`), and
    /// draws and pays nothing.
    function invariant_aSpentLineNeverPaysTwice() public view {
        assertFalse(h.spentPaidTwice());
    }

    /// no-claim-pays-past-its-voucher-or-deposit (R3.13): a claim for more than its voucher's cumulative or its payer's
    /// deposit is refused whole, and moves nothing.
    function invariant_noClaimPaysPastItsVoucherOrDeposit() public view {
        assertFalse(h.overreached());
    }

    /// controller-sets (R1.3): a payer and the key that signed its claimed vouchers are one controller and linked; two
    /// payers no key joins stay apart; a wallet that signed for nobody is its own.
    function invariant_eachPayerIsOneControllerWithItsKey() public view {
        assertFalse(h.controllersWrong());
    }

    function afterInvariant() external view {
        // The run did what it is for: claims were made, their route shares reached the fetch, owed to the entries'
        // contributors, and contributors withdrew them.
        assertGt(h.claims(), 0, "claims");
        assertGt(h.routeOwed(), 0, "route shares owed");
        assertGt(h.fetchWithdrawals(), 0, "withdrawals from the fetch");
        // And lines named the payer or its agent key as their server.
        assertGt(h.selfNamed(), 0, "self-named");
        // And entries were delisted.
        assertGt(h.delistings(), 0, "delistings");
        // And the burn buffer was swapped and burned.
        assertGt(h.burnBatches(), 0, "burn batches");
        // And the verifier checked routes.
        assertGt(h.checks(), 0, "checks");
        // And failed lines were charged past the cap, and paid nothing within it.
        assertGt(h.failedCharged(), 0, "failures charged past the cap");
        assertGt(h.freeUnpaid(), 0, "free failures paid nothing");
        // And spent lines were tried again, and claims past a voucher or a deposit were tried.
        assertGt(h.respends(), 0, "spent lines tried again");
        assertGt(h.overreaches(), 0, "claims past the voucher or the deposit");
    }
}

/// Every invariant again, on a USDC of 6 decimals (Arc's own, as an ERC-20) beside UNB's 18.
contract SettlementInvariantsSixDecimals is SettlementInvariants {
    function _usdcDecimals() internal pure override returns (uint8) {
        return 6;
    }
}
