// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test, Vm} from "forge-std/Test.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {V4UnbPool, V4PoolKey, IV4PoolManager} from "../../src/lean/V4UnbPool.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {IIdentityRegistry, Listings} from "../../src/lean/Listings.sol";
import {booksFor} from "../utils/Stakes.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {Merkle} from "../utils/Merkle.sol";
import {TestZone} from "./fixtures/TestZone.sol";

/// v4's `ModifyLiquidityParams`.
struct ModifyLiquidityParams {
    int24 tickLower;
    int24 tickUpper;
    int256 liquidityDelta;
    bytes32 salt;
}

interface IV4Liquidity {
    function modifyLiquidity(V4PoolKey memory key, ModifyLiquidityParams memory params, bytes calldata hookData)
        external
        returns (int256 callerDelta, int256 feesAccrued);
}

/// Adds a position to the forked pool, so a test can put initialized ticks in a buy's way.
contract Provider {
    IV4PoolManager immutable manager;

    constructor(IV4PoolManager m) {
        manager = m;
    }

    function add(V4PoolKey memory key, int24 lower, int24 upper, int256 liquidity) external {
        manager.unlock(abi.encode(key, lower, upper, liquidity));
    }

    function unlockCallback(bytes calldata data) external returns (bytes memory) {
        (V4PoolKey memory key, int24 lower, int24 upper, int256 liquidity) =
            abi.decode(data, (V4PoolKey, int24, int24, int256));
        (int256 d,) = IV4Liquidity(address(manager)).modifyLiquidity(
            key, ModifyLiquidityParams(lower, upper, liquidity, 0), ""
        );
        _pay(key.currency0, int128(d >> 128));
        _pay(key.currency1, int128(d));
        return "";
    }

    function _pay(address c, int128 owed) private {
        if (owed >= 0) return;
        manager.sync(c);
        IERC20(c).transfer(address(manager), uint256(int256(-owed)));
        manager.settle();
    }
}

/// The v4 pool behind UNB on a fork of the network it trades on. Every address comes from the environment, and the
/// suite skips when it isn't set:
///
///   UNBROWSE_ARC_MAINNET_RPC            the RPC to fork
///   UNBROWSE_ARC_MAINNET_UNB            UNB
///   UNBROWSE_ARC_MAINNET_V4_MANAGER     the v4 PoolManager
///   UNBROWSE_ARC_MAINNET_V4_HOOK        the pool key's hook
///   UNBROWSE_ARC_MAINNET_V4_FEE         the pool key's fee (0x800000 for a dynamic fee)
///   UNBROWSE_ARC_MAINNET_V4_TICK_SPACING the pool key's tick spacing
///   UNBROWSE_ARC_MAINNET_V4_BUY_FEE_BPS the hook's share of a buy's USDC, in basis points
///   UNBROWSE_ARC_MAINNET_V4_LP_FEE      the LP fee a buy swaps at, in pips
///   UNBROWSE_ARC_MAINNET_FORK_BLOCK     optional: the block to fork at
///
/// Arc's USDC moves the native balance through a precompile Foundry's EVM doesn't have, so the fork carries a
/// 6-decimal test USDC at its address, holding what the real one held for the manager.
abstract contract V4Fork is Test {
    address constant ARC_USDC = 0x3600000000000000000000000000000000000000;

    IV4PoolManager manager;
    V4PoolKey key;
    IERC20 usdc = IERC20(ARC_USDC);
    IERC20 unb;
    V4UnbPool adapter;
    uint256 buyFeeBps;
    uint24 lpFee;
    address payer = makeAddr("payer");

    function setUp() public virtual {
        string memory rpc = vm.envOr("UNBROWSE_ARC_MAINNET_RPC", string(""));
        address unb_ = vm.envOr("UNBROWSE_ARC_MAINNET_UNB", address(0));
        address manager_ = vm.envOr("UNBROWSE_ARC_MAINNET_V4_MANAGER", address(0));
        address hook = vm.envOr("UNBROWSE_ARC_MAINNET_V4_HOOK", address(0));
        uint256 fee = vm.envOr("UNBROWSE_ARC_MAINNET_V4_FEE", type(uint256).max);
        int256 spacing = vm.envOr("UNBROWSE_ARC_MAINNET_V4_TICK_SPACING", int256(0));
        buyFeeBps = vm.envOr("UNBROWSE_ARC_MAINNET_V4_BUY_FEE_BPS", type(uint256).max);
        uint256 lp = vm.envOr("UNBROWSE_ARC_MAINNET_V4_LP_FEE", type(uint256).max);
        if (
            bytes(rpc).length == 0 || unb_ == address(0) || manager_ == address(0) || fee == type(uint256).max
                || spacing == 0 || buyFeeBps == type(uint256).max || lp == type(uint256).max
        ) {
            vm.skip(true);
            return;
        }
        uint256 at = vm.envOr("UNBROWSE_ARC_MAINNET_FORK_BLOCK", uint256(0));
        if (at == 0) vm.createSelectFork(rpc);
        else vm.createSelectFork(rpc, at);
        manager = IV4PoolManager(manager_);
        unb = IERC20(unb_);
        lpFee = uint24(lp);
        (address c0, address c1) = unb_ < ARC_USDC ? (unb_, ARC_USDC) : (ARC_USDC, unb_);
        key = V4PoolKey(c0, c1, uint24(fee), int24(spacing), hook);

        uint256 held = usdc.balanceOf(manager_);
        vm.etch(ARC_USDC, address(new USDC(6)).code);
        deal(ARC_USDC, manager_, held);

        adapter = new V4UnbPool(manager, key, ARC_USDC, buyFeeBps, lpFee);
        deal(ARC_USDC, payer, 1e15);
        vm.prank(payer);
        usdc.approve(address(adapter), type(uint256).max);
    }

    /// Buys with `usdcIn` from the payer, and returns what it got and what the payer and the manager's USDC moved by.
    function _buy(uint256 usdcIn, uint256 minOut) internal returns (uint256 got, uint256 paid, uint256 kept) {
        uint256 u0 = usdc.balanceOf(payer);
        uint256 m0 = usdc.balanceOf(address(manager));
        uint256 b0 = unb.balanceOf(payer);
        vm.prank(payer);
        uint256 out = adapter.swapUsdcForUnb(usdcIn, minOut, payer);
        got = unb.balanceOf(payer) - b0;
        assertEq(out, got, "the swap returns what it paid");
        paid = u0 - usdc.balanceOf(payer);
        kept = usdc.balanceOf(address(manager)) - m0;
    }

    function _cut(uint256 usdcIn) internal view returns (uint256) {
        return (usdcIn * buyFeeBps + 9_999) / 10_000;
    }
}

contract V4UnbPoolForkTest is V4Fork {
    function test_thePoolIsTheOneNamed() public view {
        assertEq(adapter.usdc(), ARC_USDC);
        assertEq(adapter.unb(), address(unb));
        assertEq(adapter.poolId(), keccak256(abi.encode(key)));
        assertGt(adapter.reserveUsdc(), 0, "an initialized pool with liquidity at its price");
    }

    function _sizes() internal pure returns (uint256[12] memory) {
        return [uint256(19), 21, 999, 1e6, 1_234_567, 10e6, 33_333_333, 100e6, 500e6, 1_000e6, 5_000e6, 25_000e6];
    }

    /// The quote is what the swap pays, to the unit, from dust to more USDC than the pool holds; the payer gives
    /// exactly what it named, and the pool keeps it less the hook's share, rounded up.
    function test_quotesAreWhatTheSwapPays() public {
        uint256[12] memory sizes = _sizes();
        for (uint256 i; i < sizes.length; ++i) {
            uint256 id = vm.snapshotState();
            uint256 q = adapter.quoteUnbOut(sizes[i]);
            assertGt(q, 0);
            (uint256 got, uint256 paid, uint256 kept) = _buy(sizes[i], q);
            assertEq(got, q, "the quote is the swap's result");
            assertEq(paid, sizes[i], "exactly usdcIn is pulled");
            assertEq(kept, sizes[i] - _cut(sizes[i]), "the hook takes its share of the USDC in, rounded up");
            vm.revertToState(id);
        }
    }

    /// One buy after another moves the price, and each quote follows it.
    function test_quotesFollowThePrice() public {
        for (uint256 i; i < 6; ++i) {
            uint256 q = adapter.quoteUnbOut(700e6);
            (uint256 got,, uint256 kept) = _buy(700e6, q);
            assertEq(got, q);
            assertEq(kept, 700e6 - _cut(700e6), "the hook's share is the same however far the block moved the price");
        }
        vm.roll(block.number + 1);
        uint256 q2 = adapter.quoteUnbOut(700e6);
        (uint256 got2,,) = _buy(700e6, q2);
        assertEq(got2, q2, "a later block charges the same");
    }

    function testFuzz_quoteIsTheSwap(uint256 usdcIn) public {
        usdcIn = bound(usdcIn, 21, 50_000e6);
        uint256 q = adapter.quoteUnbOut(usdcIn);
        (uint256 got, uint256 paid, uint256 kept) = _buy(usdcIn, q);
        assertEq(got, q);
        assertEq(paid, usdcIn);
        assertEq(kept, usdcIn - _cut(usdcIn));
    }

    /// Initialized ticks in the way: a narrow position just above the price and another past it, so a buy crosses
    /// four ticks, each changing the liquidity it swaps against.
    function test_quotesHoldAcrossTicks() public {
        int24 s = key.tickSpacing;
        (, int24 tick) = _price();
        int24 base = (tick / s) * s;
        Provider p = new Provider(manager);
        deal(ARC_USDC, address(p), 1e15);
        deal(address(unb), address(p), 1e27);
        p.add(key, base + s, base + 3 * s, 3e18);
        p.add(key, base + 5 * s, base + 9 * s, 1e18);
        uint256 l0 = _liquidity();
        uint256[4] memory sizes = [uint256(50e6), 300e6, 2_000e6, 10_000e6];
        for (uint256 i; i < sizes.length; ++i) {
            uint256 id = vm.snapshotState();
            uint256 q = adapter.quoteUnbOut(sizes[i]);
            (uint256 got,,) = _buy(sizes[i], q);
            assertEq(got, q, "across initialized ticks");
            vm.revertToState(id);
            uint256 u = adapter.quoteUsdcIn(q);
            assertLe(u, sizes[i]);
            assertGe(adapter.quoteUnbOut(u), q);
            assertLt(adapter.quoteUnbOut(u - 1), q, "the least USDC that buys it");
        }
        (, int24 after_) = _price();
        assertEq(_liquidity(), l0, "the snapshot put the price back");
        assertEq(after_, tick);
        uint256 id2 = vm.snapshotState();
        _buy(10_000e6, 0);
        (, int24 moved) = _price();
        assertGt(moved, base + 9 * s, "the largest buy ran past both positions");
        vm.revertToState(id2);
    }

    /// The least USDC that buys a given UNB: at that, the swap pays at least that much; a unit less, it doesn't.
    function test_quoteUsdcInIsTheLeastThatBuysIt() public {
        uint256[6] memory outs = [uint256(1), 1e15, 3.3e18, 1e21, 7.77e22, 5e24];
        for (uint256 i; i < outs.length; ++i) {
            uint256 u = adapter.quoteUsdcIn(outs[i]);
            assertLt(u, type(uint256).max);
            assertGe(adapter.quoteUnbOut(u), outs[i]);
            if (u > 1) assertLt(adapter.quoteUnbOut(u - 1), outs[i]);
            uint256 id = vm.snapshotState();
            (uint256 got,,) = _buy(u, outs[i]);
            assertGe(got, outs[i]);
            vm.revertToState(id);
        }
    }

    function test_quoteUsdcInIsMaxWhenThePoolCantPay() public view {
        assertEq(adapter.quoteUsdcIn(unb.balanceOf(address(manager)) * 2), type(uint256).max);
        assertEq(adapter.quoteUsdcIn(0), 0);
    }

    function test_dustBuysNothing() public view {
        assertEq(adapter.quoteUnbOut(0), 0);
        assertEq(adapter.quoteUnbOut(1), 0, "the hook's share rounds up to all of it");
    }

    function test_aSwapUnderItsMinimumReverts() public {
        uint256 q = adapter.quoteUnbOut(10e6);
        vm.prank(payer);
        vm.expectRevert(V4UnbPool.BelowMinimum.selector);
        adapter.swapUsdcForUnb(10e6, q + 1, payer);
    }

    function test_onlyTheManagerCallsBack() public {
        vm.expectRevert(V4UnbPool.NotManager.selector);
        adapter.unlockCallback(abi.encode(payer, uint256(1e6), address(this)));
    }

    function test_theAdapterHoldsNothing() public {
        _buy(123e6, 0);
        assertEq(usdc.balanceOf(address(adapter)), 0);
        assertEq(unb.balanceOf(address(adapter)), 0);
    }

    function test_reserveIsThePoolsDepthInUsdc() public {
        uint256 r = adapter.reserveUsdc();
        // Buying half a percent of the depth moves the price about one percent, as on a constant-product pool.
        (uint160 p0,) = _price();
        _buy(r / 200 * 10_000 / (10_000 - buyFeeBps), 0);
        (uint160 p1,) = _price();
        uint256 moved = uint256(p1) * 1e6 / p0; // √P grows by the share bought
        assertApproxEqAbs(moved, 1_005_000, 50);
    }

    function test_swapGas() public {
        vm.prank(payer);
        uint256 g = gasleft();
        adapter.swapUsdcForUnb(10e6, 0, payer);
        emit log_named_uint("swap gas", g - gasleft());
        g = gasleft();
        adapter.quoteUnbOut(10e6);
        emit log_named_uint("quoteUnbOut gas", g - gasleft());
        g = gasleft();
        adapter.quoteUsdcIn(1e21);
        emit log_named_uint("quoteUsdcIn gas", g - gasleft());
    }

    function _price() internal view returns (uint160 sqrtP, int24 tick) {
        bytes32 slot = keccak256(abi.encode(adapter.poolId(), uint256(6)));
        bytes32 d = manager.extsload(slot);
        sqrtP = uint160(uint256(d));
        tick = int24(int256(uint256(d) >> 160));
    }

    function _liquidity() internal view returns (uint256) {
        bytes32 slot = keccak256(abi.encode(adapter.poolId(), uint256(6)));
        return uint128(uint256(manager.extsload(bytes32(uint256(slot) + 3))));
    }
}

/// A Settlement built on the adapter, on the fork: a claim's withheld half buys UNB through the real pool, staked on
/// the claim's route, and the burn batch buys and burns through it, each swap at its quote.
contract SettlementOnV4ForkTest is V4Fork {
    uint64 constant EPOCH = 1 days;
    uint64 constant UNBOND = 30;
    uint64 constant ESCROW_WAIT = 14;
    address constant BURN = 0x000000000000000000000000000000000000dEaD;

    LeanSettlement s;
    address platform = makeAddr("platform");
    address submitter = makeAddr("submitter");
    uint256 agentPk = 0xA11CE;
    address agent;
    address earner;
    bytes32 entry;
    string constant CONTENT = "v4-entry";

    function setUp() public override {
        super.setUp();
        // The fork keeps its own clock: the hook refuses a swap timed before the pool launched.
        (RouteStakes books, Domains dm) = booksFor(address(this), EPOCH, TestZone.anchors(), ESCROW_WAIT);
        s = new LeanSettlement(
            usdc, unb, EPOCH, UNBOND, platform, adapter, IIdentityRegistry(address(0)), books, dm, address(0)
        );
        agent = vm.addr(agentPk);
        vm.startPrank(payer);
        usdc.approve(address(s), type(uint256).max);
        s.deposit(1_000e6);
        s.authorizeAgent(agent, 1_000e6, 0);
        vm.stopPrank();
        uint256 pk = uint256(keccak256("v4-earner"));
        earner = vm.addr(pk);
        entry = keccak256(abi.encodePacked("unbrowse/content/", CONTENT));
        _list(pk);
    }

    function test_aClaimsWithheldHalfIsStakedThroughThePool() public {
        (uint256 bond0,,,,) = s.bondOf(earner);
        assertEq(bond0, 0);
        // A 10-USDC line pays the contributor 55%; half of that, 2.75, is withheld and buys UNB for the bond.
        uint256 withheld = 2.75e6;
        uint256 bought = adapter.quoteUnbOut(withheld);
        assertGt(bought, 0);
        uint256 kept = usdc.balanceOf(address(manager));
        vm.recordLogs();
        uint256 g = gasleft();
        _claim(0, 10e6, 10e6);
        emit log_named_uint("claim with a swap, gas", g - gasleft());
        Vm.Log[] memory logs = vm.getRecordedLogs();
        bool seen;
        for (uint256 i; i < logs.length; ++i) {
            if (logs[i].emitter != address(s) || logs[i].topics[0] != LeanSettlement.BondWithheld.selector) continue;
            assertEq(logs[i].topics[1], bytes32(uint256(uint160(earner))));
            assertEq(logs[i].data, abi.encode(withheld, bought, bought));
            seen = true;
        }
        assertTrue(seen, "the claim withheld into the bond, through the pool");
        (uint256 bond1,,,,) = s.bondOf(earner);
        assertEq(bond1, bought, "the bond is the UNB the quote named, staked");
        assertEq(unb.balanceOf(address(s)), bought, "Settlement holds it");
        assertEq(usdc.balanceOf(address(manager)) - kept, withheld - _cut(withheld), "the pool kept it less the hook's");
    }

    function test_theBurnBatchBuysAndBurnsThroughThePool() public {
        _claim(0, 10e6, 10e6);
        uint256 buffer = s.burnBuffer();
        assertGt(buffer, 0);
        uint256 bought = adapter.quoteUnbOut(buffer);
        uint256 dead = unb.balanceOf(BURN);
        uint256 held = unb.balanceOf(address(s));
        vm.prank(submitter);
        uint256 g = gasleft();
        (uint256 usdcIn, uint256 burned,) = s.burnBatch();
        emit log_named_uint("burn batch, gas", g - gasleft());
        assertEq(usdcIn, buffer);
        assertEq(burned, bought, "the batch burns what the quote named");
        assertEq(unb.balanceOf(BURN) - dead, bought, "UNB has no burn, so it goes to the burn address");
        assertEq(unb.balanceOf(address(s)), held, "none of it stays");
        assertEq(s.burnBuffer(), 0);
    }

    function test_aBurnBatchTakesAtMostItsShareOfThePool() public {
        // A buffer far past half a percent of the pool's depth: one batch takes the share, the rest waits.
        deal(ARC_USDC, address(s), usdc.balanceOf(address(s)) + 1_000_000e6);
        vm.store(address(s), _bufferSlot(), bytes32(uint256(1_000_000e6)));
        assertEq(s.burnBuffer(), 1_000_000e6);
        uint256 most = adapter.reserveUsdc() * 50 / 10_000;
        (uint256 usdcIn,,) = s.burnBatch();
        assertEq(usdcIn, most);
        assertEq(s.burnBuffer(), 1_000_000e6 - most);
    }

    // ─────────────────────────────────────────── helpers, as in Settlement.t.sol

    function _bufferSlot() internal returns (bytes32 slot) {
        vm.record();
        s.burnBuffer();
        (bytes32[] memory reads,) = vm.accesses(address(s));
        slot = reads[reads.length - 1];
    }

    function _list(uint256 pk) internal {
        vm.prank(earner);
        s.setFee(1e6);
        Listings L = s.listings();
        Listings.Listing memory l = Listings.Listing(
            CONTENT, "shop.example", CONTENT, vm.toLowercase(vm.toString(earner)), 1, "", keccak256(_terms(1e6))
        );
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(pk, L.digest(l));
        bytes32 leaf = L.leafOf(L.digest(l));
        s.postRoot(leaf);
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = Listings.Shown(l, abi.encodePacked(r, ss, v), leaf, 0, new bytes32[](0));
        L.show(shown);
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

    function _claim(uint256 index, uint256 amount, uint256 cumulative) internal {
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(index, entry, amount, true, new address[](0), 0);
        bytes32[] memory leaves = new bytes32[](1);
        leaves[0] = keccak256(
            bytes.concat(
                keccak256(
                    abi.encode(ls[0].index, ls[0].entryId, ls[0].amount, ls[0].passed, keccak256(abi.encodePacked(ls[0].holders)), ls[0].bounty)
                )
            )
        );
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        vs[0] = LeanSettlement.Voucher(payer, agent, s.epoch(), cumulative, 0, 0, Merkle.root(leaves));
        bytes[] memory sigs = new bytes[](1);
        (uint8 sv, bytes32 r, bytes32 ss) = vm.sign(agentPk, s.voucherDigest(vs[0]));
        sigs[0] = abi.encodePacked(r, ss, sv);
        bytes32[][] memory ps = new bytes32[][](1);
        ps[0] = Merkle.proof(leaves, 0);
        vm.prank(submitter);
        s.claimBatch(vs, sigs, ls, ps);
    }
}

/// A manager with one pool, for the adapter's own checks; no fork needed.
contract OnePoolManager {
    bytes32 public immutable slot;

    constructor(V4PoolKey memory key) {
        slot = keccak256(abi.encode(keccak256(abi.encode(key)), uint256(6)));
    }

    function extsload(bytes32 s) external view returns (bytes32) {
        // √P = 2^96 (a price of one) and some liquidity, at the pool's first word and its liquidity's.
        if (s == slot) return bytes32(uint256(1 << 96));
        if (uint256(s) == uint256(slot) + 3) return bytes32(uint256(1e18));
        return 0;
    }
}

contract V4UnbPoolTest is Test {
    address constant A = address(0xA);
    address constant B = address(0xB);

    function _key() internal pure returns (V4PoolKey memory) {
        return V4PoolKey(A, B, 0x800000, 200, address(0xC0C0));
    }

    function test_theAdapterTakesItsPairFromTheKey() public {
        V4PoolKey memory k = _key();
        OnePoolManager m = new OnePoolManager(k);
        V4UnbPool asOne = new V4UnbPool(IV4PoolManager(address(m)), k, B, 500, 0);
        assertEq(asOne.usdc(), B);
        assertEq(asOne.unb(), A);
        V4UnbPool asZero = new V4UnbPool(IV4PoolManager(address(m)), k, A, 500, 0);
        assertEq(asZero.usdc(), A);
        assertEq(asZero.unb(), B);
        assertEq(asOne.poolId(), keccak256(abi.encode(k)));
        assertEq(asOne.reserveUsdc(), 1e18, "L times the square root of a price of one");
    }

    function test_aKeyThatNamesNoPoolIsRefused() public {
        V4PoolKey memory k = _key();
        OnePoolManager m = new OnePoolManager(k);
        V4PoolKey memory other = _key();
        other.tickSpacing = 60;
        vm.expectRevert(V4UnbPool.NotInPool.selector);
        new V4UnbPool(IV4PoolManager(address(m)), other, B, 500, 0);
    }

    function test_aUsdcTheKeyDoesntPairIsRefused() public {
        V4PoolKey memory k = _key();
        OnePoolManager m = new OnePoolManager(k);
        vm.expectRevert(V4UnbPool.NotInPool.selector);
        new V4UnbPool(IV4PoolManager(address(m)), k, address(0xD), 500, 0);
    }

    function test_feesOfAllOrMoreAreRefused() public {
        V4PoolKey memory k = _key();
        OnePoolManager m = new OnePoolManager(k);
        vm.expectRevert(V4UnbPool.FeeTooHigh.selector);
        new V4UnbPool(IV4PoolManager(address(m)), k, B, 10_000, 0);
        vm.expectRevert(V4UnbPool.FeeTooHigh.selector);
        new V4UnbPool(IV4PoolManager(address(m)), k, B, 500, 1_000_000);
    }

    function test_noManagerIsRefused() public {
        vm.expectRevert(V4UnbPool.ZeroAddress.selector);
        new V4UnbPool(IV4PoolManager(address(0)), _key(), B, 500, 0);
    }
}

/// A manager whose pool sits at a price of one with `liquidity` active and every tick initialized: each step of a
/// buy crosses a tick, the most reading a quote can take per unit of price moved.
contract DenseTicksManager {
    bytes32 public immutable slot;
    uint128 public immutable liquidity;
    uint160 public sqrtP = uint160(1 << 96);

    constructor(V4PoolKey memory key, uint128 liquidity_) {
        slot = keccak256(abi.encode(keccak256(abi.encode(key)), uint256(6)));
        liquidity = liquidity_;
    }

    function setPrice(uint160 p) external {
        sqrtP = p;
    }

    function extsload(bytes32 s) external view returns (bytes32) {
        // A real read of the slot, cold the first time as the manager's would be, so the gas measured is a chain's.
        bytes32 stored;
        assembly ("memory-safe") {
            stored := sload(s)
        }
        if (stored != 0) return stored; // never: nothing is stored there; the read is for its cost
        if (s == slot) return bytes32(uint256(sqrtP));
        if (uint256(s) == uint256(slot) + 3) return bytes32(uint256(liquidity));
        // Every bitmap word full, and every tick's liquidityNet -1: each crossing changes the liquidity by one unit.
        return bytes32(type(uint256).max);
    }
}

/// The gas a Settlement swap's quotes take through the adapter, measured against `POOL_GAS` (1,000,000), the most a
/// swap may use (`LeanSettlement.poolBuy`), and the steady quote's drift guard.
contract V4QuoteGasTest is Test {
    uint256 constant POOL_GAS = 1_000_000;
    address constant USDC_ = address(0xA);
    address constant UNB_ = address(0xB);

    function _adapter(int24 spacing) internal returns (V4UnbPool a, DenseTicksManager m) {
        V4PoolKey memory k = V4PoolKey(USDC_, UNB_, 3000, spacing, address(0));
        m = new DenseTicksManager(k, 1e24);
        a = new V4UnbPool(IV4PoolManager(address(m)), k, USDC_, 0, 3000);
        vm.roll(block.number + 2 * 900); // a mean needs a whole window of samples since construction
    }

    /// `poolBuy` quotes twice (the swap and its sliver) before it swaps. A buy that moves the price 1%, all the impact
    /// guard lets through, fits both quotes in a quarter of `POOL_GAS` at a common tick spacing (60), leaving the rest
    /// for the swap itself (about 150k on the fork): about 86k measured with cold reads. At spacing 1 with every tick
    /// initialized, the worst a pool can be shaped, the quotes alone take about 895k of `POOL_GAS`'s 1,000,000, too
    /// little left for the swap: such a swap fails for gas, and the claim's withheld
    /// half waits as USDC (`WithholdHeld`) and a burn batch waits, never paid out. The fork's own pool is measured by
    /// `V4UnbPoolForkTest.test_swapGas`.
    function test_theV4QuotesFitPoolGas() public {
        uint256 usdcIn = 5e21; // about 0.5% of √P at L = 1e24: about 1% of price
        (V4UnbPool wide,) = _adapter(60);
        uint256 g = gasleft();
        uint256 out = wide.steadyQuoteUnbOut(usdcIn);
        wide.steadyQuoteUnbOut(usdcIn / 100);
        uint256 used60 = g - gasleft();
        assertGt(out, 0);
        emit log_named_uint("two steady quotes, spacing 60, gas", used60);
        assertLe(used60, POOL_GAS / 4, "fits with room for the swap");

        (V4UnbPool dense,) = _adapter(1);
        g = gasleft();
        dense.steadyQuoteUnbOut(usdcIn);
        dense.steadyQuoteUnbOut(usdcIn / 100);
        uint256 used1 = g - gasleft();
        emit log_named_uint("two steady quotes, spacing 1, gas", used1);
    }

    /// A price pushed against a buyer by more than `MAX_DRIFT_BPS` under the samples' mean quotes nothing; a price that
    /// moved in the buyer's favour quotes as usual.
    function test_aPricePushedAgainstABuyerQuotesNothing() public {
        (V4UnbPool a, DenseTicksManager m) = _adapter(60);
        assertGt(a.steadyQuoteUnbOut(1e18), 0);
        // USDC is currency0: buying UNB lowers √P, so a lower price is worse for the buyer.
        m.setPrice(uint160(uint256(1 << 96) * 9_940 / 10_000)); // price down about 1.2%
        assertEq(a.steadyQuoteUnbOut(1e18), 0, "pushed against the buyer");
        assertGt(a.quoteUnbOut(1e18), 0, "the plain quote still reads the pool as it stands");
        m.setPrice(uint160(uint256(1 << 96) * 10_100 / 10_000));
        assertGt(a.steadyQuoteUnbOut(1e18), 0, "moved the buyer's way");
    }

    /// `poke` can't move the reference by itself (R2-CONTRACTS-1): a price pushed in block N, sampled by anyone and let
    /// go, weighs nothing in the mean, since the blocks around a sample count at the better price of it and its
    /// neighbours. A push held across samples moves the mean only as it is held: half a window isn't enough, two are.
    function test_settlement_swap_rejects_cross_block_price_manipulation_v4() public {
        (V4UnbPool a, DenseTicksManager m) = _adapter(60);
        uint160 honest = m.sqrtP();
        uint160 pushed = uint160(uint256(honest) * 9_800 / 10_000); // about 4% against a buyer
        // Pushed and sampled in block N, let go after.
        m.setPrice(pushed);
        a.poke();
        m.setPrice(honest);
        vm.roll(block.number + 1);
        a.poke();
        // Pushed again in N+2, the target swap's block: the mean is the honest price.
        vm.roll(block.number + 1);
        m.setPrice(pushed);
        assertEq(a.steadyQuoteUnbOut(1e18), 0, "a sample of a pushed price doesn't make it the reference");
        // Held, and sampled every eighth of the window as a node does: half a window isn't enough.
        for (uint256 i; i < 4; ++i) {
            vm.roll(block.number + a.SAMPLE_BLOCKS());
            a.poke();
        }
        assertEq(a.steadyQuoteUnbOut(1e18), 0, "held half a window, still refused");
        for (uint256 i; i < 16; ++i) {
            vm.roll(block.number + a.SAMPLE_BLOCKS());
            a.poke();
        }
        assertGt(a.steadyQuoteUnbOut(1e18), 0, "held two windows, it is the price");
    }

    /// A sample at a price pushed either way and let go in the same block weighs nothing (R3-CONTRACTS-1): the blocks
    /// before it keep their price, so a trader can't raise the mean with a moment's buyer-favourable price and keep
    /// Settlement's swaps refused, nor lower it with a moment's unfavourable one. Settlement's quote goes on at once.
    function test_transient_v4_sample_does_not_retroactively_price_elapsed_blocks() public {
        (V4UnbPool a, DenseTicksManager m) = _adapter(60);
        uint160 honest = m.sqrtP();
        for (uint256 dir; dir < 2; ++dir) {
            vm.roll(block.number + a.SAMPLE_BLOCKS());
            a.poke();
            uint256 before = a.meanPrice();
            assertGt(a.steadyQuoteUnbOut(1e18), 0);
            // USDC is currency0: a higher √P is more UNB per USDC, better for a buyer; lower, worse.
            uint160 pushed = uint160(uint256(honest) * (dir == 0 ? 10_500 : 9_500) / 10_000);
            vm.roll(block.number + a.SAMPLE_BLOCKS());
            m.setPrice(pushed);
            a.poke();
            m.setPrice(honest);
            assertEq(a.meanPrice(), before, "the elapsed blocks keep the price they held");
            assertGt(a.steadyQuoteUnbOut(1e18), 0, "Settlement's swap is not held up");
            vm.roll(block.number + a.SAMPLE_BLOCKS());
            a.poke();
            assertEq(a.meanPrice(), before, "and the blocks after the push keep it too");
            assertGt(a.steadyQuoteUnbOut(1e18), 0);
        }
        // Two samples in a row at a price pushed 20% in a buyer's favour, a block apart, let go after: the stretches
        // they reach step at most 1% from the one before, so the mean moves a sliver and the quote goes on.
        uint256 was = a.meanPrice();
        vm.roll(block.number + a.SAMPLE_BLOCKS());
        m.setPrice(uint160(uint256(honest) * 12_000 / 10_000));
        a.poke();
        vm.roll(block.number + 1);
        a.poke();
        m.setPrice(honest);
        vm.roll(block.number + a.SAMPLE_BLOCKS());
        a.poke();
        assertLt(a.meanPrice(), was * 10_010 / 10_000, "a pushed pair moves the mean less than 0.1%");
        assertGt(a.steadyQuoteUnbOut(1e18), 0, "and Settlement's swap goes on");
    }
}
