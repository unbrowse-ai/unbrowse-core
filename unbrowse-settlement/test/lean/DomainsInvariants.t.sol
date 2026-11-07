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

/// Drives domain proofs the ways the network does (R4.14, R4.15): lines on two domains' routes are claimed, so their
/// escrow accrues or their site share is paid; anyone asks for a domain by HTTP witnesses, who answer honestly or not,
/// some not at all; anyone pays for re-checks; DNSSEC proofs arrive, naming one wallet or another; escrow is released;
/// witnesses unbond, pledge again and leave; and time passes between it all.
///
/// Whether a witness's stake counts (R6.27) is RouteStakes' rule, tested with it; here `heldOn` is stood in for, so a
/// witness's own stake counts in full while it holds it (`ownCounted` still caps it at its own part of its bond), and
/// the run exercises what Domains does with it: the stake-weighted draw, answer deposits off the pledge, and USDC
/// request deposits and fees (spec §85 item 6).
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
    address public requester = makeAddr("dom-requester");
    address public challenger = makeAddr("dom-challenger");
    /// The two wallets a domain may be asked for, or proven to.
    address[2] public owners = [makeAddr("dom-owner-0"), makeAddr("dom-owner-1")];
    string[2] public names = ["shop.example", "news.example"];
    bytes32[2] public entries;
    address[12] public witnesses;
    uint256[12] internal _witnessPks;

    uint256 private _index;
    uint32 private _inception = 1;
    /// What each domain's escrow should hold: every site share claimed while it had no payee, less what was released.
    mapping(bytes32 => uint256) public escrowModel;
    /// A release to an HTTP-bound wallet that left the escrow other than the backlog, or touched it.
    bool public backlogMoved;
    /// The UNB deposits of rounds still open, which Domains holds.
    uint256 public openDeposits;
    /// The USDC deposits of rounds still open, which Domains holds.
    uint256 public openUsdc;
    /// The witness pledge at the start (R4.15 item 2).
    uint256 constant PLEDGE = 10 ether;
    uint256 public binds;
    uint256 public overturns;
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

    /// Called once by the test: the payer's deposit and key, the contributor's entry on each domain, and twelve
    /// witnesses, each listed, bonded to its base and enlisted: enough that a re-check finds five fresh ones.
    function open() external {
        _counting();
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
        for (uint256 i; i < 12; ++i) {
            _witnessPks[i] = 0x1000 + i;
            address w = vm.addr(_witnessPks[i]);
            witnesses[i] = w;
            _list(_witnessPks[i], string.concat("dom-witness-", vm.toString(i)), "w.example");
            // Its bond: stake on its own route (spec §85), pledged in full.
            unb.faucet(w, PLEDGE);
            vm.startPrank(w);
            unb.approve(address(s), type(uint256).max);
            s.stakes().stakeOn(_routeOf(i), PLEDGE);
            dm.enlist(PLEDGE, _routes(i));
            unb.approve(address(dm), type(uint256).max);
            vm.stopPrank();
            // UNB of its own for its answer deposits, apart from the bond.
            unb.faucet(w, 10 * dm.answerDeposit(PLEDGE));
        }
        _fund(requester);
        _fund(challenger);
    }

    /// Stands in for R6.27: every wallet's stake on a route counts, up to what it holds.
    function _counting() private {
        vm.mockCall(address(s.stakes()), abi.encodeWithSelector(RouteStakes.heldOn.selector), abi.encode(PLEDGE));
    }

    function _routes(uint256 i) private pure returns (bytes32[] memory rs) {
        rs = new bytes32[](1);
        rs[0] = _routeOf(i);
    }

    function _routeOf(uint256 i) private pure returns (bytes32) {
        return keccak256(abi.encodePacked("unbrowse/entry/", string.concat("dom-witness-", vm.toString(i))));
    }

    function _fund(address who) private {
        unb.faucet(who, 1_000_000 ether);
        usdc.faucet(who, 1_000_000e6);
        vm.startPrank(who);
        unb.approve(address(dm), type(uint256).max);
        usdc.approve(address(dm), type(uint256).max);
        vm.stopPrank();
    }

    /// Frees what can be freed, as any node would: every bound request that has seasoned or lost its binding.
    function _tidy() private {
        uint256 bonds = _bonds();
        for (uint256 id = 1; id <= dm.rounds(); ++id) {
            try dm.release(id) {} catch {}
        }
        _sameBonds(bonds);
    }

    /// Every witness's own UNB in Settlement, staked and free: what witnessing must never move.
    function _bonds() private view returns (uint256 sum) {
        for (uint256 i; i < 12; ++i) {
            (, uint256 filled,,,) = s.bondOf(witnesses[i]);
            sum += filled;
        }
    }

    /// A Domains action that changed a bond is a breach.
    bool public bondTouched;

    function _sameBonds(uint256 before) private {
        if (_bonds() != before) bondTouched = true;
    }

    // ─────────────────────────────────────────── actions

    function claim(uint256 which, uint256 amount) external {
        _tidy();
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

    /// Witness i, if `answers` has bit i, commits and reveals: the wallet asked for when `asked` has bit i, else, by
    /// the seed, another wallet or none, so minority losses (spec §87) are played too.
    function _round(uint256 id, uint8 asked, uint8 answers, bytes32 seed) private {
        uint256 bonds = _bonds();
        _play(id, asked, answers, seed);
        _sameBonds(bonds);
    }

    function _play(uint256 id, uint8 asked, uint8 answers, bytes32 seed) private {
        (,,,,, uint64 b,,,,,,,,) = dm.roundOf(id);
        vm.roll(b + 1);
        vm.setBlockhash(b, seed);
        // A round is drawn over as many calls as it takes (each makes at most MAX_PROBES probes).
        for (uint256 k; k <= dm.MAX_DRAW_PROBES() / dm.MAX_PROBES(); ++k) {
            (,,,, Domains.State now_,,,,,,,,,) = dm.roundOf(id);
            if (now_ != Domains.State.Waiting) break;
            dm.draw(id);
        }
        (, address wallet,,, Domains.State st,,,, address[5] memory ws,,,,,) = dm.roundOf(id);
        if (st != Domains.State.Drawn) return;
        for (uint256 i; i < 5; ++i) {
            if (answers & (1 << i) == 0) continue;
            address found = _found(asked, wallet, seed, i);
            bytes32 c = dm.commitment(id, ws[i], found, bytes32(i));
            vm.prank(ws[i]);
            try dm.commit(id, c, _routes(_indexOf(ws[i]))) {} catch {}
        }
        vm.warp(block.timestamp + EPOCH);
        for (uint256 i; i < 5; ++i) {
            if (answers & (1 << i) == 0) continue;
            address found = _found(asked, wallet, seed, i);
            vm.prank(ws[i]);
            try dm.reveal(id, found, bytes32(i)) {} catch {}
        }
        vm.warp(block.timestamp + EPOCH);
        dm.settle(id);
    }

    function _found(uint8 asked, address wallet, bytes32 seed, uint256 i) private pure returns (address) {
        if (asked & (1 << i) != 0) return wallet;
        return (uint256(seed) >> i) & 1 != 0 ? address(0xB0B) : address(0);
    }

    function _indexOf(address w) private view returns (uint256 i) {
        for (; i < 12; ++i) {
            if (witnesses[i] == w) return i;
        }
    }

    function request(uint256 which, uint256 owner, uint8 asked, uint8 answers, bytes32 seed) external {
        _tidy();
        which %= 2;
        // Half the requests are answered by every witness naming the wallet, so runs bind.
        if (uint8(seed[0]) % 2 == 0) (asked, answers) = (31, 31);
        address w = owners[owner % 2];
        uint256 d = dm.deposit();
        vm.prank(requester);
        try dm.requestDomain(names[which], w) returns (uint256 id) {
            openUsdc += d;
            _round(id, asked, answers, seed);
            openUsdc -= d;
            (address now_,,) = dm.siteOf(names[which]);
            (bool http,,,,) = dm.bindingOf(names[which]);
            if (http && now_ == w) ++binds;
        } catch {}
    }

    function recheck(uint256 which, uint8 asked, uint8 answers, bytes32 seed) external {
        _tidy();
        which %= 2;
        // Half the re-checks find no wallet at all, so runs overturn.
        if (uint8(seed[0]) % 2 == 0) (asked, answers) = (0, 31);
        vm.prank(challenger);
        try dm.recheck(names[which]) returns (uint256 id) {
            (,, uint256 fees, uint256 d) = dm.depositsOf(id);
            openDeposits += d;
            openUsdc += fees;
            _round(id, asked, answers, seed);
            openDeposits -= d;
            openUsdc -= fees;
            (address w,,) = dm.siteOf(names[which]);
            if (w == address(0)) ++overturns;
        } catch {}
    }

    /// A DNSSEC proof naming one of the owners, newer than the last, arrives (the verifier's answer is stood in for, so
    /// a proof can come at any time the run reaches).
    function dnssec(uint256 which, uint256 owner) external {
        _tidy();
        // Only the first domain ever has DNSSEC, so the second stays one only witnesses can bind.
        which = 0;
        vm.mockCall(dm.dnssec(), abi.encodeWithSelector(FixedDNSSEC.walletOf.selector), abi.encode(owners[owner % 2], _inception++));
        try dm.claimEscrow(names[which], "") {
            ++dnssecProofs;
        } catch {}
        vm.clearMockedCalls();
        _counting();
    }

    function release(uint256 which) external {
        _tidy();
        which %= 2;
        bytes32 h = keccak256(bytes(names[which]));
        (bool http,, uint256 backlog,,) = dm.bindingOf(names[which]);
        uint256 before = s.escrow(h);
        try dm.releaseEscrow(names[which]) {
            ++releases;
            uint256 left = s.escrow(h);
            if (http && left != backlog) backlogMoved = true;
            if (!http && left != 0) backlogMoved = true;
            escrowModel[h] -= before - left;
        } catch {}
    }

    function quiet(uint256 epochs) external {
        vm.warp(block.timestamp + bound(epochs, 1, 20) * EPOCH);
        _tidy();
    }

    function unbond(uint256 who, uint256 amount, bool leave) external {
        _tidy();
        address w = witnesses[who % 12];
        vm.startPrank(w);
        // Leaving is rare, as it is for real wallets: a wallet that left is no witness again until it lists.
        RouteStakes st = s.stakes();
        bytes32 r = _routeOf(who % 12);
        if (leave && amount % 16 == 0) {
            try st.unstakeFrom(r, 10 ether) {} catch {}
            try s.leave() {} catch {}
        } else {
            try st.unstakeFrom(r, bound(amount, 1, 10 ether)) {} catch {}
        }
        try st.release(r) {} catch {}
        try s.unbond(bound(amount, 1, 10 ether)) {} catch {}
        // It pledges what it still holds, if it can, so the draw keeps finding it.
        (uint256 own,,,,) = s.bondOf(w);
        try dm.enlist(own, _routes(who % 12)) {} catch {}
        vm.stopPrank();
    }

    // ─────────────────────────────────────────── what the invariants read

    function owedUsdc() external view returns (uint256 sum) {
        (uint256 balance,,) = s.account(payer);
        sum = balance + s.burnBuffer() + s.vestingOf(contributor) + s.vestedOf(contributor);
        for (uint256 i; i < 2; ++i) {
            sum += s.escrow(keccak256(bytes(names[i])));
            // The route's pool: every line's whole contributor share, held while no stake counts (rule 1).
            (,,, uint256 pooled) = s.stakes().routePool(s.entryRoute(entries[i]));
            sum += pooled;
        }
    }

    function escrowMatches() external view returns (bool) {
        for (uint256 i; i < 2; ++i) {
            bytes32 h = keccak256(bytes(names[i]));
            if (s.escrow(h) != escrowModel[h]) return false;
        }
        return true;
    }

    /// The answer deposits Domains holds for the witnesses.
    function lockedSum() external view returns (uint256 sum) {
        for (uint256 i; i < 12; ++i) {
            sum += dm.locked(witnesses[i]);
        }
    }

    function backlogUnderEscrow() external view returns (bool) {
        for (uint256 i; i < 2; ++i) {
            (bool http,, uint256 backlog,,) = dm.bindingOf(names[i]);
            if (http && s.escrow(keccak256(bytes(names[i]))) < backlog) return true;
        }
        return false;
    }
}

contract DomainsInvariants is Test {
    UNB unb;
    USDC usdc;
    LeanSettlement s;
    DomainsHandler h;

    function setUp() public {
        vm.warp(1_790_000_000);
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
        bytes4[] memory acts = new bytes4[](9);
        acts[0] = h.claim.selector;
        acts[1] = h.claim.selector;
        acts[2] = h.request.selector;
        acts[3] = h.request.selector;
        acts[4] = h.recheck.selector;
        acts[5] = h.dnssec.selector;
        acts[6] = h.release.selector;
        acts[7] = h.quiet.selector;
        acts[8] = h.unbond.selector;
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

    /// witnessing-never-touches-a-bond: no request, draw, answer, settle, re-check or release ever moved a bond.
    function invariant_witnessingNeverTouchesABond() public view {
        assertFalse(h.bondTouched());
    }

    /// backlog-moves-only-on-dnssec: an HTTP-bound domain's escrow never falls below its backlog, and a release to an
    /// HTTP-bound wallet leaves exactly the backlog; only a DNSSEC owner is ever paid it.
    function invariant_theBacklogMovesOnlyOnDnssec() public view {
        assertFalse(h.backlogUnderEscrow());
        assertFalse(h.backlogMoved());
    }

    /// domains-holds-the-deposits: Domains holds exactly the deposits of every open round and the answer deposits still
    /// at stake, and nothing else stays.
    function invariant_domainsHoldsExactlyTheOpenDeposits() public view {
        assertEq(unb.balanceOf(address(s.domains())), h.openDeposits() + h.lockedSum());
        assertEq(usdc.balanceOf(address(s.domains())), h.openUsdc(), "and in USDC only open rounds' deposits");
    }

    /// What the run reached, so a run that never binds, overturns or releases shows it.
    function afterInvariant() external {
        emit log_named_uint("binds", h.binds());
        emit log_named_uint("overturns", h.overturns());
        emit log_named_uint("dnssec proofs", h.dnssecProofs());
        emit log_named_uint("releases", h.releases());
    }
}
