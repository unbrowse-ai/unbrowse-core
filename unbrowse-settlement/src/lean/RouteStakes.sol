// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {SignatureChecker} from "@openzeppelin/contracts/utils/cryptography/SignatureChecker.sol";
import {RoutePool} from "./RoutePool.sol";
import {Bond} from "./Bond.sol";
import {LeanSettlement} from "./LeanSettlement.sol";
import {FraudCourt} from "./FraudCourt.sol";
import {ISP1Verifier} from "./ISP1Verifier.sol";

/// @dev UNB burns its holder's own balance; a token without `burn` is sent to the burn address instead.
interface IBurnableUnb {
    function burn(uint256 amount) external;
}

/// @title Stake on routes, verifiers' pools, delegation and backing forfeits (R6.24 to R6.33, spec §71, §73)
/// @notice Every rule here moves money, so every rule here is in the contract (§73: no client rule is added).
///
///         - **Stake is the bond (R6.24, spec §85).** A wallet's bond is exactly its stake on routes, own and delegated,
///           cooling included: `S_a = Σ_r σ_{a,r}` (`assigned`), from zero. A wallet stakes on any route, entry or not
///           (`stakeOn`): UNB delegated to it and not yet staked, its own UNB out of the bond, then UNB it sends (a
///           top-up, R6.23). Settlement stakes the withheld half of its claims on their routes and a builder's part of a
///           bounty on the bounty's route (`stakeFor`, R6.8). It takes stake off (`unstakeFrom`), when it cools for
///           `claims.unbond` epochs, still its bond, before it leaves the bond (`release`). Its own UNB counts as staked
///           before UNB delegated to it.
///         - **Verifiers (R6.27, R6.29).** Stake counts on a route while the wallet keeps checking it: within the last
///           `route_pool.check_every` epochs, its entry served a claimed passed line there paid by another identity, or
///           it paid for one of another identity's entry at the price in that entry's signed listing, claimed by a claim
///           that carried the listing and its terms (the court's `check`, or `Listings.showAndClaim`). A payer can
///           always claim its own line, so a payee can't keep a verifier out by never claiming its check. `RoutePool`
///           keeps the lapses exact in O(1).
///         - **Delegation (R6.30).** Any address delegates UNB to a wallet with an identity for shares of the wallet's
///           vault (`delegate`). Delegated UNB counts in the wallet's bond once the wallet stakes it on a route; until
///           then it earns nothing and backs nothing, and a fraud proof still forfeits it. The wallet's pool earnings
///           split when taken (`split`): `(1 − κ)·D/S` to the vault, where `κ` is the wallet's commission (a change takes
///           effect `claims.unbond` epochs after it is set), `D` the delegated UNB staked and `S` the whole bond; the rest
///           is the wallet's. Delegators earn nothing from the entry share. A forfeit shares into the vault pro rata
///           without a loop: it lowers the UNB behind each share. `undelegate` waits `claims.unbond`.
///         - **Fraud (R6.16, R6.32).** Fraud proofs are judged by the court this contract makes (`court`, commit and
///           reveal, and the accident vote). On a proof the fraudster's whole bond is forfeited, with the UNB delegated
///           to it and on its way out of its vault, every claim still vesting, and its pool earnings. The reporter's
///           share, `fraud.reporter_share` of the fraudster's own bond and never of delegated UNB, goes to the court,
///           which pays it to the first valid commitment or burns it; everything else is burned.
///         - **Backing (R6.31, R6.33, R6.34).** The proof reaches the stake of wallets with a check through the
///           fraudulent entry in the window before the fraud, whatever entries their later checks went through, as of the
///           fraud's epoch, cooling included. It freezes that stake, and holds what it had earned on the route, while the
///           court's vote runs; then, unless the backers are spared, it burns it, at most `fraud.backing_cap` times the
///           fraudster's own forfeited bond in all, pro rata, burns the held earnings, and marks each backer whose stake
///           it took for `fraud.mark_epochs` from the vote's end. Spared backers get their stake and their held
///           earnings back. While marked, what the wallet's stake earns on any route, its delegators' part included, is
///           burned when taken.
///         - **Checks (R6.27, R6.29, §73.5 items 2 and 5).** A line checks the route for its contributor only when
///           another identity paid it, and for its payer only when it paid another identity's entry at least the price
///           in that entry's signed listing, read from the listing's terms (`Listings.listedPrice`). A staker may check
///           from a fresh payer wallet, linked to it only at the claim (the court's `check`).
///
/// @dev   Deployed just before Settlement, with the address Settlement will have and its epoch length; Settlement's
///         constructor refuses one that names another. Settlement holds the wallets' own UNB and the USDC; this
///         contract holds the delegated UNB and the books. Settlement is the only caller of `line` and `collect`, and
///         this contract the only caller of Settlement's `forfeit`. There is no owner and no admin (R10.3).
contract RouteStakes {
    using RoutePool for RoutePool.Book;
    using SafeERC20 for IERC20;

    /// @notice How long a backer whose stake a proof took stays marked, from the vote's end (`fraud.mark_epochs`).
    uint64 internal constant MARK_EPOCHS = 90;
    /// @notice The most a proof takes from backers in all, as a multiple of the fraudster's own forfeited bond
    ///         (`fraud.backing_cap`).
    uint256 internal constant BACKING_CAP = 10;
    /// @notice Distinct payers counted per contributor, as far as the court's juror rule needs (`fraud.juror_payers`).
    uint256 internal constant PAYERS_COUNTED = 10;
    /// @notice A check keeps stake counting this many epochs (`route_pool.check_every`).
    uint64 internal constant CHECK_EVERY = RoutePool.CHECK_EVERY;

    LeanSettlement public immutable settlement;
    /// @notice Settlement's epoch length: stake counts from the close of the epoch it was added in.
    uint64 public immutable epochLength;

    /// @notice Where fraud proofs are committed, revealed and voted on (R6.16, R6.34). Made by this contract's
    ///         constructor, and the only caller of `convict` and `decide`.
    FraudCourt public immutable court;

    RoutePool.Book private _book;

    /// @notice One wallet's delegation vault.
    struct Vault {
        uint128 unb; // D: UNB delegated and not on its way out
        uint128 shares;
        uint256 acc; // USDC earned per share, scaled by Bond.ACC_SCALE
        uint32 gen; // a vault emptied by forfeits starts a new generation; older shares are worth nothing
        uint16 kappa; // the commission in force, in bps
        uint16 nextKappa;
        uint64 kappaAt; // the epoch `nextKappa` takes effect from; zero for none
    }

    /// @notice One delegator's position in one wallet's vault.
    struct Position {
        uint128 shares;
        uint32 gen;
        uint32 exitFraud; // the wallet's proven frauds when `exit` was asked for
        uint64 exitAt; // the epoch `exit` may be withdrawn from
        uint128 exit; // UNB on its way out
        uint128 owed; // USDC earned and not yet collected
        uint256 debt;
    }

    struct Mark {
        uint64 until; // marked while the epoch is below this
        uint32 count; // every mark the wallet has had
    }

    mapping(address => Vault) private _vaults;
    mapping(address => mapping(address => Position)) private _positions;
    /// @dev wallet => vault generation => the vault's running sum when it ended.
    mapping(address => mapping(uint32 => uint256)) private _accEnd;
    /// @dev wallet => epoch => UNB leaving its vault that may be withdrawn from that epoch.
    mapping(address => mapping(uint64 => uint256)) private _exitsAt;
    /// @notice How many times each wallet has been proven fraudulent, and the epoch of each proof (1-based).
    mapping(address => uint32) public frauds;
    mapping(address => mapping(uint32 => uint64)) public fraudEpoch;
    mapping(address => Mark) private _marks;
    /// @notice USDC split off to each wallet from its routes' pools, to collect.
    mapping(address => uint256) public due;
    /// @notice Distinct payers whose passed lines each contributor's entries served, counted up to PAYERS_COUNTED.
    mapping(address => uint256) public payersOf;
    mapping(address => mapping(address => bool)) private _paidBy;
    /// @dev USDC to burn, handed to Settlement's burn buffer at its next collect or forfeit.
    uint256 private _burnUsdc;

    event Staked(address indexed wallet, bytes32 indexed route, int256 delta, uint256 staked, uint256 assigned);
    /// @notice A claimed line's pool part `amount` went to `route`'s pool (R6.25).
    event Pooled(bytes32 indexed route, uint256 amount);
    /// @notice `wallet`'s earnings `earned` on `route` were split: `toVault` to its delegators, `burned` because it was
    ///         marked, the rest due to it.
    event Split(address indexed wallet, bytes32 indexed route, uint256 earned, uint256 toVault, uint256 burned);
    event Delegated(address indexed delegator, address indexed wallet, uint256 amount, uint256 shares);
    event Undelegated(address indexed delegator, address indexed wallet, uint256 amount, uint256 shares, uint64 at);
    event ExitWithdrawn(address indexed delegator, address indexed wallet, uint256 amount);
    event CommissionSet(address indexed wallet, uint256 bps, uint64 from);
    /// @notice `wallet` was convicted of fraud about `entry` on `route`, which opened proof `proof` there (zero: a leak
    ///         proof, which opens none); `own` UNB of its own bond and `delegatedBurned` of its vault were forfeited.
    event Convicted(address indexed wallet, bytes32 indexed route, uint32 proof, bytes32 entry, uint256 own, uint256 delegatedBurned);
    /// @notice `wallet` checked `route` through `entry` from payer wallet `payer` (§73.5 item 5).
    event Checked(address indexed wallet, bytes32 indexed route, bytes32 entry, address payer);
    /// @notice `wallet`'s stake frozen by proof `proof` on `route` was settled: `burned` of `frozen` burned (`delegated` of
    ///         it from its vault), the rest released; marked until `markedUntil` when anything burned.
    event Unfrozen(address indexed wallet, bytes32 indexed route, uint32 proof, uint256 frozen, uint256 burned, uint256 delegated, uint64 markedUntil);

    error NotSettlement();
    error ZeroAmount();
    error Left();
    error NoIdentity();
    error NoShares();
    error NotYet();
    error BadCommission();
    error NotCourt();
    error TakenDown();
    error NotSplit();

    /// @notice What leak proofs took down (R6.36), by `takedownKey(leaker, route)`: no line a claim credits to the
    ///         leaker's entries on that route is ever paid again, even after it bonds again and relists. Other
    ///         contributors' entries on the route are untouched. Settlement tells the books a line's route and
    ///         contributor, not its entry, and has no room for a check of its own (EIP-170), so the takedown is keyed
    ///         by both.
    mapping(bytes32 => bool) public takenDown;

    /// @notice Stake on a route that came from a bounty (R8.27), per route and wallet, as Settlement's bounties
    ///         assigned it, less what the wallet took off the route since. A proof burns none of it (R8.30).
    mapping(bytes32 => mapping(address => uint256)) internal bountyOn;

    /// @notice The key a leak proof's takedown of `contributor`'s entries on `route` is kept under:
    ///         `keccak256(abi.encode(contributor, route))`.
    function takedownKey(address contributor, bytes32 route) internal pure returns (bytes32) {
        return keccak256(abi.encode(contributor, route));
    }

    /// @param verifier_ The verifier of the leak proof's system (`fraud.proof_system`), and `leakProgram_` the pinned
    ///        leak program's verifying key, which pins the detector version (`fraud.detector`) it runs.
    /// @param jurorStake_ `fraud.juror_stake`, the least own counted stake a juror holds throughout (R6.34), passed to the
    ///        court. OPEN (owner): a deployment passes the value the owner sets.
    constructor(LeanSettlement settlement_, uint64 epochLength_, ISP1Verifier verifier_, bytes32 leakProgram_, uint256 jurorStake_) {
        settlement = settlement_;
        epochLength = epochLength_;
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
        return uint64(block.timestamp / epochLength);
    }

    // ─────────────────────────────────────────────────────────────── the wallet's stake (R6.24)

    /// @notice Stakes `amount` UNB of the caller's on `route`, any route (R6.24): UNB delegated to it and not yet staked,
    ///         and its own UNB out of the bond, first; what they don't cover is a top-up, sent by the caller now (R6.23),
    ///         which must have let Settlement take it. It counts from this epoch's close while the caller's checks keep
    ///         it counting (R6.27): a wallet stakes, then checks.
    function stakeOn(bytes32 route, uint256 amount) external {
        if (amount == 0) revert ZeroAmount();
        (,, uint256 filled,,, bool left) = settlement.bondOf(msg.sender);
        if (left) revert Left();
        uint256 over = _book.stake(route, msg.sender, amount, filled + _vaults[msg.sender].unb, epoch());
        if (over != 0) settlement.topUp(msg.sender, over);
        _staked(msg.sender, route, int256(amount));
    }

    /// @notice Only Settlement: stakes `amount` UNB of `who`'s own, which Settlement has just taken in, on `route` (R6.8):
    ///         the withheld half of a claim, on the routes its lines came from (R6.9), or a builder's part of a released
    ///         bounty, on the bounty's route (R8.10). Ordinary stake, which a fraud proof forfeits with the bond. A record
    ///         a fraud proof left void on the route is cleared first, what it had earned there burned, so no claim stops
    ///         on it.
    function stakeFor(address who, bytes32 route, uint256 amount) external onlySettlement {
        _stakeAs(who, route, amount, epoch());
        _staked(who, route, int256(amount));
    }

    /// @dev Stakes UNB Settlement has just taken in for `who` on `route`, clearing a record a fraud proof left void.
    function _stakeAs(address who, bytes32 route, uint256 amount, uint64 now_) private {
        if (_book.isVoid(route, who)) _burnUsdc += _book.clearVoid(route, who, now_);
        _book.stake(route, who, amount, type(uint256).max, now_);
    }

    /// @notice Takes `amount` of the caller's stake off `route` at once: it stops counting now, the warm part first, and
    ///         cools for `claims.unbond` epochs, assigned and forfeitable by a proof about the route, before it is free
    ///         (R6.31). What it earned until now stays to collect.
    function unstakeFrom(bytes32 route, uint256 amount) external {
        if (amount == 0) revert ZeroAmount();
        // Stake taken off a route leaves its bounty part first, so stake staked later can't shelter under it.
        uint256 d = bountyOn[route][msg.sender];
        bountyOn[route][msg.sender] = d > amount ? d - amount : 0;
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
            uint256 d = bountyOn[from][who];
            amount = d < staked ? d : staked;
            if (amount == 0) return 0;
            bountyOn[from][who] = d - amount;
            _book.unstake(from, who, amount, now_, 0);
            _staked(who, from, -int256(amount));
            return amount;
        }
        _stakeAs(who, to, amount, now_);
        bountyOn[to][who] += amount;
        _staked(who, to, int256(amount));
        return amount;
    }

    /// @notice Frees the caller's stake taken off `route` that has finished cooling: it leaves the bond (R6.24), its own
    ///         UNB free in Settlement to withdraw (`unbond`) or stake again, delegated UNB unstaked in its vault.
    function release(bytes32 route) external {
        _book.release(route, msg.sender, epoch());
        _staked(msg.sender, route, 0);
    }

    function _unstake(bytes32 route, address who, uint256 amount) private {
        uint64 now_ = epoch();
        _book.unstake(route, who, amount, now_, now_ + settlement.unbondEpochs());
        _staked(who, route, -int256(amount));
    }

    function _staked(address who, bytes32 route, int256 delta) private {
        (uint256 staked,,) = _book.stakeOf(route, who, epoch());
        emit Staked(who, route, delta, staked, _book.assigned[who]);
    }

    // ─────────────────────────────────────────────────────────────── Settlement's calls

    /// @notice A claimed passed line on `route`, served by an entry of `contributor`'s and paid for by `payer`: its pool
    ///         part `p` goes to the route's pool when stake counts there (returning `p`, else zero, and then Settlement
    ///         pays the entry all of the contributor share, R6.25), and it checks the route for the contributor when
    ///         another identity paid. It is the payer's check only through `checkFor` (R6.29).
    function line(bytes32 route, uint256 p, address contributor, address payer)
        external
        onlySettlement
        returns (uint256 took)
    {
        // The leaker's entries on a route a leak proof took down are paid nothing, so the whole claim fails and the
        // payer is charged nothing (R6.36).
        if (takenDown[takedownKey(contributor, route)]) revert TakenDown();
        took = _book.line(route, p, contributor, payer, epoch());
        if (took != 0) emit Pooled(route, took);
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

    /// @notice What Settlement pays `who` for `key`, and USDC to burn. A route's key pays `who`'s earnings there and on
    ///         every route split before, burned while `who` is marked. A key that is an address (its top 96 bits zero)
    ///         pays `who`'s earnings as a delegator to that wallet.
    function collect(bytes32 key, address who) external onlySettlement returns (uint256 pay, uint256 burn) {
        if (uint256(key) >> 160 == 0) {
            address wallet = address(uint160(uint256(key)));
            Position storage P = _syncPosition(wallet, who);
            pay = P.owed;
            P.owed = 0;
        } else {
            _split(key, who);
            pay = due[who];
            due[who] = 0;
            if (marked(who)) {
                _burnUsdc += pay;
                pay = 0;
            }
        }
        burn = _burnUsdc + _book.burnUsdc;
        _burnUsdc = 0;
        _book.burnUsdc = 0;
        if (pay == 0 && burn == 0) revert ZeroAmount();
    }

    // ─────────────────────────────────────────────────────────────── splitting earnings (R6.30, R6.33)

    /// @notice Takes `wallet`'s earnings on `route` out of the pool and splits them: the delegators' part to its vault,
    ///         the rest due to the wallet; all of it burned while the wallet is marked. Anyone may, so a delegator can
    ///         have its part credited before it leaves.
    function split(bytes32 route, address wallet) external {
        _split(route, wallet);
    }

    function _split(bytes32 route, address wallet) private {
        uint256 e = _book.take(route, wallet, epoch());
        if (e == 0) return;
        if (marked(wallet)) {
            _burnUsdc += e;
            emit Split(wallet, route, e, 0, e);
            return;
        }
        Vault storage V = _vaults[wallet];
        uint256 toVault;
        if (V.shares != 0 && V.unb != 0) {
            // The delegators' part is the delegated UNB staked over the whole bond, cooling included (R6.30): the
            // wallet's own UNB counts as staked first, so what is staked beyond it is delegated.
            uint256 bond = _book.assigned[wallet];
            uint256 d = _delegatedOn(wallet, bond);
            if (d > V.unb) d = V.unb;
            if (d != 0) {
                toVault = e * (Bond.BPS - kappaOf(wallet)) / Bond.BPS * d / bond;
                V.acc += toVault * Bond.ACC_SCALE / V.shares;
            }
        }
        due[wallet] += e - toVault;
        emit Split(wallet, route, e, toVault, 0);
    }

    // ─────────────────────────────────────────────────────────────── delegation (R6.30)

    /// @notice Delegates `amount` UNB from the caller to `wallet`, a wallet with an identity that hasn't left, for shares
    ///         of its vault (R6.30). `agentId` is the identity, as a listing names it: `Listings.walletOf` must give
    ///         `wallet` (its owner in the ERC-8004 registry, or, on a chain with none, the wallet itself). No bond is
    ///         needed: the UNB counts in the wallet's bond once the wallet stakes it on a route. What the wallet's stake
    ///         earned before now is split first, at the vault as it stood: `routes`, in strictly ascending order, must
    ///         hold all of its stake that counts, so a delegation made just before a split takes no share of earnings
    ///         it didn't back.
    function delegate(address wallet, string calldata agentId, uint256 amount, bytes32[] calldata routes) external {
        if (amount == 0) revert ZeroAmount();
        (,,,,, bool left) = settlement.bondOf(wallet);
        if (left) revert Left();
        if (settlement.listings().walletOf(agentId) != wallet) revert NoIdentity();
        uint256 covered;
        bytes32 last;
        for (uint256 i; i < routes.length; ++i) {
            bytes32 r = routes[i];
            if (i != 0 && r <= last) revert NotSplit();
            last = r;
            _split(r, wallet);
            (uint256 on,,) = _book.stakeOf(r, wallet, epoch());
            covered += on;
        }
        if (covered < _live(wallet)) revert NotSplit();
        Vault storage V = _vaults[wallet];
        if (V.unb == 0 && V.shares != 0) _endVault(wallet, V);
        Position storage P = _syncPosition(wallet, msg.sender);
        uint256 sh = V.shares == 0 ? amount : amount * V.shares / V.unb;
        if (sh == 0) revert ZeroAmount();
        V.unb += uint128(amount);
        V.shares += uint128(sh);
        P.shares += uint128(sh);
        settlement.unb().safeTransferFrom(msg.sender, address(this), amount);
        emit Delegated(msg.sender, wallet, amount, sh);
    }

    /// @notice Takes `shares` of the caller's delegation to `wallet` out: their UNB leaves the wallet's bond now and may
    ///         be withdrawn `claims.unbond` epochs later (`withdrawExit`), unless a fraud proof against the wallet comes
    ///         first. When the wallet's stake then exceeds its bond, stake is taken off `routes`, in order, until it fits.
    function undelegate(address wallet, uint256 shares, bytes32[] calldata routes) external {
        Vault storage V = _vaults[wallet];
        Position storage P = _syncPosition(wallet, msg.sender);
        if (shares == 0 || shares > P.shares) revert NoShares();
        uint256 u = shares * V.unb / V.shares;
        V.shares -= uint128(shares);
        V.unb -= uint128(u);
        P.shares -= uint128(shares);
        uint64 now_ = epoch();
        uint64 at = now_ + settlement.unbondEpochs();
        // An earlier exit still waiting joins this one and waits with it; one that has finished is paid first.
        if (P.exit != 0) {
            if (_exitVoid(wallet, P)) P.exit = 0;
            else if (P.exitAt <= now_) _withdrawExit(wallet, msg.sender, P);
            else _exitsAt[wallet][P.exitAt] -= P.exit;
        }
        P.exit += uint128(u);
        P.exitAt = at;
        P.exitFraud = frauds[wallet];
        _exitsAt[wallet][at] += P.exit;
        // The wallet's stake that counts stays within the UNB it holds, own and delegated: cooling stake earns nothing.
        uint256 bond = settlement.filledOf(wallet) + V.unb;
        for (uint256 i; i < routes.length; ++i) {
            uint256 live = _live(wallet);
            if (live <= bond) break;
            (uint256 st,,) = _book.stakeOf(routes[i], wallet, now_);
            uint256 cut = live - bond < st ? live - bond : st;
            if (cut != 0) _unstake(routes[i], wallet, cut);
        }
        if (_live(wallet) > bond) revert RoutePool.OverBond();
        emit Undelegated(msg.sender, wallet, u, shares, at);
    }

    /// @dev The delegated part of `wallet`'s stake `bond`: its own UNB counts as staked first, so what is staked beyond it
    ///      is delegated (R6.30).
    function _delegatedOn(address wallet, uint256 bond) private view returns (uint256) {
        uint256 f = settlement.filledOf(wallet);
        return bond > f ? bond - f : 0;
    }

    /// @dev The wallet's stake that is on routes, neither cooling nor frozen.
    function _live(address w) private view returns (uint256) {
        return _book.assigned[w] - _book.cooling[w] - _book.frozenTotal[w];
    }

    /// @notice Withdraws the caller's UNB that has finished leaving `wallet`'s vault. UNB whose wait a fraud proof
    ///         against the wallet fell in was burned with the wallet's bond, and pays nothing.
    function withdrawExit(address wallet) external returns (uint256 amount) {
        Position storage P = _positions[wallet][msg.sender];
        if (P.exit == 0 || P.exitAt > epoch()) revert NotYet();
        return _withdrawExit(wallet, msg.sender, P);
    }

    function _withdrawExit(address wallet, address d, Position storage P) private returns (uint256 amount) {
        amount = P.exit;
        P.exit = 0;
        if (_exitVoid(wallet, P)) return 0;
        _exitsAt[wallet][P.exitAt] -= amount;
        settlement.unb().safeTransfer(d, amount);
        emit ExitWithdrawn(d, wallet, amount);
    }

    /// @dev Whether a fraud proof against `wallet` came while `P`'s exit was waiting, and so burned it.
    function _exitVoid(address wallet, Position storage P) private view returns (bool) {
        uint32 n = P.exitFraud;
        return frauds[wallet] > n && fraudEpoch[wallet][n + 1] < P.exitAt;
    }

    /// @notice Sets the caller's commission on its delegators' part, in bps; it takes effect `claims.unbond` epochs from
    ///         now, so a delegator can leave before a rise applies (R6.30).
    function setCommission(uint256 bps) external {
        if (bps > Bond.BPS) revert BadCommission();
        Vault storage V = _vaults[msg.sender];
        V.kappa = uint16(kappaOf(msg.sender));
        V.nextKappa = uint16(bps);
        V.kappaAt = epoch() + settlement.unbondEpochs();
        emit CommissionSet(msg.sender, bps, V.kappaAt);
    }

    /// @notice The commission in force for `wallet`'s delegators, in bps.
    function kappaOf(address wallet) public view returns (uint256) {
        Vault storage V = _vaults[wallet];
        return V.kappaAt != 0 && epoch() >= V.kappaAt ? V.nextKappa : V.kappa;
    }

    function _syncPosition(address wallet, address d) private returns (Position storage P) {
        Vault storage V = _vaults[wallet];
        P = _positions[wallet][d];
        uint256 owed = P.owed;
        if (P.gen != V.gen) {
            if (P.shares != 0) owed += Bond.accPay(P.shares, _accEnd[wallet][P.gen] - P.debt);
            P.shares = 0;
            P.gen = V.gen;
        } else if (P.shares != 0) {
            owed += Bond.accPay(P.shares, V.acc - P.debt);
        }
        P.owed = uint128(owed);
        P.debt = V.acc;
    }

    /// @dev A vault whose UNB is all gone starts a new generation: its shares are worth nothing.
    function _endVault(address wallet, Vault storage V) private {
        _accEnd[wallet][V.gen] = V.acc;
        V.gen += 1;
        V.shares = 0;
        V.unb = 0;
    }

    // ─────────────────────────────────────────────────────────────── fraud (R6.16, R6.31 to R6.34)

    /// @notice The court found `w` signed conflicting listings of `entry` on `route` (R6.15 (a)), the fraud's epoch being
    ///         `fraudAt`. Forfeits `w`'s whole bond, the UNB delegated to it and on its way out, its claims still
    ///         vesting and its pool earnings; the reporter's share of its own bond goes to the court. Opens a proof on the
    ///         route that freezes its backers until `until`, capped at BACKING_CAP times `w`'s own forfeited bond, which
    ///         it returns with the proof's number.
    function convict(address w, bytes32 route, bytes32 entry, uint64 fraudAt, uint64 until)
        external
        onlyCourt
        returns (uint32 k, uint256 own)
    {
        uint64 now_ = epoch();
        uint256 delegatedBurned;
        (own, delegatedBurned) = _forfeit(w, now_);
        k = _book.openProof(route, entry, fraudAt, until, own * BACKING_CAP, now_);
        _mark(w, now_);
        _settleForfeit(w, own, delegatedBurned);
        emit Convicted(w, route, k, entry, own, delegatedBurned);
    }

    /// @notice The court found that the body credited to `w` as entry `entry` (content entry `content`) on `route`
    ///         leaks a credential (R6.15 (b)). Forfeits `w`'s bond as `convict` does (R6.16), but opens no proof on the
    ///         route, so no backer's stake is taken, and marks nobody (R6.33, R6.36). `w`'s entries on `route` are taken
    ///         down: no later line on them is paid.
    function forfeitLeak(address w, bytes32 route, bytes32 entry) external onlyCourt returns (uint256 own) {
        uint256 delegatedBurned;
        (own, delegatedBurned) = _forfeit(w, epoch());
        takenDown[takedownKey(w, route)] = true;
        _settleForfeit(w, own, delegatedBurned);
        emit Convicted(w, route, 0, entry, own, delegatedBurned);
    }

    /// @dev What every fraud proof forfeits of `w` (R6.16): it is recorded on `w`, its route stakes are void, and the UNB
    ///      delegated to it, staked or not, in its vault and on its way out, is counted to burn. Returns its own bond, its
    ///      own part of its stake on every route, cooling and frozen included, and that UNB. Its own UNB already cooled
    ///      out of the bond is no part of it.
    function _forfeit(address w, uint64 now_) private returns (uint256 own, uint256 delegatedBurned) {
        uint32 n = frauds[w] + 1;
        frauds[w] = n;
        fraudEpoch[w][n] = now_;
        uint256 bond = _book.assigned[w];
        own = bond - _delegatedOn(w, bond);
        _book.forfeitWallet(w);
        Vault storage V = _vaults[w];
        delegatedBurned = V.unb;
        uint64 last = now_ + settlement.unbondEpochs();
        for (uint64 t = now_ + 1; t <= last; ++t) {
            uint256 x = _exitsAt[w][t];
            if (x != 0) {
                delegatedBurned += x;
                delete _exitsAt[w][t];
            }
        }
        _endVault(w, V);
    }

    /// @dev Has Settlement forfeit `w`'s own bond `own`, its claims still vesting and its pool earnings, the reporter's
    ///      share going to the court, and burns the delegated UNB.
    function _settleForfeit(address w, uint256 own, uint256 delegatedBurned) private {
        uint256 usdc = due[w] + _burnUsdc + _book.burnUsdc;
        due[w] = 0;
        _burnUsdc = 0;
        _book.burnUsdc = 0;
        settlement.forfeit(w, own, address(court), usdc);
        _burnUnb(delegatedBurned);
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
    ///         cap is burned out of its bond, own and delegated pro rata, its held earnings are burned, and it is marked;
    ///         the rest, or all of it when the backers are spared, is free bond again, and spared earnings are its own to
    ///         collect on the route again. Anyone may.
    function unfreeze(bytes32 route, uint32 k, address wallet) external {
        uint256 frozen = _book.frozen[route][k][wallet].stake;
        uint256 bond = _book.assigned[wallet];
        uint256 del0 = _delegatedOn(wallet, bond);
        (uint256 burn, uint64 until) = _book.unfreeze(route, k, wallet, epoch());
        // The bounty part of what was frozen is spared (R8.30): verifying a builder by use is not backing it. It goes back
        // on the route as bounty stake, so the bounty can still take it back when the route has failed (R8.5).
        uint256 d = bountyOn[route][wallet];
        if (d > frozen) d = frozen;
        burn -= burn * d / frozen;
        if (d != 0) _book.stake(route, wallet, d, type(uint256).max, epoch());
        uint256 del;
        uint64 markedUntil;
        if (burn != 0) {
            // Shared between the wallet's own UNB and its delegators' pro rata to their parts of the bond (R6.30).
            Vault storage V = _vaults[wallet];
            del = bond == 0 ? 0 : burn * del0 / bond;
            if (del > V.unb) del = V.unb;
            V.unb -= uint128(del);
            if (V.unb == 0 && V.shares != 0) _endVault(wallet, V);
            settlement.forfeit(wallet, burn - del, address(0), 0);
            _burnUnb(del);
            markedUntil = _mark(wallet, until);
        }
        emit Unfrozen(wallet, route, k, frozen, burn, del, markedUntil);
    }

    /// @notice Takes a convicted wallet's void record out of `route`'s books, anyone may; what it had earned there is
    ///         burned.
    function clearVoid(bytes32 route, address wallet) external {
        _burnUsdc += _book.clearVoid(route, wallet, epoch());
    }

    function _mark(address w, uint64 at) private returns (uint64 until) {
        Mark storage m = _marks[w];
        until = at + MARK_EPOCHS;
        if (until > m.until) m.until = until;
        m.count += 1;
    }

    function _burnUnb(uint256 amount) private {
        if (amount == 0) return;
        IERC20 unb = settlement.unb();
        try IBurnableUnb(address(unb)).burn(amount) {}
        catch {
            unb.safeTransfer(0x000000000000000000000000000000000000dEaD, amount);
        }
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

    /// @notice UNB delegated to `wallet`, staked or not: it counts in the bond once staked (R6.30).
    function delegated(address wallet) external view returns (uint256) {
        return _vaults[wallet].unb;
    }

    /// @notice `wallet`'s vault: UNB delegated, shares, the commission in force and the next, and when that applies.
    function vaultOf(address wallet)
        external
        view
        returns (uint256 unb, uint256 shares, uint256 kappa, uint256 nextKappa, uint64 kappaAt)
    {
        Vault storage V = _vaults[wallet];
        return (V.unb, V.shares, kappaOf(wallet), V.nextKappa, V.kappaAt);
    }

    /// @notice `delegator`'s position with `wallet`: its shares now, their UNB, USDC to collect, and UNB leaving and
    ///         when it may be withdrawn (zero once a fraud proof burned it).
    function positionOf(address wallet, address delegator)
        external
        view
        returns (uint256 shares, uint256 unb, uint256 earned, uint256 exit, uint64 exitAt)
    {
        Vault storage V = _vaults[wallet];
        Position storage P = _positions[wallet][delegator];
        earned = P.owed;
        if (P.gen == V.gen) {
            shares = P.shares;
            unb = V.shares == 0 ? 0 : shares * V.unb / V.shares;
            earned += Bond.accPay(shares, V.acc - P.debt);
        } else if (P.shares != 0) {
            earned += Bond.accPay(P.shares, _accEnd[wallet][P.gen] - P.debt);
        }
        exit = _exitVoid(wallet, P) ? 0 : P.exit;
        exitAt = P.exitAt;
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

    /// @notice `wallet`'s stake on `route`, warm or not; whether any of it counts now; and what taking would pay it.
    function stakeOf(bytes32 route, address wallet)
        external
        view
        returns (uint256 staked, bool counted, uint256 earned)
    {
        return _book.stakeOf(route, wallet, epoch());
    }

    /// @notice `wallet`'s checks on `route`: the epoch its stake there lapses at (zero: never checked), the epoch of its
    ///         last check, and stake taken off and cooling until `coolUntil`.
    function checkOf(bytes32 route, address wallet)
        external
        view
        returns (uint64 lapse, uint64 lastCheck, uint256 cool, uint64 coolUntil)
    {
        RoutePool.Stake storage s = _book.stakes[route][wallet];
        lapse = s.lapse;
        lastCheck = lapse == 0 ? 0 : lapse - CHECK_EVERY;
        return (lapse, lastCheck, s.cool, s.coolUntil);
    }

    /// @notice `wallet`'s checks on `route` through `entry` (R6.31), as `epoch + route_pool.check_every`, zero for none:
    ///         the first and last of the run of checks its last one ends, and of the run before.
    function seenOf(bytes32 route, address wallet, bytes32 entry)
        external
        view
        returns (uint64 first, uint64 last, uint64 prevFirst, uint64 prevLast)
    {
        RoutePool.Seen storage c = _book.checks[route][wallet][entry];
        return (c.first, c.last, c.prevFirst, c.prevLast);
    }

    /// @notice A route's pool: its counted stake, stake still warming, the running sum per unit of stake (scaled by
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
