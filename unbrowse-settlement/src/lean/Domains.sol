// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {ReentrancyGuard} from "@openzeppelin/contracts/utils/ReentrancyGuard.sol";
import {LeanSettlement, IBurnable} from "./LeanSettlement.sol";
import {RouteStakes} from "./RouteStakes.sol";
import {FixedDNSSEC} from "./dnssec/FixedDNSSEC.sol";

/// @title Domain proofs: who a domain's escrow and site powers belong to (R4.14, R4.15, R4.17)
/// @notice A domain is proven one of two ways, and this contract keeps the result for Settlement, which holds the
///         escrow and pays the site share wherever `payee` says.
///
///         **DNSSEC (R4.14).** `claimEscrow` checks a DNSSEC chain ending in a TXT record at `_unbrowse.<domain>` that
///         names the wallet, with ENS's verifier this contract makes in its constructor (`FixedDNSSEC`). A DNSSEC proof
///         always wins: it replaces an HTTP binding naming any wallet, during its challenge window or after it.
///
///         **HTTP witnesses (R4.15, spec §81, §85 item 6).** A chain can't fetch a URL and an HTTP answer carries no
///         signature a contract could check, so staked nodes fetch it and say what they saw, and everything else happens
///         here:
///           0. `enlist(pledge, routes)`: a wallet whose own stake counts (R6.27) on `routes` pledges at most that much
///              of it. The pledge is its weight in every draw and the base of its answer deposit; a wallet's place on the
///              list is a run of tickets, one per rise of its largest pledge, so the list only grows and a draw reads it
///              as it stood at the request.
///           1. `requestDomain(domain, wallet)`, by anyone, with a deposit in USDC (`deposit`): anyone may ask, holding
///              no stake. The request names a seed block a few blocks ahead, so nobody sending it can know the seed.
///           2. `draw`, by anyone once that block is mined: `WITNESSES` wallets are drawn by the seed block's hash, each
///              with a chance in proportion to its pledge at the request, none the requester, the wallet claimed, or a
///              wallet of either's controller. One controller takes at most one seat (`LeanSettlement.controllerOf`: a
///              wallet and every agent key that signed for it). Wallets the chain can't link are separate parties, so
///              splitting a pledge across unlinked wallets keeps its weight and can win more seats, in proportion to it:
///              an open economy-design item (external security review round 3, 2026-11-04; Argus M20). Drawing seats
///              with replacement would close it, but a wallet could then hold several seats, so five seats need not be
///              five fetches: an owner decision, and the node's witness duty and tests assume distinct seats.
///              The seed is one block's hash, so the proposer of that block can try block contents until the draw
///              suits it; mixing several consecutive hashes would move that choice to the last block's proposer, not
///              remove it. An accepted limit of a block-hash seed: only a block proposer can do it, and it still needs
///              witnesses of its own with weight on the list to gain from it. Eligibility is read at the draw, and a
///              wallet can only take itself out after it sees the seed, which never raises its party's seats
///              (`testFuzz_http_droppingOutAfterTheSeedNeverGainsASeat`). The list draws read can be rebuilt by anyone
///              from the wallets that can still be drawn (`rebuild`), so dead weight leaves the draws.
///           3. Each drawn witness fetches `https://<domain>/.well-known/unbrowse-escrow`, commits to the wallet it
///              found there (or none) within one epoch (`commit`), its stake still counting, posting an answer deposit
///              of `STAKE_BPS` of its pledge in UNB from its own UNB, which this contract holds, and reveals it in the
///              epoch after (`reveal`). Committing first means no witness can copy another's answer. Witnessing never
///              touches a bond: stake only makes a wallet eligible and weighs its draw, and only the answer deposit is
///              ever at risk. Every witness that reveals is paid `witnessFee` USDC from the round's deposit.
///           4. `settle`: when `MAJORITY` reveals name the wallet, the domain is bound to it, its challenge window of
///              `escrowWait` epochs opens, and the deposit comes back less the fees. Otherwise the request fails and the
///              rest of the deposit burns (Settlement's burn buffer, R4.6). Answer deposits come back at the settle,
///              except those of the witnesses who named a bound wallet, which stay until the binding seasons. When
///              `MAJORITY` reveals are on one side (naming the round's wallet, or not: another wallet or no file
///              found), each reveal on the other side loses `minorityLossBps` of its answer deposit, burned, in a first
///              round or a re-check (spec §87); so does each reveal of another value when `MAJORITY` reveal one, and
///              every witness that committed and didn't reveal, however the round settles. A round that fails without
///              `MAJORITY` reveals against its wallet (its witnesses kept quiet) returns the requester's deposit less
///              the fees; one drawn that never committed is taken off the list.
///           5. Until the binding seasons, anyone may deposit `RECHECK` times the largest answer deposit the first
///              witnesses still hold, in UNB, for a `recheck` by fresh witnesses. If `MAJORITY` of them don't name the
///              bound wallet, the binding is overturned: the first witnesses who named it lose their answer deposits, a
///              quarter to the challenger, the rest burned. If `MAJORITY` name it, the challenger's deposit goes to
///              them; if neither, its witnesses kept quiet and the challenger has its deposit back. Shares already
///              paid to the wallet before an overturn stay paid; later ones follow the new result.
///           6. An HTTP-proven owner is paid the shares earned after its binding, once the window has passed, and may
///              set a fee floor and delist (R4.17). The escrow from before the binding (`backlog`) waits for a DNSSEC
///              proof. An execute price and declared hosts (R2.27 (b)) need a binding that has stood `SEASONING` epochs
///              with no re-check open, or DNSSEC.
///           7. Both proofs release escrow through the one `releaseEscrow`.
///
/// @dev   Deployed just before Settlement, naming the address Settlement will have; Settlement's constructor checks it.
///        Settlement is immutable and has no admin, and neither has this: every rule is fixed at deployment (R10.3).
///        It is a contract of its own because Settlement had no room left under EIP-170.
contract Domains is ReentrancyGuard {
    using SafeERC20 for IERC20;

    // ─────────────────────────────────────────────────────────────── parameters (Annex A, `domain.*`)

    /// @notice Witnesses drawn for a request or a re-check (`domain.witnesses`).
    uint256 public constant WITNESSES = 5;
    /// @notice Reveals naming one wallet that bind it, or, in a re-check, that don't name it and overturn
    ///         (`domain.majority`).
    uint256 public constant MAJORITY = 3;
    /// @notice Epochs an HTTP binding must stand, with no re-check open, before its owner may set an execute price or
    ///         declare hosts (`domain.seasoning`).
    uint64 public constant SEASONING = 90;
    /// @notice A witness's answer deposit, in basis points of its own counted stake at the request, which it pledged
    ///         (`domain.stake`, 10%, R4.15 item 3). It is held here, never taken from the bond.
    uint256 public constant STAKE_BPS = 1_000;
    /// @notice A re-check's deposit, in UNB, as a multiple of the largest answer deposit the first witnesses still hold
    ///         (`domain.recheck`, R4.15 item 5): a challenger risks what it can win.
    uint256 public constant RECHECK = 1;
    /// @notice The challenger's share of the stake an overturned binding's witnesses lose (`fraud.reporter_share`).
    uint256 public constant REPORTER_BPS = 2_500;
    /// @notice Blocks between a request and the block whose hash seeds its draw (`domain.seed_delay`).
    uint64 public constant SEED_DELAY = 8;
    /// @notice Draws of the witness list one call of `draw` makes at most (`domain.max_probes`), which bounds its gas.
    uint256 public constant MAX_PROBES = 64;
    /// @notice Draws of the list a round makes at most, over as many calls of `draw` as it takes, before it gives up
    ///         with its deposit returned. Wallets that left, lowered their pledge or can't post an answer deposit keep
    ///         their tickets, so their weight is probed and passed over; a round goes on drawing past them, rather than
    ///         end after one call's probes (external security review round 3, 2026-11-04: with most of the list's weight
    ///         dead, one call's probes found fewer than five witnesses most of the time, and any large pledger could
    ///         make that so by setting its allowance to zero).
    uint256 public constant MAX_DRAW_PROBES = 1_024;
    /// @notice Hosts a site policy may list (`routes.site_hosts_max`, R4.17).
    uint256 public constant HOSTS_MAX = 64;
    uint256 private constant BPS = 10_000;
    /// @dev EIP-2935's history of block hashes, on chains that have it (Arc does): it keeps 8,191 blocks where
    ///      `blockhash` keeps 256, so a draw can be made for about an hour on Arc rather than two minutes.
    address private constant HISTORY = 0x0000F90827F1C53a10cb7A02335B175320002935;
    uint256 private constant HISTORY_BLOCKS = 8191;
    address private constant BURN = 0x000000000000000000000000000000000000dEaD;

    // ─────────────────────────────────────────────────────────────── types

    /// @notice A domain's wallet. `since` is the epoch it was proven or bound; `inception` the DNSSEC signature's,
    ///         or for an HTTP binding the time it was bound, so only a proof signed after it may name another wallet; `round` the request round that bound it; `backlog` the escrow it held then,
    ///         which an HTTP-proven owner is never paid.
    struct Site {
        address wallet;
        uint64 since;
        uint32 inception;
        bool http;
        uint64 round;
        uint256 backlog;
    }

    /// @notice R4.17's site policy: a floor on the detail fee for the domain's routes, an execute price, a delisting,
    ///         and the hosts its routes call. Stored for clients, which honour it.
    struct Policy {
        uint256 floor;
        uint256 executePrice;
        bool delisted;
        string[] hosts;
    }

    enum State {
        None,
        Waiting, // for its seed block, then a draw
        Drawn, // witnesses commit, then reveal
        Done
    }

    enum Outcome {
        Bound, // the request's majority named its wallet, and it is bound
        Failed, // no majority named it
        NoWitnesses, // too few eligible witnesses: the deposit comes back whole
        Expired, // nobody drew before the seed block's hash was gone: the deposit burns
        Stands, // the re-check didn't overturn the binding
        Overturned, // the re-check's majority didn't name the bound wallet
        Superseded // the request's majority named its wallet, but DNSSEC proved the domain first
    }

    /// @notice A wallet on the witness list. `pledge` is the own counted stake it put up (R4.15 item 2), at most what
    ///         counted when it enlisted; `capacity` its largest pledge so far, which its tickets cover; `changed` the
    ///         block it last enlisted in, so a request made before it never draws it; `until` the epoch the first of the
    ///         stakes it enlisted with lapses at (R6.27), from which it is no longer drawn until it enlists again with
    ///         stake it has checked since; `on` whether it is enlisted now.
    struct Witness {
        uint128 pledge;
        uint128 capacity;
        uint64 changed;
        uint64 until;
        bool on;
        uint64 list;
    }

    /// @notice A run of the list's weight held by one wallet: from the previous ticket's `end` to its own. `before` is
    ///         the part of the wallet's capacity its earlier tickets cover, so a point in this ticket is the wallet's
    ///         stake from `before` up, and it is drawn there only while its pledge reaches past that point.
    struct Ticket {
        address wallet;
        uint128 before;
        uint128 end;
    }

    /// @notice A request (`recheck` false) or a re-check of a binding. `link` is a request's open re-check, or the
    ///         request a re-check checks. Bit i of the masks is `witnesses[i]`. `tickets` and `weight` are the list as
    ///         it stood at the request; `pledges` the drawn witnesses' pledges, whose `STAKE_BPS` each answer deposit
    ///         is. `commits[i]` holds witness i's commitment until it reveals, then the wallet it revealed. `deposit` is in USDC: a request's deposit, or the fees a re-check's challenger put up for its
    ///         witnesses; `unbIn` a re-check's deposit in UNB.
    struct Round {
        bytes32 domain;
        address wallet;
        uint64 seedBlock;
        uint32 from;
        uint32 tickets;
        uint128 base;
        uint128 weight;
        bytes32 seed;
        address by;
        uint64 commitEnd;
        State state;
        bool recheck;
        uint8 committed;
        uint8 revealed;
        uint64 revealEnd;
        uint64 link;
        uint8 named;
        uint8 held;
        // While it is drawn: the probes made so far, and the witnesses found by them, in `witnesses` and `pledges`.
        uint16 probed;
        uint8 found;
        uint256 deposit;
        uint256 unbIn;
        address[WITNESSES] witnesses;
        uint128[WITNESSES] pledges;
        bytes32[WITNESSES] commits;
        string name;
    }

    // ─────────────────────────────────────────────────────────────── state

    LeanSettlement public immutable settlement;
    /// @notice The DNSSEC verifier, ENS's oracle with its algorithms fixed and no owner (`FixedDNSSEC`), made here.
    address public immutable dnssec;
    /// @notice A proven domain's wait before its escrow is released (R4.14, `escrow.wait`), and an HTTP binding's
    ///         challenge window: its shares are held until it ends.
    uint64 public immutable escrowWait;
    uint64 public immutable epochBlocks;
    /// @notice A request's deposit, in USDC (`domain.deposit`, R4.15 item 1): anyone may request and may hold no stake,
    ///         so it is the cost that keeps requests from being free to spam. OPEN (owner): fixed at deployment to the
    ///         value the owner sets.
    uint256 public immutable deposit;
    /// @notice What each witness that reveals an answer is paid, in USDC, from its round's deposit
    ///         (`domain.witness_fee`, R4.15 item 3). OPEN (owner): fixed at deployment to the value the owner sets.
    uint256 public immutable witnessFee;
    /// @notice The share of its answer deposit, in basis points, a witness loses, burned, when its reveal names a
    ///         wallet other than the settled answer `MAJORITY` reveals agree on (`domain.minority_loss`, R4.15 item 4,
    ///         spec §87). OPEN (owner): fixed at deployment to the value the owner sets.
    uint256 public immutable minorityLossBps;

    mapping(bytes32 => Site) private _sites;
    mapping(bytes32 => Policy) private _policies;
    mapping(uint256 => Round) private _rounds;
    /// @notice Rounds made so far; round ids start at 1.
    uint64 public rounds;
    /// @notice A domain's open request, zero for none: one at a time.
    mapping(bytes32 => uint64) public openOf;

    /// @notice The witness list's tickets, in the order they were made. A ticket is never moved or removed: a wallet
    ///         that lowers its pledge or leaves keeps its tickets, so a draw reads the list as it stood at its request,
    ///         nobody can move another wallet in it, and a wallet that comes back, or pledges again up to its largest
    ///         pledge, takes the same tickets again rather than filling the list with dead ones.
    Ticket[] public tickets;
    /// @notice Every ticket's weight, summed (the last ticket's `end`): the lists one after another.
    uint256 public weight;
    /// @notice The first ticket of the list draws read: a request draws from tickets `from` on. `rebuild` starts a new
    ///         list after the last ticket, with only the wallets that can still be drawn, and moves `from` to it when it
    ///         is whole, so weight that can never be drawn leaves the draws (Argus M24). Old lists stay as they were,
    ///         for the rounds asked under them.
    uint256 public from;
    /// @notice The first ticket of the list `rebuild` is making, zero for none, and the next ticket of the old list it
    ///         copies.
    uint256 public building;
    uint256 public cursor;
    mapping(address => Witness) private _witnesses;
    /// @notice The answer deposits this contract holds for a witness, in UNB: its answers still at stake.
    mapping(address => uint256) public locked;

    // ─────────────────────────────────────────────────────────────── events

    event DomainProven(bytes32 indexed domainHash, string domain, address indexed wallet, uint64 releaseAt);
    event EscrowClaimed(bytes32 indexed domainHash, address indexed owner, uint256 amount);
    /// @notice `witness` is on the list with `pledge` of its own counted stake; its tickets cover `capacity`.
    event Enlisted(address indexed witness, uint256 pledge, uint256 capacity);
    event Unenlisted(address indexed witness);
    /// @notice The list draws read now starts at ticket `from`, with `weight` of it.
    event Rebuilt(uint256 from, uint256 weight);
    /// @notice A request (or, with `recheck`, a re-check) was made; its witnesses are drawn from `seedBlock`'s hash.
    event Requested(
        uint256 indexed id, bytes32 indexed domainHash, string domain, address indexed wallet, address by, uint64 seedBlock, bool recheck
    );
    event Drawn(uint256 indexed id, address[WITNESSES] witnesses, uint64 commitEnd, uint64 revealEnd);
    event Committed(uint256 indexed id, address indexed witness);
    event Revealed(uint256 indexed id, address indexed witness, address found);
    event Settled(uint256 indexed id, bytes32 indexed domainHash, Outcome outcome);
    /// @notice An HTTP binding of `wallet` to the domain, which shares are paid to from `releaseAt` (R4.15).
    event DomainBound(bytes32 indexed domainHash, string domain, address indexed wallet, uint64 releaseAt, uint256 backlog);
    event Unbound(bytes32 indexed domainHash, address indexed wallet);
    /// @notice A witness lost `amount` UNB of its answer deposit: all of it for naming a wallet a re-check overturned,
    ///         or `minorityLossBps` of it for naming a wallet other than its round's settled answer (spec §87).
    event Slashed(uint256 indexed id, address indexed witness, uint256 amount);
    event SitePolicySet(bytes32 indexed domainHash, uint256 floor, uint256 executePrice, bool delisted, string[] hosts);

    // ─────────────────────────────────────────────────────────────── errors

    error WrongSettlement();
    error DomainUnproven();
    error TooEarly();
    error ZeroAmount();
    error ZeroAddress();
    error StaleProof();
    error Proven();
    error Pending();
    error InWindow();
    error AlreadyBound();
    error NotBound();
    error Closed();
    error NotDrawn();
    error NotAWitness();
    error Answered();
    error BadReveal();
    error NotEligible();
    error NotTheOwner();
    error NotSeasoned();
    error BadHost();
    error BadRoutes();
    error FeesOverDeposit();
    error BadShare();

    /// @param settlement_ The Settlement deployed next by the same key, which checks it is named here.
    /// @param anchors_ The DNSSEC trust anchors, the root's DS records in wire form (`chain::ROOT_ANCHORS`).
    /// @param escrowWait_ The epochs between a domain's proof and its escrow's release, and an HTTP binding's window.
    /// @param epochBlocks_ Settlement's epoch, in blocks (R1.28); Settlement checks it is its own.
    /// @param deposit_ `domain.deposit`, a request's deposit in USDC's smallest unit. OPEN (owner).
    /// @param witnessFee_ `domain.witness_fee`, each revealing witness's fee in USDC's smallest unit. OPEN (owner). The
    ///        fees of a round's witnesses come out of its deposit, so `WITNESSES` of them may not exceed it.
    /// @param minorityLossBps_ `domain.minority_loss`, in basis points of an answer deposit, above zero and at most all
    ///        of it. OPEN (owner). None of the three open values has a default: zero is refused.
    constructor(
        LeanSettlement settlement_,
        bytes memory anchors_,
        uint64 escrowWait_,
        uint64 epochBlocks_,
        uint256 deposit_,
        uint256 witnessFee_,
        uint256 minorityLossBps_
    ) {
        if (address(settlement_) == address(0)) revert ZeroAddress();
        if (epochBlocks_ == 0 || witnessFee_ == 0 || minorityLossBps_ == 0) revert ZeroAmount();
        if (minorityLossBps_ > BPS) revert BadShare();
        if (witnessFee_ * WITNESSES > deposit_) revert FeesOverDeposit();
        settlement = settlement_;
        dnssec = address(new FixedDNSSEC(anchors_));
        escrowWait = escrowWait_;
        epochBlocks = epochBlocks_;
        deposit = deposit_;
        witnessFee = witnessFee_;
        minorityLossBps = minorityLossBps_;
    }

    function epoch() public view returns (uint64) {
        return uint64(block.number / epochBlocks);
    }

    function _canon(string calldata domain) private view returns (bytes memory) {
        return FixedDNSSEC(dnssec).canonicalDomain(domain);
    }

    function _unb() private view returns (IERC20) {
        return settlement.unb();
    }

    function _usdc() private view returns (IERC20) {
        return settlement.usdc();
    }

    /// @notice The answer deposit a witness that pledged `pledge` posts with one answer, in UNB: `domain.stake` of it.
    function answerDeposit(uint256 pledge) public pure returns (uint256) {
        return pledge * STAKE_BPS / BPS;
    }

    // ─────────────────────────────────────────────────────────────── the DNSSEC proof (R4.14)

    /// @notice Proves the wallet a domain's escrow is paid to with DNSSEC (R4.14). Anyone may submit the proof: a DNSSEC
    ///         chain, in the form ENS's `verifyRRSet` takes, ending in the TXT record set at `_unbrowse.<domain>`, one
    ///         string of which is `wallet=0x` and the wallet's 40 hex digits. `escrowWait` epochs after a wallet is
    ///         first proven, the escrow so far is released to it and later shares are paid to it as they are claimed.
    ///         Only a proof signed later than the last one accepted may name another wallet, and an HTTP binding counts
    ///         as signed when it was bound: a proof replaces it, the wait starting from the proof, backlog and all, when
    ///         it names the bound wallet or was signed after the binding. The name proven is the
    ///         one claimed, exactly: each host under a domain proves its own.
    function claimEscrow(string calldata domain, bytes calldata proof) external {
        bytes memory name = _canon(domain);
        bytes32 h = keccak256(name);
        (address wallet, uint32 inception) = FixedDNSSEC(dnssec).walletOf(name, proof);
        Site storage st = _sites[h];
        bool newer;
        unchecked {
            newer = int32(inception - st.inception) > 0; // serial-number order (RFC 1982), as DNSSEC compares times
        }
        if (st.http) {
            // A binding's inception is the time it was bound: a proof signed before it, naming another wallet, is one
            // anyone could have kept from DNS, not the domain's word now.
            if (st.wallet != wallet && !newer) revert StaleProof();
            if (st.wallet != wallet) delete _policies[h];
            st.http = false;
            st.round = 0;
            st.backlog = 0;
        } else if (st.wallet == wallet) {
            if (newer) st.inception = inception;
            return;
        } else if (st.wallet != address(0) && !newer) {
            revert StaleProof();
        } else if (st.wallet != address(0)) {
            delete _policies[h];
        }
        st.wallet = wallet;
        st.since = epoch();
        st.inception = inception;
        emit DomainProven(h, string(name), wallet, epoch() + escrowWait);
    }

    // ─────────────────────────────────────────────────────────────── the escrow (R4.13, R4.14)

    /// @notice Pays a domain's escrow to its wallet, the one release for both proofs. Anyone may. A DNSSEC-proven
    ///         wallet is paid all of it once `escrowWait` epochs have passed since its proof. An HTTP-bound wallet is
    ///         paid only what accrued after its binding, once its window has passed with no re-check open: the
    ///         backlog from before waits for a DNSSEC proof.
    function releaseEscrow(string calldata domain) external nonReentrant {
        bytes32 h = keccak256(_canon(domain));
        Site storage st = _sites[h];
        if (st.wallet == address(0)) revert DomainUnproven();
        if (epoch() < st.since + escrowWait || _checking(st)) revert TooEarly();
        uint256 amount = settlement.escrow(h) - (st.http ? st.backlog : 0);
        if (amount == 0) revert ZeroAmount();
        settlement.payEscrow(h, st.wallet, amount);
        emit EscrowClaimed(h, st.wallet, amount);
    }

    /// @notice Whom Settlement pays a domain's site share to as a line is claimed: its wallet once its wait or window
    ///         has passed and no re-check is open, else nobody, and the share accrues to the escrow.
    function payee(bytes32 domainHash) external view returns (address) {
        Site storage st = _sites[domainHash];
        if (st.wallet == address(0) || epoch() < st.since + escrowWait || _checking(st)) return address(0);
        return st.wallet;
    }

    /// @dev Whether an HTTP binding has a re-check open.
    function _checking(Site storage st) private view returns (bool) {
        return st.http && _rounds[st.round].link != 0;
    }

    /// @notice A domain's wallet, the epoch its escrow is released to it from, and the DNSSEC proof's inception (zero
    ///         for an HTTP binding); all zero for a domain neither proven nor bound.
    function siteOf(string calldata domain) external view returns (address wallet, uint64 releaseAt, uint32 inception) {
        Site storage st = _sites[keccak256(_canon(domain))];
        if (st.wallet == address(0)) return (address(0), 0, 0);
        return (st.wallet, st.since + escrowWait, st.http ? 0 : st.inception);
    }

    /// @notice How a domain's wallet was proven: by HTTP witnesses (`http`), the request round that bound it, the
    ///         escrow from before the binding that waits for DNSSEC, whether a re-check is open, and whether its owner
    ///         may set an execute price and declare hosts (`seasoned`: DNSSEC, or an HTTP binding that has stood).
    function bindingOf(string calldata domain)
        external
        view
        returns (bool http, uint64 round, uint256 backlog, bool checking, bool seasoned)
    {
        Site storage st = _sites[keccak256(_canon(domain))];
        return (st.http, st.round, st.backlog, _checking(st), _seasoned(st));
    }

    function _seasoned(Site storage st) private view returns (bool) {
        if (st.wallet == address(0)) return false;
        return !st.http || (epoch() >= st.since + SEASONING && !_checking(st));
    }

    // ─────────────────────────────────────────────────────────────── site policy (R4.17)

    /// @notice Sets the domain's site policy, by its wallet (R4.17): a floor on the detail fee for its routes, an
    ///         execute price, a delisting, and up to `HOSTS_MAX` hosts its routes call (R2.27 (b)), each an exact host
    ///         in lowercase ASCII, optionally with a path prefix that starts with `/`, with no wildcard. An HTTP-proven
    ///         owner may set the floor and delist at once; an execute price or hosts only once seasoned.
    function setSitePolicy(
        string calldata domain,
        uint256 floor,
        uint256 executePrice,
        bool delisted,
        string[] calldata hosts
    ) external {
        bytes32 h = keccak256(_canon(domain));
        Site storage st = _sites[h];
        if (st.wallet == address(0) || msg.sender != st.wallet) revert NotTheOwner();
        if ((executePrice != 0 || hosts.length != 0) && !_seasoned(st)) revert NotSeasoned();
        if (hosts.length > HOSTS_MAX) revert BadHost();
        Policy storage p = _policies[h];
        p.floor = floor;
        p.executePrice = executePrice;
        p.delisted = delisted;
        delete p.hosts;
        for (uint256 i; i < hosts.length; ++i) {
            _checkHost(hosts[i]);
            p.hosts.push(hosts[i]);
        }
        emit SitePolicySet(h, floor, executePrice, delisted, hosts);
    }

    /// @dev An exact host in lowercase ASCII, labels of letters, digits and '-' between dots, then optionally a path
    ///      prefix: '/' and printable ASCII, never '*'.
    function _checkHost(string calldata host) private pure {
        bytes calldata b = bytes(host);
        if (b.length == 0 || b.length > 512) revert BadHost();
        bool start = true;
        uint256 i;
        for (; i < b.length; ++i) {
            bytes1 c = b[i];
            if (c == "/") break;
            if (c == ".") {
                if (start) revert BadHost();
                start = true;
            } else if ((c >= "a" && c <= "z") || (c >= "0" && c <= "9") || c == "-") {
                start = false;
            } else {
                revert BadHost();
            }
        }
        if (start) revert BadHost();
        for (; i < b.length; ++i) {
            bytes1 c = b[i];
            if (c <= " " || c > "~" || c == "*") revert BadHost();
        }
    }

    function policyOf(string calldata domain)
        external
        view
        returns (uint256 floor, uint256 executePrice, bool delisted, string[] memory hosts)
    {
        Policy storage p = _policies[keccak256(_canon(domain))];
        return (p.floor, p.executePrice, p.delisted, p.hosts);
    }

    // ─────────────────────────────────────────────────────────────── the witnesses

    /// @notice Puts the caller on the witness list with `pledge` of its own counted stake (R4.15 item 2, spec §85 item
    ///         6), or changes its pledge. Its own stake must count (R6.27) on `routes`, strictly ascending, to at least
    ///         `pledge` (`ownCounted`), and it must not have left or be marked. The pledge is its weight in every draw
    ///         and the base of its answer deposits, so a wallet risks in proportion to its chance of being drawn. A
    ///         pledge above its largest so far adds a ticket for the rise; any other reuses its tickets. A request made
    ///         before this block never draws it. One wallet is one witness, however many identities or nodes it runs.
    function enlist(uint256 pledge, bytes32[] calldata routes) external {
        if (answerDeposit(pledge) == 0 || pledge > type(uint128).max) revert ZeroAmount();
        (uint256 held, uint64 until) = _counted(msg.sender, routes);
        if (!_eligible(msg.sender) || held < pledge) revert NotEligible();
        Witness storage W = _witnesses[msg.sender];
        // The newest list: the one being rebuilt, else the one draws read. A wallet new to it has no tickets there yet.
        uint256 list = building == 0 ? from : building;
        uint256 cap = W.list == list ? W.capacity : 0;
        W.list = uint64(list);
        if (pledge > cap) {
            uint256 end = weight + (pledge - cap);
            tickets.push(Ticket(msg.sender, uint128(cap), uint128(end)));
            weight = end;
            W.capacity = uint128(pledge);
        }
        W.pledge = uint128(pledge);
        W.changed = uint64(block.number);
        W.until = until;
        W.on = true;
        emit Enlisted(msg.sender, pledge, W.capacity);
    }

    /// @notice Takes the caller off the witness list. Answers it already gave stay at stake; its tickets stay where
    ///         they are, so it only takes itself out of the draws.
    function unenlist() external {
        Witness storage W = _witnesses[msg.sender];
        if (!W.on) revert NotAWitness();
        W.on = false;
        emit Unenlisted(msg.sender);
    }

    /// @notice A wallet's place on the list: its pledge, its largest pledge (which its tickets cover), the block it
    ///         last enlisted in, the epoch its enlisted stake lapses at, and whether it is on the list now.
    function witnessOf(address w)
        external
        view
        returns (uint256 pledge, uint256 capacity, uint64 changed, uint64 until, bool on)
    {
        Witness storage W = _witnesses[w];
        return (W.pledge, W.capacity, W.changed, W.until, W.on);
    }

    function ticketCount() external view returns (uint256) {
        return tickets.length;
    }

    /// @notice Copies up to `n` tickets' wallets from the list draws read into a new list after the last ticket, and,
    ///         once every one is copied, makes it the list draws read (Argus M24). Anyone may, any time; the caller pays
    ///         for the copies. A wallet goes into the new list once, with one ticket for its pledge, if it is enlisted,
    ///         hasn't left or been marked, and still has that much own stake on routes (`_onRoutes`); one enlisted that
    ///         doesn't is taken off the list, so its node enlists it again once it can be drawn. So the weight of a
    ///         wallet that left, lowered its pledge or took its stake off leaves the draws, rather than stay in the list
    ///         for good and starve them. A wallet that enlists meanwhile goes into the new list itself. A request made
    ///         meanwhile reads the old list, which is whole, and every round reads the list it was asked under, as it
    ///         stood: no copy changes a pledge, and nothing in an old list moves.
    function rebuild(uint256 n) external nonReentrant {
        uint256 b = building;
        if (b == 0) {
            b = tickets.length;
            if (b == from) revert ZeroAmount();
            building = b;
            cursor = from;
        }
        uint256 i = cursor;
        uint256 stop = i + n < b ? i + n : b;
        for (; i < stop; ++i) {
            address w = tickets[i].wallet;
            Witness storage W = _witnesses[w];
            if (W.list == b) continue;
            if (!W.on) continue;
            uint256 pledge = W.pledge;
            if (!_eligible(w) || _onRoutes(settlement, w) < pledge) {
                W.on = false;
                emit Unenlisted(w);
                continue;
            }
            uint256 end = weight + pledge;
            tickets.push(Ticket(w, 0, uint128(end)));
            weight = end;
            W.capacity = uint128(pledge);
            W.list = uint64(b);
        }
        cursor = i;
        if (i == b) {
            from = b;
            building = 0;
            emit Rebuilt(b, weight - tickets[b - 1].end);
        }
    }

    /// @notice `w`'s own stake that counts now (R6.27) on `routes`, which must be strictly ascending so none counts
    ///         twice, summed: never more than its bond, which is all its own stake (R6.24). What
    ///         `enlist` and `commit` read, and the juror's sum with no history (R6.34).
    function ownCounted(address w, bytes32[] calldata routes) public view returns (uint256 held) {
        (held,) = _counted(w, routes);
    }

    /// @dev `ownCounted`, and the epoch the first of the stakes counted lapses at (R6.27): zero when none counts.
    function _counted(address w, bytes32[] calldata routes) private view returns (uint256 held, uint64 until) {
        LeanSettlement s = settlement;
        RouteStakes st = s.stakes();
        bytes32 last;
        for (uint256 i; i < routes.length; ++i) {
            bytes32 r = routes[i];
            if (i != 0 && r <= last) revert BadRoutes();
            last = r;
            uint256 h = st.heldOn(r, w, 0);
            if (h == 0) continue;
            held += h;
            // Checked stake counts until it is taken off (spec §91), so an enlistment has no epoch it ends at; a witness
            // that unstakes has `heldOn` zero and is skipped by the draw.
            until = type(uint64).max;
        }
    }

    /// @dev `w`'s own stake still on routes: its bond less what is cooling off them. Stake taken off a route stops counting
    ///      at once and can never back a `commit`, though it stays in the bond until it has cooled, so this is what a draw
    ///      checks a pledge against (R4.15 item 2), never the bond: a wallet that took its stake off is not drawn to hold a
    ///      seat it can't answer from. The draw has no list of the wallet's routes, and walking one for every probe would
    ///      let a witness price a draw out of its block; stake staked since and not yet checked reads here and is refused
    ///      at `commit`, the exact test.
    function _onRoutes(LeanSettlement s, address w) private view returns (uint256) {
        (uint256 bond,, uint256 cooling,,) = s.bondOf(w);
        return bond - cooling;
    }

    /// @dev Whether `w` hasn't left or been marked by a fraud proof. Stake is only read; witnessing never moves it.
    function _eligible(address w) private view returns (bool) {
        LeanSettlement s = settlement;
        (,,,, bool left) = s.bondOf(w);
        return !left && !s.stakes().marked(w);
    }

    /// @dev The ticket among the first `n` that holds point `x` of the list's weight, by its `end`, which only grows:
    ///      its wallet, and the point's place in that wallet's stake.
    function _ticketAt(uint256 x, uint256 lo, uint256 hi) private view returns (address w, uint256 at) {
        while (lo < hi) {
            uint256 mid = (lo + hi) / 2;
            if (tickets[mid].end > x) hi = mid;
            else lo = mid + 1;
        }
        Ticket storage t = tickets[lo];
        uint256 start = lo == 0 ? 0 : tickets[lo - 1].end;
        return (t.wallet, t.before + (x - start));
    }

    /// @dev Whether `w` holds, and has let this contract take, an answer deposit of `amount`.
    function _canPost(IERC20 unb, address w, uint256 amount) private view returns (bool) {
        return unb.balanceOf(w) >= amount && unb.allowance(w, address(this)) >= amount;
    }

    // ─────────────────────────────────────────────────────────────── requests (R4.15 steps 1 to 4)

    /// @notice Asks for `domain` to be bound to `wallet` by HTTP witnesses. Anyone may, paying `deposit` in USDC
    ///         (approve it first): a requester may hold no stake, so the deposit is what keeps requests from being free.
    ///         A domain proven with DNSSEC can't be asked for; one bound by HTTP only once it has seasoned, for another
    ///         wallet: the file may have changed hands with the domain. Until then its binding is changed only by a
    ///         re-check, so its witnesses' answers stay at stake.
    function requestDomain(string calldata domain, address wallet) external nonReentrant returns (uint256 id) {
        if (wallet == address(0)) revert ZeroAddress();
        bytes memory name = _canon(domain);
        bytes32 h = keccak256(name);
        Site storage st = _sites[h];
        if (st.wallet != address(0)) {
            if (!st.http) revert Proven();
            if (!_seasoned(st)) revert InWindow();
            if (st.wallet == wallet) revert AlreadyBound();
        }
        if (openOf[h] != 0) revert Pending();
        uint256 d = deposit;
        id = _open(h, name, wallet, d, 0, false, 0);
        openOf[h] = uint64(id);
        if (d != 0) _usdc().safeTransferFrom(msg.sender, address(this), d);
    }

    /// @notice Pays for a re-check of an HTTP binding by fresh witnesses, until it seasons (R4.15 step 5). Anyone may,
    ///         one at a time, depositing `RECHECK` times the largest answer deposit the first witnesses still hold, in
    ///         UNB, and the fees of the re-check's witnesses in USDC (`WITNESSES` times `witnessFee`), what they don't
    ///         take coming back at the settle (approve both first).
    function recheck(string calldata domain) external nonReentrant returns (uint256 id) {
        bytes memory name = _canon(domain);
        bytes32 h = keccak256(name);
        Site storage st = _sites[h];
        if (!st.http) revert NotBound();
        if (epoch() >= st.since + SEASONING) revert Closed();
        Round storage first = _rounds[st.round];
        if (first.link != 0) revert Pending();
        uint256 d = RECHECK * _largestHeld(first);
        uint256 fees = witnessFee * WITNESSES;
        id = _open(h, name, st.wallet, fees, d, true, st.round);
        first.link = uint64(id);
        if (d != 0) _unb().safeTransferFrom(msg.sender, address(this), d);
        if (fees != 0) _usdc().safeTransferFrom(msg.sender, address(this), fees);
    }

    /// @dev The largest answer deposit a round's witnesses still hold.
    function _largestHeld(Round storage r) private view returns (uint256 most) {
        for (uint256 i; i < WITNESSES; ++i) {
            if (r.held & (1 << i) == 0) continue;
            uint256 a = answerDeposit(r.pledges[i]);
            if (a > most) most = a;
        }
    }

    function _open(bytes32 h, bytes memory name, address wallet, uint256 d, uint256 unbIn, bool again, uint64 link)
        private
        returns (uint256 id)
    {
        id = ++rounds;
        Round storage r = _rounds[id];
        r.domain = h;
        r.wallet = wallet;
        r.by = msg.sender;
        r.seedBlock = uint64(block.number) + SEED_DELAY;
        // The list draws read now, as it stands: up to the list being rebuilt, if one is.
        uint256 lo = from;
        uint256 hi = building == 0 ? tickets.length : building;
        uint256 base = lo == 0 ? 0 : tickets[lo - 1].end;
        r.from = uint32(lo);
        r.tickets = uint32(hi);
        r.base = uint128(base);
        r.weight = uint128((hi == 0 ? 0 : tickets[hi - 1].end) - base);
        r.state = State.Waiting;
        r.recheck = again;
        r.link = link;
        r.deposit = d;
        r.unbIn = unbIn;
        r.name = string(name);
        emit Requested(id, h, r.name, wallet, msg.sender, r.seedBlock, again);
    }

    /// @dev A block's hash: `blockhash` for the last 256 blocks, EIP-2935's history for the 8,191 before the current
    ///      one where the chain has it; zero for a block not yet mined or too old for both.
    function _hashOf(uint256 n) private view returns (bytes32 hash) {
        if (n >= block.number || n + HISTORY_BLOCKS < block.number) return 0;
        hash = blockhash(n);
        if (hash != 0) return hash;
        (bool ok, bytes memory out) = HISTORY.staticcall(abi.encode(n));
        if (ok && out.length == 32) hash = abi.decode(out, (bytes32));
    }

    /// @notice Draws a round's witnesses from its seed block's hash (R4.15 step 2, spec §85 item 6). Anyone may, once
    ///         that block is mined. The seed is fixed by the request: whoever draws, and whenever, draws the same
    ///         witnesses. Each probe picks a point of the weight of the list draws read at the request, as it stood then, so a wallet is drawn
    ///         with a chance in proportion to its pledge then. The point's wallet is drawn if it is still enlisted with
    ///         the pledge it had at the request (one that enlisted again since is passed over, so changing a pledge after
    ///         seeing the seed only takes a wallet out), its pledge reaches the point, none of the stake it enlisted with
    ///         has lapsed for want of a check (R6.27), it still has that much own stake on routes and not cooling off them
    ///         (`_onRoutes`), it hasn't left or been marked, it holds and has let this contract take its answer deposit, and
    ///         its controller (`LeanSettlement.controllerOf`) is none of the requester's, the wallet claimed's or, for a
    ///         re-check, the first witnesses' or their requester's, and holds no seat already drawn: so no agent key that
    ///         ever signed for one of them sits either. Each call makes up to `MAX_PROBES` probes, going on from the last call's;
    ///         the round stays to be drawn until it has its witnesses, and too few found in `MAX_DRAW_PROBES` ends it
    ///         with its deposit returned. The first call reads the seed and the round keeps it, so later calls never
    ///         lose it; a seed block whose hash is gone by the first call ends it with the deposit burned, so drawing
    ///         late never re-rolls the seed.
    function draw(uint256 id) external nonReentrant {
        Round storage r = _rounds[id];
        if (r.state != State.Waiting) revert Closed();
        if (block.number <= r.seedBlock) revert TooEarly();
        // The seed is read once, at the first call, and kept: a draw that takes several calls never loses it to the
        // block hash's history, and never burns its deposit for being slow (Argus N11).
        bytes32 seed = r.seed;
        if (seed == 0) {
            seed = _hashOf(r.seedBlock);
            if (seed == 0) return _end(id, r, Outcome.Expired);
            seed = keccak256(abi.encode(seed, id));
            r.seed = seed;
        }
        uint64 asked = r.seedBlock - SEED_DELAY;
        address[WITNESSES] memory ws = r.witnesses;
        uint256 n = r.found;
        // One controller holds one seat (`LeanSettlement.controllerOf`): the parties that may not sit are the controllers
        // of the requester, the wallet claimed and, on a re-check, the first requester and the first witnesses; and
        // each seat drawn takes its controller's. A wallet, every agent key that signed for it and every key of those
        // has one controller, so this keeps out each of them and their keys. Read once per call, compared in memory.
        address[WITNESSES + 3] memory out;
        address[WITNESSES] memory seated;
        out[0] = _controller(r.by);
        out[1] = _controller(r.wallet);
        if (r.recheck) {
            Round storage f = _rounds[r.link];
            out[2] = _controller(f.by);
            for (uint256 j; j < WITNESSES; ++j) {
                out[3 + j] = _controller(f.witnesses[j]);
            }
        }
        for (uint256 j; j < n; ++j) {
            seated[j] = _controller(ws[j]);
        }
        uint256 i = r.probed;
        uint256 stop = i + MAX_PROBES < MAX_DRAW_PROBES ? i + MAX_PROBES : MAX_DRAW_PROBES;
        for (; i < stop && n < WITNESSES && r.weight != 0; ++i) {
            (address w, uint256 at) =
                _ticketAt(r.base + uint256(keccak256(abi.encode(seed, i))) % r.weight, r.from, r.tickets);
            Witness storage W = _witnesses[w];
            uint256 pledge = W.pledge;
            if (!W.on || W.changed > asked || at >= pledge || W.until <= epoch()) continue;
            if (_drawn(ws, n, w)) continue;
            if (!_eligible(w) || _onRoutes(settlement, w) < pledge || !_canPost(_unb(), w, answerDeposit(pledge))) continue;
            address c = _controller(w);
            if (_has(out, c) || _drawn(seated, n, c)) continue;
            r.pledges[n] = uint128(pledge);
            seated[n] = c;
            ws[n++] = w;
        }
        r.witnesses = ws;
        r.found = uint8(n);
        r.probed = uint16(i);
        if (n < WITNESSES) {
            // More probes to make: the round waits for the next call.
            if (i < MAX_DRAW_PROBES && r.weight != 0) return;
            delete r.witnesses;
            delete r.pledges;
            return _end(id, r, Outcome.NoWitnesses);
        }
        r.state = State.Drawn;
        r.commitEnd = uint64(block.number) + epochBlocks;
        r.revealEnd = r.commitEnd + epochBlocks;
        emit Drawn(id, r.witnesses, r.commitEnd, r.revealEnd);
    }

    function _drawn(address[WITNESSES] memory ws, uint256 n, address w) private pure returns (bool) {
        for (uint256 i; i < n; ++i) {
            if (ws[i] == w) return true;
        }
        return false;
    }

    function _has(address[WITNESSES + 3] memory xs, address x) private pure returns (bool) {
        for (uint256 i; i < WITNESSES + 3; ++i) {
            if (xs[i] == x) return true;
        }
        return false;
    }

    /// @dev `w`'s controller (`LeanSettlement.controllerOf`); zero for none, so an empty place matches no wallet.
    function _controller(address w) private view returns (address) {
        return w == address(0) ? address(0) : settlement.controllerOf(w);
    }

    /// @dev The seats `w` holds in `r`, as a mask of `witnesses`, and the first of them, which carries its pledge.
    function _seats(Round storage r, address w) private view returns (uint8 mask, uint256 k) {
        for (uint256 i = WITNESSES; i != 0;) {
            --i;
            if (r.witnesses[i] == w) (mask, k) = (mask | uint8(1 << i), i);
        }
        if (mask == 0) revert NotAWitness();
    }

    /// @notice What a witness commits to: the wallet it found at the well-known path (zero for none), hidden by its
    ///         salt until it reveals.
    function commitment(uint256 id, address witness, address found, bytes32 salt) public pure returns (bytes32) {
        return keccak256(abi.encode(id, witness, found, salt));
    }

    /// @notice A drawn witness commits to its answer within the round's first epoch (R4.15 step 3), posting its
    ///         answer deposit, `domain.stake` of the pledge it was drawn with, in UNB (approve this contract first). Its
    ///         own stake must still count on `routes` (`ownCounted`) to that pledge; it is never taken from.
    function commit(uint256 id, bytes32 c, bytes32[] calldata routes) external nonReentrant {
        Round storage r = _rounds[id];
        if (r.state != State.Drawn) revert NotDrawn();
        if (block.number >= r.commitEnd) revert Closed();
        (uint8 bit, uint256 k) = _seats(r, msg.sender);
        if (r.committed & bit != 0) revert Answered();
        uint256 pledge = r.pledges[k];
        if (!_eligible(msg.sender) || ownCounted(msg.sender, routes) < pledge) revert NotEligible();
        uint256 amount = answerDeposit(pledge);
        locked[msg.sender] += amount;
        r.committed |= bit;
        r.held |= bit;
        r.commits[k] = c;
        _unb().safeTransferFrom(msg.sender, address(this), amount);
        emit Committed(id, msg.sender);
    }

    /// @notice Reveals a committed answer, once every witness has committed or the commit epoch is over, and before the
    ///         reveal epoch ends.
    function reveal(uint256 id, address found, bytes32 salt) external {
        Round storage r = _rounds[id];
        if (r.state != State.Drawn) revert NotDrawn();
        if (block.number < r.commitEnd && r.committed != _all()) revert TooEarly();
        if (block.number >= r.revealEnd) revert Closed();
        (uint8 bit, uint256 k) = _seats(r, msg.sender);
        if (r.revealed & bit != 0) revert Answered();
        if (r.committed & bit == 0 || r.commits[k] != commitment(id, msg.sender, found, salt)) revert BadReveal();
        r.revealed |= bit;
        for (uint256 j; j < WITNESSES; ++j) {
            if (bit & (1 << j) != 0) r.commits[j] = bytes32(uint256(uint160(found)));
        }
        if (found == r.wallet) r.named |= bit;
        emit Revealed(id, msg.sender, found);
    }

    function _all() private pure returns (uint8) {
        return uint8((1 << WITNESSES) - 1);
    }

    function _count(uint8 mask) private pure returns (uint256 n) {
        for (; mask != 0; mask &= mask - 1) ++n;
    }

    /// @notice Settles a drawn round once its reveal epoch is over, or once every witness has revealed (R4.15 steps 4
    ///         and 5). Anyone may.
    function settle(uint256 id) external nonReentrant {
        Round storage r = _rounds[id];
        if (r.state != State.Drawn) revert NotDrawn();
        if (block.number < r.revealEnd && r.revealed != _all()) revert TooEarly();
        _minority(id, r);
        if (!r.recheck) {
            bool agreed = _count(r.named) >= MAJORITY;
            if (agreed && _bind(r, uint64(id))) {
                // The witnesses who named the wallet stay at stake through its window; the others are free now.
                _free(r, r.held & ~r.named, 0);
                return _end(id, r, Outcome.Bound);
            }
            _free(r, r.held, 0);
            return _end(id, r, agreed ? Outcome.Superseded : Outcome.Failed);
        }
        _free(r, r.held, 0);
        if (_count(r.revealed & ~r.named) >= MAJORITY) return _end(id, r, Outcome.Overturned);
        _end(id, r, Outcome.Stands);
    }

    /// @dev Spec §87, as the 10 November 2026 fixes have it: every answer is at risk the same way. A round's answers
    ///      fall on two sides, naming the round's wallet or not (another wallet, or no file found); when `MAJORITY` are on
    ///      one side, each reveal on the other loses `minorityLossBps` of its answer deposit, burned, and has the rest
    ///      back now. So in a re-check a "no file" answer that would overturn a binding risks what a naming one does.
    ///      When `MAJORITY` reveal one value (a wallet, or no file), each reveal of another value loses the same. A
    ///      witness that committed and never revealed loses the same whatever the round settles: a witness that sees
    ///      it is losing can't save its deposit by keeping quiet. One drawn that never committed posted nothing, and is
    ///      taken off the witness list. With `MAJORITY` over half of `WITNESSES`, at most one side and one value
    ///      settle, and the side that binds is never among the losers, so this never touches a deposit held for a
    ///      binding.
    function _minority(uint256 id, Round storage r) private {
        uint8 rev = r.revealed;
        uint8 yes = r.named;
        uint8 no = rev & ~yes;
        uint8 losing;
        if (_count(yes) >= MAJORITY) losing = no;
        else if (_count(no) >= MAJORITY) losing = yes;
        for (uint256 i; i < WITNESSES; ++i) {
            if (rev & (1 << i) == 0) continue;
            address a = _found(r, i);
            uint8 same;
            for (uint256 j; j < WITNESSES; ++j) {
                if (rev & (1 << j) != 0 && _found(r, j) == a) same |= uint8(1 << j);
            }
            if (_count(same) >= MAJORITY) {
                losing |= rev & ~same;
                break;
            }
        }
        uint8 silent = r.committed & ~rev;
        losing = (losing | silent) & r.held;
        for (uint256 i; i < WITNESSES; ++i) {
            if (r.committed & (1 << i) == 0) {
                Witness storage W = _witnesses[r.witnesses[i]];
                if (W.on) {
                    W.on = false;
                    emit Unenlisted(r.witnesses[i]);
                }
            }
        }
        if (losing == 0) return;
        IERC20 unb = _unb();
        uint256 lost;
        for (uint256 i; i < WITNESSES; ++i) {
            uint8 bit = uint8(1 << i);
            if (losing & bit == 0) continue;
            address w = r.witnesses[i];
            uint256 amount = answerDeposit(r.pledges[i]);
            uint256 loss = amount * minorityLossBps / BPS;
            locked[w] -= amount;
            r.held &= ~bit;
            lost += loss;
            emit Slashed(id, w, loss);
            if (amount != loss) unb.safeTransfer(w, amount - loss);
        }
        _burn(unb, lost);
    }

    /// @dev The wallet witness `i` of `r` revealed: zero for none found, or no reveal.
    function _found(Round storage r, uint256 i) private view returns (address) {
        if (r.revealed & (1 << i) == 0) return address(0);
        return address(uint160(uint256(r.commits[i])));
    }

    /// @dev Binds a request's wallet to its domain, unless DNSSEC proved the domain meanwhile. The escrow it holds now
    ///      is the backlog its owner is never paid by this binding.
    function _bind(Round storage r, uint64 id) private returns (bool) {
        Site storage st = _sites[r.domain];
        if (st.wallet != address(0) && !st.http) return false;
        if (st.wallet != r.wallet) delete _policies[r.domain];
        uint256 backlog = settlement.escrow(r.domain);
        _sites[r.domain] = Site(r.wallet, epoch(), uint32(block.timestamp), true, id, backlog);
        emit DomainBound(r.domain, r.name, r.wallet, epoch() + escrowWait, backlog);
        return true;
    }

    /// @dev Ends the answer deposits of the witnesses in `mask`: returned to them, or, with a re-check's id
    ///      `slashedBy`, kept here for that overturn to share out. What it ended, in UNB.
    function _free(Round storage r, uint8 mask, uint256 slashedBy) private returns (uint256 ended) {
        IERC20 unb = _unb();
        for (uint256 i; i < WITNESSES; ++i) {
            uint8 bit = uint8(1 << i);
            if (mask & bit == 0 || r.held & bit == 0) continue;
            address w = r.witnesses[i];
            uint256 amount = answerDeposit(r.pledges[i]);
            locked[w] -= amount;
            r.held &= ~bit;
            ended += amount;
            if (slashedBy != 0) emit Slashed(slashedBy, w, amount);
            else unb.safeTransfer(w, amount);
        }
    }

    /// @dev Ends a round: pays its witnesses' fees in USDC from its deposit, refunds or burns the rest by its outcome,
    ///      and, for a re-check, overturns or keeps the binding it checked.
    function _end(uint256 id, Round storage r, Outcome o) private {
        r.state = State.Done;
        IERC20 usdc = _usdc();
        // Every witness that answered is paid for it, whatever it said.
        uint256 left = r.deposit - _payRevealers(usdc, r);
        if (!r.recheck) {
            openOf[r.domain] = 0;
            // The deposit burns only when the round was answered against the request: `MAJORITY` reveals that don't
            // name its wallet. A round that failed because its witnesses kept quiet is the witnesses' fault, not the
            // requester's: they lose their deposits (`_minority`) and the requester has the rest of its own back.
            if (o == Outcome.Expired || (o == Outcome.Failed && _count(r.revealed & ~r.named) >= MAJORITY)) {
                _burnUsdc(usdc, left);
            } else {
                _payUsdc(usdc, r.by, left);
            }
        } else {
            // The fees the challenger put up and its witnesses didn't take go back to it, whatever the outcome.
            _payUsdc(usdc, r.by, left);
            IERC20 unb = _unb();
            uint256 d = r.unbIn;
            Round storage first = _rounds[r.link];
            first.link = 0;
            if (o == Outcome.NoWitnesses) {
                if (d != 0) unb.safeTransfer(r.by, d);
            } else if (o == Outcome.Expired) {
                _burn(unb, d);
            } else if (o == Outcome.Stands && _count(r.named) >= MAJORITY) {
                // The challenger's deposit goes to the first witnesses who named the wallet and are still at stake.
                _share(unb, first, d);
            } else if (o == Outcome.Stands) {
                // It stands for want of a majority either way: the re-check's witnesses didn't answer it, so the
                // challenger has its deposit back, and the silent ones lose theirs (`_minority`).
                if (d != 0) unb.safeTransfer(r.by, d);
            } else {
                if (d != 0) unb.safeTransfer(r.by, d);
                _overturn(id, unb, r, first);
            }
        }
        emit Settled(id, r.domain, o);
    }

    /// @dev Pays `witnessFee` to each witness of `r` that revealed, from its deposit: what it paid.
    function _payRevealers(IERC20 usdc, Round storage r) private returns (uint256 paid) {
        uint256 fee = witnessFee;
        if (fee == 0) return 0;
        for (uint256 i; i < WITNESSES; ++i) {
            if (r.revealed & (1 << i) == 0 || paid + fee > r.deposit) continue;
            _payUsdc(usdc, r.witnesses[i], fee);
            paid += fee;
        }
    }

    /// @dev Splits `d` equally among the first witnesses still at stake for naming the wallet; with none, it burns.
    function _share(IERC20 unb, Round storage first, uint256 d) private {
        uint8 held = first.held & first.named;
        uint256 n = _count(held);
        if (n == 0) return _burn(unb, d);
        uint256 each = d / n;
        for (uint256 i; i < WITNESSES; ++i) {
            if (held & (1 << i) != 0 && each != 0) unb.safeTransfer(first.witnesses[i], each);
        }
        _burn(unb, d - each * n);
    }

    /// @dev A re-check's majority didn't name the bound wallet: the binding ends, if it is still this request's, and
    ///      the first witnesses who named it lose their answer deposits (R4.15 step 5); their bonds are untouched. A
    ///      quarter of what they lose goes to the challenger and the rest burns.
    function _overturn(uint256 id, IERC20 unb, Round storage r, Round storage first) private {
        Site storage st = _sites[r.domain];
        if (st.http && st.round == r.link) {
            emit Unbound(r.domain, st.wallet);
            delete _sites[r.domain];
            delete _policies[r.domain];
        }
        uint256 taken = _free(first, first.held & first.named, id);
        uint256 toChallenger = taken * REPORTER_BPS / BPS;
        if (toChallenger != 0) unb.safeTransfer(r.by, toChallenger);
        _burn(unb, taken - toChallenger);
    }

    /// @dev Pays `amount` USDC out of a round to `to`; one the token won't send there (a wallet its issuer blocks) burns
    ///      instead. Whether a payment out of a round can be made never decides whether the round can end: a round
    ///      that can't end holds its domain's binding, escrow and every witness's answer deposit with it.
    function _payUsdc(IERC20 usdc, address to, uint256 amount) private {
        if (amount != 0 && !usdc.trySafeTransfer(to, amount)) _burnUsdc(usdc, amount);
    }

    /// @dev Burns `amount` USDC: it joins Settlement's burn buffer, which buys UNB and burns it (R4.6).
    function _burnUsdc(IERC20 usdc, uint256 amount) private {
        if (amount == 0) return;
        LeanSettlement s = settlement;
        usdc.safeTransfer(address(s), amount);
        s.burnFromDomains(amount);
    }

    function _burn(IERC20 unb, uint256 amount) private {
        if (amount == 0) return;
        try IBurnable(address(unb)).burn(amount) {}
        catch {
            unb.safeTransfer(BURN, amount);
        }
    }

    /// @notice Returns the answer deposits of a request's witnesses who named its wallet, once nothing can overturn it:
    ///         the binding has seasoned with no re-check open, or the domain is no longer bound by it. Anyone may.
    function release(uint256 id) external {
        Round storage r = _rounds[id];
        if (r.recheck || r.state != State.Done || r.held == 0) revert Closed();
        if (r.link != 0) revert TooEarly();
        Site storage st = _sites[r.domain];
        if (st.http && st.round == id && epoch() < st.since + SEASONING) revert TooEarly();
        _free(r, r.held, 0);
    }

    /// @notice A round's money: the drawn witnesses' pledges and the answer deposit each posts (`domain.stake` of its
    ///         pledge), its USDC deposit (a request's, or a re-check's fees) and a re-check's UNB deposit.
    function depositsOf(uint256 id)
        external
        view
        returns (uint128[WITNESSES] memory pledges, uint256[WITNESSES] memory answers, uint256 usdcIn, uint256 unbIn)
    {
        Round storage r = _rounds[id];
        pledges = r.pledges;
        for (uint256 i; i < WITNESSES; ++i) {
            answers[i] = answerDeposit(pledges[i]);
        }
        return (pledges, answers, r.deposit, r.unbIn);
    }

    /// @notice A round, as the node's witness duty and the owner's `domain prove-http` read it.
    function roundOf(uint256 id)
        external
        view
        returns (
            string memory domain,
            address wallet,
            address by,
            bool isRecheck,
            State state,
            uint64 seedBlock,
            uint64 commitEnd,
            uint64 revealEnd,
            address[WITNESSES] memory witnesses,
            uint8 committed,
            uint8 revealed,
            uint8 named,
            uint8 held,
            uint64 link
        )
    {
        Round storage r = _rounds[id];
        return (
            r.name,
            r.wallet,
            r.by,
            r.recheck,
            r.state,
            r.seedBlock,
            r.commitEnd,
            r.revealEnd,
            r.witnesses,
            r.committed,
            r.revealed,
            r.named,
            r.held,
            r.link
        );
    }
}
