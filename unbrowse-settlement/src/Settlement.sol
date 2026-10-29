// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {EIP712} from "@openzeppelin/contracts/utils/cryptography/EIP712.sol";
import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";
import {MerkleProof} from "@openzeppelin/contracts/utils/cryptography/MerkleProof.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import {Split} from "./lib/Split.sol";

/// @title Unbrowse Settlement (Phase 1)
/// @notice Holds payers' UNB credits, redeems the vouchers their agents sign, and pays each
///         epoch's 55 / 30 / 5 / 10 split: contributors and skill authors (vesting, with
///         clawback), website escrow, and the network's capped share.
/// @dev Nothing is minted or burned here; UNB is an existing fixed-supply token. Per-call
///      attribution is computed off-chain by the epoch job from the payers' signed tallies
///      and posted as Merkle roots. The contract enforces what it can see: only signed
///      vouchers move credits, the posted parts sum to what was redeemed, the network takes
///      at most 10% and websites at most 30%, and nobody claims more than their epoch holds.
contract Settlement is EIP712, ReentrancyGuard {
    using SafeERC20 for IERC20;

    // ─────────────────────────────────────────────────────────────── types

    struct Voucher {
        address agent; // key authorised by the wallet
        address wallet; // whose credits pay
        uint64 epoch;
        uint256 cumulative; // total UNB owed this epoch; only ever increases
        bytes32 tallyRoot; // Merkle root of (entryId, kind, skillId, amount, checkPassed)
    }

    struct Roots {
        bytes32 contributorRoot; // (account, unb): contributors and skill authors, net of nothing; vests
        uint256 contributorTotal;
        bytes32 domainRoot; // (domainHash, owner, cumulative unb ever accrued)
        uint256 domainTotal; // this epoch's accrual
        bytes32 networkRoot; // (recipient, lineItem, unb)
        uint256 networkTotal;
        bytes32 clawbackRoot; // (account, sourceEpoch, unb, refundWallet)
        bytes32 dataHash; // hash of the published epoch data, for recomputation
    }

    struct Agent {
        address wallet;
        uint64 activeFrom;
        uint64 expiry;
        uint256 cap; // lifetime spending cap; only ever increases
        uint256 spent;
    }

    struct Withdrawal {
        uint256 amount;
        uint64 unlockEpoch;
    }

    struct Epoch {
        uint256 redeemed;
        uint256 contributorTotal;
        uint256 domainTotal;
        uint256 networkTotal;
        uint256 contributorClaimed;
        uint256 networkClaimed;
        bytes32 contributorRoot;
        bytes32 domainRoot;
        bytes32 networkRoot;
        bytes32 clawbackRoot;
        bytes32 dataHash;
        uint64 postedAt; // 0 until roots are posted
        bool approved; // council co-signature
        bool voided;
    }

    struct Position {
        uint256 amount; // the vesting 75%
        uint256 released;
        uint256 clawed;
        uint64 start;
    }

    struct Dispute {
        address caller;
        uint64 epoch;
        bytes32 callId;
        uint256 bond;
        bool resolved;
    }

    struct Skill {
        address author;
        bytes32 contentHash;
        bytes32 routesHash;
        uint256 bond;
        uint64 bondUnlock; // set when retired
        bool delisted;
    }

    struct ClawbackLeaf {
        address account;
        uint64 sourceEpoch;
        uint256 amount;
        address refundWallet;
    }

    /// @dev Proof of an unclaimed contributor leaf, so a clawback or dispute can claim it on
    ///      the contributor's behalf before taking from its unvested part.
    struct SourceClaim {
        uint256 amount;
        bytes32[] proof;
    }

    enum Param {
        Admin,
        Poster,
        Council,
        Arbiter,
        ChallengeWindow,
        SkillBond,
        DisputeBond,
        ChallengeBond
    }

    struct PendingChange {
        uint256 value;
        uint64 eta;
    }

    // ─────────────────────────────────────────────────────────────── constants

    bytes32 public constant VOUCHER_TYPEHASH = keccak256(
        "Voucher(address agent,address wallet,uint64 epoch,uint256 cumulative,bytes32 tallyRoot)"
    );
    /// @notice What an agent key signs to consent to paying from one wallet's credits.
    bytes32 public constant AGENT_BINDING_TYPEHASH = keccak256("AgentBinding(address agent,address wallet)");

    uint256 public constant VEST_NOW_BPS = 2_500; // a quarter at once
    uint256 public constant VEST_DURATION = 90 days; // the rest linearly
    uint64 public constant WITHDRAW_DELAY_EPOCHS = 2;
    uint256 public constant TIMELOCK_DELAY = 7 days;
    uint256 public constant MIN_CHALLENGE_WINDOW = 1 hours;
    uint256 public constant MAX_CHALLENGE_WINDOW = 14 days;

    // ─────────────────────────────────────────────────────────────── config

    IERC20 public immutable unb;
    uint64 public immutable genesis;
    uint64 public immutable epochLength;

    address public admin; // proposes timelocked changes
    address public poster; // posts epochs (Unbrowse in Phase 1)
    address public council; // co-signs or voids epochs
    address public arbiter; // decides disputes and skill challenges (Unbrowse in Phase 1)
    uint256 public challengeWindow;
    uint256 public skillBond; // minimum bond for a skill that uses a state-changing route
    uint256 public disputeBond;
    uint256 public challengeBond;

    mapping(Param => PendingChange) public pendingChanges;

    // ─────────────────────────────────────────────────────────────── state

    mapping(address => uint256) public credits;
    mapping(address => Withdrawal) public withdrawals;
    mapping(address => Agent) public agents;

    mapping(uint64 => Epoch) public epochs;
    mapping(uint64 => mapping(address => bool)) public voucherRedeemed; // epoch → agent

    mapping(address => mapping(uint64 => Position)) public positions; // account → epoch
    mapping(uint64 => mapping(address => bool)) public claimed; // epoch → account
    mapping(uint64 => mapping(bytes32 => bool)) public leafUsed; // epoch → network/clawback leaf

    mapping(bytes32 => uint256) public escrowPaid; // domainHash → paid so far
    mapping(bytes32 => uint64) public escrowEpoch; // domainHash → latest epoch claimed against
    uint256 public escrowAccrued;
    uint256 public escrowPaidTotal;
    /// @notice Every epoch below this one is settled for escrow: it opened for claims, or it can
    ///         never accrue (nothing redeemed, its redemption window closed, never posted). A
    ///         cumulative domain leaf is only paid once every epoch it can fold in is settled.
    uint64 public escrowSettledBefore;
    /// @notice What the settled epochs accrued to domains: the most escrow can ever have paid.
    uint256 public escrowSettledAccrued;

    mapping(bytes32 => bool) public stateChangingRoute;
    mapping(bytes32 => Skill) public skills;
    /// @notice skillId => challenger => its bond. Any wallet may challenge while the author's bond
    ///         is at stake, so no challenger holds the only slot; the arbiter rules on each.
    mapping(bytes32 => mapping(address => uint256)) public skillChallenges;
    mapping(bytes32 => uint256) public openSkillChallenges;

    Dispute[] public disputes;

    // ─────────────────────────────────────────────────────────────── events

    event Deposited(address indexed wallet, uint256 amount);
    event WithdrawRequested(address indexed wallet, uint256 amount, uint64 unlockEpoch);
    event Withdrawn(address indexed wallet, uint256 amount);
    event AgentAuthorized(address indexed wallet, address indexed agent, uint256 cap, uint64 expiry);
    event AgentRevoked(address indexed wallet, address indexed agent, uint64 expiry);
    event VoucherRedeemed(
        uint64 indexed epoch,
        address indexed agent,
        address indexed wallet,
        uint256 cumulative,
        uint256 redeemed,
        bytes32 tallyRoot
    );
    event RootsPosted(uint64 indexed epoch, uint256 redeemed, Roots roots);
    event EpochChallenged(uint64 indexed epoch, address indexed challenger, bytes evidence);
    event EpochApproved(uint64 indexed epoch);
    event EpochVoided(uint64 indexed epoch);
    event Claimed(uint64 indexed epoch, address indexed account, uint256 amount, uint256 paidNow);
    event Released(uint64 indexed epoch, address indexed account, uint256 amount);
    event ClawedBack(address indexed account, uint64 indexed sourceEpoch, uint256 amount, address refundWallet);
    event NetworkPaid(uint64 indexed epoch, address indexed recipient, bytes32 indexed lineItem, uint256 amount);
    event EscrowClaimed(uint64 indexed epoch, bytes32 indexed domainHash, address indexed owner, uint256 amount);
    event DisputeOpened(uint256 indexed id, uint64 indexed epoch, address indexed caller, bytes32 callId, uint256 bond);
    event DisputeResolved(uint256 indexed id, bool callerWasRight, address contributor, uint256 refunded);
    event StateChangingSet(bytes32 indexed routeId, bool stateChanging);
    event SkillPublished(bytes32 indexed skillId, address indexed author, bytes32 contentHash, uint256 bond);
    event SkillRetired(bytes32 indexed skillId, uint64 bondUnlock);
    event SkillChallenged(bytes32 indexed skillId, address indexed challenger, uint256 bond);
    event SkillChallengeResolved(bytes32 indexed skillId, address indexed challenger, bool authorAtFault);
    event ChangeProposed(Param indexed param, uint256 value, uint64 eta);
    event ChangeCancelled(Param indexed param);
    event ChangeExecuted(Param indexed param, uint256 value);

    // ─────────────────────────────────────────────────────────────── errors

    error Unauthorized();
    error ZeroAmount();
    error ZeroAddress();
    error BadConfig();
    error AgentBoundToOtherWallet();
    error AgentStillSettling();
    error CannotShortenCurrentEpoch();
    error CapCanOnlyIncrease();
    error NotWithdrawable();
    error EpochNotClosed();
    error VoucherWindowClosed();
    error RootsAlreadyPosted();
    error WrongEpoch();
    error DuplicateAgent();
    error BadSignature();
    error AgentNotValid();
    error LengthMismatch();
    error NotConserved();
    error NetworkCapExceeded();
    error WebsiteShareExceeded();
    error NotPosted();
    error NotVoided();
    error ClaimsAlreadyOpen();
    error ClaimsNotOpen();
    error AlreadyClaimed();
    error InvalidProof();
    error ExceedsEpochTotal();
    error NothingToRelease();
    error StaleEscrowRoot();
    error NothingToClaim();
    error ChallengeWindowClosed();
    error BondTooSmall();
    error AlreadyResolved();
    error SkillExists();
    error UnknownSkill();
    error SkillDelisted();
    error ChallengeOpen();
    error NoChallenge();
    error BondLocked();
    error NotAuthor();
    error NoPendingChange();
    error TimelockNotElapsed();
    error EarlierEpochUnsettled();

    // ─────────────────────────────────────────────────────────────── modifiers

    modifier only(address who) {
        if (msg.sender != who) revert Unauthorized();
        _;
    }

    // ─────────────────────────────────────────────────────────────── constructor

    constructor(
        IERC20 unb_,
        uint64 genesis_,
        uint64 epochLength_,
        address admin_,
        address poster_,
        address council_,
        address arbiter_,
        uint256 challengeWindow_
    ) EIP712("Unbrowse Settlement", "1") {
        if (address(unb_) == address(0) || admin_ == address(0) || poster_ == address(0)) revert ZeroAddress();
        if (council_ == address(0) || arbiter_ == address(0)) revert ZeroAddress();
        if (genesis_ > block.timestamp || epochLength_ == 0) revert BadConfig();
        if (challengeWindow_ < MIN_CHALLENGE_WINDOW || challengeWindow_ > MAX_CHALLENGE_WINDOW) revert BadConfig();
        unb = unb_;
        genesis = genesis_;
        epochLength = epochLength_;
        admin = admin_;
        poster = poster_;
        council = council_;
        arbiter = arbiter_;
        challengeWindow = challengeWindow_;
    }

    // ─────────────────────────────────────────────────────────────── epochs

    function currentEpoch() public view returns (uint64) {
        return uint64((block.timestamp - genesis) / epochLength);
    }

    function epochStart(uint64 epoch) public view returns (uint64) {
        return genesis + epoch * epochLength;
    }

    function epochEnd(uint64 epoch) public view returns (uint64) {
        return epochStart(epoch + 1);
    }

    function claimsOpen(uint64 epoch) public view returns (bool) {
        Epoch storage e = epochs[epoch];
        return e.postedAt != 0 && e.approved && !e.voided && block.timestamp >= e.postedAt + challengeWindow;
    }

    // ─────────────────────────────────────────────────────────────── payers

    function deposit(uint256 amount) external nonReentrant {
        if (amount == 0) revert ZeroAmount();
        uint256 received = _pull(msg.sender, amount);
        credits[msg.sender] += received;
        emit Deposited(msg.sender, received);
    }

    /// @notice Executes after two epochs, so a payer cannot leave ahead of vouchers it has
    ///         signed. Vouchers for epoch e are redeemable only during e + 1.
    function requestWithdraw(uint256 amount) external {
        if (amount == 0) revert ZeroAmount();
        uint64 unlock = currentEpoch() + WITHDRAW_DELAY_EPOCHS;
        withdrawals[msg.sender] = Withdrawal(amount, unlock);
        emit WithdrawRequested(msg.sender, amount, unlock);
    }

    function withdraw() external nonReentrant {
        Withdrawal memory w = withdrawals[msg.sender];
        if (w.amount == 0 || currentEpoch() < w.unlockEpoch) revert NotWithdrawable();
        delete withdrawals[msg.sender];
        uint256 amount = _min(w.amount, credits[msg.sender]);
        credits[msg.sender] -= amount;
        unb.safeTransfer(msg.sender, amount);
        emit Withdrawn(msg.sender, amount);
    }

    /// @notice Credits a route server can count on: credits less any pending withdrawal.
    function spendable(address wallet) external view returns (uint256) {
        uint256 c = credits[wallet];
        uint256 w = withdrawals[wallet].amount;
        return c > w ? c - w : 0;
    }

    /// @notice Authorise an agent key, or raise its cap or extend its expiry.
    /// @dev While an agent is active its cap only rises and its expiry cannot fall inside the
    ///      current epoch, so a payer cannot dodge vouchers already signed. An expired agent can
    ///      be re-authorised once its last epoch's redemption window has closed. A key binds to a
    ///      wallet for good, so the first binding needs the key's own consent: `agentSig` is its
    ///      signature over `agentBindingDigest(agent, msg.sender)`. Later calls ignore it.
    function authorizeAgent(address agent, uint256 cap, uint64 expiry, bytes calldata agentSig) external {
        if (agent == address(0)) revert ZeroAddress();
        Agent storage a = agents[agent];
        uint64 nowTs = uint64(block.timestamp);
        if (a.wallet == address(0)) {
            (address signer, ECDSA.RecoverError err,) = ECDSA.tryRecover(agentBindingDigest(agent, msg.sender), agentSig);
            if (err != ECDSA.RecoverError.NoError || signer != agent) revert BadSignature();
            a.wallet = msg.sender;
            a.activeFrom = nowTs;
        } else {
            if (a.wallet != msg.sender) revert AgentBoundToOtherWallet();
            if (nowTs < a.expiry) {
                if (cap < a.cap) revert CapCanOnlyIncrease();
                if (expiry < a.expiry && expiry < epochEnd(currentEpoch())) revert CannotShortenCurrentEpoch();
            } else {
                if (a.expiry > genesis) {
                    uint64 lastValid = uint64((a.expiry - 1 - genesis) / epochLength);
                    if (currentEpoch() < lastValid + 2) revert AgentStillSettling();
                }
                a.activeFrom = nowTs;
            }
        }
        a.cap = cap;
        a.expiry = expiry;
        emit AgentAuthorized(msg.sender, agent, cap, expiry);
    }

    /// @notice Stops an agent from the start of the next epoch; this epoch's vouchers stand.
    function revokeAgent(address agent) external {
        Agent storage a = agents[agent];
        if (a.wallet != msg.sender) revert Unauthorized();
        uint64 end = epochEnd(currentEpoch());
        if (a.expiry > end) a.expiry = end;
        emit AgentRevoked(msg.sender, agent, a.expiry);
    }

    // ─────────────────────────────────────────────────────────────── epoch posting

    /// @notice Redeem the latest voucher per agent for `epoch` and post its roots in one call.
    function postEpoch(uint64 epoch, Voucher[] calldata vouchers, bytes[] calldata sigs, Roots calldata roots)
        external
        only(poster)
    {
        if (vouchers.length != 0) _redeemAll(epoch, vouchers, sigs);
        _postRoots(epoch, roots);
    }

    /// @notice Redeem vouchers in batches when one transaction is not enough; call
    ///         `postRoots` after the last batch.
    function redeemVouchers(uint64 epoch, Voucher[] calldata vouchers, bytes[] calldata sigs) external only(poster) {
        _redeemAll(epoch, vouchers, sigs);
    }

    function postRoots(uint64 epoch, Roots calldata roots) external only(poster) {
        _postRoots(epoch, roots);
    }

    /// @notice After the council voids an epoch, post corrected roots. Redemptions stand:
    ///         they rest on the payers' signatures, not on the poster's attribution.
    function repostRoots(uint64 epoch, Roots calldata roots) external only(poster) {
        Epoch storage e = epochs[epoch];
        if (!e.voided) revert NotVoided();
        e.voided = false;
        e.postedAt = 0;
        _postRoots(epoch, roots);
    }

    /// @notice Anyone may publish evidence against a posted epoch before claims open.
    function challenge(uint64 epoch, bytes calldata evidence) external {
        Epoch storage e = epochs[epoch];
        if (e.postedAt == 0 || e.voided) revert NotPosted();
        if (claimsOpen(epoch)) revert ClaimsAlreadyOpen();
        emit EpochChallenged(epoch, msg.sender, evidence);
    }

    function approveEpoch(uint64 epoch) external only(council) {
        Epoch storage e = epochs[epoch];
        if (e.postedAt == 0 || e.voided) revert NotPosted();
        e.approved = true;
        emit EpochApproved(epoch);
    }

    function voidEpoch(uint64 epoch) external only(council) {
        Epoch storage e = epochs[epoch];
        if (e.postedAt == 0 || e.voided) revert NotPosted();
        // Once settled, an epoch's accrual may already be paid through a later cumulative leaf.
        if (claimsOpen(epoch) || epoch < escrowSettledBefore) revert ClaimsAlreadyOpen();
        e.voided = true;
        e.approved = false;
        escrowAccrued -= e.domainTotal;
        emit EpochVoided(epoch);
    }

    // ─────────────────────────────────────────────────────────────── claims

    function claim(uint64 epoch, uint256 amount, bytes32[] calldata proof) external nonReentrant {
        _claim(msg.sender, epoch, amount, proof);
    }

    /// @notice Anyone may trigger a contributor's claim; the UNB goes to the contributor.
    function claimFor(address account, uint64 epoch, uint256 amount, bytes32[] calldata proof) external nonReentrant {
        _claim(account, epoch, amount, proof);
    }

    function release(uint64 epoch) external nonReentrant {
        Position storage p = positions[msg.sender][epoch];
        uint256 amount = _vested(p) - p.released;
        if (amount == 0) revert NothingToRelease();
        p.released += amount;
        unb.safeTransfer(msg.sender, amount);
        emit Released(epoch, msg.sender, amount);
    }

    function claimNetwork(uint64 epoch, address recipient, bytes32 lineItem, uint256 amount, bytes32[] calldata proof)
        external
        nonReentrant
    {
        if (!claimsOpen(epoch)) revert ClaimsNotOpen();
        Epoch storage e = epochs[epoch];
        bytes32 leaf = networkLeaf(recipient, lineItem, amount);
        if (leafUsed[epoch][leaf]) revert AlreadyClaimed();
        if (!MerkleProof.verifyCalldata(proof, e.networkRoot, leaf)) revert InvalidProof();
        leafUsed[epoch][leaf] = true;
        e.networkClaimed += amount;
        if (e.networkClaimed > e.networkTotal) revert ExceedsEpochTotal();
        unb.safeTransfer(recipient, amount);
        emit NetworkPaid(epoch, recipient, lineItem, amount);
    }

    /// @notice Pay a verified owner what its domain has accrued and not yet been paid.
    /// @dev Domain leaves are cumulative, so any later epoch's root carries the full balance. That
    ///      is why every earlier epoch must be settled first, and why the bound is what settled
    ///      epochs accrued: a leaf can't pay out accrual the council may still void.
    function claimEscrow(uint64 epoch, bytes32 domainHash, address owner, uint256 cumulative, bytes32[] calldata proof)
        external
        nonReentrant
    {
        if (!claimsOpen(epoch)) revert ClaimsNotOpen();
        if (owner == address(0)) revert ZeroAddress();
        if (epoch < escrowEpoch[domainHash]) revert StaleEscrowRoot();
        if (_settleEscrow(epoch) <= epoch) revert EarlierEpochUnsettled();
        bytes32 leaf = domainLeaf(domainHash, owner, cumulative);
        if (!MerkleProof.verifyCalldata(proof, epochs[epoch].domainRoot, leaf)) revert InvalidProof();
        uint256 paid = escrowPaid[domainHash];
        if (cumulative <= paid) revert NothingToClaim();
        uint256 amount = cumulative - paid;
        escrowPaid[domainHash] = cumulative;
        escrowEpoch[domainHash] = epoch;
        escrowPaidTotal += amount;
        if (escrowPaidTotal > escrowSettledAccrued) revert ExceedsEpochTotal();
        unb.safeTransfer(owner, amount);
        emit EscrowClaimed(epoch, domainHash, owner, amount);
    }

    /// @notice Moves the escrow watermark past every settled epoch up to `through`. claimEscrow
    ///         does this itself; this lets anyone catch up in steps after a long quiet stretch.
    function settleEscrow(uint64 through) external returns (uint64) {
        return _settleEscrow(through);
    }

    function _settleEscrow(uint64 through) internal returns (uint64 k) {
        k = escrowSettledBefore;
        uint256 accrued = escrowSettledAccrued;
        uint64 start = k;
        while (k <= through && _escrowSettled(k)) {
            accrued += epochs[k].domainTotal;
            ++k;
        }
        if (k != start) {
            escrowSettledBefore = k;
            escrowSettledAccrued = accrued;
        }
    }

    function _escrowSettled(uint64 epoch) internal view returns (bool) {
        Epoch storage e = epochs[epoch];
        if (e.postedAt == 0) return e.redeemed == 0 && currentEpoch() > epoch + 1;
        return claimsOpen(epoch);
    }

    /// @notice Apply a clawback posted in `epoch`'s root: take up to `leaf.amount` from the
    ///         account's unvested earnings for `leaf.sourceEpoch` and refund it to the payer.
    function applyClawback(uint64 epoch, ClawbackLeaf calldata leaf, bytes32[] calldata proof, SourceClaim calldata source)
        external
        nonReentrant
    {
        if (!claimsOpen(epoch)) revert ClaimsNotOpen();
        bytes32 h = clawbackLeaf(leaf.account, leaf.sourceEpoch, leaf.amount, leaf.refundWallet);
        if (leafUsed[epoch][h]) revert AlreadyClaimed();
        if (!MerkleProof.verifyCalldata(proof, epochs[epoch].clawbackRoot, h)) revert InvalidProof();
        leafUsed[epoch][h] = true;
        _clawback(leaf.account, leaf.sourceEpoch, leaf.amount, leaf.refundWallet, source);
    }

    // ─────────────────────────────────────────────────────────────── disputes

    /// @notice A caller charged for a bad result disputes it within the epoch's challenge
    ///         window by posting a bond. In Phase 1 the arbiter decides by replay.
    function dispute(uint64 epoch, bytes32 callId, uint256 bond) external nonReentrant returns (uint256 id) {
        Epoch storage e = epochs[epoch];
        if (e.postedAt == 0) revert NotPosted();
        if (block.timestamp >= e.postedAt + challengeWindow) revert ChallengeWindowClosed();
        if (bond < disputeBond || bond == 0) revert BondTooSmall();
        uint256 received = _pull(msg.sender, bond);
        id = disputes.length;
        disputes.push(Dispute(msg.sender, epoch, callId, received, false));
        emit DisputeOpened(id, epoch, msg.sender, callId, received);
    }

    /// @param refund     if the caller was right, how much to refund from the contributor's
    ///                   unvested earnings for `sourceEpoch`
    function resolveDispute(
        uint256 id,
        bool callerWasRight,
        address contributor,
        uint64 sourceEpoch,
        uint256 refund,
        SourceClaim calldata source
    ) external only(arbiter) nonReentrant {
        Dispute storage d = disputes[id];
        if (d.resolved) revert AlreadyResolved();
        d.resolved = true;
        uint256 refunded;
        if (callerWasRight) {
            if (refund != 0) refunded = _clawback(contributor, sourceEpoch, refund, d.caller, source);
            unb.safeTransfer(d.caller, d.bond);
        } else {
            if (contributor == address(0)) revert ZeroAddress();
            unb.safeTransfer(contributor, d.bond);
        }
        emit DisputeResolved(id, callerWasRight, contributor, refunded);
    }

    function disputeCount() external view returns (uint256) {
        return disputes.length;
    }

    // ─────────────────────────────────────────────────────────────── skills

    function setStateChanging(bytes32[] calldata routeIds, bool stateChanging) external only(poster) {
        for (uint256 i; i < routeIds.length; ++i) {
            stateChangingRoute[routeIds[i]] = stateChanging;
            emit StateChangingSet(routeIds[i], stateChanging);
        }
    }

    /// @notice Publish a skill. A skill that uses a state-changing route needs a bond of at
    ///         least `skillBond`; read-only skills need none.
    function publishSkill(bytes32 skillId, bytes32[] calldata routeIds, bytes32 contentHash, uint256 bond)
        external
        nonReentrant
    {
        if (skills[skillId].author != address(0)) revert SkillExists();
        bool writes;
        for (uint256 i; i < routeIds.length; ++i) {
            if (stateChangingRoute[routeIds[i]]) {
                writes = true;
                break;
            }
        }
        if (writes && (bond < skillBond || bond == 0)) revert BondTooSmall();
        uint256 received = bond == 0 ? 0 : _pull(msg.sender, bond);
        skills[skillId] = Skill(msg.sender, contentHash, keccak256(abi.encode(routeIds)), received, 0, false);
        emit SkillPublished(skillId, msg.sender, contentHash, received);
    }

    /// @notice Delist a skill; its bond stays challengeable for one challenge window.
    function retireSkill(bytes32 skillId) external {
        Skill storage s = skills[skillId];
        if (s.author != msg.sender) revert NotAuthor();
        if (s.delisted) revert SkillDelisted();
        s.delisted = true;
        s.bondUnlock = uint64(block.timestamp + challengeWindow);
        emit SkillRetired(skillId, s.bondUnlock);
    }

    function withdrawSkillBond(bytes32 skillId) external nonReentrant {
        Skill storage s = skills[skillId];
        if (s.author != msg.sender) revert NotAuthor();
        if (s.bondUnlock == 0 || block.timestamp < s.bondUnlock) revert BondLocked();
        if (openSkillChallenges[skillId] != 0) revert ChallengeOpen();
        uint256 bond = s.bond;
        if (bond == 0) revert NothingToClaim();
        s.bond = 0;
        unb.safeTransfer(msg.sender, bond);
    }

    /// @notice Any number of wallets may challenge a skill whose bond is at stake, one challenge
    ///         each: an open challenge never shuts others out, so an author can't fill the only
    ///         slot from a wallet of its own and take its forfeited bond back.
    function challengeSkill(bytes32 skillId, uint256 bond) external nonReentrant {
        Skill storage s = skills[skillId];
        if (s.author == address(0)) revert UnknownSkill();
        if (s.delisted && (s.bond == 0 || block.timestamp >= s.bondUnlock)) revert SkillDelisted();
        if (skillChallenges[skillId][msg.sender] != 0) revert ChallengeOpen();
        if (bond < challengeBond || bond == 0) revert BondTooSmall();
        uint256 received = _pull(msg.sender, bond);
        if (received == 0) revert BondTooSmall();
        skillChallenges[skillId][msg.sender] = received;
        openSkillChallenges[skillId] += 1;
        emit SkillChallenged(skillId, msg.sender, received);
    }

    /// @notice Rules on one challenger's challenge. At fault: the skill is delisted and this
    ///         challenger takes back its bond plus the author's, if not already forfeited to an
    ///         earlier ruling. Otherwise the author takes this challenger's bond. The arbiter
    ///         chooses which challenge to uphold. Clawback of the author's unvested skill earnings
    ///         is posted through the clawback root.
    function resolveSkillChallenge(bytes32 skillId, address challenger, bool authorAtFault)
        external
        only(arbiter)
        nonReentrant
    {
        uint256 bond = skillChallenges[skillId][challenger];
        if (bond == 0) revert NoChallenge();
        delete skillChallenges[skillId][challenger];
        openSkillChallenges[skillId] -= 1;
        Skill storage s = skills[skillId];
        if (authorAtFault) {
            uint256 forfeited = s.bond;
            s.bond = 0;
            s.delisted = true;
            unb.safeTransfer(challenger, bond + forfeited);
        } else {
            unb.safeTransfer(s.author, bond);
        }
        emit SkillChallengeResolved(skillId, challenger, authorAtFault);
    }

    // ─────────────────────────────────────────────────────────────── timelocked config

    function proposeChange(Param param, uint256 value) external only(admin) {
        _validate(param, value);
        uint64 eta = uint64(block.timestamp + TIMELOCK_DELAY);
        pendingChanges[param] = PendingChange(value, eta);
        emit ChangeProposed(param, value, eta);
    }

    function cancelChange(Param param) external only(admin) {
        if (pendingChanges[param].eta == 0) revert NoPendingChange();
        delete pendingChanges[param];
        emit ChangeCancelled(param);
    }

    function executeChange(Param param) external {
        PendingChange memory p = pendingChanges[param];
        if (p.eta == 0) revert NoPendingChange();
        if (block.timestamp < p.eta) revert TimelockNotElapsed();
        delete pendingChanges[param];
        uint256 v = p.value;
        if (param == Param.Admin) admin = address(uint160(v));
        else if (param == Param.Poster) poster = address(uint160(v));
        else if (param == Param.Council) council = address(uint160(v));
        else if (param == Param.Arbiter) arbiter = address(uint160(v));
        else if (param == Param.ChallengeWindow) challengeWindow = v;
        else if (param == Param.SkillBond) skillBond = v;
        else if (param == Param.DisputeBond) disputeBond = v;
        else challengeBond = v;
        emit ChangeExecuted(param, v);
    }

    // ─────────────────────────────────────────────────────────────── leaf encodings

    function contributorLeaf(address account, uint256 amount) public pure returns (bytes32) {
        return keccak256(bytes.concat(keccak256(abi.encode(account, amount))));
    }

    function domainLeaf(bytes32 domainHash, address owner, uint256 cumulative) public pure returns (bytes32) {
        return keccak256(bytes.concat(keccak256(abi.encode(domainHash, owner, cumulative))));
    }

    function networkLeaf(address recipient, bytes32 lineItem, uint256 amount) public pure returns (bytes32) {
        return keccak256(bytes.concat(keccak256(abi.encode(recipient, lineItem, amount))));
    }

    function clawbackLeaf(address account, uint64 sourceEpoch, uint256 amount, address refundWallet)
        public
        pure
        returns (bytes32)
    {
        return keccak256(bytes.concat(keccak256(abi.encode(account, sourceEpoch, amount, refundWallet))));
    }

    function voucherDigest(Voucher calldata v) public view returns (bytes32) {
        return _hashTypedDataV4(
            keccak256(abi.encode(VOUCHER_TYPEHASH, v.agent, v.wallet, v.epoch, v.cumulative, v.tallyRoot))
        );
    }

    /// @notice The EIP-712 digest an agent key signs to bind itself to `wallet`.
    function agentBindingDigest(address agent, address wallet) public view returns (bytes32) {
        return _hashTypedDataV4(keccak256(abi.encode(AGENT_BINDING_TYPEHASH, agent, wallet)));
    }

    // ─────────────────────────────────────────────────────────────── views

    function vested(address account, uint64 epoch) external view returns (uint256) {
        return _vested(positions[account][epoch]);
    }

    function unvested(address account, uint64 epoch) public view returns (uint256) {
        Position storage p = positions[account][epoch];
        return p.amount - p.clawed - _vested(p);
    }

    // ─────────────────────────────────────────────────────────────── internals

    function _redeemAll(uint64 epoch, Voucher[] calldata vouchers, bytes[] calldata sigs) internal {
        if (vouchers.length != sigs.length) revert LengthMismatch();
        if (currentEpoch() != epoch + 1) revert VoucherWindowClosed();
        Epoch storage e = epochs[epoch];
        if (e.postedAt != 0 || e.voided) revert RootsAlreadyPosted();
        uint64 start = epochStart(epoch);
        uint64 end = epochEnd(epoch);
        uint256 total;
        for (uint256 i; i < vouchers.length; ++i) {
            total += _redeem(epoch, start, end, vouchers[i], sigs[i]);
        }
        e.redeemed += total;
    }

    function _redeem(uint64 epoch, uint64 start, uint64 end, Voucher calldata v, bytes calldata sig)
        internal
        returns (uint256 amount)
    {
        if (v.epoch != epoch) revert WrongEpoch();
        if (voucherRedeemed[epoch][v.agent]) revert DuplicateAgent();
        voucherRedeemed[epoch][v.agent] = true;
        if (ECDSA.recoverCalldata(voucherDigest(v), sig) != v.agent) revert BadSignature();

        Agent storage a = agents[v.agent];
        if (a.wallet != v.wallet || v.wallet == address(0)) revert AgentNotValid();
        if (a.expiry <= start || a.activeFrom >= end) revert AgentNotValid();

        uint256 capLeft = a.cap > a.spent ? a.cap - a.spent : 0;
        amount = _min(_min(v.cumulative, capLeft), credits[v.wallet]);
        a.spent += amount;
        credits[v.wallet] -= amount;
        emit VoucherRedeemed(epoch, v.agent, v.wallet, v.cumulative, amount, v.tallyRoot);
    }

    function _postRoots(uint64 epoch, Roots calldata r) internal {
        if (epoch >= currentEpoch()) revert EpochNotClosed();
        Epoch storage e = epochs[epoch];
        if (e.postedAt != 0 || e.voided) revert RootsAlreadyPosted();
        uint256 redeemed = e.redeemed;
        if (r.contributorTotal + r.domainTotal + r.networkTotal != redeemed) revert NotConserved();
        if (r.networkTotal > redeemed * Split.NETWORK_BPS / Split.BPS) revert NetworkCapExceeded();
        if (r.domainTotal > redeemed * Split.WEBSITE_BPS / Split.BPS) revert WebsiteShareExceeded();

        e.contributorRoot = r.contributorRoot;
        e.contributorTotal = r.contributorTotal;
        e.domainRoot = r.domainRoot;
        e.domainTotal = r.domainTotal;
        e.networkRoot = r.networkRoot;
        e.networkTotal = r.networkTotal;
        e.clawbackRoot = r.clawbackRoot;
        e.dataHash = r.dataHash;
        e.postedAt = uint64(block.timestamp);
        escrowAccrued += r.domainTotal;
        emit RootsPosted(epoch, redeemed, r);
    }

    function _claim(address account, uint64 epoch, uint256 amount, bytes32[] calldata proof) internal {
        if (!claimsOpen(epoch)) revert ClaimsNotOpen();
        if (claimed[epoch][account]) revert AlreadyClaimed();
        Epoch storage e = epochs[epoch];
        if (!MerkleProof.verifyCalldata(proof, e.contributorRoot, contributorLeaf(account, amount))) {
            revert InvalidProof();
        }
        claimed[epoch][account] = true;
        e.contributorClaimed += amount;
        if (e.contributorClaimed > e.contributorTotal) revert ExceedsEpochTotal();

        uint256 paidNow = amount * VEST_NOW_BPS / Split.BPS;
        positions[account][epoch] = Position(amount - paidNow, 0, 0, epochEnd(epoch));
        if (paidNow != 0) unb.safeTransfer(account, paidNow);
        emit Claimed(epoch, account, amount, paidNow);
    }

    function _clawback(
        address account,
        uint64 sourceEpoch,
        uint256 amount,
        address refundWallet,
        SourceClaim calldata source
    ) internal returns (uint256 taken) {
        if (refundWallet == address(0)) revert ZeroAddress();
        if (!claimed[sourceEpoch][account]) _claim(account, sourceEpoch, source.amount, source.proof);
        Position storage p = positions[account][sourceEpoch];
        taken = _min(amount, unvested(account, sourceEpoch));
        p.clawed += taken;
        credits[refundWallet] += taken;
        emit ClawedBack(account, sourceEpoch, taken, refundWallet);
    }

    /// @dev Vests linearly from the epoch's end; a clawback takes the tail.
    function _vested(Position storage p) internal view returns (uint256) {
        if (p.start == 0 || block.timestamp <= p.start) return 0;
        uint256 elapsed = block.timestamp - p.start;
        uint256 linear = elapsed >= VEST_DURATION ? p.amount : p.amount * elapsed / VEST_DURATION;
        return _min(linear, p.amount - p.clawed);
    }

    function _pull(address from, uint256 amount) internal returns (uint256 received) {
        uint256 before = unb.balanceOf(address(this));
        unb.safeTransferFrom(from, address(this), amount);
        received = unb.balanceOf(address(this)) - before;
    }

    function _validate(Param param, uint256 value) internal pure {
        if (param <= Param.Arbiter) {
            if (value == 0 || value > type(uint160).max) revert ZeroAddress();
        } else if (param == Param.ChallengeWindow) {
            if (value < MIN_CHALLENGE_WINDOW || value > MAX_CHALLENGE_WINDOW) revert BadConfig();
        }
    }

    function _min(uint256 a, uint256 b) internal pure returns (uint256) {
        return a < b ? a : b;
    }
}
