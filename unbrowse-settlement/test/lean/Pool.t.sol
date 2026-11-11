// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";

contract UnbPoolTest is Test {
    UNB unb;
    USDC usdc;
    UnbPool pool;
    address lp = makeAddr("lp");
    address lp2 = makeAddr("lp2");
    address trader = makeAddr("trader");
    address constant LOCKED = 0x000000000000000000000000000000000000dEaD;

    /// The test USDC's decimals; `UnbPoolSixDecimalTest` runs every test on Arc's 6.
    function _usdcDecimals() internal pure virtual returns (uint8) {
        return 18;
    }

    /// `x`, an amount of USDC written with 18 decimals, in the test USDC's own units.
    function usd(uint256 x) internal pure returns (uint256) {
        return x * 10 ** _usdcDecimals() / 1e18;
    }

    function setUp() public {
        unb = new UNB();
        usdc = new USDC(_usdcDecimals());
        pool = new UnbPool(usdc, unb);
        for (uint256 i; i < 3; ++i) {
            address a = [lp, lp2, trader][i];
            usdc.faucet(a, 1e30);
            unb.faucet(a, 1e30);
            vm.startPrank(a);
            usdc.approve(address(pool), type(uint256).max);
            unb.approve(address(pool), type(uint256).max);
            vm.stopPrank();
        }
    }

    function _seed(uint256 u, uint256 b) internal returns (uint256 shares) {
        vm.prank(lp);
        (shares,,) = pool.addLiquidity(u, b, 0, lp);
    }

    function test_theFirstDepositSetsThePriceAndLocksAMinimum() public {
        uint256 shares = _seed(usd(400 ether), 100 ether);
        assertEq(shares, Math.sqrt(usd(400 ether) * 100 ether) - pool.MINIMUM_LIQUIDITY());
        assertEq(pool.balanceOf(LOCKED), pool.MINIMUM_LIQUIDITY());
        assertEq(pool.reserveUsdc(), usd(400 ether));
        assertEq(pool.reserveUnb(), 100 ether);
        assertEq(pool.usdc(), address(usdc));
        assertEq(pool.unb(), address(unb));
    }

    /// The UNB a USDC amount buys at the pool's window mean, with no fee and no price impact (what the route-coin bounties
    /// value their use cap at): zero while there is no mean, and the mean's rate once there is, whatever a swap in the
    /// block does to the spot price.
    function test_theMeanQuoteIsTheWindowsRateWithNoFeeOrImpact() public {
        assertEq(pool.meanQuoteUnbOut(usd(1 ether)), 0, "no pool, no mean");
        _seed(usd(400 ether), 100 ether); // a quarter UNB a USDC
        vm.roll(block.number + 2 * pool.WINDOW_BLOCKS());
        uint256 q = pool.meanQuoteUnbOut(usd(4 ether));
        assertApproxEqRel(q, 1 ether, 1e9, "4 USDC at a quarter UNB each: one UNB, no fee taken");
        assertGt(q, pool.quoteUnbOut(usd(4 ether)), "more than a swap pays, which takes the fee and moves the price");
        assertEq(pool.meanQuoteUnbOut(usd(400 ether)), 100 * pool.meanQuoteUnbOut(usd(4 ether)), "no impact: linear");
    }

    function test_aLaterDepositTakesOnlyItsProportion() public {
        _seed(usd(400 ether), 100 ether);
        uint256 supply = pool.totalSupply();
        uint256 before = unb.balanceOf(lp2);
        vm.prank(lp2);
        (uint256 shares, uint256 usdcIn, uint256 unbIn) = pool.addLiquidity(usd(40 ether), 1_000 ether, 0, lp2);
        assertEq(usdcIn, usd(40 ether), "the scarcer side binds");
        assertEq(unbIn, 10 ether, "the other is taken at the pool's ratio");
        assertEq(before - unb.balanceOf(lp2), 10 ether);
        assertEq(shares, supply / 10);
        vm.prank(lp2);
        vm.expectRevert(UnbPool.BelowMinimum.selector);
        pool.addLiquidity(usd(40 ether), 10 ether, shares + 1, lp2);
    }

    function test_providersTakeTheFeesOut() public {
        uint256 shares = _seed(usd(1_000 ether), 1_000 ether);
        vm.prank(trader);
        pool.swapUsdcForUnb(usd(100 ether), 0, trader);
        vm.prank(trader);
        pool.swapUnbForUsdc(100 ether, 0, trader);
        // Both legs paid 4% into the reserves, so the provider's share is worth more than it put in.
        vm.prank(lp);
        (uint256 u, uint256 b) = pool.removeLiquidity(shares, 0, 0, lp);
        assertGt(u * b, usd(1_000 ether) * 1_000 ether * 99 / 100);
        assertGt(u * 1e18 / usd(1e18) + b, 2_000 ether - 2 * pool.MINIMUM_LIQUIDITY() * 1e18 / usd(1e18));
        vm.prank(lp);
        vm.expectRevert();
        pool.removeLiquidity(1, 0, 0, lp);
    }

    function test_aSwapPaysItsQuoteAndKeepsTheFee() public {
        _seed(usd(1_000 ether), 1_000 ether);
        uint256 q = pool.quoteUnbOut(usd(10 ether));
        // 10 less 4% into 1,000: 9.6·1,000 / 1,009.6.
        assertEq(q, usd(9.6 ether) * 1_000 ether / usd(1_009.6 ether));
        uint256 k = pool.reserveUsdc() * pool.reserveUnb();
        vm.prank(trader);
        assertEq(pool.swapUsdcForUnb(usd(10 ether), q, trader), q);
        assertGt(pool.reserveUsdc() * pool.reserveUnb(), k, "the fee stays in the pool");
        uint256 over = pool.quoteUnbOut(usd(10 ether)) + 1;
        vm.prank(trader);
        vm.expectRevert(UnbPool.BelowMinimum.selector);
        pool.swapUsdcForUnb(usd(10 ether), over, trader);
    }

    function test_anEmptyPoolQuotesNothingAndSellsNothing() public {
        assertEq(pool.quoteUnbOut(usd(1 ether)), 0);
        assertEq(pool.quoteUsdcIn(1 ether), type(uint256).max);
        vm.prank(trader);
        vm.expectRevert(UnbPool.NoLiquidity.selector);
        pool.swapUsdcForUnb(usd(1 ether), 0, trader);
    }

    function test_aTokenSentUnaskedMovesNoPrice() public {
        _seed(usd(1_000 ether), 1_000 ether);
        uint256 q = pool.quoteUnbOut(usd(10 ether));
        vm.prank(trader);
        usdc.transfer(address(pool), usd(500 ether));
        assertEq(pool.quoteUnbOut(usd(10 ether)), q);
    }

    /// The exact-out quote is the least input that buys the amount, so the shortfall Settlement prices with it is
    /// filled, and never by more USDC than it needs.
    function testFuzz_quoteUsdcInIsTheLeastThatBuysTheAmount(uint256 u, uint256 b, uint256 want) public {
        u = bound(u, 1e9, 1e27);
        b = bound(b, 1e9, 1e27);
        _seed(u, b);
        want = bound(want, 1, b - 1);
        uint256 need = pool.quoteUsdcIn(want);
        vm.assume(need < 1e30);
        assertGe(pool.quoteUnbOut(need), want);
        // Uniswap's +1 rounding can overshoot by a unit; never by more.
        assertLt(pool.quoteUnbOut(need > 1 ? need - 2 : 0), want);
    }

    /// A round trip through the pool never comes back with more than it took in. At a price that holds still it keeps
    /// 92.16% at the 4% fee (`Unb.round_trip_cost`); against this pool alone a trader keeps `g²(u+x)/(u+g²x)` of it,
    /// a little more for a trade large against the reserves `u`, since its first fee sits in the reserves it sells
    /// back into. Never all of it.
    function testFuzz_aRoundTripNeverGains(uint256 u, uint256 b, uint256 x) public {
        u = bound(u, 1e18, 1e27);
        b = bound(b, 1e18, 1e27);
        _seed(u, b);
        x = bound(x, 1e6, u);
        vm.assume(pool.quoteUnbOut(x) != 0);
        uint256 before = usdc.balanceOf(trader);
        vm.startPrank(trader);
        uint256 got = pool.swapUsdcForUnb(x, 0, trader);
        // Selling back a few units may buy nothing at all; that keeps nothing, under the bound too.
        try pool.swapUnbForUsdc(got, 0, trader) {} catch {}
        vm.stopPrank();
        uint256 back = usdc.balanceOf(trader) - (before - x);
        assertLt(back, x);
        // Small against the pool, the fixed-price bound holds to within the price the trade itself moved.
        if (x <= u / 1_000) assertLe(back * 10_000, x * 9_226);
    }

    /// Swaps never shrink the product of the reserves, and the reserves are always the pool's balances.
    function testFuzz_swapsNeverShrinkTheProduct(uint256 u, uint256 b, uint256 x, bool dir) public {
        u = bound(u, 1e18, 1e27);
        b = bound(b, 1e18, 1e27);
        _seed(u, b);
        x = bound(x, 1, 1e27);
        uint256 k = pool.reserveUsdc() * pool.reserveUnb();
        vm.prank(trader);
        if (dir) {
            try pool.swapUsdcForUnb(x, 0, trader) {} catch {}
        } else {
            try pool.swapUnbForUsdc(x, 0, trader) {} catch {}
        }
        assertGe(pool.reserveUsdc() * pool.reserveUnb(), k);
        assertEq(pool.reserveUsdc(), usdc.balanceOf(address(pool)));
        assertEq(pool.reserveUnb(), unb.balanceOf(address(pool)));
    }
}

/// Every pool test again, on a USDC of 6 decimals (Arc's own, as an ERC-20) against UNB's 18.
contract UnbPoolSixDecimalTest is UnbPoolTest {
    function _usdcDecimals() internal pure override returns (uint8) {
        return 6;
    }
}
