// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {console2} from "forge-std/console2.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {UNB} from "../../../src/lean/UNB.sol";
import {RouteCoins} from "../../../src/coins/RouteCoins.sol";
import {CoinStakes} from "../../../src/coins/CoinStakes.sol";
import {CoinFetch} from "../../../src/coins/CoinFetch.sol";
import {CoinBounties} from "../../../src/coins/CoinBounties.sol";
import {ICoinBounties, ICoinSettlement} from "../../../src/coins/ICoins.sol";
import {IUnbPool} from "../../../src/lean/IUnbPool.sol";
import {MockSettlement} from "../utils/CoinsMocks.sol";
import {MockUSDC} from "../utils/StackMocks.sol";
import {UnbPoolMean} from "../utils/MeanPools.sol";

/// @notice The lister's contract: in one transaction it sells UNB into the UNB pool (UNB made cheap), calls `settle` on
///         the bounty, and buys the UNB back with the USDC it got, paying only the round trip's fees.
contract Pusher {
    UnbPoolMean private immutable pool;
    IERC20 private immutable unb;
    IERC20 private immutable usdc;
    CoinBounties private immutable bounties;

    constructor(UnbPoolMean pool_, IERC20 unb_, IERC20 usdc_, CoinBounties bounties_) {
        (pool, unb, usdc, bounties) = (pool_, unb_, usdc_, bounties_);
        unb_.approve(address(pool_), type(uint256).max);
        usdc_.approve(address(pool_), type(uint256).max);
    }

    function pushSettleUnwind(uint256 id, uint256 unbIn) external returns (uint256 unbFee) {
        uint256 before = unb.balanceOf(address(this));
        uint256 usdcOut = pool.swapUnbForUsdc(unbIn, 0, address(this));
        bounties.settle(id);
        pool.swapUsdcForUnb(usdcOut, 0, address(this));
        unbFee = before - unb.balanceOf(address(this));
    }
}

/// @notice Audit round 2 M-1 (`poc-skills/BountySettleCheapUnb.t.sol`, inverted): `CoinBounties._settle` valued the 5% cap
///         with `IUnbPool.steadyQuoteUnbOut` alone, whose guard refuses only a price that gives a buyer of UNB *less*
///         than the window mean; settled inside a push the other way (UNB made cheap), the reserve was 3.95 times the cap.
///         It is now valued at the lower of that quote and the pool's mean (`IUnbPoolMean`). The audit's PoC ran on
///         `V4UnbPool`; this runs the same push on the devnet `UnbPool` (the same one-sided steady quote, a 4% fee),
///         given the mean quote (`UnbPoolMean`).
contract BountySettleCheapUnbTest is Test {
    bytes32 private constant SITE = keccak256("site.example");
    bytes32 private constant E = keccak256("entry");
    uint256 private constant AMOUNT = 5_000_000 ether; // the poster's bounty
    uint256 private constant USE_USDC = 200_000e6; // the site's counting lines over the window
    uint64 private constant TERM = 3 days;

    UNB private unb;
    MockUSDC private usdc;
    UnbPoolMean private pool;
    MockSettlement private settlement;
    RouteCoins private rc;
    CoinStakes private stakes;
    CoinFetch private fetch;
    CoinBounties private bounties;
    Pusher private pusher;

    address private lister = makeAddr("lister");
    address private poster = makeAddr("poster");
    address private alice = makeAddr("alice");
    uint256 private id;

    function setUp() public {
        vm.warp(1_799_971_200);
        vm.roll(1_000_000);
        unb = new UNB();
        usdc = new MockUSDC();
        // UNB/USDC at 100 UNB per USDC, 1M USDC against 100M UNB (the spec's numbers).
        pool = new UnbPoolMean(IERC20(address(usdc)), IERC20(address(unb)));
        unb.faucet(address(this), 100_000_000 ether);
        usdc.mint(address(this), 1_000_000e6 + 2);
        unb.approve(address(pool), type(uint256).max);
        usdc.approve(address(pool), type(uint256).max);
        pool.addLiquidity(1_000_000e6, 100_000_000 ether, 0, address(this));
        // Let the pool's window pass so it has a mean (nothing moves the price meanwhile but two dust trades).
        for (uint256 i; i < 2; ++i) {
            vm.roll(vm.getBlockNumber() + 1000);
            pool.swapUsdcForUnb(1, 0, address(this));
        }
        vm.roll(vm.getBlockNumber() + 10);
        assertGt(pool.meanPrice(), 0, "the pool has a mean");

        settlement = new MockSettlement();
        settlement.setEpochSeconds(1 days);
        uint256 n = vm.getNonce(address(this));
        address fetchAt = vm.computeCreateAddress(address(this), n + 2);
        address bountiesAt = vm.computeCreateAddress(address(this), n + 3);
        rc = new RouteCoins(
            RouteCoins.Config({
                unb: IERC20(address(unb)),
                settlement: ICoinSettlement(address(settlement)),
                bounties: bountiesAt,
                feeRecipient: makeAddr("platform"),
                supply: 1_000_000_000 ether,
                virtualUnb: 30_000_000 ether,
                tradeFeeBps: 100,
                snipeStartBps: 5000,
                snipeWindow: 5 minutes,
                permit2: address(0)
            })
        );
        stakes = new CoinStakes(rc, IERC20(address(usdc)), settlement, fetchAt, 1 days);
        fetch = new CoinFetch(
            CoinFetch.Config(
                settlement, rc, stakes, IUnbPool(address(pool)), IERC20(address(usdc)), 1_500_000, 100, 15 minutes
            )
        );
        bounties = new CoinBounties(rc, stakes, settlement, IUnbPool(address(pool)), 5000, 500);
        require(address(bounties) == bountiesAt && address(fetch) == fetchAt, "wiring");

        // The lister's entry on SITE, launched; the poster's bounty for SITE; 200,000 USDC of counting lines on it.
        settlement.setEntry(E, lister, true);
        settlement.setSite(E, SITE);
        unb.faucet(lister, 1_000_000 ether);
        vm.startPrank(lister);
        unb.approve(address(rc), type(uint256).max);
        rc.launch(E, 1_000_000 ether, 0, block.timestamp, lister);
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
        vm.roll(vm.getBlockNumber() + 100);

        pusher = new Pusher(pool, IERC20(address(unb)), IERC20(address(usdc)), bounties);
    }

    /// @notice Untouched, the cap is valued at the pool's steady quote (below the mean, which has no fee or impact).
    function test_settle_at_the_steady_price() public {
        uint256 cap = USE_USDC * 500 / 10_000;
        uint256 fair = pool.steadyQuoteUnbOut(cap);
        assertLt(fair, pool.meanQuoteUnbOut(cap));
        bounties.settle(id);
        assertEq(bounties.bountyOf(id).reserved, fair);
        bounties.releaseByUse(id, E);
    }

    /// @notice Settled inside a push that makes UNB cheap, the reserve is valued at the pool's mean, a little over the
    ///         untouched steady valuation (the mean has no fee or impact): the pusher pays its round trip for nothing,
    ///         and the poster keeps what nobody's use reserved.
    function test_settle_inside_a_cheap_unb_push_reserves_no_more_than_the_mean() public {
        uint256 cap = USE_USDC * 500 / 10_000;
        uint256 fair = pool.steadyQuoteUnbOut(cap);
        uint256 mean = pool.meanQuoteUnbOut(cap);
        unb.faucet(address(pusher), 100_000_000 ether);
        uint256 fee = pusher.pushSettleUnwind(id, 100_000_000 ether);
        ICoinBounties.Bounty memory b = bounties.bountyOf(id);
        console2.log("reserved UNB: steady untouched / mean / settled inside the push", fair, mean, b.reserved);
        console2.log("x fair, in bps", b.reserved * 10_000 / fair);
        console2.log("pusher's round-trip fee, UNB", fee);
        assertLe(b.reserved, mean, "no more than the mean values the cap at");
        // The mean has no fee or impact: the pool's 4% fee and the cap's own ~1% impact over the untouched quote, where
        // the steady quote alone gave several times it.
        assertLe(b.reserved, fair * 10_600 / 10_000, "within 6% of the untouched valuation");
        assertEq(bounties.refundableOf(id), AMOUNT - b.reserved);
        bounties.releaseByUse(id, E);
    }
}
