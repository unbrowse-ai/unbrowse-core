// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {EIP712} from "@openzeppelin/contracts/utils/cryptography/EIP712.sol";
import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";
import {MerkleProof} from "@openzeppelin/contracts/utils/cryptography/MerkleProof.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";

/// @title Unbrowse Settlement, the lean design (spec §27)
/// @notice Deposits, agent keys, pledges, listings, holdings and direct claims. There are no
///         epochs to post: each payee claims a passed receipt line with its Merkle proof and
///         the agent's voucher signature, and is paid from the payer's deposit at once.
/// @dev Stake gates capacity, never earnings (§24.1): pledges limit how many entries an
///      identity lists and how many routes it holds, and play no part in what a claim pays.
///      The epoch is only a clock, for withdrawal delays, unbonding and claim windows.
///
///      Next, not built here: relayed writes paid in UNB (§24.3), the starter pledge and
///      trial credits (§25.1, §26.2), the ERC-8004 identity and Reputation registries
///      (§25.4), forfeiture for provable fraud, and DNSSEC domain proofs (the admin binds
///      domains by hand on devnet).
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

    /// @notice One receipt line. `holders` are the nodes that served the use (§27.8 servedBy).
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
    }

    /// @notice The most generous terms a key held while vouchers for one epoch could be signed: a
    ///         re-authorisation never judges them by lower terms set later.
    struct Terms {
        uint256 capPerEpoch; // zero means nothing kept for that epoch
        uint64 expiry;
    }

    struct Pledge {
        uint256 free;
        uint256 locked; // live listings and holdings, plus their unbonding
        uint256 unpledging;
        uint64 unpledgeAt;
    }

    struct Unbond {
        uint256 amount;
        uint64 availableAt;
    }

    struct Entry {
        address contributor;
        bytes32 domainHash;
        bool live;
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
    // holders that served / 5 bought-and-burned (the remainder). Pre-§41 the fee is UNB, so the burn share is UNB
    // sent out of circulation; under §41 (USDC fees) it becomes buy-and-burn.
    uint256 private constant CONTRIB_PCT = 55;
    uint256 private constant SITE_PCT = 30;
    uint256 private constant PLATFORM_PCT = 5;
    uint256 private constant HOLDERS_PCT = 5;
    /// @notice Where the burn share goes: out of circulation, no key.
    address private constant BURN = 0x000000000000000000000000000000000000dEaD;

    // ─────────────────────────────────────────────────────────────── state

    IERC20 public immutable unb;
    uint64 public immutable epochLength;
    uint256 public immutable pList;
    uint256 public immutable pHold;
    uint64 public immutable unbondEpochs;
    /// @notice Binds domains to owners. Devnet only: the network design proves domains with
    ///         DNSSEC (§27.8), and this role goes away with that.
    address public immutable admin;
    /// @notice The platform share's recipient (spec §47.2).
    address public immutable platform;

    mapping(address => Account) private _accounts;
    mapping(address => mapping(address => AgentKey)) private _agents;
    /// @dev payer => agent => voucher epoch => the terms kept for it when the key was re-authorised.
    mapping(address => mapping(address => mapping(uint64 => Terms))) private _kept;
    /// @dev payer => agent => epoch => total claimed under that epoch's vouchers.
    mapping(address => mapping(address => mapping(uint64 => uint256))) private _claimed;
    /// @dev keccak256(payer, agent, epoch, leaf) => spent. Keyed by voucher stream because two
    ///      payers can produce byte-identical lines.
    mapping(bytes32 => bool) public spentLine;

    mapping(address => Pledge) private _pledges;
    /// @dev identity => id (entry or route) => unbonding. A contributor that also holds its own
    ///      route unbonds both under one id; they merge and release together.
    mapping(address => mapping(bytes32 => Unbond)) private _unbonds;

    mapping(bytes32 => Entry) private _entries;
    /// @notice Each node's detail fee in UNB: one price for every entry it contributes.
    mapping(address => uint256) public feeOf;
    mapping(address => mapping(bytes32 => bool)) public holding;

    mapping(bytes32 => uint256) public escrow;
    mapping(bytes32 => address) public domainOwner;

    /// @dev listing root => the block it was first posted in (zero: never posted).
    mapping(bytes32 => uint64) private _rootBlock;

    // ─────────────────────────────────────────────────────────────── events

    event Deposited(address indexed payer, uint256 amount);
    event WithdrawRequested(address indexed payer, uint256 amount, uint64 availableAt);
    event Withdrawn(address indexed payer, uint256 amount);
    event AgentAuthorized(address indexed payer, address indexed agent, uint256 capPerEpoch, uint64 expiry);
    event AgentRevoked(address indexed payer, address indexed agent);
    event Pledged(address indexed identity, uint256 amount);
    event UnpledgeRequested(address indexed identity, uint256 amount, uint64 availableAt);
    event Unpledged(address indexed identity, uint256 amount);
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
    event DomainBound(bytes32 indexed domainHash, string domain, address indexed owner);
    event EscrowClaimed(bytes32 indexed domainHash, address indexed owner, uint256 amount);
    event RootPosted(bytes32 indexed root, address indexed poster, uint64 blockNumber);

    // ─────────────────────────────────────────────────────────────── errors

    error ZeroAmount();
    error InsufficientSpendable();
    error NothingPending();
    error TooEarly();
    error BadCap();
    error NotAuthorized();
    error InsufficientFreePledge();
    error EntryTaken();
    error EntryNotLive();
    error UnknownEntry();
    error NotContributor();
    error AlreadyHolding();
    error NotHolding();
    error NotAdmin();
    error ZeroAddress();
    error DomainUnbound();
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

    constructor(IERC20 unb_, uint64 epochLength_, uint256 pList_, uint256 pHold_, uint64 unbondEpochs_, address platform_)
        EIP712("Unbrowse Settlement", "1")
    {
        if (address(unb_) == address(0) || platform_ == address(0)) revert ZeroAddress();
        if (epochLength_ == 0) revert ZeroAmount();
        unb = unb_;
        epochLength = epochLength_;
        pList = pList_;
        pHold = pHold_;
        unbondEpochs = unbondEpochs_;
        admin = msg.sender;
        platform = platform_;
    }

    /// @notice The current epoch. A clock only: nothing is posted per epoch.
    function epoch() public view returns (uint64) {
        return uint64(block.timestamp / epochLength);
    }

    // ─────────────────────────────────────────────────────────────── deposits

    function deposit(uint256 amount) external nonReentrant {
        if (amount == 0) revert ZeroAmount();
        _accounts[msg.sender].balance += amount;
        unb.safeTransferFrom(msg.sender, address(this), amount);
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
        unb.safeTransfer(msg.sender, amount);
        emit Withdrawn(msg.sender, amount);
    }

    function account(address payer) external view returns (uint256 balance, uint256 pending, uint64 availableAt) {
        Account storage a = _accounts[payer];
        return (a.balance, a.pending, a.availableAt);
    }

    /// @notice What the payer's agents can still spend: the deposit net of pending withdrawals.
    ///         Route servers read this before serving.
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

    // ─────────────────────────────────────────────────────────────── pledges

    /// @notice Adds UNB to the caller's pledged pool. Pledged UNB is capacity to list and hold;
    ///         it never changes what anyone earns.
    function pledge(uint256 amount) external nonReentrant {
        if (amount == 0) revert ZeroAmount();
        _pledges[msg.sender].free += amount;
        unb.safeTransferFrom(msg.sender, address(this), amount);
        emit Pledged(msg.sender, amount);
    }

    /// @notice Starts taking free pledge out. Only unlocked UNB can go; it waits unbondEpochs.
    function requestUnpledge(uint256 amount) external {
        if (amount == 0) revert ZeroAmount();
        Pledge storage p = _pledges[msg.sender];
        if (amount > p.free) revert InsufficientFreePledge();
        p.free -= amount;
        p.unpledging += amount;
        p.unpledgeAt = epoch() + unbondEpochs;
        emit UnpledgeRequested(msg.sender, amount, p.unpledgeAt);
    }

    function unpledge() external nonReentrant {
        Pledge storage p = _pledges[msg.sender];
        uint256 amount = p.unpledging;
        if (amount == 0) revert NothingPending();
        if (epoch() < p.unpledgeAt) revert TooEarly();
        p.unpledging = 0;
        p.unpledgeAt = 0;
        unb.safeTransfer(msg.sender, amount);
        emit Unpledged(msg.sender, amount);
    }

    /// @return total everything pledged and not yet paid out
    /// @return locked behind live entries and holdings, unbonding, or waiting to unpledge
    /// @return free available to list, hold or unpledge
    function pledges(address identity) external view returns (uint256 total, uint256 locked, uint256 free) {
        Pledge storage p = _pledges[identity];
        locked = p.locked + p.unpledging;
        free = p.free;
        total = locked + free;
    }

    /// @notice An unpledge in progress.
    function unpledging(address identity) external view returns (uint256 amount, uint64 availableAt) {
        Pledge storage p = _pledges[identity];
        return (p.unpledging, p.unpledgeAt);
    }

    /// @notice A listing or holding pledge unbonding under `id` (an entry or route id).
    function unbonding(address identity, bytes32 id) external view returns (uint256 amount, uint64 availableAt) {
        Unbond storage u = _unbonds[identity][id];
        return (u.amount, u.availableAt);
    }

    /// @notice Returns a finished unbonding under `id` to the caller's free pledge.
    function release(bytes32 id) external {
        Unbond storage u = _unbonds[msg.sender][id];
        uint256 amount = u.amount;
        if (amount == 0) revert NothingPending();
        if (epoch() < u.availableAt) revert TooEarly();
        delete _unbonds[msg.sender][id];
        Pledge storage p = _pledges[msg.sender];
        p.locked -= amount;
        p.free += amount;
        emit Released(msg.sender, id, amount);
    }

    function _lock(address identity, uint256 amount) private {
        Pledge storage p = _pledges[identity];
        if (amount > p.free) revert InsufficientFreePledge();
        p.free -= amount;
        p.locked += amount;
    }

    /// @dev Stays counted in `locked` until release(). Merging restarts the clock for both.
    function _unbond(address identity, bytes32 id, uint256 amount) private returns (uint64 at) {
        at = epoch() + unbondEpochs;
        Unbond storage u = _unbonds[identity][id];
        u.amount += amount;
        u.availableAt = at;
    }

    // ─────────────────────────────────────────────────────────────── listing

    /// @notice Lists an entry in the live set, locking pList from the caller's free pledge.
    ///         The first lister of an id is its contributor; only it can relist after delisting.
    ///         The event is the registry: description and domain live in the log (§25.3). The
    ///         domain is kept in its canonical form (`canonicalDomain`), so every spelling of one
    ///         host accrues to the same escrow.
    function listEntry(bytes32 entryId, string calldata domain, string calldata description) external {
        Entry storage e = _entries[entryId];
        if (e.live) revert EntryTaken();
        if (e.contributor != address(0) && e.contributor != msg.sender) revert EntryTaken();
        bytes memory name = canonicalDomain(domain);
        _lock(msg.sender, pList);
        e.contributor = msg.sender;
        e.domainHash = keccak256(name);
        e.live = true;
        emit EntryListed(entryId, msg.sender, string(name), description);
    }

    /// @notice Sets the caller's detail fee in UNB, for every entry it contributes at once.
    ///         Vouchers carry their own amounts; this is the published price clients charge at.
    function setFee(uint256 fee) external {
        feeOf[msg.sender] = fee;
        emit FeeSet(msg.sender, fee);
    }

    /// @notice Takes the entry out of the live set and starts unbonding its pledge. Lines
    ///         already signed for it stay claimable.
    function delistEntry(bytes32 entryId) external {
        Entry storage e = _entries[entryId];
        if (e.contributor != msg.sender) revert NotContributor();
        if (!e.live) revert EntryNotLive();
        e.live = false;
        uint64 at = _unbond(msg.sender, entryId, pList);
        emit EntryDelisted(entryId, msg.sender, at);
    }

    function entry(bytes32 entryId)
        external
        view
        returns (address contributor, bytes32 domainHash, uint256 fee, bool live)
    {
        Entry storage e = _entries[entryId];
        return (e.contributor, e.domainHash, feeOf[e.contributor], e.live);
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

    /// @notice Starts holding a route, locking pHold. Only pledged holders share the 5%.
    function holdRoute(bytes32 routeId) external {
        if (holding[msg.sender][routeId]) revert AlreadyHolding();
        _lock(msg.sender, pHold);
        holding[msg.sender][routeId] = true;
        emit HoldStarted(msg.sender, routeId);
    }

    /// @notice Stops holding and starts unbonding the holding pledge.
    function releaseHold(bytes32 routeId) external {
        if (!holding[msg.sender][routeId]) revert NotHolding();
        holding[msg.sender][routeId] = false;
        uint64 at = _unbond(msg.sender, routeId, pHold);
        emit HoldReleased(msg.sender, routeId, at);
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

    function bindDomain(string calldata domain, address owner) external {
        if (msg.sender != admin) revert NotAdmin();
        if (owner == address(0)) revert ZeroAddress();
        bytes memory name = canonicalDomain(domain);
        bytes32 h = keccak256(name);
        domainOwner[h] = owner;
        emit DomainBound(h, string(name), owner);
    }

    /// @notice Whom a domain's escrow pays: the owner bound to the name itself, or else to its
    ///         nearest bound parent. Whoever owns a domain owns its hosts' escrow, unless a host
    ///         is bound on its own.
    function escrowOwnerOf(string calldata domain) external view returns (address) {
        return _ownerOf(canonicalDomain(domain));
    }

    function _ownerOf(bytes memory name) private view returns (address owner) {
        uint256 n = name.length;
        uint256 i;
        while (true) {
            bytes32 h;
            assembly ("memory-safe") {
                h := keccak256(add(add(name, 32), i), sub(n, i))
            }
            owner = domainOwner[h];
            if (owner != address(0)) return owner;
            while (i < n && name[i] != ".") ++i;
            if (i == n) return address(0);
            ++i;
        }
    }

    /// @notice Pays a domain's escrow to its owner (`escrowOwnerOf`). Anyone may trigger it.
    function claimEscrow(string calldata domain) external nonReentrant {
        bytes memory name = canonicalDomain(domain);
        bytes32 h = keccak256(name);
        address owner = _ownerOf(name);
        if (owner == address(0)) revert DomainUnbound();
        uint256 amount = escrow[h];
        if (amount == 0) revert ZeroAmount();
        escrow[h] = 0;
        unb.safeTransfer(owner, amount);
        emit EscrowClaimed(h, owner, amount);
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
                        line.index, line.entryId, line.amount, line.passed, keccak256(abi.encodePacked(line.holders))
                    )
                )
            )
        );
    }

    /// @notice Claims one passed receipt line. Anyone may submit; payees are paid wherever
    ///         the line says, never to the submitter.
    function claim(Voucher calldata v, bytes calldata agentSig, Line calldata line, bytes32[] calldata proof)
        external
        nonReentrant
    {
        _verify(v, agentSig);
        _claim(v, line, proof);
    }

    /// @notice Claims many lines in one transaction, so a claim's write cost stays below what it
    ///         pays (§27.8). All or nothing. A voucher repeated on consecutive items is checked once.
    function claimBatch(
        Voucher[] calldata vs,
        bytes[] calldata agentSigs,
        Line[] calldata lines,
        bytes32[][] calldata proofs
    ) external nonReentrant {
        uint256 n = vs.length;
        if (agentSigs.length != n || lines.length != n || proofs.length != n) revert LengthMismatch();
        bytes32 last;
        for (uint256 i; i < n; ++i) {
            bytes32 d = voucherDigest(vs[i]);
            if (d != last) {
                _verify(vs[i], agentSigs[i]);
                last = d;
            }
            _claim(vs[i], lines[i], proofs[i]);
        }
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

    function _claim(Voucher calldata v, Line calldata line, bytes32[] calldata proof) private {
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

        // The whole balance backs signed vouchers, pending withdrawals included: that is what
        // the withdrawal delay is for.
        Account storage a = _accounts[v.payer];
        if (amount > a.balance) revert InsufficientDeposit();
        a.balance -= amount;
        if (a.pending > a.balance) a.pending = a.balance;

        Entry storage e = _entries[line.entryId];
        address contributor = e.contributor;
        if (contributor == address(0)) revert UnknownEntry();

        uint256 site = amount * SITE_PCT / 100;
        escrow[e.domainHash] += site;
        uint256 platformCut = amount * PLATFORM_PCT / 100;
        if (platformCut != 0) unb.safeTransfer(platform, platformCut);
        uint256 paidHolders = _payHolders(line.entryId, line.holders, amount * HOLDERS_PCT / 100);
        uint256 toContributor = amount * CONTRIB_PCT / 100;
        if (toContributor != 0) unb.safeTransfer(contributor, toContributor);
        // The burn takes the remainder: the 5% burn share, the holders' share no one served, and the rounding dust,
        // so the five shares always sum to the fee exactly (formal/UnbEconomy.lean, split_conserves).
        uint256 burned = amount - site - platformCut - paidHolders - toContributor;
        if (burned != 0) unb.safeTransfer(BURN, burned);

        emit Claimed(v.payer, v.agent, line.entryId, amount, line.index);
    }

    /// @dev Splits `pool` equally among the distinct listed holders that hold the route now.
    ///      Returns what was paid; the remainder stays with the caller's contributor share.
    function _payHolders(bytes32 routeId, address[] calldata holders, uint256 pool) private returns (uint256 paid) {
        uint256 n = holders.length;
        if (pool == 0 || n == 0) return 0;
        address[] memory q = new address[](n);
        uint256 m;
        for (uint256 i; i < n; ++i) {
            address h = holders[i];
            if (!holding[h][routeId]) continue;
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
        uint256 each = pool / m;
        if (each == 0) return 0;
        for (uint256 j; j < m; ++j) {
            unb.safeTransfer(q[j], each);
        }
        return each * m;
    }
}
