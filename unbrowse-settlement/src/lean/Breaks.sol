// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";
import {MerkleProof} from "@openzeppelin/contracts/utils/cryptography/MerkleProof.sol";
import {LeanSettlement} from "./LeanSettlement.sol";
import {RouteStakes} from "./RouteStakes.sol";

/// @title Breaks: the staker who leaves a broken route proves the break (spec §96, PROPOSED)
/// @notice A verifier that sees an entry fail leaves the route anyway: its stake cools for `claims.unbond` (R6.24). Here
///         that exit carries its evidence, so what the leaver knew reaches the chain and the clients.
///
///         - **Report (R8.36).** A wallet that checked the route through the entry, has none of its stake on the route
///           and at least `MIN_EXIT` cooling from it, files `reportBreak` with a failed line of its own voucher on that
///           entry, carrying a counting amount (at least the entry's fee and one unit, R4.33), the entry being another
///           identity's. One open report per entry. The reporter is the entry's first prover while the report stands.
///         - **A free failure is shown, never claimed (R4.34).** The line is checked here against the voucher's
///           signature and its receipts root, through Settlement's public `voucherDigest` and `lineLeaf`. Nothing is
///           claimed, spent, paid or charged, and the payer's line counts are untouched.
///         - **Void (R8.37).** Within `VOID_WINDOW` epochs of the report, anyone may void it with a passed counting line
///           on the entry of a voucher epoch no earlier than the report's, paid by an identity other than the entry's
///           contributor. A void is final: no prover's share, and clients stop demoting the entry (R5.23). Past the
///           window the same line lifts the report instead: clients stop demoting the entry and it may be reported
///           again, but the reporter stays its first prover and a confirmation stands. The window bounds only what a
///           pass costs the reporter, so a report no one can void any more never stands for good (CHAIN-14).
///         - **Confirm (R8.38).** A wallet confirms a report that is not void with its own failed counting line on the
///           entry of a voucher epoch no earlier than the report's. A repair bounty releases only once its poster has
///           confirmed (`Bounties.postRepair`); a later void does not undo a confirmation made before it.
/// @dev UNAUDITED. No owner, no admin, no funds: this contract holds no token and moves none. `Bounties` reads it.
///      Every value below is OPEN in spec §96.4; the constants are the proposed ones.
contract Breaks {
    /// @notice Epochs after a report within which a later pass voids it (`break.void_window`, OPEN; proposed 30, the
    ///         same as `claims.unbond`).
    uint64 public constant VOID_WINDOW = 30;
    /// @notice The least stake cooling from the route a reporter must have taken off it (`break.min_exit`, OPEN;
    ///         proposed one bounty unit, 1,000 UNB).
    uint256 public constant MIN_EXIT = 1_000e18;
    /// @notice Fraction of cooling exit stake at risk when a break report is voided; conservative owner decision (1%).
    uint256 public constant FALSE_REPORT_SLASH_BPS = 100;
    uint256 private constant BPS = 10_000;

    struct Break {
        bytes32 entry;
        bytes32 route;
        address reporter; // the entry's first prover
        uint64 at; // the epoch it was filed
        uint256 exited; // the reporter's stake cooling from the route when it filed
        uint256 risk; // bounded part of that cooling stake forfeited if this report is voided
        bool voided;
    }

    LeanSettlement public immutable settlement;

    mapping(uint256 => Break) private _breaks;
    uint256 public nextBreak = 1;
    /// @notice The report standing on each entry (not void), zero for none: what clients demote by (R5.23).
    mapping(bytes32 => uint256) public openOn;
    /// @notice Whether `wallet` confirmed report `id` with its own failed line while it was not void (R8.38).
    mapping(uint256 => mapping(address => bool)) public confirmedBy;
    /// @notice A signed voucher line is consumable evidence: it may change standing only once, in either direction.
    mapping(bytes32 => bool) public evidenceUsed;

    /// @notice `reporter` left `route` with `exited` UNB cooling and proved `entry` broken, as report `id` (R8.36).
    event BreakReported(uint256 indexed id, bytes32 indexed entry, bytes32 indexed route, address reporter, uint256 exited);
    /// @notice Report `id` was voided by a passed line paid by `payer` (R8.37).
    event BreakVoided(uint256 indexed id, bytes32 indexed entry, address payer);
    /// @notice Report `id` was lifted, past its void window, by a passed line paid by `payer`: it no longer stands, and
    ///         is not void.
    event BreakLifted(uint256 indexed id, bytes32 indexed entry, address payer);
    /// @notice `wallet` saw `entry` fail too, confirming report `id` (R8.38).
    event BreakConfirmed(uint256 indexed id, bytes32 indexed entry, address indexed wallet);

    error NotPayer();
    error NotFailed();
    error NotPassed();
    error BadSignature();
    error NotAuthorized();
    error OutsideWindow();
    error BadProof();
    error UnknownEntry();
    error NotCounting();
    error OwnEntry();
    error OpenReport();
    error StillStaked();
    error NoExit();
    error NotChecked();
    error NoReport();
    error Voided();
    error WrongEntry();
    error NotStanding();
    error EvidenceUsed();

    /// @param settlement_ The Settlement whose vouchers and entries the lines are read against.
    constructor(LeanSettlement settlement_) {
        settlement = settlement_;
    }

    // ─────────────────────────────────────────────────────────────── a line, shown (R4.34)

    /// @dev Checks that `line` is a line of voucher `v`, signed by a key `v.payer` had granted for `v.epoch`, unrevoked and
    ///      unexpired at it as a claim requires, fresh as a claim must be (Settlement's `CLAIM_WINDOW`), on a known entry, carrying a counting amount, and paid by an
    ///      identity other than the entry's contributor. Returns the entry's route. Nothing is claimed or spent.
    function _shown(
        LeanSettlement.Voucher calldata v,
        bytes calldata sig,
        LeanSettlement.Line calldata line,
        bytes32[] calldata proof
    ) private view returns (bytes32 route) {
        (address signer, ECDSA.RecoverError err,) = ECDSA.tryRecover(settlement.voucherDigest(v), sig);
        if (err != ECDSA.RecoverError.NoError || signer != v.agent) revert BadSignature();
        (uint256 cap, uint64 expiry) = settlement.termsFor(v.payer, v.agent, v.epoch);
        uint64 revoked = settlement.revokedAt(v.payer, v.agent);
        if (cap == 0 || (revoked != 0 && v.epoch >= revoked)) revert NotAuthorized();
        if (expiry != 0 && expiry <= uint256(v.epoch) * settlement.epochBlocks()) revert NotAuthorized();
        uint64 now_ = settlement.epoch();
        if (now_ < v.epoch || now_ > v.epoch + settlement.CLAIM_WINDOW()) revert OutsideWindow();
        if (!MerkleProof.verifyCalldata(proof, v.receiptsRoot, settlement.lineLeaf(line))) revert BadProof();
        (address contributor,, uint256 fee,) = settlement.entry(line.entryId);
        if (contributor == address(0)) revert UnknownEntry();
        if (line.amount == 0 || line.amount < fee) revert NotCounting();
        if (contributor == v.payer) revert OwnEntry();
        route = settlement.entryRoute(line.entryId);
    }

    // ─────────────────────────────────────────────────────────────── report (R8.36)

    /// @notice Files the caller's exit from the entry's route as a break report, with its failed line on the entry.
    function reportBreak(
        LeanSettlement.Voucher calldata v,
        bytes calldata sig,
        LeanSettlement.Line calldata line,
        bytes32[] calldata proof
    ) external returns (uint256 id) {
        if (v.payer != msg.sender) revert NotPayer();
        if (line.passed) revert NotFailed();
        bytes32 route = _shown(v, sig, line, proof);
        bytes32 evidence = keccak256(abi.encode(v.payer, v.agent, v.epoch, settlement.lineLeaf(line)));
        if (evidenceUsed[evidence]) revert EvidenceUsed();
        evidenceUsed[evidence] = true;
        bytes32 entryId = line.entryId;
        if (openOn[entryId] != 0) revert OpenReport();
        RouteStakes stakes = settlement.stakes();
        if (stakes.checkedAtOf(route, msg.sender, entryId) == 0) revert NotChecked();
        (uint256 staked,,) = stakes.stakeOf(route, msg.sender);
        if (staked != 0) revert StillStaked();
        (,, uint256 cool, uint64 coolUntil) = stakes.checkOf(route, msg.sender);
        if (cool < MIN_EXIT || coolUntil <= settlement.epoch()) revert NoExit();
        id = nextBreak++;
        uint256 risk = cool * FALSE_REPORT_SLASH_BPS / BPS;
        _breaks[id] = Break(entryId, route, msg.sender, settlement.epoch(), cool, risk, false);
        openOn[entryId] = id;
        emit BreakReported(id, entryId, route, msg.sender, cool);
    }

    // ─────────────────────────────────────────────────────────────── void (R8.37)

    /// @notice Voids report `id` with a passed counting line on its entry, paid by an identity other than the entry's
    ///         contributor, of a voucher epoch no earlier than the report's, within `VOID_WINDOW` epochs of it; past
    ///         them the same line lifts it (no longer standing, not void). Anyone may submit it.
    function voidBreak(
        uint256 id,
        LeanSettlement.Voucher calldata v,
        bytes calldata sig,
        LeanSettlement.Line calldata line,
        bytes32[] calldata proof
    ) external {
        Break storage b = _open(id);
        // A report already lifted no longer stands, and its entry may carry a newer one.
        if (openOn[b.entry] != id) revert NotStanding();
        if (!line.passed) revert NotPassed();
        if (line.entryId != b.entry) revert WrongEntry();
        if (v.epoch < b.at) revert OutsideWindow();
        _shown(v, sig, line, proof);
        bytes32 evidence = keccak256(abi.encode(v.payer, v.agent, v.epoch, settlement.lineLeaf(line)));
        if (evidenceUsed[evidence]) revert EvidenceUsed();
        evidenceUsed[evidence] = true;
        openOn[b.entry] = 0;
        if (settlement.epoch() > b.at + VOID_WINDOW) {
            emit BreakLifted(id, b.entry, v.payer);
            return;
        }
        b.voided = true;
        // State is closed before the cross-contract call; any failure rolls the whole void back.
        if (b.risk != 0) settlement.slashFalseBreak(b.reporter, b.route, b.risk);
        emit BreakVoided(id, b.entry, v.payer);
    }

    // ─────────────────────────────────────────────────────────────── confirm (R8.38)

    /// @notice The caller confirms report `id` with its own failed counting line on the report's entry, of a voucher
    ///         epoch no earlier than the report's.
    function confirm(
        uint256 id,
        LeanSettlement.Voucher calldata v,
        bytes calldata sig,
        LeanSettlement.Line calldata line,
        bytes32[] calldata proof
    ) external {
        Break storage b = _open(id);
        if (v.payer != msg.sender) revert NotPayer();
        if (line.passed) revert NotFailed();
        if (line.entryId != b.entry) revert WrongEntry();
        if (v.epoch < b.at) revert OutsideWindow();
        _shown(v, sig, line, proof);
        confirmedBy[id][msg.sender] = true;
        emit BreakConfirmed(id, b.entry, msg.sender);
    }

    function _open(uint256 id) private view returns (Break storage b) {
        b = _breaks[id];
        if (b.reporter == address(0)) revert NoReport();
        if (b.voided) revert Voided();
    }

    // ─────────────────────────────────────────────────────────────── reading

    /// @notice Whether report `id` stands: the one open on its entry, neither void nor lifted.
    function standing(uint256 id) external view returns (bool) {
        return id != 0 && openOn[_breaks[id].entry] == id;
    }

    function breakOf(uint256 id) external view returns (Break memory) {
        return _breaks[id];
    }
}
