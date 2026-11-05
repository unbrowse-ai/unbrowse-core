// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {Clones} from "@openzeppelin/contracts/proxy/Clones.sol";
import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";
import {Strings} from "@openzeppelin/contracts/utils/Strings.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {CoinMath} from "./CoinMath.sol";
import {RouteCoin} from "./RouteCoin.sol";
import {CoinPools, HOOK_ALL_FLAGS, HOOK_FLAGS} from "./CoinPools.sol";

/// @dev What the coins read of Settlement: who an entry is credited to (R2.18) and whether it is a site's.
interface IEntries {
    function entry(bytes32 entryId) external view returns (address contributor, bytes32 domainHash, uint256 fee, bool live);
}

interface IBurnable {
    function burn(uint256 amount) external;
}

/// @title Route coins: launch, the curve, graduation and refunds (R6.1 to R6.7a, spec §101 items 1 to 3)
/// @notice One contract holds every coin's curve, in the manner of Pump.fun and Clank: a launch clones the coin and
///         opens its curve in one transaction, so nothing exists on chain for an entry until it launches, and the
///         launcher pays the gas. Each coin trades against UNB on a constant-product curve with virtual reserves
///         (`CoinMath`). When the curve's coins are sold anyone may graduate the coin into a full-range Uniswap v4 pool
///         that `CoinPools` holds forever. A coin not graduated by its deadline stops trading and refunds every holder
///         pro rata from the UNB its curve holds. There is no owner and no admin: no function moves a coin's reserves
///         except a trade, graduation or a refund (R6.7a, R10.3).
/// @dev From Clank (`ClankBondingCurve`, `ClankLaunchFactory`; MIT, lalalune/daosfun-source) this keeps the
///      virtual-reserve curve, the terminal partial fill with its refund, the decaying snipe tax and graduation that
///      tries itself on the buy that fills the curve and can be retried by anyone. It fixes the two findings of that
///      code's audit: every trade names a deadline (CL-03), and a launch that never graduates refunds its holders
///      instead of sending its reserves to an owner (CL-02). Every coin is bought: there is no creator allocation.
///      It also keeps each coin's time-weighted price (R8.1), on the curve and, through `CoinPools`, after graduation.
contract RouteCoins is ReentrancyGuard {
    using SafeERC20 for IERC20;

    enum State {
        None,
        Trading,
        Ready, // the curve's coins are sold; waiting for graduation
        Graduated,
        Expired // not graduated by its deadline: refunds only
    }

    struct Curve {
        bytes32 entryId;
        uint64 launchedAt;
        State state;
        uint256 unb; // real UNB the curve holds, net of fees
        uint256 coins; // real coins the curve holds, the held-back part included
        uint256 circulating; // after expiry: coins outside the curve, still to be redeemed
    }

    /// @dev A running price integral and a ring of snapshots of it, at least `SNAP_EVERY` apart, for the time-weighted
    ///      price over `rank.price_window` (R8.1).
    struct Oracle {
        uint64 t; // when `cum` was last brought up to date
        uint192 price; // the last price, UNB per coin scaled by 1e18
        uint256 cum; // ∫ price dt
        uint8 head; // the newest snapshot
        uint8 count;
    }

    struct Snap {
        uint64 t;
        uint256 cum;
    }

    // ─────────────────────────────────────────────────────────────── constants (protocol/params.toml [route_coin])

    uint256 public constant TRADE_FEE_BPS = 100; // route_coin.trade_fee, to the platform
    uint256 public constant SNIPE_START_BPS = 5000; // route_coin.snipe_start, to the burn
    uint64 public constant SNIPE_WINDOW = 5 minutes; // route_coin.snipe_window
    uint64 public constant GRADUATION_DEADLINE = 30 days; // route_coin.graduation_deadline
    uint256 public constant VIRTUAL_UNB = 30_000_000 ether; // route_coin.virtual_unb
    uint64 public constant SNAP_EVERY = 3 hours;
    uint8 public constant SNAPS = 32; // 96 hours of snapshots, more than rank.price_window
    address private constant BURN = 0x000000000000000000000000000000000000dEaD;
    /// @notice The gas the buy that fills a curve keeps for graduating it. The buy refuses to run with less, so a gas
    ///         estimate always covers graduation and no wallet's estimate starves it into the catch.
    uint256 public constant GRADUATION_GAS = 2_000_000;

    // ─────────────────────────────────────────────────────────────── state

    IERC20 public immutable unb;
    IEntries public immutable settlement;
    address public immutable bounties;
    address public immutable stakes;
    address public immutable platform;
    address public immutable implementation;
    CoinPools public immutable pools;

    mapping(address coin => Curve) private _curves;
    mapping(bytes32 entryId => address coin) public coinOf;
    mapping(address coin => Oracle) private _oracle;
    mapping(address coin => Snap[SNAPS]) private _snaps;

    // ─────────────────────────────────────────────────────────────── events and errors

    event Launched(bytes32 indexed entryId, address indexed coin, address indexed launcher);
    event Bought(address indexed coin, address indexed buyer, address to, uint256 unbIn, uint256 coinsOut, uint256 fee, uint256 tax);
    event Sold(address indexed coin, address indexed seller, address to, uint256 coinsIn, uint256 unbOut, uint256 fee);
    event Refunded(address indexed coin, address indexed buyer, uint256 unb);
    event Ready(address indexed coin);
    event Graduated(address indexed coin, uint256 unb, uint256 coins, uint160 sqrtPriceX96);
    event GraduationFailed(address indexed coin);
    event Expired(address indexed coin, uint256 unb, uint256 circulating);
    event Redeemed(address indexed coin, address indexed holder, uint256 coins, uint256 unb);

    error ZeroAmount();
    error ZeroAddress();
    error NotLauncher();
    error AlreadyLaunched();
    error NotASite();
    error WrongState(State actual);
    error PastDeadline();
    error Slippage(uint256 got, uint256 minimum);
    error TooEarly();
    error NotPools();
    error BadHookAddress();
    error NothingBought();
    error LowGas();

    /// @param platform_ the platform, which takes the trade fee: Settlement's `platform`, given here because Settlement
    ///        is deployed after this, naming it.
    /// @param poolsSalt mined by the deployer so that `CoinPools`, made here with CREATE2, has an address whose low bits
    ///        are exactly the hook flags it uses (`CoinPools.FLAGS`).
    constructor(
        IERC20 unb_,
        IEntries settlement_,
        address bounties_,
        address stakes_,
        address platform_,
        IPoolManager manager,
        bytes32 poolsSalt
    ) {
        if (
            address(unb_) == address(0) || address(settlement_) == address(0) || stakes_ == address(0)
                || platform_ == address(0)
        ) {
            revert ZeroAddress();
        }
        unb = unb_;
        settlement = settlement_;
        bounties = bounties_;
        stakes = stakes_;
        platform = platform_;
        implementation = address(new RouteCoin());
        pools = new CoinPools{salt: poolsSalt}(manager, address(this), stakes_, address(unb_));
        if (uint160(address(pools)) & HOOK_ALL_FLAGS != HOOK_FLAGS) revert BadHookAddress();
    }

    // ─────────────────────────────────────────────────────────────── views

    function curve(address coin)
        external
        view
        returns (bytes32 entryId, uint64 launchedAt, State state, uint256 unbReserve, uint256 coinReserve)
    {
        Curve storage c = _curves[coin];
        return (c.entryId, c.launchedAt, c.state, c.unb, c.coins);
    }

    function stateOf(address coin) external view returns (State) {
        return _curves[coin].state;
    }

    /// @notice Where an entry's coin is or will be: its clone address, whether or not it has launched.
    function predict(bytes32 entryId) public view returns (address) {
        return Clones.predictDeterministicAddress(implementation, entryId, address(this));
    }

    /// @notice The snipe tax a buy pays now, on top of the trade fee (R6.6): `SNIPE_START_BPS` at launch, falling evenly
    ///         to zero over `SNIPE_WINDOW`.
    function snipeTaxBps(address coin) public view returns (uint256) {
        uint256 elapsed = block.timestamp - _curves[coin].launchedAt;
        if (elapsed >= SNIPE_WINDOW) return 0;
        return SNIPE_START_BPS * (SNIPE_WINDOW - elapsed) / SNIPE_WINDOW;
    }

    /// @notice What `unbIn` buys now: coins out, the UNB used (less than `unbIn` on the buy that fills the curve), the
    ///         trade fee and the snipe tax.
    function quoteBuy(address coin, uint256 unbIn)
        public
        view
        returns (uint256 coinsOut, uint256 used, uint256 fee, uint256 tax)
    {
        return _quoteBuy(_curves[coin], unbIn, snipeTaxBps(coin));
    }

    /// @notice What selling `coinsIn` pays now, after the trade fee, and the fee.
    function quoteSell(address coin, uint256 coinsIn) public view returns (uint256 unbOut, uint256 fee) {
        Curve storage c = _curves[coin];
        uint256 gross = CoinMath.sellOutput(c.unb + VIRTUAL_UNB, c.coins + CoinMath.VIRTUAL_COINS, coinsIn);
        // A sale is paid only from UNB buyers put in, never from the curve's virtual depth.
        if (gross > c.unb) gross = c.unb;
        fee = CoinMath.feeFromGross(gross, TRADE_FEE_BPS);
        unbOut = gross - fee;
    }

    /// @notice The coin's price now, UNB per coin scaled by 1e18.
    function price(address coin) public view returns (uint256) {
        Curve storage c = _curves[coin];
        if (c.state == State.Graduated) return _oracle[coin].price;
        return CoinMath.price(c.unb + VIRTUAL_UNB, c.coins + CoinMath.VIRTUAL_COINS);
    }

    /// @notice The coin's time-weighted price over the last `window` seconds (R8.1), or since launch for a coin younger
    ///         than that, UNB per coin scaled by 1e18. Snapshots are at least `SNAP_EVERY` apart, so the window used is
    ///         the shortest one that covers `window`, up to `SNAP_EVERY` longer.
    function twap(address coin, uint64 window) external view returns (uint256) {
        Oracle storage o = _oracle[coin];
        if (o.t == 0) return 0;
        uint256 cumNow = o.cum + uint256(o.price) * (block.timestamp - o.t);
        uint64 from = uint64(block.timestamp) > window ? uint64(block.timestamp) - window : 0;
        Snap[SNAPS] storage s = _snaps[coin];
        // The newest snapshot at or before `from`; the oldest one if none is.
        Snap memory pick = s[(uint256(o.head) + SNAPS + 1 - o.count) % SNAPS];
        for (uint256 k; k < o.count; ++k) {
            Snap memory x = s[(uint256(o.head) + SNAPS - k) % SNAPS];
            if (x.t <= from) {
                pick = x;
                break;
            }
        }
        if (block.timestamp == pick.t) return o.price;
        return (cumNow - pick.cum) / (block.timestamp - pick.t);
    }

    // ─────────────────────────────────────────────────────────────── launch (R6.2)

    /// @notice Launches `entryId`'s coin: clones it, opens its curve, and makes its first buy of `unbIn` for `to`, free of
    ///         the snipe tax. Only the bounties contract (a bounty's approval, R6.3) or the entry's credited contributor
    ///         (R2.18) may launch, and only a site's entry has a coin. The launcher pays the gas.
    function launch(bytes32 entryId, uint256 unbIn, uint256 minCoins, uint64 deadline, address to)
        external
        nonReentrant
        returns (address coin, uint256 coinsOut)
    {
        if (block.timestamp > deadline) revert PastDeadline();
        (address contributor, bytes32 domainHash,, bool live) = settlement.entry(entryId);
        if (msg.sender != bounties && (msg.sender != contributor || !live)) revert NotLauncher();
        if (domainHash == 0) revert NotASite();
        if (coinOf[entryId] != address(0)) revert AlreadyLaunched();
        coin = Clones.cloneDeterministic(implementation, entryId);
        string memory tag = Strings.toHexString(uint256(uint32(bytes4(entryId))), 4);
        RouteCoin(coin).initialize(
            entryId, string.concat("Unbrowse route ", tag), string.concat("UR", _short(tag)), CoinMath.SUPPLY, address(this)
        );
        coinOf[entryId] = coin;
        Curve storage c = _curves[coin];
        c.entryId = entryId;
        c.launchedAt = uint64(block.timestamp);
        c.state = State.Trading;
        c.coins = CoinMath.SUPPLY;
        _record(coin, CoinMath.price(VIRTUAL_UNB, CoinMath.SUPPLY + CoinMath.VIRTUAL_COINS));
        emit Launched(entryId, coin, msg.sender);
        coinsOut = _buy(coin, c, unbIn, minCoins, to, 0);
    }

    // ─────────────────────────────────────────────────────────────── trading (R6.4, R6.6)

    /// @notice Buys coins with up to `unbIn` UNB for `to`. The trade fee goes to the platform and any snipe tax is
    ///         burned. On the buy that sells the curve's last coin, only the UNB needed is taken and the rest returned,
    ///         and graduation is tried at once.
    function buy(address coin, uint256 unbIn, uint256 minCoins, uint64 deadline, address to)
        external
        nonReentrant
        returns (uint256 coinsOut)
    {
        if (block.timestamp > deadline) revert PastDeadline();
        Curve storage c = _curves[coin];
        if (c.state != State.Trading) revert WrongState(c.state);
        _expireIfLate(coin, c);
        coinsOut = _buy(coin, c, unbIn, minCoins, to, snipeTaxBps(coin));
    }

    /// @notice Sells `coinsIn` back to the curve for at least `minUnb`, paid to `to` after the trade fee.
    function sell(address coin, uint256 coinsIn, uint256 minUnb, uint64 deadline, address to)
        external
        nonReentrant
        returns (uint256 unbOut)
    {
        if (block.timestamp > deadline) revert PastDeadline();
        if (to == address(0)) revert ZeroAddress();
        if (coinsIn == 0) revert ZeroAmount();
        Curve storage c = _curves[coin];
        if (c.state != State.Trading) revert WrongState(c.state);
        _expireIfLate(coin, c);
        uint256 fee;
        (unbOut, fee) = quoteSell(coin, coinsIn);
        if (unbOut < minUnb || unbOut == 0) revert Slippage(unbOut, minUnb);
        c.unb -= unbOut + fee;
        c.coins += coinsIn;
        IERC20(coin).safeTransferFrom(msg.sender, address(this), coinsIn);
        if (fee != 0) unb.safeTransfer(platform, fee);
        unb.safeTransfer(to, unbOut);
        _record(coin, price(coin));
        emit Sold(coin, msg.sender, to, coinsIn, unbOut, fee);
    }

    function _buy(address coin, Curve storage c, uint256 unbIn, uint256 minCoins, address to, uint256 taxBps)
        private
        returns (uint256 coinsOut)
    {
        if (to == address(0)) revert ZeroAddress();
        if (unbIn == 0) revert ZeroAmount();
        uint256 used;
        uint256 fee;
        uint256 tax;
        (coinsOut, used, fee, tax) = _quoteBuy(c, unbIn, taxBps);
        if (coinsOut == 0) revert NothingBought();
        // A partial fill scales the minimum by the share of the offer it used.
        uint256 floor_ = Math.mulDiv(minCoins, used, unbIn, Math.Rounding.Ceil);
        if (coinsOut < floor_) revert Slippage(coinsOut, floor_);
        unb.safeTransferFrom(msg.sender, address(this), used);
        c.unb += used - fee - tax;
        c.coins -= coinsOut;
        if (fee != 0) unb.safeTransfer(platform, fee);
        if (tax != 0) _burn(tax);
        IERC20(coin).safeTransfer(to, coinsOut);
        if (used < unbIn) emit Refunded(coin, msg.sender, unbIn - used);
        _record(coin, price(coin));
        emit Bought(coin, msg.sender, to, used, coinsOut, fee, tax);
        if (c.coins == CoinMath.HELD) {
            c.state = State.Ready;
            emit Ready(coin);
            // Graduation is tried here with gas it is sure of, and can be retried by anyone: a failure never undoes
            // the buy. Too little gas left refuses the buy instead (EIP-150 keeps 1/64 back from the call).
            if (gasleft() < GRADUATION_GAS + GRADUATION_GAS / 32) revert LowGas();
            try this.graduate{gas: GRADUATION_GAS}(coin) {}
            catch {
                emit GraduationFailed(coin);
            }
        }
    }

    function _quoteBuy(Curve storage c, uint256 unbIn, uint256 taxBps)
        private
        view
        returns (uint256 coinsOut, uint256 used, uint256 fee, uint256 tax)
    {
        if (c.state != State.Trading || unbIn == 0) return (0, 0, 0, 0);
        uint256 totalBps = TRADE_FEE_BPS + taxBps;
        uint256 net = CoinMath.netFromGross(unbIn, totalBps);
        uint256 unbReserve = c.unb + VIRTUAL_UNB;
        uint256 coinReserve = c.coins + CoinMath.VIRTUAL_COINS;
        uint256 sellable = c.coins - CoinMath.HELD;
        coinsOut = CoinMath.buyOutput(unbReserve, coinReserve, net);
        used = unbIn;
        if (coinsOut >= sellable) {
            coinsOut = sellable;
            net = CoinMath.requiredBuyInput(unbReserve, coinReserve, coinsOut);
            used = CoinMath.grossFromNet(net, totalBps);
            if (used > unbIn) used = unbIn;
        }
        uint256 cut = used - net;
        fee = CoinMath.feeFromGross(used, TRADE_FEE_BPS);
        if (fee > cut) fee = cut;
        tax = cut - fee;
    }

    // ─────────────────────────────────────────────────────────────── graduation (R6.5)

    /// @notice Graduates a coin whose curve has sold out: the UNB the curve raised and the held-back coins seed a
    ///         full-range Uniswap v4 pool at the curve's last price, and `CoinPools` keeps the position forever. Anyone
    ///         may call it.
    function graduate(address coin) external {
        Curve storage c = _curves[coin];
        if (c.state != State.Ready) revert WrongState(c.state);
        uint256 unbAmount = c.unb;
        uint256 coinAmount = c.coins;
        (address c0,) = _sorted(coin);
        uint160 sqrtP = c0 == coin
            ? CoinMath.sqrtPriceX96(coinAmount + CoinMath.VIRTUAL_COINS, unbAmount + VIRTUAL_UNB)
            : CoinMath.sqrtPriceX96(unbAmount + VIRTUAL_UNB, coinAmount + CoinMath.VIRTUAL_COINS);
        c.state = State.Graduated;
        c.unb = 0;
        c.coins = 0;
        unb.safeTransfer(address(pools), unbAmount);
        IERC20(coin).safeTransfer(address(pools), coinAmount);
        pools.seed(coin, unbAmount, coinAmount, sqrtP);
        emit Graduated(coin, unbAmount, coinAmount, sqrtP);
    }

    /// @notice `CoinPools` reports a graduated coin's price after each swap, for the time-weighted price.
    function record(address coin, uint256 p) external {
        if (msg.sender != address(pools)) revert NotPools();
        _record(coin, p);
    }

    // ─────────────────────────────────────────────────────────────── refunds (R6.7a)

    /// @notice Ends trading on a coin not graduated by its deadline. Anyone may call it once the deadline has passed.
    function expire(address coin) external {
        Curve storage c = _curves[coin];
        if (c.state != State.Trading && c.state != State.Ready) revert WrongState(c.state);
        if (block.timestamp <= uint256(c.launchedAt) + GRADUATION_DEADLINE) revert TooEarly();
        _expire(coin, c);
    }

    /// @notice Returns `coins` of an expired coin for their pro-rata share of the UNB its curve holds.
    function redeem(address coin, uint256 coins) external nonReentrant returns (uint256 unbOut) {
        Curve storage c = _curves[coin];
        if (c.state != State.Expired) revert WrongState(c.state);
        if (coins == 0) revert ZeroAmount();
        unbOut = Math.mulDiv(c.unb, coins, c.circulating);
        c.unb -= unbOut;
        c.circulating -= coins;
        IERC20(coin).safeTransferFrom(msg.sender, address(this), coins);
        unb.safeTransfer(msg.sender, unbOut);
        emit Redeemed(coin, msg.sender, coins, unbOut);
    }

    /// @dev A coin past its deadline trades no more, even before anyone calls `expire`.
    function _expireIfLate(address, Curve storage c) private view {
        if (block.timestamp > uint256(c.launchedAt) + GRADUATION_DEADLINE) revert WrongState(State.Expired);
    }

    function _expire(address coin, Curve storage c) private {
        c.state = State.Expired;
        c.circulating = CoinMath.SUPPLY - c.coins;
        emit Expired(coin, c.unb, c.circulating);
    }

    // ─────────────────────────────────────────────────────────────── internals

    function _record(address coin, uint256 p) private {
        Oracle storage o = _oracle[coin];
        uint64 now_ = uint64(block.timestamp);
        if (o.t != 0) o.cum += uint256(o.price) * (now_ - o.t);
        o.t = now_;
        o.price = uint192(p);
        Snap[SNAPS] storage s = _snaps[coin];
        if (o.count == 0 || now_ >= s[o.head].t + SNAP_EVERY) {
            uint8 next = o.count == 0 ? 0 : uint8((uint256(o.head) + 1) % SNAPS);
            s[next] = Snap(now_, o.cum);
            o.head = next;
            if (o.count < SNAPS) o.count += 1;
        }
    }

    function _burn(uint256 amount) private {
        try IBurnable(address(unb)).burn(amount) {}
        catch {
            unb.safeTransfer(BURN, amount);
        }
    }

    function _sorted(address coin) private view returns (address c0, address c1) {
        return coin < address(unb) ? (coin, address(unb)) : (address(unb), coin);
    }

    /// @dev "0x1a2b3c4d" → "1A2B": four hex digits for a ticker.
    function _short(string memory tag) private pure returns (string memory) {
        bytes memory b = bytes(tag);
        bytes memory out = new bytes(4);
        for (uint256 i; i < 4; ++i) {
            bytes1 ch = b[i + 2];
            out[i] = ch >= 0x61 && ch <= 0x66 ? bytes1(uint8(ch) - 32) : ch;
        }
        return string(out);
    }
}
