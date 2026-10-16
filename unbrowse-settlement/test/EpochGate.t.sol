// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Base} from "./utils/Base.sol";
import {Settlement} from "../src/Settlement.sol";
import {Split} from "../src/lib/Split.sol";

/// @notice Phase 1 build gate 1: over a full test epoch, payouts to contributors, escrow,
///         skill authors and the network equal redeemed vouchers to the unit.
contract EpochGateTest is Base {
    struct Item {
        uint8 agent; // 0 = agent1 (payer1), 1 = agent2 (payer2)
        address contributor;
        bytes32 domain;
        address skillAuthor; // address(0) when no skill was chosen
        uint256 amount;
        bool passed; // a failed mechanical check is free
    }

    address c1 = makeAddr("contributor1");
    address c2 = makeAddr("contributor2");
    address c3 = makeAddr("contributor3");
    address k1 = makeAddr("skillAuthor1");
    address siteOwner1 = makeAddr("siteOwner1");
    address siteOwner2 = makeAddr("siteOwner2");
    address verifierOps = makeAddr("replays");
    address operator = makeAddr("operator");
    bytes32 d1 = keccak256("shop.example");
    bytes32 d2 = keccak256("flights.example");

    mapping(address => uint256) owed;
    mapping(bytes32 => uint256) domainOwed;

    function _items() internal view returns (Item[] memory it) {
        it = new Item[](7);
        it[0] = Item(0, c1, d1, k1, 1_000_003, true); // call via skill
        it[1] = Item(0, c2, d1, address(0), 777_777, true); // call, no skill
        it[2] = Item(0, c1, d2, address(0), 12_345, false); // failed: free
        it[3] = Item(0, c3, d2, address(0), 3_333, true); // version fetch
        it[4] = Item(1, c2, d2, k1, 999_999, true);
        it[5] = Item(1, c3, d1, address(0), 5, true); // dust-sized call
        it[6] = Item(1, c1, d1, k1, 0.37 ether + 1, true);
    }

    function test_fullEpoch_payoutsEqualRedeemedToTheUnit() public {
        _authorize(payer1, agent1, 100 ether);
        _authorize(payer2, agent2, 100 ether);

        // ── epoch 0: agents use routes and sign running vouchers (off-chain)
        Item[] memory it = _items();
        uint256[2] memory cumulative;
        uint256 networkTotal;
        uint256 domainTotal;
        for (uint256 i; i < it.length; ++i) {
            if (!it[i].passed) continue;
            cumulative[it[i].agent] += it[i].amount;
            (uint256 con, uint256 web, uint256 skill, uint256 net) =
                Split.split(it[i].amount, it[i].skillAuthor != address(0));
            owed[it[i].contributor] += con;
            if (skill != 0) owed[it[i].skillAuthor] += skill;
            domainOwed[it[i].domain] += web;
            domainTotal += web;
            networkTotal += net;
        }
        uint256 redeemed = cumulative[0] + cumulative[1];

        // ── epoch job: build the roots
        address[4] memory accounts = [c1, c2, c3, k1];
        bytes32[] memory cLeaves = new bytes32[](4);
        uint256 contributorTotal;
        for (uint256 i; i < 4; ++i) {
            cLeaves[i] = s.contributorLeaf(accounts[i], owed[accounts[i]]);
            contributorTotal += owed[accounts[i]];
        }
        bytes32[] memory dLeaves = new bytes32[](2);
        dLeaves[0] = s.domainLeaf(d1, siteOwner1, domainOwed[d1]);
        dLeaves[1] = s.domainLeaf(d2, siteOwner2, domainOwed[d2]);
        uint256 replays = networkTotal * 40 / 100;
        bytes32[] memory nLeaves = new bytes32[](2);
        nLeaves[0] = s.networkLeaf(verifierOps, "replays", replays);
        nLeaves[1] = s.networkLeaf(operator, "operator", networkTotal - replays);

        Settlement.Roots memory r;
        r.contributorRoot = _root(cLeaves);
        r.contributorTotal = contributorTotal;
        r.domainRoot = _root(dLeaves);
        r.domainTotal = domainTotal;
        r.networkRoot = _root(nLeaves);
        r.networkTotal = networkTotal;
        r.dataHash = keccak256("epoch-0-data");

        Settlement.Voucher[] memory vs = new Settlement.Voucher[](2);
        bytes[] memory sigs = new bytes[](2);
        vs[0] = _voucher(agent1, payer1, 0, cumulative[0]);
        vs[1] = _voucher(agent2, payer2, 0, cumulative[1]);
        sigs[0] = _sign(agent1Pk, vs[0]);
        sigs[1] = _sign(agent2Pk, vs[1]);

        // ── epoch 1: post, co-sign, wait out the challenge window
        _warpToEpoch(1);
        vm.prank(poster);
        s.postEpoch(0, vs, sigs, r);
        (uint256 redeemedOnChain,,,,,,,,,,,,,) = s.epochs(0);
        assertEq(redeemedOnChain, redeemed);
        assertEq(s.credits(payer1), 1_000 ether - cumulative[0]);
        assertEq(s.credits(payer2), 1_000 ether - cumulative[1]);
        _openClaims(0);

        // ── everyone claims
        for (uint256 i; i < 4; ++i) {
            vm.prank(accounts[i]);
            s.claim(0, owed[accounts[i]], _proof(cLeaves, i));
        }
        s.claimEscrow(0, d1, siteOwner1, domainOwed[d1], _proof(dLeaves, 0));
        s.claimEscrow(0, d2, siteOwner2, domainOwed[d2], _proof(dLeaves, 1));
        s.claimNetwork(0, verifierOps, "replays", replays, _proof(nLeaves, 0));
        s.claimNetwork(0, operator, "operator", networkTotal - replays, _proof(nLeaves, 1));

        // ── after vesting, release the rest
        vm.warp(block.timestamp + 90 days);
        for (uint256 i; i < 4; ++i) {
            vm.prank(accounts[i]);
            s.release(0);
        }

        // ── the gate
        uint256 paid;
        for (uint256 i; i < 4; ++i) {
            assertEq(unb.balanceOf(accounts[i]), owed[accounts[i]], "contributor or author paid exactly");
            paid += unb.balanceOf(accounts[i]);
        }
        paid += unb.balanceOf(siteOwner1) + unb.balanceOf(siteOwner2);
        paid += unb.balanceOf(verifierOps) + unb.balanceOf(operator);
        assertEq(paid, redeemed, "payouts equal redeemed vouchers to the unit");
        assertEq(unb.balanceOf(address(s)), s.credits(payer1) + s.credits(payer2), "only credits remain");

        // the parts respect the split
        assertLe(networkTotal, redeemed / 10);
        assertLe(domainTotal, redeemed * 3 / 10);
        uint256 big = 0.37 ether + 1;
        assertEq(owed[k1], uint256(1_000_003) * 500 / 10_000 + uint256(999_999) * 500 / 10_000 + big * 500 / 10_000);
    }

    /// @dev For any set of items, per-item splits summed never exceed the aggregate caps the
    ///      contract enforces, and always sum back to the total.
    function testFuzz_splitAggregatesRespectCaps(uint96[8] memory amounts, uint8 skillMask) public pure {
        uint256 total;
        uint256 con;
        uint256 web;
        uint256 skl;
        uint256 net;
        for (uint256 i; i < 8; ++i) {
            (uint256 c, uint256 w, uint256 k, uint256 n) = Split.split(amounts[i], (skillMask >> i) & 1 == 1);
            assertEq(c + w + k + n, amounts[i]);
            total += amounts[i];
            con += c;
            web += w;
            skl += k;
            net += n;
        }
        assertEq(con + web + skl + net, total);
        assertLe(net, total * 1_000 / 10_000);
        assertLe(web, total * 3_000 / 10_000);
        assertLe(skl, total * 500 / 10_000);
    }
}
