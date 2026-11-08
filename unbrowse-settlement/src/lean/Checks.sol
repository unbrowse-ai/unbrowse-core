// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20Metadata} from "@openzeppelin/contracts/token/ERC20/extensions/IERC20Metadata.sol";
import {SignatureChecker} from "@openzeppelin/contracts/utils/cryptography/SignatureChecker.sol";
import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";
import {RouteStakes} from "./RouteStakes.sol";
import {LeanSettlement} from "./LeanSettlement.sol";
import {Listings} from "./Listings.sol";

/// @title Checks: a payer's check of a route, at the entry's listed price (R6.27, R6.29; spec §73.5 items 2 and 5)
/// @notice Stake on a route counts once its wallet has checked the route (R6.27). A contributor checks it by serving a
///         line another identity paid (`RouteStakes.line`). A payer checks it here, by a line it paid another
///         identity's entry at least the price that entry's signed listing lists (§73.5 item 2), read from the
///         listing's terms in full:
///
///         - `check`: the payer claims its own line, carrying the listing and the signature of the staker it checks for,
///           which links a fresh payer wallet to the staker only at the claim (§73.5 item 5);
///         - `showChecks`: the checks of a `Listings.showAndClaim`, for its payers.
///
///         It also says whose signature speaks for a wallet (`signedFor`), for Listings. It held these rules beside the
///         fraud court until there was no fraud (Lewis, 8 November 2026); the digests keep the shape they had.
/// @dev   Made by RouteStakes in its constructor, and the only caller of its `checkFor`. No owner, no admin, no funds.
contract Checks {
    RouteStakes public immutable stakes;

    /// @notice The least a line pays for it to be a check, in cents of USDC (audit R-8): a listing may price its route at
    ///         dust, but a line under a cent checks nothing.
    uint256 public constant MIN_CHECK_CENTS = 1;

    error NotThePayer();
    error BadSignature();
    error NotACheck();
    error NotThisEntry();
    error BadTerms();

    constructor(RouteStakes stakes_) {
        stakes = stakes_;
    }

    /// @notice What a staker signs (EIP-191) to link payer wallet `payer` to itself for checks. It names the route
    ///         stakes' address, so the digest is the one it was when RouteStakes held it.
    function payerDigest(address staker, address payer) public view returns (bytes32) {
        bytes32 h = keccak256(abi.encode("unbrowse/check-payer", block.chainid, address(stakes), staker, payer));
        return keccak256(abi.encodePacked("\x19Ethereum Signed Message:\n32", h));
    }

    /// @notice A check (R6.29): the payer, the caller, claims its own passed line, which pays the payees exactly as any
    ///         claim does, and the line checks the line's route for `staker`, whose signature over the payer
    ///         (`payerDigest`) links the two only now, so the payer may be a fresh wallet (§73.5 item 5). The claim
    ///         carries the entry's signed listing `listing`, its contributor's signature and its terms in full: the line
    ///         counts only if it pays another identity's entry at least the price those terms list (`listedPrice`).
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
        // anyone may submit it. A check for another staker is linked only by the payer, who sends it, carrying the
        // staker's signature (§73.5 item 5).
        if (staker != v.payer) {
            if (msg.sender != v.payer) revert NotThePayer();
            if (!SignatureChecker.isValidSignatureNow(staker, payerDigest(staker, v.payer), stakerSig)) {
                revert BadSignature();
            }
        }
        LeanSettlement s = stakes.settlement();
        (address contributor,,,) = s.entry(l.entryId);
        uint256 price = listedPrice(l.entryId, listing, listingSig, terms);
        // A failed line is never a check (R6.27).
        if (contributor == staker || contributor == v.payer || l.amount < price || l.amount < _minCheck(s) || !l.passed) {
            revert NotACheck();
        }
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
            (address c,,,) = s.entry(id);
            bytes32 route = s.entryRoute(id);
            for (uint256 j; j < lines.length; ++j) {
                address p = vs[j].payer;
                if (lines[j].entryId == id && lines[j].passed && p != c && lines[j].amount >= price) {
                    stakes.checkFor(route, p, id, p);
                }
            }
        }
    }

    /// @notice The price `entryId`'s signed listing `l` lists, read from its terms in full, `terms`: the canonical bytes
    ///         the listing's `terms` hash commits to (`unbrowse-node/app/src/listing.rs`, `SignedListing::terms_hash`).
    ///         The listing must be the entry's: of its content, or of the route an entry `listEntry` made is for, and
    ///         signed by the entry's contributor. A copy signed by anyone else, or terms that aren't the ones signed, are
    ///         refused, so a check can't name a cheaper price than the listed one.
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

    /// @notice Whether `sig` over `digest` speaks for `wallet` (R2.14, spec §76.2 item 1): the wallet's own signature (an
    ///         EOA's, or ERC-1271 for one with code), or one by an agent key the wallet granted in Settlement
    ///         (`authorizeAgent`), so several nodes under one wallet list for its one identity. With `live`, the grant
    ///         must be authorised, unexpired and unrevoked now, as a listing's first claim requires; without it, any
    ///         grant the wallet ever made, as reading the price of a listing already credited does.
    function signedFor(address wallet, bytes32 digest_, bytes calldata sig, bool live) public view returns (bool) {
        if (SignatureChecker.isValidSignatureNow(wallet, digest_, sig)) return true;
        (address k, ECDSA.RecoverError err,) = ECDSA.tryRecover(digest_, sig);
        if (err != ECDSA.RecoverError.NoError) return false;
        (uint256 cap, uint64 expiry, bool revoked,) = stakes.settlement().agentOf(wallet, k);
        if (cap == 0) return false;
        return !live || (!revoked && (expiry == 0 || expiry > block.timestamp));
    }

    /// @dev The least a line pays for it to be a check: `MIN_CHECK_CENTS` in USDC's units.
    function _minCheck(LeanSettlement s) private view returns (uint256) {
        uint8 d = IERC20Metadata(address(s.usdc())).decimals();
        return d < 2 ? MIN_CHECK_CENTS : MIN_CHECK_CENTS * 10 ** (d - 2);
    }
}
