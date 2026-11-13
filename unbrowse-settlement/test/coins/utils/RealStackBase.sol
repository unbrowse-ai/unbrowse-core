// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {UNB} from "../../../src/lean/UNB.sol";
import {RouteCoins} from "../../../src/coins/RouteCoins.sol";
import {CoinStakes} from "../../../src/coins/CoinStakes.sol";
import {CoinFetch} from "../../../src/coins/CoinFetch.sol";
import {CoinBounties} from "../../../src/coins/CoinBounties.sol";
import {ICoinSettlement} from "../../../src/coins/ICoins.sol";
import {MockSettlement} from "./CoinsMocks.sol";
import {MockUnbPool, MockUSDC} from "./StackMocks.sol";

/// @notice The whole route-coin deployment with the real contracts, `RouteCoins`, `CoinStakes`, `CoinFetch` and
///         `CoinBounties`, in the deploy script's order and at the spec's numbers (the whole supply on the curve). Only
///         Settlement and the UNB/USDC pool are mocks.
abstract contract RealStackBase is Test {
    uint256 internal constant SUPPLY = 1_000_000_000 ether;
    uint256 internal constant VIRTUAL_UNB = 30_000_000 ether;
    uint256 internal constant POOL_USDC = 1_000_000e6;
    uint256 internal constant POOL_UNB = 100_000_000 ether;

    UNB internal unb;
    MockUSDC internal usdc;
    MockSettlement internal settlement;
    MockUnbPool internal pool;
    RouteCoins internal rc;
    CoinStakes internal stakes;
    CoinFetch internal fetch;
    CoinBounties internal bounties;
    address internal platform = makeAddr("platform");

    /// @dev The deploy script's order: RouteCoins (naming the bounties it predicts), CoinStakes (naming the fetch),
    ///      CoinFetch, CoinBounties.
    function _deployReal() internal {
        unb = new UNB();
        usdc = new MockUSDC();
        settlement = new MockSettlement();
        pool = new MockUnbPool(IERC20(address(usdc)), IERC20(address(unb)));
        uint256 n = vm.getNonce(address(this));
        address fetchAt = vm.computeCreateAddress(address(this), n + 2);
        address bountiesAt = vm.computeCreateAddress(address(this), n + 3);
        rc = new RouteCoins(
            RouteCoins.Config({
                unb: IERC20(address(unb)),
                settlement: ICoinSettlement(address(settlement)),
                bounties: bountiesAt,
                feeRecipient: platform,
                supply: SUPPLY,
                virtualUnb: VIRTUAL_UNB,
                tradeFeeBps: 100,
                snipeStartBps: 5000,
                snipeWindow: 5 minutes,
                permit2: address(0)
            })
        );
        stakes = new CoinStakes(rc, IERC20(address(usdc)), settlement, fetchAt, 1 days);
        fetch = new CoinFetch(
            CoinFetch.Config(settlement, rc, stakes, pool, IERC20(address(usdc)), 1_500_000, 100, 15 minutes)
        );
        bounties = new CoinBounties(rc, stakes, settlement, pool, 5000, 500);
        assertEq(address(fetch), fetchAt);
        assertEq(address(bounties), bountiesAt);
        unb.faucet(address(pool), POOL_UNB);
        usdc.mint(address(pool), POOL_USDC);
        pool.seed(POOL_USDC, POOL_UNB);
    }
}
