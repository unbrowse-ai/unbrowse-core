// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {BountiesBase} from "./Bounties.t.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";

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

    /// A request whose draw is seeded by `seed`, and as many calls of `draw` as it take.
    function _requestSeeded(bytes32 seed) internal returns (uint256 rid) {
        vm.prank(asker);
        rid = d.requestDomain(DOMAIN, asker);
        (,,,,, uint64 seedB,,,,,,,,) = d.roundOf(rid);
        vm.roll(uint256(seedB) + 1);
        vm.setBlockhash(seedB, seed);
        for (uint256 i; i < 32; ++i) {
            (,,,, Domains.State state,,,,,,,,,) = d.roundOf(rid);
            if (state != Domains.State.Waiting) break;
            d.draw(rid);
        }
    }

    /// One controller cannot hold two witness seats in a draw. `ws[0]` and an agent key that has signed for it are one
    /// party (`LeanSettlement.controllerOf`); with them, four other witnesses of equal pledge are enlisted, six in all
    /// for five seats. Whatever the seed, the draw seats exactly one of the pair and the four others. Without the rule
    /// two seats in three draws would go to the pair.
    function test_one_controller_cannot_hold_two_witness_seats_in_a_draw() public {
        _enlist(5);
        uint256 key = 0xC0FFEE; // a key no other wallet has used
        address agentWallet = vm.addr(key);
        _ownerKeys[agentWallet] = key;
        bytes32 agentEntry = _id("linked-agent-witness");
        _list(agentWallet, agentEntry, DOMAIN_B);
        bytes32 agentRoute = s.entryRoute(agentEntry);
        _unb(agentWallet, 100 * K);
        vm.prank(agentWallet);
        st.stakeOn(agentRoute, 10 * K);
        _pay(stranger, STRANGER_AGENT, agentEntry);
        vm.prank(agentWallet);
        unb.approve(address(d), type(uint256).max);
        // ws[0] grants the wallet as its agent key, and the key signs a voucher of ws[0]'s that is claimed: both sides
        // signed, so the chain links them.
        usdc.faucet(ws[0], 100 ether);
        vm.startPrank(ws[0]);
        usdc.approve(address(s), type(uint256).max);
        s.deposit(100 ether);
        s.authorizeAgent(agentWallet, 10 ether, 0);
        vm.stopPrank();
        _pay(ws[0], key, ENTRY_A);
        assertEq(s.controllerOf(agentWallet), ws[0], "the key's controller is the payer it signed for");
        _warp(2);
        bytes32[] memory rs = new bytes32[](1);
        rs[0] = agentRoute;
        vm.prank(agentWallet);
        d.enlist(10 * K, rs);

        for (uint256 j; j < 6; ++j) {
            uint256 snap = vm.snapshotState();
            uint256 rid = _requestSeeded(keccak256(abi.encode("seed", j)));
            (,,,, Domains.State state,,,, address[5] memory drawn,,,,,) = d.roundOf(rid);
            assertEq(uint8(state), uint8(Domains.State.Drawn), "five parties fill five seats");
            uint256 pair;
            for (uint256 i; i < 5; ++i) {
                if (drawn[i] == ws[0] || drawn[i] == agentWallet) ++pair;
            }
            assertEq(pair, 1, "one controller, one seat");
            vm.revertToState(snap);
        }
    }

    /// Two agent keys that have signed for one payer are that payer's: as witnesses they take one seat between them,
    /// though neither is a key of the other.
    function test_two_keys_of_one_payer_hold_one_witness_seat() public {
        _enlist(6);
        address payer = _named("one-controller");
        usdc.faucet(payer, 100 ether);
        vm.startPrank(payer);
        usdc.approve(address(s), type(uint256).max);
        s.deposit(100 ether);
        s.authorizeAgent(ws[0], 10 ether, 0);
        s.authorizeAgent(ws[1], 10 ether, 0);
        vm.stopPrank();
        _pay(payer, _ownerKeys[ws[0]], ENTRY_A);
        _pay(payer, _ownerKeys[ws[1]], ENTRY_A);
        assertEq(s.controllerOf(ws[0]), payer);
        assertEq(s.controllerOf(ws[1]), payer);
        for (uint256 j; j < 6; ++j) {
            uint256 snap = vm.snapshotState();
            uint256 rid = _requestSeeded(keccak256(abi.encode("keys", j)));
            (,,,, Domains.State state,,,, address[5] memory drawn,,,,,) = d.roundOf(rid);
            assertEq(uint8(state), uint8(Domains.State.Drawn));
            uint256 pair;
            for (uint256 i; i < 5; ++i) {
                if (drawn[i] == ws[0] || drawn[i] == ws[1]) ++pair;
            }
            assertEq(pair, 1, "one payer's keys, one seat");
            vm.revertToState(snap);
        }
    }

    /// `key` (a wallet with its own key) becomes `payer`'s agent key: `payer` grants it and it signs a voucher of
    /// `payer`'s that is claimed, so both sides signed for the join.
    function _keyOf(address payer, address key) internal {
        usdc.faucet(payer, 100 ether);
        vm.startPrank(payer);
        usdc.approve(address(s), type(uint256).max);
        s.deposit(100 ether);
        s.authorizeAgent(key, 10 ether, 0);
        vm.stopPrank();
        _pay(payer, _ownerKeys[key], ENTRY_A);
    }

    /// Whatever the seed, the wallets in `group` hold at most one seat between them, and over the seeds they hold one.
    function _oneSeat(address[] memory group, string memory tag) internal {
        uint256 held;
        for (uint256 j; j < 8; ++j) {
            uint256 snap = vm.snapshotState();
            uint256 rid = _requestSeeded(keccak256(abi.encode(tag, j)));
            (,,,, Domains.State state,,,, address[5] memory drawn,,,,,) = d.roundOf(rid);
            assertEq(uint8(state), uint8(Domains.State.Drawn), "enough parties fill five seats");
            uint256 seats;
            for (uint256 i; i < 5; ++i) {
                for (uint256 g; g < group.length; ++g) {
                    if (drawn[i] == group[g]) ++seats;
                }
            }
            assertLe(seats, 1, "one controller, one seat");
            held += seats;
            vm.revertToState(snap);
        }
        assertGt(held, 0, "the set is drawn at all");
    }

    /// The controller is the canonical root of the set the agent keys join, not a pointer one hop away. Two wallets that
    /// grant each other and each sign for the other, and a chain A <- B <- C (B a key of A, C a key of B, joined in
    /// the order that once left B and C apart from A), are one controller each: one witness seat per set, with five
    /// other witnesses enlisted.
    function test_witness_draw_rejects_reciprocal_and_transitive_agent_controllers() public {
        _enlist(9);
        // ws[0] and ws[1], each the other's key.
        _keyOf(ws[0], ws[1]);
        _keyOf(ws[1], ws[0]);
        assertEq(s.controllerOf(ws[0]), s.controllerOf(ws[1]), "reciprocal keys: one controller");
        // ws[2] <- ws[3] <- ws[4]: the key of a key, joined from the far end first.
        _keyOf(ws[3], ws[4]);
        _keyOf(ws[2], ws[3]);
        assertEq(s.controllerOf(ws[4]), s.controllerOf(ws[2]), "a chain: one controller");
        assertEq(s.controllerOf(ws[3]), s.controllerOf(ws[2]));
        address[] memory pair = new address[](2);
        (pair[0], pair[1]) = (ws[0], ws[1]);
        _oneSeat(pair, "reciprocal");
        address[] memory chain = new address[](3);
        (chain[0], chain[1], chain[2]) = (ws[2], ws[3], ws[4]);
        _oneSeat(chain, "chain");
        // And joining the two sets by one more key leaves one controller for all five.
        _keyOf(ws[1], ws[2]);
        for (uint256 i; i < 5; ++i) {
            assertEq(s.controllerOf(ws[i]), s.controllerOf(ws[0]), "one set, one root");
        }
    }

    /// FailureCap counts only paid use the chain can't link to the payer, by the canonical controller: a payer's line to
    /// the entry of a wallet at the far end of a key chain is its own use, and counts nothing.
    function test_failure_cap_links_transitive_agent_controllers() public {
        _enlist(3);
        _keyOf(ws[1], ws[2]); // ws[2] a key of ws[1]
        _keyOf(ws[0], ws[1]); // ws[1] a key of ws[0]
        bytes32 far = _id("wit2"); // ws[2]'s own entry
        uint64 e = s.epoch();
        vm.prank(ws[0]);
        s.authorizeAgent(vm.addr(0xFA11), 10 ether, 0);
        _pay(ws[0], 0xFA11, far);
        _warp(2);
        (uint256 lines,,) = s.failures().countsOf(ws[0], e + 2);
        assertEq(lines, 1, "only the line to the builder's entry (`_keyOf`) counts: one to its own set's entry is no paid use");
    }

    /// A witness the token won't pay (its issuer blocks the wallet) can't keep the round from ending: its fee burns and
    /// the round settles. A transfer that reverted used to revert `settle` for good, holding the binding, the deposit
    /// and every answer deposit with it.
    function test_a_recipient_that_cannot_be_paid_never_wedges_a_round() public {
        _enlist(5);
        uint256 rid = _request();
        (,,,, Domains.State st0,,,, address[5] memory drawn,,,,,) = d.roundOf(rid);
        assertEq(uint8(st0), uint8(Domains.State.Drawn));
        for (uint256 i; i < 5; ++i) {
            uint256 j;
            while (ws[j] != drawn[i]) ++j;
            bytes32 c = d.commitment(rid, drawn[i], asker, bytes32(i));
            vm.prank(drawn[i]);
            d.commit(rid, c, _route(j));
        }
        for (uint256 i; i < 5; ++i) {
            vm.prank(drawn[i]);
            d.reveal(rid, asker, bytes32(i));
        }
        uint256 fee = d.witnessFee();
        assertGt(fee, 0);
        vm.mockCallRevert(address(usdc), abi.encodeWithSelector(IERC20.transfer.selector, drawn[0], fee), "blocked");
        uint256 buffer = s.burnBuffer();
        d.settle(rid);
        (,,,, Domains.State state,,,,,,,,,) = d.roundOf(rid);
        assertEq(uint8(state), uint8(Domains.State.Done), "the round ends");
        assertEq(s.burnBuffer() - buffer, fee, "the fee it couldn't pay burns");
    }
}
