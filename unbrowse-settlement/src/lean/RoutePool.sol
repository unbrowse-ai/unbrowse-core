// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Bond} from "./Bond.sol";

/// @title RoutePool, stake on routes and each route's pool (R6.24 to R6.27, spec §71)
/// @notice A wallet assigns parts of its one filled bond to routes. Each route keeps a pool: the part of every claimed
///         passed line's contributor share that isn't the serving entry's (R6.25). The pool is paid to the counted
///         stake on the route, pro rata, through one running sum per route (R6.26): a claim adds `⌊p·K / Σ⌋` to it, and
///         a staker's earnings are `⌊σ·(acc − d) / K⌋`, with `d` checkpointed whenever its counted stake changes. Every
///         write is O(1): nothing loops over wallets or routes.
///
///         Stake counts in the route's total `Σ`, and earns, only while two things hold (R6.27):
///         - **The gate.** The wallet has an entry on the route with at least `route_pool.gate` passed lines claimed.
///           `gates` counts such entries; Settlement raises it when an entry's count reaches the gate and lowers it
///           when an entry past the gate moves to another contributor. Stake on a route the wallet hasn't qualified on
///           is recorded and earns nothing; it starts counting, checkpointed, the moment the wallet qualifies.
///         - **The warm-up.** Stake added in epoch `t` counts from the close of `t`. It waits as `warm` on the record
///           and `warming` on the route, both stamped with `t`, and is folded into the counted stake at the first touch
///           of the route after `t` closes. That first touch records the running sum it was folded at (`warmAcc`), so a
///           staker's warm stake earns from exactly there, however late the staker itself is next touched. Every claim
///           on the route touches it, so no claim made in `t` pays stake added in `t`. Stake taken off stops counting
///           at once, the warm part first.
///
///         A fraud proof (R6.16) forfeits the whole bond and sets every route stake to zero. `forfeit` does it in O(1)
///         by moving the wallet to a new generation: every record of an older generation is void, the wallet can't
///         stake, unstake or collect on it, and anyone may `clear` it, which takes it out of its route's total and
///         returns what it had earned, to be burned with the rest of the forfeit. Until it is cleared, a void record
///         still counts in its route's total and what it earns there is burned too. Settlement has no fraud proof yet
///         (README §12), so it calls neither; both are here, and tested, for the deployment that brings one.
library RoutePool {
    /// @notice One route's pool.
    struct Route {
        uint128 total; // Σ_r: counted stake
        uint128 warming; // counted stake added in `warmEpoch`, counting from that epoch's close
        uint256 acc; // pool earned per unit of counted stake since the route began, scaled by Bond.ACC_SCALE
        uint192 held; // USDC pooled and not yet collected, rounding dust included
        uint64 warmEpoch;
    }

    /// @notice One wallet's stake on one route.
    struct Stake {
        uint128 amount; // stake past the warm-up
        uint128 warm; // stake added in `warmEpoch`, not yet past the warm-up
        uint64 warmEpoch;
        uint32 gates; // the wallet's entries on the route past the gate; the stake counts while this is above zero
        uint32 gen; // the wallet's generation this record belongs to; an older one is void (forfeited)
        uint256 debt; // the route's running sum at this record's last checkpoint
        uint256 owed; // earned and not yet collected
    }

    struct Book {
        mapping(bytes32 => Route) routes;
        mapping(bytes32 => mapping(address => Stake)) stakes;
        /// @dev route => epoch => the running sum the stake warming in that epoch was folded in at.
        mapping(bytes32 => mapping(uint64 => uint256)) warmAcc;
        /// @dev Σ_r σ_{a,r}: what the wallet has assigned, warm or not, counted or not. At most its filled bond.
        mapping(address => uint256) assigned;
        mapping(address => uint32) gen;
    }

    /// @notice More stake assigned than the bond holds.
    error OverBond();
    /// @notice More taken off a route than is staked there.
    error OverStake();
    /// @notice The record was forfeited by a fraud proof; it can only be cleared.
    error Forfeited();
    /// @notice Only a forfeited record can be cleared.
    error NotForfeited();

    // ─────────────────────────────────────────────────────────────── claims

    /// @notice Adds a line's pool part `p` to route `r`'s pool, and returns what went to the pool: `p` when stake counts
    ///         on the route, else zero, and then the entry is paid it (R6.25). Rounding dust stays in the pool (R6.26).
    function pool(Book storage bk, bytes32 r, uint256 p, uint64 now_) internal returns (uint256) {
        Route storage R = _fold(bk, r, now_);
        uint256 total = R.total;
        if (total == 0 || p == 0) return 0;
        R.acc += Bond.accStep(p, total);
        R.held += uint192(p); // a line's amount is far below 2^192: it was drawn from a deposit
        return p;
    }

    /// @notice One of `who`'s entries on route `r` passed the gate: its stake there counts from now (the warm part from
    ///         its epoch's close), checkpointed.
    function qualify(Book storage bk, bytes32 r, address who, uint64 now_) internal {
        (Route storage R, Stake storage s) = _sync(bk, r, who, now_);
        if (s.gates++ == 0) {
            R.total += s.amount;
            if (s.warm != 0) {
                R.warming += s.warm;
                R.warmEpoch = now_;
            }
        }
    }

    /// @notice One of `who`'s entries on route `r` that passed the gate is no longer its: when it was the last, its stake
    ///         there stops counting now, checkpointed.
    function disqualify(Book storage bk, bytes32 r, address who, uint64 now_) internal {
        (Route storage R, Stake storage s) = _sync(bk, r, who, now_);
        if (s.gates == 0) return;
        if (--s.gates == 0) {
            R.total -= s.amount;
            R.warming -= s.warm;
        }
    }

    // ─────────────────────────────────────────────────────────────── the wallet's writes

    /// @notice Assigns `amount` more of `who`'s bond to route `r` (R6.24). It counts from this epoch's close, once the
    ///         wallet is past the gate on the route (R6.27). `filled` is the wallet's filled bond.
    function stake(Book storage bk, bytes32 r, address who, uint256 amount, uint256 filled, uint64 now_) internal {
        uint256 a = bk.assigned[who] + amount;
        if (a > filled || a > type(uint128).max) revert OverBond();
        bk.assigned[who] = a;
        (Route storage R, Stake storage s) = _own(bk, r, who, now_);
        uint128 x = uint128(amount);
        s.warm += x;
        s.warmEpoch = now_;
        if (s.gates != 0) {
            R.warming += x;
            R.warmEpoch = now_;
        }
    }

    /// @notice Takes `amount` of `who`'s stake off route `r`, the warm part first; it stops counting at once (R6.27).
    ///         What it earned until now stays owed.
    function unstake(Book storage bk, bytes32 r, address who, uint256 amount, uint64 now_) internal {
        (Route storage R, Stake storage s) = _own(bk, r, who, now_);
        uint128 w = s.warm;
        uint128 fromWarm = amount < w ? uint128(amount) : w;
        uint256 rest = amount - fromWarm;
        if (rest > s.amount) revert OverStake();
        s.warm = w - fromWarm;
        s.amount -= uint128(rest);
        if (s.gates != 0) {
            R.warming -= fromWarm;
            R.total -= uint128(rest);
        }
        bk.assigned[who] -= amount;
    }

    /// @notice Takes what `who` has earned on route `r` out of the pool, for Settlement to pay as a claim (R6.26).
    function collect(Book storage bk, bytes32 r, address who, uint64 now_) internal returns (uint256 earned) {
        (Route storage R, Stake storage s) = _own(bk, r, who, now_);
        earned = s.owed;
        if (earned == 0) return 0;
        s.owed = 0;
        R.held -= uint192(earned);
    }

    // ─────────────────────────────────────────────────────────────── the forfeit (R6.16)

    /// @notice A fraud proof's part here: every route stake of `who` is void at once, and it has nothing assigned.
    ///         Returns what it had assigned, all of which the forfeit of its whole bond takes.
    function forfeit(Book storage bk, address who) internal returns (uint256 assigned) {
        assigned = bk.assigned[who];
        bk.assigned[who] = 0;
        bk.gen[who] += 1;
    }

    /// @notice Takes a forfeited record out of its route's pool, and returns what it had earned there, to be burned.
    ///         Anyone may. The record keeps its gate count, so the wallet's entries still say where it qualified.
    function clear(Book storage bk, bytes32 r, address who, uint64 now_) internal returns (uint256 burned) {
        (Route storage R, Stake storage s) = _sync(bk, r, who, now_);
        uint32 g = bk.gen[who];
        if (s.gen == g) revert NotForfeited();
        if (s.gates != 0) {
            R.total -= s.amount;
            R.warming -= s.warm;
        }
        burned = s.owed;
        R.held -= uint192(burned);
        s.amount = 0;
        s.warm = 0;
        s.owed = 0;
        s.gen = g;
    }

    // ─────────────────────────────────────────────────────────────── reading

    /// @notice `who`'s stake on route `r` (warm or not), whether any of it counts there now (past the gate and the
    ///         warm-up), and what it has earned there that collecting would pay, as of `now_`.
    function stakeOf(Book storage bk, bytes32 r, address who, uint64 now_)
        internal
        view
        returns (uint256 staked, bool counted, uint256 earned)
    {
        Route storage R = bk.routes[r];
        Stake storage s = bk.stakes[r][who];
        staked = s.amount + s.warm;
        if (s.gen != bk.gen[who]) return (0, false, 0);
        uint256 acc = R.acc;
        uint256 warmAt = acc;
        if (s.warmEpoch < now_ && s.warm != 0) {
            // The route folds its warming at its first touch after the epoch: that sum, or now's if none happened yet.
            warmAt = R.warming != 0 && R.warmEpoch == s.warmEpoch ? acc : bk.warmAcc[r][s.warmEpoch];
        }
        earned = s.owed;
        if (s.gates != 0) {
            earned += Bond.accPay(s.amount, acc - s.debt);
            if (s.warmEpoch < now_) earned += Bond.accPay(s.warm, acc - warmAt);
        }
        counted = s.gates != 0 && (s.amount != 0 || (s.warm != 0 && s.warmEpoch < now_));
    }

    /// @notice Route `r`'s counted stake as of `now_` (warmed stake included), stake still warming, its running sum, and
    ///         the USDC its pool holds.
    function routeOf(Book storage bk, bytes32 r, uint64 now_)
        internal
        view
        returns (uint256 total, uint256 warming, uint256 acc, uint256 held)
    {
        Route storage R = bk.routes[r];
        (total, warming, acc, held) = (R.total, R.warming, R.acc, R.held);
        if (warming != 0 && R.warmEpoch < now_) (total, warming) = (total + warming, 0);
    }

    // ─────────────────────────────────────────────────────────────── the checkpoint

    /// @dev Folds the route's warming stake into its counted stake once its epoch has closed, recording the running sum
    ///      it was folded at.
    function _fold(Book storage bk, bytes32 r, uint64 now_) private returns (Route storage R) {
        R = bk.routes[r];
        uint128 w = R.warming;
        if (w != 0 && R.warmEpoch < now_) {
            bk.warmAcc[r][R.warmEpoch] = R.acc;
            R.total += w;
            R.warming = 0;
        }
    }

    /// @dev Checkpoints `who`'s record on route `r`: what its counted stake earned since the last checkpoint is owed,
    ///      its warm stake joins its counted stake once its epoch has closed (earning from the sum the route folded it
    ///      at), and its debt is the running sum now.
    function _sync(Book storage bk, bytes32 r, address who, uint64 now_)
        private
        returns (Route storage R, Stake storage s)
    {
        R = _fold(bk, r, now_);
        s = bk.stakes[r][who];
        uint256 acc = R.acc;
        uint256 owed = s.owed;
        bool counted = s.gates != 0;
        if (counted && s.amount != 0) owed += Bond.accPay(s.amount, acc - s.debt);
        uint128 w = s.warm;
        if (w != 0 && s.warmEpoch < now_) {
            if (counted) owed += Bond.accPay(w, acc - bk.warmAcc[r][s.warmEpoch]);
            s.amount += w;
            s.warm = 0;
        }
        if (owed != s.owed) s.owed = owed;
        if (s.debt != acc) s.debt = acc;
    }

    /// @dev `_sync` for a write of the wallet's own, which a forfeited record refuses.
    function _own(Book storage bk, bytes32 r, address who, uint64 now_)
        private
        returns (Route storage R, Stake storage s)
    {
        if (bk.stakes[r][who].gen != bk.gen[who]) revert Forfeited();
        return _sync(bk, r, who, now_);
    }
}
