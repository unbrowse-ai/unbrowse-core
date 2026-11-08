// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {RoutePool} from "./RoutePool.sol";
import {LeanSettlement} from "./LeanSettlement.sol";
import {Checks} from "./Checks.sol";
import {IERC20Metadata} from "@openzeppelin/contracts/token/ERC20/extensions/IERC20Metadata.sol";

/// @title Stake on routes and each route's pool (R6.24 to R6.27, spec §71, §91; docs/STAKE-ROUTES.md)
/// @notice Every rule here moves money, so every rule here is in the contract.
///
///         - **Stake.** A wallet stakes UNB on any route, entry or not (`stakeOn`): its own UNB Settlement holds first,
///           then UNB it sends (a top-up, R6.23). Settlement stakes a builder's part of a released bounty on the
///           bounty's route (`stakeFor`, R8.10) and a poster's rest there (`bounty`, R8.27). There is no bond to fill:
///           stake is what wallets buy and what bounties pay (Lewis, 8 November 2026). A wallet takes stake off
///           (`unstakeFrom`): it stops earning at once and cools for `claims.unbond` epochs (one), then leaves at its
///           `release`. There is no delegation (spec §89).
///         - **Checks (R6.27, R6.29, spec §91).** Stake counts on a route once the wallet has checked it: its entry
///           served a claimed passed line there paid by another identity, or it paid for one of another identity's entry
///           at the price in that entry's signed listing (`Checks`). It counts from the next epoch's close and keeps
///           counting until taken off: no timer, no refresh.
///         - **The early weight (R6.38, docs/STAKE-ROUTES.md rule 4).** Stake weighs more the less the route had been
///           paid for when its weight is fixed: at the wallet's first check for stake staked before it, when added for
///           stake added after it, and when staked for bounty stake (`RoutePool`).
///         - **The pool (rule 1, rule 6).** A route's pool is the whole contributor share of its lines, paid to the weight
///           counted there; while none counts, it is held for the route's bounty (`idleOf`, `takeIdle`).
///
///         There is no fraud proof, no forfeit, no mark and no takedown (Lewis, 8 November 2026): a staker's only risk
///         is the route's demand.
///
/// @dev   Deployed just before Settlement, with the address Settlement will have and its epoch length; Settlement's
///         constructor refuses one that names another. Settlement holds the wallets' UNB and the USDC; this contract
///         holds the books. Settlement is the only caller of `line`, `collect`, `stakeFor`, `bounty` and `takeIdle`, and
///         the `Checks` this contract makes the only caller of `checkFor`. There is no owner and no admin (R10.3).
contract RouteStakes {
    using RoutePool for RoutePool.Book;

    LeanSettlement public immutable settlement;
    /// @notice Settlement's epoch length: stake counts from the close of the epoch it was added in.
    uint64 public immutable epochLength;

    /// @notice Where payers check routes at the listed price (R6.29), made by this contract's constructor.
    Checks public immutable checks;

    RoutePool.Book private _book;

    /// @notice Stake whose weight is fixed before any paid use of its route weighs this many basis points per UNB
    ///         (R6.38, spec §93, `route_pool.early_multiplier` = 12): a deployment's value; changing it is a new
    ///         deployment.
    uint256 public constant EARLY_MULTIPLIER_BPS = 120_000;
    /// @notice The early weight's fade halves every this many USDC of the route's paid use (R6.38,
    ///         `route_pool.early_halflife`).
    uint256 public constant EARLY_HALFLIFE_USDC = 693;
    /// @dev `EARLY_HALFLIFE_USDC` in the smallest unit of Settlement's USDC, read from its decimals at first use:
    ///      Settlement is deployed after the route stakes, so the constructor can't ask it.
    uint256 private _halflife;

    event Staked(address indexed wallet, bytes32 indexed route, int256 delta, uint256 staked, uint256 assigned);
    /// @notice A route's counted weight and weight still warming after every stake, unstake, release or bounty move on
    ///         it (R8.40): clients read a fall in a route's stake from this one event, never by summing wallets.
    event RouteStake(bytes32 indexed route, uint256 counted, uint256 warming);
    /// @notice A claimed line's pool part `amount`, its whole contributor share, went to `route`'s pool (rule 1).
    event Pooled(bytes32 indexed route, uint256 amount);
    /// @notice `wallet` checked `route` through `entry` from payer wallet `payer` (§73.5 item 5).
    event Checked(address indexed wallet, bytes32 indexed route, bytes32 entry, address payer);

    error NotSettlement();
    error ZeroAmount();
    error NotChecks();

    /// @notice Bounty stake on a route (R8.27), per route and wallet, as Settlement's bounties assigned it, less what the
    ///         wallet took off the route since: what a failed route's bounty takes back (R8.5).
    mapping(bytes32 => mapping(address => uint256)) internal bountyOn;

    constructor(LeanSettlement settlement_, uint64 epochLength_) {
        settlement = settlement_;
        epochLength = epochLength_;
        checks = new Checks(this);
    }

    modifier onlySettlement() {
        if (msg.sender != address(settlement)) revert NotSettlement();
        _;
    }

    /// @notice Settlement's epoch, read from the same clock.
    function epoch() public view returns (uint64) {
        return uint64(block.timestamp / epochLength);
    }

    // ─────────────────────────────────────────────────────────────── the wallet's stake (R6.24)

    /// @notice Stakes `amount` UNB of the caller's on `route`, any route (R6.24): its own UNB Settlement holds first;
    ///         what that doesn't cover is a top-up, sent by the caller now (R6.23), which must have let Settlement take
    ///         it. It counts from this epoch's close while the caller's checks keep it counting (R6.27): a wallet
    ///         stakes, then checks. Its weight is fixed at the caller's first check on the route, or now if it has
    ///         checked it already (rule 4).
    function stakeOn(bytes32 route, uint256 amount) external {
        if (amount == 0) revert ZeroAmount();
        uint256 held = settlement.unbOf(msg.sender);
        uint256 over = _book.stake(route, msg.sender, amount, _early(route, amount), false, held, epoch());
        if (over != 0) settlement.topUp(msg.sender, over);
        _staked(msg.sender, route, int256(amount));
    }

    /// @dev The multiplier's half-life in USDC's units, read once.
    function _h() private returns (uint256 h) {
        h = _halflife;
        if (h == 0) _halflife = h = earlyHalflife();
    }

    /// @dev The weight of `amount` UNB staked on `route` now (R6.38): `a · earlyMult(paid) / B`.
    function _early(bytes32 route, uint256 amount) private returns (uint256) {
        (, uint256 paid) = _book.weightOf(route, address(0));
        return RoutePool.earnedWeight(amount, paid, EARLY_MULTIPLIER_BPS, _h());
    }

    /// @notice Only Settlement: stakes `amount` UNB of `who`'s own, which Settlement has just taken in, on `route`: a
    ///         builder's part of a released bounty, on the bounty's route (R8.10). It weighs the route's early weight
    ///         now, checked or not (rule 4: a builder may never have paid for the route).
    function stakeFor(address who, bytes32 route, uint256 amount) external onlySettlement {
        _stakeWeighedNow(who, route, amount);
    }

    /// @dev Stakes `amount` of `who`'s UNB, which Settlement already holds, on `route` at the route's early weight now,
    ///      checked or not: bounty stake, whose owner may never have paid for the route (rule 4).
    function _stakeWeighedNow(address who, bytes32 route, uint256 amount) private {
        _book.stake(route, who, amount, _early(route, amount), true, type(uint256).max, epoch());
        _staked(who, route, int256(amount));
    }

    /// @notice Takes `amount` of the caller's stake off `route` at once: it stops counting now, the warm part first, and
    ///         cools for `claims.unbond` epochs before it is free (R6.24). What it earned until now stays to collect.
    function unstakeFrom(bytes32 route, uint256 amount) external {
        if (amount == 0) revert ZeroAmount();
        // Stake taken off a route leaves its bounty part first, so stake staked later can't shelter under it.
        uint256 d = bountyOn[route][msg.sender];
        bountyOn[route][msg.sender] = d > amount ? d - amount : 0;
        uint64 now_ = epoch();
        _book.unstake(route, msg.sender, amount, now_, now_ + settlement.unbondEpochs());
        _staked(msg.sender, route, -int256(amount));
    }

    /// @notice A poster's bounty stake (R8.27, R8.5), only through Settlement for its bounties. With `from` zero: stakes
    ///         `amount` of `who`'s own UNB, which the bounty has just paid in, on `to`, at the route's early weight now
    ///         (rule 4). Otherwise `from` failed: `who`'s bounty stake still on it comes off at once, uncooled, back to
    ///         the bounty (`amount` and `to` are ignored). Returns the stake put on `to`, or taken off `from`.
    function bounty(address who, bytes32 from, bytes32 to, uint256 amount)
        external
        onlySettlement
        returns (uint256)
    {
        uint64 now_ = epoch();
        if (from != 0) {
            (uint256 staked,,) = _book.stakeOf(from, who, now_);
            uint256 d = bountyOn[from][who];
            amount = d < staked ? d : staked;
            if (amount == 0) return 0;
            bountyOn[from][who] = d - amount;
            _book.unstake(from, who, amount, now_, 0);
            _staked(who, from, -int256(amount));
            return amount;
        }
        bountyOn[to][who] += amount;
        _stakeWeighedNow(who, to, amount);
        return amount;
    }

    /// @notice Frees the caller's stake taken off `route` that has finished cooling: its UNB free in Settlement to
    ///         withdraw (`withdrawUnb`) or stake again.
    function release(bytes32 route) external {
        _book.release(route, msg.sender, epoch());
        _staked(msg.sender, route, 0);
    }

    function _staked(address who, bytes32 route, int256 delta) private {
        uint64 now_ = epoch();
        (uint256 staked,,) = _book.stakeOf(route, who, now_);
        emit Staked(who, route, delta, staked, _book.assigned[who]);
        (uint256 counted, uint256 warming,,) = _book.routeOf(route, now_);
        emit RouteStake(route, counted, warming);
    }

    // ─────────────────────────────────────────────────────────────── Settlement's and the checks' calls

    /// @notice A claimed line on `route`, served by an entry of `contributor`'s and paid for by `payer`: its pool part
    ///         `p`, the line's whole contributor share, goes to the route's pool, held for the route's bounty while no
    ///         stake counts there (rule 1, rule 6). It checks the route for the contributor when another identity paid.
    ///         It is the payer's check only through `checkFor` (R6.29). `used` is the line's price when it counts
    ///         (R4.33), else zero: the route's paid use, which fades the early weight (R6.38).
    function line(bytes32 route, uint256 p, address contributor, address payer, bytes32 entry, uint256 used)
        external
        onlySettlement
    {
        if (_book.line(route, p, contributor, payer, entry, used, EARLY_MULTIPLIER_BPS, _h(), epoch()) != 0) {
            emit Pooled(route, p);
        }
    }

    /// @notice A check of `route` through `entry` for `staker` from payer wallet `payer`, claimed and judged by a claim
    ///         that carried the entry's signed listing (`Checks.check`, `Checks.showChecks`).
    function checkFor(bytes32 route, address staker, bytes32 entry, address payer) external {
        if (msg.sender != address(checks)) revert NotChecks();
        _book.check(route, staker, entry, EARLY_MULTIPLIER_BPS, _h(), epoch());
        emit Checked(staker, route, entry, payer);
    }

    /// @notice What Settlement pays `who` for its earnings on `route`.
    function collect(bytes32 route, address who) external onlySettlement returns (uint256 pay) {
        pay = _book.take(route, who, epoch());
        if (pay == 0) revert ZeroAmount();
    }

    /// @notice Only Settlement: `amount` of what `route`'s pool held for its bounty was bought as UNB for it (rule 6).
    function takeIdle(bytes32 route, uint256 amount) external onlySettlement {
        _book.takeIdle(route, amount);
    }

    // ─────────────────────────────────────────────────────────────── holding

    /// @notice A public note that a node serves an entry (R7.3): it decides no payout and locks nothing. The serving 5%
    ///         pays the node a line names as its server, note or not.
    mapping(address => mapping(bytes32 => bool)) public holding;

    event HoldStarted(address indexed holder, bytes32 indexed routeId);
    event HoldReleased(address indexed holder, bytes32 indexed routeId);

    error AlreadyHolding();
    error NotHolding();

    /// @notice Notes that the caller serves an entry.
    function holdRoute(bytes32 routeId) external {
        if (holding[msg.sender][routeId]) revert AlreadyHolding();
        holding[msg.sender][routeId] = true;
        emit HoldStarted(msg.sender, routeId);
    }

    /// @notice Stops the note.
    function releaseHold(bytes32 routeId) external {
        if (!holding[msg.sender][routeId]) revert NotHolding();
        holding[msg.sender][routeId] = false;
        emit HoldReleased(msg.sender, routeId);
    }

    // ─────────────────────────────────────────────────────────────── reading

    /// @notice What `wallet` has on routes: stake staked plus stake taken off and still cooling.
    function assigned(address wallet) external view returns (uint256) {
        return _book.assigned[wallet];
    }

    /// @notice The part of `assigned` that is cooling.
    function cooling(address wallet) external view returns (uint256) {
        return _book.cooling[wallet];
    }

    /// @notice `wallet`'s stake on `route` that counts now (R6.27): what `Domains` reads for a witness's pledge (R4.15
    ///         item 2).
    function heldOn(bytes32 route, address wallet) external view returns (uint256) {
        return _book.heldFor(route, wallet, epoch());
    }

    /// @notice `wallet`'s weight on `route` (R6.38; stake not yet checked weighs its UNB until its check), the route's
    ///         paid use, and the multiplier stake weighed on it now would get, in basis points.
    function weightOf(bytes32 route, address wallet) external view returns (uint256 weight, uint256 paid, uint256 multBps) {
        (weight, paid) = _book.weightOf(route, wallet);
        multBps = RoutePool.earlyMult(paid, EARLY_MULTIPLIER_BPS, earlyHalflife());
    }

    /// @notice The early weight's half-life in the smallest unit of Settlement's USDC (R6.38): 693 USDC.
    function earlyHalflife() public view returns (uint256) {
        uint256 h = _halflife;
        return h != 0 ? h : EARLY_HALFLIFE_USDC * 10 ** IERC20Metadata(address(settlement.usdc())).decimals();
    }

    /// @notice `wallet`'s stake on `route`, warm or not; whether any of it counts now; and what taking would pay it.
    function stakeOf(bytes32 route, address wallet)
        external
        view
        returns (uint256 staked, bool counted, uint256 earned)
    {
        return _book.stakeOf(route, wallet, epoch());
    }

    /// @notice `wallet`'s bounty stake on `route` (R8.27) not yet taken off it or back to its bounty.
    function bountyStakeOf(bytes32 route, address wallet) external view returns (uint256) {
        return bountyOn[route][wallet];
    }

    /// @notice `wallet`'s latest check on `route` (zero: never), and stake taken off and cooling until `coolUntil`.
    function checkOf(bytes32 route, address wallet)
        external
        view
        returns (uint64 lastCheck, uint256 cool, uint64 coolUntil)
    {
        RoutePool.Stake storage s = _book.stakes[route][wallet];
        lastCheck = s.lastCheck == 0 ? 0 : s.lastCheck - 1;
        return (lastCheck, s.cool, s.coolUntil);
    }

    /// @notice The epoch of `wallet`'s first check on `route` through `entry`, plus one, zero for never: what a break
    ///         report reads (`Breaks.reportBreak`, R8.36).
    function checkedAtOf(bytes32 route, address wallet, bytes32 entry) external view returns (uint64) {
        return _book.checkedAt[route][wallet][entry];
    }

    /// @notice A route's pool: its counted weight, weight still warming, the running sum per unit of weight (scaled by
    ///         1e36), and the USDC it holds, what it holds for the route's bounty included.
    function routePool(bytes32 route)
        external
        view
        returns (uint256 counted, uint256 warming, uint256 acc, uint256 held)
    {
        return _book.routeOf(route, epoch());
    }

    /// @notice USDC `route`'s pool holds because no stake counted there when it was paid: it goes to the route's bounty
    ///         (`LeanSettlement.fundBounty`, docs/STAKE-ROUTES.md rule 6). It is part of `routePool`'s `held`.
    function idleOf(bytes32 route) external view returns (uint256) {
        return _book.idleOf(route);
    }
}
