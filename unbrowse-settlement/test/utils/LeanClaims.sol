// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {LeanStack} from "./LeanStack.sol";
import {Merkle} from "./Merkle.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {Listings, IIdentityRegistry} from "../../src/lean/Listings.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {TestZone} from "../lean/fixtures/TestZone.sol";
import {PricedTerms} from "./PricedTerms.sol";

/// @notice A claim harness over the whole set (`LeanStack`): test tokens, a seeded stand-in UNB pool, listings shown
///         as the node shows them, deposits, agent keys, and signed receipt lines claimed in one batch.
abstract contract LeanClaims is LeanStack {
    uint64 internal constant EPOCH = 1 days; // in blocks (R1.28)
    uint64 internal constant ESCROW_WAIT = 14;

    UNB internal unb;
    USDC internal usdc;
    UnbPool internal pool;
    LeanSettlement internal s;
    Domains internal dm;
    address internal lp = makeAddr("lp");
    uint256 internal agentPk = 0xA11CE;
    address internal agent;
    address internal submitter = makeAddr("submitter");
    mapping(address => uint256) internal ownerKey;

    /// @notice The set on a `usdcDecimals` USDC, its UNB pool seeded with `poolUsdc` against `poolUnb`, a price window
    ///         old, so its steady quotes answer.
    function _setUpLean(uint8 usdcDecimals, uint256 poolUsdc, uint256 poolUnb) internal {
        _setUpTokens(usdcDecimals, poolUsdc, poolUnb);
        (s, dm) = _deployLean(usdc, unb, pool, EPOCH, TestZone.anchors(), ESCROW_WAIT, IIdentityRegistry(address(0)));
    }

    /// @notice The tokens and the seeded pool alone, for a test that deploys the rest itself.
    function _setUpTokens(uint8 usdcDecimals, uint256 poolUsdc, uint256 poolUnb) internal {
        vm.warp(TestZone.T);
        vm.roll(TestZone.T);
        unb = new UNB();
        usdc = new USDC(usdcDecimals);
        pool = new UnbPool(usdc, unb);
        usdc.faucet(lp, poolUsdc);
        unb.faucet(lp, poolUnb);
        vm.startPrank(lp);
        usdc.approve(address(pool), type(uint256).max);
        unb.approve(address(pool), type(uint256).max);
        pool.addLiquidity(poolUsdc, poolUnb, 0, lp);
        vm.stopPrank();
        vm.roll(vm.getBlockNumber() + 2 * 900);
        agent = vm.addr(agentPk);
    }

    /// @notice A wallet the tests hold the key of.
    function _wallet(string memory name) internal returns (address w) {
        uint256 pk = uint256(keccak256(bytes(name)));
        w = vm.addr(pk);
        ownerKey[w] = pk;
        vm.label(w, name);
    }

    /// @notice `who` signs a listing of `content` for `domain` at `price`, a root holding it is posted, and it is shown,
    ///         which credits its entry to `who` at that price (`LeanSettlement.priceAt`). Returns the entry's id.
    function _list(address who, string memory content, string memory domain, uint256 price) internal returns (bytes32) {
        Listings L = s.listings();
        bytes memory t = PricedTerms.at(price);
        Listings.Listing memory l =
            Listings.Listing(content, domain, content, vm.toLowercase(vm.toString(who)), 1, "", keccak256(t));
        bytes32 d = L.digest(l);
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(ownerKey[who], d);
        bytes32 leaf = L.leafOf(d);
        s.postRoot(leaf);
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = Listings.Shown(l, abi.encodePacked(r, ss, v), leaf, 0, new bytes32[](0));
        L.show(shown, PricedTerms.each(shown, t));
        return L.entryIdOf(content);
    }

    function _deposit(address who, uint256 amount) internal {
        usdc.faucet(who, amount);
        vm.startPrank(who);
        usdc.approve(address(s), amount);
        s.deposit(amount);
        vm.stopPrank();
    }

    function _authorize(address payer, address key, uint256 cap) internal {
        vm.prank(payer);
        s.authorizeAgent(key, cap, 0);
    }

    /// @notice A receipt line served by `server` (none when zero).
    function _line(uint256 index, bytes32 entryId, uint256 amount, bool passed, address server)
        internal
        pure
        returns (LeanSettlement.Line memory l)
    {
        address[] memory h = new address[](server == address(0) ? 0 : 1);
        if (server != address(0)) h[0] = server;
        l = LeanSettlement.Line(index, entryId, amount, passed, h, 0);
    }

    function _leaf(LeanSettlement.Line memory l) internal pure returns (bytes32) {
        return keccak256(
            bytes.concat(
                keccak256(
                    abi.encode(l.index, l.entryId, l.amount, l.passed, keccak256(abi.encodePacked(l.holders)), l.bounty)
                )
            )
        );
    }

    /// @notice One voucher of `payer`'s, signed by key `pk` for this epoch, over `ls` (its totals counting every line),
    ///         and the batch claiming every line under it.
    struct Batch {
        LeanSettlement.Voucher[] vs;
        bytes[] sigs;
        LeanSettlement.Line[] ls;
        bytes32[][] ps;
    }

    /// @dev What each (payer, key, epoch) voucher stream has signed so far: a later voucher carries it forward, as an
    ///      agent's running voucher does (R3.13).
    mapping(bytes32 => uint256) internal _signedTotal;
    mapping(bytes32 => uint64) internal _signedLines;
    mapping(bytes32 => uint64) internal _signedPassed;

    function _batch(address payer, uint256 pk, LeanSettlement.Line[] memory ls) internal returns (Batch memory b) {
        uint256 n = ls.length;
        bytes32[] memory leaves = new bytes32[](n);
        for (uint256 i; i < n; ++i) {
            leaves[i] = _leaf(ls[i]);
        }
        (LeanSettlement.Voucher memory v, bytes memory sig) = _voucherOver(payer, pk, ls, Merkle.root(leaves));
        b.vs = new LeanSettlement.Voucher[](n);
        b.sigs = new bytes[](n);
        b.ls = ls;
        b.ps = new bytes32[][](n);
        for (uint256 i; i < n; ++i) {
            (b.vs[i], b.sigs[i], b.ps[i]) = (v, sig, Merkle.proof(leaves, i));
        }
    }

    /// @notice A voucher of `payer`'s for this epoch over `ls` under `root`, its totals counting every line, signed by
    ///         key `pk`.
    function _voucherOver(address payer, uint256 pk, LeanSettlement.Line[] memory ls, bytes32 root)
        internal
        returns (LeanSettlement.Voucher memory v, bytes memory sig)
    {
        bytes32 k = keccak256(abi.encode(payer, vm.addr(pk), s.epoch()));
        uint256 total = _signedTotal[k];
        uint64 passed = _signedPassed[k];
        for (uint256 i; i < ls.length; ++i) {
            total += ls[i].amount;
            if (ls[i].passed) ++passed;
        }
        uint64 lines = _signedLines[k] + uint64(ls.length);
        (_signedTotal[k], _signedLines[k], _signedPassed[k]) = (total, lines, passed);
        v = LeanSettlement.Voucher(payer, vm.addr(pk), s.epoch(), total, lines, passed, root);
        (uint8 sv, bytes32 r, bytes32 ss) = vm.sign(pk, s.voucherDigest(v));
        sig = abi.encodePacked(r, ss, sv);
    }

    /// @notice Claims every line of `b` in one call, from `submitter`.
    function _claim(Batch memory b) internal {
        vm.prank(submitter);
        s.claimBatch(b.vs, b.sigs, b.ls, b.ps);
    }

    /// @notice Claims `ls`, signed by the harness's agent for `payer`, in one call.
    function _claimLines(address payer, LeanSettlement.Line[] memory ls) internal {
        _claim(_batch(payer, agentPk, ls));
    }

    function _one(LeanSettlement.Line memory l) internal pure returns (LeanSettlement.Line[] memory ls) {
        ls = new LeanSettlement.Line[](1);
        ls[0] = l;
    }

    /// @notice The credited contributor of `entryId` launches its coin with `unbIn` UNB.
    function _launch(bytes32 entryId, address contributor, uint256 unbIn) internal returns (address coin) {
        unb.faucet(contributor, unbIn);
        vm.startPrank(contributor);
        unb.approve(address(coins), unbIn);
        (coin,) = coins.launch(entryId, unbIn, 0, block.timestamp, contributor);
        vm.stopPrank();
    }
}
