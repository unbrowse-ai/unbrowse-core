// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {BountiesBase} from "./Bounties.t.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {Listings} from "../../src/lean/Listings.sol";
import {RoutePool} from "../../src/lean/RoutePool.sol";

/// A fraud proof ends a wallet's generation (R6.16): every record of the old one is void. Nothing of a void record may
/// go on acting in the books: not stake a proof froze before it (`unfreeze`), and not weight on a route (`clearVoid`).
contract VoidRecordTest is BountiesBase {
    /// The stranger backs route A and proof `k` freezes its stake there, about the builder's entry.
    function _backer() internal returns (uint32 k) {
        _unb(stranger, 100 * K);
        vm.prank(stranger);
        st.stakeOn(ROUTE_A, 10 * K);
        _checkPay(stranger, STRANGER_AGENT, ENTRY_A, builder, DOMAIN);
        // The builder holds a bond that opens a proof against its backers (`MIN_BACKING_BOND`).
        _unb(builder, 2 * K);
        vm.prank(builder);
        st.stakeOn(ROUTE_B, 2 * K);
        uint64 e = s.epoch();
        vm.prank(address(st.court()));
        (k,) = st.convict(builder, ROUTE_A, ENTRY_A, e, e + 7);
        st.register(ROUTE_A, stranger, k);
    }

    /// The stranger lists an entry of its own and is convicted over it, by a leak proof.
    function _convictStranger(string memory content) internal {
        bytes32 own = _id(content);
        _ownerKeys[stranger] = uint256(keccak256(bytes("stranger")));
        _list(stranger, own, DOMAIN_B);
        bytes32 r = s.entryRoute(own);
        vm.prank(address(st.court()));
        st.forfeitLeak(stranger, r, own);
    }

    function _decide(uint32 k, bool spared) internal {
        _warp(8);
        vm.prank(address(st.court()));
        st.decide(ROUTE_A, k, spared);
    }

    /// Entry `id`, listed by `who` under route `routeId`: a second contributor on the route.
    function _alsoList(address who, bytes32 id, string memory routeId) internal {
        vm.prank(who);
        s.setFee(_price());
        Listings L = s.listings();
        string memory c = _contentOf[id];
        Listings.Listing memory l =
            Listings.Listing(routeId, DOMAIN, c, vm.toLowercase(vm.toString(who)), 1, "", keccak256(_terms(_price())));
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(_ownerKeys[who], L.digest(l));
        bytes32 leaf = L.leafOf(L.digest(l));
        s.postRoot(leaf);
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = Listings.Shown(l, abi.encodePacked(r, ss, v), leaf, 0, new bytes32[](0));
        L.show(shown);
    }

    // ─────────────────────────────────────────── stake frozen before a conviction (R6.16, R6.31)

    /// A wallet convicted while a proof froze its stake lost that stake with its bond. Settling it must still go through,
    /// or the proof can never finish with that backer, and what it had earned stays held for good.
    function test_aBackerConvictedWhileFrozenCanStillBeSettled() public {
        uint32 k = _backer();
        (uint256 frozen,,) = st.frozenOf(ROUTE_A, k, stranger);
        assertEq(frozen, 10 * K);
        _convictStranger("own");
        (uint256 bond, uint256 filled,,,) = s.bondOf(stranger);
        assertEq(bond, 0);
        assertEq(filled, 0, "the frozen stake went with the bond");
        _decide(k, false);
        st.unfreeze(ROUTE_A, k, stranger);
        (frozen,,) = st.frozenOf(ROUTE_A, k, stranger);
        assertEq(frozen, 0, "and the proof is done with it");
    }

    /// N11 (R6.38): a backer the proof spares has its stake back on the route at the weight it had. Its own entry on
    /// the route earned stake early there; losing that weight because another wallet equivocated would make an honest
    /// backer pay for a fraud the court spared it of.
    function test_aSparedBackerKeepsItsEarlyWeight() public {
        bytes32 own = _id("stranger-on-a");
        _ownerKeys[stranger] = uint256(keccak256(bytes("stranger")));
        _alsoList(stranger, own, _contentOf[ENTRY_A]);
        _unb(stranger, 100 * K);
        vm.prank(stranger);
        st.stakeOn(ROUTE_A, 10 * K);
        _checkPay(stranger, STRANGER_AGENT, ENTRY_A, builder, DOMAIN);
        for (uint256 i; i < 3; ++i) {
            _pay(poster, POSTER_AGENT, own); // its withheld half, staked early on the route
        }
        uint256 staked = _staked(ROUTE_A, stranger);
        (uint256 weight,,) = st.weightOf(ROUTE_A, stranger);
        assertGt(staked, 10 * K, "earned stake beside the top-up");
        assertGt(weight, staked, "and it weighs early");
        _unb(builder, 2 * K);
        vm.prank(builder);
        st.stakeOn(ROUTE_B, 2 * K);
        uint64 e = s.epoch();
        vm.prank(address(st.court()));
        (uint32 k,) = st.convict(builder, ROUTE_A, ENTRY_A, e, e + 7);
        st.register(ROUTE_A, stranger, k);
        (uint256 frozen,,) = st.frozenOf(ROUTE_A, k, stranger);
        assertEq(frozen, staked);
        _decide(k, true);
        st.unfreeze(ROUTE_A, k, stranger);
        (uint256 after_,,) = st.weightOf(ROUTE_A, stranger);
        assertEq(_staked(ROUTE_A, stranger), staked, "spared, its stake is back on the route");
        assertEq(after_, weight, "at the weight it had");
    }

    /// Stake of a later generation is no part of what the proof froze: a spared backer's settlement leaves it standing
    /// and backed, so nothing can be unbonded out from under it.
    function test_aSparedSettlementLeavesLaterStakeBacked() public {
        uint32 k = _backer();
        _convictStranger("own2");
        _list(stranger, _id("own3"), DOMAIN_B);
        vm.prank(stranger);
        st.stakeOn(ROUTE_B, 10 * K);
        _decide(k, true);
        st.unfreeze(ROUTE_A, k, stranger);
        (uint256 bond, uint256 filled,,,) = s.bondOf(stranger);
        assertEq(bond, 10 * K, "the new stake is still the bond");
        assertEq(filled, 10 * K);
        assertEq(_staked(ROUTE_B, stranger), 10 * K);
        vm.prank(stranger);
        vm.expectRevert(LeanSettlement.AboveFilled.selector);
        s.unbond(10 * K);
    }

    /// A burn that stands burns what the proof froze, which is gone: never the UNB the wallet staked since.
    function test_aBurnThatStandsNeverReachesLaterStake() public {
        uint32 k = _backer();
        _convictStranger("own4");
        _list(stranger, _id("own5"), DOMAIN_B);
        vm.prank(stranger);
        st.stakeOn(ROUTE_B, 10 * K);
        _decide(k, false);
        st.unfreeze(ROUTE_A, k, stranger);
        (uint256 bond, uint256 filled,,,) = s.bondOf(stranger);
        assertEq(bond, 10 * K);
        assertEq(filled, 10 * K, "nothing burned of it");
        (uint64 until,) = st.markOf(stranger);
        assertEq(until, 0, "and a settlement that takes nothing marks nobody");
    }

    /// What a convicted backer had earned goes with its bond, spared or not: it never comes back to a void record.
    function test_earningsHeldForAConvictedBackerBurnEvenWhenSpared() public {
        _unb(stranger, 100 * K);
        vm.prank(stranger);
        st.stakeOn(ROUTE_A, 10 * K);
        _checkPay(stranger, STRANGER_AGENT, ENTRY_A, builder, DOMAIN);
        _warp(1);
        vm.prank(stranger);
        s.authorizeAgent(vm.addr(STRANGER_AGENT), 1_000 ether, 0);
        _pay(stranger, STRANGER_AGENT, ENTRY_A); // pools over the stranger's counted stake
        (,, uint256 earned) = st.stakeOf(ROUTE_A, stranger);
        assertGt(earned, 0);
        _unb(builder, 2 * K);
        vm.prank(builder);
        st.stakeOn(ROUTE_B, 2 * K); // a bond that opens a proof (`MIN_BACKING_BOND`)
        uint64 e = s.epoch();
        vm.prank(address(st.court()));
        (uint32 k,) = st.convict(builder, ROUTE_A, ENTRY_A, e, e + 7);
        st.register(ROUTE_A, stranger, k);
        (, uint256 held,) = st.frozenOf(ROUTE_A, k, stranger);
        assertEq(held, earned);
        _convictStranger("own6");
        _decide(k, true);
        st.unfreeze(ROUTE_A, k, stranger);
        (,,, uint256 pool_) = st.routePool(ROUTE_A);
        assertEq(pool_, 0, "nothing goes back to the route's pool");
        // It reaches the burn buffer with the next collection, as a burned backer's earnings do.
        uint256 before = s.burnBuffer();
        vm.prank(poster);
        s.collectPool(ROUTE_A);
        assertEq(s.burnBuffer() - before, held);
    }

    // ─────────────────────────────────────────── a void record takes nothing from a pool (R6.25 to R6.27)

    /// The builder's earned stake counts on route A, a line pays its pool, then the builder is convicted about route A:
    /// its record stops counting at once, what it earned there burns, and the route's next line, another contributor's,
    /// pays that contributor its whole share. On main 30% of the share went on into a pool nobody could collect from.
    function test_aProofsRouteStopsPayingTheConvictedWalletsWeight() public {
        _unb(builder, 100 * K);
        vm.prank(builder);
        st.stakeOn(ROUTE_A, 10 * K);
        bytes32 other = _id("entry-a2");
        _alsoList(builder2, other, _contentOf[ENTRY_A]);
        assertEq(s.entryRoute(other), ROUTE_A);
        _pay(stranger, STRANGER_AGENT, ENTRY_A); // a check by serving
        _warp(1);
        vm.prank(stranger);
        s.authorizeAgent(vm.addr(STRANGER_AGENT), 1_000 ether, 0);
        (uint256 counted,,,) = st.routePool(ROUTE_A);
        assertGt(counted, 0);

        uint64 e = s.epoch();
        vm.prank(address(st.court()));
        st.convict(builder, ROUTE_A, ENTRY_A, e, e + 7);
        (counted,,,) = st.routePool(ROUTE_A);
        assertEq(counted, 0, "no weight of the void record is left");

        (,,, uint256 heldBefore) = st.routePool(ROUTE_A);
        uint256 vestingBefore = s.vestingOf(builder2);
        (uint256 bondBefore,,,,) = s.bondOf(builder2);
        _pay(stranger, STRANGER_AGENT, other);
        (,,, uint256 heldAfter) = st.routePool(ROUTE_A);
        assertEq(heldAfter, heldBefore, "the pool takes nothing of the fee");
        uint256 share = _price() * 55 / 100;
        assertEq(s.vestingOf(builder2) - vestingBefore, share - share / 2, "the entry is paid the whole contributor share");
        (uint256 bondAfter,,,,) = s.bondOf(builder2);
        assertGt(bondAfter, bondBefore, "half of the whole share is withheld, as for any claim");
    }

    /// A proof names one route, and a wallet's other routes can't be walked in a bounded call: there the void weight
    /// stands until anyone clears it, and from then the pool pays the stake that really counts.
    function test_aVoidRecordOnAnotherRouteStopsTakingOnceCleared() public {
        _unb(builder, 100 * K);
        vm.prank(builder);
        st.stakeOn(ROUTE_B, 10 * K);
        _checkPay(builder, uint256(keccak256("builder-agent")), ENTRY_B, builder2, DOMAIN_B);
        _warp(1);
        vm.prank(stranger);
        s.authorizeAgent(vm.addr(STRANGER_AGENT), 1_000 ether, 0);
        (uint256 counted,,,) = st.routePool(ROUTE_B);
        assertGt(counted, 0);

        uint64 e = s.epoch();
        vm.prank(address(st.court()));
        st.convict(builder, ROUTE_A, ENTRY_A, e, e + 7);
        (uint256 still,,,) = st.routePool(ROUTE_B);
        assertEq(still, counted, "this route's books wait for a clear");

        st.clearVoid(ROUTE_B, builder);
        (counted,,,) = st.routePool(ROUTE_B);
        assertEq(counted, 0);
        (,,, uint256 heldBefore) = st.routePool(ROUTE_B);
        _pay(stranger, STRANGER_AGENT, ENTRY_B);
        (,,, uint256 heldAfter) = st.routePool(ROUTE_B);
        assertEq(heldAfter, heldBefore, "and the pool takes nothing of the next fee");
    }

    /// What cooled on a void record was forfeited: `checkOf` reads nothing there, so a client never tries a `release`
    /// that can only revert, and nothing reads forfeited stake as an exit.
    function test_aVoidRecordReadsNoCooling() public {
        _unb(builder, 100 * K);
        vm.startPrank(builder);
        st.stakeOn(ROUTE_B, 10 * K);
        st.unstakeFrom(ROUTE_B, 10 * K);
        vm.stopPrank();
        (,, uint256 cool,) = st.checkOf(ROUTE_B, builder);
        assertEq(cool, 10 * K);
        uint64 e = s.epoch();
        vm.prank(address(st.court()));
        st.convict(builder, ROUTE_A, ENTRY_A, e, e + 7);
        (,, uint256 afterCool, uint64 until) = st.checkOf(ROUTE_B, builder);
        assertEq(afterCool, 0);
        assertEq(until, 0);
        vm.prank(builder);
        vm.expectRevert(RoutePool.Forfeited.selector);
        st.release(ROUTE_B);
    }
}
