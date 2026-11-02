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

/// The capability rewards on a whole Settlement: the reserve's launch sponsorship and the UNB bounties, driven only by
/// passed paid calls Settlement has claimed (spec §80). Sponsorship rates are the proposed ones; the bounty settings
/// are the owner's of 2 November 2026.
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
    uint256 constant UNIT = 1_000 ether;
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
            CAP_PER_DAY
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
        unb.approve(address(b), type(uint256).max);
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
            LeanSettlement(makeAddr("elsewhere")), launchAt, SPONSOR_FOR, BUILDER_BPS, PAYER_BPS, CAP_PER_CAP, CAP_PER_DAY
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
        b.onCall(CAP_A, payer, ENTRY_A, builder, e);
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

    /// Bounties need no USDC-to-UNB rate: with none, sponsorship pays nothing and a bounty still releases.
    function test_sponsor_noBatchPriceYet_paysNothing_butABountyStillReleases() public {
        // A fresh world whose Settlement never ran a batch.
        vm.store(address(s), bytes32(uint256(_slotOfLastBurnUsdc())), bytes32(0));
        assertEq(s.lastBurnUsdc(), 0);
        unb.faucet(committer, 1_000 ether);
        vm.prank(committer);
        uint256 id = b.commit(CAP_A, 1_000 ether);
        _call(committer, ENTRY_A, 100 ether, true);
        assertEq(r.vestingOf(builder), 0);
        assertEq(uint8(b.positionOfId(id).state), uint8(Bounties.State.Released));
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
            s, at, SPONSOR_FOR, BUILDER_BPS, PAYER_BPS, CAP_PER_CAP, CAP_PER_DAY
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

    // ─────────────────────────────────────────── bounties (UNB, the owner's settings of 2 Nov 2026)

    function _commit(address who, bytes32 cap, uint256 amount) internal returns (uint256 id) {
        unb.faucet(who, amount);
        vm.prank(who);
        id = b.commit(cap, amount);
    }

    function _state(uint256 id) internal view returns (Bounties.State) {
        return b.positionOfId(id).state;
    }

    /// Two entries on one capability: `ENTRY_A` (builder) and a second, by builder2, bound to the same task.
    function _twoBuilders() internal returns (bytes32 cap, bytes32 second) {
        bytes32 task = keccak256("one job");
        second = _id("cap-a2");
        _list(builder2, second, DOMAIN);
        vm.prank(builder);
        r.bindTask(ENTRY_A, task);
        vm.prank(builder2);
        r.bindTask(second, task);
        cap = r.capabilityOf(ENTRY_A);
        assertEq(cap, r.capabilityOf(second));
    }

    function test_bounty_escrowsUnb_inWholeThousands_only() public {
        assertEq(b.UNIT(), UNIT);
        uint256 id = _commit(committer, CAP_A, 3 * UNIT);
        assertEq(unb.balanceOf(address(b)), 3 * UNIT);
        assertEq(b.held(), 3 * UNIT);
        assertEq(b.openOn(CAP_A), 3 * UNIT);
        assertEq(b.positionOfId(id).poster, committer);
        unb.faucet(committer, 10 * UNIT);
        uint256[4] memory bad = [uint256(0), UNIT - 1, UNIT + 1, UNIT * 3 / 2];
        for (uint256 i; i < bad.length; ++i) {
            vm.prank(committer);
            vm.expectRevert(Bounties.BadAmount.selector);
            b.commit(CAP_A, bad[i]);
        }
        assertEq(usdc.balanceOf(address(b)), 0, "no USDC escrow");
    }

    function test_bounty_stacks_perCapability_andTopsUpPerPoster() public {
        uint256 a = _commit(committer, CAP_A, UNIT);
        uint256 a2 = _commit(committer, CAP_A, 2 * UNIT);
        assertEq(a, a2, "one position per poster");
        assertEq(b.positionOfId(a).amount, 3 * UNIT);
        uint256 c = _commit(payer2, CAP_A, UNIT);
        assertTrue(c != a);
        assertEq(b.openOn(CAP_A), 4 * UNIT);
        assertEq(b.openOn(CAP_B), 0);
    }

    function test_bounty_thePostersOwnPassedCall_releasesIt_toTheEntryThatAnswered() public {
        uint256 id = _commit(committer, CAP_A, UNIT);
        _call(committer, ENTRY_A, 1 ether, true);
        Bounties.Position memory p = b.positionOfId(id);
        assertEq(uint8(p.state), uint8(Bounties.State.Released));
        assertEq(p.builder, builder);
        assertEq(p.entryId, ENTRY_A);
        assertEq(b.openOn(CAP_A), 0, "off the board");
        assertEq(b.held(), UNIT, "held until collected");
    }

    function test_bounty_aReleasingCallIsStillSponsored() public {
        _commit(committer, CAP_A, UNIT);
        _call(committer, ENTRY_A, 10 ether, true);
        assertGt(r.vestingOf(builder), 0, "the reserve paid on it");
        assertGt(r.vestingOf(committer), 0);
    }

    function test_bounty_onlyOnTheCommittedCapability() public {
        uint256 id = _commit(committer, CAP_A, UNIT);
        _call(committer, ENTRY_B, 1 ether, true);
        assertEq(uint8(_state(id)), uint8(Bounties.State.Open));
    }

    function test_bounty_aCallFromBeforeTheCommitDoesntCount() public {
        Call memory c = _call(committer, ENTRY_A, 1 ether, false);
        _warp(1);
        uint256 id = _commit(committer, CAP_A, UNIT);
        _record(c);
        assertEq(uint8(_state(id)), uint8(Bounties.State.Open));
    }

    /// No volume release: however much others call the capability, only the poster's own pass releases its bounty.
    function testFuzz_bounty_othersCallsNeverRelease(uint256 seed, uint8 n) public {
        n = uint8(bound(n, 1, 8));
        uint256 id = _commit(committer, CAP_A, UNIT);
        for (uint256 i; i < n; ++i) {
            uint256 amount = bound(uint256(keccak256(abi.encode(seed, i))), 1 ether, 120_000 ether);
            _call(i % 2 == 0 ? payer : payer2, ENTRY_A, amount, true);
        }
        assertEq(uint8(_state(id)), uint8(Bounties.State.Open));
        assertEq(b.openOn(CAP_A), UNIT);
    }

    function test_bounty_neverExpires() public {
        uint256 id = _commit(committer, CAP_A, UNIT);
        vm.warp(block.timestamp + 3650 days);
        assertEq(uint8(_state(id)), uint8(Bounties.State.Open));
        assertEq(b.openOn(CAP_A), UNIT);
        _call(committer, ENTRY_A, 1 ether, true);
        assertEq(uint8(_state(id)), uint8(Bounties.State.Released), "ten years on, still releasable");
    }

    function test_bounty_collect_afterTheHold_splits90builder_5platform_5burned() public {
        uint256 id = _commit(committer, CAP_A, 7 * UNIT);
        _call(committer, ENTRY_A, 1 ether, true);
        _warp(13);
        vm.expectRevert(Bounties.TooEarly.selector);
        b.collect(id);
        _warp(1);
        uint256 supply = unb.totalSupply();
        uint256 bal = unb.balanceOf(builder);
        uint256 plat = unb.balanceOf(platform);
        vm.prank(makeAddr("anyone"));
        b.collect(id);
        assertEq(unb.balanceOf(builder) - bal, 6_300 ether, "90%");
        assertEq(unb.balanceOf(platform) - plat, 350 ether, "5%");
        assertEq(supply - unb.totalSupply(), 350 ether, "5% burned");
        assertEq(unb.balanceOf(address(b)), 0);
        assertEq(b.held(), 0);
        assertEq(uint8(_state(id)), uint8(Bounties.State.Paid));
        vm.expectRevert(Bounties.NotReleased.selector);
        b.collect(id);
    }

    /// R8.9 in integers: builder ⌊90%⌋, platform ⌊5%⌋, burn the rest, never less than 5%, summing to the release.
    function testFuzz_split_conserves_andBurnsAtLeastFivePct(uint256 amount) public view {
        amount = bound(amount, 0, type(uint256).max / 10_000);
        (uint256 toBuilder, uint256 toPlatform, uint256 burned) = b.split(amount);
        assertEq(toBuilder + toPlatform + burned, amount);
        assertEq(toBuilder, amount * 9_000 / 10_000);
        assertEq(toPlatform, amount * 500 / 10_000);
        assertGe(burned * 10_000, amount * 500);
        assertLe(burned, amount * 500 / 10_000 + 2, "dust only: two floors, at most 2 wei");
    }

    /// Every whole-thousand bounty splits exactly, with no dust.
    function testFuzz_collect_wholeThousands_splitsExactly(uint256 k) public {
        k = bound(k, 1, 1_000_000);
        uint256 id = _commit(committer, CAP_A, k * UNIT);
        _call(committer, ENTRY_A, 1 ether, true);
        _warp(14);
        uint256 supply = unb.totalSupply();
        uint256 bal = unb.balanceOf(builder);
        uint256 plat = unb.balanceOf(platform);
        b.collect(id);
        assertEq(unb.balanceOf(builder) - bal, k * 900 ether);
        assertEq(unb.balanceOf(platform) - plat, k * 50 ether);
        assertEq(supply - unb.totalSupply(), k * 50 ether);
    }

    // ── withdrawal

    function test_bounty_withdraw_needsARequest_andTheWait_thenReturnsInFull() public {
        uint256 id = _commit(committer, CAP_A, 2 * UNIT);
        vm.startPrank(committer);
        vm.expectRevert(Bounties.NotRequested.selector);
        b.withdraw(id);
        b.requestWithdraw(id);
        assertEq(b.positionOfId(id).exitAt, s.epoch() + b.WITHDRAW_WAIT());
        vm.expectRevert(Bounties.TooEarly.selector);
        b.withdraw(id);
        vm.stopPrank();
        _warp(3);
        uint256 bal = unb.balanceOf(committer);
        vm.prank(committer);
        assertEq(b.withdraw(id), 2 * UNIT);
        assertEq(unb.balanceOf(committer) - bal, 2 * UNIT, "in full");
        assertEq(b.held(), 0);
        assertEq(b.openOn(CAP_A), 0);
        assertEq(uint8(_state(id)), uint8(Bounties.State.Withdrawn));
        vm.prank(committer);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.withdraw(id);
        // A later call by the poster releases nothing.
        _call(committer, ENTRY_A, 1 ether, true);
        assertEq(uint8(_state(id)), uint8(Bounties.State.Withdrawn));
    }

    function test_bounty_withdraw_eachPosterOnlyItsOwn() public {
        uint256 mine = _commit(committer, CAP_A, UNIT);
        uint256 theirs = _commit(payer2, CAP_A, 2 * UNIT);
        vm.prank(payer2);
        vm.expectRevert(Bounties.NotPoster.selector);
        b.requestWithdraw(mine);
        vm.prank(committer);
        b.requestWithdraw(mine);
        _warp(3);
        vm.prank(payer2);
        vm.expectRevert(Bounties.NotPoster.selector);
        b.withdraw(mine);
        vm.prank(committer);
        b.withdraw(mine);
        assertEq(uint8(_state(theirs)), uint8(Bounties.State.Open), "the other poster's stays");
        assertEq(b.openOn(CAP_A), 2 * UNIT);
        assertEq(unb.balanceOf(address(b)), 2 * UNIT);
    }

    /// The race: the poster uses the route, asks to withdraw at once, and hopes to leave before the call is recorded.
    /// The wait outlasts the record window, so the call, recorded on the window's last epoch, releases it first.
    function testFuzz_bounty_withdrawRace_aCallUpToTheRequestReleasesFirst(uint8 callBefore, uint8 recordAt) public {
        uint256 id = _commit(committer, CAP_A, UNIT);
        _warp(1);
        // The poster's passed call, made in the request's epoch or the one before it, and not yet recorded.
        Call memory c = _call(committer, ENTRY_A, 1 ether, false);
        _warp(bound(callBefore, 0, 1));
        vm.prank(committer);
        b.requestWithdraw(id);
        uint64 asked = s.epoch();
        // Recorded on any epoch the reserve still takes it.
        uint256 at = bound(recordAt, asked, c.epoch + r.REPORT_WINDOW());
        _warp(at - asked);
        assertLt(s.epoch(), asked + b.WITHDRAW_WAIT(), "still waiting");
        vm.prank(committer);
        vm.expectRevert(Bounties.TooEarly.selector);
        b.withdraw(id);
        _record(c);
        assertEq(uint8(_state(id)), uint8(Bounties.State.Released));
        _warp(5);
        vm.prank(committer);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.withdraw(id);
    }

    function test_bounty_withdrawWait_outlastsTheRecordWindow() public {
        assertGt(b.WITHDRAW_WAIT(), r.REPORT_WINDOW());
        // A call from the request's epoch can't be recorded once the wait is over.
        uint256 id = _commit(committer, CAP_A, UNIT);
        Call memory c = _call(committer, ENTRY_A, 1 ether, false);
        vm.prank(committer);
        b.requestWithdraw(id);
        _warp(b.WITHDRAW_WAIT());
        vm.expectRevert(RewardsReserve.TooLate.selector);
        _record(c);
    }

    function test_bounty_released_cantBeWithdrawn_evenIfAskedBefore() public {
        uint256 id = _commit(committer, CAP_A, UNIT);
        vm.prank(committer);
        b.requestWithdraw(id);
        _call(committer, ENTRY_A, 1 ether, true);
        assertEq(b.positionOfId(id).exitAt, 0, "the release cancels the request");
        _warp(3);
        vm.startPrank(committer);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.withdraw(id);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.requestWithdraw(id);
        vm.stopPrank();
    }

    function test_bounty_aTopUpCancelsAWithdrawal() public {
        uint256 id = _commit(committer, CAP_A, UNIT);
        vm.prank(committer);
        b.requestWithdraw(id);
        _commit(committer, CAP_A, UNIT);
        assertEq(b.positionOfId(id).exitAt, 0);
        _warp(3);
        vm.prank(committer);
        vm.expectRevert(Bounties.NotRequested.selector);
        b.withdraw(id);
    }

    // ── first builder first; the next if the first fails

    function test_bounty_firstBuilderDark_reopens_theNextBuilderIsPaid() public {
        (bytes32 cap, bytes32 second) = _twoBuilders();
        uint256 id = _commit(committer, cap, UNIT);
        _call(committer, ENTRY_A, 1 ether, true);
        assertEq(b.positionOfId(id).builder, builder, "the first builder whose route passed for the poster");
        vm.expectRevert(Bounties.NotFailed.selector);
        b.reopen(id);
        // The first builder's route goes dark inside the hold.
        _warp(5);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        assertEq(uint8(b.failureOf(id)), uint8(Bounties.Failure.Dark));
        _warp(9);
        vm.expectRevert(Bounties.Failed.selector);
        b.collect(id);
        vm.prank(makeAddr("anyone"));
        b.reopen(id);
        assertEq(uint8(_state(id)), uint8(Bounties.State.Open));
        assertEq(b.openOn(cap), UNIT, "back on the board");
        // The poster's client moves to the next route; its pass releases the bounty to that builder.
        _call(committer, second, 1 ether, true);
        assertEq(b.positionOfId(id).builder, builder2);
        _warp(14);
        uint256 bal = unb.balanceOf(builder2);
        b.collect(id);
        assertEq(unb.balanceOf(builder2) - bal, 900 ether);
    }

    function test_bounty_firstBuilderConvicted_reopens() public {
        uint256 id = _commit(committer, CAP_A, UNIT);
        _call(committer, ENTRY_A, 1 ether, true);
        _warp(3);
        _convict(builder, s.epoch());
        assertEq(uint8(b.failureOf(id)), uint8(Bounties.Failure.Convicted));
        b.reopen(id);
        assertEq(uint8(_state(id)), uint8(Bounties.State.Open));
    }

    function test_bounty_aConvictionBeforeTheRelease_isNotItsFailure() public {
        _convict(builder, s.epoch());
        uint256 id = _commit(committer, CAP_A, UNIT);
        _call(committer, ENTRY_A, 1 ether, true);
        assertEq(uint8(b.failureOf(id)), uint8(Bounties.Failure.None));
    }

    function test_bounty_firstBuilderTakenDown_reopens() public {
        uint256 id = _commit(committer, CAP_A, UNIT);
        _call(committer, ENTRY_A, 1 ether, true);
        bytes32 key = st.takedownKey(builder, s.entryRoute(ENTRY_A));
        vm.mockCall(address(st), abi.encodeCall(st.takenDown, (key)), abi.encode(true));
        assertEq(uint8(b.failureOf(id)), uint8(Bounties.Failure.TakenDown));
        b.reopen(id);
        assertEq(uint8(_state(id)), uint8(Bounties.State.Open));
    }

    /// The release went to a copy: an earlier listing of the same content was shown and the entry is now its lister's.
    function test_bounty_releasedToACopy_reopens() public {
        uint256 id = _commit(committer, CAP_A, UNIT);
        _call(committer, ENTRY_A, 1 ether, true);
        bytes memory moved = abi.encode(builder2, DOMAIN_HASH, uint256(0), true);
        vm.mockCall(address(s), abi.encodeCall(s.entry, (ENTRY_A)), moved);
        assertEq(uint8(b.failureOf(id)), uint8(Bounties.Failure.Moved));
        b.reopen(id);
        assertEq(uint8(_state(id)), uint8(Bounties.State.Open));
    }

    function test_bounty_aReopenedBounty_canBeWithdrawn() public {
        uint256 id = _commit(committer, CAP_A, UNIT);
        _call(committer, ENTRY_A, 1 ether, true);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        b.reopen(id);
        vm.prank(committer);
        b.requestWithdraw(id);
        _warp(3);
        vm.prank(committer);
        assertEq(b.withdraw(id), UNIT);
    }

    /// A poster that posted again while its first release was held keeps one open position when that release reopens:
    /// the newer one is folded in, and the poster's next pass releases both.
    function test_bounty_reopened_foldsInThePostersNewerOpenPosition() public {
        uint256 first = _commit(committer, CAP_A, UNIT);
        _call(committer, ENTRY_A, 1 ether, true);
        uint256 second = _commit(committer, CAP_A, 2 * UNIT);
        assertTrue(second != first);
        vm.prank(committer);
        b.requestWithdraw(second);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        b.reopen(first);
        assertEq(uint8(_state(second)), uint8(Bounties.State.Merged));
        assertEq(b.positionOfId(second).amount, 0);
        assertEq(b.positionOfId(first).amount, 3 * UNIT);
        assertEq(b.positionOf(CAP_A, committer), first);
        assertEq(b.openOn(CAP_A), 3 * UNIT);
        assertEq(b.held(), 3 * UNIT);
        vm.prank(committer);
        vm.expectRevert(Bounties.NotOpen.selector);
        b.requestWithdraw(second);
        vm.prank(builder);
        s.relistEntry(ENTRY_A);
        _call(committer, ENTRY_A, 1 ether, true);
        assertEq(uint8(_state(first)), uint8(Bounties.State.Released));
        assertEq(b.openOn(CAP_A), 0);
    }

    function test_bounty_aFailureAfterPayout_takesNothingBack() public {
        uint256 id = _commit(committer, CAP_A, UNIT);
        _call(committer, ENTRY_A, 1 ether, true);
        _warp(14);
        b.collect(id);
        vm.prank(builder);
        s.delistEntry(ENTRY_A);
        assertEq(uint8(b.failureOf(id)), uint8(Bounties.Failure.None));
        vm.expectRevert(Bounties.NotFailed.selector);
        b.reopen(id);
    }

    function test_bounty_stacked_eachReleasedOnlyByItsOwnPoster() public {
        uint256 mine = _commit(committer, CAP_A, UNIT);
        uint256 theirs = _commit(payer2, CAP_A, 5 * UNIT);
        _call(committer, ENTRY_A, 1 ether, true);
        assertEq(uint8(_state(mine)), uint8(Bounties.State.Released));
        assertEq(uint8(_state(theirs)), uint8(Bounties.State.Open));
        assertEq(b.openOn(CAP_A), 5 * UNIT);
        // A new commit after a release opens a new position.
        uint256 again = _commit(committer, CAP_A, UNIT);
        assertTrue(again != mine);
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

    /// What `who` got back: its Settlement earnings in USDC and its sponsorship UNB at the batch price.
    function _recovered(address who) internal view returns (uint256) {
        return s.vestingOf(who) + s.vestedOf(who) + _usdValue(r.vestingOf(who) + r.vestedOf(who));
    }
}

/// The bounties' books, driven at random: commits, withdrawals, calls by posters and others, routes going dark and
/// coming back, reopenings, collections and time.
contract BountyHandler is CapWorld {
    address[3] internal _posters;
    bytes32[2] internal _caps;
    bytes32[2] internal _entries;
    address[2] internal _builders;
    uint256[] public ids;
    mapping(uint256 => bool) internal _pushed;
    uint256 public committed;
    uint256 public withdrawn;
    uint256 public collected;

    constructor() {
        _world();
        _posters[0] = committer;
        _posters[1] = payer2;
        _posters[2] = payer;
        _caps[0] = CAP_A;
        _caps[1] = CAP_C;
        _entries[0] = ENTRY_A;
        _entries[1] = ENTRY_C;
        _builders[0] = builder;
        _builders[1] = builder2;
    }

    function bounties() external view returns (Bounties) {
        return b;
    }

    function unbToken() external view returns (UNB) {
        return unb;
    }

    function capAt(uint256 i) external view returns (bytes32) {
        return _caps[i];
    }

    function _pick(uint256 i) internal view returns (uint256 id, Bounties.Position memory p) {
        id = ids[i % ids.length];
        p = b.positionOfId(id);
    }

    function commit(uint256 who, uint256 cap, uint256 units) external {
        address w = _posters[who % 3];
        uint256 amount = bound(units, 1, 20) * UNIT;
        unb.faucet(w, amount);
        vm.prank(w);
        uint256 id = b.commit(_caps[cap % 2], amount);
        committed += amount;
        if (!_pushed[id]) {
            _pushed[id] = true;
            ids.push(id);
        }
    }

    function requestWithdraw(uint256 i) external {
        if (ids.length == 0) return;
        (uint256 id, Bounties.Position memory p) = _pick(i);
        if (p.state != Bounties.State.Open) return;
        vm.prank(p.poster);
        b.requestWithdraw(id);
    }

    function withdraw(uint256 i) external {
        if (ids.length == 0) return;
        (uint256 id, Bounties.Position memory p) = _pick(i);
        if (p.state != Bounties.State.Open || p.exitAt == 0 || s.epoch() < p.exitAt) return;
        vm.prank(p.poster);
        withdrawn += b.withdraw(id);
    }

    function call(uint256 who, uint256 entry, uint256 amount) external {
        bytes32 e = _entries[entry % 2];
        (,,, bool live) = s.entry(e);
        if (!live) return;
        _call(_posters[who % 3], e, bound(amount, 1 ether, 20_000 ether), true);
    }

    function toggle(uint256 entry) external {
        uint256 k = entry % 2;
        (,,, bool live) = s.entry(_entries[k]);
        vm.prank(_builders[k]);
        if (live) s.delistEntry(_entries[k]);
        else s.relistEntry(_entries[k]);
    }

    function reopen(uint256 i) external {
        if (ids.length == 0) return;
        (uint256 id,) = _pick(i);
        if (b.failureOf(id) == Bounties.Failure.None) return;
        b.reopen(id);
    }

    function collect(uint256 i) external {
        if (ids.length == 0) return;
        (uint256 id, Bounties.Position memory p) = _pick(i);
        if (p.state != Bounties.State.Released || s.epoch() < p.releasedAt + 14) return;
        if (b.failureOf(id) != Bounties.Failure.None) return;
        b.collect(id);
        collected += p.amount;
    }

    function warp(uint256 epochs) external {
        _warp(bound(epochs, 0, 3));
    }

    /// Every open or released position's amount, and the open ones on `cap`.
    function owed() external view returns (uint256 total) {
        for (uint256 i; i < ids.length; ++i) {
            Bounties.Position memory p = b.positionOfId(ids[i]);
            if (p.state == Bounties.State.Open || p.state == Bounties.State.Released) total += p.amount;
        }
    }

    function openSum(bytes32 cap) external view returns (uint256 total) {
        for (uint256 i; i < ids.length; ++i) {
            Bounties.Position memory p = b.positionOfId(ids[i]);
            if (p.state == Bounties.State.Open && p.capId == cap) total += p.amount;
        }
    }
}

contract BountyInvariants is Test {
    BountyHandler h;

    function setUp() public {
        h = new BountyHandler();
        targetContract(address(h));
        bytes4[] memory sel = new bytes4[](8);
        sel[0] = BountyHandler.commit.selector;
        sel[1] = BountyHandler.requestWithdraw.selector;
        sel[2] = BountyHandler.withdraw.selector;
        sel[3] = BountyHandler.call.selector;
        sel[4] = BountyHandler.toggle.selector;
        sel[5] = BountyHandler.reopen.selector;
        sel[6] = BountyHandler.collect.selector;
        sel[7] = BountyHandler.warp.selector;
        targetSelector(FuzzSelector(address(h), sel));
    }

    /// Escrowed UNB is exactly every open and released position: nothing stranded, nothing missing.
    function invariant_escrowIsExactlyWhatIsHeld() public view {
        Bounties b = h.bounties();
        assertEq(h.unbToken().balanceOf(address(b)), b.held());
        assertEq(b.held(), h.owed(), "the books are the sum of their parts");
    }

    /// Every UNB committed is still held, back with its poster, or paid out by a collection: never both, never neither.
    function invariant_committedIsHeldWithdrawnOrCollected() public view {
        assertEq(h.committed(), h.bounties().held() + h.withdrawn() + h.collected());
    }

    /// The board shows exactly the open positions on each capability.
    function invariant_boardMatchesOpenPositions() public view {
        Bounties b = h.bounties();
        for (uint256 i; i < 2; ++i) {
            bytes32 cap = h.capAt(i);
            assertEq(b.openOn(cap), h.openSum(cap));
        }
    }
}
