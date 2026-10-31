// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {SignatureChecker} from "@openzeppelin/contracts/utils/cryptography/SignatureChecker.sol";
import {RouteStakes} from "./RouteStakes.sol";
import {LeanSettlement} from "./LeanSettlement.sol";
import {Listings} from "./Listings.sol";

/// @dev UNB burns its holder's own balance; a token without `burn` is sent to the burn address instead.
interface IBurnableToken {
    function burn(uint256 amount) external;
}

/// @title The fraud court: committed proofs and the accident vote (R6.15, R6.16, R6.31, R6.34; spec §73.5 items 3 to 6)
/// @notice **Proofs are committed, then revealed (§73.5 item 3).** A submitter commits `commitment(pair, submitter)` and
///         reveals the proof (two listings of one route and one version with different bodies, both signed by the key
///         that speaks for their identity, R6.15 (a)) at least `REVEAL_DELAY` epochs later. The first reveal convicts
///         the fraudster at once (`RouteStakes.convict`): its whole bond is forfeited in every case. Later reveals of the
///         same pair until the case closes may only name an earlier commitment. The reporter's share, held here, goes to
///         the earliest commitment revealed; a proof revealed with none still convicts, and its share is burned.
///
///         **A vote can only lower a penalty (§73.5 items 4 and 6).** The proof freezes its backers' stake for
///         `VOTE_EPOCHS`. Jurors commit votes on whether the equivocation was accidental for the first `VOTE_EPOCHS − 1`
///         epochs and reveal them in the last. At `close`, the backers are spared when the contributor had marked the
///         version broken (`markBroken`, R5.14) before the earliest commitment revealed, or when at least `QUORUM` votes
///         were revealed and a majority found it accidental; otherwise the burn stands. A vote never convicts, never
///         forfeits and never marks anyone a proof didn't.
///
///         **Who may vote.** A wallet whose filled bond is at least its base price and which joined at least
///         `JUROR_EPOCHS` ago, with no mark, no stake on the route (staked, cooling or frozen), not the fraudster, and
///         whose entries served passed lines claimed from at least `JUROR_PAYERS` distinct payers. One vote per wallet,
///         which on a chain with an identity registry is one per identity owner (R6.21).
/// @dev   Made by RouteStakes in its constructor. Only RouteStakes may be told to convict or decide, and only by this.
///         What isn't checked of the juror rule (README §12): that the bond stayed at its base for the whole
///         `JUROR_EPOCHS` (the chain keeps no history of it; joining that long ago and being filled now is read
///         instead), and that the juror has no entry on the route (Settlement keeps no index of entries by wallet and
///         route; its stake there is checked).
contract FraudCourt {
    using SafeERC20 for IERC20;

    /// @notice `fraud.reveal_delay`, `fraud.vote_epochs`, `fraud.juror_epochs`, `fraud.juror_payers`, `fraud.quorum`.
    uint64 public constant REVEAL_DELAY = 1;
    uint64 public constant VOTE_EPOCHS = 7;
    uint64 public constant JUROR_EPOCHS = 90;
    uint256 public constant JUROR_PAYERS = 10;
    uint256 public constant QUORUM = 20;
    /// @notice The reporter's share of the fraudster's own forfeited bond (`fraud.reporter_share`), as Settlement pays it.
    uint256 public constant REPORTER_BPS = 2_500;

    RouteStakes public immutable stakes;

    struct Commit {
        uint64 blockNumber;
        uint64 epoch;
    }

    /// @notice One proven pair of listings.
    struct Case {
        address fraudster;
        uint32 proof; // its proof on the route
        uint64 opened; // the epoch of the first reveal
        bytes32 route;
        address reporter; // the earliest commitment revealed so far; zero: none
        uint64 since; // the block of the earliest commitment revealed, or of the first reveal if none was
        uint128 share; // the reporter's share, held here
        uint32 votes; // revealed
        uint32 accidental; // revealed votes finding it accidental
        bool closed;
        bytes32 broken; // the key `markBroken` writes for the listings' route and version
    }

    mapping(bytes32 => Commit) public commits;
    mapping(bytes32 => Case) public cases;
    /// @notice keccak256(wallet, routeId, version) => the block the wallet marked that version broken in (zero: never).
    mapping(bytes32 => uint64) public brokenAt;
    mapping(bytes32 => mapping(address => bytes32)) public voteCommits;
    mapping(bytes32 => mapping(address => bool)) public voted;

    event Committed(bytes32 indexed commitment, address indexed by, uint64 epoch);
    event Revealed(bytes32 indexed pair, address indexed fraudster, bytes32 indexed route, address by, bool committed);
    event MarkedBroken(address indexed wallet, string routeId, uint64 version);
    event VoteCommitted(bytes32 indexed pair, address indexed juror);
    event VoteRevealed(bytes32 indexed pair, address indexed juror, bool accidental);
    event Closed(bytes32 indexed pair, bool spared, address reporter, uint256 share);

    error NotConflicting();
    error BadSignature();
    error NotTheirEntry();
    error TooEarly();
    error Closed_();
    error NoCase();
    error NotAJuror();
    error BadVote();
    error NotThePayer();
    error NotACheck();

    constructor(RouteStakes stakes_) {
        stakes = stakes_;
    }

    function _epoch() private view returns (uint64) {
        return stakes.epoch();
    }

    // ─────────────────────────────────────────────────────────────── proofs

    /// @notice The id of a pair of listing digests, the same in either order.
    function pairOf(bytes32 da, bytes32 db) public pure returns (bytes32) {
        return da < db ? keccak256(abi.encode(da, db)) : keccak256(abi.encode(db, da));
    }

    /// @notice What a submitter commits to: the pair it will reveal and itself.
    function commitment(bytes32 pair, address submitter) public pure returns (bytes32) {
        return keccak256(abi.encode(pair, submitter));
    }

    /// @notice Commits to a proof. The first commitment of a hash stands.
    function commit(bytes32 c) external {
        if (commits[c].blockNumber != 0) return;
        commits[c] = Commit(uint64(block.number), _epoch());
        emit Committed(c, msg.sender, _epoch());
    }

    /// @notice A contributor marks a version of its route broken (R5.14): an equivocation on it found later spares its
    ///         backers, when the mark came before any commitment revealed.
    function markBroken(string calldata routeId, uint64 version) external {
        bytes32 key = keccak256(abi.encode(msg.sender, routeId, version));
        if (brokenAt[key] == 0) brokenAt[key] = uint64(block.number);
        emit MarkedBroken(msg.sender, routeId, version);
    }

    /// @notice Reveals a proof of fraud of kind R6.15 (a). The signer must have an entry on the route (live, or the
    ///         signer not yet convicted): one of the two listings' contents credited to it, or the entry `listEntry` made
    ///         for the route. The first reveal convicts; a later one, while the case is
    ///         open, may name an earlier commitment, which then takes the reporter's share.
    function reveal(Listings.Listing calldata a, bytes calldata sigA, Listings.Listing calldata b, bytes calldata sigB)
        external
    {
        LeanSettlement s = stakes.settlement();
        Listings L = s.listings();
        if (
            keccak256(bytes(a.routeId)) != keccak256(bytes(b.routeId)) || a.version != b.version
                || keccak256(bytes(a.agentId)) != keccak256(bytes(b.agentId))
                || keccak256(bytes(a.contentId)) == keccak256(bytes(b.contentId))
        ) revert NotConflicting();
        address w = L.walletOf(a.agentId);
        bytes32 da = L.digest(a);
        bytes32 db = L.digest(b);
        if (!SignatureChecker.isValidSignatureNow(w, da, sigA) || !SignatureChecker.isValidSignatureNow(w, db, sigB)) {
            revert BadSignature();
        }
        bytes32 pair = pairOf(da, db);
        Commit memory c = commits[commitment(pair, msg.sender)];
        bool committed = c.blockNumber != 0;
        uint64 now_ = _epoch();
        if (committed && now_ < c.epoch + REVEAL_DELAY) revert TooEarly();
        Case storage C = cases[pair];
        if (C.fraudster == address(0)) {
            bytes32 route = L.routeKeyOf(a.routeId);
            bytes32 entry = _theirEntry(s, w, route, L.entryIdOf(a.contentId));
            if (entry == 0) entry = _theirEntry(s, w, route, L.entryIdOf(b.contentId));
            // The entry `listEntry` made for the route, whose id is the route's key (the node lists this way).
            if (entry == 0) entry = _theirEntry(s, w, route, route);
            if (entry == 0) revert NotTheirEntry();
            (uint32 k, uint256 own) =
                stakes.convict(w, route, entry, committed ? c.epoch : now_, now_ + VOTE_EPOCHS);
            C.fraudster = w;
            C.proof = k;
            C.opened = now_;
            C.route = route;
            C.share = uint128(own * REPORTER_BPS / 10_000);
            C.broken = keccak256(abi.encode(w, a.routeId, a.version));
            C.since = committed ? c.blockNumber : uint64(block.number);
            if (committed) C.reporter = msg.sender;
        } else {
            if (C.closed) revert Closed_();
            if (committed && (C.reporter == address(0) || c.blockNumber < C.since)) {
                C.reporter = msg.sender;
                C.since = c.blockNumber;
            }
        }
        emit Revealed(pair, w, C.route, msg.sender, committed);
    }

    /// @dev `id` when it is an entry credited to `w` on `route`, live or `w` not yet convicted; else zero.
    function _theirEntry(LeanSettlement s, address w, bytes32 route, bytes32 id) private view returns (bytes32) {
        (address c,,, bool live) = s.entry(id);
        if (c != w || s.entryRoute(id) != route) return 0;
        if (!live && stakes.frauds(w) != 0) return 0;
        return id;
    }

    // ─────────────────────────────────────────────────────────────── checks from a fresh payer (§73.5 item 5)

    /// @notice A check from a fresh payer wallet: the payer, the caller, claims its own passed line, which pays the
    ///         payees exactly as any claim does, and the line checks the line's route for `staker`, whose signature over
    ///         the payer (`stakes.payerDigest`) links the two only now. It counts under the rules any check does: it pays
    ///         another identity's entry, at least at that contributor's published price. This lives here, not in
    ///         RouteStakes, only because RouteStakes has no room left under EIP-170.
    function check(
        LeanSettlement.Voucher calldata v,
        bytes calldata agentSig,
        LeanSettlement.Line calldata l,
        bytes32[] calldata proof,
        address staker,
        bytes calldata stakerSig
    ) external {
        if (msg.sender != v.payer) revert NotThePayer();
        if (!SignatureChecker.isValidSignatureNow(staker, stakes.payerDigest(staker, v.payer), stakerSig)) {
            revert BadSignature();
        }
        LeanSettlement s = stakes.settlement();
        (address contributor,, uint256 fee,) = s.entry(l.entryId);
        if (contributor == staker || contributor == v.payer || l.amount < fee) revert NotACheck();
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        bytes[] memory sigs = new bytes[](1);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        bytes32[][] memory ps = new bytes32[][](1);
        (vs[0], sigs[0], ls[0], ps[0]) = (v, agentSig, l, proof);
        s.claimBatch(vs, sigs, ls, ps);
        stakes.checkFor(s.entryRoute(l.entryId), staker, l.entryId, v.payer);
    }

    // ─────────────────────────────────────────────────────────────── the vote (R6.34)

    /// @notice Whether `juror` may vote on case `pair` now.
    function isJuror(bytes32 pair, address juror) public view returns (bool) {
        Case storage C = cases[pair];
        if (C.fraudster == address(0) || juror == C.fraudster) return false;
        (uint256 filled, uint256 base,, uint64 joinedEpoch,,, bool left) = stakes.settlement().bondOf(juror);
        if (left || base == 0 || filled < base || joinedEpoch + JUROR_EPOCHS > _epoch()) return false;
        if (stakes.marked(juror) || stakes.payersOf(juror) < JUROR_PAYERS) return false;
        (uint256 staked,,) = stakes.stakeOf(C.route, juror);
        (,,, uint256 cool,) = stakes.checkOf(C.route, juror);
        (uint256 frozen,) = stakes.frozenOf(C.route, C.proof, juror);
        return staked == 0 && cool == 0 && frozen == 0;
    }

    /// @notice What a juror commits to: its vote, a salt, and itself.
    function voteCommitment(bytes32 pair, bool accidental, bytes32 salt, address juror) public pure returns (bytes32) {
        return keccak256(abi.encode(pair, accidental, salt, juror));
    }

    /// @notice Commits a vote, in the first VOTE_EPOCHS − 1 epochs of the case.
    function commitVote(bytes32 pair, bytes32 c) external {
        Case storage C = cases[pair];
        if (C.fraudster == address(0)) revert NoCase();
        if (_epoch() >= C.opened + VOTE_EPOCHS - 1) revert Closed_();
        if (!isJuror(pair, msg.sender) || voteCommits[pair][msg.sender] != 0) revert NotAJuror();
        voteCommits[pair][msg.sender] = c;
        emit VoteCommitted(pair, msg.sender);
    }

    /// @notice Reveals a committed vote, in the last epoch of the vote.
    function revealVote(bytes32 pair, bool accidental, bytes32 salt) external {
        Case storage C = cases[pair];
        uint64 now_ = _epoch();
        if (now_ < C.opened + VOTE_EPOCHS - 1) revert TooEarly();
        if (now_ >= C.opened + VOTE_EPOCHS || C.closed) revert Closed_();
        if (voted[pair][msg.sender] || voteCommits[pair][msg.sender] != voteCommitment(pair, accidental, salt, msg.sender)) {
            revert BadVote();
        }
        voted[pair][msg.sender] = true;
        C.votes += 1;
        if (accidental) C.accidental += 1;
        emit VoteRevealed(pair, msg.sender, accidental);
    }

    /// @notice Closes case `pair` once its vote is over, anyone may: decides whether the backers its proof froze are
    ///         spared, and pays the reporter's share to the earliest commitment revealed, or burns it.
    function close(bytes32 pair) external {
        Case storage C = cases[pair];
        if (C.fraudster == address(0)) revert NoCase();
        if (C.closed) revert Closed_();
        if (_epoch() < C.opened + VOTE_EPOCHS) revert TooEarly();
        C.closed = true;
        uint64 broken = brokenAt[C.broken];
        bool spared = (broken != 0 && broken < C.since) || (C.votes >= QUORUM && 2 * uint256(C.accidental) > C.votes);
        stakes.decide(C.route, C.proof, spared);
        IERC20 unb = stakes.settlement().unb();
        uint256 share = C.share;
        if (share != 0) {
            if (C.reporter != address(0)) {
                unb.safeTransfer(C.reporter, share);
            } else {
                try IBurnableToken(address(unb)).burn(share) {}
                catch {
                    unb.safeTransfer(0x000000000000000000000000000000000000dEaD, share);
                }
            }
        }
        emit Closed(pair, spared, C.reporter, share);
    }
}
