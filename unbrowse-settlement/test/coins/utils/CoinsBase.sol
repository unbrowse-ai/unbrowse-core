// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {UNB} from "../../../src/lean/UNB.sol";
import {RouteCoins} from "../../../src/coins/RouteCoins.sol";
import {ICoinGraduation, ICoinSettlement, CoinState} from "../../../src/coins/ICoins.sol";
import {MockGraduation, MockSettlement} from "./CoinsMocks.sol";

/// @notice Deploys `RouteCoins` over a burnable test UNB, a mock Settlement and a mock graduation, at either the
///         spec's numbers (`protocol/params.toml [route_coin]`) or the Quint model's (`spec/coins/coins.qnt`).
abstract contract CoinsBase is Test {
    // `protocol/params.toml [route_coin]`, in base units and seconds.
    uint256 internal constant SUPPLY = 1_000_000_000 ether; // route_coin.supply
    uint256 internal constant CURVE_SHARE_BPS = 7800; // route_coin.curve_share
    uint256 internal constant VIRTUAL_UNB = 30_000_000 ether; // route_coin.virtual_unb
    uint256 internal constant TRADE_FEE_BPS = 100; // route_coin.trade_fee
    uint256 internal constant SNIPE_START_BPS = 5000; // route_coin.snipe_start
    uint256 internal constant SNIPE_WINDOW = 5 minutes; // route_coin.snipe_window
    uint256 internal constant GRADUATION_GAS = 700_000; // measured need 446,215

    bytes32 internal constant ENTRY = keccak256(abi.encodePacked("unbrowse/content/", "bafy-entry-one"));
    bytes32 internal constant ENTRY2 = keccak256(abi.encodePacked("unbrowse/content/", "bafy-entry-two"));

    UNB internal unb;
    MockSettlement internal settlement;
    MockGraduation internal graduation;
    RouteCoins internal rc;
    /// @dev Every UNB `_fund` has minted on the current deployment: what is not in `totalSupply` was burned.
    uint256 internal _minted;

    address internal lister = makeAddr("lister");
    address internal lister2 = makeAddr("lister2");
    address internal bounties = makeAddr("bounties");
    address internal platform = makeAddr("platform");
    address internal alice = makeAddr("alice");
    address internal bob = makeAddr("bob");
    address internal stranger = makeAddr("stranger");

    function setUp() public virtual {
        vm.warp(1_800_000_000);
        _deploy(SUPPLY, CURVE_SHARE_BPS, VIRTUAL_UNB);
    }

    function _config(uint256 supply, uint256 curveShareBps, uint256 virtualUnb)
        internal
        view
        returns (RouteCoins.Config memory)
    {
        return RouteCoins.Config({
            unb: IERC20(address(unb)),
            settlement: ICoinSettlement(address(settlement)),
            bounties: bounties,
            feeRecipient: platform,
            graduation: ICoinGraduation(address(graduation)),
            graduationGas: GRADUATION_GAS,
            supply: supply,
            curveShareBps: curveShareBps,
            virtualUnb: virtualUnb,
            tradeFeeBps: TRADE_FEE_BPS,
            snipeStartBps: SNIPE_START_BPS,
            snipeWindow: SNIPE_WINDOW
        });
    }

    function _deploy(uint256 supply, uint256 curveShareBps, uint256 virtualUnb) internal {
        unb = new UNB();
        _minted = 0;
        settlement = new MockSettlement();
        graduation = new MockGraduation();
        rc = new RouteCoins(_config(supply, curveShareBps, virtualUnb));
        graduation.wire(address(rc), IERC20(address(unb)));
        settlement.setEntry(ENTRY, lister, true);
        settlement.setEntry(ENTRY2, lister2, true);
        for (uint256 i; i < 6; ++i) {
            address who = [lister, lister2, bounties, alice, bob, stranger][i];
            vm.prank(who);
            unb.approve(address(rc), type(uint256).max);
        }
    }

    /// @dev The block's timestamp as the VM holds it. Under via-IR a function may cache `block.timestamp` across
    ///      `vm.warp`, so tests read and move time only through these two.
    function _now() internal view returns (uint256) {
        return vm.getBlockTimestamp();
    }

    function _warpBy(uint256 dt) internal {
        vm.warp(_now() + dt);
    }

    function _fund(address who, uint256 amount) internal {
        unb.faucet(who, amount);
        _minted += amount;
    }

    function _launch(address who, bytes32 entryId, uint256 unbIn) internal returns (address coin, uint256 out) {
        _fund(who, unbIn);
        vm.prank(who);
        (coin, out) = rc.launch(entryId, unbIn, 0, _now(), who);
    }

    function _buy(address who, address coin, uint256 unbIn) internal returns (uint256 out) {
        _fund(who, unbIn);
        vm.prank(who);
        out = rc.buy(coin, unbIn, 0, _now(), who);
    }

    function _sell(address who, address coin, uint256 coinsIn) internal returns (uint256 out) {
        vm.startPrank(who);
        IERC20(coin).approve(address(rc), coinsIn);
        out = rc.sell(coin, coinsIn, 0, _now(), who);
        vm.stopPrank();
    }

    function _reserves(address coin) internal view returns (uint256 unbReserve, uint256 coinReserve) {
        (,, unbReserve, coinReserve) = rc.curveOf(coin);
    }

    function _state(address coin) internal view returns (CoinState) {
        return rc.stateOf(coin);
    }

    /// @dev The effective reserves, virtual parts included.
    function _effective(address coin) internal view returns (uint256 ur, uint256 cr) {
        (uint256 u, uint256 c) = _reserves(coin);
        return (u + rc.VIRTUAL_UNB(), c + rc.VIRTUAL_COINS());
    }

    /// @dev The UNB a buy needs to take every coin left for sale, now, with a margin.
    function _fillAmount(address coin) internal view returns (uint256) {
        (, uint256 c) = _reserves(coin);
        return rc.quoteUnbForCoins(coin, c - rc.HELD()) + 1 ether;
    }
}
