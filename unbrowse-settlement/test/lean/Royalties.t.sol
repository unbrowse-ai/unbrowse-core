// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ListingsBase} from "./Listings.t.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {Listings} from "../../src/lean/Listings.sol";
import {Royalties} from "../../src/lean/Royalties.sol";
import {RoyaltyUnits} from "../../src/lean/RoyaltyUnits.sol";

/// Spec §96: an entry's credit becomes royalty units its lister can sell (R2.18a, R6.25).
contract RoyaltiesTest is ListingsBase {
    Royalties r;
    address bob = makeAddr("bob");
    bytes32 id;
    Listings.Shown shown;

    function setUp() public override {
        super.setUp();
        r = s.royalties();
        shown = _postOne(ALICE_PK, CONTENT);
        id = _id(CONTENT);
    }

    /// Past the credit window: `CREDIT_FINAL_EPOCHS` after the first claim opened it.
    function _final() internal {
        vm.warp(vm.getBlockTimestamp() + uint256(ls.CREDIT_FINAL_EPOCHS() + 1) * EPOCH);
    }

    function _line(uint256 amount) internal {
        _claimWith(_none(), id, amount);
    }

    function test_madeBySettlement_andNamesIt() public view {
        assertEq(address(r.settlement()), address(s));
        assertEq(r.UNITS(), 1_000_000 ether, "royalty.units");
    }

    function test_beforeTheCreditIsFinal_noUnits_andTheContributorIsPaidAsBefore() public {
        uint256 before = earned(alice);
        _claimWith(_one(shown), id, 1 ether);
        uint256 share = earned(alice) - before;
        assertGt(share, 0);
        assertEq(r.unitsOf(id), address(0), "no units while the credit can move");
        assertFalse(ls.creditFinal(id));
        vm.warp(vm.getBlockTimestamp() + uint256(ls.CREDIT_FINAL_EPOCHS() - 1) * EPOCH);
        assertFalse(ls.creditFinal(id), "still inside the window");
        _final();
        assertTrue(ls.creditFinal(id));
    }

    function test_theFirstLineAfterFinal_mintsUnitsStakedForTheContributor_andTheyTakeTheEntryShare() public {
        uint256 before = earned(alice);
        _claimWith(_one(shown), id, 1 ether);
        uint256 share = earned(alice) - before;
        _final();

        before = earned(alice);
        _line(1 ether);
        assertEq(earned(alice), before, "the entry share no longer goes to the contributor's claim");
        RoyaltyUnits u = RoyaltyUnits(r.unitsOf(id));
        assertTrue(address(u) != address(0));
        assertEq(u.totalSupply(), r.UNITS());
        assertEq(u.balanceOf(address(r)), r.UNITS(), "minted staked");
        assertEq(u.entryId(), id);
        assertEq(r.stakedOf(id, alice), r.UNITS());
        assertApproxEqAbs(r.earned(id, alice), share, 1, "the same entry share, now owed to the staked units");

        // The holder's claim is paid by Settlement, withheld and vested like any claim.
        before = earned(alice);
        vm.prank(alice);
        uint256 got = r.claim(id);
        assertEq(got, r.earned(id, alice) + got);
        assertApproxEqAbs(earned(alice) - before, share, 1);
        assertEq(r.earned(id, alice), 0);
    }

    function test_soldUnits_earnForWhoeverStakesThem_andUnstakedUnitsEarnNothing() public {
        _claimWith(_one(shown), id, 1 ether);
        _final();
        _line(1 ether);
        RoyaltyUnits u = RoyaltyUnits(r.unitsOf(id));
        uint256 half = r.UNITS() / 2;
        uint256 quarter = r.UNITS() / 4;
        vm.startPrank(alice);
        r.claim(id);
        r.unstake(id, half);
        u.transfer(bob, quarter); // sold; alice keeps a quarter unstaked
        vm.stopPrank();
        vm.startPrank(bob);
        u.approve(address(r), quarter);
        r.stake(id, quarter);
        vm.stopPrank();
        assertEq(r.totalStaked(id), half + quarter);

        _line(3 ether);
        uint256 a = r.earned(id, alice);
        uint256 b = r.earned(id, bob);
        assertGt(b, 0);
        assertApproxEqAbs(a, 2 * b, 2, "staked half against staked quarter: 2 to 1");
        assertEq(u.balanceOf(alice), quarter, "held, not staked: earns nothing");

        // A holder that never listed joins when its claim is paid, so its claim is withheld like the lister's.
        (,,, bool joinedBefore,) = s.bondOf(bob);
        assertFalse(joinedBefore);
        uint256 before = earned(bob);
        vm.prank(bob);
        r.claim(id);
        (,,, bool joined,) = s.bondOf(bob);
        assertTrue(joined, "every holder's claim is withheld (spec 96 item 4)");
        assertApproxEqAbs(earned(bob) - before, b, 1);
    }

    function test_withNoUnitsStaked_theContributorIsPaidAsBefore() public {
        _claimWith(_one(shown), id, 1 ether);
        _final();
        _line(1 ether);
        vm.startPrank(alice);
        r.claim(id);
        r.unstake(id, r.UNITS());
        vm.stopPrank();
        uint256 before = earned(alice);
        _line(1 ether);
        assertGt(earned(alice), before, "nobody stakes: the credited contributor is paid");
        assertEq(r.earned(id, alice), 0);
    }

    /// Anyone may show a signed listing before its first claim. That credits the entry without opening its window, so
    /// the first paid line opens it, and its units still come once the credit is final.
    function test_aListingShownBeforeAnyClaim_stillReachesFinal_fromItsFirstPaidLine() public {
        vm.prank(mallory);
        ls.show(_one(shown));
        (address credited,,) = ls.placeOf(id);
        assertEq(credited, alice);
        vm.warp(vm.getBlockTimestamp() + uint256(ls.CREDIT_FINAL_EPOCHS() + 3) * EPOCH);
        assertFalse(ls.creditFinal(id), "no window opened yet: the credit can still move");
        uint256 before = earned(alice);
        _line(1 ether);
        assertGt(earned(alice), before, "the first paid line pays the contributor and opens the window");
        assertEq(r.unitsOf(id), address(0));
        assertFalse(ls.creditFinal(id));
        _final();
        assertTrue(ls.creditFinal(id));
        _line(1 ether);
        assertEq(r.stakedOf(id, alice), r.UNITS(), "units, once the window it opened has closed");
    }

    function test_onlySettlementOffers_andOnlyRoyaltiesPays() public {
        vm.expectRevert(Royalties.NotSettlement.selector);
        r.take(id, alice, 1, true);
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.payRoyalty(alice, id, 1);
        vm.expectRevert(Listings.NotRoyalties.selector);
        ls.finalOrOpen(id);
        vm.expectRevert(Royalties.NotMinted.selector);
        r.stake(id, 1);
        vm.prank(alice);
        vm.expectRevert(Royalties.TooMuch.selector);
        r.unstake(id, 1);
    }

    function test_theUnitsTokenCantBeInitialisedTwice() public {
        _claimWith(_one(shown), id, 1 ether);
        _final();
        _line(1 ether);
        RoyaltyUnits u = RoyaltyUnits(r.unitsOf(id));
        vm.expectRevert(RoyaltyUnits.AlreadyInitialized.selector);
        u.initialize(id, "x", "x", 1, address(this));
        RoyaltyUnits impl = RoyaltyUnits(r.implementation());
        vm.expectRevert(RoyaltyUnits.AlreadyInitialized.selector);
        impl.initialize(id, "x", "x", 1, address(this));
    }

    /// Holders together are never owed more than their units took, however the units are split and staked.
    function testFuzz_holdersAreOwedAtMostWhatTheUnitsTook(uint96 sold, uint96 a1, uint96 a2) public {
        _claimWith(_one(shown), id, 1 ether);
        _final();
        uint256 x = bound(a1, 1e6, 100 ether);
        uint256 y = bound(a2, 1e6, 100 ether);
        uint256 before = earned(alice);
        _line(x);
        uint256 took1 = r.earned(id, alice);
        assertEq(earned(alice), before);
        uint256 q = bound(sold, 1, r.UNITS() - 1);
        RoyaltyUnits u = RoyaltyUnits(r.unitsOf(id));
        vm.startPrank(alice);
        r.unstake(id, q);
        u.transfer(bob, q);
        vm.stopPrank();
        vm.startPrank(bob);
        u.approve(address(r), q);
        r.stake(id, q);
        vm.stopPrank();
        // What the second line takes is the same entry share a contributor would have been paid: 55% of it here.
        _line(y);
        uint256 owed = r.earned(id, alice) + r.earned(id, bob);
        uint256 shares = took1 + y * 55 / 100;
        assertLe(owed, shares);
        assertLe(shares - owed, 2, "rounding dust only");
    }
}
