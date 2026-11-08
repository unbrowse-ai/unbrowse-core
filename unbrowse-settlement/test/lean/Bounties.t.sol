// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {RoutePool} from "../../src/lean/RoutePool.sol";
import {Bounties} from "../../src/lean/Bounties.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {Checks} from "../../src/lean/Checks.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {IIdentityRegistry, Listings} from "../../src/lean/Listings.sol";
import {DOMAIN_DEPOSIT, WITNESS_FEE, MINORITY_LOSS} from "../utils/Stakes.sol";
import {TestZone} from "./fixtures/TestZone.sol";

/// One Settlement with its bounties, two builders' entries on two routes for two sites, and wallets that pledge, pay
/// and check.
abstract contract BountiesBase is Test {
    uint64 constant EPOCH = 1 days;
    uint64 constant UNBOND = 1; // claims.unbond: the unstake period
    uint256 constant SEED = 1_000_000 ether;
    uint64 constant ESCROW_WAIT = 14;
    uint256 constant K = 1_000 ether;
    string constant DOMAIN = "shop.example";
    string constant DOMAIN_B = "news.example";

    UNB unb;
    USDC usdc;
    UnbPool pool;
    LeanSettlement s;
    RouteStakes st;
    Bounties b;
    address platform = makeAddr("platform");

    address poster;
    address builder;
    address builder2;
    address stranger;
    uint256 constant POSTER_AGENT = 0xA11CE;
    uint256 constant STRANGER_AGENT = 0xB0B;

    bytes32 ENTRY_A;
    bytes32 ENTRY_B;
    bytes32 ROUTE_A;
    bytes32 ROUTE_B;
    bytes32 SITE;
    bytes32 SITE_B;

    mapping(bytes32 => string) internal _contentOf;
    mapping(address => uint256) internal _ownerKeys;
    mapping(address => uint256) internal _agentOf;
    uint256 internal _ix;

    function setUp() public virtual {
        vm.warp(TestZone.T);
        unb = new UNB();
        usdc = new USDC(18);
        pool = new UnbPool(usdc, unb);
        usdc.faucet(address(this), SEED);
        unb.faucet(address(this), SEED);
        usdc.approve(address(pool), SEED);
        unb.approve(address(pool), SEED);
        pool.addLiquidity(SEED, SEED, 0, address(this));
        _deploy();
    }

    /// Deploys as the node would: the route stakes, the domain proofs and the bounties name the Settlement made after
    /// them.
    function _deploy() internal {
        LeanSettlement next = LeanSettlement(vm.computeCreateAddress(address(this), vm.getNonce(address(this)) + 3));
        st = new RouteStakes(next, EPOCH);
        Domains d = new Domains(next, TestZone.anchors(), ESCROW_WAIT, EPOCH, DOMAIN_DEPOSIT, WITNESS_FEE, MINORITY_LOSS);
        b = new Bounties(next, unb);
        s = new LeanSettlement(usdc, unb, EPOCH, UNBOND, platform, pool, IIdentityRegistry(address(0)), st, d, address(b));
        poster = _named("poster");
        builder = _named("builder");
        builder2 = _named("builder2");
        stranger = _named("stranger");
        ENTRY_A = _id("entry-a");
        ENTRY_B = _id("entry-b");
        _list(builder, ENTRY_A, DOMAIN);
        _list(builder2, ENTRY_B, DOMAIN_B);
        ROUTE_A = s.entryRoute(ENTRY_A);
        ROUTE_B = s.entryRoute(ENTRY_B);
        SITE = b.siteOf(DOMAIN);
        SITE_B = b.siteOf(DOMAIN_B);
        _payer(poster, POSTER_AGENT);
        _payer(stranger, STRANGER_AGENT);
        _payer(builder, uint256(keccak256("builder-agent")));
    }

    // ─────────────────────────────────────────── helpers

    function _named(string memory name) internal returns (address w) {
        w = makeAddr(name);
        _ownerKeys[w] = uint256(keccak256(bytes(name)));
    }

    function _id(string memory c) internal returns (bytes32 id) {
        id = keccak256(abi.encodePacked("unbrowse/content/", c));
        _contentOf[id] = c;
    }

    function _price() internal pure returns (uint256) {
        return 1 ether;
    }

    function _terms(uint256 price) internal pure returns (bytes memory) {
        return bytes(
            string.concat(
                '{"description":"a route","price":{"amount":"',
                vm.toString(price),
                '","currency":"USDC","kind":"detail_fee"},"response":null}'
            )
        );
    }

    function _listing(address who, bytes32 id, string memory domain)
        internal
        view
        returns (Listings.Listing memory l, bytes memory sig)
    {
        string memory c = _contentOf[id];
        l = Listings.Listing(c, domain, c, vm.toLowercase(vm.toString(who)), 1, "", keccak256(_terms(_price())));
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(_ownerKeys[who], s.listings().digest(l));
        sig = abi.encodePacked(r, ss, v);
    }

    function _list(address who, bytes32 id, string memory domain) internal {
        vm.prank(who);
        s.setFee(_price());
        Listings L = s.listings();
        (Listings.Listing memory l, bytes memory sig) = _listing(who, id, domain);
        bytes32 leaf = L.leafOf(L.digest(l));
        s.postRoot(leaf);
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = Listings.Shown(l, sig, leaf, 0, new bytes32[](0));
        L.show(shown);
    }

    /// A wallet with a USDC deposit and an agent key `pk` it granted.
    function _payer(address who, uint256 pk) internal {
        _agentOf[who] = pk;
        usdc.faucet(who, 1_000 ether);
        vm.startPrank(who);
        usdc.approve(address(s), type(uint256).max);
        s.deposit(1_000 ether);
        s.authorizeAgent(vm.addr(pk), 1_000 ether, 0);
        vm.stopPrank();
    }

    function _unb(address who, uint256 amount) internal {
        unb.faucet(who, amount);
        vm.startPrank(who);
        unb.approve(address(b), type(uint256).max);
        unb.approve(address(s), type(uint256).max);
        vm.stopPrank();
    }

    /// `who` pledges `amount`, any amount, on `domain`, released by its own use.
    function _pledge(address who, string memory domain, uint256 amount) internal {
        _unb(who, amount);
        vm.prank(who);
        b.pledge(domain, amount, who, "");
    }

    /// The pledge on `site` released by `payer`'s use.
    function _p(bytes32 site, address payer) internal view returns (Bounties.Pledge memory) {
        return b.pledgeOf(site, payer);
    }

    /// A receipt line, the running voucher over it alone, and the agent's signature: everything a claim of it needs.
    struct Paid {
        address agent;
        uint64 epoch;
        LeanSettlement.Line line;
        LeanSettlement.Voucher v;
        bytes sig;
    }

    /// `p`'s agent key `pk` signs one line on `entry` for `amount`, `passed` or not, in a voucher of its own. Nothing is
    /// claimed.
    function _sign(address p, uint256 pk, bytes32 entry, uint256 amount, bool passed) internal returns (Paid memory x) {
        x.line = LeanSettlement.Line(_ix++, entry, amount, passed, new address[](0));
        x.agent = vm.addr(pk);
        x.epoch = s.epoch();
        x.v = LeanSettlement.Voucher(
            p, x.agent, x.epoch, s.claimedOf(p, x.agent, x.epoch) + amount, 0, 0, s.lineLeaf(x.line)
        );
        (uint8 sv, bytes32 r, bytes32 ss) = vm.sign(pk, s.voucherDigest(x.v));
        x.sig = abi.encodePacked(r, ss, sv);
    }

    /// Claims `x`'s line under its voucher, as anyone may.
    function _claim(Paid memory x) internal {
        _claimLine(x, x.line);
    }

    /// Claims `line` under `x`'s voucher and signature: a line other than the one signed fails its proof.
    function _claimLine(Paid memory x, LeanSettlement.Line memory line) internal {
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        vs[0] = x.v;
        bytes[] memory sigs = new bytes[](1);
        sigs[0] = x.sig;
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = line;
        s.claimBatch(vs, sigs, ls, new bytes32[][](1));
    }

    /// `p` pays for one passed line on `entry` at the fee through its agent key `pk`, claimed at once.
    function _pay(address p, uint256 pk, bytes32 entry) internal returns (Paid memory x) {
        return _payAmount(p, pk, entry, _price());
    }

    /// `p` pays `amount` for one passed line on `entry` through its agent key `pk`, claimed at once.
    function _payAmount(address p, uint256 pk, bytes32 entry, uint256 amount) internal returns (Paid memory x) {
        x = _sign(p, pk, entry, amount, true);
        _claim(x);
    }

    /// `p` uses `entry` once, paying from its own deposit: the use that releases its pledge on the entry's site.
    function _use(address p, bytes32 entry) internal returns (Paid memory) {
        return _pay(p, _agentOf[p], entry);
    }

    /// A copy of `l`, to change without changing `l`.
    function _copy(LeanSettlement.Line memory l) internal pure returns (LeanSettlement.Line memory) {
        return LeanSettlement.Line(l.index, l.entryId, l.amount, l.passed, l.holders);
    }

    /// `p` pays for one passed line on `entry` and submits it as its check (R6.29), through `Checks`.
    function _checkPay(address p, uint256 pk, bytes32 entry, address entryOwner, string memory domain)
        internal
        returns (Paid memory x)
    {
        x.line = LeanSettlement.Line(_ix++, entry, _price(), true, new address[](0));
        x.agent = vm.addr(pk);
        x.epoch = s.epoch();
        LeanSettlement.Voucher memory v = LeanSettlement.Voucher(
            p, x.agent, x.epoch, s.claimedOf(p, x.agent, x.epoch) + _price(), 0, 0, s.lineLeaf(x.line)
        );
        (uint8 sv, bytes32 r, bytes32 ss) = vm.sign(pk, s.voucherDigest(v));
        (uint8 pv, bytes32 pr, bytes32 ps) = vm.sign(_ownerKeys[p], st.checks().payerDigest(p, p));
        (Listings.Listing memory l, bytes memory lsig) = _listing(entryOwner, entry, domain);
        Checks court = st.checks();
        vm.prank(p);
        court.check(
            v,
            abi.encodePacked(r, ss, sv),
            x.line,
            new bytes32[](0),
            p,
            abi.encodePacked(pr, ps, pv),
            l,
            lsig,
            _terms(_price())
        );
    }

    /// `w`'s own UNB held by Settlement: its own stake on routes and what has cooled off them.
    function _filled(address w) internal view returns (uint256) {
        return s.unbOf(w);
    }

    /// USDC route A's pool holds: the whole contributor share of its lines.
    function _pooledA() internal view returns (uint256 held) {
        (,,, held) = st.routePool(ROUTE_A);
    }

    function _staked(bytes32 route, address w) internal view returns (uint256 x) {
        (x,,) = st.stakeOf(route, w);
    }

    function _warp(uint64 n) internal {
        vm.warp(block.timestamp + uint256(n) * EPOCH);
    }
}

contract BountiesTest is BountiesBase {
    // ─────────────────────────────────────────── pledging (R8.1 to R8.3)

    /// A pledge is any amount above nothing, from any wallet, the treasury's as much as anyone's. It costs only the UNB
    /// locked, and pledges on one (site, payer) stack in one record.
    function test_aPledgeIsAnyAmount() public {
        _unb(poster, 10 * K);
        vm.prank(poster);
        vm.expectRevert(Bounties.BadAmount.selector);
        b.pledge(DOMAIN, 0, poster, "");
        vm.prank(poster);
        b.pledge(DOMAIN, 2 * K, poster, "");
        vm.prank(poster);
        b.pledge(DOMAIN, 13 ether / 1000, poster, "");
        assertEq(_p(SITE, poster).open, 2 * K + 13 ether / 1000, "two pledges on one site stack in one record");
        assertEq(_p(SITE, poster).pledger, poster);
        assertEq(unb.balanceOf(address(b)), 2 * K + 13 ether / 1000, "the cost of pledging is the UNB locked: no fee");
        assertEq(b.openOn(SITE), 2 * K + 13 ether / 1000);
        assertEq(b.held(), 2 * K + 13 ether / 1000);
    }

    /// A pledge names a site in the one form Listings keys an entry's site by: case and a trailing dot don't matter.
    function test_aPledgeNamesTheSiteItsEntriesName() public {
        (, bytes32 site,,) = s.entry(ENTRY_A);
        assertEq(SITE, site, "the entry's domain hash");
        assertEq(b.siteOf("Shop.Example."), site);
        _pledge(poster, "SHOP.example", K);
        assertEq(_p(SITE, poster).open, K);
    }

    /// Small pledges stack on a site, each pledger's its own record: a hundred pledges of about a cent of UNB each, from
    /// a hundred wallets, are a hundred records, and one pledger's use releases its own record alone.
    function test_smallPledgesStackOnASiteEachItsOwnRecord() public {
        uint256 each = 13 ether / 1000;
        address[] memory ws = new address[](100);
        for (uint256 i; i < ws.length; ++i) {
            ws[i] = _named(string.concat("pledger-", vm.toString(i)));
            _pledge(ws[i], DOMAIN, each);
        }
        assertEq(b.openOn(SITE), 100 * each);
        _payer(ws[7], 0x7777);
        _use(ws[7], ENTRY_A);
        assertEq(_p(SITE, ws[7]).open, 0, "its own pledge released");
        assertEq(b.openOn(SITE), 99 * each, "the others stay open");
        assertEq(_staked(ROUTE_A, ws[7]), each / 2, "its rest staked in its name");
        for (uint256 i; i < ws.length; ++i) {
            if (i != 7) assertEq(_p(SITE, ws[i]).open, each);
        }
    }

    /// One (site, payer) is one pledger's: another wallet can't add to it, or take it over.
    function test_aPledgeRecordIsItsFirstPledgersAlone() public {
        _pledge(poster, DOMAIN, K);
        bytes memory link = _link(stranger, poster);
        _unb(stranger, K);
        vm.prank(stranger);
        vm.expectRevert(Bounties.NotPledger.selector);
        b.pledge(DOMAIN, K, poster, link);
    }

    function test_aPledgeNeverExpires() public {
        _pledge(poster, DOMAIN, K);
        _warp(3_650);
        _use(poster, ENTRY_A);
        assertEq(_p(SITE, poster).open, 0);
        assertEq(_staked(ROUTE_A, builder), 400 ether);
    }

    // ─────────────────────────────────────────── a linked payer wallet

    /// `payer`'s signature linking it to `pledger`.
    function _link(address pledger, address payer) internal view returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(_ownerKeys[payer], b.linkDigest(pledger, payer));
        return abi.encodePacked(r, ss, v);
    }

    /// A pledge may be released by a fresh payer wallet's use, once that wallet signs its link to the pledger: the rest is
    /// staked in the pledger's name, never the payer's.
    function test_aLinkedPayerWalletsUseReleasesThePledgersPledge() public {
        address fresh = _named("fresh-payer");
        _payer(fresh, 0xF5E5);
        _unb(poster, K);
        vm.prank(poster);
        vm.expectRevert(Bounties.BadLink.selector);
        b.pledge(DOMAIN, K, fresh, "");
        bytes memory wrong = _link(stranger, fresh);
        vm.prank(poster);
        vm.expectRevert(Bounties.BadLink.selector);
        b.pledge(DOMAIN, K, fresh, wrong);
        bytes memory link = _link(poster, fresh);
        vm.prank(poster);
        b.pledge(DOMAIN, K, fresh, link);
        assertEq(_p(SITE, fresh).pledger, poster);
        assertEq(_p(SITE, poster).open, 0, "the pledger's own wallet releases nothing of it");

        _use(poster, ENTRY_A);
        assertEq(_p(SITE, fresh).open, K, "the pledger's own wallet isn't the payer it named");
        _use(fresh, ENTRY_A);
        assertEq(_p(SITE, fresh).open, 0, "released by the linked wallet's use");
        assertEq(_staked(ROUTE_A, poster), K / 2, "the rest in the pledger's name");
        assertEq(_staked(ROUTE_A, fresh), 0);
    }

    // ─────────────────────────────────────────── the release, on the pledger's own use

    /// x = 100,000 UNB at β = 50%: 5,000 burned and 5,000 to the platform out of the builder's 50,000; the 40,000 left
    /// is staked on the entry's route in the builder's name; 50,000 is staked there in the pledger's name (R8.9, R8.10,
    /// R8.27). It takes effect as the pledger's first counting line on an entry for the site is claimed. The builder did
    /// nothing beyond listing.
    function test_thePledgersOwnUseReleasesItToTheEntrysContributor() public {
        uint256 x = 100 * K;
        _pledge(poster, DOMAIN, x);
        uint256 supply = unb.totalSupply();
        Paid memory p = _sign(poster, POSTER_AGENT, ENTRY_A, _price(), true);
        vm.expectEmit(true, true, true, true, address(b));
        emit Bounties.Released(SITE, poster, builder, ENTRY_A, ROUTE_A, x, 40 * K, 5 * K, 5 * K, 50 * K);
        _claim(p);

        assertEq(supply - unb.totalSupply(), 5 * K, "5% of the pledge burned");
        assertEq(unb.balanceOf(platform), 5 * K, "5% to the platform");
        assertEq(_staked(ROUTE_A, builder), 40 * K, "the builder's whole part on the route");
        assertEq(_filled(builder), 40 * K);
        assertEq(unb.balanceOf(builder), 0, "nothing liquid to the builder");
        assertEq(_staked(ROUTE_A, poster), 50 * K, "the rest staked on the route in the pledger's name");
        assertEq(_p(SITE, poster).open, 0);
        assertEq(unb.balanceOf(address(b)), 0, "the bounties hold nothing of a released pledge");
        assertEq(b.held(), 0);
        assertEq(b.openOn(SITE), 0);
        (uint256 toBuilder, uint256 burned, uint256 toPlatform, uint256 staked) = b.split(x);
        assertEq(toBuilder + burned + toPlatform + staked, x, "the release conserves the pledge");
    }

    /// The pledger's rest is ordinary route stake: it takes it back with `unstakeFrom` and unbonds. With no repairs, a
    /// pledger on a dead route just unstakes.
    function test_thePledgersStakeIsOrdinaryRouteStake() public {
        _pledge(poster, DOMAIN, 10 * K);
        _use(poster, ENTRY_A);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        vm.prank(poster);
        st.unstakeFrom(ROUTE_A, 5 * K);
        assertEq(st.assigned(poster), 5 * K, "taken off, still cooling");
        _warp(UNBOND);
        vm.startPrank(poster);
        st.release(ROUTE_A);
        s.withdrawUnb(5 * K);
        vm.stopPrank();
        assertEq(unb.balanceOf(poster), 5 * K, "taken back as any stake: unstaked, cooled, withdrawn");
    }

    /// Only the pledger's own use releases its pledge. However many others pay for the route, from however many wallets
    /// and at whatever price, nothing is released: the fake demand that a count of payers would have taken (a builder
    /// pricing its route at a millionth of a dollar and paying from 25 fresh wallets) buys nothing.
    function testFuzz_othersUseNeverReleasesAPledge(uint8 n) public {
        n = uint8(bound(n, 1, 40));
        _pledge(poster, DOMAIN, 10 * K);
        vm.prank(builder);
        s.setFee(1);
        for (uint256 i; i < n; ++i) {
            address w = _named(string.concat("fresh-", vm.toString(i)));
            _payer(w, uint256(keccak256(abi.encode("fresh-agent", i))));
            _payAmount(w, _agentOf[w], ENTRY_A, 1);
        }
        _pay(builder, _agentOf[builder], ENTRY_A);
        _use(stranger, ENTRY_A);
        assertEq(_p(SITE, poster).open, 10 * K, "open");
        assertEq(b.openOn(SITE), 10 * K);
        assertEq(_staked(ROUTE_A, builder), 0, "nothing paid to the builder");
    }

    /// The use must be of an entry whose listing names the pledge's site, and count (R4.33: passed, and paying at least
    /// the fee). An entry of another site and a line under the fee release nothing; each line is still claimed and paid
    /// as an ordinary call. Settlement tells the bounties of counting lines alone, so a failed line, even one charged
    /// past the free-failure cap, never reaches them.
    function test_onlyACountingUseOfAnEntryOnTheSiteReleases() public {
        _pledge(poster, DOMAIN, 10 * K);
        _use(poster, ENTRY_B);
        assertEq(_p(SITE, poster).open, 10 * K, "another site's entry");
        uint256 pooled = _pooledA();
        _payAmount(poster, POSTER_AGENT, ENTRY_A, _price() - 1);
        assertEq(_p(SITE, poster).open, 10 * K, "under the fee");
        assertGt(_pooledA(), pooled, "and paid as an ordinary call");
        _use(poster, ENTRY_A);
        assertEq(_p(SITE, poster).open, 0, "a counting use of an entry on the site");
    }

    /// A line the pledger signed while the entry was live, claimed after its builder delisted it, is still the pledger's
    /// paid use of it: it releases like any other.
    function test_aSignedLineReleasesAfterADelisting() public {
        _pledge(poster, DOMAIN, 10 * K);
        Paid memory p = _sign(poster, POSTER_AGENT, ENTRY_A, _price(), true);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        _claim(p);
        assertEq(_p(SITE, poster).open, 0);
        assertEq(_staked(ROUTE_A, builder), 4 * K);
    }

    /// A pledge is released once: the pledger's next uses release nothing more, and a new pledge on the site opens again.
    function test_aPledgeIsReleasedOnceAndANewPledgeOpensAgain() public {
        _pledge(poster, DOMAIN, 10 * K);
        _use(poster, ENTRY_A);
        uint256 staked = _staked(ROUTE_A, builder);
        _use(poster, ENTRY_A);
        assertEq(_staked(ROUTE_A, builder), staked, "nothing more");
        _pledge(poster, DOMAIN, 2 * K);
        assertEq(_p(SITE, poster).open, 2 * K);
        _use(poster, ENTRY_A);
        assertEq(_staked(ROUTE_A, builder), staked + 800 ether, "the new pledge released on the next use");
    }

    /// Each pledger is released on its own use: two pledgers on one site, one uses the route, the other doesn't.
    function test_eachPledgerIsReleasedOnItsOwnUse() public {
        _pledge(poster, DOMAIN, 3 * K);
        _pledge(stranger, DOMAIN, 5 * K);
        _use(stranger, ENTRY_A);
        assertEq(_p(SITE, stranger).open, 0);
        assertEq(_p(SITE, poster).open, 3 * K);
        assertEq(b.openOn(SITE), 3 * K);
        assertEq(_staked(ROUTE_A, builder), 2 * K, "40% of the stranger's 5,000");
    }

    /// The builder is whoever contributed the entry the pledger paid: two builders' entries on one site each take the
    /// pledge of the pledger whose use was theirs.
    function test_theBuilderIsTheContributorOfTheEntryThePledgerPaid() public {
        bytes32 entryC = _id("entry-c");
        _list(builder2, entryC, DOMAIN);
        bytes32 routeC = s.entryRoute(entryC);
        _pledge(poster, DOMAIN, 10 * K);
        _pledge(stranger, DOMAIN, 10 * K);
        _use(poster, entryC);
        _use(stranger, ENTRY_A);
        assertEq(_staked(routeC, builder2), 4 * K, "the poster paid builder2's entry");
        assertEq(_staked(ROUTE_A, builder), 4 * K, "the stranger paid builder's");
    }

    /// A use names nothing: the voucher's signature covers a line of five fields, and a claimer can't change one of
    /// them without failing the proof.
    function test_aChangedLineFailsItsProof() public {
        _pledge(poster, DOMAIN, 10 * K);
        Paid memory p = _sign(poster, POSTER_AGENT, ENTRY_A, _price(), true);
        LeanSettlement.Line memory l = _copy(p.line);
        l.passed = false;
        vm.expectRevert(LeanSettlement.BadProof.selector);
        _claimLine(p, l);
        _claim(p);
        assertEq(_p(SITE, poster).open, 0);
    }

    function test_onlySettlementTellsALine() public {
        vm.prank(stranger);
        vm.expectRevert(Bounties.NotSettlement.selector);
        b.paid(poster, ENTRY_A, builder, SITE, ROUTE_A);
    }

    // ─────────────────────────────────────────── one lookup a line

    /// The claim of a line costs the same however many pledges wait on its site: the release is one lookup keyed by
    /// (site, payer), never a loop over pledgers. One more cold storage read a pledger would cost 2,100 gas, 420,000 for
    /// 200; what differs is the route's own books growing by a line.
    function test_aLinesCostDoesntGrowWithThePledgesOnItsSite() public {
        _pledge(poster, DOMAIN, K); // the stranger's lines find nothing of theirs; the poster's pledge stays
        _use(stranger, ENTRY_A); // make what any claim makes
        uint256 one = _gasOfUse(stranger);
        for (uint256 i; i < 200; ++i) {
            _pledge(_named(string.concat("many-", vm.toString(i))), DOMAIN, 1 ether);
        }
        uint256 many = _gasOfUse(stranger);
        assertApproxEqAbs(many, one, 1_000, "the same gas with 201 pledges on the site as with one");
    }

    /// The gas of one claimed line `w` pays on entry A, every contract it touches cold.
    function _gasOfUse(address w) internal returns (uint256 used) {
        address[9] memory touched = [
            address(b), address(s), address(st), address(unb), address(usdc), address(pool), address(s.listings()),
            address(s.failures()), address(s.domains())
        ];
        for (uint256 i; i < touched.length; ++i) {
            vm.cool(touched[i]);
        }
        Paid memory p = _sign(w, _agentOf[w], ENTRY_A, _price(), true);
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        vs[0] = p.v;
        bytes[] memory sigs = new bytes[](1);
        sigs[0] = p.sig;
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = p.line;
        bytes32[][] memory proofs = new bytes32[][](1);
        uint256 g = gasleft();
        s.claimBatch(vs, sigs, ls, proofs);
        used = g - gasleft();
    }

    /// A claim of a counting line sent with too little gas to give the bounties their whole allowance reverts whole, so
    /// the claim's sender, the pledger itself included, can't have the line paid and the release starved away.
    function test_aClaimStarvedOfGasRevertsWhole() public {
        _pledge(poster, DOMAIN, 10 * K);
        Paid memory p = _sign(poster, POSTER_AGENT, ENTRY_A, _price(), true);
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        vs[0] = p.v;
        bytes[] memory sigs = new bytes[](1);
        sigs[0] = p.sig;
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = p.line;
        bytes32[][] memory proofs = new bytes32[][](1);
        for (uint256 g = 300_000; g < 3_000_000; g += 100_000) {
            vm.prank(poster);
            (bool ok,) = address(s).call{gas: g}(abi.encodeCall(s.claimBatch, (vs, sigs, ls, proofs)));
            if (ok) {
                assertEq(_p(SITE, poster).open, 0, "paid only with the release");
                return;
            }
            assertEq(_p(SITE, poster).open, 10 * K);
            assertFalse(s.spentLine(keccak256(abi.encode(poster, p.agent, p.epoch, s.lineLeaf(p.line)))), "nor spent");
        }
        revert("no gas in range claimed it");
    }

    /// The release fits well within the gas a claim gives it (`BOUNTY_GAS`, 1,000,000), on cold storage.
    function test_theReleaseFitsItsGas() public {
        _pledge(poster, DOMAIN, 10 * K);
        address[5] memory touched = [address(b), address(s), address(st), address(unb), address(pool)];
        for (uint256 i; i < touched.length; ++i) {
            vm.cool(touched[i]);
        }
        vm.prank(address(s));
        uint256 g = gasleft();
        b.paid(poster, ENTRY_A, builder, SITE, ROUTE_A);
        uint256 used = g - gasleft();
        assertEq(_p(SITE, poster).open, 0);
        assertLt(used, 600_000, "a cold release, with room to spare under BOUNTY_GAS");
        emit log_named_uint("a cold release", used);
    }

    // ─────────────────────────────────────────── self-dealing (R8.29, `Unb.bounty_self_dealing_loses`)

    /// A builder that pledges on its own site and uses its own route gets back its pledge less the burn and platform
    /// shares, whatever the amount: it never profits.
    function testFuzz_selfDealingNeverProfits(uint256 x) public {
        x = bound(x, 1, 100_000 * K);
        _pledge(builder, DOMAIN, x);
        uint256 before = unb.balanceOf(builder) + _filled(builder) + x;
        _use(builder, ENTRY_A);
        uint256 back = unb.balanceOf(builder) + _filled(builder);
        (, uint256 burned, uint256 toPlatform,) = b.split(x);
        assertEq(before - back, burned + toPlatform, "it loses exactly the burn and the platform shares");
        assertLe(back, before, "never a profit");
    }

    // ─────────────────────────────────────────── withdrawing, only while no entry for the site is live

    /// A pledge on a site with no live entry comes back at once, in full, to its pledger alone.
    function test_aPledgeWithdrawsAtOnceWhileNoEntryForItsSiteIsLive() public {
        bytes32 none = b.siteOf("empty.example");
        _pledge(poster, "empty.example", 4 * K);
        assertEq(s.liveOn(none), 0);
        vm.prank(stranger);
        vm.expectRevert(Bounties.NotPledger.selector);
        b.withdraw(none, poster);
        vm.prank(poster);
        vm.expectEmit(true, true, true, true, address(b));
        emit Bounties.Withdrawn(none, poster, poster, 4 * K);
        assertEq(b.withdraw(none, poster), 4 * K);
        assertEq(unb.balanceOf(poster), 4 * K);
        assertEq(b.held(), 0);
        assertEq(b.openOn(none), 0);
        vm.prank(poster);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.withdraw(none, poster);
    }

    /// While any entry for its site is live the pledge stays: the pledger can't take a route's work and then pull the
    /// pledge that would pay for it. Once every entry there is delisted it comes back, and a relisting holds it again.
    function test_noWithdrawalWhileAnEntryForTheSiteIsLive() public {
        _pledge(poster, DOMAIN, 4 * K);
        assertEq(s.liveOn(SITE), 1);
        vm.prank(poster);
        vm.expectRevert(Bounties.SiteLive.selector);
        b.withdraw(SITE, poster);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        assertEq(s.liveOn(SITE), 0);
        vm.prank(builder);
        s.relistEntry(ENTRY_A);
        assertEq(s.liveOn(SITE), 1);
        vm.prank(poster);
        vm.expectRevert(Bounties.SiteLive.selector);
        b.withdraw(SITE, poster);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        vm.prank(poster);
        assertEq(b.withdraw(SITE, poster), 4 * K);
    }

    /// The count is per site and per live entry: a second entry on the site is counted, a delisting takes one off, and
    /// an entry on another site counts there alone.
    function test_liveOnCountsEachSitesLiveEntries() public {
        assertEq(s.liveOn(SITE), 1);
        assertEq(s.liveOn(SITE_B), 1);
        bytes32 entryC = _id("entry-c");
        _list(builder2, entryC, DOMAIN);
        assertEq(s.liveOn(SITE), 2, "a second entry on the site");
        _list(builder, entryC, DOMAIN);
        assertEq(s.liveOn(SITE), 2, "a listing of a content already credited changes nothing");
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        assertEq(s.liveOn(SITE), 1);
        vm.prank(builder2);
        s.delistEntry(entryC);
        assertEq(s.liveOn(SITE), 0);
        assertEq(s.liveOn(SITE_B), 1, "the other site's entry is its own");
    }

    /// A pledger that pays the route from a wallet it never linked doesn't release its pledge, and can't pull it either
    /// while the route is live: the pledge waits for its own use.
    function test_payingFromAnUnlinkedWalletDoesntFreeThePledge() public {
        _pledge(poster, DOMAIN, 10 * K);
        _use(stranger, ENTRY_A); // the poster's other wallet, never linked
        vm.prank(poster);
        vm.expectRevert(Bounties.SiteLive.selector);
        b.withdraw(SITE, poster);
        assertEq(_p(SITE, poster).open, 10 * K);
    }

    // ─────────────────────────────────────────── the released stake (R8.10, R8.11)

    /// Bounty UNB a builder receives is stake: it leaves only by unstaking, after the one-epoch unstake delay (R8.11).
    function test_theBuildersPartLeavesOnlyByUnstakingAfterTheUnbondDelay() public {
        _pledge(poster, DOMAIN, 10 * K);
        _use(poster, ENTRY_A);
        uint256 part = _staked(ROUTE_A, builder);
        assertEq(part, 4 * K);
        _warp(14);
        vm.prank(builder);
        vm.expectRevert(LeanSettlement.AboveFree.selector);
        s.withdrawUnb(1);
        vm.prank(builder);
        st.unstakeFrom(ROUTE_A, part);
        vm.startPrank(builder);
        st.release(ROUTE_A);
        vm.expectRevert(LeanSettlement.AboveFree.selector);
        s.withdrawUnb(1);
        vm.stopPrank();
        _warp(UNBOND);
        vm.startPrank(builder);
        st.release(ROUTE_A);
        s.withdrawUnb(part);
        vm.stopPrank();
        assertEq(unb.balanceOf(builder), part, "its own after the unstake delay");
    }

    /// The builder's part counts once its entry serves a line another identity paid (R6.27): serving is a check, so a
    /// builder that never paid for its own route earns its pool.
    function test_theBuildersPartCountsOnceItsEntryServesAnothersLine() public {
        _pledge(poster, DOMAIN, 10 * K);
        _use(poster, ENTRY_A);
        _use(stranger, ENTRY_A); // served for another identity: the builder's check
        (, bool counted,) = st.stakeOf(ROUTE_A, builder);
        assertFalse(counted, "warming until the epoch's close");
        _warp(1);
        (, counted,) = st.stakeOf(ROUTE_A, builder);
        assertTrue(counted, "counting from the close");
        _use(stranger, ENTRY_A);
        (,, uint256 earned) = st.stakeOf(ROUTE_A, builder);
        assertGt(earned, 0, "and earning the pool");
    }

    /// The pool a route earned while no stake counted there is paid to the first stake that counts, through the route's
    /// running sum: nothing is taken out of the pool for a bounty.
    function test_incomeBeforeAnyStakeCountsGoesToTheFirstStakeThatCounts() public {
        for (uint256 i; i < 5; ++i) {
            _use(stranger, ENTRY_A);
        }
        uint256 idle = st.idleOf(ROUTE_A);
        assertGt(idle, 0, "held while no stake counts");
        assertEq(idle, _pooledA(), "the whole pool so far");
        _pledge(poster, DOMAIN, 10 * K);
        _use(poster, ENTRY_A); // the release stakes the builder's part
        _use(stranger, ENTRY_A); // served for another identity: the builder's check
        _warp(1);
        _use(stranger, ENTRY_A); // the route folds the builder's stake in, and with it what waited
        assertEq(st.idleOf(ROUTE_A), 0);
        vm.prank(builder);
        uint256 got = s.collectPool(ROUTE_A);
        assertGt(got, idle, "the builder, the only stake counting, is paid what waited and the lines since");
        assertLe(_pooledA(), 10, "the whole pool, but rounding dust");
    }

    /// The pledger's rest, staked on the route at the release, weighs early like any stake there (R6.38, rule 4), by
    /// the route's paid use at that moment: the releasing line's own included.
    function test_thePledgersStakeWeighsTheRoutesEarlyWeightWhenStaked() public {
        _pledge(poster, DOMAIN, 10 * K);
        for (uint256 i; i < 20; ++i) {
            _use(stranger, ENTRY_A);
        }
        _use(poster, ENTRY_A);
        (uint256 w, uint256 paid,) = st.weightOf(ROUTE_A, poster);
        assertEq(paid, 21 * _price(), "twenty lines and the releasing one");
        uint256 staked = _staked(ROUTE_A, poster);
        assertEq(staked, 5 * K);
        assertEq(w, staked * RoutePool.earlyMult(paid, 120_000, st.earlyHalflife()) / 10_000, "the early weight then");
    }

    // ─────────────────────────────────────────── wiring

    function test_onlyTheBountiesStakeAReleasedPledge() public {
        vm.prank(stranger);
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.bounty(stranger, 1, ROUTE_A);
        vm.prank(stranger);
        vm.expectRevert(RouteStakes.NotSettlement.selector);
        st.stakeFor(stranger, ROUTE_A, 1);
    }

    function test_settlementRefusesBountiesNamingAnother() public {
        LeanSettlement next = LeanSettlement(vm.computeCreateAddress(address(this), vm.getNonce(address(this)) + 3));
        RouteStakes books = new RouteStakes(next, EPOCH);
        Domains d = new Domains(next, TestZone.anchors(), ESCROW_WAIT, EPOCH, DOMAIN_DEPOSIT, WITNESS_FEE, MINORITY_LOSS);
        Bounties wrong = new Bounties(LeanSettlement(address(0xBEEF)), unb);
        vm.expectRevert(LeanSettlement.WrongStakes.selector);
        new LeanSettlement(usdc, unb, EPOCH, UNBOND, platform, pool, IIdentityRegistry(address(0)), books, d, address(wrong));
    }

    /// The parameters as `protocol/params.toml` [bounty] and [claims] adopt them (spec §80).
    function test_theAdoptedParameters() public view {
        assertEq(b.BUILDER_SHARE_BPS(), 5_000, "bounty.builder_share 0.5");
        assertEq(b.BURN_BPS(), 500, "bounty.burn 0.05, of the pledge");
        assertEq(b.PLATFORM_BPS(), 500, "bounty.platform 0.05, of the pledge");
        assertEq(s.unbondEpochs(), 1, "claims.unbond, one epoch (Lewis, 8 November 2026)");
        (uint256 toBuilder, uint256 burned, uint256 toPlatform, uint256 staked) = b.split(20 * K);
        assertEq(toBuilder, 8 * K, "the builder nets 40%");
        assertEq(burned, K);
        assertEq(toPlatform, K);
        assertEq(staked, 10 * K);
    }
}

/// Random pledges, withdrawals, listings toggled and uses by three wallets, one of them also the builder of entry A.
contract BountiesHandler is BountiesBase {
    uint256 public ghostOpen;
    uint256 public selfProfit; // UNB a self-dealing release ever gained; must stay zero
    uint256 public releases;
    address[3] internal actors;

    function b_() external view returns (Bounties) {
        return b;
    }

    function unb_() external view returns (UNB) {
        return unb;
    }

    function site_() external view returns (bytes32) {
        return SITE;
    }

    function init() external {
        setUp();
        actors = [poster, stranger, builder];
    }

    function pledge(uint256 who, uint256 amount) external {
        address a = actors[who % 3];
        amount = bound(amount, 1, 50 * K);
        _pledge(a, DOMAIN, amount);
        ghostOpen += amount;
    }

    /// A withdrawal goes through exactly when the pledge is open and no entry for the site is live.
    function withdraw(uint256 who) external {
        address a = actors[who % 3];
        Bounties.Pledge memory d = _p(SITE, a);
        vm.prank(a);
        try b.withdraw(SITE, a) returns (uint256 out) {
            require(d.open != 0 && s.liveOn(SITE) == 0, "withdrew past the rule");
            ghostOpen -= out;
        } catch {
            require(d.open == 0 || s.liveOn(SITE) != 0, "refused within the rule");
        }
    }

    function toggle(bool onB) external {
        (address who, bytes32 e) = onB ? (builder2, ENTRY_B) : (builder, ENTRY_A);
        (,,, bool live) = s.entry(e);
        vm.prank(who);
        if (live) s.delistEntry(e);
        else s.relistEntry(e);
    }

    function warp(uint8 n) external {
        _warp(uint64(bound(n, 1, 3)));
    }

    /// Someone uses entry A or B: a pledger's own counting use of an entry on its site releases its pledge; anyone
    /// else's line is paid and releases nothing.
    function use(uint256 who, bool onB) external {
        address a = actors[who % 3];
        bytes32 e = onB ? ENTRY_B : ENTRY_A;
        (address c, bytes32 site,,) = s.entry(e);
        Bounties.Pledge memory d = _p(SITE, a);
        bool should = site == SITE && d.open != 0;
        bool self = a == builder && c == builder;
        uint256 before = unb.balanceOf(builder) + _filled(builder);
        _use(a, e);
        Bounties.Pledge memory after_ = _p(SITE, a);
        if (!should) {
            require(after_.open == d.open, "nothing moved");
            return;
        }
        require(after_.open == 0, "a due release always happens");
        ghostOpen -= d.open;
        ++releases;
        if (self) {
            // Its own use's line pays its own route's pool, USDC; in UNB, gaining means more back than its pledge.
            uint256 afterwards = unb.balanceOf(builder) + _filled(builder);
            if (afterwards > before + d.open) selfProfit += afterwards - before - d.open;
        }
    }
}

contract BountiesInvariants is Test {
    BountiesHandler h;

    function setUp() public {
        h = new BountiesHandler();
        h.init();
        targetContract(address(h));
        bytes4[] memory sel = new bytes4[](5);
        sel[0] = BountiesHandler.pledge.selector;
        sel[1] = BountiesHandler.withdraw.selector;
        sel[2] = BountiesHandler.warp.selector;
        sel[3] = BountiesHandler.use.selector;
        sel[4] = BountiesHandler.toggle.selector;
        targetSelector(FuzzSelector(address(h), sel));
    }

    /// The bounties hold exactly what they owe, every open pledge, and nothing of a released one (R8.10: the builder's
    /// part is stake on the route, not a grant held here).
    function invariant_holdsWhatItOwes() public view {
        Bounties b = h.b_();
        assertEq(b.held(), h.ghostOpen());
        assertEq(h.unb_().balanceOf(address(b)), b.held());
        assertEq(b.openOn(h.site_()), h.ghostOpen());
    }

    /// A builder that pledges on its own site and uses its own route never gets back more than it pledged (R8.29).
    function invariant_selfDealingNeverProfits() public view {
        assertEq(h.selfProfit(), 0);
    }
}
