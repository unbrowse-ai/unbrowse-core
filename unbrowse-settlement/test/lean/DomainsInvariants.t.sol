// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {FixedDNSSEC} from "../../src/lean/dnssec/FixedDNSSEC.sol";
import {IUnbPool} from "../../src/lean/IUnbPool.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {TestZone} from "./fixtures/TestZone.sol";
import {IIdentityRegistry, Listings} from "../../src/lean/Listings.sol";
import {booksFor} from "../utils/Stakes.sol";

/// Drives domain proofs the ways the network does (R4.14): lines on two domains' routes are claimed, so their escrow
/// accrues or their site share is paid; DNSSEC proofs arrive for the first domain, naming one wallet or another; escrow
/// is released; and time passes between it all. The second domain has no DNSSEC, so nothing can prove it and its share
/// only accrues.
contract DomainsHandler is Test {
    uint64 constant EPOCH = 1 days;
    uint256 constant AGENT_PK = 0xA11CE;
    uint256 constant CONTRIB_PK = 0xC0;

    LeanSettlement public s;
    Domains public dm;
    UNB public unb;
    USDC public usdc;

    address public payer = makeAddr("dom-payer");
    address public agent;
    address public contributor;
    /// The two wallets a domain may be proven to.
    address[2] public owners = [makeAddr("dom-owner-0"), makeAddr("dom-owner-1")];
    string[2] public names = ["shop.example", "news.example"];
    bytes32[2] public entries;

    uint256 private _index;
    uint32 private _inception = 1;
    /// What each domain's escrow should hold: every site share claimed while it had no payee, less what was released.
    mapping(bytes32 => uint256) public escrowModel;
    /// A release that left anything in the escrow it released.
    bool public releaseLeftEscrow;
    uint256 public dnssecProofs;
    uint256 public releases;

    constructor(LeanSettlement s_, UNB unb_, USDC usdc_) {
        (s, unb, usdc) = (s_, unb_, usdc_);
        dm = s_.domains();
        agent = vm.addr(AGENT_PK);
        contributor = vm.addr(CONTRIB_PK);
    }

    function _signed(uint256 pk, bytes32 d) private pure returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 sg) = vm.sign(pk, d);
        return abi.encodePacked(r, sg, v);
    }

    /// `pk`'s wallet lists `route` for `site`, as every entry is listed: a signed listing under a posted root, shown.
    function _list(uint256 pk, string memory route, string memory site) private returns (bytes32 id) {
        Listings L = s.listings();
        Listings.Listing memory l = Listings.Listing(
            route, site, route, vm.toLowercase(vm.toString(vm.addr(pk))), 1, "", keccak256("terms")
        );
        bytes32 d = L.digest(l);
        bytes32 leaf = L.leafOf(d);
        s.postRoot(leaf);
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = Listings.Shown(l, _signed(pk, d), leaf, 0, new bytes32[](0));
        L.show(shown);
        id = L.entryIdOf(route);
    }

    /// Called once by the test: the payer's deposit and key, and the contributor's entry on each domain.
    function open() external {
        usdc.faucet(payer, 1_000_000e6);
        vm.startPrank(payer);
        usdc.approve(address(s), type(uint256).max);
        s.deposit(1_000_000e6);
        s.authorizeAgent(agent, type(uint128).max, 0);
        vm.stopPrank();
        for (uint256 i; i < 2; ++i) {
            entries[i] = _list(CONTRIB_PK, string.concat("dom-route-", vm.toString(i)), names[i]);
        }
        vm.prank(contributor);
        s.setFee(1e6);
    }

    // ─────────────────────────────────────────── actions

    function claim(uint256 which, uint256 amount) external {
        which %= 2;
        amount = bound(amount, 1e4, 100e6);
        bytes32 h = keccak256(bytes(names[which]));
        bool held = dm.payee(h) == address(0);
        uint64 e = s.epoch();
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(_index++, entries[which], amount, true, new address[](0), 0);
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        vs[0] = LeanSettlement.Voucher(payer, agent, e, s.claimedOf(payer, agent, e) + amount, 0, 0, s.lineLeaf(ls[0]));
        bytes[] memory sigs = new bytes[](1);
        sigs[0] = _signed(AGENT_PK, s.voucherDigest(vs[0]));
        bytes32[][] memory ps = new bytes32[][](1);
        ps[0] = new bytes32[](0);
        s.claimBatch(vs, sigs, ls, ps);
        if (held) escrowModel[h] += amount * 30 / 100;
    }

    /// A DNSSEC proof naming one of the owners, newer than the last, arrives (the verifier's answer is stood in for, so
    /// a proof can come at any time the run reaches). Only the first domain has DNSSEC.
    function dnssec(uint256 owner) external {
        vm.mockCall(dm.dnssec(), abi.encodeWithSelector(FixedDNSSEC.walletOf.selector), abi.encode(owners[owner % 2], _inception++));
        try dm.claimEscrow(names[0], "") {
            ++dnssecProofs;
        } catch {}
        vm.clearMockedCalls();
    }

    function release(uint256 which) external {
        which %= 2;
        bytes32 h = keccak256(bytes(names[which]));
        uint256 before = s.escrow(h);
        try dm.releaseEscrow(names[which]) {
            ++releases;
            uint256 left = s.escrow(h);
            if (left != 0) releaseLeftEscrow = true;
            escrowModel[h] -= before - left;
        } catch {}
    }

    function quiet(uint256 epochs) external {
        vm.roll(vm.getBlockNumber() + bound(epochs, 1, 20) * EPOCH);
    }

    // ─────────────────────────────────────────── what the invariants read

    function owedUsdc() external view returns (uint256 sum) {
        (uint256 balance,,) = s.account(payer);
        sum = balance + s.burnBuffer() + s.vestingOf(contributor) + s.vestedOf(contributor);
        for (uint256 i; i < 2; ++i) {
            sum += s.escrow(keccak256(bytes(names[i])));
        }
    }

    function escrowMatches() external view returns (bool) {
        for (uint256 i; i < 2; ++i) {
            bytes32 h = keccak256(bytes(names[i]));
            if (s.escrow(h) != escrowModel[h]) return false;
        }
        return true;
    }
}

contract DomainsInvariants is Test {
    UNB unb;
    USDC usdc;
    LeanSettlement s;
    DomainsHandler h;

    function setUp() public {
        vm.warp(1_790_000_000);
        vm.roll(1_790_000_000);
        unb = new UNB();
        usdc = new USDC(6);
        (RouteStakes books, Domains dm) = booksFor(address(this), 1 days, TestZone.anchors(), 14);
        s = new LeanSettlement(
            usdc, unb, 1 days, 30, makeAddr("dom-platform"), IUnbPool(address(0)), IIdentityRegistry(address(0)), books, dm, address(0)
        );
        h = new DomainsHandler(s, unb, usdc);
        unb.transferOwnership(address(h));
        usdc.transferOwnership(address(h));
        h.open();
        targetContract(address(h));
        bytes4[] memory acts = new bytes4[](5);
        acts[0] = h.claim.selector;
        acts[1] = h.claim.selector;
        acts[2] = h.dnssec.selector;
        acts[3] = h.release.selector;
        acts[4] = h.quiet.selector;
        targetSelector(FuzzSelector(address(h), acts));
    }

    /// usdc-conservation: with domain proofs in play, Settlement's USDC is still exactly its deposits, escrow, vesting
    /// and burn buffer: a release only moves escrow to its wallet, and a share paid to a wallet leaves at once.
    function invariant_settlementUsdcEqualsItsLiabilities() public view {
        assertEq(usdc.balanceOf(address(s)), h.owedUsdc());
    }

    /// Each domain's escrow is every site share claimed while it had no payee, less what was released.
    function invariant_escrowIsWhatAccruedLessWhatWasReleased() public view {
        assertTrue(h.escrowMatches());
    }

    /// A release pays a proven wallet the whole escrow, and Domains itself never holds a token.
    function invariant_aReleasePaysAllAndDomainsHoldsNothing() public view {
        assertFalse(h.releaseLeftEscrow());
        assertEq(unb.balanceOf(address(s.domains())), 0);
        assertEq(usdc.balanceOf(address(s.domains())), 0);
    }

    /// What the run reached, so a run that never proves or releases shows it.
    function afterInvariant() external {
        emit log_named_uint("dnssec proofs", h.dnssecProofs());
        emit log_named_uint("releases", h.releases());
    }
}
