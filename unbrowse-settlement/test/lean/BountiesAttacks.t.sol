// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {BountiesBase} from "./Bounties.t.sol";
import {Bounties} from "../../src/lean/Bounties.sol";

/// Attacks on the plain pledge, released by each pledger's own use, each named for the property that stops it.
contract BountiesAttacksTest is BountiesBase {
    /// The attack that retired the 25-payer release: a builder prices its route at a millionth of a dollar and pays it
    /// from 25 fresh wallets, so a count of payers would release every pledge on the site for 25 USDC-millionths. Under
    /// the release by each pledger's own use, none of it releases anything.
    function test_fakePayersAtADustPriceReleaseNothing() public {
        _pledge(poster, DOMAIN, 100 * K);
        _pledge(stranger, DOMAIN, 50 * K);
        vm.prank(builder);
        s.setFee(1); // 0.000001 USDC at six decimals; one unit here
        for (uint256 i; i < 25; ++i) {
            address w = _named(string.concat("sybil-", vm.toString(i)));
            _payer(w, uint256(keccak256(abi.encode("sybil-agent", i))));
            _payAmount(w, _agentOf[w], ENTRY_A, 1);
        }
        assertEq(b.openOn(SITE), 150 * K, "every pledge still open");
        assertEq(_staked(ROUTE_A, builder), 0, "the builder took nothing");
    }

    /// Nobody can tie a pledge to a wallet that didn't sign the link: a griefer that pledges dust on a busy payer's
    /// sites, so each of its claims would carry a release, is refused.
    function test_aPledgeCantNameAPayerThatDidntSignTheLink() public {
        _unb(stranger, 1 ether);
        vm.prank(stranger);
        vm.expectRevert(Bounties.BadLink.selector);
        b.pledge(DOMAIN, 1, poster, "");
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(_ownerKeys[stranger], b.linkDigest(stranger, poster));
        vm.prank(stranger);
        vm.expectRevert(Bounties.BadLink.selector);
        b.pledge(DOMAIN, 1, poster, abi.encodePacked(r, ss, v)); // its own signature, not the payer's
    }

    /// A link a payer signed for one pledger can't be replayed by another: the digest names the pledger.
    function test_aLinkNamesItsPledger() public {
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(_ownerKeys[poster], b.linkDigest(builder, poster));
        _unb(stranger, 1 ether);
        vm.prank(stranger);
        vm.expectRevert(Bounties.BadLink.selector);
        b.pledge(DOMAIN, 1, poster, abi.encodePacked(r, ss, v));
    }

    /// A pledger can't take a route and then pull its pledge: while the route's entry is live the pledge can't be
    /// withdrawn, and its first counting use releases it.
    function test_aPledgerCantUseTheRouteAndPullItsPledge() public {
        _pledge(poster, DOMAIN, 10 * K);
        vm.prank(poster);
        vm.expectRevert(Bounties.SiteLive.selector);
        b.withdraw(SITE, poster);
        _use(poster, ENTRY_A);
        assertEq(_staked(ROUTE_A, builder), 4 * K);
        vm.prank(poster);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.withdraw(SITE, poster);
    }

    /// A line for nothing, or for less than the entry's fee, counts for nothing (R4.33): it is claimed and paid as it
    /// says, and releases nothing. One at the fee releases.
    function test_aLineForLessThanTheFeeNeverReleases() public {
        _pledge(poster, DOMAIN, 10 * K);
        _payAmount(poster, POSTER_AGENT, ENTRY_A, 0);
        _payAmount(poster, POSTER_AGENT, ENTRY_A, _price() / 2);
        assertEq(_p(SITE, poster).open, 10 * K);
        _use(poster, ENTRY_A);
        assertEq(_p(SITE, poster).open, 0);
    }

    /// A route's income from before any stake counted there can't be drained by a dust pledge: it stays in the route's
    /// pool, and a dust pledge's release moves dust alone.
    function test_aDustPledgeReleasesOnlyItself() public {
        for (uint256 i; i < 5; ++i) {
            _use(stranger, ENTRY_A);
        }
        uint256 idle = st.idleOf(ROUTE_A);
        address second = _named("builder-second-wallet");
        _payer(second, 0x5EC0);
        _pledge(second, DOMAIN, 1);
        _use(second, ENTRY_A);
        assertEq(_staked(ROUTE_A, second), 1, "its own dust, staked");
        assertEq(_staked(ROUTE_A, builder), 0, "40% of one is nothing");
        assertGe(st.idleOf(ROUTE_A), idle, "the pool's earlier income still in the pool");
    }
}
