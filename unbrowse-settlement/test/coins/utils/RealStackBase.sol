// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {UNB} from "../../../src/lean/UNB.sol";
import {RouteCoins} from "../../../src/coins/RouteCoins.sol";
import {CoinStakes} from "../../../src/coins/CoinStakes.sol";
import {CoinFetch} from "../../../src/coins/CoinFetch.sol";
import {CoinBounties} from "../../../src/coins/CoinBounties.sol";
import {CoinGraduation} from "../../../src/coins/CoinGraduation.sol";
import {CoinInitGuardHook} from "../../../src/coins/CoinInitGuardHook.sol";
import {ICoinGraduation, ICoinSettlement, ICoinStakes} from "../../../src/coins/ICoins.sol";
import {MockSettlement} from "./CoinsMocks.sol";
import {MockUnbPool, MockUSDC} from "./StackMocks.sol";

/// @notice The whole route-coin deployment with the real contracts: v4-core's PoolManager (built by
///         `FOUNDRY_PROFILE=v4 forge build` into `out/v4`), `RouteCoins`, `CoinStakes`, `CoinFetch`, `CoinBounties` and
///         `CoinGraduation` with its init-guard hook, in the deploy script's order. Only Settlement and the UNB/USDC
///         pool are mocks. At the spec's numbers.
abstract contract RealStackBase is Test {
    string internal constant POOL_MANAGER_ARTIFACT = "out/v4/PoolManager.sol/PoolManager.json";
    uint256 internal constant SUPPLY = 1_000_000_000 ether;
    uint256 internal constant VIRTUAL_UNB = 30_000_000 ether;
    uint256 internal constant POOL_USDC = 1_000_000e6;
    uint256 internal constant POOL_UNB = 100_000_000 ether;

    IPoolManager internal manager;
    UNB internal unb;
    MockUSDC internal usdc;
    MockSettlement internal settlement;
    MockUnbPool internal pool;
    RouteCoins internal rc;
    CoinStakes internal stakes;
    CoinFetch internal fetch;
    CoinBounties internal bounties;
    CoinGraduation internal grad;
    address internal platform = makeAddr("platform");

    /// @dev The deploy script's order: RouteCoins (naming the bounties and graduation it predicts), CoinStakes (naming
    ///      the fetch), CoinFetch, CoinBounties, CoinGraduation (whose constructor deploys its hook at a mined salt).
    function _deployReal() internal {
        manager = IPoolManager(deployCode(POOL_MANAGER_ARTIFACT, abi.encode(address(this))));
        unb = new UNB();
        usdc = new MockUSDC();
        settlement = new MockSettlement();
        pool = new MockUnbPool(IERC20(address(usdc)), IERC20(address(unb)));
        uint256 n = vm.getNonce(address(this));
        address fetchAt = vm.computeCreateAddress(address(this), n + 2);
        address bountiesAt = vm.computeCreateAddress(address(this), n + 3);
        address gradAt = vm.computeCreateAddress(address(this), n + 4);
        rc = new RouteCoins(
            RouteCoins.Config({
                unb: IERC20(address(unb)),
                settlement: ICoinSettlement(address(settlement)),
                bounties: bountiesAt,
                feeRecipient: platform,
                graduation: ICoinGraduation(gradAt),
                graduationGas: 700_000, // measured need 446,215
                supply: SUPPLY,
                curveShareBps: 7800,
                virtualUnb: VIRTUAL_UNB,
                tradeFeeBps: 100,
                snipeStartBps: 5000,
                snipeWindow: 5 minutes
            })
        );
        stakes = new CoinStakes(rc, IERC20(address(usdc)), settlement, fetchAt, 1 days);
        fetch = new CoinFetch(
            CoinFetch.Config(settlement, rc, stakes, pool, IERC20(address(usdc)), 1_500_000, 100, 15 minutes)
        );
        bounties = new CoinBounties(rc, stakes, settlement, pool, 5000, 500);
        grad = new CoinGraduation(
            CoinGraduation.Config({
                poolManager: manager,
                routeCoins: rc,
                stakes: ICoinStakes(address(stakes)),
                lpFee: 10_000,
                tickSpacing: 200,
                observeStepBps: 100,
                hookSalt: _mineHookSalt(gradAt, address(manager))
            })
        );
        assertEq(address(grad), gradAt);
        assertEq(address(fetch), fetchAt);
        assertEq(address(bounties), bountiesAt);
        unb.faucet(address(pool), POOL_UNB);
        usdc.mint(address(pool), POOL_USDC);
        pool.seed(POOL_USDC, POOL_UNB);
    }

    /// @dev A salt putting `CoinInitGuardHook` at an address whose low 14 bits are exactly its permission bit
    ///      (beforeInitialize, 1 << 13), when `deployer` creates it.
    function _mineHookSalt(address deployer, address manager_) internal pure returns (bytes32 salt) {
        bytes32 initHash = keccak256(abi.encodePacked(type(CoinInitGuardHook).creationCode, abi.encode(manager_)));
        assembly ("memory-safe") {
            let ptr := mload(0x40)
            mstore8(ptr, 0xff)
            mstore(add(ptr, 0x01), shl(96, deployer))
            mstore(add(ptr, 0x35), initHash)
            for { let i := 0 } 1 { i := add(i, 1) } {
                mstore(add(ptr, 0x15), i)
                if eq(and(keccak256(ptr, 0x55), 0x3fff), 0x2000) {
                    salt := i
                    break
                }
            }
        }
    }
}
