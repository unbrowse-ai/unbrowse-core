// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {CoinStakes} from "../../src/coins/CoinStakes.sol";
import {CoinFetch} from "../../src/coins/CoinFetch.sol";
import {CoinBounties} from "../../src/coins/CoinBounties.sol";
import {CoinState, ICoinBounties, ICoinStakes} from "../../src/coins/ICoins.sol";
import {StackBase} from "./utils/StackBase.sol";
import {MockSettlement} from "./utils/CoinsMocks.sol";
import {MockUnbPool, MockUSDC} from "./utils/StackMocks.sol";

/// @notice Drives the four coin contracts at the model's numbers with five wallets: trades, stakes, unstakes,
///         withdrawals, claims, paid and failed lines (as Settlement), bounties and their releases, completed buys,
///         pool fees, waits and pool failures. Around every action it records whether any other wallet's holdings fell
///         or any other wallet's lot was locked longer (the model's `no_holding_falls_by_anothers_act` and
///         `no_exit_is_lengthened_by_anothers_act`), and keeps the USDC books the invariants check.
contract StackHandler is Test {
    RouteCoins public rc;
    CoinStakes public stakes;
    CoinFetch public fetch;
    CoinBounties public bounties;
    UNB public unb;
    MockUSDC public usdc;
    MockSettlement public settlement;
    MockUnbPool public pool;

    address[] public actors;
    bytes32[] public entries;
    bytes32 public constant SITE = keccak256("r1");
    uint64[3] private _delays = [uint64(1 hours), 1 days, 7 days];

    uint256 public routeIn; // USDC Settlement sent the fetch
    uint256 public stakesClaimed; // USDC holders took from the stakes contract
    uint256 public contributorsTook; // USDC contributors took from the fetch
    uint256 public payouts; // payouts that paid stake
    bool public holdingFell;
    bool public exitLengthened;
    /// A stake made for a wallet (`stakeFor`) moved some wallet's ready time, the wallet's own included.
    bool public stakeForMovedReadyAt;
    /// Stakes made for a wallet while some wallet had coins asked back.
    uint256 public stakeForsWhileUnstaking;
    /// Stakes made for a wallet that landed in its own lot while coins of that lot were asked back: the state the
    /// ready-time rule guards (audit K2-2). Every run must reach it (`StackInvariantsTest.afterInvariant`).
    uint256 public stakeForsIntoUnstakingLot;
    /// Requests to ask coins back that the stakes contract took.
    uint256 public unstakeOk;
    string public what;

    struct Snapshot {
        address[] coins;
        uint256[] holdings;
        ICoinStakes.Lot[][] lots;
    }

    constructor(
        RouteCoins rc_,
        CoinStakes stakes_,
        CoinFetch fetch_,
        CoinBounties bounties_,
        UNB unb_,
        MockUSDC usdc_,
        MockSettlement settlement_,
        MockUnbPool pool_,
        address[] memory actors_,
        bytes32[] memory entries_
    ) {
        (rc, stakes, fetch, bounties, unb, usdc) = (rc_, stakes_, fetch_, bounties_, unb_, usdc_);
        (settlement, pool) = (settlement_, pool_);
        (actors, entries) = (actors_, entries_);
        for (uint256 i; i < actors.length; ++i) {
            vm.startPrank(actors[i]);
            unb.approve(address(rc), type(uint256).max);
            unb.approve(address(bounties), type(uint256).max);
            vm.stopPrank();
        }
    }

    /// Every coin launched so far.
    function coinsNow() public view returns (address[] memory list) {
        uint256 n;
        address[] memory all = new address[](entries.length);
        for (uint256 i; i < entries.length; ++i) {
            address c = rc.coinOf(entries[i]);
            if (c != address(0)) all[n++] = c;
        }
        list = new address[](n);
        for (uint256 i; i < n; ++i) {
            list[i] = all[i];
        }
    }

    // ─────────────────────────────────────────────────────────────── actions

    function buy(uint256 a, uint256 c, uint256 amount) external {
        address who = _actor(a);
        address coin = _coin(c);
        amount = bound(amount, 1, 3000);
        unb.faucet(who, amount);
        Snapshot memory s = _snap();
        vm.prank(who);
        try rc.buy(coin, amount, 0, block.timestamp, who) {} catch {}
        _check(s, who, "buy");
    }

    function sell(uint256 a, uint256 c, uint256 share) external {
        address who = _actor(a);
        address coin = _coin(c);
        uint256 held = IERC20(coin).balanceOf(who);
        if (held == 0) return;
        vm.prank(who);
        IERC20(coin).approve(address(rc), held);
        Snapshot memory s = _snap();
        vm.prank(who);
        try rc.sell(coin, bound(share, 1, held), 0, block.timestamp, who) {} catch {}
        _check(s, who, "sell");
    }

    function stake(uint256 a, uint256 c, uint256 share, uint256 d) external {
        address who = _actor(a);
        address coin = _coin(c);
        uint256 held = IERC20(coin).balanceOf(who);
        if (held == 0) return;
        vm.prank(who);
        IERC20(coin).approve(address(stakes), held);
        Snapshot memory s = _snap();
        vm.prank(who);
        try stakes.stake(coin, bound(share, 1, held), _delays[d % 3]) {} catch {}
        _check(s, who, "stake");
    }

    /// The fetch or the bounties stake coins for a wallet (`stakeFor`), as a paid line's buy or a bounty's grant does,
    /// with coins an actor hands them. The stake lands in the wallet's lot of its own fetch delay; no wallet's ready time
    /// moves, the wallet's own included (`decide.no-bond-no-slash-11nov`). It goes to a wallet whose lot at its fetch
    /// delay has coins asked back whenever there is one, the case the rule is about (audit K2-2), and there are three
    /// doors into it, so a run of calls makes several.
    function stakeFor(uint256 src, uint256 a, uint256 c, uint256 share, uint256 via) external {
        _stakeFor(src, a, c, share, via);
    }

    function stakeForAgain(uint256 src, uint256 a, uint256 c, uint256 share, uint256 via) external {
        _stakeFor(src, a, c, share, via);
    }

    function stakeForOnceMore(uint256 src, uint256 a, uint256 c, uint256 share, uint256 via) external {
        _stakeFor(src, a, c, share, via);
    }

    function _stakeFor(uint256 src, uint256 a, uint256 c, uint256 share, uint256 via) private {
        address coin = _coin(c);
        (address who, uint64 delay, bool asked) = _unstakingAt(coin, a);
        address giver = _holderOf(coin, src);
        if (giver == address(0)) return;
        // The wallet points its fetch stake at its lot with coins asked back, as its owner may (`setFetchDelay`): a
        // stake for it then lands there, the case the rule is about.
        if (asked && stakes.fetchDelayOf(who) != delay) {
            vm.prank(who);
            stakes.setFetchDelay(delay);
        }
        uint256 amount = bound(share, 1, IERC20(coin).balanceOf(giver));
        address staker = via % 2 == 0 ? address(fetch) : address(bounties);
        bool into = _lotOf(coin, who, stakes.fetchDelayOf(who)).unstaking != 0;
        Snapshot memory s = _snap();
        vm.prank(giver);
        IERC20(coin).transfer(staker, amount);
        vm.startPrank(staker);
        IERC20(coin).approve(address(stakes), amount);
        try stakes.stakeFor(coin, who, amount) returns (bool staked) {
            if (staked && into) ++stakeForsIntoUnstakingLot;
        } catch {
            IERC20(coin).transfer(giver, amount);
        }
        IERC20(coin).approve(address(stakes), 0);
        vm.stopPrank();
        bool unstaking;
        for (uint256 i; i < actors.length; ++i) {
            for (uint256 j; j < s.coins.length; ++j) {
                ICoinStakes.Lot[] memory before = s.lots[i * s.coins.length + j];
                for (uint256 l; l < before.length; ++l) {
                    if (before[l].unstaking != 0) unstaking = true;
                    if (_lotOf(s.coins[j], actors[i], before[l].delay).readyAt != before[l].readyAt) {
                        stakeForMovedReadyAt = true;
                        what = "stakeFor";
                    }
                }
            }
        }
        if (unstaking) ++stakeForsWhileUnstaking;
        _check(s, giver, "stakeFor");
    }

    /// A wallet with coins of `coin` asked back from one of its lots, from `a` on, and that lot's delay; else `a`'s,
    /// with none.
    function _unstakingAt(address coin, uint256 a) private view returns (address, uint64, bool) {
        for (uint256 k; k < actors.length; ++k) {
            address w = actors[(a % actors.length + k) % actors.length];
            ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, w);
            for (uint256 l; l < lots.length; ++l) {
                if (lots[l].unstaking != 0) return (w, lots[l].delay, true);
            }
        }
        return (_actor(a), 0, false);
    }

    /// An actor holding coins of `coin`, from `src` on; none when nobody does.
    function _holderOf(address coin, uint256 src) private view returns (address) {
        for (uint256 k; k < actors.length; ++k) {
            address w = actors[(src % actors.length + k) % actors.length];
            if (IERC20(coin).balanceOf(w) != 0) return w;
        }
        return address(0);
    }

    /// A wallet asks back part of one of its lots, no more than the lot holds (audit K2-2: asking for more than any
    /// lot holds was refused every time, and no lot ever had coins asked back).
    function unstake(uint256 a, uint256 c, uint256 d, uint256 amount) external {
        address who = _actor(a);
        address coin = _coin(c);
        ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, who);
        if (lots.length == 0) return;
        ICoinStakes.Lot memory lot = lots[d % lots.length];
        uint256 held = lot.earning + lot.pending;
        if (held == 0) return;
        Snapshot memory s = _snap();
        vm.prank(who);
        try stakes.requestUnstake(coin, lot.delay, bound(amount, 1, held)) {
            ++unstakeOk;
        } catch {}
        _check(s, who, "unstake");
    }

    function withdraw(uint256 a, uint256 c, uint256 d) external {
        address who = _actor(a);
        Snapshot memory s = _snap();
        vm.prank(who);
        try stakes.withdraw(_coin(c), _delays[d % 3]) {} catch {}
        _check(s, who, "withdraw");
    }

    function claim(uint256 a, uint256 c) external {
        address who = _actor(a);
        uint256 before = usdc.balanceOf(who);
        Snapshot memory s = _snap();
        vm.prank(who);
        try stakes.claim(_coin(c)) {
            stakesClaimed += usdc.balanceOf(who) - before;
        } catch {}
        _check(s, who, "claim");
    }

    function setFetchDelay(uint256 a, uint256 d) external {
        vm.prank(_actor(a));
        stakes.setFetchDelay(_delays[d % 3]);
    }

    /// Settlement claims `n` counting passed lines of 100 the payer paid and `server` served.
    function pay(uint256 a, uint256 e, uint256 srv, uint256 n) external {
        address payer = _actor(a);
        address server = _actor(srv);
        bytes32 entryId = entries[e % entries.length];
        n = bound(n, 1, 10);
        uint256 route = n * 65;
        uint256 stakesBefore = usdc.balanceOf(address(stakes));
        Snapshot memory s = _snap();
        vm.startPrank(address(settlement));
        bounties.onCountingLine(entryId, payer, n * 100);
        usdc.mint(address(fetch), route);
        fetch.onLine(entryId, payer, route);
        stakes.noteLine(entryId, payer, server, settlement.epoch(), true, true);
        vm.stopPrank();
        routeIn += route;
        if (usdc.balanceOf(address(stakes)) > stakesBefore) ++payouts;
        _check(s, payer, "pay");
    }

    function fail(uint256 a, uint256 e) external {
        address payer = _actor(a);
        uint64 ep = settlement.epoch();
        Snapshot memory s = _snap();
        vm.prank(address(settlement));
        stakes.noteLine(entries[e % entries.length], payer, actors[0], ep, false, true);
        _check(s, payer, "fail");
    }

    function reportFailed(uint256 a, uint256 e) external {
        vm.prank(_actor(a));
        stakes.reportFailed(entries[e % entries.length]);
    }

    function post(uint256 a, uint256 amount, uint256 lim) external {
        address who = _actor(a);
        amount = bound(amount, 1, 3000);
        unb.faucet(who, amount);
        uint256 limit = [uint256(0), 5_522_684e9, 22_090_736e9][lim % 3]; // none, 2x and 8x the opening price
        Snapshot memory s = _snap();
        vm.prank(who);
        bounties.post(SITE, amount, limit, uint64(block.timestamp + 3 days));
        _check(s, who, "post");
    }

    /// The poster confirms (anyone else is refused, which the unit tests show).
    function confirm(uint256 b, uint256 e) external {
        uint256 n = bounties.bountyCount();
        if (n == 0) return;
        uint256 id = b % n;
        address who = bounties.bountyOf(id).poster;
        Snapshot memory s = _snap();
        vm.prank(who);
        try bounties.confirm(id, entries[e % entries.length], block.timestamp, type(uint256).max) {} catch {}
        _check(s, who, "confirm");
    }

    function settle(uint256 a, uint256 b) external {
        uint256 n = bounties.bountyCount();
        if (n == 0) return;
        address who = _actor(a);
        Snapshot memory s = _snap();
        vm.prank(who);
        try bounties.settle(b % n) {} catch {}
        _check(s, who, "settle");
    }

    function release(uint256 a, uint256 b, uint256 e) external {
        uint256 n = bounties.bountyCount();
        if (n == 0) return;
        address who = _actor(a);
        Snapshot memory s = _snap();
        vm.prank(who);
        try bounties.releaseByUse(b % n, entries[e % entries.length]) {} catch {}
        _check(s, who, "release");
    }

    function refund(uint256 b) external {
        uint256 n = bounties.bountyCount();
        if (n == 0) return;
        address who = bounties.bountyOf(b % n).poster;
        Snapshot memory s = _snap();
        vm.prank(who);
        try bounties.refund(b % n) {} catch {}
        _check(s, who, "refund");
    }

    function completeBuy(uint256 a, uint256 c, uint256 p) external {
        address who = _actor(a);
        Snapshot memory s = _snap();
        vm.prank(who);
        try fetch.completeBuy(_coin(c), _actor(p)) {} catch {}
        _check(s, who, "completeBuy");
    }

    function takeOwed(uint256 a) external {
        address who = _actor(a);
        uint256 owed = fetch.owedOf(who);
        if (owed == 0) return;
        vm.prank(who);
        fetch.withdraw();
        contributorsTook += owed;
    }

    function wait(uint256 dt) external {
        vm.warp(block.timestamp + bound(dt, 5 minutes, 2 days));
        vm.roll(block.number + 1);
    }

    function poolMode(uint256 m) external {
        pool.setMode(
            [
                MockUnbPool.Mode.Ok,
                MockUnbPool.Mode.Ok,
                MockUnbPool.Mode.Ok,
                MockUnbPool.Mode.Unsteady,
                MockUnbPool.Mode.Revert
            ][m % 5]
        );
    }

    // ─────────────────────────────────────────────────────────────── the griefing checks

    function _snap() private view returns (Snapshot memory s) {
        address[] memory coins = coinsNow();
        s.coins = coins;
        s.holdings = new uint256[](actors.length);
        s.lots = new ICoinStakes.Lot[][](actors.length * coins.length);
        for (uint256 i; i < actors.length; ++i) {
            s.holdings[i] = holdingOf(actors[i]);
            for (uint256 j; j < coins.length; ++j) {
                s.lots[i * coins.length + j] = stakes.lotsOf(coins[j], actors[i]);
            }
        }
    }

    /// What a wallet holds by quantity: UNB and USDC held; coins held, staked and asked back; what the stakes contract
    /// owes it; what the fetch owes it as a contributor; and what bounties hold for it to take back.
    function holdingOf(address x) public view returns (uint256 h) {
        address[] memory coins = coinsNow();
        h = unb.balanceOf(x) + usdc.balanceOf(x) + fetch.owedOf(x);
        for (uint256 j; j < coins.length; ++j) {
            h += IERC20(coins[j]).balanceOf(x);
            h += stakes.owedOf(coins[j], x);
            ICoinStakes.Lot[] memory lots = stakes.lotsOf(coins[j], x);
            for (uint256 l; l < lots.length; ++l) {
                h += lots[l].earning + lots[l].pending + lots[l].unstaking;
            }
        }
        uint256 n = bounties.bountyCount();
        for (uint256 id; id < n; ++id) {
            if (bounties.bountyOf(id).poster == x) h += bounties.refundableOf(id);
        }
    }

    function _check(Snapshot memory s, address actor, string memory action) private {
        for (uint256 i; i < actors.length; ++i) {
            if (actors[i] == actor) continue;
            if (holdingOf(actors[i]) < s.holdings[i]) {
                holdingFell = true;
                what = action;
            }
            for (uint256 j; j < s.coins.length; ++j) {
                ICoinStakes.Lot[] memory before = s.lots[i * s.coins.length + j];
                for (uint256 l; l < before.length; ++l) {
                    ICoinStakes.Lot memory now_ = _lotOf(s.coins[j], actors[i], before[l].delay);
                    if (now_.readyAt > before[l].readyAt || now_.unstaking < before[l].unstaking) {
                        exitLengthened = true;
                        what = action;
                    }
                }
            }
        }
    }

    function _lotOf(address coin, address who, uint64 delay) private view returns (ICoinStakes.Lot memory lot) {
        ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, who);
        for (uint256 i; i < lots.length; ++i) {
            if (lots[i].delay == delay) return lots[i];
        }
    }

    function _actor(uint256 a) private view returns (address) {
        return actors[a % actors.length];
    }

    function _coin(uint256 c) private view returns (address) {
        address[] memory coins = coinsNow();
        return coins[c % coins.length];
    }

    function actorCount() external view returns (uint256) {
        return actors.length;
    }
}

/// @notice Conservation and the griefing rules across `RouteCoins`, `CoinStakes`, `CoinFetch` and `CoinBounties`.
/// forge-config: default.invariant.runs = 64
/// forge-config: default.invariant.depth = 150
contract StackInvariantsTest is StackBase {
    StackHandler private h;
    address[] private _actors;
    bytes32[] private _entries;

    function setUp() public {
        vm.warp(1_799_971_200);
        // At the model's numbers each fetch moves a curve about 4%, so the 1% drift bound would park nearly every buy;
        // the bound has its own tests, and here it is opened so that buys, payouts and grants happen.
        Scale memory s = _modelScale();
        s.driftBps = 1000; // the most CoinFetch takes
        _deployStack(s);
        settlement.setEpochSeconds(1 days);
        for (uint256 i; i < 5; ++i) {
            _actors.push(makeAddr(string.concat("actor", vm.toString(i))));
        }
        _entries.push(keccak256("b1"));
        _entries.push(keccak256("b1n"));
        _entries.push(keccak256("b2"));
        _list(_entries[0], _actors[0], keccak256("r1"));
        _list(_entries[1], _actors[1], keccak256("r1"));
        _list(_entries[2], _actors[0], keccak256("r1")); // no coin: its lines are owed to its contributor
        _buy(_actors[2], _launch(_actors[0], _entries[0], 300), 3000);
        _buy(_actors[2], _launch(_actors[1], _entries[1], 30), 300);
        // A wallet with coins asked back, in each coin, from the start, in a lot of ten years' delay that no run waits
        // out: the state the ready-time rule guards (audit K2-2) is there in every run.
        for (uint256 i; i < 2; ++i) {
            address coin = rc.coinOf(_entries[i]);
            uint256 held = IERC20(coin).balanceOf(_actors[2]);
            uint64 delay = 3650 days;
            vm.startPrank(_actors[2]);
            IERC20(coin).approve(address(stakes), held / 2);
            stakes.stake(coin, held / 2, delay);
            stakes.requestUnstake(coin, delay, held / 4);
            vm.stopPrank();
        }
        h = new StackHandler(rc, stakes, fetch, bounties, unb, usdc, settlement, pool, _actors, _entries);
        unb.transferOwnership(address(h));
        targetContract(address(h));
    }

    /// The fetch holds exactly the USDC it owes (parked buys and contributors), and never UNB or coins at rest.
    function invariant_the_fetch_holds_only_what_it_owes() public view {
        address[] memory coinList = h.coinsNow();
        assertEq(usdc.balanceOf(address(fetch)), fetch.accounted());
        assertEq(unb.balanceOf(address(fetch)), 0);
        for (uint256 j; j < coinList.length; ++j) {
            assertEq(IERC20(coinList[j]).balanceOf(address(fetch)), 0);
        }
    }

    /// USDC conserved: every route share Settlement sent is in the stakes contract or claimed from it, in the UNB pool,
    /// held by the fetch, or taken by a contributor.
    function invariant_usdc_is_conserved() public view {
        uint256 inPool = pool.reserveUsdc() - scale.poolUsdc;
        assertEq(
            h.routeIn(),
            usdc.balanceOf(address(stakes)) + h.stakesClaimed() + inPool + usdc.balanceOf(address(fetch))
                + h.contributorsTook()
        );
    }

    /// The model's `usdc_is_conserved`: the stakes contract holds what it owes holders plus rounding dust, and the dust
    /// is under a unit per holder per payout.
    function invariant_stakes_hold_what_they_owe_plus_dust() public view {
        address[] memory coinList = h.coinsNow();
        uint256 owedUsdc;
        for (uint256 j; j < coinList.length; ++j) {
            for (uint256 i; i < _actors.length; ++i) {
                owedUsdc += stakes.owedOf(coinList[j], _actors[i]);
            }
        }
        uint256 held = usdc.balanceOf(address(stakes));
        assertGe(held, owedUsdc);
        assertLe(held - owedUsdc, (h.payouts() + 1) * _actors.length);
        assertEq(unb.balanceOf(address(stakes)), 0, "stake earns USDC only");
    }

    /// The model's `coin_supply_is_fixed`, and the stakes contract holding every coin it owes: staked and asked back;
    /// and the earning count never above what is staked.
    function invariant_coin_supply_is_fixed_and_stakes_hold_theircoinList() public view {
        address[] memory coinList = h.coinsNow();
        for (uint256 j; j < coinList.length; ++j) {
            IERC20 c = IERC20(coinList[j]);
            assertEq(c.totalSupply(), scale.supply);
            uint256 staked;
            uint256 owed;
            for (uint256 i; i < _actors.length; ++i) {
                ICoinStakes.Lot[] memory lots = stakes.lotsOf(coinList[j], _actors[i]);
                for (uint256 l; l < lots.length; ++l) {
                    staked += lots[l].earning + lots[l].pending;
                    owed += lots[l].unstaking;
                }
            }
            assertEq(stakes.totalStaked(coinList[j]), staked);
            assertGe(c.balanceOf(address(stakes)), staked + owed);
            assertLe(stakes.earningOf(coinList[j]), staked);
        }
    }

    /// A bounty never launches a coin (PR #549 review item 2): the entry no contributor launches stays coinless, however
    /// often it is confirmed or released by use.
    function invariant_a_bounty_never_launches_a_coin() public view {
        assertEq(rc.coinOf(_entries[2]), address(0), "a bounty launched a coin");
    }

    /// The bounty contract holds exactly the UNB of every bounty's unspent amount and what posters may take back.
    function invariant_bounties_hold_exactly_what_they_owe() public view {
        uint256 owed;
        uint256 n = bounties.bountyCount();
        for (uint256 id; id < n; ++id) {
            owed += bounties.bountyOf(id).amount + bounties.refundableOf(id);
        }
        assertEq(unb.balanceOf(address(bounties)), owed);
    }

    /// The model's `every_curve_can_pay_its_holders`, with the fetch and bounties buying on the curves.
    function invariant_every_curve_can_pay_its_holders() public view {
        address[] memory coinList = h.coinsNow();
        for (uint256 j; j < coinList.length; ++j) {
            assertEq(uint8(rc.stateOf(coinList[j])), uint8(CoinState.Trading));
            (uint256 u, uint256 c) = _reserves(coinList[j]);
            uint256 out = scale.supply - c;
            assertLe((u + scale.virtualUnb) * out / (c + out), u);
        }
    }

    /// The model's `no_holding_falls_by_anothers_act`: no action by one wallet lowers what another holds.
    function invariant_no_holding_falls_by_anothers_act() public view {
        assertFalse(h.holdingFell(), h.what());
    }

    /// The model's `no_exit_is_lengthened_by_anothers_act` (which fails in the model, through a bounty's grant): here
    /// no action by one wallet moves another's lot's clock or takes back what it asked back.
    function invariant_no_exit_is_lengthened_by_anothers_act() public view {
        assertFalse(h.exitLengthened(), h.what());
    }

    /// A stake for a wallet (`stakeFor`, by a paid line's buy or a bounty's grant) lands in the wallet's lot of its own
    /// fetch delay and never moves the ready time of coins already asked back, the wallet's own or any other's
    /// (`decide.no-bond-no-slash-11nov`, MATCH-PLAN row): nobody lengthens another's exit by staking for it.
    function invariant_a_stake_for_never_moves_another_wallets_ready_at() public view {
        assertFalse(h.stakeForMovedReadyAt(), h.what());
    }

    /// Every run reaches the state the invariant above guards (audit K2-2): a stake made for a wallet landed in its own
    /// lot while coins of that lot were asked back. A run that never got there proves nothing, and fails.
    function afterInvariant() public view {
        assertGt(h.stakeForsIntoUnstakingLot(), 0, "no stake-for landed in a lot with coins asked back");
    }

    /// The path the invariant guards, once by hand: a wallet asks back coins of its lot at its fetch delay, then the
    /// fetch and the bounties each stake more for it into that very lot. The coins asked back keep their ready time.
    function test_a_stake_for_into_an_unstaking_lot_keeps_its_ready_at() public {
        address who = _actors[2];
        address coin = rc.coinOf(_entries[0]);
        uint64 delay = stakes.fetchDelayOf(who);
        uint256 held = IERC20(coin).balanceOf(who);
        vm.startPrank(who);
        IERC20(coin).approve(address(stakes), held);
        stakes.stake(coin, held / 2, delay);
        stakes.requestUnstake(coin, delay, held / 4);
        vm.stopPrank();
        uint64 ready = _readyAt(coin, who, delay);
        assertGt(ready, 0, "coins asked back");
        address[2] memory stakers = [address(fetch), address(bounties)];
        for (uint256 i; i < 2; ++i) {
            vm.warp(block.timestamp + 1 hours);
            vm.prank(who);
            IERC20(coin).transfer(stakers[i], 10);
            vm.startPrank(stakers[i]);
            IERC20(coin).approve(address(stakes), 10);
            assertTrue(stakes.stakeFor(coin, who, 10), "staked into the wallet's lot");
            vm.stopPrank();
            assertEq(_readyAt(coin, who, delay), ready, "the ready time stands");
        }
    }

    function _readyAt(address coin, address who, uint64 delay) private view returns (uint64) {
        ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, who);
        for (uint256 i; i < lots.length; ++i) {
            if (lots[i].delay == delay) return lots[i].readyAt;
        }
        return 0;
    }
}
