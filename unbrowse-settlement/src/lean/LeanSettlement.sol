// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IERC20Metadata} from "@openzeppelin/contracts/token/ERC20/extensions/IERC20Metadata.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {EIP712} from "@openzeppelin/contracts/utils/cryptography/EIP712.sol";
import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";
import {MerkleProof} from "@openzeppelin/contracts/utils/cryptography/MerkleProof.sol";
import {ReentrancyGuardTransient} from "@openzeppelin/contracts/utils/ReentrancyGuardTransient.sol";
import {IUnbPool} from "./IUnbPool.sol";
import {Domains} from "./Domains.sol";
import {Listings, IIdentityRegistry} from "./Listings.sol";
import {ICoinFetch, ICoinStakes, ICoinBounties} from "../coins/ICoins.sol";
import {Permit2Pull} from "./Permit2Pull.sol";

/// @dev The EIP-3009 pull USDC has on Arc (FiatTokenV2_2), in its `bytes` form: an account with code (a smart
///      wallet) answers by ERC-1271, any other by ECDSA.
interface IERC3009 {
    function receiveWithAuthorization(
        address from,
        address to,
        uint256 value,
        uint256 validAfter,
        uint256 validBefore,
        bytes32 nonce,
        bytes calldata signature
    ) external;
}

/// @dev A token that can burn its holder's own balance. UNB is burned this way when it can be; one without `burn` is
///      sent to the burn address instead.
interface IBurnable {
    function burn(uint256 amount) external;
}

/// @title Unbrowse Settlement
/// @notice Deposits, agent keys, listings, the website escrow, the burn buffer and direct claims. There are no epochs
///         to post: whoever holds a passed receipt line claims it with its Merkle proof and the agent's voucher
///         signature, and it is paid from the payer's deposit at once.
/// @dev Each claimed line of price `p` splits three ways (R4.1, `decide.one-part-to-stake`): the route's share
///      `⌊0.65·p⌋` goes to the entry's coin (`CoinFetch.onLine`: earlier verified stake is paid in USDC and the rest
///      buys the coin for the payer, staked; with no coin yet, it is owed to the credited contributor, `coin.split`),
///      the website's share `⌊0.30·p⌋` accrues to its domain's escrow or is paid to the wallet `domains` names, and the
///      remainder, at least one unit of any positive price, joins the burn buffer (R4.2, R4.6). There is no bond, no
///      withholding, no platform or server share and no forfeit (`bond.none`, `fraud.none`): every share is paid
///      when its line is claimed.
///
///      A claim settles its own books first: the line is spent, the deposit debited, the site paid or escrowed and the
///      burn buffered. Only then does it call the coin contracts, in this order: `CoinBounties.onCountingLine` and
///      `CoinFetch.onLine` once per entry and payer, summed over the call's lines, then `CoinStakes.noteLine` once per
///      line, after every payment, so a line's own check never makes its payer or lister earn from it. Each of those
///      calls gets all of its gas or the claim reverts whole (`LowGas`), so nobody can starve one to change what it
///      does; whatever a call does with that gas, the claim stands. A route share whose call fails waits here
///      (`routeHeld`) for anyone to send on (`sendHeld`). Every entry point that changes state refuses to run inside
///      another (one transient lock), so nothing a coin contract does can come back into a claim.
///
///      Nothing here has an owner or an admin (R10.3, R1.10): every address is fixed at construction and no function
///      is callable only by one party. The coin contracts are deployed first, naming the address this contract will
///      have, and its constructor checks that each names it back. The two currencies meet only in the pool named at
///      construction (R9.27): the burn buffer buys UNB there to burn (R4.6), and `CoinFetch` buys there for the coin.
contract LeanSettlement is EIP712, ReentrancyGuardTransient {
    using SafeERC20 for IERC20;

    // ─────────────────────────────────────────────────────────────── types

    /// @notice A running voucher, signed by the agent key (R3.13). `cumulative` only grows within an epoch and
    ///         `receiptsRoot` covers every receipt line so far, so the latest voucher proves every line before it.
    ///         `cumulative` is the most the claimed lines' amounts may add up to. `lines` counts every line so far and
    ///         `passedLines` the passed ones: the payer's own word on how many failed. The contract reads neither count:
    ///         a failed line is free whatever they say (`decide.failed-fetch-always-free`); a server may judge a payer
    ///         by them.
    struct Voucher {
        address payer;
        address agent;
        uint64 epoch;
        uint256 cumulative;
        uint64 lines;
        uint64 passedLines;
        bytes32 receiptsRoot;
    }

    /// @notice One receipt line. `holders` are the nodes that served the use (R3.14 `server`); the first is the line's
    ///         server, whose identity `CoinStakes.noteLine` compares with the payer's (`coin.check`). `bounty` is carried
    ///         in the leaf as the node writes it and read by nothing: bounties release by confirmation and by use now
    ///         (`CoinBounties`), never by a named line.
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

    /// @notice The most generous terms a key held while vouchers for one epoch could be signed: a
    ///         re-authorisation never judges them by lower terms set later.
    struct Terms {
        uint256 capPerEpoch; // zero means nothing kept for that epoch
        uint64 expiry;
    }

    /// @notice A listed entry, live while `live` holds. `domainHash` is the site its listing names, whose escrow takes
    ///         the site share; `used` says a claim has paid a use of it by another payer, which opens its credit's
    ///         window (`Listings.creditPaid`).
    ///
    ///         Its price is the one its credited listing's signed terms list (`Listings`), recorded when the entry is
    ///         first credited and changed only by a newer listing of it (`repriceEntry`). A change takes effect from the
    ///         next epoch, and the epochs a voucher can still be claimed for keep the price they had (`priceAt`):
    ///         `price` from `priceFrom` on, `prior` from `priorFrom` up to it, `oldest` before. With a claim window of one
    ///         epoch (`CLAIM_WINDOW`) these three cover every epoch a line can be claimed for.
    struct Entry {
        address contributor;
        bool live;
        bool used;
        uint64 priceFrom;
        bytes32 domainHash;
        uint96 price;
        uint96 prior;
        uint64 priorFrom;
        uint96 oldest;
    }

    /// @dev What one `claimBatch` call owes the coin contracts, gathered over its lines and sent at the end: per entry
    ///      and payer, the route shares (`route`) and the price of every counting line (`used`); per line, whether it
    ///      counted; and the burn share, added to the burn buffer once.
    struct Owed {
        bytes32[] entry;
        address[] payer;
        uint256[] route;
        uint256[] used;
        bool[] counting;
        uint256 n;
        uint256 burn;
    }

    /// @notice Why a swap through the pool wasn't made.
    enum NoSwap {
        NoPool, // kept for the error's encoding: the constructor refuses a zero pool, so it no longer happens
        NoLiquidity, // the pool has nothing to sell, or the amount buys nothing
        PriceImpact, // the swap would move the pool more than MAX_IMPACT_BPS
        PoolFailed // the pool reverted, took other than the amount, or paid under its quote
    }

    // ─────────────────────────────────────────────────────────────── constants

    /// @notice What a deposit by signature pays for (Permit2's witness): the account credited, the signer's own, and
    ///         the amount.
    bytes32 public constant DEPOSIT_TYPEHASH = keccak256("Deposit(address account,uint256 amount)");
    string private constant DEPOSIT_WITNESS =
        "Deposit witness)Deposit(address account,uint256 amount)TokenPermissions(address token,uint256 amount)";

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

    /// @dev The detail-fee split (R4.1, `fees.contributor` 0.65, `fees.website` 0.30; `fees.server` and `fees.platform`
    ///      are zero): the route's share and the site's, each rounded down; the burn takes the remainder, at least
    ///      `fees.burn` 0.05 of the price and at least one unit of any positive price (R4.2).
    uint256 private constant ROUTE_PCT = 65;
    uint256 private constant SITE_PCT = 30;
    uint256 private constant BPS = 10_000;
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
    /// @notice The most of the pool's USDC reserve one `burnBatch` swaps, in basis points (R4.6,
    ///         `fees.burn_batch_max_share`, 0.5%). What the cap leaves waits in the buffer for a later epoch.
    uint256 private constant BURN_BATCH_BPS = 50;
    /// @notice The margin m over the gas a `burnBatch` caller is repaid (R4.6, `fees.batch_margin`, 10%): W = g·(1 + m).
    ///         It is the one repayment of gas left; there is no relayer (spec §79).
    uint256 private constant BATCH_MARGIN_BPS = 1000;
    /// @notice The gas a `burnBatch` is repaid for, whatever it used: a little over what one takes through the v4
    ///         adapter (`V4UnbPool`) with every account cold, the transaction's own 21,000 included (measured 401,656;
    ///         327,547 through the stand-in pool; `test_aBurnBatchsGasThroughThePool`,
    ///         `test_burnBatchRepaysItsCallerGasPlusTheMargin`). Fixed, so a caller can't raise it by spending more;
    ///         priced at the base fee, which a caller can't set either (R1.7).
    uint256 private constant BATCH_GAS = 450_000;

    /// @notice The gas `CoinBounties.onCountingLine` gets for one entry and payer: about twice its most on cold storage.
    uint256 public constant COUNT_GAS = 300_000;
    /// @notice The gas `CoinStakes.noteLine` gets for one line: about twice its most on cold storage, with two checks
    ///         and the deepest controller sets.
    uint256 public constant NOTE_GAS = 1_400_000;
    /// @notice What the route leg needs beyond the fetch's own buy allowance: the transfer, paying earlier stake and
    ///         marking the coin's price, on cold storage, with margin.
    uint256 public constant ROUTE_OVERHEAD = 500_000;

    // ─────────────────────────────────────────────────────────────── state

    /// @notice The fee currency: USDC (spec §41). Deposits, claims and the split settle in it.
    IERC20 public immutable usdc;
    /// @notice UNB, which the burn buffer buys and burns (R4.6).
    IERC20 public immutable unb;
    /// @notice One epoch, in this chain's blocks: 24 hours of them, set at deploy (R1.28). Blocks, never timestamps: a
    ///         proposer can skew a block's timestamp, and with it every delay an epoch times, without blocks passing.
    uint64 public immutable epochBlocks;
    /// @notice The UNB/USDC pool the burn buffer swaps through (R9.27), the one `CoinFetch` buys through, fixed at
    ///         construction like every other address here (R10.3). Its pair is this contract's own USDC and UNB.
    IUnbPool public immutable pool;
    /// @notice The DNSSEC verifier domain proofs are checked by (R4.14): ENS's DNSSEC oracle, made by `domains`'s
    ///         constructor, with its algorithms and digests fixed and no owner left to change them. Its trust anchors,
    ///         the root's DS records, are its `anchors()`. Listings reads it to put a site's name in its one form.
    address public immutable dnssec;
    /// @notice Where domains are proven, by DNSSEC alone, and their escrow released (R4.14), and their site policy
    ///         kept (R4.17). Deployed before this contract, naming it; the only caller of `payEscrow`.
    Domains public immutable domains;
    /// @notice Where listings shown at first claim are checked and credited (R2.14 to R2.18). Made by this contract's
    ///         constructor; the only caller of `creditEntry`.
    Listings public immutable listings;
    /// @notice Where each line's route share goes (`coin.fetch-pays`, `coin.fetch-buys`, `coin.split`).
    ICoinFetch public immutable fetch;
    /// @notice Where each line is noted for checks (`coin.check`).
    ICoinStakes public immutable coinStakes;
    /// @notice Where each counting line's price is counted for bounties released by use (`coin.bounty-by-use`).
    ICoinBounties public immutable coinBounties;
    /// @notice The chain's Permit2 (`arc.permit2`), as the route-coin contracts name it: what `depositWithPermit` pulls
    ///         through. Zero on a chain with none, where only the plain deposits take USDC.
    address public immutable PERMIT2;
    /// @notice Burn shares in USDC waiting to be swapped for UNB and burned (R4.6): each claim adds its share, and
    ///         `burnBatch` spends it, once an epoch. It is part of the USDC this contract owes.
    uint256 public burnBuffer;
    /// @notice The first epoch `burnBatch` may swap in: the last batch's epoch plus one, so zero means none yet.
    uint256 public nextBurnEpoch;
    /// @notice Route shares whose call into `fetch` failed, waiting here to be sent on (`sendHeld`), in all. Part of the
    ///         USDC this contract owes.
    uint256 public heldRoute;
    /// @notice keccak256(entryId, payer) => the route shares of that entry and payer waiting here (`sendHeld`).
    mapping(bytes32 => uint256) public routeHeld;
    /// @dev The gas the route leg gets: the fetch's buy allowance with its own margin, and `ROUTE_OVERHEAD`.
    uint256 private immutable _routeGas;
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

    mapping(bytes32 => Entry) private _entries;

    mapping(bytes32 => uint256) public escrow;

    /// @dev listing root => the block it was first posted in (zero: never posted).
    mapping(bytes32 => uint64) private _rootBlock;

    // ─────────────────────────────────────────────────────────────── events

    event Deposited(address indexed payer, uint256 amount);
    event WithdrawRequested(address indexed payer, uint256 amount, uint64 availableAt);
    event Withdrawn(address indexed payer, uint256 amount);
    event AgentAuthorized(address indexed payer, address indexed agent, uint256 capPerEpoch, uint64 expiry);
    event AgentRevoked(address indexed payer, address indexed agent);
    /// @notice A claim call put `usdc` of burn share into the burn buffer, which now holds `buffer`.
    event BurnBuffered(uint256 usdc, uint256 buffer);
    /// @notice The batch of `epoch` bought `unbBurned` UNB with `usdcIn` of the buffer and destroyed it, and repaid
    ///         `caller` `reimbursed` from the buffer for its gas; `left` waits for a later epoch.
    event BurnBatched(
        uint256 indexed epoch,
        address indexed caller,
        uint256 usdcIn,
        uint256 unbBurned,
        uint256 reimbursed,
        uint256 left
    );
    /// @notice `entryId`'s price is `price` for vouchers of epoch `from` on: recorded at its first credit, or listed
    ///         anew by its contributor (`repriceEntry`).
    event EntryPriced(bytes32 indexed entryId, uint256 price, uint64 from);
    event EntryDelisted(bytes32 indexed entryId, address indexed contributor, uint64 releaseAt);
    /// @notice `entryId` came back into the live set (`relistEntry`): the event that undoes an `EntryDelisted` for
    ///         readers of the record, who otherwise read the entry as ended for good.
    event EntryRelisted(bytes32 indexed entryId, address indexed contributor);
    /// @notice A passed receipt line was claimed and paid. A failed line pays nobody and emits nothing here: it is
    ///         only noted (`ICoinStakes.noteLine`).
    event Claimed(
        address indexed payer,
        address indexed agent,
        bytes32 indexed entryId,
        uint256 amount,
        uint256 index,
        bool passed
    );
    event RootPosted(bytes32 indexed root, address indexed poster, uint64 blockNumber);
    /// @notice A call into a coin contract failed inside a claim and the claim stood: `leg` 0 the bounties' count, 1 the
    ///         route share (`usdc` of it now waits in `routeHeld`), 2 the stakes' note.
    event LegFailed(uint8 indexed leg, bytes32 indexed entryId, address indexed payer, uint256 usdc);
    /// @notice `usdc` of route share waiting for `entryId` and `payer` was sent on to `fetch`.
    event HeldSent(bytes32 indexed entryId, address indexed payer, uint256 usdc);

    // ─────────────────────────────────────────────────────────────── errors

    error ZeroAmount();
    /// @notice A payment by signature that didn't bring exactly the amount signed (`depositWithPermit`).
    error NotReceived(uint256 expected, uint256 received);
    error InsufficientSpendable();
    error NothingPending();
    error TooEarly();
    error BadCap();
    error NotAuthorized();
    error BadParam();
    error EntryNotLive();
    error UnknownEntry();
    error NotContributor();
    error ZeroAddress();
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
    error NotWired();
    error WrongPool();
    error Refused(NoSwap why);
    error LowGas();

    /// @param pool_ The UNB/USDC pool the burn buffer and the fetch swap through, for good.
    /// @param domains_ The domain proofs, deployed before with this contract's address and epoch length; any other is
    ///        refused (`NotWired`).
    /// @param fetch_ The route shares' destination, deployed before naming this contract, `coinStakes_`, this USDC and
    ///        `pool_`; any other is refused (`NotWired`), as are stakes and bounties that don't name this contract and
    ///        the coins this fetch buys.
    constructor(
        IERC20 usdc_,
        IERC20 unb_,
        uint64 epochBlocks_,
        IUnbPool pool_,
        IIdentityRegistry identity_,
        Domains domains_,
        ICoinFetch fetch_,
        ICoinStakes coinStakes_,
        ICoinBounties coinBounties_
    ) EIP712("Unbrowse Settlement", "1") {
        if (address(usdc_) == address(0) || address(unb_) == address(0) || address(pool_) == address(0)) {
            revert ZeroAddress();
        }
        if (epochBlocks_ == 0) revert ZeroAmount();
        uint8 usdcDecimals = IERC20Metadata(address(usdc_)).decimals();
        if (usdcDecimals > 18) revert BadParam();
        // Gas counts in 18 decimals (on Arc it is USDC); `burnBatch` repays it in the token's own units.
        _gasPerUsdcUnit = 10 ** (18 - usdcDecimals);
        usdc = usdc_;
        unb = unb_;
        epochBlocks = epochBlocks_;
        if (pool_.usdc() != address(usdc_) || pool_.unb() != address(unb_)) revert WrongPool();
        pool = pool_;
        if (address(domains_.settlement()) != address(this) || domains_.epochBlocks() != epochBlocks_) {
            revert NotWired();
        }
        domains = domains_;
        dnssec = domains_.dnssec();
        // The coin contracts were deployed first, naming this address; each must name it, and one another, back.
        if (
            address(fetch_.SETTLEMENT()) != address(this) || address(fetch_.USDC()) != address(usdc_)
                || address(fetch_.POOL()) != address(pool_) || address(fetch_.STAKES()) != address(coinStakes_)
                || address(coinStakes_.SETTLEMENT()) != address(this) || coinStakes_.FETCH() != address(fetch_)
                || coinStakes_.BOUNTIES() != address(coinBounties_)
                || address(coinBounties_.SETTLEMENT()) != address(this)
                || address(coinBounties_.POOL()) != address(pool_)
                || address(coinStakes_.COINS().SETTLEMENT()) != address(this)
                || address(coinStakes_.COINS().UNB()) != address(unb_)
        ) revert NotWired();
        fetch = fetch_;
        coinStakes = coinStakes_;
        coinBounties = coinBounties_;
        PERMIT2 = coinStakes_.COINS().PERMIT2();
        uint256 fg = fetch_.FETCH_GAS();
        _routeGas = fg + fg / 16 + ROUTE_OVERHEAD;
        listings = new Listings(this, identity_);
    }

    // ─────────────────────────────────────────────────────────────── the pool (R9.27)

    /// @notice Buys UNB with at most `usdcMax` of this contract's USDC, and at most BURN_BATCH_BPS of the pool's USDC,
    ///         and returns what was sold and bought. Callable only by this contract (`burnBatch`), so that a swap that
    ///         fails for any reason (the pool reverts, takes the wrong amount, pays under its quote) unwinds whole.
    /// @dev The quote is the swap's minimum out, so the burn gets at least the UNB it was priced at.
    function poolBuy(uint256 usdcMax) external returns (uint256 usdcIn, uint256 unbOut) {
        if (msg.sender != address(this)) revert NotAuthorized();
        IUnbPool p = pool;
        usdcIn = usdcMax;
        // At most BURN_BATCH_BPS of the pool's USDC (R4.6), well inside MAX_IMPACT_BPS on a constant-product pool.
        uint256 most = p.steadyReserveUsdc() * BURN_BATCH_BPS / BPS;
        if (most < usdcIn) usdcIn = most;
        unbOut = usdcIn == 0 ? 0 : p.steadyQuoteUnbOut(usdcIn);
        if (unbOut == 0) revert Refused(NoSwap.NoLiquidity);
        // The sliver is at least one unit, so a swap of a few units of a USDC with few decimals is probed too, and the
        // two quotes are compared at their own sizes: rounding the sliver down never makes the probe more lenient.
        uint256 sliver = usdcIn / IMPACT_PROBE;
        if (sliver == 0) sliver = 1;
        if (unbOut * sliver * BPS < p.steadyQuoteUnbOut(sliver) * usdcIn * (BPS - MAX_IMPACT_BPS)) {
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

    /// @dev This contract's balance of `t`: one place for the call, which keeps the contract small.
    function _balance(IERC20 t) private view returns (uint256) {
        return t.balanceOf(address(this));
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

    /// @notice Deposits `amount` for `owner`, pulled through Permit2 (`arc.permit2`) under `owner`'s signature instead of
    ///         an allowance: `owner` signs `amount` USDC to this contract under `nonce` and `deadline`, bound to its own
    ///         account and the amount (`DEPOSIT_TYPEHASH`). Anyone may submit it; the deposit is `owner`'s. It is
    ///         credited only once exactly `amount` has arrived (audit K2-1), whatever the Permit2 named at deployment
    ///         does. One Permit2 nonce space per owner is shared by all five
    ///         `...WithPermit` entry points (and by every other Permit2 spender the wallet signs for): a client picks
    ///         nonces wallet-wide. Whoever holds the signature chooses when it runs, up to its deadline: clients sign
    ///         short deadlines (audit K2-4, K2-5).
    function depositWithPermit(address owner, uint256 amount, uint256 nonce, uint256 deadline, bytes calldata sig)
        external
        nonReentrant
    {
        if (amount == 0) revert ZeroAmount();
        bytes32 witness = keccak256(abi.encode(DEPOSIT_TYPEHASH, owner, amount));
        uint256 before = _balance(usdc);
        Permit2Pull.pull(PERMIT2, address(usdc), amount, owner, nonce, deadline, witness, DEPOSIT_WITNESS, sig);
        uint256 received = _balance(usdc) - before;
        if (received != amount) revert NotReceived(amount, received);
        _accounts[owner].balance += amount;
        emit Deposited(owner, amount);
    }

    /// @notice Deposits `amount` for `to`, drawn from `from` under an EIP-3009 authorisation `from` signed with this
    ///         contract as payee (`receiveWithAuthorization`, which Arc's USDC has): no approval first, and anyone may
    ///         submit it. The authorisation's nonce is `keccak256(abi.encode(to, salt))`, so the account credited is
    ///         part of what `from` signed and no submitter can credit another; USDC refuses a nonce used twice.
    function depositWithAuthorization(
        address from,
        address to,
        uint256 amount,
        uint256 validBefore,
        bytes32 salt,
        bytes calldata sig
    ) external nonReentrant {
        if (amount == 0) revert ZeroAmount();
        IERC3009(address(usdc))
            .receiveWithAuthorization(from, address(this), amount, 0, validBefore, keccak256(abi.encode(to, salt)), sig);
        _accounts[to].balance += amount;
        emit Deposited(to, amount);
    }

    /// @notice Asks to withdraw. Adds to any pending amount and restarts the delay, so every
    ///         pending unit waits the full two epochs after its last request.
    function requestWithdraw(uint256 amount) external nonReentrant {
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
    function authorizeAgent(address agent, uint256 capPerEpoch, uint64 expiry) external nonReentrant {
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
    function revokeAgent(address agent) external nonReentrant {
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
    ///         controller are one party wherever the contracts count parties (a payer's paid use, a bounty's use). Both
    ///         sides signed for each join (the grant and the voucher), and revoking or letting a key expire later doesn't
    ///         undo it: what the key did for the payer it did as the payer's.
    function controllerOf(address who) public view returns (address) {
        for (address u = _up[who]; u != address(0); u = _up[who]) {
            who = u;
        }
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

    // ─────────────────────────────────────────────────────────────── the burn (R4.6)

    /// @notice Swaps the burn buffer for UNB through the pool and destroys the UNB (R4.6): burned, when the token can
    ///         burn, else sent to the burn address. Anyone may call it, and it runs at most once an epoch. One swap
    ///         takes at most BURN_BATCH_BPS of the pool's USDC reserve; what that leaves waits for a later epoch. The
    ///         caller is repaid from the buffer at BATCH_GAS gas at the block's base fee, plus the batch margin
    ///         (`fees.batch_margin`). A batch whose swap can't be made (no liquidity, too much price impact, a pool that
    ///         breaks its word) reverts with `Refused(why)`: nothing moves, and the epoch's batch is still to run. A
    ///         buffer no bigger than the repayment is refused (`ZeroAmount`) and waits.
    /// @dev Gas reads as USDC (on Arc the gas is USDC), so no price feed enters the repayment; on a chain whose gas is
    ///      another token it is that token's count read as USDC, not a price. A gas estimate made at a base fee of zero
    ///      skips the repayment's transfer and comes in about 25,000 short: send it with a limit of BATCH_GAS or more.
    function burnBatch() external nonReentrant returns (uint256 usdcIn, uint256 unbBurned, uint256 reimbursed) {
        uint256 e = epoch();
        if (e < nextBurnEpoch) revert TooEarly();
        nextBurnEpoch = e + 1;
        reimbursed = block.basefee * (BATCH_GAS * (BPS + BATCH_MARGIN_BPS) / BPS) / _gasPerUsdcUnit;
        uint256 buffer = burnBuffer;
        if (reimbursed >= buffer) revert ZeroAmount();
        (usdcIn, unbBurned) = this.poolBuy(buffer - reimbursed);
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
    ///         earliest. Moving an entry to another contributor makes it live under that contributor. The contributor
    ///         already holding it keeps its entry as it was, live or delisted, so showing one of its listings never undoes
    ///         its own delisting. `price` is what the credited listing's signed terms list. At the first credit it is the
    ///         entry's price for every epoch. When the credit moves to another contributor it holds from the next epoch,
    ///         and this epoch and the last, the ones a voucher can still be claimed in, are judged at the lower of the
    ///         price they held and this one (audit K1 F1): whoever held the credit before, a squatter among them, never
    ///         raises the bar on the new contributor's lines, even ones signed before its price existed.
    function creditEntry(bytes32 entryId, address contributor, bytes32 domainHash, uint256 price)
        external
        nonReentrant
    {
        if (msg.sender != address(listings)) revert NotAuthorized();
        Entry storage e = _entries[entryId];
        address previous = e.contributor;
        if (previous != contributor) {
            e.contributor = contributor;
            e.live = true;
            e.domainHash = domainHash;
            if (previous == address(0)) {
                uint96 p = _price96(price);
                (e.price, e.prior, e.oldest, e.priceFrom, e.priorFrom) = (p, p, p, 0, 0);
                emit EntryPriced(entryId, p, 0);
            } else {
                _reprice(entryId, e, price, true);
            }
        }
    }

    /// @notice Only `listings`, when the entry's contributor lists it anew at another price: the entry's price becomes
    ///         `price` from the next epoch on. Listed anew by `Listings.relist`, vouchers of this epoch and the last keep
    ///         the price they had (`lower` false). Shown in place of an older version of its own listing
    ///         (`Listings.show`, `showAndClaim`), those two epochs are judged at the lower of their price and this one
    ///         (`lower`), both the contributor's own signed prices, so whoever showed the older one first doesn't choose
    ///         the bar (audit K1 F1).
    function repriceEntry(bytes32 entryId, uint256 price, bool lower) external nonReentrant {
        if (msg.sender != address(listings)) revert NotAuthorized();
        Entry storage e = _entries[entryId];
        if (e.contributor == address(0)) revert UnknownEntry();
        _reprice(entryId, e, price, lower);
    }

    /// @dev Sets `e`'s price from the next epoch. This epoch's and the last one's stay as they were, or with `lower`
    ///      take the lower of that and the new price. Only those two can still be claimed (`CLAIM_WINDOW`).
    function _reprice(bytes32 entryId, Entry storage e, uint256 price, bool lower) private {
        uint96 p = _price96(price);
        uint64 now_ = epoch();
        uint96 last = _priceAt(e, now_ == 0 ? 0 : now_ - 1);
        uint96 held = _priceAt(e, now_);
        if (lower && (p < last || p < held)) {
            // The two epochs lowered are said as `priceAt` now reads them, the last one's included, so an indexer
            // replaying the events holds the same prices (audit K1-R2).
            if (p < last) last = p;
            if (p < held) held = p;
            if (now_ != 0) emit EntryPriced(entryId, last, now_ - 1);
            emit EntryPriced(entryId, held, now_);
        }
        (e.oldest, e.prior, e.priorFrom, e.price, e.priceFrom) = (last, held, now_, p, now_ + 1);
        emit EntryPriced(entryId, p, now_ + 1);
    }

    /// @dev A listed price beyond `uint96` (more than any deposit could hold) is kept as the most `uint96` holds.
    function _price96(uint256 price) private pure returns (uint96) {
        return price > type(uint96).max ? type(uint96).max : uint96(price);
    }

    function _priceAt(Entry storage e, uint64 ep) private view returns (uint96) {
        if (ep >= e.priceFrom) return e.price;
        if (ep >= e.priorFrom) return e.prior;
        return e.oldest;
    }

    /// @notice The price `entryId` holds a voucher of epoch `ep` to: a passed line counts only when it pays at least
    ///         this, and at least one unit (R4.33).
    /// @dev    Known limit (audit K1 F2): a voucher's epoch is its payer's word. A voucher may be claimed in its own
    ///         epoch or the next (`CLAIM_WINDOW`), and nothing binds its epoch to when it was signed, so a payer's key can
    ///         label a voucher signed in epoch N+1 with epoch N. A raise listed for N+1 therefore binds a payer acting
    ///         against it only from N+2, the epoch after next. That leniency is what keeps an honest line signed in N
    ///         and claimed in N+1 at the price it was signed at; it can't be closed on chain without losing that.
    function priceAt(bytes32 entryId, uint64 ep) external view returns (uint256) {
        return _priceAt(_entries[entryId], ep);
    }

    /// @notice Puts the caller's own entry back in the live set after it delisted it (R2.16: republishing restores a
    ///         withdrawn listing). An entry is first listed by the claim that shows its signed listing (`listings`);
    ///         nothing else writes one.
    function relistEntry(bytes32 entryId) external nonReentrant {
        Entry storage e = _entries[entryId];
        if (e.contributor != msg.sender) revert NotContributor();
        if (e.live) revert EntryNotLive();
        e.live = true;
        emit EntryRelisted(entryId, msg.sender);
    }

    /// @notice Takes the entry out of the live set. Lines already signed for it stay claimable.
    function delistEntry(bytes32 entryId) external nonReentrant {
        Entry storage e = _entries[entryId];
        if (e.contributor != msg.sender) revert NotContributor();
        if (!e.live) revert EntryNotLive();
        e.live = false;
        emit EntryDelisted(entryId, msg.sender, 0);
    }

    /// @notice An entry as a client reads it, and as the coin contracts read it (`ICoinSettlement.entry`): its credited
    ///         contributor, the site its listing names, its price for a voucher of this epoch (`priceAt`), and whether
    ///         it is in the live set.
    function entry(bytes32 entryId)
        external
        view
        returns (address contributor, bytes32 domainHash, uint256 price, bool live)
    {
        Entry storage e = _entries[entryId];
        return (e.contributor, e.domainHash, _priceAt(e, epoch()), e.live);
    }

    // ─────────────────────────────────────────────────────────────── listing roots

    /// @notice Posts the Merkle root of a batch of listing hashes (protocol R2.17). Anyone may,
    ///         at any time, with no bond: a root only proves that each listing under it existed
    ///         by the block it was first posted in, so posting one costs others nothing. A root
    ///         posted again keeps its first block: a later post can't move a listing's priority.
    ///         The poster publishes the leaf list off chain, beside the listings.
    function postRoot(bytes32 root) external nonReentrant {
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
    ///         (`Domains.releaseEscrow`, R4.14).
    function payEscrow(bytes32 domainHash, address to, uint256 amount) external nonReentrant {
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
    /// @dev The one way to claim: a single line is a batch of one. Every line's own books are settled before any coin
    ///      contract is called, and the calls come in the order the head of this contract gives.
    function claimBatch(
        Voucher[] calldata vs,
        bytes[] calldata agentSigs,
        Line[] calldata lines,
        bytes32[][] calldata proofs
    ) external nonReentrant {
        uint256 n = vs.length;
        if (agentSigs.length != n || lines.length != n || proofs.length != n) revert LengthMismatch();
        Owed memory o;
        o.entry = new bytes32[](n);
        o.payer = new address[](n);
        o.route = new uint256[](n);
        o.used = new uint256[](n);
        o.counting = new bool[](n);
        bytes32 last;
        for (uint256 i; i < n; ++i) {
            bytes32 d = voucherDigest(vs[i]);
            if (d != last) {
                _verify(vs[i], agentSigs[i]);
                last = d;
            }
            _claim(vs[i], lines[i], proofs[i], o, i);
        }
        _settle(o);
        // After every payment, so a line's own check never makes its payer or lister earn from it.
        for (uint256 i; i < n; ++i) {
            _noteLine(lines[i], vs[i].payer, vs[i].epoch, o.counting[i]);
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

    function _claim(Voucher calldata v, Line calldata line, bytes32[] calldata proof, Owed memory o, uint256 i)
        private
    {
        bytes32 leaf = lineLeaf(line);
        if (!MerkleProof.verifyCalldata(proof, v.receiptsRoot, leaf)) revert BadProof();

        bytes32 key = keccak256(abi.encode(v.payer, v.agent, v.epoch, leaf));
        if (spentLine[key]) revert LineSpent();
        spentLine[key] = true;

        uint256 amount = line.amount;
        Entry storage e = _entries[line.entryId];
        address contributor = e.contributor;
        if (contributor == address(0)) revert UnknownEntry();
        // A line that pays less than the entry's listed price, or less than one unit, is no use of the entry: it checks
        // nothing, counts for no bounty and sets no flag (R4.33). The price is the one in force for the voucher's epoch
        // (`priceAt`), so a price listed anew after the line was signed never changes whether it counts.
        // A line its contributor's own party paid (`controllerOf`) moves money between one party's pockets: it is paid,
        // but counts for nothing either: no check, no bounty use, no credit window (R6.38).
        uint256 least = _priceAt(e, v.epoch);
        bool counts = line.passed && amount >= (least == 0 ? 1 : least)
            && controllerOf(v.payer) != controllerOf(contributor);
        // A failed line is free, whatever share of its payer's lines fail (`decide.failed-fetch-always-free`): it pays
        // nobody and takes nothing from the deposit or the key's cap. It is still noted, which records nothing since 14 Nov
        // 2026 (`coin.unstake-on-fail`: a payer whose call failed asks its own stake back).
        if (!line.passed) return;

        uint256 claimed = _claimed[v.payer][v.agent][v.epoch] + amount;
        if (claimed > v.cumulative) revert OverCumulative();
        (uint256 cap,) = termsFor(v.payer, v.agent, v.epoch);
        if (claimed > cap) revert OverCap();
        _claimed[v.payer][v.agent][v.epoch] = claimed;

        // The whole deposit backs signed vouchers, pending withdrawals included: that is what the withdrawal delay is
        // for.
        Account storage a = _accounts[v.payer];
        if (amount > a.balance) revert InsufficientDeposit();
        a.balance -= amount;
        if (a.pending > a.balance) a.pending = a.balance;

        // The site's share accrues to its domain's escrow, or, once the domain's wallet is proven by DNSSEC and its wait
        // is over, is paid to that wallet directly (`Domains.payee`, R4.14). A wallet the transfer can't reach
        // leaves it in escrow instead, so no site can stop a claim.
        uint256 site = amount * SITE_PCT / 100;
        address to = domains.payee(e.domainHash);
        if (site == 0 || to == address(0) || !usdc.trySafeTransfer(to, site)) escrow[e.domainHash] += site;
        // The route's share goes to the entry's coin at the end of the call; the burn takes the remainder, the 5% and
        // the rounding dust, so the shares always sum to the price exactly (R4.2).
        uint256 route = amount * ROUTE_PCT / 100;
        o.burn += amount - site - route;
        // Paid use by other identities, however it is claimed, opens its credit's window once it adds up to the sum
        // `Listings` sets, not the contributor's own fee (R2.18).
        if (counts && !e.used) e.used = listings.creditPaid(line.entryId, amount);
        o.counting[i] = counts;
        _owe(line.entryId, v.payer, route, counts ? amount : 0, o);

        emit Claimed(v.payer, v.agent, line.entryId, amount, line.index, line.passed);
    }

    /// @dev Adds a line's route share and, when it counts, its price to what the call owes `id` and `payer`.
    function _owe(bytes32 id, address payer, uint256 route, uint256 used, Owed memory o) private pure {
        uint256 n = o.n;
        for (uint256 j; j < n; ++j) {
            if (o.entry[j] == id && o.payer[j] == payer) {
                o.route[j] += route;
                o.used[j] += used;
                return;
            }
        }
        (o.entry[n], o.payer[n], o.route[n], o.used[n]) = (id, payer, route, used);
        o.n = n + 1;
    }

    /// @dev Settles what a call owes: the burn share into the burn buffer (R4.6), then, for each entry and payer, the
    ///      counting lines' price to the bounties and the route share to the fetch. Each call gets all of its gas or
    ///      the claim reverts whole; a call that fails within it is caught, and a route share it couldn't send waits.
    function _settle(Owed memory o) private {
        if (o.burn != 0) {
            uint256 buffer = burnBuffer + o.burn;
            burnBuffer = buffer;
            emit BurnBuffered(o.burn, buffer);
        }
        for (uint256 j; j < o.n; ++j) {
            if (o.used[j] != 0) _countUse(o.entry[j], o.payer[j], o.used[j]);
            if (o.route[j] != 0) _payRoute(o.entry[j], o.payer[j], o.route[j]);
        }
    }

    // Each call into the coin contracts is made from one function below, so a change to a coin interface touches one
    // place here: `_countUse` (`ICoinBounties.onCountingLine`), `_payRoute` and `sendRoute` (`ICoinFetch.onLine`), and
    // `_noteLine` (`ICoinStakes.noteLine`).

    /// @dev The bounties' count of one entry and payer's counting lines (`coin.bounty-by-use`).
    function _countUse(bytes32 id, address payer, uint256 paid) private {
        _floor(COUNT_GAS);
        try coinBounties.onCountingLine{gas: COUNT_GAS}(id, payer, paid) {}
        catch {
            emit LegFailed(0, id, payer, 0);
        }
    }

    /// @dev One entry and payer's route share to the fetch (`coin.fetch-pays`); held here if the call fails.
    function _payRoute(bytes32 id, address payer, uint256 r) private {
        uint256 g = _routeGas;
        _floor(g);
        try this.sendRoute{gas: g}(id, payer, r) {}
        catch {
            routeHeld[keccak256(abi.encode(id, payer))] += r;
            heldRoute += r;
            emit LegFailed(1, id, payer, r);
        }
    }

    /// @dev The stakes' note of one line (`coin.check`, `rank.counted-stake`). The line's server is the first holder it
    ///      names; a line naming none was served by nobody else.
    function _noteLine(Line calldata l, address payer, uint64 epoch_, bool counting) private {
        address server = l.holders.length == 0 ? payer : l.holders[0];
        _floor(NOTE_GAS);
        try coinStakes.noteLine{gas: NOTE_GAS}(l.entryId, payer, server, epoch_, l.passed, counting) {}
        catch {
            emit LegFailed(2, l.entryId, payer, 0);
        }
    }

    /// @dev Reverts `LowGas` unless a call given `g` gas gets all of it (EIP-150 keeps back 1/64 of what is left).
    function _floor(uint256 g) private view {
        if (gasleft() < g + g / 32) revert LowGas();
    }

    /// @notice Sends `usdc` of route share to `fetch` and has it pay and buy for `entryId` and `payer`, as one unit that
    ///         fails whole. Callable only by this contract.
    function sendRoute(bytes32 entryId, address payer, uint256 amount) external {
        if (msg.sender != address(this)) revert NotAuthorized();
        usdc.safeTransfer(address(fetch), amount);
        fetch.onLine(entryId, payer, amount);
    }

    /// @notice Sends on the route shares of `entryId` and `payer` that waited here because their call failed inside a
    ///         claim. Anyone may; it reverts whole, and they go on waiting, if the call still fails.
    function sendHeld(bytes32 entryId, address payer) external nonReentrant {
        bytes32 k = keccak256(abi.encode(entryId, payer));
        uint256 r = routeHeld[k];
        if (r == 0) revert ZeroAmount();
        routeHeld[k] = 0;
        heldRoute -= r;
        this.sendRoute(entryId, payer, r);
        emit HeldSent(entryId, payer, r);
    }
}
