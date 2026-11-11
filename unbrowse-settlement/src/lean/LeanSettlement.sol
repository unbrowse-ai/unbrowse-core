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

/// @dev What Settlement asks of the bounties it names: that they name it back, and that they hear each claimed line
///      that names a bounty stake (`Bounties.named`, R8.26).
interface INamesSettlement {
    function settlement() external view returns (address);
    function named(address payer, uint64 epoch, bytes32 entryId, uint256 amount, bool passed, uint256 bounty) external;
    function breaks() external view returns (address);
}

/// @title Unbrowse Settlement, the lean design (spec §27)
/// @notice Deposits, agent keys, one entry bond per wallet, listings, holdings and direct claims. There are no
///         epochs to post: each payee claims a passed receipt line with its Merkle proof and
///         the agent's voucher signature, and is paid from the payer's deposit at once.
/// @dev A wallet's bond is exactly its own UNB staked on routes in `stakes`, stake still cooling
///      included: `S_a = Σ_r σ_{a,r}` (R6.3, R6.24, spec §85). It starts at zero, and there is no bond price, opening
///      price, floor, join price, base price or join-rate rule (R6.4 to R6.7, R6.10 and R6.20 retired). It fills only as
///      stake (R6.8): the builder's part of a released bounty, staked on the bounty's route (R8.10); half of every claim
///      of a wallet that lists, swapped through the pool and staked on the routes the claim's lines came from, pro rata
///      to what each route's lines paid (R6.9); and top-ups the wallet stakes on routes it names
///      (`RouteStakes.stakeOn`, R6.23). There is no delegation (spec §89). Each route's pool, the 30% of every claimed
///      line's contributor share that isn't the serving entry's, is paid to the stake counted there, pro rata (R6.25 to R6.27, `RoutePool`). Stake
///      taken off a route cools for `unbondEpochs` and then leaves the bond: the wallet's own UNB is then free here, to
///      withdraw (`unbond`) or stake again (R6.24). A wallet may leave at any time (R6.14): its entries leave the live set
///      once its stake is off its routes. The epoch is only a clock.
///
///      Nothing here has an owner or an admin (R10.3, R1.10): every address is fixed at construction and no function
///      is callable only by one party. The two currencies meet only in the pool named at construction (R9.27): the
///      withheld part of a claim buys UNB there for the bond (R6.8), and the burn buffer buys UNB there to burn (R4.6).
///      A claim never waits on the pool, and is never paid in full because a swap failed: when the withheld half can't
///      be swapped at the claim, it waits here as USDC (`heldOn`), still withheld, until the wallet has it swapped and
///      staked on the same routes (`stakeHeld`), a capped share of the pool's USDC at a time; a fraud proof forfeits
///      what waits. The burn share never swaps at a claim: it joins the burn buffer, which anyone may have `burnBatch`
///      swap once an epoch, a capped share of the pool's USDC at a time; a batch that can't swap reverts, so nothing
///      moves and the buffer waits. USDC is never sent to the burn address.
///
///      A domain's site share accrues to its escrow here until `domains` names the wallet it is paid to, proven by
///      DNSSEC (R4.14) or bound by HTTP witnesses (R4.15). `domains` keeps the proofs and releases the escrow through
///      `payEscrow`, the one way it leaves; it was deployed just before this contract, for room under EIP-170.
///
///      Next, not built here: proof of personhood (R1.34, OPEN), and the moved-identity exit (R6.21), which waits on
///      the identity registry's owner check; `leave` is the same exit, asked for by the wallet. Fraud proofs are judged
///      by the court `stakes` made (`FraudCourt`): a proof against a wallet that left still reaches its stake cooling
///      off its routes for `unbondEpochs`, longer than any claim vests, and every claim of its still vesting (R6.16).
contract LeanSettlement is EIP712, ReentrancyGuard {
    using SafeERC20 for IERC20;

    // ─────────────────────────────────────────────────────────────── types

    /// @notice A running voucher, signed by the agent key (R3.13). `cumulative` only grows within an epoch and
    ///         `receiptsRoot` covers every receipt line so far, so the latest voucher proves every line before it.
    ///         `cumulative` totals every line's amount, failed lines included, since a failed line past the free-failure
    ///         cap is charged like a passed one (R4.22). `lines` counts every line so far and `passedLines` the passed
    ///         ones: the failed lines they say count toward the cap, as do the failed lines claimed (R4.21).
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
        uint64 expiry; // a block number, on the epoch's clock (R1.28); zero means it does not expire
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

    /// @notice What this contract keeps of a wallet's one entry bond (§33.2, R6.1). `filled` is the wallet's own UNB
    ///         held here: its stake on routes (`RouteStakes`), and, once stake has cooled off a route,
    ///         UNB out of the bond and free to withdraw or stake again (R6.24). The bond itself is the stake (spec §85).
    ///         `joined` says the wallet lists (R6.8: its claims are withheld); `left` says it left (R6.14) and hasn't
    ///         listed since, and `leftAt` the epoch it did: it listed through that epoch, so a line signed by then is the
    ///         line of a wallet that lists (`_lists`). `tenure` counts its leavings, and an entry listed in an earlier
    ///         tenure is no longer live.
    ///      `frauds` counts the fraud proofs against it, which key its withheld USDC still waiting (`_heldKey`), so a
    ///      proof forfeits all of it at once.
    struct BondState {
        uint256 filled;
        bool joined;
        bool left;
        uint32 tenure;
        uint32 frauds;
        uint64 leftAt;
    }


    /// @notice A listed entry. It is live while `live` holds and its contributor hasn't left since it was listed
    ///         (`tenure` is the contributor's tenure then), so leaving takes every entry out at once, however many.
    ///         `route` is the route it serves, whose pool its lines feed (R6.25); zero means the entry's own id, as for an
    ///         entry `listEntry` made, so listing that way writes no slot for it.
    struct Entry {
        address contributor;
        bool live;
        uint32 tenure;
        bool used; // its paid use has opened its credit's window (`Listings.creditPaid`)
        bytes32 domainHash;
        bytes32 route;
    }

    /// @dev What one `claim` or `claimBatch` call owes, gathered over its lines and settled once at the end: each
    ///      earner's USDC per route its lines came from, withheld from in one swap per earner and staked on those routes
    ///      pro rata (R6.8 (b)), and the burn share, added to the burn buffer once. A route of zero is a claim with no
    ///      route. `at` is the earliest epoch the call's lines were signed for, which says who listed then (`_lists`).
    struct Owed {
        address[] who;
        bytes32[] route;
        uint256[] usdc;
        uint256 n;
        uint256 burn;
        uint64 at;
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

    /// @notice The most servers one line's split walks (R4.3, R4.4). A line's `holders` are the payer's to write and
    ///         the contract does not bound them, yet the split deduplicates the array and then credits each distinct
    ///         server, so its cost grows with the square of its length. A payer that signed a line naming thousands of
    ///         servers made its own line — and every claim of it — revert out of gas, and with it the server that had
    ///         already released the body, the contributor whose entry served, the site and the platform went unpaid:
    ///         a free use. Work a claim does must be bounded by what its submitter chose (one line), never by an array
    ///         the payer wrote. Naming more is still legal, since the leaf covers the whole array; past this many only
    ///         the first `MAX_SERVERS` entries are considered, and the serving share they don't take burns, as it does
    ///         when a line names nobody.
    uint256 public constant MAX_SERVERS = 16;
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
    ///         bounds how far the swap moves the pool. Both quotes are the pool's steady ones (`steadyQuoteUnbOut`),
    ///         zero when the price has moved against a buyer since an earlier block by more than the pool's drift, and
    ///         the burn batch's cap reads the reserve as it stood then (`steadyReserveUsdc`): a transaction that moves
    ///         the pool first can neither push the price Settlement buys at nor raise how much it buys.
    uint256 private constant MAX_IMPACT_BPS = 100;
    /// @notice The sliver is the swap divided by this.
    uint256 private constant IMPACT_PROBE = 100;
    /// @notice The most gas one swap may use, ample for any pool behind an adapter. A pool that spends more fails like
    ///         any other, so it can cost a claim this much and no more. Starving the swap dodges nothing: a failed swap
    ///         leaves the withheld half waiting here, never paid out.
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

    /// @notice The reporter's share of a fraudster's forfeited bond, all of it the fraudster's own (R6.32,
    ///         `fraud.reporter_share`).
    uint256 private constant REPORTER_BPS = 2500;

    /// @notice The gas a claimed line that names a bounty stake gives the bounties to judge it and release the stake
    ///         (`Bounties.named`): about twice what a release takes on cold storage. A claim sent with too little left
    ///         to give it all of this reverts whole, so whoever submits a named line can't starve the release and still
    ///         have the line paid.
    uint256 private constant BOUNTY_GAS = 1_000_000;

    // ─────────────────────────────────────────────────────────────── state

    /// @notice The fee currency: USDC (spec §41). Deposits, claims and the split settle in it.
    IERC20 public immutable usdc;
    /// @notice The bond currency: UNB (spec §41). One bond per wallet stands behind all it lists; no per-route pledge.
    IERC20 public immutable unb;
    /// @notice One epoch, in this chain's blocks: 24 hours of them, set at deploy (R1.28). Blocks, never timestamps: a
    ///         proposer can skew a block's timestamp, and with it every delay an epoch times, without blocks passing.
    uint64 public immutable epochBlocks;
    /// @notice Stake taken off a route cools this many epochs before it leaves the bond (`claims.unbond`, R6.24); it must
    ///         exceed VEST_EPOCHS so a late fraud still finds it (R6.14).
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
    /// @notice The bounties (`Bounties`, spec §80, §84), deployed just before this contract and naming it; zero for
    ///         none. Their one power here is `bounty`: staking UNB they pay in on a route in a wallet's name, the
    ///         builder's part as its ordinary stake (R8.10) and the poster's rest as bounty stake (R8.27). Each claimed
    ///         line whose `bounty` field is set is told to them (`named`), which is how a named call releases a stake.
    address public immutable bounties;
    /// @notice The break reports the bounties made (`Bounties.breaks`), zero with no bounties: the one caller of
    ///         `holdBreakRisk`.
    address public immutable breakReports;
    /// @notice Burn shares in USDC waiting to be swapped for UNB and burned (R4.6): each claim adds its share, and
    ///         `burnBatch` spends it, once an epoch. It is part of the USDC this contract owes.
    uint256 public burnBuffer;
    /// @notice The first epoch `burnBatch` may swap in: the last batch's epoch plus one, so zero means none yet.
    uint256 public nextBurnEpoch;
    /// @notice Withheld halves of claims waiting as USDC to be swapped and staked (R6.9): every wallet's `heldOf`. It is
    ///         part of the USDC this contract owes, and leaves only for the pool (`stakeHeld`) or, forfeited, for the
    ///         burn buffer.
    uint256 public heldBuffer;
    /// @notice A wallet's withheld USDC still waiting, on all its routes.
    mapping(address => uint256) public heldOf;
    /// @dev `_heldKey(wallet, route)` => the part of `heldOf[wallet]` to be staked on `route`.
    mapping(bytes32 => uint256) private _heldOn;
    /// @dev The gas a transaction pays counts in the native unit, 18 decimals (on Arc the gas is USDC); this divides it
    ///      into the USDC token's own units.
    uint256 private immutable _gasPerUsdcUnit;

    mapping(address => Account) private _accounts;
    mapping(address => mapping(address => AgentKey)) private _agents;
    /// @dev The controller sets (`controllerOf`), a union-find: each wallet's parent in its set, zero for the set's root,
    ///      and a root's members less one. Sets are joined by size, so no wallet is more than log2 of its set's size
    ///      from its root.
    mapping(address => address) private _up;
    mapping(address => uint256) private _below;
    /// @dev payer => agent => voucher epoch => the terms kept for it when the key was re-authorised.
    mapping(address => mapping(address => mapping(uint64 => Terms))) private _kept;
    /// @dev payer => agent => epoch => total claimed under that epoch's vouchers.
    mapping(address => mapping(address => mapping(uint64 => uint256))) private _claimed;
    /// @dev keccak256(payer, agent, epoch, leaf) => spent. Keyed by voucher stream because two
    ///      payers can produce byte-identical lines.
    mapping(bytes32 => bool) public spentLine;

    /// @notice Each wallet's one entry bond (§33.2).
    mapping(address => BondState) private _bond;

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
    /// @notice `identity` listed for the first time, or first since it left (R6.8): its claims are withheld from now.
    event Joined(address indexed identity, uint64 epoch);
    /// @notice `amount` UNB of the wallet's own came in to be staked on a route; it now holds `filled` here.
    event BondFilled(address indexed identity, uint256 amount, uint256 filled);
    /// @notice `usdcWithheld` of a claim was withheld (R6.9): it bought `unbBought` UNB, staked on the claim's routes,
    ///         or, when `unbBought` is zero, the swap couldn't be made and it waits as USDC (`WithholdHeld`).
    event BondWithheld(address indexed identity, uint256 usdcWithheld, uint256 unbBought, uint256 filled);
    /// @notice A claim's withheld `usdc` for `route` couldn't be swapped at the claim (`why`), so it waits here, still
    ///         withheld, for `stakeHeld`. It was never paid out.
    event WithholdHeld(address indexed identity, bytes32 indexed route, uint256 usdc, NoSwap why);
    /// @notice `usdcIn` of the wallet's withheld USDC waiting for `route` bought `unbBought` UNB, staked there.
    event HeldStaked(address indexed identity, bytes32 indexed route, uint256 usdcIn, uint256 unbBought, uint256 filled);
    /// @notice The batch of `epoch` bought `unbBurned` UNB with `usdcIn` of the buffer and destroyed it, and repaid
    ///         `caller` `reimbursed` from the buffer for its gas; `left` waits for a later epoch.
    /// @notice A claim call put `usdc` of burn share into the burn buffer, which now holds `buffer`.
    event BurnBuffered(uint256 usdc, uint256 buffer);
    event BurnBatched(
        uint256 indexed epoch, address indexed caller, uint256 usdcIn, uint256 unbBurned, uint256 reimbursed, uint256 left
    );
    /// @notice The wallet left (R6.14): its entries left the live set. Its stake, already off its routes, cools there.
    event Left(address indexed identity);
    /// @notice `amount` of the wallet's own UNB, cooled off its routes and out of the bond, was withdrawn (R6.24).
    event Unbonded(address indexed identity, uint256 amount);
    event FeeSet(address indexed contributor, uint256 fee);
    event EntryDelisted(bytes32 indexed entryId, address indexed contributor, uint64 releaseAt);
    /// @notice `entryId` came back into the live set (`relistEntry`): the event that undoes an `EntryDelisted` or `Left`
    ///         for readers of the record, who otherwise read the entry as ended for good.
    event EntryRelisted(bytes32 indexed entryId, address indexed contributor);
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
        uint64 epochBlocks_,
        uint64 unbondEpochs_,
        address platform_,
        IUnbPool pool_,
        IIdentityRegistry identity_,
        RouteStakes stakes_,
        Domains domains_,
        address bounties_
    ) EIP712("Unbrowse Settlement", "1") {
        if (address(usdc_) == address(0) || address(unb_) == address(0) || platform_ == address(0)) revert ZeroAddress();
        if (epochBlocks_ == 0) revert ZeroAmount();
        uint8 usdcDecimals = IERC20Metadata(address(usdc_)).decimals();
        if (usdcDecimals > 18) revert BadParam();
        // Gas counts in 18 decimals (on Arc it is USDC); `burnBatch` repays it in the token's own units.
        _gasPerUsdcUnit = 10 ** (18 - usdcDecimals);
        // Unbonding must outlast vesting (R6.14), so a fraud found as a claim's vesting ends still finds the bond.
        if (unbondEpochs_ <= VEST_EPOCHS) revert BadParam();
        usdc = usdc_;
        unb = unb_;
        epochBlocks = epochBlocks_;
        unbondEpochs = unbondEpochs_;
        platform = platform_;
        _checkPool(pool_);
        pool = pool_;
        if (address(domains_.settlement()) != address(this) || domains_.epochBlocks() != epochBlocks_) revert WrongStakes();
        domains = domains_;
        dnssec = domains_.dnssec();
        listings = new Listings(this, identity_);
        if (address(stakes_.settlement()) != address(this) || stakes_.epochBlocks() != epochBlocks_) revert WrongStakes();
        stakes = stakes_;
        failures = new FailureCap(address(this));
        if (bounties_ != address(0) && INamesSettlement(bounties_).settlement() != address(this)) revert WrongStakes();
        bounties = bounties_;
        breakReports = bounties_ == address(0) ? address(0) : INamesSettlement(bounties_).breaks();
    }

    // ─────────────────────────────────────────────────────────────── the pool (R9.27)

    function _checkPool(IUnbPool p) private view {
        if (address(p) == address(0)) return;
        if (p.usdc() != address(usdc) || p.unb() != address(unb)) revert WrongPool();
    }

    /// @notice Buys UNB with `usdcMax` of this contract's USDC, or, `capped`, at most BURN_BATCH_BPS of the pool's USDC,
    ///         and returns what was sold and bought. Callable only by this contract, so that a swap that fails for any
    ///         reason (the pool reverts, takes the wrong amount, pays under its quote) unwinds whole and the caller
    ///         carries on without it.
    /// @dev A claim's withholding swaps the whole withheld part of the claim: it has no target, so nothing caps it (R6.9,
    ///      spec §85). The burn batch and withheld USDC that waited (`stakeHeld`) swap capped. The quote is the swap's
    ///      minimum out, so the stake grows by at least the UNB it was priced at.
    function poolBuy(uint256 usdcMax, bool capped) external returns (uint256 usdcIn, uint256 unbOut) {
        if (msg.sender != address(this)) revert NotAuthorized();
        IUnbPool p = pool;
        if (address(p) == address(0)) revert Refused(NoSwap.NoPool);
        usdcIn = usdcMax;
        if (capped) {
            // At most BURN_BATCH_BPS of the pool's USDC (R4.6), well inside MAX_IMPACT_BPS on a constant-product pool.
            uint256 most = p.steadyReserveUsdc() * BURN_BATCH_BPS / Bond.BPS;
            if (most < usdcIn) usdcIn = most;
        }
        unbOut = usdcIn == 0 ? 0 : _quote(p, usdcIn);
        if (unbOut == 0) revert Refused(NoSwap.NoLiquidity);
        // The sliver is at least one unit, so a swap of a few units of a USDC with few decimals is probed too, and the
        // two quotes are compared at their own sizes: rounding the sliver down never makes the probe more lenient.
        uint256 sliver = usdcIn / IMPACT_PROBE;
        if (sliver == 0) sliver = 1;
        if (unbOut * sliver * Bond.BPS < _quote(p, sliver) * usdcIn * (Bond.BPS - MAX_IMPACT_BPS)) {
            revert Refused(NoSwap.PriceImpact);
        }
        uint256 usdcBefore = _balance(usdc);
        uint256 unbBefore = _balance(unb);
        usdc.forceApprove(address(p), usdcIn);
        p.swapUsdcForUnb(usdcIn, unbOut, address(this));
        usdc.forceApprove(address(p), 0);
        uint256 usdcAfter = _balance(usdc);
        uint256 got = _balance(unb) - unbBefore;
        if (usdcAfter + usdcIn != usdcBefore || got < unbOut) revert Refused(NoSwap.PoolFailed);
        unbOut = got;
    }

    /// @dev The external calls made from more than one place are each made from one private function like this. The
    ///      compiler writes a call's encoding, checks and decoding out again at every place it is made, so one place
    ///      for each keeps the contract inside EIP-170's 24,576 bytes, with room for the fixes still to come.
    function _quote(IUnbPool p, uint256 usdcIn) private view returns (uint256) {
        return p.steadyQuoteUnbOut(usdcIn);
    }

    /// @dev This contract's balance of `t`: one place for the call (`_quote`).
    function _balance(IERC20 t) private view returns (uint256) {
        return t.balanceOf(address(this));
    }

    /// @dev Runs `poolBuy` so that its failure is an answer, not a revert: (0, 0, why) when no swap was made.
    function _tryBuy(uint256 usdcMax) private returns (uint256 usdcIn, uint256 unbOut, bool ok, NoSwap why) {
        // The swap gets all of POOL_GAS or the claim reverts whole (`LowGas`), as a named call's release does: a claim
        // sent with less can't have its swap starved into a held half, and an estimate, which finds the least gas
        // that succeeds, always leaves the swap its allowance. The pool's first change in a block (its block-start
        // reserves and price window, which an estimate against the block before doesn't see) fits inside it.
        if (gasleft() < POOL_GAS + POOL_GAS / 32) revert LowGas();
        try this.poolBuy{gas: POOL_GAS}(usdcMax, false) returns (uint256 i, uint256 o) {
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

    /// @dev `poolBuy`, capped, called as a revert that unwinds the caller too (`stakeHeld`, `burnBatch`): one place for
    ///      the call (`_quote`).
    function _buyCapped(uint256 usdcMax) private returns (uint256, uint256) {
        return this.poolBuy(usdcMax, true);
    }

    /// @notice The current epoch, counted in blocks (R1.28). A clock only: nothing is posted per epoch.
    function epoch() public view returns (uint64) {
        return uint64(block.number / epochBlocks);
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
    ///         deposit, up to `capPerEpoch` a voucher epoch. `expiry` is a block number, 0 for none.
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
        return k.used && !k.revoked && (k.expiry == 0 || k.expiry > block.number);
    }

    /// @notice The one controller the chain can see behind `who`: the root of the set of wallets joined to it by agent
    ///         keys, each pair of a payer and a key that signed a claimed voucher for it; `who` itself when it never
    ///         signed for another or had a key sign for it. It is the same for every wallet of the set, however the keys
    ///         ran (a key of a key, two wallets each the other's key, one key of several payers), so wallets with one
    ///         controller are one party wherever the contracts count parties (a witness seat, a payer's paid use). Both
    ///         sides signed for each join (the grant and the voucher), and revoking or letting a key expire later doesn't
    ///         undo it: what the key did for the payer it did as the payer's.
    function controllerOf(address who) public view returns (address) {
        for (address u = _up[who]; u != address(0); u = _up[who]) who = u;
        return who;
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

    /// @dev Takes `amount` UNB from `from` into `who`'s own UNB held here, to be staked on a route at once.
    function _fill(address who, address from, uint256 amount) private {
        uint256 filled = _addFilled(who, amount);
        unb.safeTransferFrom(from, address(this), amount);
        emit BondFilled(who, amount, filled);
    }

    /// @dev Adds `amount` UNB, come in or coming in, to what `who` holds here, and returns the new total.
    function _addFilled(address who, uint256 amount) private returns (uint256 filled) {
        filled = _bond[who].filled + amount;
        _bond[who].filled = filled;
    }

    /// @notice Only `stakes`: a top-up (R6.23). `amount` UNB comes in from `who`, which is staking it on a route it named
    ///         in the same write (`RouteStakes.stakeOn`). The UNB may have come to `who` from any address; once here it
    ///         is the wallet's.
    function topUp(address who, uint256 amount) external {
        if (msg.sender != address(stakes)) revert NotAuthorized();
        _fill(who, who, amount);
    }

    /// @notice Only `bounties`: stakes `amount` UNB drawn from them on route `to` in `who`'s name. A builder's part
    ///         (`builder`) is its ordinary stake there, its bond like any other (R8.10), weighing its UNB: a bounty adds
    ///         no paid use to the route, so nothing it releases is staked early (R6.38, spec §93); a poster's rest is
    ///         bounty stake, which a backing proof spares (R8.27, R8.30). With `from` set instead, `from` failed: `who`'s
    ///         bounty stake still on it comes off, out of its bond, back to the bounties as a bounty stake again (R8.5).
    ///         Returns the stake put on `to`, or the UNB sent back.
    function bounty(address who, uint256 amount, bytes32 from, bytes32 to, bool builder) external returns (uint256) {
        if (msg.sender != bounties) revert NotAuthorized();
        if (from != 0) {
            uint256 off = stakes.bounty(who, from, 0, 0);
            BondState storage b = _bond[who];
            if (off > b.filled) off = b.filled;
            b.filled -= off;
            if (off != 0) unb.safeTransfer(msg.sender, off);
            return off;
        }
        if (amount == 0 || to == 0) return 0;
        _fill(who, msg.sender, amount);
        if (builder) {
            stakes.stakeForAtPar(who, to, amount);
            return amount;
        }
        return stakes.bounty(who, 0, to, amount);
    }

    /// @notice Only `breaks`: moves `amount` of `who`'s stake still cooling off `route` to it, the part of a break
    ///         report's exit at risk while the report can be voided (R8.36). It leaves `who`'s bond here at once, so the
    ///         reporter can neither release it first nor have a void wait on it; `breaks` burns it on a void and returns
    ///         it otherwise.
    function holdBreakRisk(address who, bytes32 route, uint256 amount) external {
        if (msg.sender != breakReports) revert NotAuthorized();
        stakes.forfeitCooling(route, who, amount);
        _bond[who].filled -= amount;
        unb.safeTransfer(msg.sender, amount);
    }

    /// @notice Withdraws `amount` of the caller's own UNB that is out of its bond: stake that has finished cooling off a
    ///         route and been released there (`RouteStakes.release`, R6.24). No second wait: the cooling was the wait.
    ///         What is free is what it holds here beyond its stake.
    function unbond(uint256 amount) external nonReentrant {
        BondState storage b = _bond[msg.sender];
        if (amount == 0 || amount > _free(msg.sender, b.filled)) revert AboveFilled();
        b.filled -= amount;
        unb.safeTransfer(msg.sender, amount);
        emit Unbonded(msg.sender, amount);
    }

    /// @dev `who`'s stake on routes, cooling included (`RouteStakes.assigned`): one place for the call (`_quote`).
    function _assigned(address who) private view returns (uint256) {
        return stakes.assigned(who);
    }

    /// @dev The part of `who`'s stake cooling off routes (`RouteStakes.cooling`): one place for the call (`_quote`).
    function _cooling(address who) private view returns (uint256) {
        return stakes.cooling(who);
    }

    /// @dev `who`'s own UNB held here and out of its bond: `filled` less its stake.
    function _free(address who, uint256 filled) private view returns (uint256) {
        uint256 on = _assigned(who);
        return filled > on ? filled - on : 0;
    }

    /// @notice The caller leaves the network (R6.14). Its entries leave the live set, all at once. Its stake must already
    ///         be off its routes (`unstakeFrom`), so what it earned there until then stays its own (`StakeAssigned`): it
    ///         cools there for `unbondEpochs`, still its bond and still reachable by a fraud proof, and then leaves the
    ///         bond (R6.24). Claims still vesting go on vesting and vested ones stay withdrawable. Listing again joins
    ///         again, from the stake it then has.
    function leave() external {
        BondState storage b = _bond[msg.sender];
        if (!b.joined) revert NotJoined();
        if (_assigned(msg.sender) != _cooling(msg.sender)) revert StakeAssigned();
        _out(b);
        emit Left(msg.sender);
    }

    /// @dev Ends a wallet's listing, by its own leaving or a fraud proof: its entries end with its tenure, and it listed
    ///      through this epoch as far as lines signed for it are concerned (`_lists`).
    function _out(BondState storage b) private {
        b.joined = false;
        b.left = true;
        b.leftAt = epoch();
        b.tenure += 1;
    }

    /// @dev Whether a claim of `who`'s on lines signed from epoch `at` on is the claim of a wallet that lists (R6.8, R6.9):
    ///      it lists now, or it had not left before the epoch the line was signed for. Reading only the present would let
    ///      a wallet step out for the length of one claim: leave, have the claim made, list again, all in one transaction,
    ///      with nothing withheld. What a line earned was earned when it was signed, so that is when the rule reads it.
    function _lists(address who, uint64 at) private view returns (bool) {
        BondState storage b = _bond[who];
        return b.joined || (b.left && at <= b.leftAt);
    }

    /// @notice A wallet's bond (R6.3, spec §85): `bond` is `S_a`, its own stake on every route, cooling included;
    ///         `filled` is its UNB held here, `filled − bond` of it out of the bond and free to withdraw; `cooling` is the part of `bond` cooling off
    ///         routes. `joined` says it lists, so its claims are withheld (R6.8); `left` says it left (R6.14) and hasn't
    ///         listed since.
    function bondOf(address identity)
        external
        view
        returns (uint256 bond, uint256 filled, uint256 cooling, bool joined, bool left)
    {
        BondState storage b = _bond[identity];
        return (_assigned(identity), b.filled, _cooling(identity), b.joined, b.left);
    }

    /// @notice `identity`'s UNB held here: its stake, and what has cooled out of the bond.
    function filledOf(address identity) external view returns (uint256) {
        return _bond[identity].filled;
    }

    /// @notice How many of `wallet`'s live entries serve `route` (R6.34: a juror has none on the route).
    function entriesOn(address wallet, bytes32 route) external view returns (uint256) {
        return _onRoute[_routeKey(wallet, route)];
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

    /// @dev Records a wallet's join the first time it lists, and again the first time after it left (R6.14): from now
    ///      its claims are withheld and staked on their routes (R6.8). Nothing is paid and nothing is priced to join
    ///      (R6.5 retired, spec §85). A wallet that only calls or serves never joins here, and is never withheld.
    function _join(address who) private {
        BondState storage b = _bond[who];
        if (b.joined) return;
        b.joined = true;
        b.left = false;
        emit Joined(who, epoch());
    }

    /// @dev Adds an earner's USDC claim share from a line on `route` to what the call owes it; `_settle` withholds and
    ///      vests it once per earner per call.
    function _earn(address who, bytes32 route, uint256 amount, Owed memory o) private {
        for (uint256 i; i < o.n; ++i) {
            if (o.who[i] == who && o.route[i] == route) {
                o.usdc[i] += amount;
                return;
            }
        }
        o.who[o.n] = who;
        o.route[o.n] = route;
        o.usdc[o.n] = amount;
        o.n += 1;
    }

    /// @dev A ledger for one call with room for `earners` distinct earner and route pairs.
    function _owed(uint256 earners, uint64 at) private pure returns (Owed memory o) {
        o.at = at;
        o.who = new address[](earners);
        o.route = new bytes32[](earners);
        o.usdc = new uint256[](earners);
    }

    /// @dev Settles what a call owes: each earner's claim, the sum of its shares on every route, withheld from and
    ///      vested once, then the burn share, into the burn buffer (R4.6). A claim never swaps to burn.
    function _settle(Owed memory o) private {
        for (uint256 i; i < o.n; ++i) {
            address who = o.who[i];
            if (who == address(0)) continue; // settled with an earlier pair of the same earner
            uint256 c = o.usdc[i];
            for (uint256 j = i + 1; j < o.n; ++j) {
                if (o.who[j] == who) c += o.usdc[j];
            }
            _withhold(who, c, i, o);
        }
        if (o.burn != 0) {
            uint256 buffer = burnBuffer + o.burn;
            burnBuffer = buffer;
            emit BurnBuffered(o.burn, buffer);
        }
    }

    /// @dev Withholds `w = ⌊s·c⌋`, `s` = 50%, of the claim `c` of an earner that lists (R6.8, R6.9), on every claim: the
    ///      withholding has no target, so there is no price or shortfall to stop at (spec §85). `w` is swapped for UNB
    ///      through the pool, and the UNB is staked on the routes the claim's lines came from, `o`'s pairs of the earner
    ///      from `first` on, in proportion to what each route's lines paid (R6.8 (b)); it counts from the next epoch close
    ///      like any stake added (R6.27) and comes back only by unstaking (R6.24). The rest vests (§33): paid plus
    ///      withheld is `c`, and at least `c − ⌊s·c⌋` is paid. A claim with no route has nowhere to stake and
    ///      vests whole, and so does every claim when no pool is named (fixed at construction, so no claimant can
    ///      choose it). When the swap can't be made (too much price impact, no
    ///      liquidity, a pool that breaks its word, a swap starved of gas), `w` is withheld all the same: it waits here as
    ///      USDC, split over the same routes in the same proportions (`heldOn`), until `stakeHeld` swaps it, and
    ///      `WithholdHeld` says why. So however a claimant batches its claims, exactly `⌊s·c⌋` is withheld. Summed over
    ///      a call's lines, this withholds at least what claiming them one by one would: the half of a sum is at least
    ///      the sum of the halves, and a call is read at its earliest line.
    function _withhold(address who, uint256 c, uint256 first, Owed memory o) private {
        uint256 w;
        if (_lists(who, o.at) && o.route[first] != 0 && address(pool) != address(0)) w = Bond.withheld(c);
        if (w != 0) {
            (, uint256 got, bool ok, NoSwap why) = _tryBuy(w);
            // Swapped, the UNB is split over the routes; not, the USDC is.
            uint256 split = ok ? got : w;
            uint256 filled = _addFilled(who, got);
            uint256 left = split;
            uint256 last = first;
            for (uint256 j = first; j < o.n; ++j) {
                if (o.who[j] == who) last = j;
            }
            for (uint256 j = first; j <= last; ++j) {
                if (o.who[j] != who) continue;
                uint256 part = j == last ? left : Bond.routePart(split, o.usdc[j], c);
                left -= part;
                bytes32 route = o.route[j];
                if (part != 0) {
                    if (ok) {
                        _stakeFor(who, route, part);
                    } else {
                        _heldOn[_heldKey(who, route)] += part;
                        emit WithholdHeld(who, route, part, why);
                    }
                }
                o.who[j] = address(0);
            }
            if (!ok) {
                heldOf[who] += w;
                heldBuffer += w;
            }
            emit BondWithheld(who, w, got, filled);
        }
        for (uint256 j = first; j < o.n; ++j) {
            if (o.who[j] == who) o.who[j] = address(0);
        }
        if (c > w) _vest(who, c - w);
    }

    /// @notice Swaps the caller's withheld USDC waiting for `route` (R6.9) for UNB, at most BURN_BATCH_BPS of the pool's
    ///         USDC at a time, and stakes the UNB on `route`, its own like any withheld stake. Only the wallet may: it
    ///         gains by it (stake on a route earns from its pool) and bears the swap's price, so nobody else can time a
    ///         wallet's swap to trade against it. A swap that can't be made reverts with `Refused(why)` and the USDC
    ///         waits; nothing is ever paid out from here.
    function stakeHeld(bytes32 route) external nonReentrant returns (uint256 usdcIn, uint256 unbOut) {
        bytes32 k = _heldKey(msg.sender, route);
        uint256 h = _heldOn[k];
        if (h == 0) revert ZeroAmount();
        (usdcIn, unbOut) = _buyCapped(h);
        _heldOn[k] = h - usdcIn;
        heldOf[msg.sender] -= usdcIn;
        heldBuffer -= usdcIn;
        uint256 filled = _addFilled(msg.sender, unbOut);
        _stakeFor(msg.sender, route, unbOut);
        emit HeldStaked(msg.sender, route, usdcIn, unbOut, filled);
    }

    /// @dev Stakes `amount` of `who`'s UNB held here on `route` (`RouteStakes.stakeFor`): one place for the call
    ///      (`_quote`).
    function _stakeFor(address who, bytes32 route, uint256 amount) private {
        stakes.stakeFor(who, route, amount);
    }

    /// @notice `wallet`'s withheld USDC waiting to be swapped and staked on `route`.
    function heldOn(address wallet, bytes32 route) external view returns (uint256) {
        return _heldOn[_heldKey(wallet, route)];
    }

    /// @dev Keyed by the wallet's fraud count, so a fraud proof voids every route's part at once.
    function _heldKey(address who, bytes32 route) private view returns (bytes32) {
        return keccak256(abi.encode(who, route, _bond[who].frauds));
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
        (usdcIn, unbBurned) = _buyCapped(buffer - reimbursed);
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
    ///         live under that contributor, who joins the network here if it hasn't (R6.8: the chain first learns of its
    ///         listing now, and withholds its claims from then on). The contributor already holding it keeps its entry as it was, live or delisted, so showing
    ///         one of its listings never undoes its own delisting, and an earlier listing of its own naming no site never
    ///         turns a route's entry into a skill's, whose lines pay no site (R4.9, R4.13).
    ///         `route` is the key of the route the listing names (`Listings.routeKeyOf`), whose pool the entry's lines feed;
    ///         it is set when the entry moves to a new contributor, with `domainHash`.
    function creditEntry(bytes32 entryId, address contributor, bytes32 domainHash, bytes32 route) external {
        if (msg.sender != address(listings)) revert NotAuthorized();
        Entry storage e = _entries[entryId];
        if (e.contributor != contributor) {
            if (_isLive(e)) _count(e.contributor, _routeOf(e, entryId), false);
            _list(e, contributor);
            e.route = route;
            e.domainHash = domainHash;
            _count(contributor, route, true);
        }
    }

    /// @dev Makes `who` an entry's contributor and the entry live under its tenure now, joining it if it hasn't. An entry
    ///      that moves to another contributor serves the route `creditEntry` names from then on.
    function _list(Entry storage e, address who) private {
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
    ///         restores a withdrawn listing). A wallet that left joins again here, paying nothing (R6.8). An entry
    ///         is first listed by the claim that shows its signed listing (`listings`); nothing else writes one.
    function relistEntry(bytes32 entryId) external {
        Entry storage e = _entries[entryId];
        if (e.contributor != msg.sender) revert NotContributor();
        if (_isLive(e)) revert EntryNotLive();
        _list(e, msg.sender);
        _count(msg.sender, _routeOf(e, entryId), true);
        emit EntryRelisted(entryId, msg.sender);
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

    /// @notice An entry as a client reads it. `live` is false for an entry no line can be paid on: its contributor may
    ///         relist after a leak proof, but a takedown holds for good (R6.36), and a client that read it live would pay
    ///         for a body whose every claim reverts, leaving its server unpaid. `RouteStakes.takenDown` keys by
    ///         contributor and route; a node's own record of a takedown keys by body, so this is what it reads for the rest.
    function entry(bytes32 entryId)
        external
        view
        returns (address contributor, bytes32 domainHash, uint256 fee, bool live)
    {
        Entry storage e = _entries[entryId];
        contributor = e.contributor;
        live = _isLive(e) && !stakes.takenDown(keccak256(abi.encode(contributor, _routeOf(e, entryId))));
        return (contributor, e.domainHash, feeOf[contributor], live);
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

    /// @notice Collects what the caller's stake earned from `route`'s pool, as a claim of its own (R6.26): half of it
    ///         withheld and staked back on `route` when the caller lists (R6.8, R6.9), like any claim, and the rest
    ///         vesting over VEST_EPOCHS, where a fraud proof could still take it. Pool earnings are not detail fees: no
    ///         payer record or capacity counts them.
    ///         While the caller is marked (R6.33) its pool earnings are burned instead: they join the burn buffer.
    function collectPool(bytes32 route) external nonReentrant returns (uint256 amount) {
        uint256 burn;
        (amount, burn) = stakes.collect(route, msg.sender);
        burnBuffer += burn;
        // No line to read: earnings are the wallet's as it stands in this epoch.
        Owed memory o = _owed(1, epoch());
        _earn(msg.sender, route, amount, o);
        _withhold(msg.sender, amount, 0, o);
        emit PoolCollected(msg.sender, route, amount);
    }

    /// @notice A forfeit (R6.16, R6.31), only from the route stakes, which judge it and say how much of `who`'s own UNB
    ///         it takes: `amount`, its stake on routes, cooling and frozen included. With a `reporter`, a
    ///         fraud proof against `who`: every claim still vesting and its withheld USDC still waiting (`heldOf`) are
    ///         forfeited too, to the burn buffer, and its entries stop being live;
    ///         the reporter is paid `REPORTER_BPS` of the UNB taken (R6.32) and the rest is burned. Without one, `amount`
    ///         of `who`'s stake backed a route proven fraudulent and is burned. Own UNB already out of the bond, cooled
    ///         and free, is no part of it. `usdcBurn` more joins the burn buffer: pool earnings the forfeit took.
    function forfeit(address who, uint256 amount, address reporter, uint256 usdcBurn) external {
        if (msg.sender != address(stakes)) revert NotAuthorized();
        BondState storage b = _bond[who];
        if (reporter != address(0)) {
            _out(b);
            // Withheld USDC still waiting is forfeited like a claim still vesting.
            b.frauds += 1;
            uint256 h = heldOf[who];
            heldOf[who] = 0;
            heldBuffer -= h;
            usdcBurn += h;
            Vest[VEST_EPOCHS] storage vs = _vesting[who];
            for (uint256 i; i < VEST_EPOCHS; ++i) {
                if (vs[i].epoch + VEST_EPOCHS > epoch()) {
                    usdcBurn += vs[i].amount;
                    vs[i].amount = 0;
                }
            }
        }
        if (amount > b.filled) amount = b.filled;
        b.filled -= amount;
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
        // Each line pays its contributor and at most each of its holders, and a line's holders are bounded by
        // `MAX_SERVERS` however many the payer wrote (`_payHolders`), so a claim's ledger is sized by what the submitter
        // chose and never by an array the payer controls.
        uint256 earners = n;
        for (uint256 i; i < n; ++i) {
            uint256 h = lines[i].holders.length;
            earners += h > MAX_SERVERS ? MAX_SERVERS : h;
        }
        Owed memory o = _owed(earners, type(uint64).max);
        bytes32 last;
        for (uint256 i; i < n; ++i) {
            bytes32 d = voucherDigest(vs[i]);
            if (d != last) {
                _verify(vs[i], agentSigs[i]);
                last = d;
            }
            if (vs[i].epoch < o.at) o.at = vs[i].epoch;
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
        if (expiry != 0 && expiry <= uint256(v.epoch) * epochBlocks) revert AgentExpired();

        uint64 now_ = epoch();
        if (now_ < v.epoch || now_ > v.epoch + CLAIM_WINDOW) revert OutsideClaimWindow();
        // The key has now acted for the payer: its signature, checked above, is its consent to be the payer's.
        if (!k.used) {
            k.used = true;
            // Joins the payer's and the key's sets, the smaller under the larger's root (the payer's, on a tie).
            address a = controllerOf(v.payer);
            address b = controllerOf(v.agent);
            if (a != b) {
                if (_below[a] < _below[b]) (a, b) = (b, a);
                _up[b] = a;
                _below[a] += _below[b] + 1;
            }
        }
    }

    function _claim(Voucher calldata v, Line calldata line, bytes32[] calldata proof, Owed memory o) private {
        bytes32 leaf = lineLeaf(line);
        if (!MerkleProof.verifyCalldata(proof, v.receiptsRoot, leaf)) revert BadProof();

        bytes32 key = keccak256(abi.encode(v.payer, v.agent, v.epoch, leaf));
        if (spentLine[key]) revert LineSpent();
        spentLine[key] = true;

        uint256 amount = line.amount;
        Entry storage e = _entries[line.entryId];
        address contributor = e.contributor;
        if (contributor == address(0)) revert UnknownEntry();
        // A line that pays nothing, or less than the contributor's fee, is no use of the entry: it checks nothing, renews
        // no stake, counts no payer (`stakes.line`) and is none of the payer's paid lines (R4.20). The fee is read now, at
        // the claim: a line signed before a raise doesn't count (docs/MONEY.md §7, a known gap; raise fees with notice).
        bool counts = line.passed && amount != 0 && amount >= feeOf[contributor];
        // Counts the line, and lets a failed one be paid only past its payer's cap (R4.20, R4.22). Within it the line is
        // recorded as shown and pays nobody, so a free failure takes nothing from the deposit or the key's cap.
        if (!failures.count(v.payer, v.agent, v.epoch, v.lines, v.passedLines, line.passed, counts, contributor, amount)) return;

        uint256 claimed = _claimed[v.payer][v.agent][v.epoch] + amount;
        if (claimed > v.cumulative) revert OverCumulative();
        (uint256 cap,) = termsFor(v.payer, v.agent, v.epoch);
        if (claimed > cap) revert OverCap();
        _claimed[v.payer][v.agent][v.epoch] = claimed;

        bytes32 route = _routeOf(e, line.entryId);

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
        uint256 used; // the line's price when it counts (R4.33), for the route's paid use (R6.38)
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
            paid = site + _payHolders(v, line.holders, amount * HOLDERS_PCT / 100, route, o);
            // The contributor share splits between the serving entry and its route's pool (R6.25): the pool takes its
            // 30% only while stake counts on the route, and otherwise the entry is paid it too. A passed line may be a
            // check on the route for the entry's contributor and for the payer (R6.27, R6.29), whoever submits it; the
            // route stakes judge. A failed line past the cap pays the same way but is never a check (R6.27): it goes to
            // the books as the contributor's own.
            toContributor = amount * CONTRIB_PCT / 100;
            pool = Bond.poolPart(toContributor);
            if (counts) {
                checker = v.payer;
                used = amount; // a counting line (R4.33): the route's paid use grows by it (R6.38)
            }
        }
        // Its use paid by other identities, however it is claimed, opens its credit's window once it adds up to the
        // amount `Listings` sets, not the contributor's own fee (R2.18).
        if (counts && !e.used && v.payer != contributor) e.used = listings.creditPaid(line.entryId, amount);
        uint256 pooled = stakes.line(route, pool, contributor, checker, line.entryId, used);
        if (toContributor > pooled) _earn(contributor, route, toContributor - pooled, o);
        // The burn takes the remainder: the 5% burn share, the holders' share no one served, and the rounding dust,
        // so the shares always sum to the fee exactly (formal/UnbEconomy.lean, split_conserves, call_split_conserves).
        // It joins the burn buffer with the rest of the call's, once, and `burnBatch` buys UNB with it and burns that.
        o.burn += amount - paid - platformCut - toContributor;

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

    /// @dev Splits the serving share `share` equally among the distinct servers the line names (R4.3, R7.6). A seeder
    ///      needs no hold record to be paid (R7.3). The payer chooses the line, so a server that is the payer's own
    ///      wallet or one of its agent keys is paid nothing: naming itself never wins a payer back the share. Each
    ///      server's part is added to the call's ledger `o` under the line's `route`, withheld and vested once with the
    ///      rest (`_settle`). Returns what was paid; the caller burns the rest with the burn share.
    function _payHolders(Voucher calldata v, address[] calldata holders, uint256 share, bytes32 route, Owed memory o)
        private
        returns (uint256 paid)
    {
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
            _earn(q[j], route, each, o);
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
        (total,) = _ring(who);
    }

    /// @notice What `who` has still vesting: not yet withdrawable, and clawable by a fraud proof.
    function vestingOf(address who) external view returns (uint256 total) {
        (, total) = _ring(who);
    }

    /// @dev `who`'s claims, read from the ring: what has vested (with what matured out of it) and what is still vesting.
    function _ring(address who) private view returns (uint256 vested, uint256 vesting) {
        Vest[VEST_EPOCHS] storage vs = _vesting[who];
        uint64 nowEpoch = epoch();
        vested = _matured[who];
        for (uint256 i; i < VEST_EPOCHS; ++i) {
            if (vs[i].epoch + VEST_EPOCHS <= nowEpoch) vested += vs[i].amount;
            else vesting += vs[i].amount;
        }
    }
}
