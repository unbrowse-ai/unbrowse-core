// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {Clones} from "@openzeppelin/contracts/proxy/Clones.sol";
import {ReentrancyGuardTransient} from "@openzeppelin/contracts/utils/ReentrancyGuardTransient.sol";
import {CoinMarks} from "./CoinMarks.sol";
import {CoinMath} from "./CoinMath.sol";
import {RouteCoin} from "./RouteCoin.sol";
import {CoinState, ICoinSettlement, IRouteCoins} from "./ICoins.sol";
import {Permit2Pull} from "../lean/Permit2Pull.sol";

/// @dev UNB as an ERC-20 its holder can burn (`UNB.sol`'s `ERC20Burnable`).
interface IUnbBurn {
    function burn(uint256 amount) external;
}

/// @title Route coins: the factory and every coin's curve (`coin.per-entry`, `coin.launch`, `coin.curve`,
///        `coin.snipe-tax`, `coin.no-expiry`, `build.clank`)
/// @notice One contract holds every coin's curve. A launch deploys the entry's coin, opens its curve and makes its
///         first buy in one transaction, so nothing exists on chain for an entry before it launches. Each coin trades
///         against UNB on a constant-product curve with virtual UNB (`CoinMath`); every trade names a deadline and the
///         least it accepts (CL-03) and pays the trade fee, and a buy within the snipe window pays a falling snipe tax,
///         burned. The curve is the coin's permanent market: the whole supply starts on it, and with no virtual coins a
///         buy always leaves coins on it, so it never sells out: there is no other market to move to. No owner,
///         admin, pause, expiry or refund: nothing moves a curve's reserves but a trade (CL-02).
/// @dev Reserves are counted here, never read from balances, so tokens sent unasked change nothing. Every number of
///      `route_coin.*` is a constructor immutable (brief Q10), so a test can deploy at the Quint model's numbers.
contract RouteCoins is IRouteCoins, ReentrancyGuardTransient {
    using SafeERC20 for IERC20;

    /// @notice A deployment's addresses and `route_coin.*` numbers. The whole supply goes on the curve
    ///         (`route_coin.curve_share` = 100%): no coins are held back and the virtual coin reserve is zero, as the
    ///         Quint model's `coins_current` has it.
    struct Config {
        IERC20 unb;
        ICoinSettlement settlement;
        address bounties;
        address feeRecipient;
        uint256 supply;
        uint256 virtualUnb;
        uint256 tradeFeeBps;
        uint256 snipeStartBps;
        uint256 snipeWindow;
        address permit2;
    }

    /// @dev Who pays for a buy and how: `sig` empty is the caller, by its allowance; else `buyer`, under its Permit2
    ///      signature over `nonce`, `deadline` and `witness` (`Permit2Pull`).
    struct Payer {
        address buyer;
        uint256 nonce;
        uint256 deadline;
        bytes32 witness;
        string witnessType;
    }

    /// @dev A coin's curve. `unb` and `coins` are real reserves: `unb` is every buy's net less every sale's gross, the
    ///      only UNB a sale is paid from; `coins` are the coins on the curve. `cumulative` is ∫ price dt up to
    ///      `observedAt`; `marks` keep the price before each of the last two blocks that traded (`settledPriceOf`).
    struct Curve {
        uint256 unb;
        uint256 coins;
        uint256 cumulative;
        uint64 launchedAt;
        uint64 observedAt;
        CoinState state;
        uint64 number;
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
    address public immutable UNB;
    /// @inheritdoc IRouteCoins
    address public immutable PERMIT2;
    ICoinSettlement public immutable SETTLEMENT;
    address public immutable BOUNTIES;
    address public immutable FEE_RECIPIENT;
    address public immutable IMPLEMENTATION;
    uint256 public immutable SUPPLY;
    uint256 public immutable VIRTUAL_UNB;
    uint256 public immutable TRADE_FEE_BPS;
    uint256 public immutable SNIPE_START_BPS;
    uint256 public immutable SNIPE_WINDOW;

    /// @notice What a buy by signature pays for (Permit2's witness): the coin, the UNB in and the fewest coins out.
    ///         The coins go to the signer.
    bytes32 public constant BUY_TYPEHASH = keccak256("CoinBuy(address coin,uint256 unbIn,uint256 minCoins)");
    string private constant BUY_WITNESS = "CoinBuy witness)CoinBuy(address coin,uint256 unbIn,uint256 minCoins)"
        "TokenPermissions(address token,uint256 amount)";
    /// @notice What a launch by signature pays for: the entry, the UNB in and the fewest coins out. The coins go to the
    ///         signer, who must be the entry's contributor.
    bytes32 public constant LAUNCH_TYPEHASH = keccak256("CoinLaunch(bytes32 entryId,uint256 unbIn,uint256 minCoins)");
    string private constant LAUNCH_WITNESS = "CoinLaunch witness)CoinLaunch(bytes32 entryId,uint256 unbIn,uint256 minCoins)"
        "TokenPermissions(address token,uint256 amount)";

    mapping(address coin => Curve) private _curves;
    mapping(bytes32 entryId => address coin) public coinOf;
    mapping(address recipient => uint256) public feesOf;
    /// @notice How many coins have launched so far; each curve keeps its launch's number.
    uint64 public launches;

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
    error NothingToWithdraw();

    constructor(Config memory cfg) {
        if (
            address(cfg.unb) == address(0) || address(cfg.settlement) == address(0) || cfg.bounties == address(0)
                || cfg.feeRecipient == address(0)
        ) revert ZeroAddress();
        if (cfg.supply == 0 || cfg.supply > MAX_AMOUNT || cfg.virtualUnb == 0 || cfg.virtualUnb > MAX_AMOUNT) {
            revert BadConfig();
        }
        // A trade always pays a fee; the fee and the tax always leave a buy some UNB; a tax needs a window to fall over.
        if (cfg.tradeFeeBps == 0 || cfg.tradeFeeBps > MAX_TRADE_FEE_BPS) revert BadConfig();
        if (cfg.snipeStartBps > MAX_SNIPE_START_BPS || cfg.tradeFeeBps + cfg.snipeStartBps >= BPS) revert BadConfig();
        if ((cfg.snipeStartBps == 0) != (cfg.snipeWindow == 0) || cfg.snipeWindow > MAX_SNIPE_WINDOW) {
            revert BadConfig();
        }

        UNB = address(cfg.unb);
        PERMIT2 = cfg.permit2;
        SETTLEMENT = cfg.settlement;
        BOUNTIES = cfg.bounties;
        FEE_RECIPIENT = cfg.feeRecipient;
        SUPPLY = cfg.supply;
        VIRTUAL_UNB = cfg.virtualUnb;
        TRADE_FEE_BPS = cfg.tradeFeeBps;
        SNIPE_START_BPS = cfg.snipeStartBps;
        SNIPE_WINDOW = cfg.snipeWindow;
        IMPLEMENTATION = address(new RouteCoin());
    }

    // ─────────────────────────────────────────────────────────────── launch, trade

    /// @inheritdoc IRouteCoins
    function launch(bytes32 entryId, uint256 unbIn, uint256 minCoins, uint256 deadline, address to)
        external
        nonReentrant
        returns (address coin, uint256 coinsOut)
    {
        _checkDeadline(deadline);
        _checkLauncher(entryId, msg.sender);
        return _launch(entryId, unbIn, minCoins, to, _caller(), msg.data[:0]);
    }

    /// @notice `launch` paid by `owner`'s Permit2 signature (`arc.permit2`) instead of an allowance: `owner`, the
    ///         entry's contributor, signs `unbIn` UNB to this contract under `nonce` and `deadline`, bound to the entry,
    ///         `unbIn` and `minCoins` (`LAUNCH_TYPEHASH`). Anyone may submit it; the coins go to `owner`. One Permit2 nonce space per owner is shared by all five
    ///         `...WithPermit` entry points (and by every other Permit2 spender the wallet signs for): a client picks
    ///         nonces wallet-wide. Whoever holds the signature chooses when it runs, up to its deadline: clients sign
    ///         short deadlines (audit K2-4, K2-5).
    function launchWithPermit(
        address owner,
        bytes32 entryId,
        uint256 unbIn,
        uint256 minCoins,
        uint256 deadline,
        uint256 nonce,
        bytes calldata sig
    ) external nonReentrant returns (address coin, uint256 coinsOut) {
        if (sig.length == 0) revert Permit2Pull.NoSignature();
        _checkDeadline(deadline);
        _checkLauncher(entryId, owner);
        bytes32 witness = keccak256(abi.encode(LAUNCH_TYPEHASH, entryId, unbIn, minCoins));
        return _launch(entryId, unbIn, minCoins, owner, Payer(owner, nonce, deadline, witness, LAUNCH_WITNESS), sig);
    }

    function _launch(bytes32 entryId, uint256 unbIn, uint256 minCoins, address to, Payer memory payer, bytes calldata sig)
        private
        returns (address coin, uint256 coinsOut)
    {
        if (coinOf[entryId] != address(0)) revert AlreadyLaunched();
        coin = Clones.cloneDeterministicWithImmutableArgs(IMPLEMENTATION, abi.encode(entryId), entryId);
        coinOf[entryId] = coin;
        Curve storage c = _curves[coin];
        c.coins = SUPPLY;
        c.launchedAt = uint64(block.timestamp);
        c.observedAt = uint64(block.timestamp);
        c.state = CoinState.Trading;
        c.number = ++launches;
        RouteCoin(coin).initialize(SUPPLY);
        emit Launched(entryId, coin, payer.buyer);
        coinsOut = _buy(coin, c, unbIn, minCoins, to, 0, payer, sig);
    }

    /// @inheritdoc IRouteCoins
    function buy(address coin, uint256 unbIn, uint256 minCoins, uint256 deadline, address to)
        external
        nonReentrant
        returns (uint256 coinsOut)
    {
        _checkDeadline(deadline);
        Curve storage c = _curves[coin];
        if (c.state != CoinState.Trading) revert WrongState(c.state);
        coinsOut = _buy(coin, c, unbIn, minCoins, to, snipeTaxBps(coin), _caller(), msg.data[:0]);
    }

    /// @notice `buy` paid by `owner`'s Permit2 signature (`arc.permit2`) instead of an allowance: `owner` signs `unbIn`
    ///         UNB to this contract under `nonce` and `deadline`, bound to the coin, `unbIn` and `minCoins`
    ///         (`BUY_TYPEHASH`). Anyone may submit it; the coins go to `owner`, at no fewer than `minCoins`, at the
    ///         price that stands when it runs. One Permit2 nonce space per owner is shared by all five
    ///         `...WithPermit` entry points (and by every other Permit2 spender the wallet signs for): a client picks
    ///         nonces wallet-wide. Whoever holds the signature chooses when it runs, up to its deadline: clients sign
    ///         short deadlines (audit K2-4, K2-5).
    function buyWithPermit(
        address owner,
        address coin,
        uint256 unbIn,
        uint256 minCoins,
        uint256 deadline,
        uint256 nonce,
        bytes calldata sig
    ) external nonReentrant returns (uint256 coinsOut) {
        if (sig.length == 0) revert Permit2Pull.NoSignature();
        _checkDeadline(deadline);
        Curve storage c = _curves[coin];
        if (c.state != CoinState.Trading) revert WrongState(c.state);
        bytes32 witness = keccak256(abi.encode(BUY_TYPEHASH, coin, unbIn, minCoins));
        Payer memory payer = Payer(owner, nonce, deadline, witness, BUY_WITNESS);
        coinsOut = _buy(coin, c, unbIn, minCoins, owner, snipeTaxBps(coin), payer, sig);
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
        if (c.state != CoinState.Trading) revert WrongState(c.state);
        (uint256 out, uint256 fee, uint256 gross) =
            CoinMath.quoteSell(c.unb + VIRTUAL_UNB, c.coins, c.unb, coinsIn, TRADE_FEE_BPS);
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

    /// @inheritdoc IRouteCoins
    function launchNumberOf(address coin) external view returns (uint64) {
        return _curves[coin].number;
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
        if (unbIn == 0 || unbIn > MAX_AMOUNT || c.state != CoinState.Trading) return (0, 0, 0, 0);
        CoinMath.Buy memory q = _quoteBuy(c, unbIn, snipeTaxBps(coin));
        if (q.coinsOut == 0) return (0, 0, 0, 0);
        return (q.coinsOut, unbIn, q.fee, q.tax);
    }

    /// @inheritdoc IRouteCoins
    function quoteUnbForCoins(address coin, uint256 coinsOut) external view returns (uint256) {
        Curve storage c = _curves[coin];
        // The curve's last coin is never for sale: with no virtual coins it would take unbounded UNB.
        if (c.state != CoinState.Trading || coinsOut == 0 || coinsOut >= c.coins) return type(uint256).max;
        return CoinMath.unbForCoins(c.unb + VIRTUAL_UNB, c.coins, coinsOut, TRADE_FEE_BPS, snipeTaxBps(coin));
    }

    /// @inheritdoc IRouteCoins
    function quoteSell(address coin, uint256 coinsIn) external view returns (uint256 unbOut, uint256 fee) {
        Curve storage c = _curves[coin];
        if (coinsIn == 0 || coinsIn > MAX_AMOUNT || c.state != CoinState.Trading) return (0, 0);
        (unbOut, fee,) = CoinMath.quoteSell(c.unb + VIRTUAL_UNB, c.coins, c.unb, coinsIn, TRADE_FEE_BPS);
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
        if (c.state == CoinState.None) return 0;
        return c.cumulative + _price(c) * (block.timestamp - c.observedAt);
    }

    /// @inheritdoc IRouteCoins
    function settledPriceOf(address coin) external view returns (uint256) {
        Curve storage c = _curves[coin];
        if (c.state == CoinState.None) return 0;
        return CoinMarks.settled(c.marks, _price(c));
    }

    // ─────────────────────────────────────────────────────────────── internals: the curve

    function _buy(
        address coin,
        Curve storage c,
        uint256 unbIn,
        uint256 minCoins,
        address to,
        uint256 taxBps,
        Payer memory payer,
        bytes calldata sig
    ) private returns (uint256) {
        if (to == address(0)) revert ZeroAddress();
        if (unbIn == 0) revert ZeroAmount();
        if (unbIn > MAX_AMOUNT) revert AmountTooLarge(unbIn);
        CoinMath.Buy memory q = _quoteBuy(c, unbIn, taxBps);
        if (q.coinsOut == 0) revert NothingBought();
        if (q.coinsOut < minCoins) revert Slippage(q.coinsOut, minCoins);

        _observe(c);
        c.unb += q.net;
        c.coins -= q.coinsOut;
        _accrueFee(q.fee);

        _pullUnb(unbIn, payer, sig);
        if (q.tax != 0) _burnUnb(q.tax);
        IERC20(coin).safeTransfer(to, q.coinsOut);
        emit Bought(coin, payer.buyer, to, unbIn, q.coinsOut, q.fee, q.tax, c.unb, c.coins);
        return q.coinsOut;
    }

    function _quoteBuy(Curve storage c, uint256 unbIn, uint256 taxBps) private view returns (CoinMath.Buy memory) {
        return CoinMath.quoteBuy(c.unb + VIRTUAL_UNB, c.coins, unbIn, TRADE_FEE_BPS, taxBps);
    }

    function _price(Curve storage c) private view returns (uint256) {
        return CoinMath.price(c.unb + VIRTUAL_UNB, c.coins);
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

    // ─────────────────────────────────────────────────────────────── internals: money in and out

    /// @dev Where the trade fee goes (`coin.curve`: "to the platform"; brief Q3 is the owner's to decide). It accrues to
    ///      the one fee recipient, who withdraws it (pull). Changing the destination changes only this function.
    function _accrueFee(uint256 fee) private {
        if (fee != 0) feesOf[FEE_RECIPIENT] += fee;
    }

    /// @dev The caller pays, by its allowance.
    function _caller() private view returns (Payer memory p) {
        p.buyer = msg.sender;
    }

    /// @dev Takes exactly `amount` UNB from the payer: the caller by its allowance, or a signer through Permit2. A token
    ///      that delivers any other amount is refused.
    function _pullUnb(uint256 amount, Payer memory payer, bytes calldata sig) private {
        IERC20 unb = IERC20(UNB);
        uint256 before = unb.balanceOf(address(this));
        if (sig.length == 0) {
            unb.safeTransferFrom(msg.sender, address(this), amount);
        } else {
            Permit2Pull.pull(
                PERMIT2, UNB, amount, payer.buyer, payer.nonce, payer.deadline, payer.witness, payer.witnessType, sig
            );
        }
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

    /// @dev `who` may launch `entryId`'s coin: its credited contributor, while it is live.
    function _checkLauncher(bytes32 entryId, address who) private view {
        (address contributor,,, bool live) = SETTLEMENT.entry(entryId);
        if (contributor == address(0) || !live) revert NotLive(entryId);
        // Only the contributor, paying itself or by its Permit2 signature: a bounty never launches a coin (PR #549 review
        // item 2).
        if (who != contributor) revert NotLauncher();
    }

    function _checkDeadline(uint256 deadline) private view {
        if (block.timestamp > deadline) revert PastDeadline();
    }
}
