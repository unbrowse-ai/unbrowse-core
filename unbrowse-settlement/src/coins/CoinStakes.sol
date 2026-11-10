// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";
import {ReentrancyGuardTransient} from "@openzeppelin/contracts/utils/ReentrancyGuardTransient.sol";
import {CoinState, ICoinSettlement, ICoinStakes, IRouteCoins} from "./ICoins.sol";

/// @title Staked route coins, checks, and what stake earns (`coin.stake`, `coin.check`, `coin.holders-share`,
///        `coin.claims`, `rank.exit-delay`, `rank.counted-stake`)
/// @notice A wallet stakes a coin in lots, one per exit delay it chose. A lot's coins earn from the epoch after they
///         are staked, and only while the wallet has checked the entry. A paid line's route share is offered to the
///         coin's staked, checked, earning coins at the same part per coin of the fixed supply (`coin.fetch-pays`):
///         `payHolders` takes their part and adds it to the coin's running sum, which holders pull with `claim`.
///         Pool fees from a graduated coin come the same way (`addPoolFees`). Nothing here moves a wallet's coins but
///         its own call, the fetch's or a bounty's purchase for it, and its own withdrawal.
/// @dev Accounting is lazy and bounded. Per coin there is one earning total and one pending bucket: everything staked
///      in an epoch earns from the next, so one bucket holds it, and the first touch of a later epoch rolls it into the
///      total and records the running sums at that moment (`_accAt`). Per wallet the same holds for its own pending
///      coins, which earn from the recorded sums of their epoch. A wallet's lots number at most `MAX_LOTS`. Each payout
///      raises the sum by `⌊paid · ACC / earning⌋`, so what all holders can ever claim is at most what was paid in; the
///      rest is rounding dust that stays here.
contract CoinStakes is ICoinStakes, ReentrancyGuardTransient {
    using SafeERC20 for IERC20;

    /// @dev Running sums, one per currency a holder is paid in: paid per earning coin, scaled by `ACC`.
    struct Sums {
        uint256 usdc;
        uint256 unb;
        uint256 coins;
    }

    /// @dev One coin's books. `earning` and `pending` count only checked wallets' coins; `staked` counts every coin
    ///      staked and not asked back.
    struct Book {
        Sums acc;
        uint256 earning;
        uint256 pending;
        uint64 pendingFrom;
        bytes32 entryId;
        uint256 staked;
        uint256 waitingUnb;
        uint256 waitingCoins;
    }

    struct Slot {
        uint64 delay;
        uint64 readyAt;
        uint256 earning;
        uint256 pending;
        uint256 unstaking;
    }

    /// @dev A wallet's stake in one coin. `earning` and `pending` are its lots' sums; all its pending coins earn from
    ///      `pendingFrom`, since every touch rolls what came due.
    struct Position {
        Sums owed;
        Sums snap;
        uint256 earning;
        uint256 pending;
        uint64 pendingFrom;
        Slot[] lots;
    }

    struct Latest {
        uint64 epoch;
        bool passed;
    }

    uint256 private constant ACC = 1e36;
    uint256 private constant NONE = type(uint256).max;
    /// @notice The most lots a wallet holds in one coin: the most distinct exit delays it can choose at once.
    uint256 public constant MAX_LOTS = 8;
    /// @notice The longest exit delay, in seconds: a bound on the type, not a policy (about 136 years).
    uint64 public constant MAX_DELAY = type(uint32).max;

    IRouteCoins public immutable COINS;
    IERC20 public immutable USDC;
    IERC20 public immutable UNB;
    ICoinSettlement public immutable SETTLEMENT;
    address public immutable FETCH;
    address public immutable BOUNTIES;
    address public immutable GRADUATION;
    uint256 public immutable SUPPLY;
    /// @notice `route_coin.unstake_delay`: the exit delay of a fetch's or a bounty's stake for a wallet that named none.
    uint64 public immutable DEFAULT_DELAY;

    mapping(address coin => Book) private _books;
    mapping(address coin => mapping(uint64 epoch => Sums)) private _accAt;
    mapping(address coin => mapping(address wallet => Position)) private _positions;
    mapping(bytes32 entryId => mapping(address wallet => bool)) public checked;
    mapping(bytes32 entryId => mapping(address wallet => Latest)) private _latest;
    /// @dev A wallet's fetch delay plus one; zero when it named none.
    mapping(address wallet => uint64) private _fetchDelay;
    /// @dev The highest epoch Settlement has reported: the clock never runs back here, whatever Settlement says.
    uint64 private _lastEpoch;

    error ZeroAddress();
    error ZeroAmount();
    error BadDelay();
    error NotAllowed();
    error UnknownCoin();
    error TooManyLots();
    error NoLot();
    error MoreThanStaked();
    error NotReady(uint64 readyAt);
    error NothingOwed();
    error AmountNotReceived(uint256 expected, uint256 received);
    error NotWired(address named);
    error MoreThanSupply(uint256 amount);

    constructor(IRouteCoins coins, IERC20 usdc, ICoinSettlement settlement, address fetch, uint64 defaultDelay) {
        if (
            address(coins) == address(0) || address(usdc) == address(0) || address(settlement) == address(0)
                || fetch == address(0)
        ) revert ZeroAddress();
        if (address(usdc).code.length == 0) revert ZeroAddress();
        if (defaultDelay == 0 || defaultDelay > MAX_DELAY) revert BadDelay();
        // The coins and this contract read one Settlement; the fetch, deployed next, checks that it is the one named.
        if (address(coins.SETTLEMENT()) != address(settlement)) revert NotWired(address(coins.SETTLEMENT()));
        if (fetch == address(coins) || fetch == coins.BOUNTIES()) revert NotWired(fetch);
        COINS = coins;
        USDC = usdc;
        UNB = IERC20(coins.UNB());
        SETTLEMENT = settlement;
        FETCH = fetch;
        BOUNTIES = coins.BOUNTIES();
        GRADUATION = address(coins.GRADUATION());
        SUPPLY = coins.SUPPLY();
        DEFAULT_DELAY = defaultDelay;
    }

    // ─────────────────────────────────────────────────────────────── staking

    /// @inheritdoc ICoinStakes
    function stake(address coin, uint256 amount, uint64 delay) external nonReentrant {
        if (amount == 0) revert ZeroAmount();
        if (delay > MAX_DELAY) revert BadDelay();
        _stake(coin, msg.sender, msg.sender, amount, delay);
    }

    /// @inheritdoc ICoinStakes
    function stakeFor(address coin, address wallet, uint256 amount) external nonReentrant returns (bool) {
        if (msg.sender != FETCH && msg.sender != BOUNTIES) revert NotAllowed();
        if (wallet == address(0)) revert ZeroAddress();
        if (amount == 0) revert ZeroAmount();
        uint64 delay = fetchDelayOf(wallet);
        Position storage p = _positions[coin][wallet];
        if (_lotOf(p, delay) == NONE && p.lots.length >= MAX_LOTS) {
            IERC20(coin).safeTransferFrom(msg.sender, wallet, amount);
            return false;
        }
        _stake(coin, wallet, msg.sender, amount, delay);
        return true;
    }

    /// @inheritdoc ICoinStakes
    function setFetchDelay(uint64 delay) external {
        if (delay > MAX_DELAY) revert BadDelay();
        _fetchDelay[msg.sender] = delay + 1;
        emit FetchDelaySet(msg.sender, delay);
    }

    /// @inheritdoc ICoinStakes
    function requestUnstake(address coin, uint64 delay, uint256 amount) external nonReentrant {
        if (amount == 0) revert ZeroAmount();
        uint64 ep = _epoch();
        Book storage b = _roll(coin, ep);
        Position storage p = _positions[coin][msg.sender];
        bool isChecked = checked[b.entryId][msg.sender];
        _settle(coin, b, p, isChecked, ep);
        uint256 i = _lotOf(p, delay);
        if (i == NONE) revert NoLot();
        Slot storage l = p.lots[i];
        if (amount > l.earning + l.pending) revert MoreThanStaked();
        // Newest coins first: what was staked this epoch, then what earns.
        uint256 fromPending = Math.min(amount, l.pending);
        uint256 fromEarning = amount - fromPending;
        l.pending -= fromPending;
        l.earning -= fromEarning;
        p.pending -= fromPending;
        p.earning -= fromEarning;
        if (isChecked) {
            // After `_settle` a wallet's pending coins are in this epoch's bucket, the one `b.pending` counts.
            b.pending -= fromPending;
            b.earning -= fromEarning;
        }
        b.staked -= amount;
        l.unstaking += amount;
        l.readyAt = uint64(block.timestamp) + delay;
        emit UnstakeRequested(coin, msg.sender, delay, amount, l.readyAt);
    }

    /// @inheritdoc ICoinStakes
    function withdraw(address coin, uint64 delay) external nonReentrant returns (uint256 amount) {
        Position storage p = _positions[coin][msg.sender];
        uint256 i = _lotOf(p, delay);
        if (i == NONE) revert NoLot();
        Slot storage l = p.lots[i];
        amount = l.unstaking;
        if (amount == 0) revert ZeroAmount();
        if (block.timestamp < l.readyAt) revert NotReady(l.readyAt);
        l.unstaking = 0;
        if (l.earning == 0 && l.pending == 0) _dropLot(p, i);
        IERC20(coin).safeTransfer(msg.sender, amount);
        emit Withdrawn(coin, msg.sender, delay, amount);
    }

    // ─────────────────────────────────────────────────────────────── Settlement's hook and reports

    /// @inheritdoc ICoinStakes
    function noteLine(bytes32 entryId, address payer, address server, uint64 epoch, bool passed, bool counting)
        external
        nonReentrant
    {
        if (msg.sender != address(SETTLEMENT)) revert NotAllowed();
        // A passed line that doesn't count (R4.33) keeps no stake counting, so it leaves the flag as it was.
        if (!passed || counting) _note(entryId, payer, epoch, passed);
        if (!passed || !counting || SETTLEMENT.controllerOf(payer) == SETTLEMENT.controllerOf(server)) return;
        _check(entryId, payer);
        (address contributor,,,) = SETTLEMENT.entry(entryId);
        if (server == contributor) _check(entryId, server);
    }

    /// @inheritdoc ICoinStakes
    function reportFailed(bytes32 entryId) external {
        Latest storage l = _latest[entryId][msg.sender];
        _note(entryId, msg.sender, uint64(Math.max(l.epoch, _epoch())), false);
    }

    // ─────────────────────────────────────────────────────────────── income

    /// @inheritdoc ICoinStakes
    function payHolders(address coin, uint256 routeShare) external nonReentrant returns (uint256 toHolders) {
        Book storage b = _roll(coin, _epoch());
        uint256 e = b.earning;
        if (e == 0) return 0;
        // Each coin of the fixed supply earns the same part; only the earning, checked ones are paid it here.
        toHolders = Math.mulDiv(routeShare, e, SUPPLY);
        if (toHolders == 0) return 0;
        b.acc.usdc += Math.mulDiv(toHolders, ACC, e);
        _pullExact(USDC, toHolders);
        emit HoldersPaid(coin, toHolders);
    }

    /// @inheritdoc ICoinStakes
    function addPoolFees(address coin, uint256 unb, uint256 coins) external nonReentrant {
        if (msg.sender != GRADUATION) revert NotAllowed();
        if (COINS.stateOf(coin) == CoinState.None) revert UnknownCoin();
        Book storage b = _roll(coin, _epoch());
        _pullExact(UNB, unb);
        _pullExact(IERC20(coin), coins);
        unb += b.waitingUnb;
        coins += b.waitingCoins;
        uint256 e = b.earning;
        // With nobody earning, the fees wait for the first call that finds someone (the model's `collect`).
        if (e == 0) {
            (b.waitingUnb, b.waitingCoins) = (unb, coins);
        } else {
            (b.waitingUnb, b.waitingCoins) = (0, 0);
            b.acc.unb += Math.mulDiv(unb, ACC, e);
            b.acc.coins += Math.mulDiv(coins, ACC, e);
        }
        emit PoolFeesAdded(coin, unb, coins);
    }

    /// @inheritdoc ICoinStakes
    function claim(address coin) external nonReentrant returns (uint256 usdc, uint256 unb, uint256 coins) {
        uint64 ep = _epoch();
        Book storage b = _roll(coin, ep);
        Position storage p = _positions[coin][msg.sender];
        _settle(coin, b, p, checked[b.entryId][msg.sender], ep);
        (usdc, unb, coins) = (p.owed.usdc, p.owed.unb, p.owed.coins);
        if (usdc == 0 && unb == 0 && coins == 0) revert NothingOwed();
        delete p.owed;
        if (usdc != 0) USDC.safeTransfer(msg.sender, usdc);
        if (unb != 0) UNB.safeTransfer(msg.sender, unb);
        if (coins != 0) IERC20(coin).safeTransfer(msg.sender, coins);
        emit Claimed(coin, msg.sender, usdc, unb, coins);
    }

    // ─────────────────────────────────────────────────────────────── views

    /// @inheritdoc ICoinStakes
    function lotsOf(address coin, address wallet) external view returns (Lot[] memory lots) {
        Position storage p = _positions[coin][wallet];
        bool due = p.pending != 0 && p.pendingFrom <= _epochView();
        lots = new Lot[](p.lots.length);
        for (uint256 i; i < lots.length; ++i) {
            Slot storage s = p.lots[i];
            (uint256 earning, uint256 pending) = due ? (s.earning + s.pending, 0) : (s.earning, s.pending);
            lots[i] = Lot(s.delay, earning, pending, pending == 0 ? 0 : p.pendingFrom, s.unstaking, s.readyAt);
        }
    }

    /// @inheritdoc ICoinStakes
    function latestPassed(bytes32 entryId, address wallet) external view returns (bool passed, uint64 epoch) {
        Latest storage l = _latest[entryId][wallet];
        return (l.passed, l.epoch);
    }

    /// @inheritdoc ICoinStakes
    function totalStaked(address coin) external view returns (uint256) {
        return _books[coin].staked;
    }

    /// @inheritdoc ICoinStakes
    function earningOf(address coin) external view returns (uint256) {
        Book storage b = _books[coin];
        bool due = b.pendingFrom != 0 && b.pendingFrom <= _epochView();
        return due ? b.earning + b.pending : b.earning;
    }

    /// @inheritdoc ICoinStakes
    function owedOf(address coin, address wallet) external view returns (uint256 usdc, uint256 unb, uint256 coins) {
        Book storage b = _books[coin];
        Position storage p = _positions[coin][wallet];
        Sums memory owed = p.owed;
        if (checked[b.entryId][wallet]) {
            Sums memory snap = p.snap;
            uint256 weight = p.earning;
            if (p.pending != 0 && p.pendingFrom <= _epochView()) {
                // Not rolled yet, the bucket's sums at its epoch are the sums now: no payout has come since.
                Sums memory at = b.pendingFrom == p.pendingFrom ? b.acc : _accAt[coin][p.pendingFrom];
                _addEarnedView(owed, weight, snap, at);
                snap = at;
                weight += p.pending;
            }
            _addEarnedView(owed, weight, snap, b.acc);
        }
        return (owed.usdc, owed.unb, owed.coins);
    }

    /// @inheritdoc ICoinStakes
    function fetchDelayOf(address wallet) public view returns (uint64) {
        uint64 d = _fetchDelay[wallet];
        return d == 0 ? DEFAULT_DELAY : d - 1;
    }

    /// @notice Pool fees that came while nobody earned, waiting for the next `addPoolFees` that finds earning stake.
    function waitingOf(address coin) external view returns (uint256 unb, uint256 coins) {
        Book storage b = _books[coin];
        return (b.waitingUnb, b.waitingCoins);
    }

    // ─────────────────────────────────────────────────────────────── internals

    function _stake(address coin, address wallet, address from, uint256 amount, uint64 delay) private {
        if (amount > SUPPLY) revert MoreThanSupply(amount);
        uint64 ep = _epoch();
        Book storage b = _book(coin, ep);
        Position storage p = _positions[coin][wallet];
        bool isChecked = checked[b.entryId][wallet];
        _settle(coin, b, p, isChecked, ep);
        uint256 i = _lotOf(p, delay);
        if (i == NONE) {
            if (p.lots.length >= MAX_LOTS) revert TooManyLots();
            p.lots.push(Slot(delay, 0, 0, 0, 0));
            i = p.lots.length - 1;
        }
        // `coin.stake`: earning from the next epoch. After the roll the coin's bucket is empty or already this epoch's.
        uint64 next = ep + 1;
        p.lots[i].pending += amount;
        p.pending += amount;
        p.pendingFrom = next;
        b.pendingFrom = next;
        if (isChecked) b.pending += amount;
        b.staked += amount;
        // `_book` proved `coin` is a route coin: a plain ERC-20 that moves exactly what it is asked to.
        IERC20(coin).safeTransferFrom(from, address(this), amount);
        emit Staked(coin, wallet, from, delay, amount);
    }

    /// @dev `coin.check`: once per wallet and entry. A wallet that already holds stake in the entry's coin starts
    ///      earning on it from now: its coins join the coin's earning total, or its pending bucket if staked this epoch.
    function _check(bytes32 entryId, address wallet) private {
        if (checked[entryId][wallet]) return;
        checked[entryId][wallet] = true;
        emit Checked(entryId, wallet);
        address coin = COINS.coinOf(entryId);
        if (coin == address(0)) return;
        uint64 ep = _epoch();
        Book storage b = _roll(coin, ep);
        Position storage p = _positions[coin][wallet];
        _settle(coin, b, p, false, ep);
        b.earning += p.earning;
        b.pending += p.pending;
    }

    function _note(bytes32 entryId, address wallet, uint64 epoch, bool passed) private {
        Latest storage l = _latest[entryId][wallet];
        if (epoch < l.epoch) return; // a late claim of an earlier line never overwrites a later result
        (l.epoch, l.passed) = (epoch, passed);
        emit LineNoted(entryId, wallet, epoch, passed);
    }

    /// @dev The epoch now: Settlement's, never below one this contract has already acted in. A Settlement that reported
    ///      an epoch and then an earlier one would otherwise let a stake earn before the epoch it was staked in.
    function _epoch() private returns (uint64 ep) {
        ep = SETTLEMENT.epoch();
        if (ep < _lastEpoch) return _lastEpoch;
        if (ep > _lastEpoch) _lastEpoch = ep;
    }

    function _epochView() private view returns (uint64) {
        return uint64(Math.max(SETTLEMENT.epoch(), _lastEpoch));
    }

    /// @dev A coin's books, rolled to epoch `ep`, with its entry id cached; reverts for an address that is no coin.
    function _book(address coin, uint64 ep) private returns (Book storage b) {
        b = _roll(coin, ep);
        if (b.entryId == bytes32(0)) {
            bytes32 entryId = COINS.entryOf(coin);
            if (entryId == bytes32(0)) revert UnknownCoin();
            b.entryId = entryId;
        }
    }

    /// @dev Rolls the coin's pending bucket into its earning total once its epoch has come, recording the running sums
    ///      at that moment: no payout can have come since the epoch began, since every payout rolls first.
    function _roll(address coin, uint64 ep) private returns (Book storage b) {
        b = _books[coin];
        uint64 pf = b.pendingFrom;
        if (pf != 0 && pf <= ep) {
            _accAt[coin][pf] = b.acc;
            b.earning += b.pending;
            b.pending = 0;
            b.pendingFrom = 0;
        }
    }

    /// @dev Brings a wallet's position up to the coin's running sums: its earning coins accrue (when checked), its
    ///      pending coins accrue from the sums recorded when their epoch began, then join its earning coins.
    function _settle(address coin, Book storage b, Position storage p, bool isChecked, uint64 ep) private {
        if (p.pending != 0 && p.pendingFrom <= ep) {
            Sums memory at = _accAt[coin][p.pendingFrom];
            if (isChecked) _addEarned(p.owed, p.earning, p.snap, at);
            p.snap = at;
            p.earning += p.pending;
            p.pending = 0;
            Slot[] storage lots = p.lots;
            for (uint256 i; i < lots.length; ++i) {
                lots[i].earning += lots[i].pending;
                lots[i].pending = 0;
            }
        }
        if (isChecked) _addEarned(p.owed, p.earning, p.snap, b.acc);
        p.snap = b.acc;
    }

    function _addEarned(Sums storage owed, uint256 weight, Sums memory from, Sums memory to) private {
        if (weight == 0) return;
        owed.usdc += Math.mulDiv(weight, to.usdc - from.usdc, ACC);
        owed.unb += Math.mulDiv(weight, to.unb - from.unb, ACC);
        owed.coins += Math.mulDiv(weight, to.coins - from.coins, ACC);
    }

    function _addEarnedView(Sums memory owed, uint256 weight, Sums memory from, Sums memory to) private pure {
        if (weight == 0) return;
        owed.usdc += Math.mulDiv(weight, to.usdc - from.usdc, ACC);
        owed.unb += Math.mulDiv(weight, to.unb - from.unb, ACC);
        owed.coins += Math.mulDiv(weight, to.coins - from.coins, ACC);
    }

    function _lotOf(Position storage p, uint64 delay) private view returns (uint256) {
        Slot[] storage lots = p.lots;
        for (uint256 i; i < lots.length; ++i) {
            if (lots[i].delay == delay) return i;
        }
        return NONE;
    }

    function _dropLot(Position storage p, uint256 i) private {
        uint256 last = p.lots.length - 1;
        if (i != last) p.lots[i] = p.lots[last];
        p.lots.pop();
    }

    /// @dev Takes exactly `amount` of `token` from the caller; a token that delivers less is refused.
    function _pullExact(IERC20 token, uint256 amount) private {
        if (amount == 0) return;
        uint256 before = token.balanceOf(address(this));
        token.safeTransferFrom(msg.sender, address(this), amount);
        uint256 received = token.balanceOf(address(this)) - before;
        if (received != amount) revert AmountNotReceived(amount, received);
    }
}
