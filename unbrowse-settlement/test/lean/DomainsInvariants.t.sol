// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {PricedTerms} from "../utils/PricedTerms.sol";
import {Test} from "forge-std/Test.sol";
import {LeanStack} from "../utils/LeanStack.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {FixedDNSSEC} from "../../src/lean/dnssec/FixedDNSSEC.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {CoinFetch} from "../../src/coins/CoinFetch.sol";
import {TestZone} from "./fixtures/TestZone.sol";
import {IIdentityRegistry, Listings} from "../../src/lean/Listings.sol";

/// Drives domain proofs the ways the network does (R4.14): lines on two domains' routes are claimed, so their escrow
/// accrues or their site share is paid; DNSSEC proofs arrive for the first domain, naming one wallet or another; the
/// second domain has no DNSSEC and is never proven, so its share only accrues; escrow is released; and time passes
/// between it all.
contract DomainsHandler is Test {
    uint64 constant EPOCH = 1 days;
    uint256 constant AGENT_PK = 0xA11CE;
    uint256 constant CONTRIB_PK = 0xC0;

    LeanSettlement public s;
    Domains public dm;
    UNB public unb;
    USDC public usdc;
    CoinFetch public fetch;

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
    /// A release that left anything in the escrow, or one made before the wait was over.
    bool public releaseBroken;
    /// The route share of every line claimed: with no coin launched, CoinFetch owes it to the credited contributor.
    uint256 public routeModel;
    uint256 public dnssecProofs;
    uint256 public releases;
    uint256 public paidDirect;

    constructor(LeanSettlement s_, UNB unb_, USDC usdc_, CoinFetch fetch_) {
        (s, unb, usdc, fetch) = (s_, unb_, usdc_, fetch_);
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
        bytes memory t = PricedTerms.at(1e6);
        Listings.Listing memory l =
            Listings.Listing(route, site, route, vm.toLowercase(vm.toString(vm.addr(pk))), 1, "", keccak256(t));
        bytes32 d = L.digest(l);
        bytes32 leaf = L.leafOf(d);
        s.postRoot(leaf);
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = Listings.Shown(l, _signed(pk, d), leaf, 0, new bytes32[](0));
        L.show(shown, PricedTerms.each(shown, t));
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
        else ++paidDirect;
        routeModel += amount * 65 / 100;
    }

    /// A DNSSEC proof naming one of the owners, newer than the last, arrives (the verifier's answer is stood in for, so
    /// a proof can come at any time the run reaches).
    function dnssec(uint256 owner) external {
        // Only the first domain has DNSSEC, so the second is never proven and its share only accrues.
        vm.mockCall(
            dm.dnssec(),
            abi.encodeWithSelector(FixedDNSSEC.walletOf.selector),
            abi.encode(owners[owner % 2], _inception++)
        );
        try dm.claimEscrow(names[0], "") {
            ++dnssecProofs;
        } catch {}
        vm.clearMockedCalls();
    }

    function release(uint256 which) external {
        which %= 2;
        bytes32 h = keccak256(bytes(names[which]));
        uint256 before = s.escrow(h);
        (address w, uint64 releaseAt,) = dm.siteOf(names[which]);
        uint256 had = usdc.balanceOf(w);
        try dm.releaseEscrow(names[which]) {
            ++releases;
            if (s.escrow(h) != 0 || s.epoch() < releaseAt || usdc.balanceOf(w) != had + before) releaseBroken = true;
            escrowModel[h] = 0;
        } catch {}
    }

    function quiet(uint256 epochs) external {
        vm.roll(vm.getBlockNumber() + bound(epochs, 1, 20) * EPOCH);
    }

    // ─────────────────────────────────────────── what the invariants read

    function owedUsdc() external view returns (uint256 sum) {
        (uint256 balance,,) = s.account(payer);
        sum = balance + s.burnBuffer() + s.heldRoute();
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

    /// Whether the domain without DNSSEC is still unproven, with every share it earned in escrow.
    function unprovenHoldsItsShares() external view returns (bool) {
        (address w,,) = dm.siteOf(names[1]);
        bytes32 h = keccak256(bytes(names[1]));
        return w == address(0) && dm.payee(h) == address(0) && s.escrow(h) == escrowModel[h];
    }
}

contract DomainsInvariants is LeanStack {
    UNB unb;
    USDC usdc;
    LeanSettlement s;
    DomainsHandler h;

    function setUp() public {
        vm.warp(1_790_000_000);
        vm.roll(1_790_000_000);
        unb = new UNB();
        usdc = new USDC(6);
        UnbPool pool = new UnbPool(usdc, unb);
        (s,) = _deployLean(usdc, unb, pool, 1 days, TestZone.anchors(), 14, IIdentityRegistry(address(0)));
        h = new DomainsHandler(s, unb, usdc, coinFetch);
        unb.transferOwnership(address(h));
        usdc.transferOwnership(address(h));
        h.open();
        targetContract(address(h));
        bytes4[] memory acts = new bytes4[](6);
        acts[0] = h.claim.selector;
        acts[1] = h.claim.selector;
        acts[2] = h.dnssec.selector;
        acts[3] = h.release.selector;
        acts[4] = h.quiet.selector;
        acts[5] = h.quiet.selector;
        targetSelector(FuzzSelector(address(h), acts));
    }

    /// usdc-conservation: with domain proofs in play, Settlement's USDC is still exactly its deposits, escrow, held
    /// route shares and burn buffer: a release only moves escrow to its wallet, a share paid to a wallet leaves at
    /// once, and every route share has left for CoinFetch, which owes it to the contributor (no coin is launched).
    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 150
    function invariant_settlementUsdcEqualsItsLiabilities() public view {
        assertEq(usdc.balanceOf(address(s)), h.owedUsdc());
        assertEq(coinFetch.owedOf(h.contributor()), h.routeModel(), "65% of every line, owed to the contributor");
        assertEq(usdc.balanceOf(address(coinFetch)), h.routeModel(), "and held by CoinFetch");
    }

    /// Each domain's escrow is every site share claimed while it had no payee, less what was released.
    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 150
    function invariant_escrowIsWhatAccruedLessWhatWasReleased() public view {
        assertTrue(h.escrowMatches());
    }

    /// A release pays a proven wallet the whole escrow, never before its wait is over, and Domains itself never holds
    /// a token.
    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 150
    function invariant_aReleasePaysAllAndDomainsHoldsNothing() public view {
        assertFalse(h.releaseBroken());
        assertEq(unb.balanceOf(address(s.domains())), 0);
        assertEq(usdc.balanceOf(address(s.domains())), 0);
    }

    /// A domain with no DNSSEC proof is never paid: every share it earned waits in its escrow.
    /// forge-config: default.invariant.runs = 64
    /// forge-config: default.invariant.depth = 150
    function invariant_aDomainWithoutDnssecOnlyAccrues() public view {
        assertTrue(h.unprovenHoldsItsShares());
    }

    /// What the run reached, so a run that never proves, releases or pays a site directly shows it.
    function afterInvariant() external {
        emit log_named_uint("dnssec proofs", h.dnssecProofs());
        emit log_named_uint("releases", h.releases());
        emit log_named_uint("shares paid directly", h.paidDirect());
    }
}
