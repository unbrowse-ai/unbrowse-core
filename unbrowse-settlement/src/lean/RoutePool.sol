// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Bond} from "./Bond.sol";

/// @title RoutePool, stake on routes, the verifiers' pools and the backing forfeit (R6.24 to R6.33, spec §71, §73)
/// @notice A wallet assigns parts of its bond, own and delegated, to any route (R6.24). Each route keeps a pool: the
///         part of every claimed passed line's contributor share that isn't the serving entry's (R6.25). The pool is
///         paid to the stake counted on the route, pro rata, through one running sum per route (R6.26): a claim adds
///         `⌊p·K / Σ⌋` to it, and a staker's earnings are `⌊σ·(acc − d) / K⌋`, with `d` checkpointed whenever its
///         counted stake changes.
///
///         **Stake counts while the wallet verifies the route (R6.27, §73.1 item 3).** A claimed passed line on route
///         `r` is a *check* for two wallets: the contributor of the entry that served it, and the payer who paid for it.
///         Each check sets the wallet's lapse on `r` to `now + CHECK_EVERY`: its stake there counts through the epoch
///         before that and leaves `Σ_r` at that epoch's close. A check on stake that wasn't counting (never checked, or
///         lapsed) warms it: it counts from this epoch's close, as stake added does. A check counts for stake already on
///         the route; a wallet stakes first and then checks.
///
///         **O(1) lapses.** The route keeps its counted stake bucketed by the epoch it lapses in (`lapsing`), and folds
///         the buckets due at its first touch in a later epoch, recording the running sum they left at (`lapseAcc`).
///         The running sum moves only at touches, so that is exactly the sum at the epoch close the stake lapsed at,
///         and a staker's lapsed stake earns up to it and nothing after, however late the staker is next touched.
///         Every bucket is at most `CHECK_EVERY` epochs past the route's last touch, so a fold reads at most
///         `CHECK_EVERY` buckets however long the route sat idle: a claim never loops over the epochs it missed.
///
///         **The warm-up.** Stake added in epoch `t` (or warmed by a check in `t`) counts from the close of `t`. It
///         waits as `warm` on the record and `warming` on the route, and is folded in at the route's first touch after
///         `t` closes, which records the sum it was folded at (`warmAcc`). Every claim on the route touches it, so no
///         claim made in `t` pays stake added in `t`. Stake taken off stops counting at once, the warm part first.
///
///         **Taking stake off cools it (R6.24, §73.5 item 7).** Stake taken off a route stays assigned, and so locked
///         in the bond, for `claims.unbond` epochs (`cool`), earning nothing: a fraud proof about the route in that
///         time still reaches it. A removal made while an earlier one cools restarts the wait for both. Once the wait
///         is over the stake is free again.
///
///         **Forfeits.** A fraud proof forfeits the fraudster's whole bond (R6.16): `forfeitWallet` moves it to a new
///         wallet generation, so every record of an older one is void and `clearVoid` takes it out of its route.
///
///         **Backers answer for what they reviewed (R6.31, §73.5 item 1).** A proof about entry `e` on route `r` opens
///         proof `k` on the route (`openProof`), with the fraud's epoch `F`. It reaches a wallet's stake on `r` only if
///         the wallet's last check on `r` went through `e` and was in the `CHECK_EVERY` epochs up to `F` (its lapse is
///         past `F`), and it takes the stake the wallet had on `r` at `F`: its stake, and what it took off and was still
///         cooling at `F`. A record keeps that state until it is next touched, so the first touch after the proof, or
///         `register`, which anyone may call, judges it then and freezes what the proof reaches (`frozen`). Nothing
///         loops: each record is judged once, against the proof on the entry its last check went through
///         (`proofOf`). Freezing ends when the vote does (`Proof.until`); the court then decides the proof, and
///         `unfreeze` returns each backer's frozen stake to be burned, up to the cap pro rata, or released.
library RoutePool {
    /// @notice A check keeps stake counting for this many epochs (R6.27, `route_pool.check_every`).
    uint64 internal constant CHECK_EVERY = 4;

    /// @notice One route's pool.
    struct Route {
        uint128 total; // Σ_r: counted stake
        uint128 warming; // stake counting from the close of `warmEpoch`
        uint256 acc; // pool earned per unit of counted stake since the route began, scaled by Bond.ACC_SCALE
        uint96 held; // USDC pooled and not yet taken by its stakers, rounding dust included
        uint64 warmEpoch;
        uint64 folded; // the lapse buckets are folded through this epoch
        uint32 proofs; // fraud proofs opened on the route
    }

    /// @notice One wallet's stake on one route.
    struct Stake {
        uint128 amount; // stake past the warm-up: counted while `lapse > now`
        uint128 warm; // stake counting from the close of `warmEpoch` (when `lapse > warmEpoch`)
        uint64 warmEpoch;
        uint64 lapse; // the epoch the stake leaves Σ_r at; zero means never checked. The last check was `lapse − 4`.
        uint32 gen; // the wallet's generation this record belongs to
        uint32 seen; // the route's proofs this record has been judged against
        uint64 coolUntil; // the epoch the cooling stake is free from
        uint128 cool; // stake taken off the route and still cooling: assigned, earning nothing, still forfeitable
        uint128 owed; // earned and not yet taken
        uint256 debt; // the route's running sum at this record's last checkpoint
        bytes32 via; // the entry the wallet's last check on the route went through (§73 review: a narrower scope)
    }

    /// @notice A fraud proof about an entry on a route (R6.31).
    struct Proof {
        uint64 epoch; // F: the fraud's epoch; checks up to it and stake cooling at it are reached
        uint64 until; // backers are frozen until then, while the vote runs (R6.34)
        uint8 state; // 0 while the vote runs; then 1: the burn stands; 2: spared
        bytes32 entry;
        uint128 frozen; // Q: stake frozen by the proof, in all
        uint128 cap; // the most the proof takes from backers: backing_cap × the fraudster's own forfeited bond
    }

    struct Book {
        mapping(bytes32 => Route) routes;
        mapping(bytes32 => mapping(address => Stake)) stakes;
        /// @dev route => epoch => the counted stake that lapses at that epoch's start.
        mapping(bytes32 => mapping(uint64 => uint256)) lapsing;
        /// @dev route => epoch => the running sum the stake lapsing at that epoch left at.
        mapping(bytes32 => mapping(uint64 => uint256)) lapseAcc;
        /// @dev route => epoch => the running sum the stake warming in that epoch was folded in at.
        mapping(bytes32 => mapping(uint64 => uint256)) warmAcc;
        mapping(bytes32 => mapping(uint32 => Proof)) proofs;
        /// @dev route => entry => the proof about it (zero: none).
        mapping(bytes32 => mapping(bytes32 => uint32)) proofOf;
        /// @dev route => proof => wallet => its stake the proof froze.
        mapping(bytes32 => mapping(uint32 => mapping(address => uint256))) frozen;
        /// @dev Σ frozen per wallet: part of `assigned`, neither counting nor free.
        mapping(address => uint256) frozenTotal;
        /// @dev USDC the books took to burn (a frozen backer's earnings on the route), for the owner to hand on.
        uint256 burnUsdc;
        /// @dev Σ_r (σ_{a,r} + cooling_{a,r}): what the wallet has locked on routes. At most its bond when assigned.
        mapping(address => uint256) assigned;
        /// @dev Σ_r cooling_{a,r}: the part of `assigned` taken off routes and still cooling.
        mapping(address => uint256) cooling;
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
    /// @notice The proof is still being voted on, or nothing of the wallet's is frozen by it.
    error NotDecided();

    // ─────────────────────────────────────────────────────────────── claims

    /// @notice A claimed passed line on route `r` that `via` served for `contributor`, paid for by `payer`: adds its
    ///         pool part `p` to the pool and returns what went there, `p` when stake counts on the route, else zero, and
    ///         then the entry is paid it (R6.25). Then the line is a check on `r` for both wallets (R6.27, R6.29).
    ///         The line is a check for the contributor only when another identity paid for it, and for the payer only
    ///         when the caller found it paid another identity's entry at its listed price (`payerChecks`, §73.5 item 2).
    function line(
        Book storage bk,
        bytes32 r,
        uint256 p,
        address contributor,
        address payer,
        bytes32 via,
        bool payerChecks,
        uint64 now_
    ) internal returns (uint256 took) {
        Route storage R = _fold(bk, r, now_);
        uint256 total = R.total;
        if (total != 0 && p != 0) {
            R.acc += Bond.accStep(p, total);
            R.held += uint96(p); // a line's amount is far below 2^96: it was drawn from a deposit
            took = p;
        }
        if (payer == contributor) return took;
        _check(bk, r, R, contributor, via, now_);
        if (payerChecks) _check(bk, r, R, payer, via, now_);
    }

    /// @notice A check on `r` for `who` through `via`, made by a payer wallet `who` linked to itself (§73.5 item 5).
    function check(Book storage bk, bytes32 r, address who, bytes32 via, uint64 now_) internal {
        _check(bk, r, _fold(bk, r, now_), who, via, now_);
    }

    /// @notice Whether `who` has stake on `r`: a check for a wallet with none changes nothing.
    function hasStake(Book storage bk, bytes32 r, address who) internal view returns (bool) {
        Stake storage s = bk.stakes[r][who];
        return s.amount != 0 || s.warm != 0;
    }

    /// @dev A check on `r` for `who`: its stake there counts through `now + CHECK_EVERY − 1`; stake that wasn't counting
    ///      warms, counting from this epoch's close. Costs one read for a wallet with no stake on the route.
    function _check(Book storage bk, bytes32 r, Route storage R, address who, bytes32 via, uint64 now_) private {
        Stake storage s = bk.stakes[r][who];
        if (s.amount == 0 && s.warm == 0) return;
        if (s.gen != bk.gen[who]) return;
        // A proof since the record was last touched judges it first, on its state before this check.
        if (s.seen != R.proofs && _judge(bk, r, R, s, who, now_)) return;
        uint64 to = now_ + CHECK_EVERY;
        if (s.via != via) s.via = via;
        uint64 L = s.lapse;
        if (L == to) return; // checked already this epoch
        _sync(bk, r, R, s, now_);
        uint256 x = uint256(s.amount) + s.warm;
        if (L > now_) {
            bk.lapsing[r][L] -= x;
        } else {
            s.warm = uint128(x);
            s.amount = 0;
            s.warmEpoch = now_;
            R.warming += uint128(x);
            R.warmEpoch = now_;
        }
        bk.lapsing[r][to] += x;
        s.lapse = to;
    }

    // ─────────────────────────────────────────────────────────────── the wallet's writes

    /// @notice Assigns `amount` more of `who`'s bond to route `r` (R6.24). It counts from this epoch's close while the
    ///         wallet's checks on the route keep it counting (R6.27). `bond` is the wallet's filled bond, own and
    ///         delegated. Cooling stake on the route that has finished cooling is freed first.
    function stake(Book storage bk, bytes32 r, address who, uint256 amount, uint256 bond, uint64 now_) internal {
        (Route storage R, Stake storage s) = _own(bk, r, who, now_);
        _release(bk, s, who, now_);
        uint256 a = bk.assigned[who] + amount;
        if (a > bond || a > type(uint128).max) revert OverBond();
        bk.assigned[who] = a;
        uint128 x = uint128(amount);
        s.warm += x;
        s.warmEpoch = now_;
        if (s.lapse > now_) {
            R.warming += x;
            R.warmEpoch = now_;
            bk.lapsing[r][s.lapse] += x;
        }
    }

    /// @notice Takes `amount` of `who`'s stake off route `r`, the warm part first: it stops counting at once and cools
    ///         until `coolUntil` (R6.31). What it earned until now stays owed.
    function unstake(Book storage bk, bytes32 r, address who, uint256 amount, uint64 now_, uint64 coolUntil) internal {
        (Route storage R, Stake storage s) = _own(bk, r, who, now_);
        uint128 w = s.warm;
        uint128 fromWarm = amount < w ? uint128(amount) : w;
        uint256 rest = amount - fromWarm;
        if (rest > s.amount) revert OverStake();
        s.warm = w - fromWarm;
        s.amount -= uint128(rest);
        if (s.lapse > now_) {
            R.warming -= fromWarm;
            R.total -= uint128(rest);
            bk.lapsing[r][s.lapse] -= amount;
        }
        _release(bk, s, who, now_);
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

    // ─────────────────────────────────────────────────────────────── the forfeits (R6.16, R6.31)

    /// @notice The fraudster's part: every route stake of `who` is void at once, and it has nothing assigned.
    function forfeitWallet(Book storage bk, address who) internal {
        bk.assigned[who] = 0;
        bk.cooling[who] = 0;
        bk.gen[who] += 1;
    }

    /// @notice Opens proof `k` about `entry` on route `r`: backers whose last check in the `CHECK_EVERY` epochs up to
    ///         `epoch` went through `entry` are frozen at their next touch or `register` until `until`, and the proof takes
    ///         at most `cap` from them in all (R6.31, R6.34). Returns `k`.
    function openProof(Book storage bk, bytes32 r, bytes32 entry, uint64 epoch, uint64 until, uint256 cap, uint64 now_)
        internal
        returns (uint32 k)
    {
        Route storage R = _fold(bk, r, now_);
        k = R.proofs + 1;
        R.proofs = k;
        bk.proofOf[r][entry] = k;
        bk.proofs[r][k] = Proof(epoch, until, 0, entry, 0, uint128(cap));
    }

    /// @notice Judges `who`'s record on `r` against the proofs opened since it was last touched (anyone may).
    function register(Book storage bk, bytes32 r, address who, uint64 now_) internal {
        Route storage R = _fold(bk, r, now_);
        Stake storage s = bk.stakes[r][who];
        if (s.seen != R.proofs && s.gen == bk.gen[who]) _judge(bk, r, R, s, who, now_);
    }

    /// @dev Judges an untouched record against the proof about the entry its last check went through. When that proof
    ///      is still freezing, the check was within `CHECK_EVERY` epochs up to the fraud and the record had stake then,
    ///      the stake leaves the route and is frozen, with what was still cooling at the fraud, and what it had earned on
    ///      the route is burned. Returns whether it froze anything.
    function _judge(Book storage bk, bytes32 r, Route storage R, Stake storage s, address who, uint64 now_)
        private
        returns (bool)
    {
        uint32 seen = s.seen;
        s.seen = R.proofs;
        uint32 k = bk.proofOf[r][s.via];
        if (k <= seen) return false;
        Proof storage P = bk.proofs[r][k];
        if (now_ >= P.until || s.lapse <= P.epoch) return false;
        _sync(bk, r, R, s, now_);
        uint256 live = uint256(s.amount) + s.warm;
        uint256 coolIn = s.coolUntil > P.epoch ? s.cool : 0;
        uint256 x = live + coolIn;
        if (x == 0) return false;
        if (s.lapse > now_) {
            R.total -= s.amount;
            R.warming -= s.warm;
            bk.lapsing[r][s.lapse] -= live;
        }
        bk.burnUsdc += s.owed;
        R.held -= uint96(s.owed);
        s.owed = 0;
        if (coolIn != 0) {
            s.cool = 0;
            bk.cooling[who] -= coolIn;
        }
        s.amount = 0;
        s.warm = 0;
        s.lapse = 0;
        bk.frozen[r][k][who] = x;
        bk.frozenTotal[who] += x;
        P.frozen += uint128(x);
        return true;
    }

    /// @notice The court's decision on proof `k` of `r`: whether the backers it froze are spared.
    function decide(Book storage bk, bytes32 r, uint32 k, bool spared) internal {
        bk.proofs[r][k].state = spared ? 2 : 1;
    }

    /// @notice Unfreezes `who`'s stake frozen by proof `k` of `r` once the proof is decided. It leaves the wallet's
    ///         assignment; returns what of it is burned: none when the backers are spared, else its share of the cap,
    ///         pro rata over all the proof froze (§73.5 item 1).
    function unfreeze(Book storage bk, bytes32 r, uint32 k, address who) internal returns (uint256 burn, uint64 until) {
        Proof storage P = bk.proofs[r][k];
        uint256 x = bk.frozen[r][k][who];
        if (P.state == 0 || x == 0) revert NotDecided();
        bk.frozen[r][k][who] = 0;
        bk.frozenTotal[who] -= x;
        bk.assigned[who] -= x;
        if (P.state == 1) burn = P.frozen <= P.cap ? x : x * P.cap / P.frozen;
        until = P.until;
    }

    /// @notice Takes the fraudster's void record on `r` out of the route's books, anyone may; returns what it had
    ///         earned there, to be burned. Its bond went whole, so nothing more is forfeited from it.
    function clearVoid(Book storage bk, bytes32 r, address who, uint64 now_) internal returns (uint256 burned) {
        Route storage R = _fold(bk, r, now_);
        Stake storage s = bk.stakes[r][who];
        if (s.gen == bk.gen[who]) revert NotForfeited();
        _sync(bk, r, R, s, now_);
        burned = s.owed;
        R.held -= uint96(burned);
        if (s.lapse > now_) {
            R.total -= s.amount;
            R.warming -= s.warm;
            bk.lapsing[r][s.lapse] -= uint256(s.amount) + s.warm;
        }
        s.amount = 0;
        s.warm = 0;
        s.lapse = 0;
        s.cool = 0;
        s.coolUntil = 0;
        s.owed = 0;
        s.gen = bk.gen[who];
        s.seen = R.proofs;
    }

    // ─────────────────────────────────────────────────────────────── reading

    /// @notice `who`'s stake on route `r` (warm or not), whether any of it counts now, and what it has earned there that
    ///         taking would pay, as of `now_`. A void record reads as nothing.
    function stakeOf(Book storage bk, bytes32 r, address who, uint64 now_)
        internal
        view
        returns (uint256 staked, bool counted, uint256 earned)
    {
        Route storage R = bk.routes[r];
        Stake storage s = bk.stakes[r][who];
        if (s.gen != bk.gen[who] || frozenNext(bk, r, who, now_)) return (0, false, 0);
        staked = uint256(s.amount) + s.warm;
        uint64 L = s.lapse;
        uint256 acc = R.acc;
        // A lapse the route hasn't folded yet left at the running sum now, which hasn't moved since.
        uint256 end = L > now_ || L > R.folded ? acc : bk.lapseAcc[r][L];
        earned = s.owed;
        if (s.amount != 0 && end > s.debt) earned += Bond.accPay(s.amount, end - s.debt);
        if (s.warm != 0 && s.warmEpoch < now_ && L > s.warmEpoch) {
            uint256 start = R.warming != 0 && R.warmEpoch == s.warmEpoch ? acc : bk.warmAcc[r][s.warmEpoch];
            if (end > start) earned += Bond.accPay(s.warm, end - start);
        }
        counted = L > now_ && (s.amount != 0 || (s.warm != 0 && s.warmEpoch < now_));
    }

    /// @notice Whether `who`'s stake on `r` is reached by a proof opened since it was last touched, and so is frozen at
    ///         its next touch: it reads as staked nowhere meanwhile.
    function frozenNext(Book storage bk, bytes32 r, address who, uint64 now_) internal view returns (bool) {
        Route storage R = bk.routes[r];
        Stake storage s = bk.stakes[r][who];
        if (s.seen == R.proofs) return false;
        uint32 k = bk.proofOf[r][s.via];
        if (k <= s.seen) return false;
        Proof storage P = bk.proofs[r][k];
        return now_ < P.until && s.lapse > P.epoch
            && (s.amount != 0 || s.warm != 0 || (s.cool != 0 && s.coolUntil > P.epoch));
    }

    /// @notice Route `r`'s counted stake as of `now_` (warmed stake in, lapsed stake out), stake still warming, its
    ///         running sum, and the USDC its pool holds.
    function routeOf(Book storage bk, bytes32 r, uint64 now_)
        internal
        view
        returns (uint256 total, uint256 warming, uint256 acc, uint256 held)
    {
        Route storage R = bk.routes[r];
        (total, warming, acc, held) = (R.total, R.warming, R.acc, R.held);
        if (warming != 0 && R.warmEpoch < now_) (total, warming) = (total + warming, 0);
        uint64 f = R.folded;
        if (f < now_ && total != 0) {
            uint64 to = now_ < f + CHECK_EVERY ? now_ : f + CHECK_EVERY;
            for (uint64 L = f + 1; L <= to; ++L) {
                total -= bk.lapsing[r][L];
            }
        }
    }

    // ─────────────────────────────────────────────────────────────── the checkpoint

    /// @dev Brings route `r` up to `now_`: stake warming in an earlier epoch joins the counted stake, then the lapse
    ///      buckets due leave it, each at the running sum as it stands, which no claim has moved since the epoch the
    ///      stake lapsed at began. At most CHECK_EVERY buckets, however long since the last touch.
    function _fold(Book storage bk, bytes32 r, uint64 now_) private returns (Route storage R) {
        R = bk.routes[r];
        uint128 w = R.warming;
        if (w != 0 && R.warmEpoch < now_) {
            bk.warmAcc[r][R.warmEpoch] = R.acc;
            R.total += w;
            R.warming = 0;
        }
        uint64 f = R.folded;
        if (f >= now_) return R;
        // Every bucket due holds stake already in the total, so with none counted there is nothing to fold.
        if (R.total != 0) {
            uint256 acc = R.acc;
            uint128 total = R.total;
            uint64 to = now_ < f + CHECK_EVERY ? now_ : f + CHECK_EVERY;
            for (uint64 L = f + 1; L <= to; ++L) {
                uint256 b = bk.lapsing[r][L];
                if (b != 0) {
                    bk.lapseAcc[r][L] = acc;
                    total -= uint128(b);
                    delete bk.lapsing[r][L];
                }
            }
            R.total = total;
        }
        R.folded = now_;
    }

    /// @dev Checkpoints `who`'s record on route `r`, the route already folded: what its counted stake earned since the
    ///      last checkpoint is owed (up to its lapse, if it lapsed since), its warm stake joins its stake once its epoch
    ///      has closed (earning from the sum the route folded it at), and its debt is the running sum now.
    function _sync(Book storage bk, bytes32 r, Route storage R, Stake storage s, uint64 now_) private {
        uint256 acc = R.acc;
        uint256 owed = s.owed;
        uint64 L = s.lapse;
        uint256 end = L > now_ ? acc : bk.lapseAcc[r][L];
        if (s.amount != 0 && end > s.debt) owed += Bond.accPay(s.amount, end - s.debt);
        uint128 w = s.warm;
        if (w != 0 && s.warmEpoch < now_) {
            if (L > s.warmEpoch) {
                uint256 start = bk.warmAcc[r][s.warmEpoch];
                if (end > start) owed += Bond.accPay(w, end - start);
            }
            s.amount += w;
            s.warm = 0;
        }
        if (owed != s.owed) s.owed = uint128(owed);
        if (s.debt != acc) s.debt = acc;
    }

    /// @dev `_sync` for a write of the wallet's own, which a void record refuses. An empty record of an older generation
    ///      is taken into the current ones.
    function _own(Book storage bk, bytes32 r, address who, uint64 now_)
        private
        returns (Route storage R, Stake storage s)
    {
        R = _fold(bk, r, now_);
        s = bk.stakes[r][who];
        uint32 wg = bk.gen[who];
        if (s.gen != wg) {
            if (s.amount != 0 || s.warm != 0 || s.cool != 0 || s.owed != 0) revert Forfeited();
            s.gen = wg;
            s.lapse = 0;
            s.debt = R.acc;
        }
        if (s.seen != R.proofs) _judge(bk, r, R, s, who, now_);
        _sync(bk, r, R, s, now_);
    }
}
