// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {RoutePool} from "./RoutePool.sol";
import {LeanSettlement} from "./LeanSettlement.sol";
import {FraudCourt} from "./FraudCourt.sol";
import {ISP1Verifier} from "./ISP1Verifier.sol";
import {IERC20Metadata} from "@openzeppelin/contracts/token/ERC20/extensions/IERC20Metadata.sol";

/// @title Stake on routes, verifiers' pools and backing forfeits (R6.24 to R6.33, spec §71, §73)
/// @notice Every rule here moves money, so every rule here is in the contract (§73: no client rule is added).
///
///         - **Stake is the bond (R6.24, spec §85).** A wallet's bond is exactly its own stake on routes, cooling
///           included: `S_a = Σ_r σ_{a,r}` (`assigned`), from zero. A wallet stakes on any route, entry or not
///           (`stakeOn`): its own UNB out of the bond, then UNB it sends (a top-up, R6.23). Settlement stakes the
///           withheld half of its claims on their routes and a builder's part of a bounty on the bounty's route
///           (`stakeFor`, R6.8). It takes stake off (`unstakeFrom`), when it cools for `claims.unbond` epochs, still its
///           bond, before it leaves the bond (`release`). There is no delegation (spec §89): UNB enters a bond only by
///           these paths.
///         - **Verifiers (R6.27, R6.29, spec §91).** Stake counts on a route once the wallet has checked it: its entry
///           served a claimed passed line there paid by another identity, or it paid for one of another identity's entry
///           at the price in that entry's signed listing, claimed by a claim that carried the listing and its terms (the
///           court's `check`, or `Listings.showAndClaim`). It counts from the next epoch's close and keeps counting until
///           taken off, forfeited or its identity moves: no timer, no refresh. A payer can always claim its own line, so a
///           payee can't keep a verifier out by never claiming its check.
///         - **Fraud (R6.16, R6.32).** Fraud proofs are judged by the court this contract makes (`court`, commit and
///           reveal, and the accident vote). On a proof the fraudster's whole bond is forfeited, with every claim still
///           vesting and its pool earnings. The reporter's share, `fraud.reporter_share` of that whole bond, all of it
///           the fraudster's own, goes to the court, which pays it to the first valid commitment or burns it;
///           everything else is burned.
///         - **Backing (R6.31, R6.33, R6.34, spec §91).** The proof reaches the stake of wallets that checked the route
///           through the fraudulent entry at or before the fraud's epoch, whatever entries their later checks went
///           through, as of the fraud's epoch, cooling included. It freezes that stake, and holds what it had earned on the route, while the
///           court's vote runs; then, unless the backers are spared, it burns it, at most `fraud.backing_cap` (75%) of
///           the fraudster's own forfeited bond in all, pro rata, burns the same share of each backer's held earnings
///           (the rest is its own again), and marks each backer whose stake it took for that share of
///           `fraud.mark_epochs` from the vote's end. A forfeited bond under `MIN_BACKING_BOND` opens no proof at all. Spared backers get their stake and their held
///           earnings back. While marked, what the wallet's stake earns on any route is burned when
///           collected.
///         - **Checks (R6.27, R6.29, §73.5 items 2 and 5).** A line checks the route for its contributor only when
///           another identity paid it, and for its payer only when it paid another identity's entry at least the price
///           in that entry's signed listing, read from the listing's terms (`Listings.listedPrice`). A staker may check
///           from a fresh payer wallet, linked to it only at the claim (the court's `check`).
///
/// @dev   Deployed just before Settlement, with the address Settlement will have and its epoch length; Settlement's
///         constructor refuses one that names another. Settlement holds the wallets' UNB and the USDC; this
///         contract holds the books. Settlement is the only caller of `line` and `collect`, and
///         this contract the only caller of Settlement's `forfeit`. There is no owner and no admin (R10.3).
contract RouteStakes {
    using RoutePool for RoutePool.Book;

    /// @notice How long a backer whose stake a proof took stays marked, from the vote's end (`fraud.mark_epochs`).
    uint64 internal constant MARK_EPOCHS = 90;
    /// @notice The most a proof takes from backers in all, in basis points of the fraudster's own forfeited bond
    ///         (`fraud.backing_cap`). OPEN (owner-tunable); the conservative default is 75%: what the fraudster loses
    ///         even when it reports itself and takes the reporter's quarter back. A wallet can sign two listings of its
    ///         own and reveal them, so whatever a proof costs third parties is a price the fraudster can choose to
    ///         make them pay; at this cap it never costs them more than it costs the fraudster.
    uint256 internal constant BACKING_CAP_BPS = 7_500;
    /// @notice The least forfeited bond that opens a proof against the route's backers (`fraud.min_backing_bond`, OPEN,
    ///         owner-tunable; one bounty unit, 1,000 UNB). Below it the fraudster still loses its whole bond, but nobody
    ///         is frozen, burned or marked: a wallet with no bond or a dust bond can't freeze a route's backers, and
    ///         each proof that does costs its fraudster at least this.
    uint256 internal constant MIN_BACKING_BOND = 1_000e18;
    /// @notice Distinct payers counted per contributor, as far as the court's juror rule needs (`fraud.juror_payers`).
    uint256 internal constant PAYERS_COUNTED = 10;

    LeanSettlement public immutable settlement;
    /// @notice Settlement's epoch length: stake counts from the close of the epoch it was added in.
    uint64 public immutable epochBlocks;

    /// @notice Where fraud proofs are committed, revealed and voted on (R6.16, R6.34). Made by this contract's
    ///         constructor, and the only caller of `convict` and `decide`.
    FraudCourt public immutable court;

    RoutePool.Book private _book;

    /// @notice Earned stake staked on a route before any paid use weighs this many basis points per UNB (R6.38, spec §93,
    ///         `route_pool.early_multiplier` = 12): a deployment's value; changing it is a new deployment.
    uint256 public constant EARLY_MULTIPLIER_BPS = 120_000;
    /// @notice The early weight's fade halves every this many USDC of the route's paid use (R6.38,
    ///         `route_pool.early_halflife`).
    uint256 public constant EARLY_HALFLIFE_USDC = 693;
    /// @dev `EARLY_HALFLIFE_USDC` in the smallest unit of Settlement's USDC, read from its decimals at first use:
    ///      Settlement is deployed after the route stakes, so the constructor can't ask it.
    uint256 private _halflife;

    struct Mark {
        uint64 until; // marked while the epoch is below this
        uint32 count; // every mark the wallet has had
    }

    /// @notice How many times each wallet has been proven fraudulent.
    mapping(address => uint32) public frauds;
    mapping(address => Mark) private _marks;
    /// @notice Distinct payers whose passed lines each contributor's entries served, counted up to PAYERS_COUNTED.
    mapping(address => uint256) public payersOf;
    mapping(address => mapping(address => bool)) private _paidBy;
    /// @dev USDC to burn, handed to Settlement's burn buffer at its next collect or forfeit.
    uint256 private _burnUsdc;

    event Staked(address indexed wallet, bytes32 indexed route, int256 delta, uint256 staked, uint256 assigned);
    /// @notice A route's counted weight and weight still warming after every stake, unstake, release or bounty move on it
    ///         (R8.40, spec §96, PROPOSED): clients read a fall in what backs a route from this one event, never by summing
    ///         wallets. These are weights (R6.38), what the pool pays by, as `routePool` reads them: equal to UNB staked
    ///         when nothing on the route was earned early, and up to `EARLY_MULTIPLIER_BPS` times it when some was. A
    ///         wallet's own UNB on a route is in `Staked`. A fraud proof's stake changes are in `Convicted` and `Unfrozen`.
    event RouteStake(bytes32 indexed route, uint256 counted, uint256 warming);
    /// @notice A claimed line's pool part `amount` went to `route`'s pool (R6.25).
    event Pooled(bytes32 indexed route, uint256 amount);
    /// @notice `wallet` was convicted of fraud about `entry` on `route`, which opened proof `proof` there (zero: a leak
    ///         proof, which opens none); its bond `bond` was forfeited.
    event Convicted(address indexed wallet, bytes32 indexed route, uint32 proof, bytes32 entry, uint256 bond);
    /// @notice `wallet` checked `route` through `entry` from payer wallet `payer` (§73.5 item 5).
    event Checked(address indexed wallet, bytes32 indexed route, bytes32 entry, address payer);
    /// @notice `wallet`'s stake frozen by proof `proof` on `route` was settled: `burned` of `frozen` burned, the rest
    ///         released; marked until `markedUntil` when anything burned.
    event Unfrozen(address indexed wallet, bytes32 indexed route, uint32 proof, uint256 frozen, uint256 burned, uint64 markedUntil);

    error NotSettlement();
    error ZeroAmount();
    error Left();
    error NotCourt();
    error TakenDown();

    /// @notice What leak proofs took down (R6.36), by `takedownKey(leaker, route)`: no line a claim credits to the
    ///         leaker's entries on that route is ever paid again, even after it bonds again and relists. Other
    ///         contributors' entries on the route are untouched. Settlement tells the books a line's route and
    ///         contributor, not its entry, and has no room for a check of its own (EIP-170), so the takedown is keyed
    ///         by both.
    mapping(bytes32 => bool) public takenDown;

    /// @notice Stake on a route that came from a bounty (R8.27), per route and wallet, as Settlement's bounties
    ///         assigned it, less what the wallet took off the route since. A proof burns none of it (R8.30). Kept with the
    ///         wallet generation it was staked in: a fraud proof against the wallet takes it with the bond (R6.16), so it
    ///         never shelters stake the wallet stakes after, nor lets a reopen pull that stake off uncooled.
    mapping(bytes32 => mapping(address => BountyPart)) private _bountyOn;

    struct BountyPart {
        uint224 amount;
        uint32 gen;
    }

    /// @notice The key a leak proof's takedown of `contributor`'s entries on `route` is kept under:
    ///         `keccak256(abi.encode(contributor, route))`.
    function takedownKey(address contributor, bytes32 route) internal pure returns (bytes32) {
        return keccak256(abi.encode(contributor, route));
    }

    /// @param verifier_ The verifier of the leak proof's system (`fraud.proof_system`), and `leakProgram_` the pinned
    ///        leak program's verifying key, which pins the detector version (`fraud.detector`) it runs.
    /// @param jurorStake_ `fraud.juror_stake`, the least own counted stake a juror holds throughout (R6.34), passed to the
    ///        court. OPEN (owner): a deployment passes the value the owner sets.
    constructor(LeanSettlement settlement_, uint64 epochBlocks_, ISP1Verifier verifier_, bytes32 leakProgram_, uint256 jurorStake_) {
        settlement = settlement_;
        epochBlocks = epochBlocks_;
        court = new FraudCourt(this, verifier_, leakProgram_, jurorStake_);
    }

    modifier onlyCourt() {
        if (msg.sender != address(court)) revert NotCourt();
        _;
    }

    modifier onlySettlement() {
        if (msg.sender != address(settlement)) revert NotSettlement();
        _;
    }

    /// @notice Settlement's epoch, read from the same clock.
    function epoch() public view returns (uint64) {
        return uint64(block.number / epochBlocks);
    }

    // ─────────────────────────────────────────────────────────────── the wallet's stake (R6.24)

    /// @notice Stakes `amount` UNB of the caller's on `route`, any route (R6.24): its own UNB out of the bond first;
    ///         what that doesn't cover is a top-up, sent by the caller now (R6.23),
    ///         which must have let Settlement take it. It counts from this epoch's close while the caller's checks keep
    ///         it counting (R6.27): a wallet stakes, then checks.
    function stakeOn(bytes32 route, uint256 amount) external {
        if (amount == 0) revert ZeroAmount();
        (, uint256 filled,,, bool left) = settlement.bondOf(msg.sender);
        if (left) revert Left();
        uint256 over = _book.stake(route, msg.sender, amount, filled, epoch());
        if (over != 0) settlement.topUp(msg.sender, over);
        _staked(msg.sender, route, int256(amount));
    }

    /// @notice Only Settlement: stakes `amount` UNB of `who`'s own, which Settlement has just taken in, on `route` (R6.8):
    ///         the withheld half of a claim, on the routes its lines came from (R6.9), or withheld USDC that waited for a
    ///         swap (`stakeHeld`). Ordinary stake, which a fraud proof forfeits with the bond. A record a fraud proof left
    ///         void on the route is cleared first, what it had earned there burned, so no claim stops on it.
    ///         It is earned stake, and weighs more the less the route has been paid for so far (R6.38, spec §93), only
    ///         when its source added paid use: `who`'s entry served a counting line on `route` in this transaction, and
    ///         served none there that added no paid use (`line`, `_source`). Anything else weighs its UNB: a skill's line
    ///         or a line that doesn't count adds no paid use, so a wallet the chain can't link to the author can't buy
    ///         the early weight with it; a server's share is no route's own use; and withheld USDC that waited is staked
    ///         in a later transaction, with no line to read.
    function stakeFor(address who, bytes32 route, uint256 amount) external onlySettlement {
        uint256 weight = amount;
        if (_source(route, who) == EARLY) {
            (, uint256 paid) = _book.weightOf(route, who);
            uint256 h = _halflife;
            if (h == 0) _halflife = h = earlyHalflife();
            weight = RoutePool.earnedWeight(amount, paid, EARLY_MULTIPLIER_BPS, h);
        }
        _stakeAs(who, route, amount, weight, epoch());
        _staked(who, route, int256(amount));
    }

    /// @dev What this transaction's lines said of `who`'s entries on `route` (EIP-1153 transient storage, set by `line`):
    ///      zero, none served a line; `EARLY`, one served a counting line, which added its price to the route's paid use;
    ///      `PAR`, one served a line that added none. `PAR` wins, so a claim mixing the two is staked at par.
    uint256 private constant EARLY = 1;
    uint256 private constant PAR = 2;

    function _sourceKey(bytes32 route, address who) private pure returns (bytes32) {
        return keccak256(abi.encode("unbrowse/earned-source", route, who));
    }

    function _source(bytes32 route, address who) private view returns (uint256 v) {
        bytes32 k = _sourceKey(route, who);
        assembly ("memory-safe") {
            v := tload(k)
        }
    }

    function _setSource(bytes32 route, address who, uint256 used) private {
        bytes32 k = _sourceKey(route, who);
        uint256 v = used == 0 ? PAR : EARLY;
        assembly ("memory-safe") {
            if lt(tload(k), v) { tstore(k, v) }
        }
    }

    /// @notice Only Settlement: stakes earned UNB weighing its UNB, never early (R6.38): a builder's part of a released
    ///         bounty (R8.10), whose source added no paid use to the route.
    function stakeForAtPar(address who, bytes32 route, uint256 amount) external onlySettlement {
        _stakeAs(who, route, amount, amount, epoch());
        _staked(who, route, int256(amount));
    }

    /// @dev Stakes UNB Settlement has just taken in for `who` on `route` with its weight, clearing a record a fraud proof
    ///      left void.
    function _stakeAs(address who, bytes32 route, uint256 amount, uint256 weight, uint64 now_) private {
        if (_book.isVoid(route, who)) _clearVoid(route, who, now_);
        _book.stake(route, who, amount, weight, type(uint256).max, now_);
    }

    /// @notice Takes `amount` of the caller's stake off `route` at once: it stops counting now, the warm part first, and
    ///         cools for `claims.unbond` epochs, assigned and forfeitable by a proof about the route, before it is free
    ///         (R6.31). What it earned until now stays to collect.
    function unstakeFrom(bytes32 route, uint256 amount) external {
        if (amount == 0) revert ZeroAmount();
        // Stake taken off a route leaves its bounty part first, so stake staked later can't shelter under it.
        uint256 d = _bountyOf(route, msg.sender);
        _setBounty(route, msg.sender, d > amount ? d - amount : 0);
        _unstake(route, msg.sender, amount);
    }

    /// @notice A poster's bounty stake (R8.27, R8.5), only through Settlement for its bounties. With `from` zero: stakes
    ///         `amount` of `who`'s own UNB, which the bounty has just paid in, on `to`. Otherwise `from` failed: `who`'s
    ///         bounty stake still on it comes off at once, uncooled, back to the bounty (`amount` and `to` are ignored).
    ///         Returns the stake put on `to`, or taken off `from`.
    function bounty(address who, bytes32 from, bytes32 to, uint256 amount)
        external
        onlySettlement
        returns (uint256)
    {
        uint64 now_ = epoch();
        if (from != 0) {
            // Stake a proof reaches must be judged first (`register`): what it froze stays frozen, still bounty (R8.30).
            (uint256 staked,,) = _book.stakeOf(from, who, now_);
            uint256 d = _bountyOf(from, who);
            amount = d < staked ? d : staked;
            if (amount == 0) return 0;
            _setBounty(from, who, d - amount);
            _book.unstake(from, who, amount, now_, 0);
            _staked(who, from, -int256(amount));
            return amount;
        }
        // The poster's own UNB left on the route, not earned stake: it weighs its UNB (R6.38).
        _stakeAs(who, to, amount, amount, now_);
        _setBounty(to, who, _bountyOf(to, who) + amount);
        _staked(who, to, int256(amount));
        return amount;
    }

    /// @notice Frees the caller's stake taken off `route` that has finished cooling: it leaves the bond (R6.24), its
    ///         UNB free in Settlement to withdraw (`unbond`) or stake again.
    function release(bytes32 route) external {
        _book.release(route, msg.sender, epoch());
        _staked(msg.sender, route, 0);
    }

    function forfeitCooling(bytes32 route, address who, uint256 amount) external onlySettlement {
        _book.forfeitCooling(route, who, amount, epoch());
        _staked(who, route, -int256(amount));
    }

    function _unstake(bytes32 route, address who, uint256 amount) private {
        uint64 now_ = epoch();
        _book.unstake(route, who, amount, now_, now_ + settlement.unbondEpochs());
        _staked(who, route, -int256(amount));
    }

    function _staked(address who, bytes32 route, int256 delta) private {
        uint64 now_ = epoch();
        (uint256 staked,,) = _book.stakeOf(route, who, now_);
        emit Staked(who, route, delta, staked, _book.assigned[who]);
        (uint256 counted, uint256 warming,,) = _book.routeOf(route, now_);
        emit RouteStake(route, counted, warming);
    }

    // ─────────────────────────────────────────────────────────────── Settlement's calls

    /// @notice A claimed passed line on `route`, served by an entry of `contributor`'s and paid for by `payer`: its pool
    ///         part `p` goes to the route's pool when stake counts there (returning `p`, else zero, and then Settlement
    ///         pays the entry all of the contributor share, R6.25), and it checks the route for the contributor when
    ///         another identity paid. It is the payer's check only through `checkFor` (R6.29). `used` is the line's price
    ///         when it counts (R4.33), else zero: the route's paid use, which fades the early weight (R6.38).
    function line(bytes32 route, uint256 p, address contributor, address payer, bytes32 entry, uint256 used)
        external
        onlySettlement
        returns (uint256 took)
    {
        // The leaker's entries on a route a leak proof took down are paid nothing, so the whole claim fails and the
        // payer is charged nothing (R6.36).
        if (takenDown[takedownKey(contributor, route)]) revert TakenDown();
        // A line its contributor paid, itself or through a key the chain links to it, moves money between one party's
        // pockets: it is no paid use of the route (R6.38). Counted, it would fade the early weight of the route's other
        // builders, and buy the payer's own withheld half the early weight, for the platform and burn shares.
        if (used != 0 && settlement.controllerOf(payer) == settlement.controllerOf(contributor)) used = 0;
        took = _book.line(route, p, contributor, payer, entry, used, epoch());
        if (took != 0) emit Pooled(route, took);
        _setSource(route, contributor, used);
        if (payer != contributor && payersOf[contributor] < PAYERS_COUNTED && !_paidBy[contributor][payer]) {
            _paidBy[contributor][payer] = true;
            payersOf[contributor] += 1;
        }
    }

    /// @notice A check of `route` through `entry` for `staker` from payer wallet `payer`, claimed and judged by a claim
    ///         that carried the entry's signed listing: the court's `check` (§73.5 item 5), or `Listings.showAndClaim`
    ///         through the court (`showChecks`), where the payer is the staker.
    function checkFor(bytes32 route, address staker, bytes32 entry, address payer) external onlyCourt {
        _book.check(route, staker, entry, epoch());
        emit Checked(staker, route, entry, payer);
    }

    /// @notice What Settlement pays `who` for its earnings on `route`, and USDC to burn. While `who` is marked its
    ///         earnings are burned instead (R6.33).
    function collect(bytes32 route, address who) external onlySettlement returns (uint256 pay, uint256 burn) {
        pay = _book.take(route, who, epoch());
        if (marked(who)) {
            _burnUsdc += pay;
            pay = 0;
        }
        burn = _burnUsdc + _book.burnUsdc;
        _burnUsdc = 0;
        _book.burnUsdc = 0;
        if (pay == 0 && burn == 0) revert ZeroAmount();
    }

    // ─────────────────────────────────────────────────────────────── fraud (R6.16, R6.31 to R6.34)

    /// @notice The court found `w` signed conflicting listings of `entry` on `route` (R6.15 (a)), the fraud's epoch being
    ///         `fraudAt`. Forfeits `w`'s whole bond, its claims still vesting and its pool earnings; the
    ///         reporter's share of that bond, all of it `w`'s own, goes to the court (R6.32). Opens a proof on the
    ///         route that freezes its backers until `until`, capped at BACKING_CAP_BPS of `w`'s forfeited bond, which
    ///         it returns with the proof's number; a bond below MIN_BACKING_BOND opens none (`k` zero).
    function convict(address w, bytes32 route, bytes32 entry, uint64 fraudAt, uint64 until)
        external
        onlyCourt
        returns (uint32 k, uint256 own)
    {
        uint64 now_ = epoch();
        own = _forfeit(w, route, now_);
        if (own >= MIN_BACKING_BOND) k = _book.openProof(route, entry, fraudAt, until, own * BACKING_CAP_BPS / 10_000, now_);
        _mark(w, now_, MARK_EPOCHS);
        _settleForfeit(w, own);
        emit Convicted(w, route, k, entry, own);
    }

    /// @notice The court found that the body credited to `w` as entry `entry` (content entry `content`) on `route`
    ///         leaks a credential (R6.15 (b)). Forfeits `w`'s bond as `convict` does (R6.16), but opens no proof on the
    ///         route, so no backer's stake is taken, and marks nobody (R6.33, R6.36). `w`'s entries on `route` are taken
    ///         down: no later line on them is paid.
    function forfeitLeak(address w, bytes32 route, bytes32 entry) external onlyCourt returns (uint256 own) {
        own = _forfeit(w, route, epoch());
        takenDown[takedownKey(w, route)] = true;
        _settleForfeit(w, own);
        emit Convicted(w, route, 0, entry, own);
    }

    /// @dev What every fraud proof forfeits of `w` (R6.16): it is recorded on `w` and its route stakes are void.
    ///      Returns its bond, its stake on every route, cooling and frozen included; UNB already cooled out of the bond
    ///      is no part of it. Stake a proof took stops counting at once (R6.27), or the pool would go on paying its
    ///      weight, which nobody can collect. The proof's route is cleared here, the one record the proof names; a
    ///      wallet's other routes can't be walked in a bounded call, so anyone with stake on one clears it (`clearVoid`).
    function _forfeit(address w, bytes32 route, uint64 now_) private returns (uint256 bond) {
        frauds[w] += 1;
        bond = _book.assigned[w];
        _book.forfeitWallet(w);
        _clearVoid(route, w, now_);
    }

    /// @dev Has Settlement forfeit `w`'s bond `bond`, its claims still vesting and its pool earnings, the reporter's
    ///      share going to the court.
    function _settleForfeit(address w, uint256 bond) private {
        uint256 usdc = _burnUsdc + _book.burnUsdc;
        _burnUsdc = 0;
        _book.burnUsdc = 0;
        settlement.forfeit(w, bond, address(court), usdc);
    }

    /// @notice The court found an earlier commitment for proof `k` of `route`: its fraud epoch moves back to `at`.
    function refraud(bytes32 route, uint32 k, uint64 at) external onlyCourt {
        _book.refraud(route, k, at);
    }

    /// @notice The court's decision on proof `k` of `route`: whether the backers it froze are spared (R6.34).
    function decide(bytes32 route, uint32 k, bool spared) external onlyCourt {
        _book.decide(route, k, spared);
    }

    /// @notice Judges `wallet`'s stake on `route` against proof `k` there, freezing what the proof reaches. Anyone may;
    ///         the reporter's node registers the route's backers while the vote runs.
    function register(bytes32 route, address wallet, uint32 k) external {
        _book.register(route, wallet, k, epoch());
    }

    /// @notice Settles `wallet`'s stake frozen by proof `k` on `route` once the court has decided it: its share of the
    ///         cap is burned out of its bond, the same share of its held earnings is burned, and it is marked for that
    ///         share of MARK_EPOCHS; the rest, or all of it when the backers are spared, cools on the route for
    ///         `claims.unbond` before it is free bond again, and unburned earnings are its own to collect on the route
    ///         again. Anyone may.
    function unfreeze(bytes32 route, uint32 k, address wallet) external {
        uint256 frozen = _book.frozen[route][k][wallet].stake;
        (uint256 burn, uint64 until, bool own, uint256 live, uint256 weight) = _book.unfreeze(route, k, wallet, epoch());
        // The bounty part of what was frozen is spared (R8.30): verifying a builder by use is not backing it. It goes back
        // on the route as bounty stake, so the bounty can still take it back when the route has failed (R8.5). Stake a
        // conviction since took with the wallet's bond has nothing to go back.
        uint256 d = own ? _bountyOf(route, wallet) : 0;
        if (d > frozen) d = frozen;
        burn -= burn * d / frozen;
        if (d != 0) _book.stake(route, wallet, d, type(uint256).max, epoch());
        // A backer the proof takes nothing from has the stake that was on the route back there, at the weight it had
        // (R6.38): a spared backer keeps what its early stake earned it, and the stake is as reachable as it was.
        uint256 rest = own ? frozen - burn - d : 0;
        if (burn == 0 && live > d && rest != 0) {
            uint256 on = live - d;
            if (on > rest) on = rest;
            _book.stake(route, wallet, on, weight * on / live, type(uint256).max, epoch());
            rest -= on;
        }
        // The rest is the wallet's again, as stake taken off the route: it cools for `claims.unbond` before it leaves
        // the bond (R6.24), so a proof about another of the route's entries still reaches it meanwhile.
        if (rest != 0) _book.coolBack(route, wallet, rest, epoch(), epoch() + settlement.unbondEpochs());
        uint64 markedUntil;
        if (burn != 0) {
            settlement.forfeit(wallet, burn, address(0), 0);
            // Marked for the share of its frozen stake the proof took (R6.33): a backer the cap burns a sliver of is
            // marked for a sliver of MARK_EPOCHS, so what the mark costs it scales with the cap like the burn does.
            uint64 epochs = uint64(MARK_EPOCHS * burn / frozen);
            if (epochs != 0) markedUntil = _mark(wallet, until, epochs);
        }
        emit Unfrozen(wallet, route, k, frozen, burn, markedUntil);
    }

    /// @notice Takes a convicted wallet's void record out of `route`'s books, anyone may; what it had earned there is
    ///         burned.
    function clearVoid(bytes32 route, address wallet) external {
        _clearVoid(route, wallet, epoch());
    }

    function _clearVoid(bytes32 route, address wallet, uint64 now_) private {
        _burnUsdc += _book.clearVoid(route, wallet, now_);
    }

    function _mark(address w, uint64 at, uint64 epochs) private returns (uint64 until) {
        Mark storage m = _marks[w];
        until = at + epochs;
        if (until > m.until) m.until = until;
        m.count += 1;
    }

    // ─────────────────────────────────────────────────────────────── holding

    /// @notice A public note that a node serves an entry (R7.3): it decides no payout and locks nothing. The serving 5%
    ///         pays the node a line names as its server, note or not. Kept here, beside the stakes on
    ///         routes, for room in Settlement's creation code.
    mapping(address => mapping(bytes32 => bool)) public holding;

    event HoldStarted(address indexed holder, bytes32 indexed routeId);
    event HoldReleased(address indexed holder, bytes32 indexed routeId, uint64 releaseAt);

    error AlreadyHolding();
    error NotHolding();

    /// @notice Notes that the caller serves an entry.
    function holdRoute(bytes32 routeId) external {
        if (holding[msg.sender][routeId]) revert AlreadyHolding();
        holding[msg.sender][routeId] = true;
        emit HoldStarted(msg.sender, routeId);
    }

    /// @notice Stops the note.
    function releaseHold(bytes32 routeId) external {
        if (!holding[msg.sender][routeId]) revert NotHolding();
        holding[msg.sender][routeId] = false;
        emit HoldReleased(msg.sender, routeId, 0);
    }

    // ─────────────────────────────────────────────────────────────── reading

    /// @notice What `wallet` has locked on routes: stake assigned plus stake taken off and still cooling.
    function assigned(address wallet) external view returns (uint256) {
        return _book.assigned[wallet];
    }

    /// @notice The part of `assigned` that is cooling.
    function cooling(address wallet) external view returns (uint256) {
        return _book.cooling[wallet];
    }

    /// @notice Whether `wallet` is marked now: its pool earnings are burned when taken (R6.33).
    function marked(address wallet) public view returns (bool) {
        return _marks[wallet].until > epoch();
    }

    /// @notice `wallet`'s mark: the epoch it ends at (in the past when it has ended) and how many it has had.
    function markOf(address wallet) external view returns (uint64 until, uint32 count) {
        Mark storage m = _marks[wallet];
        return (m.until, m.count);
    }

    /// @notice `wallet`'s stake on `route` that has counted (R6.27) in every epoch of the last `epochs` and counts now
    ///         (R6.34): what the court sums for the juror's test. With `epochs` zero, all of it that counts now (R6.27),
    ///         what `Domains` reads for a witness's pledge (R4.15 item 2).
    function heldOn(bytes32 route, address wallet, uint64 epochs) external view returns (uint256) {
        return _book.heldFor(route, wallet, epochs, epoch());
    }

    /// @notice `wallet`'s weight on `route` (R6.38), the route's paid use, and the multiplier earned stake staked on it
    ///         now would get, in basis points.
    function weightOf(bytes32 route, address wallet) external view returns (uint256 weight, uint256 paid, uint256 multBps) {
        (weight, paid) = _book.weightOf(route, wallet);
        multBps = RoutePool.earlyMult(paid, EARLY_MULTIPLIER_BPS, earlyHalflife());
    }

    /// @notice The early weight's half-life in the smallest unit of Settlement's USDC (R6.38): 693 USDC.
    function earlyHalflife() public view returns (uint256) {
        uint256 h = _halflife;
        return h != 0 ? h : EARLY_HALFLIFE_USDC * 10 ** IERC20Metadata(address(settlement.usdc())).decimals();
    }

    /// @notice `wallet`'s stake on `route`, warm or not; whether any of it counts now; and what taking would pay it.
    function stakeOf(bytes32 route, address wallet)
        external
        view
        returns (uint256 staked, bool counted, uint256 earned)
    {
        return _book.stakeOf(route, wallet, epoch());
    }

    /// @notice `wallet`'s bounty stake on `route` (R8.27) not yet taken off it or back to its bounty: on the route, or
    ///         frozen by a proof until that is judged. A void record has none: the proof against the wallet took it.
    function bountyStakeOf(bytes32 route, address wallet) external view returns (uint256) {
        return _book.isVoid(route, wallet) ? 0 : _bountyOf(route, wallet);
    }

    /// @dev `wallet`'s bounty stake on `route` of its generation now: none of an earlier one, which a proof took.
    function _bountyOf(bytes32 route, address wallet) private view returns (uint256) {
        BountyPart storage p = _bountyOn[route][wallet];
        return p.gen == _book.gen[wallet] ? p.amount : 0;
    }

    function _setBounty(bytes32 route, address wallet, uint256 amount) private {
        _bountyOn[route][wallet] = BountyPart(uint224(amount), _book.gen[wallet]);
    }

    /// @notice `wallet`'s checks on `route`: the epoch its stake began counting (zero: it isn't, so its next check starts
    ///         it), the epoch of its latest check, and stake taken off and cooling until `coolUntil`. `lapse` keeps its
    ///         name for the deployments and clients before spec §91; stake does not lapse. A void record reads as
    ///         nothing: what cooled there was forfeited with the bond, and `release` refuses it.
    function checkOf(bytes32 route, address wallet)
        external
        view
        returns (uint64 lapse, uint64 lastCheck, uint256 cool, uint64 coolUntil)
    {
        if (_book.isVoid(route, wallet)) return (0, 0, 0, 0);
        RoutePool.Stake storage s = _book.stakes[route][wallet];
        lapse = s.run == 0 ? 0 : s.run - 1;
        lastCheck = s.lastCheck == 0 ? 0 : s.lastCheck - 1;
        return (lapse, lastCheck, s.cool, s.coolUntil);
    }

    /// @notice The epoch of `wallet`'s first check on `route` through `entry`, plus one, zero for never (R6.31, spec §91):
    ///         what a fraud proof about that entry reads.
    function checkedAtOf(bytes32 route, address wallet, bytes32 entry) external view returns (uint64) {
        return _book.checkedAt[route][wallet][entry];
    }

    /// @notice The epoch of `wallet`'s first check on `route` through `entry` (R6.31, spec §91), which is what a fraud
    ///         proof about that entry reads, and its latest check on the route. Zero means never checked. `first`, `last`
    ///         and the two `prev` slots keep the shape clients had before spec §91: `prevFirst` and `prevLast` are zero.
    function seenOf(bytes32 route, address wallet, bytes32 entry)
        external
        view
        returns (uint64 first, uint64 last, uint64 prevFirst, uint64 prevLast)
    {
        (uint64 at,) = _book.checkedOf(route, wallet, entry);
        uint64 e = at == 0 ? 0 : at - 1;
        return (e, e, 0, 0);
    }

    /// @notice A route's pool: its counted weight (R6.38; its counted stake when nothing on it was earned early), weight still warming, the running sum per unit of stake (scaled by
    ///         1e36), the USDC it holds for its stakers, and its generation (each fraud proof about it starts one).
    function routePool(bytes32 route)
        external
        view
        returns (uint256 counted, uint256 warming, uint256 acc, uint256 held)
    {
        return _book.routeOf(route, epoch());
    }

    /// @notice Proof `k` on `route`: the fraud's epoch, when its freeze ends, its state (0 voting, 1 burn, 2 spared),
    ///         its entry, the stake it froze and the most it takes.
    function proofOf(bytes32 route, uint32 k)
        external
        view
        returns (uint64 fraudAt, uint64 until, uint8 state, bytes32 entry, uint256 frozen, uint256 cap)
    {
        RoutePool.Proof storage P = _book.proofs[route][k];
        return (P.epoch, P.until, P.state, P.entry, P.frozen, P.cap);
    }

    /// @notice Proofs opened on `route`, and the proof about `entry` (zero: none).
    function proofsOn(bytes32 route, bytes32 entry) external view returns (uint32 count, uint32 k) {
        return (_book.routes[route].proofs, _book.proofOf[route][entry]);
    }

    /// @notice `wallet`'s stake frozen by proof `k` on `route`, its earnings held with it, and whether registering it
    ///         now would freeze stake (`pending`).
    function frozenOf(bytes32 route, uint32 k, address wallet)
        external
        view
        returns (uint256 frozen, uint256 held, bool pending)
    {
        RoutePool.Frozen storage f = _book.frozen[route][k][wallet];
        return (f.stake, f.usdc, _book.reach(route, wallet, k, epoch()) != 0);
    }
}
