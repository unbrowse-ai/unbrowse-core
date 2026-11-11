// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {Test, Vm} from "forge-std/Test.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IPoolManager} from "@uniswap/v4-core/src/interfaces/IPoolManager.sol";
import {PoolId} from "@uniswap/v4-core/src/types/PoolId.sol";
import {StateLibrary} from "@uniswap/v4-core/src/libraries/StateLibrary.sol";
import {FullMath} from "@uniswap/v4-core/src/libraries/FullMath.sol";
import {UNB} from "../../src/lean/UNB.sol";
import {RouteCoins} from "../../src/coins/RouteCoins.sol";
import {CoinStakes} from "../../src/coins/CoinStakes.sol";
import {CoinFetch} from "../../src/coins/CoinFetch.sol";
import {CoinBounties} from "../../src/coins/CoinBounties.sol";
import {CoinGraduation} from "../../src/coins/CoinGraduation.sol";
import {CoinInitGuardHook} from "../../src/coins/CoinInitGuardHook.sol";
import {CoinState, ICoinBounties, ICoinGraduation, ICoinSettlement, ICoinStakes} from "../../src/coins/ICoins.sol";
import {QuintSettlement, QuintUnbPool, QuintUSDC} from "./utils/QuintMocks.sol";

/// @notice Replays a trace of the Quint model (`spec/coins/coins.qnt`, module `coins_current`; fixtures written by
///         `spec/coins/traces.sh` through `itf-to-steps.mjs`) against the real contract set, and after every step
///         compares the chain with what the model says it holds.
///
///         The set is the real one (`RealStackBase`'s): v4-core's PoolManager from `out/v4`, `RouteCoins`,
///         `CoinStakes`, `CoinFetch`, `CoinBounties` and `CoinGraduation` with its hook; Settlement and UNB's pool are
///         the model's (`QuintMocks`). It is deployed at the model's own numbers (supply 1,000,000, curve share 78%,
///         virtual UNB 3,000, fee 1%, snipe 50% over 5 minutes), so one base unit is one model unit; a model minute is
///         60 s and a model epoch (1,440 minutes) is Settlement's day. The fetch's window is the least the contract
///         takes (the snipe window, 300 s) and its drift bound the widest (10%), the settings that park the fewest
///         fetches; every exit delay and the fetch delay are the model's.
///
///         Each step's expected rows (`code, a, b, c, value`; see `itf-to-steps.mjs`) are read from the contracts and
///         compared exactly, unless a named departure (`Departure`) covers the difference. Every departure is the
///         contracts' documented behaviour (`src/coins/README.md`, "Where this departs from the spec or the model") or
///         a property of v4's arithmetic, stated with its bound; a difference it covers is recorded in `departures`,
///         and a difference nothing covers fails with the step, the field, and both numbers. A departure that sends the
///         contracts down another path than the model's (a parked fetch, a limit filled differently) ends the replay at
///         that step, recorded in `stoppedBy`: what follows is no longer the same trace.
abstract contract QuintCoinsReplay is Test {
    using StateLibrary for IPoolManager;

    // ─────────────────────────────────────────────── the model's numbers

    uint256 internal constant M_SUPPLY = 1_000_000;
    uint256 internal constant M_VIRTUAL_UNB = 3000;
    uint256 internal constant START = 1_800_000_000;
    uint256 internal constant MINUTE = 60;
    string internal constant POOL_MANAGER_ARTIFACT = "out/v4/PoolManager.sol/PoolManager.json";
    /// @dev The model's opening balances (`UNB0`, `USDC_EACH`, `SWAP_USDC0`).
    uint256 internal constant USDC_EACH = 100_000;
    uint256 internal constant SWAP_USDC0 = 100_000;
    uint256 internal constant SWAP_UNB0 = 100_000;
    /// @dev `fees.contributor` and `fees.website` (the route's 65%, the site's 30%; the burn takes the rest).
    uint256 internal constant ROUTE_BPS = 6500;
    uint256 internal constant SITE_BPS = 3000;

    // Accounts and keys, as `itf-to-steps.mjs` numbers them.
    uint256 internal constant N_WALLETS = 7;
    uint256 internal constant PLATFORM = 7;
    uint256 internal constant BURNED = 8;
    uint256 internal constant BOUNTIES = 9;
    uint256 internal constant STAKES = 10;
    uint256 internal constant SWAP = 11;
    uint256 internal constant WEBSITE = 12;
    uint256 internal constant BURN_BUFFER = 13;
    uint256 internal constant BONDS = 14;

    // ─────────────────────────────────────────────── departures

    /// @dev The contracts graduate inside the buy that sells the curve out (`RouteCoins._tryGraduate`); the model's
    ///      `graduate` is a separate step. Between the two the model's curve holds what the contracts' pool was seeded
    ///      with: compared against the seed, exactly; the pool and the graduated flag are compared from the model's
    ///      `graduate` on.
    string internal constant D_GRADUATES_IN_THE_FILL = "graduates in the filling buy";
    /// @dev The pool is v4's: a full-range position of floored liquidity at a square-root price, opened at the curve's
    ///      last price where the model opens at U/H (0.002% apart at these units). Its reserves, fees, and the trades
    ///      against it round differently from the model's integer constant product: 4 units at the seed, 3 more per
    ///      trade, carried to the trader's balance and to the fees the stakers are owed.
    string internal constant D_V4_POOL = "v4 pool rounding";
    /// @dev Holders are paid through a running sum (`CoinStakes`, scaled 1e36) where the model floors each holder's
    ///      share: a holder is owed at most one unit less per payout; the stakes contract holds the same total.
    string internal constant D_RUNNING_SUM = "running-sum rounding";
    /// @dev The contracts pay by pull where the model pushes: the trade fee accrues to the fee recipient (compared as
    ///      accrued plus withdrawn); a bounty's unfilled UNB and the fetch's contributor fallback are pulled by the
    ///      replay in the same step. Exact.
    string internal constant D_PULL = "pull, completed in the step";
    /// @dev The model's latest-passed flag starts true; the contracts' is unset until a counting line notes it, and a
    ///      passed line that doesn't count leaves it alone (README departure 10). Compared once a counting line has
    ///      noted it, and not across a non-counting passed line.
    string internal constant D_LATEST_PASSED = "latest-passed: unset, and non-counting lines";
    /// @dev Unstaking: the contracts keep one clock per lot, the model one per wallet at its longest delay. At the
    ///      model's withdrawal every lot it came from is ready; exact.
    string internal constant D_LOT_CLOCKS = "per-lot exit clocks";
    /// @dev README departure 7: a fetch on a coin that traded within the price window, or whose price ran ahead of it,
    ///      parks the USDC; the model's fetch buys at once. The replay completes the parked buy (`completeBuy`, which
    ///      anyone may call) at the first later step the contracts allow it, before that step's action; meanwhile the
    ///      rows that buy changes (the coin's curve or pool, the payer's coins and lot, the stakes contract's coins,
    ///      UNB's pool, the trade fee) are not compared, and from the completion on everything is, exactly. It is equal
    ///      only if nothing moved the coin's price or UNB's pool in between, the model's buy paid no snipe tax, and the
    ///      epoch did not turn: otherwise the trace stops (`D_FETCH_DIVERGES`).
    string internal constant D_FETCH_PARKS = "fetch parks under the price window; completed at the next step allowed";
    string internal constant D_FETCH_DIVERGES =
        "fetch parks under the price window; the coin moved before it could complete";
    /// @dev README departure 12: a limited bounty fills the most coins within its limit on the curve, where the model
    ///      takes the largest of the whole, a half … a sixteenth. The trace stops when the two differ.
    string internal constant D_LIMIT_FILL = "limit fill on the curve";
    /// @dev README departure 13: release by use converts its 5% at the pool's steady quote, the model at spot. The
    ///      trace stops when the two differ.
    string internal constant D_RELEASE_QUOTE = "release by use at the steady quote";
    /// @dev README departure 11: a release by use counts no line from the entry contributor's own party; the model
    ///      counts every wallet's. The trace stops when that changes what is released.
    string internal constant D_OWN_USE = "release by use skips the contributor's own lines";
    /// @dev FINDING (the model): its clock is minutes, and it counts a bounty's use as every counted line at or after
    ///      the posting minute (`bountyUsdc`: `r.t >= b.postedAt`) and lets a poster confirm on a passed line at or
    ///      after it (`lastPassAt >= postedAt`). So a line claimed earlier in the same minute as the post counts. The
    ///      contracts count only lines made while the bounty is open, as `coin.bounty-by-use` ("since posting") says,
    ///      and refuse such a confirm (`NotUsedByPoster`). The trace stops there, with the numbers.
    string internal constant F_SAME_MINUTE_USE = "FINDING (model): a line made before the post, in its minute, counts";
    /// @dev FINDING (the contracts): `CoinBounties._useOf` counts a bounty's use as
    ///      `upperLookupRecent(deadline) - upperLookupRecent(postedAt)`, the half-open window (postedAt, deadline], so
    ///      a counted line made after the post but in the same second never counts for release by use. The model and
    ///      `coin.bounty-by-use` ("since posting") count it. The trace stops there, with the numbers.
    string internal constant F_POSTING_SECOND = "FINDING (contracts): release by use skips lines in the posting second";
    /// @dev A fetch on a coin sold out and not yet graduated: the model pays the lister (the coin waits), the contracts
    ///      have graduated it in the filling buy and buy in the pool. The trace stops there.
    string internal constant D_SOLD_OUT_FETCH = "fetch on a sold-out coin";

    // ─────────────────────────────────────────────── the deployment

    IPoolManager internal manager;
    UNB internal unb;
    QuintUSDC internal usdc;
    QuintSettlement internal settlement;
    QuintUnbPool internal pool;
    RouteCoins internal rc;
    CoinStakes internal stakes;
    CoinFetch internal fetch;
    CoinBounties internal bounties;
    CoinGraduation internal grad;
    address[15] internal accounts;
    uint256 internal minted;

    // ─────────────────────────────────────────────── the replay's books

    struct Step {
        string kind;
        string who;
        string entry;
        string key;
        string note;
        uint256 n;
        uint256 time;
        int256[] args;
        int256[] expect;
    }

    uint256[5] internal price;
    bool[5] internal modelGraduated;
    bool[5] internal seeded;
    uint256[5] internal seedUnb;
    uint256[5] internal seedCoins;
    uint256[5] internal poolSlack;
    mapping(bytes32 field => uint256) internal slack;
    mapping(bytes32 field => string) internal slackWhy;
    mapping(bytes32 pair => bool) internal noted;
    mapping(bytes32 pair => bool) internal uncountedPass;
    mapping(uint256 bounty => bool) internal released;
    string[] internal departures;
    mapping(bytes32 => bool) internal departureSeen;
    /// @dev By departure, the largest difference between the model and the contracts it covered.
    mapping(bytes32 departure => uint256) internal largestUnder;
    string internal stoppedBy;
    uint256 internal stoppedAt;
    uint256 internal steps;
    uint256 internal compared;

    // ─────────────────────────────────────────────── the replay

    /// @notice Deploys the set, replays `json`'s steps, and compares after each. Returns how many steps ran.
    function replay(string memory json) internal returns (uint256) {
        _deploy();
        steps = vm.parseJsonUint(json, ".count");
        for (uint256 i; i < steps; ++i) {
            Step memory s = _read(json, i);
            vm.warp(START + s.time * MINUTE);
            vm.roll(block.number + 1);
            if (i > 0 && pending.active) _completePending(i, s);
            if (bytes(stoppedBy).length != 0) {
                stoppedAt = i;
                return i;
            }
            if (i > 0) _act(i, s);
            if (bytes(stoppedBy).length != 0) {
                stoppedAt = i;
                return i;
            }
            _compare(i, s);
        }
        return steps;
    }

    function _read(string memory json, uint256 i) private pure returns (Step memory s) {
        string memory p = string.concat(".steps[", vm.toString(i), "]");
        s.kind = vm.parseJsonString(json, string.concat(p, ".kind"));
        s.who = vm.parseJsonString(json, string.concat(p, ".who"));
        s.entry = vm.parseJsonString(json, string.concat(p, ".entry"));
        s.key = vm.parseJsonString(json, string.concat(p, ".key"));
        s.note = vm.parseJsonString(json, string.concat(p, ".note"));
        s.n = vm.parseJsonUint(json, string.concat(p, ".n"));
        s.time = vm.parseJsonUint(json, string.concat(p, ".time"));
        s.args = vm.parseJsonIntArray(json, string.concat(p, ".args"));
        s.expect = vm.parseJsonIntArray(json, string.concat(p, ".expect"));
    }

    // ─────────────────────────────────────────────── deploying at the model's numbers

    function _deploy() private {
        manager = IPoolManager(deployCode(POOL_MANAGER_ARTIFACT, abi.encode(address(this))));
        unb = new UNB();
        usdc = new QuintUSDC();
        settlement = new QuintSettlement(START);
        pool = new QuintUnbPool(IERC20(address(usdc)), IERC20(address(unb)));
        for (uint256 i; i < N_WALLETS; ++i) {
            accounts[i] = makeAddr(string.concat("quint ", _walletName(i)));
        }
        accounts[PLATFORM] = makeAddr("quint platform");
        accounts[WEBSITE] = makeAddr("quint website");
        accounts[BURN_BUFFER] = makeAddr("quint burn buffer");
        accounts[BONDS] = makeAddr("quint bonds");
        accounts[SWAP] = address(pool);
        uint256 n = vm.getNonce(address(this));
        address stakesAt = vm.computeCreateAddress(address(this), n + 1);
        address fetchAt = vm.computeCreateAddress(address(this), n + 2);
        address bountiesAt = vm.computeCreateAddress(address(this), n + 3);
        address gradAt = vm.computeCreateAddress(address(this), n + 4);
        rc = new RouteCoins(
            RouteCoins.Config({
                unb: IERC20(address(unb)),
                settlement: ICoinSettlement(address(settlement)),
                bounties: bountiesAt,
                feeRecipient: accounts[PLATFORM],
                graduation: ICoinGraduation(gradAt),
                graduationGas: 700_000,
                supply: M_SUPPLY,
                curveShareBps: 7800,
                virtualUnb: M_VIRTUAL_UNB,
                tradeFeeBps: 100,
                snipeStartBps: 5000,
                snipeWindow: 5 * MINUTE
            })
        );
        stakes = new CoinStakes(rc, IERC20(address(usdc)), settlement, fetchAt, 1440 * uint64(MINUTE));
        fetch = new CoinFetch(
            CoinFetch.Config(settlement, rc, stakes, pool, IERC20(address(usdc)), 1_500_000, 1000, 5 * MINUTE)
        );
        bounties = new CoinBounties(rc, stakes, settlement, pool, 5000, 500);
        grad = new CoinGraduation(
            CoinGraduation.Config({
                poolManager: manager,
                routeCoins: rc,
                stakes: ICoinStakes(address(stakes)),
                lpFee: 10_000,
                tickSpacing: 200,
                observeStepBps: 100,
                hookSalt: _mineHookSalt(gradAt, address(manager))
            })
        );
        require(address(stakes) == stakesAt && address(grad) == gradAt && address(bounties) == bountiesAt, "wiring");
        accounts[STAKES] = address(stakes);
        accounts[BOUNTIES] = address(bounties);

        // The model's world0: UNB0, USDC_EACH each, the swap pool, and b1 listed by L, b3 by S, at 100.
        uint256[7] memory unb0 = [uint256(12_000), 300, 300, 300, 3000, 300, 9000];
        for (uint256 i; i < N_WALLETS; ++i) {
            _mintUnb(accounts[i], unb0[i]);
            usdc.mint(accounts[i], USDC_EACH);
            vm.startPrank(accounts[i]);
            unb.approve(address(rc), type(uint256).max);
            unb.approve(address(bounties), type(uint256).max);
            unb.approve(address(pool), type(uint256).max);
            usdc.approve(address(pool), type(uint256).max);
            vm.stopPrank();
        }
        _mintUnb(address(pool), SWAP_UNB0);
        usdc.mint(address(pool), SWAP_USDC0);
        _list(0, 3, 100); // b1, L
        _list(3, 5, 100); // b3, S
    }

    function _mintUnb(address to, uint256 amount) private {
        unb.faucet(to, amount);
        minted += amount;
    }

    function _list(uint256 e, uint256 lister, uint256 p) private {
        price[e] = p;
        settlement.setEntry(_entryId(e), accounts[lister], _site(_routeOf(e)), p, true);
    }

    // ─────────────────────────────────────────────── each model step on the chain

    function _act(uint256 i, Step memory s) private {
        bytes32 k = keccak256(bytes(s.kind));
        int256[] memory a = s.args;
        vm.recordLogs();
        if (k == keccak256("list")) {
            if (a[3] == 1) _list(uint256(a[0]), uint256(a[1]), uint256(a[2]));
        } else if (k == keccak256("launch")) {
            uint256 e = _contentIndex(s.entry);
            vm.prank(_wallet(s.who));
            rc.launch(_entryId(e), uint256(a[0]), 0, block.timestamp, _wallet(s.who));
        } else if (k == keccak256("buy")) {
            (address coin, address w) = (_coin(s.key), _wallet(s.who));
            vm.prank(w);
            rc.buy(coin, uint256(a[0]), 0, block.timestamp, w);
        } else if (k == keccak256("sell")) {
            _sell(s.who, s.key, uint256(a[0]));
        } else if (k == keccak256("graduate")) {
            _graduate(s.key);
        } else if (k == keccak256("poolBuy")) {
            _poolTrade(s.who, s.key);
            (address coin, address w) = (_coin(s.key), _wallet(s.who));
            vm.prank(w);
            rc.buy(coin, uint256(a[0]), 0, block.timestamp, w);
        } else if (k == keccak256("poolSell")) {
            _poolTrade(s.who, s.key);
            _sell(s.who, s.key, uint256(a[0]));
        } else if (k == keccak256("collect")) {
            _collect(s.key);
        } else if (k == keccak256("stake")) {
            address w = _wallet(s.who);
            address coin = _coin(s.key);
            vm.startPrank(w);
            IERC20(coin).approve(address(stakes), uint256(a[0]));
            stakes.stake(coin, uint256(a[0]), uint64(uint256(a[1]) * MINUTE));
            vm.stopPrank();
        } else if (k == keccak256("unstake")) {
            (address coin, address w) = (_coin(s.key), _wallet(s.who));
            for (uint256 j; j + 1 < a.length; j += 2) {
                vm.prank(w);
                stakes.requestUnstake(coin, uint64(uint256(a[j]) * MINUTE), uint256(a[j + 1]));
            }
        } else if (k == keccak256("withdraw")) {
            _withdraw(s.who, s.key);
        } else if (k == keccak256("claim")) {
            _claim(s.who, s.key);
        } else if (
            k == keccak256("pay") || k == keccak256("pick") || k == keccak256("qualify") || k == keccak256("falseFail")
        ) {
            for (uint256 j; j + 5 < a.length; j += 6) {
                _lines(
                    i,
                    s,
                    uint256(a[j]),
                    uint256(a[j + 1]),
                    uint256(a[j + 2]),
                    a[j + 3] == 1,
                    a[j + 4] == 1,
                    a[j + 5] == 1
                );
                if (bytes(stoppedBy).length != 0) return;
            }
        } else if (k == keccak256("post")) {
            vm.prank(_wallet(s.who));
            uint256 id = bounties.post(
                _site(uint256(a[0])), uint256(a[1]), uint256(a[3]) * 1e9, uint64(START + uint256(a[2]) * MINUTE)
            );
            postStep[id] = i;
        } else if (k == keccak256("approve")) {
            _approve(i, s);
        } else if (k == keccak256("settle")) {
            _settle(i, s);
        } else if (k == keccak256("transfer")) {
            address from = _wallet(s.who);
            address to = accounts[uint256(a[0])];
            if (a[1] > 0) {
                address coin = _coin(s.key);
                vm.prank(from);
                IERC20(coin).transfer(to, uint256(a[1]));
            }
            if (a[2] > 0) {
                vm.prank(from);
                unb.transfer(to, uint256(a[2]));
            }
        } else if (k == keccak256("swap")) {
            address w = _wallet(s.who);
            vm.prank(w);
            if (a[2] == 1) pool.swapUsdcForUnb(uint256(a[0]), 0, w);
            else pool.swapUnbForUsdc(uint256(a[0]), w);
        }
        // tick moves time only (set at the step's start); break, scheduleBreak, seed, feedback, equivocate and a copy's
        // listing change nothing on chain (a broken entry's later lines arrive as failed lines).
        _captureGraduations();
    }

    function _sell(string memory who, string memory key, uint256 coinsIn) private {
        address w = _wallet(who);
        address coin = _coin(key);
        vm.startPrank(w);
        IERC20(coin).approve(address(rc), coinsIn);
        rc.sell(coin, coinsIn, 0, block.timestamp, w);
        vm.stopPrank();
    }

    function _graduate(string memory key) private {
        uint256 c = _contentIndex(key);
        if (rc.stateOf(_coin(key)) == CoinState.SoldOut) rc.graduate(_coin(key));
        else _departure(D_GRADUATES_IN_THE_FILL);
        // From here the model's pool is the contracts': seeded 4 units off U/H at these units (D_V4_POOL).
        poolSlack[c] = 4;
        _allowPool(c);
    }

    /// @dev A pool trade by `who`: the pool's slack grows, and the trader's balances may differ by what it was.
    function _poolTrade(string memory who, string memory key) private {
        uint256 c = _contentIndex(key);
        uint256 w = _walletIndex(who);
        uint256 before = poolSlack[c];
        poolSlack[c] += 3;
        _allow(1, w, 0, 0, before + 3, D_V4_POOL);
        _allow(3, c, w, 0, before + 3, D_V4_POOL);
        _allowPool(c);
    }

    function _allowPool(uint256 c) private {
        _set(12, c, 0, 0, poolSlack[c], D_V4_POOL);
        _set(13, c, 0, 0, poolSlack[c], D_V4_POOL);
        _set(14, c, 0, 0, poolSlack[c], D_V4_POOL);
        _set(15, c, 0, 0, poolSlack[c], D_V4_POOL);
    }

    function _collect(string memory key) private {
        uint256 c = _contentIndex(key);
        address coin = _coin(key);
        bool[7] memory earning = _earning(c, coin);
        grad.collectFees(coin);
        for (uint256 w; w < N_WALLETS; ++w) {
            if (!earning[w]) continue;
            _allow(8, c, w, 0, 1 + poolSlack[c], D_RUNNING_SUM);
            _allow(9, c, w, 0, 1 + poolSlack[c], D_RUNNING_SUM);
        }
        _allow(1, STAKES, 0, 0, poolSlack[c], D_V4_POOL);
        _allow(3, c, STAKES, 0, poolSlack[c], D_V4_POOL);
    }

    function _withdraw(string memory who, string memory key) private {
        address w = _wallet(who);
        address coin = _coin(key);
        ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, w);
        uint64 longest;
        for (uint256 j; j < lots.length; ++j) {
            if (lots[j].delay > longest) longest = lots[j].delay;
        }
        for (uint256 j; j < lots.length; ++j) {
            if (lots[j].unstaking == 0) continue;
            // The model's clock for this withdrawal ran to the wallet's longest delay; this lot's ran to its own.
            if (lots[j].delay < longest) _departure(D_LOT_CLOCKS);
            vm.prank(w);
            stakes.withdraw(coin, lots[j].delay);
        }
    }

    function _claim(string memory who, string memory key) private {
        uint256 c = _contentIndex(key);
        uint256 w = _walletIndex(who);
        address coin = _coin(key);
        vm.prank(_wallet(who));
        stakes.claim(coin);
        // What the holder was owed moves to its balance, with whatever slack the owed amounts carried.
        _allow(2, w, 0, 0, slack[_field(7, c, w, 0)], slackWhy[_field(7, c, w, 0)]);
        _allow(1, w, 0, 0, slack[_field(8, c, w, 0)], slackWhy[_field(8, c, w, 0)]);
        _allow(3, c, w, 0, slack[_field(9, c, w, 0)], slackWhy[_field(9, c, w, 0)]);
        _allow(2, STAKES, 0, 0, slack[_field(7, c, w, 0)], slackWhy[_field(7, c, w, 0)]);
        _allow(1, STAKES, 0, 0, slack[_field(8, c, w, 0)], slackWhy[_field(8, c, w, 0)]);
        _allow(3, c, STAKES, 0, slack[_field(9, c, w, 0)], slackWhy[_field(9, c, w, 0)]);
    }

    /// @dev One batch of `lines` lines on entry `e` by the step's payer, served by account `server`, as Settlement
    ///      claims it: a counting line is reported to the bounties, the route's 65% goes to the fetch, the site's 30%
    ///      and the burn's 5% leave, and the line is noted for the check and the latest-passed flag.
    function _lines(
        uint256 i,
        Step memory s,
        uint256 e,
        uint256 server,
        uint256 lines,
        bool passed,
        bool counting,
        bool modelBought
    ) private {
        address payer = _wallet(s.who);
        bytes32 id = _entryId(e);
        address coin = rc.coinOf(id);
        uint256 c = e;
        if (passed) {
            uint256 p = price[e];
            uint256 route = lines * (p * ROUTE_BPS / 10_000);
            uint256 site = lines * (p * SITE_BPS / 10_000);
            uint256 paid = lines * p;
            vm.prank(payer);
            usdc.transfer(address(settlement), paid);
            vm.startPrank(address(settlement));
            if (counting) {
                bounties.onCountingLine(id, payer, paid);
                (address lister,,,) = settlement.entry(id);
                countedLines.push(
                    CountedLine(_routeOf(e), e, _walletIndex(s.who), block.timestamp, i, paid, lister == payer)
                );
            }
            usdc.transfer(accounts[WEBSITE], site);
            usdc.transfer(accounts[BURN_BUFFER], paid - route - site);
            bool[7] memory earning;
            bool graduated;
            uint256 stakedBefore;
            if (coin != address(0)) {
                earning = _earning(c, coin);
                graduated = rc.stateOf(coin) == CoinState.Graduated;
                stakedBefore = _staked(coin, payer);
            }
            if (route > 0) {
                usdc.transfer(address(fetch), route);
                fetch.onLine(id, payer, route);
            }
            vm.stopPrank();
            if (coin != address(0) && route > 0) {
                for (uint256 w; w < N_WALLETS; ++w) {
                    if (earning[w]) _allow(7, c, w, 0, 1, D_RUNNING_SUM);
                }
                if (!modelBought && graduated && !modelGraduated[c]) {
                    _stop(i, D_SOLD_OUT_FETCH);
                    return;
                }
                if (fetch.parked(coin, payer) > 0) {
                    if (!modelBought) {
                        revert(string.concat("step ", vm.toString(i), ": the fetch parked where the model did not buy"));
                    }
                    // Parked for the price window or the drift bound, and nothing else.
                    (uint256 mean, uint256 spotNow) = fetch.referenceOf(coin);
                    if (mean != 0 && spotNow * 10_000 <= mean * 11_000) {
                        revert(string.concat("step ", vm.toString(i), ": the fetch parked with a steady price"));
                    }
                    (, uint64 launchedAt,,) = rc.curveOf(coin);
                    // The model's buy paid the snipe tax; a buy completed later pays less: it can't come out equal.
                    if (pending.active || block.timestamp < launchedAt + 5 * MINUTE) {
                        _stop(i, D_FETCH_DIVERGES);
                        return;
                    }
                    pending = Pending(true, c, coin, payer, _walletIndex(s.who), settlement.epoch());
                    _departure(D_FETCH_PARKS);
                }
                bool bought = _staked(coin, payer) > stakedBefore;
                if (bought && !modelBought) {
                    if (graduated && !modelGraduated[c]) {
                        _stop(i, D_SOLD_OUT_FETCH);
                        return;
                    }
                }
                if (bought && graduated) {
                    _poolTrade(s.who, s.key);
                    _allow(5, c, _walletIndex(s.who), 1440, poolSlack[c], D_V4_POOL);
                    _allow(3, c, STAKES, 0, poolSlack[c], D_V4_POOL);
                    _allow(1, SWAP, 0, 0, 0, D_V4_POOL);
                }
            }
            // The fetch's fallback for an entry with no coin (or a part too small to buy) is pulled by its contributor.
            (address contributor,,,) = settlement.entry(id);
            if (contributor != address(0) && fetch.owedOf(contributor) > 0) {
                vm.prank(contributor);
                fetch.withdraw();
                _departure(D_PULL);
            }
        }
        if (counting || !passed) {
            noted[_pair(e, _walletIndex(s.who))] = true;
            uncountedPass[_pair(e, _walletIndex(s.who))] = false;
        } else {
            uncountedPass[_pair(e, _walletIndex(s.who))] = true;
        }
        uint64 ep = settlement.epoch();
        vm.prank(address(settlement));
        stakes.noteLine(id, payer, accounts[server], ep, passed, counting);
    }

    function _approve(uint256 i, Step memory s) private {
        uint256 id = uint256(s.args[0]);
        uint256 e = uint256(s.args[1]);
        address poster = _wallet(s.who);
        ICoinBounties.Bounty memory b = bounties.bountyOf(id);
        (address lister,,,) = settlement.entry(_entryId(e));
        address coinBefore = rc.coinOf(_entryId(e));
        bool inPool = coinBefore != address(0) && rc.stateOf(coinBefore) == CoinState.Graduated;
        uint256 before = coinBefore == address(0) ? 0 : _staked(coinBefore, lister) + _staked(coinBefore, poster);
        vm.prank(poster);
        try bounties.confirm(id, _entryId(e), block.timestamp) {}
        catch (bytes memory reason) {
            if (bytes4(reason) == CoinBounties.NotUsedByPoster.selector && _usedOnlyBeforePost(id, e, poster)) {
                _stop(i, F_SAME_MINUTE_USE, " (the poster's confirm: its counted line came before the post)");
                return;
            }
            assembly ("memory-safe") {
                revert(add(reason, 0x20), mload(reason))
            }
        }
        address coin = rc.coinOf(_entryId(e));
        uint256 got = _staked(coin, lister) + _staked(coin, poster) - before;
        if (lister == poster) got = _staked(coin, lister) - before;
        if (got != uint256(s.args[2])) {
            if (b.limitPrice > 0 && !inPool) {
                _stop(
                    i,
                    D_LIMIT_FILL,
                    string.concat(" (coins: model ", vm.toString(s.args[2]), ", contracts ", vm.toString(got), ")")
                );
                return;
            }
            if (!inPool) {
                revert(
                    string.concat(
                        "step ",
                        vm.toString(i),
                        ": bounty granted ",
                        vm.toString(got),
                        ", model ",
                        vm.toString(s.args[2])
                    )
                );
            }
        }
        if (inPool) {
            _poolTrade(s.who, _contentName(e));
            _allow(5, e, _accountIndex(lister), 1440, poolSlack[e], D_V4_POOL);
            _allow(5, e, _accountIndex(poster), 1440, poolSlack[e], D_V4_POOL);
            _allow(3, e, STAKES, 0, poolSlack[e], D_V4_POOL);
        }
        _refund(id, poster);
    }

    function _settle(uint256 i, Step memory s) private {
        uint256 id = uint256(s.args[0]);
        address poster = _wallet(s.who);
        uint256 held = unb.balanceOf(address(bounties));
        bounties.settle(id);
        for (uint256 j = 2; j < s.args.length; ++j) {
            try bounties.releaseByUse(id, _entryId(uint256(s.args[j]))) returns (uint256 coins) {
                if (coins > 0) released[id] = true;
            } catch {}
        }
        _refund(id, poster);
        uint256 used = held - unb.balanceOf(address(bounties)) - _refunded;
        if (used != uint256(s.args[1])) _classifyRelease(i, id, uint256(s.args[1]), used);
    }

    /// @dev Whether the poster's counted lines on entry `e` since the post's minute all came before the post itself.
    function _usedOnlyBeforePost(uint256 id, uint256 e, address poster) private view returns (bool any) {
        ICoinBounties.Bounty memory b = bounties.bountyOf(id);
        uint256 w = _accountIndex(poster);
        for (uint256 j; j < countedLines.length; ++j) {
            CountedLine memory l = countedLines[j];
            if (l.entry != e || l.payer != w || l.time < b.postedAt) continue;
            if (l.step > postStep[id]) return false;
            any = true;
        }
    }

    /// @dev Why a release by use spent other UNB than the model's, from the lines and the pool, or a failure.
    function _classifyRelease(uint256 i, uint256 id, uint256 modelUsed, uint256 used) private {
        ICoinBounties.Bounty memory b = bounties.bountyOf(id);
        uint256 site;
        for (uint256 r; r < 4; ++r) {
            if (_site(r) == b.site) site = r;
        }
        uint256 modelUsdc;
        uint256 before;
        uint256 sameSecond;
        uint256 own;
        for (uint256 j; j < countedLines.length; ++j) {
            CountedLine memory l = countedLines[j];
            if (l.site != site || l.time < b.postedAt || l.time > b.deadline) continue;
            modelUsdc += l.usdc;
            if (l.time == b.postedAt && l.step < postStep[id]) before += l.usdc;
            else if (l.time == b.postedAt) sameSecond += l.usdc;
            else if (l.own) own += l.usdc;
        }
        string memory numbers = string.concat(
            " (UNB spent: model ",
            vm.toString(modelUsed),
            ", contracts ",
            vm.toString(used),
            "; USDC counted: model ",
            vm.toString(modelUsdc),
            ", contracts ",
            vm.toString(b.useUsdc),
            ")"
        );
        if (b.useUsdc + before + sameSecond + own == modelUsdc) {
            if (sameSecond > 0) {
                _stop(i, F_POSTING_SECOND, numbers);
                return;
            }
            if (before > 0) {
                _stop(i, F_SAME_MINUTE_USE, numbers);
                return;
            }
            if (own > 0) {
                _stop(i, D_OWN_USE, numbers);
                return;
            }
        }
        if (b.useUsdc == modelUsdc) {
            // The same use, converted differently: at the pool's steady quote (with its price impact) or at spot.
            uint256 cap = b.useUsdc * 500 / 10_000;
            uint256 quote = pool.quoteUnbOut(cap);
            uint256 spot = cap * pool.reserveUnb() / pool.reserveUsdc();
            if (used <= _min(b.amount, quote) && modelUsed <= _min(b.amount, spot) && quote != spot) {
                {
                    _stop(i, D_RELEASE_QUOTE, numbers);
                    return;
                }
            }
        }
        revert(string.concat("step ", vm.toString(i), ": release by use differs", numbers));
    }

    function _min(uint256 x, uint256 y) private pure returns (uint256) {
        return x < y ? x : y;
    }

    uint256 private _refunded;

    /// @dev Every counting line the replay sent: its site, time, step, USDC, and whether its payer is the entry's
    ///      credited contributor (the contracts' release by use skips those).
    struct CountedLine {
        uint256 site;
        uint256 entry;
        uint256 payer;
        uint256 time;
        uint256 step;
        uint256 usdc;
        bool own;
    }

    CountedLine[] internal countedLines;
    mapping(uint256 bounty => uint256) internal postStep;

    /// @dev A fetch the contracts parked where the model bought, waiting to be completed.
    struct Pending {
        bool active;
        uint256 c;
        address coin;
        address payer;
        uint256 payerIndex;
        uint64 epoch;
    }

    Pending internal pending;

    function _refund(uint256 id, address poster) private {
        _refunded = 0;
        if (bounties.refundableOf(id) == 0) return;
        vm.prank(poster);
        _refunded = bounties.refund(id);
        _departure(D_PULL);
    }

    /// @dev Completes the parked buy if the contracts now allow it; otherwise stops the trace if this step would move
    ///      the coin's price or UNB's pool first (the completed buy could no longer equal the model's).
    function _completePending(uint256 i, Step memory s) private {
        if (settlement.epoch() != pending.epoch) {
            _stop(i, D_FETCH_DIVERGES);
            return;
        }
        try fetch.completeBuy(pending.coin, pending.payer) {
            pending.active = false;
            return;
        } catch {}
        bytes32 k = keccak256(bytes(s.kind));
        bool trades = k == keccak256("buy") || k == keccak256("sell") || k == keccak256("poolBuy")
            || k == keccak256("poolSell") || k == keccak256("approve") || k == keccak256("settle")
            || k == keccak256("graduate");
        bool lines = k == keccak256("pay") || k == keccak256("pick") || k == keccak256("qualify");
        bool sameCoin = bytes(s.key).length != 0 && _contentIndexOr(s.key) == pending.c;
        if ((trades && sameCoin) || lines || k == keccak256("swap")) _stop(i, D_FETCH_DIVERGES);
    }

    /// @dev Any `Graduated` the step's calls emitted: the seed the model's curve still holds until its `graduate`.
    function _captureGraduations() private {
        Vm.Log[] memory logs = vm.getRecordedLogs();
        for (uint256 j; j < logs.length; ++j) {
            if (logs[j].emitter != address(rc) || logs[j].topics[0] != keccak256("Graduated(address,uint256,uint256)"))
            {
                continue;
            }
            address coin = address(uint160(uint256(logs[j].topics[1])));
            for (uint256 c; c < 5; ++c) {
                if (rc.coinOf(_entryId(c)) != coin) continue;
                (seedUnb[c], seedCoins[c]) = abi.decode(logs[j].data, (uint256, uint256));
                seeded[c] = true;
            }
        }
    }

    function _stop(uint256 i, string memory why) private {
        _stop(i, why, "");
    }

    function _stop(uint256 i, string memory why, string memory numbers) private {
        _departure(why);
        stoppedBy = string.concat(why, " at step ", vm.toString(i), numbers);
    }

    // ─────────────────────────────────────────────── comparing

    function _compare(uint256 i, Step memory s) private {
        int256[] memory x = s.expect;
        for (uint256 r; r + 4 < x.length; r += 5) {
            uint256 code = uint256(x[r]);
            uint256 a = uint256(x[r + 1]);
            uint256 b = uint256(x[r + 2]);
            uint256 c = uint256(x[r + 3]);
            uint256 want = uint256(x[r + 4]);
            if (code == 17) modelGraduated[a] = want == 1;
            (bool skip, uint256 have) = _actual(code, a, b, c, want);
            if (skip) continue;
            ++compared;
            if (have == want) continue;
            bytes32 f = _field(code, a, b, c);
            uint256 d = have > want ? have - want : want - have;
            if (d <= slack[f]) {
                _departure(slackWhy[f]);
                bytes32 h = keccak256(bytes(slackWhy[f]));
                if (d > largestUnder[h]) largestUnder[h] = d;
                continue;
            }
            revert(
                string.concat(
                    "step ",
                    vm.toString(i),
                    " (",
                    s.kind,
                    " ",
                    s.who,
                    " ",
                    s.key,
                    "): ",
                    _describe(code, a, b, c),
                    " model ",
                    vm.toString(want),
                    ", contracts ",
                    vm.toString(have),
                    slack[f] == 0 ? "" : string.concat(" (", slackWhy[f], " allows ", vm.toString(slack[f]), ")")
                )
            );
        }
    }

    /// @dev What the contracts hold for one row; `skip` where a named departure says the row is not comparable now.
    function _actual(uint256 code, uint256 a, uint256 b, uint256 c, uint256 want)
        private
        returns (bool skip, uint256 have)
    {
        if (pending.active && _pendingTouches(code, a, b)) return (_skip(D_FETCH_PARKS), 0);
        if (code == 1) return (false, _unbOf(a));
        if (code == 2) return (false, usdc.balanceOf(accounts[a]));
        address coin = (code <= 17) ? rc.coinOf(_entryId(a)) : address(0);
        if (code == 16) return (false, coin != address(0) && rc.stateOf(coin) != CoinState.None ? 1 : 0);
        if (code == 17) {
            bool g = rc.stateOf(coin) == CoinState.Graduated;
            if (g && want == 0 && seeded[a]) return (_skip(D_GRADUATES_IN_THE_FILL), 0);
            return (false, g ? 1 : 0);
        }
        if (code == 3) return (false, IERC20(coin).balanceOf(accounts[b]));
        if (code == 5) return (false, _lot(coin, accounts[b], c * MINUTE));
        if (code == 6) return (false, _unstaking(coin, accounts[b]));
        if (code >= 7 && code <= 9) {
            (uint256 u, uint256 n, uint256 k) = stakes.owedOf(coin, accounts[b]);
            return (false, code == 7 ? u : code == 8 ? n : k);
        }
        if (code == 10 || code == 11) {
            if (seeded[a] && !modelGraduated[a]) {
                _departure(D_GRADUATES_IN_THE_FILL);
                return (false, code == 10 ? seedUnb[a] : seedCoins[a]);
            }
            (,, uint256 u, uint256 k) = rc.curveOf(coin);
            return (false, code == 10 ? u : k);
        }
        if (code >= 12 && code <= 15) {
            if (!modelGraduated[a]) {
                if (seeded[a]) return (_skip(D_GRADUATES_IN_THE_FILL), 0);
                return (false, 0);
            }
            return (false, _poolField(coin, code));
        }
        if (code == 18) return (false, stakes.checked(_entryId(a), accounts[b]) ? 1 : 0);
        if (code == 19) {
            bytes32 pair = _pair(a, b);
            if (!noted[pair]) return (_skip(D_LATEST_PASSED), 0);
            (bool passed,) = stakes.latestPassed(_entryId(a), accounts[b]);
            if (uncountedPass[pair] && !passed && want == 1) return (_skip(D_LATEST_PASSED), 0);
            return (false, passed ? 1 : 0);
        }
        if (code == 21) {
            ICoinBounties.Bounty memory bo = bounties.bountyOf(a);
            if (bo.confirmed) return (false, 1);
            if (bo.settled) return (false, released[a] ? 2 : 3);
            return (false, 0);
        }
        revert(string.concat("unknown row code ", vm.toString(code)));
    }

    /// @dev The rows a parked buy, once completed, changes.
    function _pendingTouches(uint256 code, uint256 a, uint256 b) private view returns (bool) {
        if (code == 1) return a == SWAP || a == PLATFORM || a == BURNED || a == pending.payerIndex;
        if (code == 2) return a == SWAP;
        if (a != pending.c) return false;
        if (code == 3) return b == pending.payerIndex || b == STAKES;
        if (code == 5) return b == pending.payerIndex;
        return code >= 10 && code <= 15;
    }

    function _unbOf(uint256 a) private view returns (uint256) {
        if (a == PLATFORM) return rc.feesOf(accounts[PLATFORM]) + unb.balanceOf(accounts[PLATFORM]);
        if (a == BURNED) return minted - unb.totalSupply();
        return unb.balanceOf(accounts[a]);
    }

    /// @dev The pool's virtual reserves of the coin and UNB at its price (`L/√P`, `L·√P`), and the graduation
    ///      position's uncollected fees.
    function _poolField(address coin, uint256 code) private view returns (uint256) {
        PoolId id = grad.poolIdOf(coin);
        bool coinIs0 = coin < address(unb);
        if (code == 12 || code == 13) {
            (uint160 sp,,,) = manager.getSlot0(id);
            uint128 l = manager.getLiquidity(id);
            uint256 amount0 = FullMath.mulDiv(l, 1 << 96, sp);
            uint256 amount1 = FullMath.mulDiv(l, sp, 1 << 96);
            bool wantUnb = code == 12;
            return wantUnb == coinIs0 ? amount1 : amount0;
        }
        (uint256 g0, uint256 g1) = manager.getFeeGrowthInside(id, grad.TICK_LOWER(), grad.TICK_UPPER());
        (uint128 liq, uint256 l0, uint256 l1) = manager.getPositionInfo(id, grad.positionId());
        uint256 f0;
        uint256 f1;
        unchecked {
            f0 = FullMath.mulDiv(g0 - l0, liq, 1 << 128);
            f1 = FullMath.mulDiv(g1 - l1, liq, 1 << 128);
        }
        bool feeUnb = code == 14;
        return feeUnb == coinIs0 ? f1 : f0;
    }

    function _lot(address coin, address w, uint256 delay) private view returns (uint256) {
        ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, w);
        for (uint256 j; j < lots.length; ++j) {
            if (lots[j].delay == delay) return lots[j].earning + lots[j].pending;
        }
        return 0;
    }

    function _unstaking(address coin, address w) private view returns (uint256 total) {
        ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, w);
        for (uint256 j; j < lots.length; ++j) {
            total += lots[j].unstaking;
        }
    }

    function _staked(address coin, address w) private view returns (uint256 total) {
        ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, w);
        for (uint256 j; j < lots.length; ++j) {
            total += lots[j].earning + lots[j].pending;
        }
    }

    /// @dev Which wallets hold staked, checked coins of `coin` that earn now.
    function _earning(uint256 e, address coin) private view returns (bool[7] memory out) {
        for (uint256 w; w < N_WALLETS; ++w) {
            if (!stakes.checked(_entryId(e), accounts[w])) continue;
            ICoinStakes.Lot[] memory lots = stakes.lotsOf(coin, accounts[w]);
            for (uint256 j; j < lots.length; ++j) {
                if (lots[j].earning > 0 || (lots[j].pending > 0 && lots[j].pendingFrom <= settlement.epoch())) {
                    out[w] = true;
                }
            }
        }
    }

    // ─────────────────────────────────────────────── departures and slack

    function _allow(uint256 code, uint256 a, uint256 b, uint256 c, uint256 amount, string memory why) private {
        if (amount == 0) return;
        bytes32 f = _field(code, a, b, c);
        slack[f] += amount;
        slackWhy[f] = why;
    }

    function _set(uint256 code, uint256 a, uint256 b, uint256 c, uint256 amount, string memory why) private {
        bytes32 f = _field(code, a, b, c);
        slack[f] = amount;
        slackWhy[f] = why;
    }

    function _skip(string memory why) private returns (bool) {
        _departure(why);
        return true;
    }

    function _departure(string memory why) private {
        bytes32 h = keccak256(bytes(why));
        if (departureSeen[h]) return;
        departureSeen[h] = true;
        departures.push(why);
    }

    /// @notice The departures the replay used, in first-use order.
    function departuresUsed() internal view returns (string[] memory) {
        return departures;
    }

    // ─────────────────────────────────────────────── names

    function _field(uint256 code, uint256 a, uint256 b, uint256 c) private pure returns (bytes32) {
        return keccak256(abi.encode(code, a, b, c));
    }

    function _pair(uint256 e, uint256 w) private pure returns (bytes32) {
        return keccak256(abi.encode("pair", e, w));
    }

    function _describe(uint256 code, uint256 a, uint256 b, uint256 c) private pure returns (string memory) {
        string[22] memory what = [
            string(""),
            "UNB of",
            "USDC of",
            "coins held, coin",
            "",
            "staked lot, coin",
            "unstaking, coin",
            "owed USDC, coin",
            "owed UNB, coin",
            "owed coins, coin",
            "curve UNB, coin",
            "curve coins, coin",
            "pool UNB, coin",
            "pool coins, coin",
            "pool UNB fees, coin",
            "pool coin fees, coin",
            "launched, coin",
            "graduated, coin",
            "checked, entry",
            "latest passed, entry",
            "",
            "state, bounty"
        ];
        return string.concat(
            what[code],
            " ",
            vm.toString(a),
            " / ",
            vm.toString(b),
            " / ",
            vm.toString(c),
            " (code ",
            vm.toString(code),
            ")"
        );
    }

    function _walletName(uint256 i) private pure returns (string memory) {
        string[7] memory names = [string("A1"), "A2", "A3", "L", "P", "S", "U"];
        return names[i];
    }

    function _contentName(uint256 i) private pure returns (string memory) {
        string[5] memory names = [string("b1"), "b1n", "b2", "b3", "b4"];
        return names[i];
    }

    function _walletIndex(string memory who) private pure returns (uint256) {
        bytes32 h = keccak256(bytes(who));
        for (uint256 i; i < 7; ++i) {
            if (h == keccak256(bytes(_walletName(i)))) return i;
        }
        revert(string.concat("no wallet ", who));
    }

    function _accountIndex(address who) private view returns (uint256) {
        for (uint256 i; i < 15; ++i) {
            if (accounts[i] == who) return i;
        }
        revert("no account");
    }

    function _contentIndexOr(string memory e) private pure returns (uint256) {
        bytes32 h = keccak256(bytes(e));
        for (uint256 i; i < 5; ++i) {
            if (h == keccak256(bytes(_contentName(i)))) return i;
        }
        return type(uint256).max;
    }

    function _contentIndex(string memory e) private pure returns (uint256) {
        bytes32 h = keccak256(bytes(e));
        for (uint256 i; i < 5; ++i) {
            if (h == keccak256(bytes(_contentName(i)))) return i;
        }
        revert(string.concat("no entry ", e));
    }

    function _routeOf(uint256 e) private pure returns (uint256) {
        return e <= 1 ? 0 : e - 1;
    }

    function _wallet(string memory who) private view returns (address) {
        return accounts[_walletIndex(who)];
    }

    function _entryId(uint256 e) internal pure returns (bytes32) {
        return keccak256(abi.encodePacked("unbrowse/content/", _contentName(e)));
    }

    function _site(uint256 r) private pure returns (bytes32) {
        return keccak256(abi.encodePacked("quint route r", vm.toString(r + 1)));
    }

    function _coin(string memory key) private view returns (address) {
        return rc.coinOf(_entryId(_contentIndex(key)));
    }

    function _mineHookSalt(address deployer, address manager_) private pure returns (bytes32 salt) {
        bytes32 initHash = keccak256(abi.encodePacked(type(CoinInitGuardHook).creationCode, abi.encode(manager_)));
        assembly ("memory-safe") {
            let ptr := mload(0x40)
            mstore8(ptr, 0xff)
            mstore(add(ptr, 0x01), shl(96, deployer))
            mstore(add(ptr, 0x35), initHash)
            for { let i := 0 } 1 { i := add(i, 1) } {
                mstore(add(ptr, 0x15), i)
                if eq(and(keccak256(ptr, 0x55), 0x3fff), 0x2000) {
                    salt := i
                    break
                }
            }
        }
    }
}
