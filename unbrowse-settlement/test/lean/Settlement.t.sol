// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test, Vm} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {RoutePool} from "../../src/lean/RoutePool.sol";
import {stakesFor, booksFor, LEAK_PROGRAM, routes2} from "../utils/Stakes.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {SP1MockVerifier} from "../../src/lean/ISP1Verifier.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {USDC} from "../../src/lean/USDC.sol";
import {UnbPool} from "../../src/lean/Pool.sol";
import {IUnbPool} from "../../src/lean/IUnbPool.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {TestUNB} from "../utils/TestUNB.sol";
import {FixedDNSSEC} from "../../src/lean/dnssec/FixedDNSSEC.sol";
import {RSASHA256Algorithm} from "@ensdomains/dnssec-oracle/algorithms/RSASHA256Algorithm.sol";
import {P256SHA256Algorithm} from "@ensdomains/dnssec-oracle/algorithms/P256SHA256Algorithm.sol";
import {SHA256Digest} from "@ensdomains/dnssec-oracle/digests/SHA256Digest.sol";
import {Algorithm} from "@ensdomains/dnssec-oracle/algorithms/Algorithm.sol";
import {Digest} from "@ensdomains/dnssec-oracle/digests/Digest.sol";
import {DNSSEC} from "@ensdomains/dnssec-oracle/DNSSEC.sol";
import {TestZone} from "./fixtures/TestZone.sol";
import {IIdentityRegistry, Listings} from "../../src/lean/Listings.sol";
import {FraudCourt} from "../../src/lean/FraudCourt.sol";
import {FailureCap} from "../../src/lean/FailureCap.sol";
import {RealDnssec} from "./fixtures/RealDnssec.sol";

/// A pool that quotes like the real one but breaks its word in one way: it pays under its quote, takes less than it
/// was sold, refuses every swap, or spends every unit of gas it is given.
contract BrokenPool is IUnbPool {
    enum Fault {
        PaysUnderQuote,
        TakesLess,
        Reverts,
        BurnsGas
    }

    UnbPool immutable honest;
    Fault immutable fault;

    constructor(UnbPool honest_, Fault fault_) {
        honest = honest_;
        fault = fault_;
    }

    function usdc() external view returns (address) {
        return honest.usdc();
    }

    function unb() external view returns (address) {
        return honest.unb();
    }

    function reserveUsdc() external view returns (uint256) {
        return honest.reserveUsdc();
    }

    function quoteUnbOut(uint256 usdcIn) external view returns (uint256) {
        return honest.quoteUnbOut(usdcIn);
    }

    function quoteUsdcIn(uint256 unbOut) external view returns (uint256) {
        return honest.quoteUsdcIn(unbOut);
    }

    function swapUsdcForUnb(uint256 usdcIn, uint256, address to) external returns (uint256) {
        require(fault != Fault.Reverts, "no");
        while (fault == Fault.BurnsGas) {}
        uint256 take = fault == Fault.TakesLess ? usdcIn / 2 : usdcIn;
        IERC20(honest.usdc()).transferFrom(msg.sender, address(this), take);
        uint256 out = honest.quoteUnbOut(usdcIn);
        if (fault == Fault.PaysUnderQuote) out /= 2;
        IERC20(honest.unb()).transfer(to, out);
        return out;
    }
}
import {Merkle} from "../utils/Merkle.sol";

// The vendored verifier's errors, as `DNSSECImpl` declares them.
error NoMatchingProof(bytes signerName);
error SignatureExpired(uint32 expiration, uint32 now);

contract LeanSettlementTest is Test {
    uint64 constant EPOCH = 1 days;
    // Amounts below are written in whole USDC with 18 decimals and scaled to the test USDC's own by `usd`; UNB amounts
    // are 18 decimals as they stand. `LeanSettlementSixDecimalTest` runs every test again on a 6-decimal USDC, the
    // decimals of Arc's own.
    // Small bond params for the harness: a quiet epoch opens the price at BOND_OPEN, so a wallet joins at a base of
    // BOND_OPEN. Unbonding must outlast the 14-epoch vesting (R6.14).
    uint256 constant BOND_FLOOR = 2 ether;
    uint256 constant BOND_OPEN = 10 ether;
    uint64 constant UNBOND = 30;
    // The stand-in pool opens at one USDC a UNB, deep enough that the harness's claims barely move it: SEED UNB against
    // usd(SEED) USDC.
    uint256 constant SEED = 1_000_000 ether;
    // A domain's escrow is released this many epochs after its wallet is proven.
    uint64 constant ESCROW_WAIT = 14;

    UNB unb;
    USDC usdc;
    UnbPool pool;
    LeanSettlement s;
    Domains dm;
    FixedDNSSEC dnssec;
    address lp = makeAddr("lp");

    address payer = makeAddr("payer");
    address contributor = makeAddr("contributor");
    address contributor2 = makeAddr("contributor2");
    address holder1 = makeAddr("holder1");
    address holder2 = makeAddr("holder2");
    address holder3 = makeAddr("holder3");
    address siteOwner = makeAddr("siteOwner");
    address submitter = makeAddr("submitter");
    address platform = makeAddr("platform");
    address constant BURN = 0x000000000000000000000000000000000000dEaD;

    uint256 agentPk = 0xA11CE;
    uint256 otherPk = 0xB0B;
    address agent;
    address other;

    /// Entries credited from signed listings shown to `Listings`, as every entry is: each is its content's id
    /// (`Listings.entryIdOf`), and serves the route its listing names (`Listings.routeKeyOf`), whose pool its lines feed.
    bytes32 constant ENTRY_A = keccak256("unbrowse/content/entry-a");
    bytes32 constant ENTRY_B = keccak256("unbrowse/content/entry-b");
    bytes32 constant ROUTE_A = keccak256("unbrowse/entry/entry-a");
    bytes32 constant ROUTE_B = keccak256("unbrowse/entry/entry-b");
    string constant DOMAIN = "shop.example";
    string constant DOMAIN_B = "news.example";

    uint64 e0;

    function setUp() public {
        // The test zone's signatures are valid around this time.
        vm.warp(TestZone.T);
        unb = new UNB();
        usdc = new USDC(_usdcDecimals());
        pool = _seededPool(usd(SEED), SEED);
        _deploy(pool);
    }

    /// A Settlement on `p`, set up as the tests expect: the payer's deposit and agent, two contributors' entries with
    /// their bonds filled, two holders of the first.
    function _deploy(IUnbPool p) internal {
        (RouteStakes books, Domains d) = booksFor(address(this), EPOCH, TestZone.anchors(), ESCROW_WAIT);
        s = new LeanSettlement(usdc, unb, EPOCH, BOND_FLOOR, BOND_OPEN, UNBOND, platform, p, IIdentityRegistry(address(0)), books, d, address(0));
        dm = d;
        dnssec = FixedDNSSEC(s.dnssec());
        agent = vm.addr(agentPk);
        other = vm.addr(otherPk);
        e0 = s.epoch();
        _contentOf[ENTRY_A] = "entry-a";
        _contentOf[ENTRY_B] = "entry-b";

        _deposit(payer, usd(1_000 ether));
        _list(contributor, ENTRY_A, DOMAIN, usd(1 ether));
        _list(contributor2, ENTRY_B, DOMAIN_B, usd(1 ether));
        _hold(holder1, ENTRY_A);
        _hold(holder2, ENTRY_A);
        // The two contributors joined on listing at a base of BOND_OPEN. Fill their bonds to the base so the split
        // tests see the clean 55/30/5/5/5 — the zero-stake withholding (R6.9) is covered on its own. Holders never
        // joined (holding does not), so their base is zero and nothing of their share is ever withheld.
        _postBond(contributor, BOND_OPEN);
        _postBond(contributor2, BOND_OPEN);
        _authorize(payer, agent, usd(100 ether), 0);
    }

    // ─────────────────────────────────────────── helpers

    /// The test USDC's decimals.
    function _usdcDecimals() internal pure virtual returns (uint8) {
        return 18;
    }

    /// `x`, an amount of USDC written with 18 decimals, in the test USDC's own units.
    function usd(uint256 x) internal pure returns (uint256) {
        return x * 10 ** _usdcDecimals() / 1e18;
    }

    /// A pool of the harness's tokens, seeded by `lp`.
    function _seededPool(uint256 usdcIn, uint256 unbIn) internal returns (UnbPool p) {
        p = new UnbPool(usdc, unb);
        usdc.faucet(lp, usdcIn);
        unb.faucet(lp, unbIn);
        vm.startPrank(lp);
        usdc.approve(address(p), type(uint256).max);
        unb.approve(address(p), type(uint256).max);
        p.addLiquidity(usdcIn, unbIn, 0, lp);
        vm.stopPrank();
    }

    /// USDC the burn share has taken so far: a claim puts it in the burn buffer, and only `burnBatch` swaps it.
    function _burnedUsdc() internal view returns (uint256) {
        return s.burnBuffer();
    }

    function _fund(address who, uint256 amount) internal {
        unb.faucet(who, amount);
        vm.prank(who);
        unb.approve(address(s), type(uint256).max);
    }

    function _fundUsdc(address who, uint256 amount) internal {
        usdc.faucet(who, amount);
        vm.prank(who);
        usdc.approve(address(s), type(uint256).max);
    }

    function _deposit(address who, uint256 amount) internal {
        _fundUsdc(who, amount);
        vm.prank(who);
        s.deposit(amount);
    }

    function _postBond(address who, uint256 amount) internal {
        _fund(who, amount);
        vm.prank(who);
        s.postBond(amount);
    }

    /// The content `c`'s entry id, remembered so `_list` can sign a listing of it.
    function _id(string memory c) internal returns (bytes32 id) {
        id = keccak256(abi.encodePacked("unbrowse/content/", c));
        _contentOf[id] = c;
    }

    mapping(bytes32 => string) internal _contentOf;

    /// A wallet made by name, whose owner key the tests can sign with.
    function _named(string memory name) internal returns (address w) {
        w = makeAddr(name);
        _ownerKeys[w] = uint256(keccak256(bytes(name)));
    }

    /// Lists the content of entry `id` for `who`, as every entry is listed: `who` signs a listing of it for `domain`, a
    /// root holding it is posted, and the listing is shown (`Listings.show`), which credits it. Its route is its content's
    /// name. Sets `who`'s fee too.
    function _list(address who, bytes32 id, string memory domain, uint256 fee) internal {
        vm.prank(who);
        s.setFee(fee);
        _show(who, id, domain);
    }

    function _show(address who, bytes32 id, string memory domain) internal {
        string memory c = _contentOf[id];
        require(bytes(c).length != 0, "list a content made by _id");
        Listings L = s.listings();
        Listings.Listing memory l = Listings.Listing(
            c, domain, c, vm.toLowercase(vm.toString(who)), 1, "", keccak256(_terms(_listedPrice()))
        );
        bytes32 d = L.digest(l);
        uint256 pk = _ownerPk(who);
        require(pk != 0, "a lister needs an owner key");
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(pk, d);
        bytes32 leaf = L.leafOf(d);
        s.postRoot(leaf);
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = Listings.Shown(l, abi.encodePacked(r, ss, v), leaf, 0, new bytes32[](0));
        L.show(shown);
    }

    function _hold(address who, bytes32 id) internal {
        RouteStakes L = s.stakes();
        vm.prank(who);
        L.holdRoute(id);
    }

    function _authorize(address p, address a, uint256 cap, uint64 expiry) internal {
        vm.prank(p);
        s.authorizeAgent(a, cap, expiry);
    }

    function _warpEpochs(uint64 n) internal {
        vm.warp(block.timestamp + uint256(n) * EPOCH);
    }

    function _holders(address a, address b) internal pure returns (address[] memory h) {
        h = new address[](2);
        h[0] = a;
        h[1] = b;
    }

    function _noHolders() internal pure returns (address[] memory h) {
        h = new address[](0);
    }

    function _filled(address a) internal view returns (uint256 f) {
        (f,,,,,,) = s.bondOf(a);
    }

    /// Claims one passed line of `amount` on `entryId` under a voucher of `cumulative`, from the test payer/agent.
    function _claimOneLine(bytes32 entryId, uint256 index, uint256 amount, uint256 cumulative) internal {
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(index, entryId, amount, true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(s.epoch(), cumulative, Merkle.root(leaves));
        _claimLine(v, _sign(agentPk, v), ls[0], Merkle.proof(leaves, 0));
    }

    /// The test's three receipt lines: a passed line on A served by two holders, a failed
    /// line on A, and a passed line on B with no holders.
    function _lines() internal view returns (LeanSettlement.Line[] memory ls) {
        ls = new LeanSettlement.Line[](3);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, usd(10 ether), true, _holders(holder1, holder2));
        ls[1] = LeanSettlement.Line(1, ENTRY_A, usd(5 ether), false, _holders(holder1, holder2));
        ls[2] = LeanSettlement.Line(2, ENTRY_B, usd(7 ether), true, _noHolders());
    }

    /// The leaf, computed here independently of the contract.
    function _leaf(LeanSettlement.Line memory l) internal pure returns (bytes32) {
        return keccak256(
            bytes.concat(
                keccak256(
                    abi.encode(l.index, l.entryId, l.amount, l.passed, keccak256(abi.encodePacked(l.holders)))
                )
            )
        );
    }

    function _tree(LeanSettlement.Line[] memory ls) internal pure returns (bytes32[] memory leaves) {
        leaves = new bytes32[](ls.length);
        for (uint256 i; i < ls.length; ++i) {
            leaves[i] = _leaf(ls[i]);
        }
    }

    function _voucher(uint64 epoch_, uint256 cumulative, bytes32 root)
        internal
        view
        returns (LeanSettlement.Voucher memory)
    {
        return LeanSettlement.Voucher(payer, agent, epoch_, cumulative, 0, 0, root);
    }

    function _sign(uint256 pk, LeanSettlement.Voucher memory v) internal view returns (bytes memory) {
        (uint8 sv, bytes32 r, bytes32 ss) = vm.sign(pk, s.voucherDigest(v));
        return abi.encodePacked(r, ss, sv);
    }

    struct Signed {
        LeanSettlement.Voucher v;
        bytes sig;
        LeanSettlement.Line[] lines;
        bytes32[] leaves;
    }

    /// A voucher over the three lines, signed by the agent, cumulative = 10 + 5 + 7.
    function _signed() internal view returns (Signed memory out) {
        out.lines = _lines();
        out.leaves = _tree(out.lines);
        out.v = _voucher(e0, usd(22 ether), Merkle.root(out.leaves));
        out.sig = _sign(agentPk, out.v);
    }

    /// The same voucher, for and signed by another key of the payer's.
    function _signedBy(address a, uint256 pk) internal view returns (Signed memory out) {
        out = _signed();
        out.v.agent = a;
        out.sig = _sign(pk, out.v);
    }

    function _claim(Signed memory x, uint256 i) internal {
        vm.prank(submitter);
        _claimLine(x.v, x.sig, x.lines[i], Merkle.proof(x.leaves, i));
    }

    /// A batch of one line, the one way a single line is claimed.
    function _one(LeanSettlement.Voucher memory v, bytes memory sig, LeanSettlement.Line memory line, bytes32[] memory proof)
        internal
        pure
        returns (
            LeanSettlement.Voucher[] memory vs,
            bytes[] memory sigs,
            LeanSettlement.Line[] memory ls,
            bytes32[][] memory ps
        )
    {
        vs = new LeanSettlement.Voucher[](1);
        vs[0] = v;
        sigs = new bytes[](1);
        sigs[0] = sig;
        ls = new LeanSettlement.Line[](1);
        ls[0] = line;
        ps = new bytes32[][](1);
        ps[0] = proof;
    }

    /// Claims one line, as a batch of one. The next call this makes of Settlement is the claim, so a `vm.prank` or
    /// `vm.expectRevert` before it applies to the claim.
    function _claimLine(LeanSettlement.Voucher memory v, bytes memory sig, LeanSettlement.Line memory line, bytes32[] memory proof)
        internal
    {
        (LeanSettlement.Voucher[] memory vs, bytes[] memory sigs, LeanSettlement.Line[] memory ls, bytes32[][] memory ps) =
            _one(v, sig, line, proof);
        s.claimBatch(vs, sigs, ls, ps);
    }

    /// @notice An earner's share vests (§33) before it can be withdrawn, so a claim lands in the vesting ledger, not
    ///         the wallet. What a claim credits an earner is `vestingOf + vestedOf`, whether or not 14 epochs passed.
    function earned(address a) internal view returns (uint256) {
        return s.vestingOf(a) + s.vestedOf(a);
    }

    function _expectClaimRevert(Signed memory x, uint256 i, bytes4 err) internal {
        bytes32[] memory proof = Merkle.proof(x.leaves, i);
        vm.expectRevert(err);
        _claimLine(x.v, x.sig, x.lines[i], proof);
    }

    // ─────────────────────────────────────────── the free-failure cap (R4.20 to R4.25)

    /// A voucher that counts `lines` lines so far, `passed` of them passed.
    function _counted(uint64 epoch_, uint256 cumulative, uint64 lines, uint64 passed, bytes32 root)
        internal
        view
        returns (LeanSettlement.Voucher memory)
    {
        return LeanSettlement.Voucher(payer, agent, epoch_, cumulative, lines, passed, root);
    }

    /// A stream of `n` lines of `each` on `entry`, served by two holders, signed by the key `pk` for `epoch_`: the lines
    /// at `failedFrom` and after fail. The voucher counts them honestly and its total covers every line's amount.
    function _streamOn(bytes32 entry, uint256 pk, uint64 epoch_, uint256 n, uint256 failedFrom, uint256 each)
        internal
        view
        returns (Signed memory out)
    {
        out.lines = new LeanSettlement.Line[](n);
        for (uint256 i; i < n; ++i) {
            out.lines[i] = LeanSettlement.Line(i, entry, each, i < failedFrom, _holders(holder1, holder2));
        }
        out.leaves = _tree(out.lines);
        uint64 passed = uint64(failedFrom < n ? failedFrom : n);
        out.v = LeanSettlement.Voucher(payer, vm.addr(pk), epoch_, each * n, uint64(n), passed, Merkle.root(out.leaves));
        out.sig = _sign(pk, out.v);
    }

    function _stream(uint256 pk, uint64 epoch_, uint256 n, uint256 failedFrom) internal view returns (Signed memory) {
        return _streamOn(ENTRY_A, pk, epoch_, n, failedFrom, usd(10 ether));
    }

    /// How many of its payer's failed lines a claim under `v` may charge, as the node reads it.
    function _chargeable(LeanSettlement.Voucher memory v) internal view returns (uint256) {
        return s.failures().chargeableFailures(v.payer, v.agent, v.epoch, v.lines, v.passedLines);
    }

    function _failCounts(uint64 e) internal view returns (uint256 lines, uint256 failed, uint256 charged) {
        return s.failures().countsOf(payer, e);
    }

    function test_freeFailure_constantsAreTheSpecs() public view {
        FailureCap f = s.failures();
        assertEq(f.FAIL_RATE_BPS(), 2500); // ρ = refund.max_fail_rate
        assertEq(f.FAIL_MIN_LINES(), 20); // N = refund.min_lines
        assertEq(f.FAIL_WINDOW(), 30); // refund.window
        assertEq(f.settlement(), address(s));
    }

    /// Only Settlement counts lines, in a claim it has checked: no one else can raise a payer's counts or charge it.
    function test_freeFailure_onlySettlementCounts() public {
        FailureCap f = s.failures();
        vm.expectRevert(FailureCap.NotSettlement.selector);
        f.count(payer, agent, e0, 1_000, 1_000, true);
        vm.prank(payer);
        vm.expectRevert(FailureCap.NotSettlement.selector);
        f.count(payer, agent, e0, 100, 0, false);
    }

    /// Within the cap a failed line pays nobody and costs its payer nothing: 20 lines, 5 failed, 5·10000 <= 2500·20.
    function test_freeFailure_withinTheCapIsUnclaimable() public {
        Signed memory x = _stream(agentPk, e0, 20, 15);
        assertEq(_chargeable(x.v), 0);
        _claim(x, 0); // a passed line carries the counts
        for (uint256 i = 15; i < 20; ++i) {
            _expectClaimRevert(x, i, LeanSettlement.LineFailed.selector);
        }
        (uint256 bal,,) = s.account(payer);
        assertEq(bal, usd(990 ether), "only the passed line was paid");
        assertEq(s.claimedOf(payer, agent, e0), usd(10 ether));
        (uint256 lines, uint256 failed, uint256 charged) = _failCounts(e0);
        assertEq(lines, 20);
        assertEq(failed, 5);
        assertEq(charged, 0);
        assertFalse(s.failures().failFree(payer, e0), "a sixth failure would be past the cap");
    }

    /// Past the cap a failed line pays as a passed one, under the full split (R4.22); only the failures past ρ·max(n, N)
    /// are charged, whichever is claimed first: 20 lines, 6 failed, one charged.
    function test_freeFailure_pastTheCapPaysAsAPassedLine() public {
        Signed memory x = _stream(agentPk, e0, 20, 14);
        assertEq(_chargeable(x.v), 1);
        vm.expectEmit(true, true, true, true, address(s));
        // It pays as a passed line, and the event says it failed, so no reader counts it as a pass of the entry.
        emit LeanSettlement.Claimed(payer, agent, ENTRY_A, usd(10 ether), 17, false);
        _claim(x, 17);
        assertEq(earned(contributor), usd(5.5 ether)); // 55%
        assertEq(s.escrow(keccak256(bytes(DOMAIN))), usd(3 ether)); // 30%
        assertEq(usdc.balanceOf(platform), usd(0.5 ether)); // 5%
        assertEq(earned(holder1), usd(0.25 ether)); // 5% between the two servers
        assertEq(earned(holder2), usd(0.25 ether));
        assertEq(_burnedUsdc(), usd(0.5 ether)); // 5% bought and burned
        (uint256 bal,,) = s.account(payer);
        assertEq(bal, usd(990 ether));
        assertEq(s.claimedOf(payer, agent, e0), usd(10 ether));
        assertEq(_chargeable(x.v), 0);
        // The other five failures are the free ones.
        for (uint256 i = 14; i < 20; ++i) {
            if (i != 17) _expectClaimRevert(x, i, LeanSettlement.LineFailed.selector);
        }
        (,, uint256 charged) = _failCounts(e0);
        assertEq(charged, 1);
    }

    /// No record is needed: a fresh payer fails free five times before it has 20 lines, and its sixth failure is
    /// charged (`UnbLaunch.fresh_payer_free_failures`). Each running voucher counts the failures so far.
    function test_freeFailure_aFreshPayerFailsFreeFiveTimesThenPays() public {
        assertTrue(s.failures().failFree(payer, e0));
        for (uint256 k = 1; k <= 5; ++k) {
            Signed memory x = _stream(agentPk, e0, k, 0);
            assertEq(_chargeable(x.v), 0);
            for (uint256 i; i < k; ++i) {
                _expectClaimRevert(x, i, LeanSettlement.LineFailed.selector);
            }
        }
        Signed memory sixth = _stream(agentPk, e0, 6, 0);
        assertEq(_chargeable(sixth.v), 1);
        _claim(sixth, 5);
        assertEq(s.claimedOf(payer, agent, e0), usd(10 ether));
        assertEq(earned(contributor), usd(5.5 ether));
        _expectClaimRevert(sixth, 0, LeanSettlement.LineFailed.selector);
        // The chain now knows of six failures in six lines: a seventh would be charged too.
        assertFalse(s.failures().failFree(payer, e0));
    }

    /// The counts are the payer's, summed over its agent keys: two keys each within the cap alone are past it
    /// together. 10 lines and 3 failures each: 3 is free alone (3 <= 5), 6 of 20 together is one past.
    function test_freeFailure_countsSumOverThePayersAgentKeys() public {
        _authorize(payer, other, usd(100 ether), 0);
        Signed memory a = _stream(agentPk, e0, 10, 7);
        Signed memory b = _stream(otherPk, e0, 10, 7);
        assertEq(_chargeable(b.v), 0, "the second key alone is within the cap");
        _claim(a, 0); // carries the first key's counts
        assertEq(_chargeable(b.v), 1);
        _claim(b, 9);
        assertEq(s.claimedOf(payer, other, e0), usd(10 ether));
        _expectClaimRevert(a, 8, LeanSettlement.LineFailed.selector);
        _expectClaimRevert(b, 8, LeanSettlement.LineFailed.selector);
        (uint256 lines, uint256 failed, uint256 charged) = _failCounts(e0);
        assertEq(lines, 20);
        assertEq(failed, 6);
        assertEq(charged, 1);
    }

    /// The window is the 30 voucher epochs ending with the voucher's: failures 29 epochs back still count, 30 back
    /// don't.
    function test_freeFailure_countsLeaveTheWindowAfterThirtyEpochs() public {
        Signed memory x = _stream(agentPk, e0, 20, 15); // 5 failures: the cap is full
        _claim(x, 0);
        uint256 snap = vm.snapshotState();

        _warpEpochs(29);
        Signed memory late = _stream(agentPk, e0 + 29, 1, 0);
        assertEq(_chargeable(late.v), 1, "21 lines, 6 failed, e0 still in the window");
        _claim(late, 0);

        vm.revertToState(snap);
        _warpEpochs(30);
        Signed memory later = _stream(agentPk, e0 + 30, 1, 0);
        assertEq(_chargeable(later.v), 0, "e0 has left the window");
        _expectClaimRevert(later, 0, LeanSettlement.LineFailed.selector);
        assertTrue(s.failures().failFree(payer, e0 + 30));
    }

    /// Paying for more lines never takes free failures away (`UnbLaunch.passed_lines_keep_free`): a later voucher
    /// with more passed lines brings a payer back within the cap, and an older one never lowers the counts again.
    function test_freeFailure_morePassedLinesBringAPayerBackWithinTheCap() public {
        Signed memory x = _stream(agentPk, e0, 20, 14); // 6 of 20: one past
        assertEq(_chargeable(x.v), 1);
        // The same six failures, then four more passed lines: 6 of 24, and 2500·24/10000 = 6 free.
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](24);
        for (uint256 i; i < 24; ++i) {
            ls[i] = i < 20 ? x.lines[i] : LeanSettlement.Line(i, ENTRY_A, usd(10 ether), true, _holders(holder1, holder2));
        }
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _counted(e0, usd(240 ether), 24, 18, Merkle.root(leaves));
        assertEq(_chargeable(v), 0);
        bytes memory sig = _sign(agentPk, v);
        _claimLine(v, sig, ls[23], Merkle.proof(leaves, 23));
        bytes32[] memory p = Merkle.proof(leaves, 17);
        vm.expectRevert(LeanSettlement.LineFailed.selector);
        _claimLine(v, sig, ls[17], p);
        _expectClaimRevert(x, 17, LeanSettlement.LineFailed.selector);
    }

    /// A free failure's amount is in the voucher's total, so the total covers a failure that may be charged, but that
    /// room never lets a claim charge the payer for a free one: only lines paid count against the deposit and the
    /// key's cap.
    function test_freeFailure_theTotalCoversFailuresButOnlyPaidLinesCount() public {
        Signed memory x = _stream(agentPk, e0, 20, 15); // 5 failures, all free; the total, 200, covers them
        for (uint256 i; i < 10; ++i) {
            _claim(x, i);
        }
        assertEq(s.claimedOf(payer, agent, e0), usd(100 ether)); // the key's cap, all of it passed lines
        (uint256 bal,,) = s.account(payer);
        assertEq(bal, usd(900 ether));
        assertEq(s.spendable(payer), usd(900 ether));
        _expectClaimRevert(x, 19, LeanSettlement.LineFailed.selector);
    }

    /// No count an agent signs keeps a passed line from being paid: counts that make no sense, or at their maximum on
    /// several keys at once, are recorded saturated, never reverted on.
    function test_freeFailure_noCountsBlockAPassedLine() public {
        _authorize(payer, other, usd(100 ether), 0);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, usd(1 ether), true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        uint64 max = type(uint64).max;
        LeanSettlement.Voucher memory v = _counted(e0, usd(1 ether), 0, 7, Merkle.root(leaves)); // more passed than lines
        _claimLine(v, _sign(agentPk, v), ls[0], Merkle.proof(leaves, 0));
        v = _counted(e0, usd(2 ether), max, 0, Merkle.root(leaves));
        v.agent = other;
        _claimLine(v, _sign(otherPk, v), ls[0], Merkle.proof(leaves, 0));
        address third = vm.addr(0xC0C);
        _authorize(payer, third, usd(100 ether), 0);
        v.agent = third;
        _claimLine(v, _sign(0xC0C, v), ls[0], Merkle.proof(leaves, 0));
        (uint256 lines, uint256 failed,) = _failCounts(e0);
        assertEq(lines, 2 * uint256(max));
        assertEq(failed, 2 * uint256(max));
        assertEq(s.claimedOf(payer, third, e0), usd(1 ether));
    }

    /// A failed line past the cap feeds the route's pool like a passed one, but is never a check (R6.27): a verifier
    /// whose only line failed doesn't count, and its contributor's stake isn't renewed by serving it.
    function test_freeFailure_aChargedFailureIsNeverACheck() public {
        _stakeOn(contributor, ROUTE_A, 1 ether);
        Signed memory x = _stream(agentPk, e0, 6, 0); // six failures: one charged
        _claim(x, 5);
        (uint64 lapse,,,) = s.stakes().checkOf(ROUTE_A, contributor);
        assertEq(lapse, 0, "serving a failed line checks nothing");
        assertEq(earned(contributor), usd(5.5 ether), "and with no counted stake the entry is paid all of c");
    }

    // ─────────────────────────────────────────── skill calls (R4.9, R4.10, R4.13, R4.23)

    bytes32 constant SKILL = keccak256("unbrowse/content/skill-body");

    /// A skill, listed as a route is but naming no site, by `contributor`.
    function _listSkill() internal {
        _contentOf[SKILL] = "skill-body";
        _show(contributor, SKILL, "");
    }

    /// A skill line splits 90 / 5 / 5: its author, the platform and the burn. Nothing goes to a site's escrow, to the
    /// servers the line names, or to a route's pool (R4.9, R4.10, R4.13).
    function test_skill_aSkillLineSplitsNinetyFiveFive() public {
        _listSkill();
        (address author, bytes32 dh,, bool live) = s.entry(SKILL);
        assertEq(author, contributor);
        assertEq(dh, bytes32(0), "a skill has no domain");
        assertTrue(live);
        _stakeOn(contributor, s.entryRoute(SKILL), 1 ether);
        uint256 burnBefore = _burnedUsdc();
        Signed memory x = _streamOn(SKILL, agentPk, e0, 1, 1, usd(10 ether));
        _claim(x, 0);
        assertEq(earned(contributor), usd(9 ether), "90% to the author");
        assertEq(usdc.balanceOf(platform), usd(0.5 ether), "5% to the platform");
        assertEq(_burnedUsdc() - burnBefore, usd(0.5 ether), "5% burned");
        assertEq(earned(holder1) + earned(holder2), 0, "no server share");
        assertEq(s.escrow(bytes32(0)), 0, "no escrow");
        (,,, uint256 held) = s.stakes().routePool(s.entryRoute(SKILL));
        assertEq(held, 0, "no route pool");
    }

    /// The split adds up to the price exactly, and the burn is at least 5% of it (`Unb.call_split_conserves`,
    /// `Unb.call_burn_at_least_twentieth`), whatever the price.
    function testFuzz_skill_theSplitConserves(uint96 price) public {
        uint256 p = bound(price, 1, usd(100 ether));
        _listSkill();
        uint256 burnBefore = _burnedUsdc();
        uint256 balBefore = s.spendable(payer);
        Signed memory x = _streamOn(SKILL, agentPk, e0, 1, 1, p);
        _claim(x, 0);
        uint256 author = earned(contributor);
        uint256 plat = usdc.balanceOf(platform);
        uint256 burn = _burnedUsdc() - burnBefore;
        assertEq(balBefore - s.spendable(payer), p);
        assertEq(author + plat + burn, p, "the parts are the price");
        assertEq(author, p * 90 / 100);
        assertGe(burn * 100, p * 5, "the burn is at least 5%");
    }

    /// Skill lines follow the same free-failure cap (R4.23): within it a failed one pays nothing, past it in full.
    function test_skill_failuresFollowTheCap() public {
        _listSkill();
        // Six failures under one voucher: one is past the cap, whichever is claimed first, and the other five are free.
        Signed memory x = _streamOn(SKILL, agentPk, e0, 6, 0, usd(10 ether));
        _claim(x, 5);
        assertEq(earned(contributor), usd(9 ether));
        for (uint256 i; i < 5; ++i) {
            _expectClaimRevert(x, i, LeanSettlement.LineFailed.selector);
        }
    }

    /// A skill's line is never a check on any route, through the court or a listing shown (R4.10, R6.27).
    function test_skill_aSkillLineIsNoCheck() public {
        _listSkill();
        (address v, uint256 vpk) = _verifier("skill-payer", 5 ether);
        _stakeOn(v, s.entryRoute(SKILL), 1 ether);
        _checkExpecting(v, vpk, SKILL, usd(1 ether), _listedPrice(), FraudCourt.NotACheck.selector);
    }

    // ─────────────────────────────────────────── token

    function test_unb_metadata_and_faucetOwnerOnly() public {
        assertEq(unb.name(), "Unbrowse Test UNB");
        assertEq(unb.symbol(), "UNB");
        assertEq(unb.decimals(), 18);
        vm.prank(payer);
        vm.expectRevert();
        unb.faucet(payer, 1);
    }

    function test_usdc_countsInTheDecimalsItWasDeployedWith() public {
        assertEq(usdc.decimals(), _usdcDecimals());
        assertEq(new USDC(6).decimals(), 6);
        vm.prank(payer);
        vm.expectRevert();
        usdc.faucet(payer, 1);
    }

    // ─────────────────────────────────────────── deposits

    function test_deposit_withdraw_waitsTwoEpochs() public {
        vm.prank(payer);
        s.requestWithdraw(usd(400 ether));
        (uint256 bal, uint256 pending, uint64 at) = s.account(payer);
        assertEq(bal, usd(1_000 ether));
        assertEq(pending, usd(400 ether));
        assertEq(at, e0 + 2);
        assertEq(s.spendable(payer), usd(600 ether));

        vm.prank(payer);
        vm.expectRevert(LeanSettlement.TooEarly.selector);
        s.withdraw();

        _warpEpochs(1);
        vm.prank(payer);
        vm.expectRevert(LeanSettlement.TooEarly.selector);
        s.withdraw();

        _warpEpochs(1);
        vm.prank(payer);
        s.withdraw();
        assertEq(usdc.balanceOf(payer), usd(400 ether));
        (bal, pending, at) = s.account(payer);
        assertEq(bal, usd(600 ether));
        assertEq(pending, 0);
        assertEq(s.spendable(payer), usd(600 ether));
    }

    function test_requestWithdraw_overSpendable_reverts() public {
        vm.startPrank(payer);
        s.requestWithdraw(usd(800 ether));
        vm.expectRevert(LeanSettlement.InsufficientSpendable.selector);
        s.requestWithdraw(usd(201 ether));
        vm.stopPrank();
    }

    function test_requestWithdraw_restartsDelay() public {
        vm.prank(payer);
        s.requestWithdraw(usd(100 ether));
        _warpEpochs(1);
        vm.prank(payer);
        s.requestWithdraw(usd(100 ether));
        (, uint256 pending, uint64 at) = s.account(payer);
        assertEq(pending, usd(200 ether));
        assertEq(at, e0 + 3);
    }

    function test_withdraw_nothingPending_reverts() public {
        vm.prank(payer);
        vm.expectRevert(LeanSettlement.NothingPending.selector);
        s.withdraw();
    }

    /// Claims during the delay draw on the pending amount: the payer can't leave ahead of
    /// what its agent signed.
    function test_claimsDuringDelay_reducePendingWithdrawal() public {
        vm.prank(payer);
        s.requestWithdraw(usd(1_000 ether));
        assertEq(s.spendable(payer), 0);
        Signed memory x = _signed();
        _claim(x, 0);
        (uint256 bal, uint256 pending,) = s.account(payer);
        assertEq(bal, usd(990 ether));
        assertEq(pending, usd(990 ether));
        _warpEpochs(2);
        vm.prank(payer);
        s.withdraw();
        assertEq(usdc.balanceOf(payer), usd(990 ether));
    }

    // ─────────────────────────────────────────── agents

    function test_agent_authorize_revoke_view() public {
        _authorize(payer, other, usd(5 ether), 123);
        (uint256 cap, uint64 expiry, bool revoked, uint256 spent) = s.agentOf(payer, other);
        assertEq(cap, usd(5 ether));
        assertEq(expiry, 123);
        assertFalse(revoked);
        assertEq(spent, 0);

        assertEq(s.revokedAt(payer, other), 0);

        vm.prank(payer);
        s.revokeAgent(other);
        (,, revoked,) = s.agentOf(payer, other);
        assertTrue(revoked);
        assertEq(s.revokedAt(payer, other), e0 + 1);

        vm.prank(payer);
        vm.expectRevert(LeanSettlement.AgentRevokedKey.selector);
        s.revokeAgent(other);

        // Re-authorising clears the revocation.
        _authorize(payer, other, usd(6 ether), 0);
        (cap,, revoked,) = s.agentOf(payer, other);
        assertEq(cap, usd(6 ether));
        assertFalse(revoked);
        assertEq(s.revokedAt(payer, other), 0);
    }

    function test_agent_zeroCap_and_unknownRevoke_revert() public {
        vm.startPrank(payer);
        vm.expectRevert(LeanSettlement.BadCap.selector);
        s.authorizeAgent(other, 0, 0);
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.revokeAgent(other);
        vm.stopPrank();
    }

    function test_agentOf_reportsSpentThisEpoch() public {
        Signed memory x = _signed();
        _claim(x, 0);
        (,,, uint256 spent) = s.agentOf(payer, agent);
        assertEq(spent, usd(10 ether));
        _warpEpochs(1);
        (,,, spent) = s.agentOf(payer, agent);
        assertEq(spent, 0);
        assertEq(s.claimedOf(payer, agent, e0), usd(10 ether));
    }

    function test_claim_overCap_rejected() public {
        _authorize(payer, other, usd(15 ether), 0);
        Signed memory x = _signedBy(other, otherPk);
        _claim(x, 0); // 10
        _expectClaimRevert(x, 2, LeanSettlement.OverCap.selector); // 10 + 7 > 15
    }

    function test_claim_capIsPerEpoch() public {
        _authorize(payer, agent, usd(10 ether), 0);
        Signed memory x = _signed();
        _claim(x, 0);

        // The next epoch's stream has its own cap.
        _warpEpochs(1);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, usd(10 ether), true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0 + 1, usd(10 ether), Merkle.root(leaves));
        _claimLine(v, _sign(agentPk, v), ls[0], Merkle.proof(leaves, 0));
        assertEq(s.claimedOf(payer, agent, e0 + 1), usd(10 ether));
    }

    function test_claim_expiredAtVoucherEpoch_rejected() public {
        uint256 epochStart = uint256(e0) * EPOCH;
        _authorize(payer, other, usd(100 ether), uint64(epochStart)); // expired as e0 began
        Signed memory x = _signedBy(other, otherPk);
        _expectClaimRevert(x, 0, LeanSettlement.AgentExpired.selector);

        // Live during e0, expired by claim time: still claimable.
        _authorize(payer, other, usd(100 ether), uint64(epochStart + 1));
        _warpEpochs(1);
        _claim(x, 0);
    }

    /// A payer that lowers its key's terms after the key signed cannot void what it signed, nor
    /// withdraw the deposit that backs it.
    function test_reauthorize_neverVoidsSignedVouchers() public {
        Signed memory x = _signed(); // signed in e0 under a 100 cap and no expiry
        vm.startPrank(payer);
        s.requestWithdraw(usd(1_000 ether));
        s.authorizeAgent(agent, usd(100 ether), 1); // expired long ago
        vm.stopPrank();
        _claim(x, 0);
        _authorize(payer, agent, 1, 0); // a cap of 1 wei
        _warpEpochs(1);
        _claim(x, 2);
        assertEq(s.claimedOf(payer, agent, e0), usd(17 ether));
        (uint256 cap, uint64 expiry) = s.termsFor(payer, agent, e0);
        assertEq(cap, usd(100 ether));
        assertEq(expiry, 0);
        _warpEpochs(1);
        vm.prank(payer);
        s.withdraw();
        assertEq(usdc.balanceOf(payer), usd(1_000 ether) - usd(17 ether), "only what was not signed for leaves");
    }

    /// Terms raised and lowered again within an epoch: that epoch's vouchers keep the highest.
    function test_reauthorize_keepsTheMostGenerousTermsOfTheEpoch() public {
        _authorize(payer, agent, usd(30 ether), 0);
        _authorize(payer, agent, usd(5 ether), uint64(block.timestamp + 10));
        Signed memory x = _signed();
        _claim(x, 0);
        _claim(x, 2);
        assertEq(s.claimedOf(payer, agent, e0), usd(17 ether));
    }

    /// Lower terms set in e0 judge the vouchers of e0 + 1 on.
    function test_reauthorize_lowerTermsApplyFromTheNextEpoch() public {
        _authorize(payer, agent, usd(5 ether), 0);
        _warpEpochs(1);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, usd(10 ether), true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0 + 1, usd(10 ether), Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);
        bytes32[] memory p0 = Merkle.proof(leaves, 0);
        vm.expectRevert(LeanSettlement.OverCap.selector);
        _claimLine(v, sig, ls[0], p0);

        // Raised at once; then an expiry set in e0 + 1 leaves e0 + 1's vouchers alone and judges e0 + 2's.
        _authorize(payer, agent, usd(100 ether), 1);
        _claimLine(v, sig, ls[0], p0);
        _warpEpochs(1);
        v = _voucher(e0 + 2, usd(10 ether), Merkle.root(leaves));
        sig = _sign(agentPk, v);
        vm.expectRevert(LeanSettlement.AgentExpired.selector);
        _claimLine(v, sig, ls[0], p0);
    }

    /// PRD US-004: vouchers signed before revocation can still be claimed.
    function test_revoke_preRevocationVoucherStillClaims() public {
        Signed memory x = _signed(); // signed in e0
        vm.prank(payer);
        s.revokeAgent(agent); // in e0: refuses vouchers from e0 + 1
        _claim(x, 0); // same epoch
        _warpEpochs(1);
        _claim(x, 2); // last epoch of its window
        assertEq(s.claimedOf(payer, agent, e0), usd(17 ether));
    }

    /// PRD US-004: the contract honours nothing the key signs afterwards.
    function test_revoke_postRevocationVoucherRejected() public {
        vm.prank(payer);
        s.revokeAgent(agent);
        _warpEpochs(1);
        LeanSettlement.Line[] memory ls = _lines();
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0 + 1, usd(22 ether), Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);
        bytes32[] memory p0 = Merkle.proof(leaves, 0);
        vm.expectRevert(LeanSettlement.AgentRevokedKey.selector);
        _claimLine(v, sig, ls[0], p0);

        // Later epochs too.
        _warpEpochs(3);
        v = _voucher(e0 + 4, usd(22 ether), Merkle.root(leaves));
        sig = _sign(agentPk, v);
        vm.expectRevert(LeanSettlement.AgentRevokedKey.selector);
        _claimLine(v, sig, ls[0], p0);
    }

    function test_claim_unauthorizedAgent_rejected() public {
        Signed memory x = _signed();
        x.v.agent = other;
        x.sig = _sign(otherPk, x.v);
        _expectClaimRevert(x, 0, LeanSettlement.NotAuthorized.selector);
    }

    function test_claim_wrongSigner_rejected() public {
        Signed memory x = _signed();
        x.sig = _sign(otherPk, x.v);
        _expectClaimRevert(x, 0, LeanSettlement.BadSignature.selector);
    }

    function test_claim_payerSignatureIsNotEnough() public {
        uint256 payerPk = 0xCAFE;
        address p = vm.addr(payerPk);
        _deposit(p, usd(100 ether));
        _authorize(p, agent, usd(100 ether), 0);
        Signed memory x = _signed();
        x.v.payer = p;
        x.sig = _sign(payerPk, x.v); // the voucher must be the agent's
        _expectClaimRevert(x, 0, LeanSettlement.BadSignature.selector);
    }

    // ─────────────────────────────────────────── EIP-712 and leaves

    function test_voucherDigest_matchesManualEip712() public view {
        Signed memory x = _signed();
        bytes32 typehash = keccak256(
            "Voucher(address payer,address agent,uint64 epoch,uint256 cumulative,uint64 lines,uint64 passedLines,bytes32 receiptsRoot)"
        );
        assertEq(typehash, s.VOUCHER_TYPEHASH());
        bytes32 domainSeparator = keccak256(
            abi.encode(
                keccak256("EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)"),
                keccak256("Unbrowse Settlement"),
                keccak256("1"),
                block.chainid,
                address(s)
            )
        );
        bytes32 structHash =
            keccak256(
                abi.encode(
                    typehash, x.v.payer, x.v.agent, x.v.epoch, x.v.cumulative, x.v.lines, x.v.passedLines, x.v.receiptsRoot
                )
            );
        assertEq(s.voucherDigest(x.v), keccak256(abi.encodePacked("\x19\x01", domainSeparator, structHash)));
    }

    function test_lineLeaf_matchesManual() public view {
        LeanSettlement.Line[] memory ls = _lines();
        for (uint256 i; i < ls.length; ++i) {
            assertEq(s.lineLeaf(ls[i]), _leaf(ls[i]));
        }
    }

    // ─────────────────────────────────────────── claims

    function test_claim_fullSplit_withHolders() public {
        Signed memory x = _signed();
        uint256 supply = unb.totalSupply();
        vm.expectEmit(true, true, true, true, address(s));
        emit LeanSettlement.Claimed(payer, agent, ENTRY_A, usd(10 ether), 0, true);
        vm.expectEmit(false, false, false, true, address(s));
        emit LeanSettlement.BurnBuffered(usd(0.5 ether), usd(0.5 ether));
        _claim(x, 0);

        assertEq(earned(contributor), usd(5.5 ether)); // 55%
        assertEq(s.escrow(keccak256(bytes(DOMAIN))), usd(3 ether)); // 30%
        assertEq(usdc.balanceOf(platform), usd(0.5 ether)); // 5%
        assertEq(earned(holder1), usd(0.25 ether)); // 5% split between two holders
        assertEq(earned(holder2), usd(0.25 ether));
        assertEq(_burnedUsdc(), usd(0.5 ether)); // 5% waits in the burn buffer...
        assertEq(usdc.balanceOf(BURN), 0, "...so no USDC is sent to the burn address");
        assertEq(unb.totalSupply(), supply, "and nothing is swapped or burned until the batch");
        assertEq(pool.reserveUsdc(), usd(SEED));
        assertEq(usdc.balanceOf(submitter), 0);
        (uint256 bal,,) = s.account(payer);
        assertEq(bal, usd(990 ether));
        assertEq(s.claimedOf(payer, agent, e0), usd(10 ether));
    }

    function test_claim_earningsVestThenWithdraw() public {
        Signed memory x = _signed();
        _claim(x, 0);

        // The contributor's and holders' shares are vesting, not yet in their wallets (§33).
        assertEq(s.vestingOf(contributor), usd(5.5 ether));
        assertEq(s.vestedOf(contributor), 0);
        assertEq(usdc.balanceOf(contributor), 0);
        // Nothing has matured, so a withdrawal reverts.
        vm.prank(contributor);
        vm.expectRevert(LeanSettlement.NothingVested.selector);
        s.withdrawVested();

        // One epoch short of VEST_EPOCHS: still nothing.
        _warpEpochs(s.VEST_EPOCHS() - 1);
        assertEq(s.vestedOf(contributor), 0);
        assertEq(s.vestingOf(contributor), usd(5.5 ether));

        // The epoch it vests on, it is withdrawable and leaves the ledger.
        _warpEpochs(1);
        assertEq(s.vestedOf(contributor), usd(5.5 ether));
        assertEq(s.vestingOf(contributor), 0);
        vm.prank(contributor);
        uint256 paid = s.withdrawVested();
        assertEq(paid, usd(5.5 ether));
        assertEq(usdc.balanceOf(contributor), usd(5.5 ether));
        assertEq(s.vestedOf(contributor), 0);
        assertEq(earned(contributor), 0);

        // A holder vests on the same schedule.
        vm.prank(holder1);
        assertEq(s.withdrawVested(), usd(0.25 ether));
        assertEq(usdc.balanceOf(holder1), usd(0.25 ether));
    }

    /// Claims `perEpoch` one-line claims of 1 USDC on ENTRY_A in each of `epochs` epochs, from the test agent, and
    /// returns what each epoch's claims credited the contributor (withholding into its bond may take part of it).
    function _manyClaims(uint256 epochs, uint256 perEpoch) internal returns (uint256[] memory made) {
        // Building the history isn't what is measured: thousands of claims, each swapping through the pool, would
        // pass the test's own gas limit.
        vm.pauseGasMetering();
        _authorize(payer, agent, usd(1_000_000 ether), 0);
        _deposit(payer, epochs * perEpoch * usd(1 ether));
        made = new uint256[](epochs);
        for (uint256 k; k < epochs; ++k) {
            uint256 before = earned(contributor);
            for (uint256 i; i < perEpoch; ++i) {
                _claimOneLine(ENTRY_A, i, usd(1 ether), (i + 1) * usd(1 ether));
            }
            made[k] = earned(contributor) - before;
            if (k + 1 < epochs) _warpEpochs(1);
        }
        vm.resumeGasMetering();
    }

    function _sum(uint256[] memory xs, uint256 from, uint256 to) internal pure returns (uint256 t) {
        for (uint256 i = from; i < to; ++i) {
            t += xs[i];
        }
    }

    /// An earner can always withdraw what vested, in one transaction, however busy it was: thousands of claimed lines,
    /// in one epoch or spread over more epochs than the vesting window, cost the withdrawal and both views a bounded
    /// walk (one bucket per vest epoch), far under a block.
    function test_vestingStaysWithdrawable_thousandsOfLines() public {
        _manyClaims(1, 3000);
        _warpEpochs(s.VEST_EPOCHS());
        uint256 want = 3000 * usd(0.55 ether);
        assertEq(s.vestedOf(contributor), want);
        vm.cool(address(s));
        vm.prank(contributor);
        uint256 g = gasleft();
        uint256 paid = s.withdrawVested{gas: 1_000_000}();
        uint256 used = g - gasleft();
        emit log_named_uint("withdrawVested gas, 3000 lines in one epoch", used);
        assertEq(paid, want);
        assertLt(used, 300_000, "the walk is bounded by the vesting window, never by the lines");
    }

    function test_vestingStaysWithdrawable_spreadOverMoreEpochsThanTheWindow() public {
        uint256 epochs = 2 * s.VEST_EPOCHS() + 3; // every slot reused at least once
        uint256[] memory made = _manyClaims(epochs, 100);
        uint256 cut = epochs - s.VEST_EPOCHS();
        // Claims of the last VEST_EPOCHS epochs still vest; every older one has.
        assertEq(s.vestingOf(contributor), _sum(made, cut, epochs), "the window's claims still vest");
        assertEq(s.vestedOf(contributor), _sum(made, 0, cut), "older ones have vested");
        vm.cool(address(s));
        vm.prank(contributor);
        uint256 g = gasleft();
        uint256 paid = s.withdrawVested{gas: 1_000_000}();
        uint256 used = g - gasleft();
        emit log_named_uint("withdrawVested gas, 3100 lines over 31 epochs", used);
        assertEq(paid, _sum(made, 0, cut));
        assertLt(used, 300_000);
        assertEq(s.vestedOf(contributor), 0);
        assertEq(s.vestingOf(contributor), _sum(made, cut, epochs), "a withdrawal never takes what still vests");
        // Each later epoch releases exactly the bucket that came of age.
        _warpEpochs(1);
        assertEq(s.vestedOf(contributor), made[cut]);
        vm.prank(contributor);
        assertEq(s.withdrawVested(), made[cut]);
        vm.prank(contributor);
        vm.expectRevert(LeanSettlement.NothingVested.selector);
        s.withdrawVested();
    }

    /// A claim batch of 64 lines, each naming one server (the node's usual shape), all storage cold: what one of the
    /// node's claim transactions costs, so its batch bound (40 lines) stays well under a block.
    function test_claimBatch_64LinesWithAServerFitWellUnderABlock() public {
        _authorize(payer, agent, usd(1_000_000 ether), 0);
        uint256 n = 64;
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](n);
        address[] memory server = new address[](1);
        server[0] = holder3;
        for (uint256 i; i < n; ++i) {
            ls[i] = LeanSettlement.Line(i, ENTRY_A, usd(1 ether), true, server);
        }
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(s.epoch(), n * usd(1 ether), Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](n);
        bytes[] memory sigs = new bytes[](n);
        bytes32[][] memory proofs = new bytes32[][](n);
        for (uint256 i; i < n; ++i) {
            (vs[i], sigs[i], proofs[i]) = (v, sig, Merkle.proof(leaves, i));
        }
        vm.cool(address(s));
        vm.cool(address(usdc));
        vm.cool(address(unb));
        vm.cool(address(pool));
        uint256 g = gasleft();
        s.claimBatch(vs, sigs, ls, proofs);
        uint256 used = g - gasleft();
        emit log_named_uint("claimBatch gas, 64 lines, one server each", used);
        assertEq(earned(holder3), n * usd(0.05 ether), "the seeder is paid every line's serving share");
        assertLt(used, 15_000_000);
    }

    /// The views the node reads before withdrawing fit an eth_call however many lines were claimed.
    function test_vestingStaysWithdrawable_viewsAreBounded() public {
        _manyClaims(3, 1000);
        vm.cool(address(s));
        uint256 g = gasleft();
        s.vestedOf(contributor);
        s.vestingOf(contributor);
        assertLt(g - gasleft(), 200_000);
    }

    function test_claim_noHolders_theirShareBurns() public {
        Signed memory x = _signed();
        _claim(x, 2);
        assertEq(earned(contributor2), usd(7 ether) * 55 / 100); // 55%, never the holders' share
        assertEq(s.escrow(keccak256(bytes(DOMAIN_B))), usd(7 ether) * 30 / 100); // 30%
        assertEq(usdc.balanceOf(platform), usd(7 ether) * 5 / 100); // 5%
        // No holder served, so the holders' 5% joins the 5% burn: 10% burned.
        assertEq(_burnedUsdc(), usd(7 ether) * 10 / 100);
    }

    /// One line naming `servers`, of 10 USDC on ENTRY_A, claimed by the test agent.
    function _claimServedBy(address[] memory servers) internal {
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, usd(10 ether), true, servers);
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0, usd(10 ether), Merkle.root(leaves));
        _claimLine(v, _sign(agentPk, v), ls[0], Merkle.proof(leaves, 0));
    }

    /// The serving share pays the node the line names as its server (R4.3, R7.6), and a seeder needs no record to
    /// serve (R7.3): a server that never called holdRoute earns the 5%, and only the burn's own 5% burns.
    function test_servingSharePaysTheNodeThatServed() public {
        address[] memory hs = new address[](1);
        hs[0] = holder3; // served the body, holds nothing on chain
        uint256 burnBefore = _burnedUsdc();
        _claimServedBy(hs);
        assertEq(earned(holder3), usd(0.5 ether), "the named server earns the whole serving share");
        assertEq(_burnedUsdc() - burnBefore, usd(0.5 ether), "only the burn share burns");
        assertEq(earned(contributor), usd(5.5 ether));
    }

    /// A hold record decides no payout: a node that released its hold is still paid for a line naming it.
    function test_servingShare_aReleasedHoldStillPaysTheNamedServer() public {
        RouteStakes L = s.stakes();
        vm.prank(holder2);
        L.releaseHold(ENTRY_A);
        Signed memory x = _signed();
        _claim(x, 0);
        assertEq(earned(holder1), usd(0.25 ether));
        assertEq(earned(holder2), usd(0.25 ether));
        assertEq(earned(contributor), usd(5.5 ether));
    }

    /// A server named twice counts once; the distinct servers split the share equally.
    function test_servingShare_aServerNamedTwiceCountsOnce() public {
        address[] memory hs = new address[](4);
        hs[0] = holder1;
        hs[1] = holder1; // duplicate
        hs[2] = holder3; // holds nothing, still a server the line names
        hs[3] = holder2;
        _claimServedBy(hs);
        uint256 each = uint256(usd(0.5 ether)) / 3;
        assertEq(earned(holder1), each);
        assertEq(earned(holder2), each);
        assertEq(earned(holder3), each);
    }

    /// The payer chooses the line, so naming itself never wins it the serving share back: its own wallet, the agent
    /// key that signed, another of its agent keys and the zero address are paid nothing, and that share burns.
    function test_servingShare_aPayerNamingItselfRecoversNothing() public {
        _authorize(payer, other, usd(1 ether), 0);
        address[] memory hs = new address[](4);
        hs[0] = payer;
        hs[1] = agent;
        hs[2] = other;
        hs[3] = address(0);
        uint256 burnBefore = _burnedUsdc();
        _claimServedBy(hs);
        assertEq(earned(payer) + earned(agent) + earned(other) + earned(address(0)), 0, "no self-named server earns");
        assertEq(_burnedUsdc() - burnBefore, usd(1 ether), "the serving share burns with the burn share");
        // Beside an honest server, only the honest one is paid, the whole share.
        address[] memory mixed = new address[](2);
        mixed[0] = payer;
        mixed[1] = holder3;
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(1, ENTRY_A, usd(10 ether), true, mixed);
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0, usd(20 ether), Merkle.root(leaves));
        _claimLine(v, _sign(agentPk, v), ls[0], Merkle.proof(leaves, 0));
        assertEq(earned(holder3), usd(0.5 ether));
        assertEq(earned(payer), 0);
    }

    function test_claim_roundingDustToBurn() public {
        address[] memory hs = new address[](3);
        hs[0] = holder1;
        hs[1] = holder2;
        hs[2] = holder3;
        uint256 amount = 1001; // site 300, platform 50, holders' pool 50 -> 16 each (48), contributor 550, burn 53
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, amount, true, hs);
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0, amount, Merkle.root(leaves));
        _claimLine(v, _sign(agentPk, v), ls[0], Merkle.proof(leaves, 0));
        assertEq(s.escrow(keccak256(bytes(DOMAIN))), 300);
        assertEq(usdc.balanceOf(platform), 50);
        assertEq(earned(holder1), 16);
        assertEq(earned(holder2), 16);
        assertEq(earned(holder3), 16);
        assertEq(earned(contributor), 550); // exactly 55%, never the dust
        assertEq(_burnedUsdc(), 53); // 5% plus the holders' and rounding remainder
        // Conservation: everything taken from the deposit is accounted for.
        (uint256 bal,,) = s.account(payer);
        assertEq(usd(1_000 ether) - bal, amount);
    }

    function test_claim_double_rejected() public {
        Signed memory x = _signed();
        _claim(x, 0);
        _expectClaimRevert(x, 0, LeanSettlement.LineSpent.selector);
    }

    /// A later running voucher re-proves earlier lines; they stay spent.
    function test_claim_runningVoucher_lineStaysSpent() public {
        Signed memory x = _signed();
        _claim(x, 0);

        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](4);
        ls[0] = x.lines[0];
        ls[1] = x.lines[1];
        ls[2] = x.lines[2];
        ls[3] = LeanSettlement.Line(3, ENTRY_B, usd(3 ether), true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0, usd(25 ether), Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);

        bytes32[] memory p0 = Merkle.proof(leaves, 0);
        vm.expectRevert(LeanSettlement.LineSpent.selector);
        _claimLine(v, sig, ls[0], p0);

        _claimLine(v, sig, ls[3], Merkle.proof(leaves, 3));
        _claimLine(v, sig, ls[2], Merkle.proof(leaves, 2));
        assertEq(s.claimedOf(payer, agent, e0), usd(20 ether));
    }

    function test_claim_failedLine_rejected() public {
        Signed memory x = _signed();
        _expectClaimRevert(x, 1, LeanSettlement.LineFailed.selector);
    }

    function test_claim_flippedToPassed_badProof() public {
        Signed memory x = _signed();
        x.lines[1].passed = true; // not what the agent signed
        _expectClaimRevert(x, 1, LeanSettlement.BadProof.selector);
    }

    function test_claim_inflatedAmount_badProof() public {
        Signed memory x = _signed();
        x.lines[0].amount = usd(11 ether);
        _expectClaimRevert(x, 0, LeanSettlement.BadProof.selector);
    }

    function test_claim_overCumulative_rejected() public {
        LeanSettlement.Line[] memory ls = _lines();
        bytes32[] memory leaves = _tree(ls);
        // The agent signed only 12 so far: line 0 (10) fits, line 2 (7) would exceed it.
        LeanSettlement.Voucher memory v = _voucher(e0, usd(12 ether), Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);
        _claimLine(v, sig, ls[0], Merkle.proof(leaves, 0));
        bytes32[] memory p2 = Merkle.proof(leaves, 2);
        vm.expectRevert(LeanSettlement.OverCumulative.selector);
        _claimLine(v, sig, ls[2], p2);
    }

    function test_claim_insufficientDeposit_rejected() public {
        vm.prank(payer);
        s.requestWithdraw(usd(995 ether));
        _warpEpochs(2);
        vm.prank(payer);
        s.withdraw();
        // A voucher for the current epoch, but only 5 remain.
        LeanSettlement.Line[] memory ls = _lines();
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0 + 2, usd(22 ether), Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);
        bytes32[] memory p0 = Merkle.proof(leaves, 0);
        vm.expectRevert(LeanSettlement.InsufficientDeposit.selector);
        _claimLine(v, sig, ls[0], p0);
    }

    /// PRD US-003: a withdrawal requested in e cannot complete while e's vouchers are claimable.
    function test_withdrawal_neverRacesClaims() public {
        assertLt(s.CLAIM_WINDOW(), s.WITHDRAW_DELAY());
        Signed memory x = _signed(); // e0 voucher
        vm.prank(payer);
        s.requestWithdraw(usd(1_000 ether)); // also in e0

        // Through e0 + 1 the voucher is claimable and the withdrawal is not complete.
        _warpEpochs(1);
        vm.prank(payer);
        vm.expectRevert(LeanSettlement.TooEarly.selector);
        s.withdraw();
        _claim(x, 0);

        // At e0 + 2 the withdrawal completes, and the window has already closed.
        _warpEpochs(1);
        _expectClaimRevert(x, 2, LeanSettlement.OutsideClaimWindow.selector);
        vm.prank(payer);
        s.withdraw();
        assertEq(usdc.balanceOf(payer), usd(990 ether));
    }

    /// The same holds at the last second of the request epoch.
    function test_withdrawal_requestedLateInEpoch_stillOutlastsWindow() public {
        Signed memory x = _signed();
        vm.warp((uint256(e0) + 1) * EPOCH - 1);
        vm.prank(payer);
        s.requestWithdraw(usd(500 ether));
        (,, uint64 at) = s.account(payer);
        assertGt(at, x.v.epoch + s.CLAIM_WINDOW());
    }

    function test_claim_unknownEntry_rejected() public {
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, keccak256("nobody"), usd(1 ether), true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0, usd(1 ether), Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);
        bytes32[] memory p = Merkle.proof(leaves, 0);
        vm.expectRevert(LeanSettlement.UnknownEntry.selector);
        _claimLine(v, sig, ls[0], p);
    }

    function test_claim_delistedEntry_stillPays() public {
        Signed memory x = _signed();
        vm.prank(contributor);
        s.delistEntry(ENTRY_A);
        _claim(x, 0);
        assertEq(earned(contributor), usd(5.5 ether));
    }

    function test_claim_window() public {
        Signed memory x = _signed();

        // A voucher for a future epoch can't be claimed yet.
        LeanSettlement.Voucher memory future = _voucher(e0 + 1, usd(22 ether), x.v.receiptsRoot);
        bytes memory fsig = _sign(agentPk, future);
        bytes32[] memory p0 = Merkle.proof(x.leaves, 0);
        vm.expectRevert(LeanSettlement.OutsideClaimWindow.selector);
        _claimLine(future, fsig, x.lines[0], p0);

        // e0 + 1 is the last epoch for an e0 voucher; e0 + 2 is closed.
        assertEq(s.CLAIM_WINDOW(), 1);
        _warpEpochs(1);
        _claim(x, 0);
        _warpEpochs(1);
        _expectClaimRevert(x, 2, LeanSettlement.OutsideClaimWindow.selector);
    }

    function test_claimBatch() public {
        Signed memory x = _signed();
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](2);
        bytes[] memory sigs = new bytes[](2);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](2);
        bytes32[][] memory proofs = new bytes32[][](2);
        uint256[2] memory pick = [uint256(0), 2];
        for (uint256 i; i < 2; ++i) {
            vs[i] = x.v;
            sigs[i] = x.sig;
            ls[i] = x.lines[pick[i]];
            proofs[i] = Merkle.proof(x.leaves, pick[i]);
        }
        vm.prank(submitter);
        s.claimBatch(vs, sigs, ls, proofs);

        assertEq(earned(contributor), usd(5.5 ether));
        assertEq(earned(contributor2), usd(3.85 ether));
        assertEq(earned(holder1), usd(0.25 ether));
        assertEq(s.escrow(keccak256(bytes(DOMAIN))), usd(3 ether));
        assertEq(s.escrow(keccak256(bytes(DOMAIN_B))), usd(2.1 ether));
        assertEq(s.claimedOf(payer, agent, e0), usd(17 ether));
        (uint256 bal,,) = s.account(payer);
        assertEq(bal, usd(983 ether));
    }

    function test_claimBatch_allOrNothing() public {
        Signed memory x = _signed();
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](2);
        bytes[] memory sigs = new bytes[](2);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](2);
        bytes32[][] memory proofs = new bytes32[][](2);
        for (uint256 i; i < 2; ++i) {
            vs[i] = x.v;
            sigs[i] = x.sig;
            ls[i] = x.lines[i]; // line 1 failed
            proofs[i] = Merkle.proof(x.leaves, i);
        }
        vm.expectRevert(LeanSettlement.LineFailed.selector);
        s.claimBatch(vs, sigs, ls, proofs);
        assertEq(earned(contributor), 0);
    }

    function test_claimBatch_differentVouchersEachChecked() public {
        Signed memory x = _signed();
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](2);
        bytes[] memory sigs = new bytes[](2);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](2);
        bytes32[][] memory proofs = new bytes32[][](2);
        vs[0] = x.v;
        sigs[0] = x.sig;
        ls[0] = x.lines[0];
        proofs[0] = Merkle.proof(x.leaves, 0);
        vs[1] = _voucher(e0, usd(30 ether), x.v.receiptsRoot); // different voucher, forged signature
        sigs[1] = _sign(otherPk, vs[1]);
        ls[1] = x.lines[2];
        proofs[1] = Merkle.proof(x.leaves, 2);
        vm.expectRevert(LeanSettlement.BadSignature.selector);
        s.claimBatch(vs, sigs, ls, proofs);
    }

    function test_claimBatch_lengthMismatch() public {
        vm.expectRevert(LeanSettlement.LengthMismatch.selector);
        s.claimBatch(
            new LeanSettlement.Voucher[](1), new bytes[](0), new LeanSettlement.Line[](1), new bytes32[][](1)
        );
    }

    // ─────────────────────────────────────────── escrow and domain proofs (R4.14, R4.15, R4.16)

    /// Lists `id` under `domain` and claims one passed 10-unit line on it in the next epoch: 3 go to the site.
    function _accrueOn(bytes32 id, string memory domain) internal {
        _list(contributor, id, domain, usd(1 ether));
        _warpEpochs(1);
        _claimOneLine(id, uint256(id), usd(10 ether), usd(10 ether));
    }

    function test_escrow_aProvenWalletIsPaidItsEscrowAfterTheWait() public {
        Signed memory x = _signed();
        _claim(x, 0);
        bytes32 h = keccak256(bytes(DOMAIN));
        assertEq(s.escrow(h), usd(3 ether));

        vm.expectRevert(Domains.DomainUnproven.selector);
        dm.releaseEscrow(DOMAIN);

        // Anyone may submit the proof; the record decides whom it pays.
        vm.expectEmit(true, true, false, true, address(dm));
        emit Domains.DomainProven(h, DOMAIN, TestZone.SITE, s.epoch() + ESCROW_WAIT);
        vm.prank(submitter);
        dm.claimEscrow(DOMAIN, TestZone.shop());
        (address w, uint64 releaseAt, uint32 inception) = dm.siteOf(DOMAIN);
        assertEq(w, TestZone.SITE);
        assertEq(releaseAt, s.epoch() + ESCROW_WAIT);
        assertEq(inception, TestZone.INCEPTION);

        _warpEpochs(ESCROW_WAIT - 1);
        vm.expectRevert(LeanSettlement.TooEarly.selector);
        dm.releaseEscrow(DOMAIN);

        _warpEpochs(1);
        vm.expectEmit(true, true, false, true, address(dm));
        emit Domains.EscrowClaimed(h, TestZone.SITE, usd(3 ether));
        vm.prank(submitter);
        dm.releaseEscrow(DOMAIN);
        assertEq(usdc.balanceOf(TestZone.SITE), usd(3 ether));
        assertEq(usdc.balanceOf(submitter), 0, "never the submitter");
        assertEq(s.escrow(h), 0);
        vm.expectRevert(LeanSettlement.ZeroAmount.selector);
        dm.releaseEscrow(DOMAIN);
    }

    function test_escrow_sharesAccrueDuringTheWaitAndArePaidDirectlyAfterIt() public {
        bytes32 h = keccak256(bytes(DOMAIN));
        dm.claimEscrow(DOMAIN, TestZone.shop());
        _accrueOn(_id("during"), DOMAIN);
        assertEq(s.escrow(h), usd(3 ether), "during the wait the share is escrowed");
        assertEq(usdc.balanceOf(TestZone.SITE), 0);

        _warpEpochs(ESCROW_WAIT);
        _accrueOn(_id("after"), DOMAIN);
        assertEq(usdc.balanceOf(TestZone.SITE), usd(3 ether), "after it, the share is paid as it is claimed");
        assertEq(s.escrow(h), usd(3 ether), "and what accrued before waits for its release");
        dm.releaseEscrow(DOMAIN);
        assertEq(usdc.balanceOf(TestZone.SITE), usd(6 ether));
    }

    function test_escrow_aSiteTheTransferCannotReachLeavesItsShareInEscrow() public {
        bytes32 h = keccak256(bytes(DOMAIN));
        dm.claimEscrow(DOMAIN, TestZone.shop());
        _warpEpochs(ESCROW_WAIT);
        vm.mockCallRevert(address(usdc), abi.encodeWithSelector(IERC20.transfer.selector, TestZone.SITE), "refused");
        _accrueOn(_id("blocked"), DOMAIN);
        assertEq(s.escrow(h), usd(3 ether), "the claim went through and the share waits");
        assertEq(earned(contributor), usd(5.5 ether), "and every other share was paid");
    }

    function test_escrow_onlyANewerProofNamesAnotherWalletAndTheWaitStartsAgain() public {
        dm.claimEscrow(DOMAIN, TestZone.shop());
        _warpEpochs(ESCROW_WAIT);

        // A replayed older record never takes the escrow away.
        vm.expectRevert(Domains.StaleProof.selector);
        dm.claimEscrow(DOMAIN, TestZone.shopEarlier());
        // The same wallet proven again changes nothing.
        dm.claimEscrow(DOMAIN, TestZone.shop());
        (address w, uint64 releaseAt,) = dm.siteOf(DOMAIN);
        assertEq(w, TestZone.SITE);
        assertLe(releaseAt, s.epoch());

        // A record signed later naming another wallet takes over, and waits in its turn.
        dm.claimEscrow(DOMAIN, TestZone.shopLater());
        uint32 inception;
        (w, releaseAt, inception) = dm.siteOf(DOMAIN);
        assertEq(w, TestZone.SITE2);
        assertEq(releaseAt, s.epoch() + ESCROW_WAIT);
        assertEq(inception, TestZone.INCEPTION + 5 days);
        _accrueOn(_id("moved"), DOMAIN);
        assertEq(usdc.balanceOf(TestZone.SITE), 0, "the old wallet is paid nothing more");
        assertEq(usdc.balanceOf(TestZone.SITE2), 0, "and the new one nothing yet");
        vm.expectRevert(LeanSettlement.TooEarly.selector);
        dm.releaseEscrow(DOMAIN);

        // Nor can the first record, older than the second, win it back.
        vm.expectRevert(Domains.StaleProof.selector);
        dm.claimEscrow(DOMAIN, TestZone.shop());
    }

    function test_escrow_aRecordProvesOnlyTheDomainsOwnUnbrowseName() public {
        bytes4 notIt = FixedDNSSEC.NotTheDomainsRecord.selector;
        vm.expectRevert(notIt);
        dm.claimEscrow(DOMAIN, TestZone.news()); // another domain's record
        vm.expectRevert(notIt);
        dm.claimEscrow(DOMAIN, TestZone.shopApex()); // the domain's own name, not `_unbrowse.`
        vm.expectRevert(notIt);
        dm.claimEscrow(DOMAIN, TestZone.wwwShop()); // a host under it
        // A host proves its own record, and a domain's proof reaches no host under it.
        dm.claimEscrow("www.shop.example", TestZone.wwwShop());
        (address host,,) = dm.siteOf("www.shop.example");
        assertEq(host, TestZone.SITE2);
        (address site,,) = dm.siteOf(DOMAIN);
        assertEq(site, address(0));
    }

    function test_escrow_aRecordMustNameExactlyOneWallet() public {
        vm.expectRevert(FixedDNSSEC.NoWalletInRecord.selector);
        dm.claimEscrow(DOMAIN, TestZone.shopNoWallet());
        vm.expectRevert(FixedDNSSEC.NoWalletInRecord.selector);
        dm.claimEscrow(DOMAIN, TestZone.shopNotHex());
        vm.expectRevert(FixedDNSSEC.TwoWalletsInRecord.selector);
        dm.claimEscrow(DOMAIN, TestZone.shopTwoWallets());
        // Among other strings, in either case.
        dm.claimEscrow(DOMAIN, TestZone.shopAmongOthers());
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, TestZone.MIXED);
    }

    function test_escrow_aProofTheSignaturesDoNotCoverIsRefused() public {
        DNSSEC.RRSetWithSignature[] memory c = abi.decode(TestZone.shop(), (DNSSEC.RRSetWithSignature[]));
        bytes memory txt = c[c.length - 1].rrset;
        txt[txt.length - 1] = txt[txt.length - 1] == bytes1("3") ? bytes1("4") : bytes1("3"); // another wallet
        vm.expectRevert(abi.encodeWithSelector(NoMatchingProof.selector, hex"076578616d706c6500"));
        dm.claimEscrow(DOMAIN, abi.encode(c));

        // Dropping a link of the chain breaks it too.
        c = abi.decode(TestZone.shop(), (DNSSEC.RRSetWithSignature[]));
        DNSSEC.RRSetWithSignature[] memory skipped = new DNSSEC.RRSetWithSignature[](2);
        skipped[0] = c[0];
        skipped[1] = c[3];
        vm.expectRevert();
        dm.claimEscrow(DOMAIN, abi.encode(skipped));

        // And a signature past its expiration proves nothing.
        vm.warp(TestZone.EXPIRATION + 1);
        vm.expectRevert(abi.encodeWithSelector(SignatureExpired.selector, TestZone.EXPIRATION, TestZone.EXPIRATION + 1));
        dm.claimEscrow(DOMAIN, TestZone.shop());
    }

    function test_escrow_everySpellingOfAHostKeysOneEscrow() public {
        _accrueOn(_id("c"), "Shop.Example.");
        bytes32 h = keccak256(bytes(DOMAIN));
        (, bytes32 dh,,) = s.entry(_id("c"));
        assertEq(dh, h);
        assertEq(s.escrow(h), usd(3 ether));

        dm.claimEscrow("SHOP.example", TestZone.shop());
        _warpEpochs(ESCROW_WAIT);
        dm.releaseEscrow("shop.EXAMPLE.");
        assertEq(usdc.balanceOf(TestZone.SITE), usd(3 ether));
    }

    /// The verifier is ENS's, unchanged: it accepts a chain signed on the Internet under the IANA root anchors the node
    /// deploys with. That chain ends in an `_ens` record, which proves nothing to Settlement.
    function test_dnssec_theVerifierAcceptsRecordsSignedUnderTheIanaRoot() public {
        (RouteStakes books, Domains d) = booksFor(address(this), EPOCH, RealDnssec.rootAnchors(), ESCROW_WAIT);
        LeanSettlement onReal =
            new LeanSettlement(usdc, unb, EPOCH, BOND_FLOOR, BOND_OPEN, UNBOND, platform, pool, IIdentityRegistry(address(0)), books, d, address(0));
        FixedDNSSEC real = FixedDNSSEC(onReal.dnssec());
        Domains onRealDomains = onReal.domains();
        vm.warp(RealDnssec.AT);
        (bytes memory rrs,) = real.verifyRRSet(RealDnssec.ethlab());
        bytes memory record = bytes("a=0xfdb33f8ac7ce72d7d4795dd8610e323b4c122fbb");
        assertEq(_tail(rrs, record.length), record, "the TXT record of _ens.ethlab.xyz");

        vm.expectRevert(FixedDNSSEC.NotTheDomainsRecord.selector);
        onRealDomains.claimEscrow("ethlab.xyz", abi.encode(RealDnssec.ethlab()));
        // The test zone's root is not the Internet's.
        vm.warp(TestZone.T);
        vm.expectRevert();
        onRealDomains.claimEscrow(DOMAIN, TestZone.shop());
    }

    function _tail(bytes memory b, uint256 n) internal pure returns (bytes memory t) {
        t = new bytes(n);
        for (uint256 i; i < n; ++i) {
            t[i] = b[b.length - n + i];
        }
    }

    /// A listing names its site's host, kept in canonical form; one naming something else isn't credited. One naming no
    /// site at all is a skill's (`test_skill_*`).
    function test_listing_refusesANameThatIsNotAHostname() public {
        string[5] memory bad = [".", "shop..example", ".shop.example", "shop example", unicode"shöp.example"];
        bytes32 id = _id("c");
        for (uint256 i; i < bad.length; ++i) {
            vm.expectRevert(FixedDNSSEC.BadDomain.selector);
            this.showFor(contributor, id, bad[i]);
        }
        vm.expectRevert(FixedDNSSEC.BadDomain.selector);
        dm.claimEscrow("shop..example", TestZone.shop());
    }

    // ─────────────────────────────────────────── the entry bond, listing, holding

    function test_bond_view() public view {
        // The contributor joined on listing at a base of BOND_OPEN (a quiet genesis epoch); setUp filled it to its base.
        // One bond per wallet, no per-route locks.
        (uint256 filled, uint256 base, uint256 assigned, uint64 je, uint256 unbonding, uint64 at,) = s.bondOf(contributor);
        assertEq(filled, BOND_OPEN);
        assertEq(base, BOND_OPEN, "withholding fills to the base price (R6.8)");
        assertEq(assigned, 0, "nothing assigned to a route");
        assertEq(je, e0);
        assertEq(unbonding, 0);
        assertEq(at, 0);
    }

    /// For `expectRevert` around a whole showing.
    function showFor(address who, bytes32 id, string memory domain) external {
        _show(who, id, domain);
    }

    function test_listing_needsNoBondUpFront() public {
        // Listing posts nothing up front (R6.8): a wallet with no bond and no transaction of its own lists and joins
        // when its listing is first shown, by anyone (§76 item 2).
        address nobody = _named("nobody");
        bytes32 e = _id("e");
        _show(nobody, e, DOMAIN);
        (address c,,, bool live) = s.entry(e);
        assertEq(c, nobody);
        assertTrue(live);
        (uint256 filled, uint256 base,,,,,) = s.bondOf(nobody);
        assertEq(filled, 0); // nothing posted
        assertEq(base, BOND_OPEN); // but joined, base fixed at the join price
    }

    function test_holding_needsNoBond() public {
        // Holding locks nothing (R6.3): a holder serves as many routes as it likes.
        RouteStakes L = s.stakes();
        assertTrue(L.holding(holder1, ENTRY_A));
        _hold(holder1, ENTRY_B);
        assertTrue(L.holding(holder1, ENTRY_B));
        vm.prank(holder1);
        vm.expectRevert(RouteStakes.AlreadyHolding.selector);
        L.holdRoute(ENTRY_A);
    }

    function test_listing_creditsTheContentOnFirstShowing() public {
        bytes32 id = _id("c");
        vm.prank(contributor);
        s.setFee(usd(2 ether));
        _show(contributor, id, DOMAIN);
        (address c, bytes32 dh, uint256 fee, bool live) = s.entry(id);
        assertEq(c, contributor);
        assertEq(dh, keccak256(bytes(DOMAIN)));
        assertEq(fee, usd(2 ether));
        assertTrue(live);
    }

    /// A later listing of the same content changes nothing, delisted or not; only its contributor relists it.
    function test_listing_firstListerKeepsIt() public {
        _show(contributor2, ENTRY_A, DOMAIN);
        (address c,,,) = s.entry(ENTRY_A);
        assertEq(c, contributor, "a later copy is skipped");

        vm.prank(contributor);
        s.delistEntry(ENTRY_A);
        _show(contributor2, ENTRY_A, DOMAIN);
        (c,,,) = s.entry(ENTRY_A);
        assertEq(c, contributor, "delisted, still its contributor's");
        vm.prank(contributor2);
        vm.expectRevert(LeanSettlement.NotContributor.selector);
        s.relistEntry(ENTRY_A);

        // Only the first lister can relist it.
        vm.startPrank(contributor);
        s.setFee(usd(3 ether));
        s.relistEntry(ENTRY_A);
        vm.expectRevert(LeanSettlement.EntryNotLive.selector);
        s.relistEntry(ENTRY_A);
        vm.stopPrank();
        (,, uint256 fee, bool live) = s.entry(ENTRY_A);
        assertEq(fee, usd(3 ether));
        assertTrue(live);
    }

    function test_setFee_pricesEveryEntryOfTheNode() public {
        bytes32 second = _id("c");
        _list(contributor, second, DOMAIN, usd(1 ether));

        vm.expectEmit(true, false, false, true, address(s));
        emit LeanSettlement.FeeSet(contributor, usd(9 ether));
        vm.prank(contributor);
        s.setFee(usd(9 ether));
        (,, uint256 a,) = s.entry(ENTRY_A);
        (,, uint256 b,) = s.entry(second);
        assertEq(a, usd(9 ether));
        assertEq(b, usd(9 ether));
        assertEq(s.feeOf(contributor), usd(9 ether));

        // Another node's price is its own.
        (,, uint256 otherFee,) = s.entry(ENTRY_B);
        assertEq(otherFee, usd(1 ether));
    }

    function test_delist_unbondsNothing() public {
        vm.prank(contributor);
        s.delistEntry(ENTRY_A);
        (,,, bool live) = s.entry(ENTRY_A);
        assertFalse(live);
        // One bond stands behind all entries; delisting unbonds nothing.
        (uint256 filled,,,, uint256 unbonding,,) = s.bondOf(contributor);
        assertEq(filled, BOND_OPEN);
        assertEq(unbonding, 0);
    }

    function test_delist_contributorOnly_and_onlyLive() public {
        vm.prank(contributor2);
        vm.expectRevert(LeanSettlement.NotContributor.selector);
        s.delistEntry(ENTRY_A);
        vm.startPrank(contributor);
        s.delistEntry(ENTRY_A);
        vm.expectRevert(LeanSettlement.EntryNotLive.selector);
        s.delistEntry(ENTRY_A);
        vm.stopPrank();
    }

    function test_releaseHold() public {
        RouteStakes L = s.stakes();
        vm.prank(holder1);
        L.releaseHold(ENTRY_A);
        assertFalse(L.holding(holder1, ENTRY_A));
        // No pledge to unbond: it can hold again at once.
        _hold(holder1, ENTRY_B);
        assertTrue(L.holding(holder1, ENTRY_B));
        vm.prank(holder1);
        vm.expectRevert(RouteStakes.NotHolding.selector);
        L.releaseHold(ENTRY_A);
    }

    function test_unbond_onlyExcessAboveBase_afterDelay() public {
        // The contributor's bond is exactly at its base price, so nothing is above it to withdraw.
        vm.prank(contributor);
        vm.expectRevert(LeanSettlement.AboveFilled.selector);
        s.requestUnbond(1);

        // Post 5 more; now 5 is above the base price and may unbond.
        _postBond(contributor, 5 ether);
        vm.startPrank(contributor);
        vm.expectRevert(LeanSettlement.AboveFilled.selector);
        s.requestUnbond(5 ether + 1);
        s.requestUnbond(5 ether);
        (uint256 filled,,,, uint256 unbonding, uint64 at,) = s.bondOf(contributor);
        assertEq(filled, BOND_OPEN);
        assertEq(unbonding, 5 ether);
        assertEq(at, e0 + UNBOND);
        vm.expectRevert(LeanSettlement.TooEarly.selector);
        s.unbond();
        vm.stopPrank();

        _warpEpochs(UNBOND);
        uint256 bal = unb.balanceOf(contributor);
        vm.prank(contributor);
        s.unbond();
        assertEq(unb.balanceOf(contributor), bal + 5 ether);
        vm.prank(contributor);
        vm.expectRevert(LeanSettlement.NothingPending.selector);
        s.unbond();
    }

    // ─────────────────────────────────────────── leaving (R6.14)

    function test_leave_releasesTheWholeBondWhateverTheBase() public {
        // At its base price, nothing of the bond can be unbonded on request...
        vm.prank(contributor);
        vm.expectRevert(LeanSettlement.AboveFilled.selector);
        s.requestUnbond(1);
        // ...but the wallet can leave, and then all of it unbonds.
        vm.expectEmit(true, false, false, true, address(s));
        emit LeanSettlement.Left(contributor, BOND_OPEN, e0 + UNBOND);
        vm.prank(contributor);
        s.leave();
        (uint256 filled, uint256 base, uint256 assigned, uint64 joined, uint256 unbonding, uint64 at, bool left) =
            s.bondOf(contributor);
        assertEq(filled, 0);
        assertEq(base, 0, "no base");
        assertEq(assigned, 0, "nothing assigned");
        assertEq(joined, 0);
        assertEq(unbonding, BOND_OPEN);
        assertEq(at, e0 + UNBOND);
        assertTrue(left);

        _warpEpochs(UNBOND - 1);
        vm.prank(contributor);
        vm.expectRevert(LeanSettlement.TooEarly.selector);
        s.unbond();
        _warpEpochs(1);
        vm.prank(contributor);
        s.unbond();
        assertEq(unb.balanceOf(contributor), BOND_OPEN, "exactly what it held");
        vm.prank(contributor);
        vm.expectRevert(LeanSettlement.NothingPending.selector);
        s.unbond();
    }

    function test_leave_takesEveryEntryOutOfTheLiveSetAtOnce() public {
        bytes32 second = _id("second");
        _list(contributor, second, DOMAIN, usd(1 ether));
        vm.prank(contributor);
        s.leave();
        (,,, bool liveA) = s.entry(ENTRY_A);
        (,,, bool liveB) = s.entry(second);
        assertFalse(liveA);
        assertFalse(liveB);
        (,,, bool otherLive) = s.entry(ENTRY_B);
        assertTrue(otherLive, "another wallet's entries stay");
        vm.prank(contributor);
        vm.expectRevert(LeanSettlement.EntryNotLive.selector);
        s.delistEntry(ENTRY_A);
        // The entry stays its contributor's: nobody else can take it over.
        _show(contributor2, ENTRY_A, DOMAIN);
        (address c,,,) = s.entry(ENTRY_A);
        assertEq(c, contributor);
    }

    function test_leave_claimsGoOnVestingAndLinesSignedBeforeStillPay() public {
        Signed memory x = _signed(); // signed while it was in
        vm.prank(contributor);
        s.leave();
        // Lines on its entries are still claimed, paid in full: a wallet that left has no bond to fill.
        _claim(x, 0);
        _claimOneLine(ENTRY_A, 7, usd(10 ether), usd(20 ether));
        assertEq(earned(contributor), usd(11 ether));
        assertEq(_filled(contributor), 0, "nothing withheld into a bond it gave up");
        _warpEpochs(s.VEST_EPOCHS());
        vm.prank(contributor);
        assertEq(s.withdrawVested(), usd(11 ether), "and every claim vests to it as before");
    }

    function test_leave_listingAgainIsANewJoinAtThePriceThen() public {
        vm.prank(contributor);
        s.leave();
        _warpEpochs(5);
        uint256 price = s.joinPriceNow();
        assertLt(price, BOND_OPEN, "quiet epochs lowered the price");
        vm.expectEmit(true, false, false, true, address(s));
        emit LeanSettlement.Joined(contributor, s.epoch(), price);
        vm.prank(contributor);
        s.relistEntry(ENTRY_A);
        (uint256 filled, uint256 base,, uint64 joined, uint256 unbonding,, bool left) = s.bondOf(contributor);
        assertEq(filled, 0, "a new bond, from zero");
        assertEq(base, price, "at the price then");
        assertEq(joined, s.epoch());
        assertEq(unbonding, BOND_OPEN, "the old bond still on its way out");
        assertFalse(left);
        (,,, bool live) = s.entry(ENTRY_A);
        assertTrue(live, "relisted");
        (,,, bool second) = s.entry(_id("never relisted"));
        assertFalse(second);
    }

    function test_leave_takesWhatWasAlreadyUnbondingAlongAndRestartsItsWait() public {
        _postBond(contributor, 5 ether);
        vm.prank(contributor);
        s.requestUnbond(5 ether);
        _warpEpochs(10);
        vm.prank(contributor);
        s.leave();
        (,,,, uint256 unbonding, uint64 at,) = s.bondOf(contributor);
        assertEq(unbonding, BOND_OPEN + 5 ether);
        assertEq(at, e0 + 10 + UNBOND, "nothing leaves before the whole bond can");
    }

    function test_leave_aWalletWithNothingToLeaveIsRefused() public {
        vm.prank(makeAddr("stranger"));
        vm.expectRevert(LeanSettlement.NotJoined.selector);
        s.leave();
        vm.startPrank(contributor);
        s.leave();
        vm.expectRevert(LeanSettlement.NotJoined.selector);
        s.leave();
        vm.stopPrank();
    }

    function test_leave_aWalletThatPostedNothingGetsBackTheUnbItsClaimsBought() public {
        (address w, bytes32 fe) = _freshWallet("withheld-only", 0);
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        uint256 filled = _filled(w);
        assertGt(filled, 0);
        vm.prank(w);
        s.leave();
        _warpEpochs(UNBOND);
        vm.prank(w);
        s.unbond();
        assertEq(unb.balanceOf(w), filled);
        assertEq(
            unb.balanceOf(address(s)), _filled(contributor) + _filled(contributor2), "every other bond still covered"
        );
    }

    /// R6.14 as a property: whatever a wallet posted, had withheld and had unbonding, leaving returns exactly that,
    /// `unbondEpochs` after it leaves, and never more.
    function testFuzz_aWalletThatLeavesGetsBackExactlyWhatItHeld(uint256 posted, uint256 lines, uint256 out, uint8 wait)
        public
    {
        posted = bound(posted, 0, 3 * BOND_OPEN);
        lines = bound(lines, 0, 4);
        (address w, bytes32 fe) = _freshWallet("fuzzed", posted);
        for (uint256 i; i < lines; ++i) {
            _claimOneLine(fe, i, usd(10 ether), usd(10 ether) * (i + 1));
        }
        (uint256 filled, uint256 base,,,,,) = s.bondOf(w);
        if (filled > base) {
            out = bound(out, 0, filled - base);
            if (out != 0) {
                vm.prank(w);
                s.requestUnbond(out);
            }
        }
        _warpEpochs(uint64(bound(wait, 0, 40)));
        (uint256 f, , , , uint256 u, ,) = s.bondOf(w);
        uint256 held = f + u;
        vm.prank(w);
        s.leave();
        if (held == 0) {
            vm.prank(w);
            vm.expectRevert(LeanSettlement.NothingPending.selector);
            s.unbond();
            return;
        }
        uint64 at = s.epoch() + UNBOND;
        _warpEpochs(UNBOND - 1);
        vm.prank(w);
        vm.expectRevert(LeanSettlement.TooEarly.selector);
        s.unbond();
        _warpEpochs(1);
        assertEq(s.epoch(), at);
        uint256 before = unb.balanceOf(w);
        vm.prank(w);
        s.unbond();
        assertEq(unb.balanceOf(w) - before, held, "exactly its filled plus its unbonding");
        (f,,,, u,,) = s.bondOf(w);
        assertEq(f + u, 0, "and nothing more is owed it");
    }

    function test_zeroStart_withholdsHalfIntoBond() public {
        // A fresh contributor posts no bond; it joins on listing with base = BOND_OPEN, filled 0.
        address freshc = _named("freshc");
        bytes32 fe = _id("fresh");
        _list(freshc, fe, DOMAIN, usd(1 ether));
        (uint256 filled0, uint256 base,,,,,) = s.bondOf(freshc);
        assertEq(filled0, 0);
        assertEq(base, BOND_OPEN);

        // A 10-USDC passed line pays freshc 55% = 5.5. Half is withheld (R6.9) and buys UNB through the pool for the
        // bond (R6.8); half vests. The whole share is still freshc's: the USDC vesting and the UNB it bought.
        uint256 bought = pool.quoteUnbOut(usd(2.75 ether));
        vm.expectEmit(true, false, false, true, address(s));
        emit LeanSettlement.BondWithheld(freshc, usd(2.75 ether), bought, bought);
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        (uint256 filled1,,,,,,) = s.bondOf(freshc);
        assertEq(filled1, bought, "the bond grows by the UNB bought, never the USDC withheld");
        assertLt(filled1, 2.75 ether, "the pool's fee and price apply");
        assertEq(earned(freshc), usd(2.75 ether));

        // Fill the rest of the bond; the next claim is paid in full.
        _postBond(freshc, BOND_OPEN - filled1);
        _claimOneLine(fe, 1, usd(10 ether), usd(20 ether));
        (uint256 filled2,,,,,,) = s.bondOf(freshc);
        assertEq(filled2, BOND_OPEN); // nothing more withheld once at the base price
        assertEq(earned(freshc), usd(2.75 ether) + usd(5.5 ether));
    }

    function test_earningsAreTheWalletsWhateverTheBond() public {
        // Stake never changes what a claim credits: short or full, freshc's full 55% is its own, the USDC vesting plus
        // the USDC that bought its bond's UNB.
        address freshc = _named("freshc2");
        bytes32 fe = _id("fresh2");
        _list(freshc, fe, DOMAIN, usd(1 ether));
        uint256 reserve = pool.reserveUsdc();
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        uint256 withheld = pool.reserveUsdc() - reserve; // the burn share never swaps at a claim
        assertEq(withheld + earned(freshc), usd(5.5 ether));
        assertEq(withheld, usd(2.75 ether), "at most half is withheld");
    }

    function test_withholdingFillsOnlyToTheBase_whateverTheFees() public {
        // R6.22 retired (spec §71): a wallet earning twice another's fees is still filled to its base price only, so
        // with both bonds full neither has anything withheld, however the fees fall.
        _claimOneLine(ENTRY_A, 10, usd(20 ether), usd(20 ether));
        _claimOneLine(ENTRY_B, 11, usd(10 ether), usd(30 ether));
        _warpEpochs(1);
        _claimOneLine(ENTRY_A, 12, usd(20 ether), usd(20 ether));
        assertEq(earned(contributor), usd(22 ether), "paid in full: nothing withheld");
        assertEq(_filled(contributor), BOND_OPEN);
        assertEq(_filled(contributor2), BOND_OPEN);
    }

    function test_basePrice_foldsDownAsPriceFalls() public {
        // A wallet joins at the opening price, then the price falls over quiet epochs. Its base folds to the lowest
        // close since it joined (R6.10), so a later fall lowers what it fills to and a wave never leaves it overcharged.
        address w = _named("waver");
        _list(w, _id("wave"), DOMAIN, usd(1 ether)); // joins at the opening price
        (, uint256 base0,,,,,) = s.bondOf(w);
        assertEq(base0, BOND_OPEN);

        _warpEpochs(3); // quiet epochs: each close falls ~12.5%
        _postBond(w, 1); // any write folds the base to the lowest close
        (, uint256 base1,,,,,) = s.bondOf(w);
        assertLt(base1, BOND_OPEN);
        assertGe(base1, BOND_FLOOR);

        // The fold is idempotent; it never climbs back.
        _postBond(w, 1);
        (, uint256 base2,,,,,) = s.bondOf(w);
        assertEq(base2, base1);
    }

    // ─────────────────────────────────────────── listing roots

    function test_postRoot_anyoneWithNoBond_recordsTheBlock() public {
        address stranger = makeAddr("stranger");
        bytes32[] memory leaves = new bytes32[](3);
        leaves[0] = keccak256("listing-1");
        leaves[1] = keccak256("listing-2");
        leaves[2] = keccak256("listing-3");
        bytes32 root = Merkle.root(leaves);
        vm.roll(42);
        uint256 held = unb.balanceOf(address(s));
        vm.expectEmit(true, true, false, true, address(s));
        emit LeanSettlement.RootPosted(root, stranger, 42);
        vm.prank(stranger);
        s.postRoot(root);
        assertEq(s.rootBlock(root), 42);
        // Nothing was asked of the poster: no bond posted, no token moved.
        (uint256 filled,,, uint64 joined,,,) = s.bondOf(stranger);
        assertEq(filled, 0);
        assertEq(joined, 0);
        assertEq(unb.balanceOf(address(s)), held);
    }

    function test_postRoot_postedAgainKeepsItsFirstBlock() public {
        bytes32 root = keccak256("root");
        vm.roll(10);
        vm.prank(contributor);
        s.postRoot(root);
        vm.roll(99);
        vm.recordLogs();
        vm.prank(contributor2);
        s.postRoot(root);
        assertEq(vm.getRecordedLogs().length, 0, "a repeat post says nothing");
        assertEq(s.rootBlock(root), 10, "a later post never moves a listing's priority");
    }

    function test_postRoot_refusesTheZeroRoot() public {
        vm.expectRevert(LeanSettlement.ZeroRoot.selector);
        s.postRoot(bytes32(0));
    }

    function test_rootBlock_aRootNeverPostedReadsZero() public view {
        assertEq(s.rootBlock(keccak256("never posted")), 0);
    }

    function test_constructorViews() public view {
        assertEq(address(s.unb()), address(unb));
        assertEq(address(s.usdc()), address(usdc));
        assertEq(s.epochLength(), EPOCH);
        assertEq(s.bondFloor(), BOND_FLOOR);
        assertEq(s.bondOpen(), BOND_OPEN);
        assertEq(s.unbondEpochs(), UNBOND);
        assertEq(s.bondPrice(), BOND_OPEN);
        assertEq(s.platform(), platform);
        assertEq(address(s.pool()), address(pool));
        assertEq(dnssec.anchors(), TestZone.anchors());
        assertEq(dm.escrowWait(), ESCROW_WAIT);
        assertEq(address(s.domains()), address(dm));
        assertEq(dm.dnssec(), s.dnssec());
        assertEq(s.epoch(), uint64(block.timestamp / EPOCH));
    }

    // ─────────────────────────────────────────── the pool: withholding and the burn swap (R6.8, R6.9, R4.6)

    /// A fresh wallet that has listed its own entry and posted `posted` UNB.
    function _freshWallet(string memory name, uint256 posted) internal returns (address w, bytes32 fe) {
        w = _named(name);
        fe = _id(name);
        _list(w, fe, DOMAIN, usd(1 ether));
        if (posted != 0) _postBond(w, posted);
    }

    function test_theShortfallIsReadInUsdcAtTheSwapsQuote() public {
        // One UNB short: half the 5.5 share would overfill the bond, so only what one UNB costs at the pool is withheld.
        (address w, bytes32 fe) = _freshWallet("one-short", BOND_OPEN - 1 ether);
        uint256 cost = pool.quoteUsdcIn(1 ether);
        assertLt(cost, usd(2.75 ether));
        // The quote rounds up by a unit of USDC: what that unit buys is as far past the base as the bond can go.
        uint256 aUnit = pool.quoteUnbOut(2);
        uint256 bought = pool.quoteUnbOut(cost);
        vm.expectEmit(true, false, false, true, address(s));
        emit LeanSettlement.BondWithheld(w, cost, bought, BOND_OPEN - 1 ether + bought);
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        (uint256 filled, uint256 base,,,,,) = s.bondOf(w);
        assertGe(filled, base, "the bond reaches its base price");
        assertLt(filled - base, 1e6 + aUnit, "and passes it by no more than the quote's rounding");
        assertEq(earned(w), usd(5.5 ether) - cost, "paid plus withheld is the claim");
        // Full now, so the next claim is paid in full.
        _claimOneLine(fe, 1, usd(10 ether), usd(20 ether));
        assertEq(earned(w), usd(11 ether) - cost);
    }

    function test_aClaimIsPaidInFullWhenNoPoolIsNamed() public {
        _deploy(IUnbPool(address(0)));
        (address w, bytes32 fe) = _freshWallet("no-pool", 0);
        vm.expectEmit(true, false, false, true, address(s));
        emit LeanSettlement.WithholdSkipped(w, usd(5.5 ether), LeanSettlement.NoSwap.NoPool);
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        assertEq(earned(w), usd(5.5 ether), "nothing withheld");
        assertEq(_filled(w), 0);
        assertEq(s.burnBuffer(), usd(1 ether), "the burn share waits in the buffer");
        assertEq(usdc.balanceOf(BURN), 0, "and is never sent to the burn address");
    }

    function test_aPoolTooThinForTheSwapPaysTheClaimInFull() public {
        // Ten USDC of depth: buying 2.75 would move the price far past MAX_IMPACT_BPS, a sandwich's opening.
        UnbPool thin = _seededPool(usd(10 ether), usd(10 ether));
        _deploy(thin);
        (address w, bytes32 fe) = _freshWallet("thin", 0);
        vm.expectEmit(true, false, false, true, address(s));
        emit LeanSettlement.WithholdSkipped(w, usd(5.5 ether), LeanSettlement.NoSwap.PriceImpact);
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        assertEq(earned(w), usd(5.5 ether));
        assertEq(thin.reserveUsdc(), usd(10 ether), "the pool was never traded");
    }

    /// A swap smaller than the probe's divisor (a few units, as the withheld share of a small fee is in a USDC of 6
    /// decimals) is probed too: one that would move a thin pool by more than MAX_IMPACT_BPS isn't made.
    function test_aSwapOfAFewUnitsIsStillProbedForItsImpact() public {
        UnbPool thin = _seededPool(1_000, 1_000 * 1e12);
        _deploy(thin);
        // A line of 300 units: the contributor's 165 withholds 82, which would move a pool of 1,000 by about 8%.
        (address w, bytes32 fe) = _freshWallet("few-units", 0);
        uint256 amount = 300;
        vm.expectEmit(true, false, false, true, address(s));
        emit LeanSettlement.WithholdSkipped(w, 165, LeanSettlement.NoSwap.PriceImpact);
        _claimOneLine(fe, 0, amount, amount);
        assertEq(thin.reserveUsdc(), 1_000, "the pool was never traded");
        assertEq(earned(w), 165);
    }

    function test_aPoolWithNothingToSellPaysTheClaimInFull() public {
        UnbPool empty = new UnbPool(usdc, unb);
        _deploy(empty);
        (address w, bytes32 fe) = _freshWallet("empty", 0);
        vm.expectEmit(true, false, false, true, address(s));
        emit LeanSettlement.WithholdSkipped(w, usd(5.5 ether), LeanSettlement.NoSwap.NoLiquidity);
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        assertEq(earned(w), usd(5.5 ether));
    }

    function test_aPoolThatBreaksItsQuoteNeverBlocksAClaim() public {
        for (uint8 f; f < 4; ++f) {
            uint256 snap = vm.snapshotState();
            BrokenPool broken = new BrokenPool(pool, BrokenPool.Fault(f));
            unb.faucet(address(broken), 100 ether);
            _deploy(broken);
            (address w, bytes32 fe) = _freshWallet("broken", 0);
            uint256 heldUnb = unb.balanceOf(address(s));
            vm.expectEmit(true, false, false, true, address(s));
            emit LeanSettlement.WithholdSkipped(w, usd(5.5 ether), LeanSettlement.NoSwap.PoolFailed);
            _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
            assertEq(earned(w), usd(5.5 ether), "paid in full");
            assertEq(_filled(w), 0, "nothing reached the bond");
            assertEq(unb.balanceOf(address(s)), heldUnb, "the failed swap unwound whole");
            assertEq(usdc.allowance(address(s), address(broken)), 0, "and left the pool no allowance");
            vm.revertToState(snap);
        }
    }

    function test_aClaimSentTooLittleGasForItsSwapNeverSkipsTheWithholding() public {
        // Whoever submits a claim picks its gas. Starving the swap must revert the claim, never pay it in full: at
        // every gas limit, either the claim fails or the short bond is withheld into.
        (address w, bytes32 fe) = _freshWallet("starved", 0);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, fe, usd(10 ether), true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(s.epoch(), usd(10 ether), Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);
        bytes32[] memory proof = Merkle.proof(leaves, 0);
        uint256 snap = vm.snapshotState();
        uint256 g = gasleft();
        _claimLine(v, sig, ls[0], proof);
        uint256 needed = g - gasleft();
        vm.revertToState(snap);
        uint256 passed;
        (LeanSettlement.Voucher[] memory vs, bytes[] memory sigs, LeanSettlement.Line[] memory one, bytes32[][] memory ps) =
            _one(v, sig, ls[0], proof);
        for (uint256 gas = needed + 20_000; gas > 60_000; gas -= 3_000) {
            snap = vm.snapshotState();
            try s.claimBatch{gas: gas}(vs, sigs, one, ps) {
                ++passed;
                assertGt(_filled(w), 0, "a claim that went through withheld into the bond");
            } catch {}
            vm.revertToState(snap);
        }
        assertGt(passed, 0);
    }

    /// R10.3, R1.10: every address is fixed at construction, and nobody, the deployer and the platform included, can
    /// name another pool, bind a domain or act as an admin: there is no such function to call.
    function test_nothingCanBeChangedAfterDeployment() public {
        UnbPool next = _seededPool(usd(SEED), SEED);
        address[3] memory who = [address(this), platform, contributor];
        bytes[3] memory calls = [
            abi.encodeWithSignature("setPool(address)", address(next)),
            abi.encodeWithSignature("bindDomain(string,address)", DOMAIN, siteOwner),
            abi.encodeWithSignature("admin()")
        ];
        for (uint256 i; i < who.length; ++i) {
            for (uint256 j; j < calls.length; ++j) {
                vm.prank(who[i]);
                (bool ok,) = address(s).call(calls[j]);
                assertFalse(ok, "no such function");
            }
        }
        assertEq(address(s.pool()), address(pool));
        assertEq(s.dnssec(), address(dnssec));
        // The pool named at construction is the one withholding swaps through, for good.
        (address w, bytes32 fe) = _freshWallet("fixed-pool", 0);
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        assertGt(_filled(w), 0);
        assertEq(next.reserveUsdc(), usd(SEED), "another pool is never traded");
    }

    function test_aPoolOfAnotherPairIsRefused() public {
        UNB another = new UNB();
        UnbPool elsewhere = new UnbPool(usdc, another);
        (RouteStakes st, Domains d) = booksFor(address(this), EPOCH, TestZone.anchors(), ESCROW_WAIT);
        vm.expectRevert(LeanSettlement.WrongPool.selector);
        new LeanSettlement(usdc, unb, EPOCH, BOND_FLOOR, BOND_OPEN, UNBOND, platform, elsewhere, IIdentityRegistry(address(0)), st, d, address(0));
        UnbPool flipped = new UnbPool(IERC20(address(unb)), IERC20(address(usdc)));
        (st, d) = booksFor(address(this), EPOCH, TestZone.anchors(), ESCROW_WAIT);
        vm.expectRevert(LeanSettlement.WrongPool.selector);
        new LeanSettlement(usdc, unb, EPOCH, BOND_FLOOR, BOND_OPEN, UNBOND, platform, flipped, IIdentityRegistry(address(0)), st, d, address(0));
    }

    /// The verifier is Settlement's own, made by its constructor: ENS's RSA/SHA-256 and P-256 algorithms and SHA-256
    /// digest, nothing else, and no owner who could change that (R10.3).
    function test_theVerifierIsSettlementsOwnAndNobodyCanChangeIt() public {
        assertEq(dnssec.owner(), address(0), "FixedDNSSEC gave up its owner");
        assertEq(address(dnssec.algorithms(8)).code, type(RSASHA256Algorithm).runtimeCode);
        assertEq(address(dnssec.algorithms(13)).code, type(P256SHA256Algorithm).runtimeCode);
        assertEq(address(dnssec.digests(2)).code, type(SHA256Digest).runtimeCode);
        uint8[4] memory sha1 = [5, 7, 253, 254];
        for (uint256 i; i < sha1.length; ++i) {
            assertEq(address(dnssec.algorithms(sha1[i])), address(0), "no SHA-1 and no dummy algorithm");
        }
        assertEq(address(dnssec.digests(1)), address(0), "no SHA-1 digest");
        Algorithm p256 = dnssec.algorithms(13);
        vm.expectRevert();
        dnssec.setAlgorithm(8, p256);
        Digest none = dnssec.digests(1);
        vm.expectRevert();
        dnssec.setDigest(2, none);
        vm.expectRevert();
        dnssec.setOwner(address(this));
    }

    function test_poolBuyIsOnlyTheContractsOwn() public {
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.poolBuy(usd(1 ether), type(uint256).max);
    }

    // ─────────────────────────────────────────── the burn batch (R4.6)

    /// A claim never swaps to burn: its burn share joins the buffer, and the pool and UNB's supply are untouched.
    function test_aClaimAddsItsBurnShareToTheBufferAndNeverSwapsToBurn() public {
        uint256 supply = unb.totalSupply();
        vm.recordLogs();
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        _claimOneLine(ENTRY_A, 1, usd(10 ether), usd(20 ether));
        assertEq(_swaps(vm.getRecordedLogs()), 0, "the bond is full and the burn waits: no swap");
        assertEq(s.burnBuffer(), usd(2 ether), "the 5% burn and the unserved 5% of each line");
        assertEq(unb.totalSupply(), supply);
        assertEq(pool.reserveUsdc(), usd(SEED));
        assertEq(usdc.balanceOf(BURN), 0);
    }

    function test_burnBatchSwapsTheBufferForUnbAndBurnsIt() public {
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        uint256 bought = pool.quoteUnbOut(usd(1 ether));
        uint256 held = unb.balanceOf(address(s));
        uint256 supply = unb.totalSupply();
        uint64 e = s.epoch();
        assertEq(s.nextBurnEpoch(), 0, "no batch yet");
        vm.expectEmit(true, true, false, true, address(s));
        emit LeanSettlement.BurnBatched(e, submitter, usd(1 ether), bought, 0, 0);
        vm.prank(submitter);
        (uint256 usdcIn, uint256 burned, uint256 reimbursed) = s.burnBatch();
        assertEq(usdcIn, usd(1 ether));
        assertEq(burned, bought);
        assertEq(reimbursed, 0, "no base fee, so no gas to repay");
        assertEq(unb.totalSupply(), supply - bought, "the UNB it bought is destroyed");
        assertEq(unb.balanceOf(address(s)), held, "none of it stays");
        assertEq(pool.reserveUsdc(), usd(SEED) + usd(1 ether));
        assertEq(s.burnBuffer(), 0);
        assertEq(s.nextBurnEpoch(), e + 1);
        assertEq(usdc.balanceOf(BURN), 0, "no USDC is ever sent to the burn address");
        assertEq(usdc.allowance(address(s), address(pool)), 0);
    }

    function test_burnBatchRunsOnceAnEpoch() public {
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        s.burnBatch();
        _claimOneLine(ENTRY_A, 1, usd(10 ether), usd(20 ether));
        vm.expectRevert(LeanSettlement.TooEarly.selector);
        s.burnBatch();
        assertEq(s.burnBuffer(), usd(1 ether), "the second epoch's share waits");
        _warpEpochs(1);
        s.burnBatch();
        assertEq(s.burnBuffer(), 0);
    }

    function test_burnBatchOfAnEmptyBufferIsRefused() public {
        vm.expectRevert(LeanSettlement.ZeroAmount.selector);
        s.burnBatch();
        assertEq(s.nextBurnEpoch(), 0, "and the epoch's batch is still to run");
    }

    /// One batch swaps at most 0.5% of the pool's USDC reserve; the rest waits for later epochs, then goes too.
    function test_burnBatchSwapsAtMostItsShareOfThePool() public {
        UnbPool small = _seededPool(usd(1_000 ether), 1_000 ether);
        _deploy(small);
        _claimOneLine(ENTRY_A, 0, usd(100 ether), usd(100 ether)); // 10 USDC to burn against a cap of 5
        assertEq(s.burnBuffer(), usd(10 ether));
        (uint256 usdcIn,,) = s.burnBatch();
        assertEq(usdcIn, usd(5 ether), "0.5% of 1,000");
        assertEq(s.burnBuffer(), usd(5 ether), "the rest waits");
        _warpEpochs(1);
        (usdcIn,,) = s.burnBatch();
        assertEq(usdcIn, usd(5 ether), "0.5% of 1,005 covers what was left");
        assertEq(s.burnBuffer(), 0);
        assertEq(small.reserveUsdc(), usd(1_010 ether));
    }

    /// A batch that can't swap moves nothing: no pool, a pool with nothing to sell, or a pool that breaks its word.
    /// It reverts with the reason, the buffer waits whole, the caller is paid nothing, and the epoch's batch can still
    /// run once the pool can swap.
    function test_aBurnBatchThatCannotSwapLeavesTheBufferWhole() public {
        IUnbPool[] memory pools = new IUnbPool[](6);
        LeanSettlement.NoSwap[] memory whys = new LeanSettlement.NoSwap[](6);
        (pools[0], whys[0]) = (IUnbPool(address(0)), LeanSettlement.NoSwap.NoPool);
        UnbPool empty = new UnbPool(usdc, unb);
        (pools[1], whys[1]) = (empty, LeanSettlement.NoSwap.NoLiquidity);
        for (uint8 f; f < 4; ++f) {
            BrokenPool broken = new BrokenPool(pool, BrokenPool.Fault(f));
            unb.faucet(address(broken), 100 ether);
            (pools[2 + f], whys[2 + f]) = (broken, LeanSettlement.NoSwap.PoolFailed);
        }
        vm.fee(1 gwei);
        for (uint256 i; i < pools.length; ++i) {
            _deploy(pools[i]);
            _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
            uint256 heldUsdc = usdc.balanceOf(address(s));
            uint256 supply = unb.totalSupply();
            vm.prank(submitter);
            // A pool that refuses the swap gives its own reason, and one that burns its gas fails for want of gas.
            if (i == 4) vm.expectRevert(bytes("no"));
            else if (i == 5) vm.expectRevert();
            else vm.expectRevert(abi.encodeWithSelector(LeanSettlement.Refused.selector, whys[i]));
            s.burnBatch{gas: 5_000_000}();
            assertEq(s.burnBuffer(), usd(1 ether), "the buffer waits whole");
            assertEq(usdc.balanceOf(address(s)), heldUsdc, "no USDC left the contract");
            assertEq(unb.totalSupply(), supply, "and no UNB was bought or burned");
            assertEq(usdc.balanceOf(submitter), 0, "and its caller is paid nothing");
            assertEq(usdc.balanceOf(BURN), 0, "and no USDC goes to the burn address");
            if (address(pools[i]) != address(0)) assertEq(usdc.allowance(address(s), address(pools[i])), 0);
            assertEq(s.nextBurnEpoch(), 0, "the epoch's batch is still to run");
        }
        // The pool with nothing to sell gets liquidity, and the same epoch's batch runs on it.
        _deploy(empty);
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        vm.expectRevert(abi.encodeWithSelector(LeanSettlement.Refused.selector, LeanSettlement.NoSwap.NoLiquidity));
        s.burnBatch();
        usdc.faucet(lp, usd(SEED));
        unb.faucet(lp, SEED);
        vm.startPrank(lp);
        usdc.approve(address(empty), type(uint256).max);
        unb.approve(address(empty), type(uint256).max);
        empty.addLiquidity(usd(SEED), SEED, 0, lp);
        vm.stopPrank();
        s.burnBatch();
        assertLt(s.burnBuffer(), usd(1 ether), "once the pool can swap, the same epoch's batch runs");
        assertEq(s.nextBurnEpoch(), s.epoch() + 1);
    }

    /// The caller is repaid from the buffer for a fixed BATCH_GAS (250,000) at the base fee, plus the 10% batch margin
    /// (`fees.batch_margin`), whatever gas it sent or spent; and that covers what a batch takes.
    function test_burnBatchRepaysItsCallerGasPlusTheMargin() public {
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        uint256 baseFee = 20 gwei;
        vm.fee(baseFee);
        uint256 perUnit = 10 ** (18 - _usdcDecimals());
        vm.prank(submitter);
        uint256 g = gasleft();
        (uint256 usdcIn,, uint256 reimbursed) = s.burnBatch();
        g -= gasleft();
        assertEq(reimbursed, 250_000 * baseFee * 11 / 10 / perUnit, "BATCH_GAS at the base fee, plus 10%");
        assertEq(usdc.balanceOf(submitter), reimbursed, "paid to the caller");
        assertEq(usdcIn + reimbursed + s.burnBuffer(), usd(1 ether), "out of the buffer");
        assertLt(g + 21_000, 250_000, "a batch through this pool, with its transaction, takes less than it is repaid for");
    }

    /// A buffer no bigger than the repayment is refused, so nothing is swapped from what the caller is owed.
    function test_aBufferTooSmallToRepayTheBatchWaits() public {
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether)); // 1 USDC to burn
        vm.fee(4_000 gwei); // 250,000 gas at this base fee, plus 10%, is 1.1 USDC
        vm.expectRevert(LeanSettlement.ZeroAmount.selector);
        s.burnBatch();
        assertEq(s.burnBuffer(), usd(1 ether));
        assertEq(s.nextBurnEpoch(), 0);
    }

    struct Batch {
        LeanSettlement.Voucher[] vs;
        bytes[] sigs;
        LeanSettlement.Line[] ls;
        bytes32[][] proofs;
    }

    /// A batch of `n` lines of `amount` on `entryId`, each naming `holders`, under one voucher the agent signs.
    function _batch(uint256 n, bytes32 entryId, uint256 amount, address[] memory holders)
        internal
        returns (Batch memory b)
    {
        _authorize(payer, agent, usd(1_000_000 ether), 0);
        b.ls = new LeanSettlement.Line[](n);
        for (uint256 i; i < n; ++i) {
            b.ls[i] = LeanSettlement.Line(i, entryId, amount, true, holders);
        }
        bytes32[] memory leaves = _tree(b.ls);
        LeanSettlement.Voucher memory v = _voucher(s.epoch(), n * amount, Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);
        b.vs = new LeanSettlement.Voucher[](n);
        b.sigs = new bytes[](n);
        b.proofs = new bytes32[][](n);
        for (uint256 i; i < n; ++i) {
            b.vs[i] = v;
            b.sigs[i] = sig;
            b.proofs[i] = Merkle.proof(leaves, i);
        }
    }

    function _claimBatch(Batch memory b) internal {
        s.claimBatch(b.vs, b.sigs, b.ls, b.proofs);
    }

    function _swaps(Vm.Log[] memory logs) internal view returns (uint256 k) {
        for (uint256 i; i < logs.length; ++i) {
            if (logs[i].emitter == address(pool) && logs[i].topics[0] == UnbPool.Swapped.selector) ++k;
        }
    }

    function test_aClaimBatchSwapsOncePerEarnerAndNeverToBurn() public {
        // A short contributor and two holders on 16 lines: the holders never joined, so only the contributor is
        // withheld from, and the whole batch makes one swap, for its bond. Its burn share joins the buffer.
        (, bytes32 fe) = _freshWallet("batch-short", 0);
        _hold(holder1, fe);
        _hold(holder2, fe);
        Batch memory b = _batch(16, fe, usd(1 ether), _holders(holder1, holder2));
        vm.recordLogs();
        _claimBatch(b);
        assertEq(_swaps(vm.getRecordedLogs()), 1);
        assertEq(s.vestingOf(holder1), 16 * usd(0.025 ether), "each earner's share sums over the batch");
        assertEq(s.burnBuffer(), 16 * usd(0.05 ether), "and the burn share waits for the batch");
    }

    /// Claims `n` lines of 10 USDC for a fresh wallet one by one, or in one batch; returns its bond and its pay.
    function _fill(uint256 n, bool batched) internal returns (uint256 filled, uint256 paid) {
        (address w, bytes32 fe) = _freshWallet("batch-vs-lines", 0);
        if (batched) {
            _claimBatch(_batch(n, fe, usd(10 ether), _noHolders()));
        } else {
            for (uint256 i; i < n; ++i) {
                _claimOneLine(fe, i, usd(10 ether), usd(10 ether) * (i + 1));
            }
        }
        return (_filled(w), earned(w));
    }

    function test_aBatchFillsTheBondAtLeastAsFarAsLineByLineClaims() public {
        // Three lines leave the bond short either way, so each withholds its half. One swap of the sum buys at least
        // what three swaps would.
        uint256 snap = vm.snapshotState();
        (uint256 lineFilled, uint256 linePaid) = _fill(3, false);
        vm.revertToState(snap);
        (uint256 batchFilled, uint256 batchPaid) = _fill(3, true);
        assertEq(batchPaid, linePaid, "the same USDC is withheld");
        assertEq(batchPaid, 3 * usd(2.75 ether), "half of each claim");
        assertGe(batchFilled, lineFilled, "and buys at least the same UNB");
        // Six lines reach the base price either way; the batch, swapping once, may spend a little less USDC to get there.
        vm.revertToState(snap);
        (lineFilled, linePaid) = _fill(6, false);
        vm.revertToState(snap);
        (batchFilled, batchPaid) = _fill(6, true);
        assertGe(lineFilled, BOND_OPEN);
        assertGe(batchFilled, BOND_OPEN, "the batch fills the same bond");
        assertGe(batchPaid, 6 * usd(2.75 ether), "and still pays at least half");
    }

    function test_theBurnSendsUnbItCannotBurnToTheBurnAddress() public {
        // A UNB with no burn function: the UNB the burn batch buys is sent out of circulation instead.
        TestUNB plain = new TestUNB(10 * SEED);
        UnbPool p = new UnbPool(usdc, IERC20(address(plain)));
        usdc.faucet(address(this), usd(SEED));
        usdc.approve(address(p), usd(SEED));
        plain.approve(address(p), SEED);
        p.addLiquidity(usd(SEED), SEED, 0, address(this));
        (RouteStakes books, Domains d) = booksFor(address(this), EPOCH, TestZone.anchors(), ESCROW_WAIT);
        s = new LeanSettlement(
            usdc, IERC20(address(plain)), EPOCH, BOND_FLOOR, BOND_OPEN, UNBOND, platform, p, IIdentityRegistry(address(0)), books, d, address(0)
        );
        _deposit(payer, usd(100 ether));
        _authorize(payer, agent, usd(100 ether), 0);
        _list(contributor, ENTRY_A, DOMAIN, usd(1 ether));
        plain.transfer(contributor, BOND_OPEN);
        vm.startPrank(contributor);
        plain.approve(address(s), BOND_OPEN);
        s.postBond(BOND_OPEN);
        vm.stopPrank();
        uint256 bought = p.quoteUnbOut(usd(1 ether));
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        s.burnBatch();
        assertEq(plain.balanceOf(BURN), bought);
        assertEq(usdc.balanceOf(BURN), 0);
    }

    // The two probes of the Antithesis review, kept as regressions.

    /// A wallet that posted no UNB fills its bond by withholding; when its base price falls it unbonds the UNB its own
    /// withheld USDC bought, and every other wallet's bond is still covered, unit for unit.
    function test_aWalletThatPostedNoUnbUnbondsOnlyTheUnbItsClaimsBought() public {
        (address w, bytes32 fe) = _freshWallet("probe", 0);
        for (uint256 i; i < 8; ++i) {
            _claimOneLine(fe, 100 + i, usd(10 ether), usd(10 ether) * (i + 1));
        }
        uint256 filled = _filled(w);
        assertGe(filled, BOND_OPEN, "filled by withholding alone");
        address poker = makeAddr("poker");
        for (uint256 k; k < 40; ++k) {
            _warpEpochs(1);
            _postBond(poker, 1);
        }
        uint256 excess = filled - BOND_FLOOR; // the base folds to the floor inside requestUnbond
        vm.prank(w);
        s.requestUnbond(excess);
        _warpEpochs(UNBOND);
        vm.prank(w);
        s.unbond();
        assertEq(unb.balanceOf(w), excess, "it leaves with UNB it bought");
        assertEq(
            unb.balanceOf(address(s)),
            _filled(contributor) + _filled(contributor2) + _filled(w) + _filled(poker),
            "the contract still holds every bond"
        );
    }

    /// Withheld USDC leaves for the pool as it buys the bond's UNB: the contract's USDC is its deposits, escrow,
    /// vesting and burn buffer exactly, before and after the wallet unbonds and withdraws.
    function test_withheldUsdcBuysTheBondAndIsNeverStranded() public {
        (address w, bytes32 fe) = _freshWallet("stranded", 0);
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        assertGt(_filled(w), 0);
        assertEq(usdc.balanceOf(address(s)), _usdcOwed(w), "nothing withheld stays as USDC");
        for (uint256 k; k < 40; ++k) {
            _warpEpochs(1);
            _postBond(makeAddr("poker"), 1);
        }
        _postBond(w, BOND_FLOOR); // so something sits above the floor to unbond
        uint256 excess = _filled(w) - BOND_FLOOR;
        vm.prank(w);
        s.requestUnbond(excess);
        _warpEpochs(UNBOND);
        vm.startPrank(w);
        s.unbond();
        s.withdrawVested();
        vm.stopPrank();
        assertEq(usdc.balanceOf(address(s)), _usdcOwed(w));
    }

    // ─────────────────────────────────────────── the route pools (R6.24 to R6.27)

    uint256 private _poolIx = 10_000;

    /// Claims `n` passed lines of `amount` on `entryId` in one batch, under a voucher running on from the epoch's last.
    function _lines(bytes32 entryId, uint256 n, uint256 amount) internal {
        _authorize(payer, agent, usd(1_000_000 ether), 0);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](n);
        for (uint256 i; i < n; ++i) {
            ls[i] = LeanSettlement.Line(_poolIx++, entryId, amount, true, _noHolders());
        }
        bytes32[] memory leaves = _tree(ls);
        uint64 e = s.epoch();
        LeanSettlement.Voucher memory v = _voucher(e, s.claimedOf(payer, agent, e) + n * amount, Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](n);
        bytes[] memory sigs = new bytes[](n);
        bytes32[][] memory ps = new bytes32[][](n);
        for (uint256 i; i < n; ++i) {
            (vs[i], sigs[i], ps[i]) = (v, sig, Merkle.proof(leaves, i));
        }
        s.claimBatch(vs, sigs, ls, ps);
    }

    function _stakeOn(address w, bytes32 route, uint256 amount) internal {
        RouteStakes st = s.stakes();
        vm.prank(w);
        st.stakeOn(route, amount);
    }

    /// The contributor with `amount` staked on ENTRY_A's route, checked by its entry serving a line, and warm.
    function _checkedStake(uint256 amount) internal {
        _stakeOn(contributor, ROUTE_A, amount);
        _lines(ENTRY_A, 1, usd(1 ether));
        _warpEpochs(1);
    }

    /// A verifier with no entry: a bond, a deposit and an agent key of its own.
    function _verifier(string memory name, uint256 bond) internal returns (address v, uint256 pk) {
        pk = uint256(keccak256(bytes(name)));
        v = makeAddr(name);
        _ownerKeys[v] = pk;
        if (bond != 0) _postBond(v, bond);
        _deposit(v, usd(100 ether));
        _authorize(v, vm.addr(pk), usd(1_000_000 ether), 0);
    }

    uint256 private _checkIx = 900_000;

    /// The listed price in the entries' signed listings: the contributors' fee.
    function _listedPrice() internal pure returns (uint256) {
        return usd(1 ether);
    }

    /// A listing's terms in full, as the node writes them (`listing.rs`, canonical JSON), listing `price`.
    function _terms(uint256 price) internal pure returns (bytes memory) {
        return bytes(
            string.concat(
                '{"description":"a route","price":{"amount":"',
                vm.toString(price),
                '","currency":"USDC","kind":"detail_fee"},"response":null}'
            )
        );
    }

    /// `entryId`'s signed listing (one of ENTRY_A's or ENTRY_B's route), listing `price`, and its contributor's signature.
    function _signedListing(bytes32 entryId, uint256 price)
        internal
        view
        returns (Listings.Listing memory l, bytes memory sig)
    {
        (address c,,,) = s.entry(entryId);
        string memory content = _contentOf[entryId];
        l = Listings.Listing(
            content, DOMAIN, content, vm.toLowercase(vm.toString(c)), 1, "", keccak256(_terms(price))
        );
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(_ownerPk(c), s.listings().digest(l));
        sig = abi.encodePacked(r, ss, v);
    }

    /// The owner key of a wallet made by name.
    function _ownerPk(address w) internal view returns (uint256) {
        if (w == contributor) return uint256(keccak256("contributor"));
        if (w == contributor2) return uint256(keccak256("contributor2"));
        return _ownerKeys[w];
    }

    mapping(address => uint256) internal _ownerKeys;

    /// `p` pays for one passed line of `amount` on `entryId` through agent key `pk`, and submits it itself with the
    /// court's `check`, carrying the entry's signed listing and its terms: a check (R6.29). It is claimed for the
    /// payees exactly as anyone's claim would be.
    function _check(address p, uint256 pk, bytes32 entryId, uint256 amount) internal {
        _checkExpecting(p, pk, entryId, amount, _listedPrice(), bytes4(0));
    }

    function _checkExpecting(address p, uint256 pk, bytes32 entryId, uint256 amount, uint256 price, bytes4 err)
        internal
    {
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(_checkIx++, entryId, amount, true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        uint64 e = s.epoch();
        address a = vm.addr(pk);
        LeanSettlement.Voucher memory v =
            LeanSettlement.Voucher(p, a, e, s.claimedOf(p, a, e) + amount, 0, 0, Merkle.root(leaves));
        FraudCourt court = s.stakes().court();
        (uint8 sv, bytes32 sr, bytes32 sss) = vm.sign(_ownerPk(p), s.stakes().court().payerDigest(p, p));
        (Listings.Listing memory l, bytes memory lsig) = _signedListing(entryId, price);
        bytes memory sig = _sign(pk, v);
        bytes32[] memory proof = Merkle.proof(leaves, 0);
        vm.prank(p);
        if (err != bytes4(0)) vm.expectRevert(err);
        court.check(v, sig, ls[0], proof, p, abi.encodePacked(sr, sss, sv), l, lsig, _terms(price));
    }

    function test_pool_anEntryServesItsListingsRoute() public view {
        assertEq(s.entryRoute(ENTRY_A), ROUTE_A, "an entry serves the route its listing names, keyed as the node keys it");
    }

    /// With no counted stake on the route, the serving entry is paid all of c (R6.25, `UnbPool.no_stake_all_to_entry`),
    /// even with stake recorded there that no check has made count (R6.27).
    function test_pool_noCountedStakeAllToTheEntry() public {
        (address v,) = _verifier("idle-staker", 5 ether);
        _stakeOn(v, ROUTE_A, 5 ether);
        _warpEpochs(1);
        _lines(ENTRY_A, 19, usd(1 ether));
        assertEq(earned(contributor), 19 * usd(0.55 ether), "all of c, every line");
        (uint256 counted,,, uint256 held) = s.stakes().routePool(ROUTE_A);
        assertEq(counted, 0);
        assertEq(held, 0);
        (uint256 staked, bool counts, uint256 owed) = s.stakes().stakeOf(ROUTE_A, v);
        assertEq(staked, 5 ether, "recorded");
        assertFalse(counts);
        assertEq(owed, 0);
    }

    /// Past a check and the warm-up, a line's contributor share c splits: 70% to the entry at once, 30% to the pool,
    /// and the two parts are c (R6.25, `UnbPool.pool_split_conserves`).
    function testFuzz_pool_theSplitConservesTheContributorShare(uint256 amount) public {
        amount = bound(amount, 2, usd(50 ether)); // at least a unit of contributor share, so the pool takes some
        _checkedStake(5 ether);
        uint256 before = earned(contributor);
        uint256 burnBefore = s.burnBuffer();
        uint256 c = amount * 55 / 100;
        vm.recordLogs();
        _lines(ENTRY_A, 1, amount);
        // The pool part is reported just before the line's Claimed, so a reader can pair them.
        Vm.Log[] memory logs = vm.getRecordedLogs();
        uint256 k = logs.length;
        while (k > 0 && logs[k - 1].topics[0] != LeanSettlement.Claimed.selector) --k;
        assertGt(k, 1, "the line was claimed");
        assertEq(logs[k - 2].emitter, address(s.stakes()));
        assertEq(logs[k - 2].topics[0], RouteStakes.Pooled.selector);
        assertEq(abi.decode(logs[k - 2].data, (uint256)), c - c * 7000 / 10_000, "Pooled names the pool's part");
        uint256 entryPart = earned(contributor) - before;
        (,,, uint256 held) = s.stakes().routePool(ROUTE_A);
        assertEq(entryPart, c * 7000 / 10_000, "70% to the entry, rounded down");
        assertEq(entryPart + held, c, "the rest to the pool, nothing lost");
        assertEq(s.burnBuffer() - burnBefore, amount - amount * 30 / 100 - amount * 5 / 100 - c, "the other shares are as before");
        (,, uint256 owed) = s.stakes().stakeOf(ROUTE_A, contributor);
        assertLe(owed, held, "the staker is never owed more than the pool");
        assertGe(owed + 1, held, "the one staker takes the whole pool, short of rounding");
        // R6.28: on its own route a wallet takes back at most c.
        assertLe(entryPart + owed, c);
    }

    /// Stake added in an epoch counts from that epoch's close: a wallet that stakes just before a batch of claims takes
    /// none of the batch (R6.27).
    function test_pool_stakeAddedThisEpochTakesNothingFromThisEpochsClaims() public {
        _stakeOn(contributor, ROUTE_A, 5 ether);
        uint256 before = earned(contributor);
        _lines(ENTRY_A, 5, usd(10 ether)); // the first is its check
        assertEq(earned(contributor) - before, 5 * usd(5.5 ether), "the batch pays the entry all of c");
        (uint256 counted, uint256 warming,, uint256 held) = s.stakes().routePool(ROUTE_A);
        assertEq(counted, 0);
        assertEq(warming, 5 ether);
        assertEq(held, 0);
        _warpEpochs(1);
        (counted, warming,,) = s.stakes().routePool(ROUTE_A);
        assertEq(counted, 5 ether, "warm from the close");
        assertEq(warming, 0);
    }

    /// Stake taken off stops counting at once and keeps what it earned; it cools, assigned, for `claims.unbond` epochs
    /// before it is free (R6.31).
    function test_pool_unstakingStopsAtOnceCoolsAndKeepsWhatItEarned() public {
        _checkedStake(5 ether);
        _lines(ENTRY_A, 1, usd(10 ether));
        (,, uint256 owed) = s.stakes().stakeOf(ROUTE_A, contributor);
        assertGt(owed, 0);
        RouteStakes st = s.stakes();
        vm.prank(contributor);
        st.unstakeFrom(ROUTE_A, 5 ether);
        (,, uint256 assigned,,,,) = s.bondOf(contributor);
        assertEq(assigned, 5 ether, "still locked while it cools");
        assertEq(st.cooling(contributor), 5 ether);
        uint256 before = earned(contributor);
        _lines(ENTRY_A, 1, usd(10 ether));
        assertEq(earned(contributor) - before, usd(5.5 ether), "the entry takes all of c again");
        (,, uint256 still) = s.stakes().stakeOf(ROUTE_A, contributor);
        assertEq(still, owed, "what it earned stays to collect");
        _warpEpochs(UNBOND);
        vm.prank(contributor);
        st.release(ROUTE_A);
        (,, assigned,,,,) = s.bondOf(contributor);
        assertEq(assigned, 0, "free once cooled");
    }

    /// Collecting pays the pool earnings as a claim: it vests over VEST_EPOCHS, and the pool holds it no longer.
    function test_pool_collectingIsAClaimThatVests() public {
        _checkedStake(5 ether);
        _lines(ENTRY_A, 4, usd(10 ether));
        (,, uint256 owed) = s.stakes().stakeOf(ROUTE_A, contributor);
        uint256 vesting = s.vestingOf(contributor);
        vm.expectEmit(true, true, false, true, address(s));
        emit LeanSettlement.PoolCollected(contributor, ROUTE_A, owed);
        vm.prank(contributor);
        assertEq(s.collectPool(ROUTE_A), owed);
        assertEq(s.vestingOf(contributor) - vesting, owed, "it vests like any claim");
        (,,, uint256 held) = s.stakes().routePool(ROUTE_A);
        assertLe(held, 1, "only rounding dust stays in the pool");
        vm.prank(contributor);
        vm.expectRevert(RouteStakes.ZeroAmount.selector);
        s.collectPool(ROUTE_A);
        // Settlement still holds exactly what it owes, the pool included.
        assertEq(usdc.balanceOf(address(s)), _usdcOwed(address(0)) + held);
    }

    /// A short bond withholds from pool earnings as from any claim (R6.8, R6.26).
    function test_pool_collectingFillsAShortBond() public {
        (address w, bytes32 fe) = _freshWallet("short-staker", 0);
        _lines(fe, 20, usd(1 ether)); // fills part of the bond by withholding
        uint256 filled = _filled(w);
        assertGt(filled, 0);
        assertLt(filled, BOND_OPEN);
        bytes32 r = s.entryRoute(fe);
        _stakeOn(w, r, filled);
        _lines(fe, 1, usd(1 ether)); // its check
        _warpEpochs(1);
        _lines(fe, 2, usd(1 ether)); // small lines, so the bond stays short of its (folded) base
        (, uint256 base,,,,,) = s.bondOf(w);
        assertLt(_filled(w), base);
        (,, uint256 owed) = s.stakes().stakeOf(r, w);
        assertGt(owed, 0);
        uint256 before = _filled(w);
        uint256 vesting = s.vestingOf(w);
        vm.prank(w);
        s.collectPool(r);
        assertGt(_filled(w), before, "half of it bought UNB for the bond");
        assertEq(s.vestingOf(w) - vesting, owed - owed * 5000 / 10_000, "and the rest vests");
    }

    function test_pool_stakeStaysWithinTheFilledBond() public {
        RouteStakes st = s.stakes();
        vm.startPrank(contributor);
        vm.expectRevert(RoutePool.OverBond.selector);
        st.stakeOn(ROUTE_A, BOND_OPEN + 1);
        st.stakeOn(ROUTE_A, BOND_OPEN - 1 ether);
        vm.expectRevert(RoutePool.OverBond.selector);
        st.stakeOn(ROUTE_B, 1 ether + 1); // across routes
        vm.expectRevert(RouteStakes.ZeroAmount.selector);
        st.stakeOn(ROUTE_A, 0);
        vm.stopPrank();
    }

    /// Assigned bond, cooling included, can't be unbonded or taken out by leaving until it is taken off its routes and
    /// has cooled (R6.24, R6.14, R6.31).
    function test_pool_assignedBondStaysUntilTakenOffAndCooled() public {
        _postBond(contributor, 5 ether); // 5 above the base
        _stakeOn(contributor, ROUTE_A, 12 ether);
        RouteStakes st = s.stakes();
        vm.startPrank(contributor);
        vm.expectRevert(LeanSettlement.AboveFilled.selector);
        s.requestUnbond(3 ether + 1); // 15 filled, 12 assigned
        s.requestUnbond(3 ether);
        vm.expectRevert(LeanSettlement.StakeAssigned.selector);
        s.leave();
        // Taken off, the stake cools: the wallet may leave while it does (R6.24, R6.14), and its whole bond comes back
        // `claims.unbond` after it leaves, when the cooling is over too.
        st.unstakeFrom(ROUTE_A, 12 ether);
        s.leave();
        (uint256 filled,, uint256 assigned,, uint256 unbonding, uint64 at,) = s.bondOf(contributor);
        assertEq(filled, 0);
        assertEq(assigned, 12 ether, "still cooling");
        assertEq(unbonding, BOND_OPEN + 2 ether + 3 ether, "the whole bond, with what was unbonding");
        assertEq(at, s.epoch() + UNBOND);
        vm.expectRevert(RouteStakes.Left.selector);
        st.stakeOn(ROUTE_A, 1);
        vm.warp(block.timestamp + UNBOND * EPOCH);
        st.release(ROUTE_A);
        (,, assigned,,,,) = s.bondOf(contributor);
        assertEq(assigned, 0);
        uint256 bal = unb.balanceOf(contributor);
        s.unbond();
        assertEq(unb.balanceOf(contributor) - bal, BOND_OPEN + 5 ether, "all of it, after the wait");
        vm.stopPrank();
    }

    /// A wallet with stake frozen by a proof can't leave until it is settled; one with stake counting can't either.
    function test_leave_refusedWhileStakeCounts() public {
        _stakeOn(contributor, ROUTE_A, 1 ether);
        vm.prank(contributor);
        vm.expectRevert(LeanSettlement.StakeAssigned.selector);
        s.leave();
    }

    /// Only Settlement feeds the pools and pays from them; nobody can bind other books to it.
    function test_pool_onlySettlementFeedsThePools() public {
        RouteStakes st = s.stakes();
        assertEq(address(st.settlement()), address(s));
        vm.expectRevert(RouteStakes.NotSettlement.selector);
        st.line(ROUTE_A, 1, contributor, payer);
        vm.expectRevert(RouteStakes.NotSettlement.selector);
        st.collect(ROUTE_A, contributor);
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.forfeit(contributor, 1, address(0), 0);
    }

    function test_pool_settlementRefusesBooksThatNameAnother() public {
        RouteStakes wrong = new RouteStakes(LeanSettlement(makeAddr("someone else")), EPOCH, new SP1MockVerifier(), LEAK_PROGRAM);
        // Domains for the contract after them, so only the books are wrong.
        Domains d = new Domains(
            LeanSettlement(vm.computeCreateAddress(address(this), vm.getNonce(address(this)) + 1)), TestZone.anchors(), ESCROW_WAIT, EPOCH
        );
        vm.expectRevert(LeanSettlement.WrongStakes.selector);
        new LeanSettlement(usdc, unb, EPOCH, BOND_FLOOR, BOND_OPEN, UNBOND, platform, pool, IIdentityRegistry(address(0)), wrong, d, address(0));
        (RouteStakes otherClock, Domains d2) = booksFor(address(this), EPOCH + 1, TestZone.anchors(), ESCROW_WAIT);
        vm.expectRevert(LeanSettlement.WrongStakes.selector);
        new LeanSettlement(usdc, unb, EPOCH, BOND_FLOOR, BOND_OPEN, UNBOND, platform, pool, IIdentityRegistry(address(0)), otherClock, d2, address(0));
    }

    /// Settlement takes only the domain proofs made for it, on its clock.
    function test_domains_settlementRefusesDomainsThatNameAnother() public {
        Domains elsewhere = new Domains(LeanSettlement(makeAddr("someone else")), TestZone.anchors(), ESCROW_WAIT, EPOCH);
        (RouteStakes a,) = booksFor(address(this), EPOCH, TestZone.anchors(), ESCROW_WAIT);
        vm.expectRevert(LeanSettlement.WrongStakes.selector);
        new LeanSettlement(usdc, unb, EPOCH, BOND_FLOOR, BOND_OPEN, UNBOND, platform, pool, IIdentityRegistry(address(0)), a, elsewhere, address(0));
    }

    // ─────────────────────────────────────────── verifiers (R6.27, R6.29)

    /// A wallet with no entry stakes on another's route, checks it by paying for a line and claiming it itself, and
    /// earns from the route's pool; the builder keeps its 70% and shares the pool with it (§73.1 items 1 to 4).
    function test_check_aWalletWithNoEntryStakesChecksAndEarns() public {
        (address v, uint256 vpk) = _verifier("verifier", 6 ether);
        _stakeOn(contributor, ROUTE_A, 2 ether);
        _stakeOn(v, ROUTE_A, 6 ether);
        _lines(ENTRY_A, 1, usd(1 ether)); // the builder's check, by serving
        uint256 cBefore = earned(contributor);
        _check(v, vpk, ENTRY_A, usd(1 ether)); // the verifier's: it paid, and it submitted the claim itself
        assertEq(earned(contributor) - cBefore, usd(0.55 ether), "a check pays the route like any line");
        (uint64 lapse, uint64 last,,) = s.stakes().checkOf(ROUTE_A, v);
        assertEq(last, s.epoch());
        assertEq(lapse, s.epoch() + 4);
        (, uint64 through,,) = s.stakes().seenOf(ROUTE_A, v, ENTRY_A);
        assertEq(through, s.epoch() + 4, "kept for the entry the check went through");
        _warpEpochs(1);
        (uint256 counted,,,) = s.stakes().routePool(ROUTE_A);
        assertEq(counted, 8 ether);
        cBefore = earned(contributor);
        _lines(ENTRY_A, 1, usd(100 ether)); // c = 55: 38.5 to the entry, 16.5 to the pool
        assertEq(earned(contributor) - cBefore, usd(38.5 ether), "the builder keeps 70%");
        (,, uint256 vOwed) = s.stakes().stakeOf(ROUTE_A, v);
        (,, uint256 cOwed) = s.stakes().stakeOf(ROUTE_A, contributor);
        assertApproxEqAbs(vOwed, usd(16.5 ether) * 6 / 8, 1, "three quarters of the pool");
        assertApproxEqAbs(cOwed, usd(16.5 ether) * 2 / 8, 1);
        vm.prank(v);
        assertEq(s.collectPool(ROUTE_A), vOwed);
        assertEq(s.vestingOf(v), vOwed, "it vests like any claim");
    }

    /// A verifier that stops checking lapses: its stake leaves the route's total at the close of `check + 3`, earns
    /// nothing after, and the pool goes to the wallets still checking (R6.27, `UnbVerify.lapsed_earns_nothing`).
    function test_check_aVerifierThatStopsCheckingLapses() public {
        (address v, uint256 vpk) = _verifier("lapsing", 6 ether);
        _stakeOn(v, ROUTE_A, 6 ether);
        _check(v, vpk, ENTRY_A, usd(1 ether));
        _warpEpochs(3);
        _lines(ENTRY_A, 1, usd(10 ether));
        (,, uint256 owed) = s.stakes().stakeOf(ROUTE_A, v);
        assertEq(owed, usd(5.5 ether) - usd(5.5 ether) * 7000 / 10_000, "counted in the third epoch after its check");
        _warpEpochs(1);
        (uint256 counted,,,) = s.stakes().routePool(ROUTE_A);
        assertEq(counted, 0, "lapsed");
        uint256 before = earned(contributor);
        _lines(ENTRY_A, 1, usd(10 ether));
        assertEq(earned(contributor) - before, usd(5.5 ether), "nobody verifying: the entry is paid all of c");
        (,, uint256 still) = s.stakes().stakeOf(ROUTE_A, v);
        assertEq(still, owed, "earned nothing after it lapsed");
        // A check brings it back, from that epoch's close.
        _check(v, vpk, ENTRY_A, usd(1 ether));
        _warpEpochs(1);
        (counted,,,) = s.stakes().routePool(ROUTE_A);
        assertEq(counted, 6 ether);
    }

    /// A check counts only if it pays another identity's entry at least the price its signed listing lists; a
    /// contributor paying its own entry checks nothing, as payer or as server (§73.5 item 2).
    function test_check_onlyAPricedLineToAnotherIdentityCounts() public {
        (address v, uint256 vpk) = _verifier("cheap", 6 ether);
        _stakeOn(v, ROUTE_A, 6 ether);
        _checkExpecting(v, vpk, ENTRY_A, usd(0.5 ether), _listedPrice(), FraudCourt.NotACheck.selector);
        _warpEpochs(1);
        (uint256 counted,,,) = s.stakes().routePool(ROUTE_A);
        assertEq(counted, 0, "under the listed price: no check");
        // The contributor pays its own entry: neither its payment nor its serving is a check.
        _deposit(contributor, usd(10 ether));
        uint256 cpk = 0xC0FFEE;
        _authorize(contributor, vm.addr(cpk), usd(100 ether), 0);
        _stakeOn(contributor, ROUTE_A, 5 ether);
        _checkExpecting(contributor, cpk, ENTRY_A, usd(1 ether), _listedPrice(), FraudCourt.NotACheck.selector);
        _warpEpochs(1);
        (counted,,,) = s.stakes().routePool(ROUTE_A);
        assertEq(counted, 0, "a self-paid line checks nobody");
        _check(v, vpk, ENTRY_A, usd(1 ether)); // at the price, to another identity
        _warpEpochs(1);
        (counted,,,) = s.stakes().routePool(ROUTE_A);
        assertEq(counted, 11 ether, "the payer's check, and the contributor's by serving another's line");
    }

    // ─────────────────────────────────────────── the juror rule's records (R6.34)

    /// A wallet's time at base starts when its filled bond, own and delegated, reaches its base price and ends when it
    /// falls below; the count of its live entries on a route follows listing, delisting and leaving.
    function test_juror_timeAtBaseAndEntriesOnTheRouteAreExact() public {
        address w = _named("tracked");
        bytes32 id = _id("tracked");
        _list(w, id, DOMAIN, usd(1 ether));
        (uint64 at, uint256 on) = s.jurorOf(w, s.entryRoute(id));
        assertEq(at, 0, "joined with nothing filled");
        assertEq(on, 1, "its entry on the route");
        (, uint256 base,,,,,) = s.bondOf(w);
        _postBond(w, base / 2);
        (at,) = s.jurorOf(w, s.entryRoute(id));
        assertEq(at, 0, "half filled");
        _warpEpochs(3);
        address d = makeAddr("tracked's delegator");
        _delegate(d, w, base - base / 2);
        (at,) = s.jurorOf(w, s.entryRoute(id));
        assertEq(at, s.epoch() + 1, "filled by delegation: at base from now (stored plus one)");
        _warpEpochs(2);
        RouteStakes st = s.stakes();
        (uint256 sh,,,,) = st.positionOf(w, d);
        vm.prank(d);
        st.undelegate(w, sh, new bytes32[](0));
        (at,) = s.jurorOf(w, s.entryRoute(id));
        assertEq(at, 0, "below base again: the time ends");
        _postBond(w, base);
        (at,) = s.jurorOf(w, s.entryRoute(id));
        assertEq(at, s.epoch() + 1, "and starts afresh");
        vm.prank(w);
        s.delistEntry(id);
        (, on) = s.jurorOf(w, s.entryRoute(id));
        assertEq(on, 0, "delisted");
        vm.prank(w);
        s.relistEntry(id);
        (, on) = s.jurorOf(w, s.entryRoute(id));
        assertEq(on, 1);
        vm.prank(w);
        s.leave();
        (at, on) = s.jurorOf(w, s.entryRoute(id));
        assertEq(at, 0, "leaving ends it");
        assertEq(on, 0, "and every entry with it");
    }

    /// When the base price falls to a wallet's filled bond at an epoch close, its time at base starts from the epoch
    /// after that close, however late the fall is folded: a wallet touched every epoch and one touched only weeks
    /// later read the same epoch.
    function test_juror_aBaseThatFallsToTheBondCountsFromItsClose() public {
        address a = _named("touched every epoch");
        address b = _named("touched once");
        _list(a, _id("ra"), DOMAIN, usd(1 ether));
        _list(b, _id("rb"), DOMAIN, usd(1 ether));
        (, uint256 baseA,,,,,) = s.bondOf(a);
        (, uint256 baseB,,,,,) = s.bondOf(b);
        assertEq(baseA, baseB);
        uint256 filled = (baseA + BOND_FLOOR) / 2; // under the base now, over the floor the price falls to
        _postBond(a, filled);
        _postBond(b, filled);
        uint64 seenAt;
        for (uint256 i; i < 60; ++i) {
            _warpEpochs(1);
            s.track(a);
            (uint64 at,) = s.jurorOf(a, bytes32(0));
            if (at != 0 && seenAt == 0) seenAt = s.epoch();
        }
        assertGt(seenAt, 0, "the base fell to the bond");
        (uint64 atA,) = s.jurorOf(a, bytes32(0));
        assertEq(atA, seenAt + 1, "from the epoch the fall's close opened");
        (uint64 atB,) = s.jurorOf(b, bytes32(0));
        assertEq(atB, 0, "not folded yet");
        s.track(b);
        (atB,) = s.jurorOf(b, bytes32(0));
        assertEq(atB, atA, "folded late, the same epoch");
    }

    // ─────────────────────────────────────────── delegation (R6.30)

    function _delegate(address d, address w, uint256 amount) internal {
        unb.faucet(d, amount);
        RouteStakes st = s.stakes();
        vm.startPrank(d);
        unb.approve(address(st), amount);
        st.delegate(w, amount, routes2(ROUTE_A, ROUTE_B));
        vm.stopPrank();
    }

    /// Delegated UNB counts in the wallet's bond, may be staked, and earns its delegators `(1 − κ)` of the wallet's
    /// pool earnings in proportion of delegated to total bond; the wallet keeps the rest, and the entry share is its
    /// alone. A commission set now takes effect `claims.unbond` epochs later.
    function testFuzz_delegation_delegatorsEarnOneMinusKappa(uint16 kappa, uint96 delegated) public {
        kappa = uint16(bound(kappa, 0, 10_000));
        uint256 dAmt = bound(delegated, 1 ether, 1_000 ether);
        (address w, uint256 wpk) = _verifier("delegated-verifier", 4 ether);
        address d = makeAddr("delegator");
        RouteStakes st = s.stakes();
        vm.prank(w);
        st.setCommission(kappa);
        (,, uint256 k0,,) = st.vaultOf(w);
        assertEq(k0, 0, "not yet in force");
        _warpEpochs(UNBOND);
        assertEq(st.kappaOf(w), kappa);
        _delegate(d, w, dAmt);
        assertEq(st.delegated(w), dAmt);
        _stakeOn(w, ROUTE_A, 4 ether + dAmt); // own and delegated, all of it
        _check(w, wpk, ENTRY_A, usd(1 ether));
        _warpEpochs(1);
        uint256 cBefore = earned(contributor);
        _lines(ENTRY_A, 1, usd(100 ether));
        assertEq(earned(contributor) - cBefore, usd(38.5 ether), "the builder staked nothing: its entry's 70% alone");
        (,, uint256 e) = st.stakeOf(ROUTE_A, w);
        vm.prank(w);
        uint256 wPaid = s.collectPool(ROUTE_A);
        uint256 toVault = e * (10_000 - kappa) / 10_000 * dAmt / (4 ether + dAmt);
        assertEq(wPaid, e - toVault, "the wallet keeps its part and the commission");
        (,, uint256 dEarned,,) = st.positionOf(w, d);
        assertApproxEqAbs(dEarned, toVault, 1, "the delegator's part");
        if (dEarned != 0) {
            vm.prank(d);
            assertEq(s.collectPool(bytes32(uint256(uint160(w)))), dEarned);
            assertEq(s.vestingOf(d), dEarned, "a delegator's earnings vest too");
        }
        assertEq(s.vestingOf(d) + s.vestingOf(w) - wPaid, dEarned, "nothing from the entry share");
    }

    /// Undelegating takes the UNB out of the wallet's bond at once, trims the wallet's stake to fit, and pays it back
    /// `claims.unbond` epochs later. Delegated UNB is conserved: in the vault, on its way out, or paid back.
    function testFuzz_delegation_undelegateConservesUnb(uint96 a, uint96 b2, uint96 out) public {
        uint256 x = bound(a, 1 ether, 1_000 ether);
        uint256 y = bound(b2, 1 ether, 1_000 ether);
        (address w,) = _verifier("vault", 2 ether);
        address d1 = makeAddr("d1");
        address d2 = makeAddr("d2");
        _delegate(d1, w, x);
        _delegate(d2, w, y);
        RouteStakes st = s.stakes();
        assertEq(unb.balanceOf(address(st)), x + y);
        _stakeOn(w, ROUTE_A, 2 ether + x + y);
        (uint256 sh,,,,) = st.positionOf(w, d1);
        uint256 part = bound(out, 1, sh);
        bytes32[] memory routes = new bytes32[](1);
        routes[0] = ROUTE_A;
        vm.prank(d1);
        st.undelegate(w, part, routes);
        uint256 u = part * x / sh;
        assertEq(st.delegated(w), x + y - u);
        (uint256 staked,,) = st.stakeOf(ROUTE_A, w);
        assertLe(staked, 2 ether + x + y - u, "the wallet's stake fits its bond");
        (,,, uint256 exit, uint64 at) = st.positionOf(w, d1);
        assertEq(exit, u);
        assertEq(at, s.epoch() + UNBOND);
        assertEq(unb.balanceOf(address(st)), st.delegated(w) + exit, "in the vault or on its way out");
        vm.prank(d1);
        vm.expectRevert(RouteStakes.NotYet.selector);
        st.withdrawExit(w);
        _warpEpochs(UNBOND);
        vm.prank(d1);
        assertEq(st.withdrawExit(w), u);
        assertEq(unb.balanceOf(d1), u);
        assertEq(unb.balanceOf(address(st)), st.delegated(w));
    }

    /// Delegated UNB counts toward the wallet's base and stake, and the wallet unbonds only its own (R6.30).
    function test_delegation_countsInTheBondButOnlyOwnUnbonds() public {
        _postBond(contributor, 5 ether); // 15 own, the base 10
        _delegate(makeAddr("backer"), contributor, 20 ether);
        _stakeOn(contributor, ROUTE_A, 30 ether);
        vm.startPrank(contributor);
        vm.expectRevert(LeanSettlement.AboveFilled.selector);
        s.requestUnbond(5 ether + 1); // 35 in all, 30 assigned
        s.requestUnbond(5 ether);
        vm.stopPrank();
    }

    function _usdcOwed(address w) internal view returns (uint256) {
        (uint256 bal,,) = s.account(payer);
        return bal + s.escrow(keccak256(bytes(DOMAIN))) + s.escrow(keccak256(bytes(DOMAIN_B))) + earned(w)
            + earned(contributor) + earned(contributor2) + earned(holder1) + earned(holder2) + s.burnBuffer();
    }

    // ─────────────────────────────────────────── domains by HTTP witnesses (R4.15)

    address claimant = makeAddr("claimant");
    address siteWallet = makeAddr("site-wallet");
    address liar = makeAddr("liar");
    address challenger = makeAddr("challenger");
    uint256 witnessesMade;
    /// What each witness holds for its answer deposits, apart from its bond.
    uint256 constant WITNESS_UNB = 10 * (BOND_FLOOR * 1_000 / 10_000);

    function _deposit_() internal pure returns (uint256) {
        return BOND_FLOOR * 200 / 10_000;
    }

    function _fee() internal pure returns (uint256) {
        return BOND_FLOOR * 20 / 10_000;
    }

    function _stake() internal pure returns (uint256) {
        return BOND_FLOOR * 1_000 / 10_000;
    }

    /// `n` new witnesses: wallets that listed an entry, posted their bond to its base, and enlisted.
    function _enlist(uint256 n) internal returns (address[] memory ws) {
        ws = new address[](n);
        for (uint256 i; i < n; ++i) {
            // Joins raise the join price, so each fills its bond to its own base.
            (address w,) = _freshWallet(string.concat("witness-", vm.toString(witnessesMade++)), 0);
            (, uint256 base,,,,,) = s.bondOf(w);
            _postBond(w, base);
            // UNB of its own for its answer deposits, apart from the bond.
            _payUnb(w, WITNESS_UNB);
            vm.prank(w);
            dm.enlist();
            ws[i] = w;
        }
    }

    function _payUnb(address who, uint256 amount) internal {
        unb.faucet(who, amount);
        vm.prank(who);
        unb.approve(address(dm), type(uint256).max);
    }

    function _request(string memory domain, address wallet, address by) internal returns (uint256 id) {
        _payUnb(by, _deposit_());
        vm.prank(by);
        id = dm.requestDomain(domain, wallet);
    }

    function _seedBlock(uint256 id) internal view returns (uint64 b) {
        (,,,,, b,,,,,,,,) = dm.roundOf(id);
    }

    function _witnessesOf(uint256 id) internal view returns (address[5] memory ws) {
        (,,,,,,,, ws,,,,,) = dm.roundOf(id);
    }

    /// Mines the round's seed block with `hash` and draws.
    function _draw(uint256 id, bytes32 hash) internal {
        uint64 b = _seedBlock(id);
        vm.roll(b + 1);
        vm.setBlockhash(b, hash);
        dm.draw(id);
    }

    function _salt(uint256 id, address w) internal pure returns (bytes32) {
        return keccak256(abi.encode("salt", id, w));
    }

    /// The drawn witnesses answer: witness i, if `answers` has bit i, commits to `found(i)` and reveals it; then the
    /// round settles. With every witness answering it settles at once; otherwise it waits out both epochs.
    function _answer(uint256 id, address[5] memory found, uint8 answers) internal {
        address[5] memory ws = _witnessesOf(id);
        for (uint256 i; i < 5; ++i) {
            if (answers & (1 << i) == 0) continue;
            bytes32 c = dm.commitment(id, ws[i], found[i], _salt(id, ws[i]));
            vm.prank(ws[i]);
            dm.commit(id, c);
        }
        if (answers != 31) _warpEpochs(1);
        for (uint256 i; i < 5; ++i) {
            if (answers & (1 << i) == 0) continue;
            vm.prank(ws[i]);
            dm.reveal(id, found[i], _salt(id, ws[i]));
        }
        if (answers != 31) _warpEpochs(1);
        dm.settle(id);
    }

    /// `k` of the drawn witnesses (the first k) name `w`; the rest find no wallet.
    function _naming(address w, uint256 k) internal pure returns (address[5] memory found) {
        for (uint256 i; i < k; ++i) {
            found[i] = w;
        }
    }

    function _outcome(uint256 id) internal view returns (Domains.State state) {
        (,,,, state,,,,,,,,,) = dm.roundOf(id);
    }

    /// Five witnesses enlisted, and `domain` bound to `wallet` by all five naming it.
    /// Binds `wallet` by HTTP a day before the test zone's TXT signature, then comes back to the zone's time.
    function _bindBeforeTheZoneSigned(string memory domain, address wallet) internal {
        uint256 t = vm.getBlockTimestamp();
        vm.warp(TestZone.INCEPTION - 1 days);
        _bind(domain, wallet);
        vm.warp(t);
    }

    function _bind(string memory domain, address wallet) internal returns (uint256 id, address[5] memory ws) {
        if (dm.poolSize() < 5) _enlist(5);
        id = _request(domain, wallet, claimant);
        _draw(id, keccak256(abi.encode("seed", id)));
        ws = _witnessesOf(id);
        _answer(id, _naming(wallet, 5), 31);
    }

    function test_http_threeHonestWitnessesOfFiveBindTheDomain() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        assertEq(unb.balanceOf(claimant), 0, "the deposit is taken");
        _draw(id, keccak256("three of five"));
        address[5] memory ws = _witnessesOf(id);
        for (uint256 i; i < 5; ++i) {
            assertTrue(ws[i] != address(0) && ws[i] != claimant && ws[i] != siteWallet);
        }
        // Three find the wallet; one finds none; one doesn't answer.
        _answer(id, _naming(siteWallet, 3), 15);
        (address w, uint64 releaseAt, uint32 inception) = dm.siteOf(DOMAIN);
        assertEq(w, siteWallet);
        assertEq(releaseAt, dm.epoch() + ESCROW_WAIT);
        assertEq(inception, 0, "an HTTP binding has no DNSSEC inception");
        (bool http,,, bool checking, bool seasoned) = dm.bindingOf(DOMAIN);
        assertTrue(http);
        assertFalse(checking);
        assertFalse(seasoned);
        // The four that answered are paid; the one that didn't is paid nothing and loses nothing.
        for (uint256 i; i < 3; ++i) {
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB - _stake() + _fee(), "named it: its deposit stays until seasoning");
            assertEq(dm.locked(ws[i]), _stake());
        }
        assertEq(unb.balanceOf(ws[3]), WITNESS_UNB + _fee(), "found none: its deposit back at once");
        assertEq(dm.locked(ws[3]), 0);
        assertEq(unb.balanceOf(ws[4]), WITNESS_UNB);
        assertEq(dm.locked(ws[4]), 0);
        assertEq(unb.balanceOf(address(dm)), 3 * _stake(), "Domains holds the deposits still at stake, and nothing else");
        assertEq(unb.balanceOf(claimant), _deposit_() - 4 * _fee(), "the deposit comes back less the fees");
        assertEq(dm.openOf(keccak256(bytes(DOMAIN))), 0);
    }

    function test_http_twoOfFiveDoNotBind() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("two of five"));
        address[5] memory ws = _witnessesOf(id);
        uint256 supply = unb.totalSupply();
        _answer(id, _naming(siteWallet, 2), 31);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, address(0), "two of five bind nothing");
        assertEq(unb.balanceOf(claimant), 0, "the deposit is lost");
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Done));
        for (uint256 i; i < 5; ++i) {
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB + _fee(), "every answer is paid, and every deposit returned");
            assertEq(dm.locked(ws[i]), 0);
        }
        assertEq(supply - unb.totalSupply(), _deposit_() - 5 * _fee(), "the rest of the deposit burns");
        // A request may be made again.
        _request(DOMAIN, siteWallet, claimant);
    }

    function test_http_witnessesWhoNameAWalletTheSiteDoesNotAreOverturnedAndLoseTheirDeposits() public {
        // The first five name a wallet the site never served (they are the liar's), and bind it.
        (uint256 id, address[5] memory first) = _bind(DOMAIN, liar);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, liar);
        uint256[5] memory before;
        for (uint256 i; i < 5; ++i) {
            before[i] = _filled(first[i]);
        }
        // Five fresh witnesses re-check; the first five can't be drawn again.
        _enlist(5);
        _payUnb(challenger, BOND_FLOOR * 1_000 / 10_000);
        vm.prank(challenger);
        uint256 rc = dm.recheck(DOMAIN);
        (,,, bool checking,) = dm.bindingOf(DOMAIN);
        assertTrue(checking);
        assertEq(dm.payee(keccak256(bytes(DOMAIN))), address(0), "nothing is paid while it is re-checked");
        _draw(rc, keccak256("recheck"));
        address[5] memory second = _witnessesOf(rc);
        for (uint256 i; i < 5; ++i) {
            for (uint256 j; j < 5; ++j) {
                assertTrue(second[i] != first[j], "a re-check draws fresh witnesses");
            }
        }
        uint256 supply = unb.totalSupply();
        // Four find no wallet at the path: the binding is overturned.
        _answer(rc, _naming(liar, 1), 31);
        (w,,) = dm.siteOf(DOMAIN);
        assertEq(w, address(0), "the binding is gone");
        for (uint256 i; i < 5; ++i) {
            assertEq(_filled(first[i]), before[i], "witnessing never touches the bond");
            assertEq(unb.balanceOf(first[i]), WITNESS_UNB - _stake() + _fee(), "each first witness lost its answer deposit");
            assertEq(dm.locked(first[i]), 0);
        }
        assertEq(unb.balanceOf(address(dm)), 0);
        uint256 taken = 5 * _stake();
        uint256 deposit = BOND_FLOOR * 1_000 / 10_000;
        assertEq(unb.balanceOf(challenger), deposit - 5 * _fee() + taken / 4, "the challenger's deposit back and a quarter");
        assertEq(supply - unb.totalSupply(), taken - taken / 4, "the rest of the stake burns (R6.16)");
        // Nothing is left to free: the stake is gone.
        vm.expectRevert(Domains.Closed.selector);
        dm.release(id);
    }

    function test_http_aRecheckThatAgreesPaysTheChallengersDepositToTheWitnesses() public {
        (, address[5] memory first) = _bind(DOMAIN, siteWallet);
        _enlist(5);
        uint256 deposit = BOND_FLOOR * 1_000 / 10_000;
        _payUnb(challenger, deposit);
        vm.prank(challenger);
        uint256 rc = dm.recheck(DOMAIN);
        _draw(rc, keccak256("agrees"));
        address[5] memory second = _witnessesOf(rc);
        uint256[5] memory had;
        for (uint256 i; i < 5; ++i) {
            had[i] = unb.balanceOf(first[i]);
        }
        _answer(rc, _naming(siteWallet, 4), 31);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, siteWallet, "the binding stands");
        assertEq(unb.balanceOf(challenger), 0);
        uint256 each = (deposit - 5 * _fee()) / 5;
        for (uint256 i; i < 5; ++i) {
            assertEq(unb.balanceOf(second[i]), WITNESS_UNB + _fee());
            assertEq(unb.balanceOf(first[i]) - had[i], each, "the rest to the first witnesses");
            assertEq(dm.locked(first[i]), _stake(), "still at stake until the binding seasons");
        }
    }

    /// A binding counts as signed when it was bound: the test zone's proof, signed after it, replaces it.
    function test_http_aDnssecProofOverridesAnHttpBindingDuringItsWindow() public {
        _bindBeforeTheZoneSigned(DOMAIN, siteWallet);
        dm.claimEscrow(DOMAIN, TestZone.shop());
        (address w, uint64 releaseAt, uint32 inception) = dm.siteOf(DOMAIN);
        assertEq(w, TestZone.SITE);
        assertEq(inception, TestZone.INCEPTION);
        assertEq(releaseAt, dm.epoch() + ESCROW_WAIT);
        (bool http,,,, bool seasoned) = dm.bindingOf(DOMAIN);
        assertFalse(http);
        assertTrue(seasoned, "a DNSSEC owner is a full owner");
        // A re-check of a binding that is gone is refused, and so is an HTTP request for a DNSSEC domain.
        vm.expectRevert(Domains.NotBound.selector);
        dm.recheck(DOMAIN);
        _payUnb(claimant, _deposit_());
        vm.prank(claimant);
        vm.expectRevert(Domains.Proven.selector);
        dm.requestDomain(DOMAIN, siteWallet);
    }

    function test_http_aDnssecProofOverridesAnHttpBindingAfterItsWindow() public {
        _bindBeforeTheZoneSigned(DOMAIN, siteWallet);
        _warpEpochs(ESCROW_WAIT + 1);
        assertEq(dm.payee(keccak256(bytes(DOMAIN))), siteWallet);
        dm.claimEscrow(DOMAIN, TestZone.shop());
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, TestZone.SITE);
        assertEq(dm.payee(keccak256(bytes(DOMAIN))), address(0), "the DNSSEC wallet waits its own wait");
    }

    function test_http_aDnssecProofOverridesAPendingRequest() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("pending"));
        dm.claimEscrow(DOMAIN, TestZone.shop());
        _answer(id, _naming(siteWallet, 5), 31);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, TestZone.SITE, "a request settled after a DNSSEC proof binds nothing");
        assertEq(unb.balanceOf(claimant), _deposit_() - 5 * _fee(), "and its deposit comes back");
        address[5] memory ws = _witnessesOf(id);
        for (uint256 i; i < 5; ++i) {
            assertEq(dm.locked(ws[i]), 0);
        }
    }

    function test_http_aloneNeverReleasesTheBacklog() public {
        bytes32 h = keccak256(bytes(DOMAIN));
        _accrueOn(_id("before"), DOMAIN);
        assertEq(s.escrow(h), usd(3 ether));
        _bindBeforeTheZoneSigned(DOMAIN, siteWallet);
        (,, uint256 backlog,,) = dm.bindingOf(DOMAIN);
        assertEq(backlog, usd(3 ether));
        _accrueOn(_id("in-window"), DOMAIN);
        assertEq(s.escrow(h), usd(6 ether), "during the window the share is held");
        vm.expectRevert(Domains.TooEarly.selector);
        dm.releaseEscrow(DOMAIN);
        _warpEpochs(ESCROW_WAIT);
        dm.releaseEscrow(DOMAIN);
        assertEq(usdc.balanceOf(siteWallet), usd(3 ether), "what accrued after the binding");
        assertEq(s.escrow(h), usd(3 ether), "the backlog stays");
        vm.expectRevert(Domains.ZeroAmount.selector);
        dm.releaseEscrow(DOMAIN);
        _accrueOn(_id("after"), DOMAIN);
        assertEq(usdc.balanceOf(siteWallet), usd(6 ether), "after the window, shares are paid as they are claimed");
        assertEq(s.escrow(h), usd(3 ether));
        // A DNSSEC proof releases the backlog under R4.14's wait.
        dm.claimEscrow(DOMAIN, TestZone.shop());
        _warpEpochs(ESCROW_WAIT);
        dm.releaseEscrow(DOMAIN);
        assertEq(usdc.balanceOf(TestZone.SITE), usd(3 ether));
        assertEq(s.escrow(h), 0);
    }

    function test_http_executePriceAndHostsWaitForSeasoningOrDnssec() public {
        string[] memory none = new string[](0);
        string[] memory hosts = new string[](2);
        hosts[0] = "api.shop.example";
        hosts[1] = "cdn.shop-assets.example/v2/";
        _bind(DOMAIN, siteWallet);
        // A fee floor and a delisting at once.
        vm.prank(siteWallet);
        dm.setSitePolicy(DOMAIN, usd(0.02 ether), 0, true, none);
        (uint256 floor,, bool delisted,) = dm.policyOf(DOMAIN);
        assertEq(floor, usd(0.02 ether));
        assertTrue(delisted);
        // Not an execute price, nor hosts.
        vm.prank(siteWallet);
        vm.expectRevert(Domains.NotSeasoned.selector);
        dm.setSitePolicy(DOMAIN, 0, usd(0.01 ether), false, none);
        vm.prank(siteWallet);
        vm.expectRevert(Domains.NotSeasoned.selector);
        dm.setSitePolicy(DOMAIN, 0, 0, false, hosts);
        // Nobody else sets it.
        vm.prank(claimant);
        vm.expectRevert(Domains.NotTheOwner.selector);
        dm.setSitePolicy(DOMAIN, 0, 0, false, none);
        // Once the binding has stood the seasoning period, both.
        _warpEpochs(dm.SEASONING() - 1);
        vm.prank(siteWallet);
        vm.expectRevert(Domains.NotSeasoned.selector);
        dm.setSitePolicy(DOMAIN, 0, usd(0.01 ether), false, hosts);
        _warpEpochs(1);
        vm.prank(siteWallet);
        dm.setSitePolicy(DOMAIN, 0, usd(0.01 ether), false, hosts);
        (, uint256 price,, string[] memory listed) = dm.policyOf(DOMAIN);
        assertEq(price, usd(0.01 ether));
        assertEq(listed.length, 2);
        assertEq(listed[1], hosts[1]);
    }

    function test_http_aDnssecOwnerSetsAnExecutePriceAndHostsAtOnce() public {
        string[] memory hosts = new string[](1);
        hosts[0] = "api.shop.example";
        dm.claimEscrow(DOMAIN, TestZone.shop());
        vm.prank(TestZone.SITE);
        dm.setSitePolicy(DOMAIN, 0, usd(0.01 ether), false, hosts);
        (, uint256 price,,) = dm.policyOf(DOMAIN);
        assertEq(price, usd(0.01 ether));
    }

    function test_http_aPolicyListsOnlyExactLowercaseHosts() public {
        dm.claimEscrow(DOMAIN, TestZone.shop());
        string[6] memory bad = ["*.shop.example", "API.shop.example", "shop..example", "", "shop.example/a b", ".shop.example"];
        for (uint256 i; i < bad.length; ++i) {
            string[] memory hosts = new string[](1);
            hosts[0] = bad[i];
            vm.prank(TestZone.SITE);
            vm.expectRevert(Domains.BadHost.selector);
            dm.setSitePolicy(DOMAIN, 0, 0, false, hosts);
        }
        string[] memory many = new string[](65);
        for (uint256 i; i < 65; ++i) {
            many[i] = "a.example";
        }
        vm.prank(TestZone.SITE);
        vm.expectRevert(Domains.BadHost.selector);
        dm.setSitePolicy(DOMAIN, 0, 0, false, many);
    }

    function test_http_anOverturnedOwnersPolicyGoesWithIt() public {
        _bind(DOMAIN, liar);
        vm.prank(liar);
        dm.setSitePolicy(DOMAIN, usd(1 ether), 0, true, new string[](0));
        _enlist(5);
        _payUnb(challenger, BOND_FLOOR * 1_000 / 10_000);
        vm.prank(challenger);
        uint256 rc = dm.recheck(DOMAIN);
        _draw(rc, keccak256("overturn policy"));
        _answer(rc, _naming(liar, 0), 31);
        (uint256 floor,, bool delisted,) = dm.policyOf(DOMAIN);
        assertEq(floor, 0);
        assertFalse(delisted, "an overturned owner's delisting goes with it");
    }

    /// The seed is the hash of a block the request fixes, past the block holding it: the claimer can't choose it, can't
    /// know it when it asks, and gets the same witnesses whoever draws and whenever. Nobody can re-roll by waiting.
    function test_http_theClaimerCannotPickItsWitnesses() public {
        _enlist(9);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        uint64 b = _seedBlock(id);
        assertEq(b, block.number + dm.SEED_DELAY(), "the seed block is fixed by the request");
        // Before its seed block is mined there is nothing to draw from.
        vm.roll(b);
        vm.expectRevert(Domains.TooEarly.selector);
        dm.draw(id);
        vm.setBlockhash(b, keccak256("the seed block"));
        uint256 snap = vm.snapshotState();
        vm.roll(b + 1);
        vm.prank(claimant);
        dm.draw(id);
        address[5] memory early = _witnessesOf(id);
        vm.revertToState(snap);
        // Drawn much later, by someone else, with the pool changed meanwhile: the same five.
        _enlist(5);
        vm.roll(b + 200);
        vm.warp(block.timestamp + 1 hours);
        vm.prank(submitter);
        dm.draw(id);
        address[5] memory late = _witnessesOf(id);
        for (uint256 i; i < 5; ++i) {
            assertEq(early[i], late[i], "whoever draws, whenever");
        }
        // A seed whose hash is gone ends the request and burns its deposit: waiting never re-rolls.
        uint256 id2 = _request(DOMAIN_B, siteWallet, claimant);
        vm.roll(_seedBlock(id2) + 8192);
        dm.draw(id2);
        assertEq(uint256(_outcome(id2)), uint256(Domains.State.Done));
        assertEq(unb.balanceOf(claimant), 0);
    }

    /// Wallets enlisted after a request are never drawn for it, and a witness that leaves the list after seeing the seed
    /// only takes itself out: it can't move anyone else in.
    function test_http_witnessesEnlistedAfterTheRequestAreNeverDrawnForIt() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        address[] memory later = _enlist(20);
        _draw(id, keccak256("late enlisters"));
        address[5] memory ws = _witnessesOf(id);
        for (uint256 i; i < 5; ++i) {
            for (uint256 j; j < later.length; ++j) {
                assertTrue(ws[i] != later[j]);
            }
        }
    }

    function testFuzz_http_theDrawNeverPicksTheClaimerTheWalletOrTheirKeys(bytes32 seed) public {
        address[] memory ws = _enlist(8);
        // The claimer and the wallet are witnesses themselves, and one witness is an agent key of the wallet's, one
        // that has signed for it (a grant alone links nobody: `test_http_aClaimantCannotExcludeWitnessesByGrantingThemKeys`).
        vm.prank(ws[0]);
        dm.unenlist();
        _actAsKeyOf(siteWallet, ws[1], 0);
        uint256 id = _request(DOMAIN, siteWallet, ws[2]);
        uint64 b = _seedBlock(id);
        vm.roll(b + 1);
        vm.setBlockhash(b, seed);
        dm.draw(id);
        address[5] memory drawn = _witnessesOf(id);
        if (drawn[0] == address(0)) return; // too few left to draw: refunded
        for (uint256 i; i < 5; ++i) {
            assertTrue(drawn[i] != ws[0] && drawn[i] != ws[1] && drawn[i] != ws[2] && drawn[i] != siteWallet);
            for (uint256 j; j < i; ++j) {
                assertTrue(drawn[i] != drawn[j], "one bond, one witness");
            }
        }
    }

    /// `w` acts as an agent key of `p`'s: `p` grants it (until `expiry`, 0 for none) and a voucher `w` signed for `p` is
    /// claimed. Only that makes the two one party; a grant alone is `p`'s word.
    function _actAsKeyOf(address p, address w, uint64 expiry) internal {
        _deposit(p, usd(1 ether));
        _authorize(p, w, usd(1 ether), expiry);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, usd(1 ether), true, _noHolders());
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = LeanSettlement.Voucher(p, w, s.epoch(), usd(1 ether), 0, 0, Merkle.root(leaves));
        _claimLine(v, _sign(_ownerPk(w), v), ls[0], Merkle.proof(leaves, 0));
    }

    /// Finding 7a (2026-11-04 review): a claimant that grants agent keys to every honest witness, which needs nothing of
    /// them, can't keep them out of its own round. A witness is excluded as a key of the requester's or the wallet's only
    /// if it signed for that party.
    function test_http_aClaimantCannotExcludeWitnessesByGrantingThemKeys() public {
        address[] memory ws = _enlist(5);
        for (uint256 i; i < 4; ++i) {
            _authorize(claimant, ws[i], 1, 0);
        }
        _authorize(siteWallet, ws[4], 1, 0);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("granted the honest"));
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Drawn), "every honest witness is still drawn");
        address[5] memory drawn = _witnessesOf(id);
        for (uint256 i; i < 5; ++i) {
            assertTrue(drawn[i] != address(0));
        }
    }

    /// Finding 7a: a key that signed for the wallet is the wallet's party while its grant is live, and stops being so once
    /// the wallet revokes it or it expires: links clear.
    function test_http_aRevokedOrExpiredKeyNoLongerLinksAWitness() public {
        address[] memory ws = _enlist(5);
        _actAsKeyOf(siteWallet, ws[0], 0);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("one is the wallet's key"));
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Done), "a key that signed for the wallet is never drawn");

        vm.prank(siteWallet);
        s.revokeAgent(ws[0]);
        id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("revoked"));
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Drawn), "a revoked key is no longer the wallet's");

        // An expiring key: excluded while it lasts, drawn once it has expired.
        _actAsKeyOf(claimant, ws[1], uint64(block.timestamp + EPOCH));
        id = _request(DOMAIN_B, siteWallet, claimant);
        _draw(id, keccak256("expiring"));
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Done), "a live key that signed for the claimant is out");
        _warpEpochs(2);
        id = _request(DOMAIN_B, siteWallet, claimant);
        _draw(id, keccak256("expired"));
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Drawn), "an expired key is no longer the claimant's");
    }

    function test_http_tooFewWitnessesEndsTheRequestWithTheDepositBack() public {
        _enlist(4);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("too few"));
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Done));
        assertEq(unb.balanceOf(claimant), _deposit_());
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, address(0));
    }

    function test_http_aWitnessThatLeftCannotAnswer() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("short"));
        address[5] memory drawn = _witnessesOf(id);
        // Leaving takes its bond out of the network: its answer deposit alone doesn't make it a witness.
        vm.prank(drawn[0]);
        s.leave();
        vm.prank(drawn[0]);
        vm.expectRevert(Domains.NotEligible.selector);
        dm.commit(id, bytes32(uint256(1)));
    }

    /// A wallet that hasn't the answer deposit at hand isn't drawn: it couldn't answer.
    function test_http_aWitnessWithoutItsAnswerDepositIsNotDrawn() public {
        address[] memory ws = _enlist(5);
        vm.prank(ws[0]);
        unb.approve(address(dm), 0);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("no deposit"));
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Done), "four can't make five: the request ends");
        assertEq(unb.balanceOf(claimant), _deposit_());
    }

    function test_http_sharesEarnedAfterTheBindingArePaidToItsWalletOnceTheWindowPasses() public {
        bytes32 h = keccak256(bytes(DOMAIN));
        _bind(DOMAIN, siteWallet);
        assertEq(dm.payee(h), address(0));
        _warpEpochs(ESCROW_WAIT);
        assertEq(dm.payee(h), siteWallet);
        _accrueOn(_id("paid"), DOMAIN);
        assertEq(usdc.balanceOf(siteWallet), usd(3 ether));
    }

    /// A re-check may come any time before the binding seasons. One after the window overturns it all the same; the
    /// shares already paid to the wallet stay paid, and later ones accrue to the escrow again.
    function test_http_aLateRecheckOverturnsAndSharesPaidBeforeItStayPaid() public {
        bytes32 h = keccak256(bytes(DOMAIN));
        (uint256 id, address[5] memory first) = _bind(DOMAIN, liar);
        _warpEpochs(ESCROW_WAIT);
        _accrueOn(_id("paid-before"), DOMAIN);
        assertEq(usdc.balanceOf(liar), usd(3 ether), "paid once the window passed");
        vm.expectRevert(Domains.TooEarly.selector);
        dm.release(id);
        _enlist(5);
        _payUnb(challenger, BOND_FLOOR * 1_000 / 10_000);
        vm.prank(challenger);
        uint256 rc = dm.recheck(DOMAIN);
        _draw(rc, keccak256("late"));
        _answer(rc, _naming(liar, 0), 31);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, address(0), "overturned after the window");
        assertEq(usdc.balanceOf(liar), usd(3 ether), "what was paid stays paid");
        for (uint256 i; i < 5; ++i) {
            assertEq(dm.locked(first[i]), 0);
            assertEq(unb.balanceOf(first[i]), WITNESS_UNB - _stake() + _fee(), "a late re-check still takes the deposits");
        }
        _accrueOn(_id("after"), DOMAIN);
        assertEq(s.escrow(h), usd(3 ether), "later shares follow the new result: unbound, they accrue");
    }

    function test_http_aBindingThatSeasonsFreesItsDepositsAndMayChangeHandsAfter() public {
        (uint256 id, address[5] memory first) = _bind(DOMAIN, siteWallet);
        _payUnb(claimant, _deposit_());
        vm.prank(claimant);
        vm.expectRevert(Domains.InWindow.selector);
        dm.requestDomain(DOMAIN, liar);
        _warpEpochs(dm.SEASONING() - 1);
        vm.expectRevert(Domains.TooEarly.selector);
        dm.release(id);
        _warpEpochs(1);
        _payUnb(challenger, BOND_FLOOR * 1_000 / 10_000);
        vm.prank(challenger);
        vm.expectRevert(Domains.Closed.selector);
        dm.recheck(DOMAIN);
        dm.release(id);
        for (uint256 i; i < 5; ++i) {
            assertEq(dm.locked(first[i]), 0);
            assertEq(unb.balanceOf(first[i]), WITNESS_UNB + _fee(), "every deposit back once it seasons");
        }
        // Once seasoned, the file may have changed hands with the domain: a new request may bind another wallet.
        vm.prank(claimant);
        vm.expectRevert(Domains.AlreadyBound.selector);
        dm.requestDomain(DOMAIN, siteWallet);
        _enlist(5);
        uint256 again = _request(DOMAIN, liar, claimant);
        _draw(again, keccak256("moved"));
        _answer(again, _naming(liar, 5), 31);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, liar);
    }

    function test_http_onlyADrawnWitnessAnswersOnceAndRevealsWhatItCommitted() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        vm.expectRevert(Domains.NotDrawn.selector);
        dm.commit(id, bytes32(0));
        _draw(id, keccak256("rules"));
        address[5] memory ws = _witnessesOf(id);
        vm.prank(claimant);
        vm.expectRevert(Domains.NotAWitness.selector);
        dm.commit(id, bytes32(0));
        vm.startPrank(ws[0]);
        dm.commit(id, dm.commitment(id, ws[0], siteWallet, bytes32("s")));
        vm.expectRevert(Domains.Answered.selector);
        dm.commit(id, bytes32(0));
        // No reveal until every witness has committed or the commit epoch is over: nobody copies another's answer.
        vm.expectRevert(Domains.TooEarly.selector);
        dm.reveal(id, siteWallet, bytes32("s"));
        vm.stopPrank();
        _warpEpochs(1);
        vm.startPrank(ws[0]);
        vm.expectRevert(Domains.BadReveal.selector);
        dm.reveal(id, liar, bytes32("s"));
        dm.reveal(id, siteWallet, bytes32("s"));
        vm.stopPrank();
        vm.prank(ws[1]);
        vm.expectRevert(Domains.BadReveal.selector);
        dm.reveal(id, siteWallet, bytes32("s"));
        // Not settled before the reveal epoch is over.
        vm.expectRevert(Domains.TooEarly.selector);
        dm.settle(id);
    }

    function test_http_enlistingNeedsABondFilledToItsBase() public {
        address w = _named("unbonded");
        vm.prank(w);
        vm.expectRevert(Domains.NotEligible.selector);
        dm.enlist();
        (address listed,) = _freshWallet("listed-only", 0);
        vm.prank(listed);
        vm.expectRevert(Domains.NotEligible.selector);
        dm.enlist();
        _postBond(listed, BOND_OPEN);
        vm.prank(listed);
        dm.enlist();
        assertEq(dm.poolSize(), 1);
    }

    function test_http_onlyDomainsTakesAWitnessStakeAndPaysEscrow() public {
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.payEscrow(keccak256(bytes(DOMAIN)), submitter, 1);
        vm.prank(submitter);
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.forfeit(contributor, 1, address(0), 0);
    }
    // ─────────────────────────────────────────── 2026-11-02 audit, R-2: a delegation splits what was earned first

    /// R-2: what a wallet's stake earned before a delegation is split at the vault as it stood, so a delegator that
    /// arrives just before a split, then leaves, takes none of the backlog the delegators before it backed.
    function test_aLateDelegatorTakesNoneOfTheBacklog() public {
        RouteStakes st = s.stakes();
        (address w, uint256 wpk) = _verifier("jit-victim", 4 ether);
        address honest = makeAddr("long-term delegator");
        address atk = makeAddr("jit delegator");
        _delegate(honest, w, 100 ether);
        _stakeOn(w, ROUTE_A, 104 ether);
        _check(w, wpk, ENTRY_A, usd(1 ether));
        _warpEpochs(1);
        for (uint256 i; i < 5; ++i) {
            _lines(ENTRY_A, 1, usd(100 ether));
            _check(w, wpk, ENTRY_A, usd(1 ether));
            _warpEpochs(1);
        }
        (,, uint256 e) = st.stakeOf(ROUTE_A, w);
        assertGt(e, 0, "w has a backlog of pool earnings");
        uint256 honestFair = e * 100 ether / 104 ether;

        _delegate(atk, w, 1000 ether);
        st.split(ROUTE_A, w);
        (uint256 sh,,,,) = st.positionOf(w, atk);
        vm.prank(atk);
        st.undelegate(w, sh, new bytes32[](0));

        (,, uint256 atkEarned,,) = st.positionOf(w, atk);
        (,, uint256 honestEarned,,) = st.positionOf(w, honest);
        assertEq(atkEarned, 0, "the late delegator backed none of it");
        assertApproxEqRel(honestEarned, honestFair, 0.01e18, "the delegator that backed it keeps its share");
    }

    /// A delegation must name every route the wallet's counting stake is on, in ascending order, so nothing it earned
    /// is left unsplit; a list that misses one, or repeats one, is refused.
    function test_aDelegationThatSkipsAStakedRouteIsRefused() public {
        RouteStakes st = s.stakes();
        (address w,) = _verifier("staked on two", 4 ether);
        address d = makeAddr("delegator");
        _delegate(makeAddr("first"), w, 100 ether);
        _stakeOn(w, ROUTE_A, 50 ether);
        _stakeOn(w, ROUTE_B, 50 ether);
        unb.faucet(d, 10 ether);
        vm.startPrank(d);
        unb.approve(address(st), 10 ether);
        bytes32[] memory one = new bytes32[](1);
        one[0] = ROUTE_A;
        vm.expectRevert(RouteStakes.NotSplit.selector);
        st.delegate(w, 10 ether, one);
        bytes32[] memory twice = new bytes32[](2);
        (twice[0], twice[1]) = (ROUTE_A, ROUTE_A);
        vm.expectRevert(RouteStakes.NotSplit.selector);
        st.delegate(w, 10 ether, twice);
        vm.stopPrank();
    }

    // ─────────────────────────────────────────── 2026-11-02 audit, R-8: a check costs at least a cent

    /// A listing may price its route at almost nothing, but a line under `MIN_CHECK_CENTS` checks nothing, so a staker
    /// can't keep its stake counting through an entry it prices at dust; a line of a cent at the same price does.
    function test_aCheckPricedAtDustChecksNothing() public {
        (address v, uint256 vpk) = _verifier("dust checker", 6 ether);
        _stakeOn(v, ROUTE_A, 6 ether);
        uint256 cent = s.stakes().court().MIN_CHECK_CENTS() * 10 ** (usdc.decimals() - 2);
        _checkExpecting(v, vpk, ENTRY_A, cent - 1, 1, FraudCourt.NotACheck.selector);
        _warpEpochs(1);
        (uint256 counted,,,) = s.stakes().routePool(ROUTE_A);
        assertEq(counted, 0, "a dust line is no check");
        _checkExpecting(v, vpk, ENTRY_A, cent, 1, bytes4(0));
        _warpEpochs(1);
        (counted,,,) = s.stakes().routePool(ROUTE_A);
        assertEq(counted, 6 ether, "a cent is");
    }

    // ─────────────────────────────────────────── 2026-11-02 audit, D-1 and D-2: Domains

    /// D-1: a binding counts as signed when it was bound. A DNSSEC proof anyone could have kept from before it, naming
    /// another wallet, is stale: the binding stands, and the backlog waits for a proof signed after it.
    function test_aDnssecProofSignedBeforeTheBindingIsStale() public {
        _accrueOn(_id("before"), DOMAIN);
        _bind(DOMAIN, siteWallet); // at the zone's time, after its signature
        vm.expectRevert(Domains.StaleProof.selector);
        dm.claimEscrow(DOMAIN, TestZone.shop());
        (address w,, uint32 inception) = dm.siteOf(DOMAIN);
        assertEq(w, siteWallet, "the binding stands");
        assertEq(inception, 0, "an HTTP binding shows no DNSSEC inception");
        (bool http,, uint256 backlog,,) = dm.bindingOf(DOMAIN);
        assertTrue(http);
        assertEq(backlog, usd(3 ether));
    }

    /// D-2: a witness that leaves and comes back takes its old slot, so cycling enlist and unenlist adds no dead slots
    /// and the draw still finds five witnesses.
    function test_enlistCyclingReusesTheSlot() public {
        _enlist(6);
        uint256 size = dm.poolSize();
        address w = dm.pool(0);
        vm.startPrank(w);
        for (uint256 i; i < 50; ++i) {
            dm.unenlist();
            dm.enlist();
        }
        vm.stopPrank();
        assertEq(dm.poolSize(), size, "no slot added");
        assertEq(dm.slotOf(w), 1, "its first slot");
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("after cycling"));
        assertTrue(_witnessesOf(id)[4] != address(0), "five drawn");
    }
}

/// Every test above again, on a USDC of 6 decimals (Arc's own, as an ERC-20) beside UNB's 18.
contract LeanSettlementSixDecimalTest is LeanSettlementTest {
    function _usdcDecimals() internal pure override returns (uint8) {
        return 6;
    }
}
