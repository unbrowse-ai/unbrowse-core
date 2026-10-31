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
import {IUnbPool} from "./IUnbPool.sol";
import {FixedDNSSEC} from "./dnssec/FixedDNSSEC.sol";
import {Listings, IIdentityRegistry} from "./Listings.sol";

/// @dev A token that can burn its holder's own balance. UNB is burned this way when it can be; one without `burn` is
///      sent to the burn address instead.
interface IBurnable {
    function burn(uint256 amount) external;
}

/// @title Unbrowse Settlement, the lean design (spec §27)
/// @notice Deposits, agent keys, one entry bond per wallet, listings, holdings and direct claims. There are no
///         epochs to post: each payee claims a passed receipt line with its Merkle proof and
///         the agent's voucher signature, and is paid from the payer's deposit at once.
/// @dev Stake gates capacity, never earnings (§24.1, §6): the bond is an anti-sybil entry fee, network-priced by the
///      join rate (§6.2), that earns nothing and buys no capacity. It fills from zero via withholding (§6.3), its
///      target follows a wallet's fee share φ̄ (R6.22), and it unbonds over a delay. A wallet may leave at any time
///      (R6.14): its entries leave the live set and its whole bond unbonds. The epoch is only a clock.
///
///      Nothing here has an owner or an admin (R10.3, R1.10): every address is fixed at construction and no function
///      is callable only by one party. The two currencies meet only in the pool named at construction (R9.27): the
///      withheld part of a claim buys UNB there for the bond (R6.8), and the burn buffer buys UNB there to burn (R4.6).
///      A claim never waits on the pool: when a swap can't be made, the claim is paid in full, and an event says why.
///      The burn share never swaps at a claim: it joins the burn buffer, which anyone may have `burnBatch` swap once an
///      epoch, a capped share of the pool's USDC at a time; a batch that can't swap reverts, so nothing moves and the
///      buffer waits. USDC is never sent to the burn address.
///
///      A site claims its domain's escrow by proving, with DNSSEC, a TXT record at `_unbrowse.<domain>` that names its
///      wallet (R4.14). The proof is checked by a verifier this contract makes in its own constructor, ENS's DNSSEC
///      oracle with its algorithms fixed and no owner (`FixedDNSSEC`), and the record is read here.
///
///      A payer's fee credit (`grantCredit`, R9.21, R9.22) is at most 0.50 USDC for its life, put in by someone else;
///      no deposit is asked first (the sponsor checks one sign-up per person off chain, R9.17). A line marked as paid
///      from credit draws on that credit alone and pays nobody (R3.35): its USDC goes to the platform, never back to
///      whoever granted it, so a wallet that grants itself credit only hands its USDC over. Credit never leaves any
///      other way.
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

    /// @notice A running voucher, signed by the agent key. `cumulative` only grows within an
    ///         epoch and `receiptsRoot` covers every receipt line so far, so the latest voucher
    ///         proves every line before it.
    struct Voucher {
        address payer;
        address agent;
        uint64 epoch;
        uint256 cumulative;
        bytes32 receiptsRoot;
    }

    /// @notice One receipt line. `holders` are the nodes that served the use (R3.14 `server`, §27.8 servedBy).
    ///         `credit` marks a line paid from the payer's fee credit (R3.14 `credit`): it draws on the credit alone and
    ///         pays nobody (R3.35), so a server knows when it serves whether it will be paid, and MAY decline (R9.22).
    struct Line {
        uint256 index;
        bytes32 entryId;
        uint256 amount;
        bool passed;
        address[] holders;
        bool credit;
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
        uint256 unbonding;
        uint64 unbondAt;
    }

    /// @notice A listed entry. It is live while `live` holds and its contributor hasn't left since it was listed
    ///         (`tenure` is the contributor's tenure then), so leaving takes every entry out at once, however many.
    struct Entry {
        address contributor;
        bool live;
        uint32 tenure;
        bytes32 domainHash;
    }

    /// @notice A domain's proven wallet (R4.14): the wallet its `_unbrowse` TXT record named, the epoch that proof
    ///         was first accepted for that wallet, and the signature's inception, so only a newer proof replaces it.
    struct Site {
        address wallet;
        uint64 since;
        uint32 inception;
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

    bytes32 public constant VOUCHER_TYPEHASH =
        keccak256("Voucher(address payer,address agent,uint64 epoch,uint256 cumulative,bytes32 receiptsRoot)");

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
    /// @notice The relayer margin m over the gas a write's sender paid (R1.7, `relay.margin`, 10%). `burnBatch` repays
    ///         its caller at it: W = g·(1 + m).
    uint256 private constant RELAY_MARGIN_BPS = 1000;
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
    uint256 private constant SHARE_MULTIPLE_BPS = 10000; // m (R6.22); the φ̄ fee-share target lands in a later step
    /// @notice A prolonged-quiet price catch-up closes at most this many epochs in one write; past it the price has
    ///         long since decayed to the floor, so it snaps there (§6 informative: quiet sits at the floor).
    uint64 private constant MAX_CATCHUP = 120;

    // Domain proofs (R4.14). A site names its wallet in a TXT record at `_unbrowse.<domain>`, one of whose strings is
    // `wallet=0x` and the wallet's 40 hex digits.
    bytes4 private constant VERIFY_RRSET = bytes4(keccak256("verifyRRSet((bytes,bytes)[])"));
    bytes private constant RECORD_LABEL = "\x09_unbrowse";
    bytes9 private constant WALLET_KEY = "wallet=0x";
    uint256 private constant TXT_IN = 0x00100001; // a record's type, TXT (16), and class, IN (1)

    // ─────────────────────────────────────────────────────────────── state

    /// @notice The fee currency: USDC (spec §41). Deposits, claims and the split settle in it.
    IERC20 public immutable usdc;
    /// @notice The bond currency: UNB (spec §41). One bond per wallet stands behind all it lists; no per-route pledge.
    IERC20 public immutable unb;
    uint64 public immutable epochLength;
    /// @notice The entry bond's floor and opening price, in UNB (§49.1). The floor is the least a wallet's target can
    ///         be; the opening price is where the network price starts and sits when joins are quiet.
    uint256 public immutable bondFloor;
    uint256 public immutable bondOpen;
    /// @notice Stake leaving a bond waits this many epochs; it must exceed VEST_EPOCHS so a late fraud still finds it.
    uint64 public immutable unbondEpochs;
    /// @notice The platform share's recipient (spec §47.2). It has no other role: no function is its alone (R1.10).
    address public immutable platform;
    /// @notice The UNB/USDC pool every swap goes through (R9.27), fixed at construction like every other address here
    ///         (R10.3); zero means none, and then nothing is swapped. Its pair is this contract's own USDC and UNB.
    IUnbPool public immutable pool;
    /// @notice The DNSSEC verifier domain proofs are checked by (R4.14): ENS's DNSSEC oracle, made by this contract's
    ///         constructor, so its code is part of this contract's, with its algorithms and digests fixed and no owner
    ///         left to change them. Its trust anchors, the root's DS records, are its `anchors()`.
    address public immutable dnssec;
    /// @notice How many epochs after a domain's wallet is proven its escrow is released to it and its later shares are
    ///         paid to it directly (R4.14, `escrow.wait`, OPEN in the spec; the node deploys with 14).
    uint64 public immutable escrowWait;
    /// @notice The most fee credit one payer may be granted over its life (R9.21, `onboarding.credit_per_signup`):
    ///         0.50 USDC, in this deployment's USDC. It bounds what a sponsor's mistake could hand one payer.
    uint256 public immutable creditCap;
    /// @notice Where listings shown at first claim are checked and credited (R2.14 to R2.18). Made by this contract's
    ///         constructor; the only caller of `creditEntry`.
    Listings public immutable listings;
    /// @notice Burn shares in USDC waiting to be swapped for UNB and burned (R4.6): each claim adds its share, and
    ///         `burnBatch` spends it, once an epoch. It is part of the USDC this contract owes.
    uint256 public burnBuffer;
    /// @notice The first epoch `burnBatch` may swap in: the last batch's epoch plus one, so zero means none yet.
    uint256 public nextBurnEpoch;
    /// @dev The gas a transaction pays counts in the native unit, 18 decimals (on Arc the gas is USDC); this divides it
    ///      into the USDC token's own units.
    uint256 private immutable _gasPerUsdcUnit;

    mapping(address => Account) private _accounts;
    /// @dev payer => fee credit unspent: USDC granted to it that only credit lines can spend (`grantCredit`).
    mapping(address => uint256) private _credit;
    /// @dev payer => all the credit it was ever granted, which the cap bounds.
    mapping(address => uint256) private _granted;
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

    // The φ̄ fee-share target (R6.22). A wallet's target rises above its base when its clean fees φ_a are above the
    // clean fees per filled bond φ̄. φ_a is the wallet's claims over the last VEST_EPOCHS, in a per-wallet ring.
    // φ̄ = Σφ_b / Σ fillWeight(S_b,B_b) over the wallets with any φ (the "earners"), kept as running aggregates and
    // snapshotted at each epoch close (R6.22: the target reads φ̄ of the last close). The aggregates fold a dormant
    // wallet's decay in only when it is next touched, so φ̄ can run slightly high — conservative (never withholds less).
    /// @notice The clean fees per filled bond at the last epoch close, bps-scaled (`UnbShare.refFees`).
    uint256 public phiBar;
    uint256 private _totalClean; // Σ φ_b over earners
    uint256 private _totalWeight; // Σ fillWeight(S_b, B_b) over earners
    mapping(address => uint256) private _phi; // a wallet's windowed clean fees
    mapping(address => uint64) private _phiEpoch; // the epoch its φ ring was last advanced to
    mapping(address => uint256[VEST_EPOCHS]) private _phiRing; // its clean fees by epoch, over the window
    mapping(address => bool) private _inSet; // whether it is currently counted in the aggregates
    mapping(address => uint256) private _countedWeight; // the fillWeight currently added for it
    /// @notice An earner's claims waiting to vest, one bucket per epoch they were made in, in a ring of VEST_EPOCHS
    ///         slots: the slot of epoch e is e % VEST_EPOCHS. A slot is reused only VEST_EPOCHS or more epochs after its
    ///         bucket was made, when that bucket has vested, so the ring always holds every claim still vesting, by
    ///         epoch, for a fraud proof to forfeit (R6.16), and withdrawing or reading it walks VEST_EPOCHS slots however
    ///         many claims the earner had.
    mapping(address => Vest[VEST_EPOCHS]) private _vesting;
    /// @notice Vested claims folded out of the ring when their slot was reused, waiting for `withdrawVested`.
    mapping(address => uint256) private _matured;

    mapping(bytes32 => Entry) private _entries;
    /// @notice Each node's detail fee in USDC: one price for every entry it contributes.
    mapping(address => uint256) public feeOf;
    mapping(address => mapping(bytes32 => bool)) public holding;

    mapping(bytes32 => uint256) public escrow;
    /// @dev domain hash => the wallet its DNSSEC proof named (R4.14).
    mapping(bytes32 => Site) private _sites;

    /// @dev listing root => the block it was first posted in (zero: never posted).
    mapping(bytes32 => uint64) private _rootBlock;

    // ─────────────────────────────────────────────────────────────── events

    event Deposited(address indexed payer, uint256 amount);
    event WithdrawRequested(address indexed payer, uint256 amount, uint64 availableAt);
    event Withdrawn(address indexed payer, uint256 amount);
    /// @notice `from` put `amount` of USDC into `payer`'s fee credit.
    event CreditGranted(address indexed payer, address indexed from, uint256 amount);
    /// @notice A line paid from credit spent `amount` of `payer`'s credit, and that USDC went to the platform (R3.35).
    ///         It is emitted just before that line's `Claimed`, so a reader can tell a credit line, which paid nobody,
    ///         from a paid one.
    event CreditSpent(address indexed payer, uint256 amount);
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
    event EntryListed(
        bytes32 indexed entryId, address indexed contributor, string domain, string description
    );
    event FeeSet(address indexed contributor, uint256 fee);
    event EntryDelisted(bytes32 indexed entryId, address indexed contributor, uint64 releaseAt);
    event Released(address indexed identity, bytes32 indexed id, uint256 amount);
    event HoldStarted(address indexed holder, bytes32 indexed routeId);
    event HoldReleased(address indexed holder, bytes32 indexed routeId, uint64 releaseAt);
    event Claimed(
        address indexed payer, address indexed agent, bytes32 indexed entryId, uint256 amount, uint256 index
    );
    /// @notice A DNSSEC proof named `wallet` for `domain` (R4.14); its escrow is released to it from `releaseAt`.
    event DomainProven(bytes32 indexed domainHash, string domain, address indexed wallet, uint64 releaseAt);
    /// @notice `amount` of a domain's escrow was released to its proven wallet.
    event EscrowClaimed(bytes32 indexed domainHash, address indexed owner, uint256 amount);
    event RootPosted(bytes32 indexed root, address indexed poster, uint64 blockNumber);
    event Vesting(address indexed who, uint64 epoch, uint256 amount);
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
    error EntryTaken();
    error EntryNotLive();
    error UnknownEntry();
    error NotContributor();
    error AlreadyHolding();
    error NotHolding();
    error ZeroAddress();
    error DomainUnproven();
    error NotJoined();
    error OverCreditCap();
    error InsufficientCredit();
    error NotTheDomainsRecord();
    error NoWalletInRecord();
    error TwoWalletsInRecord();
    error StaleProof();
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
    error BadDomain();
    error ZeroRoot();
    error WrongPool();
    error Refused(NoSwap why);

    /// @param pool_ The UNB/USDC pool every swap goes through, for good; zero for none (then nothing is swapped).
    /// @param anchors_ The DNSSEC trust anchors domain proofs start from: the root's DS records in wire form, the IANA
    ///        root's on every network the node deploys to (`chain::ROOT_ANCHORS`).
    /// @param escrowWait_ The epochs between a domain's proof and the release of its escrow (`escrow.wait`).
    constructor(
        IERC20 usdc_,
        IERC20 unb_,
        uint64 epochLength_,
        uint256 bondFloor_,
        uint256 bondOpen_,
        uint64 unbondEpochs_,
        address platform_,
        IUnbPool pool_,
        bytes memory anchors_,
        uint64 escrowWait_,
        IIdentityRegistry identity_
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
        dnssec = address(new FixedDNSSEC(anchors_));
        escrowWait = escrowWait_;
        // 0.50 USDC in the USDC's own units (Annex A `onboarding.credit_per_signup`).
        creditCap = 10 ** usdcDecimals / 2;
        listings = new Listings(this, identity_);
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

    /// @notice The deposit net of pending withdrawals: what a line that isn't paid from credit can be drawn on. A credit
    ///         line draws on `creditOf(payer)` alone.
    function spendable(address payer) external view returns (uint256) {
        Account storage a = _accounts[payer];
        return a.balance - a.pending;
    }

    // ─────────────────────────────────────────────────────────────── fee credit (R9.21, R9.22, R3.35)

    /// @notice Puts `amount` of the caller's USDC into `payer`'s fee credit. Anyone may, for any payer, up to the cap
    ///         less all the credit it was ever granted (R9.21): spending credit makes no room for more. No deposit is
    ///         asked first; the sponsor checks one sign-up per person off chain (R9.17, R9.18). Credit pays only credit
    ///         lines, which pay nobody; their USDC goes to the platform, never back to the granter (R3.35). Nothing
    ///         else withdraws it and it can't be moved to another payer.
    function grantCredit(address payer, uint256 amount) external nonReentrant {
        if (payer == address(0)) revert ZeroAddress();
        if (amount == 0) revert ZeroAmount();
        if (amount > creditCap - _granted[payer]) revert OverCreditCap();
        _granted[payer] += amount;
        _credit[payer] += amount;
        usdc.safeTransferFrom(msg.sender, address(this), amount);
        emit CreditGranted(payer, msg.sender, amount);
    }

    /// @notice The payer's fee credit still unspent.
    function creditOf(address payer) external view returns (uint256) {
        return _credit[payer];
    }

    /// @notice How much more credit `payer` may be granted: the cap less all it was ever granted.
    function creditRoomOf(address payer) external view returns (uint256) {
        return creditCap - _granted[payer];
    }

    /// @dev Spends `amount` of `payer`'s credit for a credit line and sends it to the platform (R3.35). Not to the
    ///      granter: then any wallet could grant itself credit and fetch for free without end. The platform is the
    ///      sponsor's own side, so its money comes back to Unbrowse, and a wallet that granted itself credit has only
    ///      handed its USDC over.
    function _spendCredit(address payer, uint256 amount) private {
        uint256 c = _credit[payer];
        if (amount > c) revert InsufficientCredit();
        _credit[payer] = c - amount;
        if (amount != 0) usdc.safeTransfer(platform, amount);
        emit CreditSpent(payer, amount);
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
        _agents[msg.sender][agent] = AgentKey(capPerEpoch, expiry, false, 0);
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

    /// @notice An agent key; spentThisEpoch is what has been claimed under the current epoch's vouchers.
    function agentOf(address payer, address agent)
        external
        view
        returns (uint256 capPerEpoch, uint64 expiry, bool revoked, uint256 spentThisEpoch)
    {
        AgentKey storage k = _agents[payer][agent];
        return (k.capPerEpoch, k.expiry, k.revoked, _claimed[payer][agent][epoch()]);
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
            phiBar = Bond.refFees(_totalClean, _totalWeight);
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
        // φ̄ of the last close drives the next epoch's targets (R6.22), read from the running aggregates.
        phiBar = Bond.refFees(_totalClean, _totalWeight);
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
        _accrue();
        _foldBase(msg.sender);
        _syncPhi(msg.sender);
        _bond[msg.sender].filled += amount;
        _syncWeight(msg.sender);
        unb.safeTransferFrom(msg.sender, address(this), amount);
        emit BondFilled(msg.sender, amount, _bond[msg.sender].filled);
    }

    /// @notice Starts taking bond above the target out; it waits unbondEpochs (R6.14, R6.22). Only stake over the
    ///         target is taken this way — a wallet short of its target keeps every pick; to take the rest it leaves.
    function requestUnbond(uint256 amount) external {
        _accrue();
        _foldBase(msg.sender);
        _syncPhi(msg.sender);
        BondState storage b = _bond[msg.sender];
        uint256 t = _targetOf(msg.sender);
        uint256 excess = b.filled > t ? b.filled - t : 0;
        if (amount == 0 || amount > excess) revert AboveFilled();
        b.filled -= amount;
        _syncWeight(msg.sender);
        b.unbonding += amount;
        b.unbondAt = epoch() + unbondEpochs;
        emit UnbondRequested(msg.sender, amount, b.unbondAt);
    }

    /// @notice The caller leaves the network (R6.14). Its entries leave the live set, all at once, and its whole filled
    ///         bond, posted and withheld alike, starts unbonding with whatever was unbonding already: all of it returns
    ///         `unbondEpochs` from now, whatever the target, which no longer applies. Claims still vesting go on vesting
    ///         and vested ones stay withdrawable. Nothing of its join stays: listing again is a new join, at the price
    ///         of that epoch (R6.10). The bond waits longer than any claim vests, so a fraud proof made late still finds
    ///         it (R6.16, not built).
    function leave() external {
        _accrue();
        _foldBase(msg.sender);
        _syncPhi(msg.sender);
        BondState storage b = _bond[msg.sender];
        if (!b.joined && b.filled == 0) revert NotJoined();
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
        // Its fees leave the reference with it (R6.22): a wallet that left has no bond to weigh them against.
        _dropEarner(msg.sender);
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

    /// @notice A wallet's bond: `filled` UNB posted and withheld, its base price, its target, any unbonding, and
    ///         whether it has left (R6.14) and not listed since. A wallet that left has no base and no target, and its
    ///         bond is in `unbonding` until `unbondAt`.
    function bondOf(address identity)
        external
        view
        returns (
            uint256 filled,
            uint256 base,
            uint256 target,
            uint64 joinedEpoch,
            uint256 unbonding,
            uint64 unbondAt,
            bool left
        )
    {
        BondState storage b = _bond[identity];
        return (b.filled, b.base, _targetOf(identity), b.joinedEpoch, b.unbonding, b.unbondAt, b.left);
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

    /// @dev A wallet's bond target (R6.22): at least its base price, more when its clean fees φ_a are above the clean
    ///      fees per filled bond φ̄ of the last close. φ_a is read with the current claim already counted. The base is
    ///      whatever `_foldBase` last persisted; write paths fold it current before reading the target.
    function _targetOf(address a) private view returns (uint256) {
        return Bond.target(_bond[a].base, SHARE_MULTIPLE_BPS, phiBar, _phiNow(a));
    }

    /// @dev Folds a joined wallet's base price down to the lowest close since it joined (R6.10): a price rise leaves it,
    ///      a fall lowers it, so a wave's price lands on the wave and never raises an existing wallet's target. Run
    ///      after `_accrue`, so the closes are stored and `_pricedEpoch` is current.
    function _foldBase(address a) private {
        BondState storage b = _bond[a];
        if (!b.joined || b.baseEpoch >= _pricedEpoch) return;
        if (_pricedEpoch - b.baseEpoch > MAX_CATCHUP) {
            b.base = bondFloor; // a long span of closes has reached the floor
        } else {
            uint256 base = b.base;
            for (uint64 ep = b.baseEpoch; ep < _pricedEpoch; ++ep) {
                uint256 c = _closeAt[ep];
                if (c != 0 && c < base) base = c;
            }
            b.base = base;
        }
        b.baseEpoch = _pricedEpoch;
        _syncWeight(a); // a lower base raises fillWeight
    }

    /// @dev A wallet's windowed clean fees as of now, expiring buckets older than VEST_EPOCHS, read-only.
    function _phiNow(address a) private view returns (uint256) {
        uint64 e = epoch();
        uint64 last = _phiEpoch[a];
        if (last == e) return _phi[a];
        if (e - last >= VEST_EPOCHS) return 0;
        uint256 phi = _phi[a];
        for (uint64 ep = last + 1; ep <= e; ++ep) {
            phi -= _phiRing[a][ep % VEST_EPOCHS];
        }
        return phi;
    }

    /// @dev Advances a wallet's φ window to the current epoch, expiring old buckets and keeping `_phi` and the global
    ///      aggregates in step. A wallet whose φ falls to zero leaves the earner set.
    function _syncPhi(address a) private {
        uint64 e = epoch();
        uint64 last = _phiEpoch[a];
        if (last == e) return;
        if (e - last >= VEST_EPOCHS) {
            _dropEarner(a);
        } else {
            for (uint64 ep = last + 1; ep <= e; ++ep) {
                uint256 idx = ep % VEST_EPOCHS;
                uint256 old = _phiRing[a][idx];
                if (old != 0) {
                    _phi[a] -= old;
                    if (_inSet[a]) _totalClean -= old;
                    _phiRing[a][idx] = 0;
                }
            }
            if (_inSet[a] && _phi[a] == 0) {
                _totalWeight -= _countedWeight[a];
                _inSet[a] = false;
                _countedWeight[a] = 0;
            }
        }
        _phiEpoch[a] = e;
    }

    /// @dev Takes a wallet out of the earner set and empties its φ window: its window has run out, or it left (R6.14)
    ///      and joins again, if it does, as new.
    function _dropEarner(address a) private {
        if (_inSet[a]) {
            _totalClean -= _phi[a];
            _totalWeight -= _countedWeight[a];
            _inSet[a] = false;
            _countedWeight[a] = 0;
        }
        _phi[a] = 0;
        for (uint64 i; i < VEST_EPOCHS; ++i) {
            _phiRing[a][i] = 0;
        }
    }

    /// @dev Keeps a wallet's fillWeight current in the aggregate after its filled bond changed.
    function _syncWeight(address a) private {
        if (!_inSet[a]) return;
        uint256 w = Bond.fillWeight(_bond[a].filled, _bond[a].base);
        _totalWeight = _totalWeight - _countedWeight[a] + w;
        _countedWeight[a] = w;
    }

    /// @dev Records a wallet's join the first time it lists (R6.10), and again the first time after it left (R6.14): its
    ///      base price is the join price of this epoch, and the join counts toward the epoch's pressure. A wallet that
    ///      only calls or holds never joins here.
    function _join(address who) private {
        BondState storage b = _bond[who];
        if (b.joined) return;
        _joinsThisEpoch += 1;
        (uint256 price, uint256 jbar) = _priceNow();
        uint256 jp = Bond.joinPrice(bondFloor, ALPHA_BPS, price, _joinsThisEpoch, _fraudsThisEpoch, jbar);
        b.base = jp;
        b.joined = true;
        b.left = false;
        b.joinedEpoch = epoch();
        b.baseEpoch = epoch(); // fold from this epoch's close onward (R6.10)
        emit Joined(who, b.joinedEpoch, jp);
    }

    /// @dev Counts an earner's USDC claim share now (R6.22: a claim counts in φ when it is made, before its
    ///      withholding) and adds it to what the call owes it; `_settle` withholds and vests it once per call.
    function _earn(address who, uint256 amount, Owed memory o) private {
        // Fold the base to the lowest close since joining (R6.10) before it is read for the target or fillWeight.
        _foldBase(who);
        // Count the claim in φ before withholding (R6.22), joining the earner set on a wallet's first clean fee.
        _syncPhi(who);
        _phiRing[who][epoch() % VEST_EPOCHS] += amount;
        _phi[who] += amount;
        if (!_inSet[who]) {
            _inSet[who] = true;
            _totalClean += _phi[who];
            uint256 w0 = Bond.fillWeight(_bond[who].filled, _bond[who].base);
            _countedWeight[who] = w0;
            _totalWeight += w0;
        } else {
            _totalClean += amount;
        }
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

    /// @dev Withholds part of an earner's claim `c` into its bond while it is short of the target (R6.8, R6.9): up to
    ///      half of `c`, swapped for UNB through the pool, never more USDC than the shortfall `T_a − S_a` costs at the
    ///      swap's quote. The bond grows by the UNB bought. The rest vests (§33). Paid plus withheld is `c`, and at
    ///      least half is paid. Summed over a call's lines, this withholds at least what claiming them one by one would
    ///      (R6.22): the half of a sum is at least the sum of the halves, and the target read last is the highest.
    function _withhold(address who, uint256 c) private {
        BondState storage b = _bond[who];
        uint256 t = _targetOf(who);
        uint256 half = c * Bond.WITHHOLD_BPS / Bond.BPS;
        uint256 w;
        if (t > b.filled && half != 0) {
            (uint256 usdcIn, uint256 got, bool ok, NoSwap why) = _tryBuy(half, t - b.filled);
            if (ok) {
                w = usdcIn;
                b.filled += got;
                emit BondWithheld(who, usdcIn, got, b.filled);
                _syncWeight(who);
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
    ///         caller is repaid from the buffer at BATCH_GAS gas at the block's base fee, plus the relayer margin
    ///         (R1.7). A batch whose swap can't be made (no pool, no liquidity, too much price impact, a pool that
    ///         breaks its word) reverts with `Refused(why)`: nothing moves, and the epoch's batch is still to run. A
    ///         buffer no bigger than the repayment is refused (`ZeroAmount`) and waits.
    /// @dev Gas reads as USDC (on Arc the gas is USDC), so no price feed enters the repayment; on a chain whose gas is
    ///      another token it is that token's count read as USDC, not a price. A gas estimate made at a base fee of zero
    ///      skips the repayment's transfer and comes in about 25,000 short: send it with a limit of BATCH_GAS or more.
    function burnBatch() external nonReentrant returns (uint256 usdcIn, uint256 unbBurned, uint256 reimbursed) {
        uint256 e = epoch();
        if (e < nextBurnEpoch) revert TooEarly();
        nextBurnEpoch = e + 1;
        reimbursed = block.basefee * (BATCH_GAS * (Bond.BPS + RELAY_MARGIN_BPS) / Bond.BPS) / _gasPerUsdcUnit;
        uint256 buffer = burnBuffer;
        if (reimbursed >= buffer) revert ZeroAmount();
        (usdcIn, unbBurned) = this.poolBuy(buffer - reimbursed, type(uint256).max);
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
    ///         earliest, and any listing shown outranks a `listEntry`. Moving an entry to another contributor makes it
    ///         live under that contributor, who joins the network here if it hasn't (R6.10: the chain first learns of its
    ///         listing now). The contributor already holding it keeps its entry as it was, live or delisted, so showing
    ///         one of its listings never undoes its own delisting.
    function creditEntry(bytes32 entryId, address contributor, bytes32 domainHash) external {
        if (msg.sender != address(listings)) revert NotAuthorized();
        Entry storage e = _entries[entryId];
        if (e.contributor != contributor) _list(e, contributor);
        e.domainHash = domainHash;
    }

    /// @dev Makes `who` an entry's contributor and the entry live under its tenure now, joining it if it hasn't.
    function _list(Entry storage e, address who) private {
        _accrue();
        _join(who);
        e.contributor = who;
        e.live = true;
        e.tenure = _bond[who].tenure;
    }

    /// @notice Lists an entry in the live set, the legacy way: one write per listing, kept while nodes move to listings
    ///         shown at first claim (`listings`). The first lister of an id is its contributor and joins the network here,
    ///         fixing its base price (R6.10); only that contributor can relist after delisting. Listing posts no bond
    ///         up front (R6.8). The domain is kept in its canonical form (`canonicalDomain`), so every spelling of one
    ///         host accrues to the same escrow; the event is the registry (§25.3).
    function listEntry(bytes32 entryId, string calldata domain, string calldata description) external {
        Entry storage e = _entries[entryId];
        if (_isLive(e)) revert EntryTaken();
        if (e.contributor != address(0) && e.contributor != msg.sender) revert EntryTaken();
        bytes memory name = canonicalDomain(domain);
        _list(e, msg.sender);
        e.domainHash = keccak256(name);
        emit EntryListed(entryId, msg.sender, string(name), description);
    }

    /// @notice Sets the caller's detail fee in USDC, for every entry it contributes at once.
    ///         Vouchers carry their own amounts; this is the published price clients charge at.
    function setFee(uint256 fee) external {
        feeOf[msg.sender] = fee;
        emit FeeSet(msg.sender, fee);
    }

    /// @notice Takes the entry out of the live set. Its one bond stands behind every entry, so delisting unbonds
    ///         nothing on its own. Lines already signed for it stay claimable.
    function delistEntry(bytes32 entryId) external {
        Entry storage e = _entries[entryId];
        if (e.contributor != msg.sender) revert NotContributor();
        if (!_isLive(e)) revert EntryNotLive();
        e.live = false;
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

    // ─────────────────────────────────────────────────────────────── holding

    /// @notice Records that the caller serves a route. The serving 5% pays the node a line names as its server,
    ///         record or not (R4.3, R7.3: a seeder needs no record to serve), so holding decides no payout; it is a
    ///         public note of what a node serves. Holding locks nothing: one bond per wallet stands behind all of it.
    function holdRoute(bytes32 routeId) external {
        if (holding[msg.sender][routeId]) revert AlreadyHolding();
        holding[msg.sender][routeId] = true;
        emit HoldStarted(msg.sender, routeId);
    }

    /// @notice Stops serving a route.
    function releaseHold(bytes32 routeId) external {
        if (!holding[msg.sender][routeId]) revert NotHolding();
        holding[msg.sender][routeId] = false;
        emit HoldReleased(msg.sender, routeId, 0);
    }

    // ─────────────────────────────────────────────────────────────── domains

    /// @notice A domain name in the one form escrow is keyed by: ASCII lowercase, without a
    ///         trailing dot. Names must already be ASCII (an internationalised name in its
    ///         punycode form): letters, digits, '-' and '_' in non-empty labels between dots.
    function canonicalDomain(string calldata domain) public pure returns (bytes memory name) {
        bytes calldata d = bytes(domain);
        uint256 n = d.length;
        if (n != 0 && d[n - 1] == ".") --n;
        if (n == 0 || n > 253) revert BadDomain();
        name = new bytes(n);
        bool labelStart = true;
        for (uint256 i; i < n; ++i) {
            bytes1 c = d[i];
            if (c == ".") {
                if (labelStart) revert BadDomain();
                labelStart = true;
            } else {
                if (c >= "A" && c <= "Z") c = bytes1(uint8(c) + 32);
                else if (!((c >= "a" && c <= "z") || (c >= "0" && c <= "9") || c == "-" || c == "_")) revert BadDomain();
                labelStart = false;
            }
            name[i] = c;
        }
        if (labelStart) revert BadDomain();
    }

    /// @notice Proves the wallet a domain's escrow is paid to (R4.14). Anyone may submit the proof: a DNSSEC chain, in
    ///         the form ENS's `verifyRRSet` takes (`abi.encode` of its `RRSetWithSignature[]`, from the root's DNSKEY set
    ///         down), ending in the TXT record set at `_unbrowse.<domain>`, one string of which is `wallet=0x` and the
    ///         wallet's 40 hex digits. `escrowWait` epochs after a wallet is first proven, the escrow accrued so far is
    ///         released to it (`releaseEscrow`) and later shares are paid to it as they are claimed. Only a proof signed
    ///         later than the last one accepted may name another wallet, and the wait starts again for it. A domain
    ///         that never proves keeps accruing (R4.16, OPEN). The name proven is the one claimed, exactly: a proof for
    ///         a domain says nothing about the hosts under it, each of which proves its own.
    function claimEscrow(string calldata domain, bytes calldata proof) external {
        bytes memory name = canonicalDomain(domain);
        bytes32 h = keccak256(name);
        (address wallet, uint32 inception) = _proven(name, proof);
        Site storage st = _sites[h];
        bool newer;
        unchecked {
            newer = int32(inception - st.inception) > 0; // serial-number order (RFC 1982), as DNSSEC compares times
        }
        if (st.wallet == wallet) {
            if (newer) st.inception = inception;
        } else {
            if (st.wallet != address(0) && !newer) revert StaleProof();
            st.wallet = wallet;
            st.since = epoch();
            st.inception = inception;
            emit DomainProven(h, string(name), wallet, epoch() + escrowWait);
        }
    }

    /// @notice Pays a domain's accrued escrow to its proven wallet, once `escrowWait` epochs have passed since that
    ///         wallet was proven. Anyone may.
    function releaseEscrow(string calldata domain) external nonReentrant {
        bytes32 h = keccak256(canonicalDomain(domain));
        Site storage st = _sites[h];
        if (st.wallet == address(0)) revert DomainUnproven();
        if (epoch() < st.since + escrowWait) revert TooEarly();
        uint256 amount = escrow[h];
        if (amount == 0) revert ZeroAmount();
        escrow[h] = 0;
        usdc.safeTransfer(st.wallet, amount);
        emit EscrowClaimed(h, st.wallet, amount);
    }

    /// @notice A domain's proven wallet, the epoch its escrow is released to it from, and the proof's inception; all
    ///         zero for a domain never proven.
    function siteOf(string calldata domain) external view returns (address wallet, uint64 releaseAt, uint32 inception) {
        Site storage st = _sites[keccak256(canonicalDomain(domain))];
        if (st.wallet == address(0)) return (address(0), 0, 0);
        return (st.wallet, st.since + escrowWait, st.inception);
    }

    /// @dev Checks a DNSSEC proof with the verifier and reads the wallet the proven record names for `name` (canonical,
    ///      without the trailing dot), with the inception of the record's signature. The verifier's own reason is
    ///      passed on when it refuses.
    function _proven(bytes memory name, bytes calldata proof) private view returns (address wallet, uint32 inception) {
        (bool ok, bytes memory ret) = dnssec.staticcall(bytes.concat(VERIFY_RRSET, proof));
        bytes memory rrs;
        assembly ("memory-safe") {
            if iszero(ok) { revert(add(ret, 32), mload(ret)) }
            // `(bytes rrs, uint32 inception)`, as the verifier encodes it.
            rrs := add(add(ret, 32), mload(add(ret, 32)))
            inception := mload(add(ret, 64))
        }
        bytes32 owner = keccak256(_recordName(name));
        uint256 ownerLen = name.length + 12;
        // Every record in the proven set must be a TXT record of class IN at the domain's own `_unbrowse` name: the
        // verifier has already checked they share one name and one type, signed by the zone above it.
        uint256 o;
        uint256 n = rrs.length;
        while (o < n) {
            if (o + ownerLen + 10 > n || _hash(rrs, o, ownerLen) != owner) revert NotTheDomainsRecord();
            o += ownerLen;
            // type, class, TTL and RDATA length, then the record's character strings, each a length byte and its bytes.
            if (_word(rrs, o) >> 224 != TXT_IN) revert NotTheDomainsRecord();
            uint256 end = o + 10 + (_word(rrs, o + 8) >> 240);
            if (end > n) revert NotTheDomainsRecord();
            for (o += 10; o < end;) {
                uint256 len = _word(rrs, o) >> 248;
                ++o;
                if (o + len > end) revert NotTheDomainsRecord();
                if (len == 49 && bytes9(bytes32(_word(rrs, o))) == WALLET_KEY) {
                    address w = _hexAddress(rrs, o + 9);
                    if (wallet != address(0) && w != wallet) revert TwoWalletsInRecord();
                    wallet = w;
                }
                o += len;
            }
        }
        if (wallet == address(0)) revert NoWalletInRecord();
    }

    /// @dev The DNS wire form of `_unbrowse.<name>.`: each label after its length, ending in the root's empty label.
    function _recordName(bytes memory name) private pure returns (bytes memory w) {
        uint256 n = name.length;
        w = bytes.concat(RECORD_LABEL, new bytes(1), name, new bytes(1));
        uint256 at = 10; // where the current label's length goes
        for (uint256 i; i <= n; ++i) {
            if (i == n || name[i] == ".") {
                if (11 + i - at > 64) revert BadDomain();
                w[at] = bytes1(uint8(10 + i - at));
                at = 11 + i;
            }
        }
    }

    /// @dev The 32 bytes of `b` from `at` (past its end, whatever memory follows; callers check lengths first).
    function _word(bytes memory b, uint256 at) private pure returns (uint256 v) {
        assembly ("memory-safe") {
            v := mload(add(add(b, 32), at))
        }
    }

    function _hash(bytes memory b, uint256 at, uint256 len) private pure returns (bytes32 h) {
        assembly ("memory-safe") {
            h := keccak256(add(add(b, 32), at), len)
        }
    }

    /// @dev 40 hex digits, either case, as an address; anything else is no wallet.
    function _hexAddress(bytes memory b, uint256 at) private pure returns (address) {
        uint256 v;
        for (uint256 i; i < 40; ++i) {
            uint256 c = _word(b, at + i) >> 248;
            unchecked {
                uint256 d = c - 48; // a digit, or else past 9 (wrapping below '0')
                if (d > 9) {
                    d = (c | 32) - 87; // a letter of either case, a to f as 10 to 15
                    if (d < 10 || d > 15) revert NoWalletInRecord();
                }
                v = v << 4 | d;
            }
        }
        return address(uint160(v));
    }

    // ─────────────────────────────────────────────────────────────── claims

    /// @notice The EIP-712 digest the agent signs, for off-chain code to check its hashing.
    function voucherDigest(Voucher calldata v) public view returns (bytes32) {
        return _hashTypedDataV4(
            keccak256(abi.encode(VOUCHER_TYPEHASH, v.payer, v.agent, v.epoch, v.cumulative, v.receiptsRoot))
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
                        line.credit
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

    function _verify(Voucher calldata v, bytes calldata agentSig) private view {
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
    }

    function _claim(Voucher calldata v, Line calldata line, bytes32[] calldata proof, Owed memory o) private {
        _accrue();
        if (!line.passed) revert LineFailed();
        bytes32 leaf = lineLeaf(line);
        if (!MerkleProof.verifyCalldata(proof, v.receiptsRoot, leaf)) revert BadProof();

        bytes32 key = keccak256(abi.encode(v.payer, v.agent, v.epoch, leaf));
        if (spentLine[key]) revert LineSpent();
        spentLine[key] = true;

        uint256 amount = line.amount;
        uint256 claimed = _claimed[v.payer][v.agent][v.epoch] + amount;
        if (claimed > v.cumulative) revert OverCumulative();
        (uint256 cap,) = termsFor(v.payer, v.agent, v.epoch);
        if (claimed > cap) revert OverCap();
        _claimed[v.payer][v.agent][v.epoch] = claimed;

        Entry storage e = _entries[line.entryId];
        address contributor = e.contributor;
        if (contributor == address(0)) revert UnknownEntry();

        // A line paid from fee credit draws on the credit alone and pays nobody (R3.35, R9.22): no contributor,
        // website, server, burn or platform share. Its USDC goes to the platform whole, never back to the granter.
        if (line.credit) {
            _spendCredit(v.payer, amount);
            emit Claimed(v.payer, v.agent, line.entryId, amount, line.index);
            return;
        }
        // Any other line draws on the deposit. The whole deposit backs signed vouchers, pending withdrawals included:
        // that is what the withdrawal delay is for.
        Account storage a = _accounts[v.payer];
        if (amount > a.balance) revert InsufficientDeposit();
        a.balance -= amount;
        if (a.pending > a.balance) a.pending = a.balance;

        // The site's share accrues to its domain's escrow, or, once the domain's wallet is proven and its wait is over,
        // is paid to that wallet directly (R4.14). A wallet the transfer can't reach leaves it in escrow instead, so no
        // site can stop a claim.
        uint256 site = amount * SITE_PCT / 100;
        Site storage st = _sites[e.domainHash];
        if (
            site == 0 || st.wallet == address(0) || epoch() < st.since + escrowWait
                || !usdc.trySafeTransfer(st.wallet, site)
        ) escrow[e.domainHash] += site;
        uint256 platformCut = amount * PLATFORM_PCT / 100;
        if (platformCut != 0) usdc.safeTransfer(platform, platformCut);
        uint256 paidHolders = _payHolders(v, line.holders, amount * HOLDERS_PCT / 100, o);
        uint256 toContributor = amount * CONTRIB_PCT / 100;
        if (toContributor != 0) _earn(contributor, toContributor, o);
        // The burn takes the remainder: the 5% burn share, the holders' share no one served, and the rounding dust,
        // so the five shares always sum to the fee exactly (formal/UnbEconomy.lean, split_conserves). It joins the burn
        // buffer with the rest of the call's, once, and `burnBatch` buys UNB with it and burns that.
        o.burn += amount - site - platformCut - paidHolders - toContributor;

        emit Claimed(v.payer, v.agent, line.entryId, amount, line.index);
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
