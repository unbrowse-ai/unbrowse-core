// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import {EIP712} from "@openzeppelin/contracts/utils/cryptography/EIP712.sol";
import {SignatureChecker} from "@openzeppelin/contracts/utils/cryptography/SignatureChecker.sol";
import {LeanSettlement, IBurnable} from "./LeanSettlement.sol";
import {RouteStakes} from "./RouteStakes.sol";

/// @title Bounties: UNB staked on a route that doesn't exist yet, released by the poster's own use (spec §80)
/// @notice Anyone holding UNB may `post` a bounty stake on an intent ("index facebook"), any whole number of `UNIT`s
///         (1,000 UNB). There is no fee and no deadline. Stakes on one intent stack; each keeps its poster and is
///         released, withdrawn or burned on its own (R8.1 to R8.3).
///
///         A builder `report`s its live entry against an intent (R8.4), one live report per builder and intent at a
///         time. Nobody judges it. A bounty stake is released only when its poster verifies one report by name: the
///         poster sends `release(id, rid, …)` itself, or signs `Verify(id, rid, since)` (EIP-712) for anyone to send
///         with `releaseFor` (R8.26). The verify must carry the poster's own passed paid call to the reported entry: a
///         receipt line Settlement has claimed (its spent line, which only a claim under a voucher signed by the
///         poster's wallet or a key it granted makes), marked passed, paying at least the entry's fee and more than
///         nothing. Nobody else's calls count, a paid call alone releases nothing, and a declined report is never
///         released.
///
///         On release of `x` UNB (R8.9, R8.10, R8.27): the builder's part `⌊β·x⌋` (`BUILDER_SHARE_BPS`, 50%), less 5% of `x`
///         burned and 5% of `x` to the platform, fills the builder's bond first; what is left over vests `VEST_EPOCHS`
///         here and is burned if the builder is convicted of fraud for something done before it vests (R8.11). The rest,
///         `x − ⌊β·x⌋`, goes into the poster's bond and onto the reported entry's route as the poster's ordinary
///         route stake (`RouteStakes.bountyOn`), earning and leaving (`unstakeFrom`) like any stake; a fraud proof burns
///         none of it (R8.30).
///
///         If the released route fails (its entry goes dark or moves to an earlier lister, a leak proof takes it down,
///         or its builder is convicted), anyone may `reopen` the stake: the poster's bounty stake still on that route
///         comes off it, uncooled, back here as an open bounty stake on the same intent (R8.5). The next route the poster
///         verifies is a release under R8.9 on what remains: its builder gets `BUILDER_SHARE_BPS` of it, the burn and
///         the platform 5% each of it out of that part, and the rest stays staked on the new route in the poster's name.
///         Only a report made since the reopen counts, and never the failed builder on the failed route again, so a
///         builder can't fail its own route to be paid twice.
///
///         Respond window (R8.28, `bounty.respond_window`): a poster must verify or `decline` (free, public) each report
///         on its intent made since its stake opened, within `RESPOND_WINDOW` epochs; silence lets anyone `burnSilent`
///         its whole open stake. A decline answers every report counted against the stake up to the one named, in one
///         transaction however many there are; reports fall due in the order they were made, so the poster answers
///         them in that order.
///
///         A poster may withdraw an open stake: `requestWithdraw`, then `withdraw` the unstake period later
///         (`claims.unbond`, Settlement's `unbondEpochs`). A release that falls due inside that window still pays (R8.6).
///         The respond window keeps running through it: `withdraw` waits until every report counted against the stake
///         when the withdrawal was asked is declined, so a takeback can't dodge the silence burn. A report made after
///         the ask doesn't hold the withdrawal up; until the stake is withdrawn it still burns it once its own window
///         has passed unanswered.
/// @dev UNAUDITED. No owner, no admin, no reserve, no founder path, no oracle or price feed, no swap. Escrowed UNB leaves
///      only to a poster (`withdraw`), into bonds through Settlement (`bounty`), to the platform and the burn on release,
///      to a builder on `collect`, or to the burn on `burnSilent` or a convicted builder's `collect`. It comes back in
///      from a poster's bond only on `reopen`, through Settlement, from the bounty stake still on a failed route.
contract Bounties is ReentrancyGuard, EIP712 {
    using SafeERC20 for IERC20;

    uint256 private constant BPS = 10_000;
    /// @notice A bounty stake is a whole number of these (`bounty.minimum`). UNB has 18 decimals.
    uint256 public constant UNIT = 1_000e18;
    /// @notice The burn's and the platform's shares of a released stake, both taken from the builder's part
    ///         (`bounty.burn`, `bounty.platform`, R8.9).
    uint256 public constant BURN_BPS = 500;
    uint256 public constant PLATFORM_BPS = 500;
    /// @notice β, the builder's part of a released stake (`bounty.builder_share`, R8.9), in basis points.
    uint256 public constant BUILDER_SHARE_BPS = 5_000;
    /// @notice Epochs a poster has after a report to verify or decline it (`bounty.respond_window`, R8.28).
    uint64 public constant RESPOND_WINDOW = 30;
    /// @notice A builder's part beyond its bond vests this long (`claims.vest`, R8.11), as a claim does.
    uint64 public constant VEST_EPOCHS = 14;
    address private constant BURN = 0x000000000000000000000000000000000000dEaD;

    enum State {
        None,
        Open, // escrowed here; released, withdrawn or burned
        Released, // its rest is the poster's route stake on `route`; if the route fails, `reopen` makes it Open again
        Withdrawn, // returned to the poster (or, on `reopen`, already taken off the route by the poster)
        Burned // silence past the respond window (R8.28)
    }

    /// @notice Why a released stake's route has failed (R8.5).
    enum Failure {
        None,
        Dark, // the entry is delisted or its contributor left
        Moved, // the entry is now credited to an earlier lister
        TakenDown, // a leak proof took the builder's entries on the route down
        Convicted // a fraud proof convicted the builder since the release
    }

    struct Bounty {
        address poster;
        State state;
        uint64 since; // the epoch it was posted or reopened; the poster's calls before it don't count
        uint64 exitAt; // the epoch a requested withdrawal may be made from; zero: none requested
        uint32 frauds; // the builder's convictions when released
        uint64 firstRid; // reports from this id on, on its intent, count against it (R8.28)
        uint64 seen; // reports on its intent before `firstRid`
        uint64 declines; // the reports counted against it that it declined: the first `declines` of them
        bytes32 intent;
        uint256 amount; // UNB escrowed while open; once released, the stake it put on the route
        bytes32 entry; // the entry that answered, once released
        bytes32 route;
        address builder;
    }

    struct Report {
        bytes32 intent;
        bytes32 entry;
        address builder;
        uint64 at;
        uint32 n; // its place among the reports on its intent, from 1
    }

    /// @notice A builder's part beyond its bond, vesting.
    struct Grant {
        address builder;
        uint64 at;
        uint32 frauds;
        uint256 amount;
    }

    LeanSettlement public immutable settlement;
    IERC20 public immutable unb;

    mapping(uint256 => Bounty) private _bounty;
    mapping(uint256 => Report) private _reports;
    mapping(uint256 => Grant) private _grants;
    uint256 public nextBounty = 1;
    uint256 public nextReport = 1;
    uint256 public nextGrant = 1;
    /// @notice What a poster signs to verify report `rid` on its stake `id`, opened at epoch `since` (R8.26).
    bytes32 public constant VERIFY_TYPEHASH = keccak256("Verify(uint256 id,uint256 rid,uint64 since)");
    /// @notice UNB open on each intent: the board clients sort by.
    mapping(bytes32 => uint256) public openOn;
    /// @notice Reports made on each intent.
    mapping(bytes32 => uint64) public reportsOn;
    /// @notice UNB this contract holds for others: every open stake and unvested grant.
    uint256 public held;
    /// @dev Reports on an open stake's intent when its withdrawal was asked: those after it don't hold the withdrawal up.
    mapping(uint256 => uint64) private _askedAt;
    /// @dev A builder's last report on an intent, as its epoch plus one: one live report per builder and intent.
    mapping(bytes32 => mapping(address => uint64)) private _lastReport;
    /// @dev keccak256(builder, route) pairs that failed under stake `id` (R8.5): never paid on it again.
    mapping(uint256 => mapping(bytes32 => bool)) private _failed;

    event Posted(uint256 indexed id, bytes32 indexed intent, address indexed poster, uint256 amount, string text);
    event Reported(uint256 indexed rid, bytes32 indexed intent, bytes32 indexed entry, address builder);
    /// @notice The poster of `id` declined report `rid` and every report counted against `id` before it (R8.28): free,
    ///         and public, so builders can read its record.
    event Declined(uint256 indexed id, uint256 indexed rid);
    event WithdrawRequested(uint256 indexed id, uint64 exitAt);
    event Withdrawn(uint256 indexed id, address indexed poster, uint256 amount);
    /// @notice `id` was released by its poster's passed paid call to report `rid`'s entry: `toBond` of the builder's
    ///         part filled its bond, `vesting` vests as grant `gid`, and `staked` is the poster's stake on `route`.
    event Released(
        uint256 indexed id,
        uint256 indexed rid,
        address indexed builder,
        bytes32 route,
        uint256 toBond,
        uint256 vesting,
        uint256 gid,
        uint256 burned,
        uint256 toPlatform,
        uint256 staked
    );
    /// @notice `id`'s route failed: `amount` of the poster's bounty stake came off it, open again on the bounty (R8.5).
    event Reopened(uint256 indexed id, Failure why, bytes32 route, uint256 amount);
    event Burned(uint256 indexed id, uint256 indexed rid, uint256 amount);
    /// @notice Grant `gid` was paid out (`burned` false) or burned for a fraud done before it vested.
    event Collected(uint256 indexed gid, address indexed builder, uint256 amount, bool burned);

    error BadAmount();
    error NotPoster();
    error NotOpen();
    error NotRequested();
    error TooEarly();
    error NotBuilder();
    error NotReported();
    error NotPassed();
    error NotPaid();
    error NotFailed();
    error Answered();
    error Unanswered();
    error NoGrant();
    error Failed();

    /// @param settlement_ The Settlement to be deployed next by the same key, naming this contract (`bounties`).
    /// @param unb_ The UNB it settles in: the same token as that Settlement's.
    constructor(LeanSettlement settlement_, IERC20 unb_) EIP712("Unbrowse Bounties", "1") {
        settlement = settlement_;
        unb = unb_;
        unb_.forceApprove(address(settlement_), type(uint256).max);
    }

    function _epoch() private view returns (uint64) {
        return settlement.epoch();
    }

    // ─────────────────────────────────────────────────────────────── posters

    /// @notice The id of an intent, as `post` reckons it.
    function intentOf(string calldata text) public pure returns (bytes32) {
        return keccak256(bytes(text));
    }

    /// @notice Locks `amount` UNB, a whole number of `UNIT`s, as a bounty stake on the intent `text` (R8.1 to R8.3).
    function post(string calldata text, uint256 amount) external nonReentrant returns (uint256 id) {
        if (amount == 0 || amount % UNIT != 0) revert BadAmount();
        unb.safeTransferFrom(msg.sender, address(this), amount);
        bytes32 intent = intentOf(text);
        id = nextBounty++;
        Bounty storage d = _bounty[id];
        d.poster = msg.sender;
        d.intent = intent;
        _open(d, amount);
        emit Posted(id, intent, msg.sender, amount, text);
    }

    /// @dev Puts `amount` on the books as `d`'s open stake, its respond window counting reports from now on.
    function _open(Bounty storage d, uint256 amount) private {
        d.state = State.Open;
        d.amount = amount;
        d.since = _epoch();
        d.exitAt = 0;
        d.firstRid = uint64(nextReport);
        d.seen = reportsOn[d.intent];
        d.declines = 0;
        openOn[d.intent] += amount;
        held += amount;
    }

    /// @notice Reports counted against open stake `id` that its poster has not declined: while any is, it can't be
    ///         withdrawn, and each burns it whole once its respond window has passed (R8.28).
    function unanswered(uint256 id) public view returns (uint256) {
        Bounty storage d = _bounty[id];
        if (d.state != State.Open) return 0;
        return reportsOn[d.intent] - d.seen - d.declines;
    }

    /// @notice Starts the withdrawal of the caller's open stake `id`, possible the unstake period from now (R8.6).
    function requestWithdraw(uint256 id) external {
        Bounty storage d = _mine(id);
        uint64 at = _epoch() + settlement.unbondEpochs();
        d.exitAt = at;
        _askedAt[id] = reportsOn[d.intent];
        emit WithdrawRequested(id, at);
    }

    /// @notice Returns the caller's open stake `id` in full, once its requested wait is over and it has answered every
    ///         report counted against it when the withdrawal was asked (the respond window runs on through the wait).
    function withdraw(uint256 id) external nonReentrant returns (uint256 amount) {
        Bounty storage d = _mine(id);
        if (d.exitAt == 0) revert NotRequested();
        if (_epoch() < d.exitAt) revert TooEarly();
        if (_askedAt[id] > d.seen + d.declines) revert Unanswered();
        d.state = State.Withdrawn;
        amount = d.amount;
        _close(d);
        unb.safeTransfer(msg.sender, amount);
        emit Withdrawn(id, msg.sender, amount);
    }

    /// @notice Declines report `rid` on the caller's open stake `id`, and with it every report counted against the stake
    ///         made before it (R8.28): free, one transaction however many, and recorded publicly. `declines` counts the
    ///         reports answered so: the first `declines` counted against the stake.
    function decline(uint256 id, uint256 rid) external {
        Bounty storage d = _mine(id);
        Report storage r = _reports[rid];
        if (r.intent != d.intent || rid < d.firstRid) revert NotReported();
        uint64 k = r.n - d.seen;
        if (k <= d.declines) revert Answered();
        d.declines = k;
        emit Declined(id, rid);
    }

    /// @notice Whether report `rid` is declined on stake `id`: counted against it since it opened, and no later than
    ///         the last report its poster declined.
    function declined(uint256 id, uint256 rid) public view returns (bool) {
        Bounty storage d = _bounty[id];
        Report storage r = _reports[rid];
        return r.intent == d.intent && rid >= d.firstRid && r.n > d.seen && r.n - d.seen <= d.declines;
    }

    function _mine(uint256 id) private view returns (Bounty storage d) {
        d = _bounty[id];
        if (d.poster != msg.sender) revert NotPoster();
        if (d.state != State.Open) revert NotOpen();
    }

    /// @dev Takes an open stake off the books.
    function _close(Bounty storage d) private {
        openOn[d.intent] -= d.amount;
        held -= d.amount;
    }

    // ─────────────────────────────────────────────────────────────── builders

    /// @notice The caller reports its live entry `entryId` against `intent` (R8.4). It posts nothing and is checked by
    ///         nobody: only the poster's own verify releases a stake. A builder has one live report per intent: it may
    ///         report the intent again only once its last report's respond window has passed.
    function report(bytes32 intent, bytes32 entryId) external returns (uint256 rid) {
        (address contributor,,, bool live) = settlement.entry(entryId);
        if (contributor != msg.sender || !live) revert NotBuilder();
        uint64 now_ = _epoch();
        uint64 last = _lastReport[intent][msg.sender];
        if (last != 0 && now_ < last + RESPOND_WINDOW) revert Answered();
        _lastReport[intent][msg.sender] = now_ + 1;
        rid = nextReport++;
        uint64 n = ++reportsOn[intent];
        _reports[rid] = Report(intent, entryId, msg.sender, now_, uint32(n));
        emit Reported(rid, intent, entryId, msg.sender);
    }

    // ─────────────────────────────────────────────────────────────── the release

    /// @notice The poster of stake `id` verifies report `rid` and releases the stake on it (R8.26): `line` is the
    ///         poster's own passed receipt line paying for report `rid`'s entry, from the voucher of its key `agent` for
    ///         `epoch_`, which Settlement has claimed. Only the poster may send it; `releaseFor` takes its signature
    ///         instead. The open stake is paid out (R8.9): on a reopened stake, what remains of it (R8.5).
    function release(uint256 id, uint256 rid, address agent, uint64 epoch_, LeanSettlement.Line calldata line)
        external
        nonReentrant
    {
        if (msg.sender != _bounty[id].poster) revert NotPoster();
        _release(id, rid, agent, epoch_, line);
    }

    /// @notice `release` sent by anyone, with the poster's EIP-712 signature `sig` over `Verify(id, rid, since)`: its
    ///         wallet's own, an EOA's or ERC-1271 for one with code. `since` is the epoch the stake opened (or reopened),
    ///         so a signature never verifies a report again once the stake has reopened.
    function releaseFor(
        uint256 id,
        uint256 rid,
        address agent,
        uint64 epoch_,
        LeanSettlement.Line calldata line,
        bytes calldata sig
    ) external nonReentrant {
        Bounty storage d = _bounty[id];
        if (!SignatureChecker.isValidSignatureNow(d.poster, verifyDigest(id, rid, d.since), sig)) revert NotPoster();
        _release(id, rid, agent, epoch_, line);
    }

    /// @notice The EIP-712 digest a poster signs to verify report `rid` on its stake `id` opened at `since`.
    function verifyDigest(uint256 id, uint256 rid, uint64 since) public view returns (bytes32) {
        return _hashTypedDataV4(keccak256(abi.encode(VERIFY_TYPEHASH, id, rid, since)));
    }

    function _release(uint256 id, uint256 rid, address agent, uint64 epoch_, LeanSettlement.Line calldata line) private {
        Bounty storage d = _bounty[id];
        Report storage r = _reports[rid];
        if (d.state != State.Open) revert NotOpen();
        if (r.intent != d.intent || r.entry != line.entryId) revert NotReported();
        // A reopened stake answers only reports made since it reopened (R8.5); a declined report never releases.
        if (d.builder != address(0) && rid < d.firstRid) revert NotReported();
        if (declined(id, rid)) revert Answered();
        if (!line.passed) revert NotPassed();
        if (epoch_ < d.since) revert TooEarly();
        // Only a claim under a voucher of the poster's (signed by its wallet or a key it granted) spends this key.
        bytes32 key = keccak256(abi.encode(d.poster, agent, epoch_, settlement.lineLeaf(line)));
        if (!settlement.spentLine(key)) revert NotPaid();
        (address builder,, uint256 fee, bool live) = settlement.entry(r.entry);
        if (builder != r.builder || !live) revert NotBuilder();
        // A paid call pays something, and at least the entry's fee: a line for nothing is no use of the route.
        if (line.amount == 0 || line.amount < fee) revert NotPaid();
        bytes32 route = settlement.entryRoute(r.entry);
        // The builder and route that failed under this stake are never paid on it again (R8.5).
        if (_failed[id][keccak256(abi.encode(builder, route))]) revert Failed();
        _payOut(id, rid, d, builder, route);
        d.state = State.Released;
        d.exitAt = 0;
        d.entry = r.entry;
        d.route = route;
        d.builder = builder;
        d.frauds = settlement.stakes().frauds(builder);
    }

    /// @notice The split of a released stake of `x` UNB (R8.9): the builder's net part, the burn, the platform's share,
    ///         and the rest the poster keeps staked on the route. They add to `x`.
    function split(uint256 x)
        public
        view
        returns (uint256 toBuilder, uint256 burned, uint256 toPlatform, uint256 staked)
    {
        uint256 part = x * BUILDER_SHARE_BPS / BPS;
        burned = x * BURN_BPS / BPS;
        toPlatform = x * PLATFORM_BPS / BPS;
        toBuilder = part - burned - toPlatform;
        staked = x - part;
    }

    function _payOut(uint256 id, uint256 rid, Bounty storage d, address builder, bytes32 route) private {
        uint256 x = d.amount;
        _close(d);
        (uint256 toBuilder, uint256 burned, uint256 toPlatform, uint256 staked) = split(x);
        // The builder's part fills its bond first (R8.10), to its base price as it stands now.
        settlement.track(builder);
        (uint256 filled, uint256 base,,,,,) = settlement.bondOf(builder);
        uint256 s = filled + settlement.stakes().delegated(builder);
        uint256 toBond = base > s ? base - s : 0;
        if (toBond > toBuilder) toBond = toBuilder;
        if (toBond != 0) settlement.bounty(builder, toBond, 0, 0);
        uint256 vesting = toBuilder - toBond;
        uint256 gid;
        if (vesting != 0) {
            gid = nextGrant++;
            _grants[gid] = Grant(builder, _epoch(), settlement.stakes().frauds(builder), vesting);
            held += vesting;
        }
        if (toPlatform != 0) unb.safeTransfer(settlement.platform(), toPlatform);
        _burn(burned);
        if (staked != 0) settlement.bounty(d.poster, staked, 0, route);
        d.amount = staked;
        emit Released(id, rid, builder, route, toBond, vesting, gid, burned, toPlatform, staked);
    }

    // ─────────────────────────────────────────────────────────────── a failed route (R8.5)

    /// @notice Why released stake `id`'s route has failed, from the listing and fraud records; `None` when it hasn't or
    ///         the stake isn't released.
    function failureOf(uint256 id) public view returns (Failure) {
        Bounty storage d = _bounty[id];
        if (d.state != State.Released) return Failure.None;
        (address contributor,,, bool live) = settlement.entry(d.entry);
        if (contributor != d.builder) return Failure.Moved;
        if (!live) return Failure.Dark;
        RouteStakes stakes = settlement.stakes();
        if (stakes.takenDown(keccak256(abi.encode(contributor, d.route)))) return Failure.TakenDown;
        if (stakes.frauds(contributor) > d.frauds) return Failure.Convicted;
        return Failure.None;
    }

    /// @notice Reopens released stake `id` because its route failed (`failureOf`). Anyone may. The poster's bounty stake
    ///         still on the failed route comes off it, out of the poster's bond, back here as an open bounty stake on the
    ///         same intent (R8.5): the next route the poster verifies is paid from it as any release, and its respond
    ///         window counts reports from now. What the poster already took off the route with `unstakeFrom` is its own;
    ///         when nothing is left, the stake is closed as withdrawn.
    function reopen(uint256 id) external nonReentrant {
        Failure why = failureOf(id);
        if (why == Failure.None) revert NotFailed();
        Bounty storage d = _bounty[id];
        _failed[id][keccak256(abi.encode(d.builder, d.route))] = true;
        uint256 back = settlement.bounty(d.poster, 0, d.route, 0);
        if (back == 0) {
            d.state = State.Withdrawn;
            d.amount = 0;
        } else {
            _open(d, back);
        }
        emit Reopened(id, why, d.route, back);
    }

    // ─────────────────────────────────────────────────────────────── the respond window (R8.28)

    /// @notice Burns open stake `id` whole when its poster neither verified nor declined report `rid`, counted against
    ///         it (made on its intent since it opened), within `RESPOND_WINDOW` epochs. Anyone may. A requested
    ///         withdrawal doesn't stop it.
    function burnSilent(uint256 id, uint256 rid) external nonReentrant {
        Bounty storage d = _bounty[id];
        Report storage r = _reports[rid];
        if (d.state != State.Open) revert NotOpen();
        if (r.intent != d.intent || rid < d.firstRid) revert NotReported();
        if (declined(id, rid)) revert Answered();
        if (_epoch() <= r.at + RESPOND_WINDOW) revert TooEarly();
        uint256 amount = d.amount;
        d.state = State.Burned;
        _close(d);
        _burn(amount);
        emit Burned(id, rid, amount);
    }

    // ─────────────────────────────────────────────────────────────── vesting (R8.11)

    /// @notice Pays grant `gid` to its builder once it has vested, or burns it when the builder was convicted of a
    ///         fraud proven before it vested. Anyone may: the UNB never goes to the caller.
    function collect(uint256 gid) external nonReentrant returns (uint256 amount) {
        Grant memory g = _grants[gid];
        amount = g.amount;
        if (amount == 0) revert NoGrant();
        uint64 due = g.at + VEST_EPOCHS;
        if (_epoch() < due) revert TooEarly();
        delete _grants[gid];
        held -= amount;
        RouteStakes stakes = settlement.stakes();
        bool burned = stakes.frauds(g.builder) > g.frauds && stakes.fraudEpoch(g.builder, g.frauds + 1) < due;
        if (burned) _burn(amount);
        else unb.safeTransfer(g.builder, amount);
        emit Collected(gid, g.builder, amount, burned);
    }

    function _burn(uint256 amount) private {
        if (amount == 0) return;
        try IBurnable(address(unb)).burn(amount) {}
        catch {
            unb.safeTransfer(BURN, amount);
        }
    }

    // ─────────────────────────────────────────────────────────────── reading

    function bountyOf(uint256 id) external view returns (Bounty memory) {
        return _bounty[id];
    }

    function reportOf(uint256 rid) external view returns (Report memory) {
        return _reports[rid];
    }

    function grantOf(uint256 gid) external view returns (Grant memory) {
        return _grants[gid];
    }
}
