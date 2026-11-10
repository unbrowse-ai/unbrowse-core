// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test} from "forge-std/Test.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {CoinStakes} from "../../src/coins/CoinStakes.sol";
import {CoinFetch} from "../../src/coins/CoinFetch.sol";
import {CoinBounties} from "../../src/coins/CoinBounties.sol";
import {CoinGraduation} from "../../src/coins/CoinGraduation.sol";
import {CoinState, ICoinStakes} from "../../src/coins/ICoins.sol";
import {RealStackBase} from "./utils/RealStackBase.sol";
import {MockSettlement} from "./utils/CoinsMocks.sol";
import {MockUnbPool, MockUSDC} from "./utils/StackMocks.sol";

/// @notice Drives the real deployment: curve and pool trades (through `RouteCoins` and straight at graduation), stakes,
///         unstakes, withdrawals, claims, Settlement's paid and failed lines, bounties and their releases, completed
///         buys, graduation, fee collection, price samples, waits, UNB-pool failures, and a stranger calling every
///         contract with random calldata. Around every action it records whether another wallet's holdings fell, another
///         wallet's lot was locked longer, or any UNB, USDC or coin left the accounts it knows of (only the stranger's own
///         can: it may name any address as a recipient).
contract RealStackHandler is Test {
    RouteCoins public rc;
    CoinStakes public stakes;
    CoinFetch public fetch;
    CoinBounties public bounties;
    CoinGraduation public grad;
    IPoolManager public manager;
    UNB public unb;
    MockUSDC public usdc;
    MockSettlement public settlement;
    MockUnbPool public pool;

    address[] public actors;
    bytes32[] public entries;
    address public stranger = makeAddr("stranger");
    address public platform;
    bytes32 public constant SITE = keccak256("site.example");
    uint64[3] private _delays = [uint64(1 hours), 1 days, 7 days];

    // The USDC books (`usdc_is_conserved`).
    uint256 public routeIn;
    uint256 public strangerUsdcIn;
    uint256 public stakesClaimed;
    uint256 public contributorsTook;
    uint256 public payouts;
    // What only the stranger may have sent where no one can see.
    uint256 public strangerFunded;
    uint256 public leakedUnb;
    bool public leakedByOthers;
    bool public holdingFell;
    bool public exitLengthened;
    string public what;
    mapping(bytes4 => uint256) public strangerHits;

    struct Snapshot {
        address[] coins;
        uint256[] holdings;
        ICoinStakes.Lot[][] lots;
        uint256 unknownUnb;
        uint256[] unknownCoins;
    }

    constructor(
        RouteCoins rc_,
        CoinStakes stakes_,
        CoinFetch fetch_,
        CoinBounties bounties_,
        CoinGraduation grad_,
        IPoolManager manager_,
        MockSettlement settlement_,
        MockUnbPool pool_,
        address platform_,
        address[] memory actors_,
        bytes32[] memory entries_
    ) {
        (rc, stakes, fetch, bounties, grad, manager) = (rc_, stakes_, fetch_, bounties_, grad_, manager_);
        (settlement, pool, platform, actors, entries) = (settlement_, pool_, platform_, actors_, entries_);
        unb = UNB(rc.UNB());
        usdc = MockUSDC(address(stakes.USDC()));
        for (uint256 i; i <= actors.length; ++i) {
            address a = i == actors.length ? stranger : actors[i];
            vm.startPrank(a);
            unb.approve(address(rc), type(uint256).max);
            unb.approve(address(bounties), type(uint256).max);
            unb.approve(address(grad), type(uint256).max);
            usdc.approve(address(stakes), type(uint256).max);
            vm.stopPrank();
        }
    }

    // ─────────────────────────────────────────────────────────────── trades

    function buy(uint256 a, uint256 c, uint256 amount) external {
        address who = _actor(a);
        address coin = _coin(c);
        if (coin == address(0)) return;
        amount = bound(amount, 1e15, 30_000_000 ether);
        unb.faucet(who, amount);
        Snapshot memory s = _snap();
        vm.prank(who);
        try rc.buy(coin, amount, 0, block.timestamp, who) {} catch {}
        _check(s, who, "buy");
    }

    function sell(uint256 a, uint256 c, uint256 share) external {
        address who = _actor(a);
        address coin = _coin(c);
        if (coin == address(0)) return;
        uint256 held = IERC20(coin).balanceOf(who);
        if (held == 0) return;
        vm.prank(who);
        IERC20(coin).approve(address(rc), held);
        Snapshot memory s = _snap();
        vm.prank(who);
        try rc.sell(coin, bound(share, 1, held), 0, block.timestamp, who) {} catch {}
        _check(s, who, "sell");
    }

    /// Straight at graduation's pool, not through `RouteCoins`.
    function poolTrade(uint256 a, uint256 c, uint256 amount, bool isBuy) external {
        address who = _actor(a);
        address coin = _coin(c);
        if (coin == address(0) || rc.stateOf(coin) != CoinState.Graduated) return;
        if (isBuy) {
            amount = bound(amount, 1e15, 10_000_000 ether);
            unb.faucet(who, amount);
        } else {
            uint256 held = IERC20(coin).balanceOf(who);
            if (held == 0) return;
            amount = bound(amount, 1, held);
            vm.prank(who);
            IERC20(coin).approve(address(grad), amount);
        }
        Snapshot memory s = _snap();
        vm.prank(who);
        if (isBuy) {
            try grad.buy(coin, amount, 0, block.timestamp, who) {} catch {}
        } else {
            try grad.sell(coin, amount, 0, block.timestamp, who) {} catch {}
        }
        _check(s, who, "poolTrade");
    }

    // ─────────────────────────────────────────────────────────────── stakes

    function stake(uint256 a, uint256 c, uint256 share, uint256 d) external {
        address who = _actor(a);
        address coin = _coin(c);
        if (coin == address(0)) return;
        uint256 held = IERC20(coin).balanceOf(who);
        if (held == 0) return;
        vm.prank(who);
        IERC20(coin).approve(address(stakes), held);
        Snapshot memory s = _snap();
        vm.prank(who);
        try stakes.stake(coin, bound(share, 1, held), _delays[d % 3]) {} catch {}
        _check(s, who, "stake");
    }

    function unstake(uint256 a, uint256 c, uint256 d, uint256 amount) external {
        address who = _actor(a);
        address coin = _coin(c);
        if (coin == address(0)) return;
        Snapshot memory s = _snap();
        vm.prank(who);
        try stakes.requestUnstake(coin, _delays[d % 3], bound(amount, 1, 100_000_000 ether)) {} catch {}
        _check(s, who, "unstake");
    }

    function withdraw(uint256 a, uint256 c, uint256 d) external {
        address who = _actor(a);
        address coin = _coin(c);
        if (coin == address(0)) return;
        Snapshot memory s = _snap();
        vm.prank(who);
        try stakes.withdraw(coin, _delays[d % 3]) {} catch {}
        _check(s, who, "withdraw");
    }

    function claim(uint256 a, uint256 c) external {
        address who = _actor(a);
        address coin = _coin(c);
        if (coin == address(0)) return;
        uint256 before = usdc.balanceOf(who);
        Snapshot memory s = _snap();
        vm.prank(who);
        try stakes.claim(coin) {
            stakesClaimed += usdc.balanceOf(who) - before;
        } catch {}
        _check(s, who, "claim");
    }

    function setFetchDelay(uint256 a, uint256 d) external {
        vm.prank(_actor(a));
        stakes.setFetchDelay(_delays[d % 3]);
    }

    // ─────────────────────────────────────────────────────────────── Settlement's lines

    function pay(uint256 a, uint256 e, uint256 srv, uint256 n) external {
        address payer = _actor(a);
        address server = _actor(srv);
        bytes32 entryId = entries[e % entries.length];
        n = bound(n, 1, 20);
        uint256 route = n * 650_000; // lines of 1 USDC; the route's 65%
        uint256 stakesBefore = usdc.balanceOf(address(stakes));
        Snapshot memory s = _snap();
        uint64 ep = settlement.epoch();
        vm.startPrank(address(settlement));
        bounties.onCountingLine(entryId, payer, n * 1e6);
        usdc.mint(address(fetch), route);
        fetch.onLine(entryId, payer, route);
        stakes.noteLine(entryId, payer, server, ep, true, true);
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

    // ─────────────────────────────────────────────────────────────── bounties

    function post(uint256 a, uint256 amount, uint256 lim) external {
        address who = _actor(a);
        amount = bound(amount, 1, 5_000_000 ether);
        unb.faucet(who, amount);
        // None, or a limit of twice or eight times the curve's opening price.
        uint256 limit = [uint256(0), 2 * 27_613_412_228_131_472, 8 * 27_613_412_228_131_472][lim % 3];
        Snapshot memory s = _snap();
        vm.prank(who);
        bounties.post(SITE, amount, limit, uint64(block.timestamp + 3 days));
        _check(s, who, "post");
        // Half the time the poster uses an entry of the site at once, so it may confirm.
        if (lim % 2 == 0) this.pay(a, lim >> 1, (a % actors.length) + 1, 1);
    }

    function confirm(uint256 b, uint256 e) external {
        uint256 n = bounties.bountyCount();
        if (n == 0) return;
        address who = bounties.bountyOf(b % n).poster;
        Snapshot memory s = _snap();
        vm.prank(who);
        try bounties.confirm(b % n, entries[e % entries.length], block.timestamp) {} catch {}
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

    // ─────────────────────────────────────────────────────────────── the fetch, graduation, the pool's record

    function completeBuy(uint256 a, uint256 c, uint256 p) external {
        address who = _actor(a);
        address coin = _coin(c);
        if (coin == address(0)) return;
        Snapshot memory s = _snap();
        vm.prank(who);
        try fetch.completeBuy(coin, _actor(p)) {} catch {}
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

    function graduate(uint256 a, uint256 c) external {
        address who = _actor(a);
        address coin = _coin(c);
        if (coin == address(0)) return;
        Snapshot memory s = _snap();
        vm.prank(who);
        try rc.graduate(coin) {} catch {}
        _check(s, who, "graduate");
    }

    function collect(uint256 a, uint256 c, bool samplePrice) external {
        address who = _actor(a);
        address coin = _coin(c);
        if (coin == address(0)) return;
        Snapshot memory s = _snap();
        vm.prank(who);
        if (samplePrice) {
            try grad.poke(coin) {} catch {}
            try fetch.poke(coin) {} catch {}
        } else {
            try grad.collectFees(coin) {} catch {}
        }
        _check(s, who, "collect");
    }

    function wait(uint256 dt) external {
        vm.warp(block.timestamp + bound(dt, 10 minutes, 2 days));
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

    // ─────────────────────────────────────────────────────────────── the stranger

    /// The stranger calls one of the contracts with one of its functions and random arguments (each a coin, a wallet,
    /// a small amount or raw noise), funded with UNB, USDC and coins of its own.
    function stranger_(uint256 t, uint256 sel, uint256 w0, uint256 w1, uint256 w2, uint256 w3, uint256 w4) external {
        unb.faucet(stranger, 1_000_000 ether);
        usdc.mint(stranger, 1_000e6);
        strangerFunded += 1_000_000 ether;
        (address target, bytes4 selector) = _strangerTarget(t, sel);
        // Half the calls are well formed (a coin, a small amount, no minimum, a live deadline, a known recipient);
        // the rest are noise in every word.
        bytes memory data = t % 2 == 1
            ? abi.encodePacked(selector, _formed(0, w0), _formed(1, w1), _formed(2, w2), _formed(3, w3), _formed(4, w4))
            : abi.encodePacked(selector, _word(w0), _word(w1), _word(w2), _word(w3), _word(w4));
        Snapshot memory s = _snap();
        uint256 usdcBefore = usdc.balanceOf(stranger);
        vm.prank(stranger);
        (bool ok,) = target.call(data);
        if (ok) ++strangerHits[selector];
        if (usdc.balanceOf(stranger) < usdcBefore) strangerUsdcIn += usdcBefore - usdc.balanceOf(stranger);
        _check(s, stranger, "stranger");
    }

    function _strangerTarget(uint256 t, uint256 sel) private view returns (address, bytes4) {
        bytes4[22] memory sels = [
            RouteCoins.launch.selector,
            RouteCoins.buy.selector,
            RouteCoins.sell.selector,
            RouteCoins.graduate.selector,
            RouteCoins.graduateFromTrade.selector,
            RouteCoins.withdrawFees.selector,
            CoinStakes.stake.selector,
            CoinStakes.stakeFor.selector,
            CoinStakes.requestUnstake.selector,
            CoinStakes.withdraw.selector,
            CoinStakes.noteLine.selector,
            CoinStakes.reportFailed.selector,
            CoinStakes.payHolders.selector,
            CoinStakes.addPoolFees.selector,
            CoinStakes.claim.selector,
            CoinFetch.onLine.selector,
            CoinFetch.completeBuy.selector,
            CoinFetch.buyFor.selector,
            CoinBounties.post.selector,
            CoinBounties.releaseByUse.selector,
            CoinGraduation.buy.selector,
            CoinGraduation.seed.selector
        ];
        uint256 i = sel % sels.length;
        address target = i < 6
            ? address(rc)
            : i < 15 ? address(stakes) : i < 18 ? address(fetch) : i < 20 ? address(bounties) : address(grad);
        // One call in eight goes to a random selector of a random contract.
        if (t % 8 == 0) {
            address[5] memory ts = [address(rc), address(stakes), address(fetch), address(bounties), address(grad)];
            return (ts[(t / 8) % 5], bytes4(uint32(t >> 8)));
        }
        return (target, sels[i]);
    }

    /// A word shaped for the `(coin, amount, least, deadline, to)` shape most entry points share.
    function _formed(uint256 position, uint256 w) private view returns (bytes32) {
        if (position == 0) return _word(w - (w % 5)); // a coin
        if (position == 1) return bytes32(1 + w % 1_000_000 ether); // an amount
        if (position == 2) return bytes32(0); // no minimum
        if (position == 3) return bytes32(block.timestamp + 1 hours); // a deadline
        return bytes32(uint256(uint160(w % 2 == 0 ? stranger : _actor(w)))); // a recipient
    }

    function _word(uint256 w) private view returns (bytes32) {
        uint256 kind = w % 5;
        if (kind == 0) {
            address c = _coin(w >> 8);
            return bytes32(uint256(uint160(c == address(0) ? address(rc) : c)));
        }
        if (kind == 1) return bytes32(uint256(uint160(_actor(w >> 8))));
        if (kind == 2) return bytes32((w >> 8) % 10_000_000 ether);
        if (kind == 3) return bytes32(block.timestamp + ((w >> 8) % 1 days));
        return bytes32(w);
    }

    // ─────────────────────────────────────────────────────────────── the checks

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

    /// Every account the suite knows of: the wallets, the stranger, the contracts, the PoolManager, the UNB pool, the
    /// fee recipient and Settlement.
    function known() public view returns (address[] memory k) {
        k = new address[](actors.length + 10);
        for (uint256 i; i < actors.length; ++i) {
            k[i] = actors[i];
        }
        uint256 j = actors.length;
        k[j++] = stranger;
        k[j++] = address(rc);
        k[j++] = address(stakes);
        k[j++] = address(fetch);
        k[j++] = address(bounties);
        k[j++] = address(grad);
        k[j++] = address(manager);
        k[j++] = address(pool);
        k[j++] = platform;
        k[j++] = address(settlement);
    }

    function unknownOf(IERC20 token) public view returns (uint256) {
        address[] memory k = known();
        uint256 sum;
        for (uint256 i; i < k.length; ++i) {
            sum += token.balanceOf(k[i]);
        }
        return token.totalSupply() - sum;
    }

    function holdingOf(address x) public view returns (uint256 h) {
        address[] memory coins = coinsNow();
        h = unb.balanceOf(x) + usdc.balanceOf(x) + fetch.owedOf(x);
        for (uint256 j; j < coins.length; ++j) {
            h += IERC20(coins[j]).balanceOf(x);
            (uint256 u, uint256 b, uint256 k) = stakes.owedOf(coins[j], x);
            h += u + b + k;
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
        s.unknownUnb = unknownOf(IERC20(address(unb)));
        s.unknownCoins = new uint256[](coins.length);
        for (uint256 j; j < coins.length; ++j) {
            s.unknownCoins[j] = unknownOf(IERC20(coins[j]));
        }
    }

    function _check(Snapshot memory s, address actor, string memory action) private {
        for (uint256 i; i < actors.length; ++i) {
            if (actors[i] == actor) continue;
            if (holdingOf(actors[i]) < s.holdings[i]) _flag(0, action);
            for (uint256 j; j < s.coins.length; ++j) {
                ICoinStakes.Lot[] memory before = s.lots[i * s.coins.length + j];
                for (uint256 l; l < before.length; ++l) {
                    ICoinStakes.Lot memory now_ = _lotOf(s.coins[j], actors[i], before[l].delay);
                    if (now_.readyAt > before[l].readyAt || now_.unstaking < before[l].unstaking) _flag(1, action);
                }
            }
        }
        // Tokens leave the known accounts only by the stranger naming an unknown recipient for its own.
        uint256 u = unknownOf(IERC20(address(unb)));
        if (u != s.unknownUnb) {
            if (actor != stranger || u < s.unknownUnb) _flag(2, action);
            else leakedUnb += u - s.unknownUnb;
        }
        for (uint256 j; j < s.coins.length; ++j) {
            uint256 uc = unknownOf(IERC20(s.coins[j]));
            if (uc != s.unknownCoins[j] && (actor != stranger || uc < s.unknownCoins[j])) _flag(2, action);
        }
        if (unknownOf(IERC20(address(usdc))) != 0) _flag(2, action);
    }

    function _flag(uint256 kind, string memory action) private {
        if (kind == 0) holdingFell = true;
        else if (kind == 1) exitLengthened = true;
        else leakedByOthers = true;
        what = action;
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
        return coins.length == 0 ? address(0) : coins[c % coins.length];
    }

    function actorCount() external view returns (uint256) {
        return actors.length;
    }
}

/// @notice The whole deployment's invariants, with the real graduation and v4 PoolManager (task item 6).
/// forge-config: default.invariant.runs = 32
/// forge-config: default.invariant.depth = 120
contract RealStackInvariantsTest is RealStackBase {
    RealStackHandler private h;
    address[] private _actors;
    bytes32[] private _entries;
    uint256 private _minted;

    function setUp() public {
        vm.warp(1_799_971_200);
        _deployReal();
        settlement.setEpochSeconds(1 days);
        for (uint256 i; i < 5; ++i) {
            _actors.push(makeAddr(string.concat("actor", vm.toString(i))));
        }
        _entries.push(keccak256("e1"));
        _entries.push(keccak256("e2"));
        _entries.push(keccak256("e3")); // no coin: its lines are owed to its contributor, until a bounty launches it
        bytes32 site = keccak256("site.example");
        for (uint256 i; i < 3; ++i) {
            settlement.setEntry(_entries[i], _actors[i % 2], true);
            settlement.setSite(_entries[i], site);
        }
        for (uint256 i; i < 2; ++i) {
            unb.faucet(_actors[i], 3_000_000 ether);
            vm.startPrank(_actors[i]);
            unb.approve(address(rc), type(uint256).max);
            rc.launch(_entries[i], 3_000_000 ether, 0, block.timestamp, _actors[i]);
            vm.stopPrank();
        }
        h = new RealStackHandler(
            rc, stakes, fetch, bounties, grad, manager, settlement, pool, platform, _actors, _entries
        );
        unb.transferOwnership(address(h));
        targetContract(address(h));
    }

    function _coins() private view returns (address[] memory) {
        return h.coinsNow();
    }

    /// The fetch holds exactly the USDC it owes, and never UNB or coins at rest.
    function invariant_the_fetch_holds_only_what_it_owes() public view {
        assertEq(usdc.balanceOf(address(fetch)), fetch.accounted());
        assertEq(unb.balanceOf(address(fetch)), 0);
        address[] memory cs = _coins();
        for (uint256 j; j < cs.length; ++j) {
            assertEq(IERC20(cs[j]).balanceOf(address(fetch)), 0);
        }
    }

    /// The model's `usdc_is_conserved`: every route share and every USDC the stranger paid stakers is in the stakes
    /// contract or claimed from it, in the UNB pool, held by the fetch, or taken by a contributor.
    function invariant_usdc_is_conserved() public view {
        assertEq(
            h.routeIn() + h.strangerUsdcIn(),
            usdc.balanceOf(address(stakes)) + h.stakesClaimed() + (pool.reserveUsdc() - POOL_USDC)
                + usdc.balanceOf(address(fetch)) + h.contributorsTook()
        );
    }

    /// The stakes contract holds what it owes holders plus rounding dust, in USDC, UNB and coins.
    function invariant_stakes_hold_what_they_owe_plus_dust() public view {
        address[] memory cs = _coins();
        uint256 owedUsdc;
        uint256 owedUnb;
        for (uint256 j; j < cs.length; ++j) {
            uint256 owedCoins;
            uint256 staked;
            for (uint256 i; i < _actors.length; ++i) {
                (uint256 u, uint256 b, uint256 k) = stakes.owedOf(cs[j], _actors[i]);
                (owedUsdc, owedUnb, owedCoins) = (owedUsdc + u, owedUnb + b, owedCoins + k);
                ICoinStakes.Lot[] memory lots = stakes.lotsOf(cs[j], _actors[i]);
                for (uint256 l; l < lots.length; ++l) {
                    staked += lots[l].earning + lots[l].pending;
                    owedCoins += lots[l].unstaking;
                }
            }
            (uint256 wu, uint256 wc) = stakes.waitingOf(cs[j]);
            owedUnb += wu;
            assertEq(stakes.totalStaked(cs[j]), staked);
            assertGe(IERC20(cs[j]).balanceOf(address(stakes)), staked + owedCoins + wc);
            assertLe(stakes.earningOf(cs[j]), staked);
            assertEq(IERC20(cs[j]).totalSupply(), SUPPLY);
        }
        assertGe(usdc.balanceOf(address(stakes)), owedUsdc);
        assertGe(unb.balanceOf(address(stakes)), owedUnb);
    }

    /// Bounties hold exactly every bounty's unspent amount and what posters may take back.
    function invariant_bounties_hold_exactly_what_they_owe() public view {
        uint256 owed;
        uint256 n = bounties.bountyCount();
        for (uint256 id; id < n; ++id) {
            owed += bounties.bountyOf(id).amount + bounties.refundableOf(id);
        }
        assertEq(unb.balanceOf(address(bounties)), owed);
    }

    /// `every_curve_can_pay_its_holders`, and the curve's UNB is its reserves and fees, to the unit.
    function invariant_every_curve_can_pay_its_holders() public view {
        address[] memory cs = _coins();
        uint256 inCurves;
        for (uint256 j; j < cs.length; ++j) {
            (CoinState s,, uint256 u, uint256 c) = rc.curveOf(cs[j]);
            inCurves += u;
            if (s != CoinState.Trading && s != CoinState.SoldOut) continue;
            uint256 out = SUPPLY - c;
            assertLe((u + VIRTUAL_UNB) * out / (c + rc.VIRTUAL_COINS() + out), u);
        }
        assertGe(unb.balanceOf(address(rc)), inCurves + rc.feesOf(platform));
    }

    /// The model's `the_lp_lock_is_never_withdrawn`: a graduated coin's position holds exactly the liquidity graduation
    /// added, whatever anyone traded, collected or called.
    function invariant_the_lp_lock_is_never_withdrawn() public view {
        address[] memory cs = _coins();
        for (uint256 j; j < cs.length; ++j) {
            (uint128 seeded,) = grad.seededOf(cs[j]);
            if (rc.stateOf(cs[j]) == CoinState.Graduated) {
                assertGt(seeded, 0);
                assertEq(grad.liquidityOf(cs[j]), seeded);
            } else {
                assertEq(seeded, 0);
            }
        }
    }

    /// Conservation across the curve, the pool and every contract: no action but the stranger's sends UNB, USDC or a
    /// coin anywhere the suite can't see, and the stranger only ever sends its own.
    function invariant_nothing_leaves_but_the_strangers_own() public view {
        assertFalse(h.leakedByOthers(), h.what());
        assertLe(h.leakedUnb(), h.strangerFunded());
        assertEq(h.unknownOf(IERC20(address(unb))), h.leakedUnb());
    }

    /// `no_holding_falls_by_anothers_act`.
    function invariant_no_holding_falls_by_anothers_act() public view {
        assertFalse(h.holdingFell(), h.what());
    }

    /// `no_exit_is_lengthened_by_anothers_act`.
    function invariant_no_exit_is_lengthened_by_anothers_act() public view {
        assertFalse(h.exitLengthened(), h.what());
    }
}
