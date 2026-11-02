// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import {LeanSettlement} from "./LeanSettlement.sol";
import {IUnbPool} from "./IUnbPool.sol";
import {UnbVesting} from "./UnbVesting.sol";

/// @title Capability bounties: USDC commitments released by passed paid calls (proposed spec §80, R8.1 to R8.36)
/// @notice Anyone may `commit` USDC to a capability (`RewardsReserve.capabilityId`) until a deadline. Commitments stack
///         per capability in posting order: one open position per committer and capability, topped up by a second
///         commit. Nobody judges a release. The only trigger is a passed paid call on the capability, which the reserve
///         records from Settlement's own record and passes on here (`onCall`, R8.34):
///           (a) the committer's own passed paid call releases its whole position to the builder of the entry that
///               answered it (R8.30(a), R8.31);
///           (b) every other payer's passed paid call is counted volume: its price, times `sponsoredWeightBps` when the
///               reserve sponsored it (R8.30(b)). Positions consume counted volume in posting order: the oldest open
///               position takes it until it has `multipleBps / BPS` (2.5) times its amount, and is then released; only
///               volume beyond that counts toward the next (R8.30, §80.1). A position released this way is split
///               between the builders of the entries that answered its counted volume, pro rata (R8.31): each claims
///               its share with `claimShare`.
///         A builder's released USDC buys UNB through Settlement's pool (`convert`), split 90% to the builder (vesting
///         `VEST_EPOCHS`, clawed back by a conviction while it vests), 5% burned and 5% to the platform (R8.8, R8.9). A
///         position not released by its deadline is refunded to its committer in full (`refund`, R8.6), by anyone.
///
///         The bound this buys (R8.36(c)), with Settlement's split and the reserve's 20% + 10%: on a domain the
///         attacker doesn't own, releasing another committer's `C` takes 2.5`C` of counted volume, which costs at least
///         `C` (an unsponsored dollar loses 40 cents and counts a dollar; a sponsored one loses 10 cents and counts a
///         quarter). It does NOT hold on a domain the attacker owns (spec §80.2 item 4, OPEN for the owner): there an
///         unsponsored dollar loses only 10 cents, so `C` is released for 0.25`C`. The candidate fix, deducting
///         volume-released commitments from the site's escrow claim, is not built.
/// @dev UNAUDITED. No owner and no admin: escrowed USDC leaves only as a release to builders or a refund to its
///      committer. All parameters are PROPOSED, fixed at construction by the reserve, which makes this contract.
///      Choices where §80 is silent: counted volume taken by a position that then passes its deadline unreleased is not
///      carried to the next (it refunds in full; the volume is spent); a top-up counts calls from its epoch on; one call
///      draws on at most `MAX_STEPS` positions.
contract Bounties is UnbVesting, ReentrancyGuard {
    using SafeERC20 for IERC20;

    uint256 private constant BPS = 10_000;
    /// @notice The builder's, the burn's and the platform's shares of the UNB a release buys (90 / 5 / 5).
    uint256 public constant BUILDER_BPS = 9_000;
    uint256 public constant BURN_BPS = 500;
    /// @notice The most positions one call's counted volume reaches; volume past them counts for nothing.
    uint256 public constant MAX_STEPS = 16;
    /// @notice As Settlement's swaps: at most 1% price impact, and at most 0.5% of the pool's USDC per swap.
    uint256 private constant MAX_IMPACT_BPS = 100;
    uint256 private constant IMPACT_PROBE = 100;
    uint256 private constant SWAP_SHARE_BPS = 50;

    enum State {
        None,
        Open,
        Refunded,
        ReleasedOwn, // (a): all of it to one builder
        ReleasedVolume // (b): split by `countedBy`, claimed with `claimShare`
    }

    struct Position {
        address committer;
        uint64 deadline; // unix seconds; released only through it, refundable after
        uint64 since; // the epoch it was opened or last topped up; calls before it don't count
        State state;
        bytes32 capId;
        uint256 amount;
        uint256 counted; // counted volume it has taken, at most `neededFor(amount)`
        uint256 paid; // USDC moved out of it: shares claimed, or the whole of a refund or an own release
    }

    /// @notice The reserve, the only caller of `onCall`.
    address public immutable reserve;
    uint256 public immutable multipleBps;
    uint256 public immutable sponsoredWeightBps;
    uint256 public immutable minCommit;
    uint64 public immutable maxDuration;

    mapping(uint256 => Position) private _positions;
    uint256 public nextId = 1;
    /// @notice The position a committer has open on a capability, if any.
    mapping(bytes32 => mapping(address => uint256)) public positionOf;
    mapping(bytes32 => uint256[]) private _queue;
    mapping(bytes32 => uint256) private _head;
    /// @notice Counted volume each builder answered for a position (R8.31).
    mapping(uint256 => mapping(address => uint256)) public countedBy;
    /// @notice USDC released to a builder and not yet converted to UNB.
    mapping(address => uint256) public releasedTo;
    /// @notice USDC this contract holds for others: every position's amount less what it paid out, and every builder's
    ///         unconverted release.
    uint256 public liability;

    event Committed(uint256 indexed id, bytes32 indexed capId, address indexed committer, uint256 amount, uint64 deadline);
    /// @notice `builder` answered `volume` of position `id`'s counted volume.
    event Counted(uint256 indexed id, address indexed builder, uint256 volume, uint256 counted);
    /// @notice Position `id` was released: to `builder` alone when `own` (rule a), else split by its counted volume.
    event Released(uint256 indexed id, address indexed builder, uint256 amount, bool own);
    event ShareClaimed(uint256 indexed id, address indexed builder, uint256 amount);
    event Refunded(uint256 indexed id, address indexed committer, uint256 amount);
    event Converted(address indexed builder, uint256 usdcIn, uint256 unbOut, uint256 toBuilder, uint256 burned, uint256 toPlatform);

    error NotReserve();
    error BadAmount();
    error BadDeadline();
    error NotOpen();
    error TooEarly();
    error NothingReleased();
    error NoPool();
    error NoLiquidity();
    error PriceImpact();
    error PoolFailed();

    constructor(
        LeanSettlement settlement_,
        address reserve_,
        uint256 multipleBps_,
        uint256 sponsoredWeightBps_,
        uint256 minCommit_,
        uint64 maxDuration_
    ) UnbVesting(settlement_) {
        if (multipleBps_ == 0 || sponsoredWeightBps_ > BPS || minCommit_ == 0) revert BadAmount();
        reserve = reserve_;
        multipleBps = multipleBps_;
        sponsoredWeightBps = sponsoredWeightBps_;
        minCommit = minCommit_;
        maxDuration = maxDuration_;
    }

    function _usdc() private view returns (IERC20) {
        return settlement.usdc();
    }

    // ─────────────────────────────────────────────────────────────── commitments

    /// @notice The counted volume that releases a position of `amount`: `multipleBps / BPS` times it, rounded up.
    function neededFor(uint256 amount) public view returns (uint256) {
        return (amount * multipleBps + BPS - 1) / BPS;
    }

    /// @notice Escrows `amount` USDC for `capId` until `deadline`. A committer with a position open on the capability
    ///         tops it up: its deadline becomes the later of the two, and calls count for it from this epoch on.
    function commit(bytes32 capId, uint256 amount, uint64 deadline) external nonReentrant returns (uint256 id) {
        if (amount < minCommit) revert BadAmount();
        if (deadline <= block.timestamp || deadline > block.timestamp + maxDuration) revert BadDeadline();
        _usdc().safeTransferFrom(msg.sender, address(this), amount);
        uint64 e = settlement.epoch();
        id = positionOf[capId][msg.sender];
        Position storage p = _positions[id];
        if (id != 0 && p.state == State.Open && block.timestamp <= p.deadline) {
            p.amount += amount;
            if (deadline > p.deadline) p.deadline = deadline;
            p.since = e;
        } else {
            id = nextId++;
            _positions[id] = Position(msg.sender, deadline, e, State.Open, capId, amount, 0, 0);
            positionOf[capId][msg.sender] = id;
            _queue[capId].push(id);
        }
        liability += amount;
        emit Committed(id, capId, msg.sender, amount, _positions[id].deadline);
    }

    /// @notice Refunds an unreleased position past its deadline to its committer, in full (R8.6). Anyone may.
    function refund(uint256 id) external nonReentrant returns (uint256 amount) {
        Position storage p = _positions[id];
        if (p.state != State.Open) revert NotOpen();
        if (block.timestamp <= p.deadline) revert TooEarly();
        p.state = State.Refunded;
        amount = p.amount;
        p.paid = amount;
        liability -= amount;
        _usdc().safeTransfer(p.committer, amount);
        emit Refunded(id, p.committer, amount);
    }

    /// @notice Credits `builder` its pro-rata share of a position released by counted volume (R8.31). Anyone may.
    function claimShare(uint256 id, address builder) external returns (uint256 share) {
        Position storage p = _positions[id];
        if (p.state != State.ReleasedVolume) revert NotOpen();
        uint256 v = countedBy[id][builder];
        if (v == 0) revert NothingReleased();
        countedBy[id][builder] = 0;
        share = p.amount * v / p.counted;
        p.paid += share;
        releasedTo[builder] += share;
        emit ShareClaimed(id, builder, share);
    }

    function positionOfId(uint256 id) external view returns (Position memory) {
        return _positions[id];
    }

    /// @notice USDC committed and still open on `capId`: positions open and not past their deadline. The board clients
    ///         sort by (R8.35).
    function openOn(bytes32 capId) external view returns (uint256 total) {
        uint256[] storage q = _queue[capId];
        for (uint256 i = _head[capId]; i < q.length; ++i) {
            Position storage p = _positions[q[i]];
            if (p.state == State.Open && block.timestamp <= p.deadline) total += p.amount;
        }
    }

    // ─────────────────────────────────────────────────────────────── the trigger

    /// @notice A passed paid call of `amount` on `capId`, by `payer`, answered by `builder`'s entry, in voucher epoch
    ///         `epoch_`; `sponsored` when the reserve paid on it. Only the reserve, which checked it against
    ///         Settlement's record.
    function onCall(bytes32 capId, address payer, address builder, uint256 amount, uint64 epoch_, bool sponsored)
        external
    {
        if (msg.sender != reserve) revert NotReserve();
        // (a) the committer's own call releases its whole position to the builder that answered it.
        uint256 own = positionOf[capId][payer];
        if (own != 0) {
            Position storage p = _positions[own];
            if (p.state == State.Open && block.timestamp <= p.deadline && epoch_ >= p.since) {
                p.state = State.ReleasedOwn;
                p.paid = p.amount;
                releasedTo[builder] += p.amount;
                emit Released(own, builder, p.amount, true);
            }
        }
        // (b) counted volume, consumed by the open positions in posting order.
        uint256 w = sponsored ? amount * sponsoredWeightBps / BPS : amount;
        uint256[] storage q = _queue[capId];
        uint256 h = _head[capId];
        for (uint256 steps; w != 0 && h < q.length && steps < MAX_STEPS; ++steps) {
            uint256 id = q[h];
            Position storage p = _positions[id];
            if (p.state != State.Open || block.timestamp > p.deadline) {
                ++h; // released, refunded or refundable: off the queue
                continue;
            }
            if (p.since > epoch_ || p.committer == payer) break;
            uint256 room = neededFor(p.amount) - p.counted;
            uint256 take = w < room ? w : room;
            p.counted += take;
            countedBy[id][builder] += take;
            w -= take;
            emit Counted(id, builder, take, p.counted);
            if (take == room) {
                p.state = State.ReleasedVolume;
                ++h;
                emit Released(id, address(0), p.amount, false);
            }
        }
        _head[capId] = h;
    }

    // ─────────────────────────────────────────────────────────────── conversion

    /// @notice Buys UNB through Settlement's pool with the caller's released USDC, as much as one swap may (0.5% of the
    ///         pool's USDC, at most 1% price impact), and splits it: 90% vests to the caller, 5% is burned, 5% goes to
    ///         the platform. Only the builder, so nobody else picks the moment of its swap. A swap that can't be made
    ///         reverts and the release waits.
    function convert() external nonReentrant returns (uint256 usdcIn, uint256 unbOut) {
        address builder = msg.sender;
        uint256 owed = releasedTo[builder];
        if (owed == 0) revert NothingReleased();
        IUnbPool p = settlement.pool();
        if (address(p) == address(0)) revert NoPool();
        usdcIn = owed;
        uint256 most = p.reserveUsdc() * SWAP_SHARE_BPS / BPS;
        if (most < usdcIn) usdcIn = most;
        unbOut = usdcIn == 0 ? 0 : p.quoteUnbOut(usdcIn);
        if (unbOut == 0) revert NoLiquidity();
        uint256 sliver = usdcIn / IMPACT_PROBE;
        if (sliver == 0) sliver = 1;
        if (unbOut * sliver * BPS < p.quoteUnbOut(sliver) * usdcIn * (BPS - MAX_IMPACT_BPS)) revert PriceImpact();
        IERC20 usdc = _usdc();
        IERC20 unb = _unb();
        releasedTo[builder] = owed - usdcIn;
        liability -= usdcIn;
        uint256 usdcBefore = usdc.balanceOf(address(this));
        uint256 unbBefore = unb.balanceOf(address(this));
        usdc.forceApprove(address(p), usdcIn);
        p.swapUsdcForUnb(usdcIn, unbOut, address(this));
        usdc.forceApprove(address(p), 0);
        uint256 got = unb.balanceOf(address(this)) - unbBefore;
        if (usdc.balanceOf(address(this)) + usdcIn != usdcBefore || got < unbOut) revert PoolFailed();
        unbOut = got;
        uint256 toBuilder = got * BUILDER_BPS / BPS;
        uint256 burned = got * BURN_BPS / BPS;
        uint256 toPlatform = got - toBuilder - burned;
        _vest(builder, toBuilder);
        _burnUnb(burned);
        if (toPlatform != 0) unb.safeTransfer(settlement.platform(), toPlatform);
        emit Converted(builder, usdcIn, got, toBuilder, burned, toPlatform);
    }
}
