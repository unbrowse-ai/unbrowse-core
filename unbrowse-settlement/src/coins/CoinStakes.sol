// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";
import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";
import {MerkleProof} from "@openzeppelin/contracts/utils/cryptography/MerkleProof.sol";
import {EnumerableSet} from "@openzeppelin/contracts/utils/structs/EnumerableSet.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";

/// @dev What the stakes read of Settlement to check a failed line's voucher (`noteFailed`).
interface IVouchers {
    struct Voucher {
        address payer;
        address agent;
        uint64 epoch;
        uint256 cumulative;
        uint64 lines;
        uint64 passedLines;
        bytes32 receiptsRoot;
    }

    struct Line {
        uint256 index;
        bytes32 entryId;
        uint256 amount;
        bool passed;
        address[] holders;
        uint256 bounty;
    }

    function voucherDigest(Voucher calldata v) external view returns (bytes32);
    function lineLeaf(Line calldata line) external pure returns (bytes32);
    function termsFor(address payer, address agent, uint64 epoch) external view returns (uint256 cap, uint64 expiry);
    function epoch() external view returns (uint64);
    function usdc() external view returns (IERC20);
    function entryRoute(bytes32 entryId) external view returns (bytes32);
}

interface ICoins {
    function coinOf(bytes32 entryId) external view returns (address);
    function twap(address coin, uint64 window) external view returns (uint256);
    function unb() external view returns (IERC20);
}

/// @title Staking route coins, checks, and what security reads (R6.7, R6.8, R6.9, R6.10, R8.1 to R8.3)
/// @notice Holders stake an entry's coin here to earn from the entry's paid calls. Staked coins earn only once their
///         wallet has checked the entry (R6.8): Settlement tells this contract of every claimed line, and a passed
///         line that counts checks the entry for its payer, and for the entry's contributor when another identity paid.
///         Unstaking takes `UNSTAKE_DELAY`, during which the coins earn nothing (R6.7). Earnings come in three tokens:
///         USDC, the stakers' part of every paid call's contributor share (R6.9), and UNB and the coin itself, the coin
///         pool's trading fees after graduation (R6.5). Each is a running sum per coin: a holder's earnings are its
///         stake times the sum's growth while it earned, claimed whenever it chooses, so no write ever loops over
///         holders (R6.10).
///
///         It also holds what the security rank reads (R8.1 to R8.3), all written by claims and stakes, never by a
///         client's say-so: each wallet's stake and since when, its check and its latest paid call's outcome on each
///         entry, and its record of paid checks across routes. `security` computes an entry's security from them in a
///         view, for clients to call.
/// @dev No owner and no admin. Settlement, the coins and the bounties are fixed at construction.
contract CoinStakes is ReentrancyGuard {
    using SafeERC20 for IERC20;
    using EnumerableSet for EnumerableSet.AddressSet;

    // ─────────────────────────────────────────────────────────────── parameters (protocol/params.toml)

    uint64 public constant UNSTAKE_DELAY = 24 hours; // route_coin.unstake_delay
    uint64 public constant STAKE_AGE = 72 hours; // rank.stake_age
    uint64 public constant PRICE_WINDOW = 72 hours; // rank.price_window
    uint64 public constant IDENTITY_EPOCHS = 30; // rank.identity_window, in epochs of a day
    /// @notice A check counts toward security for this many epochs after the passed line (or bounty) that made it. A
    ///         payer pays an entry once (§77) and runs the kept body free after, so later failures never reach the chain;
    ///         a check that lapses instead makes every staker show again, by a paid call that passes, that the route
    ///         still works. A broken route can't pass one, so its stakers drop out of security without anyone reporting.
    uint64 public constant CHECK_EPOCHS = 7; // rank.check_window, in epochs of a day (proposed)
    uint256 public constant IDENTITY_CHECKS = 10; // rank.identity_checks
    uint256 public constant IDENTITY_ROUTES = 3; // rank.identity_routes
    uint256 private constant ACC = 1e36;
    /// @dev Square roots are taken of values scaled by this, so `(Σ √s_i)²` keeps 18 decimals of precision.
    uint256 private constant ROOT_SCALE = 1e18;
    uint256 private constant TOKENS = 3; // 0 USDC, 1 UNB, 2 the coin

    struct Position {
        uint128 staked;
        uint64 since; // stake-weighted time the staked coins were staked
        uint128 unstaking;
        uint64 readyAt;
        uint256[TOKENS] debt;
        uint256[TOKENS] owed;
    }

    /// @dev A wallet's standing on one entry. `passEpoch`/`passIndex` and `failEpoch`/`failIndex` place its latest passed
    ///      and failed paid lines (voucher epoch, line index); the later of the two is its latest call (R8.2).
    ///      `freshEpoch` is the epoch of the latest passed line that checked it, as payer or as the serving
    ///      contributor, or of the bounty that did; the check counts toward security until `CHECK_EPOCHS` after it.
    struct Standing {
        bool checked;
        uint64 passEpoch;
        uint64 passIndex;
        uint64 failEpoch;
        uint64 failIndex;
        uint64 freshEpoch;
    }

    /// @dev A wallet's record of paid checks (R8.3): passed lines per epoch over the last `IDENTITY_EPOCHS`, as a ring,
    ///      and the `IDENTITY_ROUTES` routes it most recently paid a passed line on, each with its epoch.
    struct Record {
        uint64 last; // the newest epoch the ring holds
        uint16[30] perEpoch;
        bytes32[3] routes;
        uint64[3] routeEpoch;
    }

    IVouchers public immutable settlement;
    ICoins public immutable coins;
    address public immutable bounties;
    address public immutable pools;
    IERC20 public immutable usdc;
    IERC20 public immutable unb;

    mapping(address coin => mapping(address wallet => Position)) private _pos;
    mapping(address coin => uint256) public totalStaked;
    /// @notice Staked coins whose wallets have checked the entry: what each earning sum is divided over.
    mapping(address coin => uint256) public earningStaked;
    mapping(address coin => uint256[TOKENS]) private _acc;
    mapping(address coin => EnumerableSet.AddressSet) private _stakers;
    mapping(bytes32 entryId => mapping(address wallet => Standing)) private _standing;
    mapping(address wallet => Record) private _record;

    event Staked(address indexed coin, address indexed wallet, uint256 amount, address from);
    event UnstakeRequested(address indexed coin, address indexed wallet, uint256 amount, uint64 readyAt);
    event Unstaked(address indexed coin, address indexed wallet, uint256 amount);
    event Rewarded(address indexed coin, address indexed token, uint256 amount);
    event Claimed(address indexed coin, address indexed wallet, uint256 usdc, uint256 unb, uint256 coins);
    event Checked(bytes32 indexed entryId, address indexed wallet);
    event Outcome(bytes32 indexed entryId, address indexed wallet, uint64 epoch, uint64 index, bool passed);

    error NotSettlement();
    error NotBounties();
    error NotPools();
    error ZeroAmount();
    error NotLaunched();
    error TooEarly();
    error Insufficient();
    error BadSignature();
    error NotAuthorized();
    error BadProof();
    error NotFailed();
    error NoEarners();

    constructor(IVouchers settlement_, ICoins coins_, address bounties_, address pools_, IERC20 usdc_, IERC20 unb_) {
        settlement = settlement_;
        coins = coins_;
        bounties = bounties_;
        pools = pools_;
        usdc = usdc_;
        unb = unb_;
    }

    // ─────────────────────────────────────────────────────────────── views

    function position(address coin, address wallet)
        external
        view
        returns (uint256 staked, uint64 since, uint256 unstaking, uint64 readyAt)
    {
        Position storage p = _pos[coin][wallet];
        return (p.staked, p.since, p.unstaking, p.readyAt);
    }

    /// @notice What `wallet` may claim on `coin` now: USDC, UNB and coins.
    function earned(address coin, address wallet) public view returns (uint256[TOKENS] memory out) {
        Position storage p = _pos[coin][wallet];
        bytes32 entryId = RouteCoinLike(coin).entryId();
        bool earns = _standing[entryId][wallet].checked;
        for (uint256 t; t < TOKENS; ++t) {
            out[t] = p.owed[t] + (earns ? Math.mulDiv(p.staked, _acc[coin][t], ACC) - p.debt[t] : 0);
        }
    }

    /// @notice The first epoch in which `wallet`'s check of `entryId` no longer counts toward security, unless a paid
    ///         call that passes renews it first; 0 if it never checked the entry.
    function checkedUntil(bytes32 entryId, address wallet) external view returns (uint64) {
        Standing storage s = _standing[entryId][wallet];
        return s.checked ? s.freshEpoch + CHECK_EPOCHS : 0;
    }

    function standing(bytes32 entryId, address wallet)
        external
        view
        returns (bool checked, bool latestPassed, uint64 passEpoch, uint64 failEpoch)
    {
        Standing storage s = _standing[entryId][wallet];
        return (s.checked, _latestPassed(s), s.passEpoch, s.failEpoch);
    }

    /// @notice `wallet`'s record over the last `IDENTITY_EPOCHS`: passed lines it paid, and distinct routes (counted up
    ///         to `IDENTITY_ROUTES`), and whether that is enough for it to count as its own identity (R8.3).
    function record(address wallet) public view returns (uint256 checks, uint256 routes, bool counts) {
        Record storage r = _record[wallet];
        uint64 now_ = settlement.epoch();
        if (r.last + IDENTITY_EPOCHS > now_) {
            for (uint64 e = now_ + 1 > IDENTITY_EPOCHS ? now_ + 1 - IDENTITY_EPOCHS : 0; e <= r.last; ++e) {
                checks += r.perEpoch[e % IDENTITY_EPOCHS];
            }
        }
        for (uint256 i; i < IDENTITY_ROUTES; ++i) {
            if (r.routes[i] != 0 && r.routeEpoch[i] + IDENTITY_EPOCHS > now_) routes += 1;
        }
        counts = checks >= IDENTITY_CHECKS && routes >= IDENTITY_ROUTES;
    }

    function stakersOf(address coin) external view returns (address[] memory) {
        return _stakers[coin].values();
    }

    /// @notice An entry's security, `S = (Σ_i √s_i)²` (R8.1): `s_i` is the stake of wallet `i`, valued in UNB at the
    ///         coin's time-weighted price over `PRICE_WINDOW`, counted only if it is staked, its wallet checked the entry
    ///         within the last `CHECK_EPOCHS`, its own latest paid call on the entry passed, and it has stayed staked
    ///         `STAKE_AGE` (R8.2). Wallets
    ///         without a record of paid checks (R8.3) are summed and counted as one. A view for clients: the rank is a
    ///         client rule (R8.4), read from what the contracts hold.
    function security(bytes32 entryId) external view returns (uint256 s, uint256 counted, uint256 pooled) {
        address coin = coins.coinOf(entryId);
        if (coin == address(0)) return (0, 0, 0);
        uint256 px = coins.twap(coin, PRICE_WINDOW);
        uint64 now_ = settlement.epoch();
        EnumerableSet.AddressSet storage set = _stakers[coin];
        uint256 rootSum;
        for (uint256 i; i < set.length(); ++i) {
            address w = set.at(i);
            Position storage p = _pos[coin][w];
            Standing storage st = _standing[entryId][w];
            if (p.staked == 0 || !st.checked || !_latestPassed(st) || st.freshEpoch + CHECK_EPOCHS <= now_) continue;
            if (block.timestamp < uint256(p.since) + STAKE_AGE) continue;
            uint256 v = Math.mulDiv(p.staked, px, 1e18);
            (,, bool own) = record(w);
            if (own) {
                rootSum += Math.sqrt(v * ROOT_SCALE);
                counted += v;
            } else {
                pooled += v;
            }
        }
        rootSum += Math.sqrt(pooled * ROOT_SCALE);
        s = rootSum * rootSum / ROOT_SCALE;
    }

    // ─────────────────────────────────────────────────────────────── staking (R6.7)

    function stake(address coin, uint256 amount) external nonReentrant {
        _stake(coin, msg.sender, msg.sender, amount);
    }

    /// @notice The bounties stake a launching bounty's coins for the lister and the poster (R6.3).
    function stakeFor(address coin, address wallet, uint256 amount) external nonReentrant {
        if (msg.sender != bounties) revert NotBounties();
        _stake(coin, wallet, msg.sender, amount);
    }

    /// @notice Starts unstaking `amount`: it stops earning now and can be withdrawn after `UNSTAKE_DELAY`. A further
    ///         request adds to what is unstaking and restarts the wait.
    function requestUnstake(address coin, uint256 amount) external nonReentrant {
        Position storage p = _pos[coin][msg.sender];
        if (amount == 0) revert ZeroAmount();
        if (amount > p.staked) revert Insufficient();
        bool earns = _earns(coin, msg.sender);
        _settle(coin, p, earns);
        p.staked -= uint128(amount);
        p.unstaking += uint128(amount);
        p.readyAt = uint64(block.timestamp) + UNSTAKE_DELAY;
        totalStaked[coin] -= amount;
        if (earns) earningStaked[coin] -= amount;
        _debt(coin, p, earns);
        emit UnstakeRequested(coin, msg.sender, amount, p.readyAt);
    }

    function withdraw(address coin) external nonReentrant returns (uint256 amount) {
        Position storage p = _pos[coin][msg.sender];
        amount = p.unstaking;
        if (amount == 0) revert ZeroAmount();
        if (block.timestamp < p.readyAt) revert TooEarly();
        p.unstaking = 0;
        if (p.staked == 0) _stakers[coin].remove(msg.sender);
        IERC20(coin).safeTransfer(msg.sender, amount);
        emit Unstaked(coin, msg.sender, amount);
    }

    /// @notice Pays the caller everything it has earned on `coin` (R6.10).
    function claim(address coin) external nonReentrant returns (uint256[TOKENS] memory paid) {
        Position storage p = _pos[coin][msg.sender];
        bool earns = _earns(coin, msg.sender);
        _settle(coin, p, earns);
        paid = p.owed;
        p.owed = [uint256(0), 0, 0];
        _debt(coin, p, earns);
        if (paid[0] != 0) usdc.safeTransfer(msg.sender, paid[0]);
        if (paid[1] != 0) unb.safeTransfer(msg.sender, paid[1]);
        if (paid[2] != 0) IERC20(coin).safeTransfer(msg.sender, paid[2]);
        emit Claimed(coin, msg.sender, paid[0], paid[1], paid[2]);
    }

    // ─────────────────────────────────────────────────────────────── what pays in

    /// @notice How much of `amount`, the stakers' part of a line's contributor share, this contract takes for `entryId`'s
    ///         coin: all of it while staked, checked coins exist, else nothing, and Settlement pays the contributor
    ///         instead (R6.9). Settlement sends what it took right after.
    function take(bytes32 entryId, uint256 amount) external returns (uint256 took) {
        if (msg.sender != address(settlement)) revert NotSettlement();
        address coin = coins.coinOf(entryId);
        if (coin == address(0) || amount == 0) return 0;
        uint256 e = earningStaked[coin];
        if (e == 0) return 0;
        _acc[coin][0] += Math.mulDiv(amount, ACC, e);
        emit Rewarded(coin, address(usdc), amount);
        return amount;
    }

    /// @notice `CoinPools` gives a graduated coin's pool fees, already sent here, to its staked, checked holders. With
    ///         none, UNB is burned and coins stay here, unowned.
    function reward(address coin, address token, uint256 amount) external {
        if (msg.sender != pools) revert NotPools();
        uint256 e = earningStaked[coin];
        if (e == 0) {
            if (token == address(unb)) unb.safeTransfer(0x000000000000000000000000000000000000dEaD, amount);
            return;
        }
        _acc[coin][token == address(unb) ? 1 : 2] += Math.mulDiv(amount, ACC, e);
        emit Rewarded(coin, token, amount);
    }

    // ─────────────────────────────────────────────────────────────── what claims record

    /// @notice Settlement reports each claimed line on a site's entry: `payer` paid it, `index` in its voucher of
    ///         epoch `epoch`, and whether it `passed`. A passed line that `counts` (it paid at least the listed price,
    ///         R4.33, served by another identity) checks the entry for the payer and, when another identity paid, for
    ///         the entry's contributor (R6.8), and adds to the payer's record (R8.3). Every claimed line updates the
    ///         payer's latest outcome on the entry (R8.2).
    function line(bytes32 entryId, bytes32 route, address payer, address contributor, uint64 epoch_, uint64 index, bool passed, bool counts)
        external
    {
        if (msg.sender != address(settlement)) revert NotSettlement();
        _outcome(entryId, payer, epoch_, index, passed);
        if (!passed || !counts) return;
        _check(entryId, payer, epoch_);
        if (contributor != payer) _check(entryId, contributor, epoch_);
        _addRecord(payer, route, epoch_);
    }

    /// @notice Records a failed line within the payer's free-failure cap, which Settlement never sees because it pays
    ///         nothing (R4.20): its signed voucher and Merkle proof show the payer marked its call on the entry failed,
    ///         and the payer's latest outcome on the entry becomes a failure if the line is later than what is recorded
    ///         (R8.2). Anyone may submit it; it moves no money.
    function noteFailed(
        IVouchers.Voucher calldata v,
        bytes calldata agentSig,
        IVouchers.Line calldata ln,
        bytes32[] calldata proof
    ) external {
        if (ln.passed) revert NotFailed();
        (address signer, ECDSA.RecoverError err,) = ECDSA.tryRecover(settlement.voucherDigest(v), agentSig);
        if (err != ECDSA.RecoverError.NoError || signer != v.agent) revert BadSignature();
        (uint256 cap,) = settlement.termsFor(v.payer, v.agent, v.epoch);
        if (cap == 0) revert NotAuthorized();
        if (!MerkleProof.verifyCalldata(proof, v.receiptsRoot, settlement.lineLeaf(ln))) revert BadProof();
        _outcome(ln.entryId, v.payer, v.epoch, uint64(ln.index), false);
    }

    /// @notice A bounty's approval checks its entry for the lister and the poster, from the approving call (R6.3).
    function markChecked(bytes32 entryId, address wallet) external {
        if (msg.sender != bounties) revert NotBounties();
        _check(entryId, wallet, settlement.epoch());
    }

    // ─────────────────────────────────────────────────────────────── internals

    function _stake(address coin, address wallet, address from, uint256 amount) private {
        if (amount == 0) revert ZeroAmount();
        bytes32 entryId = RouteCoinLike(coin).entryId();
        if (coins.coinOf(entryId) != coin) revert NotLaunched();
        Position storage p = _pos[coin][wallet];
        bool earns = _standing[entryId][wallet].checked;
        _settle(coin, p, earns);
        IERC20(coin).safeTransferFrom(from, address(this), amount);
        uint256 before = p.staked;
        p.since = uint64((uint256(p.since) * before + block.timestamp * amount) / (before + amount));
        p.staked = uint128(before + amount);
        totalStaked[coin] += amount;
        if (earns) earningStaked[coin] += amount;
        _debt(coin, p, earns);
        _stakers[coin].add(wallet);
        emit Staked(coin, wallet, amount, from);
    }

    function _check(bytes32 entryId, address wallet, uint64 epoch_) private {
        Standing storage s = _standing[entryId][wallet];
        if (epoch_ > s.freshEpoch) s.freshEpoch = epoch_;
        if (s.checked) return;
        address coin = coins.coinOf(entryId);
        if (coin != address(0)) {
            Position storage p = _pos[coin][wallet];
            // Stake held before the check starts earning now; its debt starts at the sums as they stand.
            if (p.staked != 0) {
                earningStaked[coin] += p.staked;
                _debt(coin, p, true);
            }
        }
        s.checked = true;
        emit Checked(entryId, wallet);
    }

    function _outcome(bytes32 entryId, address wallet, uint64 epoch_, uint64 index, bool passed) private {
        Standing storage s = _standing[entryId][wallet];
        if (passed) {
            if (epoch_ > s.passEpoch || (epoch_ == s.passEpoch && index >= s.passIndex)) {
                s.passEpoch = epoch_;
                s.passIndex = index;
            }
        } else if (epoch_ > s.failEpoch || (epoch_ == s.failEpoch && index >= s.failIndex)) {
            s.failEpoch = epoch_;
            s.failIndex = index;
        }
        emit Outcome(entryId, wallet, epoch_, index, passed);
    }

    function _latestPassed(Standing storage s) private view returns (bool) {
        if (s.failEpoch == 0) return true;
        return s.passEpoch > s.failEpoch || (s.passEpoch == s.failEpoch && s.passIndex > s.failIndex);
    }

    function _addRecord(address wallet, bytes32 route, uint64 e) private {
        Record storage r = _record[wallet];
        if (e > r.last) {
            // Clear the ring's slots for the epochs skipped since the newest one it holds.
            uint64 from = r.last + 1;
            if (e - r.last > IDENTITY_EPOCHS || r.last == 0) from = e + 1 > IDENTITY_EPOCHS ? e + 1 - IDENTITY_EPOCHS : 0;
            for (uint64 x = from; x <= e; ++x) {
                r.perEpoch[x % IDENTITY_EPOCHS] = 0;
            }
            r.last = e;
        }
        if (e + IDENTITY_EPOCHS > r.last) {
            uint16 c = r.perEpoch[e % IDENTITY_EPOCHS];
            if (c < type(uint16).max) r.perEpoch[e % IDENTITY_EPOCHS] = c + 1;
        }
        uint256 oldest;
        for (uint256 i; i < IDENTITY_ROUTES; ++i) {
            if (r.routes[i] == route) {
                if (e > r.routeEpoch[i]) r.routeEpoch[i] = e;
                return;
            }
            if (r.routeEpoch[i] < r.routeEpoch[oldest]) oldest = i;
        }
        r.routes[oldest] = route;
        r.routeEpoch[oldest] = e;
    }

    function _earns(address coin, address wallet) private view returns (bool) {
        return _standing[RouteCoinLike(coin).entryId()][wallet].checked;
    }

    function _settle(address coin, Position storage p, bool earns) private {
        if (!earns) return;
        for (uint256 t; t < TOKENS; ++t) {
            p.owed[t] += Math.mulDiv(p.staked, _acc[coin][t], ACC) - p.debt[t];
        }
    }

    function _debt(address coin, Position storage p, bool earns) private {
        for (uint256 t; t < TOKENS; ++t) {
            p.debt[t] = earns ? Math.mulDiv(p.staked, _acc[coin][t], ACC) : 0;
        }
    }
}

interface RouteCoinLike {
    function entryId() external view returns (bytes32);
}
