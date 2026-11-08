// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IERC20Metadata} from "@openzeppelin/contracts/token/ERC20/extensions/IERC20Metadata.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {EIP712} from "@openzeppelin/contracts/utils/cryptography/EIP712.sol";
import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";
import {MerkleProof} from "@openzeppelin/contracts/utils/cryptography/MerkleProof.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import {Bond} from "./Bond.sol";
import {RouteStakes} from "./RouteStakes.sol";
import {IUnbPool} from "./IUnbPool.sol";
import {Domains} from "./Domains.sol";
import {Listings, IIdentityRegistry} from "./Listings.sol";
import {FailureCap} from "./FailureCap.sol";

/// @dev The EIP-3009 pull USDC has on Arc (FiatTokenV2_2), in its `bytes` form: an account with code (a smart
///      wallet) answers by ERC-1271, any other by ECDSA.
interface IERC3009 {
    function receiveWithAuthorization(address from, address to, uint256 value, uint256 validAfter, uint256 validBefore, bytes32 nonce, bytes calldata signature) external;
}

/// @dev A token that can burn its holder's own balance. UNB is burned this way when it can be; one without `burn` is
///      sent to the burn address instead.
interface IBurnable {
    function burn(uint256 amount) external;
}

/// @dev What Settlement asks of the bounties it names: that they name it back, that they hear each claimed line that
///      names a bounty stake (`Bounties.named`, R8.26), and that they take UNB bought for a route's bounty
///      (`Bounties.fund`, docs/STAKE-ROUTES.md rule 6).
interface INamesSettlement {
    function settlement() external view returns (address);
    function named(address payer, uint64 epoch, bytes32 entryId, uint256 amount, bool passed, uint256 bounty) external;
    function fund(bytes32 route, uint256 amount) external;
}

/// @title Unbrowse Settlement, the lean design (spec §27; docs/STAKE-ROUTES.md)
/// @notice Deposits, agent keys, listings, holdings and direct claims. There are no epochs to post: each payee claims a
///         passed receipt line with its Merkle proof and the agent's voucher signature, and is paid from the payer's
///         deposit at once, in full, in USDC.
/// @dev There is no bond, no withholding, no vesting and no fraud proof (Lewis, 8 November 2026). Listing needs nothing
///      staked. A wallet's UNB held here (`unbOf`) is its stake on routes in `stakes`, stake still cooling included, and
///      UNB that has cooled off a route and not yet been withdrawn. It comes in only as stake: top-ups a wallet stakes on
///      routes it names (`RouteStakes.stakeOn`, R6.23) and bounty stake (R8.10, R8.27). There is no delegation (spec
///      §89). Each route's pool, the whole contributor share of every claimed line on it, is paid to the stake counted
///      there, pro rata (docs/STAKE-ROUTES.md rule 1; R6.26, R6.27, `RoutePool`); what it is paid while none counts
///      buys UNB for the route's bounty (rule 6, `fundBounty`). No lister is paid for its entry's lines: it earns on its
///      routes as their stakers do. Stake taken off a route stops earning at once and cools for `unbondEpochs` (one),
///      then its UNB is free here to withdraw (`withdrawUnb`) or stake again (R6.24). The epoch is only a clock.
///
///      Nothing here has an owner or an admin (R10.3, R1.10): every address is fixed at construction and no function
///      is callable only by one party. The two currencies meet only in the pool named at construction (R9.27): the burn
///      buffer buys UNB there to burn (R4.6), and a route's held income buys UNB there for its bounty. A claim never
///      swaps: the burn share joins the burn buffer, which anyone may have `burnBatch` swap once an epoch, a capped
///      share of the pool's USDC at a time; a batch that can't swap reverts, so nothing moves and the buffer waits. USDC
///      is never sent to the burn address.
///
///      A domain's site share accrues to its escrow here until `domains` names the wallet it is paid to, proven by
///      DNSSEC (R4.14) or bound by HTTP witnesses (R4.15). `domains` keeps the proofs and releases the escrow through
///      `payEscrow`, the one way it leaves; it was deployed just before this contract, for room under EIP-170.
contract LeanSettlement is EIP712, ReentrancyGuard {
    using SafeERC20 for IERC20;

    // ─────────────────────────────────────────────────────────────── types

    /// @notice A running voucher, signed by the agent key (R3.13). `cumulative` only grows within an epoch and
    ///         `receiptsRoot` covers every receipt line so far, so the latest voucher proves every line before it.
    ///         `cumulative` totals every line's amount, failed lines included, since a failed line past the free-failure
    ///         cap is charged like a passed one (R4.22). `lines` counts every line so far and `passedLines` the passed
    ///         ones: the counts the cap is judged by (R4.21).
    struct Voucher {
        address payer;
        address agent;
        uint64 epoch;
        uint256 cumulative;
        uint64 lines;
        uint64 passedLines;
        bytes32 receiptsRoot;
    }

    /// @notice One receipt line. `holders` are the nodes that served the use (R3.14 `server`, §27.8 servedBy).
    ///         `bounty` is zero, or names one bounty stake and one report on it (`Bounties.naming`: the stake's id in the
    ///         high 128 bits, the report's in the low) when the payer's call is its named call (R3.14, R8.26). The leaf
    ///         covers it, so the voucher's signature does: whoever claims the line can't add, change or strip it.
    struct Line {
        uint256 index;
        bytes32 entryId;
        uint256 amount;
        bool passed;
        address[] holders;
        uint256 bounty;
    }

    struct Account {
        uint256 balance; // includes pending: claims can still draw on it until it leaves
        uint256 pending;
        uint64 availableAt;
    }

    struct AgentKey {
        uint256 capPerEpoch; // zero means never authorised
        uint64 expiry; // unix seconds; zero means it does not expire
        bool revoked;
        // First voucher epoch the contract refuses, stored as revocation epoch + 1, so zero
        // stays "never revoked". Vouchers for earlier epochs remain claimable (PRD US-004).
        uint64 revokedAt;
        // Whether the key has signed a voucher of the payer's that was claimed: its own act for the payer, which a grant
        // alone, the payer's word, is not. Only such a key is the payer's party (`linked`, audit 2026-11-04 finding 7).
        bool used;
    }

    /// @notice The most generous terms a key held while vouchers for one epoch could be signed: a
    ///         re-authorisation never judges them by lower terms set later.
    struct Terms {
        uint256 capPerEpoch; // zero means nothing kept for that epoch
        uint64 expiry;
    }

    /// @notice A listed entry, live while `live` holds. `route` is the route it serves, whose pool its lines feed (rule
    ///         1); zero means the entry's own id. Every entry names a site (`domainHash`): there are no skills (Lewis, 8
    ///         November 2026).
    struct Entry {
        address contributor;
        bool live;
        bool used; // a claim has paid a use of it: its credit's window is open (`Listings.creditPaid`)
        bytes32 domainHash;
        bytes32 route;
    }

    /// @notice Why a swap through the pool wasn't made.
    enum NoSwap {
        NoPool, // no pool is named
        NoLiquidity, // the pool has nothing to sell, or the amount buys nothing
        PriceImpact, // the swap would move the pool more than MAX_IMPACT_BPS
        PoolFailed // the pool took other than the amount, or paid under its quote
    }

    // ─────────────────────────────────────────────────────────────── constants

    bytes32 public constant VOUCHER_TYPEHASH = keccak256(
        "Voucher(address payer,address agent,uint64 epoch,uint256 cumulative,uint64 lines,uint64 passedLines,bytes32 receiptsRoot)"
    );

    /// @notice A payer's withdrawal waits this many epochs, so it cannot leave ahead of what
    ///         its agents signed (§27.1 step 5).
    uint64 public constant WITHDRAW_DELAY = 2;

    /// @notice The most servers one line's split walks (R4.3, R4.4). A line's `holders` are the payer's to write and
    ///         the contract does not bound them, yet the split deduplicates the array and then credits each distinct
    ///         server, so its cost grows with the square of its length. Work a claim does must be bounded by what its
    ///         submitter chose (one line), never by an array the payer wrote. Past this many only the first
    ///         `MAX_SERVERS` entries are considered, and the serving share they don't take burns, as it does when a line
    ///         names nobody.
    uint256 public constant MAX_SERVERS = 16;
    /// @notice A voucher for epoch e can be claimed through epoch e + CLAIM_WINDOW. Kept below
    ///         WITHDRAW_DELAY so every voucher's window closes before a withdrawal requested in
    ///         its epoch can complete: claims never race the payer's exit.
    uint64 public constant CLAIM_WINDOW = 1;

    // The detail-fee split (spec §47.2, 27 Oct 2026): 55 contributor / 30 website escrow / 5 platform / 5 the
    // holders that served / 5 bought-and-burned (the remainder). The contributor share is all its route's pool's
    // (docs/STAKE-ROUTES.md rule 1). The fee is USDC (§41), so the burn share waits in the burn buffer until
    // `burnBatch` buys UNB with it through the pool and burns that (R4.6).
    uint256 private constant CONTRIB_PCT = 55;
    uint256 private constant SITE_PCT = 30;
    uint256 private constant PLATFORM_PCT = 5;
    uint256 private constant HOLDERS_PCT = 5;
    /// @notice Where burned value goes when it can't be destroyed: out of circulation, no key.
    address private constant BURN = 0x000000000000000000000000000000000000dEaD;
    /// @notice The most a swap's own size may cost it against the pool's price, in basis points. The guard reads no
    ///         price feed (R10.17): it compares the swap's quote with a sliver of it quoted on the same reserves, so it
    ///         bounds how far the swap moves the pool. With the 4% fee charged on each leg of a sandwich, a trade that
    ///         moves the price by about twice this can't be sandwiched at a profit, wherever the price was pushed first.
    uint256 private constant MAX_IMPACT_BPS = 100;
    /// @notice The sliver is the swap divided by this.
    uint256 private constant IMPACT_PROBE = 100;
    /// @notice The most of the pool's USDC reserve one swap takes, in basis points (R4.6, `fees.burn_batch_max_share`,
    ///         0.5%): a burn batch, and a route's held income bought for its bounty. What the cap leaves waits.
    uint256 private constant BURN_BATCH_BPS = 50;
    /// @notice The margin m over the gas a `burnBatch` caller is repaid (R4.6, `fees.batch_margin`, 10%): W = g·(1 + m).
    ///         It is the one repayment of gas left; there is no relayer (spec §79).
    uint256 private constant BATCH_MARGIN_BPS = 1000;
    /// @notice The gas a `burnBatch` is repaid for, whatever it used: a little over what one takes through the
    ///         stand-in pool, the transaction's own 21,000 included. Fixed, so a caller can't raise it by spending more;
    ///         priced at the base fee, which a caller can't set either (R1.7).
    uint256 private constant BATCH_GAS = 250_000;

    /// @notice The gas a claimed line that names a bounty stake gives the bounties to judge it and release the stake
    ///         (`Bounties.named`): about twice what a release takes on cold storage. A claim sent with too little left
    ///         to give it all of this reverts whole, so whoever submits a named line can't starve the release and still
    ///         have the line paid.
    uint256 private constant BOUNTY_GAS = 1_000_000;

    // ─────────────────────────────────────────────────────────────── state

    /// @notice The fee currency: USDC (spec §41). Deposits, claims and the split settle in it.
    IERC20 public immutable usdc;
    /// @notice The stake currency: UNB (spec §41).
    IERC20 public immutable unb;
    uint64 public immutable epochLength;
    /// @notice Stake taken off a route cools this many epochs before it is free (`claims.unbond`, R6.24): one, set by
    ///         Lewis on 8 November 2026. It stops earning the moment it is taken off.
    uint64 public immutable unbondEpochs;
    /// @notice The platform share's recipient (spec §47.2). It has no other role: no function is its alone (R1.10).
    address public immutable platform;
    /// @notice Platform share not yet paid out: a transfer to `platform` that fails (e.g. a USDC blacklist) is kept
    ///         here instead of reverting the claim, and `payPlatform` sends it later.
    uint256 public platformOwed;
    /// @notice The UNB/USDC pool every swap goes through (R9.27), fixed at construction like every other address here
    ///         (R10.3); zero means none, and then nothing is swapped. Its pair is this contract's own USDC and UNB.
    IUnbPool public immutable pool;
    /// @notice The DNSSEC verifier domain proofs are checked by (R4.14): ENS's DNSSEC oracle, made by `domains`'s
    ///         constructor, with its algorithms and digests fixed and no owner left to change them. Listings reads it to
    ///         put a site's name in its one form.
    address public immutable dnssec;
    /// @notice Where domains are proven, by DNSSEC or by HTTP witnesses, and their escrow released (R4.14, R4.15), and
    ///         their site policy kept (R4.17). Deployed just before this contract, naming it; the only caller of
    ///         `payEscrow`.
    Domains public immutable domains;
    /// @notice Where listings shown at first claim are checked and credited (R2.14 to R2.18). Made by this contract's
    ///         constructor; the only caller of `creditEntry`.
    Listings public immutable listings;
    /// @notice Where stake on routes and each route's pool are kept (R6.24 to R6.27). Deployed just before this contract,
    ///         naming the address this contract was going to have, and checked here: wallets stake there, and only this
    ///         contract feeds its pools.
    RouteStakes public immutable stakes;
    /// @notice The free-failure cap claims are judged by (R4.20 to R4.25): made by this contract's constructor, which
    ///         alone writes to it, in claims.
    FailureCap public immutable failures;
    /// @notice The bounties (`Bounties`, spec §80, §84), deployed just before this contract and naming it; zero for
    ///         none. Their powers here are `bounty`, staking UNB they pay in on a route in a wallet's name (R8.10,
    ///         R8.27); each claimed line whose `bounty` field is set is told to them (`named`); and they take the UNB a
    ///         route's held income buys (`fund`, rule 6).
    address public immutable bounties;
    /// @notice Burn shares in USDC waiting to be swapped for UNB and burned (R4.6): each claim adds its share, and
    ///         `burnBatch` spends it, once an epoch. It is part of the USDC this contract owes.
    uint256 public burnBuffer;
    /// @notice The first epoch `burnBatch` may swap in: the last batch's epoch plus one, so zero means none yet.
    uint256 public nextBurnEpoch;
    /// @dev The gas a transaction pays counts in the native unit, 18 decimals (on Arc the gas is USDC); this divides it
    ///      into the USDC token's own units.
    uint256 private immutable _gasPerUsdcUnit;

    mapping(address => Account) private _accounts;
    mapping(address => mapping(address => AgentKey)) private _agents;
    /// @dev payer => agent => voucher epoch => the terms kept for it when the key was re-authorised.
    mapping(address => mapping(address => mapping(uint64 => Terms))) private _kept;
    /// @dev payer => agent => epoch => total claimed under that epoch's vouchers.
    mapping(address => mapping(address => mapping(uint64 => uint256))) private _claimed;
    /// @dev keccak256(payer, agent, epoch, leaf) => spent. Keyed by voucher stream because two
    ///      payers can produce byte-identical lines.
    mapping(bytes32 => bool) public spentLine;

    /// @notice Each wallet's UNB held here: its stake on routes (`RouteStakes`), cooling included, and UNB that has cooled
    ///         off a route and is free to withdraw (`withdrawUnb`) or stake again.
    mapping(address => uint256) public unbOf;

    /// @notice USDC each earner's claims and pool earnings have paid it, in full, withdrawable now (`withdrawEarned`).
    mapping(address => uint256) public earnedOf;

    mapping(bytes32 => Entry) private _entries;
    /// @notice Each node's detail fee in USDC: one price for every entry it contributes.
    mapping(address => uint256) public feeOf;

    mapping(bytes32 => uint256) public escrow;

    /// @dev listing root => the block it was first posted in (zero: never posted).
    mapping(bytes32 => uint64) private _rootBlock;

    // ─────────────────────────────────────────────────────────────── events

    event Deposited(address indexed payer, uint256 amount);
    event WithdrawRequested(address indexed payer, uint256 amount, uint64 availableAt);
    event Withdrawn(address indexed payer, uint256 amount);
    event AgentAuthorized(address indexed payer, address indexed agent, uint256 capPerEpoch, uint64 expiry);
    event AgentRevoked(address indexed payer, address indexed agent);
    /// @notice `amount` UNB of the wallet's own came in to be staked on a route; it now holds `held` here.
    event UnbIn(address indexed wallet, uint256 amount, uint256 held);
    /// @notice A claim call put `usdc` of burn share into the burn buffer, which now holds `buffer`.
    event BurnBuffered(uint256 usdc, uint256 buffer);
    /// @notice The batch of `epoch` bought `unbBurned` UNB with `usdcIn` of the buffer and destroyed it, and repaid
    ///         `caller` `reimbursed` from the buffer for its gas; `left` waits for a later epoch.
    event BurnBatched(
        uint256 indexed epoch, address indexed caller, uint256 usdcIn, uint256 unbBurned, uint256 reimbursed, uint256 left
    );
    /// @notice `usdcIn` of what `route`'s pool held while no stake counted bought `unbOut` UNB for its bounty (rule 6).
    event BountyFunded(bytes32 indexed route, uint256 usdcIn, uint256 unbOut);
    /// @notice `amount` of the wallet's own UNB, cooled off its routes, was withdrawn (R6.24).
    event UnbWithdrawn(address indexed wallet, uint256 amount);
    event FeeSet(address indexed contributor, uint256 fee);
    event EntryDelisted(bytes32 indexed entryId, address indexed contributor, uint64 releaseAt);
    /// @notice `entryId` came back into the live set (`relistEntry`): the event that undoes an `EntryDelisted`.
    event EntryRelisted(bytes32 indexed entryId, address indexed contributor);
    /// @notice A receipt line was claimed: `passed` says whether the use passed or is a failed line past the payer's
    ///         free-failure cap, which pays as a passed one but is no pass of the entry (R4.22, R5.2).
    event Claimed(
        address indexed payer, address indexed agent, bytes32 indexed entryId, uint256 amount, uint256 index, bool passed
    );
    event RootPosted(bytes32 indexed root, address indexed poster, uint64 blockNumber);
    /// @notice `wallet` collected `amount` of its earnings from `route`'s pool, paid in full (R6.26).
    event PoolCollected(address indexed wallet, bytes32 indexed route, uint256 amount);
    /// @notice `who` withdrew `amount`, all it had earned.
    event EarnedWithdrawn(address indexed who, uint256 amount);

    // ─────────────────────────────────────────────────────────────── errors

    error ZeroAmount();
    error InsufficientSpendable();
    error NothingPending();
    error NothingEarned();
    error TooEarly();
    error BadCap();
    error NotAuthorized();
    error BadParam();
    error AboveFree();
    error EntryNotLive();
    error UnknownEntry();
    error NotContributor();
    error ZeroAddress();
    error BadSignature();
    error AgentRevokedKey();
    error AgentExpired();
    error OutsideClaimWindow();
    error BadProof();
    /// @notice A failed line within its payer's free-failure cap (R4.20): `failures` reverts it, so it is free.
    error LineFailed();
    error LineSpent();
    error OverCumulative();
    error OverCap();
    error InsufficientDeposit();
    error LengthMismatch();
    error ZeroRoot();
    error WrongStakes();
    error WrongPool();
    error Refused(NoSwap why);
    error LowGas();

    /// @param pool_ The UNB/USDC pool every swap goes through, for good; zero for none (then nothing is swapped).
    /// @param stakes_ The route stakes' books, deployed just before with this contract's address and epoch length; any
    ///        other is refused (`WrongStakes`).
    /// @param domains_ The domain proofs, deployed just before with this contract's address and epoch length; any other
    ///        is refused (`WrongStakes`).
    /// @param bounties_ the bounties, deployed just before naming this contract, or zero for none; ones naming
    ///        another are refused (`WrongStakes`).
    constructor(
        IERC20 usdc_,
        IERC20 unb_,
        uint64 epochLength_,
        uint64 unbondEpochs_,
        address platform_,
        IUnbPool pool_,
        IIdentityRegistry identity_,
        RouteStakes stakes_,
        Domains domains_,
        address bounties_
    ) EIP712("Unbrowse Settlement", "1") {
        if (address(usdc_) == address(0) || address(unb_) == address(0) || platform_ == address(0)) revert ZeroAddress();
        if (epochLength_ == 0) revert ZeroAmount();
        uint8 usdcDecimals = IERC20Metadata(address(usdc_)).decimals();
        if (usdcDecimals > 18) revert BadParam();
        // Gas counts in 18 decimals (on Arc it is USDC); `burnBatch` repays it in the token's own units.
        _gasPerUsdcUnit = 10 ** (18 - usdcDecimals);
        if (unbondEpochs_ == 0) revert BadParam();
        usdc = usdc_;
        unb = unb_;
        epochLength = epochLength_;
        unbondEpochs = unbondEpochs_;
        platform = platform_;
        if (address(pool_) != address(0) && (pool_.usdc() != address(usdc_) || pool_.unb() != address(unb_))) {
            revert WrongPool();
        }
        pool = pool_;
        if (address(domains_.settlement()) != address(this) || domains_.epochLength() != epochLength_) revert WrongStakes();
        domains = domains_;
        dnssec = domains_.dnssec();
        listings = new Listings(this, identity_);
        if (address(stakes_.settlement()) != address(this) || stakes_.epochLength() != epochLength_) revert WrongStakes();
        stakes = stakes_;
        failures = new FailureCap(address(this));
        if (bounties_ != address(0) && INamesSettlement(bounties_).settlement() != address(this)) revert WrongStakes();
        bounties = bounties_;
    }

    // ─────────────────────────────────────────────────────────────── the pool (R9.27)

    /// @dev Buys UNB with at most `usdcMax` of this contract's USDC and at most BURN_BATCH_BPS of the pool's USDC, and
    ///      returns what was sold and bought. A swap that can't be made reverts with `Refused(why)`, so nothing moves.
    ///      The quote is the swap's minimum out.
    function _buy(uint256 usdcMax) private returns (uint256 usdcIn, uint256 unbOut) {
        IUnbPool p = pool;
        if (address(p) == address(0)) revert Refused(NoSwap.NoPool);
        usdcIn = usdcMax;
        // At most BURN_BATCH_BPS of the pool's USDC (R4.6), well inside MAX_IMPACT_BPS on a constant-product pool.
        uint256 most = p.reserveUsdc() * BURN_BATCH_BPS / Bond.BPS;
        if (most < usdcIn) usdcIn = most;
        unbOut = usdcIn == 0 ? 0 : p.quoteUnbOut(usdcIn);
        if (unbOut == 0) revert Refused(NoSwap.NoLiquidity);
        // The sliver is at least one unit, so a swap of a few units of a USDC with few decimals is probed too, and the
        // two quotes are compared at their own sizes: rounding the sliver down never makes the probe more lenient.
        uint256 sliver = usdcIn / IMPACT_PROBE;
        if (sliver == 0) sliver = 1;
        if (unbOut * sliver * Bond.BPS < p.quoteUnbOut(sliver) * usdcIn * (Bond.BPS - MAX_IMPACT_BPS)) {
            revert Refused(NoSwap.PriceImpact);
        }
        uint256 usdcBefore = _balance(usdc);
        uint256 unbBefore = _balance(unb);
        usdc.forceApprove(address(p), usdcIn);
        p.swapUsdcForUnb(usdcIn, unbOut, address(this));
        usdc.forceApprove(address(p), 0);
        uint256 got = _balance(unb) - unbBefore;
        if (_balance(usdc) + usdcIn != usdcBefore || got < unbOut) revert Refused(NoSwap.PoolFailed);
        unbOut = got;
    }

    /// @dev This contract's balance of `t`.
    function _balance(IERC20 t) private view returns (uint256) {
        return t.balanceOf(address(this));
    }

    /// @notice The current epoch. A clock only: nothing is posted per epoch.
    function epoch() public view returns (uint64) {
        return uint64(block.timestamp / epochLength);
    }

    // ─────────────────────────────────────────────────────────────── deposits

    function deposit(uint256 amount) external nonReentrant {
        if (amount == 0) revert ZeroAmount();
        _accounts[msg.sender].balance += amount;
        usdc.safeTransferFrom(msg.sender, address(this), amount);
        emit Deposited(msg.sender, amount);
    }

    /// @notice Deposits `amount` for `to`, drawn from `from` under an EIP-3009 authorisation `from` signed with this
    ///         contract as payee (`receiveWithAuthorization`, which Arc's USDC has): no approval first, and anyone may
    ///         submit it. The authorisation's nonce is `keccak256(abi.encode(to, salt))`, so the account credited is
    ///         part of what `from` signed and no submitter can credit another; USDC refuses a nonce used twice.
    function depositWithAuthorization(address from, address to, uint256 amount, uint256 validBefore, bytes32 salt, bytes calldata sig) external {
        if (amount == 0) revert ZeroAmount();
        IERC3009(address(usdc)).receiveWithAuthorization(from, address(this), amount, 0, validBefore, keccak256(abi.encode(to, salt)), sig);
        _accounts[to].balance += amount;
        emit Deposited(to, amount);
    }

    /// @notice Asks to withdraw. Adds to any pending amount and restarts the delay, so every
    ///         pending unit waits the full two epochs after its last request.
    function requestWithdraw(uint256 amount) external {
        if (amount == 0) revert ZeroAmount();
        Account storage a = _accounts[msg.sender];
        if (amount > a.balance - a.pending) revert InsufficientSpendable();
        a.pending += amount;
        a.availableAt = epoch() + WITHDRAW_DELAY;
        emit WithdrawRequested(msg.sender, amount, a.availableAt);
    }

    /// @notice Pays out what is pending. Claims made meanwhile may have drawn the balance
    ///         below it; then only what is left goes.
    function withdraw() external nonReentrant {
        Account storage a = _accounts[msg.sender];
        uint256 amount = a.pending;
        if (amount == 0) revert NothingPending();
        if (epoch() < a.availableAt) revert TooEarly();
        if (amount > a.balance) amount = a.balance;
        a.balance -= amount;
        a.pending = 0;
        a.availableAt = 0;
        usdc.safeTransfer(msg.sender, amount);
        emit Withdrawn(msg.sender, amount);
    }

    function account(address payer) external view returns (uint256 balance, uint256 pending, uint64 availableAt) {
        Account storage a = _accounts[payer];
        return (a.balance, a.pending, a.availableAt);
    }

    /// @notice The deposit net of pending withdrawals: what a line can be drawn on.
    function spendable(address payer) external view returns (uint256) {
        Account storage a = _accounts[payer];
        return a.balance - a.pending;
    }

    // ─────────────────────────────────────────────────────────────── agent keys

    /// @notice Authorises (or re-authorises) an agent key to sign vouchers against the caller's
    ///         deposit, up to `capPerEpoch` a voucher epoch. `expiry` is unix seconds, 0 for none.
    ///         Re-authorising clears a revocation: the payer has chosen to trust the key again.
    ///         A higher cap or later expiry applies at once; a lower cap or earlier expiry only to
    ///         vouchers for later epochs, so, as with revokeAgent, a payer cannot re-authorise its
    ///         way out of vouchers the key has already signed.
    function authorizeAgent(address agent, uint256 capPerEpoch, uint64 expiry) external {
        if (agent == address(0)) revert ZeroAddress();
        if (capPerEpoch == 0) revert BadCap();
        AgentKey storage k = _agents[msg.sender][agent];
        if (k.capPerEpoch != 0) {
            // Every voucher epoch still claimable keeps the terms its vouchers were signed under.
            uint64 now_ = epoch();
            for (uint64 ep = now_ > CLAIM_WINDOW ? now_ - CLAIM_WINDOW : 0; ep <= now_; ++ep) {
                _keep(_kept[msg.sender][agent][ep], k);
            }
        }
        // A key that signed under a grant still standing stays the payer's party; one revoked must sign again.
        _agents[msg.sender][agent] = AgentKey(capPerEpoch, expiry, false, 0, k.used && !k.revoked);
        emit AgentAuthorized(msg.sender, agent, capPerEpoch, expiry);
    }

    /// @dev Folds the key's current terms into those kept for an epoch, keeping the more generous.
    function _keep(Terms storage t, AgentKey storage k) private {
        if (t.capPerEpoch == 0) {
            (t.capPerEpoch, t.expiry) = (k.capPerEpoch, k.expiry);
            return;
        }
        if (k.capPerEpoch > t.capPerEpoch) t.capPerEpoch = k.capPerEpoch;
        if (t.expiry != 0 && (k.expiry == 0 || k.expiry > t.expiry)) t.expiry = k.expiry;
    }

    /// @notice The terms a voucher for `epoch_` is judged by: the key's current ones, or those it
    ///         held for that epoch before a re-authorisation lowered them, whichever is more generous.
    function termsFor(address payer, address agent, uint64 epoch_)
        public
        view
        returns (uint256 capPerEpoch, uint64 expiry)
    {
        AgentKey storage k = _agents[payer][agent];
        (capPerEpoch, expiry) = (k.capPerEpoch, k.expiry);
        Terms storage t = _kept[payer][agent][epoch_];
        if (t.capPerEpoch == 0) return (capPerEpoch, expiry);
        if (t.capPerEpoch > capPerEpoch) capPerEpoch = t.capPerEpoch;
        if (expiry != 0 && (t.expiry == 0 || t.expiry > expiry)) expiry = t.expiry;
    }

    /// @notice Revokes an agent key from the next epoch on. Vouchers for this epoch and earlier
    ///         stay claimable within their window, so a payer cannot revoke its way out of uses
    ///         it already signed for; nothing the key signs for a later epoch is honoured. A key
    ///         stolen mid-epoch can still spend up to its cap for the rest of this epoch.
    function revokeAgent(address agent) external {
        AgentKey storage k = _agents[msg.sender][agent];
        if (k.capPerEpoch == 0) revert NotAuthorized();
        if (k.revoked) revert AgentRevokedKey();
        k.revoked = true;
        k.revokedAt = epoch() + 1;
        emit AgentRevoked(msg.sender, agent);
    }

    /// @notice Sends the held platform share to `platform`. Anyone may call it; it pays only `platform`.
    function payPlatform() external {
        uint256 a = platformOwed;
        platformOwed = 0;
        usdc.safeTransfer(platform, a);
    }

    /// @notice An agent key; spentThisEpoch is what has been claimed under the current epoch's vouchers.
    function agentOf(address payer, address agent)
        external
        view
        returns (uint256 capPerEpoch, uint64 expiry, bool revoked, uint256 spentThisEpoch)
    {
        AgentKey storage k = _agents[payer][agent];
        return (k.capPerEpoch, k.expiry, k.revoked, _claimed[payer][agent][epoch()]);
    }

    /// @notice Whether `agent` is `payer`'s party now (R1.3): a key the payer granted, not revoked or expired, that has
    ///         signed a voucher of the payer's that was claimed. A grant needs nothing of the key, so a grant alone links
    ///         nobody; and a revoked or expired key is linked no more.
    function linked(address payer, address agent) external view returns (bool) {
        AgentKey storage k = _agents[payer][agent];
        return k.used && !k.revoked && (k.expiry == 0 || k.expiry > block.timestamp);
    }

    /// @notice The first voucher epoch refused after revocation, stored as the revoking epoch + 1;
    ///         0 means never revoked.
    function revokedAt(address payer, address agent) external view returns (uint64) {
        return _agents[payer][agent].revokedAt;
    }

    /// @notice Total claimed under one (payer, agent, epoch) voucher stream.
    function claimedOf(address payer, address agent, uint64 epoch_) external view returns (uint256) {
        return _claimed[payer][agent][epoch_];
    }

    // ─────────────────────────────────────────────────────────────── stake's UNB (R6.24)

    /// @dev Takes `amount` UNB from `from` into `who`'s own UNB held here, to be staked on a route at once.
    function _fill(address who, address from, uint256 amount) private {
        uint256 held = unbOf[who] + amount;
        unbOf[who] = held;
        unb.safeTransferFrom(from, address(this), amount);
        emit UnbIn(who, amount, held);
    }

    /// @notice Only `stakes`: a top-up (R6.23). `amount` UNB comes in from `who`, which is staking it on a route it named
    ///         in the same write (`RouteStakes.stakeOn`). The UNB may have come to `who` from any address; once here it
    ///         is the wallet's.
    function topUp(address who, uint256 amount) external {
        if (msg.sender != address(stakes)) revert NotAuthorized();
        _fill(who, who, amount);
    }

    /// @notice Only `bounties`: stakes `amount` UNB drawn from them on route `to` in `who`'s name. A builder's part
    ///         (`builder`) is its stake there (R8.10); a poster's rest is bounty stake, which the bounty takes back from a
    ///         failed route (R8.27, R8.5). With `from` set instead, `from` failed: `who`'s bounty stake still on it comes
    ///         off, back to the bounties as a bounty stake again (R8.5). Returns the stake put on `to`, or the UNB sent
    ///         back.
    function bounty(address who, uint256 amount, bytes32 from, bytes32 to, bool builder) external returns (uint256) {
        if (msg.sender != bounties) revert NotAuthorized();
        if (from != 0) {
            uint256 off = stakes.bounty(who, from, 0, 0);
            uint256 held = unbOf[who];
            if (off > held) off = held;
            unbOf[who] = held - off;
            if (off != 0) unb.safeTransfer(msg.sender, off);
            return off;
        }
        if (amount == 0 || to == 0) return 0;
        _fill(who, msg.sender, amount);
        if (builder) {
            stakes.stakeFor(who, to, amount);
            return amount;
        }
        return stakes.bounty(who, 0, to, amount);
    }

    /// @notice Withdraws `amount` of the caller's own UNB that is off its routes: stake that has finished cooling and been
    ///         released there (`RouteStakes.release`, R6.24). What is free is what it holds here beyond its stake.
    function withdrawUnb(uint256 amount) external nonReentrant {
        if (amount == 0 || amount > freeUnbOf(msg.sender)) revert AboveFree();
        unbOf[msg.sender] -= amount;
        unb.safeTransfer(msg.sender, amount);
        emit UnbWithdrawn(msg.sender, amount);
    }

    /// @notice `who`'s own UNB held here and off its routes: what it holds less its stake, cooling included.
    function freeUnbOf(address who) public view returns (uint256) {
        uint256 held = unbOf[who];
        uint256 on = stakes.assigned(who);
        return held > on ? held - on : 0;
    }

    // ─────────────────────────────────────────────────────────────── a route's bounty (docs/STAKE-ROUTES.md rule 6)

    /// @notice Buys UNB with what `route`'s pool holds because no stake counted there when it was paid
    ///         (`RouteStakes.idleOf`), at most BURN_BATCH_BPS of the pool's USDC at a time, and adds it to the route's
    ///         bounty fund (`Bounties.fund`). Anyone may; the node does, batching a route's lines into one swap. A swap
    ///         that can't be made reverts with `Refused(why)` and the USDC waits.
    function fundBounty(bytes32 route) external nonReentrant returns (uint256 usdcIn, uint256 unbOut) {
        uint256 idle = stakes.idleOf(route);
        if (idle == 0) revert ZeroAmount();
        (usdcIn, unbOut) = _toBounty(route, idle);
        stakes.takeIdle(route, usdcIn);
    }

    /// @dev Buys UNB with at most `usdcMax` of this contract's USDC (`_buy`) and adds it to `route`'s bounty fund. The
    ///      one path USDC takes to a route's bounty: the repair slice will use it too (rule 7, not built).
    function _toBounty(bytes32 route, uint256 usdcMax) private returns (uint256 usdcIn, uint256 unbOut) {
        address b = bounties;
        if (b == address(0)) revert NotAuthorized();
        (usdcIn, unbOut) = _buy(usdcMax);
        unb.safeTransfer(b, unbOut);
        INamesSettlement(b).fund(route, unbOut);
        emit BountyFunded(route, usdcIn, unbOut);
    }

    // ─────────────────────────────────────────────────────────────── the burn (R4.6)

    /// @notice Swaps the burn buffer for UNB through the pool and destroys the UNB (R4.6): burned, when the token can
    ///         burn, else sent to the burn address. Anyone may call it, and it runs at most once an epoch. One swap
    ///         takes at most BURN_BATCH_BPS of the pool's USDC reserve; what that leaves waits for a later epoch. The
    ///         caller is repaid from the buffer at BATCH_GAS gas at the block's base fee, plus the batch margin
    ///         (`fees.batch_margin`). A batch whose swap can't be made (no pool, no liquidity, too much price impact, a pool that
    ///         breaks its word) reverts with `Refused(why)`: nothing moves, and the epoch's batch is still to run. A
    ///         buffer no bigger than the repayment is refused (`ZeroAmount`) and waits.
    /// @dev Gas reads as USDC (on Arc the gas is USDC), so no price feed enters the repayment; on a chain whose gas is
    ///      another token it is that token's count read as USDC, not a price. A gas estimate made at a base fee of zero
    ///      skips the repayment's transfer and comes in about 25,000 short: send it with a limit of BATCH_GAS or more.
    function burnBatch() external nonReentrant returns (uint256 usdcIn, uint256 unbBurned, uint256 reimbursed) {
        uint256 e = epoch();
        if (e < nextBurnEpoch) revert TooEarly();
        nextBurnEpoch = e + 1;
        reimbursed = block.basefee * (BATCH_GAS * (Bond.BPS + BATCH_MARGIN_BPS) / Bond.BPS) / _gasPerUsdcUnit;
        uint256 buffer = burnBuffer;
        if (reimbursed >= buffer) revert ZeroAmount();
        (usdcIn, unbBurned) = _buy(buffer - reimbursed);
        unchecked {
            // The swap sold at most `buffer - reimbursed`, so this never underflows.
            buffer -= usdcIn + reimbursed;
        }
        burnBuffer = buffer;
        try IBurnable(address(unb)).burn(unbBurned) {}
        catch {
            unb.safeTransfer(BURN, unbBurned);
        }
        if (reimbursed != 0) usdc.safeTransfer(msg.sender, reimbursed);
        emit BurnBatched(e, msg.sender, usdcIn, unbBurned, reimbursed, buffer);
    }

    // ─────────────────────────────────────────────────────────────── listing

    /// @notice Credits an entry to the contributor of the earliest listing of its content shown to `listings` (R2.18),
    ///         for the site that listing names, in place of whoever held it: `listings` judges which listing is
    ///         earliest. Moving an entry to another contributor makes it live under that contributor; the contributor
    ///         already holding it keeps its entry as it was, live or delisted, so showing one of its listings never undoes
    ///         its own delisting. Credit pays nothing (rule 1): it names who built the entry, which a bounty pays.
    ///         `route` is the key of the route the listing names (`Listings.routeKeyOf`), whose pool the entry's lines feed;
    ///         it is set when the entry moves to a new contributor, with `domainHash`.
    function creditEntry(bytes32 entryId, address contributor, bytes32 domainHash, bytes32 route) external {
        if (msg.sender != address(listings)) revert NotAuthorized();
        Entry storage e = _entries[entryId];
        if (e.contributor != contributor) {
            e.contributor = contributor;
            e.live = true;
            e.route = route;
            e.domainHash = domainHash;
        }
    }

    /// @notice Sets the caller's detail fee in USDC, for every entry it contributes at once.
    ///         Vouchers carry their own amounts; this is the published price clients charge at.
    function setFee(uint256 fee) external {
        feeOf[msg.sender] = fee;
        emit FeeSet(msg.sender, fee);
    }

    /// @notice Puts the caller's own entry back in the live set after it delisted it (R2.16: republishing restores a
    ///         withdrawn listing). An entry is first listed by the claim that shows its signed listing (`listings`).
    function relistEntry(bytes32 entryId) external {
        Entry storage e = _entries[entryId];
        if (e.contributor != msg.sender) revert NotContributor();
        if (e.live) revert EntryNotLive();
        e.live = true;
        emit EntryRelisted(entryId, msg.sender);
    }

    /// @notice Takes the entry out of the live set. Lines already signed for it stay claimable.
    function delistEntry(bytes32 entryId) external {
        Entry storage e = _entries[entryId];
        if (e.contributor != msg.sender) revert NotContributor();
        if (!e.live) revert EntryNotLive();
        e.live = false;
        emit EntryDelisted(entryId, msg.sender, 0);
    }

    /// @notice An entry as a client reads it. A client pays no new line on one that isn't live; lines already signed for
    ///         it stay claimable.
    function entry(bytes32 entryId)
        external
        view
        returns (address contributor, bytes32 domainHash, uint256 fee, bool live)
    {
        Entry storage e = _entries[entryId];
        contributor = e.contributor;
        return (contributor, e.domainHash, feeOf[contributor], e.live);
    }

    /// @notice The route an entry serves, whose pool its lines feed and whose verifiers they check (rule 1, R6.27).
    function entryRoute(bytes32 entryId) external view returns (bytes32) {
        return _routeOf(_entries[entryId], entryId);
    }

    function _routeOf(Entry storage e, bytes32 entryId) private view returns (bytes32 route) {
        route = e.route;
        if (route == 0) route = entryId;
    }

    // ─────────────────────────────────────────────────────────────── the route pools (R6.24 to R6.27)

    /// @notice Collects what the caller's stake earned from `route`'s pool (R6.26), paid in full, withdrawable now
    ///         (`withdrawEarned`).
    function collectPool(bytes32 route) external nonReentrant returns (uint256 amount) {
        amount = stakes.collect(route, msg.sender);
        earnedOf[msg.sender] += amount;
        emit PoolCollected(msg.sender, route, amount);
    }

    /// @notice Withdraws everything the caller has earned: its claims' shares and its pool earnings.
    function withdrawEarned() external nonReentrant returns (uint256 paid) {
        paid = earnedOf[msg.sender];
        if (paid == 0) revert NothingEarned();
        earnedOf[msg.sender] = 0;
        usdc.safeTransfer(msg.sender, paid);
        emit EarnedWithdrawn(msg.sender, paid);
    }

    // ─────────────────────────────────────────────────────────────── listing roots

    /// @notice Posts the Merkle root of a batch of listing hashes (protocol R2.17). Anyone may,
    ///         at any time, with no bond: a root only proves that each listing under it existed
    ///         by the block it was first posted in, so posting one costs others nothing. A root
    ///         posted again keeps its first block: a later post can't move a listing's priority.
    ///         The poster publishes the leaf list off chain, beside the listings.
    function postRoot(bytes32 root) external {
        if (root == bytes32(0)) revert ZeroRoot();
        if (_rootBlock[root] != 0) return;
        uint64 at = uint64(block.number);
        _rootBlock[root] = at;
        emit RootPosted(root, msg.sender, at);
    }

    /// @notice The block a listing root was first posted in; zero when it never was.
    function rootBlock(bytes32 root) external view returns (uint64) {
        return _rootBlock[root];
    }

    // ─────────────────────────────────────────────────────────────── domains

    /// @notice Pays `amount` of a domain's escrow to `to`, only for `domains`, which judges the proof and the wait
    ///         (`Domains.releaseEscrow`, R4.14, R4.15).
    function payEscrow(bytes32 domainHash, address to, uint256 amount) external {
        if (msg.sender != address(domains)) revert NotAuthorized();
        escrow[domainHash] -= amount;
        usdc.safeTransfer(to, amount);
    }

    /// @notice Adds `amount` USDC, which `domains` has just sent here, to the burn buffer (R4.6): what is left of a
    ///         failed or expired HTTP domain request's deposit, which burns (R4.15 items 2 and 4). Only for `domains`.
    function burnFromDomains(uint256 amount) external {
        if (msg.sender != address(domains)) revert NotAuthorized();
        uint256 buffer = burnBuffer + amount;
        burnBuffer = buffer;
        emit BurnBuffered(amount, buffer);
    }

    // ─────────────────────────────────────────────────────────────── claims

    /// @notice The EIP-712 digest the agent signs, for off-chain code to check its hashing.
    function voucherDigest(Voucher calldata v) public view returns (bytes32) {
        return _hashTypedDataV4(
            keccak256(
                abi.encode(
                    VOUCHER_TYPEHASH, v.payer, v.agent, v.epoch, v.cumulative, v.lines, v.passedLines, v.receiptsRoot
                )
            )
        );
    }

    /// @notice The Merkle leaf for a receipt line (OpenZeppelin double hash).
    function lineLeaf(Line calldata line) public pure returns (bytes32) {
        return keccak256(
            bytes.concat(
                keccak256(
                    abi.encode(
                        line.index,
                        line.entryId,
                        line.amount,
                        line.passed,
                        keccak256(abi.encodePacked(line.holders)),
                        line.bounty
                    )
                )
            )
        );
    }

    /// @notice Claims passed receipt lines, one or many in one transaction, so a claim's write cost stays below what it
    ///         pays (§27.8). All or nothing. A voucher repeated on consecutive items is checked once. Anyone may submit;
    ///         payees are paid wherever the lines say, never to the submitter.
    /// @dev The one way to claim: a single line is a batch of one.
    function claimBatch(
        Voucher[] calldata vs,
        bytes[] calldata agentSigs,
        Line[] calldata lines,
        bytes32[][] calldata proofs
    ) external nonReentrant {
        uint256 n = vs.length;
        if (agentSigs.length != n || lines.length != n || proofs.length != n) revert LengthMismatch();
        uint256 burn;
        bytes32 last;
        for (uint256 i; i < n; ++i) {
            bytes32 d = voucherDigest(vs[i]);
            if (d != last) {
                _verify(vs[i], agentSigs[i]);
                last = d;
            }
            burn += _claim(vs[i], lines[i], proofs[i]);
        }
        if (burn != 0) {
            uint256 buffer = burnBuffer + burn;
            burnBuffer = buffer;
            emit BurnBuffered(burn, buffer);
        }
    }

    function _verify(Voucher calldata v, bytes calldata agentSig) private {
        (address signer, ECDSA.RecoverError err,) = ECDSA.tryRecover(voucherDigest(v), agentSig);
        if (err != ECDSA.RecoverError.NoError || signer != v.agent) revert BadSignature();

        AgentKey storage k = _agents[v.payer][v.agent];
        if (k.capPerEpoch == 0) revert NotAuthorized();
        // Revoked from k.revokedAt on; vouchers for earlier epochs were signed before it.
        if (k.revokedAt != 0 && v.epoch >= k.revokedAt) revert AgentRevokedKey();
        // Expired at v.epoch: the key's expiry falls at or before that epoch's start.
        (, uint64 expiry) = termsFor(v.payer, v.agent, v.epoch);
        if (expiry != 0 && expiry <= uint256(v.epoch) * epochLength) revert AgentExpired();

        uint64 now_ = epoch();
        if (now_ < v.epoch || now_ > v.epoch + CLAIM_WINDOW) revert OutsideClaimWindow();
        // The key has now acted for the payer: its signature, checked above, is its consent to be the payer's.
        if (!k.used) k.used = true;
    }

    /// @dev Claims one line and returns its burn share.
    function _claim(Voucher calldata v, Line calldata line, bytes32[] calldata proof) private returns (uint256 burn) {
        bytes32 leaf = lineLeaf(line);
        if (!MerkleProof.verifyCalldata(proof, v.receiptsRoot, leaf)) revert BadProof();

        bytes32 key = keccak256(abi.encode(v.payer, v.agent, v.epoch, leaf));
        if (spentLine[key]) revert LineSpent();
        spentLine[key] = true;
        // Counts the voucher's lines, and lets a failed line through only past its payer's cap (R4.20, R4.22): within
        // it this reverts LineFailed, so a free failure takes nothing from the deposit or the key's cap.
        failures.count(v.payer, v.agent, v.epoch, v.lines, v.passedLines, line.passed);

        uint256 amount = line.amount;
        uint256 claimed = _claimed[v.payer][v.agent][v.epoch] + amount;
        if (claimed > v.cumulative) revert OverCumulative();
        (uint256 cap,) = termsFor(v.payer, v.agent, v.epoch);
        if (claimed > cap) revert OverCap();
        _claimed[v.payer][v.agent][v.epoch] = claimed;

        Entry storage e = _entries[line.entryId];
        address contributor = e.contributor;
        if (contributor == address(0)) revert UnknownEntry();
        bytes32 route = _routeOf(e, line.entryId);

        // The whole deposit backs signed vouchers, pending withdrawals included: that is what the withdrawal delay is
        // for.
        Account storage a = _accounts[v.payer];
        if (amount > a.balance) revert InsufficientDeposit();
        a.balance -= amount;
        if (a.pending > a.balance) a.pending = a.balance;

        uint256 platformCut = amount * PLATFORM_PCT / 100;
        if (platformCut != 0 && !usdc.trySafeTransfer(platform, platformCut)) platformOwed += platformCut;
        // The site's share accrues to its domain's escrow, or, once the domain's wallet is proven or bound and its wait
        // is over, is paid to that wallet directly (`Domains.payee`, R4.14, R4.15). A wallet the transfer can't reach
        // leaves it in escrow instead, so no site can stop a claim.
        uint256 site = amount * SITE_PCT / 100;
        address to = domains.payee(e.domainHash);
        if (site == 0 || to == address(0) || !usdc.trySafeTransfer(to, site)) escrow[e.domainHash] += site;
        uint256 paid = site + _payHolders(v, line.holders, amount * HOLDERS_PCT / 100);
        // The whole contributor share goes to the route's pool (docs/STAKE-ROUTES.md rule 1): no part of it is the
        // serving entry's. A passed line that pays at least the contributor's fee, and more than nothing, counts
        // (R4.33): it may check the route for the entry's contributor and for the payer (R6.27, R6.29), and grows the
        // route's paid use (R6.38). Any other line, a failed one past the cap included, checks nothing.
        uint256 pool = amount * CONTRIB_PCT / 100;
        bool counts = line.passed && amount != 0 && amount >= feeOf[contributor];
        // Its first use by another identity, however it is claimed, opens its credit's window (R2.18). Credit pays nothing
        // now; it names who built the entry, which a bounty pays (docs/STAKE-ROUTES.md §8).
        if (counts && !e.used && v.payer != contributor) {
            e.used = true;
            listings.creditPaid(line.entryId);
        }
        stakes.line(route, pool, contributor, counts ? v.payer : contributor, line.entryId, counts ? amount : 0);
        // The burn takes the remainder: the 5% burn share, the holders' share no one served, and the rounding dust,
        // so the shares always sum to the fee exactly (formal/UnbEconomy.lean, split_conserves, call_split_conserves).
        burn = amount - paid - platformCut - pool;

        emit Claimed(v.payer, v.agent, line.entryId, amount, line.index, line.passed);
        // A line naming a bounty stake releases it when it is the poster's named call (R8.26); the bounties judge, and
        // nothing they do can stop the line being paid as it says. The gas is checked first, so a release can't be
        // starved away by the claim's sender.
        if (line.bounty != 0 && bounties != address(0)) {
            if (gasleft() < BOUNTY_GAS + BOUNTY_GAS / 32) revert LowGas();
            try INamesSettlement(bounties).named{gas: BOUNTY_GAS}(
                v.payer, v.epoch, line.entryId, amount, line.passed, line.bounty
            ) {} catch {}
        }
    }

    /// @dev Splits the serving share `share` equally among the distinct servers the line names (R4.3, R7.6), each paid in
    ///      full (`earnedOf`). A seeder needs no hold record to be paid (R7.3). The payer chooses the line, so a server
    ///      that is the payer's own wallet or one of its agent keys is paid nothing: naming itself never wins a payer
    ///      back the share. Returns what was paid; the caller burns the rest with the burn share.
    function _payHolders(Voucher calldata v, address[] calldata holders, uint256 share) private returns (uint256 paid) {
        uint256 n = holders.length;
        if (share == 0 || n == 0) return 0;
        // The payer writes this array and the leaf covers all of it, so naming more than `MAX_SERVERS` is legal; only the
        // first `MAX_SERVERS` are considered, which bounds the dedup and the crediting below by a constant rather than by
        // an array the payer controls (their part of the share burns, as it does when a line names nobody).
        if (n > MAX_SERVERS) n = MAX_SERVERS;
        address[] memory q = new address[](n);
        uint256 m;
        for (uint256 i; i < n; ++i) {
            address h = holders[i];
            if (h == address(0) || h == v.payer || h == v.agent || _agents[v.payer][h].capPerEpoch != 0) continue;
            bool dup;
            for (uint256 j; j < m; ++j) {
                if (q[j] == h) {
                    dup = true;
                    break;
                }
            }
            if (!dup) q[m++] = h;
        }
        if (m == 0) return 0;
        uint256 each = share / m;
        if (each == 0) return 0;
        for (uint256 j; j < m; ++j) {
            earnedOf[q[j]] += each;
        }
        return each * m;
    }
}
