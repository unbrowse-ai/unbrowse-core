// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {SP1MockVerifier} from "../../src/lean/ISP1Verifier.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {IUnbPool} from "../../src/lean/IUnbPool.sol";
import {IIdentityRegistry, Listings} from "../../src/lean/Listings.sol";
import {RewardsReserve} from "../../src/lean/RewardsReserve.sol";
import {Bounties} from "../../src/lean/Bounties.sol";
import {UnbVesting} from "../../src/lean/UnbVesting.sol";
import {TestZone} from "./fixtures/TestZone.sol";
import {LEAK_PROGRAM} from "../utils/Stakes.sol";

/// The capability rewards on a whole Settlement: the reserve's launch sponsorship and the USDC bounties, driven only by
/// passed paid calls Settlement has claimed (proposed spec §8). The rates are the proposed ones.
abstract contract CapWorld is Test {
    uint64 constant EPOCH = 1 days;
    uint256 constant BOND_FLOOR = 2 ether;
    uint256 constant BOND_OPEN = 10 ether;
    uint64 constant UNBOND = 30;
    uint64 constant ESCROW_WAIT = 14;
    // Proposed parameters (Lewis, 2 November 2026).
    uint64 constant SPONSOR_FOR = 365 days;
    uint256 constant BUILDER_BPS = 2_000;
    uint256 constant PAYER_BPS = 1_000;
    uint256 constant CAP_PER_CAP = 50_000 ether;
    uint256 constant CAP_PER_DAY = 137_000 ether;
    uint256 constant MULTIPLE_BPS = 25_000;
    uint256 constant SPONSORED_WEIGHT_BPS = 2_500;
    uint256 constant MIN_COMMIT = 1 ether;
    uint64 constant MAX_DURATION = 365 days;
    // A deep pool at one USDC a UNB, so the sizes here barely move it.
    uint256 constant SEED = 1_000_000_000 ether;
    uint256 constant RESERVE_UNB = 10_000_000 ether;

    UNB unb;
    USDC usdc;
    UnbPool pool;
    LeanSettlement s;
    RouteStakes st;
    Domains dm;
    RewardsReserve r;
    Bounties b;
    uint64 launchAt;

    address platform = makeAddr("cap-platform");
    address builder;
    uint256 builderPk;
    address builder2;
    uint256 builder2Pk;
    address server = makeAddr("cap-server");
    address payer = makeAddr("cap-payer");
    address payer2 = makeAddr("cap-payer2");
    address committer = makeAddr("cap-committer");
    uint256 agentPk = 0xA6E;
    uint256 agent2Pk = 0xA6F;
    address agent;
    address agent2;

    string constant DOMAIN = "shop.example";
    string constant DOMAIN_B = "news.example";
    bytes32 ENTRY_A;
    bytes32 ENTRY_B;
    bytes32 ENTRY_C;
    bytes32 CAP_A;
    bytes32 CAP_B;
    bytes32 CAP_C;
    bytes32 DOMAIN_HASH;

    mapping(bytes32 => string) internal _contentOf;
    mapping(address => uint256) internal _pk;
    mapping(address => uint256) internal _index;

    function _world() internal {
        vm.warp(TestZone.T);
        unb = new UNB();
        usdc = new USDC(18);
        pool = new UnbPool(usdc, unb);
        address lp = makeAddr("cap-lp");
        usdc.faucet(lp, SEED);
        unb.faucet(lp, SEED);
        vm.startPrank(lp);
        usdc.approve(address(pool), type(uint256).max);
        unb.approve(address(pool), type(uint256).max);
        pool.addLiquidity(SEED, SEED, 0, lp);
        vm.stopPrank();
        launchAt = uint64(block.timestamp);
        _deploy(address(0));
    }

    /// The node's deploy order with the reserve: the route stakes, the domains, the reserve, then Settlement, which
    /// finds itself named by all three. `wrongSettlement` makes the reserve name another address instead.
    function _deploy(address wrongSettlement) internal {
        SP1MockVerifier v = new SP1MockVerifier();
        address next = vm.computeCreateAddress(address(this), vm.getNonce(address(this)) + 3);
        st = new RouteStakes(LeanSettlement(next), EPOCH, v, LEAK_PROGRAM);
        dm = new Domains(LeanSettlement(next), TestZone.anchors(), ESCROW_WAIT, EPOCH);
        r = new RewardsReserve(
            LeanSettlement(wrongSettlement == address(0) ? next : wrongSettlement),
            launchAt,
            SPONSOR_FOR,
            BUILDER_BPS,
            PAYER_BPS,
            CAP_PER_CAP,
            CAP_PER_DAY,
            MULTIPLE_BPS,
            SPONSORED_WEIGHT_BPS,
            MIN_COMMIT,
            MAX_DURATION
        );
        if (wrongSettlement != address(0)) return;
        s = new LeanSettlement(
            usdc, unb, EPOCH, BOND_FLOOR, BOND_OPEN, UNBOND, platform, pool, IIdentityRegistry(address(0)), st, dm, address(r)
        );
        b = r.bounties();
        unb.faucet(address(r), RESERVE_UNB);

        (builder, builderPk) = makeAddrAndKey("cap-builder");
        (builder2, builder2Pk) = makeAddrAndKey("cap-builder2");
        _pk[builder] = builderPk;
        _pk[builder2] = builder2Pk;
        agent = vm.addr(agentPk);
        agent2 = vm.addr(agent2Pk);
        ENTRY_A = _id("cap-a");
        ENTRY_B = _id("cap-b");
        ENTRY_C = _id("cap-c");
        _list(builder, ENTRY_A, DOMAIN);
        _list(builder, ENTRY_B, DOMAIN);
        _list(builder2, ENTRY_C, DOMAIN_B);
        CAP_A = r.capabilityOf(ENTRY_A);
        CAP_B = r.capabilityOf(ENTRY_B);
        CAP_C = r.capabilityOf(ENTRY_C);
        (, DOMAIN_HASH,,) = s.entry(ENTRY_A);
        // Bonds filled, so nothing is withheld and every share vests in USDC.
        _bond(builder, BOND_OPEN);
        _bond(builder2, BOND_OPEN);
        _payer(payer, agent, agentPk);
        _payer(payer2, agent2, agent2Pk);
        _payer(committer, vm.addr(0xC0), 0xC0);
        // The protocol's own price: one burn batch, from a first claim's burn share.
        _call(payer, ENTRY_B, 1000 ether, false);
        _warp(1);
        s.burnBatch();
    }

    function _id(string memory c) internal returns (bytes32 id) {
        id = keccak256(abi.encodePacked("unbrowse/content/", c));
        _contentOf[id] = c;
    }

    function _list(address who, bytes32 id, string memory domain) internal {
        Listings L = s.listings();
        string memory c = _contentOf[id];
        Listings.Listing memory l =
            Listings.Listing(c, domain, c, vm.toLowercase(vm.toString(who)), 1, "", keccak256("terms"));
        bytes32 d = L.digest(l);
        (uint8 v, bytes32 rr, bytes32 ss) = vm.sign(_pk[who], d);
        bytes32 leaf = L.leafOf(d);
        s.postRoot(leaf);
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = Listings.Shown(l, abi.encodePacked(rr, ss, v), leaf, 0, new bytes32[](0));
        L.show(shown);
    }

    function _bond(address who, uint256 amount) internal {
        unb.faucet(who, amount);
        vm.startPrank(who);
        unb.approve(address(s), amount);
        s.postBond(amount);
        vm.stopPrank();
    }

    function _payer(address who, address a, uint256 pk) internal {
        _pk[who] = pk;
        _agentOf[who] = a;
        usdc.faucet(who, 1e12 ether);
        vm.startPrank(who);
        usdc.approve(address(s), type(uint256).max);
        usdc.approve(address(b), type(uint256).max);
        s.deposit(1e11 ether);
        s.authorizeAgent(a, type(uint128).max, 0);
        vm.stopPrank();
    }

    mapping(address => address) internal _agentOf;
    mapping(address => mapping(uint64 => uint256)) internal _spent;

    struct Call {
        address payer;
        address agent;
        uint64 epoch;
        LeanSettlement.Line line;
    }

    /// Claims one passed line of `amount` on `entry` from `p`'s agent, served by `server`, and records it with the
    /// reserve when `rec`.
    function _call(address p, bytes32 entry, uint256 amount, bool rec) internal returns (Call memory c) {
        address[] memory holders = new address[](1);
        holders[0] = server;
        c.payer = p;
        c.agent = _agentOf[p];
        c.epoch = s.epoch();
        c.line = LeanSettlement.Line(_index[p]++, entry, amount, true, holders);
        bytes32 leaf = s.lineLeaf(c.line);
        uint256 cum = _spent[p][c.epoch] + amount;
        _spent[p][c.epoch] = cum;
        LeanSettlement.Voucher memory v = LeanSettlement.Voucher(p, c.agent, c.epoch, cum, 0, 0, leaf);
        (uint8 sv, bytes32 sr, bytes32 ss) = vm.sign(_pk[p], s.voucherDigest(v));
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        vs[0] = v;
        bytes[] memory sigs = new bytes[](1);
        sigs[0] = abi.encodePacked(sr, ss, sv);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = c.line;
        bytes32[][] memory ps = new bytes32[][](1);
        ps[0] = new bytes32[](0);
        s.claimBatch(vs, sigs, ls, ps);
        if (rec) r.record(c.payer, c.agent, c.epoch, c.line);
    }

    function _record(Call memory c) internal {
        r.record(c.payer, c.agent, c.epoch, c.line);
    }

    function _warp(uint256 epochs) internal {
        vm.warp(block.timestamp + epochs * EPOCH);
    }

    /// The UNB the reserve pays for `usdcIn` at the price it uses.
    function _price(uint256 usdcIn) internal view returns (uint256) {
        return r.unbFor(usdcIn);
    }

    /// USDC value of `unbAmount` at the last burn batch's price: the price sponsorship is valued at, never below it.
    function _usdValue(uint256 unbAmount) internal view returns (uint256) {
        return unbAmount * s.lastBurnUsdc() / s.lastBurnUnb();
    }
}

contract CapabilityRewardsTest is CapWorld {
    function setUp() public {
        _world();
    }

    // ─────────────────────────────────────────── wiring

    function test_wiring_settlementNamesTheReserve_andTheReserveItsBounties() public view {
        assertEq(s.rewards(), address(r));
        assertEq(address(r.settlement()), address(s));
        assertEq(address(b.settlement()), address(s));
        assertEq(b.reserve(), address(r));
        assertGt(s.lastBurnUnb(), 0, "the setup's batch set the protocol price");
    }

    function test_wiring_settlementRefusesAReserveNamingAnother() public {
        RewardsReserve wrong = new RewardsReserve(
            LeanSettlement(makeAddr("elsewhere")), launchAt, SPONSOR_FOR, BUILDER_BPS, PAYER_BPS, CAP_PER_CAP,
            CAP_PER_DAY, MULTIPLE_BPS, SPONSORED_WEIGHT_BPS, MIN_COMMIT, MAX_DURATION
        );
        vm.expectRevert(LeanSettlement.WrongStakes.selector);
        new LeanSettlement(
            usdc, unb, EPOCH, BOND_FLOOR, BOND_OPEN, UNBOND, platform, pool, IIdentityRegistry(address(0)), st, dm, address(wrong)
        );
    }

    function test_wiring_onlyTheReserveOwesSponsorship_andOnlyItFeedsBounties() public {
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.oweSponsorship(DOMAIN_HASH, 1);
        uint64 e = s.epoch();
        vm.expectRevert(Bounties.NotReserve.selector);
        b.onCall(CAP_A, payer, builder, 1 ether, e, false);
    }

    // ─────────────────────────────────────────── the trigger

    function test_record_onlyAPassedClaimedLine_once_inTheWindow() public {
        Call memory c = _call(payer, ENTRY_A, 100 ether, false);
        // A line nobody claimed.
        LeanSettlement.Line memory unclaimed =
            LeanSettlement.Line(999, c.line.entryId, c.line.amount, true, c.line.holders);
        vm.expectRevert(RewardsReserve.NotSettled.selector);
        r.record(c.payer, c.agent, c.epoch, unclaimed);
        // Another payer's stream: not the key Settlement spent.
        vm.expectRevert(RewardsReserve.NotSettled.selector);
        r.record(payer2, c.agent, c.epoch, c.line);
        // A failed line is never a trigger.
        LeanSettlement.Line memory failed =
            LeanSettlement.Line(c.line.index, c.line.entryId, c.line.amount, false, c.line.holders);
        vm.expectRevert(RewardsReserve.NotPassed.selector);
        r.record(c.payer, c.agent, c.epoch, failed);
        _record(c);
        vm.expectRevert(RewardsReserve.AlreadyRecorded.selector);
        _record(c);

        Call memory late = _call(payer, ENTRY_A, 100 ether, false);
        _warp(3);
        vm.expectRevert(RewardsReserve.TooLate.selector);
        _record(late);
    }

    function test_record_aSkillIsNoCapability() public {
        bytes32 skill = _id("cap-skill");
        _list(builder, skill, "");
        assertEq(r.capabilityOf(skill), bytes32(0));
        Call memory c = _call(payer, skill, 10 ether, false);
        vm.expectRevert(RewardsReserve.NotACapability.selector);
        _record(c);
    }

    function test_capability_isDomainAndTask_bindOnceByTheContributor() public {
        assertEq(CAP_A, r.capabilityId(DOMAIN_HASH, s.entryRoute(ENTRY_A)), "unbound: the route is the task");
        bytes32 task = keccak256("search flights");
        vm.expectRevert(RewardsReserve.NotContributor.selector);
        r.bindTask(ENTRY_A, task);
        vm.prank(builder);
        r.bindTask(ENTRY_A, task);
        vm.prank(builder);
        r.bindTask(ENTRY_B, task);
        assertEq(r.capabilityOf(ENTRY_A), r.capabilityId(DOMAIN_HASH, task));
        assertEq(r.capabilityOf(ENTRY_A), r.capabilityOf(ENTRY_B), "two routes, one capability");
        vm.prank(builder);
        vm.expectRevert(RewardsReserve.AlreadyBound.selector);
        r.bindTask(ENTRY_A, keccak256("other"));
    }

    // ─────────────────────────────────────────── sponsorship

    function test_sponsor_paysBuilder20AndPayer10_inUnbAtTheProtocolPrice_vesting14() public {
        uint256 price = 100 ether;
        uint256 full = _price(30 ether);
        assertEq(full, 30 ether * s.lastBurnUnb() / s.lastBurnUsdc(), "the rate the last burn batch realised");
        _call(payer, ENTRY_A, price, true);
        uint256 toBuilder = full * 20 ether / 30 ether;
        assertEq(r.vestingOf(builder), toBuilder);
        assertEq(r.vestingOf(payer), full - toBuilder);
        assertEq(r.sponsoredUnb(CAP_A), full);
        assertEq(r.owedUnb(), full);
        assertEq(s.sponsorDebt(DOMAIN_HASH), 30 ether, "the domain owes the USDC value back");

        vm.prank(builder);
        vm.expectRevert(UnbVesting.NothingVested.selector);
        r.withdrawVested();
        _warp(13);
        vm.prank(builder);
        vm.expectRevert(UnbVesting.NothingVested.selector);
        r.withdrawVested();
        _warp(1);
        uint256 before = unb.balanceOf(builder);
        vm.prank(builder);
        r.withdrawVested();
        assertEq(unb.balanceOf(builder) - before, toBuilder);
        assertEq(r.owedUnb(), full - toBuilder);
    }

    function test_sponsor_noBatchPriceYet_paysNothing_andTheCallIsUnsponsored() public {
        // A fresh world whose Settlement never ran a batch.
        vm.store(address(s), bytes32(uint256(_slotOfLastBurnUsdc())), bytes32(0));
        assertEq(s.lastBurnUsdc(), 0);
        vm.prank(committer);
        uint256 id = b.commit(CAP_A, 100 ether, uint64(block.timestamp + 30 days));
        _call(payer, ENTRY_A, 100 ether, true);
        assertEq(r.vestingOf(builder), 0);
        assertEq(b.positionOfId(id).counted, 100 ether, "an unsponsored call counts in full");
    }

    /// The storage slot of `lastBurnUsdc`, found by writing a marker and reading it back.
    function _slotOfLastBurnUsdc() internal view returns (uint256) {
        uint256 want = s.lastBurnUsdc();
        for (uint256 i; i < 200; ++i) {
            if (uint256(vm.load(address(s), bytes32(i))) == want) return i;
        }
        revert("slot not found");
    }

    function test_sponsor_capPerCapability_50k() public {
        // 30% of 200,000 USDC is about 57,600 UNB: past the cap.
        _call(payer, ENTRY_A, 200_000 ether, true);
        assertEq(r.sponsoredUnb(CAP_A), CAP_PER_CAP);
        assertEq(r.vestingOf(builder) + r.vestingOf(payer), CAP_PER_CAP);
        uint256 debt = s.sponsorDebt(DOMAIN_HASH);
        assertEq(debt, 60_000 ether * CAP_PER_CAP / _price(60_000 ether), "debt is the value paid");
        // The capability is spent: the next call pays nothing, and counts as unsponsored.
        _call(payer, ENTRY_A, 1000 ether, true);
        assertEq(r.sponsoredUnb(CAP_A), CAP_PER_CAP);
        assertEq(s.sponsorDebt(DOMAIN_HASH), debt);
        // Another capability still pays.
        _call(payer, ENTRY_B, 1000 ether, true);
        assertGt(r.sponsoredUnb(CAP_B), 0);
    }

    function test_sponsor_capPerEpoch_137k_networkWide_resetsNextEpoch() public {
        bytes32 d = _id("cap-d");
        _list(builder2, d, DOMAIN_B);
        _call(payer, ENTRY_A, 200_000 ether, true); // 50,000
        _call(payer, ENTRY_B, 200_000 ether, true); // 50,000
        _call(payer, ENTRY_C, 200_000 ether, true); // only 37,000 left today
        uint256 day = s.epoch();
        assertEq(r.sponsoredOnDay(day), CAP_PER_DAY);
        assertEq(r.sponsoredUnb(CAP_C), CAP_PER_DAY - 2 * CAP_PER_CAP);
        _call(payer, d, 1000 ether, true);
        assertEq(r.sponsoredUnb(r.capabilityOf(d)), 0, "the epoch is spent");
        _warp(1);
        _call(payer, d, 1000 ether, true);
        assertGt(r.sponsoredUnb(r.capabilityOf(d)), 0, "a new epoch");
    }

    function test_sponsor_onlyWithin12MonthsOfLaunch() public {
        vm.warp(uint256(launchAt) + SPONSOR_FOR);
        _call(payer, ENTRY_A, 100 ether, true);
        assertEq(r.vestingOf(builder), 0);
        assertFalse(r.sponsoring());
        vm.warp(uint256(launchAt) + SPONSOR_FOR - 1);
        assertTrue(r.sponsoring());
    }

    function test_sponsor_beforeLaunch_paysNothing() public {
        RewardsReserve later = _reserveLaunching(uint64(block.timestamp + 10 days));
        assertFalse(later.sponsoring());
    }

    function _reserveLaunching(uint64 at) internal returns (RewardsReserve) {
        return new RewardsReserve(
            s, at, SPONSOR_FOR, BUILDER_BPS, PAYER_BPS, CAP_PER_CAP, CAP_PER_DAY, MULTIPLE_BPS, SPONSORED_WEIGHT_BPS,
            MIN_COMMIT, MAX_DURATION
        );
    }

    function test_sponsor_skipsTheDomainsOwner_asBuilderOrPayer() public {
        // The owner is the claimed escrow wallet, whether or not its wait is over (R8.32): no payee yet.
        vm.mockCall(address(dm), abi.encodeCall(Domains.walletOf, (DOMAIN_HASH)), abi.encode(builder));
        _call(payer, ENTRY_A, 100 ether, true);
        assertEq(r.vestingOf(builder) + r.vestingOf(payer), 0, "the owner building");
        vm.mockCall(address(dm), abi.encodeCall(Domains.walletOf, (DOMAIN_HASH)), abi.encode(payer));
        _call(payer, ENTRY_A, 100 ether, true);
        assertEq(r.vestingOf(builder) + r.vestingOf(payer), 0, "the owner paying");
        vm.mockCall(address(dm), abi.encodeCall(Domains.walletOf, (DOMAIN_HASH)), abi.encode(makeAddr("someone")));
        _call(payer, ENTRY_A, 100 ether, true);
        assertGt(r.vestingOf(builder), 0, "a foreign owner: sponsored");
        assertEq(s.sponsorDebt(DOMAIN_HASH), 30 ether, "only the sponsored call is owed");
    }

    function test_sponsor_neverMoreThanTheReserveHoldsBeyondWhatItOwes() public {
        // Drain all but 1,000 UNB of the free reserve by mocking its balance view.
        uint256 owedBefore = r.owedUnb();
        vm.mockCall(address(unb), abi.encodeWithSelector(unb.balanceOf.selector, address(r)), abi.encode(owedBefore + 1000 ether));
        _call(payer, ENTRY_A, 100_000 ether, true);
        assertEq(r.vestingOf(builder) + r.vestingOf(payer), 1000 ether);
        assertEq(r.available(), 0);
    }

    // ─────────────────────────────────────────── the escrow repays sponsorship first

    function test_escrow_releaseRepaysSponsorshipFirst_intoTheBurnBuffer() public {
        _call(payer, ENTRY_A, 100 ether, true);
        uint256 debt = s.sponsorDebt(DOMAIN_HASH);
        assertEq(debt, 30 ether);
        uint256 esc = s.escrow(DOMAIN_HASH);
        assertGt(esc, debt);
        address owner = makeAddr("site-owner");
        uint256 buffer = s.burnBuffer();
        vm.prank(address(dm));
        s.payEscrow(DOMAIN_HASH, owner, esc);
        assertEq(usdc.balanceOf(owner), esc - debt);
        assertEq(s.sponsorDebt(DOMAIN_HASH), 0);
        assertEq(s.burnBuffer(), buffer + debt);
        assertEq(s.escrow(DOMAIN_HASH), 0);
    }

    function test_escrow_debtLargerThanEscrow_takesAll_andCarries() public {
        _call(payer, ENTRY_A, 100 ether, true);
        uint256 esc = s.escrow(DOMAIN_HASH);
        vm.prank(address(r));
        s.oweSponsorship(DOMAIN_HASH, esc);
        uint256 debt = s.sponsorDebt(DOMAIN_HASH);
        address owner = makeAddr("site-owner");
        vm.prank(address(dm));
        s.payEscrow(DOMAIN_HASH, owner, esc);
        assertEq(usdc.balanceOf(owner), 0);
        assertEq(s.sponsorDebt(DOMAIN_HASH), debt - esc);
    }

    function test_escrow_whileOwed_aProvenPayeeIsPaidThroughEscrow() public {
        address owner = makeAddr("site-owner");
        vm.mockCall(address(dm), abi.encodeCall(Domains.payee, (DOMAIN_HASH)), abi.encode(owner));
        _call(payer, ENTRY_A, 100 ether, true); // sponsored: the owner is neither builder nor payer
        assertEq(s.sponsorDebt(DOMAIN_HASH), 30 ether);
        uint256 esc = s.escrow(DOMAIN_HASH);
        uint256 paidDirect = usdc.balanceOf(owner);
        assertEq(paidDirect, 30 ether, "nothing was owed when that call was claimed");
        _call(payer, ENTRY_A, 100 ether, false);
        assertEq(usdc.balanceOf(owner), paidDirect, "owed: the share waits in escrow");
        assertEq(s.escrow(DOMAIN_HASH), esc + 30 ether);
        // Once repaid, the payee is paid directly again.
        uint256 all = s.escrow(DOMAIN_HASH);
        vm.prank(address(dm));
        s.payEscrow(DOMAIN_HASH, owner, all);
        assertEq(s.sponsorDebt(DOMAIN_HASH), 0);
        uint256 got = usdc.balanceOf(owner);
        _call(payer, ENTRY_A, 100 ether, false);
        assertEq(usdc.balanceOf(owner), got + 30 ether);
    }

    // ─────────────────────────────────────────── clawback through the fraud path

    function _convict(address who, uint64 atEpoch) internal {
        vm.mockCall(address(st), abi.encodeWithSelector(st.frauds.selector, who), abi.encode(uint32(1)));
        vm.mockCall(address(st), abi.encodeWithSelector(st.fraudEpoch.selector, who, uint32(1)), abi.encode(atEpoch));
    }

    function test_clawback_aConvictionWhileVesting_burnsIt() public {
        _call(payer, ENTRY_A, 100 ether, true);
        uint256 v = r.vestingOf(builder);
        assertGt(v, 0);
        _warp(5);
        _convict(builder, s.epoch());
        uint256 supply = unb.totalSupply();
        r.clawback(builder);
        assertEq(r.vestingOf(builder), 0);
        assertEq(unb.totalSupply(), supply - v, "burned");
        _warp(14);
        vm.prank(builder);
        vm.expectRevert(UnbVesting.NothingVested.selector);
        r.withdrawVested();
        // The payer, never convicted, keeps its share.
        vm.prank(payer);
        r.withdrawVested();
    }

    function test_clawback_aConvictionAfterVesting_takesNothing() public {
        _call(payer, ENTRY_A, 100 ether, true);
        uint256 v = r.vestingOf(builder);
        _warp(14);
        _convict(builder, s.epoch());
        assertEq(r.clawback(builder), 0);
        vm.prank(builder);
        assertEq(r.withdrawVested(), v);
    }

    function test_clawback_aWithdrawalAfterAnUnclaimedConviction_burnsInstead() public {
        _call(payer, ENTRY_A, 100 ether, true);
        _warp(3);
        _convict(builder, s.epoch());
        _warp(14);
        uint256 supply = unb.totalSupply();
        uint256 v = r.vestedOf(builder);
        vm.prank(builder);
        assertEq(r.withdrawVested(), 0, "forfeit: nothing paid");
        assertEq(supply - unb.totalSupply(), v, "burned");
        assertEq(r.vestingOf(builder) + r.vestedOf(builder), 0);
    }

    // ─────────────────────────────────────────── bounties

    function _commit(address who, bytes32 cap, uint256 amount, uint64 forSecs) internal returns (uint256 id) {
        vm.prank(who);
        id = b.commit(cap, amount, uint64(block.timestamp + forSecs));
    }

    function test_bounty_commitEscrows_andRefusesBadTerms() public {
        uint256 bal = usdc.balanceOf(address(b));
        _commit(committer, CAP_A, 100 ether, 30 days);
        assertEq(usdc.balanceOf(address(b)) - bal, 100 ether);
        assertEq(b.liability(), 100 ether);
        vm.startPrank(committer);
        vm.expectRevert(Bounties.BadAmount.selector);
        b.commit(CAP_A, MIN_COMMIT - 1, uint64(block.timestamp + 1 days));
        vm.expectRevert(Bounties.BadDeadline.selector);
        b.commit(CAP_A, 10 ether, uint64(block.timestamp));
        vm.expectRevert(Bounties.BadDeadline.selector);
        b.commit(CAP_A, 10 ether, uint64(block.timestamp + MAX_DURATION + 1));
        vm.stopPrank();
    }

    function test_bounty_stacks_perCapability_andTopsUpPerCommitter() public {
        uint256 a = _commit(committer, CAP_A, 100 ether, 30 days);
        uint256 a2 = _commit(committer, CAP_A, 50 ether, 60 days);
        assertEq(a, a2, "one position per committer");
        Bounties.Position memory p = b.positionOfId(a);
        assertEq(p.amount, 150 ether);
        assertEq(p.deadline, uint64(block.timestamp + 60 days));
        uint256 c = _commit(payer2, CAP_A, 70 ether, 30 days);
        assertTrue(c != a);
        assertEq(b.openOn(CAP_A), 220 ether);
        assertEq(b.openOn(CAP_B), 0);
    }

    function test_bounty_a_theCommittersOwnCallReleasesAllOfIt() public {
        _commit(committer, CAP_A, 100 ether, 30 days);
        _call(committer, ENTRY_A, 1 ether, true);
        assertEq(b.releasedTo(builder), 100 ether);
        assertEq(b.openOn(CAP_A), 0);
    }

    function test_bounty_a_onlyOnTheCommittedCapability() public {
        _commit(committer, CAP_A, 100 ether, 30 days);
        _call(committer, ENTRY_B, 1 ether, true);
        assertEq(b.openOn(CAP_A), 100 ether);
    }

    function test_bounty_a_aCallFromBeforeTheCommitDoesntCount() public {
        Call memory c = _call(committer, ENTRY_A, 1 ether, false);
        _warp(1);
        _commit(committer, CAP_A, 100 ether, 30 days);
        _record(c);
        assertEq(b.openOn(CAP_A), 100 ether);
    }

    function test_bounty_b_othersVolumeAt2point5x_releasesAll_notBefore() public {
        // Past the launch window: no sponsorship, every call counts in full.
        vm.warp(uint256(launchAt) + SPONSOR_FOR);
        uint256 id = _commit(committer, CAP_A, 100 ether, 30 days);
        _call(payer, ENTRY_A, 249 ether, true);
        assertEq(uint8(b.positionOfId(id).state), uint8(Bounties.State.Open), "under 2.5x: nothing");
        assertEq(b.openOn(CAP_A), 100 ether);
        _call(payer2, ENTRY_A, 1 ether, true);
        assertEq(uint8(b.positionOfId(id).state), uint8(Bounties.State.ReleasedVolume));
        assertEq(b.claimShare(id, builder), 100 ether);
        assertEq(b.releasedTo(builder), 100 ether);
        assertEq(b.openOn(CAP_A), 0);
    }

    function test_bounty_b_splitProRataBetweenTheBuildersThatAnswered() public {
        vm.warp(uint256(launchAt) + SPONSOR_FOR);
        bytes32 task = keccak256("one job");
        bytes32 a2 = _id("cap-a2");
        _list(builder2, a2, DOMAIN);
        vm.prank(builder);
        r.bindTask(ENTRY_A, task);
        vm.prank(builder2);
        r.bindTask(a2, task);
        bytes32 cap = r.capabilityOf(ENTRY_A);
        assertEq(cap, r.capabilityOf(a2));
        uint256 id = _commit(committer, cap, 100 ether, 30 days);
        _call(payer, ENTRY_A, 50 ether, true);
        _call(payer, a2, 200 ether, true);
        assertEq(b.claimShare(id, builder), 20 ether);
        assertEq(b.claimShare(id, builder2), 80 ether);
        vm.expectRevert(Bounties.NothingReleased.selector);
        b.claimShare(id, builder);
        assertEq(b.positionOfId(id).paid, 100 ether);
    }

    function test_bounty_b_sponsoredCallsCountAQuarter() public {
        uint256 id = _commit(committer, CAP_A, 10 ether, 30 days);
        _call(payer, ENTRY_A, 99 ether, true);
        assertGt(r.vestingOf(builder), 0, "sponsored");
        assertEq(b.positionOfId(id).counted, 99 ether / 4, "a quarter");
        assertEq(uint8(b.positionOfId(id).state), uint8(Bounties.State.Open), "24.75 < 25");
        _call(payer, ENTRY_A, 1 ether, true);
        assertEq(uint8(b.positionOfId(id).state), uint8(Bounties.State.ReleasedVolume), "100 sponsored = 25 counted");
    }

    /// R8.30: volume that releases one commitment counts toward no other. Two stacked commitments of C need 5C.
    function test_bounty_b_volumeIsConsumed_inPostingOrder() public {
        vm.warp(uint256(launchAt) + SPONSOR_FOR);
        uint256 first = _commit(committer, CAP_A, 10 ether, 30 days);
        uint256 second = _commit(payer2, CAP_A, 10 ether, 30 days);
        _call(payer, ENTRY_A, 30 ether, true);
        assertEq(uint8(b.positionOfId(first).state), uint8(Bounties.State.ReleasedVolume));
        assertEq(b.positionOfId(second).counted, 5 ether, "only the volume beyond the first's 25");
        assertEq(uint8(b.positionOfId(second).state), uint8(Bounties.State.Open));
        _call(payer, ENTRY_A, 20 ether, true);
        assertEq(uint8(b.positionOfId(second).state), uint8(Bounties.State.ReleasedVolume), "50 = 2 x 25");
    }

    function test_bounty_b_aCommittersOwnCall_releasesItsOwn_andCountsForOthers() public {
        vm.warp(uint256(launchAt) + SPONSOR_FOR);
        uint256 older = _commit(committer, CAP_A, 10 ether, 30 days);
        uint256 own = _commit(payer2, CAP_A, 100 ether, 30 days);
        _call(payer2, ENTRY_A, 25 ether, true);
        assertEq(uint8(b.positionOfId(own).state), uint8(Bounties.State.ReleasedOwn));
        assertEq(b.releasedTo(builder), 100 ether);
        assertEq(uint8(b.positionOfId(older).state), uint8(Bounties.State.ReleasedVolume), "counted for the other");
        assertEq(b.positionOfId(own).counted, 0, "never counted for its own");
    }

    function test_bounty_deadline_noReleaseAfter_refundInFullOnlyAfter() public {
        vm.warp(uint256(launchAt) + SPONSOR_FOR);
        uint256 id = _commit(committer, CAP_A, 100 ether, 3 days);
        vm.expectRevert(Bounties.TooEarly.selector);
        b.refund(id);
        _call(payer, ENTRY_A, 200 ether, true); // 200 of the 250 that releases it
        vm.warp(block.timestamp + 3 days + 1);
        _call(payer, ENTRY_A, 100 ether, true);
        assertEq(uint8(b.positionOfId(id).state), uint8(Bounties.State.Open), "past its deadline nothing releases it");
        _call(committer, ENTRY_A, 1 ether, true);
        assertEq(b.releasedTo(builder), 0, "not even its committer");
        uint256 bal = usdc.balanceOf(committer);
        vm.prank(makeAddr("anyone"));
        assertEq(b.refund(id), 100 ether, "in full (R8.6)");
        assertEq(usdc.balanceOf(committer) - bal, 100 ether);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.refund(id);
        assertEq(b.liability(), 0);
    }

    function test_bounty_released_cantBeRefunded() public {
        uint256 id = _commit(committer, CAP_A, 100 ether, 3 days);
        _call(committer, ENTRY_A, 1 ether, true);
        vm.warp(block.timestamp + 4 days);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.refund(id);
    }

    function test_bounty_convert_buysUnb_90builder_5burn_5platform() public {
        _commit(committer, CAP_A, 100 ether, 30 days);
        _call(committer, ENTRY_A, 1 ether, true);
        uint256 quote = pool.quoteUnbOut(100 ether);
        uint256 supply = unb.totalSupply();
        vm.prank(builder);
        (uint256 usdcIn, uint256 unbOut) = b.convert();
        assertEq(usdcIn, 100 ether);
        assertEq(unbOut, quote);
        assertEq(b.vestingOf(builder), quote * 9000 / 10_000);
        assertEq(unb.balanceOf(platform), quote - quote * 9000 / 10_000 - quote * 500 / 10_000);
        assertEq(supply - unb.totalSupply(), quote * 500 / 10_000);
        assertEq(b.liability(), 0);
        assertEq(b.releasedTo(builder), 0);
        vm.prank(builder);
        vm.expectRevert(Bounties.NothingReleased.selector);
        b.convert();
        _warp(14);
        vm.prank(builder);
        assertEq(b.withdrawVested(), quote * 9000 / 10_000);
    }

    function test_bounty_convert_onlyTheBuilderMovesItsOwn() public {
        _commit(committer, CAP_A, 100 ether, 30 days);
        _call(committer, ENTRY_A, 1 ether, true);
        vm.prank(makeAddr("stranger"));
        vm.expectRevert(Bounties.NothingReleased.selector);
        b.convert();
        assertEq(b.releasedTo(builder), 100 ether);
    }

    // ─────────────────────────────────────────── the wash bounds (fuzzed)

    /// An attacker that is builder, server and payer on a domain it doesn't own never gets back as much as it paid:
    /// at most 90% (55 + 5 from Settlement, 20 + 10 sponsorship, valued at the batch price).
    function testFuzz_wash_foreignDomain_recoversAtMost90pct(uint256 seed, uint8 n) public {
        n = uint8(bound(n, 1, 8));
        uint256 base = _recovered(builder) + _recovered(server) + _recovered(payer);
        uint256 paid;
        for (uint256 i; i < n; ++i) {
            uint256 amount = bound(uint256(keccak256(abi.encode(seed, i))), 1 ether, 120_000 ether);
            _call(payer, ENTRY_A, amount, true);
            paid += amount;
            if (uint256(keccak256(abi.encode(seed, i, "warp"))) % 3 == 0) _warp(1);
        }
        uint256 back = _recovered(builder) + _recovered(server) + _recovered(payer) - base;
        assertLe(back * 100, paid * 90, "wash returns at most 90%");
    }

    /// Taking USDC from someone else's commitment by calls one controls costs at least what it takes: what the attacker
    /// gets back from the calls plus the bounty USDC released to it never exceeds what it paid.
    function testFuzz_stealingACommitment_costsAtLeastWhatItReleases(uint256 seed, uint8 n, uint256 c, bool late)
        public
    {
        n = uint8(bound(n, 1, 8));
        c = bound(c, MIN_COMMIT, 200_000 ether);
        if (late) vm.warp(uint256(launchAt) + SPONSOR_FOR); // unsponsored volume
        uint256 id = _commit(committer, CAP_A, c, 300 days);
        uint256 base = _recovered(builder) + _recovered(server) + _recovered(payer);
        uint256 paid;
        for (uint256 i; i < n; ++i) {
            uint256 amount = bound(uint256(keccak256(abi.encode(seed, i))), 1 ether, 120_000 ether);
            _call(payer, ENTRY_A, amount, true);
            paid += amount;
        }
        uint256 took;
        if (b.positionOfId(id).state == Bounties.State.ReleasedVolume) took = b.claimShare(id, builder);
        uint256 back = _recovered(builder) + _recovered(server) + _recovered(payer) - base;
        assertLe(back + took, paid, "a release by controlled volume never pays for itself");
        if (took >= c) assertGe(paid - back, c, "releasing all of C costs at least C");
    }

    /// KNOWN OPEN HOLE (spec §80.2 item 4, R8.36 informative; for Lewis to decide, not fixed here). On a domain the
    /// attacker owns (its claimed escrow wallet, so no sponsorship, and the 30% site share comes back to it), a fake
    /// unsponsored dollar loses only 10 cents and counts a whole dollar. Releasing someone's commitment `C` takes 2.5`C`
    /// of it, costing 0.25`C`, and pays the attacker's builder `C` (0.864`C` after the swap and the 90% share). The
    /// candidate fix is deducting volume-released commitments from the site's escrow claim, as sponsorship is (R8.33).
    /// This test states the bound that fix would give and fails without it; it is skipped until the owner decides.
    function test_hole_ownSiteRelease_costsLessThanTheCommitmentItReleases() public {
        vm.skip(true);
        vm.warp(uint256(launchAt) + SPONSOR_FOR + 1);
        vm.mockCall(address(dm), abi.encodeCall(Domains.walletOf, (DOMAIN_HASH)), abi.encode(builder));
        vm.mockCall(address(dm), abi.encodeCall(Domains.payee, (DOMAIN_HASH)), abi.encode(builder));
        uint256 c = 1000 ether;
        uint256 id = _commit(committer, CAP_A, c, 30 days);
        uint256 base = _recovered(builder) + _recovered(server) + _recovered(payer) + usdc.balanceOf(builder);
        _call(payer, ENTRY_A, 2500 ether, true);
        uint256 took = b.claimShare(id, builder);
        uint256 back = _recovered(builder) + _recovered(server) + _recovered(payer) + usdc.balanceOf(builder) - base;
        assertEq(took, c, "released in full");
        assertGe(2500 ether - back, c, "releasing C should cost at least C");
    }

    /// What `who` got back: its Settlement earnings in USDC and its sponsorship UNB at the batch price.
    function _recovered(address who) internal view returns (uint256) {
        return s.vestingOf(who) + s.vestedOf(who) + _usdValue(r.vestingOf(who) + r.vestedOf(who));
    }
}

/// The bounties' books, driven at random: commits, refunds, calls by the committers and others, conversions and time.
contract BountyHandler is CapWorld {
    address[3] internal _committers;
    bytes32[2] internal _caps;
    bytes32[2] internal _entries;
    uint256[] public ids;
    mapping(uint256 => bool) internal _pushed;

    constructor() {
        _world();
        _committers[0] = committer;
        _committers[1] = payer2;
        _committers[2] = payer;
        _caps[0] = CAP_A;
        _caps[1] = CAP_C;
        _entries[0] = ENTRY_A;
        _entries[1] = ENTRY_C;
    }

    function bounties() external view returns (Bounties) {
        return b;
    }

    function usdcToken() external view returns (USDC) {
        return usdc;
    }

    function commit(uint256 who, uint256 cap, uint256 amount, uint256 secs) external {
        address w = _committers[who % 3];
        amount = bound(amount, MIN_COMMIT, 10_000 ether);
        secs = bound(secs, 1, 30 days);
        vm.prank(w);
        uint256 id = b.commit(_caps[cap % 2], amount, uint64(block.timestamp + secs));
        if (!_pushed[id]) {
            _pushed[id] = true;
            ids.push(id);
        }
    }

    function refund(uint256 i) external {
        if (ids.length == 0) return;
        uint256 id = ids[i % ids.length];
        Bounties.Position memory p = b.positionOfId(id);
        if (p.state != Bounties.State.Open || block.timestamp <= p.deadline) return;
        b.refund(id);
    }

    function claimShare(uint256 i, uint256 which) external {
        if (ids.length == 0) return;
        uint256 id = ids[i % ids.length];
        address w = which % 2 == 0 ? builder : builder2;
        if (b.positionOfId(id).state != Bounties.State.ReleasedVolume || b.countedBy(id, w) == 0) return;
        b.claimShare(id, w);
    }

    function call(uint256 who, uint256 entry, uint256 amount) external {
        address w = _committers[who % 3];
        amount = bound(amount, 1 ether, 20_000 ether);
        _call(w, _entries[entry % 2], amount, true);
    }

    function convert(uint256 which) external {
        address w = which % 2 == 0 ? builder : builder2;
        if (b.releasedTo(w) == 0) return;
        vm.prank(w);
        b.convert();
    }

    function warp(uint256 secs) external {
        vm.warp(block.timestamp + bound(secs, 1, 3 days));
    }

    /// The rest of every position not closed, plus what builders have released and not converted.
    function owed() external view returns (uint256 total) {
        for (uint256 i; i < ids.length; ++i) {
            Bounties.Position memory p = b.positionOfId(ids[i]);
            if (p.state == Bounties.State.Open) total += p.amount;
            else if (p.state == Bounties.State.ReleasedVolume) total += p.amount - p.paid;
        }
        total += b.releasedTo(builder) + b.releasedTo(builder2);
    }

    function idsLength() external view returns (uint256) {
        return ids.length;
    }
}

contract BountyInvariants is Test {
    BountyHandler h;

    function setUp() public {
        h = new BountyHandler();
        targetContract(address(h));
        bytes4[] memory sel = new bytes4[](6);
        sel[0] = BountyHandler.commit.selector;
        sel[1] = BountyHandler.refund.selector;
        sel[2] = BountyHandler.call.selector;
        sel[3] = BountyHandler.convert.selector;
        sel[4] = BountyHandler.warp.selector;
        sel[5] = BountyHandler.claimShare.selector;
        targetSelector(FuzzSelector(address(h), sel));
    }

    /// Escrowed USDC always covers every open commitment and every unconverted release.
    function invariant_solvency_escrowCoversOpenCommitments() public view {
        Bounties b = h.bounties();
        assertGe(h.usdcToken().balanceOf(address(b)), b.liability());
        assertEq(b.liability(), h.owed(), "the books are the sum of their parts");
    }

    /// Nobody but a release or a refund moves escrowed USDC: what the contract holds is exactly its liability.
    function invariant_noUsdcStrandedOrMissing() public view {
        Bounties b = h.bounties();
        assertEq(h.usdcToken().balanceOf(address(b)), b.liability());
    }
}
