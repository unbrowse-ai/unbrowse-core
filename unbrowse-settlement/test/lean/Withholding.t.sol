// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {BountiesBase} from "./Bounties.t.sol";

/// Half of every claim of a wallet that lists is withheld (R6.8, R6.9). What a line earned was earned when it was signed,
/// so whether its wallet lists is read at the line's epoch, and no order of `leave`, claim and `relistEntry` changes it.
/// A line's contributor share is all its route pool's (docs/STAKE-ROUTES.md rule 1), so a listing wallet's claims on a
/// line are its serving share: these lines are served by their entries' own listers.
contract WithholdingTest is BountiesBase {
    /// What `w` has from its claims: USDC vesting and UNB staked.
    function _take(address w) internal view returns (uint256 vesting, uint256 bond) {
        vesting = s.vestingOf(w);
        (bond,,,,) = s.bondOf(w);
    }

    /// `x` again, its one line naming `server` as what served it, signed anew.
    function _served(Paid memory x, address server) internal view returns (Paid memory) {
        address[] memory holders = new address[](1);
        holders[0] = server;
        x.line.holders = holders;
        x.v.receiptsRoot = s.lineLeaf(x.line);
        (uint8 sv, bytes32 r, bytes32 ss) = vm.sign(STRANGER_AGENT, s.voucherDigest(x.v));
        x.sig = abi.encodePacked(r, ss, sv);
        return x;
    }

    /// The whole dodge, as one transaction could make it: a line is signed, the wallet leaves, the claim lands and it
    /// lists again. It ends exactly where the wallet that stayed ends.
    function test_leavingForTheLengthOfAClaimWithholdsTheSameHalf() public {
        _claim(_served(_sign(stranger, STRANGER_AGENT, ENTRY_A, _price(), true, 0), builder));
        (uint256 vesting, uint256 bond) = _take(builder);
        assertGt(bond, 0, "the wallet that stayed has half staked");

        Paid memory x = _served(_sign(stranger, STRANGER_AGENT, ENTRY_B, _price(), true, 0), builder2);
        vm.prank(builder2);
        s.leave();
        _claim(x);
        vm.prank(builder2);
        s.relistEntry(ENTRY_B);

        (uint256 dodged, uint256 staked) = _take(builder2);
        assertEq(dodged, vesting, "no more vests than for the wallet that stayed");
        assertGt(staked, 0, "and half is staked");
        assertEq(_staked(ROUTE_B, builder2), staked, "on the line's route");
    }

    /// A wallet that really leaves is withheld on what it earned while it listed, up to the close of the claim window.
    function test_aLineSignedBeforeLeavingIsWithheldWhenClaimedInTheNextEpoch() public {
        Paid memory x = _served(_sign(stranger, STRANGER_AGENT, ENTRY_B, _price(), true, 0), builder2);
        _warp(1);
        vm.prank(builder2);
        s.leave();
        _claim(x);
        (uint256 vesting, uint256 bond) = _take(builder2);
        uint256 share = _price() * 5 / 100;
        assertGt(bond, 0, "withheld though the wallet left before the claim");
        assertEq(vesting, share - share / 2, "and half of the serving share vests");
    }

    /// Stepping out is no way round for a server's share either, the other claim a listing wallet makes.
    function test_aListingServersShareIsWithheldAcrossTheSameSteps() public {
        Paid memory x = _served(_sign(stranger, STRANGER_AGENT, ENTRY_A, _price(), true, 0), builder2);
        vm.prank(builder2);
        s.leave();
        _claim(x);
        (uint256 vesting, uint256 bond) = _take(builder2);
        uint256 share = _price() * 5 / 100;
        assertGt(bond, 0, "the share is withheld");
        assertEq(vesting, share - share / 2, "and half vests");
    }

    /// A wallet that left is a wallet that doesn't list: what it earns from a line signed after that is paid whole.
    function test_aLineSignedAfterTheWalletLeftIsPaidWhole() public {
        vm.prank(builder2);
        s.leave();
        _warp(1);
        vm.prank(stranger);
        s.authorizeAgent(vm.addr(STRANGER_AGENT), 1_000 ether, 0);
        _claim(_served(_sign(stranger, STRANGER_AGENT, ENTRY_B, _price(), true, 0), builder2));
        (uint256 vesting, uint256 bond) = _take(builder2);
        assertEq(bond, 0, "nothing withheld");
        assertEq(vesting, _price() * 5 / 100, "the whole serving share vests");
    }

    /// A wallet that never listed was never withheld, and an epoch of zero in its record reads as nothing.
    function test_aWalletThatNeverListedIsNotReadAsHavingLeft() public {
        address server = _named("server");
        _claim(_served(_sign(stranger, STRANGER_AGENT, ENTRY_A, _price(), true, 0), server));
        (uint256 vesting, uint256 bond) = _take(server);
        assertEq(bond, 0);
        assertEq(vesting, _price() * 5 / 100);
    }

    /// Pool earnings have no line, so they are read in the epoch they are collected: collecting them whole takes a whole
    /// epoch out of the live set, not a moment.
    function test_collectingInTheEpochOfLeavingIsWithheld() public {
        _unb(builder2, 100 * K);
        vm.prank(builder2);
        st.stakeOn(ROUTE_B, 10 * K);
        _pay(stranger, STRANGER_AGENT, ENTRY_B); // a check, by serving: its stake counts from the close
        _warp(1);
        vm.prank(stranger);
        s.authorizeAgent(vm.addr(STRANGER_AGENT), 1_000 ether, 0);
        _pay(stranger, STRANGER_AGENT, ENTRY_B); // pools over the counted stake
        (,, uint256 earned) = st.stakeOf(ROUTE_B, builder2);
        assertGt(earned, 0);
        uint256 before = s.vestingOf(builder2);
        uint256 staked = _staked(ROUTE_B, builder2);
        vm.startPrank(builder2);
        st.unstakeFrom(ROUTE_B, staked);
        s.leave();
        s.collectPool(ROUTE_B);
        s.relistEntry(ENTRY_B);
        vm.stopPrank();
        assertEq(s.vestingOf(builder2) - before, earned - earned / 2, "half of it vests, as for a wallet that stayed");
        assertGt(_staked(ROUTE_B, builder2), 0, "and half is staked back on the route");
    }
}
