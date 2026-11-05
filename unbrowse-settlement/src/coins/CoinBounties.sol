// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";

interface IBountySettlement {
    function entry(bytes32 entryId) external view returns (address contributor, bytes32 domainHash, uint256 fee, bool live);
}

interface IBountyCoins {
    enum State {
        None,
        Trading,
        Ready,
        Graduated,
        Expired
    }

    function coinOf(bytes32 entryId) external view returns (address);
    function stateOf(address coin) external view returns (State);
    function launch(bytes32 entryId, uint256 unbIn, uint256 minCoins, uint64 deadline, address to)
        external
        returns (address coin, uint256 coinsOut);
    function buy(address coin, uint256 unbIn, uint256 minCoins, uint64 deadline, address to)
        external
        returns (uint256 coinsOut);
    function pools() external view returns (address);
}

interface IBountyPools {
    function swap(address coin, bool buyCoin, uint256 amountIn, uint256 minOut, uint64 deadline, address to)
        external
        returns (uint256 amountOut);
}

interface IBountyStakes {
    function stakeFor(address coin, address wallet, uint256 amount) external;
    function markChecked(bytes32 entryId, address wallet) external;
}

/// @title Bounties that launch route coins (R6.3, spec §101 item 2)
/// @notice Anyone may post a bounty in UNB for a site, held here. When an entry on that site serves the poster a paid
///         call that passes, and the line names the bounty, Settlement tells this contract and the bounty is approved
///         for that entry (`named`). Then the poster or the entry's lister executes it: the bounty's UNB is the coin's
///         launching buy at the bottom of its curve, or, if the coin already launched, a buy on its curve or in its
///         pool. Of the coins bought, `LISTER_BPS` go to the entry's credited contributor and the rest to the poster,
///         both staked and both counted as having checked the entry. A bounty approved by nobody before its deadline
///         goes back to its poster. No coin is ever granted without a buy.
/// @dev The approval only records the entry: it runs inside a claim, under Settlement's gas cap for this call, and
///      launching a coin costs more than a claim should carry. Execution is a transaction of its own. Only the poster
///      or the lister may execute, and each names its own minimum out, so a third party can't time the buy against
///      them. No owner and no admin.
contract CoinBounties is ReentrancyGuard {
    using SafeERC20 for IERC20;

    uint256 public constant LISTER_BPS = 5000; // route_coin.bounty_lister_share

    struct Bounty {
        address poster;
        uint64 deadline;
        bool done;
        bytes32 domainHash;
        uint256 amount;
        bytes32 approved; // the entry the poster's passed call approved; zero until then
    }

    IERC20 public immutable unb;
    address public immutable settlement;
    IBountyCoins public immutable coins;
    IBountyStakes public immutable stakes;

    Bounty[] private _bounties;

    event Posted(uint256 indexed id, address indexed poster, bytes32 indexed domainHash, uint256 amount, uint64 deadline);
    event Approved(uint256 indexed id, bytes32 indexed entryId);
    event Executed(uint256 indexed id, bytes32 indexed entryId, address coin, uint256 coins, address lister);
    event Returned(uint256 indexed id, uint256 amount);

    error NotSettlement();
    error ZeroAmount();
    error BadDeadline();
    error NotApproved();
    error Done();
    error NotYours();
    error TooEarly();
    error CantBuy();

    constructor(IERC20 unb_, address settlement_, IBountyCoins coins_, IBountyStakes stakes_) {
        unb = unb_;
        settlement = settlement_;
        coins = coins_;
        stakes = stakes_;
    }

    function count() external view returns (uint256) {
        return _bounties.length;
    }

    function bountyOf(uint256 id) external view returns (Bounty memory) {
        return _bounties[id];
    }

    /// @notice Posts a bounty of `amount` UNB for the site whose canonical domain hashes to `domainHash`, open until
    ///         `deadline`. Returns its id; a line names it as `id + 1` (zero names nothing).
    function post(bytes32 domainHash, uint256 amount, uint64 deadline) external nonReentrant returns (uint256 id) {
        if (amount == 0 || domainHash == 0) revert ZeroAmount();
        if (deadline <= block.timestamp) revert BadDeadline();
        unb.safeTransferFrom(msg.sender, address(this), amount);
        id = _bounties.length;
        _bounties.push(Bounty(msg.sender, deadline, false, domainHash, amount, 0));
        emit Posted(id, msg.sender, domainHash, amount, deadline);
    }

    /// @notice Settlement reports a claimed line that names bounty `bounty - 1`. It approves the bounty for `entryId`
    ///         when the payer is the poster, the line passed and paid at least the entry's listed price, the entry is on
    ///         the bounty's site, and the bounty is open and not yet approved. Anything else is ignored: a claim is never
    ///         stopped by a bounty.
    function named(address payer, uint64, bytes32 entryId, uint256 amount, bool passed, uint256 bounty) external {
        if (msg.sender != settlement) revert NotSettlement();
        if (bounty == 0 || bounty > _bounties.length || !passed || amount == 0) return;
        uint256 id = bounty - 1;
        Bounty storage b = _bounties[id];
        if (b.done || b.approved != 0 || payer != b.poster || block.timestamp > b.deadline) return;
        (address contributor, bytes32 domainHash, uint256 fee, bool live) = IBountySettlement(settlement).entry(entryId);
        if (!live || contributor == address(0) || domainHash != b.domainHash || amount < fee) return;
        b.approved = entryId;
        emit Approved(id, entryId);
    }

    /// @notice Executes an approved bounty: its UNB buys the entry's coin (launching it if it hasn't launched), and the
    ///         coins are staked, `LISTER_BPS` for the entry's credited contributor and the rest for the poster. Only the
    ///         poster or that contributor may call it, naming its own minimum coins out.
    function execute(uint256 id, uint256 minCoins) external nonReentrant returns (address coin, uint256 bought) {
        Bounty storage b = _bounties[id];
        if (b.done) revert Done();
        bytes32 entryId = b.approved;
        if (entryId == 0) revert NotApproved();
        (address lister,,,) = IBountySettlement(settlement).entry(entryId);
        if (msg.sender != b.poster && msg.sender != lister) revert NotYours();
        b.done = true;
        uint256 amount = b.amount;
        uint64 deadline = uint64(block.timestamp);
        uint256 before = unb.balanceOf(address(this));
        coin = coins.coinOf(entryId);
        IBountyCoins.State st = coin == address(0) ? IBountyCoins.State.None : coins.stateOf(coin);
        if (st == IBountyCoins.State.None) {
            unb.forceApprove(address(coins), amount);
            (coin, bought) = coins.launch(entryId, amount, minCoins, deadline, address(this));
        } else if (st == IBountyCoins.State.Trading) {
            unb.forceApprove(address(coins), amount);
            bought = coins.buy(coin, amount, minCoins, deadline, address(this));
        } else if (st == IBountyCoins.State.Graduated) {
            address pools = coins.pools();
            unb.forceApprove(pools, amount);
            bought = IBountyPools(pools).swap(coin, true, amount, minCoins, deadline, address(this));
            unb.forceApprove(pools, 0);
        } else {
            revert CantBuy();
        }
        unb.forceApprove(address(coins), 0);
        // UNB the buy didn't use (it filled the curve) goes back to the poster.
        uint256 spent = before - unb.balanceOf(address(this));
        if (spent < amount) unb.safeTransfer(b.poster, amount - spent);
        uint256 toLister = bought * LISTER_BPS / 10_000;
        IERC20(coin).forceApprove(address(stakes), bought);
        if (toLister != 0) stakes.stakeFor(coin, lister, toLister);
        if (bought > toLister) stakes.stakeFor(coin, b.poster, bought - toLister);
        stakes.markChecked(entryId, lister);
        stakes.markChecked(entryId, b.poster);
        emit Executed(id, entryId, coin, bought, lister);
    }

    /// @notice Returns a bounty that no entry was approved for by its deadline to its poster. Anyone may call it.
    ///         It also returns an approved bounty whose coin expired unbought (R6.7a): nothing is left to buy.
    function refund(uint256 id) external nonReentrant {
        Bounty storage b = _bounties[id];
        if (b.done) revert Done();
        if (b.approved == 0) {
            if (block.timestamp <= b.deadline) revert TooEarly();
        } else {
            address coin = coins.coinOf(b.approved);
            if (coin == address(0) || coins.stateOf(coin) != IBountyCoins.State.Expired) revert TooEarly();
        }
        b.done = true;
        unb.safeTransfer(b.poster, b.amount);
        emit Returned(id, b.amount);
    }
}
