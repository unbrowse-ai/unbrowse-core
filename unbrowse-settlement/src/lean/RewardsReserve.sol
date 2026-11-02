// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import {LeanSettlement} from "./LeanSettlement.sol";
import {UnbVesting} from "./UnbVesting.sol";
import {Bounties} from "./Bounties.sol";

/// @title The rewards reserve: launch sponsorship of capabilities (proposed, spec §8)
/// @notice The unit is a capability, `keccak256(abi.encode(domainHash, task))`: a job on one site. Nobody judges
///         anything here. The one trigger is a passed paid call that Settlement has already verified and paid: a passed
///         receipt line whose leaf Settlement marked spent (`LeanSettlement.spentLine`), which only a claim under the
///         payer's agent's signed voucher does. Anyone may `record` such a call, once, within `REPORT_WINDOW` epochs of
///         its voucher's epoch.
///
///         On each recorded call on a site's capability, while the launch window is open, the reserve pays the builder
///         (the entry's contributor) `builderBps` and the payer `payerBps` of the call's price, in UNB valued at the
///         protocol's own rate: the one the last `burnBatch` swap realised (`LeanSettlement.lastBurnUsdc`, `lastBurnUnb`;
///         R8.28, an OPEN item: see `unbFor`). Caps: `capPerCapability` UNB per capability for good, `capPerDay` UNB an
///         epoch across the network, and what the reserve holds beyond what it
///         already owes. A call on which the domain's claimed escrow wallet (`Domains.walletOf`, R8.32) is the builder or the payer is not
///         sponsored. The USDC value paid is recorded against the domain in Settlement (`oweSponsorship`): the domain's
///         site escrow repays it first when released. Sponsorship vests `VEST_EPOCHS` epochs and a conviction made
///         while it vests claws it back (`UnbVesting`).
///
///         Every recorded call then goes to `bounties`, flagged sponsored when the reserve paid on it.
/// @dev UNAUDITED. Spec §80 / R8.26 to R8.36 (unbrowse-papers PR #43). Sponsorship is paid when a claimed call is
///      recorded here, not inside the claim (R8.27 says "when the line is claimed"): the proof is the same voucher and
///      pass mark, but Settlement has under a kilobyte left under EIP-170 and a hook inside the claim could be starved
///      of gas by whoever submits it. The reserve's two sources (the builders part first, then the rest, §80.1) are not
///      split here: it pays from one balance, funded by whoever transfers UNB to it (genesis is not built). Every rate and cap is a constructor parameter, fixed for the deployment's life; the values in the
///      deploy script and tests (20% builder, 10% payer, 50,000 UNB a capability, 137,000 UNB a day, 12 months) are
///      PROPOSED, not adopted spec. No owner, no admin: nothing can move the reserve's UNB except a sponsorship payment.
///      UNB left when the window closes stays here; no rule spends it yet (phase 2 is not built).
contract RewardsReserve is UnbVesting, ReentrancyGuard {
    uint256 private constant BPS = 10_000;
    /// @notice A call may be recorded through this many epochs after its voucher's epoch: Settlement's claim window
    ///         (1) plus one.
    uint64 public constant REPORT_WINDOW = 2;

    /// @notice The bounties every recorded call is passed on to, made by this contract's constructor.
    Bounties public immutable bounties;
    /// @notice The launch timestamp; sponsorship pays from it for `sponsorFor` seconds (proposed: 365 days).
    uint64 public immutable launchAt;
    uint64 public immutable sponsorFor;
    /// @notice The builder's and the payer's shares of a sponsored call's price, in basis points (proposed: 2,000 and
    ///         1,000).
    uint256 public immutable builderBps;
    uint256 public immutable payerBps;
    /// @notice The most UNB one capability is ever sponsored (proposed: 50,000 UNB).
    uint256 public immutable capPerCapability;
    /// @notice The most UNB sponsorship pays in one epoch across the network (proposed: 137,000 UNB; OPEN, §68.3).
    uint256 public immutable capPerDay;

    /// @notice Calls recorded, by Settlement's spent-line key.
    mapping(bytes32 => bool) public recorded;
    /// @notice The task an entry's contributor bound it to; zero means its route key (`LeanSettlement.entryRoute`).
    mapping(bytes32 => bytes32) public taskOf;
    /// @notice UNB sponsored per capability, and per epoch (R8.15: "in one epoch").
    mapping(bytes32 => uint256) public sponsoredUnb;
    mapping(uint256 => uint256) public sponsoredOnDay;

    event TaskBound(bytes32 indexed entryId, bytes32 indexed task, bytes32 indexed capId);
    /// @notice A recorded passed paid call on `capId`, and what sponsorship paid on it (zero: none).
    event CallRecorded(
        bytes32 indexed capId,
        bytes32 indexed key,
        address indexed builder,
        address payer,
        uint256 amount,
        uint256 builderUnb,
        uint256 payerUnb,
        uint256 usdcValue
    );

    error NotPassed();
    error NotSettled();
    error AlreadyRecorded();
    error TooLate();
    error NotACapability();
    error NotContributor();
    error AlreadyBound();
    error BadParam();

    /// @param settlement_ The Settlement to be deployed next by the same key, naming this contract (`rewards`).
    /// @param bountyMultipleBps Bounties: the others' weighted volume that releases a commitment in full, as a multiple
    ///        of it (proposed 25,000: 2.5×).
    /// @param sponsoredWeightBps Bounties: the weight a sponsored call's volume counts at (proposed 2,500: 1/4).
    /// @param minCommit Bounties: the least USDC one commitment may be.
    /// @param maxDuration Bounties: the latest a deadline may be, in seconds from its commit.
    constructor(
        LeanSettlement settlement_,
        uint64 launchAt_,
        uint64 sponsorFor_,
        uint256 builderBps_,
        uint256 payerBps_,
        uint256 capPerCapability_,
        uint256 capPerDay_,
        uint256 bountyMultipleBps,
        uint256 sponsoredWeightBps,
        uint256 minCommit,
        uint64 maxDuration
    ) UnbVesting(settlement_) {
        if (builderBps_ + payerBps_ > BPS) revert BadParam();
        launchAt = launchAt_;
        sponsorFor = sponsorFor_;
        builderBps = builderBps_;
        payerBps = payerBps_;
        capPerCapability = capPerCapability_;
        capPerDay = capPerDay_;
        bounties = new Bounties(settlement_, address(this), bountyMultipleBps, sponsoredWeightBps, minCommit, maxDuration);
    }

    // ─────────────────────────────────────────────────────────────── capabilities

    /// @notice The capability id of a domain hash and a task.
    function capabilityId(bytes32 domainHash, bytes32 task) public pure returns (bytes32) {
        return keccak256(abi.encode(domainHash, task));
    }

    /// @notice Binds the caller's entry to a task, once: its calls count for `keccak256(abi.encode(domain, task))`.
    ///         Unbound, an entry's task is its route key, so a route is a capability of its own. A binding is the
    ///         contributor's claim, checked by nobody: the bounds below hold whatever it says, since every count needs
    ///         a passed paid call.
    function bindTask(bytes32 entryId, bytes32 task) external {
        (address contributor, bytes32 domainHash,,) = settlement.entry(entryId);
        if (contributor != msg.sender) revert NotContributor();
        if (domainHash == 0 || task == 0) revert NotACapability();
        if (taskOf[entryId] != 0) revert AlreadyBound();
        taskOf[entryId] = task;
        emit TaskBound(entryId, task, capabilityId(domainHash, task));
    }

    /// @notice The capability an entry's calls count for; zero for a skill, which names no site.
    function capabilityOf(bytes32 entryId) public view returns (bytes32) {
        (, bytes32 domainHash,,) = settlement.entry(entryId);
        if (domainHash == 0) return 0;
        bytes32 task = taskOf[entryId];
        if (task == 0) task = settlement.entryRoute(entryId);
        return capabilityId(domainHash, task);
    }

    // ─────────────────────────────────────────────────────────────── the trigger

    /// @notice Records a passed paid call: the receipt line `line` of `payer`'s agent `agent`'s voucher for `epoch_`,
    ///         which Settlement has claimed. Anyone may, once per line, through `REPORT_WINDOW` epochs after `epoch_`.
    ///         Pays sponsorship when due, then passes the call to the bounties.
    function record(address payer, address agent, uint64 epoch_, LeanSettlement.Line calldata line)
        external
        nonReentrant
        returns (bytes32 capId)
    {
        if (!line.passed) revert NotPassed();
        bytes32 key = keccak256(abi.encode(payer, agent, epoch_, settlement.lineLeaf(line)));
        if (!settlement.spentLine(key)) revert NotSettled();
        if (recorded[key]) revert AlreadyRecorded();
        if (settlement.epoch() > epoch_ + REPORT_WINDOW) revert TooLate();
        recorded[key] = true;

        (address builder, bytes32 domainHash,,) = settlement.entry(line.entryId);
        if (domainHash == 0) revert NotACapability();
        capId = capabilityOf(line.entryId);

        (uint256 toBuilder, uint256 toPayer, uint256 usdcValue) =
            _sponsor(capId, domainHash, builder, payer, line.amount, epoch_);
        emit CallRecorded(capId, key, builder, payer, line.amount, toBuilder, toPayer, usdcValue);
        bounties.onCall(capId, payer, builder, line.amount, epoch_, usdcValue != 0);
    }

    // ─────────────────────────────────────────────────────────────── sponsorship

    /// @notice Whether sponsorship pays now: from `launchAt` for `sponsorFor` seconds.
    function sponsoring() public view returns (bool) {
        return block.timestamp >= launchAt && block.timestamp < uint256(launchAt) + sponsorFor;
    }

    /// @notice The reserve's UNB not already owed to vesting recipients.
    function available() public view returns (uint256) {
        uint256 bal = _unb().balanceOf(address(this));
        return bal > owedUnb ? bal - owedUnb : 0;
    }

    /// @notice The UNB `usdcIn` is worth to sponsorship: at the rate the last `burnBatch` swap realised
    ///         (`LeanSettlement.lastBurnUsdc`, `lastBurnUnb`), the protocol's own swap. Zero before the first batch.
    /// @dev OPEN ITEM (spec R8.28, `bounty.sponsor_rate`, §80.2 item 1): R0.6 and R10.17 allow no rule to convert
    ///      between USDC and UNB or to read a price feed, so this rate source needs the owner and a constitution change
    ///      before it ships. It reads no feed and no live pool quote, and nobody can set it: the last batch's own
    ///      realised rate is the only input. Pool manipulation around the batch is not proved.
    function unbFor(uint256 usdcIn) public view returns (uint256) {
        uint256 bu = settlement.lastBurnUsdc();
        uint256 bn = settlement.lastBurnUnb();
        if (bu == 0 || bn == 0) return 0;
        return usdcIn * bn / bu;
    }

    function _sponsor(bytes32 capId, bytes32 domainHash, address builder, address payer, uint256 amount, uint64 epoch_)
        private
        returns (uint256 toBuilder, uint256 toPayer, uint256 usdcValue)
    {
        if (!sponsoring() || uint256(epoch_ + 1) * settlement.epochLength() <= launchAt) return (0, 0, 0);
        // The site's owner is its claimed escrow wallet (R8.32); before a claim, the escrow deduction does the work.
        address owner = settlement.domains().walletOf(domainHash);
        if (owner != address(0) && (owner == builder || owner == payer)) return (0, 0, 0);
        uint256 usdcB = amount * builderBps / BPS;
        uint256 usdcP = amount * payerBps / BPS;
        uint256 total = usdcB + usdcP;
        uint256 full = unbFor(total);
        if (full == 0) return (0, 0, 0);
        uint256 room = available();
        uint256 day = settlement.epoch();
        uint256 left = capPerCapability - sponsoredUnb[capId];
        if (left < room) room = left;
        left = capPerDay - sponsoredOnDay[day];
        if (left < room) room = left;
        uint256 pay = full < room ? full : room;
        if (pay == 0) return (0, 0, 0);
        toBuilder = pay * usdcB / total;
        toPayer = pay - toBuilder;
        usdcValue = total * pay / full;
        if (usdcValue == 0) return (0, 0, 0);
        sponsoredUnb[capId] += pay;
        sponsoredOnDay[day] += pay;
        _vest(builder, toBuilder);
        _vest(payer, toPayer);
        settlement.oweSponsorship(domainHash, usdcValue);
    }
}
