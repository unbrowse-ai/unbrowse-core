// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test, console} from "forge-std/Test.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {UNB} from "../../../src/lean/UNB.sol";
import {RouteCoins} from "../../../src/coins/RouteCoins.sol";
import {CoinStakes} from "../../../src/coins/CoinStakes.sol";
import {CoinFetch} from "../../../src/coins/CoinFetch.sol";
import {CoinBounties} from "../../../src/coins/CoinBounties.sol";
import {CoinState, ICoinStakes, ICoinBounties} from "../../../src/coins/ICoins.sol";
import {MockGraduation, MockSettlement} from "../utils/CoinsMocks.sol";
import {MockUnbPool, MockUSDC} from "../utils/StackMocks.sol";
import {StackBase} from "../utils/StackBase.sol";

/// @notice Audit round 2 (skills): a state machine over the whole mock stack that mixes what the existing handlers keep
///         apart: two sites, a graduation that can be broken (sold out -> reopen -> refill loops), parked fetches
///         completed in any order, pool fees with nobody earning, unstake/withdraw across epoch boundaries, and every
///         bounty step on either site's entries. Each property is checked against ghost books the contracts never see.
contract PSMHandler is Test {
    RouteCoins public rc;
    CoinStakes public stakes;
    CoinFetch public fetch;
    CoinBounties public bounties;
    UNB public unb;
    MockUSDC public usdc;
    MockSettlement public settlement;
    MockGraduation public graduation;
    MockUnbPool public pool;

    address[] public actors;
    address[2] public listers;
    bytes32[3] public entries;
    bytes32[2] public sites = [keccak256("site-A"), keccak256("site-B")];
    address[3] public coins; // coin of each entry once launched
    uint64[3] private _delays = [uint64(0), 1 hours, 1 days];

    // Reachability counters (measured, reported by the test).
    mapping(bytes32 => uint256) public hits;
    // Ghosts.
    bool public exitLengthened;
    bool public completedForOther;
    bool public releaseBlocked;
    string public why;
    uint256[] public ids;

    constructor(StackBase, address[] memory actors_, address[2] memory listers_, bytes32[3] memory entries_) {
        actors = actors_;
        listers = listers_;
        entries = entries_;
    }

    function wire(
        RouteCoins rc_,
        CoinStakes stakes_,
        CoinFetch fetch_,
        CoinBounties bounties_,
        UNB unb_,
        MockUSDC usdc_,
        MockSettlement settlement_,
        MockGraduation graduation_,
        MockUnbPool pool_
    ) external {
        (rc, stakes, fetch, bounties, unb, usdc) = (rc_, stakes_, fetch_, bounties_, unb_, usdc_);
        (settlement, graduation, pool) = (settlement_, graduation_, pool_);
        for (uint256 i; i < actors.length; ++i) {
            vm.startPrank(actors[i]);
            unb.approve(address(rc), type(uint256).max);
            unb.approve(address(bounties), type(uint256).max);
            vm.stopPrank();
        }
    }

    function setCoin(uint256 i, address c) external {
        coins[i] = c;
    }

    function _hit(string memory k) internal {
        hits[keccak256(bytes(k))]++;
    }

    function _actor(uint256 s) internal view returns (address) {
        return actors[s % actors.length];
    }

    function _coin(uint256 s) internal view returns (address c, uint256 i) {
        i = s % 3;
        c = coins[i];
    }

    function _give(address who, uint256 amount) internal {
        unb.transfer(who, amount);
    }

    // ─────────────────────────────────────────────── the curve and graduation
    function buy(uint256 a, uint256 c, uint256 amount) external {
        (address coin,) = _coin(c);
        if (coin == address(0)) return;
        address who = _actor(a);
        amount = bound(amount, 1, 4000);
        _give(who, amount);
        CoinState before = rc.stateOf(coin);
        vm.prank(who);
        try rc.buy(coin, amount, 0, block.timestamp, who) {
            _hit("buy");
            CoinState s = rc.stateOf(coin);
            if (s == CoinState.SoldOut) _hit("fill-left-soldout");
            if (before == CoinState.SoldOut && s == CoinState.Graduated) _hit("buy-graduated-soldout");
            if (before == CoinState.Graduated) _hit("pool-buy");
        } catch {
            if (before == CoinState.SoldOut) _hit("buy-into-soldout-refused");
        }
    }

    function sell(uint256 a, uint256 c, uint256 frac) external {
        (address coin,) = _coin(c);
        if (coin == address(0)) return;
        address who = _actor(a);
        uint256 bal = IERC20(coin).balanceOf(who);
        if (bal == 0) return;
        uint256 n = bal * bound(frac, 1, 100) / 100;
        if (n == 0) return;
        CoinState before = rc.stateOf(coin);
        vm.startPrank(who);
        IERC20(coin).approve(address(rc), n);
        try rc.sell(coin, n, 0, block.timestamp, who) {
            _hit("sell");
            if (before == CoinState.SoldOut && rc.stateOf(coin) == CoinState.Trading) _hit("reopened");
        } catch {}
        vm.stopPrank();
    }

    function breakGraduation(bool broken) external {
        graduation.setMode(broken ? MockGraduation.Mode.Revert : MockGraduation.Mode.Ok);
        if (broken) _hit("graduation-broken");
    }

    function graduate(uint256 c) external {
        (address coin,) = _coin(c);
        if (coin == address(0)) return;
        try rc.graduate(coin) {
            _hit("graduated");
        } catch {}
    }

    // ─────────────────────────────────────────────── staking
    function stake(uint256 a, uint256 c, uint256 d, uint256 frac) external {
        (address coin,) = _coin(c);
        if (coin == address(0)) return;
        address who = _actor(a);
        uint256 n = IERC20(coin).balanceOf(who) * bound(frac, 1, 100) / 100;
        if (n == 0) return;
        bytes32 snap = _snapOthers(coin, who);
        vm.startPrank(who);
        IERC20(coin).approve(address(stakes), n);
        try stakes.stake(coin, n, _delays[d % 3]) {
            _hit("stake");
        } catch {}
        vm.stopPrank();
        _checkOthers(coin, who, snap, "stake");
    }

    function unstake(uint256 a, uint256 c, uint256 d, uint256 frac) external {
        (address coin,) = _coin(c);
        if (coin == address(0)) return;
        address who = _actor(a);
        ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, who);
        if (lots.length == 0) return;
        ICoinStakes.Lot memory l = lots[d % lots.length];
        uint256 n = (l.earning + l.pending) * bound(frac, 1, 100) / 100;
        if (n == 0) return;
        bytes32 snap = _snapOthers(coin, who);
        bool pendingOnly = l.pending != 0 && n <= l.pending;
        vm.prank(who);
        try stakes.requestUnstake(coin, l.delay, n) {
            _hit("unstake");
            if (pendingOnly) _hit("unstake-pending");
            if (l.earning != 0 && n > l.pending) _hit("unstake-earning");
        } catch {}
        _checkOthers(coin, who, snap, "unstake");
    }

    function withdraw(uint256 a, uint256 c, uint256 d) external {
        (address coin,) = _coin(c);
        if (coin == address(0)) return;
        address who = _actor(a);
        ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, who);
        if (lots.length == 0) return;
        ICoinStakes.Lot memory l = lots[d % lots.length];
        if (l.unstaking == 0) return;
        if (block.timestamp < l.readyAt) vm.warp(l.readyAt);
        bytes32 snap = _snapOthers(coin, who);
        vm.prank(who);
        try stakes.withdraw(coin, l.delay) {
            _hit("withdraw");
        } catch {}
        _checkOthers(coin, who, snap, "withdraw");
    }

    function claim(uint256 a, uint256 c) external {
        (address coin,) = _coin(c);
        if (coin == address(0)) return;
        vm.prank(_actor(a));
        try stakes.claim(coin) {
            _hit("claim");
        } catch {}
    }

    function setFetchDelay(uint256 a, uint256 d) external {
        vm.prank(_actor(a));
        stakes.setFetchDelay(_delays[d % 3]);
    }

    // ─────────────────────────────────────────────── Settlement's claim, the fetch
    /// @dev One claimed line: counting, route share to the fetch, noteLine. The pool's mode decides whether it parks.
    function pay(uint256 p, uint256 s, uint256 e, uint256 n, uint8 mode) external {
        address payer = _actor(p);
        address server = _actor(s);
        if (payer == server) server = listers[0];
        bytes32 entryId = entries[e % 3];
        n = bound(n, 1, 5);
        uint256 m = mode % 4;
        pool.setMode(
            m == 0
                ? MockUnbPool.Mode.Ok
                : m == 1 ? MockUnbPool.Mode.Unsteady : m == 2 ? MockUnbPool.Mode.Revert : MockUnbPool.Mode.Ok
        );
        uint256 paid = n * 100;
        uint256 route = n * 65;
        address coin = rc.coinOf(entryId);
        uint256 parkedBefore = coin == address(0) ? 0 : fetch.parked(coin, payer);
        if (coin != address(0) && stakes.earningOf(coin) != 0) _hit("pay-with-earning");
        bytes32 snap = coin == address(0) ? bytes32(0) : _snapOthers(coin, payer);
        uint64 ep = settlement.epoch();
        vm.startPrank(address(settlement));
        bounties.onCountingLine(entryId, payer, paid);
        usdc.mint(address(fetch), route);
        fetch.onLine(entryId, payer, route);
        stakes.noteLine(entryId, payer, server, ep, true, true);
        vm.stopPrank();
        pool.setMode(MockUnbPool.Mode.Ok);
        _hit("line");
        if (coin != address(0)) {
            if (fetch.parked(coin, payer) > parkedBefore) _hit("parked");
            _checkOthers(coin, payer, snap, "pay");
        }
    }

    /// @dev Completes the parked buy of any (coin, payer) pair, in whatever order the fuzzer picks.
    function complete(uint256 c, uint256 p, uint256 caller) external {
        (address coin,) = _coin(c);
        if (coin == address(0)) return;
        address payer = _actor(p);
        uint256 amount = fetch.parked(coin, payer);
        if (amount == 0) return;
        uint256[] memory before = new uint256[](actors.length);
        for (uint256 i; i < actors.length; ++i) {
            before[i] = _held(coin, actors[i]);
        }
        vm.prank(_actor(caller));
        try fetch.completeBuy(coin, payer) {
            _hit("completed");
            if (_actor(caller) != payer) _hit("completed-by-other");
            for (uint256 i; i < actors.length; ++i) {
                if (actors[i] != payer && _held(coin, actors[i]) != before[i]) {
                    completedForOther = true;
                    why = "completeBuy moved coins of a wallet that is not the payer";
                }
            }
        } catch {}
    }

    function takeOwed(uint256 l) external {
        vm.prank(listers[l % 2]);
        try fetch.withdraw() {
            _hit("owed-taken");
        } catch {}
    }

    function poolFees(uint256 c, uint256 amount) external {
        (address coin,) = _coin(c);
        if (coin == address(0) || rc.stateOf(coin) != CoinState.Graduated) return;
        amount = bound(amount, 1, 500);
        unb.transfer(address(graduation), amount);
        if (stakes.earningOf(coin) == 0) _hit("fees-nobody-earning");
        else _hit("fees-earning");
        graduation.payFees(address(stakes), coin, amount, 0);
    }

    // ─────────────────────────────────────────────── bounties
    function post(uint256 a, uint256 s, uint256 amount, uint256 limit, uint256 dur) external {
        address who = _actor(a);
        amount = bound(amount, 1, 3000);
        _give(who, amount);
        limit = limit % 3 == 0 ? 0 : bound(limit, 1e15, 1e19);
        vm.prank(who);
        try bounties.post(sites[s % 2], amount, limit, uint64(block.timestamp + bound(dur, 1, 6 hours))) returns (
            uint256 id
        ) {
            ids.push(id);
            _hit("post");
        } catch {}
    }

    function confirm(uint256 i, uint256 e) external {
        if (ids.length == 0) return;
        uint256 id = ids[i % ids.length];
        ICoinBounties.Bounty memory b = bounties.bountyOf(id);
        vm.prank(b.poster);
        try bounties.confirm(id, entries[e % 3], block.timestamp) {
            _hit("confirmed");
            _syncCoins();
        } catch {}
    }

    function settle(uint256 i) external {
        if (ids.length == 0) return;
        try bounties.settle(ids[i % ids.length]) {
            _hit("settled");
        } catch {}
    }

    function release(uint256 i, uint256 e) external {
        if (ids.length == 0) return;
        uint256 id = ids[i % ids.length];
        bytes32 entryId = entries[e % 3];
        ICoinBounties.Bounty memory b = bounties.bountyOf(id);
        (, bytes32 site,,) = settlement.entry(entryId);
        try bounties.releaseByUse(id, entryId) {
            _hit("released");
            if (site != b.site) _hit("released-cross-site");
            _syncCoins();
        } catch {}
    }

    function refund(uint256 i) external {
        if (ids.length == 0) return;
        uint256 id = ids[i % ids.length];
        vm.prank(bounties.bountyOf(id).poster);
        try bounties.refund(id) {
            _hit("refunded");
        } catch {}
    }

    /// @dev Settlement re-credits an entry to a listing of the other site (`creditEntry` rewrites its domain hash).
    function move(uint256 e, uint256 s) external {
        bytes32 entryId = entries[e % 3];
        (, bytes32 site,,) = settlement.entry(entryId);
        bytes32 to = sites[s % 2];
        if (site == to) return;
        settlement.setSite(entryId, to);
        _hit("moved");
    }

    // ─────────────────────────────────────────────── time
    function wait(uint256 dt) external {
        uint64 e0 = settlement.epoch();
        vm.warp(block.timestamp + bound(dt, 1, 2 days));
        vm.roll(block.number + 1);
        if (settlement.epoch() != e0) _hit("epoch-crossed");
    }

    // ─────────────────────────────────────────────── helpers and the liveness probe
    function _syncCoins() internal {
        for (uint256 i; i < 3; ++i) {
            if (coins[i] == address(0)) coins[i] = rc.coinOf(entries[i]);
        }
    }

    function _held(address coin, address who) internal view returns (uint256 t) {
        t = IERC20(coin).balanceOf(who);
        ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, who);
        for (uint256 i; i < lots.length; ++i) {
            t += lots[i].earning + lots[i].pending + lots[i].unstaking;
        }
    }

    /// @dev Every other wallet's lots (delay, readyAt, unstaking) hashed.
    function _snapOthers(address coin, address actor) internal view returns (bytes32 h) {
        for (uint256 i; i < actors.length; ++i) {
            if (actors[i] == actor) continue;
            ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, actors[i]);
            for (uint256 j; j < lots.length; ++j) {
                h = keccak256(abi.encode(h, actors[i], lots[j].delay, lots[j].readyAt, lots[j].unstaking));
            }
        }
    }

    function _checkOthers(address coin, address actor, bytes32 snap, string memory what) internal {
        if (_snapOthers(coin, actor) != snap) {
            exitLengthened = true;
            why = what;
        }
    }

    /// @notice Liveness of release by use: for every settled bounty, each entry with unreleased use on the bounty's site
    ///         can still be released, wherever it is now (`move` re-credits entries to the other site).
    function probeReleases() external {
        for (uint256 k; k < ids.length; ++k) {
            uint256 id = ids[k];
            ICoinBounties.Bounty memory b = bounties.bountyOf(id);
            if (!b.settled) continue;
            for (uint256 e; e < 3; ++e) {
                if (bounties.releasedFor(id, entries[e]) || bounties.useOf(id, entries[e]) == 0) continue;
                uint256 snapId = vm.snapshotState();
                try bounties.releaseByUse(id, entries[e]) {}
                catch (bytes memory reason) {
                    // An empty pool fill is the poster's; anything else (an underflow panic) blocks an earned share.
                    if (reason.length == 36 && bytes4(reason) == bytes4(keccak256("Panic(uint256)"))) {
                        releaseBlocked = true;
                        why = "an entry of the bounty's own site can no longer release its share";
                    }
                }
                vm.revertToState(snapId);
            }
        }
    }

    function idsLength() external view returns (uint256) {
        return ids.length;
    }

    function actorsLength() external view returns (uint256) {
        return actors.length;
    }

    function report() external view {
        string[28] memory keys = [
            "moved",
            "unstake-pending",
            "unstake-earning",
            "fees-earning",
            "released",
            "confirmed",
            "buy",
            "fill-left-soldout",
            "buy-graduated-soldout",
            "pool-buy",
            "buy-into-soldout-refused",
            "sell",
            "reopened",
            "graduation-broken",
            "graduated",
            "stake",
            "unstake",
            "unstake-epoch>0",
            "withdraw",
            "claim",
            "line",
            "parked",
            "completed",
            "completed-by-other",
            "fees-nobody-earning",
            "released-cross-site",
            "epoch-crossed",
            "settled"
        ];
        for (uint256 i; i < keys.length; ++i) {
            console.log(keys[i], hits[keccak256(bytes(keys[i]))]);
        }
    }

    function hit(string memory k) external view returns (uint256) {
        return hits[keccak256(bytes(k))];
    }
}

/// forge-config: default.invariant.runs = 32
/// forge-config: default.invariant.depth = 400
/// forge-config: default.invariant.fail-on-revert = false
contract PropertyStateMachineTest is StackBase {
    PSMHandler internal h;
    address[] internal actors;
    address[2] internal listers;
    bytes32[3] internal entries;
    address internal bob = makeAddr("bob");

    function setUp() public {
        _deployStack(_modelScale());
        settlement.setEpochSeconds(1 days);
        listers = [makeAddr("lister-A"), makeAddr("lister-B")];
        for (uint256 i; i < 4; ++i) {
            actors.push(makeAddr(string.concat("actor", vm.toString(i))));
        }
        entries = [keccak256("entry-A1"), keccak256("entry-A2"), keccak256("entry-B1")];
        _list(entries[0], listers[0], keccak256("site-A"));
        _list(entries[1], listers[0], keccak256("site-A"));
        _list(entries[2], listers[1], keccak256("site-B"));
        h = new PSMHandler(this, actors, listers, entries);
        h.wire(rc, stakes, fetch, bounties, unb, usdc, settlement, graduation, pool);
        _mintUnb(address(h), 1e15);
        // Two coins launched; the second entry of site A launches through a bounty confirmation.
        address c0 = _launch(listers[0], entries[0], 300);
        address c2 = _launch(listers[1], entries[2], 300);
        h.setCoin(0, c0);
        h.setCoin(2, c2);
        // Anyone may keep a site counting with a 1-wei bounty; do so for both sites, as an attacker or a busy market would.
        address opener = makeAddr("opener");
        _fundUnb(opener, 2);
        vm.startPrank(opener);
        bounties.post(keccak256("site-A"), 1, 0, uint64(_now() + 365 days));
        bounties.post(keccak256("site-B"), 1, 0, uint64(_now() + 365 days));
        vm.stopPrank();
        _warpBy(10 minutes);
        targetContract(address(h));
        bytes4[] memory sel = new bytes4[](22);
        sel[0] = h.buy.selector;
        sel[1] = h.sell.selector;
        sel[2] = h.breakGraduation.selector;
        sel[3] = h.graduate.selector;
        sel[4] = h.stake.selector;
        sel[5] = h.unstake.selector;
        sel[6] = h.withdraw.selector;
        sel[7] = h.claim.selector;
        sel[8] = h.setFetchDelay.selector;
        sel[9] = h.pay.selector;
        sel[10] = h.complete.selector;
        sel[11] = h.takeOwed.selector;
        sel[12] = h.poolFees.selector;
        sel[13] = h.post.selector;
        sel[14] = h.confirm.selector;
        sel[15] = h.settle.selector;
        sel[16] = h.release.selector;
        sel[17] = h.refund.selector;
        sel[18] = h.wait.selector;
        sel[19] = h.pay.selector; // lines twice as often
        sel[20] = h.probeReleases.selector;
        sel[21] = h.move.selector;
        targetSelector(FuzzSelector(address(h), sel));
    }

    function _coins() internal view returns (address[] memory cs) {
        cs = new address[](3);
        for (uint256 i; i < 3; ++i) {
            cs[i] = h.coins(i);
        }
    }

    /// @notice The fetch holds exactly what it owes: every parked buy and every contributor's due, no more, no less.
    function invariant_fetch_holds_exactly_parked_plus_owed() public view {
        uint256 sum = fetch.owedOf(listers[0]) + fetch.owedOf(listers[1]);
        address[] memory cs = _coins();
        for (uint256 i; i < 3; ++i) {
            address c = cs[i] == address(0) ? rc.predict(entries[i]) : cs[i];
            for (uint256 a; a < actors.length; ++a) {
                sum += fetch.parked(c, actors[a]);
            }
        }
        assertEq(fetch.accounted(), sum, "accounted != parked + owed");
        assertEq(usdc.balanceOf(address(fetch)), fetch.accounted(), "fetch USDC != accounted");
    }

    /// @notice Per token, the stakes contract can pay every claim and every exit at once.
    function invariant_stakes_solvent_per_token() public view {
        address[] memory cs = _coins();
        uint256 usdcOwed;
        uint256 unbOwed;
        for (uint256 i; i < 3; ++i) {
            address c = cs[i];
            if (c == address(0)) continue;
            uint256 coinsOwed;
            (uint256 wu, uint256 wc) = stakes.waitingOf(c);
            unbOwed += wu;
            coinsOwed += wc;
            for (uint256 a; a < actors.length + 2; ++a) {
                address w = a < actors.length ? actors[a] : listers[a - actors.length];
                (uint256 u, uint256 n, uint256 k) = stakes.owedOf(c, w);
                usdcOwed += u;
                unbOwed += n;
                coinsOwed += k;
                ICoinStakes.Lot[] memory lots = stakes.lotsOf(c, w);
                for (uint256 j; j < lots.length; ++j) {
                    coinsOwed += lots[j].earning + lots[j].pending + lots[j].unstaking;
                }
            }
            assertGe(IERC20(c).balanceOf(address(stakes)), coinsOwed, "stakes short of coins");
        }
        assertGe(usdc.balanceOf(address(stakes)), usdcOwed, "stakes short of USDC");
        assertGe(unb.balanceOf(address(stakes)), unbOwed, "stakes short of UNB");
    }

    /// @notice The book's earning total is exactly the checked wallets' earning coins (rolled as the views roll them),
    ///         and its staked total exactly every wallet's earning plus pending coins.
    function invariant_stake_books_match_lots() public view {
        address[] memory cs = _coins();
        for (uint256 i; i < 3; ++i) {
            address c = cs[i];
            if (c == address(0)) continue;
            uint256 earning;
            uint256 staked;
            for (uint256 a; a < actors.length + 2; ++a) {
                address w = a < actors.length ? actors[a] : listers[a - actors.length];
                ICoinStakes.Lot[] memory lots = stakes.lotsOf(c, w);
                uint256 e;
                for (uint256 j; j < lots.length; ++j) {
                    e += lots[j].earning;
                    staked += lots[j].earning + lots[j].pending;
                }
                if (stakes.checked(entries[i], w)) earning += e;
            }
            assertEq(stakes.totalStaked(c), staked, "totalStaked != lots");
            assertEq(stakes.earningOf(c), earning, "earningOf != checked lots' earning");
        }
    }

    /// @notice The bounty contract holds every bounty's unspent amount plus what posters may take back.
    function invariant_bounties_hold_amount_plus_refundable() public view {
        uint256 sum;
        uint256 n = bounties.bountyCount();
        for (uint256 id; id < n; ++id) {
            sum += bounties.bountyOf(id).amount + bounties.refundableOf(id);
        }
        assertEq(unb.balanceOf(address(bounties)), sum, "bounties UNB != amount + refundable");
    }

    /// @notice The curve holds at least every Trading or SoldOut curve's counted reserves plus the fees it owes.
    function invariant_curve_holds_its_reserves() public view {
        address[] memory cs = _coins();
        uint256 unbNeeded = rc.feesOf(platform);
        for (uint256 i; i < 3; ++i) {
            if (cs[i] == address(0)) continue;
            (CoinState s,, uint256 u, uint256 c) = rc.curveOf(cs[i]);
            if (s == CoinState.Trading || s == CoinState.SoldOut) {
                assertGe(IERC20(cs[i]).balanceOf(address(rc)), c, "curve short of coins");
                unbNeeded += u;
            }
        }
        assertGe(unb.balanceOf(address(rc)), unbNeeded, "curve short of UNB");
    }

    function invariant_no_exit_lengthened_or_coins_moved_for_another() public view {
        assertFalse(h.exitLengthened(), h.why());
        assertFalse(h.completedForOther(), h.why());
    }

    /// @notice Every share release by use earned stays releasable.
    function invariant_release_by_use_stays_live() public view {
        assertFalse(h.releaseBlocked(), h.why());
    }

    /// @notice Audit round 2 H-1: for every settled bounty, the use its entries can release adds up to exactly its
    ///         site's use, `useOf` summed over every entry, wherever each is now (`move` re-credits entries), is `useUsdc`,
    ///         so the shares never pass the reserve, and what is released so far never passes it either.
    function invariant_release_by_use_reads_only_the_bounty_site() public view {
        uint256 n = bounties.bountyCount();
        for (uint256 id; id < n; ++id) {
            ICoinBounties.Bounty memory b = bounties.bountyOf(id);
            if (!b.settled) continue;
            uint256 all;
            for (uint256 e; e < 3; ++e) {
                all += bounties.useOf(id, entries[e]);
            }
            assertEq(all, b.useUsdc, "the entries' use to release != the bounty's site use");
            assertLe(b.amount, b.reserved, "released more than reserved");
        }
    }

    function afterInvariant() public view {
        h.report();
    }
}
