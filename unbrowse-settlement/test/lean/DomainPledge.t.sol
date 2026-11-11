// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {WitnessBase, BlockHistory} from "./DomainWitnesses.t.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {IIdentityRegistry} from "../../src/lean/Listings.sol";
import {TestZone} from "./fixtures/TestZone.sol";

/// A witness's pledge is UNB it locks in Domains (`open.witness-backing`, the brief's option (a)). `lock` pulls exactly
/// that UNB; `requestUnlock` takes it out of every draw requested after and `withdrawUnlocked` pays it back
/// `UNLOCK_BLOCKS` later; `enlist` needs it locked. A wallet's weight in a draw is kept by block (`weightAt`), so a draw
/// weighs it as it stood at the request, whatever it does after. Its answer deposits are taken from the lock at
/// `commit`, with no approval. The draw is seeded by the hashes of the sixteen blocks of a window, so no single block
/// chosen in advance decides it.
abstract contract DomainPledgeBase is WitnessBase {
    /// A wallet holding `amount` UNB, approved to Domains for it, on no list.
    function _holder(string memory name, uint256 amount) internal returns (address w) {
        w = _wallet(name);
        unb.faucet(w, amount);
        vm.prank(w);
        unb.approve(address(dm), amount);
    }

    function _same(address[5] memory a, address[5] memory b) internal pure returns (bool) {
        for (uint256 i; i < 5; ++i) {
            if (a[i] != b[i]) return false;
        }
        return true;
    }

    /// A window of sixteen hashes made from `tag`.
    function _window(string memory tag) internal pure returns (bytes32[16] memory hs) {
        for (uint256 i; i < 16; ++i) {
            hs[i] = keccak256(abi.encode(tag, i));
        }
    }

}

/// Locking, unlocking and the weight history. (The suite is two contracts: one test contract of all of it outgrows what
/// solc's via-IR assembler can lay out, "Tag too large for reserved space".)
contract DomainPledgeTest is DomainPledgeBase {
    // ─────────────────────────────────────────── lock, requestUnlock, withdrawUnlocked

    /// `lock` pulls exactly the UNB it is asked for into Domains; `requestUnlock` moves nothing, but marks it leaving
    /// from `UNLOCK_BLOCKS` on; `withdrawUnlocked` pays exactly that back then, and not a block before. Locking adds
    /// nothing to the list.
    function testFuzz_lockAndWithdrawMoveExactlyTheUnb(uint256 locked, uint256 back) public {
        locked = bound(locked, 1, 1e30);
        back = bound(back, 1, locked);
        address w = _holder("locker", locked);
        uint256 weight = dm.weight();

        vm.expectEmit(address(dm));
        emit Domains.Locked(w, locked, locked);
        vm.prank(w);
        dm.lock(locked);
        assertEq(unb.balanceOf(w), 0, "all of it left the wallet");
        assertEq(unb.balanceOf(address(dm)), locked, "and is in Domains");
        assertEq(dm.pledgedOf(w), locked);
        assertEq(dm.weight(), weight, "locking adds no weight to the list");
        assertEq(dm.ticketCount(), 0);

        uint64 at = uint64(vm.getBlockNumber() + dm.UNLOCK_BLOCKS());
        vm.expectEmit(address(dm));
        emit Domains.UnlockRequested(w, back, back, at);
        vm.prank(w);
        dm.requestUnlock(back);
        assertEq(dm.leaving(w), back);
        assertEq(dm.leavesAt(w), at);
        assertEq(unb.balanceOf(w), 0, "asking moves nothing");
        assertEq(dm.pledgedOf(w), locked);

        vm.roll(at - 1);
        vm.prank(w);
        vm.expectRevert(Domains.TooEarly.selector);
        dm.withdrawUnlocked();
        vm.roll(at);
        vm.expectEmit(address(dm));
        emit Domains.Unlocked(w, back, locked - back);
        vm.prank(w);
        dm.withdrawUnlocked();
        assertEq(unb.balanceOf(w), back, "exactly what it asked for");
        assertEq(unb.balanceOf(address(dm)), locked - back);
        assertEq(dm.pledgedOf(w), locked - back);
        assertEq(dm.leaving(w), 0);
    }

    /// The wait is the seed delay, the seed window, the hash history and two epochs.
    function test_theUnlockWaitIsTheSeedWindowTheHistoryAndTwoEpochs() public view {
        assertEq(dm.UNLOCK_BLOCKS(), dm.SEED_DELAY() + dm.SEED_BLOCKS() + HISTORY_BLOCKS + 2 * EPOCH);
    }

    /// Nothing is locked or asked back for nothing; no wallet asks back more than it has locked and isn't already
    /// taking back; nothing is withdrawn that wasn't asked for, and another wallet's lock is not this one's.
    function test_lockAndUnlockRefuseNothingAndMoreThanIsLocked() public {
        address w = _holder("locker", 3 * PLEDGE);
        vm.startPrank(w);
        vm.expectRevert(Domains.ZeroAmount.selector);
        dm.lock(0);
        dm.lock(PLEDGE);
        dm.lock(2 * PLEDGE);
        assertEq(dm.pledgedOf(w), 3 * PLEDGE, "locks add up");
        vm.expectRevert(Domains.ZeroAmount.selector);
        dm.withdrawUnlocked();
        vm.expectRevert(Domains.ZeroAmount.selector);
        dm.requestUnlock(0);
        vm.expectRevert(Domains.ZeroAmount.selector);
        dm.requestUnlock(3 * PLEDGE + 1);
        dm.requestUnlock(2 * PLEDGE);
        vm.expectRevert(Domains.ZeroAmount.selector);
        dm.requestUnlock(PLEDGE + 1);
        vm.stopPrank();
        address other = _holder("other", PLEDGE);
        vm.prank(other);
        dm.lock(PLEDGE);
        vm.roll(dm.leavesAt(w));
        vm.prank(other);
        vm.expectRevert(Domains.ZeroAmount.selector);
        dm.withdrawUnlocked();
        vm.prank(w);
        dm.withdrawUnlocked();
        assertEq(unb.balanceOf(w), 2 * PLEDGE);
        assertEq(dm.pledgedOf(w), PLEDGE);
        assertEq(dm.pledgedOf(other), PLEDGE);
    }

    /// A second request adds to what is leaving and moves the wait for all of it.
    function test_aLaterUnlockRequestMovesTheWaitForAllOfIt() public {
        address w = _holder("locker", 2 * PLEDGE);
        vm.startPrank(w);
        dm.lock(2 * PLEDGE);
        dm.requestUnlock(PLEDGE);
        uint64 first = dm.leavesAt(w);
        vm.roll(vm.getBlockNumber() + 100);
        dm.requestUnlock(PLEDGE);
        uint64 second = dm.leavesAt(w);
        assertEq(second, first + 100);
        assertEq(dm.leaving(w), 2 * PLEDGE);
        vm.roll(first);
        vm.expectRevert(Domains.TooEarly.selector);
        dm.withdrawUnlocked();
        vm.roll(second);
        dm.withdrawUnlocked();
        vm.stopPrank();
        assertEq(unb.balanceOf(w), 2 * PLEDGE);
    }

    // ─────────────────────────────────────────── enlist and weight

    /// A wallet enlists with at most what it has locked and isn't taking back: nothing locked, too little, or a pledge
    /// that leans on UNB it asked back, is refused; an answer deposit of nothing risks nothing and is refused too.
    function test_enlistNeedsThePledgeLockedAndNotLeaving() public {
        address w = _holder("enlister", 2 * PLEDGE);
        vm.startPrank(w);
        vm.expectRevert(Domains.NotEligible.selector);
        dm.enlist(PLEDGE);
        dm.lock(PLEDGE - 1);
        vm.expectRevert(Domains.NotEligible.selector);
        dm.enlist(PLEDGE);
        dm.lock(PLEDGE + 1);
        vm.expectRevert(Domains.ZeroAmount.selector);
        dm.enlist(9); // an answer deposit of nothing
        dm.requestUnlock(PLEDGE + 1);
        vm.expectRevert(Domains.NotEligible.selector);
        dm.enlist(PLEDGE);
        dm.enlist(PLEDGE - 1);
        vm.stopPrank();
        (uint256 pledge, uint256 capacity, uint64 changed, bool on) = dm.witnessOf(w);
        assertEq(pledge, PLEDGE - 1);
        assertEq(capacity, PLEDGE - 1);
        assertEq(changed, vm.getBlockNumber());
        assertTrue(on);
        assertEq(dm.weight(), PLEDGE - 1, "the list weighs what is pledged");
        assertEq(dm.weightAt(w, vm.getBlockNumber()), PLEDGE - 1);
    }

    /// A wallet's weight is its pledge, up to what it has locked and isn't taking back, while it is on the list, and
    /// nothing when that is too little to post an answer deposit; `weightAt` keeps it as it stood at the end of every
    /// block, the last change of a block winning.
    function test_weightAtKeepsEveryBlocksLastWeight() public {
        address w = _holder("weighed", 3 * PLEDGE);
        uint256 b0 = vm.getBlockNumber();
        assertEq(dm.weightAt(w, b0), 0, "nothing before anything");
        vm.startPrank(w);
        dm.lock(2 * PLEDGE);
        assertEq(dm.weightAt(w, b0), 0, "locked, not enlisted: no weight");
        dm.enlist(PLEDGE);
        dm.enlist(2 * PLEDGE); // the same block: the last change stands
        vm.roll(b0 + 3);
        dm.requestUnlock(PLEDGE / 2); // 1.5 pledges left
        vm.roll(b0 + 7);
        dm.lock(PLEDGE); // locked 3 pledges, 0.5 leaving: capped by the pledge of 2
        vm.roll(b0 + 8);
        dm.unenlist();
        vm.roll(b0 + 12);
        dm.enlist(PLEDGE / 4);
        vm.roll(b0 + 13);
        dm.enlist(PLEDGE);
        vm.stopPrank();
        assertEq(dm.weightAt(w, b0 - 1), 0);
        assertEq(dm.weightAt(w, b0), 2 * PLEDGE);
        assertEq(dm.weightAt(w, b0 + 2), 2 * PLEDGE, "until the next change");
        assertEq(dm.weightAt(w, b0 + 3), 2 * PLEDGE - PLEDGE / 2, "up to what isn't leaving");
        assertEq(dm.weightAt(w, b0 + 6), 2 * PLEDGE - PLEDGE / 2);
        assertEq(dm.weightAt(w, b0 + 7), 2 * PLEDGE, "the pledge caps it");
        assertEq(dm.weightAt(w, b0 + 8), 0, "off the list");
        assertEq(dm.weightAt(w, b0 + 11), 0);
        assertEq(dm.weightAt(w, b0 + 12), PLEDGE / 4);
        assertEq(dm.weightAt(w, b0 + 13), PLEDGE);
        assertEq(dm.weightAt(w, type(uint256).max), PLEDGE, "and after");
        // Less than ten units can't post an answer deposit: it weighs nothing.
        address dust = _holder("dust", PLEDGE);
        vm.startPrank(dust);
        dm.lock(PLEDGE);
        dm.enlist(PLEDGE);
        dm.requestUnlock(PLEDGE - 9);
        vm.stopPrank();
        assertEq(dm.weightAt(dust, vm.getBlockNumber()), 0, "nine units weigh nothing");
    }

    /// `weightAt` against a model, over a run of random changes some blocks apart (often several in one block): at
    /// every block from before the first change to after the last it reads the last weight set at or before it.
    function testFuzz_weightAtMatchesEveryBlocksLastChange(bytes32 seed) public {
        address w = _holder("modelled", 2_000 * PLEDGE);
        uint256 start = vm.getBlockNumber();
        uint256[] memory blocks = new uint256[](40);
        uint256[] memory weights = new uint256[](40);
        uint256 n;
        (uint256 pledge, uint256 locked_, uint256 out, bool on) = (0, 0, 0, false);
        for (uint256 i; i < 40; ++i) {
            uint256 r = uint256(keccak256(abi.encode(seed, i)));
            vm.roll(vm.getBlockNumber() + r % 3);
            uint256 amount = (r >> 8) % (3 * PLEDGE) + 1;
            uint256 op = (r >> 128) % 5;
            vm.startPrank(w);
            if (op == 0) {
                dm.lock(amount);
                locked_ += amount;
            } else if (op == 1 && amount <= locked_ - out && amount >= 10) {
                dm.enlist(amount);
                (pledge, on) = (amount, true);
            } else if (op == 2 && on) {
                dm.unenlist();
                on = false;
            } else if (op == 3 && amount <= locked_ - out) {
                dm.requestUnlock(amount);
                out += amount;
            } else {
                vm.stopPrank();
                continue;
            }
            vm.stopPrank();
            uint256 expect;
            if (on) {
                expect = locked_ - out < pledge ? locked_ - out : pledge;
                if (expect < 10) expect = 0;
            }
            if (n != 0 && blocks[n - 1] == vm.getBlockNumber()) {
                weights[n - 1] = expect;
            } else {
                (blocks[n], weights[n]) = (vm.getBlockNumber(), expect);
                ++n;
            }
        }
        uint256 k;
        uint256 current;
        for (uint256 b = start - 1; b <= vm.getBlockNumber() + 1; ++b) {
            while (k < n && blocks[k] <= b) current = weights[k++];
            assertEq(dm.weightAt(w, b), current);
        }
    }

}

/// The seed window, eligibility fixed at the request, the unlock delay, and answer deposits from the lock.
contract DomainPledgeDrawTest is DomainPledgeBase {
    // ─────────────────────────────────────────── the seed window

    /// No draw until every block of the window is mined: the seed block and the fifteen after it.
    function test_theDrawWaitsForTheWholeSeedWindow() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet);
        uint64 b = _seedBlock(id);
        assertEq(b, vm.getBlockNumber() + dm.SEED_DELAY());
        vm.roll(b + 15);
        vm.expectRevert(Domains.TooEarly.selector);
        dm.draw(id);
        vm.roll(b + 16);
        dm.draw(id);
        assertEq(uint8(_state(id)), uint8(Domains.State.Drawn));
    }

    /// A window with any hash gone ends the round, its deposit burned: without the history, its oldest hash goes 256
    /// blocks on; with it, a draw may be made until the seed block's hash leaves the history, and not a block after.
    function test_aWindowWithAHashGoneExpiresTheRound() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet);
        uint64 b = _seedBlock(id);
        vm.roll(b + 257);
        uint256 buffer = s.burnBuffer();
        dm.draw(id);
        assertEq(uint8(_state(id)), uint8(Domains.State.Done), "the seed block's hash is gone: expired");
        assertEq(s.burnBuffer() - buffer, dm.deposit(), "its deposit burned");

        vm.etch(HISTORY, address(new BlockHistory(keccak256("history"))).code);
        uint256 snap = vm.snapshotState();
        id = _request(DOMAIN, siteWallet);
        b = _seedBlock(id);
        vm.roll(b + HISTORY_BLOCKS);
        dm.draw(id);
        assertEq(uint8(_state(id)), uint8(Domains.State.Drawn), "the history keeps the window to the last block");
        vm.revertToState(snap);
        id = _request(DOMAIN, siteWallet);
        vm.roll(_seedBlock(id) + HISTORY_BLOCKS + 1);
        dm.draw(id);
        assertEq(uint8(_state(id)), uint8(Domains.State.Done), "a block later it is gone");
    }

    /// The draw depends on every hash of its window: with forty witnesses enlisted, changing any one of the sixteen
    /// hashes alone, the others kept, seats other witnesses or the same ones in another order. So the proposer of no
    /// one block chosen in advance decides it alone.
    function test_everyHashOfTheWindowDecidesTheDraw() public {
        _enlist(40);
        uint256 id = _request(DOMAIN, siteWallet);
        bytes32[16] memory hs = _window("base");
        uint256 snap = vm.snapshotState();
        _drawWindow(id, hs);
        address[5] memory base = _witnessesOf(id);
        vm.revertToState(snap);
        for (uint256 i; i < 16; ++i) {
            bytes32[16] memory changed = hs;
            changed[i] = keccak256(abi.encode("changed", i));
            snap = vm.snapshotState();
            _drawWindow(id, changed);
            assertEq(uint8(_state(id)), uint8(Domains.State.Drawn));
            assertFalse(_same(_witnessesOf(id), base), "one hash changed, the draw changed");
            vm.revertToState(snap);
        }
    }

    /// The seats `attacker` holds in round `id` drawn from `hs`.
    function _seatsOf(uint256 id, bytes32[16] memory hs, address[] memory attacker) internal returns (uint256 seats) {
        uint256 snap = vm.snapshotState();
        _drawWindow(id, hs);
        address[5] memory drawn = _witnessesOf(id);
        for (uint256 i; i < 5; ++i) {
            for (uint256 j; j < attacker.length; ++j) {
                if (drawn[i] == attacker[j]) ++seats;
            }
        }
        vm.revertToState(snap);
    }

    /// A grinding proposer. Three of ten equal witnesses are one attacker's (unlinked wallets: three seats are open to
    /// them); it wants three seats, a majority. Under the old single seed the proposer of the seed block chose the
    /// draw: grinding variants of that block until one gave a majority was enough. Now the seed block is only the
    /// first of sixteen: a variant of it that gives a majority with one set of later hashes doesn't with others, and
    /// its proposer can't know the later hashes when it picks. The limit, shown last: the proposer of the window's
    /// last block sees the fifteen hashes before it, and grinding variants of its own block still finds a majority.
    /// Closing that needs a beacon or a commitment from a party other than the proposer (the owner's call; Arc's
    /// `prevrandao` is zero).
    function test_aProposerOfTheSeedBlockAloneCannotChooseTheSeats() public {
        address[] memory attacker = _enlist(3);
        _enlist(7);
        uint256 id = _request(DOMAIN, siteWallet);
        bytes32[16] memory hs = _window("later");
        // The seed block's proposer grinds its block against one set of later hashes, as if it could know them.
        bytes32 chosen;
        for (uint256 v; v < 128 && chosen == 0; ++v) {
            hs[0] = keccak256(abi.encode("variant", v));
            if (_seatsOf(id, hs, attacker) >= 3) chosen = hs[0];
        }
        assertTrue(chosen != 0, "against known later hashes, grinding the first block finds a majority");
        // The later hashes come out otherwise: the same first block gives no majority in most windows.
        uint256 majorities;
        for (uint256 k; k < 8; ++k) {
            bytes32[16] memory other = _window(string.concat("other-", vm.toString(k)));
            other[0] = chosen;
            if (_seatsOf(id, other, attacker) >= 3) ++majorities;
        }
        assertLt(majorities, 8, "the seed block alone doesn't force the seats");
        assertLe(majorities, 2, "it wins about as often as chance gives it (one in twelve)");
        // The last block's proposer, seeing the fifteen before it, can still grind its own block to a majority.
        bytes32[16] memory last = _window("last");
        bool found;
        for (uint256 v; v < 128 && !found; ++v) {
            last[15] = keccak256(abi.encode("last-variant", v));
            found = _seatsOf(id, last, attacker) >= 3;
        }
        assertTrue(found, "the known limit: the window's last proposer can grind its block");
    }

    // ─────────────────────────────────────────── eligibility fixed at the request

    /// Whatever a witness does after the request (leaves the list, asks its UNB back, lowers or raises its pledge, locks
    /// more), the draw seats the same witnesses with the same weights as with nothing done; a wallet that enlists after
    /// the request, however heavily, is never drawn by it; and every witness drawn commits, with no approval.
    function test_whatAWitnessDoesAfterTheRequestNeverMovesItsDraw() public {
        _enlist(8);
        for (uint256 i; i < 8; ++i) {
            unb.faucet(ws[i], LOCK);
            vm.prank(ws[i]);
            unb.approve(address(dm), LOCK);
        }
        bytes32[16] memory hs = _window("fixed");
        uint256 snap = vm.snapshotState();
        uint256 id = _request(DOMAIN, siteWallet);
        _drawWindow(id, hs);
        address[5] memory base = _witnessesOf(id);
        uint128[5] memory basePledges = _pledgesOf(id);
        vm.revertToState(snap);
        for (uint256 k; k < 5; ++k) {
            snap = vm.snapshotState();
            id = _request(DOMAIN, siteWallet);
            vm.roll(vm.getBlockNumber() + 1);
            for (uint256 i; i < 8; ++i) {
                vm.startPrank(ws[i]);
                if (k == 0) dm.unenlist();
                if (k == 1) dm.requestUnlock(LOCK);
                if (k == 2) dm.enlist(PLEDGE / 2);
                if (k == 3) {
                    dm.lock(LOCK);
                    dm.enlist(3 * PLEDGE);
                }
                if (k == 4) dm.lock(LOCK);
                vm.stopPrank();
            }
            _enlistWith(1, 1_000 * PLEDGE);
            _drawWindow(id, hs);
            assertTrue(_same(_witnessesOf(id), base), "the same seats");
            uint128[5] memory pledges = _pledgesOf(id);
            address[5] memory drawn = _witnessesOf(id);
            for (uint256 i; i < 5; ++i) {
                assertEq(pledges[i], basePledges[i], "the same weights");
                vm.prank(drawn[i]);
                unb.approve(address(dm), 0);
                vm.prank(drawn[i]);
                dm.commit(id, bytes32(uint256(1)));
                assertEq(dm.locked(drawn[i]), _stake(), "its answer deposit, from its lock");
            }
            vm.revertToState(snap);
        }
    }

    /// Changes are kept by block: one in the request's own block, even after the request, is the weight that draw
    /// reads. Only one in a later block leaves the draw as it was.
    function test_aChangeInTheRequestsOwnBlockCountsForIt() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet);
        vm.prank(ws[0]);
        dm.requestUnlock(LOCK);
        _draw(id, keccak256("same block"));
        assertEq(uint8(_state(id)), uint8(Domains.State.Done), "four weigh at the end of the block: too few");
    }

    // ─────────────────────────────────────────── the unlock delay outlasts a round

    /// A round requested before a witness asks for its UNB back weighs all of it, and the wait outlasts that round
    /// through its commit window, whatever the epoch length, however late the draw (up to the last block the seed
    /// window's hashes can be read) and whenever in the window the commit comes: `withdrawUnlocked` is refused before
    /// every commit, each commit takes its deposit from the lock, and the withdrawal after pays what is left.
    function testFuzz_theUnlockDelayOutlastsARoundRequestedBefore(
        uint64 epochBlocks,
        uint256 gap,
        uint256 drawAt,
        uint256 commitAt
    ) public {
        epochBlocks = uint64(bound(epochBlocks, 1, 1_000_000));
        (s, dm) = _deployLean(usdc, unb, pool, epochBlocks, TestZone.anchors(), ESCROW_WAIT, IIdentityRegistry(address(0)));
        vm.etch(HISTORY, address(new BlockHistory(keccak256("history"))).code);
        vm.prank(asker);
        usdc.approve(address(dm), type(uint256).max);
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet);
        uint64 b = _seedBlock(id);
        vm.roll(vm.getBlockNumber() + bound(gap, 1, 8));
        for (uint256 i; i < 5; ++i) {
            vm.prank(ws[i]);
            dm.requestUnlock(LOCK);
        }
        uint64 leavesAt = dm.leavesAt(ws[0]);
        drawAt = bound(drawAt, b + dm.SEED_BLOCKS(), b + HISTORY_BLOCKS);
        vm.roll(drawAt);
        _drawAll(id);
        assertEq(uint8(_state(id)), uint8(Domains.State.Drawn), "drawn as at the request: all five");
        uint64 commitEnd = _commitEnd(id);
        assertGe(leavesAt, commitEnd, "the wait outlasts every commit of the round");
        commitAt = bound(commitAt, vm.getBlockNumber(), commitEnd - 1);
        vm.roll(commitAt);
        address[5] memory drawn = _witnessesOf(id);
        for (uint256 i; i < 5; ++i) {
            vm.startPrank(drawn[i]);
            vm.expectRevert(Domains.TooEarly.selector);
            dm.withdrawUnlocked();
            dm.commit(id, dm.commitment(id, drawn[i], siteWallet, bytes32(i)));
            vm.stopPrank();
            assertEq(dm.pledgedOf(drawn[i]), LOCK - _stake());
            assertEq(dm.leaving(drawn[i]), LOCK - _stake(), "what leaves is what the lock has left");
        }
        vm.roll(leavesAt);
        for (uint256 i; i < 5; ++i) {
            vm.prank(drawn[i]);
            dm.withdrawUnlocked();
            assertEq(unb.balanceOf(drawn[i]), LOCK - _stake());
            assertEq(dm.pledgedOf(drawn[i]), 0);
        }
    }

    // ─────────────────────────────────────────── the answer deposit comes from the lock

    /// A drawn witness commits with no approval of Domains and nothing in its wallet: `commit` moves its answer deposit,
    /// a tenth of its weight, from its lock to the deposits held, and Domains' UNB doesn't change. What comes back of
    /// the deposit is paid to the wallet; the rest of the lock leaves by asking.
    function test_commitTakesTheAnswerDepositFromTheLockWithNoApproval() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet);
        _draw(id, keccak256("commit"));
        address[5] memory drawn = _witnessesOf(id);
        uint256 held = unb.balanceOf(address(dm));
        for (uint256 i; i < 5; ++i) {
            assertEq(unb.balanceOf(drawn[i]), 0);
            assertEq(unb.allowance(drawn[i], address(dm)), 0);
            bytes32 c = dm.commitment(id, drawn[i], siteWallet, _salt(id, drawn[i]));
            vm.prank(drawn[i]);
            dm.commit(id, c);
            assertEq(dm.pledgedOf(drawn[i]), LOCK - _stake(), "the deposit came from the lock");
            assertEq(dm.locked(drawn[i]), _stake(), "and is held as an answer deposit");
        }
        assertEq(unb.balanceOf(address(dm)), held, "nothing moved in or out");
        for (uint256 i; i < 5; ++i) {
            vm.prank(drawn[i]);
            dm.reveal(id, siteWallet, _salt(id, drawn[i]));
        }
        dm.settle(id);
        _warp(dm.SEASONING());
        dm.release(id);
        for (uint256 i; i < 5; ++i) {
            assertEq(dm.locked(drawn[i]), 0);
            assertEq(unb.balanceOf(drawn[i]), _stake(), "the deposit back, to the wallet");
            assertEq(_worth(drawn[i]), LOCK);
        }
    }

    /// A witness drawn into more rounds than its lock can post deposits for answers until the lock is spent: each
    /// commit takes a tenth of its weight at the request, and the eleventh finds the lock empty (`NotEligible`).
    function test_aCommitTheLockCannotCoverIsRefused() public {
        _enlistLocking(5, PLEDGE, PLEDGE);
        usdc.faucet(asker, 1_100e6);
        uint256[] memory ids = new uint256[](11);
        for (uint256 k; k < 11; ++k) {
            ids[k] = _request(string.concat("d", vm.toString(k), ".example"), siteWallet);
        }
        for (uint256 k; k < 11; ++k) {
            _draw(ids[k], keccak256(abi.encode("many", k)));
            assertEq(uint8(_state(ids[k])), uint8(Domains.State.Drawn));
        }
        address w = ws[0];
        for (uint256 k; k < 10; ++k) {
            vm.prank(w);
            dm.commit(ids[k], bytes32(k + 1));
        }
        assertEq(dm.pledgedOf(w), 0, "ten deposits of a tenth spent the lock");
        assertEq(dm.locked(w), PLEDGE);
        vm.prank(w);
        vm.expectRevert(Domains.NotEligible.selector);
        dm.commit(ids[10], bytes32(uint256(11)));
    }

    /// A witness that asked all its UNB back after a request it was weighed in still answers it: the deposit comes out
    /// of what was leaving, and what leaves is lowered to what the lock has left.
    function test_aDepositTakenFromWhatIsLeavingLowersWhatLeaves() public {
        _enlistLocking(5, PLEDGE, PLEDGE);
        uint256 id = _request(DOMAIN, siteWallet);
        vm.roll(vm.getBlockNumber() + 1);
        address w = ws[0];
        vm.prank(w);
        dm.requestUnlock(PLEDGE);
        _draw(id, keccak256("leaving"));
        assertTrue(_isIn(w, _witnessesOf(id)));
        vm.prank(w);
        dm.commit(id, bytes32(uint256(1)));
        assertEq(dm.pledgedOf(w), PLEDGE - _stake());
        assertEq(dm.leaving(w), PLEDGE - _stake());
        vm.roll(dm.leavesAt(w));
        vm.prank(w);
        dm.withdrawUnlocked();
        assertEq(unb.balanceOf(w), PLEDGE - _stake());
        assertEq(dm.pledgedOf(w), 0);
        assertEq(dm.locked(w), _stake(), "its answer deposit still at stake");
    }

    /// A witness weighs its pledge only up to what stays locked: one pledging two pledges' worth that asks most of its
    /// UNB back weighs half a pledge, is drawn with that weight, and posts a tenth of it.
    function test_aWitnessIsDrawnWithItsWeightNotItsPledge() public {
        _enlist(4);
        address w = _enlistWith(1, 2 * PLEDGE)[0];
        vm.prank(w);
        dm.requestUnlock(3 * PLEDGE - PLEDGE / 2); // it locked three pledges' worth
        assertEq(dm.weightAt(w, vm.getBlockNumber()), PLEDGE / 2);
        uint256 id = _request(DOMAIN, siteWallet);
        _draw(id, keccak256("weighed"));
        address[5] memory drawn = _witnessesOf(id);
        uint128[5] memory pledges = _pledgesOf(id);
        for (uint256 i; i < 5; ++i) {
            if (drawn[i] != w) continue;
            assertEq(pledges[i], PLEDGE / 2, "drawn with its weight");
            vm.prank(w);
            dm.commit(id, bytes32(uint256(1)));
            assertEq(dm.locked(w), PLEDGE / 20, "a tenth of it");
            return;
        }
        revert("five parties, five seats: it should be drawn");
    }
}
