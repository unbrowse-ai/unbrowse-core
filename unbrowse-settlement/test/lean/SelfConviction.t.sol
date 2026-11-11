// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {BountiesBase} from "./Bounties.t.sol";

/// A wallet can sign two listings of its own and reveal them: a conviction may be the fraudster's own choice. What it
/// costs the route's backers must then be bounded by what it costs the fraudster (R6.31 to R6.34, 10 November 2026).
/// `builder` is the fraudster (entry A on route A); `stranger` backs route A through entry A.
contract SelfConvictionTest is BountiesBase {
    uint256 constant BACKING = 100_000 ether;

    /// `stranger` stakes `BACKING` on route A, checks it through entry A, and earns on it from the poster's calls.
    function _backAndEarn() internal {
        _unb(stranger, BACKING);
        vm.prank(stranger);
        st.stakeOn(ROUTE_A, BACKING);
        _checkPay(stranger, STRANGER_AGENT, ENTRY_A, builder, DOMAIN);
        _warp(1);
        for (uint256 i; i < 5; ++i) {
            _pay(poster, POSTER_AGENT, ENTRY_A);
        }
    }

    function _convict() internal returns (uint32 k, uint256 own) {
        uint64 e = s.epoch();
        vm.prank(address(st.court()));
        (k, own) = st.convict(builder, ROUTE_A, ENTRY_A, e, e + 7);
    }

    /// A wallet with no bond, or a dust one, convicts itself: it loses what little it had, and no backer is frozen,
    /// burned or marked. Doing it again costs the same and does the same.
    function test_a_dust_bond_self_conviction_reaches_no_backer() public {
        _backAndEarn();
        (, , uint256 earnedBefore) = st.stakeOf(ROUTE_A, stranger);
        assertGt(earnedBefore, 0, "the backer has earned on the route");
        (uint32 k, uint256 own) = _convict();
        assertLt(own, 1_000 ether, "a dust bond");
        assertEq(k, 0, "no proof is opened against the backers");
        (uint256 staked,, uint256 earned) = st.stakeOf(ROUTE_A, stranger);
        assertEq(staked, BACKING, "nothing frozen");
        assertEq(earned, earnedBefore, "nothing held");
        assertFalse(st.marked(stranger));
    }

    /// With a bond that opens a proof, the backers lose at most what the fraudster loses even as its own reporter (75%
    /// of its bond) in all; each backer's held earnings burn in the share its stake does, the rest coming back; and its
    /// mark lasts that share of `fraud.mark_epochs`.
    function test_a_self_conviction_costs_backers_no_more_than_the_fraudster_loses() public {
        _unb(builder, 2 * K);
        vm.prank(builder);
        st.stakeOn(ROUTE_B, 2 * K);
        _backAndEarn();
        (uint32 k, uint256 own) = _convict();
        assertGe(own, 1_000 ether);
        assertGt(k, 0, "a proof is opened");
        (,,,,, uint256 cap) = st.proofOf(ROUTE_A, k);
        assertEq(cap, own * 7_500 / 10_000, "the bond less the reporter's share");

        st.register(ROUTE_A, stranger, k);
        (uint256 frozen, uint256 held,) = st.frozenOf(ROUTE_A, k, stranger);
        assertEq(frozen, BACKING);
        assertGt(held, 0);
        _warp(8);
        vm.prank(address(st.court()));
        st.decide(ROUTE_A, k, false);
        (, uint64 until,,,,) = st.proofOf(ROUTE_A, k);
        uint256 supply = unb.totalSupply();
        st.unfreeze(ROUTE_A, k, stranger);

        uint256 burned = supply - unb.totalSupply();
        assertEq(burned, cap, "the cap, all of it, and no more");
        assertLe(burned, own, "never more than the fraudster's own bond");
        (,, uint256 earned) = st.stakeOf(ROUTE_A, stranger);
        assertEq(earned, held - held * cap / frozen, "the held earnings burn in the stake's share; the rest is its own");
        (uint64 markedUntil,) = st.markOf(stranger);
        assertEq(markedUntil, until + uint64(90 * cap / frozen), "marked for the share of its stake the proof took");
    }

    /// Stake a proof froze and gave back leaves the bond only by cooling (R6.24), like any stake taken off a route: a
    /// spared backer can't withdraw it at once, out of reach of a proof about another of the route's entries. Spared, it
    /// is back on the route as it stood, and taking it off cools it.
    function test_unfrozen_stake_cools_before_it_leaves_the_bond() public {
        _unb(builder, 2 * K);
        vm.prank(builder);
        st.stakeOn(ROUTE_B, 2 * K);
        _backAndEarn();
        (uint32 k,) = _convict();
        st.register(ROUTE_A, stranger, k);
        _warp(8);
        vm.prank(address(st.court()));
        st.decide(ROUTE_A, k, true);
        st.unfreeze(ROUTE_A, k, stranger);
        assertEq(_staked(ROUTE_A, stranger), BACKING, "spared, it is back on the route");
        vm.prank(stranger);
        vm.expectRevert();
        s.unbond(1);
        vm.prank(stranger);
        st.unstakeFrom(ROUTE_A, BACKING);
        assertEq(st.cooling(stranger), BACKING, "taken off, it cools");
        (,,, uint64 coolUntil) = st.checkOf(ROUTE_A, stranger);
        assertEq(coolUntil, s.epoch() + s.unbondEpochs());
        vm.prank(stranger);
        vm.expectRevert();
        s.unbond(1);
        _warp(uint64(s.unbondEpochs()));
        vm.prank(stranger);
        st.release(ROUTE_A);
        vm.prank(stranger);
        s.unbond(BACKING);
        assertEq(unb.balanceOf(stranger), BACKING, "free once it has cooled");
    }
}
