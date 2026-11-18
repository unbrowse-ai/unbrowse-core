// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ERC20} from "@openzeppelin/contracts/token/ERC20/ERC20.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IUnbPool} from "../../../src/lean/IUnbPool.sol";

/// @notice USDC as the contracts see it on Arc: the 6-decimal ERC-20 interface.
contract MockUSDC is ERC20 {
    constructor() ERC20("USD Coin", "USDC") {}

    function decimals() public pure override returns (uint8) {
        return 6;
    }

    function mint(address to, uint256 amount) external {
        _mint(to, amount);
    }
}

/// @notice The UNB pool as the Quint model has it: constant product, no fee, quotes and swaps floored
///         (`swapOut`). Its mode makes it misbehave: every call reverts, the steady quote is zero (a pushed price),
///         every quote is zero, it burns all the gas it is given, or it pays less than it promised.
contract MockUnbPool is IUnbPool {
    enum Mode {
        Ok,
        Revert,
        Unsteady,
        Dry,
        Spin,
        Short,
        Reenter,
        // Only the quotes that walk the pool burn every unit of gas; the mean, arithmetic over its record, still answers.
        WalkSpin
    }

    IERC20 private immutable _usdc;
    IERC20 private immutable _unb;
    uint256 public reserveUsdc;
    uint256 public reserveUnb;
    Mode public mode;
    address public target;
    bytes[] private _calls;
    uint256 public reentered;
    bytes[] public errors;
    uint256 public meanUnbPerUsdc;

    error Broken();

    /// @dev In `Reenter` mode a swap first makes these calls to `target`, recording whether each got through.
    function arm(address target_, bytes[] calldata calls) external {
        target = target_;
        delete _calls;
        for (uint256 i; i < calls.length; ++i) {
            _calls.push(calls[i]);
        }
    }

    function errorCount() external view returns (uint256) {
        return errors.length;
    }

    constructor(IERC20 usdc_, IERC20 unb_) {
        (_usdc, _unb) = (usdc_, unb_);
    }

    /// @dev The test sends the UNB first; this records the reserves.
    function seed(uint256 usdcReserve, uint256 unbReserve) external {
        (reserveUsdc, reserveUnb) = (usdcReserve, unbReserve);
    }

    function setMode(Mode m) external {
        mode = m;
    }

    function usdc() external view returns (address) {
        return address(_usdc);
    }

    function unb() external view returns (address) {
        return address(_unb);
    }

    function quoteUnbOut(uint256 usdcIn) public view returns (uint256) {
        _misbehave();
        if (mode == Mode.WalkSpin) {
            uint256 i;
            while (gasleft() > 0) ++i;
        }
        if (mode == Mode.Dry) return 0;
        return reserveUnb * usdcIn / (reserveUsdc + usdcIn);
    }

    function quoteUsdcIn(uint256 unbOut) external view returns (uint256) {
        _misbehave();
        if (unbOut >= reserveUnb) return type(uint256).max;
        return reserveUsdc * unbOut / (reserveUnb - unbOut) + 1;
    }

    function steadyReserveUsdc() external view returns (uint256) {
        _misbehave();
        return reserveUsdc;
    }

    function steadyQuoteUnbOut(uint256 usdcIn) external view returns (uint256) {
        if (mode == Mode.Unsteady) return 0;
        return quoteUnbOut(usdcIn);
    }

    /// @dev `IUnbPoolMean`: the mock has no history, so its mean is its price now (set apart by `setMean`).
    function meanQuoteUnbOut(uint256 usdcIn) external view returns (uint256) {
        _misbehave();
        if (meanUnbPerUsdc != 0) return usdcIn * meanUnbPerUsdc / 1e18;
        return reserveUsdc == 0 ? 0 : reserveUnb * usdcIn / reserveUsdc;
    }

    /// @dev Sets the mean apart from the price now, UNB per USDC × 1e18 (zero: the price now).
    function setMean(uint256 unbPerUsdc) external {
        meanUnbPerUsdc = unbPerUsdc;
    }

    function swapUsdcForUnb(uint256 usdcIn, uint256 minUnbOut, address to) external returns (uint256 out) {
        _misbehave();
        if (mode == Mode.Reenter) {
            for (uint256 i; i < _calls.length; ++i) {
                (bool ok, bytes memory ret) = target.call(_calls[i]);
                if (ok) ++reentered;
                else errors.push(ret);
            }
        }
        out = reserveUnb * usdcIn / (reserveUsdc + usdcIn);
        if (mode == Mode.Short) out = minUnbOut == 0 ? 0 : minUnbOut - 1;
        else if (out < minUnbOut) revert Broken();
        _usdc.transferFrom(msg.sender, address(this), usdcIn);
        _unb.transfer(to, out);
        reserveUsdc += usdcIn;
        reserveUnb -= out;
    }

    function _misbehave() private view {
        if (mode == Mode.Revert) revert Broken();
        if (mode == Mode.Spin) {
            uint256 i;
            while (gasleft() > 0) ++i;
        }
    }
}
