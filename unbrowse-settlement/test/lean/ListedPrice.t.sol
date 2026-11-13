// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {LeanClaims} from "../utils/LeanClaims.sol";
import {PricedTerms} from "../utils/PricedTerms.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {Listings} from "../../src/lean/Listings.sol";
import {ICoinBounties} from "../../src/coins/ICoins.sol";

/// @notice R4.33: a passed line counts (a check, a bounty use, the latest-passed flag, the credit window) only when it
///         pays at least the price its entry's signed listing lists, and at least one unit, and is paid by another
///         party. The price is read from the listing's terms as the entry is credited, and changes only when its
///         contributor lists it anew (`Listings.relist`), from the next epoch: a line already signed is judged by the
///         price it was signed at, never by one listed after it.
contract ListedPriceTest is LeanClaims {
    uint256 internal constant FEE = 1e6; // one USDC, Arc's 6 decimals
    uint256 internal constant LISTER_KEY_PK = 0x115E;

    address internal payer = makeAddr("payer");
    address internal server = makeAddr("server");
    address internal lister;
    address internal rival;
    bytes32 internal entryA;

    function setUp() public {
        _setUpLean(6, 1_000_000e6, 100_000_000 ether);
        lister = _wallet("lister");
        rival = _wallet("rival");
        entryA = _list(lister, "entry-a", "shop.example", FEE);
        _deposit(payer, 1_000e6);
        _authorize(payer, agent, 1_000e6);
    }

    // ─────────────────────────────────────────── helpers

    /// `who`'s listing of `content` for `domain` as `version` at `price`, under a root posted now; not shown.
    function _signedListing(address who, string memory content, string memory domain, uint256 price, uint64 version)
        internal
        returns (Listings.Shown memory x, bytes memory t)
    {
        Listings L = s.listings();
        t = PricedTerms.at(price);
        Listings.Listing memory l =
            Listings.Listing(content, domain, content, vm.toLowercase(vm.toString(who)), version, "", keccak256(t));
        bytes32 d = L.digest(l);
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(ownerKey[who], d);
        bytes32 leaf = L.leafOf(d);
        s.postRoot(leaf);
        x = Listings.Shown(l, abi.encodePacked(r, ss, v), leaf, 0, new bytes32[](0));
    }

    /// The lister lists entry A anew, as `version`, at `price`.
    function _relist(uint256 price, uint64 version) internal {
        (Listings.Shown memory x, bytes memory t) = _signedListing(lister, "entry-a", "shop.example", price, version);
        s.listings().relist(x, t);
    }

    function _nextEpoch() internal {
        vm.roll(vm.getBlockNumber() + EPOCH);
    }

    /// One passed line of `amount` on entry A, served by `server`, signed now by the payer's key.
    function _signLine(uint256 index, uint256 amount) internal returns (Batch memory) {
        return _batch(payer, agentPk, _one(_line(index, entryA, amount, true, server)));
    }

    function _counted() internal view returns (bool) {
        (bool passed,) = coinStakes.latestPassed(entryA, payer);
        return coinStakes.checked(entryA, payer) && passed;
    }

    // ─────────────────────────────────────────── a price listed after the line was signed

    /// A line signed at the listed price still counts when its contributor lists a higher price before it is claimed,
    /// in the same epoch or the next, and however many times the price moves meanwhile.
    function test_a_price_raised_after_signing_leaves_the_signed_line_counting() public {
        Batch memory b = _signLine(0, FEE);
        _relist(5 * FEE, 2);
        _nextEpoch();
        _relist(9 * FEE, 3);
        assertEq(s.priceAt(entryA, s.epoch() - 1), FEE, "the epoch it was signed in keeps its price");
        _claim(b);
        assertTrue(_counted(), "judged by the price it was signed at");
        assertEq(s.listings().paidUse(entryA), FEE, "and counted towards the credit window");
    }

    /// The other way: a line under the listed price that was signed stays uncounted when the price is lowered under
    /// it before the claim. A line signed once the lower price holds counts.
    function test_a_price_lowered_after_signing_leaves_the_signed_line_uncounted() public {
        _relist(3 * FEE, 2);
        _nextEpoch(); // 3 USDC holds from here
        Batch memory under = _signLine(0, FEE);
        _relist(FEE / 2, 3);
        _claim(under);
        assertFalse(_counted(), "signed under the price in force, it never counts");
        assertFalse(coinStakes.checked(entryA, payer));
        _nextEpoch();
        _claimLines(payer, _one(_line(1, entryA, FEE, true, server)));
        assertTrue(_counted(), "a line signed under the new price counts");
    }

    /// A new price holds from the next epoch, and the epoch before it keeps the old one: `priceAt` and `entry` read the
    /// schedule, and a second change in one epoch replaces the first.
    function test_a_new_price_holds_from_the_next_epoch() public {
        uint64 e = s.epoch();
        (Listings.Shown memory x, bytes memory t) = _signedListing(lister, "entry-a", "shop.example", 4 * FEE, 2);
        vm.expectEmit(true, false, false, true, address(s));
        emit LeanSettlement.EntryPriced(entryA, 4 * FEE, e + 1);
        s.listings().relist(x, t);
        _relist(6 * FEE, 3);
        (,, uint256 now_,) = s.entry(entryA);
        assertEq(now_, FEE, "this epoch keeps its price");
        assertEq(s.priceAt(entryA, e), FEE);
        assertEq(s.priceAt(entryA, e + 1), 6 * FEE, "the last change in an epoch is the one that holds");
        _nextEpoch();
        (,, now_,) = s.entry(entryA);
        assertEq(now_, 6 * FEE);
        _relist(2 * FEE, 4);
        _nextEpoch();
        assertEq(s.priceAt(entryA, e), FEE, "two epochs back");
        assertEq(s.priceAt(entryA, e + 1), 6 * FEE, "the last epoch");
        assertEq(s.priceAt(entryA, e + 2), 2 * FEE, "this one");
    }

    // ─────────────────────────────────────────── under the price, one unit, own party

    /// A line of one unit under the listed price is paid like any line but never counts: no check, no flag, no bounty
    /// use, nothing towards the credit window.
    function test_a_one_unit_line_under_the_listed_price_never_counts() public {
        vm.expectCall(
            address(coinBounties), abi.encodeCall(ICoinBounties.onCountingLine, (entryA, payer, 1)), uint64(0)
        );
        (uint256 before,,) = s.account(payer);
        _claimLines(payer, _one(_line(0, entryA, 1, true, server)));
        (uint256 left,,) = s.account(payer);
        assertEq(before - left, 1, "paid");
        assertFalse(coinStakes.checked(entryA, payer), "no check");
        (bool passed,) = coinStakes.latestPassed(entryA, payer);
        assertFalse(passed, "no flag");
        assertEq(s.listings().paidUse(entryA), 0, "nothing towards the window");
    }

    /// Any amount under the price never counts, and any at or above it counts.
    function testFuzz_a_line_counts_exactly_when_it_pays_the_listed_price(uint256 price, uint256 amount) public {
        price = bound(price, 1, 100e6);
        amount = bound(amount, 1, 200e6);
        bytes32 id = _list(lister, "entry-fuzz", "shop.example", price);
        _claimLines(payer, _one(_line(0, id, amount, true, server)));
        assertEq(coinStakes.checked(id, payer), amount >= price);
    }

    /// Terms that list no price, or a price of nothing, hold a line to one unit: a line of nothing never counts.
    function test_a_listing_with_no_price_holds_lines_to_one_unit() public {
        Listings L = s.listings();
        bytes memory t = '{"description":"a route","price":{"currency":"USDC","kind":"detail_fee"},"response":null}';
        Listings.Listing memory l =
            Listings.Listing("entry-free", "shop.example", "entry-free", vm.toLowercase(vm.toString(lister)), 1, "", keccak256(t));
        bytes32 d = L.digest(l);
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(ownerKey[lister], d);
        bytes32 leaf = L.leafOf(d);
        s.postRoot(leaf);
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = Listings.Shown(l, abi.encodePacked(r, ss, v), leaf, 0, new bytes32[](0));
        L.show(shown, PricedTerms.each(shown, t));
        bytes32 id = L.entryIdOf("entry-free");
        assertEq(s.priceAt(id, s.epoch()), 0);
        _claimLines(payer, _one(_line(0, id, 0, true, server)));
        assertFalse(coinStakes.checked(id, payer), "a line of nothing");
        _claimLines(payer, _one(_line(1, id, 1, true, server)));
        assertTrue(coinStakes.checked(id, payer), "one unit");
        bytes32 zero = _list(lister, "entry-zero", "shop.example", 0);
        _claimLines(payer, _one(_line(2, zero, 0, true, server)));
        assertFalse(coinStakes.checked(zero, payer), "a listed price of nothing is still a bar of one unit");
    }

    /// A line the contributor's own party pays counts for nothing, at the listed price or above.
    function test_a_line_its_own_party_pays_never_counts() public {
        uint256 listerKeyPk = LISTER_KEY_PK;
        _deposit(lister, 1_000e6);
        _authorize(lister, vm.addr(listerKeyPk), 1_000e6);
        _claim(_batch(lister, listerKeyPk, _one(_line(0, entryA, 10 * FEE, true, server))));
        assertFalse(coinStakes.checked(entryA, lister), "own party: no check");
        assertEq(s.listings().paidUse(entryA), 0);
    }

    // ─────────────────────────────────────────── who may price an entry, and with what

    /// Only a newer version of the contributor's own listing of the entry's content and site, under a posted root, on
    /// the terms it signed, prices it again; the listing it was priced from is never replayed.
    function test_relist_refuses_all_but_a_newer_listing_of_the_contributors_own() public {
        Listings L = s.listings();
        (Listings.Shown memory x, bytes memory t) = _signedListing(lister, "entry-a", "shop.example", 7 * FEE, 1);
        vm.expectRevert(Listings.NotNewer.selector);
        L.relist(x, t);
        _relist(7 * FEE, 2);
        (x, t) = _signedListing(lister, "entry-a", "shop.example", 1, 2);
        vm.expectRevert(Listings.NotNewer.selector);
        L.relist(x, t);

        (x, t) = _signedListing(rival, "entry-a", "shop.example", 1, 9);
        vm.expectRevert(Listings.NotContributor.selector);
        L.relist(x, t);

        (x, t) = _signedListing(lister, "entry-a", "news.example", 1, 9);
        vm.expectRevert(Listings.NotThisEntry.selector);
        L.relist(x, t);

        (x, t) = _signedListing(lister, "entry-a", "shop.example", 1, 9);
        vm.expectRevert(Listings.BadTerms.selector);
        L.relist(x, PricedTerms.at(2));

        (x, t) = _signedListing(lister, "entry-never-listed", "shop.example", 1, 9);
        vm.expectRevert(Listings.NotCredited.selector);
        L.relist(x, t);

        (x, t) = _signedListing(lister, "entry-a", "shop.example", 1, 9);
        x.root = keccak256("a root nobody posted");
        vm.expectRevert(Listings.NotPosted.selector);
        L.relist(x, t);

        (x, t) = _signedListing(lister, "entry-a", "shop.example", 1, 9);
        x.sig = abi.encodePacked(bytes32(uint256(1)), bytes32(uint256(2)), uint8(27));
        vm.expectRevert(Listings.BadSignature.selector);
        L.relist(x, t);

        assertEq(L.versionOf(entryA), 2);
        assertEq(s.priceAt(entryA, s.epoch() + 1), 7 * FEE, "only the accepted listing priced it");
    }

    /// Settlement takes a price only from `Listings`.
    function test_only_listings_prices_an_entry() public {
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.repriceEntry(entryA, 1, false);
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.creditEntry(entryA, lister, bytes32(0), 1);
    }

    /// Delisting and putting an entry back change no price.
    function test_delisting_and_relisting_the_entry_change_no_price() public {
        vm.startPrank(lister);
        s.delistEntry(entryA);
        s.relistEntry(entryA);
        vm.stopPrank();
        _nextEpoch();
        assertEq(s.priceAt(entryA, s.epoch()), FEE);
    }

    /// A credit moved to an earlier listing of another contributor takes that listing's price from the next epoch:
    /// lines signed under the copy's price are judged by it.
    function test_a_credit_moved_to_another_contributor_reprices_from_the_next_epoch() public {
        // The rival's later copy holds the credit of "entry-b" first; the lister's earlier listing then takes it back.
        (Listings.Shown memory original, bytes memory ot) = _signedListing(lister, "entry-b", "shop.example", 8 * FEE, 1);
        vm.roll(vm.getBlockNumber() + 3);
        bytes32 id = _list(rival, "entry-b", "shop.example", FEE);
        Batch memory b = _batch(payer, agentPk, _one(_line(0, id, FEE, true, server)));
        uint64 e = s.epoch();
        s.listings().correctCredit(original, ot);
        (address c,,,) = s.entry(id);
        assertEq(c, lister);
        assertEq(s.priceAt(id, e), FEE, "the epoch the copy was signed under keeps its price");
        assertEq(s.priceAt(id, e + 1), 8 * FEE, "the original's price from the next");
        _claim(b);
        assertTrue(coinStakes.checked(id, payer), "the signed line counts as it was signed");
        assertEq(s.listings().versionOf(id), 1);
    }

    /// The contributor's own earlier listing taking its credit back changes neither its price nor the version it was
    /// last priced from: an older listing never resets a newer price.
    function test_an_earlier_listing_of_its_own_keeps_the_price() public {
        (Listings.Shown memory early, bytes memory et) = _signedListing(lister, "entry-c", "shop.example", FEE, 1);
        vm.roll(vm.getBlockNumber() + 3);
        bytes32 id = _list(lister, "entry-c", "shop.example", FEE);
        (Listings.Shown memory x, bytes memory t) = _signedListing(lister, "entry-c", "shop.example", 4 * FEE, 2);
        s.listings().relist(x, t);
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = early;
        s.listings().show(shown, PricedTerms.each(shown, et));
        (address c, uint64 rootBlock,) = s.listings().placeOf(id);
        assertEq(c, lister);
        assertEq(rootBlock, s.rootBlock(early.root), "the earlier listing holds it");
        assertEq(s.listings().versionOf(id), 2, "priced from version 2 still");
        assertEq(s.priceAt(id, s.epoch() + 1), 4 * FEE);
    }

    /// A listed price beyond what `uint96` holds is kept as the most it holds: no line reaches it.
    function test_a_price_beyond_uint96_is_kept_at_its_most() public {
        bytes32 id = _list(lister, "entry-dear", "shop.example", uint256(type(uint96).max) + 5);
        assertEq(s.priceAt(id, s.epoch()), type(uint96).max);
    }

    /// The schedule covers every epoch a voucher can still be claimed in: one epoch back.
    function test_the_claim_window_is_one_epoch() public view {
        assertEq(s.CLAIM_WINDOW(), 1, "the price schedule keeps three prices for this window");
    }
}
