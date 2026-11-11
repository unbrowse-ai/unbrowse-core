// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Vm} from "forge-std/Vm.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {LeanClaims} from "../utils/LeanClaims.sol";
import {LeanStack} from "../utils/LeanStack.sol";
import {Merkle} from "../utils/Merkle.sol";
import {LeanSettlement} from "../../src/lean/LeanSettlement.sol";
import {Domains} from "../../src/lean/Domains.sol";
import {Listings, IIdentityRegistry} from "../../src/lean/Listings.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {ICoinStakes, ICoinFetch} from "../../src/coins/ICoins.sol";
import {MockUSDC, MockUnbPool} from "../coins/utils/StackMocks.sol";
import {TestZone} from "./fixtures/TestZone.sol";

/// @notice Claims through the real coin contracts, end to end, at the spec's numbers: the 65 / 30 / 5 split, the route
///         share paying earlier stake and buying the coin for the payer, the fallback to the credited contributor, the
///         calls summed per entry and payer, failed lines within and past the free-failure cap, and the claim's gas.
contract ClaimsTest is LeanClaims {
    address internal payer = makeAddr("payer");
    address internal payer2 = makeAddr("payer2");
    address internal lister;
    address internal lister2;
    address internal server = makeAddr("server");
    bytes32 internal entryA;
    bytes32 internal entryB;
    uint256 internal constant FEE = 1e6; // one USDC, Arc's 6 decimals
    uint256 internal constant PRICE = 10 * FEE;

    function setUp() public {
        _setUpLean(6, 1_000_000e6, 100_000_000 ether);
        lister = _wallet("lister");
        lister2 = _wallet("lister2");
        entryA = _list(lister, "entry-a", "shop.example", FEE);
        entryB = _list(lister2, "entry-b", "news.example", FEE);
        _deposit(payer, 1_000e6);
        _authorize(payer, agent, 1_000e6);
        _deposit(payer2, 1_000e6);
        _authorize(payer2, agent, 1_000e6);
    }

    function _escrowOf(bytes32 entryId) internal view returns (uint256) {
        (, bytes32 d,,) = s.entry(entryId);
        return s.escrow(d);
    }

    // ─────────────────────────────────────────────────────────────── the split

    function test_a_paid_line_splits_65_30_5_and_buys_the_coin_for_its_payer() public {
        address coin = _launch(entryA, lister, 1_000 ether);
        vm.warp(block.timestamp + 16 minutes);
        _claimLines(payer, _one(_line(0, entryA, PRICE, true, server)));
        assertEq(_escrowOf(entryA), 3 * FEE, "30% to the site's escrow");
        assertEq(s.burnBuffer(), FEE / 2, "5% to the burn buffer");
        assertEq(usdc.balanceOf(address(s)), 2_000e6 - PRICE + 3 * FEE + FEE / 2, "Settlement keeps only site and burn");
        ICoinStakes.Lot[] memory lots = coinStakes.lotsOf(coin, payer);
        assertEq(lots.length, 1, "the payer's coins are staked");
        assertGt(lots[0].pending + lots[0].earning, 0);
        assertEq(coinFetch.parked(coin, payer), 0, "nothing parked");
        assertEq(usdc.balanceOf(address(coinFetch)), 0, "the fetch keeps nothing: 6.5 USDC bought UNB in the pool");
    }

    /// @notice R4.2: the parts sum to the price, and the burn is at least 5% and at least one unit.
    function testFuzz_the_split_conserves_and_burns_at_least_a_twentieth(uint256 price) public {
        price = bound(price, 1, 500e6);
        uint256 before = usdc.balanceOf(address(s));
        _claimLines(payer, _one(_line(0, entryA, price, true, server)));
        uint256 site = _escrowOf(entryA);
        uint256 burn = s.burnBuffer();
        uint256 route = coinFetch.owedOf(lister) + usdc.balanceOf(address(coinFetch)) - coinFetch.owedOf(lister);
        assertEq(site, price * 30 / 100);
        assertEq(route, price * 65 / 100);
        assertEq(site + burn + route, price, "the parts sum to the price");
        assertGe(burn * 20, price, "at least a twentieth");
        assertGe(burn, 1, "at least one unit");
        assertEq(before - usdc.balanceOf(address(s)), route);
    }

    /// @notice `coin.split`: an entry with no coin yet owes the route share to its credited contributor, who pulls it.
    function test_a_line_on_an_entry_with_no_coin_is_owed_to_its_credited_contributor() public {
        _claimLines(payer, _one(_line(0, entryA, PRICE, true, server)));
        assertEq(coinFetch.owedOf(lister), PRICE * 65 / 100, "the route share is the contributor's");
        assertEq(_escrowOf(entryA), PRICE * 30 / 100);
        vm.prank(lister);
        assertEq(coinFetch.withdraw(), PRICE * 65 / 100);
        assertEq(usdc.balanceOf(lister), PRICE * 65 / 100);
        assertEq(coinFetch.owedOf(lister), 0);
    }

    /// @notice The bounties' count and the fetch are called once per entry and payer, with the sums of the call's lines;
    ///         every line is noted.
    function test_the_coin_calls_are_summed_per_entry_and_payer() public {
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](4);
        ls[0] = _line(0, entryA, PRICE, true, server);
        ls[1] = _line(1, entryA, 2 * PRICE, true, server);
        ls[2] = _line(2, entryB, PRICE, true, server);
        ls[3] = _line(3, entryA, FEE - 1, true, server); // below the fee: paid, but counts for nothing
        vm.recordLogs();
        _claimLines(payer, ls);
        Vm.Log[] memory logs = vm.getRecordedLogs();
        uint256 paidA;
        uint256 paidB;
        uint256 lines;
        for (uint256 i; i < logs.length; ++i) {
            if (logs[i].emitter == address(coinFetch) && logs[i].topics[0] == ICoinFetch.LinePaid.selector) {
                (uint256 u,,) = abi.decode(logs[i].data, (uint256, uint256, uint256));
                if (logs[i].topics[1] == entryA) paidA += u == 0 ? 0 : 1;
                if (logs[i].topics[1] == entryB) paidB += u == 0 ? 0 : 1;
            }
            if (logs[i].emitter == address(coinStakes) && logs[i].topics[0] == ICoinStakes.LineNoted.selector) ++lines;
        }
        assertEq(paidA, 1, "one fetch call for entry A");
        assertEq(paidB, 1, "one for entry B");
        assertEq(lines, 3, "every counting line noted (the one under the fee notes no flag)");
        uint256 routeA = PRICE * 65 / 100 + 2 * PRICE * 65 / 100 + (FEE - 1) * 65 / 100;
        assertEq(coinFetch.owedOf(lister), routeA, "each line split on its own, then summed");
        assertEq(coinFetch.owedOf(lister2), PRICE * 65 / 100);
    }

    // ─────────────────────────────────────────────────────────────── checks

    /// @notice `coin.check`: a counting line checks its payer only when another identity served it; one the payer
    ///         served itself, or that names no server, checks nobody.
    function test_a_line_checks_its_payer_only_when_another_identity_served() public {
        _claimLines(payer, _one(_line(0, entryA, PRICE, true, payer)));
        assertFalse(coinStakes.checked(entryA, payer), "self-served");
        _claimLines(payer, _one(_line(1, entryA, PRICE, true, address(0))));
        assertFalse(coinStakes.checked(entryA, payer), "no server named");
        _claimLines(payer, _one(_line(2, entryA, PRICE, true, agent)));
        assertFalse(coinStakes.checked(entryA, payer), "served by the payer's own key, one party with it");
        _claimLines(payer, _one(_line(3, entryA, PRICE, true, server)));
        assertTrue(coinStakes.checked(entryA, payer), "served by another identity");
        assertFalse(coinStakes.checked(entryA, server), "a server that isn't the entry's contributor isn't checked");
        _claimLines(payer2, _one(_line(0, entryA, PRICE, true, lister)));
        assertTrue(coinStakes.checked(entryA, lister), "the lister, when its own listing served");
    }

    /// @notice The note comes after the payment: a payer whose first counting line checks it earns nothing from that
    ///         line, though its stake earns from the next one (the model's `payerPaidByItsOwn`).
    function test_a_lines_own_check_never_pays_its_payer_from_it() public {
        address coin = _launch(entryA, lister, 1_000 ether);
        // The payer holds coins, staked, from before; unchecked, they earn nothing.
        unb.faucet(payer, 1_000 ether);
        vm.startPrank(payer);
        unb.approve(address(coins), 1_000 ether);
        uint256 got = coins.buy(coin, 1_000 ether, 0, block.timestamp, payer);
        IERC20(coin).approve(address(coinStakes), got);
        coinStakes.stake(coin, got, 1 days);
        vm.stopPrank();
        _rollEpoch();
        _claimLines(payer, _one(_line(0, entryA, PRICE, true, server)));
        assertTrue(coinStakes.checked(entryA, payer));
        (uint256 owed,,) = coinStakes.owedOf(coin, payer);
        assertEq(owed, 0, "its own line paid it nothing");
        _rollEpoch();
        _claimLines(payer2, _one(_line(0, entryA, PRICE, true, server)));
        (owed,,) = coinStakes.owedOf(coin, payer);
        assertGt(owed, 0, "the next payer's line pays it");
    }

    function _rollEpoch() internal {
        vm.roll(vm.getBlockNumber() + EPOCH);
        vm.warp(block.timestamp + 1 days);
    }

    // ─────────────────────────────────────────────────────────────── failed lines

    /// @notice A failed line within the free-failure cap pays nobody: no deposit, no site, no burn, no route share, no
    ///         bounty count; it clears its payer's latest-passed flag.
    function test_a_failed_line_within_the_cap_pays_nobody_and_clears_the_flag() public {
        _claimLines(payer, _one(_line(0, entryA, PRICE, true, server)));
        (bool passed,) = coinStakes.latestPassed(entryA, payer);
        assertTrue(passed);
        uint256 held = usdc.balanceOf(address(s));
        uint256 owed = coinFetch.owedOf(lister);
        uint256 burn = s.burnBuffer();
        _claimLines(payer, _one(_line(1, entryA, PRICE, false, server)));
        (uint256 bal,,) = s.account(payer);
        assertEq(bal, 1_000e6 - PRICE, "the deposit paid only the passed line");
        assertEq(usdc.balanceOf(address(s)), held);
        assertEq(coinFetch.owedOf(lister), owed, "no route share");
        assertEq(s.burnBuffer(), burn);
        (passed,) = coinStakes.latestPassed(entryA, payer);
        assertFalse(passed, "the failed line is noted");
    }

    /// @notice Past the cap (five failures for a payer with no paid lines, `ρ·N`), a failed line pays like a passed one:
    ///         site, burn and route share. It counts for no bounty and checks nobody.
    function test_a_failed_line_past_the_cap_pays_like_a_passed_one_and_counts_for_nothing() public {
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](6);
        for (uint256 i; i < 6; ++i) {
            ls[i] = _line(i, entryA, PRICE, false, server);
        }
        _claimLines(payer, ls);
        (uint256 bal,,) = s.account(payer);
        assertEq(bal, 1_000e6 - PRICE, "exactly one of six failures is charged");
        assertEq(coinFetch.owedOf(lister), PRICE * 65 / 100, "its route share is paid");
        assertEq(_escrowOf(entryA), PRICE * 30 / 100, "and its site share");
        assertEq(coinBounties.lastCounted(entryA, payer), 0, "no bounty counts it");
        assertFalse(coinStakes.checked(entryA, payer), "it checks nobody");
        (bool passed,) = coinStakes.latestPassed(entryA, payer);
        assertFalse(passed);
    }

    // ─────────────────────────────────────────────────────────────── gas

    /// @notice A claim's gas, for the node's model (`chain/gas.rs`, `CLAIM_GAS`: a call, plus each line, plus each
    ///         entry and payer it pays). Measured cold, on an entry whose coin buys, with earlier stake to pay.
    function test_gas_claim_is_a_call_plus_its_lines_plus_its_pairs() public {
        address coinA = _launch(entryA, lister, 1_000 ether);
        address coinB = _launch(entryB, lister2, 1_000 ether);
        vm.warp(block.timestamp + 16 minutes);
        // Earlier, checked stake on both, so each fetch pays holders too.
        _claimLines(payer2, _one(_line(0, entryA, PRICE, true, server)));
        _claimLines(payer2, _one(_line(1, entryB, PRICE, true, server)));
        _rollEpoch();
        vm.warp(block.timestamp + 16 minutes);
        coinA;
        coinB;

        LeanSettlement.Line[] memory one = _one(_line(10, entryA, PRICE, true, server));
        LeanSettlement.Line[] memory two = new LeanSettlement.Line[](2);
        two[0] = _line(11, entryA, PRICE, true, server);
        two[1] = _line(12, entryA, PRICE, true, server);
        LeanSettlement.Line[] memory twoPairs = new LeanSettlement.Line[](2);
        twoPairs[0] = _line(13, entryA, PRICE, true, server);
        twoPairs[1] = _line(14, entryB, PRICE, true, server);

        (uint256 g1, uint256 limit1) = _measure(one);
        (uint256 g2,) = _measure(two);
        (uint256 g3, uint256 limit3) = _measure(twoPairs);
        uint256 line = g2 - g1;
        uint256 pair = g3 - g2;
        uint256 call = g1 - line - pair;
        emit log_named_uint("claim gas, the call", call);
        emit log_named_uint("claim gas, each line", line);
        emit log_named_uint("claim gas, each entry and payer", pair);
        emit log_named_uint("least gas limit, one line", limit1);
        emit log_named_uint("least gas limit, two lines on two entries", limit3);
        assertLt(g1, limit1, "the limit carries the legs' floors");
    }

    /// @dev Execution gas of a claim of `ls` with every contract's storage cold, and the least gas limit it succeeds at;
    ///      the state is restored after.
    function _measure(LeanSettlement.Line[] memory ls) internal returns (uint256 used, uint256 least) {
        Batch memory b = _batch(payer, agentPk, ls);
        bytes memory data = abi.encodeCall(LeanSettlement.claimBatch, (b.vs, b.sigs, b.ls, b.ps));
        uint256 snap = vm.snapshotState();
        _coolAll();
        vm.prank(submitter);
        uint256 g = gasleft();
        (bool ok,) = address(s).call(data);
        used = g - gasleft();
        assertTrue(ok);
        vm.revertToState(snap);
        uint256 lo = 100_000;
        uint256 hi = 10_000_000;
        while (hi - lo > 1_000) {
            uint256 mid = (lo + hi) / 2;
            snap = vm.snapshotState();
            _coolAll();
            vm.prank(submitter);
            (ok,) = address(s).call{gas: mid}(data);
            vm.revertToState(snap);
            if (ok) hi = mid;
            else lo = mid;
        }
        least = hi;
    }

    function _coolAll() internal {
        address[12] memory all = [
            address(s),
            address(s.listings()),
            address(s.failures()),
            address(dm),
            address(coins),
            address(coinStakes),
            address(coinFetch),
            address(coinBounties),
            address(pool),
            address(usdc),
            address(unb),
            coins.coinOf(entryA)
        ];
        for (uint256 i; i < all.length; ++i) {
            vm.cool(all[i]);
        }
        vm.cool(coins.coinOf(entryB));
    }
}

/// @notice The model's `pays_report` (`spec/coins/coins.qnt`), replayed through the real Settlement and the real coin
///         contracts at the model's numbers: supply 1,000,000, all of it on the curve (no graduation, the model's
///         `GRADUATION = false`, `coins_no_graduation`, which `coins_current` becomes), virtual UNB 3,000, a no-fee UNB
///         pool of 100,000 against 100,000, lines of 100. One block is one model minute and an epoch 1,440 of them.
///         Every expected number was read from the model on 11 Nov 2026 (Quint 0.33.1) with
///         `echo pays_report | quint -r coins.qnt::coins_no_graduation`, and `owedOn(w1|w2, "b1", "U")` for U's.
///         The claim is Settlement's own, with the site's 30 and the burn's 5 of each line staying in Settlement.
contract ClaimsModelTest is LeanStack {
    uint64 internal constant EPOCH_MIN = 1440;
    uint64 internal constant DAY = 1 days;
    MockUSDC internal usdc;
    UNB internal unb;
    MockUnbPool internal pool;
    LeanSettlement internal s;
    Domains internal dm;
    address internal L;
    address internal P;
    address internal U;
    address internal S;
    address internal A3;
    bytes32 internal B1;
    address internal b1;
    mapping(address => uint256) internal keyOf;
    mapping(address => uint256) internal lineNo;

    function setUp() public {
        vm.warp(1_799_971_200); // a whole number of days: the model's minute 0, an epoch's start
        vm.roll(uint256(EPOCH_MIN) * 1_000_000);
        usdc = new MockUSDC();
        unb = new UNB();
        pool = new MockUnbPool(IERC20(address(usdc)), IERC20(address(unb)));
        unb.faucet(address(pool), 100_000);
        usdc.mint(address(pool), 100_000);
        pool.seed(100_000, 100_000);
        (s, dm) = _deployLeanWith(
            IERC20(address(usdc)),
            IERC20(address(unb)),
            pool,
            EPOCH_MIN,
            TestZone.anchors(),
            14,
            IIdentityRegistry(address(0)),
            CoinTerms(1_000_000, 3000, 5 minutes, 100, DAY)
        );
        L = _wallet("L");
        P = _wallet("P");
        U = _wallet("U");
        S = _wallet("S");
        A3 = _wallet("A3");
        B1 = _listAs(L, "b1", "r1.example");
        _listAs(S, "b3", "r3.example");
    }

    function _wallet(string memory name) internal returns (address w) {
        uint256 pk = uint256(keccak256(bytes(name)));
        w = vm.addr(pk);
        keyOf[w] = pk;
        usdc.mint(w, 1_000_000);
        vm.startPrank(w);
        usdc.approve(address(s), 1_000_000);
        s.deposit(1_000_000);
        s.authorizeAgent(w, 1_000_000, 0); // each wallet signs its own vouchers
        vm.stopPrank();
    }

    function _listAs(address who, string memory content, string memory domain) internal returns (bytes32) {
        vm.prank(who);
        s.setFee(100);
        Listings Lst = s.listings();
        Listings.Listing memory l =
            Listings.Listing(content, domain, content, vm.toLowercase(vm.toString(who)), 1, "", keccak256("terms"));
        bytes32 d = Lst.digest(l);
        (uint8 v, bytes32 r, bytes32 ss) = vm.sign(keyOf[who], d);
        bytes32 leaf = Lst.leafOf(d);
        s.postRoot(leaf);
        Listings.Shown[] memory shown = new Listings.Shown[](1);
        shown[0] = Listings.Shown(l, abi.encodePacked(r, ss, v), leaf, 0, new bytes32[](0));
        Lst.show(shown);
        return Lst.entryIdOf(content);
    }

    function _tickMinutes(uint256 m) internal {
        vm.warp(block.timestamp + m * 60);
        vm.roll(vm.getBlockNumber() + m);
    }

    /// @dev `n` lines of 100 on `entryId`, paid by `payer` and served by `server` (passed, or all failed), claimed in
    ///      one call through Settlement.
    function _claim(bytes32 entryId, address payer, address server, uint256 n, bool passed) internal {
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](n);
        bytes32[] memory leaves = new bytes32[](n);
        address[] memory h = new address[](1);
        h[0] = server;
        for (uint256 i; i < n; ++i) {
            ls[i] = LeanSettlement.Line(lineNo[payer]++, entryId, 100, passed, h, 0);
            leaves[i] = keccak256(
                bytes.concat(
                    keccak256(
                        abi.encode(
                            ls[i].index, entryId, uint256(100), passed, keccak256(abi.encodePacked(h)), uint256(0)
                        )
                    )
                )
            );
        }
        LeanSettlement.Voucher memory v = LeanSettlement.Voucher(
            payer, payer, s.epoch(), 100 * n, uint64(n), passed ? uint64(n) : 0, Merkle.root(leaves)
        );
        (uint8 sv, bytes32 r, bytes32 ss) = vm.sign(keyOf[payer], s.voucherDigest(v));
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](n);
        bytes[] memory sigs = new bytes[](n);
        bytes32[][] memory ps = new bytes32[][](n);
        for (uint256 i; i < n; ++i) {
            (vs[i], sigs[i], ps[i]) = (v, abi.encodePacked(r, ss, sv), Merkle.proof(leaves, i));
        }
        s.claimBatch(vs, sigs, ls, ps);
    }

    function _owed(address who) internal view returns (uint256 u) {
        (u,,) = coinStakes.owedOf(b1, who);
    }

    function _coinsOf(address who) internal view returns (uint256 total) {
        total = IERC20(b1).balanceOf(who);
        ICoinStakes.Lot[] memory lots = coinStakes.lotsOf(b1, who);
        for (uint256 i; i < lots.length; ++i) {
            total += lots[i].earning + lots[i].pending + lots[i].unstaking;
        }
    }

    function test_model_pays_report_through_settlement() public {
        // nBase: L launches b1 with 300 and stakes it for a day; ten minutes on, U fetches b1, served by L.
        unb.faucet(L, 300);
        vm.startPrank(L);
        unb.approve(address(coins), 300);
        (b1,) = coins.launch(B1, 300, 0, block.timestamp, L);
        uint256 got = IERC20(b1).balanceOf(L);
        IERC20(b1).approve(address(coinStakes), got);
        coinStakes.stake(b1, got, DAY);
        vm.stopPrank();
        _tickMinutes(10);
        _claim(B1, U, L, 1, true);
        assertEq(pool.reserveUnb(), 99_936, "nBase pool UNB");
        assertEq(pool.reserveUsdc(), 100_065, "nBase pool USDC");

        _tickMinutes(EPOCH_MIN);
        _claim(B1, P, L, 10, true);
        assertEq(_owed(L), 58, "listerPaid1");
        assertEq(_owed(U), 10);
        assertEq(_owed(P), 0, "payerPaidByItsOwn");
        assertEq(_coinsOf(P), 129_498, "coins1");
        uint256 held1 = usdc.balanceOf(address(coinStakes));
        assertGe(held1, 68, "paid1 68");
        assertLe(held1 - 68, 2, "and under a unit of dust per holder");
        assertEq(pool.reserveUsdc(), 100_065 + 650 - held1, "the rest of the route share bought UNB");

        _tickMinutes(EPOCH_MIN);
        _claim(B1, S, L, 10, true);
        assertEq(_owed(L), 116, "listerPaid2 58");
        // The model's U is 21: it floors each payout and drops what is left. The running sum (`coin.holders-share`,
        // brief Q1) carries that remainder on, so the unit the first payout left as dust (69 paid in, 68 owed) reaches U
        // in the second. Every holder's owed still sums to no more than the stakes contract holds.
        assertEq(_owed(U), 21 + 1, "the model's 21, and the first payout's carried unit");
        assertEq(_owed(P), 83, "firstPayerPaidBySecond");
        assertLe(
            _owed(L) + _owed(U) + _owed(P), usdc.balanceOf(address(coinStakes)), "nothing owed beyond what is held"
        );
        assertEq(_owed(S), 0);
        assertEq(_coinsOf(S), 83_549, "coins2");
        uint256 held2 = usdc.balanceOf(address(coinStakes));
        assertGe(held2, 68 + 152, "paid2 152");
        assertLe(held2 - (68 + 152), 5, "and under a unit of dust per holder per payout");

        // The route breaks; A3's failed line, within its cap, pays nobody and costs A3 nothing.
        _tickMinutes(EPOCH_MIN);
        uint256 before = usdc.balanceOf(address(coinStakes));
        (uint256 bal,,) = s.account(A3);
        _claim(B1, A3, L, 1, false);
        assertEq(usdc.balanceOf(address(coinStakes)), before, "paidAfterBreak");
        (uint256 after_,,) = s.account(A3);
        assertEq(after_, bal, "failedCost");
        (bool passed,) = coinStakes.latestPassed(B1, A3);
        assertFalse(passed);

        // Settlement kept the site's and the burn's parts of the 21 paid lines: 30 and 5 of each.
        (, bytes32 d,,) = s.entry(B1);
        assertEq(s.escrow(d), 21 * 30);
        assertEq(s.burnBuffer(), 21 * 5);

        vm.prank(L);
        coinStakes.claim(b1);
        assertEq(usdc.balanceOf(L), 116);
    }
}
