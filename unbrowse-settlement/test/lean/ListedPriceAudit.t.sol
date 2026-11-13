// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Vm} from "forge-std/Vm.sol";
import {LeanClaims} from "../utils/LeanClaims.sol";
import {PricedTerms} from "../utils/PricedTerms.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {Listings} from "../../src/lean/Listings.sol";
import {FixedDNSSEC} from "../../src/lean/dnssec/FixedDNSSEC.sol";
import {ICoinBounties} from "../../src/coins/ICoins.sol";

/// @notice Audit K1 (route-coin-build-notes/AUDIT-K1.md, poc-k1/KAudit.t.sol) as regression tests. F1's three PoCs are
///         inverted: whoever shows a listing first, or a squatter being moved out, no longer sets the price a builder's
///         lines are judged at. When a credit moves to another contributor, this epoch and the last are judged at the
///         lower of the old holder's price and the new one's, and the new one's alone holds from the next epoch; a newer
///         version of the contributor's own listing, shown, reprices the entry the same way. F2 stays a known limit
///         (documented at `LeanSettlement.priceAt`), F3 is the node's to absorb, and Q3 holds.
contract ListedPriceAuditTest is LeanClaims {
    uint256 internal constant FEE = 1e6;
    uint96 internal constant MAX = type(uint96).max;
    uint256 internal constant LISTER_KEY_PK = 0x115E;

    address internal payer = makeAddr("payer");
    address internal server = makeAddr("server");
    address internal lister;
    address internal rival;

    function setUp() public {
        _setUpLean(6, 1_000_000e6, 100_000_000 ether);
        lister = _wallet("lister");
        rival = _wallet("rival");
        _deposit(payer, 1_000e6);
        _authorize(payer, agent, 1_000e6);
    }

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

    function _show(Listings.Shown memory x, bytes memory t) internal {
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = x;
        s.listings().show(shown, PricedTerms.each(shown, t));
    }

    function _showAndClaim(Listings.Shown memory x, bytes memory t, Batch memory b) internal {
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = x;
        vm.prank(submitter);
        s.listings().showAndClaim(shown, PricedTerms.each(shown, t), b.vs, b.sigs, b.ls, b.ps);
    }

    function _nextEpoch() internal {
        vm.roll(vm.getBlockNumber() + EPOCH);
    }

    function _quoted(bytes32 id) internal view returns (uint256 price) {
        (,, price,) = s.entry(id);
    }

    // ─────────────────────────────────────────── control

    function test_control_the_builders_first_claim_counts() public {
        (Listings.Shown memory original, bytes memory ot) = _signedListing(lister, "entry-x", "shop.example", FEE, 1);
        bytes32 id = s.listings().entryIdOf("entry-x");
        Batch memory b = _batch(payer, agentPk, _one(_line(0, id, FEE, true, server)));
        _showAndClaim(original, ot, b);
        assertTrue(coinStakes.checked(id, payer), "counted at the builder's price");
        assertEq(s.listings().paidUse(id), FEE);
    }

    // ─────────────────────────────────────────── F1, inverted

    /// A squatter shows its copy at uint96.max just before the builder's first claim; the builder's lines in that
    /// claim, signed against the builder's listing before the squatter's price existed, count at the builder's price,
    /// and so does a line signed later that epoch and claimed in the next. `entry` quotes the builder's price.
    function test_squatter_shows_at_uint96_max_just_before_the_builders_first_claim_and_the_claims_lines_count()
        public
    {
        (Listings.Shown memory original, bytes memory ot) = _signedListing(lister, "entry-x", "shop.example", FEE, 1);
        bytes32 id = s.listings().entryIdOf("entry-x");
        Batch memory b = _batch(payer, agentPk, _one(_line(0, id, FEE, true, server)));

        vm.roll(vm.getBlockNumber() + 3);
        (Listings.Shown memory copy, bytes memory ct) = _signedListing(rival, "entry-x", "shop.example", MAX, 1);
        _show(copy, ct); // the front-run: one root and one show
        assertEq(_quoted(id), MAX, "the squatter's price while it holds the credit");

        _showAndClaim(original, ot, b);
        (address c,,,) = s.entry(id);
        assertEq(c, lister, "the credit is the builder's again");
        assertEq(_quoted(id), FEE, "this epoch is judged at the lower of the two: the builder's");
        assertEq(s.priceAt(id, s.epoch() - 1), FEE, "and so is the last");
        assertEq(s.priceAt(id, s.epoch() + 1), FEE, "the builder's alone from the next");
        assertTrue(coinStakes.checked(id, payer), "the builder's first user is checked");
        (bool passed,) = coinStakes.latestPassed(id, payer);
        assertTrue(passed, "and its latest call passed");

        // A line signed later this epoch at the builder's price, claimed in the next, counts too: a use for bounties.
        Batch memory b2 = _batch(payer, agentPk, _one(_line(1, id, FEE, true, server)));
        _nextEpoch();
        vm.expectCall(address(coinBounties), abi.encodeCall(ICoinBounties.onCountingLine, (id, payer, FEE)), 1);
        _claim(b2);
    }

    /// A squatter holding a credit relists its copy at uint96.max; when the credit moves back to the builder, this
    /// epoch is judged at the lower of the two, the builder's, and `entry` quotes it.
    function test_a_displaced_squatter_armed_with_a_dear_price_raises_no_bar() public {
        (Listings.Shown memory original, bytes memory ot) = _signedListing(lister, "entry-y", "shop.example", FEE, 1);
        vm.roll(vm.getBlockNumber() + 3);
        (Listings.Shown memory copy, bytes memory ct) = _signedListing(rival, "entry-y", "shop.example", FEE, 1);
        _show(copy, ct);
        bytes32 id = s.listings().entryIdOf("entry-y");
        (Listings.Shown memory dear, bytes memory dt) = _signedListing(rival, "entry-y", "shop.example", MAX, 2);
        s.listings().relist(dear, dt); // the squatter's price from the next epoch
        _nextEpoch();
        assertEq(_quoted(id), MAX);
        s.listings().correctCredit(original, ot); // the builder (or anyone) moves the credit back
        (address c,,,) = s.entry(id);
        assertEq(c, lister);
        assertEq(_quoted(id), FEE, "the builder's entry quotes the builder's price");
        _claimLines(payer, _one(_line(0, id, FEE, true, server)));
        assertTrue(coinStakes.checked(id, payer), "the builder's honest line counts");
    }

    /// No squatter: an old, dearer version of the builder's own listing shown first by anyone no longer prices the
    /// builder's first lines. The builder's current version, carried in its own claim, reprices the entry, and this
    /// epoch and the last are judged at the lower of the two, so lines of either at its current price count.
    function test_whoever_shows_an_older_dearer_version_first_doesnt_choose_the_builders_price() public {
        (Listings.Shown memory old, bytes memory oldT) = _signedListing(lister, "entry-z", "shop.example", 10 * FEE, 1);
        vm.roll(vm.getBlockNumber() + 3);
        (Listings.Shown memory current, bytes memory curT) = _signedListing(lister, "entry-z", "shop.example", FEE, 2);
        bytes32 id = s.listings().entryIdOf("entry-z");
        // A line of the last epoch, and one of this, both at the builder's current price.
        LeanSettlement.Line memory earlier = _line(0, id, FEE, true, server);
        Batch memory lastEpoch = _batchAt(s.epoch() - 1, earlier);
        Batch memory b = _batch(payer, agentPk, _one(_line(1, id, FEE, true, server)));
        _show(old, oldT); // anyone
        assertEq(_quoted(id), 10 * FEE);
        _showAndClaim(current, curT, b); // the builder's own claim, with its current listing
        assertEq(s.priceAt(id, s.epoch()), FEE, "the lower of its two signed prices");
        assertEq(s.priceAt(id, s.epoch() + 1), FEE, "its current price from the next epoch");
        assertEq(s.listings().versionOf(id), 2);
        assertTrue(coinStakes.checked(id, payer), "the builder's line at its current price counts");
        _claim(lastEpoch);
        assertEq(s.listings().paidUse(id), 2 * FEE, "and so does the last epoch's");
    }

    /// One payer's voucher for epoch `ep` over one line.
    function _batchAt(uint64 ep, LeanSettlement.Line memory l) internal view returns (Batch memory b) {
        LeanSettlement.Voucher memory v = LeanSettlement.Voucher(payer, agent, ep, l.amount, 1, 1, _leaf(l));
        (uint8 sv, bytes32 r, bytes32 ss) = vm.sign(agentPk, s.voucherDigest(v));
        b.vs = new LeanSettlement.Voucher[](1);
        b.sigs = new bytes[](1);
        b.ps = new bytes32[][](1);
        (b.vs[0], b.sigs[0], b.ls, b.ps[0]) = (v, abi.encodePacked(r, ss, sv), _one(l), new bytes32[](0));
    }

    /// The same contributor's newer version, shown, at a higher price: this epoch keeps the lower, its old one, and
    /// the new one holds from the next. At a lower price, the lower holds at once.
    function test_a_newer_version_of_its_own_shown_is_judged_at_the_lower_this_epoch() public {
        bytes32 id = _list(lister, "entry-v", "shop.example", FEE);
        (Listings.Shown memory up, bytes memory ut) = _signedListing(lister, "entry-v", "shop.example", 5 * FEE, 2);
        _show(up, ut);
        assertEq(s.priceAt(id, s.epoch()), FEE, "a raise waits for the next epoch");
        assertEq(s.priceAt(id, s.epoch() + 1), 5 * FEE);
        _nextEpoch();
        (Listings.Shown memory down, bytes memory dt) = _signedListing(lister, "entry-v", "shop.example", FEE / 2, 3);
        _show(down, dt);
        assertEq(s.priceAt(id, s.epoch()), FEE / 2, "a fall holds at once: both are its own signed prices");
        assertEq(s.priceAt(id, s.epoch() - 1), FEE / 2, "for the last epoch too");
        assertEq(s.priceAt(id, s.epoch() + 1), FEE / 2);
        // The version it was priced from can't be shown again, nor an older one.
        _show(up, ut);
        assertEq(s.priceAt(id, s.epoch() + 1), FEE / 2, "an older version changes nothing");
    }

    /// A later listing that isn't the credited contributor's own, at any version, changes nothing and reverts nothing,
    /// as a later listing never did.
    function test_a_copiers_later_listing_at_a_higher_version_changes_nothing() public {
        bytes32 id = _list(lister, "entry-w", "shop.example", FEE);
        (Listings.Shown memory copy, bytes memory ct) = _signedListing(rival, "entry-w", "shop.example", MAX, 9);
        _show(copy, ct);
        (address c,,,) = s.entry(id);
        assertEq(c, lister);
        assertEq(s.priceAt(id, s.epoch() + 1), FEE);
        assertEq(s.listings().versionOf(id), 1);
        // The contributor's own newer version under another site is no reprice either.
        (Listings.Shown memory elsewhere, bytes memory et) = _signedListing(lister, "entry-w", "news.example", MAX, 9);
        _show(elsewhere, et);
        assertEq(s.priceAt(id, s.epoch() + 1), FEE);
    }

    /// The lower bar for the move's two epochs makes nothing count that the rules refuse: the 1-unit floor holds, and
    /// a line the new contributor's own party pays still counts for nothing. A squatter's dust doesn't count. What
    /// newly counts is only a line at or above the new contributor's price that the displaced one's would have refused.
    function test_the_lower_bar_after_a_move_lets_no_dust_or_own_party_line_count() public {
        (Listings.Shown memory original, bytes memory ot) = _signedListing(lister, "entry-d", "shop.example", FEE, 1);
        vm.roll(vm.getBlockNumber() + 3);
        (Listings.Shown memory copy, bytes memory ct) = _signedListing(rival, "entry-d", "shop.example", MAX, 1);
        _show(copy, ct);
        bytes32 id = s.listings().entryIdOf("entry-d");
        s.listings().correctCredit(original, ot);
        assertEq(_quoted(id), FEE);

        // The squatter's own dust, a unit under the builder's price, and nothing at all.
        _deposit(rival, 1_000e6);
        uint256 rivalKey = 0xBAD;
        _authorize(rival, vm.addr(rivalKey), 1_000e6);
        vm.expectCall(address(coinBounties), abi.encodeCall(ICoinBounties.onCountingLine, (id, rival, FEE - 1)), 0);
        _claim(_batch(rival, rivalKey, _one(_line(0, id, FEE - 1, true, server))));
        assertFalse(coinStakes.checked(id, rival), "a unit under the builder's price");
        _claim(_batch(rival, rivalKey, _one(_line(1, id, 0, true, server))));
        assertFalse(coinStakes.checked(id, rival), "a line of nothing, under the 1-unit floor");

        // The builder's own party, paying its own entry at its price.
        _deposit(lister, 1_000e6);
        _authorize(lister, vm.addr(LISTER_KEY_PK), 1_000e6);
        _claim(_batch(lister, LISTER_KEY_PK, _one(_line(0, id, FEE, true, server))));
        assertFalse(coinStakes.checked(id, lister), "own party: nothing, at any price");
        assertEq(s.listings().paidUse(id), 0, "nothing of these towards the window");

        // A stranger at the builder's price: the one thing the lower bar lets count, paying the builder.
        _claimLines(payer, _one(_line(0, id, FEE, true, server)));
        assertTrue(coinStakes.checked(id, payer));
    }

    /// A cheap squatter moved out: the lower of the two is its own cheap price for the move's two epochs, as it already
    /// was while it held the credit, and the builder's from the next. Nothing is lower than before the move.
    function test_a_cheap_squatter_moved_out_lowers_nothing_further() public {
        (Listings.Shown memory original, bytes memory ot) = _signedListing(lister, "entry-c", "shop.example", FEE, 1);
        vm.roll(vm.getBlockNumber() + 3);
        (Listings.Shown memory copy, bytes memory ct) = _signedListing(rival, "entry-c", "shop.example", 1, 1);
        _show(copy, ct);
        bytes32 id = s.listings().entryIdOf("entry-c");
        assertEq(_quoted(id), 1);
        s.listings().correctCredit(original, ot);
        assertEq(_quoted(id), 1, "the squatter's own price for this epoch, as before the move");
        assertEq(s.priceAt(id, s.epoch() + 1), FEE, "the builder's from the next");
    }

    // ─────────────────────────────────────────── the re-check of 87e245f75

    /// `who`'s identity on a listing of `content` for `site` as `version`, signed by `pk`'s key, under a root posted now.
    function _forged(address who, uint256 pk, string memory content, string memory site, uint64 version)
        internal
        returns (Listings.Shown memory x, bytes memory t)
    {
        Listings L = s.listings();
        t = PricedTerms.at(1);
        Listings.Listing memory l =
            Listings.Listing(content, site, content, vm.toLowercase(vm.toString(who)), version, "", keccak256(t));
        bytes32 d = L.digest(l);
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(pk, d);
        bytes32 leaf = L.leafOf(d);
        s.postRoot(leaf);
        x = Listings.Shown(l, abi.encodePacked(r, ss, v), leaf, 0, new bytes32[](0));
    }

    /// A forged listing naming the contributor and a malformed site is turned away on its signature before its site is
    /// read, so it never reverts the call carrying it on the site's form: a later one shown is passed over quietly, as
    /// every later listing that isn't the contributor's own is; an earlier one, and one sent to `relist` or
    /// `correctCredit`, is refused as a bad signature.
    function test_a_forged_listing_with_a_malformed_site_is_refused_on_its_signature() public {
        Listings L = s.listings();
        (Listings.Shown memory early, bytes memory et) = _forged(lister, ownerKey[rival], "entry-f", "shop..example", 1);
        FixedDNSSEC dnssec = FixedDNSSEC(s.dnssec());
        vm.expectRevert(FixedDNSSEC.BadDomain.selector); // the site's canonical form refuses it
        dnssec.canonicalDomain("shop..example");
        vm.roll(vm.getBlockNumber() + 3);
        bytes32 id = _list(lister, "entry-f", "shop.example", FEE);
        // Later, at a newer version: passed over quietly.
        (Listings.Shown memory later, bytes memory lt) = _forged(lister, ownerKey[rival], "entry-f", "shop..example", 5);
        _show(later, lt);
        assertEq(L.versionOf(id), 1, "nothing priced from it");
        assertEq(s.priceAt(id, s.epoch() + 1), FEE);
        // Earlier, or sent to relist or correctCredit: a bad signature.
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = early;
        vm.expectRevert(Listings.BadSignature.selector);
        L.show(shown, PricedTerms.each(shown, et));
        vm.expectRevert(Listings.BadSignature.selector);
        L.correctCredit(early, et);
        vm.expectRevert(Listings.BadSignature.selector);
        L.relist(later, lt);
        (address c,,,) = s.entry(id);
        assertEq(c, lister);
    }

    /// K1-R2: a move that lowers only the last epoch's price says so, and the events, replayed, hold the prices
    /// `priceAt` reads. The squatter held 5 USDC in the last epoch and 2 in this one; the builder's credit at 3 lowers
    /// the last epoch to 3, keeps this one at 2, and holds 3 from the next.
    function test_events_say_a_lowered_last_epoch_as_priceAt_reads_it() public {
        (Listings.Shown memory original, bytes memory ot) = _signedListing(lister, "entry-e", "shop.example", 3 * FEE, 1);
        vm.roll(vm.getBlockNumber() + 3);
        (Listings.Shown memory copy, bytes memory ct) = _signedListing(rival, "entry-e", "shop.example", 5 * FEE, 1);
        _show(copy, ct);
        bytes32 id = s.listings().entryIdOf("entry-e");
        (Listings.Shown memory cheaper, bytes memory cht) = _signedListing(rival, "entry-e", "shop.example", 2 * FEE, 2);
        s.listings().relist(cheaper, cht); // 2 USDC from the next epoch
        _nextEpoch();
        uint64 n = s.epoch();
        assertEq(s.priceAt(id, n - 1), 5 * FEE);
        assertEq(s.priceAt(id, n), 2 * FEE);
        vm.recordLogs();
        s.listings().correctCredit(original, ot);
        assertEq(s.priceAt(id, n - 1), 3 * FEE, "the last epoch lowered to the builder's");
        assertEq(s.priceAt(id, n), 2 * FEE, "this one already lower");
        assertEq(s.priceAt(id, n + 1), 3 * FEE, "the builder's from the next");
        // Replayed in order, each EntryPriced sets the price from its epoch on.
        Vm.Log[] memory logs = vm.getRecordedLogs();
        uint256[3] memory seen;
        uint256 events;
        for (uint256 i; i < logs.length; ++i) {
            if (logs[i].emitter != address(s) || logs[i].topics[0] != LeanSettlement.EntryPriced.selector) continue;
            (uint256 price, uint64 from) = abi.decode(logs[i].data, (uint256, uint64));
            for (uint64 ep = from; ep <= n + 1; ++ep) {
                if (ep + 1 >= n) seen[ep + 1 - n] = price;
            }
            ++events;
        }
        assertEq(events, 3, "the last epoch, this one, and the next");
        assertEq(seen[0], s.priceAt(id, n - 1), "the last epoch, as priceAt reads it");
        assertEq(seen[1], s.priceAt(id, n), "this one");
        assertEq(seen[2], s.priceAt(id, n + 1), "the next");
    }

    // ─────────────────────────────────────────── F2: a known limit, unchanged

    /// A raise takes effect from the next epoch; in that epoch a payer's key labels its voucher with the previous epoch
    /// (still inside the claim window) and its line counts at the old price. Documented at `LeanSettlement.priceAt`: a
    /// raise binds a payer acting against it from the epoch after next.
    function test_F2_a_backdated_voucher_counts_at_the_old_price_for_one_more_epoch() public {
        bytes32 id = _list(lister, "entry-b", "shop.example", FEE);
        (Listings.Shown memory x, bytes memory t) = _signedListing(lister, "entry-b", "shop.example", 50 * FEE, 2);
        s.listings().relist(x, t);
        uint64 before = s.epoch();
        _nextEpoch(); // 50 USDC holds from here
        assertEq(s.priceAt(id, s.epoch()), 50 * FEE);
        _claim(_batchAt(before, _line(0, id, FEE, true, server)));
        assertTrue(coinStakes.checked(id, payer), "signed after the raise held, it counts at 1 USDC, not 50");
    }

    // ─────────────────────────────────────────── F3: relist can be sent by anyone

    /// Anyone can send the contributor's own newer listing first; a second send of it then reverts `NotNewer`, which
    /// the node reads as done (`chain::relist_price`). The price is the contributor's own all the same.
    function test_F3_a_front_run_relist_leaves_the_contributors_price() public {
        bytes32 id = _list(lister, "entry-r", "shop.example", FEE);
        (Listings.Shown memory x, bytes memory t) = _signedListing(lister, "entry-r", "shop.example", 2 * FEE, 2);
        Listings L = s.listings();
        vm.prank(makeAddr("anyone"));
        L.relist(x, t);
        vm.prank(lister);
        vm.expectRevert(Listings.NotNewer.selector);
        L.relist(x, t);
        assertEq(L.versionOf(id), 2, "the version the node sent is the one in force");
        assertEq(s.priceAt(id, s.epoch() + 1), 2 * FEE, "the price is the contributor's own all the same");
    }

    // ─────────────────────────────────────────── Q3: a moved credit strips no check

    function test_Q3_a_moved_credit_strips_no_check() public {
        (Listings.Shown memory original, bytes memory ot) = _signedListing(lister, "entry-q", "shop.example", FEE, 1);
        vm.roll(vm.getBlockNumber() + 3);
        (Listings.Shown memory copy, bytes memory ct) = _signedListing(rival, "entry-q", "shop.example", FEE, 1);
        _show(copy, ct);
        bytes32 id = s.listings().entryIdOf("entry-q");
        _claimLines(payer, _one(_line(0, id, FEE, true, server)));
        assertTrue(coinStakes.checked(id, payer), "checked under the squatter");
        s.listings().correctCredit(original, ot);
        (address c,,,) = s.entry(id);
        assertEq(c, lister);
        assertTrue(coinStakes.checked(id, payer), "still checked after the move");
    }
}
