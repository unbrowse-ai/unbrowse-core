// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {Clones} from "@openzeppelin/contracts/proxy/Clones.sol";
import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";
import {ReentrancyGuardTransient} from "@openzeppelin/contracts/utils/ReentrancyGuardTransient.sol";
import {CoinMarks} from "./CoinMarks.sol";
import {CoinMath} from "./CoinMath.sol";
import {RouteCoin} from "./RouteCoin.sol";
import {CoinState, ICoinGraduation, ICoinGraduationPool, ICoinSettlement, IRouteCoins} from "./ICoins.sol";

/// @dev UNB as an ERC-20 its holder can burn (`UNB.sol`'s `ERC20Burnable`).
interface IUnbBurn {
    function burn(uint256 amount) external;
}

/// @title Route coins: the factory, every coin's curve, and the door to its pool once graduated (`coin.per-entry`,
///        `coin.launch`, `coin.curve`, `coin.snipe-tax`, `coin.graduate`, `coin.no-expiry`, `build.clank`)
/// @notice One contract holds every coin's curve. A launch deploys the entry's coin, opens its curve and makes its
///         first buy in one transaction, so nothing exists on chain for an entry before it launches. Each coin trades
///         against UNB on a constant-product curve with virtual reserves (`CoinMath`); every trade names a deadline and
///         the least it accepts (CL-03) and pays the trade fee, and a buy within the snipe window pays a falling snipe
///         tax, burned. When the curve's last coin for sale is bought it is `SoldOut`, and graduation is tried in that
///         same buy. A graduated coin trades in its pool through the same `buy` and `sell`.
///
///         A curve can't sell out into a graduation that can't take it: a launch needs the graduation contract to say
///         the coin's terminal reserves can seed a pool, and the filling buy asks again with the reserves it leaves.
///         If graduation still fails at the filling buy (it ran inside another contract's PoolManager unlock, say), the
///         coin is `SoldOut` and nobody is trapped: every later `buy` or `sell` of it first retries graduation, and a
///         sale whose retry fails is paid by the curve, which reopens (`coin.no-expiry`: a holder exits by selling into
///         the curve). No owner, admin, pause, expiry or refund: nothing moves a curve's reserves but a trade or
///         graduation, and graduation pays nobody (CL-02).
/// @dev Reserves are counted here, never read from balances, so tokens sent unasked change nothing. Every number of
///      `route_coin.*` is a constructor immutable (brief Q10), so a test can deploy at the Quint model's numbers.
contract RouteCoins is IRouteCoins, ReentrancyGuardTransient {
    using SafeERC20 for IERC20;

    /// @notice A deployment's addresses and `route_coin.*` numbers.
    /// @param graduation zero exactly when nothing is held back (`curveShareBps == 10_000`): such a curve never sells
    ///        out, so it never graduates. Otherwise the contract that will be deployed there; a launch checks it.
    /// @param graduationGas the gas a trade forwards to graduation; zero when there is no graduation.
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
        CoinMarks.Marks marks;
    }

    uint256 private constant BPS = 10_000;
    address private constant DEAD = 0x000000000000000000000000000000000000dEaD;
    /// @notice The largest amount a trade or quote takes: more UNB or coins than any supply can hold.
    uint256 public constant MAX_AMOUNT = type(uint128).max;
    /// @notice Bounds on the deployment's numbers (`route_coin.trade_fee` 1%, `snipe_start` 50%, `snipe_window` 5 min).
    uint256 public constant MAX_TRADE_FEE_BPS = 1000;
    uint256 public constant MAX_SNIPE_START_BPS = 9000;
    uint256 public constant MAX_SNIPE_WINDOW = 1 days;
    /// @notice Bounds on the gas a trade forwards to graduation. The floor is the measured cold need (446,215,
    ///      `test_gas_of_graduation_measured_cold`) with a margin, so no deployment within bounds starves every in-trade
    ///      graduation (audit round 2 L-3); the deployment forwards 700,000.
    uint256 public constant MIN_GRADUATION_GAS = 500_000;
    uint256 public constant MAX_GRADUATION_GAS = 10_000_000;

    address public immutable UNB;
    ICoinSettlement public immutable SETTLEMENT;
    address public immutable BOUNTIES;
    address public immutable FEE_RECIPIENT;
    ICoinGraduation public immutable GRADUATION;
    uint256 public immutable GRADUATION_GAS;
    /// @dev `GRADUATION_GAS` plus EIP-150's 1/64 with room: what a trade must have left to forward it.
    uint256 private immutable _GRADUATION_GAS_NEEDED;
    address public immutable IMPLEMENTATION;
    uint256 public immutable SUPPLY;
    uint256 public immutable HELD;
    uint256 public immutable VIRTUAL_UNB;
    uint256 public immutable VIRTUAL_COINS;
    /// @notice The real UNB a curve holds when it sells out, before rounding: `⌈VU·(SUPPLY + VC)/(HELD + VC)⌉ − VU`.
    uint256 public immutable TERMINAL_UNB;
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
    error AmountTooLarge(uint256 amount);
    error NotSeedable(address coin);
    error LowGas();
    error NotSelf();
    error NothingToWithdraw();

    constructor(Config memory cfg) {
        if (
            address(cfg.unb) == address(0) || address(cfg.settlement) == address(0) || cfg.bounties == address(0)
                || cfg.feeRecipient == address(0)
        ) revert ZeroAddress();
        // A curve sells more than it holds back (so `supply − 2·held > 0`).
        if (cfg.curveShareBps <= BPS / 2 || cfg.curveShareBps > BPS) revert BadConfig();
        if (cfg.supply == 0 || cfg.supply > MAX_AMOUNT || cfg.virtualUnb == 0 || cfg.virtualUnb > MAX_AMOUNT) {
            revert BadConfig();
        }
        // A trade always pays a fee; the fee and the tax always leave a buy some UNB; a tax needs a window to fall over.
        if (cfg.tradeFeeBps == 0 || cfg.tradeFeeBps > MAX_TRADE_FEE_BPS) revert BadConfig();
        if (cfg.snipeStartBps > MAX_SNIPE_START_BPS || cfg.tradeFeeBps + cfg.snipeStartBps >= BPS) revert BadConfig();
        if ((cfg.snipeStartBps == 0) != (cfg.snipeWindow == 0) || cfg.snipeWindow > MAX_SNIPE_WINDOW) {
            revert BadConfig();
        }
        uint256 held = CoinMath.heldOf(cfg.supply, cfg.curveShareBps);
        if ((held == 0) != (address(cfg.graduation) == address(0))) revert BadConfig();
        if (held == 0
                ? cfg.graduationGas != 0
                : cfg.graduationGas < MIN_GRADUATION_GAS || cfg.graduationGas > MAX_GRADUATION_GAS) revert BadConfig();

        UNB = address(cfg.unb);
        SETTLEMENT = cfg.settlement;
        BOUNTIES = cfg.bounties;
        FEE_RECIPIENT = cfg.feeRecipient;
        GRADUATION = cfg.graduation;
        GRADUATION_GAS = cfg.graduationGas;
        _GRADUATION_GAS_NEEDED = cfg.graduationGas + cfg.graduationGas / 32 + 10_000;
        SUPPLY = cfg.supply;
        HELD = held;
        VIRTUAL_UNB = cfg.virtualUnb;
        uint256 vc = held == 0 ? 0 : CoinMath.virtualCoinsOf(cfg.supply, held);
        VIRTUAL_COINS = vc;
        TERMINAL_UNB = held == 0
            ? 0
            : Math.mulDiv(cfg.virtualUnb, cfg.supply + vc, held + vc, Math.Rounding.Ceil) - cfg.virtualUnb;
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
        // Audit Medium 1: no coin opens a curve its graduation could never take. A missing contract fails closed.
        if (HELD != 0) _requireSeedable(predict(entryId), TERMINAL_UNB);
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
        Curve storage c = _curves[coin];
        if (c.state == CoinState.SoldOut) _tryGraduate(coin);
        if (c.state == CoinState.Graduated) return _poolBuy(coin, unbIn, minCoins, deadline, to);
        if (c.state != CoinState.Trading) revert WrongState(c.state);
        coinsOut = _buy(coin, c, unbIn, minCoins, to, snipeTaxBps(coin));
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
        if (coinsIn > MAX_AMOUNT) revert AmountTooLarge(coinsIn);
        Curve storage c = _curves[coin];
        // A sold-out coin graduates first if it can; only a sale whose retry failed is paid by the curve, which reopens.
        if (c.state == CoinState.SoldOut) _tryGraduate(coin);
        if (c.state == CoinState.Graduated) return _poolSell(coin, coinsIn, minUnbOut, deadline, to);
        if (c.state == CoinState.None) revert WrongState(c.state);
        (uint256 out, uint256 fee, uint256 gross) =
            CoinMath.quoteSell(c.unb + VIRTUAL_UNB, c.coins + VIRTUAL_COINS, c.unb, coinsIn, TRADE_FEE_BPS);
        if (out == 0) revert NothingSold();
        if (out < minUnbOut) revert Slippage(out, minUnbOut);
        _observe(c);
        c.unb -= gross;
        c.coins += coinsIn;
        _accrueFee(fee);
        if (c.state == CoinState.SoldOut) {
            c.state = CoinState.Trading;
            emit Reopened(coin);
        }
        IERC20(coin).safeTransferFrom(msg.sender, address(this), coinsIn);
        IERC20(UNB).safeTransfer(to, out);
        emit Sold(coin, msg.sender, to, coinsIn, out, fee, c.unb, c.coins);
        return out;
    }

    /// @inheritdoc IRouteCoins
    function graduate(address coin) external nonReentrant {
        _graduate(coin);
    }

    /// @notice Graduation as a trade tries it: a call to itself, so a failure unwinds only the graduation.
    function graduateFromTrade(address coin) external {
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
        if (unbIn == 0 || unbIn > MAX_AMOUNT) return (0, 0, 0, 0);
        if (c.state == CoinState.Graduated) {
            coinsOut = _pool().quoteBuy(coin, unbIn);
            return (coinsOut, coinsOut == 0 ? 0 : unbIn, 0, 0);
        }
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
        if (coinsIn == 0 || coinsIn > MAX_AMOUNT) return (0, 0);
        if (c.state == CoinState.Graduated) return (_pool().quoteSell(coin, coinsIn), 0);
        if (c.state != CoinState.Trading && c.state != CoinState.SoldOut) return (0, 0);
        (unbOut, fee,) = CoinMath.quoteSell(c.unb + VIRTUAL_UNB, c.coins + VIRTUAL_COINS, c.unb, coinsIn, TRADE_FEE_BPS);
    }

    /// @inheritdoc IRouteCoins
    function snipeTaxBps(address coin) public view returns (uint256) {
        Curve storage c = _curves[coin];
        if (c.state == CoinState.None || c.state == CoinState.Graduated) return 0;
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
    function lastTradeAt(address coin) external view returns (uint64 at) {
        Curve storage c = _curves[coin];
        if (c.state != CoinState.Graduated) return c.observedAt;
        (,,, at) = _pool().recordOf(coin);
    }

    /// @inheritdoc IRouteCoins
    function observe(address coin) external view returns (uint256) {
        Curve storage c = _curves[coin];
        if (c.state == CoinState.Graduated) return c.cumulative + GRADUATION.observe(coin);
        if (c.state == CoinState.None) return 0;
        return c.cumulative + _price(c) * (block.timestamp - c.observedAt);
    }

    /// @inheritdoc IRouteCoins
    function settledPriceOf(address coin) external view returns (uint256) {
        Curve storage c = _curves[coin];
        // Graduation's own trade marks the curve in its block: a pool seeded in this block or the last has a price the
        // filling trade set, so none is settled yet.
        if (c.state == CoinState.Graduated) {
            return c.marks.lastAt + 2 > block.number ? 0 : _pool().settledPriceOf(coin);
        }
        if (c.state == CoinState.None) return 0;
        return CoinMarks.settled(c.marks, _price(c));
    }

    // ─────────────────────────────────────────────────────────────── internals: the curve

    function _buy(address coin, Curve storage c, uint256 unbIn, uint256 minCoins, address to, uint256 taxBps)
        private
        returns (uint256)
    {
        if (to == address(0)) revert ZeroAddress();
        if (unbIn == 0) revert ZeroAmount();
        if (unbIn > MAX_AMOUNT) revert AmountTooLarge(unbIn);
        CoinMath.Buy memory q = _quoteBuy(c, unbIn, taxBps);
        if (q.coinsOut == 0) revert NothingBought();
        // `minCoins` is a price: on the filling buy it scales with the UNB actually used.
        uint256 least = Math.mulDiv(minCoins, q.used, unbIn, Math.Rounding.Ceil);
        if (q.coinsOut < least) revert Slippage(q.coinsOut, least);
        // Only a curve that holds coins back can sell out: with none held, a buy always leaves coins on it.
        bool soldOut = HELD != 0 && c.coins - q.coinsOut == HELD;
        // Audit Medium 1: the filling buy asks again with the reserves it leaves; refused, it does not happen.
        if (soldOut) _requireSeedable(coin, c.unb + q.net);

        _observe(c);
        c.unb += q.net;
        c.coins -= q.coinsOut;
        _accrueFee(q.fee);
        if (soldOut) c.state = CoinState.SoldOut;

        _pullUnb(q.used);
        if (q.tax != 0) _burnUnb(q.tax);
        IERC20(coin).safeTransfer(to, q.coinsOut);
        emit Bought(coin, msg.sender, to, q.used, q.coinsOut, q.fee, q.tax, c.unb, c.coins);
        if (soldOut) {
            emit SoldOut(coin);
            _tryGraduate(coin);
        }
        return q.coinsOut;
    }

    /// @dev Brief Q4: graduation happens in the transaction of the buy that sells the curve out, and is retried by
    ///      every later trade of a sold-out coin. It is given gas it is sure of, and a trade with too little left for
    ///      that is refused whole (EIP-150 keeps 1/64 back from the call), so an estimate always covers graduation and
    ///      nobody can starve the retry to reopen a curve that could graduate. A failure leaves the trade standing.
    function _tryGraduate(address coin) private {
        if (gasleft() < _GRADUATION_GAS_NEEDED) revert LowGas();
        try this.graduateFromTrade{gas: GRADUATION_GAS}(coin) {}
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

    /// @dev Reverts unless the graduation contract exists and says `unb` UNB and the held-back coins can seed `coin`'s
    ///      pool. A contract that reverts, or isn't there, is a no.
    function _requireSeedable(address coin, uint256 unb) private view {
        address g = address(GRADUATION);
        if (g.code.length == 0) revert NotSeedable(coin);
        try ICoinGraduationPool(g).seedable(coin, unb, HELD) returns (bool ok) {
            if (!ok) revert NotSeedable(coin);
        } catch {
            revert NotSeedable(coin);
        }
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
    ///      passes, so a price pushed and undone within one timestamp never enters the sum. The first trade in a block
    ///      marks the price that held until then (`settledPriceOf`).
    function _observe(Curve storage c) private {
        uint64 now_ = uint64(block.timestamp);
        bool later = now_ > c.observedAt;
        bool fresh = c.marks.lastAt != block.number;
        if (!later && !fresh) return;
        uint256 p = _price(c);
        if (later) {
            c.cumulative += p * (now_ - c.observedAt);
            c.observedAt = now_;
        }
        if (fresh) CoinMarks.note(c.marks, p);
    }

    // ─────────────────────────────────────────────────────────────── internals: the pool

    /// @dev Audit Medium 2: a graduated coin's buy runs in its pool. This contract takes exactly `unbIn`, lets the
    ///      graduation contract pull exactly that, and leaves no allowance. The pool's 1% goes to its position (for the
    ///      coin's stakers); no curve fee or tax is charged here.
    function _poolBuy(address coin, uint256 unbIn, uint256 minCoins, uint256 deadline, address to)
        private
        returns (uint256 coinsOut)
    {
        if (to == address(0)) revert ZeroAddress();
        if (unbIn == 0) revert ZeroAmount();
        if (unbIn > MAX_AMOUNT) revert AmountTooLarge(unbIn);
        _pullUnb(unbIn);
        address g = address(GRADUATION);
        IERC20(UNB).forceApprove(g, unbIn);
        coinsOut = ICoinGraduationPool(g).buy(coin, unbIn, minCoins, deadline, to);
        IERC20(UNB).forceApprove(g, 0);
        emit Bought(coin, msg.sender, to, unbIn, coinsOut, 0, 0, 0, 0);
    }

    function _poolSell(address coin, uint256 coinsIn, uint256 minUnbOut, uint256 deadline, address to)
        private
        returns (uint256 unbOut)
    {
        IERC20(coin).safeTransferFrom(msg.sender, address(this), coinsIn);
        address g = address(GRADUATION);
        IERC20(coin).forceApprove(g, coinsIn);
        unbOut = ICoinGraduationPool(g).sell(coin, coinsIn, minUnbOut, deadline, to);
        IERC20(coin).forceApprove(g, 0);
        emit Sold(coin, msg.sender, to, coinsIn, unbOut, 0, 0, 0);
    }

    function _pool() private view returns (ICoinGraduationPool) {
        return ICoinGraduationPool(address(GRADUATION));
    }

    // ─────────────────────────────────────────────────────────────── internals: money in and out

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

    function _checkLauncher(bytes32 entryId) private view {
        (address contributor,,, bool live) = SETTLEMENT.entry(entryId);
        if (contributor == address(0) || !live) revert NotLive(entryId);
        if (msg.sender != contributor && msg.sender != BOUNTIES) revert NotLauncher();
    }

    function _checkDeadline(uint256 deadline) private view {
        if (block.timestamp > deadline) revert PastDeadline();
    }
}
