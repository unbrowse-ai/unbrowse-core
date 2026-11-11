// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {IUnbPool} from "../../src/lean/IUnbPool.sol";
import {IIdentityRegistry} from "../../src/lean/Listings.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {CoinStakes} from "../../src/coins/CoinStakes.sol";
import {CoinFetch} from "../../src/coins/CoinFetch.sol";
import {CoinBounties} from "../../src/coins/CoinBounties.sol";
import {ICoinFetch, ICoinStakes, ICoinBounties, ICoinGraduation, ICoinSettlement} from "../../src/coins/ICoins.sol";

// The tests' `domain.deposit` and `domain.witness_fee` (R4.15), in USDC's smallest unit. The papers leave both OPEN
// (owner), so these are test fixtures, not protocol values: any deposit that covers five fees tests the rule.
uint256 constant DOMAIN_DEPOSIT = 100e6;
uint256 constant WITNESS_FEE = 1e6;
// The tests' `domain.minority_loss` (spec §87), in basis points of an answer deposit. OPEN (owner): a test fixture.
uint256 constant MINORITY_LOSS = 2_500;

/// @notice The whole set as `script/DeployLean.s.sol` deploys it, for tests: from this contract, in order, Domains,
///         RouteCoins, CoinStakes, CoinFetch, CoinBounties and LeanSettlement, each naming the ones after it by predicted
///         address. The route-coin numbers are the spec's (`params.toml [route_coin]`) and the deploy script's; the whole
///         supply is on the curve, with nothing held back and no graduation (dropped 11 November 2026).
abstract contract LeanStack is Test {
    uint256 internal constant COIN_SUPPLY = 1_000_000_000 ether;
    uint256 internal constant COIN_CURVE_SHARE_BPS = 10_000; // the whole supply on the curve
    uint256 internal constant COIN_VIRTUAL_UNB = 30_000_000 ether;
    uint256 internal constant COIN_TRADE_FEE_BPS = 100;
    uint256 internal constant COIN_SNIPE_START_BPS = 5000;
    uint256 internal constant COIN_SNIPE_WINDOW = 5 minutes;
    uint64 internal constant COIN_UNSTAKE_DELAY = 1 days;
    uint256 internal constant COIN_LISTER_SHARE_BPS = 5000;
    uint256 internal constant COIN_USE_CAP_BPS = 500;
    uint256 internal constant COIN_FETCH_GAS = 1_500_000;
    uint256 internal constant COIN_DRIFT_BPS = 100;
    uint256 internal constant COIN_WINDOW = 15 minutes;

    RouteCoins internal coins;
    CoinStakes internal coinStakes;
    CoinFetch internal coinFetch;
    CoinBounties internal coinBounties;
    /// @notice Who the curves' trade fee accrues to in these tests.
    address internal coinFeeRecipient = makeAddr("coinFeeRecipient");

    /// @notice The route-coin numbers a deployment is made with: the spec's (`_specTerms`) unless a test names others,
    ///         as the model's replay does.
    struct CoinTerms {
        uint256 supply;
        uint256 virtualUnb;
        uint256 window;
        uint256 driftBps;
        uint64 defaultDelay;
    }

    function _specTerms() internal pure returns (CoinTerms memory) {
        return CoinTerms(COIN_SUPPLY, COIN_VIRTUAL_UNB, COIN_WINDOW, COIN_DRIFT_BPS, COIN_UNSTAKE_DELAY);
    }

    /// @notice Deploys the set on `usdc`, `unb` and `pool` with the given epoch and domain terms, and returns Settlement
    ///         and Domains: the six from this contract's next nonces.
    function _deployLean(
        IERC20 usdc,
        IERC20 unb,
        IUnbPool pool,
        uint64 epochBlocks,
        bytes memory anchors,
        uint64 escrowWait,
        IIdentityRegistry identity
    ) internal returns (LeanSettlement s, Domains d) {
        return _deployLeanWith(usdc, unb, pool, epochBlocks, anchors, escrowWait, identity, _specTerms());
    }

    /// @notice `_deployLean` with the route-coin numbers `t`.
    function _deployLeanWith(
        IERC20 usdc,
        IERC20 unb,
        IUnbPool pool,
        uint64 epochBlocks,
        bytes memory anchors,
        uint64 escrowWait,
        IIdentityRegistry identity,
        CoinTerms memory t
    ) internal returns (LeanSettlement s, Domains d) {
        uint64 n = vm.getNonce(address(this));
        address settlementAt = vm.computeCreateAddress(address(this), n + 5);
        address fetchAt = vm.computeCreateAddress(address(this), n + 3);
        address bountiesAt = vm.computeCreateAddress(address(this), n + 4);
        d = new Domains(
            LeanSettlement(settlementAt), anchors, escrowWait, epochBlocks, DOMAIN_DEPOSIT, WITNESS_FEE, MINORITY_LOSS
        );
        coins = new RouteCoins(
            RouteCoins.Config({
                unb: unb,
                settlement: ICoinSettlement(settlementAt),
                bounties: bountiesAt,
                feeRecipient: coinFeeRecipient,
                graduation: ICoinGraduation(address(0)), // no graduation: the field goes with RouteCoins' next version
                graduationGas: 0,
                supply: t.supply,
                curveShareBps: COIN_CURVE_SHARE_BPS,
                virtualUnb: t.virtualUnb,
                tradeFeeBps: COIN_TRADE_FEE_BPS,
                snipeStartBps: COIN_SNIPE_START_BPS,
                snipeWindow: COIN_SNIPE_WINDOW
            })
        );
        coinStakes = new CoinStakes(coins, usdc, ICoinSettlement(settlementAt), fetchAt, t.defaultDelay);
        coinFetch = new CoinFetch(
            CoinFetch.Config(
                ICoinSettlement(settlementAt), coins, coinStakes, pool, usdc, COIN_FETCH_GAS, t.driftBps, t.window
            )
        );
        coinBounties = new CoinBounties(
            coins, coinStakes, ICoinSettlement(settlementAt), pool, COIN_LISTER_SHARE_BPS, COIN_USE_CAP_BPS
        );
        s = new LeanSettlement(
            usdc,
            unb,
            epochBlocks,
            pool,
            identity,
            d,
            ICoinFetch(address(coinFetch)),
            ICoinStakes(address(coinStakes)),
            ICoinBounties(address(coinBounties))
        );
        require(address(s) == settlementAt, "LeanStack: Settlement landed elsewhere");
    }
}
