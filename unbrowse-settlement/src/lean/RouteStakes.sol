// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {RoutePool} from "./RoutePool.sol";
import {LeanSettlement} from "./LeanSettlement.sol";

/// @title Stake on routes and the route pools (protocol R6.24 to R6.27, spec §71)
/// @notice A wallet assigns parts of its one filled bond, held in Settlement, to routes (`stakeOn`, `unstakeFrom`). Each
///         route's pool is 30% of the contributor share of every passed line claimed on it, and is paid to the stake
///         counted there, pro rata (`RoutePool`). Stake counts once the wallet has an entry on the route with 20 passed
///         lines claimed, and from the epoch close after it was added. This contract keeps the books; Settlement holds
///         the bond and the USDC, and pays what a staker collects (`LeanSettlement.collectPool`) as a claim like any other.
/// @dev   Deployed just before Settlement, with the address Settlement will have (the deployer's next contract) and its
///         epoch length; Settlement's constructor refuses one that names another, so the pair is fixed for good with no
///         function to bind them. Settlement is the only caller of `pool`, `qualify`, `disqualify` and `collect`. The
///         books are a contract of their own because Settlement had no room left under the 24 KiB code limit
///         (EIP-170), nor its creation code under EIP-3860's 48 KiB. There is no owner and no admin (R10.3).
contract RouteStakes {
    using RoutePool for RoutePool.Book;

    LeanSettlement public immutable settlement;
    /// @notice Settlement's epoch length: stake counts from the close of the epoch it was added in.
    uint64 public immutable epochLength;

    RoutePool.Book private _book;

    /// @notice `wallet` changed its stake on `route` by `delta` (positive: assigned, negative: taken off); it now has
    ///         `staked` there and `assigned` across every route (R6.24).
    event Staked(address indexed wallet, bytes32 indexed route, int256 delta, uint256 staked, uint256 assigned);

    /// @notice A claimed line's pool part `amount` went to `route`'s pool (R6.25). Settlement emits the line's `Claimed`
    ///         right after, so a reader pairs the two: the line's entry was paid its contributor share less `amount`.
    event Pooled(bytes32 indexed route, uint256 amount);

    error NotSettlement();
    error ZeroAmount();
    error Left();

    constructor(LeanSettlement settlement_, uint64 epochLength_) {
        settlement = settlement_;
        epochLength = epochLength_;
    }

    modifier onlySettlement() {
        if (msg.sender != address(settlement)) revert NotSettlement();
        _;
    }

    /// @notice Settlement's epoch, read from the same clock.
    function epoch() public view returns (uint64) {
        return uint64(block.timestamp / epochLength);
    }

    // ─────────────────────────────────────────────────────────────── the wallet's writes (R6.24)

    /// @notice Assigns `amount` more of the caller's filled bond to `route`. What it has assigned across every route
    ///         stays within its filled bond. The stake counts from this epoch's close, while the caller has an entry on
    ///         the route past the gate (R6.27); on a route where it has none it is recorded and earns nothing until it
    ///         does. A wallet that left (R6.14) stakes again once it lists again.
    function stakeOn(bytes32 route, uint256 amount) external {
        if (amount == 0) revert ZeroAmount();
        (uint256 filled,,,,,, bool left) = settlement.bondOf(msg.sender);
        if (left) revert Left();
        _book.stake(route, msg.sender, amount, filled, epoch());
        _staked(route, int256(amount));
    }

    /// @notice Takes `amount` of the caller's stake off `route`, at once and with no unbonding: it stops counting now,
    ///         the warm part first, and what it earned until now stays to collect (R6.24, R6.27).
    function unstakeFrom(bytes32 route, uint256 amount) external {
        if (amount == 0) revert ZeroAmount();
        _book.unstake(route, msg.sender, amount, epoch());
        _staked(route, -int256(amount));
    }

    function _staked(bytes32 route, int256 delta) private {
        (uint256 staked,,) = _book.stakeOf(route, msg.sender, epoch());
        emit Staked(msg.sender, route, delta, staked, _book.assigned[msg.sender]);
    }

    // ─────────────────────────────────────────────────────────────── Settlement's calls

    /// @notice A claimed line's pool part `p` on `route` (R6.25): returns what the pool took, `p` when stake counts on
    ///         the route and zero when none does, and then Settlement pays the entry all of the contributor share.
    function pool(bytes32 route, uint256 p, uint64 now_) external onlySettlement returns (uint256 took) {
        took = _book.pool(route, p, now_);
        if (took != 0) emit Pooled(route, took);
    }

    /// @notice An entry of `wallet`'s on `route` reached the gate (R6.27).
    function qualify(bytes32 route, address wallet, uint64 now_) external onlySettlement {
        _book.qualify(route, wallet, now_);
    }

    /// @notice An entry of `wallet`'s on `route` past the gate moved to another contributor (R6.27).
    function disqualify(bytes32 route, address wallet, uint64 now_) external onlySettlement {
        _book.disqualify(route, wallet, now_);
    }

    /// @notice Takes what `wallet` earned on `route` out of its pool, for Settlement to pay as a claim (R6.26).
    function collect(bytes32 route, address wallet, uint64 now_) external onlySettlement returns (uint256) {
        return _book.collect(route, wallet, now_);
    }

    // ─────────────────────────────────────────────────────────────── reading

    /// @notice Σ_r σ_{a,r}: what `wallet` has assigned across every route, warm or not, counted or not.
    function assigned(address wallet) external view returns (uint256) {
        return _book.assigned[wallet];
    }

    /// @notice `wallet`'s stake on `route`, warm or not; whether any of it counts there now; and what collecting would
    ///         pay it.
    function stakeOf(bytes32 route, address wallet)
        external
        view
        returns (uint256 staked, bool counted, uint256 earned)
    {
        return _book.stakeOf(route, wallet, epoch());
    }

    /// @notice A route's pool: its counted stake, stake still warming (it counts from this epoch's close), the running
    ///         sum per unit of stake (scaled by 1e36), and the USDC it holds for its stakers, rounding dust included.
    function routePool(bytes32 route)
        external
        view
        returns (uint256 counted, uint256 warming, uint256 acc, uint256 held)
    {
        return _book.routeOf(route, epoch());
    }

    /// @notice How many of `wallet`'s entries on `route` are past the gate (R6.27).
    function gatesOf(bytes32 route, address wallet) external view returns (uint256) {
        return _book.stakes[route][wallet].gates;
    }
}
