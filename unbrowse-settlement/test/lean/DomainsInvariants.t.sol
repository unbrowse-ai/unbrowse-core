// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {LeanStack} from "../utils/LeanStack.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {FixedDNSSEC} from "../../src/lean/dnssec/FixedDNSSEC.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {CoinFetch} from "../../src/coins/CoinFetch.sol";
import {TestZone} from "./fixtures/TestZone.sol";
import {IIdentityRegistry, Listings} from "../../src/lean/Listings.sol";

/// Drives domain proofs the ways the network does (R4.14, R4.15): lines on two domains' routes are claimed, so their
/// escrow accrues or their site share is paid; anyone asks for a domain by HTTP witnesses, who answer honestly or not,
/// some not at all; anyone pays for re-checks; DNSSEC proofs arrive, naming one wallet or another; escrow is released;
/// witnesses lock more UNB, ask some back and withdraw it after the wait, pledge again and leave; and time passes
/// between it all.
///
/// A witness's pledge is UNB it locked in Domains (`open.witness-backing`, option (a)); the run exercises what Domains
/// does with it: the draw weighted as the list stood at the request, answer deposits taken from the lock, the unlock
/// wait, and USDC request deposits and fees (spec §85 item 6).
contract DomainsHandler is Test {
    uint64 constant EPOCH = 1 days;
    uint256 constant AGENT_PK = 0xA11CE;
    uint256 constant CONTRIB_PK = 0xC0;

    LeanSettlement public s;
    Domains public dm;
    UNB public unb;
    USDC public usdc;
    CoinFetch public fetch;

    address public payer = makeAddr("dom-payer");
    address public agent;
    address public contributor;
    address public requester = makeAddr("dom-requester");
    address public challenger = makeAddr("dom-challenger");
    /// The two wallets a domain may be asked for, or proven to.
    address[2] public owners = [makeAddr("dom-owner-0"), makeAddr("dom-owner-1")];
    string[2] public names = ["shop.example", "news.example"];
    bytes32[2] public entries;
    address[12] public witnesses;

    uint256 private _index;
    uint32 private _inception = 1;
    /// What each domain's escrow should hold: every site share claimed while it had no payee, less what was released.
    mapping(bytes32 => uint256) public escrowModel;
    /// A release to an HTTP-bound wallet that left the escrow other than the backlog, or touched it.
    bool public backlogMoved;
    /// The UNB deposits of rounds still open, which Domains holds.
    uint256 public openDeposits;
    /// The USDC deposits of rounds still open, which Domains holds.
    uint256 public openUsdc;
    /// The witness pledge at the start (R4.15 item 2).
    uint256 constant PLEDGE = 10 ether;
    /// What each witness locks at the start: its pledge and ten answer deposits more.
    uint256 constant LOCK = 20 ether;
    /// The route share of every line claimed: with no coin launched, CoinFetch owes it to the credited contributor.
    uint256 public routeModel;
    uint256 public binds;
    uint256 public overturns;
    uint256 public dnssecProofs;
    uint256 public releases;
    uint256 public unlockRequests;
    uint256 public withdrawals;

    constructor(LeanSettlement s_, UNB unb_, USDC usdc_, CoinFetch fetch_) {
        (s, unb, usdc, fetch) = (s_, unb_, usdc_, fetch_);
        dm = s_.domains();
        agent = vm.addr(AGENT_PK);
        contributor = vm.addr(CONTRIB_PK);
    }

    function _signed(uint256 pk, bytes32 d) private pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 sg) = vm.sign(pk, d);
        return abi.encodePacked(r, sg, v);
    }

    /// `pk`'s wallet lists `route` for `site`, as every entry is listed: a signed listing under a posted root, shown.
    function _list(uint256 pk, string memory route, string memory site) private returns (bytes32 id) {
        Listings L = s.listings();
        Listings.Listing memory l = Listings.Listing(
            route, site, route, vm.toLowercase(vm.toString(vm.addr(pk))), 1, "", keccak256("terms")
        );
        bytes32 d = L.digest(l);
        bytes32 leaf = L.leafOf(d);
        s.postRoot(leaf);
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = Listings.Shown(l, _signed(pk, d), leaf, 0, new bytes32[](0));
        L.show(shown);
        id = L.entryIdOf(route);
    }

    /// Called once by the test: the payer's deposit and key, the contributor's entry on each domain, and twelve
    /// witnesses, each with its pledge locked and enlisted: enough that a re-check finds five fresh ones.
    function open() external {
        usdc.faucet(payer, 1_000_000e6);
        vm.startPrank(payer);
        usdc.approve(address(s), type(uint256).max);
        s.deposit(1_000_000e6);
        s.authorizeAgent(agent, type(uint128).max, 0);
        vm.stopPrank();
        for (uint256 i; i < 2; ++i) {
            entries[i] = _list(CONTRIB_PK, string.concat("dom-route-", vm.toString(i)), names[i]);
        }
        vm.prank(contributor);
        s.setFee(1e6);
        for (uint256 i; i < 12; ++i) {
            address w = vm.addr(0x1000 + i);
            witnesses[i] = w;
            // Its lock: UNB of its own locked in Domains, its pledge and its answer deposits.
            unb.faucet(w, LOCK);
            vm.startPrank(w);
            unb.approve(address(dm), type(uint256).max);
            dm.lock(LOCK);
            dm.enlist(PLEDGE);
            vm.stopPrank();
        }
        _fund(requester);
        _fund(challenger);
    }

    function _fund(address who) private {
        unb.faucet(who, 1_000_000 ether);
        usdc.faucet(who, 1_000_000e6);
        vm.startPrank(who);
        unb.approve(address(dm), type(uint256).max);
        usdc.approve(address(dm), type(uint256).max);
        vm.stopPrank();
    }

    /// Frees what can be freed, as any node would: every bound request that has seasoned or lost its binding.
    function _tidy() private {
        uint256 pledges = pledgedSum();
        for (uint256 id = 1; id <= dm.rounds(); ++id) {
            try dm.release(id) {} catch {}
        }
        if (pledgedSum() != pledges) lockTouched = true;
    }

    /// Every witness's UNB locked in Domains: what only its own `lock`, `withdrawUnlocked` and the answer deposits its
    /// commits take may move.
    function pledgedSum() public view returns (uint256 sum) {
        for (uint256 i; i < 12; ++i) {
            sum += dm.pledgedOf(witnesses[i]);
        }
    }

    /// A lock moved by anything but its wallet's `lock` and `withdrawUnlocked`, or by a commit by more than its answer
    /// deposit.
    bool public lockTouched;
    /// A drawn witness weighed other than at the request, or one that couldn't commit in its window.
    bool public drawBroken;
    /// A withdrawal before its wait was over, or of other than what was leaving, up to what was locked.
    bool public unlockBroken;
    /// The answer deposits the current round's commits took.
    uint256 private _taken;

    // ─────────────────────────────────────────── actions

    function claim(uint256 which, uint256 amount) external {
        _tidy();
        which %= 2;
        amount = bound(amount, 1e4, 100e6);
        bytes32 h = keccak256(bytes(names[which]));
        bool held = dm.payee(h) == address(0);
        uint64 e = s.epoch();
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(_index++, entries[which], amount, true, new address[](0), 0);
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        vs[0] = LeanSettlement.Voucher(payer, agent, e, s.claimedOf(payer, agent, e) + amount, 0, 0, s.lineLeaf(ls[0]));
        bytes[] memory sigs = new bytes[](1);
        sigs[0] = _signed(AGENT_PK, s.voucherDigest(vs[0]));
        bytes32[][] memory ps = new bytes32[][](1);
        ps[0] = new bytes32[](0);
        s.claimBatch(vs, sigs, ls, ps);
        if (held) escrowModel[h] += amount * 30 / 100;
        routeModel += amount * 65 / 100;
    }

    /// Witness i, if `answers` has bit i, commits and reveals: the wallet asked for when `asked` has bit i, else, by
    /// the seed, another wallet or none, so minority losses (spec §87) are played too.
    function _round(uint256 id, uint8 asked, uint8 answers, bytes32 seed) private {
        uint256 pledges = pledgedSum();
        _taken = 0;
        _play(id, asked, answers, seed);
        if (pledges - pledgedSum() != _taken) lockTouched = true;
    }

    function _play(uint256 id, uint8 asked, uint8 answers, bytes32 seed) private {
        (,,,,, uint64 b,,,,,,,,) = dm.roundOf(id);
        // The seed window: sixteen blocks from the seed block, each with a hash of the run's choosing.
        vm.roll(b + dm.SEED_BLOCKS());
        for (uint256 i; i < dm.SEED_BLOCKS(); ++i) {
            vm.setBlockhash(b + i, keccak256(abi.encode(seed, i)));
        }
        // A round is drawn over as many calls as it takes (each makes at most MAX_PROBES probes).
        for (uint256 k; k <= dm.MAX_DRAW_PROBES() / dm.MAX_PROBES(); ++k) {
            (,,,, Domains.State now_,,,,,,,,,) = dm.roundOf(id);
            if (now_ != Domains.State.Waiting) break;
            dm.draw(id);
        }
        (, address wallet,,, Domains.State st,,,, address[5] memory ws,,,,,) = dm.roundOf(id);
        if (st != Domains.State.Drawn) return;
        (uint128[5] memory pledges, uint256[5] memory deposits,,) = dm.depositsOf(id);
        for (uint256 i; i < 5; ++i) {
            if (pledges[i] == 0 || pledges[i] != dm.weightAt(ws[i], b - dm.SEED_DELAY())) drawBroken = true;
        }
        for (uint256 i; i < 5; ++i) {
            if (answers & (1 << i) == 0) continue;
            address found = _found(asked, wallet, seed, i);
            bytes32 c = dm.commitment(id, ws[i], found, bytes32(i));
            vm.prank(ws[i]);
            try dm.commit(id, c) {
                _taken += deposits[i];
            } catch {
                drawBroken = true;
            }
        }
        vm.roll(vm.getBlockNumber() + EPOCH);
        for (uint256 i; i < 5; ++i) {
            if (answers & (1 << i) == 0) continue;
            address found = _found(asked, wallet, seed, i);
            vm.prank(ws[i]);
            try dm.reveal(id, found, bytes32(i)) {} catch {}
        }
        vm.roll(vm.getBlockNumber() + EPOCH);
        dm.settle(id);
    }

    function _found(uint8 asked, address wallet, bytes32 seed, uint256 i) private pure returns (address) {
        if (asked & (1 << i) != 0) return wallet;
        return (uint256(seed) >> i) & 1 != 0 ? address(0xB0B) : address(0);
    }

    function request(uint256 which, uint256 owner, uint8 asked, uint8 answers, bytes32 seed) external {
        _tidy();
        which %= 2;
        // Half the requests are answered by every witness naming the wallet, so runs bind.
        if (uint8(seed[0]) % 2 == 0) (asked, answers) = (31, 31);
        address w = owners[owner % 2];
        uint256 d = dm.deposit();
        vm.prank(requester);
        try dm.requestDomain(names[which], w) returns (uint256 id) {
            openUsdc += d;
            _round(id, asked, answers, seed);
            openUsdc -= d;
            (address now_,,) = dm.siteOf(names[which]);
            (bool http,,,,) = dm.bindingOf(names[which]);
            if (http && now_ == w) ++binds;
        } catch {}
    }

    function recheck(uint256 which, uint8 asked, uint8 answers, bytes32 seed) external {
        _tidy();
        which %= 2;
        // Half the re-checks find no wallet at all, so runs overturn.
        if (uint8(seed[0]) % 2 == 0) (asked, answers) = (0, 31);
        vm.prank(challenger);
        try dm.recheck(names[which]) returns (uint256 id) {
            (,, uint256 fees, uint256 d) = dm.depositsOf(id);
            openDeposits += d;
            openUsdc += fees;
            _round(id, asked, answers, seed);
            openDeposits -= d;
            openUsdc -= fees;
            (address w,,) = dm.siteOf(names[which]);
            if (w == address(0)) ++overturns;
        } catch {}
    }

    /// A DNSSEC proof naming one of the owners, newer than the last, arrives (the verifier's answer is stood in for, so
    /// a proof can come at any time the run reaches).
    function dnssec(uint256 which, uint256 owner) external {
        _tidy();
        // Only the first domain ever has DNSSEC, so the second stays one only witnesses can bind.
        which = 0;
        vm.mockCall(dm.dnssec(), abi.encodeWithSelector(FixedDNSSEC.walletOf.selector), abi.encode(owners[owner % 2], _inception++));
        try dm.claimEscrow(names[which], "") {
            ++dnssecProofs;
        } catch {}
        vm.clearMockedCalls();
    }

    function release(uint256 which) external {
        _tidy();
        which %= 2;
        bytes32 h = keccak256(bytes(names[which]));
        (bool http,, uint256 backlog,,) = dm.bindingOf(names[which]);
        uint256 before = s.escrow(h);
        try dm.releaseEscrow(names[which]) {
            ++releases;
            uint256 left = s.escrow(h);
            if (http && left != backlog) backlogMoved = true;
            if (!http && left != 0) backlogMoved = true;
            escrowModel[h] -= before - left;
        } catch {}
    }

    function quiet(uint256 epochs) external {
        vm.roll(vm.getBlockNumber() + bound(epochs, 1, 20) * EPOCH);
        _tidy();
    }

    /// A witness locks more UNB, asks some back, withdraws what it asked back (refused before the wait is over), or,
    /// rarely, leaves the list; then, most of the time, it pledges what it has locked and isn't taking back, so the
    /// draw keeps finding it. A witness that doesn't keeps a pledge above that, and weighs only what stays.
    function pledge(uint256 who, uint256 amount, uint8 how) external {
        _tidy();
        who %= 12;
        address w = witnesses[who];
        amount = bound(amount, 1, PLEDGE);
        uint8 mode = how % 8;
        if (mode < 3) {
            unb.faucet(w, amount);
            vm.prank(w);
            dm.lock(amount);
        } else if (mode < 5) {
            vm.prank(w);
            try dm.requestUnlock(amount) {
                ++unlockRequests;
            } catch {}
        } else if (mode < 7) {
            // The first witness from `who` on that is taking UNB back, if any.
            for (uint256 k; k < 12 && dm.leaving(w) == 0; ++k) {
                w = witnesses[(who + k) % 12];
            }
            uint256 owed = dm.leaving(w) < dm.pledgedOf(w) ? dm.leaving(w) : dm.pledgedOf(w);
            bool early = vm.getBlockNumber() < dm.leavesAt(w);
            uint256 before = unb.balanceOf(w);
            vm.prank(w);
            try dm.withdrawUnlocked() {
                ++withdrawals;
                if (early || unb.balanceOf(w) != before + owed) unlockBroken = true;
            } catch {}
        } else {
            vm.prank(w);
            try dm.unenlist() {} catch {}
        }
        if (how & 0x80 == 0) {
            uint256 free = dm.pledgedOf(w) - dm.leaving(w);
            vm.prank(w);
            try dm.enlist(free < 2 * PLEDGE ? free : 2 * PLEDGE) {} catch {}
        }
    }

    // ─────────────────────────────────────────── what the invariants read

    function owedUsdc() external view returns (uint256 sum) {
        (uint256 balance,,) = s.account(payer);
        sum = balance + s.burnBuffer() + s.heldRoute();
        for (uint256 i; i < 2; ++i) {
            sum += s.escrow(keccak256(bytes(names[i])));
        }
    }

    function escrowMatches() external view returns (bool) {
        for (uint256 i; i < 2; ++i) {
            bytes32 h = keccak256(bytes(names[i]));
            if (s.escrow(h) != escrowModel[h]) return false;
        }
        return true;
    }

    /// Whether every witness takes back no more than it has locked.
    function leavingWithinLocks() external view returns (bool) {
        for (uint256 i; i < 12; ++i) {
            if (dm.leaving(witnesses[i]) > dm.pledgedOf(witnesses[i])) return false;
        }
        return true;
    }

    /// The answer deposits Domains holds for the witnesses.
    function lockedSum() external view returns (uint256 sum) {
        for (uint256 i; i < 12; ++i) {
            sum += dm.locked(witnesses[i]);
        }
    }

    /// The UNB deposits of the re-checks still open, read from Domains' own rounds.
    function openRecheckDeposits() external view returns (uint256 sum) {
        for (uint256 id = 1; id <= dm.rounds(); ++id) {
            (,,, bool again, Domains.State st,,,,,,,,,) = dm.roundOf(id);
            if (!again || st == Domains.State.Done) continue;
            (,,, uint256 unbIn) = dm.depositsOf(id);
            sum += unbIn;
        }
    }

    function backlogUnderEscrow() external view returns (bool) {
        for (uint256 i; i < 2; ++i) {
            (bool http,, uint256 backlog,,) = dm.bindingOf(names[i]);
            if (http && s.escrow(keccak256(bytes(names[i]))) < backlog) return true;
        }
        return false;
    }
}

contract DomainsInvariants is LeanStack {
    UNB unb;
    USDC usdc;
    LeanSettlement s;
    DomainsHandler h;

    function setUp() public {
        vm.warp(1_790_000_000);
        vm.roll(1_790_000_000);
        unb = new UNB();
        usdc = new USDC(6);
        UnbPool pool = new UnbPool(usdc, unb);
        (s,) = _deployLean(usdc, unb, pool, 1 days, TestZone.anchors(), 14, IIdentityRegistry(address(0)));
        h = new DomainsHandler(s, unb, usdc, coinFetch);
        unb.transferOwnership(address(h));
        usdc.transferOwnership(address(h));
        h.open();
        targetContract(address(h));
        bytes4[] memory acts = new bytes4[](10);
        acts[0] = h.claim.selector;
        acts[1] = h.claim.selector;
        acts[2] = h.request.selector;
        acts[3] = h.request.selector;
        acts[4] = h.recheck.selector;
        acts[5] = h.dnssec.selector;
        acts[6] = h.release.selector;
        acts[7] = h.quiet.selector;
        acts[8] = h.pledge.selector;
        acts[9] = h.pledge.selector;
        targetSelector(FuzzSelector(address(h), acts));
    }

    /// usdc-conservation: with domain proofs in play, Settlement's USDC is still exactly its deposits, escrow, held
    /// route shares and burn buffer: a release only moves escrow to its wallet, a share paid to a wallet leaves at
    /// once, and every route share has left for CoinFetch, which owes it to the contributor (no coin is launched).
    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 150
    function invariant_settlementUsdcEqualsItsLiabilities() public view {
        assertEq(usdc.balanceOf(address(s)), h.owedUsdc());
        assertEq(coinFetch.owedOf(h.contributor()), h.routeModel(), "65% of every line, owed to the contributor");
        assertEq(usdc.balanceOf(address(coinFetch)), h.routeModel(), "and held by CoinFetch");
    }

    /// Each domain's escrow is every site share claimed while it had no payee, less what was released.
    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 150
    function invariant_escrowIsWhatAccruedLessWhatWasReleased() public view {
        assertTrue(h.escrowMatches());
    }

    /// witnessing-takes-only-answer-deposits: a round moves the witnesses' locks by exactly the answer deposits its
    /// commits took, and a release, settle, re-check or overturn never moves a lock; only the witness's own `lock` and
    /// `withdrawUnlocked` do otherwise.
    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 150
    function invariant_witnessingTakesOnlyAnswerDepositsFromALock() public view {
        assertFalse(h.lockTouched());
    }

    /// the-draw-is-fixed-at-the-request: every witness drawn is seated by its weight at the request's block, and every
    /// one of them could commit in its window, its lock covering its answer deposit, with no approval.
    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 150
    function invariant_aDrawWeighsTheRequestAndEverySeatCanCommit() public view {
        assertFalse(h.drawBroken());
    }

    /// the-unlock-wait-holds: no withdrawal came before its wait was over, each paid what was leaving up to what was
    /// locked, and no wallet is ever taking back more than it has locked.
    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 150
    function invariant_unlockingWaitsAndPaysWhatLeaves() public view {
        assertFalse(h.unlockBroken());
        assertTrue(h.leavingWithinLocks());
    }

    /// backlog-moves-only-on-dnssec: an HTTP-bound domain's escrow never falls below its backlog, and a release to an
    /// HTTP-bound wallet leaves exactly the backlog; only a DNSSEC owner is ever paid it.
    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 150
    function invariant_theBacklogMovesOnlyOnDnssec() public view {
        assertFalse(h.backlogUnderEscrow());
        assertFalse(h.backlogMoved());
    }

    /// domains-holds-the-deposits: Domains holds exactly the witnesses' locked pledges, the deposits of every open
    /// re-check and the answer deposits still at stake, and nothing else stays: a pledge and an answer deposit are
    /// separate, and neither pays for the other.
    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 150
    function invariant_domainsHoldsExactlyTheOpenDeposits() public view {
        assertEq(unb.balanceOf(address(s.domains())), h.pledgedSum() + h.openDeposits() + h.lockedSum());
        assertEq(h.openDeposits(), h.openRecheckDeposits(), "the open re-checks' deposits, as Domains' rounds read");
        assertEq(usdc.balanceOf(address(s.domains())), h.openUsdc(), "and in USDC only open rounds' deposits");
    }

    /// What the run reached, so a run that never binds, overturns or releases shows it.
    function afterInvariant() external {
        emit log_named_uint("binds", h.binds());
        emit log_named_uint("overturns", h.overturns());
        emit log_named_uint("dnssec proofs", h.dnssecProofs());
        emit log_named_uint("releases", h.releases());
        emit log_named_uint("unlock requests", h.unlockRequests());
        emit log_named_uint("withdrawals", h.withdrawals());
    }
}
