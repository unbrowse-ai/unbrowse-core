// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {CoinState} from "../../src/coins/ICoins.sol";
import {CoinsBase} from "./utils/CoinsBase.sol";
import {MockGraduation} from "./utils/CoinsMocks.sol";

/// @notice Drives two coins through random buys, sales, waits, donations, fee withdrawals and graduations by several
///         wallets, and a stranger who calls every function with random arguments, keeping the books the invariants
///         check against.
contract CoinsHandler is Test {
    RouteCoins public rc;
    UNB public unb;
    MockGraduation public graduation;
    address public platform;
    address[] public coins;
    address[] public actors;
    address public stranger = makeAddr("handler-stranger");
    address public donor = makeAddr("handler-donor");

    uint256 public paidIn; // UNB buyers paid in, fee and tax included
    uint256 public paidOut; // UNB sellers were paid
    uint256 public donatedUnb;
    mapping(address coin => uint256) public donatedCoins;
    uint256 public feesWithdrawn;
    uint256 public minted;
    bool public strangerHurtSomeone;
    uint256 public calls;

    constructor(RouteCoins rc_, UNB unb_, MockGraduation graduation_, address platform_, address[] memory coins_) {
        (rc, unb, graduation, platform, coins) = (rc_, unb_, graduation_, platform_, coins_);
        for (uint256 i; i < 4; ++i) {
            address a = makeAddr(string.concat("actor", vm.toString(i)));
            actors.push(a);
            vm.prank(a);
            unb.approve(address(rc), type(uint256).max);
            for (uint256 j; j < coins.length; ++j) {
                vm.prank(a);
                IERC20(coins[j]).approve(address(rc), type(uint256).max);
            }
        }
        vm.prank(stranger);
        unb.approve(address(rc), type(uint256).max);
    }

    /// @dev The handler owns the test UNB, so it funds wallets through the faucet and counts what it minted.
    function _fund(address who, uint256 amount) private {
        unb.faucet(who, amount);
        minted += amount;
    }

    function buy(uint256 actorSeed, uint256 coinSeed, uint256 amount) external {
        address a = actors[actorSeed % actors.length];
        address coin = coins[coinSeed % coins.length];
        if (rc.stateOf(coin) != CoinState.Trading) return;
        amount = bound(amount, 1, 120_000_000 ether);
        _fund(a, amount);
        uint256 before = unb.balanceOf(a);
        vm.prank(a);
        try rc.buy(coin, amount, 0, vm.getBlockTimestamp(), a) {
            paidIn += before - unb.balanceOf(a);
        } catch {}
        ++calls;
    }

    function sell(uint256 actorSeed, uint256 coinSeed, uint256 share) external {
        address a = actors[actorSeed % actors.length];
        address coin = coins[coinSeed % coins.length];
        uint256 held = IERC20(coin).balanceOf(a);
        if (held == 0 || rc.stateOf(coin) != CoinState.Trading) return;
        uint256 n = bound(share, 1, held);
        uint256 before = unb.balanceOf(a);
        vm.prank(a);
        try rc.sell(coin, n, 0, vm.getBlockTimestamp(), a) {
            paidOut += unb.balanceOf(a) - before;
        } catch {}
        ++calls;
    }

    function wait(uint256 dt) external {
        vm.warp(vm.getBlockTimestamp() + bound(dt, 0, 1 days));
    }

    function donate(uint256 coinSeed, uint256 unbAmount, uint256 coinShare) external {
        unbAmount = bound(unbAmount, 0, 1_000_000 ether);
        _fund(donor, unbAmount);
        vm.prank(donor);
        unb.transfer(address(rc), unbAmount);
        donatedUnb += unbAmount;
        // A holder gives coins to the curve contract unasked.
        address coin = coins[coinSeed % coins.length];
        address a = actors[coinSeed % actors.length];
        uint256 n = bound(coinShare, 0, IERC20(coin).balanceOf(a));
        vm.prank(a);
        IERC20(coin).transfer(address(rc), n);
        donatedCoins[coin] += n;
    }

    function withdrawFees() external {
        uint256 owed = rc.feesOf(platform);
        if (owed == 0) return;
        vm.prank(platform);
        rc.withdrawFees();
        feesWithdrawn += owed;
    }

    function graduate(uint256 coinSeed) external {
        address coin = coins[coinSeed % coins.length];
        if (rc.stateOf(coin) != CoinState.SoldOut) return;
        graduation.setMode(MockGraduation.Mode.Ok);
        rc.graduate(coin);
    }

    function breakGraduation(bool on) external {
        graduation.setMode(on ? MockGraduation.Mode.Revert : MockGraduation.Mode.Ok);
    }

    /// The stranger calls one function with random arguments; nobody else's coins, UNB or fees may fall.
    function stranger_(uint256 which, uint256 coinSeed, uint256 amount, address to) external {
        address coin = coins[coinSeed % coins.length];
        // Sending to the curve contract or the pool is a donation, booked by `donate`; here it goes to the stranger.
        if (to == address(rc) || to == address(graduation)) to = stranger;
        amount = bound(amount, 0, 10_000_000 ether);
        _fund(stranger, amount);
        uint256[] memory before = _holdings();
        uint256 feesBefore = rc.feesOf(platform);
        uint256 strangerUnb = unb.balanceOf(stranger);
        uint256 toUnb = unb.balanceOf(to);
        vm.startPrank(stranger);
        which = which % 7;
        if (which == 0) {
            try rc.buy(coin, amount, 0, vm.getBlockTimestamp(), to) {} catch {}
        }
        if (which == 1) {
            try rc.sell(coin, amount, 0, vm.getBlockTimestamp(), to) {} catch {}
        }
        if (which == 2) {
            try rc.graduate(coin) {} catch {}
        }
        if (which == 3) {
            try rc.graduateFromTrade(coin) {} catch {}
        }
        if (which == 4) {
            try rc.withdrawFees() {} catch {}
        }
        if (which == 5) {
            try rc.launch(bytes32(amount), amount, 0, vm.getBlockTimestamp(), to) {} catch {}
        }
        if (which == 6) {
            try unb.transferFrom(actors[amount % actors.length], stranger, 1) {} catch {}
        }
        vm.stopPrank();
        if (which == 0) paidIn += strangerUnb - unb.balanceOf(stranger);
        if (which == 1) paidOut += unb.balanceOf(to) - toUnb;
        uint256[] memory afterwards = _holdings();
        for (uint256 i; i < before.length; ++i) {
            // A stranger's own purchase may raise another's coins; it may never lower anything.
            if (afterwards[i] < before[i]) strangerHurtSomeone = true;
        }
        if (rc.feesOf(platform) < feesBefore) strangerHurtSomeone = true;
        ++calls;
    }

    function _holdings() private view returns (uint256[] memory h) {
        h = new uint256[](actors.length * (1 + coins.length));
        uint256 k;
        for (uint256 i; i < actors.length; ++i) {
            h[k++] = unb.balanceOf(actors[i]);
            for (uint256 j; j < coins.length; ++j) {
                h[k++] = IERC20(coins[j]).balanceOf(actors[i]);
            }
        }
    }

    function coinCount() external view returns (uint256) {
        return coins.length;
    }

    function actorCount() external view returns (uint256) {
        return actors.length;
    }
}

/// @notice Brief Part 3 items 1, 7 and 23 as invariants, named as the Quint model names them where it has them.
/// forge-config: default.invariant.runs = 64
/// forge-config: default.invariant.depth = 120
contract RouteCoinsInvariantsTest is CoinsBase {
    CoinsHandler private h;
    address[] private _coins;
    uint256 private _setupIn; // UNB the launches took, before the handler's books start
    uint256 private _k0;

    function setUp() public override {
        super.setUp();
        (address c1,) = _launch(lister, ENTRY, 300_000 ether);
        (address c2,) = _launch(lister2, ENTRY2, 30_000 ether);
        _setupIn = 330_000 ether;
        _coins.push(c1);
        _coins.push(c2);
        _k0 = VIRTUAL_UNB * (SUPPLY + rc.VIRTUAL_COINS());
        h = new CoinsHandler(rc, unb, graduation, platform, _coins);
        unb.transferOwnership(address(h)); // the handler funds its actors through the faucet
        targetContract(address(h));
        excludeSender(address(rc));
    }

    /// `coin.curve`: every UNB a buyer paid in, less what sellers were paid, is in a curve, a graduated pool, the fee
    /// account (or withdrawn from it) or burned. Donations sit beside the books and are nobody's.
    function invariant_unb_is_conserved() public view {
        uint256 inCurves;
        uint256 seeded;
        for (uint256 i; i < _coins.length; ++i) {
            (uint256 u,) = _reserves(_coins[i]);
            inCurves += u;
            seeded += graduation.poolUnb(_coins[i]); // seeded, then moved by pool trades routed through RouteCoins
        }
        uint256 burned = _setupMinted() + h.minted() - unb.totalSupply();
        assertEq(
            _setupIn + h.paidIn() - h.paidOut(), inCurves + seeded + rc.feesOf(platform) + h.feesWithdrawn() + burned
        );
        assertEq(unb.balanceOf(address(rc)), inCurves + rc.feesOf(platform) + h.donatedUnb());
        assertEq(unb.balanceOf(address(graduation)), seeded);
    }

    /// The model's `coin_supply_is_fixed`: a coin's supply is the same wherever its coins are, and the curve holds
    /// exactly its reserve and what was donated to it.
    function invariant_coin_supply_is_fixed() public view {
        for (uint256 i; i < _coins.length; ++i) {
            IERC20 c = IERC20(_coins[i]);
            (uint256 onCurve) = _coinReserve(_coins[i]);
            assertEq(c.totalSupply(), SUPPLY);
            assertEq(c.balanceOf(address(rc)), onCurve + h.donatedCoins(_coins[i]));
            uint256 held = c.balanceOf(lister) + c.balanceOf(lister2) + c.balanceOf(address(rc))
                + c.balanceOf(address(graduation));
            for (uint256 j; j < h.actorCount(); ++j) {
                held += c.balanceOf(h.actors(j));
            }
            held += c.balanceOf(h.stranger());
            assertLe(held, SUPPLY);
            if (rc.stateOf(_coins[i]) == CoinState.Graduated) assertEq(onCurve, 0);
        }
    }

    /// The model's `every_curve_can_pay_its_holders`: selling every circulating coin of a trading coin at once,
    /// with no cap, returns no more than the curve's real UNB. So the cap `coin.curve` names never has to bind.
    function invariant_every_curve_can_pay_its_holders() public view {
        for (uint256 i; i < _coins.length; ++i) {
            address coin = _coins[i];
            if (rc.stateOf(coin) != CoinState.Trading) continue;
            (uint256 u, uint256 c) = _reserves(coin);
            uint256 circulating = SUPPLY - c;
            uint256 gross = (u + VIRTUAL_UNB) * circulating / (c + rc.VIRTUAL_COINS() + circulating);
            assertLe(gross, u);
        }
    }

    /// Rounding never lets the curve's effective product fall below its opening one.
    function invariant_the_curve_product_never_falls() public view {
        for (uint256 i; i < _coins.length; ++i) {
            if (rc.stateOf(_coins[i]) == CoinState.Graduated) continue;
            (uint256 ur, uint256 cr) = _effective(_coins[i]);
            assertGe(ur * cr, _k0);
        }
    }

    /// Brief Part 3 item 23: no call a stranger makes lowers another wallet's coins, UNB or accrued fees.
    function invariant_no_stranger_lowers_anothers_holdings() public view {
        assertFalse(h.strangerHurtSomeone());
    }

    /// A sold-out coin holds exactly its held-back coins until it graduates.
    function invariant_a_sold_out_curve_holds_only_the_held_back_coins() public view {
        for (uint256 i; i < _coins.length; ++i) {
            if (rc.stateOf(_coins[i]) == CoinState.SoldOut) assertEq(_coinReserve(_coins[i]), rc.HELD());
        }
    }

    function _coinReserve(address coin) private view returns (uint256 c) {
        (, c) = _reserves(coin);
    }

    function _setupMinted() private view returns (uint256) {
        return _minted;
    }
}
