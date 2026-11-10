// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";
import {MerkleProof} from "@openzeppelin/contracts/utils/cryptography/MerkleProof.sol";
import {LeanSettlement, IBurnable} from "./LeanSettlement.sol";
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
///           claimed, paid or charged, and the payer's line counts are untouched.
///         - **Void (R8.37).** Within `VOID_WINDOW` epochs of the report, anyone may void it with a passed counting line
///           on the entry of a voucher epoch no earlier than the report's, paid by an identity other than the entry's
///           contributor. A void is final: no prover's share, and clients stop demoting the entry (R5.23). Past the
///           window the same line lifts the report instead: clients stop demoting the entry and it may be reported
///           again, but the reporter stays its first prover and a confirmation stands. The window bounds only what a
///           pass costs the reporter, so a report no one can void any more never stands for good (CHAIN-14).
///         - **Confirm (R8.38).** A wallet confirms a report that is not void with its own failed counting line on the
///           entry of a voucher epoch no earlier than the report's. A repair bounty releases only once its poster has
///           confirmed (`Bounties.postRepair`); a later void does not undo a confirmation made before it.
///         - **What a report risks.** `FALSE_REPORT_SLASH_BPS` of the exit cooling when the report is filed leaves the
///           reporter's bond at once and is held here (`Settlement.holdBreakRisk`): burned if the report is voided,
///           returned to the reporter once the void window has passed (`returnRisk`, or the lift that ends it). Held
///           at filing, it can't be released first or make a void wait on it. It is never zero: the constructor refuses
///           a share of zero, and a report whose share rounds to nothing is refused.
///         - **A void costs its caller what it burns.** The chain can't tell a payer the contributor controls from any
///           other, so a passed line is cheap evidence for the contributor: a call to its own entry through a wallet
///           nobody can link to it costs the line's platform and burn shares. So the caller of a void burns, of its own
///           UNB, `VOID_MATCH_BPS` of what the void burns of the reporter's (100%): a void hurts the reporter no more than
///           it costs whoever sent it. Past the window a lift burns nothing and costs nothing.
///         - **Evidence is spent once.** A line changes standing at most once, report or void, keyed as Settlement keys
///           a claim (payer, key, voucher epoch, leaf). A void's passed line must have been claimed: a paid use, at no
///           less than the entry's fee when the report was filed, so a void costs its payer a call that pays.
/// @dev UNAUDITED. No owner, no admin. The one token it holds is UNB a report put at risk, by report. `Bounties` reads
///      it. Every value below is OPEN in spec §96.4; the constants are the proposed ones.
contract Breaks {
    using SafeERC20 for IERC20;

    /// @notice Epochs after a report within which a later pass voids it (`break.void_window`, OPEN; proposed 30, the
    ///         same as `claims.unbond`).
    uint64 public constant VOID_WINDOW = 30;
    /// @notice The least stake cooling from the route a reporter must have taken off it (`break.min_exit`, OPEN;
    ///         proposed one bounty unit, 1,000 UNB).
    uint256 public constant MIN_EXIT = 1_000e18;
    /// @notice The part of the exit cooling at filing that a report puts at risk, burned if it is voided, in basis
    ///         points (`break.false_report_slash`, OPEN; the conservative default, 1%).
    uint256 public constant FALSE_REPORT_SLASH_BPS = 100;
    /// @notice What a void's caller burns of its own UNB, in basis points of what the void burns of the reporter's
    ///         (OPEN, owner-tunable; the conservative default 100%: a void costs at least what the reporter had at risk).
    uint256 public constant VOID_MATCH_BPS = 10_000;
    uint256 private constant BPS = 10_000;
    address private constant BURN = 0x000000000000000000000000000000000000dEaD;

    struct Break {
        bytes32 entry;
        bytes32 route;
        address reporter; // the entry's first prover
        uint64 at; // the epoch it was filed
        uint256 exited; // the reporter's stake cooling from the route when it filed
        uint256 risk; // UNB of that exit held here while the report can be voided; zero once burned or returned
        uint256 fee; // the entry's fee when it was filed: the least a voiding line pays
        bool voided;
    }

    LeanSettlement public immutable settlement;

    mapping(uint256 => Break) private _breaks;
    uint256 public nextBreak = 1;
    /// @notice The report standing on each entry (not void), zero for none: what clients demote by (R5.23).
    mapping(bytes32 => uint256) public openOn;
    /// @notice Whether `wallet` confirmed report `id` with its own failed line while it was not void (R8.38).
    mapping(uint256 => mapping(address => bool)) public confirmedBy;
    /// @notice Evidence spent, keyed as Settlement keys a claim (`spentLine`): a line changes standing once, either way.
    mapping(bytes32 => bool) public evidenceUsed;

    /// @notice `reporter` left `route` with `exited` UNB cooling and proved `entry` broken, as report `id` (R8.36).
    event BreakReported(uint256 indexed id, bytes32 indexed entry, bytes32 indexed route, address reporter, uint256 exited);
    /// @notice What report `id` put at risk was burned on its void (`burned`) or returned to its reporter.
    event RiskSettled(uint256 indexed id, address indexed reporter, uint256 amount, bool burned);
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
    error NotPaid();
    error StillAtRisk();
    error BadParameter();

    /// @notice The caller of void `id` burned `amount` UNB of its own to burn what the report had at risk.
    event VoidMatched(uint256 indexed id, address indexed by, uint256 amount);

    /// @param settlement_ The Settlement whose vouchers and entries the lines are read against.
    constructor(LeanSettlement settlement_) {
        // A report that risks nothing could be filed against every entry for free, and a void that costs nothing could
        // burn every honest reporter's risk: neither share may be zero, nor may a report risk more than its exit.
        if (FALSE_REPORT_SLASH_BPS == 0 || FALSE_REPORT_SLASH_BPS > BPS || VOID_MATCH_BPS < BPS) revert BadParameter();
        settlement = settlement_;
    }

    // ─────────────────────────────────────────────────────────────── a line, shown (R4.34)

    /// @dev Checks that `line` is a line of voucher `v`, signed by a key `v.payer` had granted for `v.epoch`, unrevoked and
    ///      unexpired at it as a claim requires, fresh as a claim must be (Settlement's `CLAIM_WINDOW`), on a known entry, carrying a counting amount, and paid by an
    ///      identity other than the entry's contributor. Returns the entry's route. Nothing is claimed or paid.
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
        _spend(v, line);
        bytes32 entryId = line.entryId;
        if (openOn[entryId] != 0) revert OpenReport();
        RouteStakes stakes = settlement.stakes();
        if (stakes.checkedAtOf(route, msg.sender, entryId) == 0) revert NotChecked();
        (uint256 staked,,) = stakes.stakeOf(route, msg.sender);
        if (staked != 0) revert StillStaked();
        (,, uint256 cool, uint64 coolUntil) = stakes.checkOf(route, msg.sender);
        if (cool < MIN_EXIT || coolUntil <= settlement.epoch()) revert NoExit();
        uint256 risk = cool * FALSE_REPORT_SLASH_BPS / BPS;
        if (risk == 0) revert NoExit();
        id = nextBreak++;
        (,, uint256 fee,) = settlement.entry(entryId);
        _breaks[id] = Break(entryId, route, msg.sender, settlement.epoch(), cool, risk, fee, false);
        openOn[entryId] = id;
        emit BreakReported(id, entryId, route, msg.sender, cool);
        // Rounded down, so a report never risks more than its share; MIN_EXIT makes it at least 10 UNB.
        settlement.holdBreakRisk(msg.sender, route, risk);
    }

    // ─────────────────────────────────────────────────────────────── void (R8.37)

    /// @notice Voids report `id` with a passed counting line on its entry, paid by an identity other than the entry's
    ///         contributor, of a voucher epoch no earlier than the report's, within `VOID_WINDOW` epochs of it; past
    ///         them the same line lifts it (no longer standing, not void). Anyone may submit it. A void burns the
    ///         report's risk and as much again of the caller's own UNB (`VOID_MATCH_BPS`), taken from the caller, which
    ///         approves this contract first; a lift takes nothing.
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
        if (line.amount < b.fee) revert NotCounting();
        _shown(v, sig, line, proof);
        // A pass that voids was paid for: claimed in Settlement, so its payer paid the entry, the site, the platform and
        // the burn. A signed line that was never claimed costs nothing to make.
        if (!settlement.spentLine(_spend(v, line))) revert NotPaid();
        openOn[b.entry] = 0;
        if (settlement.epoch() > b.at + VOID_WINDOW) {
            emit BreakLifted(id, b.entry, v.payer);
            _settleRisk(id, b, false);
            return;
        }
        b.voided = true;
        emit BreakVoided(id, b.entry, v.payer);
        uint256 matched = b.risk * VOID_MATCH_BPS / BPS;
        _settleRisk(id, b, true);
        if (matched != 0) {
            IERC20 unb = settlement.unb();
            unb.safeTransferFrom(msg.sender, address(this), matched);
            emit VoidMatched(id, msg.sender, matched);
            _burn(unb, matched);
        }
    }

    /// @notice Returns what report `id` put at risk to its reporter once its void window has passed unvoided. Anyone may.
    function returnRisk(uint256 id) external {
        Break storage b = _breaks[id];
        if (b.reporter == address(0)) revert NoReport();
        if (b.voided) revert Voided();
        if (settlement.epoch() <= b.at + VOID_WINDOW) revert StillAtRisk();
        _settleRisk(id, b, false);
    }

    /// @dev Burns or returns what report `id` holds at risk, once: its record is cleared before the token moves.
    function _settleRisk(uint256 id, Break storage b, bool burn) private {
        uint256 x = b.risk;
        if (x == 0) return;
        b.risk = 0;
        IERC20 unb = settlement.unb();
        emit RiskSettled(id, b.reporter, x, burn);
        if (!burn) return unb.safeTransfer(b.reporter, x);
        _burn(unb, x);
    }

    function _burn(IERC20 unb, uint256 x) private {
        try IBurnable(address(unb)).burn(x) {}
        catch {
            unb.safeTransfer(BURN, x);
        }
    }

    /// @dev Spends `line` of voucher `v` as evidence, keyed as Settlement keys its claim; returns the key.
    function _spend(LeanSettlement.Voucher calldata v, LeanSettlement.Line calldata line) private returns (bytes32 key) {
        key = keccak256(abi.encode(v.payer, v.agent, v.epoch, settlement.lineLeaf(line)));
        if (evidenceUsed[key]) revert EvidenceUsed();
        evidenceUsed[key] = true;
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
