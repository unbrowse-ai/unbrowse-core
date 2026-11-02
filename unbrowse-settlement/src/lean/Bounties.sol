// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import {LeanSettlement} from "./LeanSettlement.sol";
import {RouteStakes} from "./RouteStakes.sol";
import {IBurnableUnb} from "./UnbVesting.sol";

/// @title Capability bounties in UNB, paid on the poster's own passed call (spec §80, owner's settings of 2 Nov 2026)
/// @notice Anyone may `commit` UNB to a capability (`RewardsReserve.capabilityId`), in multiples of `UNIT` (1,000 UNB).
///         Bounties never expire. Each poster holds one position per capability, topped up by a second commit;
///         positions from several posters stack and each is released or withdrawn on its own.
///
///         Nobody judges a release. The one trigger is the poster's own passed paid call on the capability (R8.30(a)),
///         which the reserve records from Settlement's own record and passes on here (`onCall`, R8.34): the position is
///         released to the entry that answered that call. The first builder whose route passes for the poster gets
///         it; a copy of that route listed later is credited to the earliest lister by `Listings` (R2.18), so it takes
///         nothing.
///
///         A release is held `VEST_EPOCHS` epochs, as a claim vests (R8.11). If in that time the builder fails, the
///         position opens again to the next builder (`reopen`, anyone may): its entry goes dark (delisted, or its
///         contributor left), it moves to an earlier lister (the release went to a copy), a leak proof takes the route
///         down for its contributor, or a fraud proof convicts the contributor. Otherwise anyone may `collect` it: 90%
///         to the builder, 5% to the platform, the rest (at least 5%) burned (R8.9).
///
///         A poster may withdraw its own open position (`requestWithdraw`, then `withdraw` `WITHDRAW_WAIT` epochs
///         later). The wait outlasts the reserve's record window, so a passed call the poster made up to the epoch it
///         asked can still be recorded and release the position first: the poster can't use the route and take its
///         bounty back. A released position can't be withdrawn.
/// @dev UNAUDITED. No owner and no admin: escrowed UNB leaves only to a builder, the platform and the burn on
///      `collect`, or back to its poster on `withdraw`. Settings the owner fixed (2 Nov 2026): UNB only, multiples of
///      1,000 UNB, 90 / 5 / 5, no deadline, withdrawable, the next builder on the first's failure. §80's volume
///      release (R8.30(b), R8.31's pro-rata split) is not built: it compares USDC volume with a commitment, which in
///      UNB needs a USDC-to-UNB rate R0.6 and R10.17 forbid, and its split contradicts "first builder first". Without
///      it the own-site hole of §80.2 item 4 does not arise. Reopening on fraud replaces R8.11's burn of a convicted
///      builder's bounty UNB.
contract Bounties is ReentrancyGuard {
    using SafeERC20 for IERC20;

    uint256 private constant BPS = 10_000;
    /// @notice A bounty is a whole number of these (`bounty.minimum`, owner: "in 1000s"). UNB has 18 decimals.
    uint256 public constant UNIT = 1_000e18;
    /// @notice The builder's and the platform's shares of a release (90 / 5); the burn takes the rest (R8.9).
    uint256 public constant BUILDER_BPS = 9_000;
    uint256 public constant PLATFORM_BPS = 500;
    /// @notice A release is held this long before it can be collected, as Settlement's claims vest
    ///         (`LeanSettlement.VEST_EPOCHS`).
    uint64 public constant VEST_EPOCHS = 14;
    /// @notice Epochs from a withdrawal request to the withdrawal: the reserve's record window (`REPORT_WINDOW`, 2)
    ///         plus one, so every call from the request's epoch or earlier can be recorded first.
    uint64 public constant WITHDRAW_WAIT = 3;
    address private constant BURN = 0x000000000000000000000000000000000000dEaD;

    enum State {
        None,
        Open,
        Released, // held for `VEST_EPOCHS` to its builder; `reopen` or `collect`
        Paid,
        Withdrawn,
        Merged // folded into its poster's reopened position on the capability; holds nothing
    }

    enum Failure {
        None,
        Dark, // the entry is delisted or its contributor left
        Moved, // the entry now belongs to an earlier lister: the release went to a copy
        TakenDown, // a leak proof took the route down for its contributor
        Convicted // a fraud proof convicted the contributor after the release
    }

    struct Position {
        address poster;
        State state;
        uint64 since; // the epoch it was opened; the poster's calls before it don't release it
        uint64 exitAt; // the epoch a requested withdrawal may be made from; zero: none requested
        uint64 releasedAt; // the epoch it was released in
        uint32 frauds; // the builder's convictions when released
        address builder;
        bytes32 capId;
        bytes32 entryId; // the entry that answered the releasing call
        uint256 amount;
    }

    /// @notice The reserve, the only caller of `onCall`.
    address public immutable reserve;
    LeanSettlement public immutable settlement;

    mapping(uint256 => Position) private _positions;
    uint256 public nextId = 1;
    /// @notice A poster's latest position on a capability.
    mapping(bytes32 => mapping(address => uint256)) public positionOf;
    /// @notice UNB committed and open on each capability: the board clients sort by (R8.35).
    mapping(bytes32 => uint256) public openOn;
    /// @notice UNB this contract holds for others: every open or released position's amount.
    uint256 public held;

    event Committed(uint256 indexed id, bytes32 indexed capId, address indexed poster, uint256 amount, uint256 total);
    event WithdrawRequested(uint256 indexed id, uint64 exitAt);
    event Withdrawn(uint256 indexed id, address indexed poster, uint256 amount);
    /// @notice Position `id` was released by its poster's passed call, answered by `entryId` of `builder`.
    event Released(uint256 indexed id, bytes32 indexed entryId, address indexed builder, uint256 amount);
    /// @notice Position `id`'s builder failed (`why`); it is open again.
    event Reopened(uint256 indexed id, address indexed builder, Failure why);
    /// @notice The poster's newer open position `from` was folded into its reopened position `into`.
    event Merged(uint256 indexed from, uint256 indexed into, uint256 amount);
    event Collected(uint256 indexed id, address indexed builder, uint256 toBuilder, uint256 burned, uint256 toPlatform);

    error NotReserve();
    error BadAmount();
    error NotOpen();
    error NotPoster();
    error NotRequested();
    error TooEarly();
    error NotReleased();
    error NotFailed();
    error Failed();

    constructor(LeanSettlement settlement_, address reserve_) {
        settlement = settlement_;
        reserve = reserve_;
    }

    function _unb() private view returns (IERC20) {
        return settlement.unb();
    }

    // ─────────────────────────────────────────────────────────────── posters

    /// @notice Escrows `amount` UNB, a whole number of `UNIT`s, for `capId`. A poster with a position open on the
    ///         capability tops it up, which also cancels a withdrawal it asked for.
    function commit(bytes32 capId, uint256 amount) external nonReentrant returns (uint256 id) {
        if (amount == 0 || amount % UNIT != 0) revert BadAmount();
        _unb().safeTransferFrom(msg.sender, address(this), amount);
        id = positionOf[capId][msg.sender];
        Position storage p = _positions[id];
        if (id != 0 && p.state == State.Open) {
            p.amount += amount;
            p.exitAt = 0;
        } else {
            id = nextId++;
            p = _positions[id];
            p.poster = msg.sender;
            p.state = State.Open;
            p.since = settlement.epoch();
            p.capId = capId;
            p.amount = amount;
            positionOf[capId][msg.sender] = id;
        }
        openOn[capId] += amount;
        held += amount;
        emit Committed(id, capId, msg.sender, amount, p.amount);
    }

    /// @notice Starts the caller's withdrawal of its open position `id`, possible `WITHDRAW_WAIT` epochs from now. A
    ///         passed call of the poster's recorded meanwhile still releases it.
    function requestWithdraw(uint256 id) external {
        Position storage p = _positions[id];
        if (p.poster != msg.sender) revert NotPoster();
        if (p.state != State.Open) revert NotOpen();
        uint64 at = settlement.epoch() + WITHDRAW_WAIT;
        p.exitAt = at;
        emit WithdrawRequested(id, at);
    }

    /// @notice Returns the caller's open position `id` to it in full, once its requested wait is over.
    function withdraw(uint256 id) external nonReentrant returns (uint256 amount) {
        Position storage p = _positions[id];
        if (p.poster != msg.sender) revert NotPoster();
        if (p.state != State.Open) revert NotOpen();
        if (p.exitAt == 0) revert NotRequested();
        if (settlement.epoch() < p.exitAt) revert TooEarly();
        p.state = State.Withdrawn;
        amount = p.amount;
        openOn[p.capId] -= amount;
        held -= amount;
        _unb().safeTransfer(msg.sender, amount);
        emit Withdrawn(id, msg.sender, amount);
    }

    function positionOfId(uint256 id) external view returns (Position memory) {
        return _positions[id];
    }

    // ─────────────────────────────────────────────────────────────── the trigger

    /// @notice A passed paid call on `capId` by `payer`, answered by entry `entryId` of `builder`, in voucher epoch
    ///         `epoch_`. Only the reserve, which checked it against Settlement's record. Releases the payer's own open
    ///         position on the capability, if it was opened by `epoch_`. Never reverts on the call's facts, so it
    ///         can't block the reserve's sponsorship of it.
    function onCall(bytes32 capId, address payer, bytes32 entryId, address builder, uint64 epoch_) external {
        if (msg.sender != reserve) revert NotReserve();
        uint256 id = positionOf[capId][payer];
        if (id == 0) return;
        Position storage p = _positions[id];
        if (p.state != State.Open || epoch_ < p.since) return;
        p.state = State.Released;
        p.exitAt = 0;
        p.releasedAt = settlement.epoch();
        p.frauds = settlement.stakes().frauds(builder);
        p.builder = builder;
        p.entryId = entryId;
        openOn[capId] -= p.amount;
        emit Released(id, entryId, builder, p.amount);
    }

    // ─────────────────────────────────────────────────────────────── builders

    /// @notice Why released position `id`'s builder has failed, read from the existing listing and fraud records;
    ///         `None` when it hasn't, or the position isn't released.
    function failureOf(uint256 id) public view returns (Failure) {
        Position storage p = _positions[id];
        if (p.state != State.Released) return Failure.None;
        (address contributor,,, bool live) = settlement.entry(p.entryId);
        if (contributor != p.builder) return Failure.Moved;
        if (!live) return Failure.Dark;
        RouteStakes stakes = settlement.stakes();
        bytes32 key = stakes.takedownKey(contributor, settlement.entryRoute(p.entryId));
        if (stakes.takenDown(key)) return Failure.TakenDown;
        if (stakes.frauds(contributor) > p.frauds) return Failure.Convicted;
        return Failure.None;
    }

    /// @notice Opens released position `id` again because its builder failed (`failureOf`): the next builder whose
    ///         route passes for the poster is paid instead, or the poster may withdraw. Anyone may. A poster keeps one
    ///         open position per capability, so one it opened meanwhile is folded into this one, and a withdrawal it
    ///         had asked of that one must be asked again.
    function reopen(uint256 id) external {
        Failure why = failureOf(id);
        if (why == Failure.None) revert NotFailed();
        Position storage p = _positions[id];
        address was = p.builder;
        p.state = State.Open;
        p.builder = address(0);
        p.entryId = 0;
        openOn[p.capId] += p.amount;
        uint256 cur = positionOf[p.capId][p.poster];
        if (cur != id) {
            Position storage q = _positions[cur];
            if (q.state == State.Open) {
                uint256 moved = q.amount;
                q.amount = 0;
                q.state = State.Merged;
                q.exitAt = 0;
                p.amount += moved;
                emit Merged(cur, id, moved);
            }
            positionOf[p.capId][p.poster] = id;
        }
        emit Reopened(id, was, why);
    }

    /// @notice The split of a release of `amount` (R8.9): builder ⌊90%⌋, platform ⌊5%⌋, the burn the rest.
    function split(uint256 amount) public pure returns (uint256 toBuilder, uint256 toPlatform, uint256 burned) {
        toBuilder = amount * BUILDER_BPS / BPS;
        toPlatform = amount * PLATFORM_BPS / BPS;
        burned = amount - toBuilder - toPlatform;
    }

    /// @notice Pays released position `id` out once it has been held `VEST_EPOCHS` epochs and its builder hasn't
    ///         failed. Anyone may: the UNB goes where the split says, never to the caller.
    function collect(uint256 id) external nonReentrant {
        Position storage p = _positions[id];
        if (p.state != State.Released) revert NotReleased();
        if (settlement.epoch() < p.releasedAt + VEST_EPOCHS) revert TooEarly();
        if (failureOf(id) != Failure.None) revert Failed();
        p.state = State.Paid;
        uint256 amount = p.amount;
        held -= amount;
        (uint256 toBuilder, uint256 toPlatform, uint256 burned) = split(amount);
        IERC20 unb = _unb();
        unb.safeTransfer(p.builder, toBuilder);
        if (toPlatform != 0) unb.safeTransfer(settlement.platform(), toPlatform);
        if (burned != 0) {
            try IBurnableUnb(address(unb)).burn(burned) {}
            catch {
                unb.safeTransfer(BURN, burned);
            }
        }
        emit Collected(id, p.builder, toBuilder, burned, toPlatform);
    }
}
