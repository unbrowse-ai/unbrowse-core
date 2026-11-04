// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Bond} from "./Bond.sol";

/// @title RoutePool, stake on routes, the verifiers' pools and the backing forfeit (R6.24 to R6.33, spec §71, §73)
/// @notice A wallet's bond is its stake on routes, own and delegated, cooling included (R6.24, spec §85): what it
///         has staked on any route, summed (`assigned`). Each route keeps a pool: the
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
///         **Taking stake off cools it (R6.24, §73.5 item 7).** Stake taken off a route stays assigned, and so in the
///         bond, for `claims.unbond` epochs (`cool`), earning nothing: a fraud proof about the route in that time still
///         reaches it. A removal made while an earlier one cools restarts the wait for both. Once the wait is over the
///         stake leaves the bond at its next release.
///
///         **The juror's clock (R6.34).** Each record keeps the epoch its stake began counting without a lapse (`run`)
///         and the stake it had then, lowered by whatever is taken off since (`runStake`): stake that has counted at no
///         less than `runStake` in every epoch from `run` on. Stake added during a run isn't credited until a run
///         starts again, so the clock never credits stake that wasn't there throughout.
///
///         **Forfeits.** A fraud proof forfeits the fraudster's whole bond (R6.16): `forfeitWallet` moves it to a new
///         wallet generation, so every record of an older one is void and `clearVoid` takes it out of its route.
///
///         **Backers answer for what they reviewed (R6.31, §73.5 item 1).** A proof about entry `e` on route `r` opens
///         proof `k` on the route (`openProof`), with the fraud's epoch `F`. It reaches a wallet's stake on `r` only if
///         one of the wallet's checks through `e` was in the `CHECK_EVERY` epochs up to `F`, whatever entries its later
///         checks went through, and it takes the stake the wallet had on `r` at `F`: its stake, and what it took off and
///         was still cooling at `F`. Each check is kept per wallet, route and entry (`checks`, one slot): the first and
///         last epoch of the run of checks through the entry the last one ends (each within `CHECK_EVERY` of the one
///         before), and of the run before it. A check in the window up to `F` is then read exactly while the wallet's
///         checks through `e` after it broke off for longer than `CHECK_EVERY` at most once, which a wallet that later
///         checks only other entries never does.
///
///         A proof judges a record once (`frozen[r][k][w]`), in O(1): `register(r, w, k)`, which anyone may call, judges
///         it against proof `k`; a wallet's own write judges it against the route's latest proof, and a check through
///         `e` against the proof about `e` before it is recorded. What the proof reaches is frozen with what it had
///         earned on the route and not taken (§73.5 item 6: held, not burned). Freezing ends when the vote does
///         (`Proof.until`); the court then decides the proof, and `unfreeze` returns each backer's frozen stake to be
///         burned, up to the cap pro rata, or released, and its held earnings burned or paid back to its record.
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
        uint64 coolUntil; // the epoch the cooling stake is free from
        uint128 cool; // stake taken off the route and still cooling: assigned, earning nothing, still forfeitable
        uint128 owed; // earned and not yet taken
        uint256 debt; // the route's running sum at this record's last checkpoint
        uint32 run; // the epoch its stake has counted from without a lapse (R6.34); zero: not counting
        uint128 runStake; // stake that has counted in every epoch since `run`
    }

    /// @notice One wallet's checks through one entry on one route (R6.31), in one slot, each kept as
    ///         `epoch + CHECK_EVERY`, so zero is none: the first and last of the run of checks the last one ends (each
    ///         within CHECK_EVERY of the one before), and the first and last of the run before it.
    struct Seen {
        uint64 first;
        uint64 last;
        uint64 prevFirst;
        uint64 prevLast;
    }

    /// @notice What a proof froze of one wallet's: its stake, and what it had earned on the route and not taken.
    struct Frozen {
        uint128 stake;
        uint128 usdc;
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
        /// @dev route => proof => wallet => its stake the proof froze, and its earnings there, held.
        mapping(bytes32 => mapping(uint32 => mapping(address => Frozen))) frozen;
        /// @dev route => wallet => entry => its checks through the entry (R6.31).
        mapping(bytes32 => mapping(address => mapping(bytes32 => Seen))) checks;
        /// @dev Σ frozen per wallet: part of `assigned`, neither counting nor free.
        mapping(address => uint256) frozenTotal;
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

    /// @notice A claimed passed line on route `r` served by an entry of `contributor`'s, paid for by `payer`: adds its
    ///         pool part `p` to the pool and returns what went there, `p` when stake counts on the route, else zero, and
    ///         then the entry is paid it (R6.25). When another identity paid, the line is a check on `r` for the
    ///         contributor, by serving (R6.27). It is a check for its payer only through `check`, from a claim that
    ///         carried the entry's signed listing and paid its listed price (R6.29).
    function line(Book storage bk, bytes32 r, uint256 p, address contributor, address payer, uint64 now_)
        internal
        returns (uint256 took)
    {
        Route storage R = _fold(bk, r, now_);
        uint256 total = R.total;
        if (total != 0 && p != 0) {
            R.acc += Bond.accStep(p, total);
            R.held += uint96(p); // a line's amount is far below 2^96: it was drawn from a deposit
            took = p;
        }
        if (payer == contributor) return took;
        Stake storage s = bk.stakes[r][contributor];
        if ((s.amount != 0 || s.warm != 0) && s.gen == bk.gen[contributor]) _renew(bk, r, R, s, now_);
    }

    /// @notice A check on `r` through entry `via` for `who` (R6.27, R6.29): a passed line it paid, or a payer wallet it
    ///         linked to itself paid (§73.5 item 5), another identity's entry at its listed price. Recorded per entry
    ///         (R6.31), after the proof about `via`, if any, has judged the record as it stood.
    function check(Book storage bk, bytes32 r, address who, bytes32 via, uint64 now_) internal {
        Route storage R = _fold(bk, r, now_);
        Stake storage s = bk.stakes[r][who];
        // A check for a wallet with no stake on the route changes nothing.
        if ((s.amount == 0 && s.warm == 0) || s.gen != bk.gen[who]) return;
        uint32 k = bk.proofOf[r][via];
        if (k != 0 && _judge(bk, r, R, s, who, k, now_)) return;
        Seen storage c = bk.checks[r][who][via];
        uint64 u = now_ + CHECK_EVERY;
        uint64 last = c.last;
        if (last != u) {
            // A check more than CHECK_EVERY after the last through the entry starts a new run.
            if (last == 0 || u - last > CHECK_EVERY) (c.prevFirst, c.prevLast, c.first) = (c.first, last, u);
            c.last = u;
        }
        _renew(bk, r, R, s, now_);
    }

    /// @notice Whether `who` has stake on `r`: a check for a wallet with none changes nothing.
    function hasStake(Book storage bk, bytes32 r, address who) internal view returns (bool) {
        Stake storage s = bk.stakes[r][who];
        return s.amount != 0 || s.warm != 0;
    }

    /// @dev A check on `r` for the record `s`: its stake there counts through `now + CHECK_EVERY − 1`; stake that wasn't
    ///      counting warms, counting from this epoch's close.
    function _renew(Book storage bk, bytes32 r, Route storage R, Stake storage s, uint64 now_) private {
        uint64 to = now_ + CHECK_EVERY;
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
            // A run of counting starts at this epoch's close (R6.34).
            s.run = uint32(now_ + 1);
            s.runStake = uint128(x);
        }
        bk.lapsing[r][to] += x;
        s.lapse = to;
    }

    // ─────────────────────────────────────────────────────────────── the wallet's writes

    /// @notice Stakes `amount` more of `who`'s on route `r` (R6.24). It counts from this epoch's close while the
    ///         wallet's checks on the route keep it counting (R6.27). `held` is the UNB the wallet holds unstaked or
    ///         staked, its own and delegated to it; returns how far its stake now passes that, at most `amount`, which the
    ///         caller takes in as a top-up (R6.23). Cooling stake on the route that has finished cooling is freed first.
    function stake(Book storage bk, bytes32 r, address who, uint256 amount, uint256 held, uint64 now_)
        internal
        returns (uint256 over)
    {
        (Route storage R, Stake storage s) = _own(bk, r, who, now_);
        _release(bk, s, who, now_);
        uint256 a = bk.assigned[who] + amount;
        if (a > type(uint128).max) revert OverBond();
        // Never more than `amount`: stake still cooling may stand on delegated UNB already on its way out of the vault,
        // which a top-up doesn't owe (R6.30).
        if (a > held) over = a - held > amount ? amount : a - held;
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
    ///         until `coolUntil` (R6.31). What it earned until now stays owed. A `coolUntil` of zero drops it from the
    ///         wallet's assignment at once, uncooled: only a bounty stake moving off a failed route does that (R8.5).
    function unstake(Book storage bk, bytes32 r, address who, uint256 amount, uint64 now_, uint64 coolUntil) internal {
        (Route storage R, Stake storage s) = _own(bk, r, who, now_);
        uint128 w = s.warm;
        uint128 fromWarm = amount < w ? uint128(amount) : w;
        uint256 rest = amount - fromWarm;
        if (rest > s.amount) revert OverStake();
        s.warm = w - fromWarm;
        s.amount -= uint128(rest);
        uint128 left = s.amount + s.warm;
        if (s.runStake > left) s.runStake = left;
        if (s.lapse > now_) {
            R.warming -= fromWarm;
            R.total -= uint128(rest);
            bk.lapsing[r][s.lapse] -= amount;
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

    /// @notice Judges `who`'s record on `r` against proof `k` (anyone may): freezes what the proof reaches, once.
    function register(Book storage bk, bytes32 r, address who, uint32 k, uint64 now_) internal {
        Route storage R = _fold(bk, r, now_);
        Stake storage s = bk.stakes[r][who];
        if (s.gen == bk.gen[who]) _judge(bk, r, R, s, who, k, now_);
    }

    /// @dev Whether one of the checks `c` through an entry fell in the `CHECK_EVERY` epochs up to the fraud's epoch `F`,
    ///      exactly as far as the two runs kept go: a run holds such a check if and only if it began by `F` and its last
    ///      check is after `F − CHECK_EVERY` (each check in a run is within CHECK_EVERY of the one before, so its last
    ///      check by `F` is in the window).
    function _reached(Seen storage c, uint64 F) private view returns (bool) {
        uint64 top = F + CHECK_EVERY;
        (uint64 first, uint64 last, uint64 pf, uint64 pl) = (c.first, c.last, c.prevFirst, c.prevLast);
        return (first <= top && last > F) || (pf <= top && pl > F);
    }

    /// @dev What proof `k` would freeze of `who`'s record `s` on `r` now: nothing once judged, after the vote, or when no
    ///      check of the wallet's through the proof's entry fell in the window up to the fraud; else its stake on the
    ///      route and what was still cooling at the fraud.
    function _reach(Book storage bk, bytes32 r, Stake storage s, address who, uint32 k, uint64 now_)
        private
        view
        returns (uint256)
    {
        Proof storage P = bk.proofs[r][k];
        uint64 F = P.epoch;
        if (now_ >= P.until || bk.frozen[r][k][who].stake != 0 || !_reached(bk.checks[r][who][P.entry], F)) return 0;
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
        uint256 coolIn = s.coolUntil > bk.proofs[r][k].epoch ? s.cool : 0;
        uint256 x = live + coolIn;
        if (s.lapse > now_) {
            R.total -= s.amount;
            R.warming -= s.warm;
            bk.lapsing[r][s.lapse] -= live;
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
        s.lapse = 0;
        s.run = 0;
        s.runStake = 0;
        bk.frozen[r][k][who] = Frozen(uint128(x), owed);
        bk.frozenTotal[who] += x;
        bk.proofs[r][k].frozen += uint128(x);
        return true;
    }

    /// @notice The court's decision on proof `k` of `r`: whether the backers it froze are spared.
    function decide(Book storage bk, bytes32 r, uint32 k, bool spared) internal {
        bk.proofs[r][k].state = spared ? 2 : 1;
    }

    /// @notice Unfreezes `who`'s stake frozen by proof `k` of `r` once the proof is decided. It leaves the wallet's
    ///         assignment; returns what of it is burned: none when the backers are spared, else its share of the cap,
    ///         pro rata over all the proof froze (§73.5 item 1). Its held earnings are paid back to its record on the
    ///         route when spared, to be taken as any earnings are, and burned otherwise (R6.34).
    function unfreeze(Book storage bk, bytes32 r, uint32 k, address who, uint64 now_)
        internal
        returns (uint256 burn, uint64 until)
    {
        Proof storage P = bk.proofs[r][k];
        Frozen memory f = bk.frozen[r][k][who];
        uint256 x = f.stake;
        if (P.state == 0 || x == 0) revert NotDecided();
        delete bk.frozen[r][k][who];
        bk.frozenTotal[who] -= x;
        bk.assigned[who] -= x;
        until = P.until;
        if (P.state == 1) {
            burn = P.frozen <= P.cap ? x : x * P.cap / P.frozen;
            bk.burnUsdc += f.usdc;
        } else if (f.usdc != 0) {
            Route storage R = _fold(bk, r, now_);
            Stake storage s = bk.stakes[r][who];
            if (s.gen == bk.gen[who]) {
                s.owed += f.usdc;
                R.held += uint96(f.usdc);
            } else {
                bk.burnUsdc += f.usdc; // the backer was itself convicted since: its earnings go with its bond
            }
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
        if (s.gen != bk.gen[who] || s.lapse <= now_) return 0;
        if (epochs == 0) return s.warmEpoch < now_ ? s.amount + s.warm : s.amount;
        // A record with no run (`run` zero) has no run stake either: `_renew` sets both, a freeze and `clearVoid` clear both.
        return uint64(s.run) + epochs > now_ ? 0 : s.runStake;
    }

    /// @notice What proof `k` on `r` would freeze of `who`'s stake if it were judged now: zero once it was judged, when
    ///         the vote is over, or when no check of the wallet's through the proof's entry fell in the window.
    function reach(Book storage bk, bytes32 r, address who, uint32 k, uint64 now_) internal view returns (uint256) {
        Stake storage s = bk.stakes[r][who];
        if (k == 0 || s.gen != bk.gen[who]) return 0;
        return _reach(bk, r, s, who, k, now_);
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
        // A write of the wallet's own is judged against the route's latest proof first (`register` judges any other).
        _judge(bk, r, R, s, who, R.proofs, now_);
        _sync(bk, r, R, s, now_);
    }
}
