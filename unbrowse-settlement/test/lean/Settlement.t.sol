// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test, Vm} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {RouteStakes} from "../../src/lean/RouteStakes.sol";
import {RoutePool} from "../../src/lean/RoutePool.sol";
import {stakesFor, booksFor, LEAK_PROGRAM, JUROR_STAKE, DOMAIN_DEPOSIT, WITNESS_FEE, MINORITY_LOSS} from "../utils/Stakes.sol";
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

    function steadyReserveUsdc() external view returns (uint256) {
        return honest.steadyReserveUsdc();
    }

    function steadyQuoteUnbOut(uint256 usdcIn) external view returns (uint256) {
        return honest.steadyQuoteUnbOut(usdcIn);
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
    // Stake taken off a route cools this long; it must outlast the 14-epoch vesting (R6.14). The bond is stake only,
    // from zero, with no price (spec §85).
    uint64 constant UNBOND = 30;
    // A stake the harness tops up with when a test needs a wallet with some bond.
    uint256 constant SOME_STAKE = 10 ether;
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
        vm.roll(TestZone.T); // epochs count blocks (R1.28); block and clock start level, so an epoch reads as it always has
        unb = new UNB();
        usdc = new USDC(_usdcDecimals());
        pool = _seededPool(usd(SEED), SEED);
        _deploy(pool);
    }

    /// A Settlement on `p`, set up as the tests expect: the payer's deposit and agent, two contributors' entries, two
    /// holders of the first.
    function _deploy(IUnbPool p) internal {
        (RouteStakes books, Domains d) = booksFor(address(this), EPOCH, TestZone.anchors(), ESCROW_WAIT);
        s = new LeanSettlement(usdc, unb, EPOCH, UNBOND, platform, p, IIdentityRegistry(address(0)), books, d, address(0));
        // `earned` reads the withheld part of each claim from the logs (R6.9: paid plus withheld is the claim).
        vm.recordLogs();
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
        // The two contributors joined on listing, so half of every claim of theirs is withheld and staked on its routes
        // (R6.8, R6.9); `earned` counts it with what vests, so the split tests see the clean 55/30/5/5/5. Holders never
        // joined (holding does not), so nothing of their share is ever withheld.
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
        // Settlement swaps through a pool once its price has a mean over a whole window (`UnbPool.WINDOW_BLOCKS`).
        vm.roll(vm.getBlockNumber() + 2 * 900);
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

    /// Tops up `who`'s bond with `amount` UNB staked on `route` (R6.23, R6.24): its only way in besides withholding and
    /// bounties.
    function _topUp(address who, bytes32 route, uint256 amount) internal {
        _fund(who, amount);
        RouteStakes st = s.stakes();
        vm.prank(who);
        st.stakeOn(route, amount);
    }

    /// The content `c`'s entry id, remembered so `_list` can sign a listing of it.
    function _id(string memory c) internal returns (bytes32 id) {
        id = keccak256(abi.encodePacked("unbrowse/content/", c));
        _contentOf[id] = c;
    }

    mapping(bytes32 => string) internal _contentOf;
    /// The domain each entry was listed under, as its signed listing names it.
    mapping(bytes32 => string) internal _listedOn;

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
        _listedOn[id] = domain;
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
        vm.roll(vm.getBlockNumber() + uint256(n) * EPOCH);
    }

    function _holders(address a, address b) internal pure returns (address[] memory h) {
        h = new address[](2);
        h[0] = a;
        h[1] = b;
    }

    function _noHolders() internal pure returns (address[] memory h) {
        h = new address[](0);
    }

    /// `a`'s bond, `S_a`: its stake on every route, cooling included (spec §85).
    function _bond(address a) internal view returns (uint256 b) {
        (b,,,,) = s.bondOf(a);
    }

    /// `a`'s own UNB held by Settlement: its own stake, and what has cooled out of the bond.
    function _filled(address a) internal view returns (uint256 f) {
        (, f,,,) = s.bondOf(a);
    }

    /// Claims one passed line of `amount` on `entryId` under a voucher of `cumulative`, from the test payer/agent.
    function _claimOneLine(bytes32 entryId, uint256 index, uint256 amount, uint256 cumulative) internal {
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(index, entryId, amount, true, _noHolders(), 0);
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(s.epoch(), cumulative, Merkle.root(leaves));
        _claimLine(v, _sign(agentPk, v), ls[0], Merkle.proof(leaves, 0));
    }

    /// The test's three receipt lines: a passed line on A served by two holders, a failed
    /// line on A, and a passed line on B with no holders.
    function _lines() internal view returns (LeanSettlement.Line[] memory ls) {
        ls = new LeanSettlement.Line[](3);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, usd(10 ether), true, _holders(holder1, holder2), 0);
        ls[1] = LeanSettlement.Line(1, ENTRY_A, usd(5 ether), false, _holders(holder1, holder2), 0);
        ls[2] = LeanSettlement.Line(2, ENTRY_B, usd(7 ether), true, _noHolders(), 0);
    }

    /// The leaf, computed here independently of the contract.
    function _leaf(LeanSettlement.Line memory l) internal pure returns (bytes32) {
        return keccak256(
            bytes.concat(
                keccak256(
                    abi.encode(l.index, l.entryId, l.amount, l.passed, keccak256(abi.encodePacked(l.holders)), l.bounty)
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

    /// @notice What claims credit an earner: what vests (§33), `vestingOf + vestedOf` whether or not 14 epochs passed,
    ///         plus the USDC withheld from them, which bought the UNB staked on their routes (R6.9). It reads the withheld
    ///         part from Settlement's `BondWithheld` logs since the last read.
    function earned(address a) internal returns (uint256) {
        _readWithheld();
        return paid(a) + _withheldUsdc[a];
    }

    /// @notice What vests to `a` from its claims: the part not withheld.
    function paid(address a) internal view returns (uint256) {
        return s.vestingOf(a) + s.vestedOf(a);
    }

    /// USDC withheld from each earner's claims so far (R6.9), as the logs say.
    mapping(address => uint256) internal _withheldUsdc;

    function _readWithheld() internal {
        Vm.Log[] memory logs = vm.getRecordedLogs();
        for (uint256 i; i < logs.length; ++i) {
            if (logs[i].emitter != address(s) || logs[i].topics[0] != LeanSettlement.BondWithheld.selector) continue;
            (uint256 usdcIn,,) = abi.decode(logs[i].data, (uint256, uint256, uint256));
            _withheldUsdc[address(uint160(uint256(logs[i].topics[1])))] += usdcIn;
        }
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
            out.lines[i] = LeanSettlement.Line(i, entry, each, i < failedFrom, _holders(holder1, holder2), 0);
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

    /// Claims line `i` of `x`, a failed line within its payer's cap, and checks it paid nobody: the deposit and the key's
    /// cap are untouched, and the line is spent, shown to the cap.
    function _expectFree(Signed memory x, uint256 i) internal {
        (uint256 bal,,) = s.account(x.v.payer);
        uint256 claimed = s.claimedOf(x.v.payer, x.v.agent, x.v.epoch);
        _claim(x, i);
        (uint256 after_,,) = s.account(x.v.payer);
        assertEq(after_, bal, "a free failure takes nothing from the deposit");
        assertEq(s.claimedOf(x.v.payer, x.v.agent, x.v.epoch), claimed, "nor from the key's cap");
        assertTrue(s.spentLine(keccak256(abi.encode(x.v.payer, x.v.agent, x.v.epoch, x.leaves[i]))), "it is shown");
    }

    /// Claims lines `from` to `to` of `x` in one batch.
    function _claimRange(Signed memory x, uint256 from, uint256 to) internal {
        uint256 n = to - from;
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](n);
        bytes[] memory sigs = new bytes[](n);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](n);
        bytes32[][] memory ps = new bytes32[][](n);
        for (uint256 i; i < n; ++i) {
            (vs[i], sigs[i], ls[i], ps[i]) = (x.v, x.sig, x.lines[from + i], Merkle.proof(x.leaves, from + i));
        }
        vm.prank(submitter);
        s.claimBatch(vs, sigs, ls, ps);
    }

    /// `n` passed lines of one USDC, the contributor's fee, signed by the second key for `epoch_` and claimed: paid
    /// lines, which count toward the payer's free failures once their epoch's claims have closed.
    function _paidLines(uint64 epoch_, uint256 n) internal {
        Signed memory x = _streamOn(ENTRY_A, otherPk, epoch_, n, n, usd(1 ether));
        _claimRange(x, 0, n);
    }

    function test_freeFailure_constantsAreTheSpecs() public view {
        FailureCap f = s.failures();
        assertEq(f.FAIL_RATE_BPS(), 2500); // ρ = refund.max_fail_rate
        assertEq(f.FAIL_MIN_LINES(), 20); // N = refund.min_lines
        assertEq(f.FAIL_WINDOW(), 30); // refund.window
        assertEq(f.FAIL_OPEN(), s.CLAIM_WINDOW() + 1, "the epochs whose passed lines may still be claimed");
        assertEq(f.settlement(), address(s));
    }

    /// Only Settlement counts lines, in a claim it has checked: no one else can raise a payer's counts or charge it.
    function test_freeFailure_onlySettlementCounts() public {
        FailureCap f = s.failures();
        vm.expectRevert(FailureCap.NotSettlement.selector);
        f.count(payer, agent, e0, 1_000, 1_000, true, true, contributor, 1);
        vm.prank(payer);
        vm.expectRevert(FailureCap.NotSettlement.selector);
        f.count(payer, agent, e0, 100, 0, false, false, contributor, 1);
    }

    /// Within the cap a failed line pays nobody and costs its payer nothing: 20 lines, 5 failed, 5·10000 <= 2500·20.
    /// It is recorded, so it can't be claimed again.
    function test_freeFailure_withinTheCapPaysNobody() public {
        Signed memory x = _stream(agentPk, e0, 20, 15);
        assertEq(_chargeable(x.v), 0);
        _claim(x, 0);
        for (uint256 i = 15; i < 20; ++i) {
            _expectFree(x, i);
        }
        (uint256 bal,,) = s.account(payer);
        assertEq(bal, usd(990 ether), "only the passed line was paid");
        assertEq(s.claimedOf(payer, agent, e0), usd(10 ether));
        (, uint256 failed, uint256 charged) = _failCounts(e0);
        assertEq(failed, 5);
        assertEq(charged, 0);
        assertFalse(s.failures().failFree(payer, e0), "a sixth failure would be past the cap");
        bytes32[] memory p = Merkle.proof(x.leaves, 19);
        vm.expectRevert(LeanSettlement.LineSpent.selector);
        _claimLine(x.v, x.sig, x.lines[19], p);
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
            if (i != 17) _expectFree(x, i);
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
            _expectFree(x, k - 1);
        }
        Signed memory sixth = _stream(agentPk, e0, 6, 0);
        assertEq(_chargeable(sixth.v), 1);
        _claim(sixth, 5);
        assertEq(s.claimedOf(payer, agent, e0), usd(10 ether));
        assertEq(earned(contributor), usd(5.5 ether));
        // The chain now knows of six failures in six lines: a seventh would be charged too.
        assertFalse(s.failures().failFree(payer, e0));
    }

    /// The counts are the payer's, summed over its agent keys: two keys each within the cap alone are past it
    /// together. 10 lines and 3 failures each: 3 is free alone (3 <= 5), 6 together is one past.
    function test_freeFailure_countsSumOverThePayersAgentKeys() public {
        _authorize(payer, other, usd(100 ether), 0);
        Signed memory a = _stream(agentPk, e0, 10, 7);
        Signed memory b = _stream(otherPk, e0, 10, 7);
        assertEq(_chargeable(b.v), 0, "the second key alone is within the cap");
        _claim(a, 0); // carries the first key's counts
        assertEq(_chargeable(b.v), 1);
        _claim(b, 9);
        assertEq(s.claimedOf(payer, other, e0), usd(10 ether));
        _expectFree(a, 8);
        _expectFree(b, 8);
        (, uint256 failed, uint256 charged) = _failCounts(e0);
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
        assertEq(_chargeable(late.v), 1, "6 failed, e0 still in the window");
        _claim(late, 0);

        vm.revertToState(snap);
        _warpEpochs(30);
        Signed memory later = _stream(agentPk, e0 + 30, 1, 0);
        assertEq(_chargeable(later.v), 0, "e0 has left the window");
        _expectFree(later, 0);
        assertTrue(s.failures().failFree(payer, e0 + 30));
    }

    /// Paid lines count once their epoch's claims have closed (issue #180): 28 lines paid in e0 make 7 failures free
    /// from e0 + 2 on, and only the floor's 5 before, while e0's lines may still be claimed. Paying for more lines never
    /// takes free failures away (`UnbLaunch.passed_lines_keep_free`).
    function test_freeFailure_paidLinesCountOnceTheirClaimsHaveClosed() public {
        _authorize(payer, other, usd(100 ether), 0);
        _paidLines(e0, 28);
        (uint256 lines,,) = _failCounts(e0);
        assertEq(lines, 0, "e0's own lines aren't counted for e0");
        uint256 snap = vm.snapshotState();

        _warpEpochs(1);
        Signed memory x = _stream(agentPk, e0 + 1, 7, 0);
        assertEq(_chargeable(x.v), 2, "e0 may still be claimed: 7 failures over the floor's 5");

        vm.revertToState(snap);
        _warpEpochs(2);
        (lines,,) = _failCounts(e0 + 2);
        assertEq(lines, 28);
        // Failures of a tenth of a USDC: the two past the floor are covered by 28 USDC of paid use (FAIL_VALUE_BPS).
        x = _streamOn(ENTRY_A, agentPk, e0 + 2, 7, 0, usd(0.1 ether));
        assertEq(_chargeable(x.v), 0, "2500 * 28 / 10000 = 7 free");
        for (uint256 i; i < 7; ++i) {
            _expectFree(x, i);
        }
        assertFalse(s.failures().failFree(payer, e0 + 2));
    }

    /// When a failed line is claimed doesn't change what it costs (issue #180): the paid lines it is judged against are
    /// those of epochs whose claims have closed, so claiming its stream's passed lines first or last charges the same.
    function test_freeFailure_aFailedLineCostsTheSameWheneverItIsClaimed() public {
        Signed memory x = _streamOn(ENTRY_A, agentPk, e0, 30, 24, usd(1 ether)); // 24 passed, 6 failed
        uint256 snap = vm.snapshotState();
        _claimRange(x, 24, 30);
        uint256 failedFirst = s.claimedOf(payer, agent, e0);
        _claimRange(x, 0, 24);
        (,, uint256 chargedFirst) = _failCounts(e0);

        vm.revertToState(snap);
        _claimRange(x, 0, 24);
        _claimRange(x, 24, 30);
        (,, uint256 chargedLast) = _failCounts(e0);
        assertEq(failedFirst, usd(1 ether), "one failure past the floor's 5");
        assertEq(chargedFirst, 1);
        assertEq(chargedLast, chargedFirst);
    }

    /// A payer can't raise its free failures by paying itself: one-unit lines to an entry of its own at a zero fee are
    /// paid lines no party apart from the payer was paid for, so they count nothing. A fresh payer still fails free only
    /// the floor's five times.
    function test_freeFailure_linesAPayerPaysItsOwnEntryBuyNoFreeFailures() public {
        bytes32 own = _id("the payer's own entry");
        _ownerKeys[payer] = uint256(keccak256("payer"));
        _list(payer, own, DOMAIN, 0);
        Signed memory pad = _streamOn(own, agentPk, e0, 40, 40, 1);
        _claimRange(pad, 0, 40);
        _warpEpochs(2);
        (uint256 lines,,) = _failCounts(e0 + 2);
        assertEq(lines, 0, "a line to its own entry is no paid use");
        Signed memory x = _stream(agentPk, e0 + 2, 6, 0);
        assertEq(_chargeable(x.v), 1, "six failures: the floor's five free, one charged");
        uint256 before = s.claimedOf(payer, agent, e0 + 2);
        _claim(x, 0);
        assertEq(s.claimedOf(payer, agent, e0 + 2) - before, usd(10 ether), "the first claimed is the charged one");
        for (uint256 i = 1; i < 6; ++i) {
            _expectFree(x, i);
        }
    }

    /// Paid use counts by what it paid (10 November 2026). Forty one-unit lines to another wallet's entry at a zero fee
    /// raise the count's cap to ten, but past the floor's five a failure is free only while the free failures' value
    /// stays within `FAIL_VALUE_BPS` (10%) of the paid lines': forty units pay for no 10-USDC failure, so the sixth is
    /// charged. A payer padding through a wallet the chain can't link loses at least 10% of what it pays, which is all
    /// the cap then lets it fail free.
    function test_freeFailure_paidUseCountsByWhatItPaid() public {
        assertEq(s.failures().FAIL_VALUE_BPS(), 1_000);
        address w = _named("an unlinked wallet");
        bytes32 cheap = _id("an entry at no fee");
        _list(w, cheap, DOMAIN, 0);
        Signed memory pad = _streamOn(cheap, agentPk, e0, 40, 40, 1);
        _claimRange(pad, 0, 40);
        _warpEpochs(2);
        (uint256 lines,,) = _failCounts(e0 + 2);
        assertEq(lines, 40, "use the chain can't link counts toward the count");
        Signed memory x = _stream(agentPk, e0 + 2, 6, 0);
        assertEq(_chargeable(x.v), 0, "the count alone would let ten fail free");
        for (uint256 i; i < 5; ++i) {
            _expectFree(x, i);
        }
        uint256 before = s.claimedOf(payer, agent, e0 + 2);
        _claim(x, 5);
        assertEq(s.claimedOf(payer, agent, e0 + 2) - before, usd(10 ether), "but forty units pay for no 10-USDC failure");
    }

    /// A line count the payer signs buys nothing (issue #180, CHAIN-11): a voucher of nothing saying a billion lines,
    /// claimed, adds no paid line, so a fresh payer still fails free only five times.
    function test_freeFailure_aSignedLineCountBuysNoFreeFailures() public {
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, 0, true, _noHolders(), 0);
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _counted(e0, 0, 1e9, 1e9, Merkle.root(leaves));
        _claimLine(v, _sign(agentPk, v), ls[0], Merkle.proof(leaves, 0));
        _warpEpochs(2);
        (uint256 lines,,) = _failCounts(e0 + 2);
        assertEq(lines, 0, "a line of nothing is no paid line");
        Signed memory x = _stream(agentPk, e0 + 2, 6, 0);
        assertEq(_chargeable(x.v), 1);
        _claim(x, 0);
        assertEq(s.claimedOf(payer, agent, e0 + 2), usd(10 ether), "the sixth failure is charged");
    }

    /// A failed line its voucher's counts left out still counts once claimed (issue #180, CHAIN-11): vouchers saying
    /// `passedLines` equals `lines` hide no failure from a server holding the lines. Its five free ones pay nothing, and
    /// the sixth is charged.
    function test_freeFailure_failedLinesTheCountsLeftOutCountOnceShown() public {
        Signed memory x = _stream(agentPk, e0, 6, 0);
        x.v.passedLines = x.v.lines; // the voucher says nothing failed
        x.sig = _sign(agentPk, x.v);
        assertEq(_chargeable(x.v), 0, "the counts alone say no failure");
        for (uint256 i; i < 5; ++i) {
            _expectFree(x, i);
        }
        assertFalse(s.failures().failFree(payer, e0));
        _claim(x, 5);
        assertEq(s.claimedOf(payer, agent, e0), usd(10 ether), "the sixth shown is charged");
        (, uint256 failed, uint256 charged) = _failCounts(e0);
        assertEq(failed, 6);
        assertEq(charged, 1);
    }

    /// A stream's failures are the higher of what its vouchers signed and what was shown, and only rise: an older
    /// voucher with fewer adds nothing, nor does a shown line the signed count already has.
    function test_freeFailure_aStreamsFailuresOnlyRise() public {
        Signed memory x = _stream(agentPk, e0, 20, 16); // 4 failed
        _claim(x, 0);
        _expectFree(x, 16); // shown, but within what the voucher signed
        (, uint256 failed,) = _failCounts(e0);
        assertEq(failed, 4);
        Signed memory older = _stream(agentPk, e0, 10, 9); // 1 failed: an earlier voucher of the same stream
        older.lines[9].holders = _noHolders(); // not x's line 9
        older.leaves = _tree(older.lines);
        older.v.receiptsRoot = Merkle.root(older.leaves);
        older.sig = _sign(agentPk, older.v);
        _expectFree(older, 9);
        (, failed,) = _failCounts(e0);
        assertEq(failed, 4, "four signed, two shown");
    }

    /// The total covers failures, but only lines paid count against the deposit and the key's cap.
    function test_freeFailure_theTotalCoversFailuresButOnlyPaidLinesCount() public {
        Signed memory x = _stream(agentPk, e0, 20, 15); // 5 failures, all free; the total, 200, covers them
        for (uint256 i; i < 10; ++i) {
            _claim(x, i);
        }
        assertEq(s.claimedOf(payer, agent, e0), usd(100 ether)); // the key's cap, all of it passed lines
        (uint256 bal,,) = s.account(payer);
        assertEq(bal, usd(900 ether));
        assertEq(s.spendable(payer), usd(900 ether));
        _expectFree(x, 19);
    }

    /// No count an agent signs keeps a passed line from being paid: counts that make no sense, or at their maximum on
    /// several keys at once, are recorded saturated, never reverted on.
    function test_freeFailure_noCountsBlockAPassedLine() public {
        _authorize(payer, other, usd(100 ether), 0);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, usd(1 ether), true, _noHolders(), 0);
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
        (, uint256 failed,) = _failCounts(e0);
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

    /// R6.38, spec §93: earned stake weighs early only when its source added paid use to the route. A skill's line adds
    /// none, so a payer the chain can't link to the author (here simply another wallet) buys no early weight with it: the
    /// withheld half weighs its UNB, while a counting line on a site's route still weighs early.
    function test_earned_stake_from_a_line_that_added_no_paid_use_weighs_at_par() public {
        _listSkill();
        bytes32 route = s.entryRoute(SKILL);
        Signed memory x = _streamOn(SKILL, agentPk, e0, 1, 1, usd(20 ether));
        _claim(x, 0);
        (uint256 staked,,) = s.stakes().stakeOf(route, contributor);
        (uint256 w, uint256 paidUse, uint256 mult) = s.stakes().weightOf(route, contributor);
        assertGt(staked, 0, "the withheld half is staked on the skill's route");
        assertEq(paidUse, 0, "a skill's line adds no paid use");
        assertEq(mult, 120_000, "the route would still weigh a counting line's stake twelve times");
        assertEq(w, staked, "but this stake weighs its UNB");
    }

    /// Withheld USDC that waited for a swap is staked later, in a transaction with no line on the route: it weighs its
    /// UNB, so a claim can't route its withheld half through a failed swap to reach the early weight. Each call is its own
    /// transaction here (`isolate`), as on a chain, so this transaction's lines are read afresh.
    /// forge-config: default.isolate = true
    function test_withheld_usdc_that_waited_is_staked_at_par() public {
        UnbPool empty = new UnbPool(usdc, unb);
        _deploy(empty);
        (address w, bytes32 fe) = _freshWallet("waits-par", 0);
        bytes32 route = _freshRoute("waits-par");
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        usdc.faucet(lp, usd(SEED));
        unb.faucet(lp, SEED);
        vm.startPrank(lp);
        usdc.approve(address(empty), type(uint256).max);
        unb.approve(address(empty), type(uint256).max);
        empty.addLiquidity(usd(SEED), SEED, 0, lp);
        vm.stopPrank();
        // Settlement swaps through a pool once its price has a mean over a whole window (`UnbPool.WINDOW_BLOCKS`).
        vm.roll(vm.getBlockNumber() + 2 * 900);
        vm.prank(w);
        s.stakeHeld(route);
        (uint256 staked,,) = s.stakes().stakeOf(route, w);
        (uint256 weight,,) = s.stakes().weightOf(route, w);
        assertGt(staked, 0);
        assertEq(weight, staked, "staked in a later transaction, it weighs its UNB");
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
            _expectFree(x, i);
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
        ls[0] = LeanSettlement.Line(0, ENTRY_A, usd(10 ether), true, _noHolders(), 0);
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
        _authorize(payer, agent, usd(5 ether), uint64(vm.getBlockNumber() + 10));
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
        ls[0] = LeanSettlement.Line(0, ENTRY_A, usd(10 ether), true, _noHolders(), 0);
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
        assertEq(pool.reserveUsdc(), usd(SEED) + usd(2.75 ether), "only the withheld half swapped, for stake on the route");
        assertEq(usdc.balanceOf(submitter), 0);
        (uint256 bal,,) = s.account(payer);
        assertEq(bal, usd(990 ether));
        assertEq(s.claimedOf(payer, agent, e0), usd(10 ether));
    }

    function test_claim_earningsVestThenWithdraw() public {
        Signed memory x = _signed();
        _claim(x, 0);

        // The contributor's and holders' shares are vesting, not yet in their wallets (§33): the contributor's half that
        // isn't withheld (R6.9), the holders' whole, since they never listed.
        assertEq(s.vestingOf(contributor), usd(2.75 ether));
        assertEq(s.vestedOf(contributor), 0);
        assertEq(usdc.balanceOf(contributor), 0);
        // Nothing has matured, so a withdrawal reverts.
        vm.prank(contributor);
        vm.expectRevert(LeanSettlement.NothingVested.selector);
        s.withdrawVested();

        // One epoch short of VEST_EPOCHS: still nothing.
        _warpEpochs(s.VEST_EPOCHS() - 1);
        assertEq(s.vestedOf(contributor), 0);
        assertEq(s.vestingOf(contributor), usd(2.75 ether));

        // The epoch it vests on, it is withdrawable and leaves the ledger.
        _warpEpochs(1);
        assertEq(s.vestedOf(contributor), usd(2.75 ether));
        assertEq(s.vestingOf(contributor), 0);
        vm.prank(contributor);
        uint256 out = s.withdrawVested();
        assertEq(out, usd(2.75 ether));
        assertEq(usdc.balanceOf(contributor), usd(2.75 ether));
        assertEq(s.vestedOf(contributor), 0);
        assertEq(paid(contributor), 0);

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
            uint256 before = paid(contributor);
            for (uint256 i; i < perEpoch; ++i) {
                _claimOneLine(ENTRY_A, i, usd(1 ether), (i + 1) * usd(1 ether));
            }
            made[k] = paid(contributor) - before;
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
        uint256 want = 3000 * (usd(0.55 ether) - usd(0.55 ether) / 2); // what each line's withheld half leaves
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
            ls[i] = LeanSettlement.Line(i, ENTRY_A, usd(1 ether), true, server, 0);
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
        ls[0] = LeanSettlement.Line(0, ENTRY_A, usd(10 ether), true, servers, 0);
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

    /// The servers a line names are the payer's to choose, and the claimer pays for them: the split walks the array
    /// twice (deduplicating, then crediting), so its cost grows with the square of its length. A payer that signs a line
    /// naming thousands of servers would make its own line unclaimable — the server that released the body, the
    /// contributor, the site and the platform never paid — and every later claim of that line revert out of gas. The
    /// work a claim does must be bounded by what its submitter chose (one line), never by what the payer signed.
    function test_claim_aLineNamingThousandsOfServersStillClaimsWithinABlock() public {
        address[] memory hs = new address[](2000);
        for (uint256 i; i < 2000; ++i) {
            hs[i] = address(uint160(0x100000 + i));
        }
        uint256 g = gasleft();
        _claimServedBy(hs);
        uint256 used = g - gasleft();
        assertLt(used, 5_000_000, "one line claims well inside a block however many servers it names");
        assertGt(earned(contributor), 0, "the contributor is paid");
        assertGt(earned(hs[0]), 0, "and the servers it names");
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
        ls[0] = LeanSettlement.Line(1, ENTRY_A, usd(10 ether), true, mixed, 0);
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
        ls[0] = LeanSettlement.Line(0, ENTRY_A, amount, true, hs, 0);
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
        ls[3] = LeanSettlement.Line(3, ENTRY_B, usd(3 ether), true, _noHolders(), 0);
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

    /// A failed line within the cap is recorded and pays nobody (R4.20); the fixture's counts say no line failed.
    function test_claim_aFreeFailedLinePaysNobody() public {
        Signed memory x = _signed();
        _expectFree(x, 1);
        assertEq(earned(contributor), 0);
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

    /// The same holds at the last block of the request epoch.
    function test_withdrawal_requestedLateInEpoch_stillOutlastsWindow() public {
        Signed memory x = _signed();
        vm.roll((uint256(e0) + 1) * EPOCH - 1);
        vm.prank(payer);
        s.requestWithdraw(usd(500 ether));
        (,, uint64 at) = s.account(payer);
        assertGt(at, x.v.epoch + s.CLAIM_WINDOW());
    }

    function test_claim_unknownEntry_rejected() public {
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, keccak256("nobody"), usd(1 ether), true, _noHolders(), 0);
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
            ls[i] = x.lines[i];
            proofs[i] = Merkle.proof(x.leaves, i == 0 ? 0 : 2); // line 1's proof is another line's
        }
        vm.expectRevert(LeanSettlement.BadProof.selector);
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
            new LeanSettlement(usdc, unb, EPOCH, UNBOND, platform, pool, IIdentityRegistry(address(0)), books, d, address(0));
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
        vm.roll(TestZone.T); // epochs count blocks (R1.28); block and clock start level, so an epoch reads as it always has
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

    // ─────────────────────────────────────────── the entry bond, listing, holding (R6.1 to R6.14, spec §85)

    function test_bond_startsAtZeroAndIsTheStakeOnRoutes() public {
        // A wallet's bond is exactly its own stake on routes, cooling included, from zero (spec §85).
        (uint256 bond, uint256 filled, uint256 cooling, bool joined, bool left) = s.bondOf(contributor);
        assertEq(bond, 0, "every bond starts at zero (R6.8)");
        assertEq(filled, 0);
        assertEq(cooling, 0);
        assertTrue(joined, "listing joined it, paying nothing (R6.5 retired)");
        assertFalse(left);
        _topUp(contributor, ROUTE_B, 4 ether);
        (bond, filled,,,) = s.bondOf(contributor);
        assertEq(bond, 4 ether, "a top-up is stake on the route it names (R6.23)");
        assertEq(filled, 4 ether);
        assertEq(bond, s.stakes().assigned(contributor), "S_a is the sum of its route stakes");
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
        (uint256 bond,,, bool joined,) = s.bondOf(nobody);
        assertEq(bond, 0, "nothing posted, nothing priced");
        assertTrue(joined);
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
        _topUp(contributor, ROUTE_A, SOME_STAKE);
        vm.prank(contributor);
        s.delistEntry(ENTRY_A);
        (,,, bool live) = s.entry(ENTRY_A);
        assertFalse(live);
        // One bond stands behind all entries; delisting takes no stake off a route.
        (uint256 bond,, uint256 cooling,,) = s.bondOf(contributor);
        assertEq(bond, SOME_STAKE);
        assertEq(cooling, 0);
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

    /// R6.24: stake taken off a route cools for `claims.unbond`, still the bond, then leaves it, and the wallet's own UNB
    /// is its to withdraw at once: no second wait and no base price kept back (§85 retired the base).
    function test_unstakedUnbIsWithdrawableAfterCoolingWithNoBaseKept() public {
        RouteStakes st = s.stakes();
        _topUp(contributor, ROUTE_A, SOME_STAKE);
        vm.prank(contributor);
        vm.expectRevert(LeanSettlement.AboveFilled.selector);
        s.unbond(1); // all of it is staked: the bond
        vm.prank(contributor);
        st.unstakeFrom(ROUTE_A, SOME_STAKE);
        assertEq(_bond(contributor), SOME_STAKE, "cooling stake is still the bond");
        _warpEpochs(UNBOND - 1);
        vm.startPrank(contributor);
        st.release(ROUTE_A);
        vm.expectRevert(LeanSettlement.AboveFilled.selector);
        s.unbond(1);
        vm.stopPrank();
        _warpEpochs(1);
        vm.startPrank(contributor);
        st.release(ROUTE_A);
        assertEq(_bond(contributor), 0, "cooled stake left the bond");
        vm.expectRevert(LeanSettlement.AboveFilled.selector);
        s.unbond(SOME_STAKE + 1);
        uint256 bal = unb.balanceOf(contributor);
        s.unbond(SOME_STAKE);
        vm.stopPrank();
        assertEq(unb.balanceOf(contributor), bal + SOME_STAKE, "all of it, a listing wallet's included");
        assertEq(_filled(contributor), 0);
    }

    /// R6.24: UNB out of the bond may be staked again, on any route, with no top-up.
    function test_unstakedUnbStakesAgainWithoutATopUp() public {
        RouteStakes st = s.stakes();
        _topUp(contributor, ROUTE_A, SOME_STAKE);
        vm.prank(contributor);
        st.unstakeFrom(ROUTE_A, SOME_STAKE);
        _warpEpochs(UNBOND);
        vm.startPrank(contributor);
        st.release(ROUTE_A);
        unb.approve(address(s), 0); // nothing more may come in from the wallet
        st.stakeOn(ROUTE_B, SOME_STAKE);
        vm.stopPrank();
        (uint256 staked,,) = st.stakeOf(ROUTE_B, contributor);
        assertEq(staked, SOME_STAKE);
        assertEq(_bond(contributor), SOME_STAKE);
    }

    // ─────────────────────────────────────────── leaving (R6.14)

    function test_leave_needsItsStakeOffItsRoutesAndCoolsItThere() public {
        RouteStakes st = s.stakes();
        _topUp(contributor, ROUTE_A, SOME_STAKE);
        vm.prank(contributor);
        vm.expectRevert(LeanSettlement.StakeAssigned.selector);
        s.leave();
        vm.prank(contributor);
        st.unstakeFrom(ROUTE_A, SOME_STAKE);
        vm.expectEmit(true, false, false, true, address(s));
        emit LeanSettlement.Left(contributor);
        vm.prank(contributor);
        s.leave();
        (uint256 bond,, uint256 cooling, bool joined, bool left) = s.bondOf(contributor);
        assertEq(bond, SOME_STAKE, "still its bond while it cools");
        assertEq(cooling, SOME_STAKE);
        assertFalse(joined);
        assertTrue(left);
        _warpEpochs(UNBOND);
        vm.startPrank(contributor);
        st.release(ROUTE_A);
        s.unbond(SOME_STAKE);
        vm.stopPrank();
        assertEq(unb.balanceOf(contributor), SOME_STAKE, "exactly what it staked");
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
        // Lines on its entries are still claimed. A line signed while it listed is the line of a wallet that lists, so
        // half is withheld and staked on the line's route (R6.8, R6.9).
        _claim(x, 0);
        assertEq(paid(contributor), usd(2.75 ether));
        assertGt(_bond(contributor), 0, "staked on the line's route");
        // A line signed after that epoch closed is a line of a wallet that no longer lists: it vests whole.
        _warpEpochs(1);
        vm.prank(payer);
        s.authorizeAgent(agent, usd(1_000 ether), 0);
        _claimOneLine(ENTRY_A, 7, usd(10 ether), usd(20 ether));
        assertEq(paid(contributor), usd(8.25 ether));
        _warpEpochs(s.VEST_EPOCHS());
        vm.prank(contributor);
        assertEq(s.withdrawVested(), usd(8.25 ether), "and every claim vests to it as before");
    }

    function test_leave_listingAgainJoinsAgainForNothing() public {
        vm.prank(contributor);
        s.leave();
        _warpEpochs(5);
        vm.expectEmit(true, false, false, true, address(s));
        emit LeanSettlement.Joined(contributor, s.epoch());
        vm.prank(contributor);
        s.relistEntry(ENTRY_A);
        (uint256 bond,,, bool joined, bool left) = s.bondOf(contributor);
        assertEq(bond, 0, "nothing paid to join");
        assertTrue(joined);
        assertFalse(left);
        (,,, bool live) = s.entry(ENTRY_A);
        assertTrue(live, "relisted");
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

    /// Settlement holds every wallet's own UNB, staked and free: what any wallet unbonds is its own, never another's.
    function testFuzz_aWalletGetsBackExactlyItsOwnUnb(uint256 topUp, uint256 lines, uint8 wait) public {
        (address w, bytes32 fe) = _freshWallet("fuzzed", bound(topUp, 0, 3 * SOME_STAKE));
        lines = bound(lines, 0, 4);
        for (uint256 i; i < lines; ++i) {
            _claimOneLine(fe, i, usd(10 ether), usd(10 ether) * (i + 1));
        }
        uint256 held = _filled(w);
        assertEq(_stakedOn("fuzzed", w), held, "its withheld halves and its top-up, all on its route");
        if (held == 0) return;
        _unstakeCoolAndWithdraw(w, "fuzzed", held, bound(wait, 0, 10));
        assertEq(unb.balanceOf(w), held, "exactly what it held");
        assertEq(unb.balanceOf(address(s)), _filled(contributor) + _filled(contributor2), "every other bond still covered");
    }

    function _routeNamed(string memory name) internal pure returns (bytes32) {
        return keccak256(abi.encodePacked("unbrowse/entry/", name));
    }

    function _stakedOn(string memory name, address w) internal view returns (uint256 staked) {
        (staked,,) = s.stakes().stakeOf(_routeNamed(name), w);
    }

    /// `w` takes `amount` off the route `name`, waits out the cooling and `extra` epochs, frees it and withdraws it.
    function _unstakeCoolAndWithdraw(address w, string memory name, uint256 amount, uint256 extra) internal {
        bytes32 r = _routeNamed(name);
        RouteStakes st_ = s.stakes();
        vm.prank(w);
        st_.unstakeFrom(r, amount);
        _warpEpochs(UNBOND + uint64(extra));
        vm.startPrank(w);
        s.stakes().release(r);
        s.unbond(amount);
        vm.stopPrank();
    }

    // ─────────────────────────────────────────── withholding (R6.8, R6.9, spec §85)

    function test_zeroStart_withholdsHalfAndStakesItOnTheClaimsRoute() public {
        // A fresh contributor posts nothing; it joins on listing at zero.
        address freshc = _named("freshc");
        bytes32 fe = _id("fresh");
        bytes32 route = keccak256(abi.encodePacked("unbrowse/entry/", "fresh"));
        _list(freshc, fe, DOMAIN, usd(1 ether));
        assertEq(_bond(freshc), 0);

        // A 10-USDC passed line pays freshc 55% = 5.5. Half is withheld (R6.9) and buys UNB through the pool, staked
        // on the line's route (R6.8 (b)); half vests. The whole share is still freshc's.
        uint256 bought = pool.quoteUnbOut(usd(2.75 ether));
        vm.expectEmit(true, false, false, true, address(s));
        emit LeanSettlement.BondWithheld(freshc, usd(2.75 ether), bought, bought);
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        assertEq(_bond(freshc), bought, "the bond grows by the UNB bought, never the USDC withheld");
        (uint256 staked,,) = s.stakes().stakeOf(route, freshc);
        assertEq(staked, bought, "all of it staked on the route the line came from");
        assertEq(paid(freshc), usd(2.75 ether));
        assertEq(earned(freshc), usd(5.5 ether), "paid plus withheld is the claim");
    }

    /// Withholding has no target, so it never stops (R6.8, spec §85): a bond however large is withheld into again.
    function test_withholdingAppliesToEveryClaimWhateverTheBond() public {
        _topUp(contributor, ROUTE_B, 1_000 ether); // a route it never checks, so its pool takes nothing here
        uint256 b0 = _bond(contributor);
        _claimOneLine(ENTRY_A, 10, usd(20 ether), usd(20 ether));
        _warpEpochs(1);
        _claimOneLine(ENTRY_A, 12, usd(20 ether), usd(20 ether));
        assertEq(paid(contributor), usd(11 ether), "half of each 11-USDC share vests");
        assertEq(earned(contributor), usd(22 ether));
        assertGt(_bond(contributor), b0, "and half of each is staked, however large the bond");
    }

    /// R6.38, spec §93: a counting line adds its price to the route's paid use, and the withheld half staked on the
    /// route weighs `earnedWeight` of it, read after the claim's own lines; a top-up weighs its UNB.
    function test_withheldStakeIsEarnedAndWeighsEarlyWhileATopUpWeighsItsUnb() public {
        RouteStakes st = s.stakes();
        _claimOneLine(ENTRY_A, 10, usd(20 ether), usd(20 ether));
        (uint256 staked,,) = st.stakeOf(ROUTE_A, contributor);
        (uint256 w, uint256 paidUse,) = st.weightOf(ROUTE_A, contributor);
        assertEq(paidUse, usd(20 ether), "the counting line's price is the route's paid use");
        assertEq(st.earlyHalflife(), 693 * 10 ** _usdcDecimals(), "693 USDC in Settlement's USDC units");
        assertEq(w, staked * RoutePool.earlyMult(paidUse, 120_000, st.earlyHalflife()) / 10_000, "earned stake weighs early");
        assertGt(w, staked * 11, "near twelve times on a route paid 20 USDC");
        _topUp(contributor, ROUTE_B, 5 ether);
        (uint256 wb,,) = st.weightOf(ROUTE_B, contributor);
        assertEq(wb, 5 ether, "a top-up weighs its UNB");
    }

    /// R6.9: the wallet is paid `c − ⌊s·c⌋` and `⌊s·c⌋` is withheld, for any claim.
    function testFuzz_withholdingPaysExactlyTheRestOfHalf(uint64 amount) public {
        uint256 a = bound(uint256(amount), usd(1 ether), usd(50 ether));
        _claimOneLine(ENTRY_A, 0, a, a);
        uint256 c = a * 55 / 100;
        assertEq(paid(contributor), c - c / 2);
        assertEq(earned(contributor), c);
    }

    /// R6.8 (b): one claim's withheld UNB is staked on the routes its lines came from, pro rata to what each paid, and
    /// the parts sum to what the swap bought.
    function test_withheldUnbSplitsAcrossTheClaimsRoutesProRata() public {
        bytes32 e2 = _id("second-route");
        bytes32 r2 = keccak256(abi.encodePacked("unbrowse/entry/", "second-route"));
        _list(contributor, e2, DOMAIN, usd(1 ether));
        uint256 bought = pool.quoteUnbOut(usd(22 ether) / 2);
        _claimTwoRoutes(e2);
        (uint256 onA,,) = s.stakes().stakeOf(ROUTE_A, contributor);
        (uint256 onB,,) = s.stakes().stakeOf(r2, contributor);
        assertEq(onA + onB, bought, "one swap, every unit staked");
        assertEq(onA, bought * usd(16.5 ether) / usd(22 ether), "route A's lines paid three quarters");
        assertApproxEqAbs(onB * 3, onA, 3, "route B's a quarter");
        assertEq(_bond(contributor), bought);
    }

    /// One call claiming a 30-USDC line on ENTRY_A and a 10-USDC line on `e2`, both the contributor's.
    function _claimTwoRoutes(bytes32 e2) internal {
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](2);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, usd(30 ether), true, _noHolders(), 0);
        ls[1] = LeanSettlement.Line(1, e2, usd(10 ether), true, _noHolders(), 0);
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(s.epoch(), usd(40 ether), Merkle.root(leaves));
        bytes memory sig = _sign(agentPk, v);
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](2);
        bytes[] memory sigs = new bytes[](2);
        bytes32[][] memory ps = new bytes32[][](2);
        for (uint256 i; i < 2; ++i) {
            vs[i] = v;
            sigs[i] = sig;
            ps[i] = Merkle.proof(leaves, i);
        }
        s.claimBatch(vs, sigs, ls, ps);
    }

    /// A host or seeder that never lists bonds nothing (R6.1, R7.3): its serving share is never withheld.
    function test_aServerThatNeverListedIsNeverWithheld() public {
        _claimServedBy(_holders(holder1, holder2));
        assertEq(_bond(holder1), 0);
        assertEq(paid(holder1), earned(holder1));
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
        (uint256 bond,,, bool joined,) = s.bondOf(stranger);
        assertEq(bond, 0);
        assertFalse(joined);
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
        assertEq(s.epochBlocks(), EPOCH);
        assertEq(s.unbondEpochs(), UNBOND);
        assertEq(s.platform(), platform);
        assertEq(address(s.pool()), address(pool));
        assertEq(dnssec.anchors(), TestZone.anchors());
        assertEq(dm.escrowWait(), ESCROW_WAIT);
        assertEq(address(s.domains()), address(dm));
        assertEq(dm.dnssec(), s.dnssec());
        assertEq(s.epoch(), uint64(block.number / EPOCH));
    }

    /// R1.28: an epoch is counted in blocks, never timestamps. A proposer can skew a block's timestamp; if that moved the
    /// epoch, it would shorten every delay an epoch times without one block passing.
    function test_aClockJumpWithNoNewBlocksNeverMovesTheEpoch() public {
        uint64 before = s.epoch();
        vm.warp(vm.getBlockTimestamp() + 15 * EPOCH);
        assertEq(s.epoch(), before, "Settlement");
        assertEq(s.stakes().epoch(), before, "the route stakes");
        assertEq(dm.epoch(), before, "the domain proofs");
    }

    /// What that clock times: a withdrawal stays waiting however far the clock jumps, until the blocks have passed.
    function test_aClockJumpNeverMaturesAWithdrawal() public {
        vm.prank(payer);
        s.requestWithdraw(usd(1 ether));
        vm.warp(vm.getBlockTimestamp() + 100 * EPOCH);
        vm.prank(payer);
        vm.expectRevert(LeanSettlement.TooEarly.selector);
        s.withdraw();
    }

    /// The other half of R1.28: blocks alone move it, and Settlement, the route stakes and the domain proofs each read
    /// their own clock, so they must turn over at the same block: an epoch read from one and computed in another agree.
    function test_blocksAloneMoveTheEpochAndEveryClockTurnsAtTheSameBlock() public {
        RouteStakes st = s.stakes();
        uint256 next = (uint256(s.epoch()) + 1) * EPOCH;
        uint64 before = s.epoch();
        vm.roll(next - 1);
        assertEq(s.epoch(), before, "the epoch's last block");
        assertEq(st.epoch(), before, "the route stakes, on its last block");
        assertEq(dm.epoch(), before, "the domain proofs, on its last block");
        vm.roll(next);
        assertEq(s.epoch(), before + 1, "the next epoch's first block");
        assertEq(st.epoch(), before + 1, "the route stakes, on its first block");
        assertEq(dm.epoch(), before + 1, "the domain proofs, on its first block");
    }

    // ─────────────────────────────────────────── the pool: withholding and the burn swap (R6.8, R6.9, R4.6)

    /// A fresh wallet that has listed its own entry and topped up `posted` UNB of stake on its route.
    function _freshWallet(string memory name, uint256 posted) internal returns (address w, bytes32 fe) {
        w = _named(name);
        fe = _id(name);
        _list(w, fe, DOMAIN, usd(1 ether));
        if (posted != 0) _topUp(w, keccak256(abi.encodePacked("unbrowse/entry/", name)), posted);
    }

    /// With no pool named, fixed at construction, there is nothing to buy stake with, so nothing is withheld: no claimant
    /// can choose this, so it is no dodge.
    function test_noPoolNamedWithholdsNothing() public {
        _deploy(IUnbPool(address(0)));
        (address w, bytes32 fe) = _freshWallet("no-pool", 0);
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        assertEq(paid(w), usd(5.5 ether), "nothing withheld");
        assertEq(s.heldOf(w), 0, "and nothing waits");
        assertEq(_filled(w), 0);
        assertEq(s.burnBuffer(), usd(1 ether), "the burn share waits in the buffer");
        assertEq(usdc.balanceOf(BURN), 0, "and is never sent to the burn address");
    }

    /// The route a `_freshWallet` named `name` lists its entry on.
    function _freshRoute(string memory name) internal pure returns (bytes32) {
        return keccak256(abi.encodePacked("unbrowse/entry/", name));
    }

    /// After a claim whose swap couldn't be made, `w` was paid `c - ⌊c/2⌋` of its share `c`, and the half waits as USDC
    /// for `route`: withheld, never paid out, and nothing reached the bond.
    function _assertHeld(address w, bytes32 route, uint256 c) internal {
        assertEq(paid(w), c - c / 2, "only the unwithheld half vests");
        assertEq(earned(w), c, "paid plus withheld is the claim");
        assertEq(s.heldOf(w), c / 2, "the withheld half waits");
        assertEq(s.heldOn(w, route), c / 2, "for the claim's route");
        assertEq(s.heldBuffer(), c / 2);
        assertEq(_filled(w), 0, "nothing reached the bond");
        assertEq(usdc.balanceOf(address(s)), _usdcOwed(w), "USDC in is USDC out plus what Settlement holds");
    }

    function test_aPoolTooThinForTheSwapHoldsTheWithheldHalf() public {
        // Ten USDC of depth: buying 2.75 would move the price far past MAX_IMPACT_BPS, a sandwich's opening.
        UnbPool thin = _seededPool(usd(10 ether), usd(10 ether));
        _deploy(thin);
        (address w, bytes32 fe) = _freshWallet("thin", 0);
        vm.expectEmit(true, true, false, true, address(s));
        emit LeanSettlement.WithholdHeld(w, _freshRoute("thin"), usd(2.75 ether), LeanSettlement.NoSwap.PriceImpact);
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        _assertHeld(w, _freshRoute("thin"), usd(5.5 ether));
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
        vm.expectEmit(true, true, false, true, address(s));
        emit LeanSettlement.WithholdHeld(w, _freshRoute("few-units"), 82, LeanSettlement.NoSwap.PriceImpact);
        _claimOneLine(fe, 0, amount, amount);
        assertEq(thin.reserveUsdc(), 1_000, "the pool was never traded");
        _assertHeld(w, _freshRoute("few-units"), 165);
    }

    function test_aPoolWithNothingToSellHoldsTheWithheldHalf() public {
        UnbPool empty = new UnbPool(usdc, unb);
        _deploy(empty);
        (address w, bytes32 fe) = _freshWallet("empty", 0);
        vm.expectEmit(true, true, false, true, address(s));
        emit LeanSettlement.WithholdHeld(w, _freshRoute("empty"), usd(2.75 ether), LeanSettlement.NoSwap.NoLiquidity);
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        _assertHeld(w, _freshRoute("empty"), usd(5.5 ether));
    }

    function test_aPoolThatBreaksItsQuoteNeverBlocksAClaim() public {
        for (uint8 f; f < 4; ++f) {
            uint256 snap = vm.snapshotState();
            BrokenPool broken = new BrokenPool(pool, BrokenPool.Fault(f));
            unb.faucet(address(broken), 100 ether);
            _deploy(broken);
            (address w, bytes32 fe) = _freshWallet("broken", 0);
            uint256 heldUnb = unb.balanceOf(address(s));
            vm.expectEmit(true, true, false, true, address(s));
            emit LeanSettlement.WithholdHeld(w, _freshRoute("broken"), usd(2.75 ether), LeanSettlement.NoSwap.PoolFailed);
            _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
            _assertHeld(w, _freshRoute("broken"), usd(5.5 ether));
            assertEq(unb.balanceOf(address(s)), heldUnb, "the failed swap unwound whole");
            assertEq(usdc.allowance(address(s), address(broken)), 0, "and left the pool no allowance");
            vm.revertToState(snap);
        }
    }

    function test_aClaimSentTooLittleGasForItsSwapNeverSkipsTheWithholding() public {
        // Whoever submits a claim picks its gas. Starving the swap must never pay the claim in full: at every gas
        // limit, either the claim fails or exactly half is withheld, swapped into the bond or waiting to be.
        (address w, bytes32 fe) = _freshWallet("starved", 0);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, fe, usd(10 ether), true, _noHolders(), 0);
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
        // From above what the swap is given (POOL_GAS and a 32nd, else `LowGas`) down to almost nothing.
        for (uint256 gas = needed + 1_100_000; gas > 60_000; gas -= 7_000) {
            snap = vm.snapshotState();
            try s.claimBatch{gas: gas}(vs, sigs, one, ps) {
                ++passed;
                assertEq(paid(w), usd(2.75 ether), "a claim that went through paid only the unwithheld half");
                assertTrue(_filled(w) != 0 || s.heldOf(w) == usd(2.75 ether), "and the half reached the bond or waits");
            } catch {}
            vm.revertToState(snap);
        }
        assertGt(passed, 0);
    }

    /// The dodge D9 closes (spec §92): a payee lets its lines pile up and claims them in one batch, so that the withheld
    /// half is too big to swap through a thin launch pool without passing the impact limit. Before, the swap failed and
    /// the batch was paid in full. Now exactly half is withheld all the same, waits as USDC, and the wallet's
    /// `stakeHeld` swaps it into stake on the claim's route, a capped slice of the pool at a time.
    function test_batchingPastTheImpactLimitStillWithholdsExactlyHalf() public {
        UnbPool thin = _seededPool(usd(1_000 ether), 1_000 ether);
        _deploy(thin);
        (address w, bytes32 fe) = _freshWallet("batcher", 0);
        bytes32 route = _freshRoute("batcher");
        // One line of 1 USDC on its own swaps 0.275, about 0.03% of the pool: it is withheld at the claim.
        uint256 snap = vm.snapshotState();
        _lines(fe, 1, usd(1 ether));
        assertGt(_filled(w), 0, "one line at a time swaps at the claim");
        assertEq(s.heldOf(w), 0);
        earned(w); // reads the reverted claim's logs, so they don't count below
        vm.revertToState(snap);
        // Forty lines of 10 USDC in one batch: 220 of contributor share, whose half, 110, is 11% of the pool's USDC.
        _lines(fe, 40, usd(10 ether));
        uint256 c = 40 * usd(5.5 ether);
        _assertHeld(w, route, c);
        assertEq(thin.reserveUsdc(), usd(1_000 ether), "the claim swapped nothing");

        // The next batch: the wallet swaps what waits, a capped slice at a time, each slice inside the impact limit.
        _warpEpochs(1);
        uint256 inSum;
        uint256 outSum;
        for (uint256 i; s.heldOn(w, route) != 0; ++i) {
            // Two windows apart: the pool's steady quote holds Settlement's swaps to 1% under the price's mean over a
            // window (`UnbPool.WINDOW_BLOCKS`), and with nobody trading back the mean catches up only as blocks pass.
            vm.roll(vm.getBlockNumber() + 2 * 900);
            uint256 reserve = thin.reserveUsdc();
            vm.prank(w);
            (uint256 usdcIn, uint256 unbOut) = s.stakeHeld(route);
            assertLe(usdcIn, reserve * 50 / 10_000, "at most 0.5% of the pool's USDC a swap");
            inSum += usdcIn;
            outSum += unbOut;
            assertEq(usdc.balanceOf(address(s)), _usdcOwed(w), "conserved at every step");
            assertLt(i, 100);
        }
        assertEq(inSum, c / 2, "exactly the withheld half was swapped");
        assertEq(s.heldOf(w), 0);
        assertEq(s.heldBuffer(), 0);
        assertEq(paid(w), c - c / 2, "and none of it was ever paid out");
        (uint256 staked,,) = s.stakes().stakeOf(route, w);
        assertEq(staked, outSum, "every unit bought is staked on the claim's route");
        assertEq(_filled(w), outSum, "as the wallet's own UNB");
        assertEq(_bond(w), outSum);
        assertEq(thin.reserveUsdc(), usd(1_000 ether) + c / 2, "the pool took exactly the withheld half");
    }

    /// Withheld USDC waiting for two routes splits over them in proportion to what each route's lines paid, and each
    /// part is staked only on its own route.
    function test_heldUsdcSplitsAcrossTheClaimsRoutesProRata() public {
        _deploy(new UnbPool(usdc, unb));
        bytes32 e2 = _id("second-route");
        bytes32 r2 = keccak256(abi.encodePacked("unbrowse/entry/", "second-route"));
        _list(contributor, e2, DOMAIN, usd(1 ether));
        _claimTwoRoutes(e2);
        uint256 half = usd(22 ether) / 2;
        assertEq(s.heldOf(contributor), half);
        assertEq(s.heldOn(contributor, ROUTE_A), half * usd(16.5 ether) / usd(22 ether), "route A's lines paid three quarters");
        assertEq(s.heldOn(contributor, ROUTE_A) + s.heldOn(contributor, r2), half, "every unit kept for a route");
    }

    /// Only the wallet swaps its own held USDC: anyone else finds nothing of theirs waiting, and a swap that can't be
    /// made reverts and leaves the USDC waiting.
    function test_stakeHeldIsTheWalletsOwnAndWaitsForThePool() public {
        UnbPool empty = new UnbPool(usdc, unb);
        _deploy(empty);
        (address w, bytes32 fe) = _freshWallet("waits", 0);
        bytes32 route = _freshRoute("waits");
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        vm.prank(other);
        vm.expectRevert(LeanSettlement.ZeroAmount.selector);
        s.stakeHeld(route);
        vm.prank(w);
        vm.expectRevert(abi.encodeWithSelector(LeanSettlement.Refused.selector, LeanSettlement.NoSwap.NoLiquidity));
        s.stakeHeld(route);
        assertEq(s.heldOn(w, route), usd(2.75 ether), "the USDC waits whole");
        // Liquidity arrives, and the wallet swaps what waited.
        usdc.faucet(lp, usd(SEED));
        unb.faucet(lp, SEED);
        vm.startPrank(lp);
        usdc.approve(address(empty), type(uint256).max);
        unb.approve(address(empty), type(uint256).max);
        empty.addLiquidity(usd(SEED), SEED, 0, lp);
        vm.stopPrank();
        // Settlement swaps through a pool once its price has a mean over a whole window (`UnbPool.WINDOW_BLOCKS`).
        vm.roll(vm.getBlockNumber() + 2 * 900);
        vm.prank(w);
        (uint256 usdcIn, uint256 unbOut) = s.stakeHeld(route);
        assertEq(usdcIn, usd(2.75 ether));
        assertEq(s.heldOf(w), 0);
        (uint256 staked,,) = s.stakes().stakeOf(route, w);
        assertEq(staked, unbOut);
    }

    /// A fraud proof forfeits withheld USDC still waiting, like a claim still vesting (R6.16): it joins the burn buffer,
    /// and no part of it can be staked or paid afterwards, even once the wallet lists and is withheld from again.
    function test_aFraudProofForfeitsTheHeldUsdc() public {
        UnbPool thin = _seededPool(usd(10 ether), usd(10 ether));
        _deploy(thin);
        (address w, bytes32 fe) = _freshWallet("cheat", 0);
        bytes32 route = _freshRoute("cheat");
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        _assertHeld(w, route, usd(5.5 ether));
        uint256 buffer = s.burnBuffer();
        RouteStakes st = s.stakes();
        uint64 e = s.epoch();
        vm.prank(address(st.court()));
        st.convict(w, route, fe, e, e + 7);
        assertEq(s.heldOf(w), 0, "nothing waits");
        assertEq(s.heldOn(w, route), 0, "on any route");
        assertEq(s.heldBuffer(), 0);
        assertEq(s.vestingOf(w), 0, "the vesting half went too");
        assertEq(s.burnBuffer(), buffer + usd(5.5 ether), "both halves join the burn buffer");
        assertEq(usdc.balanceOf(address(s)), _usdcOwed(w), "conserved");
        vm.prank(w);
        vm.expectRevert(LeanSettlement.ZeroAmount.selector);
        s.stakeHeld(route);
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
        new LeanSettlement(usdc, unb, EPOCH, UNBOND, platform, elsewhere, IIdentityRegistry(address(0)), st, d, address(0));
        UnbPool flipped = new UnbPool(IERC20(address(unb)), IERC20(address(usdc)));
        (st, d) = booksFor(address(this), EPOCH, TestZone.anchors(), ESCROW_WAIT);
        vm.expectRevert(LeanSettlement.WrongPool.selector);
        new LeanSettlement(usdc, unb, EPOCH, UNBOND, platform, flipped, IIdentityRegistry(address(0)), st, d, address(0));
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
        s.poolBuy(usd(1 ether), true);
    }

    // ─────────────────────────────────────────── the burn batch (R4.6)

    /// A claim never swaps to burn: its burn share joins the buffer, and the pool and UNB's supply are untouched.
    function test_aClaimAddsItsBurnShareToTheBufferAndNeverSwapsToBurn() public {
        uint256 supply = unb.totalSupply();
        vm.recordLogs();
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        _claimOneLine(ENTRY_A, 1, usd(10 ether), usd(20 ether));
        assertEq(_swaps(vm.getRecordedLogs()), 2, "one swap per claim, the withheld half's, and the burn waits");
        assertEq(s.burnBuffer(), usd(2 ether), "the 5% burn and the unserved 5% of each line");
        assertEq(unb.totalSupply(), supply);
        assertEq(pool.reserveUsdc(), usd(SEED) + 2 * usd(2.75 ether), "only the withheld halves swapped");
        assertEq(usdc.balanceOf(BURN), 0);
    }

    /// A transaction that pushes the pool's price up first can't have Settlement buy into it: Settlement's quotes are
    /// the pool's steady ones, held to the price as the block began, so the claim's withheld half waits as USDC and a
    /// burn batch is refused; and liquidity added in the same block doesn't raise what a batch may swap. Holding the
    /// pushed price into the next block is what moving the reference costs.
    function test_a_sandwich_in_one_transaction_buys_nothing() public {
        address mev = makeAddr("mev");
        uint256 push = usd(SEED) / 50; // 2% of the USDC reserve: the price of UNB rises about 4%
        usdc.faucet(mev, push);
        vm.startPrank(mev);
        usdc.approve(address(pool), push);
        pool.swapUsdcForUnb(push, 0, mev);
        vm.stopPrank();
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        assertEq(s.heldOn(contributor, ROUTE_A), usd(2.75 ether), "the withheld half waits as USDC");
        (uint256 staked,,) = s.stakes().stakeOf(ROUTE_A, contributor);
        assertEq(staked, 0, "nothing was bought at the pushed price");
        vm.expectRevert(abi.encodeWithSelector(LeanSettlement.Refused.selector, LeanSettlement.NoSwap.NoLiquidity));
        s.burnBatch();
        // Liquidity added now doesn't raise the batch's cap: the reserve is read as the block began.
        (uint256 startUsdc,) = pool.startOfBlock();
        usdc.faucet(lp, usd(SEED));
        unb.faucet(lp, SEED * 2);
        vm.startPrank(lp);
        usdc.approve(address(pool), type(uint256).max);
        unb.approve(address(pool), type(uint256).max);
        pool.addLiquidity(usd(SEED), SEED * 2, 0, lp);
        vm.stopPrank();
        assertGt(pool.reserveUsdc(), startUsdc);
        assertEq(pool.steadyReserveUsdc(), startUsdc, "what a transaction adds isn't counted until the next block");
    }

    /// A price pushed in one block is not the next block's reference (R2-CONTRACTS-1). The steady quote is held to the
    /// price's mean over `WINDOW_BLOCKS`, each block at the price it began at, so a push in block N leaves a claim's swap
    /// in N+1 refused (the withheld half waits) and a burn batch refused. Only after the push is held most of a window
    /// does the mean follow it: what moving the reference costs is holding the price there that long, against every
    /// arbitrage in between.
    function test_settlement_swap_rejects_cross_block_price_manipulation() public {
        address mev = makeAddr("mev");
        uint256 push = usd(SEED) / 50; // the price of UNB up about 4%
        usdc.faucet(mev, push);
        vm.startPrank(mev);
        usdc.approve(address(pool), push);
        pool.swapUsdcForUnb(push, 0, mev);
        vm.stopPrank();
        vm.roll(vm.getBlockNumber() + 1); // the claim lands in the next block, the pushed price its block's start
        assertEq(pool.steadyQuoteUnbOut(usd(1 ether)), 0, "held to the window's mean, not the last block's price");
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        assertEq(s.heldOn(contributor, ROUTE_A), usd(2.75 ether), "the withheld half waits as USDC");
        vm.expectRevert(abi.encodeWithSelector(LeanSettlement.Refused.selector, LeanSettlement.NoSwap.NoLiquidity));
        s.burnBatch();
        // Held for half the window, the push is still refused; held for the whole window, it is the price.
        vm.roll(vm.getBlockNumber() + 450);
        assertEq(pool.steadyQuoteUnbOut(usd(1 ether)), 0, "half a window held moves the mean about half way");
        vm.roll(vm.getBlockNumber() + 2 * 900);
        assertGt(pool.steadyQuoteUnbOut(usd(1 ether)), 0, "held two windows, the pushed price is the mean");
    }

    /// A claim that withholds gives its swap all of POOL_GAS or reverts whole: sent with less, it can't have the swap
    /// starved into a held half, and an estimate (the least gas that succeeds) always leaves the swap room for the
    /// pool's first change in its block, which an estimate made against the block before doesn't see.
    function test_a_claim_starved_of_its_swaps_gas_reverts_whole() public {
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, usd(10 ether), true, _noHolders(), 0);
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(s.epoch(), usd(10 ether), Merkle.root(leaves));
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        bytes[] memory sigs = new bytes[](1);
        bytes32[][] memory ps = new bytes32[][](1);
        (vs[0], sigs[0], ps[0]) = (v, _sign(agentPk, v), Merkle.proof(leaves, 0));
        vm.expectRevert(LeanSettlement.LowGas.selector);
        s.claimBatch{gas: 600_000}(vs, sigs, ls, ps);
        assertEq(s.heldOf(contributor), 0, "nothing was held");
        s.claimBatch(vs, sigs, ls, ps);
        (uint256 staked,,) = s.stakes().stakeOf(ROUTE_A, contributor);
        assertGt(staked, 0, "with its gas, the withheld half is staked");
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
        assertEq(pool.reserveUsdc(), usd(SEED) + usd(2.75 ether) + usd(1 ether), "the withheld half, then the burn");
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
        // Settlement swaps through a pool once its price has a mean over a whole window (`UnbPool.WINDOW_BLOCKS`).
        vm.roll(vm.getBlockNumber() + 2 * 900);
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
            b.ls[i] = LeanSettlement.Line(i, entryId, amount, true, holders, 0);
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
    function _fill(uint256 n, bool batched) internal returns (uint256, uint256) {
        (address w, bytes32 fe) = _freshWallet("batch-vs-lines", 0);
        if (batched) {
            _claimBatch(_batch(n, fe, usd(10 ether), _noHolders()));
        } else {
            for (uint256 i; i < n; ++i) {
                _claimOneLine(fe, i, usd(10 ether), usd(10 ether) * (i + 1));
            }
        }
        return (_filled(w), paid(w));
    }

    function test_aBatchStakesAtLeastAsMuchAsLineByLineClaims() public {
        // Each line withholds its half either way. One swap of the sum buys at least what the separate swaps would.
        uint256 snap = vm.snapshotState();
        (uint256 lineFilled, uint256 linePaid) = _fill(6, false);
        vm.revertToState(snap);
        (uint256 batchFilled, uint256 batchPaid) = _fill(6, true);
        assertEq(batchPaid, linePaid, "the same USDC is withheld");
        assertEq(batchPaid, 6 * usd(2.75 ether), "half of each claim, with no target to stop at");
        assertGe(batchFilled, lineFilled, "and buys at least the same UNB");
    }

    function test_theBurnSendsUnbItCannotBurnToTheBurnAddress() public {
        // A UNB with no burn function: the UNB the burn batch buys is sent out of circulation instead.
        TestUNB plain = new TestUNB(10 * SEED);
        UnbPool p = new UnbPool(usdc, IERC20(address(plain)));
        usdc.faucet(address(this), usd(SEED));
        usdc.approve(address(p), usd(SEED));
        plain.approve(address(p), SEED);
        p.addLiquidity(usd(SEED), SEED, 0, address(this));
        // Settlement swaps through a pool once its price has a mean over a whole window (`UnbPool.WINDOW_BLOCKS`).
        vm.roll(vm.getBlockNumber() + 2 * 900);
        (RouteStakes books, Domains d) = booksFor(address(this), EPOCH, TestZone.anchors(), ESCROW_WAIT);
        s = new LeanSettlement(
            usdc, IERC20(address(plain)), EPOCH, UNBOND, platform, p, IIdentityRegistry(address(0)), books, d, address(0)
        );
        _deposit(payer, usd(100 ether));
        _authorize(payer, agent, usd(100 ether), 0);
        _list(contributor, ENTRY_A, DOMAIN, usd(1 ether));
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        uint256 bought = p.quoteUnbOut(usd(1 ether));
        s.burnBatch();
        assertEq(plain.balanceOf(BURN), bought);
        assertEq(usdc.balanceOf(BURN), 0);
    }

    // The two probes of the Antithesis review, kept as regressions.

    /// A wallet that posted no UNB fills its bond by withholding alone; once it unstakes and the stake cools it
    /// withdraws exactly the UNB its own withheld USDC bought, and every other wallet's UNB is still covered.
    function test_aWalletThatPostedNoUnbUnbondsOnlyTheUnbItsClaimsBought() public {
        (address w, bytes32 fe) = _freshWallet("probe", 0);
        bytes32 r = keccak256(abi.encodePacked("unbrowse/entry/", "probe"));
        for (uint256 i; i < 8; ++i) {
            _claimOneLine(fe, 100 + i, usd(10 ether), usd(10 ether) * (i + 1));
        }
        uint256 filled = _filled(w);
        assertGt(filled, 0, "filled by withholding alone");
        RouteStakes st_ = s.stakes();
        vm.prank(w);
        st_.unstakeFrom(r, filled);
        _warpEpochs(UNBOND);
        vm.startPrank(w);
        s.stakes().release(r);
        s.unbond(filled);
        vm.stopPrank();
        assertEq(unb.balanceOf(w), filled, "it leaves with UNB it bought");
        assertEq(unb.balanceOf(address(s)), _filled(contributor) + _filled(contributor2), "the contract still holds every bond");
    }

    /// Withheld USDC leaves for the pool as it buys the bond's UNB: the contract's USDC is its deposits, escrow,
    /// vesting and burn buffer exactly, before and after the wallet unstakes, withdraws its UNB and its claims.
    function test_withheldUsdcBuysTheBondAndIsNeverStranded() public {
        (address w, bytes32 fe) = _freshWallet("stranded", 0);
        bytes32 r = keccak256(abi.encodePacked("unbrowse/entry/", "stranded"));
        _claimOneLine(fe, 0, usd(10 ether), usd(10 ether));
        assertGt(_filled(w), 0);
        assertEq(usdc.balanceOf(address(s)), _usdcOwed(w), "nothing withheld stays as USDC");
        uint256 own = _filled(w);
        RouteStakes st_ = s.stakes();
        vm.prank(w);
        st_.unstakeFrom(r, own);
        _warpEpochs(UNBOND);
        vm.startPrank(w);
        s.stakes().release(r);
        s.unbond(own);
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
            ls[i] = LeanSettlement.Line(_poolIx++, entryId, amount, true, _noHolders(), 0);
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

    /// Settlement again with no pool named, so nothing is withheld (the claim vests whole) and a contributor's own
    /// stake on its route is only what a test puts there: the route-pool tests isolate the pools' arithmetic this way. Withholding onto routes (R6.8, R6.9) is tested on its own.
    function _withoutWithholding() internal {
        _deploy(IUnbPool(address(0)));
    }

    /// `w` stakes `amount` on `route`: its free UNB first, the rest a top-up it is funded for (R6.24).
    function _stakeOn(address w, bytes32 route, uint256 amount) internal {
        RouteStakes st = s.stakes();
        _fund(w, amount);
        vm.prank(w);
        st.stakeOn(route, amount);
    }

    /// The contributor with `amount` staked on ENTRY_A's route, checked by its entry serving a line, and warm.
    function _checkedStake(uint256 amount) internal {
        _stakeOn(contributor, ROUTE_A, amount);
        _lines(ENTRY_A, 1, usd(1 ether));
        _warpEpochs(1);
    }

    /// A verifier with no entry: UNB to stake, a deposit and an agent key of its own.
    function _verifier(string memory name, uint256 bond) internal returns (address v, uint256 pk) {
        pk = uint256(keccak256(bytes(name)));
        v = makeAddr(name);
        _ownerKeys[v] = pk;
        if (bond != 0) _fund(v, bond);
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
            content, _listedOn[entryId], content, vm.toLowercase(vm.toString(c)), 1, "", keccak256(_terms(price))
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
        ls[0] = LeanSettlement.Line(_checkIx++, entryId, amount, true, _noHolders(), 0);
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
        _withoutWithholding();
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
        _withoutWithholding();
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
        // A verifier with no entry: nothing of its own is withheld onto the route, so its stake is only what it staked.
        (address v, uint256 vpk) = _verifier("unstaker", 5 ether);
        _stakeOn(v, ROUTE_A, 5 ether);
        _check(v, vpk, ENTRY_A, usd(1 ether));
        _warpEpochs(1);
        _lines(ENTRY_A, 1, usd(10 ether));
        (,, uint256 owed) = s.stakes().stakeOf(ROUTE_A, v);
        assertGt(owed, 0);
        RouteStakes st = s.stakes();
        vm.prank(v);
        st.unstakeFrom(ROUTE_A, 5 ether);
        assertEq(_bond(v), 5 ether, "still its bond while it cools");
        assertEq(st.cooling(v), 5 ether);
        (, bool counts,) = st.stakeOf(ROUTE_A, v);
        assertFalse(counts, "it stopped counting at once");
        (,, uint256 still) = st.stakeOf(ROUTE_A, v);
        assertEq(still, owed, "what it earned stays to collect");
        _warpEpochs(UNBOND);
        vm.prank(v);
        st.release(ROUTE_A);
        assertEq(_bond(v), 0, "out of the bond once cooled");
    }

    /// Collecting pays the pool earnings as a claim: it vests over VEST_EPOCHS, and the pool holds it no longer.
    function test_pool_collectingIsAClaimThatVests() public {
        _withoutWithholding();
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

    /// Pool earnings of a wallet that lists are withheld from as any claim, and the half staked back on the route
    /// they were collected from (R6.8, R6.9, R6.26).
    function test_pool_collectingWithholdsAndStakesOnTheCollectedRoute() public {
        (address w, bytes32 fe) = _freshWallet("collector", 0);
        _lines(fe, 1, usd(1 ether)); // its withheld half is stake on its route
        _lines(fe, 1, usd(1 ether)); // this line, served for another identity, is its check
        _warpEpochs(1);
        _lines(fe, 3, usd(1 ether));
        bytes32 r = _routeNamed("collector");
        (uint256 onR,, uint256 owed) = s.stakes().stakeOf(r, w);
        assertGt(owed, 0);
        uint256 vesting = s.vestingOf(w);
        vm.prank(w);
        s.collectPool(r);
        assertGt(_stakedOn("collector", w), onR, "half of it bought UNB, staked on the route collected");
        assertEq(s.vestingOf(w) - vesting, owed - owed / 2, "and the rest vests");
    }

    /// A top-up is UNB the wallet sends with its stakeOn (R6.23): stake needs no bond posted first, and takes only what
    /// its free UNB doesn't cover.
    function test_pool_aTopUpSendsOnlyWhatTheStakeNeeds() public {
        RouteStakes st = s.stakes();
        vm.prank(contributor);
        vm.expectRevert(RouteStakes.ZeroAmount.selector);
        st.stakeOn(ROUTE_A, 0);
        vm.prank(contributor);
        vm.expectRevert(); // nothing let Settlement take its UNB
        st.stakeOn(ROUTE_A, 1 ether);
        _fund(contributor, 3 ether);
        vm.prank(contributor);
        st.stakeOn(ROUTE_A, 3 ether);
        assertEq(unb.balanceOf(contributor), 0, "the whole stake came from the wallet");
        assertEq(_bond(contributor), 3 ether);
    }

    /// Stake, cooling included, can't be withdrawn until it is taken off its routes and has cooled (R6.24, R6.14, R6.31).
    function test_pool_stakeStaysUntilTakenOffAndCooled() public {
        _stakeOn(contributor, ROUTE_A, 12 ether);
        RouteStakes st = s.stakes();
        vm.startPrank(contributor);
        vm.expectRevert(LeanSettlement.AboveFilled.selector);
        s.unbond(1);
        vm.expectRevert(LeanSettlement.StakeAssigned.selector);
        s.leave();
        st.unstakeFrom(ROUTE_A, 12 ether);
        s.leave();
        assertEq(_bond(contributor), 12 ether, "still cooling, still its bond");
        vm.expectRevert(RouteStakes.Left.selector);
        st.stakeOn(ROUTE_A, 1);
        vm.expectRevert(LeanSettlement.AboveFilled.selector);
        s.unbond(1);
        vm.roll(vm.getBlockNumber() + UNBOND * EPOCH);
        st.release(ROUTE_A);
        assertEq(_bond(contributor), 0);
        uint256 bal = unb.balanceOf(contributor);
        s.unbond(12 ether);
        assertEq(unb.balanceOf(contributor) - bal, 12 ether, "all of it, after the wait");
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
        st.line(ROUTE_A, 1, contributor, payer, ENTRY_A, 1);
        vm.expectRevert(RouteStakes.NotSettlement.selector);
        st.collect(ROUTE_A, contributor);
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.forfeit(contributor, 1, address(0), 0);
    }

    function test_pool_settlementRefusesBooksThatNameAnother() public {
        RouteStakes wrong = new RouteStakes(LeanSettlement(makeAddr("someone else")), EPOCH, new SP1MockVerifier(), LEAK_PROGRAM, JUROR_STAKE);
        // Domains for the contract after them, so only the books are wrong.
        Domains d = new Domains(
            LeanSettlement(vm.computeCreateAddress(address(this), vm.getNonce(address(this)) + 1)), TestZone.anchors(), ESCROW_WAIT, EPOCH, DOMAIN_DEPOSIT, WITNESS_FEE, MINORITY_LOSS
        );
        vm.expectRevert(LeanSettlement.WrongStakes.selector);
        new LeanSettlement(usdc, unb, EPOCH, UNBOND, platform, pool, IIdentityRegistry(address(0)), wrong, d, address(0));
        (RouteStakes otherClock, Domains d2) = booksFor(address(this), EPOCH + 1, TestZone.anchors(), ESCROW_WAIT);
        vm.expectRevert(LeanSettlement.WrongStakes.selector);
        new LeanSettlement(usdc, unb, EPOCH, UNBOND, platform, pool, IIdentityRegistry(address(0)), otherClock, d2, address(0));
    }

    /// Settlement takes only the domain proofs made for it, on its clock.
    function test_domains_settlementRefusesDomainsThatNameAnother() public {
        Domains elsewhere = new Domains(LeanSettlement(makeAddr("someone else")), TestZone.anchors(), ESCROW_WAIT, EPOCH, DOMAIN_DEPOSIT, WITNESS_FEE, MINORITY_LOSS);
        (RouteStakes a,) = booksFor(address(this), EPOCH, TestZone.anchors(), ESCROW_WAIT);
        vm.expectRevert(LeanSettlement.WrongStakes.selector);
        new LeanSettlement(usdc, unb, EPOCH, UNBOND, platform, pool, IIdentityRegistry(address(0)), a, elsewhere, address(0));
    }

    // ─────────────────────────────────────────── verifiers (R6.27, R6.29)

    /// A wallet with no entry stakes on another's route, checks it by paying for a line and claiming it itself, and
    /// earns from the route's pool; the builder keeps its 70% and shares the pool with it (§73.1 items 1 to 4).
    function test_check_aWalletWithNoEntryStakesChecksAndEarns() public {
        _withoutWithholding();
        (address v, uint256 vpk) = _verifier("verifier", 6 ether);
        _stakeOn(contributor, ROUTE_A, 2 ether);
        _stakeOn(v, ROUTE_A, 6 ether);
        _lines(ENTRY_A, 1, usd(1 ether)); // the builder's check, by serving
        uint256 cBefore = earned(contributor);
        _check(v, vpk, ENTRY_A, usd(1 ether)); // the verifier's: it paid, and it submitted the claim itself
        assertEq(earned(contributor) - cBefore, usd(0.55 ether), "a check pays the route like any line");
        (uint64 lapse, uint64 last,,) = s.stakes().checkOf(ROUTE_A, v);
        assertEq(last, s.epoch());
        assertEq(lapse, s.epoch(), "its check began counting at this epoch");
        (, uint64 through,,) = s.stakes().seenOf(ROUTE_A, v, ENTRY_A);
        assertEq(through, s.epoch(), "kept for the entry the check went through");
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

    /// A verifier's stake keeps counting after its check, however long it goes without another (spec §91): checking is
    /// not a timer. It stops counting only when it is taken off, and the pool keeps paying it in between.
    function test_check_aVerifierThatStopsCheckingKeepsCounting() public {
        _withoutWithholding();
        (address v, uint256 vpk) = _verifier("checked", 6 ether);
        _stakeOn(v, ROUTE_A, 6 ether);
        _check(v, vpk, ENTRY_A, usd(1 ether));
        _warpEpochs(3);
        _lines(ENTRY_A, 1, usd(10 ether));
        (,, uint256 owed) = s.stakes().stakeOf(ROUTE_A, v);
        assertEq(owed, usd(5.5 ether) - usd(5.5 ether) * 7000 / 10_000, "counted in the third epoch after its check");
        _warpEpochs(1);
        (uint256 counted,,,) = s.stakes().routePool(ROUTE_A);
        assertEq(counted, 6 ether, "still counting four epochs after its check");
        _warpEpochs(100);
        (counted,,,) = s.stakes().routePool(ROUTE_A);
        assertEq(counted, 6 ether, "and a hundred epochs later: it never lapses");
        uint256 before = earned(contributor);
        _lines(ENTRY_A, 1, usd(10 ether));
        assertEq(earned(contributor) - before, usd(5.5 ether) * 7000 / 10_000, "the pool's share still goes to it");
        (,, uint256 still) = s.stakes().stakeOf(ROUTE_A, v);
        assertGt(still, owed, "and the pool keeps paying it");
        // Taken off, it stops at once.
        RouteStakes stv = s.stakes();
        vm.prank(v);
        stv.unstakeFrom(ROUTE_A, 6 ether);
        (counted,,,) = s.stakes().routePool(ROUTE_A);
        assertEq(counted, 0, "taken off: it stops counting");
    }

    /// A check counts only if it pays another identity's entry at least the price its signed listing lists; a
    /// contributor paying its own entry checks nothing, as payer or as server (§73.5 item 2).
    function test_check_onlyAPricedLineToAnotherIdentityCounts() public {
        _withoutWithholding();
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

    /// Keeps `v`'s stake on ROUTE_A counting for `epochs` epochs, checking it every third epoch (R6.27).
    function _keepChecking(address v, uint256 vpk, uint256 epochs) internal {
        for (uint256 i; i < epochs; ++i) {
            if (i % 3 == 0) _check(v, vpk, ENTRY_A, usd(1 ether));
            _warpEpochs(1);
        }
    }

    /// What the court reads as `v`'s juror stake on ROUTE_A: what has counted throughout (R6.34).
    function _held(address v, uint64 epochs) internal view returns (uint256) {
        return s.stakes().heldOn(ROUTE_A, v, epochs);
    }

    /// The juror's test reads own stake that has counted in every epoch of the last `fraud.juror_epochs` (R6.34, spec
    /// §85): none until the run is that old, all of it then, and a lapse starts the clock again.
    function test_juror_ownStakeCountsOnlyOnceItHasCountedThroughout() public {
        (address v, uint256 vpk) = _verifier("juror", 5 ether);
        _stakeOn(v, ROUTE_A, 5 ether);
        uint64 J = s.stakes().court().JUROR_EPOCHS();
        _keepChecking(v, vpk, J);
        assertEq(_held(v, J), 0, "a run one epoch short");
        _keepChecking(v, vpk, 1);
        assertEq(_held(v, J), 5 ether, "counted in every epoch of the last 90");
        // No check for a long while: nothing lapses, so the clock keeps crediting the same stake (spec §91).
        _warpEpochs(5);
        assertEq(_held(v, J), 5 ether, "five epochs without a check change nothing");
        _warpEpochs(200);
        assertEq(_held(v, J), 5 ether, "and two hundred more");
        RouteStakes stj = s.stakes();
        vm.prank(v);
        stj.unstakeFrom(ROUTE_A, 2 ether);
        assertEq(_held(v, J), 3 ether, "taking stake off lowers it at once");
    }

    /// Stake added during a run isn't credited until a run starts after it, and stake taken off lowers the
    /// credit at once: the clock never credits stake that wasn't there throughout (R6.34).
    function test_juror_theClockCreditsOnlyStakeThatWasThereThroughout() public {
        (address v, uint256 vpk) = _verifier("juror2", 5 ether);
        _stakeOn(v, ROUTE_A, 5 ether);
        uint64 J = s.stakes().court().JUROR_EPOCHS();
        _keepChecking(v, vpk, 30);
        _stakeOn(v, ROUTE_A, 7 ether);
        _keepChecking(v, vpk, J);
        assertEq(_held(v, J), 5 ether, "only the stake of the run's start");
        RouteStakes st_ = s.stakes();
        vm.prank(v);
        st_.unstakeFrom(ROUTE_A, 9 ether);
        assertEq(_held(v, J), 3 ether, "taking stake off lowers it at once");
    }

    /// Settlement counts each wallet's live entries on a route as they are listed and end, for the juror's "no entry on
    /// the route" (R6.34).
    function test_juror_entriesOnTheRouteAreExact() public {
        address w = _named("tracked");
        bytes32 id = _id("tracked");
        _list(w, id, DOMAIN, usd(1 ether));
        bytes32 r = s.entryRoute(id);
        assertEq(s.entriesOn(w, r), 1, "its entry on the route");
        vm.prank(w);
        s.delistEntry(id);
        assertEq(s.entriesOn(w, r), 0, "delisted");
        vm.prank(w);
        s.relistEntry(id);
        assertEq(s.entriesOn(w, r), 1);
        vm.prank(w);
        s.leave();
        assertEq(s.entriesOn(w, r), 0, "leaving ends every entry");
    }

    // ─────────────────────────────────────────── no delegation (spec §89)

    function _agentId(address w) internal pure returns (string memory) {
        return vm.toLowercase(vm.toString(w));
    }

    /// UNB enters a bond only as the wallet's own stake (R6.8, spec §89): the route stakes have no entrypoint to
    /// delegate, undelegate, set a commission, withdraw a delegator's exit or read a vault, and hold no UNB.
    function test_noDelegationEntrypointExists() public {
        address st = address(s.stakes());
        bytes[] memory calls = new bytes[](9);
        calls[0] = abi.encodeWithSignature("delegate(address,string,uint256,bytes32[])", contributor, _agentId(contributor), 1, new bytes32[](0));
        calls[1] = abi.encodeWithSignature("undelegate(address,uint256,bytes32[])", contributor, 1, new bytes32[](0));
        calls[2] = abi.encodeWithSignature("setCommission(uint256)", 1000);
        calls[3] = abi.encodeWithSignature("withdrawExit(address)", contributor);
        calls[4] = abi.encodeWithSignature("delegated(address)", contributor);
        calls[5] = abi.encodeWithSignature("vaultOf(address)", contributor);
        calls[6] = abi.encodeWithSignature("positionOf(address,address)", contributor, payer);
        calls[7] = abi.encodeWithSignature("kappaOf(address)", contributor);
        calls[8] = abi.encodeWithSignature("split(bytes32,address)", ROUTE_A, contributor);
        for (uint256 i; i < calls.length; ++i) {
            (bool ok,) = st.call(calls[i]);
            assertFalse(ok, "no such entrypoint");
        }
        _stakeOn(contributor, ROUTE_A, 3 ether);
        assertEq(unb.balanceOf(st), 0, "the route stakes hold no UNB: every bond is held by Settlement as the wallet's own");
    }

    /// Collecting pays the wallet everything its stake earned on the route: there is no delegators' part (R6.26, spec §89).
    function test_collectPool_paysTheWholeEarningsToTheStaker() public {
        (address w, uint256 wpk) = _verifier("own-staked", 4 ether);
        _stakeOn(w, ROUTE_A, 4 ether);
        RouteStakes st = s.stakes();
        _check(w, wpk, ENTRY_A, usd(1 ether));
        _warpEpochs(1);
        _lines(ENTRY_A, 1, usd(100 ether));
        (,, uint256 e) = st.stakeOf(ROUTE_A, w);
        assertGt(e, 0);
        vm.prank(w);
        assertEq(s.collectPool(ROUTE_A), e, "the wallet keeps all its stake earned");
    }

    function _usdcOwed(address w) internal view returns (uint256) {
        (uint256 bal,,) = s.account(payer);
        return bal + s.escrow(keccak256(bytes(DOMAIN))) + s.escrow(keccak256(bytes(DOMAIN_B))) + paid(w)
            + paid(contributor) + paid(contributor2) + paid(holder1) + paid(holder2) + s.burnBuffer() + s.heldBuffer();
    }

    // ─────────────────────────────────────────── domains by HTTP witnesses (R4.15)

    address claimant = makeAddr("claimant");
    address siteWallet = makeAddr("site-wallet");
    address liar = makeAddr("liar");
    address challenger = makeAddr("challenger");
    uint256 witnessesMade;
    /// What a witness pledges: all of its own counted stake on ROUTE_A (R4.15 item 2, spec §85 item 6).
    uint256 constant PLEDGE = SOME_STAKE;
    /// What each witness holds for its answer deposits, apart from its bond.
    uint256 constant WITNESS_UNB = 10 * (PLEDGE * 1_000 / 10_000);
    /// Each witness's USDC once it was made, so a test reads the fees it was paid since.
    mapping(address => uint256) internal _usdcAt;

    /// The request deposit, in USDC (`domain.deposit`, OPEN: the tests' fixture).
    function _deposit_() internal pure returns (uint256) {
        return DOMAIN_DEPOSIT;
    }

    /// Each revealing witness's fee, in USDC (`domain.witness_fee`, OPEN: the tests' fixture).
    function _fee() internal pure returns (uint256) {
        return WITNESS_FEE;
    }

    /// A witness's answer deposit at the tests' pledge: `domain.stake`, 10% of it.
    function _stake() internal pure returns (uint256) {
        return PLEDGE * 1_000 / 10_000;
    }

    /// The USDC fees `w` was paid as a witness since it was made.
    function _feesOf(address w) internal view returns (uint256) {
        return usdc.balanceOf(w) - _usdcAt[w];
    }

    function _routesA() internal pure returns (bytes32[] memory rs) {
        rs = new bytes32[](1);
        rs[0] = ROUTE_W;
    }

    /// The route the witnesses stake on and check: the contributor's entry under a domain of its own, so their checks
    /// add nothing to the escrow of the domains the tests prove.
    bytes32 constant ROUTE_W = keccak256("unbrowse/entry/witness-route");
    bytes32 internal _entryW;

    /// `n` new witnesses, each pledging `pledge`: verifiers that staked it on ROUTE_W and checked it with a paid line
    /// (R6.27), so their own stake counts from the next epoch, then enlisted with all of it. One epoch passes.
    function _enlistWith(uint256 n, uint256 pledge) internal returns (address[] memory ws) {
        if (_entryW == 0) {
            _entryW = _id("witness-route");
            _list(contributor, _entryW, "w.example", usd(1 ether));
        }
        ws = new address[](n);
        uint256[] memory pks = new uint256[](n);
        for (uint256 i; i < n; ++i) {
            string memory name = string.concat("witness-", vm.toString(witnessesMade++));
            (ws[i], pks[i]) = _verifier(name, 0);
            _stakeOn(ws[i], ROUTE_W, pledge);
            _check(ws[i], pks[i], _entryW, usd(1 ether));
        }
        _warpEpochs(1);
        for (uint256 i; i < n; ++i) {
            address w = ws[i];
            // UNB of its own for its answer deposits, apart from the bond.
            _payUnb(w, 10 * (pledge * 1_000 / 10_000));
            vm.prank(w);
            dm.enlist(pledge, _routesA());
            _usdcAt[w] = usdc.balanceOf(w);
        }
    }

    function _enlist(uint256 n) internal returns (address[] memory) {
        return _enlistWith(n, PLEDGE);
    }

    function _payUnb(address who, uint256 amount) internal {
        unb.faucet(who, amount);
        vm.prank(who);
        unb.approve(address(dm), type(uint256).max);
    }

    function _payUsdc(address who, uint256 amount) internal {
        usdc.faucet(who, amount);
        vm.prank(who);
        usdc.approve(address(dm), type(uint256).max);
    }

    /// A challenger's re-check of `domain`: its UNB deposit, `domain.recheck` times the largest answer deposit still
    /// held, and its witnesses' fees in USDC.
    function _recheck(string memory domain) internal returns (uint256 rc) {
        _payUnb(challenger, _stake());
        _payUsdc(challenger, 5 * _fee());
        vm.prank(challenger);
        rc = dm.recheck(domain);
    }

    function _request(string memory domain, address wallet, address by) internal returns (uint256 id) {
        _payUsdc(by, _deposit_());
        vm.prank(by);
        id = dm.requestDomain(domain, wallet);
    }

    function _seedBlock(uint256 id) internal view returns (uint64 b) {
        (,,,,, b,,,,,,,,) = dm.roundOf(id);
    }

    function _witnessesOf(uint256 id) internal view returns (address[5] memory ws) {
        (,,,,,,,, ws,,,,,) = dm.roundOf(id);
    }

    /// Mines the round's seed block with `hash` and draws, calling `draw` until the round has its witnesses or ends.
    function _draw(uint256 id, bytes32 hash) internal {
        uint64 b = _seedBlock(id);
        vm.roll(b + 1);
        vm.setBlockhash(b, hash);
        _drawAll(id);
    }

    /// Calls `draw` until the round is drawn or ends: each call makes at most `MAX_PROBES` probes. Returns the calls.
    function _drawAll(uint256 id) internal returns (uint256 calls) {
        for (; calls <= dm.MAX_DRAW_PROBES() / dm.MAX_PROBES(); ++calls) {
            (,,,, Domains.State st,,,,,,,,,) = dm.roundOf(id);
            if (st != Domains.State.Waiting) return calls;
            dm.draw(id);
        }
        revert("the draw never ended");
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
            dm.commit(id, c, _routesA());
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
        vm.warp(TestZone.INCEPTION - 1 days - EPOCH);
        _enlist(5); // their stake counts from an epoch on
        _bind(domain, wallet);
        vm.warp(t);
    }

    function _bind(string memory domain, address wallet) internal returns (uint256 id, address[5] memory ws) {
        if (dm.ticketCount() < 5) _enlist(5);
        id = _request(domain, wallet, claimant);
        _draw(id, keccak256(abi.encode("seed", id)));
        ws = _witnessesOf(id);
        _answer(id, _naming(wallet, 5), 31);
    }

    function test_http_threeHonestWitnessesOfFiveBindTheDomain() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        assertEq(usdc.balanceOf(claimant), 0, "the deposit is taken, in USDC");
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
        // The four that answered are paid; the one that didn't commit is paid nothing, posted nothing and leaves the list.
        for (uint256 i; i < 3; ++i) {
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB - _stake(), "named it: its deposit stays until seasoning");
            assertEq(dm.locked(ws[i]), _stake());
            assertEq(_feesOf(ws[i]), _fee(), "its fee, in USDC");
        }
        assertEq(unb.balanceOf(ws[3]), WITNESS_UNB - _loss(), "found none, against three: the rest of its deposit back at once");
        assertEq(_feesOf(ws[3]), _fee());
        assertEq(dm.locked(ws[3]), 0);
        assertEq(unb.balanceOf(ws[4]), WITNESS_UNB);
        (,,,, bool on) = dm.witnessOf(ws[4]);
        assertFalse(on, "drawn and never committed: off the list");
        assertEq(_feesOf(ws[4]), 0, "no answer, no fee");
        assertEq(dm.locked(ws[4]), 0);
        assertEq(unb.balanceOf(address(dm)), 3 * _stake(), "Domains holds the deposits still at stake, and nothing else");
        assertEq(usdc.balanceOf(address(dm)), 0);
        assertEq(usdc.balanceOf(claimant), _deposit_() - 4 * _fee(), "the deposit comes back less the fees");
        assertEq(dm.openOf(keccak256(bytes(DOMAIN))), 0);
    }

    function test_http_twoOfFiveDoNotBind() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("two of five"));
        address[5] memory ws = _witnessesOf(id);
        uint256 buffer = s.burnBuffer();
        _answer(id, _naming(siteWallet, 2), 31);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, address(0), "two of five bind nothing");
        assertEq(usdc.balanceOf(claimant), 0, "three answered against it: the deposit is lost");
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Done));
        for (uint256 i; i < 5; ++i) {
            // The two that named it are on the losing side of three no-file answers (spec §87).
            assertEq(unb.balanceOf(ws[i]), i < 2 ? WITNESS_UNB - _loss() : WITNESS_UNB, "every deposit returned, less a loss");
            assertEq(_feesOf(ws[i]), _fee(), "and every answer paid");
            assertEq(dm.locked(ws[i]), 0);
        }
        assertEq(s.burnBuffer() - buffer, _deposit_() - 5 * _fee(), "the rest of the deposit burns: the burn buffer (R4.6)");
        assertEq(usdc.balanceOf(address(dm)), 0);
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
        uint256 rc = _recheck(DOMAIN);
        (,,, uint256 unbIn) = dm.depositsOf(rc);
        assertEq(unbIn, _stake(), "the re-check deposits domain.recheck times the largest answer deposit held");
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
            assertEq(unb.balanceOf(first[i]), WITNESS_UNB - _stake(), "each first witness lost its answer deposit");
            assertEq(dm.locked(first[i]), 0);
        }
        assertEq(unb.balanceOf(address(dm)), 0);
        assertEq(usdc.balanceOf(address(dm)), 0);
        uint256 taken = 5 * _stake();
        assertEq(unb.balanceOf(challenger), _stake() + taken / 4, "the challenger's deposit back and a quarter");
        assertEq(usdc.balanceOf(challenger), 0, "its USDC paid the re-check's five fees");
        assertEq(unb.balanceOf(second[0]), WITNESS_UNB - _loss(), "the re-check's one namer of the liar is the minority");
        assertEq(
            supply - unb.totalSupply(), taken - taken / 4 + _loss(), "the rest of the stake burns (R6.16), and its loss"
        );
        // Nothing is left to free: the stake is gone.
        vm.expectRevert(Domains.Closed.selector);
        dm.release(id);
    }

    function test_http_aRecheckThatAgreesPaysTheChallengersDepositToTheWitnesses() public {
        (, address[5] memory first) = _bind(DOMAIN, siteWallet);
        _enlist(5);
        uint256 deposit = _stake();
        uint256 rc = _recheck(DOMAIN);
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
        assertEq(usdc.balanceOf(challenger), 0, "its USDC paid the re-check's witnesses");
        uint256 each = deposit / 5;
        for (uint256 i; i < 5; ++i) {
            // The fifth found no file against four that named the wallet: it loses its minority share (spec §87).
            assertEq(unb.balanceOf(second[i]), i < 4 ? WITNESS_UNB : WITNESS_UNB - _loss());
            assertEq(_feesOf(second[i]), _fee());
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
        _payUsdc(claimant, _deposit_());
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
        assertEq(usdc.balanceOf(claimant), _deposit_() - 5 * _fee(), "and its deposit comes back, less the fees");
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
        uint256 rc = _recheck(DOMAIN);
        _draw(rc, keccak256("overturn policy"));
        _answer(rc, _naming(liar, 0), 31);
        (uint256 floor,, bool delisted,) = dm.policyOf(DOMAIN);
        assertEq(floor, 0);
        assertFalse(delisted, "an overturned owner's delisting goes with it");
    }

    /// External security review round 3, 2026-11-04 (witness draws can starve). Most of the list's weight is dead: a
    /// large pledger has set its allowance to zero, so it can post no answer deposit. One call of `draw` finds too few
    /// witnesses, and the round waits for the next call rather than end; within `MAX_DRAW_PROBES` it is drawn, and
    /// never with the dead pledger.
    function test_http_aDrawGoesOnPastDeadWeightUntilItHasItsWitnesses() public {
        address[] memory whale = _enlistWith(1, 2_000 ether);
        address[] memory honest = _enlistWith(6, 10 ether);
        vm.prank(whale[0]);
        unb.approve(address(dm), 0);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        uint64 b = _seedBlock(id);
        vm.roll(b + 1);
        vm.setBlockhash(b, keccak256("dead weight"));
        uint256 calls = _drawAll(id);
        assertGt(calls, 1, "one call's probes weren't enough");
        address[5] memory drawn = _witnessesOf(id);
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Drawn), "drawn, not given up");
        for (uint256 i; i < 5; ++i) {
            assertTrue(drawn[i] != whale[0], "never the pledger that can't post");
            bool known;
            for (uint256 j; j < honest.length; ++j) known = known || drawn[i] == honest[j];
            assertTrue(known);
        }
    }

    /// Argus N11: a draw that takes several calls reads its seed once, at its first call, and keeps it. Past the block
    /// hash's history the next calls still draw from it: the round is drawn, never ended Expired with its deposit burned
    /// for being slow, and its witnesses are the ones the seed gave.
    function test_http_aDrawThatTakesSeveralCallsKeepsItsSeedPastTheHashHistory() public {
        address[] memory whale = _enlistWith(1, 2_000 ether);
        _enlistWith(6, 10 ether);
        vm.prank(whale[0]);
        unb.approve(address(dm), 0);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        uint64 b = _seedBlock(id);
        vm.roll(b + 1);
        vm.setBlockhash(b, keccak256("dead weight"));
        uint256 snap = vm.snapshotState();
        _drawAll(id);
        address[5] memory prompt = _witnessesOf(id);
        vm.revertToState(snap);
        dm.draw(id);
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Waiting), "one call's probes weren't enough");
        uint256 buffer = s.burnBuffer();
        vm.roll(b + 8192 + 256); // the seed block's hash is gone from both histories
        _drawAll(id);
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Drawn), "drawn, not expired");
        assertEq(s.burnBuffer(), buffer, "nothing burned");
        address[5] memory slow = _witnessesOf(id);
        for (uint256 i; i < 5; ++i) {
            assertEq(slow[i], prompt[i], "the seed's own witnesses");
        }
    }

    /// Argus M24: weight that can never be drawn leaves the draws. A pledger far heavier than the live list leaves it, so
    /// its weight is dead and every draw runs out of probes; anyone may `rebuild` the list from the wallets that can
    /// still be drawn, a few tickets a call, and requests from then on read the new list and are drawn. A request made
    /// while the list is being rebuilt reads the old one, whole; a wallet that enlists meanwhile is in the new one.
    function test_http_deadWeightLeavesTheDrawsWhenTheListIsRebuilt() public {
        address[] memory whale = _enlistWith(1, 1_000_000 ether);
        address[] memory honest = _enlistWith(6, 10 ether);
        vm.prank(whale[0]);
        dm.unenlist();
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("starved"));
        (,,,, Domains.State st,,,,,,,,,) = dm.roundOf(id);
        assertEq(uint256(st), uint256(Domains.State.Done), "starved: too few witnesses in every probe");
        // Rebuilt in two calls; a request between them reads the old list, and a wallet enlisting between them goes
        // into the new one.
        uint256 old = dm.from();
        dm.rebuild(3);
        assertGt(dm.building(), 0, "under way");
        uint256 mid = _request(DOMAIN_B, siteWallet, claimant);
        address[] memory late = _enlistWith(1, 10 ether);
        dm.rebuild(100);
        assertEq(dm.building(), 0, "done");
        assertGt(dm.from(), old, "draws read the new list");
        uint256 last = dm.ticketCount();
        uint256 base;
        (,, base) = dm.tickets(dm.from() - 1);
        assertEq(dm.weight() - base, 70 ether, "the dead pledge is gone: six honest and the late one");
        assertEq(last - dm.from(), 7, "one ticket a wallet");
        (,,,, bool on) = dm.witnessOf(late[0]);
        assertTrue(on);
        // The round asked mid-rebuild reads the old list, whale and all, and starves as before.
        _draw(mid, keccak256("starved again"));
        (,,,, st,,,,,,,,,) = dm.roundOf(mid);
        assertEq(uint256(st), uint256(Domains.State.Done));
        // A request now is drawn, from the live wallets.
        vm.roll(vm.getBlockNumber() + 1);
        uint256 again = _request(DOMAIN, siteWallet, claimant);
        _draw(again, keccak256("starved"));
        assertEq(uint256(_outcome(again)), uint256(Domains.State.Drawn), "drawn");
        address[5] memory ws = _witnessesOf(again);
        for (uint256 i; i < 5; ++i) {
            assertTrue(ws[i] != whale[0]);
            bool known = ws[i] == late[0];
            for (uint256 j; j < honest.length; ++j) known = known || ws[i] == honest[j];
            assertTrue(known, "a live wallet");
        }
    }

    /// A rebuild takes a wallet that is still enlisted but can no longer be drawn (its stake taken off its routes) off
    /// the list, so its node enlists it again once it can be drawn, rather than sit on the list with no ticket in it.
    function test_http_aRebuildTakesOffAnEnlistedWalletThatCantBeDrawn() public {
        address[] memory ws = _enlistWith(6, 10 ether);
        RouteStakes st = s.stakes();
        vm.prank(ws[0]);
        st.unstakeFrom(ROUTE_W, 10 ether);
        dm.rebuild(100);
        (,,,, bool on) = dm.witnessOf(ws[0]);
        assertFalse(on, "taken off");
        (,,,, on) = dm.witnessOf(ws[1]);
        assertTrue(on, "the others stay on");
        assertEq(dm.ticketCount() - dm.from(), 5);
    }

    /// Eligibility is read at the draw, not fixed at the request: what a wallet can change after it sees the seed (its
    /// stake, its allowance, its place on the list) can only take it out. The seats are the first eligible probes in an
    /// order the seed fixes, so a party that drops one of its drawn wallets lets in the next probe's wallet, which is
    /// never more of its own than the seat it gave up: dropping out never raises a party's seats.
    function testFuzz_http_droppingOutAfterTheSeedNeverGainsASeat(bytes32 seed, uint8 drop) public {
        vm.assume(seed != 0);
        address[] memory party = _enlistWith(4, 10 ether);
        _enlistWith(6, 10 ether);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        uint256 snap = vm.snapshotState();
        _draw(id, seed);
        uint256 before = _seatsOf(_witnessesOf(id), party);
        vm.revertToState(snap);
        // After the seed, some of the party's wallets leave the list, and one drops its allowance.
        for (uint256 j; j < party.length; ++j) {
            if (drop & (1 << j) == 0) continue;
            vm.prank(party[j]);
            if (j == 0) unb.approve(address(dm), 0);
            else dm.unenlist();
        }
        _draw(id, seed);
        if (_outcome(id) != Domains.State.Drawn) return; // too few left: the round ends with its deposit back
        assertLe(_seatsOf(_witnessesOf(id), party), before, "never more seats");
    }

    function _seatsOf(address[5] memory ws, address[] memory party) internal pure returns (uint256 n) {
        for (uint256 i; i < 5; ++i) {
            for (uint256 j; j < party.length; ++j) {
                if (ws[i] == party[j]) ++n;
            }
        }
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
        uint256 buffer = s.burnBuffer();
        dm.draw(id2);
        assertEq(uint256(_outcome(id2)), uint256(Domains.State.Done));
        assertEq(usdc.balanceOf(claimant), 0);
        assertEq(s.burnBuffer() - buffer, _deposit_(), "burned");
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
        vm.assume(seed != 0); // a zero hash is a seed block whose hash is gone: the round ends Expired, drawing nobody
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
        _drawAll(id);
        address[5] memory drawn = _witnessesOf(id);
        // Five eligible wallets are left of eight, and a round draws until it has found them: every seed draws, so the
        // check below always runs (external security review round 3, 2026-11-04: it used to return here for the seeds
        // whose one call of 64 probes found fewer than five).
        assertTrue(drawn[4] != address(0), "the round was drawn");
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
        ls[0] = LeanSettlement.Line(0, ENTRY_A, usd(1 ether), true, _noHolders(), 0);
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

    /// Finding 7a and the controller sets: a key that signed for the wallet is the wallet's party, and stays so once the
    /// wallet revokes it or it expires (`controllerOf`): both signed for the join, and undoing it would let one operator
    /// take a seat back by revoking its own key. The key's `linked` flag clears; its seat doesn't come back. A wallet
    /// that signed its own vouchers first is no exception.
    function test_http_aKeyThatSignedForTheWalletStaysItsPartyAfterRevocation() public {
        address[] memory ws = _enlist(5);
        _actAsKeyOf(siteWallet, ws[0], 0);
        assertEq(s.controllerOf(ws[0]), s.controllerOf(siteWallet), "one set, though the witness signed for itself first");
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("one is the wallet's key"));
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Done), "a key that signed for the wallet is never drawn");

        vm.prank(siteWallet);
        s.revokeAgent(ws[0]);
        assertFalse(s.linked(siteWallet, ws[0]), "the grant is gone");
        id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("revoked"));
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Done), "but the key is still the wallet's party");

        // An expiring key: excluded while it lasts, and after.
        _actAsKeyOf(claimant, ws[1], uint64(vm.getBlockNumber() + EPOCH));
        _warpEpochs(2);
        assertFalse(s.linked(claimant, ws[1]));
        assertEq(s.controllerOf(ws[1]), s.controllerOf(claimant), "an expired key is still the claimant's party");
    }

    function test_http_tooFewWitnessesEndsTheRequestWithTheDepositBack() public {
        _enlist(4);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("too few"));
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Done));
        assertEq(usdc.balanceOf(claimant), _deposit_());
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, address(0));
    }

    function test_http_aWitnessThatUnstakedCannotAnswer() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("short"));
        address[5] memory drawn = _witnessesOf(id);
        // Its stake off its route: stake taken off stops counting at once (R6.27), and its answer deposit alone doesn't
        // make it a witness.
        RouteStakes st = s.stakes();
        vm.prank(drawn[0]);
        st.unstakeFrom(ROUTE_W, PLEDGE);
        vm.prank(drawn[0]);
        vm.expectRevert(Domains.NotEligible.selector);
        dm.commit(id, bytes32(uint256(1)), _routesA());
    }

    /// A wallet that hasn't the answer deposit at hand isn't drawn: it couldn't answer.
    function test_http_aWitnessWithoutItsAnswerDepositIsNotDrawn() public {
        address[] memory ws = _enlist(5);
        vm.prank(ws[0]);
        unb.approve(address(dm), 0);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("no deposit"));
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Done), "four can't make five: the request ends");
        assertEq(usdc.balanceOf(claimant), _deposit_());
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
        uint256 rc = _recheck(DOMAIN);
        _draw(rc, keccak256("a late re-check"));
        _answer(rc, _naming(liar, 0), 31);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, address(0), "overturned after the window");
        assertEq(usdc.balanceOf(liar), usd(3 ether), "what was paid stays paid");
        for (uint256 i; i < 5; ++i) {
            assertEq(dm.locked(first[i]), 0);
            assertEq(unb.balanceOf(first[i]), WITNESS_UNB - _stake(), "a late re-check still takes the deposits");
        }
        _accrueOn(_id("after"), DOMAIN);
        assertEq(s.escrow(h), usd(3 ether), "later shares follow the new result: unbound, they accrue");
    }

    function test_http_aBindingThatSeasonsFreesItsDepositsAndMayChangeHandsAfter() public {
        (uint256 id, address[5] memory first) = _bind(DOMAIN, siteWallet);
        _payUsdc(claimant, _deposit_());
        vm.prank(claimant);
        vm.expectRevert(Domains.InWindow.selector);
        dm.requestDomain(DOMAIN, liar);
        _warpEpochs(dm.SEASONING() - 1);
        vm.expectRevert(Domains.TooEarly.selector);
        dm.release(id);
        _warpEpochs(1);
        _payUnb(challenger, _stake());
        _payUsdc(challenger, 5 * _fee());
        vm.prank(challenger);
        vm.expectRevert(Domains.Closed.selector);
        dm.recheck(DOMAIN);
        dm.release(id);
        for (uint256 i; i < 5; ++i) {
            assertEq(dm.locked(first[i]), 0);
            assertEq(unb.balanceOf(first[i]), WITNESS_UNB, "every deposit back once it seasons");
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
        bytes32[] memory rs = _routesA();
        vm.expectRevert(Domains.NotDrawn.selector);
        dm.commit(id, bytes32(0), rs);
        _draw(id, keccak256("rules"));
        address[5] memory ws = _witnessesOf(id);
        vm.prank(claimant);
        vm.expectRevert(Domains.NotAWitness.selector);
        dm.commit(id, bytes32(0), rs);
        vm.startPrank(ws[0]);
        dm.commit(id, dm.commitment(id, ws[0], siteWallet, bytes32("s")), rs);
        vm.expectRevert(Domains.Answered.selector);
        dm.commit(id, bytes32(0), rs);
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

    /// An enlisted witness is a wallet whose own stake counts (R6.27, spec §85 item 6): no stake, stake no check made
    /// count, a pledge above what counts, or routes out of order are refused.
    function test_http_enlistingNeedsOwnCountedStakeToThePledge() public {
        bytes32[] memory rs = _routesA();
        address w = _named("unbonded");
        vm.prank(w);
        vm.expectRevert(Domains.NotEligible.selector);
        dm.enlist(PLEDGE, rs);
        _enlist(1); // lists the witnesses' route
        (address v, uint256 vpk) = _verifier("staked, unchecked", 0);
        _stakeOn(v, ROUTE_W, PLEDGE);
        _warpEpochs(1);
        assertEq(dm.ownCounted(v, rs), 0, "stake no check made count is no witness's");
        vm.prank(v);
        vm.expectRevert(Domains.NotEligible.selector);
        dm.enlist(PLEDGE, rs);
        _check(v, vpk, _entryW, usd(1 ether));
        _warpEpochs(1);
        assertEq(dm.ownCounted(v, rs), PLEDGE);
        vm.startPrank(v);
        vm.expectRevert(Domains.NotEligible.selector);
        dm.enlist(PLEDGE + 1, rs);
        vm.expectRevert(Domains.ZeroAmount.selector);
        dm.enlist(9, rs); // an answer deposit of nothing risks nothing
        bytes32[] memory twice = new bytes32[](2);
        (twice[0], twice[1]) = (ROUTE_W, ROUTE_W);
        vm.expectRevert(Domains.BadRoutes.selector);
        dm.enlist(PLEDGE, twice);
        dm.enlist(PLEDGE, rs);
        vm.stopPrank();
        (uint256 pledge, uint256 capacity,,, bool on) = dm.witnessOf(v);
        assertEq(pledge, PLEDGE);
        assertEq(capacity, PLEDGE);
        assertTrue(on);
        assertEq(dm.ticketCount(), 2);
        assertEq(dm.weight(), 2 * PLEDGE, "the list weighs what is pledged");
    }

    /// A witness's own counted stake is all its stake that counts now (R6.27), not only the stake its run began with
    /// (R6.34's juror clock): stake it adds while its checks keep the route counting, such as its withheld earnings
    /// (R6.9), counts toward its pledge from the next epoch close, without a lapse first (R4.15 item 2, spec §85 item 6).
    function test_http_stakeAddedWhileCountingCountsTowardThePledge() public {
        bytes32[] memory rs = _routesA();
        _enlist(1); // lists the witnesses' route
        (address v, uint256 vpk) = _verifier("topped up", 0);
        _stakeOn(v, ROUTE_W, PLEDGE);
        _check(v, vpk, _entryW, usd(1 ether));
        _warpEpochs(1);
        assertEq(dm.ownCounted(v, rs), PLEDGE);
        _stakeOn(v, ROUTE_W, 2 * PLEDGE);
        assertEq(dm.ownCounted(v, rs), PLEDGE, "stake added this epoch counts from its close");
        _warpEpochs(1);
        _check(v, vpk, _entryW, usd(1 ether)); // the run goes on: no lapse came between
        assertEq(dm.ownCounted(v, rs), 3 * PLEDGE, "the top-up counts once warm");
        assertEq(s.stakes().heldOn(ROUTE_W, v, 1), PLEDGE, "the juror's clock still credits only the run's stake");
        vm.prank(v);
        dm.enlist(3 * PLEDGE, rs);
        (uint256 pledge,,,,) = dm.witnessOf(v);
        assertEq(pledge, 3 * PLEDGE);
    }

    /// The draw is weighed by pledged stake (spec §85 item 6): with no floor, wallets holding dust stake may enlist, yet
    /// they are almost never drawn, so a majority of witnesses costs a majority of the stake pledged, not a count of
    /// wallets. Five witnesses pledging 10 UNB and twenty pledging a hundred-millionth of that: over many seeds every
    /// draw is the five.
    function test_http_aMajorityOfWitnessesCostsAMajorityOfPledgedStake() public {
        address[] memory staked = _enlist(5);
        address[] memory dust = _enlistWith(20, 1e11);
        for (uint256 k; k < 20; ++k) {
            uint256 id = _request(string.concat("d", vm.toString(k), ".example"), siteWallet, claimant);
            _draw(id, keccak256(abi.encode("weighed", k)));
            address[5] memory ws = _witnessesOf(id);
            for (uint256 i; i < 5; ++i) {
                bool isStaked;
                for (uint256 j; j < 5; ++j) {
                    if (ws[i] == staked[j]) isStaked = true;
                }
                assertTrue(isStaked, "a dust wallet is drawn in proportion to its dust");
            }
        }
        assertEq(dust.length, 20);
    }

    /// Each answer deposit is `domain.stake` of the witness's own pledge (R4.15 item 3), so a witness risks in
    /// proportion to its chance of being drawn; a re-check deposits `domain.recheck` times the largest one still held.
    function test_http_anAnswerDepositIsAShareOfTheWitnessesOwnPledge() public {
        address[] memory small = _enlistWith(3, 10 ether);
        address[] memory big = _enlistWith(2, 40 ether);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("shares"));
        address[5] memory ws = _witnessesOf(id);
        _answer(id, _naming(siteWallet, 5), 31);
        (uint128[5] memory pledges, uint256[5] memory answers, uint256 usdcIn,) = dm.depositsOf(id);
        assertEq(usdcIn, _deposit_());
        uint256 largest;
        for (uint256 i; i < 5; ++i) {
            bool isBig = ws[i] == big[0] || ws[i] == big[1];
            assertEq(pledges[i], isBig ? 40 ether : 10 ether);
            assertEq(answers[i], uint256(pledges[i]) / 10, "10% of its own pledge");
            assertEq(dm.locked(ws[i]), answers[i]);
            if (answers[i] > largest) largest = answers[i];
        }
        assertEq(largest, 4 ether);
        assertEq(small.length, 3);
        // A re-check deposits the largest answer deposit still held, in UNB.
        _enlist(5);
        _payUnb(challenger, largest);
        _payUsdc(challenger, 5 * _fee());
        vm.prank(challenger);
        uint256 rc = dm.recheck(DOMAIN);
        (,,, uint256 unbIn) = dm.depositsOf(rc);
        assertEq(unbIn, largest * dm.RECHECK());
        assertEq(unb.balanceOf(challenger), 0);
    }

    /// The draw reads the list as it stood at the request: a wallet that changes its pledge after it, having seen the
    /// seed or not, is passed over for that request, so it can only take itself out; and a pledge counts only up to the
    /// point of its tickets it reaches.
    function test_http_aWitnessThatChangesItsPledgeAfterTheRequestIsNotDrawnForIt() public {
        address[] memory ws = _enlist(6);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        vm.roll(block.number + 1);
        vm.prank(ws[0]);
        dm.enlist(PLEDGE / 2, _routesA());
        _draw(id, keccak256("repledged"));
        address[5] memory drawn = _witnessesOf(id);
        for (uint256 i; i < 5; ++i) {
            assertTrue(drawn[i] != ws[0], "pledged again after the request");
            assertTrue(drawn[i] != address(0));
        }
        // Lowering reuses its ticket: the half it no longer pledges is never drawn, and adds no weight.
        (uint256 pledge, uint256 capacity,,,) = dm.witnessOf(ws[0]);
        assertEq(pledge, PLEDGE / 2);
        assertEq(capacity, PLEDGE);
        assertEq(dm.weight(), 6 * PLEDGE);
    }

    /// Only a wallet on the witness list is drawn (R4.15 item 2): one that took itself off is passed over, so a request
    /// is never answered by a witness that couldn't commit, and the request ends with its deposit back; enlisted again,
    /// five are drawn.
    function test_http_aWitnessThatUnenlistedIsNotDrawn() public {
        address[] memory ws = _enlist(5);
        vm.prank(ws[0]);
        dm.unenlist();
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("off the list"));
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Done), "four left: too few, the request ends");
        assertEq(usdc.balanceOf(claimant), _deposit_(), "with its deposit back");
        assertEq(_witnessesOf(id)[0], address(0));
        // Enlisted again, it is drawn as any other.
        vm.prank(ws[0]);
        dm.enlist(PLEDGE, _routesA());
        uint256 id2 = _request(DOMAIN, siteWallet, claimant);
        _draw(id2, keccak256("on the list"));
        assertEq(uint256(_outcome(id2)), uint256(Domains.State.Drawn), "five drawn");
    }

    /// The deposit and the witness fee are USDC amounts the owner sets at deployment (OPEN): a deployment whose five
    /// fees would exceed the deposit is refused, since the fees come out of it.
    function test_http_theFeesComeOutOfTheDeposit() public {
        LeanSettlement next = LeanSettlement(makeAddr("next"));
        vm.expectRevert(Domains.FeesOverDeposit.selector);
        new Domains(next, TestZone.anchors(), ESCROW_WAIT, EPOCH, 4, 1, MINORITY_LOSS);
        Domains ok = new Domains(next, TestZone.anchors(), ESCROW_WAIT, EPOCH, 5, 1, MINORITY_LOSS);
        assertEq(ok.deposit(), 5);
        assertEq(ok.witnessFee(), 1);
    }

    // ─────────────────────────────────────────── spec §87: a minority that named another wallet loses a share

    /// The share of an answer deposit a minority reveal loses (`domain.minority_loss`).
    function _loss() internal pure returns (uint256) {
        return _stake() * MINORITY_LOSS / 10_000;
    }

    /// A first round binds on three reveals; the one that named another wallet and the one that found no file are on
    /// the other side, and each loses `domain.minority_loss` of its answer deposit, burned, and has the rest back
    /// (spec §87, as the 10 November 2026 fixes have it: every answer is at risk the same way).
    function test_http_aRevealOffTheSettledAnswerBurnsItsMinorityLoss() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("minority"));
        address[5] memory ws = _witnessesOf(id);
        address[5] memory found = _naming(siteWallet, 3);
        found[3] = liar;
        uint256 supply = unb.totalSupply();
        _answer(id, found, 31);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, siteWallet, "three reveals bind");
        assertEq(unb.balanceOf(ws[3]), WITNESS_UNB - _loss(), "named another wallet: loses its minority share");
        assertEq(dm.locked(ws[3]), 0, "and has the rest back now");
        assertEq(unb.balanceOf(ws[4]), WITNESS_UNB - _loss(), "found no file: on the other side too, it loses as much");
        assertEq(supply - unb.totalSupply(), 2 * _loss(), "the losses are burned");
        assertEq(_feesOf(ws[3]), _fee(), "it revealed, so it is paid");
        for (uint256 i; i < 3; ++i) {
            assertEq(dm.locked(ws[i]), _stake(), "the settled answer's deposits stay held until seasoning");
        }
        assertEq(unb.balanceOf(address(dm)), 3 * _stake());
    }

    /// The settled answer is whatever wallet three reveals name, not the wallet asked for: a request whose majority
    /// names another wallet fails, and the reveals that named the wallet asked for are the minority that loses.
    function test_http_namingTheRequestedWalletOffTheSettledAnswerLoses() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("other wallet"));
        address[5] memory ws = _witnessesOf(id);
        address[5] memory found = _naming(liar, 3);
        found[3] = siteWallet;
        found[4] = siteWallet;
        uint256 supply = unb.totalSupply();
        _answer(id, found, 31);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, address(0), "the wallet asked for isn't bound");
        for (uint256 i; i < 3; ++i) {
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB, "named the settled answer: all back");
        }
        assertEq(unb.balanceOf(ws[3]), WITNESS_UNB - _loss());
        assertEq(unb.balanceOf(ws[4]), WITNESS_UNB - _loss());
        assertEq(supply - unb.totalSupply(), 2 * _loss());
        assertEq(unb.balanceOf(address(dm)), 0);
    }

    /// With no wallet named by three reveals but three against the wallet asked for, the request fails: the two that
    /// named it are the losing side and lose their share; the three against it, whatever they found, lose nothing.
    function test_http_threeAnswersAgainstTheWalletMakeItsNamersTheMinority() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("split answers"));
        address[5] memory ws = _witnessesOf(id);
        address[5] memory found = _naming(siteWallet, 2);
        found[2] = liar;
        found[3] = liar;
        uint256 supply = unb.totalSupply();
        _answer(id, found, 31);
        for (uint256 i; i < 2; ++i) {
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB - _loss(), "named the wallet three answered against");
        }
        for (uint256 i = 2; i < 5; ++i) {
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB);
        }
        assertEq(supply - unb.totalSupply(), 2 * _loss());
    }

    /// With answers split two and two and a fifth silent, no side has a majority: nobody who revealed loses anything.
    function test_http_withNoMajorityOnEitherSideNoRevealLoses() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("split answers"));
        address[5] memory ws = _witnessesOf(id);
        address[5] memory found = _naming(siteWallet, 2);
        found[2] = liar;
        found[3] = liar;
        uint256 supply = unb.totalSupply();
        _answer(id, found, 15);
        for (uint256 i; i < 4; ++i) {
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB);
        }
        assertEq(supply, unb.totalSupply(), "nothing burns");
    }

    /// A re-check's witnesses answer under the same rule: the one naming another wallet than the settled one loses its
    /// share; and one that committed and never revealed loses as much: a witness that sees it is losing can't keep its
    /// deposit by keeping quiet.
    function test_http_a_committed_witness_that_never_reveals_loses_as_a_minority_does() public {
        _bind(DOMAIN, siteWallet);
        _enlist(5);
        uint256 rc = _recheck(DOMAIN);
        _draw(rc, keccak256("recheck minority"));
        address[5] memory ws = _witnessesOf(rc);
        address[5] memory found = _naming(siteWallet, 3);
        found[3] = liar;
        for (uint256 i; i < 5; ++i) {
            bytes32 c = dm.commitment(rc, ws[i], found[i], _salt(rc, ws[i]));
            vm.prank(ws[i]);
            dm.commit(rc, c, _routesA());
        }
        // Witness 4 committed, holding its deposit, but never reveals.
        for (uint256 i; i < 4; ++i) {
            vm.prank(ws[i]);
            dm.reveal(rc, found[i], _salt(rc, ws[i]));
        }
        _warpEpochs(2);
        uint256 supply = unb.totalSupply();
        dm.settle(rc);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, siteWallet, "the binding stands");
        assertEq(unb.balanceOf(ws[3]), WITNESS_UNB - _loss(), "named another wallet: loses its share");
        assertEq(unb.balanceOf(ws[4]), WITNESS_UNB - _loss(), "committed and didn't reveal: loses as much");
        assertEq(_feesOf(ws[4]), 0, "and isn't paid");
        for (uint256 i; i < 3; ++i) {
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB);
        }
        assertEq(supply - unb.totalSupply(), 2 * _loss() + (_stake() - _stake() / 5 * 5), "the two losses burn");
    }

    /// In a re-check an answer of no file found carries the same risk as a naming one: when three name the bound
    /// wallet and the binding stands, the two that found no file lose their share; when three find no file and it is
    /// overturned, the two that named it lose theirs (the first witnesses still lose theirs to the overturn, R4.15
    /// item 5).
    function test_http_an_overturning_no_file_answer_carries_the_same_risk() public {
        _bind(DOMAIN, siteWallet);
        _enlist(5);
        uint256 snap = vm.snapshotState();
        uint256 rc = _recheck(DOMAIN);
        _draw(rc, keccak256("no file"));
        address[5] memory ws = _witnessesOf(rc);
        _answer(rc, _naming(siteWallet, 3), 31);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, siteWallet, "three named it: it stands");
        for (uint256 i = 3; i < 5; ++i) {
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB - _loss(), "no file, against the settled side: loses its share");
        }
        vm.revertToState(snap);
        rc = _recheck(DOMAIN);
        _draw(rc, keccak256("no file"));
        ws = _witnessesOf(rc);
        _answer(rc, _naming(siteWallet, 2), 31);
        (w,,) = dm.siteOf(DOMAIN);
        assertEq(w, address(0), "three found no file: overturned");
        for (uint256 i; i < 2; ++i) {
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB - _loss(), "named the overturned wallet: loses its share");
        }
        for (uint256 i = 2; i < 5; ++i) {
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB);
        }
    }

    /// A round whose witnesses stay silent doesn't burn its requester's deposit: two name the wallet, three never
    /// answer, so no majority answered against it. The requester has its deposit back less the two fees; the three
    /// drawn that never committed are taken off the list.
    function test_http_a_round_its_witnesses_leave_silent_refunds_the_requester() public {
        _enlist(5);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("silence"));
        address[5] memory ws = _witnessesOf(id);
        _answer(id, _naming(siteWallet, 5), 3);
        (address w,,) = dm.siteOf(DOMAIN);
        assertEq(w, address(0), "two reveals bind nothing");
        assertEq(usdc.balanceOf(claimant), _deposit_() - 2 * _fee(), "the requester has the rest back");
        for (uint256 i = 2; i < 5; ++i) {
            (,,,, bool on) = dm.witnessOf(ws[i]);
            assertFalse(on, "a drawn witness that never committed is off the list");
        }
        (,,,, bool still) = dm.witnessOf(ws[0]);
        assertTrue(still);
    }

    /// `domain.minority_loss` has no default: zero, or more than the whole deposit, is refused; so are a zero witness
    /// fee and a zero juror stake (R10.11: open values are named by the deployer).
    function test_openValuesAreNamedAtDeployment() public {
        LeanSettlement next = LeanSettlement(makeAddr("next"));
        vm.expectRevert(Domains.ZeroAmount.selector);
        new Domains(next, TestZone.anchors(), ESCROW_WAIT, EPOCH, DOMAIN_DEPOSIT, WITNESS_FEE, 0);
        vm.expectRevert(Domains.BadShare.selector);
        new Domains(next, TestZone.anchors(), ESCROW_WAIT, EPOCH, DOMAIN_DEPOSIT, WITNESS_FEE, 10_001);
        vm.expectRevert(Domains.ZeroAmount.selector);
        new Domains(next, TestZone.anchors(), ESCROW_WAIT, EPOCH, DOMAIN_DEPOSIT, 0, MINORITY_LOSS);
        Domains ok = new Domains(next, TestZone.anchors(), ESCROW_WAIT, EPOCH, DOMAIN_DEPOSIT, WITNESS_FEE, 10_000);
        assertEq(ok.minorityLossBps(), 10_000);
        SP1MockVerifier ver = new SP1MockVerifier();
        vm.expectRevert(FraudCourt.NoJurorStake.selector);
        new RouteStakes(next, EPOCH, ver, LEAK_PROGRAM, 0);
    }

    /// Splitting one wallet's pledge across several wallets gains no draw weight: the list weighs pledged stake, so
    /// four wallets of 10 add what one wallet of 40 adds, and each posts a tenth of its own pledge.
    function test_http_splittingAPledgeGainsNoDrawWeight() public {
        uint256 w0 = dm.weight();
        _enlistWith(1, 40 ether);
        uint256 one = dm.weight() - w0;
        _enlistWith(4, 10 ether);
        uint256 four = dm.weight() - w0 - one;
        assertEq(one, 40 ether);
        assertEq(four, one, "the same stake, split, weighs the same");
        assertEq(dm.answerDeposit(40 ether), 4 * dm.answerDeposit(10 ether), "and risks the same");
        assertEq(dm.answerDeposit(10 ether), 1 ether, "an answer deposit is 10% of the pledge");
    }

    /// Only Domains adds to the burn buffer through `burnFromDomains`.
    function test_http_onlyDomainsBurnsADeposit() public {
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.burnFromDomains(1);
    }

    function test_http_onlyDomainsTakesAWitnessStakeAndPaysEscrow() public {
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.payEscrow(keccak256(bytes(DOMAIN)), submitter, 1);
        vm.prank(submitter);
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.forfeit(contributor, 1, address(0), 0);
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

    /// D-2: a witness that leaves and comes back, or lowers its pledge and raises it again, takes its old tickets, so
    /// cycling enlist and unenlist adds no dead weight and the draw still finds five witnesses.
    function test_enlistCyclingReusesTheTickets() public {
        _enlist(6);
        uint256 size = dm.ticketCount();
        uint256 total = dm.weight();
        (address w,,) = dm.tickets(0);
        bytes32[] memory rs = _routesA();
        vm.startPrank(w);
        for (uint256 i; i < 50; ++i) {
            dm.unenlist();
            dm.enlist(i % 2 == 0 ? PLEDGE / 2 : PLEDGE, rs);
        }
        dm.enlist(PLEDGE, rs);
        vm.stopPrank();
        assertEq(dm.ticketCount(), size, "no ticket added");
        assertEq(dm.weight(), total, "no weight added");
        vm.roll(block.number + 1); // its last enlisting is before the request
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
