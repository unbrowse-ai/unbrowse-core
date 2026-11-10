// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {Clones} from "@openzeppelin/contracts/proxy/Clones.sol";
import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";
import {ReentrancyGuardTransient} from "@openzeppelin/contracts/utils/ReentrancyGuardTransient.sol";
import {CoinMath} from "./CoinMath.sol";
import {RouteCoin} from "./RouteCoin.sol";
import {CoinState, ICoinGraduation, ICoinSettlement, IRouteCoins} from "./ICoins.sol";

/// @dev UNB as an ERC-20 its holder can burn (`UNB.sol`'s `ERC20Burnable`).
interface IUnbBurn {
    function burn(uint256 amount) external;
}

/// @title Route coins: the factory and every coin's curve (`coin.per-entry`, `coin.launch`, `coin.curve`,
///        `coin.snipe-tax`, `coin.no-expiry`, `build.clank`)
/// @notice One contract holds every coin's curve. A launch deploys the entry's coin, opens its curve and makes its
///         first buy in one transaction, so nothing exists on chain for an entry before it launches. Each coin trades
///         against UNB on a constant-product curve with virtual reserves (`CoinMath`); every trade names a deadline and
///         the least it accepts (CL-03) and pays the trade fee, and a buy within the snipe window pays a falling snipe
///         tax, burned. When the curve's last coin for sale is bought it is `SoldOut`, and graduation is tried in that
///         same buy; anyone may retry it. There is no owner, admin, pause, expiry or refund: nothing moves a curve's
///         reserves but a trade or graduation, and graduation pays nobody (CL-02).
/// @dev Reserves are counted here, never read from balances, so tokens sent unasked change nothing. Every number of
///      `route_coin.*` is a constructor immutable (brief Q10), so a test can deploy at the Quint model's numbers.
contract RouteCoins is IRouteCoins, ReentrancyGuardTransient {
    using SafeERC20 for IERC20;

    /// @notice A deployment's addresses and `route_coin.*` numbers.
    /// @param graduation zero exactly when nothing is held back (`curveShareBps == 10_000`): such a curve never sells
    ///        out, so it never graduates.
    /// @param graduationGas the gas the buy that sells a curve out forwards to graduation.
    struct Config {
        IERC20 unb;
        ICoinSettlement settlement;
        address bounties;
        address feeRecipient;
        ICoinGraduation graduation;
        uint256 graduationGas;
        uint256 supply;
        uint256 curveShareBps;
        uint256 virtualUnb;
        uint256 tradeFeeBps;
        uint256 snipeStartBps;
        uint256 snipeWindow;
    }

    /// @dev A coin's curve. `unb` and `coins` are real reserves: `unb` is every buy's net less every sale's gross, the
    ///      only UNB a sale is paid from; `coins` includes the held-back coins. `cumulative` is ∫ price dt up to
    ///      `observedAt`.
    struct Curve {
        uint256 unb;
        uint256 coins;
        uint256 cumulative;
        uint64 launchedAt;
        uint64 observedAt;
        CoinState state;
    }

    uint256 private constant BPS = 10_000;
    address private constant DEAD = 0x000000000000000000000000000000000000dEaD;

    address public immutable UNB;
    ICoinSettlement public immutable SETTLEMENT;
    address public immutable BOUNTIES;
    address public immutable FEE_RECIPIENT;
    ICoinGraduation public immutable GRADUATION;
    uint256 public immutable GRADUATION_GAS;
    address public immutable IMPLEMENTATION;
    uint256 public immutable SUPPLY;
    uint256 public immutable HELD;
    uint256 public immutable VIRTUAL_UNB;
    uint256 public immutable VIRTUAL_COINS;
    uint256 public immutable TRADE_FEE_BPS;
    uint256 public immutable SNIPE_START_BPS;
    uint256 public immutable SNIPE_WINDOW;

    mapping(address coin => Curve) private _curves;
    mapping(bytes32 entryId => address coin) public coinOf;
    mapping(address recipient => uint256) public feesOf;

    error ZeroAddress();
    error ZeroAmount();
    error BadConfig();
    error PastDeadline();
    error NotLive(bytes32 entryId);
    error NotLauncher();
    error AlreadyLaunched();
    error WrongState(CoinState state);
    error NothingBought();
    error NothingSold();
    error Slippage(uint256 got, uint256 least);
    error UnbNotReceived(uint256 expected, uint256 received);
    error LowGas();
    error NotSelf();
    error NothingToWithdraw();

    constructor(Config memory cfg) {
        if (
            address(cfg.unb) == address(0) || address(cfg.settlement) == address(0) || cfg.bounties == address(0)
                || cfg.feeRecipient == address(0)
        ) revert ZeroAddress();
        // A curve sells more than it holds back (so `supply − 2·held > 0`), and the fee and tax leave a buy some UNB.
        if (cfg.curveShareBps <= BPS / 2 || cfg.curveShareBps > BPS) revert BadConfig();
        if (cfg.supply == 0 || cfg.supply > type(uint128).max) revert BadConfig();
        if (cfg.virtualUnb == 0 || cfg.virtualUnb > type(uint128).max) revert BadConfig();
        if (cfg.tradeFeeBps + cfg.snipeStartBps >= BPS) revert BadConfig();
        uint256 held = CoinMath.heldOf(cfg.supply, cfg.curveShareBps);
        if ((held == 0) != (address(cfg.graduation) == address(0))) revert BadConfig();
        if (held != 0 && cfg.graduationGas == 0) revert BadConfig();

        UNB = address(cfg.unb);
        SETTLEMENT = cfg.settlement;
        BOUNTIES = cfg.bounties;
        FEE_RECIPIENT = cfg.feeRecipient;
        GRADUATION = cfg.graduation;
        GRADUATION_GAS = cfg.graduationGas;
        SUPPLY = cfg.supply;
        HELD = held;
        VIRTUAL_UNB = cfg.virtualUnb;
        VIRTUAL_COINS = held == 0 ? 0 : CoinMath.virtualCoinsOf(cfg.supply, held);
        TRADE_FEE_BPS = cfg.tradeFeeBps;
        SNIPE_START_BPS = cfg.snipeStartBps;
        SNIPE_WINDOW = cfg.snipeWindow;
        IMPLEMENTATION = address(new RouteCoin());
    }

    // ─────────────────────────────────────────────────────────────── launch, trade, graduate

    /// @inheritdoc IRouteCoins
    function launch(bytes32 entryId, uint256 unbIn, uint256 minCoins, uint256 deadline, address to)
        external
        nonReentrant
        returns (address coin, uint256 coinsOut)
    {
        _checkDeadline(deadline);
        _checkLauncher(entryId);
        if (coinOf[entryId] != address(0)) revert AlreadyLaunched();
        coin = Clones.cloneDeterministicWithImmutableArgs(IMPLEMENTATION, abi.encode(entryId), entryId);
        coinOf[entryId] = coin;
        Curve storage c = _curves[coin];
        c.coins = SUPPLY;
        c.launchedAt = uint64(block.timestamp);
        c.observedAt = uint64(block.timestamp);
        c.state = CoinState.Trading;
        RouteCoin(coin).initialize(SUPPLY);
        emit Launched(entryId, coin, msg.sender);
        coinsOut = _buy(coin, c, unbIn, minCoins, to, 0);
    }

    /// @inheritdoc IRouteCoins
    function buy(address coin, uint256 unbIn, uint256 minCoins, uint256 deadline, address to)
        external
        nonReentrant
        returns (uint256 coinsOut)
    {
        _checkDeadline(deadline);
        coinsOut = _buy(coin, _trading(coin), unbIn, minCoins, to, snipeTaxBps(coin));
    }

    /// @inheritdoc IRouteCoins
    function sell(address coin, uint256 coinsIn, uint256 minUnbOut, uint256 deadline, address to)
        external
        nonReentrant
        returns (uint256 unbOut)
    {
        _checkDeadline(deadline);
        if (to == address(0)) revert ZeroAddress();
        if (coinsIn == 0) revert ZeroAmount();
        Curve storage c = _trading(coin);
        (uint256 out, uint256 fee, uint256 gross) =
            CoinMath.quoteSell(c.unb + VIRTUAL_UNB, c.coins + VIRTUAL_COINS, c.unb, coinsIn, TRADE_FEE_BPS);
        if (out == 0) revert NothingSold();
        if (out < minUnbOut) revert Slippage(out, minUnbOut);
        _observe(c);
        c.unb -= gross;
        c.coins += coinsIn;
        _accrueFee(fee);
        IERC20(coin).safeTransferFrom(msg.sender, address(this), coinsIn);
        IERC20(UNB).safeTransfer(to, out);
        emit Sold(coin, msg.sender, to, coinsIn, out, fee, c.unb, c.coins);
        return out;
    }

    /// @inheritdoc IRouteCoins
    function graduate(address coin) external nonReentrant {
        _graduate(coin);
    }

    /// @notice Graduation as the filling buy tries it: a call to itself, so a failure unwinds only the graduation.
    function graduateFromBuy(address coin) external {
        if (msg.sender != address(this)) revert NotSelf();
        _graduate(coin);
    }

    /// @inheritdoc IRouteCoins
    function withdrawFees() external nonReentrant returns (uint256 amount) {
        amount = feesOf[msg.sender];
        if (amount == 0) revert NothingToWithdraw();
        feesOf[msg.sender] = 0;
        IERC20(UNB).safeTransfer(msg.sender, amount);
        emit FeesWithdrawn(msg.sender, amount);
    }

    // ─────────────────────────────────────────────────────────────── views

    /// @inheritdoc IRouteCoins
    function predict(bytes32 entryId) public view returns (address) {
        return Clones.predictDeterministicAddressWithImmutableArgs(IMPLEMENTATION, abi.encode(entryId), entryId);
    }

    /// @inheritdoc IRouteCoins
    function entryOf(address coin) external view returns (bytes32) {
        return _curves[coin].state == CoinState.None ? bytes32(0) : RouteCoin(coin).entryId();
    }

    function stateOf(address coin) external view returns (CoinState) {
        return _curves[coin].state;
    }

    /// @inheritdoc IRouteCoins
    function curveOf(address coin)
        external
        view
        returns (CoinState state, uint64 launchedAt, uint256 unbReserve, uint256 coinReserve)
    {
        Curve storage c = _curves[coin];
        return (c.state, c.launchedAt, c.unb, c.coins);
    }

    /// @inheritdoc IRouteCoins
    function quoteBuy(address coin, uint256 unbIn)
        external
        view
        returns (uint256 coinsOut, uint256 unbUsed, uint256 fee, uint256 tax)
    {
        Curve storage c = _curves[coin];
        if (c.state != CoinState.Trading) return (0, 0, 0, 0);
        CoinMath.Buy memory q = _quoteBuy(c, unbIn, snipeTaxBps(coin));
        return (q.coinsOut, q.used, q.fee, q.tax);
    }

    /// @inheritdoc IRouteCoins
    function quoteUnbForCoins(address coin, uint256 coinsOut) external view returns (uint256) {
        Curve storage c = _curves[coin];
        if (c.state != CoinState.Trading || coinsOut == 0 || coinsOut > c.coins - HELD) return type(uint256).max;
        return
            CoinMath.unbForCoins(
                c.unb + VIRTUAL_UNB, c.coins + VIRTUAL_COINS, coinsOut, TRADE_FEE_BPS, snipeTaxBps(coin)
            );
    }

    /// @inheritdoc IRouteCoins
    function quoteSell(address coin, uint256 coinsIn) external view returns (uint256 unbOut, uint256 fee) {
        Curve storage c = _curves[coin];
        if (c.state != CoinState.Trading) return (0, 0);
        (unbOut, fee,) = CoinMath.quoteSell(c.unb + VIRTUAL_UNB, c.coins + VIRTUAL_COINS, c.unb, coinsIn, TRADE_FEE_BPS);
    }

    /// @inheritdoc IRouteCoins
    function snipeTaxBps(address coin) public view returns (uint256) {
        Curve storage c = _curves[coin];
        if (c.state == CoinState.None) return 0;
        return CoinMath.snipeTaxBps(SNIPE_START_BPS, SNIPE_WINDOW, block.timestamp - c.launchedAt);
    }

    /// @inheritdoc IRouteCoins
    function priceOf(address coin) public view returns (uint256) {
        Curve storage c = _curves[coin];
        if (c.state == CoinState.Graduated) return GRADUATION.priceOf(coin);
        if (c.state == CoinState.None) return 0;
        return _price(c);
    }

    /// @inheritdoc IRouteCoins
    function lastTradeAt(address coin) external view returns (uint64) {
        return _curves[coin].observedAt;
    }

    /// @inheritdoc IRouteCoins
    function observe(address coin) external view returns (uint256) {
        Curve storage c = _curves[coin];
        if (c.state == CoinState.Graduated) return c.cumulative + GRADUATION.observe(coin);
        if (c.state == CoinState.None) return 0;
        return c.cumulative + _price(c) * (block.timestamp - c.observedAt);
    }

    // ─────────────────────────────────────────────────────────────── internals

    function _buy(address coin, Curve storage c, uint256 unbIn, uint256 minCoins, address to, uint256 taxBps)
        private
        returns (uint256)
    {
        if (to == address(0)) revert ZeroAddress();
        if (unbIn == 0) revert ZeroAmount();
        CoinMath.Buy memory q = _quoteBuy(c, unbIn, taxBps);
        if (q.coinsOut == 0) revert NothingBought();
        // `minCoins` is a price: on the filling buy it scales with the UNB actually used.
        uint256 least = Math.mulDiv(minCoins, q.used, unbIn, Math.Rounding.Ceil);
        if (q.coinsOut < least) revert Slippage(q.coinsOut, least);

        _observe(c);
        c.unb += q.net;
        c.coins -= q.coinsOut;
        _accrueFee(q.fee);
        // Only a curve that holds coins back can sell out: with none held, a buy always leaves coins on it.
        bool soldOut = HELD != 0 && c.coins == HELD;
        if (soldOut) c.state = CoinState.SoldOut;

        _pullUnb(q.used);
        if (q.tax != 0) _burnUnb(q.tax);
        IERC20(coin).safeTransfer(to, q.coinsOut);
        emit Bought(coin, msg.sender, to, q.used, q.coinsOut, q.fee, q.tax, c.unb, c.coins);
        if (soldOut) _tryGraduate(coin);
        return q.coinsOut;
    }

    /// @dev Brief Q4: graduation happens in the transaction of the buy that sells the curve out. It is given gas it is
    ///      sure of, and a buy with too little left for that is refused (EIP-150 keeps 1/64 back from the call), so a
    ///      buy's gas estimate always covers graduation. A graduation that still fails leaves the buy standing.
    function _tryGraduate(address coin) private {
        emit SoldOut(coin);
        if (gasleft() < GRADUATION_GAS + GRADUATION_GAS / 32) revert LowGas();
        try this.graduateFromBuy{gas: GRADUATION_GAS}(coin) {}
        catch {
            emit GraduationFailed(coin);
        }
    }

    function _graduate(address coin) private {
        Curve storage c = _curves[coin];
        if (c.state != CoinState.SoldOut) revert WrongState(c.state);
        (uint256 unbAmount, uint256 coinAmount) = (c.unb, c.coins);
        _observe(c);
        c.state = CoinState.Graduated;
        c.unb = 0;
        c.coins = 0;
        IERC20(UNB).safeTransfer(address(GRADUATION), unbAmount);
        IERC20(coin).safeTransfer(address(GRADUATION), coinAmount);
        GRADUATION.seed(coin, unbAmount, coinAmount);
        emit Graduated(coin, unbAmount, coinAmount);
    }

    function _quoteBuy(Curve storage c, uint256 unbIn, uint256 taxBps) private view returns (CoinMath.Buy memory) {
        return
            CoinMath.quoteBuy(
                c.unb + VIRTUAL_UNB, c.coins + VIRTUAL_COINS, c.coins - HELD, unbIn, TRADE_FEE_BPS, taxBps
            );
    }

    function _price(Curve storage c) private view returns (uint256) {
        return CoinMath.price(c.unb + VIRTUAL_UNB, c.coins + VIRTUAL_COINS);
    }

    /// @dev Called before a trade moves the reserves: the first trade at a later timestamp weighs the price that held
    ///      since the last one by the seconds it held. Later trades at the same timestamp weigh nothing until time
    ///      passes, so a price pushed and undone within one timestamp never enters the sum.
    function _observe(Curve storage c) private {
        uint64 now_ = uint64(block.timestamp);
        if (now_ > c.observedAt) {
            c.cumulative += _price(c) * (now_ - c.observedAt);
            c.observedAt = now_;
        }
    }

    /// @dev Where the trade fee goes (`coin.curve`: "to the platform"; brief Q3 is the owner's to decide). It accrues to
    ///      the one fee recipient, who withdraws it (pull). Changing the destination changes only this function.
    function _accrueFee(uint256 fee) private {
        if (fee != 0) feesOf[FEE_RECIPIENT] += fee;
    }

    /// @dev Takes exactly `amount` UNB from the caller; a token that delivers any other amount is refused.
    function _pullUnb(uint256 amount) private {
        IERC20 unb = IERC20(UNB);
        uint256 before = unb.balanceOf(address(this));
        unb.safeTransferFrom(msg.sender, address(this), amount);
        uint256 received = unb.balanceOf(address(this)) - before;
        if (received != amount) revert UnbNotReceived(amount, received);
    }

    /// @dev `coin.snipe-tax`: burned as UNB, with no swap (the burn buffer holds USDC; brief §1.4, QREADME item 16).
    ///      A UNB without `burn` sends it to the dead address, as `Domains` does.
    function _burnUnb(uint256 amount) private {
        try IUnbBurn(UNB).burn(amount) {}
        catch {
            IERC20(UNB).safeTransfer(DEAD, amount);
        }
    }

    function _trading(address coin) private view returns (Curve storage c) {
        c = _curves[coin];
        if (c.state != CoinState.Trading) revert WrongState(c.state);
    }

    function _checkLauncher(bytes32 entryId) private view {
        (address contributor,,, bool live) = SETTLEMENT.entry(entryId);
        if (contributor == address(0) || !live) revert NotLive(entryId);
        if (msg.sender != contributor && msg.sender != BOUNTIES) revert NotLauncher();
    }

    function _checkDeadline(uint256 deadline) private view {
        if (block.timestamp > deadline) revert PastDeadline();
    }
}
