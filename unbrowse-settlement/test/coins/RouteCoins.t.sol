// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {PoolKey} from "@uniswap/v4-core/src/types/PoolKey.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {IIdentityRegistry, Listings} from "../../src/lean/Listings.sol";
import {SP1MockVerifier} from "../../src/lean/ISP1Verifier.sol";
import {CoinSettlement, ICoinStakes} from "../../src/coins/CoinSettlement.sol";
import {CoinStakes, IVouchers, ICoins} from "../../src/coins/CoinStakes.sol";
import {CoinBounties, IBountyCoins, IBountyStakes} from "../../src/coins/CoinBounties.sol";
import {RouteCoins, IEntries} from "../../src/coins/RouteCoins.sol";
import {CoinPools, HOOK_ALL_FLAGS, HOOK_FLAGS} from "../../src/coins/CoinPools.sol";
import {CoinMath} from "../../src/coins/CoinMath.sol";
import {RouteCoin} from "../../src/coins/RouteCoin.sol";
import {TestZone} from "../lean/fixtures/TestZone.sol";
import {LEAK_PROGRAM, JUROR_STAKE, DOMAIN_DEPOSIT, WITNESS_FEE, MINORITY_LOSS} from "../utils/Stakes.sol";
import {Merkle} from "../utils/Merkle.sol";

/// The route-coin design end to end (spec §101): a coin launched by its lister and by a bounty, the curve and its snipe
/// tax, the contributor share's split to the lister, the platform and the coin's staked, checked holders, checks and
/// each payer's latest outcome, security, graduation into a v4 pool held forever, pool fees to stakers, and refunds.
contract RouteCoinsTest is Test {
    uint64 constant EPOCH = 1 days;
    uint64 constant UNBOND = 30;
    uint64 constant ESCROW_WAIT = 14;
    uint256 constant SEED = 1_000_000 ether;
    uint64 constant FAR = type(uint64).max;

    UNB unb;
    USDC usdc;
    UnbPool pool;
    IPoolManager manager;
    RouteStakes books;
    Domains dm;
    CoinStakes cs;
    CoinBounties cb;
    RouteCoins rc;
    CoinPools cp;
    CoinSettlement s;

    address platform = makeAddr("platform");
    address payer = makeAddr("payer");
    address payer2 = makeAddr("payer2");
    address buyer = makeAddr("buyer");
    address poster = makeAddr("poster");
    address submitter = makeAddr("submitter");
    address contributor;
    uint256 contributorPk = uint256(keccak256("contributor"));
    uint256 agentPk = 0xA11CE;
    uint256 agent2Pk = 0xB0B;
    address agent;
    address agent2;
    address constant BURN = 0x000000000000000000000000000000000000dEaD;

    bytes32 constant ENTRY_A = keccak256("unbrowse/content/entry-a");
    bytes32 constant ENTRY_B = keccak256("unbrowse/content/entry-b");
    string constant DOMAIN = "shop.example";
    mapping(bytes32 => string) contentOf;

    function setUp() public {
        vm.warp(TestZone.T);
        unb = new UNB();
        usdc = new USDC(6);
        pool = new UnbPool(usdc, unb);
        usdc.faucet(address(this), 1_000_000e6);
        unb.faucet(address(this), SEED);
        usdc.approve(address(pool), type(uint256).max);
        unb.approve(address(pool), type(uint256).max);
        pool.addLiquidity(1_000_000e6, SEED, 0, address(this));
        manager = IPoolManager(deployCode("out-v4/PoolManager.sol/PoolManager.json", abi.encode(address(this))));
        _deployCoins();
        contributor = vm.addr(contributorPk);
        agent = vm.addr(agentPk);
        agent2 = vm.addr(agent2Pk);
        contentOf[ENTRY_A] = "entry-a";
        contentOf[ENTRY_B] = "entry-b";
        _deposit(payer, agent, agentPk, 1_000e6);
        _deposit(payer2, agent2, agent2Pk, 1_000e6);
        vm.prank(contributor);
        s.setFee(1e6);
        _show(ENTRY_A);
        _show(ENTRY_B);
    }

    /// The coin design's deployment, in the node's order (`chain::deploy_as`): the route stakes and the domains name
    /// Settlement; the coin stakes, the bounties and the coins name each other and Settlement; Settlement comes last
    /// and checks it is named by all of them. The coins make their pools contract at a mined CREATE2 salt.
    function _deployCoins() internal {
        uint256 n = vm.getNonce(address(this));
        SP1MockVerifier verifier = new SP1MockVerifier();
        n += 1;
        address aBooks = vm.computeCreateAddress(address(this), n);
        address aDomains = vm.computeCreateAddress(address(this), n + 1);
        address aStakes = vm.computeCreateAddress(address(this), n + 2);
        address aBounties = vm.computeCreateAddress(address(this), n + 3);
        address aCoins = vm.computeCreateAddress(address(this), n + 4);
        address aSettlement = vm.computeCreateAddress(address(this), n + 5);
        (bytes32 salt, address aPools) = _mine(aCoins, aStakes);
        books = new RouteStakes(LeanSettlement(aSettlement), EPOCH, verifier, LEAK_PROGRAM, JUROR_STAKE);
        dm = new Domains(
            LeanSettlement(aSettlement), TestZone.anchors(), ESCROW_WAIT, EPOCH, DOMAIN_DEPOSIT, WITNESS_FEE, MINORITY_LOSS
        );
        cs = new CoinStakes(IVouchers(aSettlement), ICoins(aCoins), aBounties, aPools, usdc, unb);
        cb = new CoinBounties(unb, aSettlement, IBountyCoins(aCoins), IBountyStakes(aStakes));
        rc = new RouteCoins(unb, IEntries(aSettlement), aBounties, aStakes, platform, manager, salt);
        s = new CoinSettlement(
            usdc, unb, EPOCH, UNBOND, platform, pool, IIdentityRegistry(address(0)), books, dm, aBounties, ICoinStakes(aStakes)
        );
        cp = rc.pools();
        assertEq(address(books), aBooks);
        assertEq(address(cs), aStakes);
        assertEq(address(cp), aPools);
        assertEq(address(s), aSettlement);
    }

    function _mine(address deployer, address stakes_) internal view returns (bytes32 salt, address at) {
        bytes32 h = keccak256(abi.encodePacked(type(CoinPools).creationCode, abi.encode(manager, deployer, stakes_, unb)));
        for (uint256 i;; ++i) {
            salt = bytes32(i);
            at = vm.computeCreate2Address(salt, h, deployer);
            if (uint160(at) & HOOK_ALL_FLAGS == HOOK_FLAGS) return (salt, at);
        }
    }

    // ─────────────────────────────────────────── helpers

    function _deposit(address who, address a, uint256, uint256 amount) internal {
        usdc.faucet(who, amount);
        vm.startPrank(who);
        usdc.approve(address(s), type(uint256).max);
        s.deposit(amount);
        s.authorizeAgent(a, 1_000e6, 0);
        vm.stopPrank();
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

    function _show(bytes32 id) internal {
        string memory c = contentOf[id];
        Listings L = s.listings();
        Listings.Listing memory l =
            Listings.Listing(c, DOMAIN, c, vm.toLowercase(vm.toString(contributor)), 1, "", keccak256(_terms(1e6)));
        bytes32 d = L.digest(l);
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(contributorPk, d);
        bytes32 leaf = L.leafOf(d);
        s.postRoot(leaf);
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = Listings.Shown(l, abi.encodePacked(r, ss, v), leaf, 0, new bytes32[](0));
        L.show(shown);
    }

    struct PoolKeyHolder {
        PoolKey key;
    }

    struct Paid {
        LeanSettlement.Voucher v;
        bytes sig;
        LeanSettlement.Line line;
        bytes32[] proof;
    }

    uint256 nextIndex;
    mapping(bytes32 => uint256) cum;
    mapping(bytes32 => uint64) linesOf;
    mapping(bytes32 => uint64) passedOf;

    /// `who` (through `pk`'s key) pays one line of `amount` on `entryId`, passed or not, naming `bounty`.
    function _pay(address who, uint256 pk, bytes32 entryId, uint256 amount, bool passed, uint256 bounty)
        internal
        returns (Paid memory x)
    {
        address[] memory holders = new address[](0);
        x.line = LeanSettlement.Line(nextIndex++, entryId, amount, passed, holders, bounty);
        bytes32[] memory leaves = new bytes32[](1);
        leaves[0] = s.lineLeaf(_asCoin(x.line));
        // A running voucher: its total and counts cover every line of the stream so far (R3.13).
        bytes32 k = keccak256(abi.encode(who, pk, s.epoch()));
        cum[k] += amount;
        linesOf[k] += 1;
        if (passed) passedOf[k] += 1;
        x.v = LeanSettlement.Voucher(who, vm.addr(pk), s.epoch(), cum[k], linesOf[k], passedOf[k], Merkle.root(leaves));
        (uint8 sv, bytes32 r, bytes32 ss) = vm.sign(pk, s.voucherDigest(_asCoinV(x.v)));
        x.sig = abi.encodePacked(r, ss, sv);
        x.proof = Merkle.proof(leaves, 0);
    }

    function _claim(Paid memory x) internal {
        CoinSettlement.Voucher[] memory vs = new CoinSettlement.Voucher[](1);
        vs[0] = _asCoinV(x.v);
        bytes[] memory sigs = new bytes[](1);
        sigs[0] = x.sig;
        CoinSettlement.Line[] memory ls = new CoinSettlement.Line[](1);
        ls[0] = _asCoin(x.line);
        bytes32[][] memory ps = new bytes32[][](1);
        ps[0] = x.proof;
        vm.prank(submitter);
        s.claimBatch(vs, sigs, ls, ps);
    }

    function _asCoin(LeanSettlement.Line memory l) internal pure returns (CoinSettlement.Line memory) {
        return CoinSettlement.Line(l.index, l.entryId, l.amount, l.passed, l.holders, l.bounty);
    }

    function _asCoinV(LeanSettlement.Voucher memory v) internal pure returns (CoinSettlement.Voucher memory) {
        return CoinSettlement.Voucher(v.payer, v.agent, v.epoch, v.cumulative, v.lines, v.passedLines, v.receiptsRoot);
    }

    function _unb(address who, uint256 amount) internal {
        unb.faucet(who, amount);
        vm.startPrank(who);
        unb.approve(address(rc), type(uint256).max);
        unb.approve(address(cb), type(uint256).max);
        vm.stopPrank();
    }

    function _launch(bytes32 entryId, uint256 unbIn) internal returns (address coin, uint256 got) {
        _unb(contributor, unbIn);
        _supplyAtLaunch = unb.totalSupply();
        vm.prank(contributor);
        (coin, got) = rc.launch(entryId, unbIn, 0, FAR, contributor);
    }

    uint256 _supplyAtLaunch;

    /// UNB burned since the supply was `before`: burned outright, or sent to the burn address.
    function _burned(uint256 before) internal view returns (uint256) {
        return before - unb.totalSupply() + unb.balanceOf(BURN);
    }

    function _stake(address who, address coin, uint256 amount) internal {
        vm.startPrank(who);
        IERC20(coin).approve(address(cs), amount);
        cs.stake(coin, amount);
        vm.stopPrank();
    }

    function _vested(address who) internal view returns (uint256) {
        return s.vestingOf(who) + s.vestedOf(who);
    }

    // ─────────────────────────────────────────── launch and the curve

    function test_launch_onlyTheListerOrABountyLaunches_atTheCoinsPredictedAddress() public {
        _unb(buyer, 1_000 ether);
        vm.prank(buyer);
        vm.expectRevert(RouteCoins.NotLauncher.selector);
        rc.launch(ENTRY_A, 1_000 ether, 0, FAR, buyer);

        address predicted = rc.predict(ENTRY_A);
        (address coin, uint256 got) = _launch(ENTRY_A, 1_000 ether);
        assertEq(coin, predicted, "CREATE2(coins, salt = entry)");
        assertEq(rc.coinOf(ENTRY_A), coin);
        assertEq(RouteCoin(coin).totalSupply(), CoinMath.SUPPLY);
        assertEq(RouteCoin(coin).entryId(), ENTRY_A);
        assertEq(IERC20(coin).balanceOf(contributor), got);
        // The launching buy pays the trade fee and no snipe tax.
        assertEq(unb.balanceOf(platform), 10 ether);
        assertEq(unb.balanceOf(BURN), 0);
        assertEq(unb.totalSupply(), _supplyAtLaunch, "nothing burned");

        _unb(contributor, 1 ether);
        vm.prank(contributor);
        vm.expectRevert(RouteCoins.AlreadyLaunched.selector);
        rc.launch(ENTRY_A, 1 ether, 0, FAR, contributor);
    }

    function test_curve_snipeTaxFallsToZeroOverFiveMinutes_andTradesNameADeadline() public {
        (address coin,) = _launch(ENTRY_A, 100 ether);
        _unb(buyer, 3_000 ether);
        assertEq(rc.snipeTaxBps(coin), 5000);
        uint256 supply = unb.totalSupply();
        vm.prank(buyer);
        rc.buy(coin, 1_000 ether, 0, FAR, buyer);
        assertApproxEqAbs(_burned(supply), 500 ether, 1, "a 50% snipe tax at launch, burned, on top of the 1% fee");

        vm.warp(vm.getBlockTimestamp() + 150);
        assertEq(rc.snipeTaxBps(coin), 2500);
        vm.warp(vm.getBlockTimestamp() + 150);
        assertEq(rc.snipeTaxBps(coin), 0);
        supply = unb.totalSupply();
        vm.prank(buyer);
        rc.buy(coin, 1_000 ether, 0, FAR, buyer);
        assertEq(_burned(supply), 0, "no tax after the window");

        vm.prank(buyer);
        vm.expectRevert(RouteCoins.PastDeadline.selector);
        rc.buy(coin, 1 ether, 0, uint64(vm.getBlockTimestamp() - 1), buyer);
    }

    function test_curve_aSaleIsPaidOnlyFromRealReserve_andRoundTripsLose() public {
        (address coin,) = _launch(ENTRY_A, 100 ether);
        vm.warp(vm.getBlockTimestamp() + 10 minutes);
        _unb(buyer, 1_000 ether);
        vm.prank(buyer);
        uint256 got = rc.buy(coin, 1_000 ether, 0, FAR, buyer);
        vm.startPrank(buyer);
        IERC20(coin).approve(address(rc), got);
        uint256 back = rc.sell(coin, got, 0, FAR, buyer);
        vm.stopPrank();
        assertLt(back, 1_000 ether);
        (,,, uint256 unbReserve,) = rc.curve(coin);
        assertGe(unbReserve, 0);
        assertGe(unb.balanceOf(address(rc)), unbReserve, "the curve holds what it owes");
    }

    // ─────────────────────────────────────────── the split, checks and staking (R6.8, R6.9)

    function test_split_withNoCheckedStake_theListerTakesItsCutAndTheRest_platformTakesTen() public {
        _launch(ENTRY_A, 100 ether);
        uint256 before = usdc.balanceOf(platform);
        _claim(_pay(payer, agentPk, ENTRY_A, 10e6, true, 0));
        // c(p) = 55% of 10 USDC = 5.5; μ = 10% of it to the platform, on top of its 5% platform share.
        assertEq(usdc.balanceOf(platform) - before, 0.5e6 + 0.55e6);
        assertEq(_vested(contributor), 5.5e6 - 0.55e6, "lister cut plus the stakers' part nobody staked for");
    }

    function test_split_checkedStakersEarnTheRest_andAnUncheckedHolderEarnsNothing() public {
        (address coin, uint256 got) = _launch(ENTRY_A, 1_000 ether);
        _stake(contributor, coin, got);
        // Not checked yet: the contributor's own launch is no check. The whole rest goes to it as the lister.
        _claim(_pay(payer, agentPk, ENTRY_A, 10e6, true, 0));
        assertEq(cs.earned(coin, contributor)[0], 0);
        assertEq(cs.earningStaked(coin), got, "another identity's passed line checked it for the contributor");

        _claim(_pay(payer, agentPk, ENTRY_A, 10e6, true, 0));
        // rest = 5.5 − 35% − 10% = 55% of 5.5 USDC.
        assertApproxEqAbs(cs.earned(coin, contributor)[0], 3.025e6, 1);

        // A buyer who stakes without checking earns nothing.
        vm.warp(vm.getBlockTimestamp() + 10 minutes);
        _unb(buyer, 1_000 ether);
        vm.prank(buyer);
        uint256 b = rc.buy(coin, 1_000 ether, 0, FAR, buyer);
        _stake(buyer, coin, b);
        _claim(_pay(payer, agentPk, ENTRY_A, 10e6, true, 0));
        assertEq(cs.earned(coin, buyer)[0], 0);

        uint256 owed = cs.earned(coin, contributor)[0];
        vm.prank(contributor);
        cs.claim(coin);
        assertEq(usdc.balanceOf(contributor), owed);
    }

    function test_unstaking_earnsNothing_andWaitsADay() public {
        (address coin, uint256 got) = _launch(ENTRY_A, 1_000 ether);
        _stake(contributor, coin, got);
        _claim(_pay(payer, agentPk, ENTRY_A, 10e6, true, 0)); // checks it
        vm.prank(contributor);
        cs.requestUnstake(coin, got);
        assertEq(cs.earningStaked(coin), 0);
        _claim(_pay(payer, agentPk, ENTRY_A, 10e6, true, 0));
        assertEq(cs.earned(coin, contributor)[0], 0);
        vm.prank(contributor);
        vm.expectRevert(CoinStakes.TooEarly.selector);
        cs.withdraw(coin);
        vm.warp(vm.getBlockTimestamp() + 1 days);
        vm.prank(contributor);
        cs.withdraw(coin);
        assertEq(IERC20(coin).balanceOf(contributor), got);
    }

    // ─────────────────────────────────────────── security (R8.1 to R8.3)

    function test_security_countsAgedCheckedStake_andDropsAVerifierWhoseLatestCallFailed() public {
        (address coin, uint256 got) = _launch(ENTRY_A, 1_000 ether);
        _stake(contributor, coin, got);
        _claim(_pay(payer, agentPk, ENTRY_A, 10e6, true, 0));
        (uint256 sec,,) = cs.security(ENTRY_A);
        assertEq(sec, 0, "not aged");
        vm.warp(vm.getBlockTimestamp() + 72 hours);
        uint256 valued;
        (sec,, valued) = cs.security(ENTRY_A);
        assertGt(sec, 0);
        assertApproxEqAbs(sec, valued, 1e9, "one unrecorded identity: pooled, counted as one");

        // The payer stakes too, then its latest call on the entry fails: its stake stops counting.
        vm.warp(vm.getBlockTimestamp() + 1);
        _unb(payer, 1_000 ether);
        vm.prank(payer);
        uint256 b = rc.buy(coin, 1_000 ether, 0, FAR, payer);
        _stake(payer, coin, b);
        vm.warp(vm.getBlockTimestamp() + 72 hours);
        (uint256 both,,) = cs.security(ENTRY_A);
        assertGt(both, sec);
        Paid memory f = _pay(payer, agentPk, ENTRY_A, 10e6, false, 0);
        cs.noteFailed(_vouch(f.v), f.sig, _line(f.line), f.proof);
        (, bool latest,,) = cs.standing(ENTRY_A, payer);
        assertFalse(latest);
        (uint256 after_,,) = cs.security(ENTRY_A);
        assertLt(after_, both);
        // A later passed call brings it back.
        _claim(_pay(payer, agentPk, ENTRY_A, 10e6, true, 0));
        (uint256 back,,) = cs.security(ENTRY_A);
        assertEq(back, both);
    }

    function test_security_aCheckLapsesAfterTheWindow_untilAPaidRecheckPasses() public {
        (address coin,) = _launch(ENTRY_A, 1_000 ether);
        _unb(payer, 1_000 ether);
        vm.prank(payer);
        uint256 b = rc.buy(coin, 1_000 ether, 0, FAR, payer);
        _stake(payer, coin, b);
        _claim(_pay(payer, agentPk, ENTRY_A, 10e6, true, 0));
        uint64 checkedAt = s.epoch();
        assertEq(cs.checkedUntil(ENTRY_A, payer), checkedAt + cs.CHECK_EPOCHS());
        assertEq(cs.checkedUntil(ENTRY_A, buyer), 0, "never checked");
        vm.warp(vm.getBlockTimestamp() + 72 hours);
        (uint256 sec,,) = cs.security(ENTRY_A);
        assertGt(sec, 0, "aged and freshly checked");

        // No passed call for the window: the payer's check lapses, though its latest call never failed.
        while (s.epoch() < checkedAt + cs.CHECK_EPOCHS()) vm.warp(vm.getBlockTimestamp() + 1 days);
        (, bool latest,,) = cs.standing(ENTRY_A, payer);
        assertTrue(latest);
        (uint256 lapsed,,) = cs.security(ENTRY_A);
        assertEq(lapsed, 0, "a lapsed check counts for nothing");
        assertEq(cs.earningStaked(coin), b, "it still earns: earning needs a check once (R6.8)");

        // A paid re-check that passes renews it.
        _claim(_pay(payer, agentPk, ENTRY_A, 10e6, true, 0));
        assertEq(cs.checkedUntil(ENTRY_A, payer), s.epoch() + cs.CHECK_EPOCHS());
        (uint256 back,,) = cs.security(ENTRY_A);
        assertGt(back, 0);
    }

    function test_record_tenChecksOnThreeRoutesMakeAnIdentity() public {
        (bool counts) = _counts(payer);
        assertFalse(counts);
        for (uint256 i; i < 10; ++i) {
            _claim(_pay(payer, agentPk, i % 2 == 0 ? ENTRY_A : ENTRY_B, 1e6, true, 0));
        }
        (uint256 checks, uint256 routes,) = cs.record(payer);
        assertEq(checks, 10);
        assertEq(routes, 2, "two routes is not enough");
        assertFalse(_counts(payer));
    }

    function _counts(address w) internal view returns (bool c) {
        (,, c) = cs.record(w);
    }

    function _vouch(LeanSettlement.Voucher memory v) internal pure returns (IVouchers.Voucher memory) {
        return IVouchers.Voucher(v.payer, v.agent, v.epoch, v.cumulative, v.lines, v.passedLines, v.receiptsRoot);
    }

    function _line(LeanSettlement.Line memory l) internal pure returns (IVouchers.Line memory) {
        return IVouchers.Line(l.index, l.entryId, l.amount, l.passed, l.holders, l.bounty);
    }

    // ─────────────────────────────────────────── graduation (R6.5)

    function test_graduation_seedsALockedFullRangePoolAtTheCurvesLastPrice_andFeesGoToStakers() public {
        (address coin, uint256 got) = _launch(ENTRY_A, 1_000 ether);
        _stake(contributor, coin, got);
        _claim(_pay(payer, agentPk, ENTRY_A, 10e6, true, 0));
        vm.warp(vm.getBlockTimestamp() + 10 minutes);
        uint256 need = CoinMath.graduationReserve(rc.VIRTUAL_UNB()) * 2;
        _unb(buyer, need);
        uint256 lastCurvePrice;
        vm.prank(buyer);
        rc.buy(coin, need, 0, FAR, buyer);
        assertEq(uint256(rc.stateOf(coin)), uint256(RouteCoins.State.Graduated), "graduated on the filling buy");
        lastCurvePrice = rc.price(coin);
        assertTrue(cp.seeded(coin));
        assertApproxEqRel(cp.priceOf(coin), lastCurvePrice, 1e15, "pool opens at the curve's last price");
        assertEq(unb.balanceOf(address(rc)), 0, "the curve keeps nothing");

        // Nobody else can open the coin's pool.
        PoolKeyHolder memory k;
        k.key = cp.keyOf(coin);
        vm.expectRevert();
        manager.initialize(k.key, 79228162514264337593543950336);

        // Swaps through the pool pay fees, collected to the staked, checked holders.
        _unb(buyer, 100_000 ether);
        vm.startPrank(buyer);
        unb.approve(address(cp), type(uint256).max);
        uint256 out = cp.swap(coin, true, 100_000 ether, 0, FAR, buyer);
        vm.stopPrank();
        assertGt(out, 0);
        assertGt(cp.priceOf(coin), lastCurvePrice, "a buy lifts the pool's price");
        assertEq(rc.price(coin), cp.priceOf(coin), "and the swap's price is recorded for the time-weighted price");
        cp.collect(coin);
        assertGt(cs.earned(coin, contributor)[1], 0, "UNB fees to the staker");
    }

    // ─────────────────────────────────────────── refunds (R6.7a)

    function test_expiry_stopsTrading_andRefundsHoldersProRata() public {
        (address coin, uint256 got) = _launch(ENTRY_A, 1_000 ether);
        vm.warp(vm.getBlockTimestamp() + 10 minutes);
        _unb(buyer, 1_000 ether);
        vm.prank(buyer);
        uint256 b = rc.buy(coin, 1_000 ether, 0, FAR, buyer);
        vm.warp(vm.getBlockTimestamp() + 30 days);
        vm.prank(buyer);
        vm.expectRevert(abi.encodeWithSelector(RouteCoins.WrongState.selector, RouteCoins.State.Expired));
        rc.buy(coin, 1 ether, 0, FAR, buyer);
        rc.expire(coin);
        (,,, uint256 reserve,) = rc.curve(coin);
        vm.startPrank(buyer);
        IERC20(coin).approve(address(rc), b);
        uint256 r1 = rc.redeem(coin, b);
        vm.stopPrank();
        vm.startPrank(contributor);
        IERC20(coin).approve(address(rc), got);
        uint256 r2 = rc.redeem(coin, got);
        vm.stopPrank();
        assertApproxEqAbs(r1 + r2, reserve, 1, "everything the curve held goes back");
        assertApproxEqRel(r1 * got, r2 * b, 1e12, "pro rata");
    }

    // ─────────────────────────────────────────── bounties (R6.3)

    function test_bounty_thePostersPassedCallApproves_andExecutionLaunchesAndStakesHalfEach() public {
        (, bytes32 domainHash,,) = s.entry(ENTRY_A);
        _unb(poster, 2_000 ether);
        vm.prank(poster);
        uint256 id = cb.post(domainHash, 2_000 ether, uint64(vm.getBlockTimestamp() + 7 days));
        _depositPoster();
        // Another payer naming it approves nothing.
        _claim(_pay(payer, agentPk, ENTRY_A, 1e6, true, id + 1));
        assertEq(cb.bountyOf(id).approved, bytes32(0));
        // The poster's own passed call does.
        _claim(_pay(poster, 0xD00D, ENTRY_A, 1e6, true, id + 1));
        assertEq(cb.bountyOf(id).approved, ENTRY_A);

        vm.prank(buyer);
        vm.expectRevert(CoinBounties.NotYours.selector);
        cb.execute(id, 0);
        vm.prank(poster);
        (address coin, uint256 bought) = cb.execute(id, 0);
        assertEq(coin, rc.coinOf(ENTRY_A));
        (uint256 l,,,) = cs.position(coin, contributor);
        (uint256 p,,,) = cs.position(coin, poster);
        assertEq(l, bought / 2);
        assertEq(p, bought - bought / 2);
        (bool lc,,,) = cs.standing(ENTRY_A, contributor);
        (bool pc,,,) = cs.standing(ENTRY_A, poster);
        assertTrue(lc && pc, "both counted as checked");
        assertEq(cs.earningStaked(coin), bought);
    }

    function _depositPoster() internal {
        usdc.faucet(poster, 100e6);
        vm.startPrank(poster);
        usdc.approve(address(s), type(uint256).max);
        s.deposit(100e6);
        s.authorizeAgent(vm.addr(0xD00D), 100e6, 0);
        vm.stopPrank();
    }

    function test_bounty_unapprovedByItsDeadlineGoesBack() public {
        _unb(poster, 500 ether);
        (, bytes32 domainHash,,) = s.entry(ENTRY_A);
        vm.prank(poster);
        uint256 id = cb.post(domainHash, 500 ether, uint64(vm.getBlockTimestamp() + 1 days));
        vm.expectRevert(CoinBounties.TooEarly.selector);
        cb.refund(id);
        vm.warp(vm.getBlockTimestamp() + 1 days + 1);
        cb.refund(id);
        assertEq(unb.balanceOf(poster), 500 ether);
    }

    // ─────────────────────────────────────────── attacks

    function test_attack_nobodyOpensACoinsPoolBeforeGraduation() public {
        (address coin,) = _launch(ENTRY_A, 100 ether);
        PoolKeyHolder memory k;
        k.key = cp.keyOf(coin);
        vm.expectRevert();
        manager.initialize(k.key, 79228162514264337593543950336);
    }

    function test_attack_onlySettlementWritesChecksAndOutcomes_andAForgedFailureIsRefused() public {
        vm.expectRevert(CoinStakes.NotSettlement.selector);
        cs.line(ENTRY_A, ENTRY_A, payer, contributor, 1, 1, true, true);
        vm.expectRevert(CoinStakes.NotSettlement.selector);
        cs.take(ENTRY_A, 1e6);
        Paid memory f = _pay(payer, agentPk, ENTRY_A, 1e6, false, 0);
        (uint8 sv, bytes32 r, bytes32 ss) = vm.sign(0xBAD, s.voucherDigest(_asCoinV(f.v)));
        vm.expectRevert(CoinStakes.BadSignature.selector);
        cs.noteFailed(_vouch(f.v), abi.encodePacked(r, ss, sv), _line(f.line), f.proof);
        f.line.passed = true;
        vm.expectRevert(CoinStakes.NotFailed.selector);
        cs.noteFailed(_vouch(f.v), f.sig, _line(f.line), f.proof);
    }

    function test_attack_freshWalletsSplittingStakeCountAsOne() public {
        (address coin,) = _launch(ENTRY_A, 100 ether);
        vm.warp(vm.getBlockTimestamp() + 10 minutes);
        // Ten fresh wallets each buy, check the entry with one paid call and stake: none has a record of checks across
        // routes, so their stake is pooled and counts as one identity's.
        uint256 total;
        for (uint256 i; i < 10; ++i) {
            address w = makeAddr(string.concat("sybil", vm.toString(i)));
            uint256 pk = 0x5000 + i;
            usdc.faucet(w, 10e6);
            vm.startPrank(w);
            usdc.approve(address(s), type(uint256).max);
            s.deposit(10e6);
            s.authorizeAgent(vm.addr(pk), 10e6, 0);
            vm.stopPrank();
            _claim(_pay(w, pk, ENTRY_A, 1e6, true, 0));
            _unb(w, 100 ether);
            vm.prank(w);
            uint256 b = rc.buy(coin, 100 ether, 0, FAR, w);
            _stake(w, coin, b);
            total += b;
        }
        vm.warp(vm.getBlockTimestamp() + 72 hours);
        (uint256 sec, uint256 counted, uint256 pooled) = cs.security(ENTRY_A);
        assertEq(counted, 0);
        assertApproxEqRel(sec, pooled, 1e9, "one pooled identity scores its stake, not ten times it");
    }

    function testFuzz_curve_staysSolventWhateverIsBoughtAndSold(uint96 a, uint96 b) public {
        (address coin,) = _launch(ENTRY_A, 100 ether);
        vm.warp(vm.getBlockTimestamp() + 10 minutes);
        uint256 x = bound(uint256(a), 1 ether, 50_000_000 ether);
        uint256 y = bound(uint256(b), 1 ether, 50_000_000 ether);
        _unb(buyer, x);
        _unb(payer2, y);
        vm.prank(buyer);
        uint256 got = rc.buy(coin, x, 0, FAR, buyer);
        if (rc.stateOf(coin) != RouteCoins.State.Trading) return;
        vm.prank(payer2);
        rc.buy(coin, y, 0, FAR, payer2);
        if (rc.stateOf(coin) != RouteCoins.State.Trading) return;
        vm.startPrank(buyer);
        IERC20(coin).approve(address(rc), got);
        uint256 back = rc.sell(coin, got, 0, FAR, buyer);
        vm.stopPrank();
        (,,, uint256 reserve,) = rc.curve(coin);
        assertGe(unb.balanceOf(address(rc)), reserve, "solvent");
        assertGt(back, 0);
    }

    function test_graduation_theFillingBuyRefusesTooLittleGas_soEstimatesCoverGraduation() public {
        (address coin,) = _launch(ENTRY_A, 1_000 ether);
        vm.warp(vm.getBlockTimestamp() + 10 minutes);
        uint256 need = CoinMath.graduationReserve(rc.VIRTUAL_UNB()) * 2;
        _unb(buyer, need);
        vm.prank(buyer);
        vm.expectRevert(RouteCoins.LowGas.selector);
        rc.buy{gas: 1_000_000}(coin, need, 0, FAR, buyer);
        vm.prank(buyer);
        rc.buy(coin, need, 0, FAR, buyer);
        assertEq(uint256(rc.stateOf(coin)), uint256(RouteCoins.State.Graduated));
    }
}
