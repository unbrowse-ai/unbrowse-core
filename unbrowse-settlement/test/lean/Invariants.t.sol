// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {Merkle} from "../utils/Merkle.sol";

/// Drives Settlement and its pool the ways the network does: payers deposit and withdraw, agents' lines are claimed
/// (with withholding into bonds that start empty), wallets top up and unbond, earnings vest and are withdrawn, quiet
/// epochs pass, and third parties trade and provide liquidity in the pool between all of it.
contract SettlementHandler is Test {
    uint64 constant EPOCH = 1 days;
    uint256 constant AGENT_PK = 0xA11CE;

    LeanSettlement public s;
    UNB public unb;
    USDC public usdc;
    UnbPool public pool;
    address public agent;

    address public payer = makeAddr("inv-payer");
    address public trader = makeAddr("inv-trader");
    address public lp = makeAddr("inv-lp");
    /// Every wallet that can hold a bond or earn: three contributors (two start empty) and two holders.
    address[5] public wallets;
    bytes32[3] public entries;
    string[3] public domains = ["a.example", "b.example", "c.example"];

    /// The next unused line index under the current epoch's vouchers.
    mapping(uint64 => uint256) private _nextIndex;
    uint256 public claims;
    uint256 public withheldClaims;

    constructor(LeanSettlement s_, UNB unb_, USDC usdc_, UnbPool pool_) {
        (s, unb, usdc, pool) = (s_, unb_, usdc_, pool_);
        agent = vm.addr(AGENT_PK);
        string[5] memory names = ["inv-c0", "inv-c1", "inv-c2", "inv-h0", "inv-h1"];
        for (uint256 i; i < 5; ++i) {
            wallets[i] = makeAddr(names[i]);
            _approveAll(wallets[i]);
        }
        _approveAll(payer);
        _approveAll(trader);
        _approveAll(lp);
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
            s.setFee(1 ether);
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
        usdc.faucet(payer, 10_000 ether);
        vm.prank(payer);
        s.deposit(10_000 ether);
        vm.prank(payer);
        s.authorizeAgent(agent, type(uint128).max, 0);
    }

    // ─────────────────────────────────────────── actions

    function deposit(uint256 amount) external {
        amount = bound(amount, 1, 5_000 ether);
        usdc.faucet(payer, amount);
        vm.prank(payer);
        s.deposit(amount);
    }

    function requestWithdraw(uint256 amount) external {
        uint256 room = s.spendable(payer);
        if (room == 0) return;
        vm.prank(payer);
        s.requestWithdraw(bound(amount, 1, room));
    }

    function withdraw() external {
        (, uint256 pending, uint64 at) = s.account(payer);
        if (pending == 0 || s.epoch() < at) return;
        vm.prank(payer);
        s.withdraw();
    }

    /// Claims `n` lines in one batch under a fresh running voucher: each on a random entry, of a random amount, served
    /// by a random set of the holders. Lines the deposit can't cover are left out.
    function claim(uint256 seed, uint256 n) external {
        n = bound(n, 1, 8);
        uint64 e = s.epoch();
        (uint256 balance,,) = s.account(payer);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](n);
        uint256 total;
        uint256 k;
        for (uint256 i; i < n; ++i) {
            uint256 r = uint256(keccak256(abi.encode(seed, i)));
            uint256 amount = bound(r >> 128, 1, 200 ether);
            if (total + amount > balance) break;
            address[] memory hs = new address[]((r >> 8) % 3);
            for (uint256 h; h < hs.length; ++h) {
                hs[h] = wallets[3 + ((r >> (16 + h)) & 1)];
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
        if (_contributorsFilled() > before) withheldClaims += 1;
    }

    function _contributorsFilled() private view returns (uint256 sum) {
        for (uint256 i; i < 3; ++i) {
            (uint256 f,,,,,) = s.bondOf(wallets[i]);
            sum += f;
        }
    }

    function topUp(uint256 who, uint256 amount) external {
        address w = wallets[who % 5];
        amount = bound(amount, 1, 20 ether);
        unb.faucet(w, amount);
        vm.prank(w);
        s.postBond(amount);
    }

    function requestUnbond(uint256 who, uint256 amount) external {
        address w = wallets[who % 5];
        (uint256 f,, uint256 t,,,) = s.bondOf(w);
        if (f <= t) return;
        vm.prank(w);
        try s.requestUnbond(bound(amount, 1, f - t)) {} catch {} // the target may move up as the request folds it
    }

    function unbond(uint256 who) external {
        address w = wallets[who % 5];
        (,,,, uint256 unbonding, uint64 at) = s.bondOf(w);
        if (unbonding == 0 || s.epoch() < at) return;
        vm.prank(w);
        s.unbond();
    }

    function withdrawVested(uint256 who) external {
        address w = wallets[who % 5];
        if (s.vestedOf(w) == 0) return;
        vm.prank(w);
        s.withdrawVested();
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
        amount = bound(amount, 1 ether, 100_000 ether);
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
        for (uint256 i; i < 5; ++i) {
            (uint256 f,,,, uint256 unbonding,) = s.bondOf(wallets[i]);
            sum += f + unbonding;
        }
    }

    function owedUsdc() external view returns (uint256 sum) {
        (sum,,) = s.account(payer);
        for (uint256 i; i < 3; ++i) {
            sum += s.escrow(keccak256(bytes(domains[i])));
        }
        for (uint256 i; i < 5; ++i) {
            sum += s.vestingOf(wallets[i]) + s.vestedOf(wallets[i]);
        }
    }
}

contract SettlementInvariants is Test {
    UNB unb;
    USDC usdc;
    UnbPool pool;
    LeanSettlement s;
    SettlementHandler h;

    function setUp() public {
        vm.warp(1_790_000_000);
        unb = new UNB();
        usdc = new USDC();
        pool = new UnbPool(usdc, unb);
        // A pool a few thousand USDC deep, so claims and trades move it and some swaps are refused.
        usdc.faucet(address(this), 5_000 ether);
        unb.faucet(address(this), 5_000 ether);
        usdc.approve(address(pool), type(uint256).max);
        unb.approve(address(pool), type(uint256).max);
        pool.addLiquidity(5_000 ether, 5_000 ether, 0, address(this));
        s = new LeanSettlement(usdc, unb, 1 days, 2 ether, 10 ether, 30, makeAddr("inv-platform"), pool);
        h = new SettlementHandler(s, unb, usdc, pool);
        unb.transferOwnership(address(h));
        usdc.transferOwnership(address(h));
        h.open();
        targetContract(address(h));
        bytes4[] memory acts = new bytes4[](13);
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
        targetSelector(FuzzSelector(address(h), acts));
    }

    /// settlement-unb-covers-every-bond: the contract holds at least every wallet's filled bond and its unbonding.
    function invariant_settlementUnbCoversEveryBond() public view {
        assertGe(unb.balanceOf(address(s)), h.bonded());
    }

    /// settlement-usdc-equals-its-liabilities: the contract's USDC is exactly its deposits, escrow and vesting. A
    /// withheld share leaves for the pool as it buys the bond, and the burn share leaves as it buys UNB to burn, so
    /// nothing is left over. (Only a transfer nobody asked for, which no call makes, could leave it above.)
    function invariant_settlementUsdcEqualsItsLiabilities() public view {
        assertEq(usdc.balanceOf(address(s)), h.owedUsdc());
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

    function afterInvariant() external view {
        // The run did what it is for: claims were made, and some of them swapped withheld USDC into a bond.
        assertGt(h.claims(), 0);
        assertGt(h.withheldClaims(), 0);
    }
}
