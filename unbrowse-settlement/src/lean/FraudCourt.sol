// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {IERC20Metadata} from "@openzeppelin/contracts/token/ERC20/extensions/IERC20Metadata.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {SignatureChecker} from "@openzeppelin/contracts/utils/cryptography/SignatureChecker.sol";
import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";
import {RouteStakes} from "./RouteStakes.sol";
import {LeanSettlement} from "./LeanSettlement.sol";
import {Listings} from "./Listings.sol";
import {ISP1Verifier} from "./ISP1Verifier.sol";

/// @dev UNB burns its holder's own balance; a token without `burn` is sent to the burn address instead.
interface IBurnableToken {
    function burn(uint256 amount) external;
}

/// @title The fraud court: committed proofs and the accident vote (R6.15, R6.16, R6.31, R6.34; spec §73.5 items 3 to 6)
/// @notice **Proofs are committed, then revealed (§73.5 item 3).** A submitter commits `commitment(pair, submitter, evidenceOf(sigA, sigB))` and
///         reveals the proof (two listings of one route and one version with different bodies, both signed by the key
///         that speaks for their identity, R6.15 (a)) at least `REVEAL_DELAY` epochs later and within `claims.vest`
///         (Settlement's `VEST_EPOCHS`) of committing: a commitment not revealed in that window is void, and its reveal
///         counts as one with no commitment (R6.16). The first reveal convicts the fraudster at once
///         (`RouteStakes.convict`): its whole bond is forfeited in every case. Later reveals of the same pair until the
///         share is paid may only name an earlier commitment. The reporter's share, held here, goes to the earliest
///         commitment revealed, once no earlier commitment can still be revealed: more than `VEST_EPOCHS` after the
///         first reveal, since every earlier one was made by then. A proof revealed with none still convicts, and its share is burned.
///
///         **A vote can only lower a penalty (§73.5 items 4 and 6).** The proof freezes its backers' stake for
///         `VOTE_EPOCHS`. Jurors commit votes on whether the equivocation was accidental for the first `VOTE_EPOCHS − 1`
///         epochs and reveal them in the last. At `close`, the backers are spared when the contributor had marked the
///         version broken (`markBroken`, R5.14) before the earliest commitment revealed, or when at least `QUORUM` votes
///         were revealed and a majority found it accidental; otherwise the burn stands. A vote never convicts, never
///         forfeits and never marks anyone a proof didn't. `close` decides the backers when the vote ends and pays the
///         reporter's share when its window ends; called after both, it does both at once.
///
///         **Leaked credentials (R6.15 (b), R6.36).** `revealLeak` takes a zero-knowledge proof, checked by `verifier`
///         against the pinned leak program `leakProgram`, that the body whose SHA-256 is a listing's content identifier
///         matches pattern `k` of detector version `DETECTOR`; the body stays private. It follows the same commitment
///         rule (commit `commitment(leakOf(digest), submitter, leakEvidenceOf(publicValues, proof))`, reveal `REVEAL_DELAY` later, the earliest commitment
///         revealed takes the share at `close`). The penalty is the leaker's bond only (`RouteStakes.forfeitLeak`): no
///         proof is opened on the route, so no backer is frozen or marked, and there is no vote. The entry is taken down
///         and `Leaked` names the site's domain hash, so its owner and the leaker know to rotate the credential.
///
///         **Who may vote (R6.34, spec §85).** A wallet whose own stake has counted (R6.27) on the routes it names, at
///         no less than `jurorStake` (`fraud.juror_stake`, OPEN: set at deployment) in all and more than none, in every
///         epoch of the last `JUROR_EPOCHS` (`RouteStakes.heldOn`), with no mark, no stake on the route (staked,
///         cooling or frozen), no live entry on it (Settlement counts each wallet's entries per route as they are listed
///         and end), not the fraudster, and whose entries served passed lines claimed from at least `JUROR_PAYERS`
///         distinct payers. One vote per wallet, which on a chain with an identity registry is one per identity owner
///         (R6.21).
/// @dev   Made by RouteStakes in its constructor. Only RouteStakes may be told to convict or decide, and only by this.
contract FraudCourt {
    using SafeERC20 for IERC20;

    /// @notice `fraud.reveal_delay`, `fraud.vote_epochs`, `fraud.juror_epochs`, `fraud.juror_payers`, `fraud.quorum`.
    uint64 public constant REVEAL_DELAY = 1;
    uint64 public constant VOTE_EPOCHS = 7;
    uint64 public constant JUROR_EPOCHS = 90;
    /// @notice `claims.vest`: a commitment not revealed within this many epochs is void (R6.16): Settlement's `VEST_EPOCHS`, which a test holds it to.
    uint64 public constant VEST_EPOCHS = 14;
    uint256 public constant JUROR_PAYERS = 10;
    uint256 public constant QUORUM = 20;
    /// @notice The reporter's share of the fraudster's own forfeited bond (`fraud.reporter_share`), as Settlement pays it.
    uint256 public constant REPORTER_BPS = 2_500;

    /// @notice The pinned detector's version a leak proof must name (`fraud.detector` = `unbrowse-detector/1`). A new
    ///         version is a new leak program and a new deployment, so it applies only to listings made under it.
    uint32 public constant DETECTOR = 1;

    RouteStakes public immutable stakes;
    /// @notice `fraud.juror_stake`: the least own counted stake, in UNB, a juror has held in every epoch of the last
    ///         `JUROR_EPOCHS` (R6.34). OPEN (owner): fixed at deployment to the value the owner sets.
    uint256 public immutable jurorStake;
    /// @notice The verifier of the leak proof's system (`fraud.proof_system`: SP1, Groth16) and the leak program's key.
    ISP1Verifier public immutable verifier;
    bytes32 public immutable leakProgram;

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
        bool decided; // the backers were decided, at the vote's end
        bool closed; // the reporter's share was paid or burned
        bytes32 broken; // the key `markBroken` writes for the listings' route and version
    }

    mapping(bytes32 => Commit) public commits;
    /// @notice Signatures found valid for their wallet when pinned (`pin`), by `pinKey(wallet, digest, sig)`: evidence
    ///         that stays the wallet's when a smart account later rotates its key or changes its ERC-1271 logic.
    mapping(bytes32 => bool) public pinned;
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
    /// @notice The vote on `pair` ended: its backers are `spared`, or the burn stands.
    event Decided(bytes32 indexed pair, bool spared);
    /// @notice The reporter's share of `pair` was paid to `reporter`, or burned when it is zero.
    event Closed(bytes32 indexed pair, address reporter, uint256 share);
    /// @notice The body `contentId` names, credited to `leaker` as `entry`, was proven to leak a credential of pattern
    ///         `pattern` (detector `version`); `domainHash` is its site's. Case `leakOf(digest)` holds the share.
    event Leaked(
        bytes32 indexed digest,
        bytes32 indexed entry,
        bytes32 indexed domainHash,
        address leaker,
        uint32 pattern,
        uint32 version,
        address by,
        bool committed
    );

    error NotConflicting();
    error BadSignature();
    error NotTheirEntry();
    error TooEarly();
    error Closed_();
    error NoCase();
    error NotAJuror();
    error NoJurorStake();
    error BadVote();
    error NotThePayer();
    error NotACheck();
    error NotThisEntry();
    error BadTerms();
    error NotThisLeak();

    event Pinned(address indexed wallet, bytes32 indexed digest);

    /// @notice The least a line pays for it to check a route (R6.27): one cent, in USDC's own units, whatever the
    ///         contributor's terms list, so a staker can't keep its stake counting with checks priced at nothing.
    uint256 public constant MIN_CHECK_CENTS = 1;

    constructor(RouteStakes stakes_, ISP1Verifier verifier_, bytes32 leakProgram_, uint256 jurorStake_) {
        stakes = stakes_;
        verifier = verifier_;
        leakProgram = leakProgram_;
        // OPEN (owner): the deployer passes the value decided; zero would make any counted stake a juror's.
        if (jurorStake_ == 0) revert NoJurorStake();
        jurorStake = jurorStake_;
    }

    /// @dev Whether commitment `c` stands for a reveal now: made, at least `REVEAL_DELAY` ago (else the reveal is too
    ///      early), and no more than `claims.vest` ago, past which it is void (R6.16).
    function _stands(Commit memory c, uint64 now_) private pure returns (bool) {
        if (c.blockNumber == 0) return false;
        if (now_ < c.epoch + REVEAL_DELAY) revert TooEarly();
        return now_ <= c.epoch + VEST_EPOCHS;
    }

    function _epoch() private view returns (uint64) {
        return stakes.epoch();
    }

    // ─────────────────────────────────────────────────────────────── proofs

    /// @notice The id of a pair of listing digests, the same in either order.
    function pairOf(bytes32 da, bytes32 db) public pure returns (bytes32) {
        return da < db ? keccak256(abi.encode(da, db)) : keccak256(abi.encode(db, da));
    }

    /// @notice What a submitter commits to: the case it will reveal (a pair, `leakOf`, `skillOf`), itself, and the
    ///         evidence it will reveal (`evidenceOf`, `leakEvidenceOf`, `skillEvidenceOf`). A case id alone is public, so
    ///         a commitment to it alone could be made by anyone for every listing before any proof exists; one bound to
    ///         the evidence can only be made by whoever holds the proof.
    function commitment(bytes32 key, address submitter, bytes32 evidence) public pure returns (bytes32) {
        return keccak256(abi.encode(key, submitter, evidence));
    }

    /// @notice The evidence of a fraud proof (R6.15 (a)): the two signatures, in the order `reveal` takes them.
    function evidenceOf(bytes calldata sigA, bytes calldata sigB) public pure returns (bytes32) {
        return keccak256(abi.encode(sigA, sigB));
    }

    /// @notice The evidence of a leak proof (R6.15 (b)): its public values and the system's proof of them.
    function leakEvidenceOf(bytes calldata publicValues, bytes calldata proof) public pure returns (bytes32) {
        return keccak256(abi.encode(publicValues, proof));
    }

    /// @notice The evidence of a skill-calls-a-site proof (R6.15 (c)): the byte the request's address is at.
    function skillEvidenceOf(uint256 at) public pure returns (bytes32) {
        return keccak256(abi.encode(at));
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
        bytes32 da = L.digest(a);
        bytes32 db = L.digest(b);
        bytes32 pair = pairOf(da, db);
        Commit memory c = commits[commitment(pair, msg.sender, evidenceOf(sigA, sigB))];
        uint64 now_ = _epoch();
        bool committed = _stands(c, now_);
        uint64 at = committed ? c.epoch : now_;
        // Signed by the identity's wallet or a key it granted: a fraud a granted key signed is the wallet's (R6.15). An
        // identity moved on since leaves the wallet it was credited to answering for what that wallet signed (R6.21).
        address w = _ownerNow(L, a.agentId);
        if (!_both(w, da, sigA, db, sigB, at)) {
            (w,,,) = s.entry(L.entryIdOf(a.contentId));
            if (!_both(w, da, sigA, db, sigB, at)) {
                (w,,,) = s.entry(L.entryIdOf(b.contentId));
                if (!_both(w, da, sigA, db, sigB, at)) revert BadSignature();
            }
        }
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

    /// @dev The wallet that holds an identity now: zero for one burned or never made, so a proof can still name the
    ///      wallet it was credited to.
    function _ownerNow(Listings L, string calldata agentId) private view returns (address w) {
        try L.walletOf(agentId) returns (address o) {
            w = o;
        } catch {}
    }

    /// @dev Whether both signatures are evidence against `w`.
    function _both(address w, bytes32 da, bytes calldata sigA, bytes32 db, bytes calldata sigB, uint64 at)
        private
        view
        returns (bool)
    {
        return w != address(0) && _evidence(w, da, sigA, at) && _evidence(w, db, sigB, at);
    }

    /// @notice The case id of a leak of the body whose SHA-256 is `digest`.
    function leakOf(bytes32 digest) public pure returns (bytes32) {
        return keccak256(abi.encode("unbrowse/leak", digest));
    }

    /// @notice Reveals a proof that the body listing `l` names leaks a credential (R6.15 (b)). `publicValues` are the
    ///         leak program's, `abi.encode(bytes32 digest, uint32 k, uint32 v)`, and `proof` the system's proof of them.
    ///         `l`, signed by the key that speaks for its identity, ties the digest to its contributor: its content id
    ///         must be `sha256:` and the digest in lowercase hex. The first reveal forfeits the leaker's bond and takes
    ///         the entry down; a later one, while the case is open, may name an earlier commitment.
    function revealLeak(
        Listings.Listing calldata l,
        bytes calldata sig,
        bytes calldata publicValues,
        bytes calldata proof
    ) external {
        (bytes32 digest, uint32 k, uint32 v) = abi.decode(publicValues, (bytes32, uint32, uint32));
        if (v != DETECTOR || k == 0 || keccak256(bytes(l.contentId)) != keccak256(_contentId(digest))) {
            revert NotThisLeak();
        }
        verifier.verifyProof(leakProgram, publicValues, proof);
        (address w, bytes32 entry, bytes32 domainHash, bool opened, bool committed) = _forfeitAlone(leakOf(digest), leakEvidenceOf(publicValues, proof), l, sig);
        if (opened) emit Leaked(digest, entry, domainHash, w, k, v, msg.sender, committed);
    }

    /// @dev What a leak proof (R6.15 (b)) and a skill-calls-a-site proof (R6.15 (c)) share, under the case `key`: `l`,
    ///      signed by its identity's wallet or a key the wallet granted (`signedFor`), ties the body to its contributor,
    ///      whose entry for it must be credited and live; the commitment and reveal of R6.16; and the penalty: the
    ///      contributor's own bond and claims still vesting forfeited, its entries on the route taken down, the reporter
    ///      paid 25% of the bond at `close`, no backer reached and nobody marked (`RouteStakes.forfeitLeak`). A later
    ///      reveal while the case is open may name an earlier commitment.
    function _forfeitAlone(bytes32 key, bytes32 evidence, Listings.Listing calldata l, bytes calldata sig)
        private
        returns (address w, bytes32 entry, bytes32 domainHash, bool opened, bool committed)
    {
        LeanSettlement s = stakes.settlement();
        Listings L = s.listings();
        Commit memory c = commits[commitment(key, msg.sender, evidence)];
        uint64 now_ = _epoch();
        committed = _stands(c, now_);
        uint64 at = committed ? c.epoch : now_;
        bytes32 d = L.digest(l);
        // As `reveal`: an identity moved on since leaves the wallet the body is credited to answering for it (R6.21).
        w = _ownerNow(L, l.agentId);
        if (w == address(0) || !_evidence(w, d, sig, at)) {
            (w,,,) = s.entry(L.entryIdOf(l.contentId));
            if (w == address(0) || !_evidence(w, d, sig, at)) revert BadSignature();
        }
        Case storage C = cases[key];
        if (C.fraudster == address(0)) {
            bytes32 route = L.routeKeyOf(l.routeId);
            // Every entry is credited from the signed listing its first claim showed (R2.18): the body's own.
            entry = _theirEntry(s, w, route, L.entryIdOf(l.contentId));
            if (entry == 0) revert NotTheirEntry();
            uint256 own = stakes.forfeitLeak(w, route, entry);
            C.fraudster = w;
            C.opened = now_;
            C.route = route;
            C.share = uint128(own * REPORTER_BPS / 10_000);
            C.since = committed ? c.blockNumber : uint64(block.number);
            if (committed) C.reporter = msg.sender;
            (, domainHash,,) = s.entry(entry);
            opened = true;
        } else {
            if (C.closed) revert Closed_();
            if (committed && (C.reporter == address(0) || c.blockNumber < C.since)) {
                C.reporter = msg.sender;
                C.since = c.blockNumber;
            }
        }
    }

    /// @dev `sha256:` and `digest` in lowercase hex: a content identifier as the node writes one (R2.5).
    function _contentId(bytes32 digest) private pure returns (bytes memory out) {
        out = new bytes(71);
        bytes memory hexits = "0123456789abcdef";
        out[0] = "s";
        out[1] = "h";
        out[2] = "a";
        out[3] = "2";
        out[4] = "5";
        out[5] = "6";
        out[6] = ":";
        for (uint256 i; i < 32; ++i) {
            out[7 + 2 * i] = hexits[uint8(digest[i]) >> 4];
            out[8 + 2 * i] = hexits[uint8(digest[i]) & 15];
        }
    }

    /// @dev `id` when it is an entry credited to `w` on `route`, live or `w` not yet convicted; else zero.
    function _theirEntry(LeanSettlement s, address w, bytes32 route, bytes32 id) private view returns (bytes32) {
        (address c,,, bool live) = s.entry(id);
        if (c != w || s.entryRoute(id) != route) return 0;
        if (!live && stakes.frauds(w) != 0) return 0;
        return id;
    }

    /// @notice Whether `sig` over `digest` speaks for `wallet` (R2.14, spec §76.2 item 1): the wallet's own signature (an
    ///         EOA's, or ERC-1271 for one with code), or one by an agent key the wallet granted in Settlement
    ///         (`authorizeAgent`), so several nodes under one wallet list for its one identity. With `live`, the grant
    ///         must be authorised, unexpired and unrevoked now, as a listing's first claim requires; without it, any
    ///         grant the wallet ever made, as a fraud proof requires (R6.15: a fraud a granted key signed is the
    ///         wallet's, and revoking the key afterwards doesn't undo it).
    function signedFor(address wallet, bytes32 digest_, bytes calldata sig, bool live) public view returns (bool) {
        if (SignatureChecker.isValidSignatureNow(wallet, digest_, sig)) return true;
        (address k, ECDSA.RecoverError err,) = ECDSA.tryRecover(digest_, sig);
        if (err != ECDSA.RecoverError.NoError) return false;
        (uint256 cap, uint64 expiry, bool revoked,) = stakes.settlement().agentOf(wallet, k);
        if (cap == 0) return false;
        return !live || (!revoked && (expiry == 0 || expiry > block.timestamp));
    }

    /// @notice The key `pinned` keeps `sig` over `digest_` for `wallet` under.
    function pinKey(address wallet, bytes32 digest_, bytes calldata sig) public pure returns (bytes32) {
        return keccak256(abi.encode(wallet, digest_, keccak256(sig)));
    }

    /// @notice Records that `sig` over `digest_` speaks for `wallet` now (`signedFor`, live), so it stays evidence
    ///         against the wallet whatever the wallet's key or code does later (R-3). Anyone may: a reporter that holds
    ///         a smart account's conflicting listing pins it, after its commitment, before the account can rotate.
    ///         Listings pins every listing it credits to a wallet with code.
    function pin(address wallet, bytes32 digest_, bytes calldata sig) external {
        if (!signedFor(wallet, digest_, sig, true)) revert BadSignature();
        pinned[pinKey(wallet, digest_, sig)] = true;
        emit Pinned(wallet, digest_);
    }

    /// @dev Whether `sig` over `digest_` is evidence against `wallet` in a proof whose commitment (or reveal, if none)
    ///      was in epoch `at` (R6.15): pinned while it was valid; valid for the wallet now (an EOA's, or ERC-1271); by
    ///      the wallet's own key, whatever code it has since delegated to (EIP-7702); or by a key the wallet granted,
    ///      unrevoked and unexpired at `at`. A key revoked before anyone committed to a proof can't frame the wallet
    ///      with what it signs after (R-7); a fraud signed before the revocation is caught by a commitment made then.
    function _evidence(address wallet, bytes32 digest_, bytes calldata sig, uint64 at) private view returns (bool) {
        if (pinned[pinKey(wallet, digest_, sig)] || SignatureChecker.isValidSignatureNow(wallet, digest_, sig)) {
            return true;
        }
        (address k, ECDSA.RecoverError err,) = ECDSA.tryRecover(digest_, sig);
        if (err != ECDSA.RecoverError.NoError) return false;
        if (k == wallet) return true;
        LeanSettlement s = stakes.settlement();
        (uint256 cap, uint64 expiry,,) = s.agentOf(wallet, k);
        if (cap == 0) return false;
        uint64 r = s.revokedAt(wallet, k);
        return (r == 0 || at < r) && (expiry == 0 || expiry > uint256(at) * stakes.epochLength());
    }

    /// @dev The least a line pays for it to be a check: `MIN_CHECK_CENTS` in USDC's units.
    function _minCheck(LeanSettlement s) private view returns (uint256) {
        uint8 d = IERC20Metadata(address(s.usdc())).decimals();
        return d < 2 ? MIN_CHECK_CENTS : MIN_CHECK_CENTS * 10 ** (d - 2);
    }

    // ─────────────────────────────────────────────────────────────── a skill that calls a website (R6.15 (c))

    event SkillCallsSite(bytes32 indexed digest, bytes32 indexed entry, address indexed author, address by, uint256 at);

    /// @notice The case id of a skill, the body whose SHA-256 is `digest`, found calling a website: what a prover
    ///         commits to (`commitment(skillOf(digest), prover, skillEvidenceOf(at))`) before it reveals.
    function skillOf(bytes32 digest) public pure returns (bytes32) {
        return keccak256(abi.encode("unbrowse/skill-calls-site", digest));
    }

    /// @notice Proves that a skill calls a website (R6.15 (c), spec §76.2 item 7). A skill is a listing that names no
    ///         site, so its lines pay no site's escrow (R4.13); one whose body sends a request to a site takes the site's
    ///         share. The proof is the body itself: its SHA-256 is the content identifier `l` names, and at byte `at` it
    ///         holds a request's address, a field `"endpoint":"http` or `"url":"http` as the node writes a route's
    ///         canonical body (`recipe.rs`). Clients run only canonical bodies (`recipe::verify_body`), so a body that
    ///         hides the field behind escapes is never run. `l` must be a skill's listing (no site). The commitment, the
    ///         reveal and the penalty are a leak proof's (`_forfeitAlone`): the author's bond, its entries on the route
    ///         taken down, the reporter's 25% at `close`, and no backer reached.
    function revealSkill(Listings.Listing calldata l, bytes calldata sig, bytes calldata body, uint256 at) external {
        bytes32 digest = sha256(body);
        if (bytes(l.site).length != 0 || keccak256(bytes(l.contentId)) != keccak256(_contentId(digest))) {
            revert NotThisEntry();
        }
        if (!_holds(body, at, '"endpoint":"http') && !_holds(body, at, '"url":"http')) revert NotConflicting();
        (address w, bytes32 entry,, bool opened,) = _forfeitAlone(skillOf(digest), skillEvidenceOf(at), l, sig);
        if (opened) emit SkillCallsSite(digest, entry, w, msg.sender, at);
    }

    /// @dev Whether `body` holds `what` at byte `at`.
    function _holds(bytes calldata body, uint256 at, bytes memory what) private pure returns (bool) {
        if (at + what.length > body.length) return false;
        return keccak256(body[at:at + what.length]) == keccak256(what);
    }

    // ─────────────────────────────────────────────────────────────── checks from a fresh payer (§73.5 item 5)

    /// @notice What a staker signs (EIP-191) to link payer wallet `payer` to itself for checks. It names the route
    ///         stakes' address, so the digest is the one it was when RouteStakes held it.
    function payerDigest(address staker, address payer) public view returns (bytes32) {
        bytes32 h = keccak256(abi.encode("unbrowse/check-payer", block.chainid, address(stakes), staker, payer));
        return keccak256(abi.encodePacked("\x19Ethereum Signed Message:\n32", h));
    }

    /// @notice A check (R6.29): the payer, the caller, claims its own passed line, which pays the payees exactly as any
    ///         claim does, and the line checks the line's route for `staker`, whose signature over the payer
    ///         (`payerDigest`) links the two only now, so the payer may be a fresh wallet (§73.5 item 5). The
    ///         claim carries the entry's signed listing `listing`, its contributor's signature and its terms in full:
    ///         the line counts only if it pays another identity's entry at least the price those terms list
    ///         (`Listings.listedPrice`, §73.5 item 2). This lives here, not in RouteStakes, only for room under EIP-170.
    function check(
        LeanSettlement.Voucher calldata v,
        bytes calldata agentSig,
        LeanSettlement.Line calldata l,
        bytes32[] calldata proof,
        address staker,
        bytes calldata stakerSig,
        Listings.Listing calldata listing,
        bytes calldata listingSig,
        bytes calldata terms
    ) external {
        // A line paid from a wallet's deposit is that wallet's check, whichever key it granted signed the voucher, and
        // anyone may submit it: nothing links the line to another staker (spec §76.2 item 2). A check for another
        // staker is linked only by the payer, who sends it, carrying the staker's signature (§73.5 item 5).
        if (staker != v.payer) {
            if (msg.sender != v.payer) revert NotThePayer();
            if (!SignatureChecker.isValidSignatureNow(staker, payerDigest(staker, v.payer), stakerSig)) {
                revert BadSignature();
            }
        }
        LeanSettlement s = stakes.settlement();
        (address contributor, bytes32 domainHash,,) = s.entry(l.entryId);
        uint256 price = listedPrice(l.entryId, listing, listingSig, terms);
        // A failed line is never a check (R6.27), nor a skill's line: a skill is no route (R4.10).
        if (
            contributor == staker || contributor == v.payer || l.amount < price || l.amount < _minCheck(s) || !l.passed
                || domainHash == 0
        ) revert NotACheck();
        LeanSettlement.Voucher[] memory vs = new LeanSettlement.Voucher[](1);
        bytes[] memory sigs = new bytes[](1);
        LeanSettlement.Line[] memory ls = new LeanSettlement.Line[](1);
        bytes32[][] memory ps = new bytes32[][](1);
        (vs[0], sigs[0], ls[0], ps[0]) = (v, agentSig, l, proof);
        s.claimBatch(vs, sigs, ls, ps);
        stakes.checkFor(s.entryRoute(l.entryId), staker, l.entryId, v.payer);
    }

    /// @notice The checks of a `Listings.showAndClaim` that has just claimed `lines` (R6.27, R6.29), called by Listings
    ///         alone with that call's own arguments. A line on the entry a listing shown is for, whose terms are given
    ///         and list a price, paid by another identity at least that price, checks the line's route for its payer.
    ///         Terms that aren't the entry's signed listing's, or list no price, check nothing.
    function showChecks(
        Listings.Shown[] calldata shown,
        bytes[] calldata terms,
        LeanSettlement.Voucher[] calldata vs,
        bytes[] calldata,
        LeanSettlement.Line[] calldata lines,
        bytes32[][] calldata
    ) external {
        LeanSettlement s = stakes.settlement();
        Listings L = s.listings();
        if (msg.sender != address(L)) revert NotThePayer();
        for (uint256 i; i < shown.length; ++i) {
            if (terms[i].length == 0) continue;
            Listings.Listing calldata l = shown[i].listing;
            bytes32 id = L.entryIdOf(l.contentId);
            if (_priced(id, l, shown[i].sig, terms[i]) != 3) continue;
            (bool ok, uint256 price) = _price(terms[i]);
            if (!ok) continue;
            uint256 least = _minCheck(s);
            if (price < least) price = least;
            (address c, bytes32 domainHash,,) = s.entry(id);
            if (domainHash == 0) continue; // a skill's entry: its lines check no route (R4.10)
            bytes32 route = s.entryRoute(id);
            for (uint256 j; j < lines.length; ++j) {
                address p = vs[j].payer;
                if (
                    lines[j].entryId == id && lines[j].passed && p != c && lines[j].amount >= price
                ) {
                    stakes.checkFor(route, p, id, p);
                }
            }
        }
    }

    // ─────────────────────────────────────────────────────────────── the listed price (R6.29, §73.5 item 2)

    /// @notice The price `entryId`'s signed listing `l` lists, read from its terms in full, `terms`: the canonical bytes
    ///         the listing's `terms` hash commits to (`unbrowse-node/app/src/listing.rs`, `SignedListing::terms_hash`).
    ///         The listing must be the entry's: of its content (an entry credited from a listing), or of the route an
    ///         entry `listEntry` made is for, and signed by the entry's contributor. A copy signed by anyone else, or
    ///         terms that aren't the ones signed, are refused, so a check can't name a cheaper price than the listed one.
    function listedPrice(bytes32 entryId, Listings.Listing calldata l, bytes calldata sig, bytes calldata terms)
        public
        view
        returns (uint256)
    {
        uint256 kind = _priced(entryId, l, sig, terms);
        if (kind == 0) revert NotThisEntry();
        if (kind == 1) revert BadTerms();
        if (kind == 2) revert BadSignature();
        return priceOf(terms);
    }

    /// @dev 3 when `l` is `entryId`'s listing, signed by its contributor, with `terms` its terms; else why not: 0 the
    ///      listing is for another entry, 1 the terms aren't the ones signed, 2 the signature isn't the contributor's.
    function _priced(bytes32 entryId, Listings.Listing calldata l, bytes calldata sig, bytes calldata terms)
        private
        view
        returns (uint256)
    {
        LeanSettlement s = stakes.settlement();
        Listings L = s.listings();
        if (L.entryIdOf(l.contentId) != entryId && L.routeKeyOf(l.routeId) != entryId) return 0;
        if (keccak256(terms) != l.terms) return 1;
        (address c,,,) = s.entry(entryId);
        if (c == address(0) || L.walletOf(l.agentId) != c || !signedFor(c, L.digest(l), sig, false)) {
            return 2;
        }
        return 3;
    }

    /// @notice The price a listing's terms list, in USDC's smallest unit. Terms are canonical JSON: keys sorted, no space,
    ///         strings escaped as serde_json writes them. So they start with the description, a string, and the price
    ///         object comes next, its first key `amount`, a decimal string, then `currency`, which must be USDC:
    ///         `{"description":"…","price":{"amount":"1000","currency":"USDC",…},…}`. A listing whose terms name no
    ///         amount lists no price a check can be held to, and is refused.
    function priceOf(bytes calldata t) public pure returns (uint256 p) {
        bool ok;
        (ok, p) = _price(t);
        if (!ok) revert BadTerms();
    }

    function _price(bytes calldata t) private pure returns (bool, uint256 p) {
        uint256 n = t.length;
        if (n < 16 || bytes16(t[:16]) != bytes16('{"description":"')) return (false, 0);
        // The description's closing quote: inside a string every quote and backslash is escaped by a backslash.
        uint256 i = 16;
        while (true) {
            if (i >= n) return (false, 0);
            bytes1 c = t[i];
            if (c == '"') break;
            i += c == "\\" ? 2 : 1;
        }
        if (i + 21 > n || bytes21(t[i:i + 21]) != bytes21('","price":{"amount":"')) return (false, 0);
        i += 21;
        uint256 j = i;
        while (j < n && t[j] >= "0" && t[j] <= "9" && j - i < 39) {
            p = p * 10 + (uint8(t[j]) - 48);
            ++j;
        }
        // One written form: digits only, no leading zero, small enough not to overflow.
        if (j == i || j - i > 38 || (t[i] == "0" && j - i > 1)) return (false, 0);
        if (j + 19 > n || bytes19(t[j:j + 19]) != bytes19('","currency":"USDC"')) return (false, 0);
        return (true, p);
    }

    // ─────────────────────────────────────────────────────────────── the vote (R6.34)

    /// @notice Whether `juror` may vote on case `pair` now, its own stake read on `routes`, strictly ascending: the
    ///         routes its stake has counted on throughout (R6.34).
    function isJuror(bytes32 pair, address juror, bytes32[] calldata routes) public view returns (bool) {
        uint256 held = _held(juror, routes);
        return held != 0 && held >= jurorStake && _disinterested(cases[pair], juror);
    }

    /// @dev Whether `juror` stands apart from case `C` now (R6.34): it isn't the fraudster, hasn't left, holds no mark, has
    ///      served enough payers, and has no live entry and no stake, cooling or frozen on the route. Read at the commit
    ///      and again at the reveal: a vote is counted as the voter stands when it counts, and a wallet that took a side
    ///      on the route after it committed is no juror of it. Only the stake a juror held throughout needs the routes
    ///      it names, so the reveal needs none.
    function _disinterested(Case storage C, address juror) private view returns (bool) {
        // A leak case (no proof on the route) has no vote: it takes no backer's stake to spare.
        if (C.fraudster == address(0) || C.proof == 0 || juror == C.fraudster) return false;
        LeanSettlement s = stakes.settlement();
        (,,,, bool left) = s.bondOf(juror);
        if (left || s.entriesOn(juror, C.route) != 0) return false;
        if (stakes.marked(juror) || stakes.payersOf(juror) < JUROR_PAYERS) return false;
        (uint256 staked,,) = stakes.stakeOf(C.route, juror);
        (,, uint256 cool,) = stakes.checkOf(C.route, juror);
        (uint256 frozen,, bool pending) = stakes.frozenOf(C.route, C.proof, juror);
        return staked == 0 && cool == 0 && frozen == 0 && !pending;
    }

    /// @dev `juror`'s own stake that has counted in every epoch of the last `JUROR_EPOCHS` on `routes`, which must be
    ///      strictly ascending so none counts twice, summed (R6.34).
    function _held(address juror, bytes32[] calldata routes) private view returns (uint256 held) {
        bytes32 last;
        for (uint256 i; i < routes.length; ++i) {
            bytes32 r = routes[i];
            if (i != 0 && r <= last) return 0;
            last = r;
            held += stakes.heldOn(r, juror, JUROR_EPOCHS);
        }
    }

    /// @notice What a juror commits to: its vote, a salt, and itself.
    function voteCommitment(bytes32 pair, bool accidental, bytes32 salt, address juror) public pure returns (bytes32) {
        return keccak256(abi.encode(pair, accidental, salt, juror));
    }

    /// @notice Commits a vote, in the first VOTE_EPOCHS − 1 epochs of the case, the caller's juror stake read on
    ///         `routes` (`isJuror`).
    function commitVote(bytes32 pair, bytes32 c, bytes32[] calldata routes) external {
        Case storage C = cases[pair];
        if (C.fraudster == address(0)) revert NoCase();
        if (_epoch() >= C.opened + VOTE_EPOCHS - 1) revert Closed_();
        if (!isJuror(pair, msg.sender, routes) || voteCommits[pair][msg.sender] != 0) revert NotAJuror();
        voteCommits[pair][msg.sender] = c;
        emit VoteCommitted(pair, msg.sender);
    }

    /// @notice Reveals a committed vote, in the last epoch of the vote.
    function revealVote(bytes32 pair, bool accidental, bytes32 salt) external {
        Case storage C = cases[pair];
        uint64 now_ = _epoch();
        if (now_ < C.opened + VOTE_EPOCHS - 1) revert TooEarly();
        if (now_ >= C.opened + VOTE_EPOCHS || C.decided) revert Closed_();
        if (voted[pair][msg.sender] || voteCommits[pair][msg.sender] != voteCommitment(pair, accidental, salt, msg.sender)) {
            revert BadVote();
        }
        if (!_disinterested(C, msg.sender)) revert NotAJuror();
        voted[pair][msg.sender] = true;
        C.votes += 1;
        if (accidental) C.accidental += 1;
        emit VoteRevealed(pair, msg.sender, accidental);
    }

    /// @notice Closes case `pair`, anyone may, in up to two steps. Once its vote is over (`VOTE_EPOCHS`), decides
    ///         whether the backers its proof froze are spared. Once no commitment earlier than the earliest revealed can
    ///         still be revealed (`VEST_EPOCHS` after the first reveal, R6.16), pays the reporter's share to the earliest
    ///         commitment revealed, or burns it; until then a later reveal may still name an earlier commitment. A mark
    ///         spares only against the earliest commitment revealed (§73.5 item 4), so a decision that rests on the mark
    ///         alone waits for that too: an earlier one revealed after it would have stood the burn.
    function close(bytes32 pair) external {
        Case storage C = cases[pair];
        if (C.fraudster == address(0)) revert NoCase();
        if (C.closed) revert Closed_();
        uint64 now_ = _epoch();
        if (now_ < C.opened + VOTE_EPOCHS) revert TooEarly();
        bool spared;
        if (!C.decided) {
            uint64 broken = brokenAt[C.broken];
            bool byVote = C.votes >= QUORUM && 2 * uint256(C.accidental) > C.votes;
            bool byMark = broken != 0 && broken < C.since;
            if (byMark && !byVote && now_ <= C.opened + VEST_EPOCHS) return;
            C.decided = true;
            spared = byMark || byVote;
            if (C.proof != 0) stakes.decide(C.route, C.proof, spared);
            emit Decided(pair, spared);
        }
        // A commitment made by the first reveal's epoch may be revealed through `VEST_EPOCHS` after it (`_stands`).
        if (now_ <= C.opened + VEST_EPOCHS) return;
        C.closed = true;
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
        emit Closed(pair, C.reporter, share);
    }
}
