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

/// @dev What Settlement asks of the bounties it names: that they name it back.
interface INamesSettlement {
    function settlement() external view returns (address);
}

/// @title Unbrowse Settlement, the lean design (spec §27)
/// @notice Deposits, agent keys, one entry bond per wallet, listings, holdings and direct claims. There are no
///         epochs to post: each payee claims a passed receipt line with its Merkle proof and
///         the agent's voucher signature, and is paid from the payer's deposit at once.
/// @dev The bond is an anti-sybil entry fee, network-priced by the join rate (§6.2), that buys no capacity and no pick.
///      It fills from zero via withholding up to the wallet's base price (§6.3), and it unbonds over a delay. A wallet
///      may assign parts of it to routes (R6.24): each route's pool, the 30% of every claimed line's contributor share
///      that isn't the serving entry's, is paid to the stake counted there, pro rata (R6.25 to R6.27, `RoutePool`).
///      Unassigned bond earns nothing. A wallet may leave at any time (R6.14): its entries leave the live set and its
///      whole bond unbonds. The epoch is only a clock.
///
///      Nothing here has an owner or an admin (R10.3, R1.10): every address is fixed at construction and no function
///      is callable only by one party. The two currencies meet only in the pool named at construction (R9.27): the
///      withheld part of a claim buys UNB there for the bond (R6.8), and the burn buffer buys UNB there to burn (R4.6).
///      A claim never waits on the pool: when a swap can't be made, the claim is paid in full, and an event says why.
///      The burn share never swaps at a claim: it joins the burn buffer, which anyone may have `burnBatch` swap once an
///      epoch, a capped share of the pool's USDC at a time; a batch that can't swap reverts, so nothing moves and the
///      buffer waits. USDC is never sent to the burn address.
///
///      A domain's site share accrues to its escrow here until `domains` names the wallet it is paid to, proven by
///      DNSSEC (R4.14) or bound by HTTP witnesses (R4.15). `domains` keeps the proofs and releases the escrow through
///      `payEscrow`, the one way it leaves; it was deployed just before this contract, for room under EIP-170.
///
///      Next, not built here: relayed writes paid in UNB (§24.3), the ERC-8004 identity and Reputation registries
///      (§25.4), and proof of personhood (R1.34, OPEN). Two §6 pieces wait on that infrastructure, by design, not
///      oversight:
///        - Moved identity (R6.21): leaving a wallet when its ERC-8004 ownerOf changes. Needs the identity registry
///          above; until it exists there is no owner to check. `leave` is the same exit, asked for by the wallet.
///        - Fraud forfeit (R6.15–16): the forfeit arithmetic is in Bond.forfeit and proved, but the trigger — what
///          counts as provable fraud — is itself OPEN (owner) in the spec, and no on-chain oracle decides it. The
///          only way to force it now would be a privileged seize, which this contract forbids on purpose (no owner
///          can touch a balance). It lands with the fraud-proof mechanism, never as an admin power. Once it does, a
///          late proof against a wallet that left still reaches its whole bond, which waits in `unbonding` for
///          `unbondEpochs`, longer than any claim vests, and every claim of its still vesting.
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
    struct Line {
        uint256 index;
        bytes32 entryId;
        uint256 amount;
        bool passed;
        address[] holders;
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

    /// @notice An earner's claims made in one epoch, vesting `VEST_EPOCHS` after `epoch`.
    struct Vest {
        uint64 epoch;
        uint256 amount;
    }

    /// @notice The most generous terms a key held while vouchers for one epoch could be signed: a
    ///         re-authorisation never judges them by lower terms set later.
    struct Terms {
        uint256 capPerEpoch; // zero means nothing kept for that epoch
        uint64 expiry;
    }

    /// @notice A wallet's one entry bond (§33.2, R6.1). `filled` is the UNB it has posted and withheld; `base` is its
    ///         base price (R6.10), the join price at `joinedEpoch`. `unbonding`/`unbondAt` is stake on its way out.
    ///         `left` says the wallet left (R6.14) and hasn't listed since; `tenure` counts its leavings, and an entry
    ///         listed in an earlier tenure is no longer live.
    struct BondState {
        uint256 filled;
        uint256 base;
        uint64 joinedEpoch;
        uint64 baseEpoch; // the first epoch whose close is not yet folded into `base` (R6.10)
        bool joined;
        bool left;
        uint32 tenure;
        uint64 atBase; // the epoch since which S_a, own and delegated, has been at least `base`, plus one; zero: below
        bool counted; // its join counted toward the price, once its bond first reached its base since it joined
        uint256 unbonding;
        uint64 unbondAt;
    }


    /// @notice A listed entry. It is live while `live` holds and its contributor hasn't left since it was listed
    ///         (`tenure` is the contributor's tenure then), so leaving takes every entry out at once, however many.
    ///         `route` is the route it serves, whose pool its lines feed (R6.25); zero means the entry's own id, as for an
    ///         entry `listEntry` made, so listing that way writes no slot for it.
    struct Entry {
        address contributor;
        bool live;
        uint32 tenure;
        bytes32 domainHash;
        bytes32 route;
    }

    /// @dev What one `claim` or `claimBatch` call owes, gathered over its lines and settled once at the end: each
    ///      earner's USDC, withheld from and vested in one swap, and the burn share, added to the burn buffer once.
    struct Owed {
        address[] who;
        uint256[] usdc;
        uint256 n;
        uint256 burn;
    }

    /// @notice Why a swap through the pool wasn't made.
    enum NoSwap {
        NoPool, // no pool is named
        NoLiquidity, // the pool has nothing to sell, or the amount buys nothing
        PriceImpact, // the swap would move the pool more than MAX_IMPACT_BPS
        PoolFailed // the pool reverted, took other than the amount, or paid under its quote
    }

    // ─────────────────────────────────────────────────────────────── constants

    bytes32 public constant VOUCHER_TYPEHASH = keccak256(
        "Voucher(address payer,address agent,uint64 epoch,uint256 cumulative,uint64 lines,uint64 passedLines,bytes32 receiptsRoot)"
    );

    /// @notice A payer's withdrawal waits this many epochs, so it cannot leave ahead of what
    ///         its agents signed (§27.1 step 5).
    uint64 public constant WITHDRAW_DELAY = 2;
    /// @notice A voucher for epoch e can be claimed through epoch e + CLAIM_WINDOW. Kept below
    ///         WITHDRAW_DELAY so every voucher's window closes before a withdrawal requested in
    ///         its epoch can complete: claims never race the payer's exit.
    uint64 public constant CLAIM_WINDOW = 1;

    // The detail-fee split (spec §47.2, 27 Oct 2026): 55 contributor / 30 website escrow / 5 platform / 5 the
    // holders that served / 5 bought-and-burned (the remainder). The fee is USDC (§41), so the burn share waits in the
    // burn buffer until `burnBatch` buys UNB with it through the pool and burns that (R4.6).
    /// @notice A claim vests this many epochs after it is made (§33, proofs §4 `vested`); only then is it
    ///         withdrawable, and until then a fraud proof can claw it back.
    uint64 public constant VEST_EPOCHS = 14;

    uint256 private constant CONTRIB_PCT = 55;
    uint256 private constant SITE_PCT = 30;
    uint256 private constant PLATFORM_PCT = 5;
    uint256 private constant HOLDERS_PCT = 5;
    /// @dev A skill line (R4.9, R4.10): 90% to the skill's author, 5% to the platform (`PLATFORM_PCT`), the rest burned,
    ///      at least 5% (`fees.skill_author`, `fees.skill_platform`, `fees.skill_burn`). No site escrow (R4.13), no
    ///      server share and no route pool.
    uint256 private constant SKILL_AUTHOR_PCT = 90;
    /// @notice Where burned value goes when it can't be destroyed: out of circulation, no key.
    address private constant BURN = 0x000000000000000000000000000000000000dEaD;
    /// @notice The most a swap's own size may cost it against the pool's price, in basis points. The guard reads no
    ///         price feed (R10.17): it compares the swap's quote with a sliver of it quoted on the same reserves, so it
    ///         bounds how far the swap moves the pool. With the 4% fee charged on each leg of a sandwich, a trade that
    ///         moves the price by about twice this can't be sandwiched at a profit, wherever the price was pushed first.
    uint256 private constant MAX_IMPACT_BPS = 100;
    /// @notice The sliver is the swap divided by this.
    uint256 private constant IMPACT_PROBE = 100;
    /// @notice The most gas one swap may use, ample for any pool behind an adapter. A pool that spends more fails like
    ///         any other, so it can cost a claim this much and no more. Starving the swap to dodge a withholding doesn't
    ///         work either: what a claim does after a failed swap (vesting the share) costs more than the sixty-fourth
    ///         of its gas the swap leaves behind, so a claim sent too little gas for the swap reverts whole.
    uint256 private constant POOL_GAS = 1_000_000;
    /// @notice The most of the pool's USDC reserve one `burnBatch` swaps, in basis points (R4.6,
    ///         `fees.burn_batch_max_share`, 0.5%). What the cap leaves waits in the buffer for a later epoch.
    uint256 private constant BURN_BATCH_BPS = 50;
    /// @notice The margin m over the gas a `burnBatch` caller is repaid (R4.6, `fees.batch_margin`, 10%): W = g·(1 + m).
    ///         It is the one repayment of gas left; there is no relayer (spec §79).
    uint256 private constant BATCH_MARGIN_BPS = 1000;
    /// @notice The gas a `burnBatch` is repaid for, whatever it used: a little over what one takes through the
    ///         stand-in pool, the transaction's own 21,000 included. Fixed, so a caller can't raise it by spending more;
    ///         priced at the base fee, which a caller can't set either (R1.7).
    uint256 private constant BATCH_GAS = 250_000;

    // The entry bond (§33.2, §48, §49; params in protocol/params.toml [bond]). The price reacts to the join rate; it
    // never falls more than FALL_BPS an epoch and never below the floor. These are protocol constants, not knobs.
    uint256 private constant ALPHA_BPS = 1250; // α: price reaction to the join rate
    uint256 private constant FALL_BPS = 1250; // most the price may fall in one epoch
    uint256 private constant FRAUD_WEIGHT = 10; // each proven fraud counts as this many joins in the pressure
    uint256 private constant MIN_MEAN_JOINS = 20; // J̄ is at least this
    uint64 private constant JOIN_WINDOW = 30; // epochs in the mean join rate J̄
    uint256 private constant WITHHELD_BPS = 5000; // share of each USDC claim withheld into the bond while short
    /// @notice The reporter's share of a fraudster's own forfeited bond, never of UNB delegated to it (R6.32,
    ///         `fraud.reporter_share`).
    uint256 private constant REPORTER_BPS = 2500;
    /// @notice A prolonged-quiet price catch-up closes at most this many epochs in one write; past it the price has
    ///         long since decayed to the floor, so it snaps there (§6 informative: quiet sits at the floor).
    uint64 private constant MAX_CATCHUP = 120;

    // ─────────────────────────────────────────────────────────────── state

    /// @notice The fee currency: USDC (spec §41). Deposits, claims and the split settle in it.
    IERC20 public immutable usdc;
    /// @notice The bond currency: UNB (spec §41). One bond per wallet stands behind all it lists; no per-route pledge.
    IERC20 public immutable unb;
    uint64 public immutable epochLength;
    /// @notice The entry bond's floor and opening price, in UNB (§49.1). The floor is the least a wallet's base price can
    ///         be; the opening price is where the network price starts and sits when joins are quiet.
    uint256 public immutable bondFloor;
    uint256 public immutable bondOpen;
    /// @notice Stake leaving a bond waits this many epochs; it must exceed VEST_EPOCHS so a late fraud still finds it.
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
    ///         constructor, with its algorithms and digests fixed and no owner left to change them. Its trust anchors,
    ///         the root's DS records, are its `anchors()`. Listings reads it to put a site's name in its one form.
    address public immutable dnssec;
    /// @notice Where domains are proven, by DNSSEC or by HTTP witnesses, and their escrow released (R4.14, R4.15), and
    ///         their site policy kept (R4.17). Deployed just before this contract, naming it; the only caller of
    ///         `payEscrow`. Witnessing never touches a bond here: a witness's answer deposits are held by `domains`.
    Domains public immutable domains;
    /// @notice Where listings shown at first claim are checked and credited (R2.14 to R2.18). Made by this contract's
    ///         constructor; the only caller of `creditEntry`.
    Listings public immutable listings;
    /// @notice Where stake on routes and each route's pool are kept (R6.24 to R6.27). Deployed just before this contract,
    ///         naming the address this contract was going to have, and checked here: wallets stake there, and only this
    ///         contract feeds its pools. It isn't made here because this contract's creation code, which already carries
    ///         `Listings` and the DNSSEC verifier, would pass EIP-3860's 49,152 bytes.
    RouteStakes public immutable stakes;
    /// @notice The free-failure cap claims are judged by (R4.20 to R4.25): made by this contract's constructor, which
    ///         alone writes to it, in claims. Its `failFree` and `chargeableFailures` say whether a payer's failed line
    ///         is free.
    FailureCap public immutable failures;
    /// @notice the bounties (`Bounties`, spec §80), deployed just before this contract and naming it; zero for
    ///         none. Their one power here is `bounty`: filling a wallet's bond with UNB they pay in, and assigning it to a
    ///         route as bounty stake.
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

    /// @notice Each wallet's one entry bond (§33.2).
    mapping(address => BondState) private _bond;
    /// @notice The network bond price at the open of the running epoch (`B_t`), advanced lazily at each epoch close.
    uint256 public bondPrice;
    /// @dev The epoch whose open `bondPrice` holds; writes catch the price up from here.
    uint64 private _pricedEpoch;
    /// @dev Joins and proven frauds recorded in the running (not yet closed) epoch.
    uint256 private _joinsThisEpoch;
    uint256 private _fraudsThisEpoch;
    /// @dev A ring of the last JOIN_WINDOW epochs' join pressure, with its running sum, for the trailing mean J̄.
    uint256[JOIN_WINDOW] private _jWindow;
    uint256 private _jWindowSum;
    uint64 private _jWindowCount;
    /// @dev Each closed epoch's close price, so a wallet can fold the min of the closes since it joined (R6.10).
    mapping(uint64 => uint256) private _closeAt;

    /// @notice An earner's claims waiting to vest, one bucket per epoch they were made in, in a ring of VEST_EPOCHS
    ///         slots: the slot of epoch e is e % VEST_EPOCHS. A slot is reused only VEST_EPOCHS or more epochs after its
    ///         bucket was made, when that bucket has vested, so the ring always holds every claim still vesting, by
    ///         epoch, for a fraud proof to forfeit (R6.16), and withdrawing or reading it walks VEST_EPOCHS slots however
    ///         many claims the earner had.
    mapping(address => Vest[VEST_EPOCHS]) private _vesting;
    /// @notice Vested claims folded out of the ring when their slot was reused, waiting for `withdrawVested`.
    mapping(address => uint256) private _matured;

    mapping(bytes32 => Entry) private _entries;
    /// @dev keccak256(wallet, route, tenure) => the wallet's live entries on the route listed in that tenure (R6.34: a
    ///      juror has none on the route). Leaving or a proof starts a new tenure, so its entries all end at once.
    mapping(bytes32 => uint256) private _onRoute;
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
    event Joined(address indexed identity, uint64 epoch, uint256 joinPrice);
    event BondFilled(address indexed identity, uint256 amount, uint256 filled);
    /// @notice `usdcWithheld` of a claim bought `unbBought` UNB, now in the bond.
    event BondWithheld(address indexed identity, uint256 usdcWithheld, uint256 unbBought, uint256 filled);
    /// @notice A short bond was due a withholding from a claim of `usdcClaimed`, but the swap couldn't be made, so the
    ///         claim was paid in full.
    event WithholdSkipped(address indexed identity, uint256 usdcClaimed, NoSwap why);
    /// @notice The batch of `epoch` bought `unbBurned` UNB with `usdcIn` of the buffer and destroyed it, and repaid
    ///         `caller` `reimbursed` from the buffer for its gas; `left` waits for a later epoch.
    /// @notice A claim call put `usdc` of burn share into the burn buffer, which now holds `buffer`.
    event BurnBuffered(uint256 usdc, uint256 buffer);
    event BurnBatched(
        uint256 indexed epoch, address indexed caller, uint256 usdcIn, uint256 unbBurned, uint256 reimbursed, uint256 left
    );
    event UnbondRequested(address indexed identity, uint256 amount, uint64 availableAt);
    /// @notice The wallet left (R6.14): its entries left the live set and `released` UNB of bond began unbonding, all of
    ///         it waiting until `availableAt`.
    event Left(address indexed identity, uint256 released, uint64 availableAt);
    event Unbonded(address indexed identity, uint256 amount);
    event BondPriceClosed(uint64 indexed epoch, uint256 price);
    event FeeSet(address indexed contributor, uint256 fee);
    event EntryDelisted(bytes32 indexed entryId, address indexed contributor, uint64 releaseAt);
    event Released(address indexed identity, bytes32 indexed id, uint256 amount);
    /// @notice A receipt line was claimed: `passed` says whether the use passed or is a failed line past the payer's
    ///         free-failure cap, which pays as a passed one but is no pass of the entry (R4.22, R5.2).
    event Claimed(
        address indexed payer, address indexed agent, bytes32 indexed entryId, uint256 amount, uint256 index, bool passed
    );
    event RootPosted(bytes32 indexed root, address indexed poster, uint64 blockNumber);
    event Vesting(address indexed who, uint64 epoch, uint256 amount);
    /// @notice `wallet` collected `amount` of its earnings from `route`'s pool, now a claim like any other (R6.26).
    event PoolCollected(address indexed wallet, bytes32 indexed route, uint256 amount);
    /// @notice `amount` UNB of `who`'s bond was forfeited (R6.16, R6.31): `paid` of it to `reporter`, the rest burned.
    event Forfeited(address indexed who, uint256 amount, address indexed reporter, uint256 paid);
    event VestedWithdrawn(address indexed who, uint256 amount);

    // ─────────────────────────────────────────────────────────────── errors

    error ZeroAmount();
    error InsufficientSpendable();
    error NothingPending();
    error NothingVested();
    error TooEarly();
    error BadCap();
    error NotAuthorized();
    error BadParam();
    error AboveFilled();
    error EntryNotLive();
    error UnknownEntry();
    error NotContributor();
    error ZeroAddress();
    error NotJoined();
    error BadSignature();
    error AgentRevokedKey();
    error AgentExpired();
    error OutsideClaimWindow();
    error BadProof();
    error LineFailed();
    error LineSpent();
    error OverCumulative();
    error OverCap();
    error InsufficientDeposit();
    error LengthMismatch();
    error ZeroRoot();
    error StakeAssigned();
    error WrongStakes();
    error WrongPool();
    error Refused(NoSwap why);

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
        uint256 bondFloor_,
        uint256 bondOpen_,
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
        if (bondOpen_ < bondFloor_) revert BadParam();
        uint8 usdcDecimals = IERC20Metadata(address(usdc_)).decimals();
        if (usdcDecimals > 18) revert BadParam();
        // Gas counts in 18 decimals (on Arc it is USDC); `burnBatch` repays it in the token's own units.
        _gasPerUsdcUnit = 10 ** (18 - usdcDecimals);
        // Unbonding must outlast vesting (R6.14), so a fraud found as a claim's vesting ends still finds the bond.
        if (unbondEpochs_ <= VEST_EPOCHS) revert BadParam();
        usdc = usdc_;
        unb = unb_;
        epochLength = epochLength_;
        bondFloor = bondFloor_;
        bondOpen = bondOpen_;
        unbondEpochs = unbondEpochs_;
        platform = platform_;
        bondPrice = bondOpen_;
        _pricedEpoch = epoch();
        _checkPool(pool_);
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

    function _checkPool(IUnbPool p) private view {
        if (address(p) == address(0)) return;
        if (p.usdc() != address(usdc) || p.unb() != address(unb)) revert WrongPool();
    }

    /// @notice Buys UNB with at most `usdcMax` of this contract's USDC, never more than `unbCap` UNB's worth at the
    ///         pool's quote, and returns what was sold and bought. Callable only by this contract, so that a swap that
    ///         fails for any reason (the pool reverts, takes the wrong amount, pays under its quote) unwinds whole and
    ///         the caller carries on without it.
    /// @dev The cap is R6.9's shortfall: `min(usdcMax, quoteUsdcIn(unbCap))` is `Bond.withheld` with the shortfall read
    ///      in USDC at the quote of the swap that fills it. The quote is the swap's minimum out, so the bond is filled
    ///      by exactly the UNB the shortfall was priced at, or nothing is.
    function poolBuy(uint256 usdcMax, uint256 unbCap) external returns (uint256 usdcIn, uint256 unbOut) {
        if (msg.sender != address(this)) revert NotAuthorized();
        IUnbPool p = pool;
        if (address(p) == address(0)) revert Refused(NoSwap.NoPool);
        usdcIn = usdcMax;
        if (unbCap != type(uint256).max) {
            uint256 need = p.quoteUsdcIn(unbCap);
            if (need < usdcIn) usdcIn = need;
        } else {
            // Only the burn batch buys without a UNB cap; it swaps at most BURN_BATCH_BPS of the pool's USDC (R4.6).
            uint256 most = p.reserveUsdc() * BURN_BATCH_BPS / Bond.BPS;
            if (most < usdcIn) usdcIn = most;
        }
        unbOut = usdcIn == 0 ? 0 : p.quoteUnbOut(usdcIn);
        if (unbOut == 0) revert Refused(NoSwap.NoLiquidity);
        // The sliver is at least one unit, so a swap of a few units of a USDC with few decimals is probed too, and the
        // two quotes are compared at their own sizes: rounding the sliver down never makes the probe more lenient.
        uint256 sliver = usdcIn / IMPACT_PROBE;
        if (sliver == 0) sliver = 1;
        if (unbOut * sliver * Bond.BPS < p.quoteUnbOut(sliver) * usdcIn * (Bond.BPS - MAX_IMPACT_BPS)) {
            revert Refused(NoSwap.PriceImpact);
        }
        uint256 usdcBefore = usdc.balanceOf(address(this));
        uint256 unbBefore = unb.balanceOf(address(this));
        usdc.forceApprove(address(p), usdcIn);
        p.swapUsdcForUnb(usdcIn, unbOut, address(this));
        usdc.forceApprove(address(p), 0);
        uint256 usdcAfter = usdc.balanceOf(address(this));
        uint256 got = unb.balanceOf(address(this)) - unbBefore;
        if (usdcAfter + usdcIn != usdcBefore || got < unbOut) revert Refused(NoSwap.PoolFailed);
        unbOut = got;
    }

    /// @dev Runs `poolBuy` so that its failure is an answer, not a revert: (0, 0, why) when no swap was made.
    function _tryBuy(uint256 usdcMax, uint256 unbCap) private returns (uint256 usdcIn, uint256 unbOut, bool ok, NoSwap why) {
        if (address(pool) == address(0)) return (0, 0, false, NoSwap.NoPool);
        try this.poolBuy{gas: POOL_GAS}(usdcMax, unbCap) returns (uint256 i, uint256 o) {
            return (i, o, true, NoSwap.NoPool);
        } catch (bytes memory reason) {
            why = NoSwap.PoolFailed;
            if (reason.length == 36 && bytes4(reason) == Refused.selector) {
                uint256 code;
                assembly ("memory-safe") {
                    code := mload(add(reason, 36))
                }
                if (code <= uint256(NoSwap.PoolFailed)) why = NoSwap(code);
            }
            return (0, 0, false, why);
        }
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

    // ─────────────────────────────────────────────────────────────── the entry bond (§33.2)

    /// @notice Advances the network bond price to the current epoch, closing each elapsed epoch in turn (R6.4): the
    ///         close reacts to that epoch's join pressure against the trailing mean, and never falls more than FALL_BPS
    ///         below its open. A write pays for the epochs since the last; a long quiet run has decayed the price to the
    ///         floor, so past MAX_CATCHUP it snaps there rather than loop unboundedly.
    function _accrue() private {
        uint64 e = epoch();
        if (e <= _pricedEpoch) return;
        uint64 gap = e - _pricedEpoch;
        if (gap > MAX_CATCHUP) {
            bondPrice = bondFloor;
            _jWindowSum = 0;
            _jWindowCount = 0;
            _joinsThisEpoch = 0;
            _fraudsThisEpoch = 0;
            _pricedEpoch = e;
            emit BondPriceClosed(e - 1, bondFloor);
            return;
        }
        for (uint64 i; i < gap; ++i) {
            uint256 jbar = _jbar();
            uint256 close =
                Bond.closePrice(bondFloor, ALPHA_BPS, FALL_BPS, bondPrice, _joinsThisEpoch, _fraudsThisEpoch, jbar);
            _pushWindow(Bond.joinPressure(_joinsThisEpoch, _fraudsThisEpoch));
            bondPrice = close;
            _closeAt[_pricedEpoch] = close;
            emit BondPriceClosed(_pricedEpoch, close);
            _pricedEpoch += 1;
            _joinsThisEpoch = 0;
            _fraudsThisEpoch = 0;
        }
    }

    /// @dev The trailing mean join rate J̄, floored at MIN_MEAN_JOINS (§33.2).
    function _jbar() private view returns (uint256) {
        uint256 n = _jWindowCount < JOIN_WINDOW ? _jWindowCount : JOIN_WINDOW;
        uint256 mean = n == 0 ? 0 : _jWindowSum / n;
        return Bond.jbarOf(MIN_MEAN_JOINS, mean);
    }

    /// @dev Folds one closed epoch's join pressure into the trailing window.
    function _pushWindow(uint256 j) private {
        uint256 idx = _jWindowCount % JOIN_WINDOW;
        if (_jWindowCount >= JOIN_WINDOW) _jWindowSum -= _jWindow[idx];
        _jWindow[idx] = j;
        _jWindowSum += j;
        _jWindowCount += 1;
    }

    /// @notice Posts UNB into the caller's bond (R6.8, R6.23). The UNB may come from any address; once posted it is the
    ///         wallet's alone. Listing needs none up front — the bond also fills from withheld claims (R6.9).
    function postBond(uint256 amount) external nonReentrant {
        if (amount == 0) revert ZeroAmount();
        _fill(msg.sender, msg.sender, amount);
    }

    /// @dev Fills `who`'s bond with `amount` UNB drawn from `from`.
    function _fill(address who, address from, uint256 amount) private {
        _accrue();
        _foldBase(who);
        _bond[who].filled += amount;
        _track(who);
        unb.safeTransferFrom(from, address(this), amount);
        emit BondFilled(who, amount, _bond[who].filled);
    }

    /// @notice Only `bounties`: fills `who`'s bond with `amount` UNB drawn from them (a builder's part, R8.10, or the
    ///         stake a poster keeps on the route, R8.27), then, when `to` is set, assigns it to route `to` as bounty stake.
    ///         With `from` set instead, `from` failed: `who`'s bounty stake still on it comes off, out of its bond, back to
    ///         the bounties as a bounty stake again (R8.5). Returns the stake put on `to`, or the UNB sent back.
    function bounty(address who, uint256 amount, bytes32 from, bytes32 to) external returns (uint256) {
        if (msg.sender != bounties) revert NotAuthorized();
        if (from != 0) {
            uint256 off = stakes.bounty(who, from, 0, 0, 0);
            _accrue();
            _foldBase(who);
            BondState storage b = _bond[who];
            if (off > b.filled) off = b.filled;
            b.filled -= off;
            if (off != 0) unb.safeTransfer(msg.sender, off);
            return off;
        }
        if (amount != 0) _fill(who, msg.sender, amount);
        return to == 0 ? 0 : stakes.bounty(who, 0, to, amount, _bond[who].filled);
    }

    /// @notice Starts taking bond above the base price out; it waits unbondEpochs (R6.14). Only bond over both the base
    ///         price and the stake assigned to routes is taken this way: take stake off routes first (`unstakeFrom`), and
    ///         to take the rest, leave.
    function requestUnbond(uint256 amount) external {
        _accrue();
        _foldBase(msg.sender);
        BondState storage b = _bond[msg.sender];
        uint256 keep = b.base;
        uint256 assigned = stakes.assigned(msg.sender);
        if (assigned > keep) keep = assigned;
        // Delegated UNB counts toward what stays (R6.30); only the wallet's own UNB unbonds.
        uint256 all = b.filled + stakes.delegated(msg.sender);
        uint256 excess = all > keep ? all - keep : 0;
        if (amount == 0 || amount > excess || amount > b.filled) revert AboveFilled();
        b.filled -= amount;
        b.unbonding += amount;
        b.unbondAt = epoch() + unbondEpochs;
        emit UnbondRequested(msg.sender, amount, b.unbondAt);
    }

    /// @notice The caller leaves the network (R6.14). Its entries leave the live set, all at once, and its whole filled
    ///         bond, posted and withheld alike, starts unbonding with whatever was unbonding already: all of it returns
    ///         `unbondEpochs` from now, whatever its base price. Claims still vesting go on vesting
    ///         and vested ones stay withdrawable. Nothing of its join stays: listing again is a new join, at the price
    ///         of that epoch (R6.10). The bond waits longer than any claim vests, so a fraud proof made late still finds
    ///         it (R6.16). Stake still counting on a route, or frozen by a proof, must be taken off first (`unstakeFrom`),
    ///         so what it earned there until then stays its own (`StakeAssigned`). Stake taken off and still cooling may
    ///         stay (R6.24): it cools for `unbondEpochs` from when it was taken off, so it is free no later than the bond
    ///         comes back, and a proof about its route reaches it in the bond's unbonding until then.
    function leave() external {
        _accrue();
        _foldBase(msg.sender);
        BondState storage b = _bond[msg.sender];
        if (!b.joined && b.filled == 0) revert NotJoined();
        if (stakes.assigned(msg.sender) != stakes.cooling(msg.sender)) revert StakeAssigned();
        uint256 out = b.filled;
        b.filled = 0;
        b.unbonding += out;
        b.unbondAt = epoch() + unbondEpochs;
        b.joined = false;
        b.left = true;
        b.tenure += 1;
        b.base = 0;
        b.joinedEpoch = 0;
        b.baseEpoch = 0;
        b.atBase = 0;
        emit Left(msg.sender, out, b.unbondAt);
    }

    /// @notice Returns finished unbonding bond to the caller.
    function unbond() external nonReentrant {
        BondState storage b = _bond[msg.sender];
        uint256 amount = b.unbonding;
        if (amount == 0) revert NothingPending();
        if (epoch() < b.unbondAt) revert TooEarly();
        b.unbonding = 0;
        b.unbondAt = 0;
        unb.safeTransfer(msg.sender, amount);
        emit Unbonded(msg.sender, amount);
    }

    /// @notice A wallet's bond: `filled` UNB posted and withheld, its base price (what withholding fills it to, R6.8),
    ///         how much of it is assigned to routes (R6.24), any unbonding, and whether it has left (R6.14) and not
    ///         listed since. A wallet that left has no base, and its bond is in `unbonding` until `unbondAt`.
    function bondOf(address identity)
        external
        view
        returns (
            uint256 filled,
            uint256 base,
            uint256 assigned,
            uint64 joinedEpoch,
            uint256 unbonding,
            uint64 unbondAt,
            bool left
        )
    {
        BondState storage b = _bond[identity];
        return (b.filled, b.base, stakes.assigned(identity), b.joinedEpoch, b.unbonding, b.unbondAt, b.left);
    }

    /// @notice The price a wallet joining right now would pay (R6.5), with the network price caught up in view.
    function joinPriceNow() public view returns (uint256) {
        (uint256 price, uint256 jbar) = _priceNow();
        return Bond.joinPrice(bondFloor, ALPHA_BPS, price, _joinsThisEpoch + 1, _fraudsThisEpoch, jbar);
    }

    /// @dev The network price and trailing mean as of the current epoch, read-only (mirrors `_accrue`).
    function _priceNow() private view returns (uint256 price, uint256 jbar) {
        price = bondPrice;
        uint64 e = epoch();
        if (e <= _pricedEpoch) return (price, _jbar());
        uint64 gap = e - _pricedEpoch;
        if (gap > MAX_CATCHUP) return (bondFloor, Bond.jbarOf(MIN_MEAN_JOINS, 0));
        // Replay the closes over a scratch copy of the window.
        uint256 sum = _jWindowSum;
        uint64 count = _jWindowCount;
        uint256 joins = _joinsThisEpoch;
        uint256 frauds = _fraudsThisEpoch;
        for (uint64 i; i < gap; ++i) {
            uint256 n = count < JOIN_WINDOW ? count : JOIN_WINDOW;
            uint256 jb = Bond.jbarOf(MIN_MEAN_JOINS, n == 0 ? 0 : sum / n);
            price = Bond.closePrice(bondFloor, ALPHA_BPS, FALL_BPS, price, joins, frauds, jb);
            uint256 j = Bond.joinPressure(joins, frauds);
            if (count >= JOIN_WINDOW) sum -= _jWindow[count % JOIN_WINDOW];
            sum += j;
            count += 1;
            joins = 0;
            frauds = 0;
        }
        uint256 nn = count < JOIN_WINDOW ? count : JOIN_WINDOW;
        jbar = Bond.jbarOf(MIN_MEAN_JOINS, nn == 0 ? 0 : sum / nn);
    }

    /// @dev Folds a joined wallet's base price down to the lowest close since it joined (R6.10): a price rise leaves it,
    ///      a fall lowers it, so a wave's price lands on the wave and never raises what an existing wallet fills. Run
    ///      after `_accrue`, so the closes are stored and `_pricedEpoch` is current.
    ///      A fall that brings the base to the wallet's filled bond or under starts its time at base from the epoch
    ///      that close opened (R6.34), however late the fold; past MAX_CATCHUP, whose closes aren't kept, from now.
    function _foldBase(address a) private {
        BondState storage b = _bond[a];
        if (!b.joined || b.baseEpoch >= _pricedEpoch) return;
        uint256 base = bondFloor; // a long span of closes has reached the floor
        if (_pricedEpoch - b.baseEpoch <= MAX_CATCHUP) {
            base = b.base;
            uint256 sa; // S_a, read once, at the first fall that needs it
            for (uint64 ep = b.baseEpoch; ep < _pricedEpoch; ++ep) {
                uint256 c = _closeAt[ep];
                if (c != 0 && c < base) {
                    base = c;
                    // At base from the epoch after this close.
                    if (b.atBase == 0) {
                        if (sa == 0) sa = _sOf(a, b) + 1;
                        if (sa > c) b.atBase = ep + 2;
                    }
                }
            }
        } else if (b.atBase == 0 && _sOf(a, b) >= base) {
            b.atBase = _pricedEpoch + 1;
        }
        b.base = base;
        b.baseEpoch = _pricedEpoch;
    }

    /// @dev S_a: the wallet's filled bond, own and delegated (R6.30).
    function _sOf(address a, BondState storage b) private view returns (uint256) {
        return b.filled + stakes.delegated(a);
    }

    /// @dev Starts or ends the wallet's time at base when S_a crosses B_a (R6.34). Run after every write that moves its
    ///      filled bond, its delegated UNB or its base, so `atBase` is exact.
    function _track(address a) private {
        BondState storage b = _bond[a];
        if (b.joined && _sOf(a, b) >= b.base) {
            if (b.atBase == 0) b.atBase = epoch() + 1;
            // A join presses on the price only once its bond is posted (R6.10): a free join moves nothing.
            if (!b.counted) {
                b.counted = true;
                _joinsThisEpoch += 1;
            }
        } else if (b.atBase != 0) {
            b.atBase = 0;
        }
    }

    /// @notice Brings `wallet`'s base and its time at base up to now. Anyone may; the route stakes call it when the UNB
    ///         delegated to the wallet moves.
    function track(address wallet) external {
        _accrue();
        _foldBase(wallet);
        _track(wallet);
    }

    /// @notice For R6.34's juror rule: the epoch since which `wallet`'s filled bond, own and delegated, has been at
    ///         least its base price, plus one, as of its last write (zero: it isn't), and how many of its live entries
    ///         serve `route`.
    function jurorOf(address wallet, bytes32 route) external view returns (uint64 atBase, uint256 entriesOn) {
        BondState storage b = _bond[wallet];
        return (b.atBase, _onRoute[_routeKey(wallet, route)]);
    }

    function _routeKey(address who, bytes32 route) private view returns (bytes32) {
        return keccak256(abi.encode(who, route, _bond[who].tenure));
    }

    /// @dev Counts an entry of `who`'s on `route` coming live (`up`) or ending, in its tenure now.
    function _count(address who, bytes32 route, bool up) private {
        bytes32 k = _routeKey(who, route);
        if (up) ++_onRoute[k];
        else --_onRoute[k];
    }

    /// @dev Records a wallet's join the first time it lists (R6.10), and again the first time after it left (R6.14): its
    ///      base price is the join price of this epoch, counting itself. The join counts toward the pressure of the
    ///      epoch its bond first reaches that base (`_track`), so joins that never post a bond cost nothing and move
    ///      the price for nobody. A wallet that only calls or holds never joins here.
    function _join(address who) private {
        BondState storage b = _bond[who];
        if (b.joined) return;
        (uint256 price, uint256 jbar) = _priceNow();
        uint256 jp = Bond.joinPrice(bondFloor, ALPHA_BPS, price, _joinsThisEpoch + 1, _fraudsThisEpoch, jbar);
        b.base = jp;
        b.joined = true;
        b.counted = false;
        b.left = false;
        b.joinedEpoch = epoch();
        b.baseEpoch = epoch(); // fold from this epoch's close onward (R6.10)
        _track(who);
        emit Joined(who, b.joinedEpoch, jp);
    }

    /// @dev Adds an earner's USDC claim share to what the call owes it; `_settle` withholds and vests it once per call.
    function _earn(address who, uint256 amount, Owed memory o) private {
        // Fold the base to the lowest close since joining (R6.10) before withholding reads it.
        _foldBase(who);
        for (uint256 i; i < o.n; ++i) {
            if (o.who[i] == who) {
                o.usdc[i] += amount;
                return;
            }
        }
        o.who[o.n] = who;
        o.usdc[o.n] = amount;
        o.n += 1;
    }

    /// @dev A ledger for one call with room for `earners` distinct earners.
    function _owed(uint256 earners) private pure returns (Owed memory o) {
        o.who = new address[](earners);
        o.usdc = new uint256[](earners);
    }

    /// @dev Settles what a call owes: each earner's share, withheld from and vested once, then the burn share, into
    ///      the burn buffer (R4.6). A claim never swaps to burn.
    function _settle(Owed memory o) private {
        for (uint256 i; i < o.n; ++i) {
            _withhold(o.who[i], o.usdc[i]);
        }
        if (o.burn != 0) {
            uint256 buffer = burnBuffer + o.burn;
            burnBuffer = buffer;
            emit BurnBuffered(o.burn, buffer);
        }
    }

    /// @dev Withholds part of an earner's claim `c` into its bond while it is short of its base price (R6.8, R6.9): up
    ///      to half of `c`, swapped for UNB through the pool, never more USDC than the shortfall `B_a − S_a` costs at the
    ///      swap's quote. The bond grows by the UNB bought. The rest vests (§33). Paid plus withheld is `c`, and at
    ///      least half is paid. Summed over a call's lines, this withholds at least what claiming them one by one would:
    ///      the half of a sum is at least the sum of the halves.
    function _withhold(address who, uint256 c) private {
        BondState storage b = _bond[who];
        uint256 t = b.base;
        uint256 half = c * Bond.WITHHOLD_BPS / Bond.BPS;
        uint256 w;
        // Delegated UNB counts in S_a (R6.30), read only while the wallet's own bond is short.
        uint256 s = b.filled;
        if (t > s) s += stakes.delegated(who);
        if (t > s && half != 0) {
            (uint256 usdcIn, uint256 got, bool ok, NoSwap why) = _tryBuy(half, t - s);
            if (ok) {
                w = usdcIn;
                b.filled += got;
                _track(who);
                emit BondWithheld(who, usdcIn, got, b.filled);
            } else {
                emit WithholdSkipped(who, c, why);
            }
        }
        if (c > w) _vest(who, c - w);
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
        (usdcIn, unbBurned) = this.poolBuy(buffer - reimbursed, type(uint256).max);
        unchecked {
            // The swap sold at most `buffer - reimbursed`, so this never underflows.
            buffer -= usdcIn + reimbursed;
        }
        burnBuffer = buffer;
        _burnUnb(unbBurned);
        if (reimbursed != 0) usdc.safeTransfer(msg.sender, reimbursed);
        emit BurnBatched(e, msg.sender, usdcIn, unbBurned, reimbursed, buffer);
    }

    // ─────────────────────────────────────────────────────────────── listing

    /// @notice Credits an entry to the contributor of the earliest listing of its content shown to `listings` (R2.18),
    ///         for the site that listing names, in place of whoever held it: `listings` judges which listing is
    ///         earliest, and any listing shown outranks a `listEntry`. Moving an entry to another contributor makes it
    ///         live under that contributor, who joins the network here if it hasn't (R6.10: the chain first learns of its
    ///         listing now). The contributor already holding it keeps its entry as it was, live or delisted, so showing
    ///         one of its listings never undoes its own delisting.
    ///         `route` is the key of the route the listing names (`Listings.routeKeyOf`), whose pool the entry's lines feed;
    ///         it is set when the entry moves to a new contributor.
    function creditEntry(bytes32 entryId, address contributor, bytes32 domainHash, bytes32 route) external {
        if (msg.sender != address(listings)) revert NotAuthorized();
        Entry storage e = _entries[entryId];
        if (e.contributor != contributor) {
            if (_isLive(e)) _count(e.contributor, _routeOf(e, entryId), false);
            _list(e, contributor);
            e.route = route;
            _count(contributor, route, true);
        }
        e.domainHash = domainHash;
    }

    /// @dev Makes `who` an entry's contributor and the entry live under its tenure now, joining it if it hasn't. An entry
    ///      that moves to another contributor serves the route `creditEntry` names from then on.
    function _list(Entry storage e, address who) private {
        _accrue();
        _join(who);
        e.contributor = who;
        e.live = true;
        e.tenure = _bond[who].tenure;
    }

    /// @notice Sets the caller's detail fee in USDC, for every entry it contributes at once.
    ///         Vouchers carry their own amounts; this is the published price clients charge at.
    function setFee(uint256 fee) external {
        feeOf[msg.sender] = fee;
        emit FeeSet(msg.sender, fee);
    }

    /// @notice Puts the caller's own entry back in the live set after it delisted it or left (R2.16: republishing
    ///         restores a withdrawn listing). A wallet that left joins again here, at this epoch's price (R6.10). An entry
    ///         is first listed by the claim that shows its signed listing (`listings`); nothing else writes one.
    function relistEntry(bytes32 entryId) external {
        Entry storage e = _entries[entryId];
        if (e.contributor != msg.sender) revert NotContributor();
        if (_isLive(e)) revert EntryNotLive();
        _list(e, msg.sender);
        _count(msg.sender, _routeOf(e, entryId), true);
    }

    /// @notice Takes the entry out of the live set. Its one bond stands behind every entry, so delisting unbonds
    ///         nothing on its own. Lines already signed for it stay claimable.
    function delistEntry(bytes32 entryId) external {
        Entry storage e = _entries[entryId];
        if (e.contributor != msg.sender) revert NotContributor();
        if (!_isLive(e)) revert EntryNotLive();
        e.live = false;
        _count(msg.sender, _routeOf(e, entryId), false);
        emit EntryDelisted(entryId, msg.sender, 0);
    }

    /// @dev Whether an entry is in the live set: listed, not delisted, and its contributor hasn't left since.
    function _isLive(Entry storage e) private view returns (bool) {
        return e.live && e.tenure == _bond[e.contributor].tenure;
    }

    function entry(bytes32 entryId)
        external
        view
        returns (address contributor, bytes32 domainHash, uint256 fee, bool live)
    {
        Entry storage e = _entries[entryId];
        return (e.contributor, e.domainHash, feeOf[e.contributor], _isLive(e));
    }

    /// @notice The route an entry serves, whose pool its lines feed and whose verifiers they check (R6.25, R6.27).
    function entryRoute(bytes32 entryId) external view returns (bytes32) {
        return _routeOf(_entries[entryId], entryId);
    }

    function _routeOf(Entry storage e, bytes32 entryId) private view returns (bytes32 route) {
        route = e.route;
        if (route == 0) route = entryId;
    }


    // ─────────────────────────────────────────────────────────────── the route pools (R6.24 to R6.27)

    /// @notice Collects what the caller's stake earned from `route`'s pool, as a claim of its own (R6.26): withheld into
    ///         its bond while short of its base price, like any claim, and the rest vesting over VEST_EPOCHS, where a
    ///         fraud proof could still take it. Pool earnings are not detail fees: no payer record or capacity counts
    ///         them.
    ///         A key that is a wallet's address collects the caller's earnings as a delegator to that wallet (R6.30).
    ///         While the caller is marked (R6.33) its pool earnings are burned instead: they join the burn buffer.
    function collectPool(bytes32 route) external nonReentrant returns (uint256 amount) {
        uint256 burn;
        (amount, burn) = stakes.collect(route, msg.sender);
        burnBuffer += burn;
        _accrue();
        _foldBase(msg.sender);
        _withhold(msg.sender, amount);
        emit PoolCollected(msg.sender, route, amount);
    }

    /// @notice A forfeit (R6.16, R6.31), only from the route stakes, which judge it. With a `reporter`, a fraud proof
    ///         against `who`: its whole bond, filled and still unbonding, and every claim still vesting are forfeited;
    ///         its entries stop being live; the reporter is paid `REPORTER_BPS` of the bond in UNB (R6.32) and the rest
    ///         is burned. Without one, `amount` of `who`'s bond backed a route proven fraudulent and is burned. `usdcBurn`
    ///         more joins the burn buffer: pool earnings the forfeit took.
    function forfeit(address who, uint256 amount, address reporter, uint256 usdcBurn) external {
        if (msg.sender != address(stakes)) revert NotAuthorized();
        BondState storage b = _bond[who];
        uint256 u = b.unbonding;
        bool waiting = epoch() < b.unbondAt;
        if (reporter != address(0)) {
            _accrue();
            _fraudsThisEpoch += 1;
            amount = b.filled + (waiting ? u : 0);
            b.joined = false;
            b.left = true;
            b.tenure += 1;
            b.base = 0;
            Vest[VEST_EPOCHS] storage vs = _vesting[who];
            for (uint256 i; i < VEST_EPOCHS; ++i) {
                if (vs[i].epoch + VEST_EPOCHS > epoch()) {
                    usdcBurn += vs[i].amount;
                    vs[i].amount = 0;
                }
            }
        }
        uint256 f = amount < b.filled ? amount : b.filled;
        b.filled -= f;
        uint256 rest = amount - f;
        if (!waiting || rest > u) rest = waiting ? u : 0;
        b.unbonding = u - rest;
        _track(who);
        amount = f + rest;
        uint256 paid = reporter == address(0) ? 0 : amount * REPORTER_BPS / Bond.BPS;
        if (paid != 0) unb.safeTransfer(reporter, paid);
        _burnUnb(amount - paid);
        burnBuffer += usdcBurn;
        emit Forfeited(who, amount, reporter, paid);
    }

    function _burnUnb(uint256 amount) private {
        try IBurnable(address(unb)).burn(amount) {}
        catch {
            unb.safeTransfer(BURN, amount);
        }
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
                        line.index, line.entryId, line.amount, line.passed, keccak256(abi.encodePacked(line.holders))
                    )
                )
            )
        );
    }

    /// @notice Claims passed receipt lines, one or many in one transaction, so a claim's write cost stays below what it
    ///         pays (§27.8). All or nothing. A voucher repeated on consecutive items is checked once. Anyone may submit;
    ///         payees are paid wherever the lines say, never to the submitter.
    /// @dev The one way to claim: a single line is a batch of one. A second entry point for one line would carry its own
    ///      copy of the claim's code, and the contract must stay within EIP-170's 24,576 bytes.
    function claimBatch(
        Voucher[] calldata vs,
        bytes[] calldata agentSigs,
        Line[] calldata lines,
        bytes32[][] calldata proofs
    ) external nonReentrant {
        uint256 n = vs.length;
        if (agentSigs.length != n || lines.length != n || proofs.length != n) revert LengthMismatch();
        // Each line pays its contributor and at most each of its holders.
        uint256 earners = n;
        for (uint256 i; i < n; ++i) {
            earners += lines[i].holders.length;
        }
        Owed memory o = _owed(earners);
        bytes32 last;
        for (uint256 i; i < n; ++i) {
            bytes32 d = voucherDigest(vs[i]);
            if (d != last) {
                _verify(vs[i], agentSigs[i]);
                last = d;
            }
            _claim(vs[i], lines[i], proofs[i], o);
        }
        _settle(o);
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

    function _claim(Voucher calldata v, Line calldata line, bytes32[] calldata proof, Owed memory o) private {
        _accrue();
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

        // The whole deposit backs signed vouchers, pending withdrawals included: that is what the withdrawal delay is
        // for.
        Account storage a = _accounts[v.payer];
        if (amount > a.balance) revert InsufficientDeposit();
        a.balance -= amount;
        if (a.pending > a.balance) a.pending = a.balance;

        uint256 platformCut = amount * PLATFORM_PCT / 100;
        if (platformCut != 0 && !usdc.trySafeTransfer(platform, platformCut)) platformOwed += platformCut;
        uint256 toContributor;
        uint256 paid; // the site's share and the servers'
        uint256 pool; // the contributor share's pool part
        address checker = contributor; // whom the line checks the route for: nobody, unless another identity paid
        if (e.domainHash == 0) {
            // A skill: its listing names no site (`Listings`). Its author takes 90%, the platform 5%, and the burn the
            // rest (R4.9); nothing to a site's escrow (R4.13), a server or a route's pool (R4.10). The route stakes still
            // see the line, which pools nothing and checks nothing, so a skill a proof took down is paid nothing
            // (R6.15 (c), R6.36).
            toContributor = amount * SKILL_AUTHOR_PCT / 100;
        } else {
            // The site's share accrues to its domain's escrow, or, once the domain's wallet is proven or bound and its
            // wait is over, is paid to that wallet directly (`Domains.payee`, R4.14, R4.15). A wallet the transfer
            // can't reach leaves it in escrow instead, so no site can stop a claim.
            uint256 site = amount * SITE_PCT / 100;
            address to = domains.payee(e.domainHash);
            if (site == 0 || to == address(0) || !usdc.trySafeTransfer(to, site)) escrow[e.domainHash] += site;
            paid = site + _payHolders(v, line.holders, amount * HOLDERS_PCT / 100, o);
            // The contributor share splits between the serving entry and its route's pool (R6.25): the pool takes its
            // 30% only while stake counts on the route, and otherwise the entry is paid it too. A passed line may be a
            // check on the route for the entry's contributor and for the payer (R6.27, R6.29), whoever submits it; the
            // route stakes judge. A failed line past the cap pays the same way but is never a check (R6.27): it goes to
            // the books as the contributor's own.
            toContributor = amount * CONTRIB_PCT / 100;
            pool = Bond.poolPart(toContributor);
            // A line that pays nothing, or less than the contributor's fee, is no use of the route: it checks nothing,
            // renews no stake and counts no payer (`stakes.line`).
            if (line.passed && amount != 0 && amount >= feeOf[contributor]) checker = v.payer;
        }
        uint256 pooled = stakes.line(_routeOf(e, line.entryId), pool, contributor, checker);
        if (toContributor > pooled) _earn(contributor, toContributor - pooled, o);
        // The burn takes the remainder: the 5% burn share, the holders' share no one served, and the rounding dust,
        // so the shares always sum to the fee exactly (formal/UnbEconomy.lean, split_conserves, call_split_conserves).
        // It joins the burn buffer with the rest of the call's, once, and `burnBatch` buys UNB with it and burns that.
        o.burn += amount - paid - platformCut - toContributor;

        emit Claimed(v.payer, v.agent, line.entryId, amount, line.index, line.passed);
    }

    /// @dev Splits the serving share `share` equally among the distinct servers the line names (R4.3, R7.6). A seeder
    ///      needs no hold record to be paid (R7.3). The payer chooses the line, so a server that is the payer's own
    ///      wallet or one of its agent keys is paid nothing: naming itself never wins a payer back the share. Each
    ///      server's part is added to the call's ledger `o`, withheld and vested once with the rest (`_settle`).
    ///      Returns what was paid; the caller burns the rest with the burn share.
    function _payHolders(Voucher calldata v, address[] calldata holders, uint256 share, Owed memory o)
        private
        returns (uint256 paid)
    {
        uint256 n = holders.length;
        if (share == 0 || n == 0) return 0;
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
            _earn(q[j], each, o);
        }
        return each * m;
    }

    // ─────────────────────────────────────────────────────────────── vesting (§33)

    /// @dev Adds a claim to this epoch's bucket. A slot still holding an older epoch's bucket holds one that has
    ///      vested (it is a multiple of VEST_EPOCHS epochs old), which moves to `_matured` before the slot is reused.
    function _vest(address who, uint256 amount) private {
        uint64 e = epoch();
        Vest storage b = _vesting[who][e % VEST_EPOCHS];
        if (b.epoch != e) {
            if (b.amount != 0) _matured[who] += b.amount;
            b.epoch = e;
            b.amount = amount;
        } else {
            b.amount += amount;
        }
        emit Vesting(who, e, amount);
    }

    /// @notice Withdraws every claim that has vested (`VEST_EPOCHS` epochs after it was made). Unvested claims stay,
    ///         still clawable by a fraud proof. Walks VEST_EPOCHS buckets, however many claims the earner had.
    function withdrawVested() external nonReentrant returns (uint256 paid) {
        Vest[VEST_EPOCHS] storage vs = _vesting[msg.sender];
        uint64 nowEpoch = epoch();
        paid = _matured[msg.sender];
        _matured[msg.sender] = 0;
        for (uint256 i; i < VEST_EPOCHS; ++i) {
            Vest storage b = vs[i];
            if (b.amount != 0 && b.epoch + VEST_EPOCHS <= nowEpoch) {
                paid += b.amount;
                b.amount = 0;
            }
        }
        if (paid == 0) revert NothingVested();
        usdc.safeTransfer(msg.sender, paid);
        emit VestedWithdrawn(msg.sender, paid);
    }

    /// @notice What `who` can withdraw now: claims that have vested.
    function vestedOf(address who) external view returns (uint256 total) {
        Vest[VEST_EPOCHS] storage vs = _vesting[who];
        uint64 nowEpoch = epoch();
        total = _matured[who];
        for (uint256 i; i < VEST_EPOCHS; ++i) {
            if (vs[i].epoch + VEST_EPOCHS <= nowEpoch) total += vs[i].amount;
        }
    }

    /// @notice What `who` has still vesting: not yet withdrawable, and clawable by a fraud proof.
    function vestingOf(address who) external view returns (uint256 total) {
        Vest[VEST_EPOCHS] storage vs = _vesting[who];
        uint64 nowEpoch = epoch();
        for (uint256 i; i < VEST_EPOCHS; ++i) {
            if (vs[i].epoch + VEST_EPOCHS > nowEpoch) total += vs[i].amount;
        }
    }
}
