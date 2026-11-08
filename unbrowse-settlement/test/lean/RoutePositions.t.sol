// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC721Errors, IERC20Errors} from "@openzeppelin/contracts/interfaces/IERC6093.sol";
import {BountiesBase} from "./Bounties.t.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RoutePool} from "../../src/lean/RoutePool.sol";
import {Checks} from "../../src/lean/Checks.sol";
import {Listings} from "../../src/lean/Listings.sol";
import {RoutePositions, PositionWallet} from "../../src/lean/RoutePositions.sol";

/// Route positions (docs/STAKE-ROUTES.md rule 10): stake of new UNB on one route, held by a wallet per NFT, that a
/// holder checks, collects from and can sell. Run on the bounties' harness, which deploys Settlement with its bounties
/// and lists `builder`'s ENTRY_A on ROUTE_A.
contract RoutePositionsTest is BountiesBase {
    uint256 constant HOLDER_AGENT = 0x401D;
    uint256 constant BUYER_AGENT = 0xB4E;
    uint256 constant STAKE = 100 ether;

    RoutePositions positions;
    address holder;
    address buyer;

    function setUp() public override {
        super.setUp();
        positions = new RoutePositions(s);
        holder = _named("holder");
        buyer = _named("buyer");
        _payer(holder, HOLDER_AGENT);
        _payer(buyer, BUYER_AGENT);
        _unbFor(holder, 10 * STAKE);
        _unbFor(buyer, 10 * STAKE);
    }

    function _unbFor(address who, uint256 amount) internal {
        unb.faucet(who, amount);
        vm.prank(who);
        unb.approve(address(positions), type(uint256).max);
    }

    function _mint(address who, uint256 amount) internal returns (uint256 id, address w) {
        vm.prank(who);
        (id, w) = positions.mint(ROUTE_A, amount);
    }

    /// `p` pays for one passed line on ENTRY_A from its own deposit, through its agent key `pk`, and submits it as the
    /// check of position `id`'s wallet (`Checks.check`, §73.5 item 5), with `signer`'s signature over the link.
    function _checkPosition(address p, uint256 pk, uint256 id, uint256 signerKey) internal {
        _checkPositionExpecting(p, pk, id, signerKey, bytes4(0));
    }

    function _checkPositionExpecting(address p, uint256 pk, uint256 id, uint256 signerKey, bytes4 err) internal {
        address w = positions.walletOf(id);
        Checks checker = st.checks();
        Paid memory x;
        x.line = LeanSettlement.Line(_ix++, ENTRY_A, _price(), true, new address[](0), 0);
        x.agent = vm.addr(pk);
        x.epoch = s.epoch();
        LeanSettlement.Voucher memory v = LeanSettlement.Voucher(
            p, x.agent, x.epoch, s.claimedOf(p, x.agent, x.epoch) + _price(), 0, 0, s.lineLeaf(x.line)
        );
        (uint8 sv, bytes32 r, bytes32 ss) = vm.sign(pk, s.voucherDigest(v));
        (uint8 lv, bytes32 lr, bytes32 ls_) = vm.sign(signerKey, checker.payerDigest(w, p));
        bytes memory link = abi.encode(p, abi.encodePacked(lr, ls_, lv));
        (Listings.Listing memory l, bytes memory lsig) = _listing(builder, ENTRY_A, DOMAIN);
        bytes memory terms = _terms(_price());
        vm.prank(p);
        if (err != bytes4(0)) vm.expectRevert(err);
        checker.check(v, abi.encodePacked(r, ss, sv), x.line, new bytes32[](0), w, link, l, lsig, terms);
    }

    /// The pool part of a line at the listed price: the whole contributor share (rule 1).
    function _poolPart() internal pure returns (uint256) {
        return _price() * 55 / 100;
    }

    function _earned(address w) internal view returns (uint256 e) {
        (,, e) = st.stakeOf(ROUTE_A, w);
    }

    // ─────────────────────────────────────────── mint, check, count, collect

    /// A position is stake in its wallet's name: it counts once the holder checks the route for it from its own payer
    /// wallet, and from the next epoch's close takes the route's pool. What the pool held before any stake counted is
    /// the route's bounty's, not the position's (rule 6). Its pay is in full, in USDC, at once.
    function test_aPositionMintedThenCheckedCountsAndCollects() public {
        (uint256 id, address w) = _mint(holder, STAKE);
        assertEq(positions.ownerOf(id), holder);
        assertEq(w, positions.walletOf(id), "the wallet's address is fixed by the id");
        assertEq(PositionWallet(w).tokenId(), id);
        (address pw, bytes32 route) = positions.positionOf(id);
        assertEq(pw, w);
        assertEq(route, ROUTE_A);
        (uint256 staked, bool counted,) = st.stakeOf(ROUTE_A, w);
        assertEq(staked, STAKE, "staked in the wallet's name");
        assertFalse(counted, "not before its check");
        assertEq(unb.balanceOf(address(positions)), 0, "the positions hold no UNB");
        assertEq(unb.balanceOf(w), 0, "nor the wallet: Settlement does");

        // A line before the check pays the pool, which holds it for the route's bounty: no stake counts.
        _pay(stranger, STRANGER_AGENT, ENTRY_A);
        assertEq(st.idleOf(ROUTE_A), _poolPart(), "held for the route's bounty");

        _checkPosition(holder, HOLDER_AGENT, id, _ownerKeys[holder]);
        (, counted,) = st.stakeOf(ROUTE_A, w);
        assertFalse(counted, "counts from the epoch's close");
        _warp(1);
        (, counted,) = st.stakeOf(ROUTE_A, w);
        assertTrue(counted, "checked and warm");

        for (uint256 i; i < 3; ++i) {
            _pay(stranger, STRANGER_AGENT, ENTRY_A);
        }
        uint256 e = _earned(w);
        assertApproxEqAbs(e, 3 * _poolPart(), 3, "the three lines since it counted, short of rounding");
        assertEq(st.idleOf(ROUTE_A), 2 * _poolPart(), "the two lines before it counted stay the bounty's");

        uint256 before = usdc.balanceOf(holder);
        vm.prank(holder);
        (uint256 collected, uint256 paid) = positions.collect(id);
        assertEq(collected, e);
        assertEq(paid, e, "paid at once, in full");
        assertEq(usdc.balanceOf(holder) - before, e, "to the holder, in USDC");
        assertEq(usdc.balanceOf(w), 0);
        assertEq(_unbHeld(w), STAKE, "no UNB bought into anything");

        vm.prank(holder);
        vm.expectRevert(RoutePositions.Nothing.selector);
        positions.collect(id);
    }

    /// A position's weight is fixed at its first check (R6.38, rule 4): unweighed before it, then the route's weight at
    /// the paid use the check found.
    function test_aPositionIsWeighedAtItsFirstCheck() public {
        (uint256 id, address w) = _mint(holder, STAKE);
        (uint256 weight,,) = st.weightOf(ROUTE_A, w);
        assertEq(weight, STAKE, "unweighed until checked");
        for (uint256 i; i < 50; ++i) {
            _pay(stranger, STRANGER_AGENT, ENTRY_A);
        }
        _checkPosition(holder, HOLDER_AGENT, id, _ownerKeys[holder]);
        (uint256 w1, uint256 paid,) = st.weightOf(ROUTE_A, w);
        assertEq(paid, 51 * _price(), "fifty lines and the check's own");
        assertEq(w1, STAKE * RoutePool.earlyMult(paid, 120_000, st.earlyHalflife()) / 10_000, "weighed at its check");
        assertLt(w1, STAKE * 12, "below twelve times: the route had been paid for");
    }

    // ─────────────────────────────────────────── transfers

    /// Fees earned before a sale and not yet collected go with the token to the new holder (Uniswap v3's shape). The
    /// check is the wallet's, so the buyer needs none of its own.
    function test_theNewHolderCollectsTheFeesThatBuiltUpBeforeTheTransfer() public {
        (uint256 id, address w) = _mint(holder, STAKE);
        _checkPosition(holder, HOLDER_AGENT, id, _ownerKeys[holder]);
        _warp(1);
        _pay(stranger, STRANGER_AGENT, ENTRY_A);
        _pay(stranger, STRANGER_AGENT, ENTRY_A);
        uint256 uncollected = _earned(w);
        assertGt(uncollected, 0);

        uint256 holderBefore = usdc.balanceOf(holder);
        vm.prank(holder);
        positions.transferFrom(holder, buyer, id);
        assertEq(positions.ownerOf(id), buyer);
        (uint256 staked, bool counted,) = st.stakeOf(ROUTE_A, w);
        assertEq(staked, STAKE, "a transfer moves nothing in the books");
        assertTrue(counted, "the check went with it");

        uint256 buyerBefore = usdc.balanceOf(buyer);
        vm.prank(buyer);
        (uint256 collected, uint256 paid) = positions.collect(id);
        assertEq(collected, uncollected, "the earnings not yet collected");
        assertEq(paid, uncollected);
        assertEq(usdc.balanceOf(buyer) - buyerBefore, uncollected);
        assertEq(usdc.balanceOf(holder), holderBefore, "the seller took nothing after the sale");
    }

    /// After a transfer the old holder can't act through the position, nor link a payer wallet to it for a check; and
    /// nobody can call a position's wallet but the positions contract.
    function test_theOldHolderCannotActAfterATransfer() public {
        (uint256 id, address w) = _mint(holder, STAKE);
        vm.prank(holder);
        positions.transferFrom(holder, buyer, id);

        vm.startPrank(holder);
        vm.expectRevert(RoutePositions.NotHolder.selector);
        positions.increase(id, 1 ether);
        vm.expectRevert(RoutePositions.NotHolder.selector);
        positions.decrease(id, 1 ether);
        vm.expectRevert(RoutePositions.NotHolder.selector);
        positions.withdraw(id);
        vm.expectRevert(RoutePositions.NotHolder.selector);
        positions.collect(id);
        vm.expectRevert(RoutePositions.NotHolder.selector);
        positions.burn(id);
        vm.expectRevert(abi.encodeWithSelector(IERC721Errors.ERC721InsufficientApproval.selector, holder, id));
        positions.transferFrom(buyer, holder, id);
        vm.stopPrank();

        // The old holder's link of its payer wallet no longer stands: the wallet answers for the token's owner now.
        _checkPositionExpecting(holder, HOLDER_AGENT, id, _ownerKeys[holder], Checks.BadSignature.selector);
        // The new holder's does.
        _checkPosition(buyer, BUYER_AGENT, id, _ownerKeys[buyer]);
        (uint64 last,,) = st.checkOf(ROUTE_A, w);
        assertEq(last, s.epoch(), "checked for the buyer");

        // The wallet takes orders only from the positions contract.
        vm.startPrank(holder);
        vm.expectRevert(PositionWallet.NotPositions.selector);
        PositionWallet(w).unstake(ROUTE_A, STAKE);
        vm.expectRevert(PositionWallet.NotPositions.selector);
        PositionWallet(w).withdraw(ROUTE_A, holder);
        vm.expectRevert(PositionWallet.NotPositions.selector);
        PositionWallet(w).collect(ROUTE_A, holder);
        vm.stopPrank();
    }

    // ─────────────────────────────────────────── cooling and burning

    /// Taking stake off a position stops it earning at once and cools it one epoch (`claims.unbond`); then the holder
    /// withdraws it. A position is burned only once nothing is left in it.
    function test_decreaseCoolsOneEpochThenWithdrawSendsTheUnbToTheHolder() public {
        (uint256 id, address w) = _mint(holder, STAKE);
        _checkPosition(holder, HOLDER_AGENT, id, _ownerKeys[holder]);
        _warp(1);
        vm.prank(holder);
        positions.decrease(id, 40 ether);
        (uint256 staked, bool counted,) = st.stakeOf(ROUTE_A, w);
        assertEq(staked, 60 ether);
        assertTrue(counted);
        assertEq(st.cooling(w), 40 ether, "cooling");
        uint256 before = _earned(w);
        _pay(stranger, STRANGER_AGENT, ENTRY_A);
        (uint256 total,,,) = st.routePool(ROUTE_A);
        (uint256 weight,,) = st.weightOf(ROUTE_A, w);
        assertEq(total, weight, "only what stayed counts: the 40 taken off stopped earning at once");
        assertGt(_earned(w), before);

        vm.startPrank(holder);
        vm.expectRevert(RoutePositions.Nothing.selector);
        positions.withdraw(id);
        _warp(UNBOND);
        before = unb.balanceOf(holder);
        assertEq(positions.withdraw(id), 40 ether, "one epoch later");
        assertEq(unb.balanceOf(holder) - before, 40 ether);
        assertEq(_unbHeld(w), 60 ether);

        vm.expectRevert(RoutePositions.NotEmpty.selector);
        positions.burn(id);
        positions.decrease(id, 60 ether);
        _warp(UNBOND);
        positions.withdraw(id);
        vm.expectRevert(RoutePositions.NotEmpty.selector);
        positions.burn(id); // earnings still to collect
        positions.collect(id);
        positions.burn(id);
        vm.stopPrank();
        vm.expectRevert(abi.encodeWithSelector(IERC721Errors.ERC721NonexistentToken.selector, id));
        positions.ownerOf(id);
    }

    /// `increase` before the first check is weighed at that check with the rest; after it, at the route's weight then.
    function test_increaseAddsNewUnbWeighedByTheRule() public {
        (uint256 id, address w) = _mint(holder, STAKE);
        vm.prank(holder);
        positions.increase(id, STAKE);
        _checkPosition(holder, HOLDER_AGENT, id, _ownerKeys[holder]);
        (uint256 w0, uint256 paid0,) = st.weightOf(ROUTE_A, w);
        assertEq(w0, 2 * STAKE * RoutePool.earlyMult(paid0, 120_000, st.earlyHalflife()) / 10_000, "both at the check");
        for (uint256 i; i < 50; ++i) {
            _pay(stranger, STRANGER_AGENT, ENTRY_A);
        }
        vm.prank(holder);
        positions.increase(id, STAKE);
        (uint256 w1,, uint256 mult) = st.weightOf(ROUTE_A, w);
        assertEq(w1 - w0, STAKE * mult / 10_000, "added after the check: the route's weight now");
        (uint256 staked,,) = st.stakeOf(ROUTE_A, w);
        assertEq(staked, 3 * STAKE);
    }

    // ─────────────────────────────────────────── bounty stake stays out

    /// A bounty's builder part is stake in the builder's own wallet (R8.10), not UNB it holds, and a position takes only
    /// UNB its holder sends: the builder can't make its bounty stake a position. Nor can a position's wallet become a
    /// builder: it signs nothing but the checks' payer link, so it can't sign a listing.
    function test_aBountysBuilderStakeCannotBePutIntoAPosition() public {
        uint256 id = _post(poster, 100 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _release(id, rid, ENTRY_A);
        uint256 earned = _staked(ROUTE_A, builder);
        assertEq(earned, 40 * K, "the builder's part, staked in its name");
        assertEq(unb.balanceOf(builder), 0, "nothing liquid");

        vm.prank(builder);
        unb.approve(address(positions), type(uint256).max);
        vm.prank(builder);
        vm.expectRevert(abi.encodeWithSelector(IERC20Errors.ERC20InsufficientBalance.selector, builder, 0, 1 ether));
        positions.mint(ROUTE_A, 1 ether);

        // With new UNB it may hold a position like anyone; its bounty stake stays where it was.
        _unbFor(builder, 1 ether);
        (uint256 pid, address w) = _mint(builder, 1 ether);
        assertEq(_staked(ROUTE_A, w), 1 ether, "only the new UNB");
        assertEq(_staked(ROUTE_A, builder), earned, "the bounty stake didn't move");
        assertEq(_unbHeld(builder), earned);

        // The position's wallet refuses to sign a listing, even one its holder signed for it.
        Listings.Listing memory l = Listings.Listing(
            "entry-c", DOMAIN, "entry-c", vm.toLowercase(vm.toString(w)), 1, "", keccak256(_terms(_price()))
        );
        bytes32 d = s.listings().digest(l);
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(_ownerKeys[builder], d);
        assertEq(
            PositionWallet(w).isValidSignature(d, abi.encode(builder, abi.encodePacked(r, ss, v))),
            bytes4(0xffffffff),
            "a position never lists"
        );
        assertEq(positions.ownerOf(pid), builder);
    }
}
