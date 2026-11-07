// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {BountiesBase} from "./Bounties.t.sol";
import {Domains} from "../../src/lean/Domains.sol";

/// R4.15 item 2: a witness's own counted stake is checked again at the draw. A seat drawn for a wallet whose stake is off
/// its routes can't be answered, and a round short of a majority burns its requester's deposit.
contract DomainWitnessesTest is BountiesBase {
    Domains d;
    address asker;
    address[] ws;
    bytes32[] routes;

    function setUp() public override {
        super.setUp();
        d = s.domains();
        asker = _named("asker");
        usdc.faucet(asker, 1_000 ether);
        vm.prank(asker);
        usdc.approve(address(d), type(uint256).max);
    }

    /// `n` wallets, each with its own route, its stake on it counting and pledged.
    function _enlist(uint256 n) internal {
        for (uint256 i; i < n; ++i) {
            address w = _named(string.concat("w", vm.toString(i)));
            bytes32 id = _id(string.concat("wit", vm.toString(i)));
            _list(w, id, DOMAIN_B);
            bytes32 route = s.entryRoute(id);
            _unb(w, 100 * K);
            vm.prank(w);
            st.stakeOn(route, 10 * K);
            _pay(stranger, STRANGER_AGENT, id);
            vm.prank(w);
            unb.approve(address(d), type(uint256).max);
            ws.push(w);
            routes.push(route);
        }
        _warp(2);
        vm.prank(stranger);
        s.authorizeAgent(vm.addr(STRANGER_AGENT), 1_000 ether, 0);
        for (uint256 i; i < n; ++i) {
            vm.prank(ws[i]);
            d.enlist(10 * K, _route(i));
        }
    }

    function _route(uint256 i) internal view returns (bytes32[] memory rs) {
        rs = new bytes32[](1);
        rs[0] = routes[i];
    }

    function _unstake(uint256 i) internal {
        vm.prank(ws[i]);
        st.unstakeFrom(routes[i], 10 * K);
        assertLt(d.ownCounted(ws[i], _route(i)), 10 * K, "less counts than it pledged");
    }

    /// A request, and as many calls of `draw` as it takes.
    function _request() internal returns (uint256 rid) {
        vm.prank(asker);
        rid = d.requestDomain(DOMAIN, asker);
        (,,,,, uint64 seedB,,,,,,,,) = d.roundOf(rid);
        vm.roll(uint256(seedB) + 1);
        vm.setBlockhash(seedB, keccak256("seed"));
        for (uint256 i; i < 32; ++i) {
            (,,,, Domains.State state,,,,,,,,,) = d.roundOf(rid);
            if (state != Domains.State.Waiting) break;
            d.draw(rid);
        }
    }

    /// Every witness took its stake off after enlisting. None is drawn, so nobody holds a seat it can't answer from: the
    /// round ends with too few witnesses and its deposit comes back, rather than burning when nobody can commit.
    function test_aWitnessWhoseStakeIsCoolingIsNotDrawn() public {
        _enlist(5);
        for (uint256 i; i < 5; ++i) {
            _unstake(i);
        }
        uint256 before = usdc.balanceOf(asker);
        uint256 burned = s.burnBuffer();
        uint256 rid = _request();
        (,,,, Domains.State state,,,,,,,,,) = d.roundOf(rid);
        assertEq(uint8(state), uint8(Domains.State.Done), "too few witnesses");
        assertEq(usdc.balanceOf(asker), before, "the deposit comes back whole");
        assertEq(s.burnBuffer(), burned, "nothing burned");
    }

    /// A witness that took its stake off is passed over and the seat goes to one that can answer: all five drawn commit.
    function test_everyWitnessDrawnCanCommit() public {
        _enlist(6);
        _unstake(0);
        uint256 rid = _request();
        (,,,, Domains.State state,,,, address[5] memory drawn,,,,,) = d.roundOf(rid);
        assertEq(uint8(state), uint8(Domains.State.Drawn));
        for (uint256 i; i < 5; ++i) {
            assertTrue(drawn[i] != ws[0], "the wallet that took its stake off holds no seat");
            uint256 j = 1;
            while (ws[j] != drawn[i]) ++j;
            vm.prank(drawn[i]);
            d.commit(rid, bytes32(uint256(1)), _route(j));
        }
    }
}
