// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";

/// @notice One contract standing in for the whole coin set Settlement names (`CoinFetch`, `CoinStakes`, `CoinBounties`
///         and the `RouteCoins` they read): every wiring view names itself, so Settlement's constructor accepts it.
///         Each of the three legs a claim calls can be set to behave well, revert, burn every unit of gas it is given,
///         revert with a large payload, or call back into other contracts (re-entry attempts), and records the gas it
///         was given and what it was told.
contract HostileCoins {
    enum Mode {
        Ok,
        Revert,
        Spin,
        Bomb,
        Reenter
    }

    struct Call {
        address target;
        bytes data;
    }

    address public immutable settlementAt;
    address public immutable usdcAt;
    address public immutable unbAt;
    address public immutable poolAt;
    uint256 public fetchGas = 1_500_000;

    Mode[3] public mode; // 0 the bounties' count, 1 the route leg, 2 the stakes' note
    uint256[3] public calls; // successful calls per leg
    uint256[3] public leastGas; // the least gas a leg found on entry, over its successful calls
    uint256 public received; // route shares told to `onLine`
    uint256 public counted; // USDC told to `onCountingLine`
    uint256 public reentered; // re-entry attempts that succeeded
    uint256 public refused; // re-entry attempts that reverted
    bytes4 public expectedReason; // the error every refused attempt should give
    bool public unexpected; // whether any refused attempt gave another
    Call[] internal _reentries;
    /// @notice What a leg read of Settlement's books when it was called: `probe`'s answer, by leg.
    Call public probe;
    bytes32[3] public seen;

    constructor(address settlement_, address usdc_, address unb_, address pool_) {
        (settlementAt, usdcAt, unbAt, poolAt) = (settlement_, usdc_, unb_, pool_);
        leastGas = [type(uint256).max, type(uint256).max, type(uint256).max];
    }

    function setMode(uint8 leg, Mode m) external {
        mode[leg] = m;
    }

    function setFetchGas(uint256 g) external {
        fetchGas = g;
    }

    function addReentry(address target, bytes calldata data) external {
        _reentries.push(Call(target, data));
    }

    function setProbe(address target, bytes calldata data) external {
        probe = Call(target, data);
    }

    function expectReason(bytes4 r) external {
        expectedReason = r;
    }

    /// @notice Reads every stored re-entry, so a test can warm their slots and the attempts fit the smallest leg's gas.
    function warm() external view returns (bytes32 acc) {
        for (uint256 i; i < _reentries.length; ++i) {
            acc = keccak256(abi.encode(acc, _reentries[i].target, _reentries[i].data));
        }
    }

    // The wiring views Settlement's constructor reads.
    function SETTLEMENT() external view returns (address) {
        return settlementAt;
    }

    function USDC() external view returns (address) {
        return usdcAt;
    }

    function UNB() external view returns (address) {
        return unbAt;
    }

    function POOL() external view returns (address) {
        return poolAt;
    }

    function STAKES() external view returns (address) {
        return address(this);
    }

    function FETCH() external view returns (address) {
        return address(this);
    }

    function BOUNTIES() external view returns (address) {
        return address(this);
    }

    function COINS() external view returns (address) {
        return address(this);
    }

    /// @dev A chain with no Permit2: Settlement reads it from the coins at construction.
    function PERMIT2() external pure returns (address) {
        return address(0);
    }

    function FETCH_GAS() external view returns (uint256) {
        return fetchGas;
    }

    // The three legs.
    function onCountingLine(bytes32, address, uint256 usdc) external {
        _act(0);
        counted += usdc;
    }

    function onLine(bytes32, address, uint256 usdc) external {
        _act(1);
        received += usdc;
    }

    function noteLine(bytes32, address, address, uint64, bool, bool) external {
        _act(2);
    }

    function _act(uint8 leg) private {
        uint256 g = gasleft();
        Mode m = mode[leg];
        if (m == Mode.Revert) revert("hostile");
        if (m == Mode.Spin) {
            while (true) {}
        }
        if (m == Mode.Bomb) {
            assembly ("memory-safe") {
                revert(0, 200000)
            }
        }
        if (m == Mode.Reenter) {
            // Counted in memory and written once, so the recording fits inside the smallest leg's allowance.
            uint256 ok_;
            uint256 no_;
            bool asExpected = true;
            for (uint256 i; i < _reentries.length; ++i) {
                (bool ok, bytes memory why) = _reentries[i].target.call(_reentries[i].data);
                if (ok) {
                    ++ok_;
                } else {
                    ++no_;
                    if (why.length < 4 || bytes4(why) != expectedReason) asExpected = false;
                }
            }
            reentered += ok_;
            refused += no_;
            if (!asExpected) unexpected = true;
        }
        if (probe.target != address(0)) {
            (, bytes memory out) = probe.target.staticcall(probe.data);
            seen[leg] = out.length >= 32 ? abi.decode(out, (bytes32)) : bytes32(0);
        }
        if (g < leastGas[leg]) leastGas[leg] = g;
        ++calls[leg];
    }

    /// @notice USDC this contract was sent.
    function usdcHeld() external view returns (uint256) {
        return IERC20(usdcAt).balanceOf(address(this));
    }
}
