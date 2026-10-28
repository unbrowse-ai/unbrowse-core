// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IERC20Metadata} from "@openzeppelin/contracts/token/ERC20/extensions/IERC20Metadata.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {EIP712} from "@openzeppelin/contracts/utils/cryptography/EIP712.sol";
import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";
import {SignatureChecker} from "@openzeppelin/contracts/utils/cryptography/SignatureChecker.sol";
import {MerkleProof} from "@openzeppelin/contracts/utils/cryptography/MerkleProof.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";

/// @notice The part of ERC-8004's Identity Registry this contract reads.
interface IIdentityRegistry {
    function ownerOf(uint256 agentId) external view returns (address);
    function getAgentWallet(uint256 agentId) external view returns (address);
}

/// @title Unbrowse Settlement, after protocol spec Draft 2 (`protocol/spec/`, rules cited as R<chapter>.<n>)
/// @notice Payers deposit USDC and pay by vouchers their agent keys sign; each payee claims its receipt line and
///         is paid in USDC by the split, after vesting, to its ERC-8004 identity's agent wallet. Wallets that list
///         post one entry bond in UNB, priced by join pressure.
/// @dev    Every account is an ERC-8004 `agentId` (R1.14, R1.16). Epochs are counted in blocks (R1.28). No price
///         feed is read anywhere (R0.6, R3.29, R6.2).
///
///         Not built here, each waiting on something outside this contract:
///         - the burn swap (R4.6, R4.8 OPEN): burn shares accrue in `burnable` until the pool exists;
///         - withholding claims into the bond (R6.8b, R6.9): it swaps USDC for UNB through the same pool;
///         - escrow release and execute prices (R4.11, R4.14): they need the DNSSEC domain proof;
///         - fraud proofs and forfeiture (R6.15, R6.16): the credential-proof form is OPEN;
///         - relayed writes (R1.7, R6.18): the relayer margin is OPEN;
///         - trial credit (R3.35, R9.21): credit lines are refused until credits exist.
contract UnbSettlement is EIP712, ReentrancyGuard {
    using SafeERC20 for IERC20;

    // ─────────────────────────────────────────────────────────────── types

    /// @notice R3.13. `payer` is the paying wallet's `agentId`. `cumulative` is the most the voucher's lines may
    ///         draw in all; `lines` and `passedLines` make the payer's failure rate public.
    struct Voucher {
        uint256 payer;
        address agent;
        uint64 epoch;
        uint256 cumulative;
        uint64 lines;
        uint64 passedLines;
        bytes32 receiptRoot;
    }

    /// @notice R3.14. `entry` is the content identifier of the body the line paid for. `author` names the payee
    ///         of an execute line; a detail or skill line pays whoever is credited with `entry` (R2.18).
    struct Line {
        uint256 index;
        bytes32 entry;
        uint8 kind;
        uint256 amount;
        bool passed;
        uint256 author;
        bytes32 domainHash;
        uint256 server;
        bool unanswered;
        bool credit;
    }

    /// @notice R2.14, signed by the contributor's wallet.
    struct Listing {
        bytes32 routeId;
        bytes32 contentId;
        uint256 agentId;
        uint64 version;
        bytes32 supersedes;
        bytes32 terms;
    }

    /// @notice A listing, its signature, and its inclusion in a posted root (R2.17, R2.18).
    struct ListingProof {
        Listing listing;
        bytes sig;
        bytes32 root;
        bytes32[] proof;
    }

    /// @notice Everything one claim carries (R3.22). `listing` is needed only for an entry no claim has credited.
    struct Claim {
        Voucher voucher;
        bytes agentSig;
        Line line;
        bytes32[] proof;
        ListingProof listing;
    }

    struct Deposit {
        uint256 balance; // includes pending: claims can still draw on it until it leaves (R1.27)
        uint256 pending;
        uint64 availableAt;
    }

    struct Grant {
        uint256 capPerEpoch; // zero means never authorised
        uint64 expiryBlock; // zero means it does not expire
        // First voucher epoch refused, stored as revocation epoch + 1 so zero stays "never revoked": the revocation
        // epoch's own vouchers still pay what was served on them.
        uint64 revokedAt;
    }

    struct Credit {
        uint256 agentId;
        uint64 rootBlock; // zero means no listing of the entry has been shown
    }

    struct Record {
        uint64 firstEpoch; // epoch of the payer's first claimed line, plus one; zero means none
        uint8 sites; // distinct sites among its claimed detail lines, counted up to REFUND_MIN_SITES
    }

    struct Bond {
        uint256 filled; // UNB in the bond
        bool joined; // counted as a join once filled reached the join price
        uint64 leftAt; // epoch the wallet left, plus one; zero while it stays
    }

    // ─────────────────────────────────────────────────────────────── constants (protocol/params.toml)

    bytes32 public constant VOUCHER_TYPEHASH = keccak256(
        "Voucher(uint256 payer,address agent,uint64 epoch,uint256 cumulative,uint64 lines,uint64 passedLines,bytes32 receiptRoot)"
    );
    bytes32 public constant LISTING_TYPEHASH = keccak256(
        "Listing(bytes32 routeId,bytes32 contentId,uint256 agentId,uint64 version,bytes32 supersedes,bytes32 terms)"
    );

    uint8 public constant DETAIL = 0;
    uint8 public constant SKILL = 1;
    uint8 public constant EXECUTE = 2;

    uint256 private constant BPS = 10_000;
    /// @dev fees.*: a detail line pays 55 / 30 / 5 / 5, and the burn takes the remainder (R4.1).
    uint256 public constant CONTRIBUTOR_BPS = 5_500;
    uint256 public constant WEBSITE_BPS = 3_000;
    uint256 public constant SERVER_BPS = 500;
    uint256 public constant PLATFORM_BPS = 500;
    /// @dev fees.skill_*: a skill or execute line pays 90 / 5, and the burn takes the remainder (R4.9).
    uint256 public constant AUTHOR_BPS = 9_000;
    uint256 public constant CALL_PLATFORM_BPS = 500;

    /// @dev time.withdrawal_delay, claims.vest, claims.unbond, in epochs (R1.27, R6.14).
    uint64 public constant WITHDRAWAL_DELAY = 2;
    uint64 public constant VEST = 14;
    uint64 public constant UNBOND = 30;

    /// @dev refund.*: the refund right (R4.20).
    uint64 public constant REFUND_WINDOW = 30;
    uint256 public constant REFUND_MIN_LINES = 20;
    uint8 public constant REFUND_MIN_SITES = 3;
    uint64 public constant REFUND_MIN_EPOCHS = 2;
    uint256 public constant REFUND_MAX_FAIL_BPS = 2_500;

    /// @dev bond.*: whole UNB, scaled by the token's decimals at deployment (R6.4 to R6.7).
    uint256 public constant BOND_OPEN = 250_000;
    uint256 public constant BOND_FLOOR = 50_000;
    uint256 public constant BOND_ALPHA_BPS = 1_250;
    uint256 public constant BOND_FALL_BPS = 1_250;
    uint64 public constant JOIN_WINDOW = 30;
    uint256 public constant MIN_MEAN_JOINS = 20;
    uint256 public constant FRAUD_WEIGHT = 10;

    // ─────────────────────────────────────────────────────────────── config

    IERC20 public immutable usdc;
    IERC20 public immutable unb;
    IIdentityRegistry public immutable identity;
    uint256 public immutable platform; // the platform's agentId (R1.10)
    uint64 public immutable genesisBlock;
    uint64 public immutable epochBlocks;
    uint256 public immutable bondOpen;
    uint256 public immutable bondFloor;

    // ─────────────────────────────────────────────────────────────── state

    mapping(uint256 => Deposit) private _deposits;
    mapping(uint256 => mapping(address => Grant)) private _grants;
    mapping(uint256 => mapping(address => mapping(uint64 => uint256))) private _claimed;
    mapping(bytes32 => bool) public spentLine;

    mapping(bytes32 => uint64) public rootBlock;
    mapping(bytes32 => Credit) private _credits;

    mapping(uint256 => mapping(uint64 => uint256)) public vesting; // agentId → claim epoch → USDC
    mapping(bytes32 => uint256) public escrow; // domainHash → USDC
    uint256 public burnable; // USDC owed to the burn swap

    mapping(uint256 => Record) private _records;
    mapping(uint256 => mapping(uint64 => uint256)) private _linesIn; // payer → claim epoch → lines
    mapping(uint256 => mapping(uint64 => uint256)) private _failedIn;
    mapping(uint256 => mapping(bytes32 => bool)) private _siteSeen;
    mapping(bytes32 => uint256) public served; // entry → claimed lines its server answered
    mapping(bytes32 => uint256) public unanswered;

    mapping(uint256 => Bond) private _bonds;
    mapping(uint64 => uint256) public joins;
    mapping(uint64 => uint256) public frauds;
    uint64 private _nextClose; // the next epoch whose close price is not yet computed
    uint256 private _closePrice; // the bond price at the close of epoch _nextClose - 1 (the open before epoch 0)
    uint256 private _windowJoins; // join pressure summed over the JOIN_WINDOW epochs before _nextClose

    // ─────────────────────────────────────────────────────────────── events

    event Deposited(uint256 indexed payer, address indexed from, uint256 amount);
    event WithdrawRequested(uint256 indexed payer, uint256 amount, uint64 availableAt);
    event Withdrawn(uint256 indexed payer, address to, uint256 amount);
    event AgentAuthorized(uint256 indexed payer, address indexed agent, uint256 capPerEpoch, uint64 expiryBlock);
    event AgentRevoked(uint256 indexed payer, address indexed agent, uint64 fromEpoch);
    event RootPosted(bytes32 indexed root, address indexed poster, uint64 blockNumber);
    event Credited(bytes32 indexed contentId, uint256 indexed agentId, bytes32 routeId, uint64 rootBlock);
    event Claimed(
        uint256 indexed payer, address indexed agent, bytes32 indexed entry, uint64 epoch, uint256 index, uint256 paid
    );
    event Released(uint256 indexed agentId, address to, uint256 amount);
    event BondPosted(uint256 indexed agentId, uint256 amount, uint256 filled, bool joined);
    event BondLeft(uint256 indexed agentId, uint64 epoch);
    event BondWithdrawn(uint256 indexed agentId, address to, uint256 amount);

    // ─────────────────────────────────────────────────────────────── errors

    error NotOwner();
    error ZeroAmount();
    error BadConfig();
    error NoWallet();
    error NotWithdrawable();
    error BadSignature();
    error NotAuthorized();
    error AgentRevokedKey();
    error AgentExpired();
    error FutureVoucher();
    error BadProof();
    error LineSpent();
    error OverCumulative();
    error OverCap();
    error InsufficientDeposit();
    error KindNotSupported();
    error CreditNotSupported();
    error NotCredited();
    error UnknownRoot();
    error BadListing();
    error NotEarlier();
    error NotVested();
    error BondLeaving();
    error NotLeft();

    // ─────────────────────────────────────────────────────────────── constructor

    constructor(
        IERC20 usdc_,
        IERC20 unb_,
        IIdentityRegistry identity_,
        uint256 platform_,
        uint64 genesisBlock_,
        uint64 epochBlocks_
    ) EIP712("Unbrowse Settlement", "2") {
        if (address(usdc_) == address(0) || address(unb_) == address(0) || address(identity_) == address(0)) {
            revert BadConfig();
        }
        if (epochBlocks_ == 0 || genesisBlock_ > block.number) revert BadConfig();
        usdc = usdc_;
        unb = unb_;
        identity = identity_;
        platform = platform_;
        genesisBlock = genesisBlock_;
        epochBlocks = epochBlocks_;
        uint256 unit = 10 ** IERC20Metadata(address(unb_)).decimals();
        bondOpen = BOND_OPEN * unit;
        bondFloor = BOND_FLOOR * unit;
        _closePrice = BOND_OPEN * unit;
    }

    modifier onlyOwner(uint256 agentId) {
        if (identity.ownerOf(agentId) != msg.sender) revert NotOwner();
        _;
    }

    // ─────────────────────────────────────────────────────────────── time (R1.28)

    function epoch() public view returns (uint64) {
        return uint64((block.number - genesisBlock) / epochBlocks);
    }

    function epochStartBlock(uint64 e) public view returns (uint64) {
        return genesisBlock + e * epochBlocks;
    }

    // ─────────────────────────────────────────────────────────────── deposits (R1.26, R1.27)

    /// @notice Adds USDC to a payer's deposit. Anyone may fund any identity.
    function deposit(uint256 payer, uint256 amount) external nonReentrant {
        if (amount == 0) revert ZeroAmount();
        identity.ownerOf(payer); // reverts for an identity that does not exist
        usdc.safeTransferFrom(msg.sender, address(this), amount);
        _deposits[payer].balance += amount;
        emit Deposited(payer, msg.sender, amount);
    }

    /// @notice Paid after WITHDRAWAL_DELAY epochs, after the lines claimed in that time (R1.27).
    function requestWithdraw(uint256 payer, uint256 amount) external onlyOwner(payer) {
        if (amount == 0) revert ZeroAmount();
        Deposit storage d = _deposits[payer];
        d.pending = amount < d.balance ? amount : d.balance;
        d.availableAt = epoch() + WITHDRAWAL_DELAY;
        emit WithdrawRequested(payer, d.pending, d.availableAt);
    }

    function withdraw(uint256 payer) external nonReentrant onlyOwner(payer) {
        Deposit storage d = _deposits[payer];
        if (d.pending == 0 || epoch() < d.availableAt) revert NotWithdrawable();
        uint256 amount = d.pending < d.balance ? d.pending : d.balance;
        d.pending = 0;
        d.balance -= amount;
        address to = _wallet(payer);
        usdc.safeTransfer(to, amount);
        emit Withdrawn(payer, to, amount);
    }

    function depositOf(uint256 payer) external view returns (uint256 balance, uint256 pending, uint64 availableAt) {
        Deposit storage d = _deposits[payer];
        return (d.balance, d.pending, d.availableAt);
    }

    /// @notice What a server can count on before releasing a body (R3.11): the deposit less a pending withdrawal.
    function spendable(uint256 payer) external view returns (uint256) {
        Deposit storage d = _deposits[payer];
        return d.balance > d.pending ? d.balance - d.pending : 0;
    }

    // ─────────────────────────────────────────────────────────────── agent keys (R1.20 to R1.22)

    function authorizeAgent(uint256 payer, address agent, uint256 capPerEpoch, uint64 expiryBlock)
        external
        onlyOwner(payer)
    {
        if (agent == address(0) || capPerEpoch == 0) revert BadConfig();
        _grants[payer][agent] = Grant(capPerEpoch, expiryBlock, 0);
        emit AgentAuthorized(payer, agent, capPerEpoch, expiryBlock);
    }

    /// @notice Refuses the key's vouchers from the next epoch on; this epoch's still pay what was served on them.
    function revokeAgent(uint256 payer, address agent) external onlyOwner(payer) {
        Grant storage g = _grants[payer][agent];
        if (g.capPerEpoch == 0) revert NotAuthorized();
        g.revokedAt = epoch() + 2;
        emit AgentRevoked(payer, agent, epoch() + 1);
    }

    function grantOf(uint256 payer, address agent)
        external
        view
        returns (uint256 capPerEpoch, uint64 expiryBlock, uint64 revokedFrom)
    {
        Grant storage g = _grants[payer][agent];
        return (g.capPerEpoch, g.expiryBlock, g.revokedAt == 0 ? 0 : g.revokedAt - 1);
    }

    function claimedOf(uint256 payer, address agent, uint64 e) external view returns (uint256) {
        return _claimed[payer][agent][e];
    }

    // ─────────────────────────────────────────────────────────────── listings (R2.14, R2.17, R2.18)

    /// @notice Records the first block a root was posted at. Anyone may post, at any time, with no bond.
    function postRoot(bytes32 root) external {
        if (rootBlock[root] == 0) {
            rootBlock[root] = uint64(block.number);
            emit RootPosted(root, msg.sender, uint64(block.number));
        }
    }

    function listingHash(Listing calldata l) public pure returns (bytes32) {
        return keccak256(abi.encode(LISTING_TYPEHASH, l.routeId, l.contentId, l.agentId, l.version, l.supersedes, l.terms));
    }

    /// @notice The leaf a listing has in a posted root (OpenZeppelin double hash).
    function listingLeaf(Listing calldata l) public pure returns (bytes32) {
        return keccak256(bytes.concat(listingHash(l)));
    }

    /// @notice The EIP-712 digest the contributor's wallet signs for a listing.
    function listingDigest(Listing calldata l) public view returns (bytes32) {
        return _hashTypedDataV4(listingHash(l));
    }

    function creditOf(bytes32 contentId) external view returns (uint256 agentId, uint64 rootBlock_) {
        Credit storage c = _credits[contentId];
        return (c.agentId, c.rootBlock);
    }

    /// @notice Shows an earlier root holding a listing of the same content: later claims pay that listing's
    ///         contributor (R2.18).
    function correctCredit(ListingProof calldata lp) external {
        uint64 at = _checkListing(lp);
        Credit storage c = _credits[lp.listing.contentId];
        if (c.rootBlock == 0) revert NotCredited();
        if (at >= c.rootBlock) revert NotEarlier();
        _credits[lp.listing.contentId] = Credit(lp.listing.agentId, at);
        emit Credited(lp.listing.contentId, lp.listing.agentId, lp.listing.routeId, at);
    }

    function _checkListing(ListingProof calldata lp) private view returns (uint64 at) {
        at = rootBlock[lp.root];
        if (at == 0) revert UnknownRoot();
        if (!MerkleProof.verifyCalldata(lp.proof, lp.root, listingLeaf(lp.listing))) revert BadProof();
        address signer = identity.ownerOf(lp.listing.agentId);
        if (!SignatureChecker.isValidSignatureNow(signer, listingDigest(lp.listing), lp.sig)) revert BadListing();
    }

    function _creditedFor(bytes32 entry, ListingProof calldata lp) private returns (uint256) {
        Credit storage c = _credits[entry];
        if (c.rootBlock == 0) {
            if (lp.listing.contentId != entry) revert NotCredited();
            uint64 at = _checkListing(lp);
            _credits[entry] = Credit(lp.listing.agentId, at);
            emit Credited(entry, lp.listing.agentId, lp.listing.routeId, at);
        }
        return _credits[entry].agentId;
    }

    // ─────────────────────────────────────────────────────────────── claims (R3.22 to R3.27, chapter 4)

    function voucherDigest(Voucher calldata v) public view returns (bytes32) {
        return _hashTypedDataV4(
            keccak256(
                abi.encode(
                    VOUCHER_TYPEHASH, v.payer, v.agent, v.epoch, v.cumulative, v.lines, v.passedLines, v.receiptRoot
                )
            )
        );
    }

    /// @notice The Merkle leaf for a receipt line (OpenZeppelin double hash).
    function lineLeaf(Line calldata l) public pure returns (bytes32) {
        return keccak256(
            bytes.concat(
                keccak256(
                    abi.encode(
                        l.index,
                        l.entry,
                        l.kind,
                        l.amount,
                        l.passed,
                        l.author,
                        l.domainHash,
                        l.server,
                        l.unanswered,
                        l.credit
                    )
                )
            )
        );
    }

    /// @notice Claims one line. Anyone may submit it; it pays whom it names, never the submitter.
    function claim(Claim calldata c) external nonReentrant {
        _verify(c.voucher, c.agentSig);
        _claim(c);
    }

    /// @notice Claims many lines in one transaction, all or nothing. A voucher repeated on consecutive claims is
    ///         checked once.
    function claimBatch(Claim[] calldata cs) external nonReentrant {
        bytes32 last;
        for (uint256 i; i < cs.length; ++i) {
            bytes32 d = voucherDigest(cs[i].voucher);
            if (d != last) {
                _verify(cs[i].voucher, cs[i].agentSig);
                last = d;
            }
            _claim(cs[i]);
        }
    }

    function _verify(Voucher calldata v, bytes calldata sig) private view {
        (address signer, ECDSA.RecoverError err,) = ECDSA.tryRecover(voucherDigest(v), sig);
        if (err != ECDSA.RecoverError.NoError || signer != v.agent) revert BadSignature();
        Grant storage g = _grants[v.payer][v.agent];
        if (g.capPerEpoch == 0) revert NotAuthorized();
        if (g.revokedAt != 0 && v.epoch >= g.revokedAt - 1) revert AgentRevokedKey();
        if (g.expiryBlock != 0 && g.expiryBlock <= epochStartBlock(v.epoch)) revert AgentExpired();
        if (v.epoch > epoch()) revert FutureVoucher();
    }

    function _claim(Claim calldata c) private {
        Voucher calldata v = c.voucher;
        Line calldata l = c.line;
        if (l.kind != DETAIL && l.kind != SKILL) revert KindNotSupported();
        if (l.credit) revert CreditNotSupported();

        bytes32 leaf = lineLeaf(l);
        if (!MerkleProof.verifyCalldata(c.proof, v.receiptRoot, leaf)) revert BadProof();
        bytes32 key = keccak256(abi.encode(v.payer, v.agent, v.epoch, leaf));
        if (spentLine[key]) revert LineSpent();
        spentLine[key] = true;

        uint256 payee = _creditedFor(l.entry, c.listing);
        uint64 now_ = epoch();
        bool pays = l.passed || !refundRight(v.payer, v.epoch);
        uint256 p = l.amount;
        uint256 paid;
        if (l.kind == DETAIL) {
            uint256 h = p * SERVER_BPS / BPS;
            if (pays) {
                // R4.1, and R4.22/R4.24: a failed line from a payer without the right pays as a passed line.
                uint256 ct = p * CONTRIBUTOR_BPS / BPS;
                uint256 s = p * WEBSITE_BPS / BPS;
                uint256 q = p * PLATFORM_BPS / BPS;
                vesting[payee][now_] += ct;
                escrow[l.domainHash] += s;
                vesting[l.server][now_] += h;
                vesting[platform][now_] += q;
                burnable += p - ct - s - h - q;
                paid = p;
            } else {
                // R4.22: with the right, a failed detail line costs only the serving share, and it is burned.
                burnable += h;
                paid = h;
            }
        } else if (pays) {
            // R4.9: a skill line pays its author and the platform; the burn takes the rest.
            uint256 a = p * AUTHOR_BPS / BPS;
            uint256 q = p * CALL_PLATFORM_BPS / BPS;
            vesting[payee][now_] += a;
            vesting[platform][now_] += q;
            burnable += p - a - q;
            paid = p;
        } // R4.23: with the right, a failed skill line pays nothing.

        uint256 claimed = _claimed[v.payer][v.agent][v.epoch] + paid;
        if (claimed > v.cumulative) revert OverCumulative();
        if (claimed > _grants[v.payer][v.agent].capPerEpoch) revert OverCap();
        _claimed[v.payer][v.agent][v.epoch] = claimed;

        Deposit storage d = _deposits[v.payer];
        if (paid > d.balance) revert InsufficientDeposit();
        d.balance -= paid;
        if (d.pending > d.balance) d.pending = d.balance;

        _record(v.payer, now_, l);
        emit Claimed(v.payer, v.agent, l.entry, v.epoch, l.index, paid);
    }

    // ─────────────────────────────────────────────────────────────── the payer's record (R3.25, R4.20, R4.21)

    function _record(uint256 payer, uint64 now_, Line calldata l) private {
        Record storage r = _records[payer];
        if (r.firstEpoch == 0) r.firstEpoch = now_ + 1;
        _linesIn[payer][now_] += 1;
        if (!l.passed) _failedIn[payer][now_] += 1;
        if (l.kind == DETAIL && r.sites < REFUND_MIN_SITES && !_siteSeen[payer][l.domainHash]) {
            _siteSeen[payer][l.domainHash] = true;
            r.sites += 1;
        }
        if (l.unanswered) unanswered[l.entry] += 1;
        else served[l.entry] += 1;
    }

    /// @notice Whether `payer` holds the refund right for vouchers of epoch `e` (R4.20). It reads only lines
    ///         claimed before `e` began, so no claim made during `e` changes it.
    /// @dev    The window covers lines and failures; distinct sites are counted over the payer's whole record, up
    ///         to REFUND_MIN_SITES.
    function refundRight(uint256 payer, uint64 e) public view returns (bool) {
        Record storage r = _records[payer];
        if (r.firstEpoch == 0 || r.sites < REFUND_MIN_SITES) return false;
        uint64 first = r.firstEpoch - 1;
        if (e < first + REFUND_MIN_EPOCHS) return false;
        uint64 from = e > REFUND_WINDOW ? e - REFUND_WINDOW : 0;
        uint256 n;
        uint256 f;
        for (uint64 t = from; t < e; ++t) {
            n += _linesIn[payer][t];
            f += _failedIn[payer][t];
        }
        return n >= REFUND_MIN_LINES && f * BPS <= REFUND_MAX_FAIL_BPS * n;
    }

    function recordOf(uint256 payer) external view returns (uint64 firstEpoch, uint8 sites) {
        Record storage r = _records[payer];
        return (r.firstEpoch == 0 ? 0 : r.firstEpoch - 1, r.sites);
    }

    // ─────────────────────────────────────────────────────────────── vesting (R3.27, R6.14)

    /// @notice Pays an identity's shares that have vested, from the claim epochs given, to its agent wallet.
    ///         Anyone may trigger it.
    function release(uint256 agentId, uint64[] calldata claimEpochs) external nonReentrant {
        uint64 now_ = epoch();
        uint256 total;
        for (uint256 i; i < claimEpochs.length; ++i) {
            uint64 e = claimEpochs[i];
            if (now_ < e + VEST) revert NotVested();
            total += vesting[agentId][e];
            vesting[agentId][e] = 0;
        }
        if (total == 0) revert ZeroAmount();
        address to = _wallet(agentId);
        usdc.safeTransfer(to, total);
        emit Released(agentId, to, total);
    }

    // ─────────────────────────────────────────────────────────────── the entry bond (chapter 6)

    /// @notice Adds UNB to an identity's bond. Anyone may top it up. The post that first brings the bond to the
    ///         join price counts as a join (R6.5).
    function postBond(uint256 agentId, uint256 amount) external nonReentrant {
        if (amount == 0) revert ZeroAmount();
        identity.ownerOf(agentId);
        Bond storage b = _bonds[agentId];
        if (b.leftAt != 0) revert BondLeaving();
        _closeEpochs();
        uint256 price = _joinPrice();
        unb.safeTransferFrom(msg.sender, address(this), amount);
        b.filled += amount;
        if (!b.joined && b.filled >= price) {
            b.joined = true;
            joins[epoch()] += 1;
        }
        emit BondPosted(agentId, amount, b.filled, b.joined);
    }

    /// @notice Starts unbonding: the bond and its UNB come back UNBOND epochs later (R6.14).
    function leaveBond(uint256 agentId) external onlyOwner(agentId) {
        Bond storage b = _bonds[agentId];
        if (b.filled == 0) revert ZeroAmount();
        if (b.leftAt != 0) revert BondLeaving();
        b.leftAt = epoch() + 1;
        b.joined = false;
        emit BondLeft(agentId, epoch());
    }

    function withdrawBond(uint256 agentId) external nonReentrant {
        Bond storage b = _bonds[agentId];
        if (b.leftAt == 0) revert NotLeft();
        if (epoch() < b.leftAt - 1 + UNBOND) revert NotWithdrawable();
        uint256 amount = b.filled;
        delete _bonds[agentId];
        address to = _wallet(agentId);
        unb.safeTransfer(to, amount);
        emit BondWithdrawn(agentId, to, amount);
    }

    function bondOf(uint256 agentId) external view returns (uint256 filled, bool joined, uint64 leftEpoch) {
        Bond storage b = _bonds[agentId];
        return (b.filled, b.joined, b.leftAt == 0 ? 0 : b.leftAt - 1);
    }

    /// @notice The price a join pays now (R6.5).
    function joinPrice() external view returns (uint256) {
        (uint256 open, uint256 windowJoins,) = _closedThrough(epoch());
        return _joinPriceFrom(open, windowJoins);
    }

    /// @notice The bond price at the close of the last finished epoch: the current epoch's opening price.
    function openPrice() external view returns (uint256 price) {
        (price,,) = _closedThrough(epoch());
    }

    function _joinPrice() private view returns (uint256) {
        return _joinPriceFrom(_closePrice, _windowJoins);
    }

    function _joinPriceFrom(uint256 open, uint256 windowJoins) private view returns (uint256) {
        uint64 t = epoch();
        uint256 next = _bondNext(open, joins[t] + FRAUD_WEIGHT * frauds[t], _meanJoins(windowJoins));
        return next > open ? next : open;
    }

    function _closeEpochs() private {
        (_closePrice, _windowJoins, _nextClose) = _closedThrough(epoch());
    }

    /// @dev Closes every epoch before `upTo` that is not yet closed (R6.4), carrying the trailing join sum.
    function _closedThrough(uint64 upTo) private view returns (uint256 price, uint256 windowJoins, uint64 next) {
        (price, windowJoins, next) = (_closePrice, _windowJoins, _nextClose);
        while (next < upTo) {
            uint256 j = joins[next] + FRAUD_WEIGHT * frauds[next];
            uint256 b = _bondNext(price, j, _meanJoins(windowJoins));
            uint256 lowest = price - price * BOND_FALL_BPS / BPS;
            price = b > lowest ? b : lowest;
            windowJoins += j;
            if (next >= JOIN_WINDOW) {
                windowJoins -= joins[next - JOIN_WINDOW] + FRAUD_WEIGHT * frauds[next - JOIN_WINDOW];
            }
            ++next;
        }
    }

    function _meanJoins(uint256 windowJoins) private pure returns (uint256) {
        uint256 m = windowJoins / JOIN_WINDOW;
        return m > MIN_MEAN_JOINS ? m : MIN_MEAN_JOINS;
    }

    /// @dev `bondNext` of formal/UnbEconomy.lean: up or down in proportion to join pressure against its trailing
    ///      mean, at speed α, never under the floor.
    function _bondNext(uint256 b, uint256 j, uint256 m) private view returns (uint256) {
        uint256 next = m <= j ? b + b * BOND_ALPHA_BPS * (j - m) / (BPS * m) : b - b * BOND_ALPHA_BPS * (m - j) / (BPS * m);
        return next > bondFloor ? next : bondFloor;
    }

    // ─────────────────────────────────────────────────────────────── helpers

    function _wallet(uint256 agentId) private view returns (address w) {
        w = identity.getAgentWallet(agentId);
        if (w == address(0)) revert NoWallet();
    }
}
