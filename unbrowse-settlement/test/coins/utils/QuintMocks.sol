// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IUnbPool} from "../../../src/lean/IUnbPool.sol";
import {ICoinSettlement, ICoinFetch} from "../../../src/coins/ICoins.sol";
import {SteadyStub} from "./CoinsMocks.sol";

/// @notice Settlement as the Quint model's chain has it: entries with a credited lister, a site (the entry's route), a
///         price and a live flag; every wallet its own controller (the model's attacker wallets are three identities
///         the chain cannot link: its F5 "stands", `coin.check` passes unlinked wallets); epochs of a model day
///         (1,440 minutes, 86,400 s) counted from the replay's start.
contract QuintSettlement is ICoinSettlement {
    /// The fetch the bounties read a steady price from: a stub that says steady, until a test names the real one.
    ICoinFetch public fetch = ICoinFetch(address(new SteadyStub()));

    function setFetch(ICoinFetch f) external {
        fetch = f;
    }

    struct Entry {
        address contributor;
        bytes32 site;
        uint256 price;
        bool live;
    }

    uint256 public immutable START;
    mapping(bytes32 entryId => Entry) public entries;

    constructor(uint256 start) {
        START = start;
    }

    function setEntry(bytes32 entryId, address contributor, bytes32 site, uint256 price, bool live) external {
        entries[entryId] = Entry(contributor, site, price, live);
    }

    function entry(bytes32 entryId) external view returns (address, bytes32, uint256, bool) {
        Entry memory e = entries[entryId];
        return (e.contributor, e.site, e.price, e.live);
    }

    function controllerOf(address who) external pure returns (address) {
        return who;
    }

    function epoch() external view returns (uint64) {
        return uint64((block.timestamp - START) / 1 days);
    }
}

/// @notice A plain mintable ERC-20 for the model's USDC, counted in the model's own units.
contract QuintUSDC is ERC20 {
    constructor() ERC20("Model USDC", "mUSDC") {}

    function decimals() public pure override returns (uint8) {
        return 6;
    }

    function mint(address to, uint256 amount) external {
        _mint(to, amount);
    }
}

/// @notice UNB's pool as the model has it (`swapOut`, `swapBack`): constant product on its balances, no fee, floored,
///         both ways. Its steady quote is its quote: the model has no drift, and the fetch swaps at no less than it.
contract QuintUnbPool is IUnbPool {
    IERC20 private immutable _usdc;
    IERC20 private immutable _unb;

    constructor(IERC20 usdc_, IERC20 unb_) {
        (_usdc, _unb) = (usdc_, unb_);
    }

    function usdc() external view returns (address) {
        return address(_usdc);
    }

    function unb() external view returns (address) {
        return address(_unb);
    }

    function reserveUsdc() public view returns (uint256) {
        return _usdc.balanceOf(address(this));
    }

    function reserveUnb() public view returns (uint256) {
        return _unb.balanceOf(address(this));
    }

    /// @dev The model's `swapOut`: `unb · usdcIn / (usdc + usdcIn)`, floored.
    function quoteUnbOut(uint256 usdcIn) public view returns (uint256) {
        return reserveUnb() * usdcIn / (reserveUsdc() + usdcIn);
    }

    function quoteUsdcIn(uint256 unbOut) external view returns (uint256) {
        if (unbOut >= reserveUnb()) return type(uint256).max;
        return reserveUsdc() * unbOut / (reserveUnb() - unbOut) + 1;
    }

    function steadyReserveUsdc() external view returns (uint256) {
        return reserveUsdc();
    }

    function steadyQuoteUnbOut(uint256 usdcIn) external view returns (uint256) {
        return quoteUnbOut(usdcIn);
    }

    /// @dev `IUnbPoolMean`: the model has no drift, so its mean is its price now, with no fee or impact; at or above its
    ///      quote, so a release by use converts at the quote, as the model's `settle` does.
    function meanQuoteUnbOut(uint256 usdcIn) external view returns (uint256) {
        uint256 r = reserveUsdc();
        return r == 0 ? 0 : reserveUnb() * usdcIn / r;
    }

    function swapUsdcForUnb(uint256 usdcIn, uint256 minUnbOut, address to) external returns (uint256 out) {
        out = quoteUnbOut(usdcIn);
        require(out >= minUnbOut, "short");
        _usdc.transferFrom(msg.sender, address(this), usdcIn);
        _unb.transfer(to, out);
    }

    /// @dev The model's `swapBack`: `usdc · unbIn / (unb + unbIn)`, floored (an honest wallet's trade in UNB's pool).
    function swapUnbForUsdc(uint256 unbIn, address to) external returns (uint256 out) {
        out = reserveUsdc() * unbIn / (reserveUnb() + unbIn);
        _unb.transferFrom(msg.sender, address(this), unbIn);
        _usdc.transfer(to, out);
    }
}
