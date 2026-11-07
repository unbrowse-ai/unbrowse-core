// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {RoutePool} from "../../src/lean/RoutePool.sol";
import {Bounties} from "../../src/lean/Bounties.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {FraudCourt} from "../../src/lean/FraudCourt.sol";
import {SP1MockVerifier} from "../../src/lean/ISP1Verifier.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {IIdentityRegistry, Listings} from "../../src/lean/Listings.sol";
import {LEAK_PROGRAM, JUROR_STAKE, DOMAIN_DEPOSIT, WITNESS_FEE, MINORITY_LOSS} from "../utils/Stakes.sol";
import {TestZone} from "./fixtures/TestZone.sol";

/// One Settlement with its bounties, two builders' entries on two routes, and wallets that post, pay and check.
abstract contract BountiesBase is Test {
    uint64 constant EPOCH = 1 days;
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
        SP1MockVerifier ver = new SP1MockVerifier();
        LeanSettlement next = LeanSettlement(vm.computeCreateAddress(address(this), vm.getNonce(address(this)) + 3));
        st = new RouteStakes(next, EPOCH, ver, LEAK_PROGRAM, JUROR_STAKE);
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

    function _post(address who, uint256 amount) internal returns (uint256 id) {
        _unb(who, amount);
        vm.prank(who);
        id = b.post(INTENT, amount);
        _posterOf[id] = who;
    }

    function _report(address who, uint256 id, bytes32 entry) internal returns (uint256 rid) {
        vm.prank(who);
        rid = b.report(id, entry);
    }

    /// A receipt line, the running voucher over it alone, and the agent's signature: everything a claim of it needs.
    struct Paid {
        address agent;
        uint64 epoch;
        LeanSettlement.Line line;
        LeanSettlement.Voucher v;
        bytes sig;
    }

    /// `p`'s agent key `pk` signs one line on `entry` for `amount`, `passed` or not, naming `naming` (zero: nothing), in
    /// a voucher of its own. Nothing is claimed.
    function _sign(address p, uint256 pk, bytes32 entry, uint256 amount, bool passed, uint256 naming)
        internal
        returns (Paid memory x)
    {
        x.line = LeanSettlement.Line(_ix++, entry, amount, passed, new address[](0), naming);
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

    /// `p` pays for one passed line on `entry` through its agent key `pk`, naming nothing, claimed at once.
    function _pay(address p, uint256 pk, bytes32 entry) internal returns (Paid memory x) {
        return _payAmount(p, pk, entry, _price());
    }

    /// `p` pays `amount` for one passed line on `entry` through its agent key `pk`, naming nothing, claimed at once.
    function _payAmount(address p, uint256 pk, bytes32 entry, uint256 amount) internal returns (Paid memory x) {
        x = _sign(p, pk, entry, amount, true, 0);
        _claim(x);
    }

    /// `p`'s named call (R8.26): one passed line on `entry` at the fee through its agent key `pk`, naming stake `id` and
    /// report `rid`, claimed at once.
    function _namedCall(address p, uint256 pk, bytes32 entry, uint256 id, uint256 rid) internal returns (Paid memory x) {
        x = _sign(p, pk, entry, _price(), true, b.naming(id, rid));
        _claim(x);
    }

    /// A copy of `l`, to change without changing `l`.
    function _copy(LeanSettlement.Line memory l) internal pure returns (LeanSettlement.Line memory) {
        return LeanSettlement.Line(l.index, l.entryId, l.amount, l.passed, l.holders, l.bounty);
    }

    /// Stake `id`'s poster releases it on report `rid` by its named call to `entry`.
    function _release(uint256 id, uint256 rid, bytes32 entry) internal {
        address who = _posterOf[id] == address(0) ? poster : _posterOf[id];
        _namedCall(who, _agentOf[who], entry, id, rid);
    }

    /// `p` pays for one passed line on `entry` and submits it as its check (R6.29), through the court.
    function _checkPay(address p, uint256 pk, bytes32 entry, address entryOwner, string memory domain)
        internal
        returns (Paid memory x)
    {
        x.line = LeanSettlement.Line(_ix++, entry, _price(), true, new address[](0), 0);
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

    /// `w`'s own UNB held by Settlement: its own stake on routes and what has cooled out of the bond.
    function _filled(address w) internal view returns (uint256 f) {
        (, f,,,) = s.bondOf(w);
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
        // One is released on its own poster's named call; the other stays open.
        uint256 rid = _report(builder, a, ENTRY_A);
        _release(a, rid, ENTRY_A);
        assertEq(uint8(b.bountyOf(a).state), uint8(Bounties.State.Released));
        assertEq(uint8(b.bountyOf(c).state), uint8(Bounties.State.Open));
        assertEq(b.openOn(intent), 5 * K);
    }

    function test_aStakeNeverExpires() public {
        uint256 id = _post(poster, K);
        _warp(3_650);
        uint256 rid = _report(builder, id, ENTRY_A);
        _release(id, rid, ENTRY_A);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
    }

    // ─────────────────────────────────────────── reporting (R8.4)

    function test_onlyAnEntrysOwnLiveBuilderReportsIt() public {
        uint256 id = _post(poster, K);
        vm.prank(stranger);
        vm.expectRevert(Bounties.NotBuilder.selector);
        b.report(id, ENTRY_A);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        vm.prank(builder);
        vm.expectRevert(Bounties.NotBuilder.selector);
        b.report(id, ENTRY_A);
    }

    function test_onlyAnOpenStakeTakesAReport() public {
        vm.prank(builder);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.report(1, ENTRY_A);
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _release(id, rid, ENTRY_A);
        vm.prank(builder2);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.report(id, ENTRY_B);
    }

    /// A report is filed against one stake: it owes that stake's poster an answer and no other's. A builder may report
    /// several stakes on one intent, one report each.
    function test_aReportIsFiledAgainstOneStake() public {
        uint256 a = _post(poster, K);
        uint256 c = _post(stranger, 2 * K);
        uint256 onA = _report(builder, a, ENTRY_A);
        Bounties.Report memory r = b.reportOf(onA);
        assertEq(r.id, a);
        assertEq(r.entry, ENTRY_A);
        assertEq(r.builder, builder);
        assertEq(r.n, 1);
        assertEq(b.bountyOf(a).count, 1);
        assertEq(b.bountyOf(c).count, 0, "the other stake on the intent owes nothing");
        _warp(b.RESPOND_WINDOW() + 1);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.burnSilent(0);
        b.burnSilent(onA);
        assertEq(uint8(b.bountyOf(c).state), uint8(Bounties.State.Open), "a report on one stake never burns another");
        uint256 onC = _report(builder, c, ENTRY_A);
        assertEq(b.reportOf(onC).id, c);
    }

    /// One live report per builder and stake (R8.4): a second waits until the first is answered, however long.
    function test_aBuilderHoldsOneLiveReportPerStake() public {
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, id, ENTRY_A);
        vm.prank(builder);
        vm.expectRevert(Bounties.LiveReport.selector);
        b.report(id, ENTRY_A);
        _warp(b.RESPOND_WINDOW() + 5);
        vm.prank(builder);
        vm.expectRevert(Bounties.LiveReport.selector);
        b.report(id, ENTRY_A);
        vm.prank(poster);
        b.decline(rid);
        uint256 again = _report(builder, id, ENTRY_A);
        assertEq(uint8(b.statusOf(again)), uint8(Bounties.Status.Live));
        assertEq(uint8(b.statusOf(rid)), uint8(Bounties.Status.Declined));
    }

    // ─────────────────────────────────────────── the release: the poster's named call (R8.26)

    /// x = 100,000 UNB at β = 50%: 5,000 burned and 5,000 to the platform out of the builder's 50,000; the 40,000 left
    /// is staked on the reported route in the builder's name, its bond; 50,000 is the poster's stake on the route (R8.9,
    /// R8.10, R8.27, spec §85). It takes effect as the named line is claimed.
    function test_releaseStakesTheBuildersWholePartOnTheReportedRoute() public {
        uint256 x = 100 * K;
        uint256 id = _post(poster, x);
        uint256 rid = _report(builder, id, ENTRY_A);
        _pay(poster, POSTER_AGENT, ENTRY_A); // an unnamed call first, so its withholding is in place
        uint256 withheld = _staked(ROUTE_A, builder);
        uint256 supply = unb.totalSupply();
        Paid memory p = _sign(poster, POSTER_AGENT, ENTRY_A, _price(), true, b.naming(id, rid));
        uint256 withheldByIt = withheld; // measured below: the named call's own withholding
        vm.expectEmit(true, true, true, false, address(b));
        emit Bounties.Released(id, rid, builder, ROUTE_A, 0, 0, 0, 0);
        _claim(p);
        withheldByIt = _staked(ROUTE_A, builder) - 40 * K - withheld;

        assertEq(supply - unb.totalSupply(), 5 * K, "5% of the stake burned");
        assertEq(unb.balanceOf(platform), 5 * K, "5% to the platform");
        assertEq(_staked(ROUTE_A, builder), withheld + withheldByIt + 40 * K, "the builder's whole part on the route");
        assertEq(_filled(builder), withheld + withheldByIt + 40 * K, "its bond: nothing vesting aside");
        assertEq(unb.balanceOf(builder), 0, "nothing liquid to the builder");
        assertEq(_filled(poster), 50 * K, "the rest is the poster's own UNB");
        assertEq(_staked(ROUTE_A, poster), 50 * K, "and staked on the reported entry's route");
        assertEq(b.bountyOf(id).amount, 50 * K);
        assertEq(b.bountyOf(id).route, ROUTE_A);
        assertEq(uint8(b.statusOf(rid)), uint8(Bounties.Status.Released));
        assertEq(unb.balanceOf(address(b)), 0, "the bounties hold nothing of a released stake");
        assertEq(b.held(), 0);
        (uint256 toBuilder, uint256 burned, uint256 toPlatform, uint256 staked) = b.split(x);
        assertEq(toBuilder + burned + toPlatform + staked, x, "the release conserves the stake");
    }

    /// The poster's stake left on the route is ordinary route stake: it takes it back with `unstakeFrom` and unbonds.
    function test_thePostersStakeIsOrdinaryRouteStake() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _release(id, rid, ENTRY_A);
        vm.prank(poster);
        st.unstakeFrom(ROUTE_A, 5 * K);
        assertEq(st.assigned(poster), 5 * K, "taken off, still cooling");
        _warp(UNBOND);
        vm.startPrank(poster);
        st.release(ROUTE_A);
        s.unbond(5 * K);
        vm.stopPrank();
        assertEq(unb.balanceOf(poster), 5 * K, "taken back as any stake: unstaked, cooled, withdrawn");
    }

    /// A paid call that names no stake releases nothing, however many and to whatever entry (R8.26, §84 item A.3).
    function testFuzz_anUnnamedPaidCallReleasesNothing(uint8 calls) public {
        calls = uint8(bound(calls, 1, 20));
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, id, ENTRY_A);
        for (uint256 i; i < calls; ++i) {
            _pay(poster, POSTER_AGENT, i % 2 == 0 ? ENTRY_A : ENTRY_B);
            if (i % 5 == 4) _warp(1);
        }
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
        assertEq(uint8(b.statusOf(rid)), uint8(Bounties.Status.Live), "and answers nothing");
        assertEq(b.openOn(intent), K);
    }

    /// Nobody else's named lines count: a stranger's or the builder's own line naming the stake is claimed and paid,
    /// and releases nothing (R8.26).
    function test_othersNamedCallsNeverRelease() public {
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, id, ENTRY_A);
        (,,, uint256 pooled) = st.routePool(ROUTE_A);
        _namedCall(stranger, STRANGER_AGENT, ENTRY_A, id, rid);
        (,,, uint256 pooledAfter) = st.routePool(ROUTE_A);
        assertGt(pooledAfter, pooled, "the line was paid as it says: its route's pool");
        _namedCall(builder, _agentOf[builder], ENTRY_A, id, rid);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
        assertEq(uint8(b.statusOf(rid)), uint8(Bounties.Status.Live));
    }

    function test_theNamedCallMustBeToTheReportedEntry() public {
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _namedCall(poster, POSTER_AGENT, ENTRY_B, id, rid);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
        // Nor does naming a report filed on another stake, nor a stake and report that don't exist.
        uint256 other = _post(stranger, K);
        uint256 onOther = _report(builder, other, ENTRY_A);
        _namedCall(poster, POSTER_AGENT, ENTRY_A, id, onOther);
        _namedCall(poster, POSTER_AGENT, ENTRY_A, 999, 999);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
        assertEq(uint8(b.bountyOf(other).state), uint8(Bounties.State.Open), "the other poster's stake neither");
        _release(id, rid, ENTRY_A);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
    }

    /// A failed line counts for nothing (R4.33): told to the bounties, it releases nothing and answers nothing.
    function test_aFailedLineNeverReleases() public {
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, id, ENTRY_A);
        uint64 e = s.epoch();
        uint256 n = b.naming(id, rid);
        vm.prank(address(s));
        b.named(poster, e, ENTRY_A, _price(), false, n);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
        assertEq(uint8(b.statusOf(rid)), uint8(Bounties.Status.Live));
        vm.prank(address(s));
        b.named(poster, e, ENTRY_A, _price(), true, n);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
    }

    function test_onlySettlementTellsALine() public {
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, id, ENTRY_A);
        uint64 e = s.epoch();
        uint256 n = b.naming(id, rid);
        vm.prank(poster);
        vm.expectRevert(Bounties.NotSettlement.selector);
        b.named(poster, e, ENTRY_A, _price(), true, n);
    }

    /// A line signed for an epoch before the report's releases nothing, even claimed after the report (R8.26).
    function test_aCallSignedBeforeTheReportReleasesNothing() public {
        uint256 id = _post(poster, K);
        uint256 rid = b.nextReport();
        Paid memory early = _sign(poster, POSTER_AGENT, ENTRY_A, _price(), true, b.naming(id, rid));
        _warp(1);
        assertEq(_report(builder, id, ENTRY_A), rid);
        _claim(early);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
        assertEq(uint8(b.statusOf(rid)), uint8(Bounties.Status.Live));
        _release(id, rid, ENTRY_A);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
    }

    function test_aStakeIsReleasedOnce() public {
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, id, ENTRY_A);
        uint256 rid2 = _report(builder2, id, ENTRY_B);
        _release(id, rid, ENTRY_A);
        uint256 burned = unb.totalSupply();
        _release(id, rid, ENTRY_A);
        _release(id, rid2, ENTRY_B);
        assertEq(unb.totalSupply(), burned, "nothing more moves");
        assertEq(b.bountyOf(id).builder, builder);
        assertEq(uint8(b.statusOf(rid2)), uint8(Bounties.Status.Live), "a later naming answers nothing");
    }

    /// The reported entry is no longer its builder's live entry when the named line is claimed: the line answers the
    /// report (R8.28) but releases nothing, is paid as an ordinary call, and the stake stays open.
    function test_aNamedCallToADelistedEntryAnswersButReleasesNothing() public {
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, id, ENTRY_A);
        Paid memory p = _sign(poster, POSTER_AGENT, ENTRY_A, _price(), true, b.naming(id, rid));
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        vm.expectEmit(true, true, false, false, address(b));
        emit Bounties.Called(id, rid);
        _claim(p);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
        assertEq(uint8(b.statusOf(rid)), uint8(Bounties.Status.Called));
        _warp(b.RESPOND_WINDOW() + 1);
        vm.expectRevert(Bounties.Answered.selector);
        b.burnSilent(rid);
        vm.prank(poster);
        vm.expectRevert(Bounties.Answered.selector);
        b.decline(rid);
    }

    /// The voucher's signature covers the line, `bounty` included: a claimer can't strip the naming from the poster's
    /// line, change it to another report, or add one to an unnamed line (R8.26, R3.14).
    function test_aStrippedOrChangedNamingFailsTheSignature() public {
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, id, ENTRY_A);
        uint256 rid2 = _report(builder2, id, ENTRY_B);
        Paid memory plain = _sign(poster, POSTER_AGENT, ENTRY_A, _price(), true, 0);
        _warp(1); // the named line in a voucher of the next epoch, so each voucher's total covers its own line
        Paid memory named = _sign(poster, POSTER_AGENT, ENTRY_A, _price(), true, b.naming(id, rid));
        LeanSettlement.Line memory l = _copy(named.line);
        l.bounty = 0;
        vm.expectRevert(LeanSettlement.BadProof.selector);
        _claimLine(named, l);
        l.bounty = b.naming(id, rid2);
        vm.expectRevert(LeanSettlement.BadProof.selector);
        _claimLine(named, l);
        l = _copy(plain.line);
        l.bounty = b.naming(id, rid);
        vm.expectRevert(LeanSettlement.BadProof.selector);
        _claimLine(plain, l);
        _claim(plain);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open), "the unnamed line paid, released nothing");
        _claim(named);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released), "the line as signed releases");
    }

    /// A named line is paid exactly as an unnamed one: the naming changes who is released, never what the line pays.
    function test_aNamedLineIsPaidAsAnOrdinaryCall() public {
        uint256 id = _post(poster, K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _pay(poster, POSTER_AGENT, ENTRY_A);
        (uint256 bal0,,) = s.account(poster);
        uint256 vest0 = s.vestingOf(builder);
        uint256 plat0 = usdc.balanceOf(platform);
        uint256 buf0 = s.burnBuffer();
        _pay(poster, POSTER_AGENT, ENTRY_A);
        (uint256 bal1,,) = s.account(poster);
        uint256 vest1 = s.vestingOf(builder);
        uint256 plat1 = usdc.balanceOf(platform);
        uint256 buf1 = s.burnBuffer();
        _release(id, rid, ENTRY_A);
        (uint256 bal2,,) = s.account(poster);
        assertEq(bal1 - bal2, bal0 - bal1, "the payer pays the same");
        assertEq(usdc.balanceOf(platform) - plat1, plat1 - plat0, "the platform's share the same");
        assertEq(s.burnBuffer() - buf1, buf1 - buf0, "the burn share the same");
        assertEq(s.vestingOf(builder) - vest1, vest1 - vest0, "the contributor's share the same");
    }

    /// A claim of a named line sent with too little gas to give the bounties their whole allowance reverts whole, so
    /// the claim's sender can't have the line paid and the release starved away. With the gas, it releases.
    function test_aNamedClaimStarvedOfGasRevertsWhole() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        Paid memory p = _sign(poster, POSTER_AGENT, ENTRY_A, _price(), true, b.naming(id, rid));
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        vs[0] = p.v;
        bytes[] memory sigs = new bytes[](1);
        sigs[0] = p.sig;
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = p.line;
        bytes32[][] memory proofs = new bytes32[][](1);
        for (uint256 g = 300_000; g < 3_000_000; g += 100_000) {
            (bool ok,) = address(s).call{gas: g}(abi.encodeCall(s.claimBatch, (vs, sigs, ls, proofs)));
            if (ok) {
                assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released), "paid only with the release");
                return;
            }
            assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
            assertFalse(s.spentLine(keccak256(abi.encode(poster, p.agent, p.epoch, s.lineLeaf(p.line)))), "nor spent");
        }
        revert("no gas in range claimed it");
    }

    /// The release fits well within the gas a claim gives it (`BOUNTY_GAS`, 1,000,000), on cold storage: the bounties,
    /// Settlement, the route stakes, UNB and the pool all untouched in the transaction before it.
    function test_theReleaseFitsItsGas() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        uint64 e = s.epoch();
        uint256 n = b.naming(id, rid);
        address[5] memory touched = [address(b), address(s), address(st), address(unb), address(pool)];
        for (uint256 i; i < touched.length; ++i) {
            vm.cool(touched[i]);
        }
        vm.prank(address(s));
        uint256 g = gasleft();
        b.named(poster, e, ENTRY_A, _price(), true, n);
        uint256 used = g - gasleft();
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
        assertLt(used, 600_000, "a cold release, with room to spare under BOUNTY_GAS");
        emit log_named_uint("a cold release", used);
    }

    function test_theNamingPacksTheStakeAndTheReport() public view {
        assertEq(b.naming(3, 7), (uint256(3) << 128) | 7);
        assertEq(b.naming(0, 0), 0, "zero names nothing");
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
        uint256 rid = _report(builder, id, ENTRY_A);
        _pay(builder, _agentOf[builder], ENTRY_A); // its own call's withholding, in place before the count
        uint256 before = unb.balanceOf(builder) + _filled(builder) + x;
        Paid memory p = _sign(builder, _agentOf[builder], ENTRY_A, _price(), true, b.naming(id, rid));
        uint256 staked0 = _staked(ROUTE_A, builder);
        _claim(p);
        // The named call's own withholding is the builder's USDC bought into its bond, not bounty UNB; the rest of
        // what came onto the route is its bounty part as builder and its stake left as poster.
        uint256 own = _staked(ROUTE_A, builder) - staked0 - (x * share / 10_000 - x / 20 - x / 20) - (x - x * share / 10_000);
        uint256 back = unb.balanceOf(builder) + _filled(builder) - own;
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
        uint256 rid = _report(builder, id, ENTRY_A);
        vm.prank(poster);
        b.requestWithdraw(id);
        _warp(UNBOND - 1);
        _release(id, rid, ENTRY_A);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
        _warp(1);
        vm.prank(poster);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.withdraw(id);
    }

    /// A report filed after the ask may still be released by a named call until the withdrawal completes (R8.6).
    function test_aLateReportMayStillBeReleasedBeforeTheWithdrawal() public {
        uint256 id = _post(poster, 4 * K);
        vm.prank(poster);
        b.requestWithdraw(id);
        _warp(3);
        uint256 rid = _report(builder, id, ENTRY_A);
        _release(id, rid, ENTRY_A);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Released));
    }

    // ─────────────────────────────────────────── a failed route (R8.5)

    /// The route fails: the poster's 5,000 left on it comes back to the bounty, open, and the next route it verifies is a
    /// release of what remains (R8.5): builder2's part is 2,500, 250 burned and 250 to the platform out of it, and 2,500
    /// stays staked on route B in the poster's name.
    function test_aFailedRoutesStakeIsReleasedAgainToTheNextRouteThePosterVerifies() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        uint256 early = _report(builder2, id, ENTRY_B);
        _release(id, rid, ENTRY_A);
        assertEq(_staked(ROUTE_A, poster), 5 * K);
        vm.expectRevert(Bounties.NotFailed.selector);
        b.reopen(id);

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
        // Every report filed before the reopen is void: naming it releases nothing (R8.5).
        assertEq(uint8(b.statusOf(early)), uint8(Bounties.Status.Void));
        _release(id, early, ENTRY_B);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));

        uint256 rid2 = _report(builder2, id, ENTRY_B);
        _pay(poster, POSTER_AGENT, ENTRY_B); // its withholding in place first
        uint256 bond2 = _filled(builder2);
        uint256 supply = unb.totalSupply();
        uint256 plat = unb.balanceOf(platform);
        Paid memory onB = _sign(poster, POSTER_AGENT, ENTRY_B, _price(), true, b.naming(id, rid2));
        uint256 staked2 = _staked(ROUTE_B, builder2);
        _claim(onB);
        uint256 own = _staked(ROUTE_B, builder2) - staked2 - 2_000 ether; // the named call's own withholding
        assertEq(_filled(builder2) - bond2 - own, 2_000 ether, "the next builder nets 40% of what remained, as stake");
        assertEq(supply - unb.totalSupply(), 250 ether, "5% of it burned");
        assertEq(unb.balanceOf(platform) - plat, 250 ether, "5% of it to the platform");
        assertEq(_staked(ROUTE_B, poster), 2_500 ether, "the rest staked on the new route");
        assertEq(_filled(poster), posterBond - 5 * K + 2_500 ether);
        assertEq(b.held(), heldBefore, "it holds nothing of a released stake");
        Bounties.Bounty memory d = b.bountyOf(id);
        assertEq(d.route, ROUTE_B);
        assertEq(d.builder, builder2);
        assertEq(d.amount, 2_500 ether);
        assertEq(uint8(d.state), uint8(Bounties.State.Released));
    }

    /// Sim table 4 (sim/bounty-2026-11-02, builder share 50%): a 20,000 UNB bounty stake released, its route failing and the
    /// stake moving on, four times. Each row is (stake, builder's bounty part, burned cumulative, left for the poster).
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
            // A new builder lists a new route and reports it; the poster names it in its call.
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
            uint256 rid = _report(bld, id, entry);
            _release(id, rid, entry);
            Bounties.Bounty memory d = b.bountyOf(id);
            assertEq(d.builder, bld);
            assertEq(supply - unb.totalSupply(), rows[i][2] * 1 ether, "burned (cumulative)");
            assertEq(unb.balanceOf(platform) - plat, rows[i][2] * 1 ether, "platform (cumulative), as much as burned");
            assertEq(_staked(route, poster), rows[i][3] * 1 ether, "left for the poster");
            assertEq(d.amount, rows[i][3] * 1 ether);
            (uint256 toBuilder,,,) = b.split(rows[i][0] * 1 ether);
            assertEq(toBuilder, rows[i][1] * 1 ether, "builder nets");
            failed = route;
        }
    }

    function test_whatThePosterTookOffIsntMoved() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _release(id, rid, ENTRY_A);
        vm.prank(poster);
        st.unstakeFrom(ROUTE_A, 2 * K);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        b.reopen(id);
        assertEq(b.bountyOf(id).amount, 3 * K, "only the bounty stake still on the route comes back");
        uint256 rid2 = _report(builder2, id, ENTRY_B);
        _release(id, rid2, ENTRY_B);
        assertEq(_staked(ROUTE_B, poster), 1_500 ether, "half of the 3,000 left");
        assertEq(st.assigned(poster), 3_500 ether, "1,500 on B, 2,000 still cooling off A");
    }

    function test_aReopenWithNothingLeftClosesTheStake() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _release(id, rid, ENTRY_A);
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

    /// A reopened stake is a bounty stake again: a new report on it the poster leaves unanswered burns what remains
    /// (R8.5, R8.28); a report from before the reopen is void and burns nothing.
    function test_aReopenedStakeBurnsOnSilence() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        uint256 old = _report(builder2, id, ENTRY_B);
        _release(id, rid, ENTRY_A);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        b.reopen(id);
        _warp(b.RESPOND_WINDOW() + 1);
        vm.expectRevert(Bounties.Answered.selector);
        b.burnSilent(old); // void by the reopen
        uint256 rid2 = _report(builder2, id, ENTRY_B);
        _warp(b.RESPOND_WINDOW() + 1);
        uint256 supply = unb.totalSupply();
        b.burnSilent(rid2);
        assertEq(supply - unb.totalSupply(), 5 * K, "what remained, whole");
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Burned));
    }

    function test_aConvictedOrTakenDownBuilderReopens() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _release(id, rid, ENTRY_A);
        vm.prank(address(st.court()));
        st.forfeitLeak(builder, ROUTE_A, ENTRY_A);
        // The forfeit also makes it leave, so its entry reads dark first.
        assertTrue(b.failureOf(id) != Bounties.Failure.None);
        b.reopen(id);
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Open));
    }

    // ─────────────────────────────────────────── the builder's part is stake (R8.10, R8.11)

    /// Bounty UNB a builder receives is stake: it leaves only by unstaking, after the 30-epoch unstake delay, which is
    /// longer than the 14-epoch claim vesting (R8.11). Nothing of it is liquid at 14 epochs.
    function test_theBuildersPartLeavesOnlyByUnstakingAfterTheUnbondDelay() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _release(id, rid, ENTRY_A);
        uint256 part = _staked(ROUTE_A, builder);
        assertGe(part, 4 * K);
        _warp(14);
        vm.prank(builder);
        vm.expectRevert(LeanSettlement.AboveFilled.selector);
        s.unbond(1); // all of it is stake: nothing vests out at 14 epochs
        vm.prank(builder);
        st.unstakeFrom(ROUTE_A, part);
        _warp(UNBOND - 1);
        vm.startPrank(builder);
        st.release(ROUTE_A);
        vm.expectRevert(LeanSettlement.AboveFilled.selector);
        s.unbond(1);
        vm.stopPrank();
        _warp(1);
        vm.startPrank(builder);
        st.release(ROUTE_A);
        s.unbond(part);
        vm.stopPrank();
        assertEq(unb.balanceOf(builder), part, "its own after the unstake delay");
    }

    /// A fraud proof against the builder forfeits its bounty UNB with the rest of its bond (R8.11, R6.16): it is the
    /// builder's own stake, not the poster's bounty stake that a backing proof spares.
    function test_aFraudProofForfeitsTheBuildersPartWithItsBond() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _release(id, rid, ENTRY_A);
        _warp(20); // past any claim vesting: stake stays at risk
        uint256 supply = unb.totalSupply();
        uint256 part = _filled(builder);
        vm.prank(address(st.court()));
        st.forfeitLeak(builder, ROUTE_A, ENTRY_A);
        assertEq(_filled(builder), 0, "its whole bond forfeited");
        assertEq(supply - unb.totalSupply() + unb.balanceOf(address(st.court())), part, "burned, the share held to pay");
        assertEq(_staked(ROUTE_A, poster), 5 * K, "the poster's bounty stake untouched");
    }

    // ─────────────────────────────────────────── a verified builder's fraud (R8.30)

    /// The poster verifies by use and then checks the entry to keep its bounty stake earning (so it backs the entry), a
    /// verifier with its own stake checks the entry too, then the builder is convicted of equivocation and the burn
    /// stands: the verifier's stake is burned, none of the poster's bounty stake is.
    function test_aConvictedBuilderBurnsNoneOfThePostersBountyStake() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _release(id, rid, ENTRY_A);
        assertEq(_staked(ROUTE_A, poster), 5 * K);
        _checkPay(poster, POSTER_AGENT, ENTRY_A, builder, DOMAIN);

        address v = _named("verifier");
        uint256 vpk = uint256(keccak256("verifier-agent"));
        _payer(v, vpk);
        _unb(v, 1 * K);
        vm.prank(v);
        st.stakeOn(ROUTE_A, 1 * K);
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

    /// The poster's rest, staked on the reported route at the release, weighs early like any stake there (R6.38,
    /// docs/STAKE-ROUTES.md rule 4), by the route's paid use at that moment: the named call's own line included.
    function test_thePostersStakeWeighsTheRoutesEarlyWeightWhenStaked() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        for (uint256 i; i < 20; ++i) {
            _pay(stranger, STRANGER_AGENT, ENTRY_A);
        }
        _release(id, rid, ENTRY_A);
        (uint256 w, uint256 paid,) = st.weightOf(ROUTE_A, poster);
        assertEq(paid, 21 * _price(), "twenty lines and the named call");
        uint256 staked = _staked(ROUTE_A, poster);
        assertEq(staked, 5 * K);
        assertEq(w, staked * RoutePool.earlyMult(paid, 120_000, st.earlyHalflife()) / 10_000, "the early weight then");
        assertGt(w, staked * 11, "near twelve times on a route paid 21 USDC");
        assertLt(w, staked * 12, "and less than on a route nobody had paid for");
    }

    /// Bounty stake a proof froze goes back on the route at the weight it had when frozen (R6.38, R8.30), not at the
    /// route's lower weight of the moment it comes back.
    function test_bountyStakeAProofSparesGoesBackAtTheWeightItHad() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _release(id, rid, ENTRY_A);
        _checkPay(poster, POSTER_AGENT, ENTRY_A, builder, DOMAIN);
        (uint256 before,,) = st.weightOf(ROUTE_A, poster);
        assertGt(before, 5 * K, "staked early");

        uint64 e = s.epoch();
        vm.prank(address(st.court()));
        (uint32 k,) = st.convict(builder, ROUTE_A, ENTRY_A, e, e + 7);
        st.register(ROUTE_A, poster, k);
        (uint256 frozen,,) = st.frozenOf(ROUTE_A, k, poster);
        assertEq(frozen, 5 * K);
        (uint256 none,,) = st.weightOf(ROUTE_A, poster);
        assertEq(none, 0, "frozen, it is off the route");
        // The route is paid for while the vote runs, so stake staked now would weigh less.
        for (uint256 i; i < 50; ++i) {
            _pay(stranger, STRANGER_AGENT, ENTRY_A);
        }
        _warp(8);
        vm.prank(address(st.court()));
        st.decide(ROUTE_A, k, true);
        st.unfreeze(ROUTE_A, k, poster);
        (uint256 back,, uint256 mult) = st.weightOf(ROUTE_A, poster);
        assertEq(_staked(ROUTE_A, poster), 5 * K, "back on the route");
        assertEq(st.bountyStakeOf(ROUTE_A, poster), 5 * K, "as bounty stake");
        assertEq(back, before, "at the weight it had when frozen");
        assertGt(back, 5 * K * mult / 10_000, "more than the route's weight now");
    }

    /// Taking bounty stake off a route ends its shelter: stake put back later is ordinary backing.
    function test_restakedOwnUnbIsntShelteredAsBounty() public {
        uint256 id = _post(poster, 10 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _release(id, rid, ENTRY_A);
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
        uint256 rid = _report(builder, id, ENTRY_A);
        _warp(30);
        vm.expectRevert(Bounties.TooEarly.selector);
        b.burnSilent(rid);
        _warp(1);
        uint256 supply = unb.totalSupply();
        vm.prank(stranger);
        b.burnSilent(rid);
        assertEq(supply - unb.totalSupply(), 7 * K, "all of it");
        assertEq(uint8(b.bountyOf(id).state), uint8(Bounties.State.Burned));
        assertEq(b.openOn(intent), 0);
        assertEq(unb.balanceOf(address(b)), 0);
    }

    function test_declineIsFreePublicAndStopsTheBurn() public {
        uint256 id = _post(poster, 7 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        vm.prank(stranger);
        vm.expectRevert(Bounties.NotPoster.selector);
        b.decline(rid);
        vm.expectEmit(true, true, false, true, address(b));
        emit Bounties.Declined(id, rid, false);
        vm.prank(poster);
        b.decline(rid);
        assertEq(uint8(b.statusOf(rid)), uint8(Bounties.Status.Declined));
        assertEq(b.bountyOf(id).amount, 7 * K, "declining costs nothing");
        vm.prank(poster);
        vm.expectRevert(Bounties.Answered.selector);
        b.decline(rid);
        _warp(100);
        vm.expectRevert(Bounties.Answered.selector);
        b.burnSilent(rid);
    }

    /// A claimed named call answers the report: past the window, nothing burns, and the poster can't decline it after.
    function test_aDeclineAfterAClaimedNamingIsRefused() public {
        uint256 id = _post(poster, 7 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        _warp(30);
        _release(id, rid, ENTRY_A);
        vm.startPrank(poster);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.decline(rid);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.declineThrough(id, rid);
        vm.stopPrank();
        _warp(10);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.burnSilent(rid);
        assertEq(uint8(b.statusOf(rid)), uint8(Bounties.Status.Released), "it stays released");
    }

    function test_aReportBeforeAnotherStakeAsksNothingOfIt() public {
        uint256 a = _post(poster, K);
        uint256 rid = _report(builder, a, ENTRY_A);
        uint256 c = _post(stranger, K);
        vm.prank(stranger);
        vm.expectRevert(Bounties.NotPoster.selector);
        b.decline(rid);
        vm.prank(stranger);
        vm.expectRevert(Bounties.NotReported.selector);
        b.declineThrough(c, rid);
        _warp(100);
        b.burnSilent(rid);
        assertEq(uint8(b.bountyOf(c).state), uint8(Bounties.State.Open), "only the stake reported against burns");
    }

    /// A report filed before the withdrawal was asked keeps owing an answer through the wait: left silent past its
    /// window, it burns the stake (R8.6, R8.28).
    function test_silenceOnAReportBeforeTheAskBurnsAStakeBeingWithdrawn() public {
        uint256 id = _post(poster, 6 * K);
        uint256 rid = _report(builder, id, ENTRY_A);
        vm.prank(poster);
        b.requestWithdraw(id);
        _warp(30);
        vm.expectRevert(Bounties.TooEarly.selector);
        b.burnSilent(rid);
        _warp(1);
        uint256 supply = unb.totalSupply();
        vm.prank(stranger);
        b.burnSilent(rid);
        assertEq(supply - unb.totalSupply(), 6 * K, "the takeback didn't dodge it");
        assertEq(unb.balanceOf(poster), 0);
    }

    function test_aBatchDeclineLetsTheWithdrawalThrough() public {
        uint256 id = _post(poster, 6 * K);
        _report(builder, id, ENTRY_A);
        uint256 last = _report(builder2, id, ENTRY_B);
        vm.prank(poster);
        b.requestWithdraw(id);
        _warp(UNBOND);
        vm.startPrank(poster);
        vm.expectRevert(Bounties.Unanswered.selector);
        b.withdraw(id);
        vm.expectEmit(true, true, false, true, address(b));
        emit Bounties.Declined(id, last, true);
        b.declineThrough(id, last);
        assertEq(b.withdraw(id), 6 * K);
        vm.stopPrank();
        assertEq(unb.balanceOf(poster), 6 * K);
    }

    /// Stacked stakes answer for themselves: one poster's decline doesn't answer for another's.
    function test_eachStakeAnswersOnItsOwn() public {
        uint256 a = _post(poster, K);
        uint256 c = _post(stranger, 2 * K);
        uint256 onA = _report(builder, a, ENTRY_A);
        uint256 onC = _report(builder, c, ENTRY_A);
        vm.prank(poster);
        b.decline(onA);
        _warp(31);
        vm.expectRevert(Bounties.Answered.selector);
        b.burnSilent(onA);
        b.burnSilent(onC);
        assertEq(b.openOn(intent), K);
    }

    // ─────────────────────────────────────────── wiring

    function test_onlyTheBountiesFillBondsAsBounty() public {
        vm.prank(stranger);
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.bounty(stranger, 1, 0, ROUTE_A, true);
        vm.prank(stranger);
        vm.expectRevert(RouteStakes.NotSettlement.selector);
        st.bounty(stranger, 0, ROUTE_A, 1);
        vm.prank(stranger);
        vm.expectRevert(RouteStakes.NotSettlement.selector);
        st.stakeFor(stranger, ROUTE_A, 1);
    }

    function test_settlementRefusesBountiesNamingAnother() public {
        SP1MockVerifier ver = new SP1MockVerifier();
        LeanSettlement next = LeanSettlement(vm.computeCreateAddress(address(this), vm.getNonce(address(this)) + 3));
        RouteStakes books = new RouteStakes(next, EPOCH, ver, LEAK_PROGRAM, JUROR_STAKE);
        Domains d = new Domains(next, TestZone.anchors(), ESCROW_WAIT, EPOCH, DOMAIN_DEPOSIT, WITNESS_FEE, MINORITY_LOSS);
        Bounties wrong = new Bounties(LeanSettlement(address(0xBEEF)), unb);
        vm.expectRevert(LeanSettlement.WrongStakes.selector);
        new LeanSettlement(usdc, unb, EPOCH, UNBOND, platform, pool, IIdentityRegistry(address(0)), books, d, address(wrong));
    }

    /// The parameters as `protocol/params.toml` [bounty] and [claims] adopt them (spec §80).
    function test_theAdoptedParameters() public view {
        assertEq(b.BUILDER_SHARE_BPS(), 5_000, "bounty.builder_share 0.5");
        assertEq(b.BURN_BPS(), 500, "bounty.burn 0.05, of the stake");
        assertEq(b.PLATFORM_BPS(), 500, "bounty.platform 0.05, of the stake");
        assertEq(b.UNIT(), 1_000 ether, "bounty.minimum 1,000 UNB");
        assertEq(b.RESPOND_WINDOW(), 30, "bounty.respond_window 30 epochs");
        assertEq(s.unbondEpochs(), 30, "claims.unbond");
        (uint256 toBuilder, uint256 burned, uint256 toPlatform, uint256 staked) = b.split(20 * K);
        assertEq(toBuilder, 8 * K, "the builder nets 40%");
        assertEq(burned, K);
        assertEq(toPlatform, K);
        assertEq(staked, 10 * K);
    }
}

/// Random posts, reports, declines, withdrawals, burns and named calls by three wallets, one of them also the builder
/// of entry A.
contract BountiesHandler is BountiesBase {
    uint256[] public ids;
    uint256 public ghostOpen;
    uint256 public selfProfit; // UNB a self-dealing release ever gained; must stay zero
    uint256 public releases;
    uint256 public refused;
    uint256 public silenceBurns;
    uint256[] public rids;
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
        // Only the reports filed before the ask hold it up, until a batch decline answers them; a later one never does.
        vm.prank(d.poster);
        try b.withdraw(id) returns (uint256 amount) {
            ghostOpen -= amount;
        } catch (bytes memory why) {
            require(bytes4(why) == Bounties.Unanswered.selector, "only an unanswered report holds it");
            require(d.askedAt >= d.firstN && d.through < d.askedAt, "and one filed before the ask is");
        }
    }

    /// A builder reports a stake; one live report per builder and stake.
    function report(uint256 i, bool onB) external {
        if (ids.length == 0) return;
        uint256 id = ids[i % ids.length];
        (address who, bytes32 e) = onB ? (builder2, ENTRY_B) : (builder, ENTRY_A);
        vm.prank(who);
        try b.report(id, e) returns (uint256 rid) {
            rids.push(rid);
        } catch (bytes memory why) {
            bytes4 w = bytes4(why);
            require(w == Bounties.LiveReport.selector || w == Bounties.NotOpen.selector, "refused only while one is live");
        }
    }

    function decline(uint256 r, bool batch) external {
        if (rids.length == 0) return;
        uint256 rid = rids[r % rids.length];
        Bounties.Report memory rep = b.reportOf(rid);
        Bounties.Bounty memory d = b.bountyOf(rep.id);
        if (d.state != Bounties.State.Open) return;
        vm.prank(d.poster);
        if (batch) {
            if (rep.n < d.firstN || rep.n <= d.through) return;
            b.declineThrough(rep.id, rid);
        } else {
            if (b.statusOf(rid) != Bounties.Status.Live) return;
            b.decline(rid);
        }
        require(b.statusOf(rid) == Bounties.Status.Declined, "declined");
    }

    /// Anyone burns a stake left silent past the window; before it, once answered, or for a late report, refused.
    function burnSilent(uint256 r) external {
        if (rids.length == 0) return;
        uint256 rid = rids[r % rids.length];
        Bounties.Report memory rep = b.reportOf(rid);
        Bounties.Bounty memory d = b.bountyOf(rep.id);
        if (d.state != Bounties.State.Open) return;
        try b.burnSilent(rid) {
            require(b.statusOf(rid) == Bounties.Status.Live, "only a live report burns");
            require(d.exitAt == 0 || rep.n <= d.askedAt, "never a late one");
            require(s.epoch() > rep.at + 30, "only past its window");
            ghostOpen -= d.amount;
            ++silenceBurns;
        } catch {}
    }

    function warp(uint8 n) external {
        _warp(uint64(bound(n, 1, 20)));
    }

    /// Someone pays entry A or B naming a report: only the stake's poster, naming a live report on it to its entry,
    /// releases it; anyone else's line is paid and releases nothing.
    function namedCall(uint256 r, uint256 who, bool toOther) external {
        if (rids.length == 0) return;
        uint256 rid = rids[r % rids.length];
        Bounties.Report memory rep = b.reportOf(rid);
        Bounties.Bounty memory d = b.bountyOf(rep.id);
        bool live = b.statusOf(rid) == Bounties.Status.Live;
        uint256 k = who % 3;
        bytes32 entry = toOther ? (rep.entry == ENTRY_A ? ENTRY_B : ENTRY_A) : rep.entry;
        bool self = d.poster == builder && rep.builder == builder;
        uint256 before = unb.balanceOf(builder) + _filled(builder);
        Paid memory p = _namedCall(actors[k], agentKeys[k], entry, rep.id, rid);
        Bounties.Bounty memory after_ = b.bountyOf(rep.id);
        bool should = d.state == Bounties.State.Open && live && actors[k] == d.poster && !toOther;
        if (!should) {
            require(after_.state == d.state && after_.amount == d.amount, "nothing moved");
            ++refused;
            return;
        }
        require(after_.state == Bounties.State.Released, "the poster's named call released it");
        ghostOpen -= d.amount;
        ++releases;
        if (self) {
            // `before` excludes the stake it posted. The call's own withholding is UNB its USDC bought, under the
            // line's amount at the stand-in pool's price; beyond that, gaining means more back than the stake.
            uint256 afterwards = unb.balanceOf(builder) + _filled(builder);
            if (afterwards > before + d.amount + p.line.amount) selfProfit += afterwards - before - d.amount;
        }
    }
}

contract BountiesInvariants is Test {
    BountiesHandler h;

    function setUp() public {
        h = new BountiesHandler();
        h.init();
        targetContract(address(h));
        bytes4[] memory sel = new bytes4[](8);
        sel[0] = BountiesHandler.post.selector;
        sel[1] = BountiesHandler.requestWithdraw.selector;
        sel[2] = BountiesHandler.withdraw.selector;
        sel[3] = BountiesHandler.warp.selector;
        sel[4] = BountiesHandler.namedCall.selector;
        sel[5] = BountiesHandler.report.selector;
        sel[6] = BountiesHandler.decline.selector;
        sel[7] = BountiesHandler.burnSilent.selector;
        targetSelector(FuzzSelector(address(h), sel));
    }

    /// The bounties hold exactly what they owe: every open stake, and nothing of a released one (R8.10: the builder's
    /// part is stake on the route, not a grant held here).
    function invariant_holdsWhatItOwes() public view {
        Bounties b = h.b_();
        assertEq(b.held(), h.ghostOpen());
        assertEq(h.unb_().balanceOf(address(b)), b.held());
        assertEq(b.openOn(b.intentOf("index shop.example")), h.ghostOpen());
    }

    /// A poster that builds and verifies its own bounty never gets back more than it staked (R8.29).
    function invariant_selfDealingNeverProfits() public view {
        assertEq(h.selfProfit(), 0);
    }
}
