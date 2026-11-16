// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {Math} from "@openzeppelin/contracts/utils/math/Math.sol";
import {SafeCast} from "@openzeppelin/contracts/utils/math/SafeCast.sol";
import {Checkpoints} from "@openzeppelin/contracts/utils/structs/Checkpoints.sol";
import {ReentrancyGuardTransient} from "@openzeppelin/contracts/utils/ReentrancyGuardTransient.sol";
import {IUnbPool} from "../lean/IUnbPool.sol";
import {CoinMath} from "./CoinMath.sol";
import {ICoinBounties, ICoinSettlement, ICoinStakes, IRouteCoins} from "./ICoins.sol";
import {IUnbPoolMean} from "./IUnbPoolMean.sol";
import {Permit2Pull} from "../lean/Permit2Pull.sol";

/// @title Bounties as limit orders (`coin.bounty-launch`, `coin.bounty-confirm`, `coin.bounty-by-use`,
///        `coin.bounty-limit`, `coin.bounty-no-slicing`, `decide.bounty-cap-five`)
/// @notice Anyone posts UNB for a site, with the most it pays per coin, fees and tax included, and a deadline. Before
///         the deadline the poster may confirm an entry of the site once its own paid call on it has been claimed as a
///         counting line and the entry's coin trades: the whole bounty buys that coin at once, as far as it fills at
///         or under the limit. A confirmation never launches a coin. After the deadline an unconfirmed bounty is
///         released by use: every counting line on an entry of the site while it was open, from a payer that is not
///         the entry's contributor's party, releases a share to that entry in proportion to the USDC it paid, and all
///         of them together at most `USE_CAP_BPS` of that USDC. Of every coin bought, `LISTER_SHARE_BPS` is staked for
///         the entry's credited contributor and the rest for the poster. What nothing fills or uses, and the share of
///         an entry with no coin, is the poster's to take back.
/// @dev Use is counted in checkpoints per (site, entry) and per site, only while some bounty for the site is open, so a
///      line costs the same few writes however many bounties are open, and nothing loops over bounties or entries. A
///      checkpoint's key is its line's place in time: the second, then how many bounties were posted earlier in that
///      second, so a line claimed before a post in the same second is before it, and one claimed after is after it.
contract CoinBounties is ICoinBounties, ReentrancyGuardTransient {
    using SafeERC20 for IERC20;
    using Checkpoints for Checkpoints.Trace160;

    uint256 private constant BPS = 10_000;
    uint256 private constant PRICE_SCALE = 1e18;
    /// @dev How many times a fill backs off its first estimate before it gives up and fills nothing.
    uint256 private constant FILL_TRIES = 4;
    /// @notice The gas one of the pool's quotes gets in `settle`: several times what a quote through UNB's v4 pool takes
    ///         across real liquidity. A quote that needs more is a pool that can't answer (`_capValue`).
    uint256 public constant QUOTE_GAS = 2_000_000;

    IRouteCoins public immutable COINS;
    ICoinStakes public immutable STAKES;
    ICoinSettlement public immutable SETTLEMENT;
    IUnbPool public immutable POOL;
    IERC20 public immutable UNB;
    /// @notice The chain's Permit2, as `COINS` names it (`postWithPermit`).
    address public immutable PERMIT2;
    /// @notice What a bounty posted by signature pays for (Permit2's witness): its site, amount, limit price and deadline.
    ///         The bounty is the signer's.
    bytes32 public constant POST_TYPEHASH =
        keccak256("BountyPost(bytes32 site,uint256 amount,uint256 limitPrice,uint64 deadline)");
    string private constant POST_WITNESS = "BountyPost witness)BountyPost(bytes32 site,uint256 amount,uint256 limitPrice,"
        "uint64 deadline)TokenPermissions(address token,uint256 amount)";
    /// @notice `route_coin.bounty_lister_share`, bps of the coins a release buys that go to the credited contributor.
    uint256 public immutable LISTER_SHARE_BPS;
    /// @notice `route_coin.bounty_use_cap`, bps of a counting line's USDC it may release (`decide.bounty-cap-five`).
    uint256 public immutable USE_CAP_BPS;
    // The curve's numbers, read once from `RouteCoins`.
    uint256 private immutable _VIRTUAL_UNB;
    uint256 private immutable _FEE_BPS;

    Bounty[] private _bounties;
    mapping(uint256 id => uint256) private _refundable;
    /// @dev The USDC of the entries already released by use, so the last share takes the rounding.
    mapping(uint256 id => uint256) private _releasedUsdc;
    mapping(uint256 id => mapping(bytes32 entryId => bool)) public releasedFor;
    /// @notice What is left of an entry's share by use after its releases so far: the entry's, filled by a later
    ///         release, never the poster's (audit round 3 H-2).
    mapping(uint256 id => mapping(bytes32 entryId => uint256)) public shareLeftOf;
    /// @dev The latest deadline of any bounty posted for a site: lines are counted only until then.
    mapping(bytes32 site => uint64) public openUntil;
    /// @dev An entry's use, by the site its lines were counted for: a bounty reads only its own site's (audit round 2
    ///      H-1: keyed by entry alone, an entry of another site, or one that moved in, released use the site never had).
    mapping(bytes32 site => mapping(bytes32 entryId => Checkpoints.Trace160)) private _entryUse;
    mapping(bytes32 site => Checkpoints.Trace160) private _siteUse;
    /// @dev The place in time (`_now`) of a wallet's latest counting line on an entry, while a bounty for its site was
    ///      open (audit round 2 L-1: a timestamp alone put a line claimed earlier in the posting second after the post).
    mapping(bytes32 entryId => mapping(address payer => uint96)) private _lastLine;
    /// @dev Each bounty's place among the bounties posted in its second.
    mapping(uint256 id => uint32) private _postIndex;
    /// @dev How many coins had launched when each bounty was settled (`RouteCoins.launches`): an entry's coin numbered
    ///      above it launched after the settle, and takes no share by use (Amit, 14 Nov).
    mapping(uint256 id => uint64) private _launchesAtSettle;
    /// @dev The second of the latest post, and how many bounties were posted in it.
    uint64 private _postSecond;
    uint32 private _postsInSecond;

    error ZeroAddress();
    error ZeroAmount();
    error BadConfig();
    error BadDeadline();
    error PastDeadline();
    error NotSettlement();
    error NotPoster();
    error Closed();
    error StillOpen();
    error WrongSite();
    error NotLive();
    error NotUsedByPoster();
    error NotSettled();
    error AlreadyReleased();
    error NoUse();
    error NothingFills();
    error NoCoin();
    error CostAboveMax(uint256 cost, uint256 maxCost);
    error Unsteady();
    error LowGas();
    error NothingToRefund();
    error UnbNotReceived(uint256 expected, uint256 received);
    error NotWired(address named);

    constructor(
        IRouteCoins coins,
        ICoinStakes stakes,
        ICoinSettlement settlement,
        IUnbPool pool,
        uint256 listerShareBps,
        uint256 useCapBps
    ) {
        if (
            address(coins) == address(0) || address(stakes) == address(0) || address(settlement) == address(0)
                || address(pool) == address(0)
        ) revert ZeroAddress();
        if (pool.unb() != coins.UNB()) revert BadConfig();
        // The pool must answer its mean (`_settle`); a pool that can't is refused here, not at a poster's refund.
        try IUnbPoolMean(address(pool)).meanQuoteUnbOut(0) {}
        catch {
            revert BadConfig();
        }
        // `RouteCoins` and the stakes contract name this contract, and all three read one Settlement.
        if (coins.BOUNTIES() != address(this)) revert NotWired(coins.BOUNTIES());
        if (stakes.BOUNTIES() != address(this)) revert NotWired(stakes.BOUNTIES());
        if (address(stakes.COINS()) != address(coins)) revert NotWired(address(stakes.COINS()));
        if (address(coins.SETTLEMENT()) != address(settlement)) revert NotWired(address(coins.SETTLEMENT()));
        if (listerShareBps > BPS || useCapBps == 0 || useCapBps > BPS) revert BadConfig();
        COINS = coins;
        PERMIT2 = coins.PERMIT2();
        STAKES = stakes;
        SETTLEMENT = settlement;
        POOL = pool;
        UNB = IERC20(coins.UNB());
        LISTER_SHARE_BPS = listerShareBps;
        USE_CAP_BPS = useCapBps;
        _VIRTUAL_UNB = coins.VIRTUAL_UNB();
        _FEE_BPS = coins.TRADE_FEE_BPS();
    }

    // ─────────────────────────────────────────────────────────────── posting and confirming

    /// @inheritdoc ICoinBounties
    function post(bytes32 site, uint256 amount, uint256 limitPrice, uint64 deadline)
        external
        nonReentrant
        returns (uint256 id)
    {
        return _post(msg.sender, site, amount, limitPrice, deadline, msg.data[:0], 0, 0);
    }

    /// @notice `post` paid by `owner`'s Permit2 signature (`arc.permit2`) instead of an allowance: `owner` signs `amount`
    ///         UNB to this contract under `nonce` and `permitDeadline`, bound to the bounty's site, amount, limit price
    ///         and deadline (`POST_TYPEHASH`). Anyone may submit it; the bounty is `owner`'s, posted when it runs: a late
    ///         submission shortens the bounty's window, and a counting line made before it doesn't confirm it. One Permit2 nonce space per owner is shared by all five
    ///         `...WithPermit` entry points (and by every other Permit2 spender the wallet signs for): a client picks
    ///         nonces wallet-wide. Whoever holds the signature chooses when it runs, up to its deadline: clients sign
    ///         short deadlines (audit K2-4, K2-5).
    function postWithPermit(
        address owner,
        bytes32 site,
        uint256 amount,
        uint256 limitPrice,
        uint64 deadline,
        uint256 nonce,
        uint256 permitDeadline,
        bytes calldata sig
    ) external nonReentrant returns (uint256 id) {
        if (sig.length == 0) revert Permit2Pull.NoSignature();
        return _post(owner, site, amount, limitPrice, deadline, sig, nonce, permitDeadline);
    }

    /// @dev Posts `poster`'s bounty, its UNB taken by the caller's allowance when `sig` is empty, else through Permit2
    ///      under `poster`'s signature.
    function _post(
        address poster,
        bytes32 site,
        uint256 amount,
        uint256 limitPrice,
        uint64 deadline,
        bytes calldata sig,
        uint256 nonce,
        uint256 permitDeadline
    ) private returns (uint256 id) {
        if (site == bytes32(0)) revert ZeroAddress();
        if (amount == 0) revert ZeroAmount();
        if (deadline <= block.timestamp) revert BadDeadline();
        uint256 before = UNB.balanceOf(address(this));
        if (sig.length == 0) {
            UNB.safeTransferFrom(poster, address(this), amount);
        } else {
            bytes32 witness = keccak256(abi.encode(POST_TYPEHASH, site, amount, limitPrice, deadline));
            Permit2Pull.pull(PERMIT2, address(UNB), amount, poster, nonce, permitDeadline, witness, POST_WITNESS, sig);
        }
        uint256 received = UNB.balanceOf(address(this)) - before;
        if (received != amount) revert UnbNotReceived(amount, received);
        id = _bounties.length;
        uint32 index = _postSecond == block.timestamp ? _postsInSecond : 0;
        (_postSecond, _postsInSecond) = (uint64(block.timestamp), index + 1);
        if (index != 0) _postIndex[id] = index;
        _bounties.push(Bounty(poster, site, amount, limitPrice, uint64(block.timestamp), deadline, false, false, 0, 0));
        if (deadline > openUntil[site]) openUntil[site] = deadline;
        emit Posted(id, poster, site, amount, limitPrice, deadline);
    }

    /// @inheritdoc ICoinBounties
    function confirm(uint256 id, bytes32 entryId, uint256 deadline, uint256 maxCost) external nonReentrant {
        if (block.timestamp > deadline) revert PastDeadline();
        Bounty storage b = _bounties[id];
        if (msg.sender != b.poster) revert NotPoster();
        if (b.confirmed || block.timestamp > b.deadline) revert Closed();
        (address contributor, bytes32 site, bool live) = _entry(entryId);
        if (site != b.site) revert WrongSite();
        if (contributor == address(0) || !live) revert NotLive();
        // `coin.bounty-confirm`: the poster's own paid call on the entry, claimed as a counting line since posting.
        if (_lastLine[entryId][msg.sender] <= _postedKey(id, b)) revert NotUsedByPoster();
        // A confirmation never launches a coin (PR #549 review item 2): the contributor launches its own. Nor does it
        // buy inside the coin's snipe window, where a launch sent just ahead of it would burn the bounty as tax.
        address coin = COINS.coinOf(entryId);
        if (coin == address(0)) revert NoCoin();
        if (COINS.snipeTaxBps(coin) != 0) revert Unsteady();
        b.confirmed = true;
        uint256 budget = b.amount;
        b.amount = 0;
        (uint256 spent, uint256 got) = _buyFill(id, entryId, contributor, b.poster, budget, b.limitPrice);
        // A confirmation that buys nothing at the limit leaves the bounty open, as if it had not been made.
        if (got == 0) revert NothingFills();
        // Nor does one whose price was pushed in its own block past what the poster sent it to pay (red L-2).
        uint256 cost = Math.mulDiv(spent, PRICE_SCALE, got, Math.Rounding.Ceil);
        if (cost > maxCost) revert CostAboveMax(cost, maxCost);
        _refundable[id] += budget - spent;
    }

    // ─────────────────────────────────────────────────────────────── use

    /// @inheritdoc ICoinBounties
    function onCountingLine(bytes32 entryId, address payer, uint256 usdc) external nonReentrant {
        if (msg.sender != address(SETTLEMENT)) revert NotSettlement();
        (address contributor, bytes32 site,,) = SETTLEMENT.entry(entryId);
        if (block.timestamp > openUntil[site]) return; // no bounty open for the site: nothing to count for
        uint96 t = _now();
        _lastLine[entryId][payer] = t;
        if (usdc == 0 || !_countsForUse(payer, contributor)) return;
        Checkpoints.Trace160 storage entryUse = _entryUse[site][entryId];
        entryUse.push(t, SafeCast.toUint160(entryUse.latest() + usdc));
        _siteUse[site].push(t, SafeCast.toUint160(_siteUse[site].latest() + usdc));
    }

    /// @inheritdoc ICoinBounties
    function settle(uint256 id) public nonReentrant {
        _settle(id);
    }

    /// @inheritdoc ICoinBounties
    /// @dev Audit round 3 (H-1, H-2, M-1). Anyone may call this at any moment, so it buys only at a price nobody can
    ///      set for the call: the coin's price must be steady as a fetch's buy needs it (`ICoinFetch.steadyPrice`: within
    ///      the drift of the window's mean and of the settled price), else it reverts `Unsteady` and is tried later. A
    ///      coin younger than a window has no mean, so no release runs inside its snipe window. A share that use earned
    ///      is never the poster's while its entry's coin can still take it: what a call doesn't fill stays the entry's
    ///      (`shareLeftOf`) and a later call fills more, and a call that fills nothing reverts `NothingFills`.
    function releaseByUse(uint256 id, bytes32 entryId) external nonReentrant returns (uint256 coins) {
        Bounty storage b = _bounties[id];
        if (!b.settled) revert NotSettled();
        uint256 share;
        if (releasedFor[id][entryId]) {
            share = shareLeftOf[id][entryId];
            if (share == 0) revert AlreadyReleased();
        } else {
            // The entry's use on this bounty's site: over the site's entries these add up to `useUsdc` exactly (both
            // traces are written together), so the shares below never pass the reserve and no release can block another.
            uint256 used = _useOf(_entryUse[b.site][entryId], id, b);
            if (used == 0) revert NoUse();
            releasedFor[id][entryId] = true;
            // Shares follow the USDC each entry's lines paid; counted cumulatively, the last share takes the rounding,
            // so the shares add up to exactly what was reserved.
            uint256 before = _releasedUsdc[id];
            _releasedUsdc[id] = before + used;
            share = Math.mulDiv(b.reserved, before + used, b.useUsdc) - Math.mulDiv(b.reserved, before, b.useUsdc);
        }
        (address contributor, bytes32 site,) = _entry(entryId);
        address coin = COINS.coinOf(entryId);
        // An entry that left the site, lost its contributor, or had no coin when the bounty was settled gives its share
        // to the poster: a bounty never launches a coin (PR #549 review item 2), and a coin launched after the settle
        // comes too late for it.
        if (site != b.site || contributor == address(0) || !_hadCoin(id, coin)) {
            shareLeftOf[id][entryId] = 0;
            b.amount -= share;
            _refundable[id] += share;
            return 0;
        }
        // The coin is bought only at a steady price.
        if (!SETTLEMENT.fetch().steadyPrice(coin)) revert Unsteady();
        uint256 spent;
        (spent, coins) = _buyFill(id, entryId, contributor, b.poster, share, b.limitPrice);
        if (spent == 0) revert NothingFills();
        shareLeftOf[id][entryId] = share - spent;
        b.amount -= spent;
    }

    /// @inheritdoc ICoinBounties
    function refund(uint256 id) external nonReentrant returns (uint256 amount) {
        Bounty storage b = _bounties[id];
        if (msg.sender != b.poster) revert NotPoster();
        if (!b.confirmed && !b.settled && block.timestamp > b.deadline) _settle(id);
        amount = _refundable[id];
        if (amount == 0) revert NothingToRefund();
        _refundable[id] = 0;
        UNB.safeTransfer(msg.sender, amount);
        emit Refunded(id, msg.sender, amount);
    }

    // ─────────────────────────────────────────────────────────────── views

    /// @inheritdoc ICoinBounties
    function bountyOf(uint256 id) external view returns (Bounty memory) {
        return _bounties[id];
    }

    /// @inheritdoc ICoinBounties
    function refundableOf(uint256 id) external view returns (uint256) {
        return _refundable[id];
    }

    /// @inheritdoc ICoinBounties
    function coinAtSettle(uint256 id, bytes32 entryId) external view returns (bool) {
        return _bounties[id].settled && _hadCoin(id, COINS.coinOf(entryId));
    }

    function bountyCount() external view returns (uint256) {
        return _bounties.length;
    }

    /// @notice When a wallet's latest counting line on an entry was claimed, while a bounty for its site was open.
    function lastCounted(bytes32 entryId, address payer) external view returns (uint64) {
        return uint64(_lastLine[entryId][payer] >> 32);
    }

    /// @notice The USDC counting lines on `entryId` paid while bounty `id` was open, counted for the bounty's site, as its
    ///         release by use reads them.
    function useOf(uint256 id, bytes32 entryId) external view returns (uint256) {
        Bounty storage b = _bounties[id];
        return _useOf(_entryUse[b.site][entryId], id, b);
    }

    // ─────────────────────────────────────────────────────────────── internals

    /// @dev Fixes what an unconfirmed bounty releases by use, once, after its deadline: at most `USE_CAP_BPS` of the
    ///      USDC its site's lines paid, valued in UNB at the lower of the pool's steady quote and its mean price, and never
    ///      more than the bounty. The steady quote refuses UNB pushed dear in the transaction (it is then zero: try again
    ///      later); the mean bounds UNB pushed cheap, which the steady quote lets through (audit round 2 M-1: settled
    ///      inside such a push, the reserve was several times the cap).
    function _settle(uint256 id) private {
        Bounty storage b = _bounties[id];
        if (b.confirmed || b.settled) revert Closed();
        if (block.timestamp <= b.deadline) revert StillOpen();
        b.settled = true;
        _launchesAtSettle[id] = COINS.launches();
        uint256 use = _useOf(_siteUse[b.site], id, b);
        uint256 reserved;
        if (use != 0) {
            uint256 capUsdc = use * USE_CAP_BPS / BPS;
            uint256 value;
            if (capUsdc != 0) {
                value = _capValue(capUsdc);
            }
            reserved = Math.min(b.amount, value);
        }
        b.useUsdc = use;
        b.reserved = reserved;
        _refundable[id] += b.amount - reserved;
        b.amount = reserved;
        emit Settled(id, use, reserved);
    }

    /// @dev Whether a counting line by `payer` releases anything by use from an entry credited to `contributor`.
    ///      DEPARTURE (README): `coin.bounty-by-use` says lines "from any wallet" release; this refuses lines from the
    ///      contributor's own party (`controllerOf`), the self-dealing class the security audits asked to design out
    ///      (F16; the 5% cap still bounds what wallets the chain can't link do). To follow the spec's letter, return
    ///      true here.
    function _countsForUse(address payer, address contributor) private view returns (bool) {
        return SETTLEMENT.controllerOf(payer) != SETTLEMENT.controllerOf(contributor);
    }

    /// @dev The USDC counted in `trace` after the bounty was posted and up to the end of its deadline's second. The keys
    ///      hold any `uint64` second, so no deadline makes this revert (audit round 2 L-5).
    function _useOf(Checkpoints.Trace160 storage trace, uint256 id, Bounty storage b) private view returns (uint256) {
        return trace.upperLookupRecent((uint96(b.deadline) << 32) | type(uint32).max)
            - trace.upperLookupRecent(_postedKey(id, b));
    }

    /// @dev This moment's place in time: the second, then how many bounties were posted earlier in it. A line's key is
    ///      above the key of every bounty posted before it and at or below that of every bounty posted after it.
    function _now() private view returns (uint96) {
        return (uint96(block.timestamp) << 32) | (_postSecond == block.timestamp ? _postsInSecond : 0);
    }

    /// @dev Bounty `id`'s place in time: lines keyed above it were claimed after it was posted.
    function _postedKey(uint256 id, Bounty storage b) private view returns (uint96) {
        return (uint96(b.postedAt) << 32) | _postIndex[id];
    }

    /// @dev The use cap in UNB: the lower of the pool's steady quote and its mean (audit round 2 M-1). Nothing for a real
    ///      amount means the pool's price is pushed, or it has no mean yet, and the settle is tried again later
    ///      (`Unsteady`). A pool that can't answer a quote at all (it reverts, or it would walk past `QUOTE_GAS`, as a v4
    ///      pool with no active liquidity and thousands of dust ticks does) never holds a settle or a refund: the cap is
    ///      then valued at the mean alone, which is arithmetic over the pool's own record (audit round 4, GLM 2.1).
    function _capValue(uint256 capUsdc) private view returns (uint256 value) {
        uint256 mean = IUnbPoolMean(address(POOL)).meanQuoteUnbOut(capUsdc);
        (bool answered, uint256 steady) = _quote(IUnbPool.steadyQuoteUnbOut.selector, capUsdc);
        if (!answered) return mean;
        value = Math.min(steady, mean);
        if (value == 0) {
            (bool spotAnswered, uint256 spot) = _quote(IUnbPool.quoteUnbOut.selector, capUsdc);
            if (spotAnswered && spot != 0) revert Unsteady();
        }
    }

    /// @dev One of the pool's quotes, given all of `QUOTE_GAS` or the call reverts `LowGas`, so that no caller can make a
    ///      quote fail by sending too little gas. False when the pool reverted or ran out of that gas.
    function _quote(bytes4 selector, uint256 usdcIn) private view returns (bool answered, uint256 unbOut) {
        if (gasleft() < QUOTE_GAS + QUOTE_GAS / 32) revert LowGas();
        (bool ok, bytes memory ret) = address(POOL).staticcall{gas: QUOTE_GAS}(abi.encodeWithSelector(selector, usdcIn));
        if (!ok || ret.length < 32) return (false, 0);
        return (true, abi.decode(ret, (uint256)));
    }

    /// @dev Whether `coin` had launched when bounty `id` was settled: by launch number, so a launch in the settle's own
    ///      block counts before or after it as it was ordered.
    function _hadCoin(uint256 id, address coin) private view returns (bool) {
        return coin != address(0) && COINS.launchNumberOf(coin) <= _launchesAtSettle[id];
    }

    function _entry(bytes32 entryId) private view returns (address contributor, bytes32 site, bool live) {
        (contributor, site,, live) = SETTLEMENT.entry(entryId);
    }

    /// @dev Buys what fills at or under the limit with at most `budget` UNB on the entry's coin, which trades, and
    ///      stakes the coins for the contributor and the poster. Returns the UNB spent and the coins bought.
    function _buyFill(uint256 id, bytes32 entryId, address contributor, address poster, uint256 budget, uint256 limit)
        private
        returns (uint256 spent, uint256 got)
    {
        address coin = COINS.coinOf(entryId);
        (uint256 unbIn, uint256 least) = _fill(coin, budget, limit);
        if (unbIn != 0) {
            (spent, got) = _buy(coin, entryId, contributor, poster, unbIn, least);
        }
        emit Released(id, entryId, !_bounties[id].confirmed, spent, got);
    }

    function _buy(address coin, bytes32 entryId, address contributor, address poster, uint256 unbIn, uint256 least)
        private
        returns (uint256 spent, uint256 got)
    {
        uint256 before = UNB.balanceOf(address(this));
        UNB.forceApprove(address(COINS), unbIn);
        got = COINS.buy(coin, unbIn, least, block.timestamp, address(this));
        UNB.forceApprove(address(COINS), 0);
        spent = before - UNB.balanceOf(address(this));
        uint256 toLister = got * LISTER_SHARE_BPS / BPS;
        IERC20(coin).forceApprove(address(STAKES), got);
        if (toLister != 0) STAKES.stakeFor(coin, contributor, toLister);
        if (got != toLister) STAKES.stakeFor(coin, poster, got - toLister);
    }

    /// @dev The curve a release buys on: the effective UNB reserve, the coins on the curve, and the tax on a buy now.
    struct Terms {
        uint256 ur;
        uint256 cr;
        uint256 tax;
    }

    /// @dev `coin.bounty-limit`, `coin.bounty-no-slicing`: the UNB to spend and the least coins to accept, (0, 0) when
    ///      nothing fills. With no limit, the whole budget at the curve's quote now. With a limit, the whole budget if
    ///      its average price, fee and tax included, is within it; otherwise the most coins whose average is.
    function _fill(address coin, uint256 budget, uint256 limit) private view returns (uint256, uint256) {
        Terms memory k = _terms(coin);
        CoinMath.Buy memory q = CoinMath.quoteBuy(k.ur, k.cr, budget, _FEE_BPS, k.tax);
        if (q.coinsOut == 0) return (0, 0);
        if (limit == 0 || Math.mulDiv(budget, PRICE_SCALE, q.coinsOut, Math.Rounding.Ceil) <= limit) {
            return (budget, q.coinsOut);
        }
        return _mostWithin(k, q.coinsOut, limit);
    }

    /// @dev On the curve the average price of `n` coins is `ur · BPS / ((cr − n) · (BPS − fee − tax))`, so the most
    ///      coins within `limit` are `n ≤ cr − ur · BPS · 1e18 / (limit · (BPS − fee − tax))`. Rounding can put that `n`
    ///      a hair over; it backs off by a millionth a few times, then gives up and fills nothing.
    function _mostWithin(Terms memory k, uint256 most, uint256 limit) private view returns (uint256, uint256) {
        uint256 keep =
            Math.ceilDiv(Math.mulDiv(k.ur, BPS * PRICE_SCALE, BPS - _FEE_BPS - k.tax, Math.Rounding.Ceil), limit);
        if (keep >= k.cr) return (0, 0);
        uint256 n = Math.min(k.cr - keep, most);
        for (uint256 i; i < FILL_TRIES && n != 0; ++i) {
            uint256 g = CoinMath.unbForCoins(k.ur, k.cr, n, _FEE_BPS, k.tax);
            if (Math.mulDiv(g, PRICE_SCALE, n, Math.Rounding.Ceil) <= limit) return (g, n);
            n -= n / 1e6 + 1;
        }
        return (0, 0);
    }

    function _terms(address coin) private view returns (Terms memory k) {
        (,, uint256 u, uint256 c) = COINS.curveOf(coin);
        return Terms(u + _VIRTUAL_UNB, c, COINS.snipeTaxBps(coin));
    }
}
