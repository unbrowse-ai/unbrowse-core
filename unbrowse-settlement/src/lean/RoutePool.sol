// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Bond} from "./Bond.sol";

/// @title RoutePool, stake on routes, the verifiers' pools and the backing forfeit (R6.24 to R6.33, spec §71, §73, §91)
/// @notice A wallet's bond is its own stake on routes, cooling included (R6.24, spec §85): what it
///         has staked on any route, summed (`assigned`). Each route keeps a pool: the
///         part of every claimed passed line's contributor share that isn't the serving entry's (R6.25). The pool is
///         paid to the stake counted on the route, pro rata, through one running sum per route (R6.26): a claim adds
///         `⌊p·K / Σ⌋` to it, and a staker's earnings are `⌊σ·(acc − d) / K⌋`, with `d` checkpointed whenever its
///         counted stake changes.
///
///         **Stake counts once checked, and does not lapse (R6.27, spec §91).** A claimed passed line on route `r` is a
///         *check* for two wallets: the contributor of the entry that served it, and the payer who paid for it. A check
///         makes the wallet's stake on `r` count in `Σ_r` from the next epoch's close, and it keeps counting until the
///         wallet takes it off (`unstakeFrom`), a fraud proof takes it (R6.31) or its identity moves (R6.21). There is no
///         timer and no refresh: ongoing checks on a working route are the side effect of use and serving (R6.35). Each
///         check is recorded against its entry, so a proof about that entry can reach the stake (R6.31).
///
///         **The warm-up.** Stake added in epoch `t` (or made to count by a check in `t`) counts from the close of `t`.
///         It waits as `warm` on the record and `warming` on the route, and is folded in at the route's first touch after
///         `t` closes, which records the sum it was folded at (`warmAcc`). Every claim on the route touches it, so no
///         claim made in `t` pays stake added in `t`. Stake taken off stops counting at once, the warm part first.
///
///         **Taking stake off cools it (R6.24, §73.5 item 7).** Stake taken off a route stays assigned, and so in the
///         bond, for `claims.unbond` epochs (`cool`), earning nothing: a fraud proof about the route in that time still
///         reaches it. A removal made while an earlier one cools restarts the wait for both. Once the wait is over the
///         stake leaves the bond at its next release.
///
///         **The juror's clock (R6.34).** Each record keeps the epoch its stake began counting (`run`) and the stake it
///         had then, lowered by whatever is taken off since (`runStake`): stake that has counted at no less than
///         `runStake` in every epoch from `run` on. Stake added while counting isn't credited until a run starts again,
///         so the clock never credits stake that wasn't there throughout. Taking all of it off ends the run and the
///         counting: stake put back waits for its next check, and that check starts a run at what is staked then.
///
///         **Forfeits.** A fraud proof forfeits the fraudster's whole bond (R6.16): `forfeitWallet` moves it to a new
///         wallet generation, so every record of an older one is void and `clearVoid` takes it out of its route. What an
///         earlier proof froze of that wallet was part of the bond, so it went too: its `gen` says so at `unfreeze`.
///
///         **Backers answer for what they reviewed (R6.31, §73.5 item 1).** A proof about entry `e` on route `r` opens
///         proof `k` on the route (`openProof`), with the fraud's epoch `F`. It reaches a wallet's stake on `r` only if
///         the wallet checked `r` through `e` at or before `F` (`checkedAt[r][w][e] <= F`, spec §91 item 3), whatever
///         entries its later checks went through, and it takes the stake the wallet had on `r` at `F`: its stake, and
///         what it took off and was still cooling at `F`.
///
///         A proof judges a record once (`frozen[r][k][w]`), in O(1): `register(r, w, k)`, which anyone may call, judges
///         it against proof `k`; a wallet's own write judges it against the route's latest proof, and a check through
///         `e` against the proof about `e` before it is recorded. What the proof reaches is frozen with what it had
///         earned on the route and not taken (§73.5 item 6: held, not burned). Freezing ends when the vote does
///         (`Proof.until`); the court then decides the proof, and `unfreeze` returns each backer's frozen stake to be
///         burned, up to the cap pro rata, or released, and its held earnings burned or paid back to its record.
///
///         **Early earned stake weighs more (R6.38, spec §93).** The pool pays counted *weight*, not counted stake. A
///         route counts its paid use (`paid`: the prices of its claimed counting lines, R4.33). Earned stake, which the
///         contract stakes from a wallet's own work (the withheld part of a claim, R6.9, and the builder's part of a
///         released bounty, R8.10), weighs `a · earlyMult(paid) / B`, fixed when it is staked; every other stake weighs
///         its UNB. Taking stake off removes weight in proportion, so what stays keeps its weight per UNB. Everything
///         else that reads stake (the bond, backing, the juror's clock, freezes, cooling) reads UNB, never weight.
library RoutePool {
    /// @notice One times, in basis points (R6.38).
    uint256 internal constant EARLY_B = 10_000;

    /// @notice One route's pool.
    struct Route {
        uint128 total; // Ω_r: counted weight (R6.38; equal to counted stake when nothing earned early)
        uint128 warming; // weight counting from the close of `warmEpoch`
        uint256 acc; // pool earned per unit of counted weight since the route began, scaled by Bond.ACC_SCALE
        uint96 held; // USDC pooled and not yet taken by its stakers, rounding dust included
        uint64 warmEpoch;
        uint32 proofs; // fraud proofs opened on the route
        uint128 paid; // U_r: the prices of the route's claimed counting lines, in USDC's smallest unit (R6.38)
    }

    /// @notice One wallet's stake on one route.
    struct Stake {
        uint128 amount; // stake past the warm-up: counted once `checked`
        uint128 warm; // stake counting from the close of `warmEpoch`
        uint64 warmEpoch;
        uint64 lastCheck; // the epoch of its latest check on the route, plus one (zero: never)
        bool checked; // whether its stake on the route counts (R6.27); it stops only by being taken off or forfeited
        uint32 gen; // the wallet's generation this record belongs to
        uint64 coolUntil; // the epoch the cooling stake is free from
        uint128 cool; // stake taken off the route and still cooling: assigned, earning nothing, still forfeitable
        uint128 owed; // earned and not yet taken
        uint256 debt; // the route's running sum at this record's last checkpoint
        uint32 run; // the epoch its stake has counted from uninterrupted (R6.34); zero: not counting
        uint128 runStake; // stake that has counted in every epoch since `run`
        uint128 wAmount; // the weight of `amount` (R6.38): at least `amount`
        uint128 wWarm; // the weight of `warm`: at least `warm`
    }

    /// @notice What a proof froze of one wallet's: its stake, what it had earned on the route and not taken (at most the
    ///         route's `held`), and the wallet's generation then; and of the stake, the part that was on the route (not
    ///         cooling) and that part's weight (R6.38), so a backer the proof spares has it back as it stood.
    struct Frozen {
        uint128 stake;
        uint96 usdc;
        uint32 gen;
        uint128 live;
        uint128 weight;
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
        /// @dev route => epoch => the running sum the stake warming in that epoch was folded in at.
        mapping(bytes32 => mapping(uint64 => uint256)) warmAcc;
        mapping(bytes32 => mapping(uint32 => Proof)) proofs;
        /// @dev route => entry => the proof about it (zero: none).
        mapping(bytes32 => mapping(bytes32 => uint32)) proofOf;
        /// @dev route => proof => wallet => its stake the proof froze, and its earnings there, held.
        mapping(bytes32 => mapping(uint32 => mapping(address => Frozen))) frozen;
        /// @dev route => wallet => entry => the epoch of its first check through the entry, plus one (zero: never).
        mapping(bytes32 => mapping(address => mapping(bytes32 => uint64))) checkedAt;
        /// @dev USDC the books took to burn (a burned backer's held earnings), for the owner to hand on.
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

    /// @notice A claimed passed line on route `r` served by entry `e` of `contributor`'s, paid for by `payer`: adds its
    ///         pool part `p` to the pool and returns what went there, `p` when stake counts on the route, else zero, and
    ///         then the entry is paid it (R6.25). When another identity paid, the line is a check on `r` for the
    ///         contributor, by serving (R6.27). It is a check for its payer only through `check`, from a claim that
    ///         carried the entry's signed listing and paid its listed price (R6.29).
    function line(Book storage bk, bytes32 r, uint256 p, address contributor, address payer, bytes32 e, uint64 now_)
        internal
        returns (uint256 took)
    {
        took = line(bk, r, p, contributor, payer, e, 0, now_);
    }

    /// @notice `line`, for a line that counts (R4.33) and paid `used`: the route's paid use grows by it (R6.38).
    function line(
        Book storage bk,
        bytes32 r,
        uint256 p,
        address contributor,
        address payer,
        bytes32 e,
        uint256 used,
        uint64 now_
    ) internal returns (uint256 took) {
        Route storage R = _fold(bk, r, now_);
        if (used != 0) R.paid += uint128(used); // a line's amount is far below 2^128: it was drawn from a deposit
        uint256 total = R.total;
        if (total != 0 && p != 0) {
            R.acc += Bond.accStep(p, total);
            R.held += uint96(p); // a line's amount is far below 2^96: it was drawn from a deposit
            took = p;
        }
        if (payer == contributor) return took;
        Stake storage s = bk.stakes[r][contributor];
        if (s.gen == bk.gen[contributor]) _check(bk, r, R, s, contributor, e, now_);
    }

    /// @notice A check on `r` through entry `via` for `who` (R6.27, R6.29, spec §91): a passed line it paid, or a payer
    ///         wallet it linked to itself paid (§73.5 item 5), another identity's entry at its listed price. Recorded per
    ///         entry (R6.31), after the proof about `via`, if any, has judged the record as it stood.
    function check(Book storage bk, bytes32 r, address who, bytes32 via, uint64 now_) internal {
        Route storage R = _fold(bk, r, now_);
        Stake storage s = bk.stakes[r][who];
        // A check for a wallet with no stake on the route changes nothing.
        if ((s.amount == 0 && s.warm == 0) || s.gen != bk.gen[who]) return;
        uint32 k = bk.proofOf[r][via];
        if (k != 0 && _judge(bk, r, R, s, who, k, now_)) return;
        _check(bk, r, R, s, who, via, now_);
    }

    /// @notice Whether `who` has stake on `r`: a check for a wallet with none changes nothing.
    function hasStake(Book storage bk, bytes32 r, address who) internal view returns (bool) {
        Stake storage s = bk.stakes[r][who];
        return s.amount != 0 || s.warm != 0;
    }

    /// @dev Records a check through `via` and makes `who`'s stake on `r` count (R6.27, spec §91): it keeps counting until
    ///      taken off, and counts from this epoch's close if it wasn't counting already. Each entry keeps the epoch of
    ///      the wallet's first check through it, which is what a proof about that entry reads (R6.31).
    function _check(Book storage bk, bytes32 r, Route storage R, Stake storage s, address who, bytes32 via, uint64 now_)
        private
    {
        // A check for a wallet with nothing staked on the route changes nothing: it stakes first, then checks (R6.27).
        if (s.amount == 0 && s.warm == 0) return;
        uint64 u = now_ + 1;
        if (bk.checkedAt[r][who][via] == 0) bk.checkedAt[r][who][via] = u;
        s.lastCheck = u;
        if (s.checked) return; // already counting: a check keeps it counting and records itself
        _sync(bk, r, R, s, now_);
        uint256 x = uint256(s.amount) + s.warm;
        uint256 xw = uint256(s.wAmount) + s.wWarm;
        s.amount = 0;
        s.warm = uint128(x);
        s.wAmount = 0;
        s.wWarm = uint128(xw);
        s.warmEpoch = now_;
        if (x != 0) {
            R.warming += uint128(xw);
            R.warmEpoch = now_;
        }
        s.checked = true;
        // A run of counting starts at this epoch's close (R6.34).
        s.run = uint32(now_ + 1);
        s.runStake = uint128(x);
    }

    // ─────────────────────────────────────────────────────────────── the wallet's writes

    /// @notice Stakes `amount` more of `who`'s on route `r` (R6.24). It counts from this epoch's close once the wallet has
    ///         checked the route (R6.27). `held` is the UNB the wallet holds unstaked or staked; returns how far its
    ///         stake now passes that, at most `amount`, which the caller takes in as a top-up (R6.23). Cooling stake on
    ///         the route that has finished cooling is freed first.
    function stake(Book storage bk, bytes32 r, address who, uint256 amount, uint256 held, uint64 now_)
        internal
        returns (uint256 over)
    {
        over = stake(bk, r, who, amount, amount, held, now_);
    }

    /// @notice `stake` with the stake's weight (R6.38): `weight` is `amount` for a top-up, and more for earned stake
    ///         staked early on the route (`earnedWeight`). It is never less than `amount`.
    function stake(Book storage bk, bytes32 r, address who, uint256 amount, uint256 weight, uint256 held, uint64 now_)
        internal
        returns (uint256 over)
    {
        (Route storage R, Stake storage s) = _own(bk, r, who, now_);
        _release(bk, s, who, now_);
        uint256 a = bk.assigned[who] + amount;
        if (a > type(uint128).max) revert OverBond();
        // Never more than `amount`: a top-up pays only for the stake added now.
        if (a > held) over = a - held > amount ? amount : a - held;
        bk.assigned[who] = a;
        uint128 x = uint128(amount);
        uint128 xw = uint128(weight); // at most 12x a stake below 2^128 / 12: far below 2^128
        s.warm += x;
        s.wWarm += xw;
        s.warmEpoch = now_;
        if (s.checked) {
            R.warming += xw;
            R.warmEpoch = now_;
        }
    }

    /// @notice Takes `amount` of `who`'s stake off route `r`, the warm part first: it stops counting at once and cools
    ///         until `coolUntil` (R6.31). What it earned until now stays owed. A `coolUntil` of zero drops it from the
    ///         wallet's assignment at once, uncooled: only a bounty stake moving off a failed route does that (R8.5).
    function unstake(Book storage bk, bytes32 r, address who, uint256 amount, uint64 now_, uint64 coolUntil) internal {
        (Route storage R, Stake storage s) = _own(bk, r, who, now_);
        uint128 w = s.warm;
        uint128 fromWarm = amount < w ? uint128(amount) : w;
        uint256 rest = amount - fromWarm;
        if (rest > s.amount) revert OverStake();
        // Weight leaves in proportion to the stake taken off each part, all of it with the last UNB (R6.38).
        uint128 wFromWarm = fromWarm == w ? s.wWarm : uint128(uint256(s.wWarm) * fromWarm / w);
        uint128 wRest = rest == s.amount ? s.wAmount : uint128(uint256(s.wAmount) * rest / s.amount);
        s.warm = w - fromWarm;
        s.wWarm -= wFromWarm;
        s.amount -= uint128(rest);
        s.wAmount -= wRest;
        uint128 left = s.amount + s.warm;
        if (s.runStake > left) s.runStake = left;
        if (s.checked) {
            R.warming -= wFromWarm;
            R.total -= wRest;
            // Taken off stops it counting (R6.27): with nothing left there is no stake for a run to go on with (R6.34).
            if (left == 0) {
                s.checked = false;
                s.run = 0;
            }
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

    /// @notice Removes a bounded amount from a wallet's still-cooling exit stake.
    function forfeitCooling(Book storage bk, bytes32 r, address who, uint256 amount, uint64 now_) internal {
        (, Stake storage s) = _own(bk, r, who, now_);
        if (amount == 0 || amount > s.cool || s.coolUntil <= now_) revert OverStake();
        s.cool -= uint128(amount);
        bk.cooling[who] -= amount;
        bk.assigned[who] -= amount;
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

    /// @notice Opens proof `k` about `entry` on route `r`: backers whose first check through `entry` was at or before
    ///         `epoch` are frozen at their next touch or `register` until `until`, and the proof takes at most `cap` from
    ///         them in all (R6.31, R6.34, spec §91). Returns `k`.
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

    /// @notice Judges `who`'s record on `r` against proof `k` (anyone may): freezes what the proof reaches, once.
    function register(Book storage bk, bytes32 r, address who, uint32 k, uint64 now_) internal {
        Route storage R = _fold(bk, r, now_);
        Stake storage s = bk.stakes[r][who];
        if (s.gen == bk.gen[who]) _judge(bk, r, R, s, who, k, now_);
    }

    /// @dev Whether the wallet checked `r` through the proof's entry at or before the fraud's epoch `F` (spec §91 item 3).
    function _reached(Book storage bk, bytes32 r, address who, bytes32 entry, uint64 F) private view returns (bool) {
        uint64 at = bk.checkedAt[r][who][entry];
        return at != 0 && at - 1 <= F;
    }

    /// @dev What proof `k` would freeze of `who`'s record `s` on `r` now: nothing once judged, after the vote, or when the
    ///      wallet never checked `r` through the proof's entry up to the fraud; else its stake on the route and what was
    ///      still cooling at the fraud.
    function _reach(Book storage bk, bytes32 r, Stake storage s, address who, uint32 k, uint64 now_)
        private
        view
        returns (uint256)
    {
        Proof storage P = bk.proofs[r][k];
        uint64 F = P.epoch;
        if (now_ >= P.until || bk.frozen[r][k][who].stake != 0 || !_reached(bk, r, who, P.entry, F)) return 0;
        return uint256(s.amount) + s.warm + (s.coolUntil > F ? s.cool : 0);
    }

    /// @dev Judges the record against proof `k`: what the proof reaches leaves the route and is frozen, with what was
    ///      still cooling at the fraud, and what it had earned on the route is held with it (§73.5 item 6). Returns
    ///      whether it froze anything.
    function _judge(Book storage bk, bytes32 r, Route storage R, Stake storage s, address who, uint32 k, uint64 now_)
        private
        returns (bool)
    {
        if (k == 0 || _reach(bk, r, s, who, k, now_) == 0) return false;
        _sync(bk, r, R, s, now_);
        uint256 live = uint256(s.amount) + s.warm;
        uint256 weight = uint256(s.wAmount) + s.wWarm;
        uint256 coolIn = s.coolUntil > bk.proofs[r][k].epoch ? s.cool : 0;
        uint256 x = live + coolIn;
        if (s.checked) {
            R.total -= s.wAmount;
            R.warming -= s.wWarm;
        }
        uint128 owed = s.owed;
        R.held -= uint96(owed);
        s.owed = 0;
        if (coolIn != 0) {
            s.cool = 0;
            bk.cooling[who] -= coolIn;
        }
        s.amount = 0;
        s.warm = 0;
        s.wAmount = 0;
        s.wWarm = 0;
        s.checked = false;
        s.run = 0;
        s.runStake = 0;
        bk.frozen[r][k][who] = Frozen(uint128(x), uint96(owed), s.gen, uint128(live), uint128(weight));
        bk.proofs[r][k].frozen += uint128(x);
        return true;
    }

    /// @notice Moves proof `k`'s fraud epoch back to `at`, never forward: an earlier commitment revealed after an
    ///         uncommitted reveal shows the fraud was known by then, so the proof reaches only checks made by then.
    function refraud(Book storage bk, bytes32 r, uint32 k, uint64 at) internal {
        Proof storage P = bk.proofs[r][k];
        if (at < P.epoch) P.epoch = at;
    }

    /// @notice Puts `amount` of `who`'s stake a proof froze and gave back on `r` to cool until `coolUntil`, assigned and
    ///         reachable by a proof as any stake taken off a route is (R6.24): unfrozen stake leaves the bond only by
    ///         cooling.
    function coolBack(Book storage bk, bytes32 r, address who, uint256 amount, uint64 now_, uint64 coolUntil) internal {
        (, Stake storage s) = _own(bk, r, who, now_);
        _release(bk, s, who, now_);
        s.cool += uint128(amount);
        s.coolUntil = coolUntil;
        bk.assigned[who] += amount;
        bk.cooling[who] += amount;
    }

    /// @notice The court's decision on proof `k` of `r`: whether the backers it froze are spared.
    function decide(Book storage bk, bytes32 r, uint32 k, bool spared) internal {
        bk.proofs[r][k].state = spared ? 2 : 1;
    }

    /// @notice Unfreezes `who`'s stake frozen by proof `k` of `r` once the proof is decided. It leaves the wallet's
    ///         assignment; returns what of it is burned, and the part of it that was on the route with that part's weight
    ///         (`live`, `weight`): none burned when the backers are spared, else its share of the cap,
    ///         pro rata over all the proof froze (§73.5 item 1). Its held earnings burn in the same share as its stake;
    ///         the rest, all of it when spared, is paid back to its record on the route, to be taken as any earnings are
    ///         (R6.34). When the wallet was itself
    ///         convicted since the freeze, the stake went with its whole bond (R6.16) and no longer stands in `assigned`,
    ///         which now counts only stake of its later generation: nothing more is taken, and its earnings go with its
    ///         bond (`own` false).
    function unfreeze(Book storage bk, bytes32 r, uint32 k, address who, uint64 now_)
        internal
        returns (uint256 burn, uint64 until, bool own, uint256 live, uint256 weight)
    {
        Proof storage P = bk.proofs[r][k];
        Frozen memory f = bk.frozen[r][k][who];
        (live, weight) = (f.live, f.weight);
        uint256 x = f.stake;
        if (P.state == 0 || x == 0) revert NotDecided();
        delete bk.frozen[r][k][who];
        until = P.until;
        own = f.gen == bk.gen[who];
        uint256 back = f.usdc;
        if (!own) {
            bk.burnUsdc += back;
            return (0, until, false, 0, 0);
        }
        bk.assigned[who] -= x;
        // Judged against the proof's fraud epoch as it ends: one moved back since the freeze spares the checks after it.
        if (P.state == 1 && _reached(bk, r, who, P.entry, P.epoch)) {
            burn = P.frozen <= P.cap ? x : x * P.cap / P.frozen;
            // The held earnings burn in the share the stake does, so the cap bounds what a proof costs a backer in
            // earnings as it bounds what it costs in stake.
            uint256 u = back * burn / x;
            bk.burnUsdc += u;
            back -= u;
        }
        if (back != 0) {
            Route storage R = _fold(bk, r, now_);
            bk.stakes[r][who].owed += uint128(back);
            R.held += uint96(back);
        }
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
        if (s.checked) {
            R.total -= s.wAmount;
            R.warming -= s.wWarm;
        }
        s.amount = 0;
        s.warm = 0;
        s.wAmount = 0;
        s.wWarm = 0;
        s.checked = false;
        s.cool = 0;
        s.coolUntil = 0;
        s.owed = 0;
        s.run = 0;
        s.runStake = 0;
        s.gen = bk.gen[who];
    }

    /// @notice Whether `who`'s record on `r` is void: an older generation's, left by a fraud proof against it.
    function isVoid(Book storage bk, bytes32 r, address who) internal view returns (bool) {
        return bk.stakes[r][who].gen != bk.gen[who];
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
        if (s.gen != bk.gen[who]) return (0, false, 0);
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

    /// @notice Stake of `who`'s on `r` that has counted (R6.27) in every epoch of the last `epochs` and counts now: its
    ///         run's stake once the run is that old, else zero (R6.34). With `epochs` zero, all of its stake that counts
    ///         now, stake added during the run and warm since included (R6.27: what a domain witness pledges, R4.15
    ///         item 2). A void record has none.
    function heldFor(Book storage bk, bytes32 r, address who, uint64 epochs, uint64 now_)
        internal
        view
        returns (uint256)
    {
        Stake storage s = bk.stakes[r][who];
        if (s.gen != bk.gen[who] || !s.checked) return 0;
        if (epochs == 0) return s.warmEpoch < now_ ? s.amount + s.warm : s.amount;
        // A record with no run (`run` zero) has no run stake either: `_check` sets both, a freeze and `clearVoid` clear both.
        return uint64(s.run) + epochs > now_ ? 0 : s.runStake;
    }

    /// @notice What proof `k` on `r` would freeze of `who`'s stake if it were judged now: zero once it was judged, when
    ///         the vote is over, or when the wallet never checked the proof's entry at or before the fraud.
    function reach(Book storage bk, bytes32 r, address who, uint32 k, uint64 now_) internal view returns (uint256) {
        Stake storage s = bk.stakes[r][who];
        if (k == 0 || s.gen != bk.gen[who]) return 0;
        return _reach(bk, r, s, who, k, now_);
    }

    /// @notice Route `r`'s counted weight as of `now_` (warmed weight in), weight still warming, its running sum, and the
    ///         USDC its pool holds (R6.38: weight is stake, earned stake staked early weighing more).
    function routeOf(Book storage bk, bytes32 r, uint64 now_)
        internal
        view
        returns (uint256 total, uint256 warming, uint256 acc, uint256 held)
    {
        Route storage R = bk.routes[r];
        (total, warming, acc, held) = (R.total, R.warming, R.acc, R.held);
        if (warming != 0 && R.warmEpoch < now_) (total, warming) = (total + warming, 0);
    }

    /// @notice `who`'s weight on `r` (warm or not) and the route's paid use (R6.38). A void record weighs nothing.
    function weightOf(Book storage bk, bytes32 r, address who) internal view returns (uint256 weight, uint256 paid) {
        Stake storage s = bk.stakes[r][who];
        paid = bk.routes[r].paid;
        if (s.gen == bk.gen[who]) weight = uint256(s.wAmount) + s.wWarm;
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

    /// @notice The weight of `a` UNB of earned stake staked when the route's paid use is `U` (R6.38).
    function earnedWeight(uint256 a, uint256 U, uint256 M, uint256 H) internal pure returns (uint256) {
        return a * earlyMult(U, M, H) / EARLY_B;
    }

    /// @notice The epoch of `who`'s first check on `r` through `entry`, plus one (zero: never), and its latest check on
    ///         the route, plus one (R6.31, spec §91).
    function checkedOf(Book storage bk, bytes32 r, address who, bytes32 entry) internal view returns (uint64, uint64) {
        return (bk.checkedAt[r][who][entry], bk.stakes[r][who].lastCheck);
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

    /// @dev Checkpoints `who`'s record on route `r`, the route already folded: what its counted stake earned since the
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
            s.checked = false;
            s.debt = R.acc;
        }
        // A write of the wallet's own is judged against the route's latest proof first (`register` judges any other).
        _judge(bk, r, R, s, who, R.proofs, now_);
        _sync(bk, r, R, s, now_);
    }
}
