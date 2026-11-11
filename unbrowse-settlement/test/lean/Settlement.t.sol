// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Vm} from "forge-std/Test.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {LeanStack, DOMAIN_DEPOSIT, WITNESS_FEE, MINORITY_LOSS} from "../utils/LeanStack.sol";
import {Domains} from "../../src/lean/Domains.sol";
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
import {FailureCap} from "../../src/lean/FailureCap.sol";
import {RealDnssec} from "./fixtures/RealDnssec.sol";
import {CoinFetch} from "../../src/coins/CoinFetch.sol";
import {CoinStakes} from "../../src/coins/CoinStakes.sol";
import {CoinBounties} from "../../src/coins/CoinBounties.sol";
import {ICoinFetch, ICoinStakes, ICoinBounties} from "../../src/coins/ICoins.sol";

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

    function meanQuoteUnbOut(uint256 usdcIn) external view returns (uint256) {
        return honest.meanQuoteUnbOut(usdcIn);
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

contract LeanSettlementTest is LeanStack {
    uint64 constant EPOCH = 1 days;
    // Amounts below are written in whole USDC with 18 decimals and scaled to the test USDC's own by `usd`; UNB amounts
    // are 18 decimals as they stand. `LeanSettlementSixDecimalTest` runs every test again on a 6-decimal USDC, the
    // decimals of Arc's own.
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
    address constant BURN = 0x000000000000000000000000000000000000dEaD;

    uint256 agentPk = 0xA11CE;
    uint256 otherPk = 0xB0B;
    address agent;
    address other;

    /// Entries credited from signed listings shown to `Listings`, as every entry is: each is its content's id
    /// (`Listings.entryIdOf`), and its listing names the site whose escrow takes its lines' site share.
    bytes32 constant ENTRY_A = keccak256("unbrowse/content/entry-a");
    bytes32 constant ENTRY_B = keccak256("unbrowse/content/entry-b");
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

    /// The whole set on `p` (`LeanStack`: Domains, the coin contracts and Settlement), set up as the tests expect: the
    /// payer's deposit and agent, and two contributors' entries. No coin is launched, so each line's route share is
    /// owed to its entry's contributor (`coin.split`).
    function _deploy(IUnbPool p) internal {
        (s, dm) = _deployLean(usdc, unb, p, EPOCH, TestZone.anchors(), ESCROW_WAIT, IIdentityRegistry(address(0)));
        dnssec = FixedDNSSEC(s.dnssec());
        agent = vm.addr(agentPk);
        other = vm.addr(otherPk);
        e0 = s.epoch();
        _contentOf[ENTRY_A] = "entry-a";
        _contentOf[ENTRY_B] = "entry-b";

        _deposit(payer, usd(1_000 ether));
        _list(contributor, ENTRY_A, DOMAIN, usd(1 ether));
        _list(contributor2, ENTRY_B, DOMAIN_B, usd(1 ether));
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

    /// The owner key of a wallet made by name.
    function _ownerPk(address w) internal view returns (uint256) {
        if (w == contributor) return uint256(keccak256("contributor"));
        if (w == contributor2) return uint256(keccak256("contributor2"));
        return _ownerKeys[w];
    }

    mapping(address => uint256) internal _ownerKeys;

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

    /// Lists the content of entry `id` for `who`, as every entry is listed: `who` signs a listing of it for `domain`, a
    /// root holding it is posted, and the listing is shown (`Listings.show`), which credits it. Sets `who`'s fee too.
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

    /// @notice What claims credited `a`: the route shares the fetch owes it (`CoinFetch.owedOf`). With no coin launched
    ///         for an entry, each line's route share, 65% of its price, is owed to its credited contributor
    ///         (`coin.split`); the servers a line names take no share (`decide.one-part-to-stake`).
    function earned(address a) internal view returns (uint256) {
        return coinFetch.owedOf(a);
    }

    function _expectClaimRevert(Signed memory x, uint256 i, bytes4 err) internal {
        bytes32[] memory proof = Merkle.proof(x.leaves, i);
        vm.expectRevert(err);
        _claimLine(x.v, x.sig, x.lines[i], proof);
    }

    /// The USDC Settlement owes: the payer's deposit, both test domains' escrow, the burn buffer, and route shares
    /// waiting to be sent on. A claim's route share leaves for the fetch, so none of it stays here.
    function _usdcOwed() internal view returns (uint256) {
        (uint256 bal,,) = s.account(payer);
        return bal + s.escrow(keccak256(bytes(DOMAIN))) + s.escrow(keccak256(bytes(DOMAIN_B))) + s.burnBuffer()
            + s.heldRoute();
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
        assertEq(earned(contributor), usd(6.5 ether)); // 65%, the route's share
        assertEq(s.escrow(keccak256(bytes(DOMAIN))), usd(3 ether)); // 30%
        assertEq(earned(holder1) + earned(holder2), 0, "the servers it names take no share");
        assertEq(_burnedUsdc(), usd(0.5 ether)); // 5% waits to be bought and burned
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
        assertEq(earned(contributor), usd(6.5 ether));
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
    /// stays within `FAIL_VALUE_BPS` (5%) of the paid lines': forty units pay for no 10-USDC failure, so the sixth is
    /// charged. A payer padding through a wallet the chain can't link loses at least the 5% burn of what it pays, which
    /// is all the cap then lets it fail free.
    function test_freeFailure_paidUseCountsByWhatItPaid() public {
        assertEq(s.failures().FAIL_VALUE_BPS(), 500);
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

    /// The value cap is what a self-dealer can never get back (owner, `decide.fail-value-five`). A payer paying its own
    /// route through a wallet the chain can't link, on a site it owns, gets the route's 65% and the site's 30% back and
    /// loses only the 5% burn; past the floor every payer has, its free failed value is at most 5 per 100 of its counted
    /// paid value: exactly what it burned. Here 100 USDC of paid use burns 5 USDC, and past the floor's five free
    /// failures exactly 5 USDC more of failures go free; the next is charged. (At 10% it would fail 10 free for 5 burned.)
    function test_freeFailure_aSelfDealerFailsFreeNoMoreThanItBurns() public {
        assertEq(s.failures().FAIL_VALUE_BPS(), 500);
        address w = _named("the payer's unlinked wallet");
        bytes32 own = _id("an entry of the payer's own, through another wallet");
        _list(w, own, DOMAIN, usd(1 ether));
        uint256 burned = s.burnBuffer();
        Signed memory pay = _streamOn(own, agentPk, e0, 100, 100, usd(1 ether));
        _claimRange(pay, 0, 100);
        burned = s.burnBuffer() - burned;
        assertEq(burned, usd(5 ether), "100 USDC of counted paid use burns 5");
        assertEq(coinFetch.owedOf(w), usd(65 ether), "the route's 65 comes back to the payer's own wallet");
        _warpEpochs(2);
        (uint256 lines,,) = _failCounts(e0 + 2);
        assertEq(lines, 100, "counted: the chain can't link the wallet");
        Signed memory x = _streamOn(ENTRY_A, agentPk, e0 + 2, 12, 0, usd(1 ether));
        assertEq(_chargeable(x.v), 0, "the count alone would let 25 fail free");
        for (uint256 i; i < 10; ++i) {
            _expectFree(x, i); // the floor's five, then five of one USDC: 5 per 100 of the paid value, what it burned
        }
        uint256 before = s.claimedOf(payer, agent, e0 + 2);
        _claim(x, 10);
        assertEq(s.claimedOf(payer, agent, e0 + 2) - before, usd(1 ether), "the sixth USDC past the floor is charged");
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

    /// A failed line past the cap pays the route like a passed one, but is never a check (`coin.check`): the line is
    /// noted as failed, so neither its payer nor the server it names is checked on the entry.
    function test_freeFailure_aChargedFailureIsNeverACheck() public {
        Signed memory x = _stream(agentPk, e0, 6, 0); // six failures: one charged
        _claim(x, 5);
        assertFalse(coinStakes.checked(ENTRY_A, payer), "paying for a failed line checks nothing");
        assertFalse(coinStakes.checked(ENTRY_A, holder1), "nor does serving it");
        assertEq(earned(contributor), usd(6.5 ether), "and the route is paid its whole share");
    }

    /// A listing names the site its route calls: one naming no site is refused (`skills.none`), so no entry is ever
    /// listed without a site whose escrow takes the site share.
    function test_listing_aListingNamingNoSiteIsRefused() public {
        bytes32 id = _id("skill-body");
        vm.expectRevert(Listings.NoSite.selector);
        this.showFor(contributor, id, "");
        (address c,,,) = s.entry(id);
        assertEq(c, address(0), "nothing credited");
    }

    /// For `expectRevert` around a whole showing.
    function showFor(address who, bytes32 id, string memory domain) external {
        _show(who, id, domain);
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

    /// A line naming two servers splits 65 / 30 / 5 (R4.1, R4.2): the route's share leaves for the fetch, owed to the
    /// contributor while the entry has no coin; the site's waits in its escrow; the rest waits in the burn buffer. The
    /// servers it names take nothing (`decide.one-part-to-stake`), and nothing is swapped at the claim.
    function test_claim_fullSplit_withHolders() public {
        Signed memory x = _signed();
        uint256 supply = unb.totalSupply();
        vm.expectEmit(true, true, true, true, address(s));
        emit LeanSettlement.Claimed(payer, agent, ENTRY_A, usd(10 ether), 0, true);
        vm.expectEmit(false, false, false, true, address(s));
        emit LeanSettlement.BurnBuffered(usd(0.5 ether), usd(0.5 ether));
        _claim(x, 0);

        assertEq(earned(contributor), usd(6.5 ether)); // 65%
        assertEq(usdc.balanceOf(address(coinFetch)), usd(6.5 ether), "the route's share left for the fetch");
        assertEq(s.escrow(keccak256(bytes(DOMAIN))), usd(3 ether)); // 30%
        assertEq(earned(holder1) + earned(holder2), 0, "the servers it names take no share");
        assertEq(usdc.balanceOf(holder1) + usdc.balanceOf(holder2), 0);
        assertEq(_burnedUsdc(), usd(0.5 ether)); // 5% waits in the burn buffer...
        assertEq(usdc.balanceOf(BURN), 0, "...so no USDC is sent to the burn address");
        assertEq(unb.totalSupply(), supply, "and nothing is swapped or burned until the batch");
        assertEq(pool.reserveUsdc(), usd(SEED), "nothing is swapped at the claim");
        assertEq(usdc.balanceOf(submitter), 0);
        (uint256 bal,,) = s.account(payer);
        assertEq(bal, usd(990 ether));
        assertEq(s.claimedOf(payer, agent, e0), usd(10 ether));
        assertEq(usdc.balanceOf(address(s)), _usdcOwed(), "Settlement keeps only what it owes");
    }

    /// A claim batch of 64 lines, each naming one server (the node's usual shape), all storage cold: what one of the
    /// node's claim transactions costs, so its batch bound (40 lines) stays well under a block. Each line is noted with
    /// the coin stakes, and the call's one entry and payer is sent to the fetch once.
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
        vm.cool(address(coinFetch));
        vm.cool(address(coinStakes));
        vm.cool(address(coinBounties));
        vm.cool(address(coins));
        vm.cool(address(s.failures()));
        vm.cool(address(s.listings()));
        vm.cool(address(dm));
        uint256 g = gasleft();
        s.claimBatch(vs, sigs, ls, proofs);
        uint256 used = g - gasleft();
        emit log_named_uint("claimBatch gas, 64 lines, one server each", used);
        assertEq(earned(contributor), n * usd(0.65 ether), "the route is paid every line's share");
        assertEq(earned(holder3), 0, "the server takes no share");
        assertLt(used, 15_000_000);
    }

    /// A line naming no server splits as any line does: 65 / 30 / 5. There is no servers' share to burn.
    function test_claim_noHolders_splitsLikeAnyLine() public {
        Signed memory x = _signed();
        _claim(x, 2);
        assertEq(earned(contributor2), usd(7 ether) * 65 / 100); // 65%
        assertEq(s.escrow(keccak256(bytes(DOMAIN_B))), usd(7 ether) * 30 / 100); // 30%
        assertEq(_burnedUsdc(), usd(7 ether) - usd(7 ether) * 65 / 100 - usd(7 ether) * 30 / 100); // the 5%
        assertEq(_burnedUsdc(), usd(7 ether) * 5 / 100);
    }

    /// One line naming `servers`, of 10 USDC on ENTRY_A, claimed by the test agent.
    function _claimServedBy(address[] memory servers) internal {
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, usd(10 ether), true, servers, 0);
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0, usd(10 ether), Merkle.root(leaves));
        _claimLine(v, _sign(agentPk, v), ls[0], Merkle.proof(leaves, 0));
    }

    /// The servers a line names are the payer's to choose, and the claimer pays for them. A payer that signs a line
    /// naming thousands of servers must not make its own line unclaimable, the contributor and the site never paid and
    /// every later claim of that line out of gas: the work a claim does must be bounded by what its submitter chose
    /// (one line), never by what the payer signed. The leaf hashes the list once and only its first is read.
    function test_claim_aLineNamingThousandsOfServersStillClaimsWithinABlock() public {
        address[] memory hs = new address[](2000);
        for (uint256 i; i < 2000; ++i) {
            hs[i] = address(uint160(0x100000 + i));
        }
        uint256 g = gasleft();
        _claimServedBy(hs);
        uint256 used = g - gasleft();
        emit log_named_uint("claim gas, one line naming 2000 servers", used);
        assertLt(used, 5_000_000, "one line claims well inside a block however many servers it names");
        assertEq(earned(contributor), usd(6.5 ether), "the contributor is paid");
        assertEq(s.escrow(keccak256(bytes(DOMAIN))), usd(3 ether), "and the site");
    }

    function test_claim_roundingDustToBurn() public {
        address[] memory hs = new address[](3);
        hs[0] = holder1;
        hs[1] = holder2;
        hs[2] = holder3;
        uint256 amount = 1001; // site 300, route 650, burn 51: the 5% and the rounding remainder
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        ls[0] = LeanSettlement.Line(0, ENTRY_A, amount, true, hs, 0);
        bytes32[] memory leaves = _tree(ls);
        LeanSettlement.Voucher memory v = _voucher(e0, amount, Merkle.root(leaves));
        _claimLine(v, _sign(agentPk, v), ls[0], Merkle.proof(leaves, 0));
        assertEq(s.escrow(keccak256(bytes(DOMAIN))), 300);
        assertEq(earned(holder1) + earned(holder2) + earned(holder3), 0);
        assertEq(earned(contributor), 650); // exactly 65%, never the dust
        assertEq(_burnedUsdc(), 51); // 5% plus the rounding remainder
        // Conservation: everything taken from the deposit is accounted for.
        (uint256 bal,,) = s.account(payer);
        assertEq(usd(1_000 ether) - bal, amount);
        assertEq(300 + 650 + 51, amount);
    }

    /// The split adds up to the price exactly, and the burn is at least 5% of it and at least one unit of any positive
    /// price (`Unb.call_split_conserves`, `Unb.call_burn_at_least_twentieth`, R4.2), whatever the price.
    function testFuzz_theSplitConserves(uint96 price) public {
        uint256 p = bound(price, 1, usd(100 ether));
        uint256 balBefore = s.spendable(payer);
        _claimOneLine(ENTRY_A, 0, p, p);
        uint256 route = earned(contributor);
        uint256 site = s.escrow(keccak256(bytes(DOMAIN)));
        uint256 burn = _burnedUsdc();
        assertEq(balBefore - s.spendable(payer), p);
        assertEq(route + site + burn, p, "the parts are the price");
        assertEq(route, p * 65 / 100);
        assertEq(site, p * 30 / 100);
        assertGe(burn * 100, p * 5, "the burn is at least 5%");
        assertGe(burn, 1, "and at least one unit");
        assertEq(usdc.balanceOf(address(s)), _usdcOwed(), "and Settlement keeps only what it owes");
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
        assertEq(s.escrow(keccak256(bytes(DOMAIN))), 0);
        assertEq(s.burnBuffer(), 0);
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
        assertEq(earned(contributor), usd(6.5 ether));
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

        assertEq(earned(contributor), usd(6.5 ether));
        assertEq(earned(contributor2), usd(4.55 ether));
        assertEq(earned(holder1), 0);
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
        assertEq(earned(contributor), usd(6.5 ether), "and every other share was paid");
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
        (LeanSettlement onReal,) =
            _deployLean(usdc, unb, pool, EPOCH, RealDnssec.rootAnchors(), ESCROW_WAIT, IIdentityRegistry(address(0)));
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
    /// site at all is refused too (`test_listing_aListingNamingNoSiteIsRefused`).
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

    // ─────────────────────────────────────────── listing (R2.14 to R2.18)

    function test_listing_needsNoBondUpFront() public {
        // Listing posts nothing up front: a wallet with no transaction of its own is credited when its listing is first
        // shown, by anyone (§76 item 2). There is no bond to post (`bond.none`).
        address nobody = _named("nobody");
        bytes32 e = _id("e");
        uint256 unbHeld = unb.balanceOf(address(s));
        _show(nobody, e, DOMAIN);
        (address c,,, bool live) = s.entry(e);
        assertEq(c, nobody);
        assertTrue(live);
        assertEq(unb.balanceOf(address(s)), unbHeld, "nothing posted");
        assertEq(usdc.balanceOf(nobody), 0);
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

    /// Delisting takes the entry out of the live set, and only that: the contributor's other entries stay live.
    function test_delist_takesTheEntryOutOfTheLiveSet() public {
        bytes32 second = _id("second");
        _list(contributor, second, DOMAIN, usd(1 ether));
        vm.expectEmit(true, true, false, true, address(s));
        emit LeanSettlement.EntryDelisted(ENTRY_A, contributor, 0);
        vm.prank(contributor);
        s.delistEntry(ENTRY_A);
        (,,, bool live) = s.entry(ENTRY_A);
        assertFalse(live);
        (,,, live) = s.entry(second);
        assertTrue(live, "its other entry stays");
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
        uint256 heldUsdc = usdc.balanceOf(address(s));
        vm.expectEmit(true, true, false, true, address(s));
        emit LeanSettlement.RootPosted(root, stranger, 42);
        vm.prank(stranger);
        s.postRoot(root);
        assertEq(s.rootBlock(root), 42);
        // Nothing was asked of the poster: no token moved.
        assertEq(unb.balanceOf(address(s)), held);
        assertEq(usdc.balanceOf(address(s)), heldUsdc);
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
        assertEq(address(s.pool()), address(pool));
        assertEq(dnssec.anchors(), TestZone.anchors());
        assertEq(dm.escrowWait(), ESCROW_WAIT);
        assertEq(address(s.domains()), address(dm));
        assertEq(dm.dnssec(), s.dnssec());
        assertEq(address(s.fetch()), address(coinFetch));
        assertEq(address(s.coinStakes()), address(coinStakes));
        assertEq(address(s.coinBounties()), address(coinBounties));
        assertEq(s.epoch(), uint64(block.number / EPOCH));
    }

    /// R1.28: an epoch is counted in blocks, never timestamps. A proposer can skew a block's timestamp; if that moved the
    /// epoch, it would shorten every delay an epoch times without one block passing.
    function test_aClockJumpWithNoNewBlocksNeverMovesTheEpoch() public {
        uint64 before = s.epoch();
        vm.warp(vm.getBlockTimestamp() + 15 * EPOCH);
        assertEq(s.epoch(), before, "Settlement");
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

    /// The other half of R1.28: blocks alone move it, and Settlement and the domain proofs each read their own clock,
    /// so they must turn over at the same block: an epoch read from one and computed in another agree. (The coin
    /// contracts read Settlement's.)
    function test_blocksAloneMoveTheEpochAndEveryClockTurnsAtTheSameBlock() public {
        uint256 next = (uint256(s.epoch()) + 1) * EPOCH;
        uint64 before = s.epoch();
        vm.roll(next - 1);
        assertEq(s.epoch(), before, "the epoch's last block");
        assertEq(dm.epoch(), before, "the domain proofs, on its last block");
        vm.roll(next);
        assertEq(s.epoch(), before + 1, "the next epoch's first block");
        assertEq(dm.epoch(), before + 1, "the domain proofs, on its first block");
    }

    // ─────────────────────────────────────────── the pool (R9.27, R4.6)

    /// A pool is named at construction, for good, and there is always one (R9.27): the burn batch and the fetch swap
    /// through it, so a Settlement naming none is refused.
    function test_aSettlementNamingNoPoolIsRefused() public {
        vm.expectRevert(LeanSettlement.ZeroAddress.selector);
        new LeanSettlement(
            usdc,
            unb,
            EPOCH,
            IUnbPool(address(0)),
            IIdentityRegistry(address(0)),
            dm,
            ICoinFetch(address(coinFetch)),
            ICoinStakes(address(coinStakes)),
            ICoinBounties(address(coinBounties))
        );
    }

    /// A pool that breaks its word never blocks a claim: a claim swaps nothing (its burn share waits for the batch, and
    /// with no coin launched its route share is owed to the contributor), so a pool that pays under its quote, takes
    /// less than it was sold, refuses every swap or burns its gas is never called.
    function test_aPoolThatBreaksItsQuoteNeverBlocksAClaim() public {
        for (uint8 f; f < 4; ++f) {
            uint256 snap = vm.snapshotState();
            BrokenPool broken = new BrokenPool(pool, BrokenPool.Fault(f));
            unb.faucet(address(broken), 100 ether);
            _deploy(broken);
            uint256 heldUnb = unb.balanceOf(address(s));
            _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
            assertEq(earned(contributor), usd(6.5 ether), "the route is paid");
            assertEq(s.escrow(keccak256(bytes(DOMAIN))), usd(3 ether), "and the site");
            assertEq(s.burnBuffer(), usd(0.5 ether), "and the burn waits for its batch");
            assertEq(unb.balanceOf(address(s)), heldUnb, "nothing was swapped");
            assertEq(usdc.allowance(address(s), address(broken)), 0, "and the pool was given no allowance");
            assertEq(usdc.balanceOf(address(s)), _usdcOwed());
            vm.revertToState(snap);
        }
    }

    /// R10.3, R1.10: every address is fixed at construction, and nobody, the deployer included, can name another pool,
    /// bind a domain or act as an admin: there is no such function to call.
    function test_nothingCanBeChangedAfterDeployment() public {
        UnbPool next = _seededPool(usd(SEED), SEED);
        address[3] memory who = [address(this), siteOwner, contributor];
        bytes[4] memory calls = [
            abi.encodeWithSignature("setPool(address)", address(next)),
            abi.encodeWithSignature("bindDomain(string,address)", DOMAIN, siteOwner),
            abi.encodeWithSignature("admin()"),
            abi.encodeWithSignature("setFetch(address)", siteOwner)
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
        assertEq(address(s.fetch()), address(coinFetch));
        // The pool named at construction is the one the burn batch swaps through, for good.
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        uint256 before = pool.reserveUsdc();
        s.burnBatch();
        assertGt(pool.reserveUsdc(), before);
        assertEq(next.reserveUsdc(), usd(SEED), "another pool is never traded");
    }

    function test_aPoolOfAnotherPairIsRefused() public {
        UNB another = new UNB();
        UnbPool elsewhere = new UnbPool(usdc, another);
        vm.expectRevert(LeanSettlement.WrongPool.selector);
        new LeanSettlement(
            usdc,
            unb,
            EPOCH,
            elsewhere,
            IIdentityRegistry(address(0)),
            dm,
            ICoinFetch(address(coinFetch)),
            ICoinStakes(address(coinStakes)),
            ICoinBounties(address(coinBounties))
        );
        UnbPool flipped = new UnbPool(IERC20(address(unb)), IERC20(address(usdc)));
        vm.expectRevert(LeanSettlement.WrongPool.selector);
        new LeanSettlement(
            usdc,
            unb,
            EPOCH,
            flipped,
            IIdentityRegistry(address(0)),
            dm,
            ICoinFetch(address(coinFetch)),
            ICoinStakes(address(coinStakes)),
            ICoinBounties(address(coinBounties))
        );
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
        s.poolBuy(usd(1 ether));
    }

    // ─────────────────────────────────────────── the burn batch (R4.6)

    /// A claim never swaps to burn: its burn share joins the buffer, and the pool and UNB's supply are untouched.
    function test_aClaimAddsItsBurnShareToTheBufferAndNeverSwapsToBurn() public {
        uint256 supply = unb.totalSupply();
        vm.recordLogs();
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        _claimOneLine(ENTRY_A, 1, usd(10 ether), usd(20 ether));
        assertEq(_swaps(vm.getRecordedLogs()), 0, "a claim swaps nothing, and the burn waits");
        assertEq(s.burnBuffer(), usd(1 ether), "the 5% burn of each line");
        assertEq(unb.totalSupply(), supply);
        assertEq(pool.reserveUsdc(), usd(SEED), "the pool is untouched");
        assertEq(usdc.balanceOf(BURN), 0);
    }

    /// A transaction that pushes the pool's price up first can't have Settlement buy into it: Settlement's quotes are
    /// the pool's steady ones, held to the price as the block began, so a burn batch is refused; and liquidity added in
    /// the same block doesn't raise what a batch may swap. Holding the pushed price into the next block is what moving
    /// the reference costs.
    function test_a_sandwich_in_one_transaction_buys_nothing() public {
        address mev = makeAddr("mev");
        uint256 push = usd(SEED) / 50; // 2% of the USDC reserve: the price of UNB rises about 4%
        usdc.faucet(mev, push);
        vm.startPrank(mev);
        usdc.approve(address(pool), push);
        pool.swapUsdcForUnb(push, 0, mev);
        vm.stopPrank();
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        assertEq(s.burnBuffer(), usd(0.5 ether), "the claim's burn share waits in the buffer");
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
    /// price's mean over `WINDOW_BLOCKS`, each block at the price it began at, so a push in block N leaves a burn batch
    /// in N+1 refused. Only after the push is held most of a window does the mean follow it: what moving the reference
    /// costs is holding the price there that long, against every arbitrage in between.
    function test_settlement_swap_rejects_cross_block_price_manipulation() public {
        address mev = makeAddr("mev");
        uint256 push = usd(SEED) / 50; // the price of UNB up about 4%
        usdc.faucet(mev, push);
        vm.startPrank(mev);
        usdc.approve(address(pool), push);
        pool.swapUsdcForUnb(push, 0, mev);
        vm.stopPrank();
        vm.roll(vm.getBlockNumber() + 1); // the batch lands in the next block, the pushed price its block's start
        assertEq(pool.steadyQuoteUnbOut(usd(1 ether)), 0, "held to the window's mean, not the last block's price");
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        vm.expectRevert(abi.encodeWithSelector(LeanSettlement.Refused.selector, LeanSettlement.NoSwap.NoLiquidity));
        s.burnBatch();
        // Held for half the window, the push is still refused; held for the whole window, it is the price.
        vm.roll(vm.getBlockNumber() + 450);
        assertEq(pool.steadyQuoteUnbOut(usd(1 ether)), 0, "half a window held moves the mean about half way");
        vm.roll(vm.getBlockNumber() + 2 * 900);
        assertGt(pool.steadyQuoteUnbOut(usd(1 ether)), 0, "held two windows, the pushed price is the mean");
    }

    function test_burnBatchSwapsTheBufferForUnbAndBurnsIt() public {
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        uint256 bought = pool.quoteUnbOut(usd(0.5 ether));
        uint256 held = unb.balanceOf(address(s));
        uint256 supply = unb.totalSupply();
        uint64 e = s.epoch();
        assertEq(s.nextBurnEpoch(), 0, "no batch yet");
        vm.expectEmit(true, true, false, true, address(s));
        emit LeanSettlement.BurnBatched(e, submitter, usd(0.5 ether), bought, 0, 0);
        vm.prank(submitter);
        (uint256 usdcIn, uint256 burned, uint256 reimbursed) = s.burnBatch();
        assertEq(usdcIn, usd(0.5 ether));
        assertEq(burned, bought);
        assertEq(reimbursed, 0, "no base fee, so no gas to repay");
        assertEq(unb.totalSupply(), supply - bought, "the UNB it bought is destroyed");
        assertEq(unb.balanceOf(address(s)), held, "none of it stays");
        assertEq(pool.reserveUsdc(), usd(SEED) + usd(0.5 ether), "the burn, and nothing else, was swapped");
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
        assertEq(s.burnBuffer(), usd(0.5 ether), "the second epoch's share waits");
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
        _authorize(payer, agent, usd(1_000 ether), 0);
        _claimOneLine(ENTRY_A, 0, usd(200 ether), usd(200 ether)); // 10 USDC to burn against a cap of 5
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

    /// A batch that can't swap moves nothing: a pool with nothing to sell, or a pool that breaks its word. It reverts
    /// with the reason, the buffer waits whole, the caller is paid nothing, and the epoch's batch can still run once
    /// the pool can swap. (A Settlement with no pool can't be made: `test_aSettlementNamingNoPoolIsRefused`.)
    function test_aBurnBatchThatCannotSwapLeavesTheBufferWhole() public {
        IUnbPool[] memory pools = new IUnbPool[](5);
        LeanSettlement.NoSwap[] memory whys = new LeanSettlement.NoSwap[](5);
        UnbPool empty = new UnbPool(usdc, unb);
        (pools[0], whys[0]) = (empty, LeanSettlement.NoSwap.NoLiquidity);
        for (uint8 f; f < 4; ++f) {
            BrokenPool broken = new BrokenPool(pool, BrokenPool.Fault(f));
            unb.faucet(address(broken), 100 ether);
            (pools[1 + f], whys[1 + f]) = (broken, LeanSettlement.NoSwap.PoolFailed);
        }
        vm.fee(1 gwei);
        for (uint256 i; i < pools.length; ++i) {
            _deploy(pools[i]);
            _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
            uint256 heldUsdc = usdc.balanceOf(address(s));
            uint256 supply = unb.totalSupply();
            vm.prank(submitter);
            // A pool that refuses the swap gives its own reason, and one that burns its gas fails for want of gas.
            if (i == 3) vm.expectRevert(bytes("no"));
            else if (i == 4) vm.expectRevert();
            else vm.expectRevert(abi.encodeWithSelector(LeanSettlement.Refused.selector, whys[i]));
            s.burnBatch{gas: 5_000_000}();
            assertEq(s.burnBuffer(), usd(0.5 ether), "the buffer waits whole");
            assertEq(usdc.balanceOf(address(s)), heldUsdc, "no USDC left the contract");
            assertEq(unb.totalSupply(), supply, "and no UNB was bought or burned");
            assertEq(usdc.balanceOf(submitter), 0, "and its caller is paid nothing");
            assertEq(usdc.balanceOf(BURN), 0, "and no USDC goes to the burn address");
            assertEq(usdc.allowance(address(s), address(pools[i])), 0);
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
        assertLt(s.burnBuffer(), usd(0.5 ether), "once the pool can swap, the same epoch's batch runs");
        assertEq(s.nextBurnEpoch(), s.epoch() + 1);
    }

    /// The caller is repaid from the buffer for a fixed BATCH_GAS (450,000) at the base fee, plus the 10% batch margin
    /// (`fees.batch_margin`), whatever gas it sent or spent; and that covers what a batch takes. A claim no longer
    /// swaps, so the batch here meets the pool cold, as a batch sent as its own transaction does.
    function test_burnBatchRepaysItsCallerGasPlusTheMargin() public {
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        uint256 baseFee = 20 gwei;
        vm.fee(baseFee);
        uint256 perUnit = 10 ** (18 - _usdcDecimals());
        vm.prank(submitter);
        uint256 g = gasleft();
        (uint256 usdcIn,, uint256 reimbursed) = s.burnBatch();
        g -= gasleft();
        assertEq(reimbursed, 450_000 * baseFee * 11 / 10 / perUnit, "BATCH_GAS at the base fee, plus 10%");
        assertEq(usdc.balanceOf(submitter), reimbursed, "paid to the caller");
        assertEq(usdcIn + reimbursed + s.burnBuffer(), usd(0.5 ether), "out of the buffer");
        assertLt(g + 21_000, 450_000, "a batch through this pool, with its transaction, takes less than it is repaid for");
    }

    /// A buffer no bigger than the repayment is refused, so nothing is swapped from what the caller is owed.
    function test_aBufferTooSmallToRepayTheBatchWaits() public {
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether)); // half a USDC to burn
        vm.fee(4_000 gwei); // 450,000 gas at this base fee, plus 10%, is 1.98 USDC
        vm.expectRevert(LeanSettlement.ZeroAmount.selector);
        s.burnBatch();
        assertEq(s.burnBuffer(), usd(0.5 ether));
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

    function _linesPaid(Vm.Log[] memory logs) internal view returns (uint256 k) {
        for (uint256 i; i < logs.length; ++i) {
            if (logs[i].emitter == address(coinFetch) && logs[i].topics[0] == ICoinFetch.LinePaid.selector) ++k;
        }
    }

    /// Sixteen lines on one entry, from one payer, naming two servers: the batch makes no swap, its burn share joins
    /// the buffer, and its route shares, summed, go to the fetch in one call for the entry and payer.
    function test_aClaimBatchNeverSwapsToBurn() public {
        Batch memory b = _batch(16, ENTRY_A, usd(1 ether), _holders(holder1, holder2));
        vm.recordLogs();
        _claimBatch(b);
        Vm.Log[] memory logs = vm.getRecordedLogs();
        assertEq(_swaps(logs), 0);
        assertEq(_linesPaid(logs), 1, "one call to the fetch for the entry and payer");
        assertEq(earned(contributor), 16 * usd(0.65 ether), "the route's share sums over the batch");
        assertEq(s.burnBuffer(), 16 * usd(0.05 ether), "and the burn share waits for the batch");
    }

    /// Claims `n` lines of 10 USDC on ENTRY_A one by one, or in one batch; returns what the route was owed and the
    /// burn.
    function _fill(uint256 n, bool batched) internal returns (uint256, uint256) {
        if (batched) {
            _claimBatch(_batch(n, ENTRY_A, usd(10 ether), _noHolders()));
        } else {
            for (uint256 i; i < n; ++i) {
                _claimOneLine(ENTRY_A, i, usd(10 ether), usd(10 ether) * (i + 1));
            }
        }
        return (earned(contributor), s.burnBuffer());
    }

    /// Batching changes nothing a line pays: the route's share and the burn of six lines are the same claimed one by
    /// one or in one call.
    function test_aBatchPaysTheRouteWhatLineByLineClaimsDo() public {
        uint256 snap = vm.snapshotState();
        (uint256 lineRoute, uint256 lineBurn) = _fill(6, false);
        vm.revertToState(snap);
        (uint256 batchRoute, uint256 batchBurn) = _fill(6, true);
        assertEq(batchRoute, lineRoute, "the same route share");
        assertEq(batchRoute, 6 * usd(6.5 ether), "65% of each line");
        assertEq(batchBurn, lineBurn, "and the same burn");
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
        (s, dm) = _deployLean(
            usdc, IERC20(address(plain)), p, EPOCH, TestZone.anchors(), ESCROW_WAIT, IIdentityRegistry(address(0))
        );
        _deposit(payer, usd(100 ether));
        _authorize(payer, agent, usd(100 ether), 0);
        _list(contributor, ENTRY_A, DOMAIN, usd(1 ether));
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        uint256 bought = p.quoteUnbOut(usd(0.5 ether));
        s.burnBatch();
        assertEq(plain.balanceOf(BURN), bought);
        assertEq(usdc.balanceOf(BURN), 0);
    }

    /// Settlement's USDC is its deposits, escrow, burn buffer and route shares waiting to be sent on, exactly: a
    /// claim's route share leaves for the fetch at once, and its contributor takes it from there. Nothing is stranded.
    function test_claimedUsdcIsNeverStranded() public {
        _claimOneLine(ENTRY_A, 0, usd(10 ether), usd(10 ether));
        assertEq(usdc.balanceOf(address(s)), _usdcOwed(), "nothing of the route's share stays here");
        assertEq(s.heldRoute(), 0);
        assertEq(usdc.balanceOf(address(coinFetch)), earned(contributor), "the fetch holds what it owes");
        vm.prank(contributor);
        coinFetch.withdraw();
        assertEq(usdc.balanceOf(contributor), usd(6.5 ether));
        assertEq(usdc.balanceOf(address(coinFetch)), 0);
        assertEq(usdc.balanceOf(address(s)), _usdcOwed());
    }

    // ─────────────────────────────────────────── the coin contracts' wiring

    /// Only Settlement sends a route share on and feeds the coin contracts: nobody can call them in its place.
    function test_onlySettlementFeedsTheCoinContracts() public {
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.sendRoute(ENTRY_A, payer, 1);
        vm.expectRevert(CoinFetch.NotSettlement.selector);
        coinFetch.onLine(ENTRY_A, payer, 1);
        vm.expectRevert(CoinStakes.NotAllowed.selector);
        coinStakes.noteLine(ENTRY_A, payer, holder1, e0, true, true);
        vm.expectRevert(CoinBounties.NotSettlement.selector);
        coinBounties.onCountingLine(ENTRY_A, payer, 1);
    }

    /// Settlement takes only coin contracts made for it: ones that name another Settlement are refused (`NotWired`).
    function test_coins_settlementRefusesCoinContractsThatNameAnother() public {
        // Domains for the contract after them, so only the coin contracts, which name the one set up, are wrong.
        Domains d = new Domains(
            LeanSettlement(vm.computeCreateAddress(address(this), vm.getNonce(address(this)) + 1)),
            TestZone.anchors(),
            ESCROW_WAIT,
            EPOCH,
            DOMAIN_DEPOSIT,
            WITNESS_FEE,
            MINORITY_LOSS
        );
        vm.expectRevert(LeanSettlement.NotWired.selector);
        new LeanSettlement(
            usdc,
            unb,
            EPOCH,
            pool,
            IIdentityRegistry(address(0)),
            d,
            ICoinFetch(address(coinFetch)),
            ICoinStakes(address(coinStakes)),
            ICoinBounties(address(coinBounties))
        );
    }

    /// Settlement takes only the domain proofs made for it, on its clock.
    function test_domains_settlementRefusesDomainsThatNameAnother() public {
        Domains elsewhere = new Domains(
            LeanSettlement(makeAddr("someone else")),
            TestZone.anchors(),
            ESCROW_WAIT,
            EPOCH,
            DOMAIN_DEPOSIT,
            WITNESS_FEE,
            MINORITY_LOSS
        );
        vm.expectRevert(LeanSettlement.NotWired.selector);
        new LeanSettlement(
            usdc,
            unb,
            EPOCH,
            pool,
            IIdentityRegistry(address(0)),
            elsewhere,
            ICoinFetch(address(coinFetch)),
            ICoinStakes(address(coinStakes)),
            ICoinBounties(address(coinBounties))
        );
        Domains otherClock = new Domains(
            LeanSettlement(vm.computeCreateAddress(address(this), vm.getNonce(address(this)) + 1)),
            TestZone.anchors(),
            ESCROW_WAIT,
            EPOCH + 1,
            DOMAIN_DEPOSIT,
            WITNESS_FEE,
            MINORITY_LOSS
        );
        vm.expectRevert(LeanSettlement.NotWired.selector);
        new LeanSettlement(
            usdc,
            unb,
            EPOCH,
            pool,
            IIdentityRegistry(address(0)),
            otherClock,
            ICoinFetch(address(coinFetch)),
            ICoinStakes(address(coinStakes)),
            ICoinBounties(address(coinBounties))
        );
    }

    // ─────────────────────────────────────────── domains by HTTP witnesses (R4.15)

    address claimant = makeAddr("claimant");
    address siteWallet = makeAddr("site-wallet");
    address liar = makeAddr("liar");
    address challenger = makeAddr("challenger");
    uint256 witnessesMade;
    /// What a witness pledges: UNB of its own it locked in Domains (R4.15 item 2).
    uint256 constant PLEDGE = 10 ether;
    /// UNB each witness also holds in its own wallet, with Domains approved to take it. Its answer deposits never
    /// touch it: they come out of its lock, and what comes back of them is paid to the wallet. So a witness's wallet
    /// reads WITNESS_UNB, plus what came back of its deposits.
    uint256 constant WITNESS_UNB = 10 * (PLEDGE * 1_000 / 10_000);
    /// Each witness's USDC once it was made, so a test reads the fees it was paid since.
    mapping(address => uint256) internal _usdcAt;
    /// The UNB the witnesses made here have locked in Domains, in all, as they locked it.
    uint256 internal _lockedPledges;
    /// Every witness made here, so a test can sum what they have locked now.
    address[] internal _witnessList;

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

    /// `n` new witnesses, each pledging `pledge`: wallets that lock that much UNB of their own in Domains and, an epoch
    /// later, enlist with all of it, so a request made before then never draws them. Each also holds ten answer
    /// deposits' worth of UNB in its wallet, which no deposit is taken from.
    function _enlistWith(uint256 n, uint256 pledge) internal returns (address[] memory ws) {
        ws = new address[](n);
        for (uint256 i; i < n; ++i) {
            address w = _named(string.concat("witness-", vm.toString(witnessesMade++)));
            ws[i] = w;
            _witnessList.push(w);
            _payUnb(w, pledge + 10 * (pledge * 1_000 / 10_000));
            vm.prank(w);
            dm.lock(pledge);
            _lockedPledges += pledge;
        }
        _warpEpochs(1);
        for (uint256 i; i < n; ++i) {
            address w = ws[i];
            vm.prank(w);
            dm.enlist(pledge);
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

    /// What the witnesses made here have locked in Domains now (`pledgedOf`), in all: their pledges less the answer
    /// deposits taken from them.
    function _pledged() internal view returns (uint256 sum) {
        for (uint256 i; i < _witnessList.length; ++i) {
            sum += dm.pledgedOf(_witnessList[i]);
        }
    }

    /// Mines the round's seed window (`Domains.SEED_BLOCKS` blocks from its seed block) with hashes made from `hash`,
    /// and draws, calling `draw` until the round has its witnesses or ends.
    function _draw(uint256 id, bytes32 hash) internal {
        _mine(id, hash);
        _drawAll(id);
    }

    /// Mines the round's seed window with hashes made from `hash`: the first block `draw` may run in.
    function _mine(uint256 id, bytes32 hash) internal {
        uint64 b = _seedBlock(id);
        uint64 n = dm.SEED_BLOCKS();
        vm.roll(b + n);
        for (uint64 i; i < n; ++i) {
            vm.setBlockhash(b + i, keccak256(abi.encode(hash, i)));
        }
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
        vm.warp(TestZone.INCEPTION - 1 days - EPOCH);
        _enlist(5); // they enlist an epoch on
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
        // Each deposit came out of its witness's lock, never its wallet.
        for (uint256 i; i < 3; ++i) {
            assertEq(
                unb.balanceOf(ws[i]), WITNESS_UNB,
                "named it: its deposit stays until seasoning, and nothing is back"
            );
            assertEq(dm.locked(ws[i]), _stake());
            assertEq(dm.pledgedOf(ws[i]), PLEDGE - _stake(), "taken from its lock");
            assertEq(_feesOf(ws[i]), _fee(), "its fee, in USDC");
        }
        assertEq(
            unb.balanceOf(ws[3]),
            WITNESS_UNB + _stake() - _loss(),
            "found none, against three: the rest of its deposit back at once, to its wallet"
        );
        assertEq(dm.pledgedOf(ws[3]), PLEDGE - _stake(), "what comes back goes to the wallet, not the lock");
        assertEq(_feesOf(ws[3]), _fee());
        assertEq(dm.locked(ws[3]), 0);
        assertEq(unb.balanceOf(ws[4]), WITNESS_UNB);
        assertEq(dm.pledgedOf(ws[4]), PLEDGE, "it posted nothing");
        (,,, bool on) = dm.witnessOf(ws[4]);
        assertFalse(on, "drawn and never committed: off the list");
        assertEq(_feesOf(ws[4]), 0, "no answer, no fee");
        assertEq(dm.locked(ws[4]), 0);
        assertEq(_pledged(), _lockedPledges - 4 * _stake(), "four deposits came out of the locks");
        assertEq(
            unb.balanceOf(address(dm)),
            _pledged() + 3 * _stake(),
            "Domains holds the pledges and the deposits still at stake, and nothing else"
        );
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
            assertEq(
                unb.balanceOf(ws[i]),
                i < 2 ? WITNESS_UNB + _stake() - _loss() : WITNESS_UNB + _stake(),
                "every deposit returned, less a loss"
            );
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
            before[i] = dm.pledgedOf(first[i]);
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
            assertEq(
                dm.pledgedOf(first[i]), before[i],
                "the overturn takes the answer deposit, never the rest of the lock"
            );
            assertEq(before[i], PLEDGE - _stake(), "the deposit had come out of the lock");
            assertEq(
                unb.balanceOf(first[i]), WITNESS_UNB,
                "each first witness lost its answer deposit: none of it back"
            );
            assertEq(dm.locked(first[i]), 0);
        }
        assertEq(unb.balanceOf(address(dm)), _pledged(), "only what is still locked, never at risk");
        assertEq(usdc.balanceOf(address(dm)), 0);
        uint256 taken = 5 * _stake();
        assertEq(unb.balanceOf(challenger), _stake() + taken / 4, "the challenger's deposit back and a quarter");
        assertEq(usdc.balanceOf(challenger), 0, "its USDC paid the re-check's five fees");
        assertEq(
            unb.balanceOf(second[0]),
            WITNESS_UNB + _stake() - _loss(),
            "the re-check's one namer of the liar is the minority"
        );
        assertEq(
            supply - unb.totalSupply(),
            taken - taken / 4 + _loss(),
            "the rest of the answer deposits burns, and its loss"
        );
        // Nothing is left to free: the deposits are gone.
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
            assertEq(unb.balanceOf(second[i]), i < 4 ? WITNESS_UNB + _stake() : WITNESS_UNB + _stake() - _loss());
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
    /// large pledger has asked for all of its UNB back before the request, so it weighs nothing in the draw, though its
    /// tickets stay on the list. (An allowance no longer matters: deposits come out of the lock.) One call of `draw`
    /// finds too few witnesses, and the round waits for the next call rather than end; within `MAX_DRAW_PROBES` it is
    /// drawn, and never with the dead pledger.
    function test_http_aDrawGoesOnPastDeadWeightUntilItHasItsWitnesses() public {
        address[] memory whale = _enlistWith(1, 2_000 ether);
        address[] memory honest = _enlistWith(6, 10 ether);
        vm.prank(whale[0]);
        dm.requestUnlock(2_000 ether);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _mine(id, keccak256("dead weight"));
        uint256 calls = _drawAll(id);
        assertGt(calls, 1, "one call's probes weren't enough");
        address[5] memory drawn = _witnessesOf(id);
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Drawn), "drawn, not given up");
        for (uint256 i; i < 5; ++i) {
            assertTrue(drawn[i] != whale[0], "never the pledger that weighed nothing at the request");
            bool known;
            for (uint256 j; j < honest.length; ++j) known = known || drawn[i] == honest[j];
            assertTrue(known);
        }
    }

    /// The seed is the hashes of `SEED_BLOCKS` blocks the request fixes, past the block holding it: the claimer can't
    /// choose them, can't know them when it asks, and gets the same witnesses whoever draws and whenever. Nobody can
    /// re-roll by waiting.
    function test_http_theClaimerCannotPickItsWitnesses() public {
        _enlist(9);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        uint64 b = _seedBlock(id);
        assertEq(b, block.number + dm.SEED_DELAY(), "the seed block is fixed by the request");
        // Before the last block of its seed window is mined there is nothing to draw from.
        vm.roll(b + dm.SEED_BLOCKS() - 1);
        vm.expectRevert(Domains.TooEarly.selector);
        dm.draw(id);
        _mine(id, keccak256("the seed window"));
        uint256 snap = vm.snapshotState();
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

    /// Wallets enlisted after a request are never drawn for it: a draw weighs each wallet as it stood at the request
    /// (`weightAt`), so nothing done after it, enlisting or leaving, moves anyone in or out.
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
        _draw(id, seed); // the seed window's hashes made from the fuzzed seed, none of them zero
        address[5] memory drawn = _witnessesOf(id);
        // Five eligible wallets are left of eight, and a round draws until it has found them: every seed draws, so the
        // check below always runs (external security review round 3, 2026-11-04: it used to return here for the seeds
        // whose one call of 64 probes found fewer than five).
        assertTrue(drawn[4] != address(0), "the round was drawn");
        for (uint256 i; i < 5; ++i) {
            assertTrue(drawn[i] != ws[0] && drawn[i] != ws[1] && drawn[i] != ws[2] && drawn[i] != siteWallet);
            for (uint256 j; j < i; ++j) {
                assertTrue(drawn[i] != drawn[j], "one wallet, one witness");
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

    /// A witness answers from its locked pledge (R4.15 item 2), as it stood at the request. One that asked for its UNB
    /// back before the request is passed over; one that asks after it is drawn as at the request, answers from its
    /// lock, and its UNB can't leave before the wait (`UNLOCK_BLOCKS`) that outlasts the round's commit.
    function test_http_aWitnessAnswersFromItsPledgeAsItStoodAtTheRequest() public {
        address[] memory ws = _enlist(6);
        vm.prank(ws[0]);
        dm.requestUnlock(PLEDGE);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("short"));
        address[5] memory drawn = _witnessesOf(id);
        for (uint256 i; i < 5; ++i) {
            assertTrue(drawn[i] != address(0) && drawn[i] != ws[0], "its pledge leaving: passed over");
        }
        vm.prank(ws[0]);
        vm.expectRevert(Domains.NotAWitness.selector);
        dm.commit(id, bytes32(uint256(1)));
        vm.prank(drawn[0]);
        dm.requestUnlock(PLEDGE);
        vm.prank(drawn[0]);
        vm.expectRevert(Domains.TooEarly.selector);
        dm.withdrawUnlocked();
        bytes32 c = dm.commitment(id, drawn[0], siteWallet, bytes32("s"));
        vm.prank(drawn[0]);
        dm.commit(id, c);
        assertEq(dm.pledgedOf(drawn[0]), PLEDGE - PLEDGE * 1_000 / 10_000, "the answer deposit came out of its lock");
    }

    /// The answer deposit comes from the lock: a witness that holds no UNB of its own and approved nothing is still
    /// drawn, and commits. (This replaces "a witness without its answer deposit at hand isn't drawn": the deposit is
    /// always at hand in the lock, so a wallet's balance and approval no longer decide a draw.)
    function test_http_aWitnessAnswersFromItsLockWithoutAnApproval() public {
        address[] memory ws = _enlist(5);
        for (uint256 i; i < 5; ++i) {
            vm.startPrank(ws[i]);
            unb.approve(address(dm), 0);
            unb.transfer(address(0xdead), unb.balanceOf(ws[i]));
            vm.stopPrank();
        }
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        _draw(id, keccak256("no deposit at hand"));
        assertEq(uint256(_outcome(id)), uint256(Domains.State.Drawn), "all five drawn");
        address[5] memory drawn = _witnessesOf(id);
        for (uint256 i; i < 5; ++i) {
            // The commitment is read first: a prank applies to the next call, which must be the commit.
            bytes32 c = dm.commitment(id, drawn[i], siteWallet, bytes32("s"));
            vm.prank(drawn[i]);
            dm.commit(id, c);
            assertEq(dm.locked(drawn[i]), _stake(), "its deposit is held");
            assertEq(dm.pledgedOf(drawn[i]), PLEDGE - _stake(), "taken from its lock");
            assertEq(unb.balanceOf(drawn[i]), 0, "with nothing from its wallet");
        }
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
            assertEq(dm.pledgedOf(first[i]), PLEDGE - _stake(), "the deposit had come out of the lock");
            assertEq(unb.balanceOf(first[i]), WITNESS_UNB, "a late re-check still takes the deposits: none of it back");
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
            assertEq(
                unb.balanceOf(first[i]), WITNESS_UNB + _stake(),
                "every deposit back once it seasons, to the wallet"
            );
            assertEq(dm.pledgedOf(first[i]), PLEDGE - _stake(), "not to the lock");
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

    /// An enlisted witness pledges UNB it locked in Domains (R4.15 item 2): nothing locked, a pledge above what is
    /// locked, or a pledge whose answer deposit is nothing, is refused.
    function test_http_enlistingNeedsLockedUnbToThePledge() public {
        address w = _named("unpledged");
        vm.prank(w);
        vm.expectRevert(Domains.NotEligible.selector);
        dm.enlist(PLEDGE);
        _enlist(1);
        address v = _named("locked");
        _payUnb(v, PLEDGE);
        vm.startPrank(v);
        dm.lock(PLEDGE);
        assertEq(dm.pledgedOf(v), PLEDGE);
        vm.expectRevert(Domains.NotEligible.selector);
        dm.enlist(PLEDGE + 1);
        vm.expectRevert(Domains.ZeroAmount.selector);
        dm.enlist(9); // an answer deposit of nothing risks nothing
        dm.enlist(PLEDGE);
        vm.stopPrank();
        (uint256 pledge, uint256 capacity,, bool on) = dm.witnessOf(v);
        assertEq(pledge, PLEDGE);
        assertEq(capacity, PLEDGE);
        assertTrue(on);
        assertEq(dm.ticketCount(), 2);
        assertEq(dm.weight(), 2 * PLEDGE, "the list weighs what is pledged");
    }

    /// UNB a witness locks after it enlisted backs a larger pledge at once, with no wait (R4.15 item 2).
    function test_http_unbLockedLaterCountsTowardThePledge() public {
        address v = _enlist(1)[0];
        vm.prank(v);
        vm.expectRevert(Domains.NotEligible.selector);
        dm.enlist(3 * PLEDGE);
        _payUnb(v, 2 * PLEDGE);
        vm.startPrank(v);
        dm.lock(2 * PLEDGE);
        assertEq(dm.pledgedOf(v), 3 * PLEDGE);
        dm.enlist(3 * PLEDGE);
        vm.stopPrank();
        (uint256 pledge, uint256 capacity,,) = dm.witnessOf(v);
        assertEq(pledge, 3 * PLEDGE);
        assertEq(capacity, 3 * PLEDGE);
    }

    /// The draw is weighed by the UNB pledged (R4.15 item 2): with no floor, wallets pledging dust may enlist, yet they
    /// are almost never drawn, so a majority of witnesses costs a majority of the UNB pledged, not a count of wallets.
    /// Five witnesses pledging 10 UNB and twenty pledging a hundred-millionth of that: over many seeds every draw is
    /// the five.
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
    /// seed or not, is drawn as it stood then, with the weight it had then (`weightAt`), so nothing it does after moves
    /// the draw, in or out; and a pledge counts only up to the point of its tickets it reaches.
    function test_http_aWitnessThatChangesItsPledgeAfterTheRequestIsDrawnAsItStoodThen() public {
        _enlist(6);
        uint256 id = _request(DOMAIN, siteWallet, claimant);
        uint256 asked = vm.getBlockNumber(); // read through the cheatcode: via-IR may reread `block.number` later
        uint256 snap = vm.snapshotState();
        _draw(id, keccak256("repledged"));
        address[5] memory unchanged = _witnessesOf(id);
        // One the seed seats halves its pledge after the request, before the draw.
        address w = unchanged[0];
        vm.revertToState(snap);
        vm.roll(vm.getBlockNumber() + 1);
        vm.prank(w);
        dm.enlist(PLEDGE / 2);
        _draw(id, keccak256("repledged"));
        address[5] memory drawn = _witnessesOf(id);
        (uint128[5] memory pledges,,,) = dm.depositsOf(id);
        for (uint256 i; i < 5; ++i) {
            assertEq(drawn[i], unchanged[i], "the same five, whatever it pledged after the request");
        }
        assertEq(pledges[0], PLEDGE, "seated with its weight at the request");
        assertEq(dm.weightAt(w, asked), PLEDGE, "its weight at the request");
        assertEq(dm.weightAt(w, vm.getBlockNumber()), PLEDGE / 2, "a request from now weighs the lower pledge");
        // Lowering reuses its ticket: the half it no longer pledges is never drawn, and adds no weight.
        (uint256 pledge, uint256 capacity,,) = dm.witnessOf(w);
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
        dm.enlist(PLEDGE);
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
        assertEq(
            unb.balanceOf(ws[3]), WITNESS_UNB + _stake() - _loss(),
            "named another wallet: loses its minority share"
        );
        assertEq(dm.locked(ws[3]), 0, "and has the rest back now");
        assertEq(
            unb.balanceOf(ws[4]),
            WITNESS_UNB + _stake() - _loss(),
            "found no file: on the other side too, it loses as much"
        );
        assertEq(supply - unb.totalSupply(), 2 * _loss(), "the losses are burned");
        assertEq(_feesOf(ws[3]), _fee(), "it revealed, so it is paid");
        for (uint256 i; i < 3; ++i) {
            assertEq(dm.locked(ws[i]), _stake(), "the settled answer's deposits stay held until seasoning");
        }
        assertEq(unb.balanceOf(address(dm)), _pledged() + 3 * _stake());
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
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB + _stake(), "named the settled answer: all back");
        }
        assertEq(unb.balanceOf(ws[3]), WITNESS_UNB + _stake() - _loss());
        assertEq(unb.balanceOf(ws[4]), WITNESS_UNB + _stake() - _loss());
        assertEq(supply - unb.totalSupply(), 2 * _loss());
        assertEq(unb.balanceOf(address(dm)), _pledged(), "no deposit is held");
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
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB + _stake() - _loss(), "named the wallet three answered against");
        }
        for (uint256 i = 2; i < 5; ++i) {
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB + _stake());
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
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB + _stake(), "all of its deposit back");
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
            dm.commit(rc, c);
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
        assertEq(unb.balanceOf(ws[3]), WITNESS_UNB + _stake() - _loss(), "named another wallet: loses its share");
        assertEq(unb.balanceOf(ws[4]), WITNESS_UNB + _stake() - _loss(), "committed and didn't reveal: loses as much");
        assertEq(_feesOf(ws[4]), 0, "and isn't paid");
        for (uint256 i; i < 3; ++i) {
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB + _stake());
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
            assertEq(
                unb.balanceOf(ws[i]),
                WITNESS_UNB + _stake() - _loss(),
                "no file, against the settled side: loses its share"
            );
        }
        vm.revertToState(snap);
        rc = _recheck(DOMAIN);
        _draw(rc, keccak256("no file"));
        ws = _witnessesOf(rc);
        _answer(rc, _naming(siteWallet, 2), 31);
        (w,,) = dm.siteOf(DOMAIN);
        assertEq(w, address(0), "three found no file: overturned");
        for (uint256 i; i < 2; ++i) {
            assertEq(
                unb.balanceOf(ws[i]), WITNESS_UNB + _stake() - _loss(),
                "named the overturned wallet: loses its share"
            );
        }
        for (uint256 i = 2; i < 5; ++i) {
            assertEq(unb.balanceOf(ws[i]), WITNESS_UNB + _stake());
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
            (,,, bool on) = dm.witnessOf(ws[i]);
            assertFalse(on, "a drawn witness that never committed is off the list");
        }
        (,,, bool still) = dm.witnessOf(ws[0]);
        assertTrue(still);
    }

    /// `domain.minority_loss` has no default: zero, or more than the whole deposit, is refused; so is a zero witness
    /// fee (R10.11: open values are named by the deployer).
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
    }

    /// Splitting one wallet's pledge across several wallets gains no draw weight: the list weighs what is pledged, so
    /// four wallets of 10 add what one wallet of 40 adds, and each posts a tenth of its own pledge.
    function test_http_splittingAPledgeGainsNoDrawWeight() public {
        uint256 w0 = dm.weight();
        _enlistWith(1, 40 ether);
        uint256 one = dm.weight() - w0;
        _enlistWith(4, 10 ether);
        uint256 four = dm.weight() - w0 - one;
        assertEq(one, 40 ether);
        assertEq(four, one, "the same pledge, split, weighs the same");
        assertEq(dm.answerDeposit(40 ether), 4 * dm.answerDeposit(10 ether), "and risks the same");
        assertEq(dm.answerDeposit(10 ether), 1 ether, "an answer deposit is 10% of the pledge");
    }

    /// Only Domains adds to the burn buffer through `burnFromDomains`.
    function test_http_onlyDomainsBurnsADeposit() public {
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.burnFromDomains(1);
    }

    /// Only Domains pays out a domain's escrow, through `payEscrow`.
    function test_http_onlyDomainsPaysEscrow() public {
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.payEscrow(keccak256(bytes(DOMAIN)), submitter, 1);
        vm.prank(submitter);
        vm.expectRevert(LeanSettlement.NotAuthorized.selector);
        s.payEscrow(keccak256(bytes(DOMAIN)), submitter, 1);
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
        vm.startPrank(w);
        for (uint256 i; i < 50; ++i) {
            dm.unenlist();
            dm.enlist(i % 2 == 0 ? PLEDGE / 2 : PLEDGE);
        }
        dm.enlist(PLEDGE);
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
