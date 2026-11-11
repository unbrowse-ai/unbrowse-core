// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {console2} from "forge-std/console2.sol";
import {CoinFetch} from "../../../src/coins/CoinFetch.sol";
import {CoinStakes} from "../../../src/coins/CoinStakes.sol";
import {ICoinSettlement, ICoinStakes} from "../../../src/coins/ICoins.sol";
import {IUnbPool} from "../../../src/lean/IUnbPool.sol";
import {StackBase} from "../utils/StackBase.sol";

/// @notice A UNB pool that pays exactly what it quotes and then burns the gas it was given before returning.
contract BurnAfterPayPool is IUnbPool {
    IERC20 private immutable _u;
    IERC20 private immutable _b;
    uint256 public reserveUsdc;
    uint256 public reserveUnb;
    bool public burning;

    constructor(IERC20 u, IERC20 b) {
        (_u, _b) = (u, b);
    }

    function seed(uint256 ru, uint256 rb) external {
        (reserveUsdc, reserveUnb) = (ru, rb);
    }

    function setBurning(bool b_) external {
        burning = b_;
    }

    function usdc() external view returns (address) {
        return address(_u);
    }

    function unb() external view returns (address) {
        return address(_b);
    }

    function quoteUnbOut(uint256 x) public view returns (uint256) {
        return reserveUnb * x / (reserveUsdc + x);
    }

    function quoteUsdcIn(uint256) external pure returns (uint256) {
        return type(uint256).max;
    }

    function steadyReserveUsdc() external view returns (uint256) {
        return reserveUsdc;
    }

    function steadyQuoteUnbOut(uint256 x) external view returns (uint256) {
        return quoteUnbOut(x);
    }

    function swapUsdcForUnb(uint256 x, uint256 minOut, address to) external returns (uint256 out) {
        out = quoteUnbOut(x);
        require(out >= minOut, "min");
        _u.transferFrom(msg.sender, address(this), x);
        _b.transfer(to, out);
        reserveUsdc += x;
        reserveUnb -= out;
        if (burning) {
            while (gasleft() > 4000) {}
        }
    }
}

/// @notice PoC: the gas `onLine` keeps after its capped try (FETCH_GAS/32) against the gas its park path needs.
contract FetchGasReservePoC is StackBase {
    bytes32 private constant E = keccak256("entry");
    address private lister = makeAddr("lister");
    address private alice = makeAddr("alice");
    address private coin;
    CoinFetch private fetch2;
    BurnAfterPayPool private bpool;

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployStack(_specScale());
        settlement.setEpochSeconds(1 days);
        _list(E, lister, keccak256("site.example"));
        coin = _launch(lister, E, 1_000_000 ether);
        _warpBy(1 hours);
        // A second CoinStakes + CoinFetch over the same RouteCoins, with the burning pool.
        bpool = new BurnAfterPayPool(IERC20(address(usdc)), IERC20(address(unb)));
        _mintUnb(address(bpool), 100_000_000 ether);
        usdc.mint(address(bpool), 1_000_000e6);
        bpool.seed(1_000_000e6, 100_000_000 ether);
        address next = vm.computeCreateAddress(address(this), vm.getNonce(address(this)) + 1);
        CoinStakes s2 = new CoinStakes(rc, IERC20(address(usdc)), ICoinSettlement(address(settlement)), next, 1 days);
        fetch2 = new CoinFetch(
            CoinFetch.Config(
                settlement,
                rc,
                ICoinStakes(address(s2)),
                IUnbPool(address(bpool)),
                IERC20(address(usdc)),
                1_500_000,
                100,
                15 minutes
            )
        );
        assertEq(address(fetch2), next);
        fetch2.poke(coin);
        _warpBy(20 minutes);
        fetch2.poke(coin);
        _warpBy(20 minutes);
    }

    function test_gas_window_between_lowgas_and_success() public {
        uint256 route = 6500;
        // Honest pool: the line buys.
        (uint256 lowHonest, uint256 okHonest) = _thresholds(route, false);
        console2.log("honest pool: least gas past LowGas      ", lowHonest);
        console2.log("honest pool: least gas that succeeds    ", okHonest);
        // Burning pool: it pays, then burns; the buy then runs out of gas and the line must park.
        (uint256 lowBurn, uint256 okBurn) = _thresholds(route, true);
        console2.log("burning pool: least gas past LowGas     ", lowBurn);
        console2.log("burning pool: least gas that succeeds   ", okBurn);
        console2.log("burning pool: gas window reverting OOG  ", okBurn - lowBurn);
        console2.log("FETCH_GAS / 32                          ", fetch2.FETCH_GAS() / 32);

        // Inside the window: the claim reverts with no LowGas (empty revert data: out of gas), not a park.
        uint256 mid = (lowBurn + okBurn) / 2;
        bpool.setBurning(true);
        usdc.mint(address(fetch2), route);
        vm.prank(address(settlement));
        (bool ok, bytes memory ret) =
            address(fetch2).call{gas: mid}(abi.encodeCall(CoinFetch.onLine, (E, alice, route)));
        console2.log("call at window midpoint succeeded       ", ok);
        console2.log("revert data length                      ", ret.length);
        assertFalse(ok);
        assertEq(ret.length, 0);
        // With the least gas that succeeds, it parks.
        vm.prank(address(settlement));
        (ok,) = address(fetch2).call{gas: okBurn}(abi.encodeCall(CoinFetch.onLine, (E, alice, route)));
        assertTrue(ok);
        assertEq(fetch2.parked(coin, alice), route);
    }

    /// The least gas at which onLine stops reverting LowGas, and the least gas at which it succeeds.
    function _thresholds(uint256 route, bool burn) private returns (uint256 pastLowGas, uint256 succeeds) {
        pastLowGas = _search(route, burn, true);
        succeeds = _search(route, burn, false);
    }

    function _search(uint256 route, bool burn, bool onlyPastLowGas) private returns (uint256 lo) {
        uint256 hi = 4_000_000;
        lo = 1_000_000;
        // invariant: at `lo` the condition fails, at `hi` it holds
        while (hi - lo > 1) {
            uint256 mid = (lo + hi) / 2;
            if (_try(route, burn, mid, onlyPastLowGas)) hi = mid;
            else lo = mid;
        }
        return hi;
    }

    function _try(uint256 route, bool burn, uint256 gas_, bool onlyPastLowGas) private returns (bool good) {
        uint256 snap = vm.snapshotState();
        bpool.setBurning(burn);
        usdc.mint(address(fetch2), route);
        vm.prank(address(settlement));
        (bool ok, bytes memory ret) =
            address(fetch2).call{gas: gas_}(abi.encodeCall(CoinFetch.onLine, (E, alice, route)));
        if (onlyPastLowGas) good = ok || !(ret.length == 4 && bytes4(ret) == CoinFetch.LowGas.selector);
        else good = ok;
        vm.revertToState(snap);
    }
}
