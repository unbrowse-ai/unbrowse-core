// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Bond} from "./Bond.sol";

/// @title RoutePool, stake on routes and each route's pool (R6.24 to R6.27, spec §71, §91; docs/STAKE-ROUTES.md)
/// @notice A wallet's stake on routes, cooling included, is `assigned`: what it has staked on any route, summed. Each route
///         keeps a pool: the whole contributor share of every claimed line on the route (docs/STAKE-ROUTES.md rule 1).
///         The pool is paid to the weight counted on the route, pro rata, through one running sum per route (R6.26): a
///         claim adds `⌊p·K / Σ⌋` to it, and a staker's earnings are `⌊σ·(acc − d) / K⌋`, with `d` checkpointed
///         whenever its counted weight changes.
///
///         **A pool with no counted stake holds what it is paid for the route's bounty (rule 6).** A line on a route
///         where no weight counts adds its part to the route's `idle`, which Settlement buys UNB with and sends to the
///         route's bounty fund (`LeanSettlement.fundBounty`, `takeIdle`). No stake that counts later is paid it.
///
///         **Stake counts once checked, and does not lapse (R6.27, spec §91).** A claimed passed line on route `r` is a
///         *check* for two wallets: the contributor of the entry that served it, and the payer who paid for it. A check
///         makes the wallet's stake on `r` count from the next epoch's close, and it keeps counting until the wallet
///         takes it off (`unstakeFrom`). There is no timer and no refresh. Each wallet's first check through each entry
///         is kept (`checkedAt`): a break report needs it (`Breaks.reportBreak`, R8.36).
///
///         **The warm-up.** Stake added in epoch `t` (or made to count by a check in `t`) counts from the close of `t`.
///         It waits as `warm` on the record and `warming` on the route, and is folded in at the route's first touch after
///         `t` closes, which records the sum it was folded at (`warmAcc`). Every claim on the route touches it, so no
///         claim made in `t` pays stake added in `t`. Stake taken off stops counting at once, the warm part first.
///
///         **Taking stake off cools it (R6.24).** Stake taken off a route stays assigned for `claims.unbond` epochs
///         (`cool`), earning nothing, and then leaves at its next release. A removal made while an earlier one cools
///         restarts the wait for both.
///
///         **Early stake weighs more (R6.38, spec §93, rule 4).** The pool pays counted *weight*, not counted stake. A
///         route counts its paid use (`paid`: the prices of its claimed counting lines, R4.33). Stake weighs
///         `a · earlyMult(paid) / B`, fixed once: stake a wallet stakes before its first check on the route is weighed at
///         that check, when it starts to count (`pend` until then); stake it adds after it has checked is weighed when it
///         is added; and bounty stake, staked for a builder or poster who may never have paid for the route, is weighed
///         when it is staked (`weighed`). Taking stake off removes weight in proportion, so what stays keeps its weight per
///         UNB, and stake taken off entirely waits for a new check and its weight then. Everything else that reads stake
///         (the bond, cooling, a witness's pledge) reads UNB, never weight.
library RoutePool {
    /// @notice One times, in basis points (R6.38).
    uint256 internal constant EARLY_B = 10_000;

    /// @notice One route's pool.
    struct Route {
        uint128 total; // Ω_r: counted weight
        uint128 warming; // weight counting from the close of `warmEpoch`
        uint256 acc; // pool earned per unit of counted weight since the route began, scaled by Bond.ACC_SCALE
        uint96 held; // USDC pooled and not yet taken, `idle` and rounding dust included
        uint64 warmEpoch;
        uint128 paid; // U_r: the prices of the route's claimed counting lines, in USDC's smallest unit (R6.38)
        uint96 idle; // USDC pooled while no weight counted, for the route's bounty (rule 6)
    }

    /// @notice One wallet's stake on one route.
    struct Stake {
        uint128 amount; // stake past the warm-up: counted once `checked`
        uint128 warm; // stake counting from the close of `warmEpoch`
        uint64 warmEpoch;
        uint64 lastCheck; // the epoch of its latest check on the route, plus one (zero: never)
        bool checked; // whether its stake on the route counts (R6.27); it stops only by being taken off
        uint64 coolUntil; // the epoch the cooling stake is free from
        uint128 cool; // stake taken off the route and still cooling: assigned, earning nothing
        uint128 owed; // earned and not yet taken
        uint256 debt; // the route's running sum at this record's last checkpoint
        uint128 wAmount; // the weight of `amount` (R6.38): at least `amount`
        uint128 wWarm; // the weight of `warm`: at least `warm`
        uint128 pend; // stake staked before the first check, weighed one to one until that check fixes its weight
    }

    struct Book {
        mapping(bytes32 => Route) routes;
        mapping(bytes32 => mapping(address => Stake)) stakes;
        /// @dev route => epoch => the running sum the stake warming in that epoch was folded in at.
        mapping(bytes32 => mapping(uint64 => uint256)) warmAcc;
        /// @dev route => wallet => entry => the epoch of its first check through the entry, plus one (zero: never).
        mapping(bytes32 => mapping(address => mapping(bytes32 => uint64))) checkedAt;
        /// @dev Σ_r (σ_{a,r} + cooling_{a,r}): what the wallet has locked on routes.
        mapping(address => uint256) assigned;
        /// @dev Σ_r cooling_{a,r}: the part of `assigned` taken off routes and still cooling.
        mapping(address => uint256) cooling;
    }

    /// @notice More stake assigned than fits.
    error OverBond();
    /// @notice More taken off a route than is staked there.
    error OverStake();

    // ─────────────────────────────────────────────────────────────── claims

    /// @notice A claimed line on route `r` served by entry `e` of `contributor`'s, paid for by `payer`: adds its pool part
    ///         `p` to the pool and returns it, held as `idle` when no weight counts (rule 6). A counting line adds its
    ///         price `used` to the route's paid use (R6.38). When another identity paid, the line is a check on `r` for the
    ///         contributor, by serving (R6.27), its stake weighed at the route's multiplier then (`M`, `H`).
    function line(
        Book storage bk,
        bytes32 r,
        uint256 p,
        address contributor,
        address payer,
        bytes32 e,
        uint256 used,
        uint256 M,
        uint256 H,
        uint64 now_
    ) internal returns (uint256 took) {
        Route storage R = _fold(bk, r, now_);
        if (used != 0) R.paid += uint128(used); // a line's amount is far below 2^128: it was drawn from a deposit
        if (p != 0) {
            uint256 total = R.total;
            // A line's amount is far below 2^96: it was drawn from a deposit.
            if (total != 0) R.acc += Bond.accStep(p, total);
            else R.idle += uint96(p);
            R.held += uint96(p);
            took = p;
        }
        if (payer == contributor) return took;
        _check(bk, r, R, bk.stakes[r][contributor], contributor, e, M, H, now_);
    }

    /// @notice A check on `r` through entry `via` for `who` (R6.27, R6.29, spec §91): a passed line it paid, or a payer
    ///         wallet it linked to itself paid, another identity's entry at its listed price.
    function check(Book storage bk, bytes32 r, address who, bytes32 via, uint256 M, uint256 H, uint64 now_) internal {
        Route storage R = _fold(bk, r, now_);
        _check(bk, r, R, bk.stakes[r][who], who, via, M, H, now_);
    }

    /// @dev Records a check through `via` and makes `who`'s stake on `r` count (R6.27, spec §91): it keeps counting until
    ///      taken off, and counts from this epoch's close if it wasn't counting already. A first check fixes the weight of
    ///      the stake staked before it at the route's multiplier now (rule 4).
    function _check(
        Book storage bk,
        bytes32 r,
        Route storage R,
        Stake storage s,
        address who,
        bytes32 via,
        uint256 M,
        uint256 H,
        uint64 now_
    ) private {
        // A check for a wallet with nothing staked on the route changes nothing: it stakes first, then checks (R6.27).
        if (s.amount == 0 && s.warm == 0) return;
        uint64 u = now_ + 1;
        if (bk.checkedAt[r][who][via] == 0) bk.checkedAt[r][who][via] = u;
        s.lastCheck = u;
        if (s.checked) return; // already counting: a check keeps it counting and records itself
        _sync(bk, r, R, s, now_);
        uint256 x = uint256(s.amount) + s.warm;
        uint256 pend = s.pend;
        uint256 xw = uint256(s.wAmount) + s.wWarm - pend + earnedWeight(pend, R.paid, M, H);
        s.amount = 0;
        s.warm = uint128(x);
        s.wAmount = 0;
        s.wWarm = uint128(xw);
        s.pend = 0;
        s.warmEpoch = now_;
        R.warming += uint128(xw);
        R.warmEpoch = now_;
        s.checked = true;
    }

    // ─────────────────────────────────────────────────────────────── the wallet's writes

    /// @notice Stakes `amount` more of `who`'s on route `r` (R6.24). With `weighed`, or once the wallet has checked the
    ///         route, it weighs `weight`, the route's weight now (R6.38); otherwise its weight is fixed at the wallet's
    ///         first check (rule 4). It counts from this epoch's close once the wallet has checked the route (R6.27).
    ///         `held` is the UNB the wallet holds unstaked or staked; returns how far its stake now passes that, at most
    ///         `amount`, which the caller takes in as a top-up (R6.23). Cooling stake on the route that has finished
    ///         cooling is freed first.
    function stake(
        Book storage bk,
        bytes32 r,
        address who,
        uint256 amount,
        uint256 weight,
        bool weighed,
        uint256 held,
        uint64 now_
    ) internal returns (uint256 over) {
        (Route storage R, Stake storage s) = _own(bk, r, who, now_);
        _release(bk, s, who, now_);
        uint256 a = bk.assigned[who] + amount;
        if (a > type(uint128).max) revert OverBond();
        // Never more than `amount`: a top-up pays only for the stake added now.
        if (a > held) over = a - held > amount ? amount : a - held;
        bk.assigned[who] = a;
        uint128 x = uint128(amount);
        uint128 xw = uint128(weight); // at most 12x a stake below 2^128 / 12: far below 2^128
        if (!weighed && !s.checked) {
            xw = x;
            s.pend += x;
        }
        s.warm += x;
        s.wWarm += xw;
        s.warmEpoch = now_;
        if (s.checked) {
            R.warming += xw;
            R.warmEpoch = now_;
        }
    }

    /// @notice Takes `amount` of `who`'s stake off route `r`, the warm part first: it stops counting at once and cools
    ///         until `coolUntil` (R6.24). What it earned until now stays owed. A `coolUntil` of zero drops it from the
    ///         wallet's assignment at once, uncooled: only a bounty stake moving off a failed route does that (R8.5).
    function unstake(Book storage bk, bytes32 r, address who, uint256 amount, uint64 now_, uint64 coolUntil) internal {
        (Route storage R, Stake storage s) = _own(bk, r, who, now_);
        uint128 w = s.warm;
        uint128 fromWarm = amount < w ? uint128(amount) : w;
        uint256 rest = amount - fromWarm;
        if (rest > s.amount) revert OverStake();
        // Weight leaves in proportion to the stake taken off each part, all of it with the last UNB (R6.38). Stake not
        // yet weighed (unchecked, so all of it warm) leaves its share of `pend` with it.
        uint128 wFromWarm = fromWarm == w ? s.wWarm : uint128(uint256(s.wWarm) * fromWarm / w);
        uint128 wRest = rest == s.amount ? s.wAmount : uint128(uint256(s.wAmount) * rest / s.amount);
        if (s.pend != 0) s.pend = fromWarm == w ? 0 : uint128(uint256(s.pend) * (w - fromWarm) / w);
        s.warm = w - fromWarm;
        s.wWarm -= wFromWarm;
        s.amount -= uint128(rest);
        s.wAmount -= wRest;
        if (s.checked) {
            R.warming -= wFromWarm;
            R.total -= wRest;
            // Taken off entirely, it stops counting (R6.27): stake put back waits for its next check.
            if (s.amount + s.warm == 0) s.checked = false;
        }
        _release(bk, s, who, now_);
        if (coolUntil == 0) {
            bk.assigned[who] -= amount;
            return;
        }
        s.cool += uint128(amount);
        s.coolUntil = coolUntil;
        bk.cooling[who] += amount;
    }

    /// @notice Frees `who`'s stake on `r` that has finished cooling.
    function release(Book storage bk, bytes32 r, address who, uint64 now_) internal {
        (, Stake storage s) = _own(bk, r, who, now_);
        _release(bk, s, who, now_);
    }

    function _release(Book storage bk, Stake storage s, address who, uint64 now_) private {
        uint256 c = s.cool;
        if (c == 0 || s.coolUntil > now_) return;
        s.cool = 0;
        bk.assigned[who] -= c;
        bk.cooling[who] -= c;
    }

    /// @notice Takes what `who` has earned on route `r` out of the pool (R6.26).
    function take(Book storage bk, bytes32 r, address who, uint64 now_) internal returns (uint256 earned) {
        (Route storage R, Stake storage s) = _own(bk, r, who, now_);
        earned = s.owed;
        if (earned == 0) return 0;
        s.owed = 0;
        R.held -= uint96(earned);
    }

    /// @notice Takes `amount` of what route `r`'s pool holds for its bounty out of it (rule 6).
    function takeIdle(Book storage bk, bytes32 r, uint256 amount) internal {
        Route storage R = bk.routes[r];
        R.idle -= uint96(amount);
        R.held -= uint96(amount);
    }

    // ─────────────────────────────────────────────────────────────── reading

    /// @notice `who`'s stake on route `r` (warm or not), whether any of it counts now, and what it has earned there that
    ///         taking would pay, as of `now_`.
    function stakeOf(Book storage bk, bytes32 r, address who, uint64 now_)
        internal
        view
        returns (uint256 staked, bool counted, uint256 earned)
    {
        Route storage R = bk.routes[r];
        Stake storage s = bk.stakes[r][who];
        staked = uint256(s.amount) + s.warm;
        uint256 acc = R.acc;
        earned = s.owed;
        if (s.wAmount != 0 && acc > s.debt) earned += Bond.accPay(s.wAmount, acc - s.debt);
        if (s.checked && s.warm != 0 && s.warmEpoch < now_) {
            uint256 start = R.warming != 0 && R.warmEpoch == s.warmEpoch ? acc : bk.warmAcc[r][s.warmEpoch];
            if (acc > start) earned += Bond.accPay(s.wWarm, acc - start);
        }
        counted = s.checked && (s.amount != 0 || (s.warm != 0 && s.warmEpoch < now_));
    }

    /// @notice `who`'s stake on `r` that counts now (R6.27), stake warm since included: what a domain witness pledges
    ///         (R4.15 item 2).
    function heldFor(Book storage bk, bytes32 r, address who, uint64 now_) internal view returns (uint256) {
        Stake storage s = bk.stakes[r][who];
        if (!s.checked) return 0;
        return s.warmEpoch < now_ ? s.amount + s.warm : s.amount;
    }

    /// @notice Route `r`'s counted weight as of `now_` (warmed weight in), weight still warming, its running sum, and the
    ///         USDC its pool holds (R6.38: weight is stake, stake staked early weighing more).
    function routeOf(Book storage bk, bytes32 r, uint64 now_)
        internal
        view
        returns (uint256 total, uint256 warming, uint256 acc, uint256 held)
    {
        Route storage R = bk.routes[r];
        (total, warming, acc, held) = (R.total, R.warming, R.acc, R.held);
        if (warming != 0 && R.warmEpoch < now_) (total, warming) = (total + warming, 0);
    }

    /// @notice USDC route `r`'s pool holds for its bounty: paid while no weight counted there (rule 6).
    function idleOf(Book storage bk, bytes32 r) internal view returns (uint256) {
        return bk.routes[r].idle;
    }

    /// @notice `who`'s weight on `r` (warm or not; stake not yet checked weighs its UNB until its check) and the route's
    ///         paid use (R6.38).
    function weightOf(Book storage bk, bytes32 r, address who) internal view returns (uint256 weight, uint256 paid) {
        Stake storage s = bk.stakes[r][who];
        paid = bk.routes[r].paid;
        weight = uint256(s.wAmount) + s.wWarm;
    }

    /// @notice The early multiplier, in basis points (R6.38, spec §93): `B + (M − B)·h(U)/B`, with the fade
    ///         `h(U) = (B >> k)·(2H − ρ)/(2H)` for `k = ⌊U/H⌋ < 64` and `ρ = U mod H`, and zero from `k = 64` or when
    ///         `H` is zero. Exactly `UnbPool.earlyMult` in formal/UnbPool.lean.
    function earlyMult(uint256 U, uint256 M, uint256 H) internal pure returns (uint256) {
        if (H == 0 || M <= EARLY_B) return EARLY_B;
        uint256 k = U / H;
        if (k >= 64) return EARLY_B;
        uint256 h = (EARLY_B >> k) * (2 * H - U % H) / (2 * H);
        return EARLY_B + (M - EARLY_B) * h / EARLY_B;
    }

    /// @notice The weight of `a` UNB staked when the route's paid use is `U` (R6.38).
    function earnedWeight(uint256 a, uint256 U, uint256 M, uint256 H) internal pure returns (uint256) {
        return a * earlyMult(U, M, H) / EARLY_B;
    }

    // ─────────────────────────────────────────────────────────────── the checkpoint

    /// @dev Brings route `r` up to `now_`: stake warming in an earlier epoch joins the counted stake, at the running sum
    ///      as it stands.
    function _fold(Book storage bk, bytes32 r, uint64 now_) private returns (Route storage R) {
        R = bk.routes[r];
        uint128 w = R.warming;
        if (w != 0 && R.warmEpoch < now_) {
            bk.warmAcc[r][R.warmEpoch] = R.acc;
            R.total += w;
            R.warming = 0;
        }
    }

    /// @dev Checkpoints `who`'s record on route `r`, the route already folded: what its counted weight earned since the
    ///      last checkpoint is owed, its warm stake joins its stake once its epoch has closed (earning from the sum the
    ///      route folded it at), and its debt is the running sum now.
    function _sync(Book storage bk, bytes32 r, Route storage R, Stake storage s, uint64 now_) private {
        uint256 acc = R.acc;
        uint256 owed = s.owed;
        if (s.wAmount != 0 && acc > s.debt) owed += Bond.accPay(s.wAmount, acc - s.debt);
        uint128 w = s.warm;
        if (w != 0 && s.warmEpoch < now_ && s.checked) {
            uint256 start = bk.warmAcc[r][s.warmEpoch];
            if (acc > start) owed += Bond.accPay(s.wWarm, acc - start);
            s.amount += w;
            s.warm = 0;
            s.wAmount += s.wWarm;
            s.wWarm = 0;
        }
        if (owed != s.owed) s.owed = uint128(owed);
        if (s.debt != acc) s.debt = acc;
    }

    /// @dev Folds the route and checkpoints the record, for a write of the wallet's own.
    function _own(Book storage bk, bytes32 r, address who, uint64 now_)
        private
        returns (Route storage R, Stake storage s)
    {
        R = _fold(bk, r, now_);
        s = bk.stakes[r][who];
        _sync(bk, r, R, s, now_);
    }
}
