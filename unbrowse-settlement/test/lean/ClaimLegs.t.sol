// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {PricedTerms} from "../utils/PricedTerms.sol";
import {ReentrancyGuardTransient} from "@openzeppelin/contracts/utils/ReentrancyGuardTransient.sol";
import {LeanClaims} from "../utils/LeanClaims.sol";
import {HostileCoins} from "../utils/HostileCoins.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {Listings, IIdentityRegistry} from "../../src/lean/Listings.sol";
import {ICoinFetch, ICoinStakes, ICoinBounties} from "../../src/coins/ICoins.sol";
import {TestZone} from "./fixtures/TestZone.sol";

/// @notice The three calls a claim makes into the coin contracts, against a coin set that misbehaves on purpose
///         (`HostileCoins`): none can stop the claim's own payments, none can be starved of its gas by the claim's
///         sender, and none can come back into Settlement while the claim runs.
///
///         The rule, one for every leg: the leg gets all of its gas (`COUNT_GAS`, the route leg's, `NOTE_GAS`) or the
///         claim reverts whole with `LowGas`; whatever the leg does with that gas (succeed, revert, burn it all, revert
///         with a large payload), the claim stands, and a route share whose leg failed waits in Settlement for anyone to
///         send on.
contract ClaimLegsTest is LeanClaims {
    HostileCoins internal h;
    address internal payer = makeAddr("payer");
    address internal server = makeAddr("server");
    address internal stranger = makeAddr("stranger");
    address internal lister;
    bytes32 internal entryA;
    bytes32 internal domainA;
    uint256 internal constant FEE = 1e6;
    uint256 internal constant PRICE = 10 * FEE;
    uint256 internal constant ROUTE = PRICE * 65 / 100;
    uint256 internal constant SITE = PRICE * 30 / 100;
    uint256 internal constant BURN = PRICE - ROUTE - SITE;

    function setUp() public {
        _setUpTokens(6, 1_000_000e6, 100_000_000 ether);
        uint64 n = vm.getNonce(address(this));
        address settlementAt = vm.computeCreateAddress(address(this), n + 2);
        dm = new Domains(LeanSettlement(settlementAt), TestZone.anchors(), ESCROW_WAIT, EPOCH);
        h = new HostileCoins(settlementAt, address(usdc), address(unb), address(pool));
        s = new LeanSettlement(
            usdc,
            unb,
            EPOCH,
            pool,
            IIdentityRegistry(address(0)),
            dm,
            ICoinFetch(address(h)),
            ICoinStakes(address(h)),
            ICoinBounties(address(h))
        );
        lister = _wallet("lister");
        entryA = _list(lister, "entry-a", "shop.example", FEE);
        (, domainA,,) = s.entry(entryA);
        _deposit(payer, 1_000e6);
        _authorize(payer, agent, 1_000e6);
    }

    function _paidLine() internal returns (Batch memory) {
        return _batch(payer, agentPk, _one(_line(0, entryA, PRICE, true, server)));
    }

    function _key() internal view returns (bytes32) {
        return keccak256(abi.encode(entryA, payer));
    }

    /// @dev What Settlement owes, in USDC, by its own books.
    function _owes() internal view returns (uint256) {
        (uint256 bal,,) = s.account(payer);
        return bal + s.escrow(domainA) + s.burnBuffer() + s.heldRoute();
    }

    /// @dev The claim's own payments took place: the line is spent, the deposit paid it, the site and the burn have
    ///      their shares, and Settlement holds exactly what it owes.
    function _assertBooks() internal view {
        (uint256 bal,,) = s.account(payer);
        assertEq(bal, 1_000e6 - PRICE, "the deposit paid the line");
        assertEq(s.escrow(domainA), SITE, "the site's share is in its escrow");
        assertEq(s.burnBuffer(), BURN, "the burn's share is in the buffer");
        assertEq(usdc.balanceOf(address(s)), _owes(), "Settlement holds what it owes");
        assertEq(usdc.balanceOf(address(s)) + h.usdcHeld(), 1_000e6, "no USDC is lost or made");
    }

    // ─────────────────────────────────────────────────────────────── a leg that fails

    function test_a_well_behaved_set_hears_each_leg_once() public {
        _claim(_paidLine());
        _assertBooks();
        assertEq(h.calls(0), 1, "the bounties count the line");
        assertEq(h.counted(), PRICE, "at its whole price");
        assertEq(h.calls(1), 1, "the route leg runs");
        assertEq(h.received(), ROUTE, "with the route's 65%");
        assertEq(h.usdcHeld(), ROUTE, "sent before it is told");
        assertEq(h.calls(2), 1, "the stakes note the line");
        assertEq(s.heldRoute(), 0);
    }

    /// @notice Every leg, failing every way: the claim stands with its own payments made, a failed route share waits in
    ///         Settlement, and `LegFailed` says which leg failed.
    function test_no_leg_failing_any_way_stops_the_claim() public {
        HostileCoins.Mode[3] memory ways = [HostileCoins.Mode.Revert, HostileCoins.Mode.Spin, HostileCoins.Mode.Bomb];
        for (uint8 leg; leg < 3; ++leg) {
            for (uint256 w; w < 3; ++w) {
                uint256 snap = vm.snapshotState();
                h.setMode(leg, ways[w]);
                vm.expectEmit(true, true, true, true, address(s));
                emit LeanSettlement.LegFailed(leg, entryA, payer, leg == 1 ? ROUTE : 0);
                _claim(_paidLine());
                _assertBooks();
                if (leg == 1) {
                    assertEq(s.routeHeld(_key()), ROUTE, "the route share waits");
                    assertEq(s.heldRoute(), ROUTE);
                    assertEq(h.usdcHeld(), 0, "the transfer unwound with the call");
                } else {
                    assertEq(h.received(), ROUTE, "the other legs still ran");
                    assertEq(s.heldRoute(), 0);
                }
                vm.revertToState(snap);
            }
        }
    }

    function test_a_held_route_share_is_sent_on_by_anyone_once_its_leg_works() public {
        h.setMode(1, HostileCoins.Mode.Revert);
        _claim(_paidLine());
        assertEq(s.routeHeld(_key()), ROUTE);
        // Still failing: the send reverts whole and the share keeps waiting.
        vm.prank(stranger);
        vm.expectRevert();
        s.sendHeld(entryA, payer);
        assertEq(s.routeHeld(_key()), ROUTE);
        // Working: anyone sends it on, once.
        h.setMode(1, HostileCoins.Mode.Ok);
        vm.expectEmit(true, true, true, true, address(s));
        emit LeanSettlement.HeldSent(entryA, payer, ROUTE);
        vm.prank(stranger);
        s.sendHeld(entryA, payer);
        assertEq(s.routeHeld(_key()), 0);
        assertEq(s.heldRoute(), 0);
        assertEq(h.received(), ROUTE);
        assertEq(h.usdcHeld(), ROUTE);
        assertEq(usdc.balanceOf(stranger), 0, "the sender gets nothing");
        vm.expectRevert(LeanSettlement.ZeroAmount.selector);
        s.sendHeld(entryA, payer);
    }

    // ─────────────────────────────────────────────────────────────── starving a leg

    /// @notice Whatever gas a claim is sent with, either it reverts whole (nothing moves) or every leg got all of its
    ///         gas: nobody can send a claim that runs with a starved leg.
    function testFuzz_no_gas_limit_starves_a_leg(uint256 gasLimit) public {
        gasLimit = bound(gasLimit, 200_000, 4_000_000);
        Batch memory b = _paidLine();
        bytes memory data = abi.encodeCall(LeanSettlement.claimBatch, (b.vs, b.sigs, b.ls, b.ps));
        vm.prank(submitter);
        (bool ok, bytes memory why) = address(s).call{gas: gasLimit}(data);
        if (!ok) {
            // Reverted whole: LowGas, or out of gas before a floor was reached.
            assertTrue(why.length == 0 || bytes4(why) == LeanSettlement.LowGas.selector, "only LowGas or out of gas");
            (uint256 bal,,) = s.account(payer);
            assertEq(bal, 1_000e6, "nothing moved");
            assertEq(h.calls(0) + h.calls(1) + h.calls(2), 0);
            return;
        }
        assertEq(h.calls(0), 1);
        assertEq(h.calls(1), 1);
        assertEq(h.calls(2), 1);
        // Each leg found at least its allowance less the call's own overhead on entry.
        assertGe(h.leastGas(0), s.COUNT_GAS() - 10_000, "the count got its gas");
        assertGe(h.leastGas(2), s.NOTE_GAS() - 10_000, "the note got its gas");
        assertGe(
            h.leastGas(1), h.fetchGas() + h.fetchGas() / 32 + 300_000, "the route leg got the fetch's buy and more"
        );
    }

    /// @notice The gas a claim must be sent with: the floor of each leg in turn. Below it, `LowGas`; at it, every leg ran
    ///         with its whole allowance.
    function test_a_claim_short_of_any_legs_floor_reverts_low_gas() public {
        Batch memory b = _paidLine();
        bytes memory data = abi.encodeCall(LeanSettlement.claimBatch, (b.vs, b.sigs, b.ls, b.ps));
        // The least limit that succeeds, by bisection.
        uint256 lo = 100_000;
        uint256 hi = 6_000_000;
        while (hi - lo > 1) {
            uint256 mid = (lo + hi) / 2;
            uint256 snap = vm.snapshotState();
            vm.prank(submitter);
            (bool ok,) = address(s).call{gas: mid}(data);
            vm.revertToState(snap);
            if (ok) hi = mid;
            else lo = mid;
        }
        vm.prank(submitter);
        (bool okLo, bytes memory why) = address(s).call{gas: lo}(data);
        assertFalse(okLo);
        assertEq(bytes4(why), LeanSettlement.LowGas.selector, "one unit short is LowGas, not a starved leg");
        vm.prank(submitter);
        (bool okHi,) = address(s).call{gas: hi}(data);
        assertTrue(okHi);
        assertGe(h.leastGas(1), h.fetchGas() + h.fetchGas() / 32 + 300_000);
        emit log_named_uint("least gas limit for one line with every leg well behaved", hi);
    }

    /// @notice A leg that burns every unit it is given costs the claim that and no more.
    function test_legs_that_burn_their_gas_cost_the_claim_only_their_allowances() public {
        for (uint8 leg; leg < 3; ++leg) {
            h.setMode(leg, HostileCoins.Mode.Spin);
        }
        Batch memory b = _paidLine();
        uint256 g = gasleft();
        _claim(b);
        uint256 used = g - gasleft();
        uint256 route = h.fetchGas() + h.fetchGas() / 16 + s.ROUTE_OVERHEAD();
        assertLe(used, s.COUNT_GAS() + route + s.NOTE_GAS() + 400_000, "the allowances and the claim's own work");
        _assertBooks();
        assertEq(s.routeHeld(_key()), ROUTE);
    }

    // ─────────────────────────────────────────────────────────────── re-entry

    /// @notice A coin contract that calls back into Settlement, directly or through Listings, while a claim runs is
    ///         refused every time by Settlement's lock, before any check of the call's own; and it finds the claim's books
    ///         already settled. The same calls go through outside a claim.
    function test_no_coin_contract_can_reenter_settlement_mid_claim() public {
        // Give the hostile set a deposit, so a withdrawal request of its own would succeed outside a claim.
        usdc.faucet(address(h), 10e6);
        vm.startPrank(address(h));
        usdc.approve(address(s), 10e6);
        s.deposit(10e6);
        vm.stopPrank();
        // A second batch of the payer's, valid on its own.
        Batch memory other = _batch(payer, agentPk, _one(_line(7, entryA, PRICE, true, server)));
        bytes[] memory calls_ = new bytes[](8);
        calls_[0] = abi.encodeCall(LeanSettlement.claimBatch, (other.vs, other.sigs, other.ls, other.ps));
        calls_[1] = abi.encodeCall(LeanSettlement.requestWithdraw, (1e6));
        calls_[2] = abi.encodeCall(LeanSettlement.deposit, (1));
        calls_[3] = abi.encodeCall(LeanSettlement.relistEntry, (entryA));
        calls_[4] = abi.encodeCall(LeanSettlement.postRoot, (keccak256("a root")));
        calls_[5] = abi.encodeCall(LeanSettlement.authorizeAgent, (stranger, 1, 0));
        calls_[6] = abi.encodeCall(LeanSettlement.sendHeld, (entryA, payer));
        calls_[7] = abi.encodeCall(LeanSettlement.burnBatch, ());
        for (uint256 i; i < calls_.length; ++i) {
            h.addReentry(address(s), calls_[i]);
        }
        bytes memory show = _showCall();
        h.setProbe(address(s), abi.encodeWithSignature("burnBuffer()"));
        h.expectReason(ReentrancyGuardTransient.ReentrancyGuardReentrantCall.selector);
        h.warm(); // the mock's own reads of what to try, not Settlement's, would otherwise fill the smallest leg
        for (uint8 leg; leg < 3; ++leg) {
            uint256 snap = vm.snapshotState();
            // Listings, crediting a content through Settlement's `creditEntry`, is tried from the two larger legs: its
            // signature check and canonical domain alone outgrow the count's 300,000 after the eight direct calls.
            if (leg != 0) h.addReentry(address(s.listings()), show);
            h.setMode(leg, HostileCoins.Mode.Reenter);
            _claim(_paidLine());
            assertEq(h.calls(leg), 1, "the leg ran to its end");
            assertEq(h.reentered(), 0, "no call into Settlement went through");
            assertEq(h.refused(), leg == 0 ? 8 : 9);
            assertFalse(h.unexpected(), "every one refused by the lock, not by a check of its own");
            assertEq(uint256(h.seen(leg)), BURN, "the books were settled before any coin call");
            _assertBooksWithDeposit(10e6);
            vm.revertToState(snap);
        }
        // Outside a claim the same calls go through.
        vm.prank(address(h));
        s.requestWithdraw(1e6);
        vm.prank(address(h));
        s.postRoot(keccak256("another root"));
        vm.prank(submitter);
        s.claimBatch(other.vs, other.sigs, other.ls, other.ps);
    }

    function _assertBooksWithDeposit(uint256 extra) internal view {
        (uint256 bal,,) = s.account(payer);
        (uint256 hBal,,) = s.account(address(h));
        assertEq(bal, 1_000e6 - PRICE);
        assertEq(hBal, extra);
        assertEq(usdc.balanceOf(address(s)), bal + hBal + s.escrow(domainA) + s.burnBuffer() + s.heldRoute());
    }

    /// @dev `Listings.show` of a fresh content's listing, which credits it through Settlement's `creditEntry`.
    function _showCall() internal returns (bytes memory) {
        address rival = _wallet("rival");
        Listings L = s.listings();
        bytes memory t = PricedTerms.at(1);
        Listings.Listing memory fresh = Listings.Listing(
            "entry-z", "shop.example", "entry-z", vm.toLowercase(vm.toString(rival)), 1, "", keccak256(t)
        );
        bytes32 d = L.digest(fresh);
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(ownerKey[rival], d);
        bytes32 leaf = L.leafOf(d);
        s.postRoot(leaf);
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = Listings.Shown(fresh, abi.encodePacked(r, ss, v), leaf, 0, new bytes32[](0));
        return abi.encodeCall(Listings.show, (shown, PricedTerms.each(shown, t)));
    }

    /// `test/coins/audit3/NoteLineGas.t.sol` measures the dearest note against this number (audit round 3 L-1).
    function test_note_gas_is_what_the_stakes_test_assumes() public view {
        assertEq(s.NOTE_GAS(), 1_400_000);
    }
}
