// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {console2} from "forge-std/console2.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {UNB} from "../../../src/lean/UNB.sol";
import {IUnbPool} from "../../../src/lean/IUnbPool.sol";
import {V4UnbPool, V4PoolKey, V4SwapParams, IV4PoolManager} from "../../../src/lean/V4UnbPool.sol";
import {TickMath} from "../../../src/lean/v4/TickMath.sol";
import {RouteCoins} from "../../../src/coins/RouteCoins.sol";
import {CoinStakes} from "../../../src/coins/CoinStakes.sol";
import {CoinFetch} from "../../../src/coins/CoinFetch.sol";
import {CoinBounties} from "../../../src/coins/CoinBounties.sol";
import {ICoinBounties, ICoinGraduation, ICoinSettlement, ICoinStakes} from "../../../src/coins/ICoins.sol";
import {MockGraduation, MockSettlement} from "../utils/CoinsMocks.sol";
import {MockUSDC} from "../utils/StackMocks.sol";
import {V4UnbPoolMean} from "../utils/MeanPools.sol";

struct LiqParams {
    int24 tickLower;
    int24 tickUpper;
    int256 liquidityDelta;
    bytes32 salt;
}

interface IV4More {
    function initialize(V4PoolKey memory key, uint160 sqrtPriceX96) external returns (int24 tick);
    function modifyLiquidity(V4PoolKey memory key, LiqParams memory params, bytes calldata hookData)
        external
        returns (int256 callerDelta, int256 feesAccrued);
}

/// Adds full-range liquidity to the UNB/USDC pool.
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
        (int256 d,) = IV4More(address(manager)).modifyLiquidity(key, LiqParams(lower, upper, liquidity, 0), "");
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

/// The lister's contract: inside one PoolManager unlock it sells UNB into the UNB pool, calls `settle` on the bounty,
/// and buys the UNB back with the USDC it got. Only the swap fees are paid, from its own UNB.
contract Pusher {
    IV4PoolManager immutable manager;
    V4PoolKey key;
    address immutable unb;
    address immutable usdc;
    CoinBounties immutable bounties;
    bool immutable unbIs0;

    constructor(IV4PoolManager m, V4PoolKey memory k, address unb_, address usdc_, CoinBounties b) {
        (manager, key, unb, usdc, bounties) = (m, k, unb_, usdc_, b);
        unbIs0 = k.currency0 == unb_;
    }

    function pushSettleUnwind(uint256 id, uint256 unbIn) external returns (uint256 unbFee) {
        unbFee = abi.decode(manager.unlock(abi.encode(id, unbIn)), (uint256));
    }

    function unlockCallback(bytes calldata data) external returns (bytes memory) {
        (uint256 id, uint256 unbIn) = abi.decode(data, (uint256, uint256));
        // 1. sell UNB for USDC (makes UNB cheap: more UNB per USDC)
        (int128 unb1, int128 usdc1) = _swap(unbIs0, unbIn);
        // 2. settle the bounty at that price
        bounties.settle(id);
        // 3. buy the UNB back with all the USDC
        (int128 unb2, int128 usdc2) = _swap(!unbIs0, uint256(int256(usdc1)));
        require(usdc1 + usdc2 == 0, "usdc nets out");
        int256 net = int256(unb1) + int256(unb2);
        require(net < 0, "a round trip costs fees");
        uint256 fee = uint256(-net);
        manager.sync(unb);
        IERC20(unb).transfer(address(manager), fee);
        manager.settle();
        return abi.encode(fee);
    }

    /// Exact-in swap; returns (unb delta, usdc delta) for this contract.
    function _swap(bool zeroForOne, uint256 amountIn) private returns (int128 unbD, int128 usdcD) {
        int256 d = manager.swap(
            key,
            V4SwapParams({
                zeroForOne: zeroForOne,
                amountSpecified: -int256(amountIn),
                sqrtPriceLimitX96: zeroForOne ? TickMath.MIN_SQRT_PRICE + 1 : TickMath.MAX_SQRT_PRICE - 1
            }),
            ""
        );
        (int128 a0, int128 a1) = (int128(d >> 128), int128(d));
        (unbD, usdcD) = unbIs0 ? (a0, a1) : (a1, a0);
    }
}

/// @notice Audit round 2 M-1 (`poc-skills/BountySettleCheapUnb.t.sol`, inverted): `CoinBounties._settle` valued the 5%
///         cap with `IUnbPool.steadyQuoteUnbOut` alone, whose guard (V4UnbPool) refuses only a price that gives a buyer of
///         UNB *less* than the window mean; settled inside a push the other way (UNB made cheap), the reserve was 3.95
///         times the cap. It is now valued at the lower of that quote and the pool's mean (`IUnbPoolMean`), on a real
///         PoolManager and the real adapter, given the mean quote (`V4UnbPoolMean`).
contract BountySettleCheapUnbTest is Test {
    string internal constant POOL_MANAGER_ARTIFACT = "out/v4/PoolManager.sol/PoolManager.json";
    bytes32 private constant SITE = keccak256("site.example");
    bytes32 private constant E = keccak256("entry");
    uint256 private constant AMOUNT = 5_000_000 ether; // the poster's bounty
    uint256 private constant USE_USDC = 200_000e6; // the site's counting lines over the window
    uint64 private constant TERM = 3 days;
    uint24 private constant LP_FEE = 3000; // 0.3% UNB pool, no hook (assumption; the deployed fee is not in the repo)

    IV4PoolManager manager;
    V4PoolKey key;
    UNB unb;
    MockUSDC usdc;
    V4UnbPoolMean adapter;
    MockSettlement settlement;
    MockGraduation graduation;
    RouteCoins rc;
    CoinStakes stakes;
    CoinFetch fetch;
    CoinBounties bounties;
    Pusher pusher;

    address lister = makeAddr("lister");
    address poster = makeAddr("poster");
    address alice = makeAddr("alice");
    address coin;
    uint256 id;

    function setUp() public {
        vm.warp(1_799_971_200);
        vm.roll(1_000_000);
        manager = IV4PoolManager(deployCode(POOL_MANAGER_ARTIFACT, abi.encode(address(this))));
        unb = new UNB();
        usdc = new MockUSDC();
        // UNB/USDC at 100 UNB per USDC, 1M USDC against 100M UNB (the spec's numbers), full range.
        (address c0, address c1) =
            address(unb) < address(usdc) ? (address(unb), address(usdc)) : (address(usdc), address(unb));
        key = V4PoolKey(c0, c1, LP_FEE, 60, address(0));
        uint160 sqrtP = c0 == address(usdc) ? uint160(1e7 * 2 ** 96) : uint160(uint256(2 ** 96) / 1e7);
        IV4More(address(manager)).initialize(key, sqrtP);
        Provider lp = new Provider(manager);
        unb.faucet(address(lp), 101_000_000 ether);
        usdc.mint(address(lp), 1_010_000e6);
        lp.add(key, -887_220, 887_220, 1e19);
        adapter = new V4UnbPoolMean(manager, key, address(usdc), 0, LP_FEE);
        // Let the adapter's window pass so it has a mean (nothing moves the price meanwhile).
        vm.roll(block.number + 1000);
        adapter.poke();
        vm.roll(block.number + 1);

        settlement = new MockSettlement();
        settlement.setEpochSeconds(1 days);
        graduation = new MockGraduation();
        uint256 n = vm.getNonce(address(this));
        address fetchAt = vm.computeCreateAddress(address(this), n + 2);
        address bountiesAt = vm.computeCreateAddress(address(this), n + 3);
        rc = new RouteCoins(
            RouteCoins.Config({
                unb: IERC20(address(unb)),
                settlement: ICoinSettlement(address(settlement)),
                bounties: bountiesAt,
                feeRecipient: makeAddr("platform"),
                graduation: ICoinGraduation(address(graduation)),
                graduationGas: 700_000,
                supply: 1_000_000_000 ether,
                curveShareBps: 7800,
                virtualUnb: 30_000_000 ether,
                tradeFeeBps: 100,
                snipeStartBps: 5000,
                snipeWindow: 5 minutes
            })
        );
        stakes = new CoinStakes(rc, IERC20(address(usdc)), settlement, fetchAt, 1 days);
        fetch = new CoinFetch(
            CoinFetch.Config(
                settlement, rc, stakes, IUnbPool(address(adapter)), IERC20(address(usdc)), 1_500_000, 100, 15 minutes
            )
        );
        bounties = new CoinBounties(rc, stakes, settlement, IUnbPool(address(adapter)), 5000, 500);
        require(address(bounties) == bountiesAt && address(fetch) == fetchAt, "wiring");
        graduation.wire(address(rc), IERC20(address(unb)));

        // The lister's entry on SITE, launched; the poster's bounty for SITE; 200,000 USDC of counting lines on it.
        settlement.setEntry(E, lister, true);
        settlement.setSite(E, SITE);
        unb.faucet(lister, 1_000_000 ether);
        vm.startPrank(lister);
        unb.approve(address(rc), type(uint256).max);
        (coin,) = rc.launch(E, 1_000_000 ether, 0, block.timestamp, lister);
        vm.stopPrank();
        vm.warp(block.timestamp + 1 hours);
        unb.faucet(poster, AMOUNT);
        vm.startPrank(poster);
        unb.approve(address(bounties), AMOUNT);
        id = bounties.post(SITE, AMOUNT, 0, uint64(block.timestamp + TERM));
        vm.stopPrank();
        vm.warp(block.timestamp + 1);
        vm.prank(address(settlement));
        bounties.onCountingLine(E, alice, USE_USDC);
        vm.warp(block.timestamp + TERM);
        vm.roll(block.number + 100);

        pusher = new Pusher(manager, key, address(unb), address(usdc), bounties);
    }

    function _stakedOf(address who) internal view returns (uint256 total) {
        ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, who);
        for (uint256 i; i < lots.length; ++i) {
            total += lots[i].earning + lots[i].pending + lots[i].unstaking;
        }
    }

    function test_settle_at_the_steady_price() public {
        uint256 fair = adapter.steadyQuoteUnbOut(USE_USDC * 500 / 10_000);
        bounties.settle(id);
        ICoinBounties.Bounty memory b = bounties.bountyOf(id);
        console2.log("5% of use, USDC units", USE_USDC * 500 / 10_000);
        console2.log("reserved UNB (steady)", b.reserved);
        console2.log("poster refundable", bounties.refundableOf(id));
        assertEq(b.reserved, fair);
        bounties.releaseByUse(id, E);
        console2.log("lister's coins", _stakedOf(lister));
    }

    /// @notice Settled inside a push that makes UNB cheap, the reserve is valued at the pool's mean, a little over the
    ///         untouched steady valuation (the mean has no fee or impact): the pusher pays its round trip for nothing,
    ///         and the poster keeps what nobody's use reserved.
    function test_settle_inside_a_cheap_unb_push_reserves_no_more_than_the_mean() public {
        uint256 cap = USE_USDC * 500 / 10_000;
        uint256 fair = adapter.steadyQuoteUnbOut(cap);
        uint256 mean = adapter.meanQuoteUnbOut(cap);
        unb.faucet(address(pusher), 1_000_000 ether); // what it may pay in fees
        uint256 fee = pusher.pushSettleUnwind(id, 100_000_000 ether);
        ICoinBounties.Bounty memory b = bounties.bountyOf(id);
        console2.log("reserved UNB: steady untouched / mean / settled inside the push", fair, mean, b.reserved);
        console2.log("x fair, in bps", b.reserved * 10_000 / fair);
        console2.log("pusher's round-trip fee, UNB", fee);
        assertLe(b.reserved, mean, "no more than the mean values the cap at");
        // The mean has no fee or impact: 1.30% over the untouched quote here (0.3% fee, ~1% the cap's own impact),
        // where the steady quote alone gave 395%.
        assertLe(b.reserved, fair * 10_200 / 10_000, "within 2% of the untouched valuation");
        assertEq(bounties.refundableOf(id), AMOUNT - b.reserved);
        bounties.releaseByUse(id, E);
    }
}
