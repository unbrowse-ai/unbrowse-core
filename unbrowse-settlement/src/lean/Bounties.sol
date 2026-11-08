// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import {LeanSettlement, IBurnable} from "./LeanSettlement.sol";
import {Breaks} from "./Breaks.sol";

/// @title Bounties: UNB staked on a route that doesn't exist yet, released by the poster's own named call (spec §80, §84)
/// @notice Anyone holding UNB may `post` a bounty stake on an intent ("index facebook"), any whole number of `UNIT`s
///         (1,000 UNB). There is no fee and no deadline. Stakes on one intent stack; each keeps its poster and is
///         released, withdrawn or burned on its own (R8.1 to R8.3).
///
///         A builder `report`s its live entry against one bounty stake (R8.4). Reporting is free. A builder may report
///         against several stakes on the same intent, one report each, and holds at most one live report on any one
///         stake. Nobody judges a report.
///
///         A stake is released only by its poster's *named call* (R8.26, spec §84 item A): a counting call (R4.33) to
///         the reported entry, made in or after the epoch the report was filed, whose signed receipt line names the
///         stake and the report in its `bounty` field (R3.14, `naming`). The line is signed by the poster's wallet or an
///         agent key it granted, and the voucher's signature covers the line, so nobody who claims it can add, change or
///         strip the naming. There is no separate approval: Settlement's claim of the line calls `named` here, and the
///         release takes effect as the line is claimed. A line that names nothing releases nothing, however many calls
///         and to whatever entry. A line naming a declined, void or answered report, or that doesn't count (failed, or
///         paying less than `max(the entry's fee, one unit)`), or that pays another entry, or that was signed for an
///         epoch before the report, releases nothing: it is still claimed and paid as an ordinary call, and the claim
///         never reverts for it.
///
///         On release of `x` UNB (R8.9, R8.10, R8.27): the builder's part `⌊β·x⌋` (`BUILDER_SHARE_BPS`, 50%), less 5% of
///         `x` burned and 5% of `x` to the platform, is staked on the reported entry's route in the builder's name:
///         ordinary route stake that leaves only by unstaking, after `claims.unbond` (R8.10). The rest, `x − ⌊β·x⌋`, goes
///         onto the reported entry's route as the poster's route stake (`RouteStakes.bountyOn`), earning and leaving
///         (`unstakeFrom`) like any stake (R8.27). Both weigh the route's early weight when staked (docs/STAKE-ROUTES.md
///         rule 4).
///
///         If the released route fails (its entry goes dark or moves to an earlier lister), anyone may `reopen` the
///         stake: the poster's bounty stake still on that route
///         comes off it, uncooled, back here as an open bounty stake on the same intent (R8.5). The failed (builder,
///         route) pair is never released on that stake again, and every report filed on it before the reopen is void,
///         so the next release needs a new report and a new named call. It is a release under R8.9 of what remains.
///
///         Respond window (R8.28, `bounty.respond_window`): a poster answers each live report within `RESPOND_WINDOW`
///         epochs, by a named call that is claimed or by declining it. Declining is free and public: `decline` answers
///         one report, `declineThrough` every report on the stake filed up to the one it names, in one call however
///         many there are. A live report filed before any withdrawal request and left unanswered past its window lets
///         anyone `burnSilent` the whole open stake. A decline is final (R8.31), and a report a claimed named call
///         answered can't be declined.
///
///         A poster may withdraw an open stake: `requestWithdraw`, then `withdraw` the unstake period later
///         (`claims.unbond`, Settlement's `unbondEpochs`). A release that falls due inside that window still pays (R8.6).
///         A report filed before the request is answered before the withdrawal completes (one `declineThrough` answers
///         them all); one filed after it neither blocks the withdrawal nor can burn the stake, and the poster may still
///         release it by a named call until the withdrawal completes.
///
///         Repair bounties (spec §96, PROPOSED; R8.38, R8.39). `postRepair` posts a bounty stake that names a break
///         report in `breaks`, which this contract makes. It releases by the poster's named call as above, but only once
///         its poster has confirmed the report with its own failed line on the broken entry (`Breaks.confirm`), and only
///         on an entry other than the broken one. On that release `PROVER_SHARE_BPS` of the stake is paid in UNB to the
///         report's first prover, out of the part the poster keeps staked; the builder's part, the burn and the platform
///         share are unchanged. A reopened repair bounty pays no second prover's share.
///
///         Route funds (docs/STAKE-ROUTES.md rule 6). What a route's pool is paid while no stake counts there buys UNB
///         that Settlement sends here for that route (`fund`). It waits on the route (`fundOn`) until a repair bounty is
///         posted naming a break report on that route, which takes all of it (`fundOf`). On that bounty's release the
///         fund goes whole to the builder, staked on the reported route with the builder's part: it pays for the build.
///         It never goes to a poster: if the bounty is withdrawn or burned, the fund goes back to wait on its route.
/// @dev UNAUDITED. No owner, no admin, no reserve, no founder path, no oracle or price feed, no swap. Escrowed UNB leaves
///      only to a poster (`withdraw`), onto routes as stake through Settlement (`bounty`), to the platform and the burn on
///      release, or to the burn on `burnSilent`. It comes in from posters, from Settlement for a route's fund (`fund`),
///      and back from the bounty stake still on a failed route on `reopen`, through Settlement.
contract Bounties is ReentrancyGuard {
    using SafeERC20 for IERC20;

    uint256 private constant BPS = 10_000;
    /// @notice A bounty stake is a whole number of these (`bounty.minimum`). UNB has 18 decimals.
    uint256 public constant UNIT = 1_000e18;
    /// @notice The burn's and the platform's shares of a released stake, both taken from the builder's part
    ///         (`bounty.burn`, `bounty.platform`, R8.9).
    uint256 public constant BURN_BPS = 500;
    uint256 public constant PLATFORM_BPS = 500;
    /// @notice β, the builder's part of a released stake (`bounty.builder_share`, R8.9), in basis points.
    uint256 public constant BUILDER_SHARE_BPS = 5_000;
    /// @notice Epochs a poster has after a report to answer it (`bounty.respond_window`, R8.28).
    uint64 public constant RESPOND_WINDOW = 30;
    /// @notice The first prover's share of a released repair bounty, out of the poster's kept part (`break.prover_share`,
    ///         R8.39). OPEN in spec §96.4; 10% is the proposed value.
    uint256 public constant PROVER_SHARE_BPS = 1_000;
    address private constant BURN = 0x000000000000000000000000000000000000dEaD;

    enum State {
        None,
        Open, // escrowed here; released, withdrawn or burned
        Released, // its rest is the poster's route stake on `route`; if the route fails, `reopen` makes it Open again
        Withdrawn, // returned to the poster (or, on `reopen`, already taken off the route by the poster)
        Burned // silence past the respond window (R8.28)
    }

    /// @notice Why a released stake's route has failed (R8.5).
    enum Failure {
        None,
        Dark, // the entry is delisted
        Moved // the entry is now credited to an earlier lister
    }

    /// @notice Where a report stands (`statusOf`).
    enum Status {
        None, // no such report
        Live, // owes its poster an answer while the stake is open (R8.28)
        Declined, // declined, alone or in a batch: final (R8.31)
        Void, // filed before the stake's last reopen (R8.5)
        Called, // a claimed named call answered it, but its entry was no longer the builder's live entry: nothing paid
        Released // a claimed named call released the stake on it
    }

    /// @dev What a report's own record says; `Status` adds what the stake's counters say.
    enum Answer {
        None,
        Declined,
        Called,
        Released
    }

    struct Bounty {
        address poster;
        State state;
        uint64 since; // the epoch it was posted or reopened
        uint64 exitAt; // the epoch a requested withdrawal may be made from; zero: none requested
        uint64 askedAt; // reports filed on it when its withdrawal was asked: those after it are late (R8.6)
        uint64 count; // reports ever filed on it; a report's `n` is its place among them, from 1
        uint64 firstN; // reports from this `n` on count against its current opening; earlier ones are void (R8.5)
        uint64 through; // every report up to this `n`, from `firstN`, is declined by a batch decline (R8.28)
        bytes32 intent;
        uint256 amount; // UNB escrowed while open; once released, the stake it put on the route
        bytes32 entry; // the entry that answered, once released
        bytes32 route;
        address builder;
        uint256 brk; // the break report a repair bounty names (spec §96); zero for an ordinary bounty
        bool proverPaid; // the first prover's share was paid on a release of it (R8.39)
        uint256 fund; // the route fund a repair bounty took when posted (rule 6), paid to its builder on release
    }

    struct Report {
        uint256 id; // the bounty stake it is filed against
        bytes32 entry;
        address builder;
        uint64 at; // the epoch it was filed
        uint64 n; // its place among the reports on its stake, from 1
        Answer answer;
    }

    LeanSettlement public immutable settlement;
    IERC20 public immutable unb;
    /// @notice The break reports repair bounties name (spec §96), made by this contract's constructor.
    Breaks public immutable breaks;

    mapping(uint256 => Bounty) private _bounty;
    mapping(uint256 => Report) private _reports;
    uint256 public nextBounty = 1;
    uint256 public nextReport = 1;
    /// @notice UNB open on each intent: the board clients sort by.
    mapping(bytes32 => uint256) public openOn;
    /// @notice UNB this contract holds for others: every open stake.
    uint256 public held;
    /// @dev A builder's last report on a stake: one live report per builder and stake (R8.4).
    mapping(uint256 => mapping(address => uint256)) private _lastReport;
    /// @dev keccak256(builder, route) pairs that failed under stake `id` (R8.5): never released on it again.
    mapping(uint256 => mapping(bytes32 => bool)) private _failed;
    /// @notice UNB waiting on each route for the next repair bounty posted on it (docs/STAKE-ROUTES.md rule 6).
    mapping(bytes32 => uint256) public fundOn;

    event Posted(uint256 indexed id, bytes32 indexed intent, address indexed poster, uint256 amount, string text);
    /// @notice `builder` reported `entry` against stake `id` as report `rid`, the `n`th filed on the stake (R8.4).
    event Reported(uint256 indexed rid, uint256 indexed id, bytes32 indexed entry, address builder, uint64 n);
    /// @notice The poster of `id` declined report `rid`, or, with `batch`, every live report on `id` filed up to and
    ///         including `rid` (R8.28): free, and public, so builders can read its record.
    event Declined(uint256 indexed id, uint256 indexed rid, bool batch);
    event WithdrawRequested(uint256 indexed id, uint64 exitAt);
    event Withdrawn(uint256 indexed id, address indexed poster, uint256 amount);
    /// @notice `id` was released by its poster's named call naming report `rid`, claimed: `toBuilder` is the builder's
    ///         part, staked on `route` as its stake (R8.10), and `staked` is the poster's bounty stake there (R8.27).
    event Released(
        uint256 indexed id,
        uint256 indexed rid,
        address indexed builder,
        bytes32 route,
        uint256 toBuilder,
        uint256 burned,
        uint256 toPlatform,
        uint256 staked
    );
    /// @notice A claimed named call answered report `rid` on `id`, but the reported entry was no longer its builder's
    ///         live entry (or its pair was barred by a reopen), so nothing was released (R8.28).
    event Called(uint256 indexed id, uint256 indexed rid);
    /// @notice `id`'s route failed: `amount` of the poster's bounty stake came off it, open again on the bounty (R8.5).
    event Reopened(uint256 indexed id, Failure why, bytes32 route, uint256 amount);
    event Burned(uint256 indexed id, uint256 indexed rid, uint256 amount);
    /// @notice Stake `id` is a repair bounty naming break report `brk` (spec §96).
    event RepairPosted(uint256 indexed id, uint256 indexed brk);
    /// @notice The first prover of break report `brk` was paid `amount` UNB on the release of repair bounty `id` (R8.39).
    event ProverPaid(uint256 indexed id, uint256 indexed brk, address indexed prover, uint256 amount);
    /// @notice `amount` UNB, bought with `route`'s income while no stake counted, joined its fund, which is now `fund`.
    event Funded(bytes32 indexed route, uint256 amount, uint256 fund);
    /// @notice Repair bounty `id` took `amount` UNB, all of `route`'s fund, for its builder.
    event FundTaken(uint256 indexed id, bytes32 indexed route, uint256 amount);

    error BadAmount();
    error NotPoster();
    error NotOpen();
    error NotRequested();
    error TooEarly();
    error NotBuilder();
    error NotReported();
    error NotSettlement();
    error NotFailed();
    error Answered();
    error Unanswered();
    error Failed();
    error LiveReport();
    error NoBreak();

    /// @param settlement_ The Settlement to be deployed next by the same key, naming this contract (`bounties`).
    /// @param unb_ The UNB it settles in: the same token as that Settlement's.
    constructor(LeanSettlement settlement_, IERC20 unb_) {
        settlement = settlement_;
        unb = unb_;
        breaks = new Breaks(settlement_);
        unb_.forceApprove(address(settlement_), type(uint256).max);
    }

    function _epoch() private view returns (uint64) {
        return settlement.epoch();
    }

    /// @notice The `bounty` field of a receipt line that names stake `id` and report `rid` on it (R3.14): `id` in the
    ///         high 128 bits, `rid` in the low. Zero names nothing.
    function naming(uint256 id, uint256 rid) public pure returns (uint256) {
        return (id << 128) | uint128(rid);
    }

    // ─────────────────────────────────────────────────────────────── posters

    /// @notice The id of an intent, as `post` reckons it.
    function intentOf(string calldata text) public pure returns (bytes32) {
        return keccak256(bytes(text));
    }

    /// @notice Locks `amount` UNB, a whole number of `UNIT`s, as a bounty stake on the intent `text` (R8.1 to R8.3).
    function post(string calldata text, uint256 amount) external nonReentrant returns (uint256 id) {
        id = _post(text, amount);
    }

    /// @notice Posts a repair bounty: a bounty stake as `post` makes, naming break report `brk`, which must be standing
    ///         (not void). It releases only once the caller has confirmed `brk` itself (R8.38).
    ///         It takes the fund waiting on the broken route (rule 6), for its builder.
    function postRepair(string calldata text, uint256 amount, uint256 brk) external nonReentrant returns (uint256 id) {
        if (!breaks.standing(brk)) revert NoBreak();
        id = _post(text, amount);
        Bounty storage d = _bounty[id];
        d.brk = brk;
        emit RepairPosted(id, brk);
        bytes32 route = breaks.breakOf(brk).route;
        uint256 f = fundOn[route];
        if (f != 0) {
            fundOn[route] = 0;
            d.fund = f;
            emit FundTaken(id, route, f);
        }
    }

    /// @notice Only Settlement: `amount` UNB, just sent here, bought with what `route`'s pool held while no stake counted
    ///         there (`LeanSettlement.fundBounty`, docs/STAKE-ROUTES.md rule 6). It waits on the route for the next
    ///         repair bounty posted on it.
    function fund(bytes32 route, uint256 amount) external {
        if (msg.sender != address(settlement)) revert NotSettlement();
        uint256 f = fundOn[route] + amount;
        fundOn[route] = f;
        held += amount;
        emit Funded(route, amount, f);
    }

    /// @dev A repair bounty that closes unreleased gives its fund back to wait on its route: never to its poster.
    function _returnFund(Bounty storage d) private {
        uint256 f = d.fund;
        if (f == 0) return;
        d.fund = 0;
        fundOn[breaks.breakOf(d.brk).route] += f;
    }

    function _post(string calldata text, uint256 amount) private returns (uint256 id) {
        if (amount == 0 || amount % UNIT != 0) revert BadAmount();
        unb.safeTransferFrom(msg.sender, address(this), amount);
        bytes32 intent = intentOf(text);
        id = nextBounty++;
        Bounty storage d = _bounty[id];
        d.poster = msg.sender;
        d.intent = intent;
        _open(d, amount);
        emit Posted(id, intent, msg.sender, amount, text);
    }

    /// @dev Puts `amount` on the books as `d`'s open stake. Reports filed before now are void from here on (R8.5).
    function _open(Bounty storage d, uint256 amount) private {
        d.state = State.Open;
        d.amount = amount;
        d.since = _epoch();
        d.exitAt = 0;
        d.askedAt = 0;
        d.firstN = d.count + 1;
        openOn[d.intent] += amount;
        held += amount;
    }

    /// @notice Starts the withdrawal of the caller's open stake `id`, possible the unstake period from now (R8.6).
    ///         Reports filed on it from now on are late: they neither hold the withdrawal up nor can burn the stake.
    function requestWithdraw(uint256 id) external {
        Bounty storage d = _mine(id);
        uint64 at = _epoch() + settlement.unbondEpochs();
        d.exitAt = at;
        d.askedAt = d.count;
        emit WithdrawRequested(id, at);
    }

    /// @notice Returns the caller's open stake `id` in full, once its requested wait is over and every report filed on
    ///         it before the request is answered: one `declineThrough` naming the last of them answers them all (R8.6).
    function withdraw(uint256 id) external nonReentrant returns (uint256 amount) {
        Bounty storage d = _mine(id);
        if (d.exitAt == 0) revert NotRequested();
        if (_epoch() < d.exitAt) revert TooEarly();
        if (d.askedAt >= d.firstN && d.through < d.askedAt) revert Unanswered();
        d.state = State.Withdrawn;
        amount = d.amount;
        _close(d);
        _returnFund(d);
        unb.safeTransfer(msg.sender, amount);
        emit Withdrawn(id, msg.sender, amount);
    }

    /// @notice Declines live report `rid` on one of the caller's open stakes (R8.28): free, final (R8.31) and public.
    function decline(uint256 rid) external {
        Report storage r = _reports[rid];
        Bounty storage d = _mine(r.id);
        if (_status(d, r) != Status.Live) revert Answered();
        r.answer = Answer.Declined;
        emit Declined(r.id, rid, false);
    }

    /// @notice A batch decline (R8.28): declines every live report on the caller's open stake `id` filed up to and
    ///         including report `rid`, in one call however many there are.
    function declineThrough(uint256 id, uint256 rid) external {
        Bounty storage d = _mine(id);
        Report storage r = _reports[rid];
        if (r.id != id || r.n < d.firstN) revert NotReported();
        if (r.n <= d.through) revert Answered();
        d.through = r.n;
        emit Declined(id, rid, true);
    }

    function _mine(uint256 id) private view returns (Bounty storage d) {
        d = _bounty[id];
        if (d.poster != msg.sender) revert NotPoster();
        if (d.state != State.Open) revert NotOpen();
    }

    /// @dev Takes an open stake off the books.
    function _close(Bounty storage d) private {
        openOn[d.intent] -= d.amount;
        held -= d.amount;
    }

    /// @dev Where report `r` on stake `d` stands: its own answer first, then void before the last reopen, then the batch
    ///      declines (R8.5, R8.28, R8.31).
    function _status(Bounty storage d, Report storage r) private view returns (Status) {
        if (r.n == 0) return Status.None;
        if (r.answer == Answer.Declined) return Status.Declined;
        if (r.answer == Answer.Called) return Status.Called;
        if (r.answer == Answer.Released) return Status.Released;
        if (r.n < d.firstN) return Status.Void;
        if (r.n <= d.through) return Status.Declined;
        return Status.Live;
    }

    /// @notice Where report `rid` stands.
    function statusOf(uint256 rid) external view returns (Status) {
        Report storage r = _reports[rid];
        return _status(_bounty[r.id], r);
    }

    // ─────────────────────────────────────────────────────────────── builders

    /// @notice The caller reports its live entry `entryId` against open bounty stake `id` (R8.4). It posts nothing and is
    ///         checked by nobody: only the poster's own named call releases a stake. A builder holds one live report on a
    ///         stake at a time, and a (builder, route) pair that failed under the stake is never reported on it again.
    function report(uint256 id, bytes32 entryId) external returns (uint256 rid) {
        Bounty storage d = _bounty[id];
        if (d.state != State.Open) revert NotOpen();
        (address contributor,,, bool live) = settlement.entry(entryId);
        if (contributor != msg.sender || !live) revert NotBuilder();
        uint256 last = _lastReport[id][msg.sender];
        if (last != 0 && _status(d, _reports[last]) == Status.Live) revert LiveReport();
        if (_failed[id][keccak256(abi.encode(msg.sender, settlement.entryRoute(entryId)))]) revert Failed();
        uint64 n = ++d.count;
        rid = nextReport++;
        _reports[rid] = Report(id, entryId, msg.sender, _epoch(), n, Answer.None);
        _lastReport[id][msg.sender] = rid;
        emit Reported(rid, id, entryId, msg.sender, n);
    }

    // ─────────────────────────────────────────────────────────────── the release (R8.26)

    /// @notice Only Settlement, as it claims a receipt line whose `bounty` field is set (R3.14): `payer` paid `amount`
    ///         for a use of `entryId` under a voucher of `epoch_`, `passed` or not, and the line names a stake and a
    ///         report (`naming`). It releases the stake when the line is the poster's named call (R8.26): the stake is
    ///         open and is `payer`'s, the report is filed against it and live, the line pays the reported entry, was
    ///         signed for an epoch no earlier than the report's, and counts (R4.33): passed, and paying at least the
    ///         entry's fee and one unit. Any other line releases nothing and changes nothing; Settlement pays it as an
    ///         ordinary call either way, and calls this under `try`, so nothing here can make a claim revert.
    function named(address payer, uint64 epoch_, bytes32 entryId, uint256 amount, bool passed, uint256 bounty)
        external
        nonReentrant
    {
        if (msg.sender != address(settlement)) revert NotSettlement();
        uint256 id = bounty >> 128;
        uint256 rid = uint128(bounty);
        Report storage r = _reports[rid];
        Bounty storage d = _bounty[id];
        if (r.id != id || d.state != State.Open || d.poster != payer || r.entry != entryId || epoch_ < r.at) return;
        if (!passed || amount == 0 || _status(d, r) != Status.Live) return;
        (address builder,, uint256 fee, bool live) = settlement.entry(entryId);
        if (amount < fee) return;
        // A repair bounty releases only once its poster saw the break itself, and never on the broken entry (R8.38).
        // Until then its named calls answer nothing: the report stays live.
        if (d.brk != 0 && (!breaks.confirmedBy(d.brk, payer) || breaks.breakOf(d.brk).entry == entryId)) return;
        // A counting named call by the poster answers the report (R8.28); it releases the stake only to the builder
        // that reported the entry, while the entry is still its live one, on a pair no reopen barred (R8.5).
        bytes32 route = settlement.entryRoute(entryId);
        if (builder != r.builder || !live || _failed[id][keccak256(abi.encode(builder, route))]) {
            r.answer = Answer.Called;
            emit Called(id, rid);
            return;
        }
        r.answer = Answer.Released;
        _payOut(id, rid, d, builder, route);
        d.state = State.Released;
        d.exitAt = 0;
        d.entry = entryId;
        d.route = route;
        d.builder = builder;
    }

    /// @notice The split of a released stake of `x` UNB (R8.9): the builder's net part, the burn, the platform's share,
    ///         and the rest the poster keeps staked on the route. They add to `x`.
    function split(uint256 x)
        public
        pure
        returns (uint256 toBuilder, uint256 burned, uint256 toPlatform, uint256 staked)
    {
        uint256 part = x * BUILDER_SHARE_BPS / BPS;
        burned = x * BURN_BPS / BPS;
        toPlatform = x * PLATFORM_BPS / BPS;
        toBuilder = part - burned - toPlatform;
        staked = x - part;
    }

    function _payOut(uint256 id, uint256 rid, Bounty storage d, address builder, bytes32 route) private {
        uint256 x = d.amount;
        _close(d);
        (uint256 toBuilder, uint256 burned, uint256 toPlatform, uint256 staked) = split(x);
        // The builder's whole part is staked on the reported route in its name: ordinary route stake (R8.10), with the
        // route fund a repair bounty took (rule 6).
        uint256 f = d.fund;
        if (f != 0) {
            d.fund = 0;
            held -= f;
        }
        if (toBuilder + f != 0) settlement.bounty(builder, toBuilder + f, 0, route, true);
        if (toPlatform != 0) unb.safeTransfer(settlement.platform(), toPlatform);
        _burn(burned);
        // A repair bounty pays its first prover out of the poster's kept part, once (R8.39).
        if (d.brk != 0 && !d.proverPaid) {
            uint256 cut = x * PROVER_SHARE_BPS / BPS;
            d.proverPaid = true;
            staked -= cut;
            address prover = breaks.breakOf(d.brk).reporter;
            if (cut != 0) unb.safeTransfer(prover, cut);
            emit ProverPaid(id, d.brk, prover, cut);
        }
        if (staked != 0) settlement.bounty(d.poster, staked, 0, route, false);
        d.amount = staked;
        emit Released(id, rid, builder, route, toBuilder, burned, toPlatform, staked);
    }

    // ─────────────────────────────────────────────────────────────── a failed route (R8.5)

    /// @notice Why released stake `id`'s route has failed, from the listing record; `None` when it hasn't or the stake
    ///         isn't released.
    function failureOf(uint256 id) public view returns (Failure) {
        Bounty storage d = _bounty[id];
        if (d.state != State.Released) return Failure.None;
        (address contributor,,, bool live) = settlement.entry(d.entry);
        if (contributor != d.builder) return Failure.Moved;
        if (!live) return Failure.Dark;
        return Failure.None;
    }

    /// @notice Reopens released stake `id` because its route failed (`failureOf`). Anyone may. The poster's bounty stake
    ///         still on the failed route comes off it, out of the poster's stake, back here as an open bounty stake on the
    ///         same intent (R8.5). The failed (builder, route) pair is barred on this stake for good, and every report
    ///         filed on it so far is void: the next release needs a new report and a new named call, and is paid from
    ///         what remains as any release. What the poster already took off the route with `unstakeFrom` is its own;
    ///         when nothing is left, the stake is closed as withdrawn.
    function reopen(uint256 id) external nonReentrant {
        Failure why = failureOf(id);
        if (why == Failure.None) revert NotFailed();
        Bounty storage d = _bounty[id];
        _failed[id][keccak256(abi.encode(d.builder, d.route))] = true;
        uint256 back = settlement.bounty(d.poster, 0, d.route, 0, false);
        if (back == 0) {
            d.state = State.Withdrawn;
            d.amount = 0;
        } else {
            _open(d, back);
        }
        emit Reopened(id, why, d.route, back);
    }

    // ─────────────────────────────────────────────────────────────── the respond window (R8.28)

    /// @notice Burns open stake `id` whole when live report `rid` on it, filed before any withdrawal request, was left
    ///         unanswered past its `RESPOND_WINDOW` epochs. Anyone may. A report filed after the poster asked to
    ///         withdraw never burns it (R8.6).
    function burnSilent(uint256 rid) external nonReentrant {
        Report storage r = _reports[rid];
        uint256 id = r.id;
        Bounty storage d = _bounty[id];
        if (d.state != State.Open) revert NotOpen();
        if (_status(d, r) != Status.Live) revert Answered();
        if (d.exitAt != 0 && r.n > d.askedAt) revert NotReported();
        if (_epoch() <= r.at + RESPOND_WINDOW) revert TooEarly();
        uint256 amount = d.amount;
        d.state = State.Burned;
        _close(d);
        _returnFund(d);
        _burn(amount);
        emit Burned(id, rid, amount);
    }

    function _burn(uint256 amount) private {
        if (amount == 0) return;
        try IBurnable(address(unb)).burn(amount) {}
        catch {
            unb.safeTransfer(BURN, amount);
        }
    }

    // ─────────────────────────────────────────────────────────────── reading

    function bountyOf(uint256 id) external view returns (Bounty memory) {
        return _bounty[id];
    }

    function reportOf(uint256 rid) external view returns (Report memory) {
        return _reports[rid];
    }
}
