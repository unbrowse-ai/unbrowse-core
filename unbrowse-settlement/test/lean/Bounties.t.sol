// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {Bounties} from "../../src/lean/Bounties.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {FraudCourt} from "../../src/lean/FraudCourt.sol";
import {SP1MockVerifier} from "../../src/lean/ISP1Verifier.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {IIdentityRegistry, Listings} from "../../src/lean/Listings.sol";
import {LEAK_PROGRAM} from "../utils/Stakes.sol";
import {TestZone} from "./fixtures/TestZone.sol";

/// One Settlement with its bounties, two builders' entries on two routes, and wallets that post, pay and check.
abstract contract BountiesBase is Test {
    uint64 constant EPOCH = 1 days;
    uint256 constant BOND_FLOOR = 2 ether;
    uint256 constant BOND_OPEN = 10 ether; // a builder joins at this base, its bond empty
    uint64 constant UNBOND = 30; // claims.unbond: the unstake period, and a bounty stake's withdrawal wait
    uint256 constant SEED = 1_000_000 ether;
    uint64 constant ESCROW_WAIT = 14;
    uint256 constant K = 1_000 ether; // bounty.minimum
    string constant INTENT = "index shop.example";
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
    bytes32 intent;

    mapping(bytes32 => string) internal _contentOf;
    mapping(address => uint256) internal _ownerKeys;
    mapping(uint256 => address) internal _posterOf;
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
        SP1MockVerifier ver = new SP1MockVerifier();
        LeanSettlement next = LeanSettlement(vm.computeCreateAddress(address(this), vm.getNonce(address(this)) + 3));
        st = new RouteStakes(next, EPOCH, ver, LEAK_PROGRAM);
        Domains d = new Domains(next, TestZone.anchors(), ESCROW_WAIT, EPOCH);
        b = new Bounties(next, unb);
        s = new LeanSettlement(
            usdc, unb, EPOCH, BOND_FLOOR, BOND_OPEN, UNBOND, platform, pool, IIdentityRegistry(address(0)), st, d,
            address(b)
        );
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
        intent = b.intentOf(INTENT);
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

    function _post(address who, uint256 amount) internal returns (uint256 id) {
        _unb(who, amount);
        vm.prank(who);
        id = b.post(INTENT, amount);
        _posterOf[id] = who;
    }

    function _report(address who, bytes32 entry) internal returns (uint256 rid) {
        vm.prank(who);
        rid = b.report(intent, entry);
    }

    struct Paid {
        address agent;
        uint64 epoch;
        LeanSettlement.Line line;
    }

    /// `p` pays for one passed line on `entry` through its agent key `pk`, claimed at once.
    function _pay(address p, uint256 pk, bytes32 entry) internal returns (Paid memory x) {
        return _payAmount(p, pk, entry, _price());
    }

    /// `p` pays `amount` for one passed line on `entry` through its agent key `pk`, claimed at once.
    function _payAmount(address p, uint256 pk, bytes32 entry, uint256 amount) internal returns (Paid memory x) {
        x.line = LeanSettlement.Line(_ix++, entry, amount, true, new address[](0));
        x.agent = vm.addr(pk);
        x.epoch = s.epoch();
        LeanSettlement.Voucher memory v = LeanSettlement.Voucher(
            p, x.agent, x.epoch, s.claimedOf(p, x.agent, x.epoch) + amount, 0, 0, s.lineLeaf(x.line)
        );
        (uint8 sv, bytes32 r, bytes32 ss) = vm.sign(pk, s.voucherDigest(v));
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        vs[0] = v;
        bytes[] memory sigs = new bytes[](1);
        sigs[0] = abi.encodePacked(r, ss, sv);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = x.line;
        s.claimBatch(vs, sigs, ls, new bytes32[][](1));
    }

    /// `p` pays for one passed line on `entry` and submits it as its check (R6.29), through the court.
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
        (uint8 pv, bytes32 pr, bytes32 ps) = vm.sign(_ownerKeys[p], st.court().payerDigest(p, p));
        (Listings.Listing memory l, bytes memory lsig) = _listing(entryOwner, entry, domain);
        FraudCourt court = st.court();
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

    /// The stake's poster verifies report `rid` with its paid line `x` (R8.26): only the poster may.
    function _release(uint256 id, uint256 rid, Paid memory x) internal {
        address who = _posterOf[id];
        vm.prank(who == address(0) ? poster : who);
        b.release(id, rid, x.agent, x.epoch, x.line);
    }

    function _filled(address w) internal view returns (uint256 f) {
        (f,,,,,,) = s.bondOf(w);
    }

    function _staked(bytes32 route, address w) internal view returns (uint256 x) {
        (x,,) = st.stakeOf(route, w);
    }

    function _warp(uint64 n) internal {
        vm.warp(block.timestamp + uint256(n) * EPOCH);
    }
}

contract BountiesTest is BountiesBase {
    // ─────────────────────────────────────────── posting (R8.1 to R8.3)

    function test_aStakeIsAWholeNumberOfThousands() public {
        _unb(poster, 10 * K);
        uint256[4] memory bad = [uint256(0), K - 1, K + 1, K * 3 / 2];
        for (uint256 i; i < bad.length; ++i) {
            vm.prank(poster);
            vm.expectRevert(Bounties.BadAmount.selector);
            b.post(INTENT, bad[i]);
        }
        vm.prank(poster);
        uint256 id = b.post(INTENT, 2 * K);
        assertEq(b.bountyOf(id).amount, 2 * K);
        assertEq(unb.balanceOf(address(b)), 2 * K, "the cost of posting is the UNB locked: no fee");
        assertEq(unb.balanceOf(poster), 8 * K);
    }

    function testFuzz_anyMultipleOfAThousandPosts(uint256 n) public {
        n = bound(n, 1, 1_000_000);
        uint256 id = _post(poster, n * K);
        assertEq(b.bountyOf(id).amount, n * K);
    }

    function test_stakesStackEachKeepingItsPoster() public {
        uint256 a = _post(poster, 3 * K);
        uint256 c = _post(stranger, 5 * K);
        assertTrue(a != c);
        assertEq(b.openOn(intent), 8 * K);
        assertEq(b.bountyOf(a).poster, poster);
        assertEq(b.bountyOf(c).poster, stranger);
        // One is released on its own poster's call; the other stays open.
        uint256 rid = _report(builder, ENTRY_A);
        _release(a, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        assertEq(uint8(b.bountyOf(a).state), uint8(Bounties.State.Released));
        assertEq(uint8(b.bountyOf(c).state), uint8(Bounties.State.Open));
        assertEq(b.openOn(intent), 5 * K);
    }

    function test_aStakeNeverExpires() public {
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, ENTRY_A);
        _warp(3_650);
        _release(id, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
    }

    // ─────────────────────────────────────────── reporting (R8.4)

    function test_onlyAnEntrysOwnLiveBuilderReportsIt() public {
        vm.prank(stranger);
        vm.expectRevert(Bounties.NotBuilder.selector);
        b.report(intent, ENTRY_A);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        vm.prank(builder);
        vm.expectRevert(Bounties.NotBuilder.selector);
        b.report(intent, ENTRY_A);
    }

    // ─────────────────────────────────────────── the release: the poster verifies by use (R8.26)

    /// x = 100,000 UNB at β = 50%: 5,000 burned and 5,000 to the platform out of the builder's 50,000; of the 40,000
    /// left, BOND_OPEN fills its bond and the rest vests; 50,000 is the poster's stake on the route (R8.9, R8.10, R8.27).
    function test_releaseSplitsHalfToTheBuilderFillingItsBondFirst() public {
        uint256 x = 100 * K;
        uint256 id = _post(poster, x);
        uint256 rid = _report(builder, ENTRY_A);
        Paid memory p = _pay(poster, POSTER_AGENT, ENTRY_A);
        uint256 withheld = _filled(builder); // the paid call withheld some of the builder's USDC into its bond
        uint256 supply = unb.totalSupply();
        _release(id, rid, p);

        assertEq(supply - unb.totalSupply(), 5 * K, "5% of the stake burned");
        assertEq(unb.balanceOf(platform), 5 * K, "5% to the platform");
        assertEq(_filled(builder), BOND_OPEN, "the builder's part filled its bond to its base first");
        Bounties.Grant memory g = b.grantOf(1);
        assertEq(g.builder, builder);
        assertEq(g.amount, 40 * K - (BOND_OPEN - withheld), "the rest of its part vests");
        assertEq(_filled(poster), 50 * K, "the rest is in the poster's bond");
        assertEq(_staked(ROUTE_A, poster), 50 * K, "and staked on the reported entry's route");
        assertEq(b.bountyOf(id).amount, 50 * K);
        assertEq(b.bountyOf(id).route, ROUTE_A);
        assertEq(unb.balanceOf(address(b)), g.amount, "the bounties hold only the vesting grant");
        assertEq(b.held(), g.amount);
        (uint256 toBuilder, uint256 burned, uint256 toPlatform, uint256 staked) = b.split(x);
        assertEq(toBuilder + burned + toPlatform + staked, x, "the release conserves the stake");
    }

    /// The poster's stake left on the route is ordinary route stake: it takes it back with `unstakeFrom` and unbonds.
    function test_thePostersStakeIsOrdinaryRouteStake() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, ENTRY_A);
        _release(id, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        vm.prank(poster);
        st.unstakeFrom(ROUTE_A, 5 * K);
        assertEq(st.assigned(poster), 5 * K, "taken off, still cooling");
        _warp(UNBOND);
        vm.startPrank(poster);
        st.release(ROUTE_A);
        s.requestUnbond(5 * K);
        vm.stopPrank();
        _warp(UNBOND);
        vm.prank(poster);
        s.unbond();
        assertEq(unb.balanceOf(poster), 5 * K, "taken back as any stake: unstaked, cooled, unbonded");
    }

    function test_othersCallsNeverRelease() public {
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, ENTRY_A);
        Paid memory p = _pay(stranger, STRANGER_AGENT, ENTRY_A);
        vm.expectRevert(Bounties.NotPaid.selector);
        _release(id, rid, p);
        // The builder's own calls neither.
        p = _pay(builder, uint256(keccak256("builder-agent")), ENTRY_A);
        vm.expectRevert(Bounties.NotPaid.selector);
        _release(id, rid, p);
        // Nor a stranger's line passed off as the poster's own key's.
        p = _pay(stranger, STRANGER_AGENT, ENTRY_A);
        p.agent = vm.addr(POSTER_AGENT);
        vm.expectRevert(Bounties.NotPaid.selector);
        _release(id, rid, p);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
    }

    function testFuzz_othersCallsNeverRelease(uint8 calls) public {
        calls = uint8(bound(calls, 1, 20));
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, ENTRY_A);
        for (uint256 i; i < calls; ++i) {
            Paid memory p = _pay(stranger, STRANGER_AGENT, ENTRY_A);
            vm.expectRevert(Bounties.NotPaid.selector);
            _release(id, rid, p);
        }
        assertEq(b.openOn(intent), K, "volume from other wallets moves nothing");
    }

    function test_theCallMustBeToTheReportedEntry() public {
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, ENTRY_A);
        Paid memory p = _pay(poster, POSTER_AGENT, ENTRY_B);
        vm.expectRevert(Bounties.NotReported.selector);
        _release(id, rid, p);
        // A report on another intent doesn't release it.
        vm.prank(builder2);
        uint256 other = b.report(keccak256("index elsewhere"), ENTRY_B);
        vm.expectRevert(Bounties.NotReported.selector);
        _release(id, other, p);
    }

    function test_aFailedLineNeverReleases() public {
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, ENTRY_A);
        Paid memory p = _pay(poster, POSTER_AGENT, ENTRY_A);
        p.line.passed = false;
        vm.expectRevert(Bounties.NotPassed.selector);
        _release(id, rid, p);
    }

    function test_aLineNeverClaimedNeverReleases() public {
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, ENTRY_A);
        LeanSettlement.Line memory l = LeanSettlement.Line(999, ENTRY_A, _price(), true, new address[](0));
        uint64 e = s.epoch();
        address a = vm.addr(POSTER_AGENT);
        vm.prank(poster);
        vm.expectRevert(Bounties.NotPaid.selector);
        b.release(id, rid, a, e, l);
    }

    function test_aCallBeforeThePostDoesntCount() public {
        Paid memory p = _pay(poster, POSTER_AGENT, ENTRY_A);
        _warp(1);
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, ENTRY_A);
        vm.expectRevert(Bounties.TooEarly.selector);
        _release(id, rid, p);
    }

    function test_aStakeIsReleasedOnce() public {
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, ENTRY_A);
        _release(id, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        Paid memory again = _pay(poster, POSTER_AGENT, ENTRY_A);
        vm.expectRevert(Bounties.NotOpen.selector);
        _release(id, rid, again);
        uint256 rid2 = _report(builder2, ENTRY_B);
        Paid memory onB = _pay(poster, POSTER_AGENT, ENTRY_B);
        vm.expectRevert(Bounties.NotOpen.selector);
        _release(id, rid2, onB);
    }

    function test_aDelistedEntrysReportReleasesNothing() public {
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, ENTRY_A);
        Paid memory p = _pay(poster, POSTER_AGENT, ENTRY_A);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        vm.expectRevert(Bounties.NotBuilder.selector);
        _release(id, rid, p);
    }

    // ─────────────────────────────────────────── self-dealing (R8.29, `Unb.bounty_self_dealing_loses`)

    /// A poster that builds and verifies its own bounty gets back its stake less the burn and platform shares, whatever
    /// x is: it never profits, and loses strictly from 20 UNB-units up (`Unb.bounty_self_dealing_strict`).
    function testFuzz_selfDealingNeverProfits(uint256 n) public {
        n = bound(n, 1, 100_000);
        uint256 share = b.BUILDER_SHARE_BPS();
        uint256 x = n * K;
        _unb(builder, x);
        vm.prank(builder);
        uint256 id = b.post(INTENT, x);
        _posterOf[id] = builder;
        uint256 rid = _report(builder, ENTRY_A);
        Paid memory p = _pay(builder, uint256(keccak256("builder-agent")), ENTRY_A);
        // What it holds in UNB, the stake it posted included (its own paid call withheld some USDC into its bond).
        uint256 before = unb.balanceOf(builder) + _filled(builder) + x;
        _release(id, rid, p);
        uint256 grant = b.grantOf(1).amount;
        uint256 back = unb.balanceOf(builder) + _filled(builder) + grant;
        uint256 part = x * share / 10_000;
        assertEq(back, before - x + (part - x / 20 - x / 20) + (x - part), "bountySelfBack");
        assertEq(before - back, 2 * (x / 20), "it loses exactly the burn and the platform shares");
        assertLt(back, before, "never a profit");
    }

    // ─────────────────────────────────────────── withdrawing (R8.6)

    function test_withdrawWaitsTheUnstakePeriod() public {
        uint256 id = _post(poster, 4 * K);
        vm.prank(poster);
        vm.expectRevert(Bounties.NotRequested.selector);
        b.withdraw(id);
        vm.prank(stranger);
        vm.expectRevert(Bounties.NotPoster.selector);
        b.requestWithdraw(id);
        vm.prank(poster);
        b.requestWithdraw(id);
        assertEq(b.bountyOf(id).exitAt, s.epoch() + s.unbondEpochs());
        assertEq(s.unbondEpochs(), 30, "claims.unbond");
        _warp(UNBOND - 1);
        vm.prank(poster);
        vm.expectRevert(Bounties.TooEarly.selector);
        b.withdraw(id);
        _warp(1);
        vm.prank(poster);
        assertEq(b.withdraw(id), 4 * K);
        assertEq(unb.balanceOf(poster), 4 * K, "back in full");
        assertEq(b.openOn(intent), 0);
        vm.prank(poster);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.withdraw(id);
    }

    function test_aReleaseDueInsideTheWithdrawWindowStillPays() public {
        uint256 id = _post(poster, 4 * K);
        uint256 rid = _report(builder, ENTRY_A);
        vm.prank(poster);
        b.requestWithdraw(id);
        _warp(UNBOND - 1);
        _release(id, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
        _warp(1);
        vm.prank(poster);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.withdraw(id);
    }

    // ─────────────────────────────────────────── a failed route (R8.5)

    /// The route fails: the poster's 5,000 left on it comes back to the bounty, open, and the next route it verifies is a
    /// release of what remains (R8.5): builder2's part is 2,500, 250 burned and 250 to the platform out of it, and 2,500
    /// stays staked on route B in the poster's name.
    function test_aFailedRoutesStakeIsReleasedAgainToTheNextRouteThePosterVerifies() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, ENTRY_A);
        _release(id, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        assertEq(_staked(ROUTE_A, poster), 5 * K);
        vm.expectRevert(Bounties.NotFailed.selector);
        b.reopen(id);

        Paid memory early = _pay(poster, POSTER_AGENT, ENTRY_B);
        _warp(1);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        assertEq(uint8(b.failureOf(id)), uint8(Bounties.Failure.Dark));
        uint256 posterBond = _filled(poster);
        uint256 heldBefore = b.held();
        b.reopen(id);
        assertEq(_staked(ROUTE_A, poster), 0, "off the failed route");
        assertEq(st.assigned(poster), 0, "uncooled: nothing left cooling on it");
        assertEq(_filled(poster), posterBond - 5 * K, "out of the poster's bond");
        assertEq(b.held(), heldBefore + 5 * K, "back on the bounty");
        assertEq(b.openOn(intent), 5 * K);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
        assertEq(b.bountyOf(id).amount, 5 * K);
        uint256 rid2 = _report(builder2, ENTRY_B);
        vm.expectRevert(Bounties.TooEarly.selector);
        _release(id, rid2, early);

        Paid memory onB = _pay(poster, POSTER_AGENT, ENTRY_B);
        uint256 bond2 = _filled(builder2); // after its paid call's withholding
        uint256 supply = unb.totalSupply();
        uint256 plat = unb.balanceOf(platform);
        _release(id, rid2, onB);
        uint256 grant = b.grantOf(2).amount;
        assertEq(_filled(builder2) - bond2 + grant, 2_000 ether, "the next builder nets 40% of what remained");
        assertEq(supply - unb.totalSupply(), 250 ether, "5% of it burned");
        assertEq(unb.balanceOf(platform) - plat, 250 ether, "5% of it to the platform");
        assertEq(_staked(ROUTE_B, poster), 2_500 ether, "the rest staked on the new route");
        assertEq(_filled(poster), posterBond - 5 * K + 2_500 ether);
        assertEq(b.held(), heldBefore + grant, "it holds only what vests");
        Bounties.Bounty memory d = b.bountyOf(id);
        assertEq(d.route, ROUTE_B);
        assertEq(d.builder, builder2);
        assertEq(d.amount, 2_500 ether);
        assertEq(uint8(d.state), uint8(Bounties.State.Released));
    }

    /// Sim table 4 (sim/bounty-2026-11-02, builder share 50%): a 20,000 UNB bounty stake released, its route failing and the
    /// stake moving on, four times. Each row is (stake, builder nets, burned cumulative, left for the poster).
    function test_rereleasesMatchSimTable4() public {
        uint256[4][4] memory rows = [
            [uint256(20_000), 8_000, 1_000, 10_000],
            [uint256(10_000), 4_000, 1_500, 5_000],
            [uint256(5_000), 2_000, 1_750, 2_500],
            [uint256(2_500), 1_000, 1_875, 1_250]
        ];
        uint256 id = _post(poster, 20 * K);
        uint256 supply = unb.totalSupply();
        uint256 plat = unb.balanceOf(platform);
        bytes32 failed;
        for (uint256 i; i < 4; ++i) {
            // A new builder lists a new route and reports it; the poster verifies it by use.
            string memory tag = vm.toString(i);
            address bld = _named(string.concat("builder-row-", tag));
            bytes32 entry = _id(string.concat("entry-row-", tag));
            _list(bld, entry, string.concat("row", tag, ".example"));
            bytes32 route = s.entryRoute(entry);
            if (i != 0) {
                // The last route fails and the stake comes back open.
                Bounties.Bounty memory last = b.bountyOf(id);
                vm.prank(last.builder);
                s.delistEntry(last.entry);
                b.reopen(id);
                assertEq(b.bountyOf(id).amount, rows[i][0] * 1 ether, "stake");
                assertEq(_staked(failed, poster), 0);
            }
            uint256 rid = _report(bld, entry);
            Paid memory p = _pay(poster, POSTER_AGENT, entry);
            uint256 bond0 = _filled(bld);
            uint256 g0 = b.nextGrant();
            _release(id, rid, p);
            uint256 grant = b.nextGrant() == g0 ? 0 : b.grantOf(g0).amount;
            assertEq(_filled(bld) - bond0 + grant, rows[i][1] * 1 ether, "builder nets");
            assertEq(supply - unb.totalSupply(), rows[i][2] * 1 ether, "burned (cumulative)");
            assertEq(unb.balanceOf(platform) - plat, rows[i][2] * 1 ether, "platform (cumulative), as much as burned");
            assertEq(_staked(route, poster), rows[i][3] * 1 ether, "left for the poster");
            assertEq(b.bountyOf(id).amount, rows[i][3] * 1 ether);
            failed = route;
        }
    }

    function test_whatThePosterTookOffIsntMoved() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, ENTRY_A);
        _release(id, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        vm.prank(poster);
        st.unstakeFrom(ROUTE_A, 2 * K);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        b.reopen(id);
        assertEq(b.bountyOf(id).amount, 3 * K, "only the bounty stake still on the route comes back");
        uint256 rid2 = _report(builder2, ENTRY_B);
        _release(id, rid2, _pay(poster, POSTER_AGENT, ENTRY_B));
        assertEq(_staked(ROUTE_B, poster), 1_500 ether, "half of the 3,000 left");
        assertEq(st.assigned(poster), 3_500 ether, "1,500 on B, 2,000 still cooling off A");
    }

    function test_aReopenWithNothingLeftClosesTheStake() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, ENTRY_A);
        _release(id, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        vm.prank(poster);
        st.unstakeFrom(ROUTE_A, 5 * K);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        b.reopen(id);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Withdrawn));
        assertEq(b.openOn(intent), 0);
        vm.expectRevert(Bounties.NotFailed.selector);
        b.reopen(id);
    }

    /// A reopened stake is a bounty stake again: a report on it the poster leaves unanswered burns what remains (R8.5,
    /// R8.28).
    function test_aReopenedStakeBurnsOnSilence() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, ENTRY_A);
        _release(id, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        b.reopen(id);
        vm.expectRevert(Bounties.NotReported.selector);
        b.burnSilent(id, rid); // the report it already verified, before the reopen, doesn't count
        uint256 rid2 = _report(builder2, ENTRY_B);
        _warp(b.RESPOND_WINDOW() + 1);
        uint256 supply = unb.totalSupply();
        b.burnSilent(id, rid2);
        assertEq(supply - unb.totalSupply(), 5 * K, "what remained, whole");
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Burned));
    }

    function test_aConvictedOrTakenDownBuilderReopens() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, ENTRY_A);
        _release(id, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        vm.prank(address(st.court()));
        st.forfeitLeak(builder, ROUTE_A, ENTRY_A);
        // The forfeit also makes it leave, so its entry reads dark first.
        assertTrue(b.failureOf(id) != Bounties.Failure.None);
        b.reopen(id);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
    }

    // ─────────────────────────────────────────── vesting (R8.11)

    function test_theBuildersExcessVestsThenPays() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, ENTRY_A);
        Paid memory p = _pay(poster, POSTER_AGENT, ENTRY_A);
        uint256 withheld = _filled(builder);
        _release(id, rid, p);
        uint256 g = b.grantOf(1).amount;
        assertEq(g, 4 * K - (BOND_OPEN - withheld));
        _warp(13);
        vm.expectRevert(Bounties.TooEarly.selector);
        b.collect(1);
        _warp(1);
        vm.prank(stranger);
        b.collect(1);
        assertEq(unb.balanceOf(builder), g, "to the builder, never the caller");
        assertEq(unb.balanceOf(stranger), 0);
        vm.expectRevert(Bounties.NoGrant.selector);
        b.collect(1);
    }

    function test_aFraudBeforeVestingBurnsTheGrant() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, ENTRY_A);
        _release(id, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        uint256 g = b.grantOf(1).amount;
        _warp(5);
        vm.prank(address(st.court()));
        st.forfeitLeak(builder, ROUTE_A, ENTRY_A);
        _warp(9);
        uint256 supply = unb.totalSupply();
        b.collect(1);
        assertEq(supply - unb.totalSupply(), g, "burned whole");
        assertEq(unb.balanceOf(builder), 0);
    }

    function test_vestedBountyUnbIsNeverClawedBack() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, ENTRY_A);
        _release(id, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        uint256 g = b.grantOf(1).amount;
        _warp(14);
        vm.prank(address(st.court()));
        st.forfeitLeak(builder, ROUTE_A, ENTRY_A);
        b.collect(1);
        assertEq(unb.balanceOf(builder), g);
    }

    // ─────────────────────────────────────────── a verified builder's fraud (R8.30)

    /// The poster verifies by use and then checks the entry to keep its bounty stake earning (so it backs the entry), a
    /// verifier with its own stake checks the entry too, then the builder is convicted of equivocation and the burn
    /// stands: the verifier's stake is burned, none of the poster's bounty stake is.
    function test_aConvictedBuilderBurnsNoneOfThePostersBountyStake() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, ENTRY_A);
        _release(id, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        assertEq(_staked(ROUTE_A, poster), 5 * K);
        _checkPay(poster, POSTER_AGENT, ENTRY_A, builder, DOMAIN);

        address v = _named("verifier");
        uint256 vpk = uint256(keccak256("verifier-agent"));
        _payer(v, vpk);
        _unb(v, 1 * K);
        vm.startPrank(v);
        s.postBond(1 * K);
        st.stakeOn(ROUTE_A, 1 * K);
        vm.stopPrank();
        _checkPay(v, vpk, ENTRY_A, builder, DOMAIN);

        uint64 e = s.epoch();
        vm.prank(address(st.court()));
        (uint32 k,) = st.convict(builder, ROUTE_A, ENTRY_A, e, e + 7);
        st.register(ROUTE_A, poster, k);
        st.register(ROUTE_A, v, k);
        vm.prank(address(st.court()));
        st.decide(ROUTE_A, k, false);

        uint256 posterBond = _filled(poster);
        uint256 vBond = _filled(v);
        st.unfreeze(ROUTE_A, k, poster);
        st.unfreeze(ROUTE_A, k, v);
        assertEq(_filled(poster), posterBond, "the poster's bounty stake is not backing a proof takes");
        assertLt(_filled(v), vBond, "the verifier's own stake is");
    }

    /// Taking bounty stake off a route ends its shelter: stake put back later is ordinary backing.
    function test_restakedOwnUnbIsntShelteredAsBounty() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, ENTRY_A);
        _release(id, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        vm.prank(poster);
        st.unstakeFrom(ROUTE_A, 5 * K);
        _warp(UNBOND);
        vm.startPrank(poster);
        st.release(ROUTE_A);
        st.stakeOn(ROUTE_A, 5 * K);
        vm.stopPrank();
        _checkPay(poster, POSTER_AGENT, ENTRY_A, builder, DOMAIN);
        uint64 e = s.epoch();
        vm.prank(address(st.court()));
        (uint32 k,) = st.convict(builder, ROUTE_A, ENTRY_A, e, e + 7);
        st.register(ROUTE_A, poster, k);
        vm.prank(address(st.court()));
        st.decide(ROUTE_A, k, false);
        uint256 before = _filled(poster);
        st.unfreeze(ROUTE_A, k, poster);
        assertLt(_filled(poster), before, "burned like any backing");
    }

    // ─────────────────────────────────────────── the respond window (R8.28)

    function test_silenceBurnsTheWholeStakeAfter30Epochs() public {
        assertEq(b.RESPOND_WINDOW(), 30, "bounty.respond_window");
        uint256 id = _post(poster, 7 * K);
        uint256 rid = _report(builder, ENTRY_A);
        assertEq(b.unanswered(id), 1);
        _warp(30);
        vm.expectRevert(Bounties.TooEarly.selector);
        b.burnSilent(id, rid);
        _warp(1);
        uint256 supply = unb.totalSupply();
        vm.prank(stranger);
        b.burnSilent(id, rid);
        assertEq(supply - unb.totalSupply(), 7 * K, "all of it");
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Burned));
        assertEq(b.openOn(intent), 0);
        assertEq(unb.balanceOf(address(b)), 0);
    }

    function test_declineIsFreePublicAndStopsTheBurn() public {
        uint256 id = _post(poster, 7 * K);
        uint256 rid = _report(builder, ENTRY_A);
        vm.prank(stranger);
        vm.expectRevert(Bounties.NotPoster.selector);
        b.decline(id, rid);
        vm.expectEmit(true, true, false, false, address(b));
        emit Bounties.Declined(id, rid);
        vm.prank(poster);
        b.decline(id, rid);
        assertTrue(b.declined(id, rid));
        assertEq(b.bountyOf(id).amount, 7 * K, "declining costs nothing");
        assertEq(b.unanswered(id), 0);
        vm.prank(poster);
        vm.expectRevert(Bounties.Answered.selector);
        b.decline(id, rid);
        _warp(100);
        vm.expectRevert(Bounties.Answered.selector);
        b.burnSilent(id, rid);
    }

    function test_verifyingStopsTheBurn() public {
        uint256 id = _post(poster, 7 * K);
        uint256 rid = _report(builder, ENTRY_A);
        _warp(30);
        _release(id, rid, _pay(poster, POSTER_AGENT, ENTRY_A));
        _warp(10);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.burnSilent(id, rid);
    }

    function test_aReportBeforeThePostAsksNothing() public {
        uint256 rid = _report(builder, ENTRY_A);
        uint256 id = _post(poster, K); // same epoch, but after the report
        assertEq(b.unanswered(id), 0);
        vm.prank(poster);
        vm.expectRevert(Bounties.NotReported.selector);
        b.decline(id, rid);
        _warp(100);
        vm.expectRevert(Bounties.NotReported.selector);
        b.burnSilent(id, rid);
    }

    /// Owner decision (option A), narrowed by the audit (B-3): the respond window keeps running through a requested
    /// withdrawal. A report made during the wait doesn't hold the withdrawal up, but silence past its window burns the
    /// stake whole while it is still here.
    function test_silenceBurnsAStakeBeingWithdrawn() public {
        uint256 id = _post(poster, 6 * K);
        vm.prank(poster);
        b.requestWithdraw(id);
        _warp(5);
        uint256 rid = _report(builder, ENTRY_A);
        _warp(UNBOND - 5); // the withdrawal is due; the poster doesn't take it
        _warp(5);
        vm.expectRevert(Bounties.TooEarly.selector);
        b.burnSilent(id, rid);
        _warp(1);
        uint256 supply = unb.totalSupply();
        vm.prank(stranger);
        b.burnSilent(id, rid);
        assertEq(supply - unb.totalSupply(), 6 * K, "the takeback didn't dodge it");
        assertEq(unb.balanceOf(poster), 0);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Burned));
    }

    function test_aDeclinedReportLetsTheWithdrawalThrough() public {
        uint256 id = _post(poster, 6 * K);
        uint256 rid = _report(builder, ENTRY_A);
        vm.prank(poster);
        b.requestWithdraw(id);
        _warp(UNBOND);
        vm.startPrank(poster);
        vm.expectRevert(Bounties.Unanswered.selector);
        b.withdraw(id);
        b.decline(id, rid);
        assertEq(b.withdraw(id), 6 * K);
        vm.stopPrank();
        assertEq(unb.balanceOf(poster), 6 * K);
    }

    /// Stacked stakes answer for themselves: one poster's decline doesn't answer for another's.
    function test_eachStakeAnswersOnItsOwn() public {
        uint256 a = _post(poster, K);
        uint256 c = _post(stranger, 2 * K);
        uint256 rid = _report(builder, ENTRY_A);
        vm.prank(poster);
        b.decline(a, rid);
        _warp(31);
        vm.expectRevert(Bounties.Answered.selector);
        b.burnSilent(a, rid);
        b.burnSilent(c, rid);
        assertEq(b.openOn(intent), K);
    }

    // ─────────────────────────────────────────── wiring

    function test_onlyTheBountiesFillBondsAsBounty() public {
        vm.prank(stranger);
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.bounty(stranger, 0, 0, ROUTE_A);
        vm.prank(stranger);
        vm.expectRevert(RouteStakes.NotSettlement.selector);
        st.bounty(stranger, 0, ROUTE_A, 1, 1);
    }

    function test_settlementRefusesBountiesNamingAnother() public {
        SP1MockVerifier ver = new SP1MockVerifier();
        LeanSettlement next = LeanSettlement(vm.computeCreateAddress(address(this), vm.getNonce(address(this)) + 3));
        RouteStakes books = new RouteStakes(next, EPOCH, ver, LEAK_PROGRAM);
        Domains d = new Domains(next, TestZone.anchors(), ESCROW_WAIT, EPOCH);
        Bounties wrong = new Bounties(LeanSettlement(address(0xBEEF)), unb);
        vm.expectRevert(LeanSettlement.WrongStakes.selector);
        new LeanSettlement(
            usdc, unb, EPOCH, BOND_FLOOR, BOND_OPEN, UNBOND, platform, pool, IIdentityRegistry(address(0)), books, d,
            address(wrong)
        );
    }

    /// The parameters as `protocol/params.toml` [bounty] and [claims] adopt them (spec §80).
    function test_theAdoptedParameters() public view {
        assertEq(b.BUILDER_SHARE_BPS(), 5_000, "bounty.builder_share 0.5");
        assertEq(b.BURN_BPS(), 500, "bounty.burn 0.05, of the stake");
        assertEq(b.PLATFORM_BPS(), 500, "bounty.platform 0.05, of the stake");
        assertEq(b.UNIT(), 1_000 ether, "bounty.minimum 1,000 UNB");
        assertEq(b.RESPOND_WINDOW(), 30, "bounty.respond_window 30 epochs");
        assertEq(b.VEST_EPOCHS(), 14, "claims.vest");
        assertEq(s.unbondEpochs(), 30, "claims.unbond");
        (uint256 toBuilder, uint256 burned, uint256 toPlatform, uint256 staked) = b.split(20 * K);
        assertEq(toBuilder, 8 * K, "the builder nets 40%");
        assertEq(burned, K);
        assertEq(toPlatform, K);
        assertEq(staked, 10 * K);
    }
}

/// Random posts, withdrawals, releases and collections by three wallets, one of them also the builder of entry A.
contract BountiesHandler is BountiesBase {
    uint256[] public ids;
    uint256 public ridA;
    uint256 public ridB;
    uint256 public ghostOpen;
    uint256 public ghostGrants;
    uint256 public selfProfit; // UNB a self-dealing release ever gained; must stay zero
    uint256 public releases;
    uint256 public selfReleases;
    uint256 public refused;
    address[3] internal actors;
    uint256[3] internal agentKeys;

    function b_() external view returns (Bounties) {
        return b;
    }

    function unb_() external view returns (UNB) {
        return unb;
    }

    function init() external {
        setUp();
        actors = [poster, stranger, builder];
        agentKeys = [POSTER_AGENT, STRANGER_AGENT, uint256(keccak256("builder-agent"))];
        ridA = _report(builder, ENTRY_A);
        ridB = _report(builder2, ENTRY_B);
    }

    function post(uint256 who, uint256 n) external {
        address a = actors[who % 3];
        n = bound(n, 1, 50);
        _unb(a, n * K);
        vm.prank(a);
        uint256 id = b.post(INTENT, n * K);
        _posterOf[id] = a;
        ids.push(id);
        ghostOpen += n * K;
    }

    function requestWithdraw(uint256 i) external {
        if (ids.length == 0) return;
        Bounties.Bounty memory d = b.bountyOf(ids[i % ids.length]);
        if (d.state != Bounties.State.Open) return;
        vm.prank(d.poster);
        b.requestWithdraw(ids[i % ids.length]);
    }

    function withdraw(uint256 i) external {
        if (ids.length == 0) return;
        uint256 id = ids[i % ids.length];
        Bounties.Bounty memory d = b.bountyOf(id);
        if (d.state != Bounties.State.Open || d.exitAt == 0 || s.epoch() < d.exitAt) return;
        // Only the reports counted when the withdrawal was asked hold it up; a later one never does.
        vm.prank(d.poster);
        try b.withdraw(id) returns (uint256 amount) {
            ghostOpen -= amount;
        } catch (bytes memory why) {
            require(bytes4(why) == Bounties.Unanswered.selector, "only an unanswered report holds it");
            require(b.unanswered(id) != 0, "and one is");
        }
    }

    uint256[] public rids;
    uint256 public silenceBurns;

    /// A builder reports again; every open stake on the intent now owes an answer. A builder has one live report per
    /// intent, so a report inside its last one's window is refused.
    function report(bool onB) external {
        (address who, bytes32 e) = onB ? (builder2, ENTRY_B) : (builder, ENTRY_A);
        vm.prank(who);
        try b.report(intent, e) returns (uint256 rid) {
            rids.push(rid);
        } catch (bytes memory why) {
            require(bytes4(why) == Bounties.Answered.selector, "only a live report refuses another");
        }
    }

    function decline(uint256 i, uint256 r) external {
        if (ids.length == 0 || rids.length == 0) return;
        uint256 id = ids[i % ids.length];
        uint256 rid = rids[r % rids.length];
        Bounties.Bounty memory d = b.bountyOf(id);
        if (d.state != Bounties.State.Open || rid < d.firstRid || b.declined(id, rid)) return;
        vm.prank(d.poster);
        b.decline(id, rid);
    }

    /// Anyone burns a stake left silent past the window; before it, or once answered, it is refused.
    function burnSilent(uint256 i, uint256 r) external {
        if (ids.length == 0 || rids.length == 0) return;
        uint256 id = ids[i % ids.length];
        uint256 rid = rids[r % rids.length];
        Bounties.Bounty memory d = b.bountyOf(id);
        if (d.state != Bounties.State.Open || rid < d.firstRid) return;
        if (b.declined(id, rid)) {
            vm.expectRevert(Bounties.Answered.selector);
            b.burnSilent(id, rid);
            return;
        }
        if (s.epoch() <= b.reportOf(rid).at + 30) {
            vm.expectRevert(Bounties.TooEarly.selector);
            b.burnSilent(id, rid);
            return;
        }
        uint256 supply = unb.totalSupply();
        b.burnSilent(id, rid);
        require(supply - unb.totalSupply() == d.amount, "burns it whole");
        ghostOpen -= d.amount;
        ++silenceBurns;
    }

    function warp(uint8 n) external {
        _warp(uint64(bound(n, 1, 20)));
    }

    /// The poster of a stake pays for entry A or B and its stake is released; another wallet's call is refused.
    function payAndRelease(uint256 i, bool onB, bool other) external {
        if (ids.length == 0) return;
        uint256 id = ids[i % ids.length];
        Bounties.Bounty memory d = b.bountyOf(id);
        if (d.state != Bounties.State.Open) return;
        bytes32 entry = onB ? ENTRY_B : ENTRY_A;
        uint256 rid = onB ? ridB : ridA;
        if (b.declined(id, rid)) return;
        uint256 k;
        for (; k < 3 && actors[k] != d.poster; ++k) {}
        if (other) {
            uint256 j = (k + 1) % 3;
            Paid memory q = _pay(actors[j], agentKeys[j], entry);
            vm.expectRevert(Bounties.NotPaid.selector);
            _release(id, rid, q);
            ++refused;
            return;
        }
        Paid memory p = _pay(d.poster, agentKeys[k], entry);
        bool self = d.poster == builder && !onB;
        uint256 before = unb.balanceOf(builder) + _filled(builder) + ghostGrants;
        uint256 grantsBefore = b.nextGrant();
        _release(id, rid, p);
        ghostOpen -= d.amount;
        ++releases;
        if (self) ++selfReleases;
        if (b.nextGrant() != grantsBefore) ghostGrants += b.grantOf(grantsBefore).amount;
        if (self) {
            // `before` excludes the stake it posted: gaining means more back than that stake.
            uint256 afterwards = unb.balanceOf(builder) + _filled(builder) + ghostGrants;
            if (afterwards > before + d.amount) selfProfit += afterwards - before - d.amount;
        }
    }

    function collect(uint256 g) external {
        uint256 n = b.nextGrant();
        if (n == 1) return;
        uint256 gid = 1 + g % (n - 1);
        Bounties.Grant memory gr = b.grantOf(gid);
        if (gr.amount == 0 || s.epoch() < gr.at + 14) return;
        b.collect(gid);
        ghostGrants -= gr.amount;
    }
}

contract BountiesInvariants is Test {
    BountiesHandler h;

    function setUp() public {
        h = new BountiesHandler();
        h.init();
        targetContract(address(h));
        bytes4[] memory sel = new bytes4[](9);
        sel[0] = BountiesHandler.post.selector;
        sel[1] = BountiesHandler.requestWithdraw.selector;
        sel[2] = BountiesHandler.withdraw.selector;
        sel[3] = BountiesHandler.warp.selector;
        sel[4] = BountiesHandler.payAndRelease.selector;
        sel[5] = BountiesHandler.collect.selector;
        sel[6] = BountiesHandler.report.selector;
        sel[7] = BountiesHandler.decline.selector;
        sel[8] = BountiesHandler.burnSilent.selector;
        targetSelector(FuzzSelector(address(h), sel));
    }

    /// The bounties hold exactly what they owe: every open stake and every grant still vesting.
    function invariant_holdsWhatItOwes() public view {
        Bounties b = h.b_();
        assertEq(b.held(), h.ghostOpen() + h.ghostGrants());
        assertEq(h.unb_().balanceOf(address(b)), b.held());
        assertEq(b.openOn(b.intentOf("index shop.example")), h.ghostOpen());
    }

    /// A poster that builds and verifies its own bounty never gets back more than it staked (R8.29).
    function invariant_selfDealingNeverProfits() public view {
        assertEq(h.selfProfit(), 0);
    }
}
