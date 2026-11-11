// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {UNB} from "../../../src/lean/UNB.sol";
import {RouteCoins} from "../../../src/coins/RouteCoins.sol";
import {CoinStakes} from "../../../src/coins/CoinStakes.sol";
import {CoinFetch} from "../../../src/coins/CoinFetch.sol";
import {CoinBounties} from "../../../src/coins/CoinBounties.sol";
import {ICoinGraduation, ICoinSettlement, ICoinStakes} from "../../../src/coins/ICoins.sol";
import {MockGraduation, MockSettlement} from "./CoinsMocks.sol";
import {MockUnbPool, MockUSDC} from "./StackMocks.sol";

/// @notice The four coin contracts wired as a deployment wires them (each later one checks it is the one named), over a
///         burnable test UNB, a 6-decimal USDC, a mock Settlement, a mock graduation and a mock UNB pool. `_pay` plays
///         Settlement's claim of a counting passed line in the order stage B should keep (`src/coins/README.md`):
///         `CoinBounties.onCountingLine`, then the route share to `CoinFetch.onLine`, then `CoinStakes.noteLine`.
abstract contract StackBase is Test {
    struct Scale {
        uint256 supply;
        uint256 virtualUnb;
        uint256 poolUsdc;
        uint256 poolUnb;
        uint64 defaultDelay;
        uint256 window;
        uint256 driftBps;
        uint256 fetchGas;
        uint256 linePrice;
    }

    uint256 internal constant ROUTE_BPS = 6500; // fees.contributor
    uint256 internal constant LISTER_SHARE_BPS = 5000; // route_coin.bounty_lister_share
    uint256 internal constant USE_CAP_BPS = 500; // route_coin.bounty_use_cap
    uint256 internal constant DAY = 1 days;

    UNB internal unb;
    MockUSDC internal usdc;
    MockSettlement internal settlement;
    MockGraduation internal graduation;
    MockUnbPool internal pool;
    RouteCoins internal rc;
    CoinStakes internal stakes;
    CoinFetch internal fetch;
    CoinBounties internal bounties;
    Scale internal scale;

    address internal platform = makeAddr("platform");
    /// @dev USDC each payer has paid for lines, as Settlement would have taken it.
    mapping(address => uint256) internal paidBy;
    uint256 internal minted;

    /// @dev The Quint model's numbers (`spec/coins/coins.qnt`): one base unit is one model unit, a minute is 60 s.
    function _modelScale() internal pure returns (Scale memory) {
        return Scale(1_000_000, 3000, 100_000, 100_000, 1 days, 5 minutes, 100, 1_500_000, 100);
    }

    /// @dev The spec's numbers: 1e9 coins of 18 decimals, 30M UNB virtual, a UNB pool of 1M USDC against 100M UNB, a
    ///      line of 0.01 USDC, and the fetch's proposed window and drift (15 minutes, 1%).
    function _specScale() internal pure returns (Scale memory) {
        return Scale(
            1_000_000_000 ether,
            30_000_000 ether,
            1_000_000e6,
            100_000_000 ether,
            1 days,
            15 minutes,
            100,
            1_500_000,
            10_000
        );
    }

    function _deployStack(Scale memory s) internal {
        scale = s;
        unb = new UNB();
        usdc = new MockUSDC();
        settlement = new MockSettlement();
        graduation = new MockGraduation();
        pool = new MockUnbPool(IERC20(address(usdc)), IERC20(address(unb)));
        minted = 0;
        uint256 n = vm.getNonce(address(this));
        address fetchAt = vm.computeCreateAddress(address(this), n + 2);
        address bountiesAt = vm.computeCreateAddress(address(this), n + 3);
        rc = new RouteCoins(
            RouteCoins.Config({
                unb: IERC20(address(unb)),
                settlement: ICoinSettlement(address(settlement)),
                bounties: bountiesAt,
                feeRecipient: platform,
                graduation: ICoinGraduation(address(graduation)),
                graduationGas: 700_000, // measured need 446,215
                supply: s.supply,
                curveShareBps: 7800,
                virtualUnb: s.virtualUnb,
                tradeFeeBps: 100,
                snipeStartBps: 5000,
                snipeWindow: 5 minutes
            })
        );
        stakes = new CoinStakes(rc, IERC20(address(usdc)), settlement, fetchAt, s.defaultDelay);
        fetch = new CoinFetch(
            CoinFetch.Config(settlement, rc, stakes, pool, IERC20(address(usdc)), s.fetchGas, s.driftBps, s.window)
        );
        bounties = new CoinBounties(rc, stakes, settlement, pool, LISTER_SHARE_BPS, USE_CAP_BPS);
        assertEq(address(fetch), fetchAt);
        assertEq(address(bounties), bountiesAt);
        graduation.wire(address(rc), IERC20(address(unb)));
        _mintUnb(address(pool), s.poolUnb);
        usdc.mint(address(pool), s.poolUsdc);
        pool.seed(s.poolUsdc, s.poolUnb);
    }

    // ─────────────────────────────────────────────────────────────── time

    function _now() internal view returns (uint256) {
        return vm.getBlockTimestamp();
    }

    /// @dev Time passes a block a second (at least one), as on a chain: the fetch's settled price is block-based.
    function _warpBy(uint256 dt) internal {
        vm.warp(_now() + dt);
        vm.roll(vm.getBlockNumber() + (dt == 0 ? 1 : dt));
    }

    function _tickMinutes(uint256 m) internal {
        _warpBy(m * 60);
    }

    // ─────────────────────────────────────────────────────────────── entries, wallets, trades

    function _list(bytes32 entryId, address lister, bytes32 site) internal {
        settlement.setEntry(entryId, lister, true);
        settlement.setSite(entryId, site);
    }

    function _mintUnb(address to, uint256 amount) internal {
        unb.faucet(to, amount);
        minted += amount;
    }

    function _fundUnb(address who, uint256 amount) internal {
        _mintUnb(who, amount);
        vm.startPrank(who);
        unb.approve(address(rc), type(uint256).max);
        unb.approve(address(bounties), type(uint256).max);
        vm.stopPrank();
    }

    function _launch(address who, bytes32 entryId, uint256 unbIn) internal returns (address coin) {
        _fundUnb(who, unbIn);
        vm.prank(who);
        (coin,) = rc.launch(entryId, unbIn, 0, _now(), who);
    }

    function _buy(address who, address coin, uint256 unbIn) internal returns (uint256 out) {
        _fundUnb(who, unbIn);
        vm.prank(who);
        out = rc.buy(coin, unbIn, 0, _now(), who);
    }

    function _sellAll(address who, address coin) internal returns (uint256 out) {
        uint256 n = IERC20(coin).balanceOf(who);
        vm.startPrank(who);
        IERC20(coin).approve(address(rc), n);
        out = rc.sell(coin, n, 0, _now(), who);
        vm.stopPrank();
    }

    function _stakeAll(address who, address coin, uint64 delay) internal {
        uint256 n = IERC20(coin).balanceOf(who);
        vm.startPrank(who);
        IERC20(coin).approve(address(stakes), n);
        stakes.stake(coin, n, delay);
        vm.stopPrank();
    }

    // ─────────────────────────────────────────────────────────────── Settlement's claim

    /// @dev `n` counting passed lines of `scale.linePrice` on `entryId`, paid by `payer` and served by `server`, claimed
    ///      in one batch: the route's 65% goes to the fetch; the site's 30% and the burn's 5% stay with Settlement.
    function _pay(bytes32 entryId, address payer, address server, uint256 n) internal {
        uint256 paid = n * scale.linePrice;
        uint256 route = n * (scale.linePrice * ROUTE_BPS / 10_000);
        paidBy[payer] += paid;
        vm.startPrank(address(settlement));
        bounties.onCountingLine(entryId, payer, paid);
        usdc.mint(address(fetch), route);
        fetch.onLine(entryId, payer, route);
        stakes.noteLine(entryId, payer, server, settlement.epoch(), true, true);
        vm.stopPrank();
    }

    /// @dev A failed line within the free-failure cap: it pays nobody, and only marks the payer's own latest call.
    function _fail(bytes32 entryId, address payer, address server) internal {
        uint64 ep = settlement.epoch(); // read first: an argument's call would spend the prank
        vm.prank(address(settlement));
        stakes.noteLine(entryId, payer, server, ep, false, true);
    }

    // ─────────────────────────────────────────────────────────────── reading

    function _staked(address coin, address who) internal view returns (uint256 total) {
        ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, who);
        for (uint256 i; i < lots.length; ++i) {
            total += lots[i].earning + lots[i].pending + lots[i].unstaking;
        }
    }

    /// @dev Coins a wallet has of `coin`, held or staked, as the model's `coinsOf` counts them.
    function _coinsOf(address coin, address who) internal view returns (uint256) {
        return IERC20(coin).balanceOf(who) + _staked(coin, who);
    }

    function _owedUsdc(address coin, address who) internal view returns (uint256 u) {
        (u,,) = stakes.owedOf(coin, who);
    }

    function _lot(address coin, address who, uint64 delay) internal view returns (ICoinStakes.Lot memory l) {
        ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, who);
        for (uint256 i; i < lots.length; ++i) {
            if (lots[i].delay == delay) return lots[i];
        }
    }

    function _reserves(address coin) internal view returns (uint256 u, uint256 c) {
        (,, u, c) = rc.curveOf(coin);
    }
}
