// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {Merkle} from "../utils/Merkle.sol";

/// Drives Settlement and its pool the ways the network does: payers deposit and withdraw, a sponsor grants the payer
/// fee credit, agents' lines are claimed (drawing on the credit first, with withholding into bonds that start empty), wallets top up and unbond, earnings vest and are withdrawn, quiet
/// epochs pass, and third parties trade and provide liquidity in the pool between all of it.
contract SettlementHandler is Test {
    uint64 constant EPOCH = 1 days;
    uint256 constant AGENT_PK = 0xA11CE;

    LeanSettlement public s;
    UNB public unb;
    USDC public usdc;
    UnbPool public pool;
    address public agent;
    /// One USDC in the test USDC's own units: amounts below are written in whole USDC and scaled by it.
    uint256 immutable ONE;

    address public payer = makeAddr("inv-payer");
    address public trader = makeAddr("inv-trader");
    address public lp = makeAddr("inv-lp");
    address public sponsor = makeAddr("inv-sponsor");
    /// Every wallet that can hold a bond or earn: three contributors (two start empty), two holders, and a seeder that
    /// serves bodies but never holds a route on chain (R7.3).
    address[6] public wallets;
    bytes32[3] public entries;
    string[3] public domains = ["a.example", "b.example", "c.example"];

    /// The next unused line index under the current epoch's vouchers.
    mapping(uint64 => uint256) private _nextIndex;
    uint256 public claims;
    uint256 public withheldClaims;
    /// Lines whose named servers included the payer or its agent key, and lines a seeder with no hold record served.
    uint256 public selfNamed;
    uint256 public seeded;
    /// The most gas a withdrawal of vested earnings took, and whether one ever took a claim still vesting.
    uint256 public maxWithdrawGas;
    bool public tookVesting;
    /// The fee credit granted the payer in all, what claims drew from it, and how many claims drew on it. A claim that
    /// drew credit other than first, or a withdrawal that moved any, is recorded as a breach.
    uint256 public creditGranted;
    uint256 public creditSpent;
    uint256 public creditClaims;
    bool public creditMisspent;
    bool public withdrawalTookCredit;

    constructor(LeanSettlement s_, UNB unb_, USDC usdc_, UnbPool pool_) {
        (s, unb, usdc, pool) = (s_, unb_, usdc_, pool_);
        ONE = 10 ** usdc_.decimals();
        agent = vm.addr(AGENT_PK);
        string[6] memory names = ["inv-c0", "inv-c1", "inv-c2", "inv-h0", "inv-h1", "inv-seeder"];
        for (uint256 i; i < 6; ++i) {
            wallets[i] = makeAddr(names[i]);
            _approveAll(wallets[i]);
        }
        _approveAll(payer);
        _approveAll(trader);
        _approveAll(lp);
        _approveAll(sponsor);
    }

    function _approveAll(address a) private {
        vm.startPrank(a);
        usdc.approve(address(s), type(uint256).max);
        unb.approve(address(s), type(uint256).max);
        usdc.approve(address(pool), type(uint256).max);
        unb.approve(address(pool), type(uint256).max);
        vm.stopPrank();
    }

    /// Called once by the test: lists the three entries, has the holders hold them, and fills one contributor's bond.
    function open() external {
        for (uint256 i; i < 3; ++i) {
            entries[i] = keccak256(abi.encode("inv-entry", i));
            vm.startPrank(wallets[i]);
            s.setFee(ONE);
            s.listEntry(entries[i], domains[i], "a route");
            vm.stopPrank();
            for (uint256 h = 3; h < 5; ++h) {
                vm.prank(wallets[h]);
                s.holdRoute(entries[i]);
            }
        }
        (,, uint256 target,,,) = s.bondOf(wallets[0]);
        unb.faucet(wallets[0], target);
        vm.prank(wallets[0]);
        s.postBond(target);
        usdc.faucet(payer, 10_000 * ONE);
        vm.prank(payer);
        s.deposit(10_000 * ONE);
        vm.prank(payer);
        s.authorizeAgent(agent, type(uint128).max, 0);
    }

    // ─────────────────────────────────────────── actions

    function deposit(uint256 amount) external {
        amount = bound(amount, 1, 5_000 * ONE);
        usdc.faucet(payer, amount);
        vm.prank(payer);
        s.deposit(amount);
    }

    function requestWithdraw(uint256 amount) external {
        uint256 room = s.spendable(payer);
        if (room == 0) return;
        uint256 credit = s.creditOf(payer);
        vm.prank(payer);
        s.requestWithdraw(bound(amount, 1, room));
        if (s.creditOf(payer) != credit) withdrawalTookCredit = true;
    }

    function withdraw() external {
        (, uint256 pending, uint64 at) = s.account(payer);
        if (pending == 0 || s.epoch() < at) return;
        uint256 credit = s.creditOf(payer);
        vm.prank(payer);
        s.withdraw();
        if (s.creditOf(payer) != credit) withdrawalTookCredit = true;
    }

    /// The sponsor puts fee credit in for the payer, as the platform does for a new owner.
    function grantCredit(uint256 amount) external {
        amount = bound(amount, 1, 500 * ONE);
        usdc.faucet(sponsor, amount);
        vm.prank(sponsor);
        s.grantCredit(payer, amount);
        creditGranted += amount;
    }

    /// Claims `n` lines in one batch under a fresh running voucher: each on a random entry, of a random amount, served
    /// by a random set of servers: the holders, the seeder that holds nothing, and the payer or its agent naming
    /// themselves. Lines the deposit can't cover are left out.
    function claim(uint256 seed, uint256 n) external {
        n = bound(n, 1, 8);
        uint64 e = s.epoch();
        (uint256 balance,,) = s.account(payer);
        uint256 credit = s.creditOf(payer);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](n);
        uint256 total;
        uint256 k;
        for (uint256 i; i < n; ++i) {
            uint256 r = uint256(keccak256(abi.encode(seed, i)));
            uint256 amount = bound(r >> 128, 1, 200 * ONE);
            if (total + amount > balance + credit) break;
            address[] memory hs = new address[]((r >> 8) % 3);
            for (uint256 h; h < hs.length; ++h) {
                uint256 pick = (r >> (16 + 3 * h)) % 5;
                hs[h] = pick < 3 ? wallets[3 + pick] : pick == 3 ? payer : agent;
                if (pick >= 3) selfNamed += 1;
                if (pick == 2) seeded += 1;
            }
            ls[k++] = LeanSettlement.Line(_nextIndex[e]++, entries[r % 3], amount, true, hs);
            total += amount;
        }
        if (k == 0) return;
        assembly ("memory-safe") {
            mstore(ls, k)
        }
        bytes32[] memory leaves = new bytes32[](k);
        for (uint256 i; i < k; ++i) {
            leaves[i] = s.lineLeaf(ls[i]);
        }
        LeanSettlement.Voucher memory v =
            LeanSettlement.Voucher(payer, agent, e, s.claimedOf(payer, agent, e) + total, Merkle.root(leaves));
        (uint8 sv, bytes32 sr, bytes32 ss) = vm.sign(AGENT_PK, s.voucherDigest(v));
        bytes memory sig = abi.encodePacked(sr, ss, sv);
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](k);
        bytes[] memory sigs = new bytes[](k);
        bytes32[][] memory proofs = new bytes32[][](k);
        for (uint256 i; i < k; ++i) {
            (vs[i], sigs[i], proofs[i]) = (v, sig, Merkle.proof(leaves, i));
        }
        uint256 before = _contributorsFilled();
        s.claimBatch(vs, sigs, ls, proofs);
        claims += 1;
        // The credit pays first, the deposit the rest.
        uint256 fromCredit = total < credit ? total : credit;
        (uint256 after_,,) = s.account(payer);
        if (s.creditOf(payer) != credit - fromCredit || after_ != balance - (total - fromCredit)) creditMisspent = true;
        creditSpent += fromCredit;
        if (fromCredit != 0) creditClaims += 1;
        if (_contributorsFilled() > before) withheldClaims += 1;
    }

    function _contributorsFilled() private view returns (uint256 sum) {
        for (uint256 i; i < 3; ++i) {
            (uint256 f,,,,,) = s.bondOf(wallets[i]);
            sum += f;
        }
    }

    function topUp(uint256 who, uint256 amount) external {
        address w = wallets[who % 6];
        amount = bound(amount, 1, 20 ether);
        unb.faucet(w, amount);
        vm.prank(w);
        s.postBond(amount);
    }

    function requestUnbond(uint256 who, uint256 amount) external {
        address w = wallets[who % 6];
        (uint256 f,, uint256 t,,,) = s.bondOf(w);
        if (f <= t) return;
        vm.prank(w);
        try s.requestUnbond(bound(amount, 1, f - t)) {} catch {} // the target may move up as the request folds it
    }

    function unbond(uint256 who) external {
        address w = wallets[who % 6];
        (,,,, uint256 unbonding, uint64 at) = s.bondOf(w);
        if (unbonding == 0 || s.epoch() < at) return;
        vm.prank(w);
        s.unbond();
    }

    function withdrawVested(uint256 who) external {
        address w = wallets[who % 6];
        if (s.vestedOf(w) == 0) return;
        uint256 vesting = s.vestingOf(w);
        vm.prank(w);
        uint256 g = gasleft();
        s.withdrawVested();
        g -= gasleft();
        if (g > maxWithdrawGas) maxWithdrawGas = g;
        if (s.vestingOf(w) != vesting || s.vestedOf(w) != 0) tookVesting = true;
    }

    /// Epochs pass with nobody claiming: prices fall, φ ages, vesting and unbonding mature.
    function quiet(uint256 epochs) external {
        vm.warp(block.timestamp + bound(epochs, 1, 20) * EPOCH);
    }

    /// A third party trades the pool either way, moving the price the next withholding swaps at.
    function trade(bool buyUnb, uint256 amount) external {
        if (buyUnb) {
            amount = bound(amount, 1, pool.reserveUsdc() / 4 + 1);
            usdc.faucet(trader, amount);
            vm.prank(trader);
            try pool.swapUsdcForUnb(amount, 0, trader) {} catch {}
        } else {
            amount = bound(amount, 1, pool.reserveUnb() / 4 + 1);
            unb.faucet(trader, amount);
            vm.prank(trader);
            try pool.swapUnbForUsdc(amount, 0, trader) {} catch {}
        }
    }

    function addLiquidity(uint256 amount) external {
        amount = bound(amount, ONE, 100_000 * ONE);
        usdc.faucet(lp, amount);
        unb.faucet(lp, amount * pool.reserveUnb() / pool.reserveUsdc() + 1);
        vm.prank(lp);
        try pool.addLiquidity(amount, type(uint256).max, 0, lp) {} catch {}
    }

    function removeLiquidity(uint256 shares) external {
        uint256 mine = pool.balanceOf(lp);
        if (mine == 0) return;
        vm.prank(lp);
        pool.removeLiquidity(bound(shares, 1, mine), 0, 0, lp);
    }

    // ─────────────────────────────────────────── what the contract owes

    function bonded() external view returns (uint256 sum) {
        for (uint256 i; i < 6; ++i) {
            (uint256 f,,,, uint256 unbonding,) = s.bondOf(wallets[i]);
            sum += f + unbonding;
        }
    }

    function owedUsdc() external view returns (uint256 sum) {
        (sum,,) = s.account(payer);
        sum += s.creditOf(payer);
        for (uint256 i; i < 3; ++i) {
            sum += s.escrow(keccak256(bytes(domains[i])));
        }
        for (uint256 i; i < 6; ++i) {
            sum += s.vestingOf(wallets[i]) + s.vestedOf(wallets[i]);
        }
    }

    /// What the payer and its agent key were credited: nothing, however often a line named them as its server.
    function selfEarned() external view returns (uint256) {
        return s.vestingOf(payer) + s.vestedOf(payer) + s.vestingOf(agent) + s.vestedOf(agent);
    }
}

contract SettlementInvariants is Test {
    /// The test USDC's decimals; `SettlementInvariantsSixDecimals` runs every invariant on Arc's 6.
    function _usdcDecimals() internal pure virtual returns (uint8) {
        return 18;
    }

    UNB unb;
    USDC usdc;
    UnbPool pool;
    LeanSettlement s;
    SettlementHandler h;

    function setUp() public {
        vm.warp(1_790_000_000);
        unb = new UNB();
        usdc = new USDC(_usdcDecimals());
        pool = new UnbPool(usdc, unb);
        // A pool a few thousand USDC deep, so claims and trades move it and some swaps are refused.
        uint256 one = 10 ** _usdcDecimals();
        usdc.faucet(address(this), 5_000 * one);
        unb.faucet(address(this), 5_000 ether);
        usdc.approve(address(pool), type(uint256).max);
        unb.approve(address(pool), type(uint256).max);
        pool.addLiquidity(5_000 * one, 5_000 ether, 0, address(this));
        s = new LeanSettlement(usdc, unb, 1 days, 2 ether, 10 ether, 30, makeAddr("inv-platform"), pool);
        h = new SettlementHandler(s, unb, usdc, pool);
        unb.transferOwnership(address(h));
        usdc.transferOwnership(address(h));
        h.open();
        targetContract(address(h));
        bytes4[] memory acts = new bytes4[](14);
        acts[0] = h.deposit.selector;
        acts[1] = h.requestWithdraw.selector;
        acts[2] = h.withdraw.selector;
        acts[3] = h.claim.selector;
        acts[4] = h.claim.selector; // claims are what this is about: weight them double
        acts[5] = h.topUp.selector;
        acts[6] = h.requestUnbond.selector;
        acts[7] = h.unbond.selector;
        acts[8] = h.withdrawVested.selector;
        acts[9] = h.quiet.selector;
        acts[10] = h.trade.selector;
        acts[11] = h.addLiquidity.selector;
        acts[12] = h.removeLiquidity.selector;
        acts[13] = h.grantCredit.selector;
        targetSelector(FuzzSelector(address(h), acts));
    }

    /// settlement-unb-covers-every-bond: the contract holds at least every wallet's filled bond and its unbonding.
    function invariant_settlementUnbCoversEveryBond() public view {
        assertGe(unb.balanceOf(address(s)), h.bonded());
    }

    /// settlement-usdc-equals-its-liabilities: the contract's USDC is exactly its deposits, fee credit, escrow and vesting. A
    /// withheld share leaves for the pool as it buys the bond, and the burn share leaves as it buys UNB to burn, so
    /// nothing is left over. (Only a transfer nobody asked for, which no call makes, could leave it above.)
    function invariant_settlementUsdcEqualsItsLiabilities() public view {
        assertEq(usdc.balanceOf(address(s)), h.owedUsdc());
    }

    /// credit-leaves-only-as-fees: every unit of fee credit granted is still the payer's credit or was spent on a fee,
    /// first, before the deposit; no withdrawal ever moved any.
    function invariant_creditLeavesOnlyAsFees() public view {
        assertEq(h.creditGranted(), s.creditOf(h.payer()) + h.creditSpent());
        assertFalse(h.creditMisspent());
        assertFalse(h.withdrawalTookCredit());
    }

    /// The pool's reserves are its balances: nothing Settlement does leaves it owed or owing.
    function invariant_poolReservesAreItsBalances() public view {
        assertEq(pool.reserveUsdc(), usdc.balanceOf(address(pool)));
        assertEq(pool.reserveUnb(), unb.balanceOf(address(pool)));
    }

    /// Settlement never leaves the pool an allowance to draw on later.
    function invariant_settlementLeavesThePoolNoAllowance() public view {
        assertEq(usdc.allowance(address(s), address(pool)), 0);
    }

    /// serving-share-pays-the-node-that-served: a payer never earns the serving share back by naming itself or its
    /// agent key. (Every other server's share is in `owedUsdc` through its vesting, so the USDC invariant above also
    /// shows a named seeder with no hold record is paid exactly what the split gives it.)
    function invariant_aPayerNeverEarnsTheServingShare() public view {
        assertEq(h.selfEarned(), 0);
    }

    /// vesting-stays-withdrawable: a withdrawal of vested earnings walks one bucket per vest epoch, whatever the
    /// history, and never takes a claim still vesting.
    function invariant_vestingStaysWithdrawable() public view {
        assertLt(h.maxWithdrawGas(), 300_000);
        assertFalse(h.tookVesting());
    }

    function afterInvariant() external view {
        // The run did what it is for: claims were made, and some of them swapped withheld USDC into a bond.
        assertGt(h.claims(), 0);
        assertGt(h.withheldClaims(), 0);
        // And lines named the seeder that holds nothing, and the payer or its agent naming themselves.
        assertGt(h.seeded(), 0);
        assertGt(h.selfNamed(), 0);
        // And claims drew on the fee credit.
        assertGt(h.creditClaims(), 0);
    }
}

/// Every invariant again, on a USDC of 6 decimals (Arc's own, as an ERC-20) beside UNB's 18.
contract SettlementInvariantsSixDecimals is SettlementInvariants {
    function _usdcDecimals() internal pure override returns (uint8) {
        return 6;
    }
}
