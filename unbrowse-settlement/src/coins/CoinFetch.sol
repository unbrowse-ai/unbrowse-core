// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {ReentrancyGuardTransient} from "@openzeppelin/contracts/utils/ReentrancyGuardTransient.sol";
import {IUnbPool} from "../lean/IUnbPool.sol";
import {CoinState, ICoinFetch, ICoinGraduationPool, ICoinSettlement, ICoinStakes, IRouteCoins} from "./ICoins.sol";

/// @title What a claimed line pays the route (`coin.fetch-pays`, `coin.fetch-buys`, `coin.fetch-stakes`, `coin.split`)
/// @notice Settlement sends the route's share of a claimed line here and calls `onLine`. The share first pays the stake
///         that was there before it (`CoinStakes.payHolders`: the staked, checked, earning coins' part of the fixed
///         supply). The rest is swapped to UNB in the UNB pool and buys the entry's coin for the payer, staked for it in
///         its fetch-delay lot. A buy that can't run now (an unsteady pool, a curve that is sold out or graduated, a
///         price that has run ahead of its time-weighted mean, a pool that fails or burns its gas) parks the USDC for
///         (coin, payer), and anyone may complete it later; it always ends staked for the payer. An entry with no coin,
///         or a part too small to buy anything, is owed to the entry's credited contributor, who pulls it.
/// @dev The swap and the buy run as one call to this contract with a fixed gas allowance, so any failure unwinds both
///      and leaves the USDC here. A claim that can't give that allowance reverts whole (`LowGas`), as Settlement's own
///      swap does: an estimate, which finds the least gas that succeeds, then always covers the buy instead of finding
///      the cheaper path that parks it.
contract CoinFetch is ICoinFetch, ReentrancyGuardTransient {
    using SafeERC20 for IERC20;

    /// @param fetchGas the gas the swap, buy and stake get together inside a claim.
    /// @param maxDriftBps how far the coin's price may stand above its time-weighted mean for a fetch to buy.
    /// @param window the seconds that mean covers at least; no shorter than the snipe window, so a fetch never pays
    ///        the snipe tax.
    struct Config {
        ICoinSettlement settlement;
        IRouteCoins coins;
        ICoinStakes stakes;
        IUnbPool pool;
        IERC20 usdc;
        uint256 fetchGas;
        uint256 maxDriftBps;
        uint256 window;
    }

    /// @dev Two marks of a coin's price cumulative, a window or more apart (as `Twap` keeps its anchors).
    struct Anchor {
        uint256 cum0;
        uint64 t0;
        uint64 t1;
        uint256 cum1;
    }

    /// @notice Why a buy did not run now. `TooSmall` is owed to the contributor; every other reason parks.
    enum Why {
        NotTrading,
        Unsteady,
        TooSmall,
        Drift,
        PoolFailed
    }

    uint256 private constant BPS = 10_000;
    /// @notice Bounds on the deployment's numbers.
    uint256 public constant MIN_FETCH_GAS = 300_000;
    uint256 public constant MAX_FETCH_GAS = 10_000_000;
    uint256 public constant MAX_DRIFT_LIMIT_BPS = 1000;
    uint256 public constant MAX_WINDOW = 1 days;

    ICoinSettlement public immutable SETTLEMENT;
    IRouteCoins public immutable COINS;
    ICoinStakes public immutable STAKES;
    IUnbPool public immutable POOL;
    IERC20 public immutable USDC;
    IERC20 public immutable UNB;
    uint256 public immutable FETCH_GAS;
    uint256 public immutable MAX_DRIFT_BPS;
    uint256 public immutable WINDOW;

    mapping(address coin => mapping(address payer => uint256)) public parked;
    mapping(address contributor => uint256) public owedOf;
    /// @notice Every USDC this contract holds for someone: parked buys plus what contributors are owed.
    uint256 public accounted;
    mapping(address coin => Anchor) private _anchors;

    error ZeroAddress();
    error BadConfig();
    error NotSettlement();
    error NotSelf();
    error NotFunded();
    error LowGas();
    error NothingParked();
    error NothingOwed();
    error Refused(Why why);
    error NotWired(address named);

    constructor(Config memory cfg) {
        if (
            address(cfg.settlement) == address(0) || address(cfg.coins) == address(0)
                || address(cfg.stakes) == address(0) || address(cfg.pool) == address(0)
                || address(cfg.usdc) == address(0)
        ) revert ZeroAddress();
        if (cfg.pool.usdc() != address(cfg.usdc) || cfg.pool.unb() != cfg.coins.UNB()) revert BadConfig();
        // The stakes contract names this fetch, and all of them read one deployment.
        if (cfg.stakes.FETCH() != address(this)) revert NotWired(cfg.stakes.FETCH());
        if (address(cfg.stakes.COINS()) != address(cfg.coins)) revert NotWired(address(cfg.stakes.COINS()));
        if (address(cfg.stakes.USDC()) != address(cfg.usdc)) revert NotWired(address(cfg.stakes.USDC()));
        if (address(cfg.stakes.SETTLEMENT()) != address(cfg.settlement)) {
            revert NotWired(address(cfg.stakes.SETTLEMENT()));
        }
        if (address(cfg.coins.SETTLEMENT()) != address(cfg.settlement)) {
            revert NotWired(address(cfg.coins.SETTLEMENT()));
        }
        if (cfg.window < cfg.coins.SNIPE_WINDOW() || cfg.window == 0 || cfg.window > MAX_WINDOW) revert BadConfig();
        if (cfg.fetchGas < MIN_FETCH_GAS || cfg.fetchGas > MAX_FETCH_GAS) revert BadConfig();
        if (cfg.maxDriftBps == 0 || cfg.maxDriftBps > MAX_DRIFT_LIMIT_BPS) revert BadConfig();
        SETTLEMENT = cfg.settlement;
        COINS = cfg.coins;
        STAKES = cfg.stakes;
        POOL = cfg.pool;
        USDC = cfg.usdc;
        UNB = IERC20(cfg.coins.UNB());
        FETCH_GAS = cfg.fetchGas;
        MAX_DRIFT_BPS = cfg.maxDriftBps;
        WINDOW = cfg.window;
    }

    // ─────────────────────────────────────────────────────────────── Settlement's hook

    /// @inheritdoc ICoinFetch
    function onLine(bytes32 entryId, address payer, uint256 usdc) external nonReentrant {
        if (msg.sender != address(SETTLEMENT)) revert NotSettlement();
        if (payer == address(0)) revert ZeroAddress();
        if (usdc == 0) return;
        uint256 held = USDC.balanceOf(address(this));
        if (held < accounted || usdc > held - accounted) revert NotFunded();
        address coin = COINS.coinOf(entryId);
        uint256 toHolders;
        uint256 coins;
        if (coin == address(0)) {
            _oweContributor(entryId, payer, usdc);
        } else {
            toHolders = _payHolders(coin, usdc);
            if (usdc > toHolders) coins = _buyOrPark(entryId, coin, payer, usdc - toHolders);
        }
        emit LinePaid(entryId, payer, usdc, toHolders, coins);
    }

    // ─────────────────────────────────────────────────────────────── anyone

    /// @inheritdoc ICoinFetch
    /// @dev Anyone may complete a parked buy, but only the payer at a price above the settled one (audit round 2 H-2):
    ///      a third party can't complete right after its own push, so it can't sandwich the buy in one transaction; to
    ///      buy ahead of it, it must hold the position two blocks, in the open. The payer completes within the drift.
    function completeBuy(address coin, address payer) external nonReentrant returns (uint256 coins) {
        uint256 amount = parked[coin][payer];
        if (amount == 0) revert NothingParked();
        if (msg.sender != payer && COINS.priceOf(coin) > COINS.settledPriceOf(coin)) revert Refused(Why.Drift);
        parked[coin][payer] = 0;
        accounted -= amount;
        _poke(coin);
        // A buy that still can't run reverts here, and the USDC stays parked.
        coins = this.buyFor(coin, payer, amount);
        emit BuyCompleted(coin, payer, amount, coins);
    }

    /// @inheritdoc ICoinFetch
    function poke(address coin) external nonReentrant {
        _poke(coin);
    }

    /// @inheritdoc ICoinFetch
    function withdraw() external nonReentrant returns (uint256 usdc) {
        usdc = owedOf[msg.sender];
        if (usdc == 0) revert NothingOwed();
        owedOf[msg.sender] = 0;
        accounted -= usdc;
        USDC.safeTransfer(msg.sender, usdc);
        emit ContributorPaid(msg.sender, usdc);
    }

    /// @notice The swap, the buy and the stake for `payer`, as one call this contract makes to itself, so that any
    ///         failure unwinds all three. Reverts `Refused(why)` when the buy should not run now.
    function buyFor(address coin, address payer, uint256 usdcIn) external returns (uint256 coins) {
        if (msg.sender != address(this)) revert NotSelf();
        // A sold-out coin waits for its graduation (anyone's trade or `graduate` retries it); a graduated one buys in
        // its pool through `RouteCoins` (audit Medium 2).
        CoinState state = COINS.stateOf(coin);
        if (state != CoinState.Trading && state != CoinState.Graduated) revert Refused(Why.NotTrading);
        uint256 unbOut = _steadyQuote(usdcIn);
        if (unbOut == 0) revert Refused(_spotQuote(usdcIn) == 0 ? Why.TooSmall : Why.Unsteady);
        (uint256 quoted,,,) = COINS.quoteBuy(coin, unbOut);
        if (quoted == 0) revert Refused(Why.TooSmall);
        if (!_steadyPrice(coin)) revert Refused(Why.Drift);
        coins = _buyAndStake(coin, payer, _swap(usdcIn, unbOut));
    }

    // ─────────────────────────────────────────────────────────────── views

    /// @notice The coin's time-weighted price over at least `WINDOW` seconds and the price now, or (0, price) when it
    ///         has no reference a window old yet. A fetch buys only when the price is at most `MAX_DRIFT_BPS` above it.
    ///         The record is the curve's, or the pool's once graduated (`IRouteCoins.observe`).
    function referenceOf(address coin) public view returns (uint256 mean, uint256 spot) {
        spot = COINS.priceOf(coin);
        uint256 nowT = block.timestamp;
        // The record has not moved for a window: over all of it the record grew at one rate, which is its mean. On the
        // curve that rate is the price itself; in the pool it is the record's held value, which a push the pool's own
        // record hasn't sampled twice can't move (`CoinGraduation.observe`).
        if (nowT - COINS.lastTradeAt(coin) >= WINDOW) {
            if (COINS.stateOf(coin) != CoinState.Graduated) return (spot, spot);
            (, uint256 rate,,) = ICoinGraduationPool(address(COINS.GRADUATION())).recordOf(coin);
            return (rate, spot);
        }
        Anchor storage a = _anchors[coin];
        (uint256 cum, uint256 t) = nowT - a.t1 >= WINDOW ? (a.cum1, uint256(a.t1)) : (a.cum0, uint256(a.t0));
        if (t == 0 || nowT - t < WINDOW) return (0, spot);
        mean = (COINS.observe(coin) - cum) / (nowT - t);
    }

    // ─────────────────────────────────────────────────────────────── internals

    function _payHolders(address coin, uint256 usdc) private returns (uint256 toHolders) {
        USDC.forceApprove(address(STAKES), usdc);
        toHolders = STAKES.payHolders(coin, usdc);
        USDC.forceApprove(address(STAKES), 0);
    }

    /// @dev Inside a claim: the buy gets all of `FETCH_GAS` or the claim reverts whole; a buy that fails within it
    ///      (whatever the pool or the curve does, gas burned included) parks or is owed, and the claim goes on.
    function _buyOrPark(bytes32 entryId, address coin, address payer, uint256 usdc) private returns (uint256) {
        _poke(coin);
        if (gasleft() < FETCH_GAS + FETCH_GAS / 32) revert LowGas();
        try this.buyFor{gas: FETCH_GAS}(coin, payer, usdc) returns (uint256 coins) {
            return coins;
        } catch (bytes memory reason) {
            if (reason.length == 36 && bytes4(reason) == Refused.selector && uint8(reason[35]) == uint8(Why.TooSmall)) {
                _oweContributor(entryId, payer, usdc);
            } else {
                parked[coin][payer] += usdc;
                accounted += usdc;
                emit BuyParked(coin, payer, usdc);
            }
            return 0;
        }
    }

    /// @dev `coin.split`: what can't buy is the credited contributor's. An entry with no contributor has nobody to owe,
    ///      so its share waits parked at the address its coin will have.
    function _oweContributor(bytes32 entryId, address payer, uint256 usdc) private {
        (address contributor,,,) = SETTLEMENT.entry(entryId);
        accounted += usdc;
        if (contributor == address(0)) {
            address coin = COINS.predict(entryId);
            parked[coin][payer] += usdc;
            emit BuyParked(coin, payer, usdc);
        } else {
            owedOf[contributor] += usdc;
            emit ContributorOwed(entryId, contributor, usdc);
        }
    }

    /// @dev Moves the coin's anchors on, at most once a window: the newer becomes the older and now the newer.
    function _poke(address coin) private {
        if (COINS.stateOf(coin) == CoinState.None) return;
        Anchor storage a = _anchors[coin];
        uint64 nowT = uint64(block.timestamp);
        if (a.t1 == 0) {
            (a.cum1, a.t1) = (COINS.observe(coin), nowT);
        } else if (nowT - a.t1 >= WINDOW) {
            (a.cum0, a.t0) = (a.cum1, a.t1);
            (a.cum1, a.t1) = (COINS.observe(coin), nowT);
        }
    }

    /// @dev The sandwich bound (brief Part 3 item 4, audit round 2 H-2): a fetch buys only at a price within
    ///      `MAX_DRIFT_BPS`, up or down, of both the coin's time-weighted mean over the window and its settled price, the
    ///      price at the end of the block two before this one (`IRouteCoins.settledPriceOf`), which no trade in this
    ///      block or the last can move. So a push in one transaction, one block or two takes the price no further than
    ///      the drift from where it stood before them, whatever the mean says; and a fast move either way waits until
    ///      the mean has caught up. A coin younger than a window, one nobody marked a window ago while it traded, and one
    ///      graduated in this block or the last have no reference and wait.
    function _steadyPrice(address coin) private view returns (bool) {
        (uint256 mean, uint256 spot) = referenceOf(coin);
        return _within(spot, mean) && _within(spot, COINS.settledPriceOf(coin));
    }

    function _within(uint256 price, uint256 ref) private view returns (bool) {
        return ref != 0 && price * BPS <= ref * (BPS + MAX_DRIFT_BPS) && price * BPS >= ref * (BPS - MAX_DRIFT_BPS);
    }

    function _steadyQuote(uint256 usdcIn) private view returns (uint256) {
        try POOL.steadyQuoteUnbOut(usdcIn) returns (uint256 q) {
            return q;
        } catch {
            revert Refused(Why.PoolFailed);
        }
    }

    /// @dev Only to tell a part too small to buy anything from a pool that is unsteady: never a bound on a swap.
    function _spotQuote(uint256 usdcIn) private view returns (uint256) {
        try POOL.quoteUnbOut(usdcIn) returns (uint256 q) {
            return q;
        } catch {
            revert Refused(Why.PoolFailed);
        }
    }

    /// @dev USDC to UNB at no less than the steady quote; the pool must take exactly `usdcIn` and pay at least that.
    function _swap(uint256 usdcIn, uint256 minUnb) private returns (uint256 got) {
        uint256 usdcBefore = USDC.balanceOf(address(this));
        uint256 unbBefore = UNB.balanceOf(address(this));
        USDC.forceApprove(address(POOL), usdcIn);
        try POOL.swapUsdcForUnb(usdcIn, minUnb, address(this)) returns (uint256) {}
        catch {
            revert Refused(Why.PoolFailed);
        }
        USDC.forceApprove(address(POOL), 0);
        got = UNB.balanceOf(address(this)) - unbBefore;
        if (USDC.balanceOf(address(this)) + usdcIn != usdcBefore || got < minUnb) revert Refused(Why.PoolFailed);
    }

    /// @dev Buys with `unbIn` at no fewer coins than the curve quotes now (nothing can move it in between), stakes them
    ///      for `payer`, and returns to `payer` any UNB the buy that sells the curve out did not need.
    function _buyAndStake(address coin, address payer, uint256 unbIn) private returns (uint256 coins) {
        (uint256 least,,,) = COINS.quoteBuy(coin, unbIn);
        uint256 unbBefore = UNB.balanceOf(address(this));
        UNB.forceApprove(address(COINS), unbIn);
        coins = COINS.buy(coin, unbIn, least, block.timestamp, address(this));
        UNB.forceApprove(address(COINS), 0);
        uint256 left = unbIn - (unbBefore - UNB.balanceOf(address(this)));
        if (left != 0) UNB.safeTransfer(payer, left);
        IERC20(coin).forceApprove(address(STAKES), coins);
        STAKES.stakeFor(coin, payer, coins);
        IERC20(coin).forceApprove(address(STAKES), 0);
    }
}
