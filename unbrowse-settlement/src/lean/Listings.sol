// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {IERC20Metadata} from "@openzeppelin/contracts/token/ERC20/extensions/IERC20Metadata.sol";
import {LeanSettlement} from "./LeanSettlement.sol";
import {ListingTerms} from "./ListingTerms.sol";
import {FixedDNSSEC} from "./dnssec/FixedDNSSEC.sol";

/// @dev The one call this contract makes of an ERC-8004 IdentityRegistry: who holds an identity now.
interface IIdentityRegistry {
    function ownerOf(uint256 agentId) external view returns (address);
}

/// @title Listings learned at first claim (protocol R2.14 to R2.18, spec §70.1 item 4)
/// @notice A listing is a record its contributor signs and spreads between nodes; it is never written to the chain to
///         be listed. The chain holds only listing roots (`LeanSettlement.postRoot`, anyone, no bond). This contract
///         learns a listing when someone shows it: the listing, its contributor's signature and its place in a posted
///         root. It credits the listing's content to the contributor of the earliest listing shown for it (R2.18) and
///         tells Settlement, which pays that contributor from then on.
/// @dev   Settlement deploys this contract in its own constructor and is the only contract it credits. Whom an entry is
///         credited to, and for which site, is Settlement's entry, so a claim reads what it always did; where the
///         credited listing sits is kept here (`placeOf`). Settlement had no room left under the 24 KiB code limit
///         (EIP-170) for these checks.
///
///         The credited listing of a content id is the one in the root posted at the lowest block, ties broken by the
///         leaf's index in its root (R2.18). Roots are positional Merkle trees: a leaf's index is the path its proof
///         takes, so a proof shows where in its root a leaf sits, not only that it is there. A level with an odd node
///         pairs it with zero. Two roots posted in one block are ordered by leaf index alone: the spec orders leaves
///         within a root and says nothing of two roots in one block, which a copier can't arrange (it learns a listing
///         only after its root is posted, R2.19).
///
///         A listing names its contributor by ERC-8004 `agentId`, in decimal; its signer must be that identity's owner
///         in the registry now. On a chain with no registry (a plain devnet) the `agentId` is the wallet itself, as
///         `0x` and forty hex digits. The signature is checked as an EOA's or, for an owner with code, as ERC-1271
///         (`ListingTerms.signedFor`), and a smart account's is pinned as it is credited (`pinned`).
///
///         Every listing names the site its route calls (`skills.none`): one that names none is refused (`NoSite`).
///         Checks are recorded by `CoinStakes.noteLine` on every counting line a claim pays, not here.
contract Listings {
    /// @notice A listing as the node signs it (`unbrowse-node/app/src/listing.rs`, `SignedListing`): EIP-712 typed data
    ///         under Settlement's own domain, so a listing's signature holds for one deployment on one chain, and is
    ///         never a voucher's. `site` is the host the route calls, whose escrow takes the site share; `terms` is the
    ///         hash of the terms' canonical bytes (description, response shape, price schedule).
    struct Listing {
        string routeId;
        string site;
        string contentId;
        string agentId;
        uint64 version;
        string supersedes;
        bytes32 terms;
    }

    /// @notice A listing as it is shown to the chain: with its contributor's signature, the root it is under, its leaf's
    ///         index in that root and the proof of it, sibling by sibling from the leaf up.
    struct Shown {
        Listing listing;
        bytes sig;
        bytes32 root;
        uint256 index;
        bytes32[] proof;
    }

    bytes32 public constant LISTING_TYPEHASH = keccak256(
        "Listing(string routeId,string site,string contentId,string agentId,uint64 version,string supersedes,bytes32 terms)"
    );
    bytes32 private constant DOMAIN_TYPEHASH =
        keccak256("EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)");
    /// @notice The deepest root a proof may climb: sixteen million leaves, so a leaf index fits Settlement's entry slot.
    uint256 public constant MAX_DEPTH = 24;

    LeanSettlement public immutable settlement;
    /// @notice The ERC-8004 IdentityRegistry whose owners sign listings; zero on a chain with none.
    IIdentityRegistry public immutable identity;

    /// @notice Where the listing an entry is credited to sits: the block its root was first posted in, and its leaf's
    ///         index in that root. A `rootBlock` of zero is none: the entry is unknown.
    struct Place {
        uint64 rootBlock;
        uint24 leaf;
        // The epoch, plus one, the content's window opened: at the first claim paying a use of its entry, or at the first
        // move of its credit to an earlier listing. Zero while neither has happened.
        uint64 since;
        // The version of the contributor's listing the entry's price was last read from: the credited listing's, or a
        // newer one's (`relist`). Only a later version prices the entry again, so an older listing is never replayed.
        uint64 version;
    }

    /// @notice Epochs after a content's window opens during which an earlier listing of it may still take the credit
    ///         (R2.18). After them the credit is final, so nobody holding a guessed root can take an entry once its
    ///         builder is established and earning on it. The window opens at the first claim that pays a use of the entry,
    ///         whichever way it is claimed (`creditPaid`), or when a contest first moves its credit. A `show` opens
    ///         nothing, because it costs nothing: a copier that shows a later copy before the original's first claim
    ///         never makes its credit final by waiting (2026-11-04 review, finding 7). A use somebody paid for does,
    ///         since the node shows a listing bare and claims the entry's lines plainly from then on, and a window only a
    ///         `showAndClaim` opened would stand open for good (audit 2026-11-06).
    uint64 public constant CREDIT_FINAL_EPOCHS = 7;

    mapping(bytes32 => Place) private _place;

    /// @notice Whole USDC of paid use, by payers other than the contributor's own party, that opens a content's window
    ///         (R2.18). The contributor sets its own fee, so a fee is no bar to it: a copier that set a fee of one unit
    ///         and paid it from a second wallet would start its own clock for nothing (Argus M21). This sum is the
    ///         protocol's, and a copier paying it to itself through a wallet the chain can't link loses at least the
    ///         burn's 5% of it, and the site's 30% unless it owns the site. A wallet the chain can't link still opens
    ///         the window at that price: the original's node contests within `CREDIT_FINAL_EPOCHS` of it.
    uint256 public constant CREDIT_OPEN_USDC = 5;

    /// @notice Paid use counted towards opening a content's window, in USDC's units, until it opens.
    mapping(bytes32 => uint256) public paidUse;
    /// @notice Signatures found valid for their wallet when pinned (`pin`), by `pinKey(wallet, digest, sig)`: a smart
    ///         account's listing stays its own when it later rotates its key or changes its ERC-1271 logic.
    mapping(bytes32 => bool) public pinned;

    /// @notice A content's credit was recorded, or moved to an earlier listing from `previous`.
    event Credited(
        bytes32 indexed entryId,
        address indexed contributor,
        bytes32 indexed root,
        uint64 rootBlock,
        uint24 leaf,
        address previous
    );
    /// @notice `sig` over `digest` was found valid for `wallet` and pinned.
    event Pinned(address indexed wallet, bytes32 indexed digest);
    /// @notice The contributor of `entryId` listed it anew, as `version`, at `price` (`relist`).
    event Relisted(bytes32 indexed entryId, address indexed contributor, uint64 version, uint256 price);

    error BadSignature();
    error BadProof();
    error NotPosted();
    error BadIdentity();
    error NotEarlier();
    error NotCredited();
    error LengthMismatch();
    error NoSite();
    error NotThisEntry();
    error BadTerms();
    error NotContributor();
    error NotNewer();

    constructor(LeanSettlement settlement_, IIdentityRegistry identity_) {
        settlement = settlement_;
        identity = identity_;
    }

    // ─────────────────────────────────────────────────────────────── crediting

    /// @notice Shows listings to the chain, and credits each listing's content to it when it is the earliest shown so
    ///         far (R2.18). A listing no earlier than the credited one changes nothing and is not checked, so a claim
    ///         that carries a listing someone already showed costs little and never fails for it, unless it is a newer
    ///         version of the credited contributor's own, which prices the entry anew (`_newer`). `terms` has one entry
    ///         per listing: the canonical bytes its `terms` hash commits to, whose price the entry takes when it is
    ///         credited (`LeanSettlement.creditEntry`).
    function show(Shown[] calldata shown, bytes[] calldata terms) external {
        if (terms.length != shown.length) revert LengthMismatch();
        for (uint256 i; i < shown.length; ++i) {
            _offer(shown[i], terms[i], false);
        }
    }

    /// @notice Moves a content's credit to an earlier listing of it (R2.18): one in a root posted at a lower block, or
    ///         at a lower index in the same block, within `CREDIT_FINAL_EPOCHS` of the content's window opening. Later
    ///         claims pay its contributor; claims already made stay paid. Anyone may call it. Reverts unless the content
    ///         is credited, the listing shown is earlier and the credit isn't final yet. `terms` are the listing's own
    ///         (`show`); a move to another contributor prices the entry at them from the next epoch.
    function correctCredit(Shown calldata shown, bytes calldata terms) external {
        _offer(shown, terms, true);
    }

    /// @notice Prices a credited entry anew from a newer listing of it by its contributor (R2.16: the contributor lists
    ///         again on new terms): the listing's price holds from the next epoch, and lines of this epoch and the last
    ///         keep the price they were signed at (`LeanSettlement.repriceEntry`). Anyone may show it; the listing must be
    ///         of the entry's content and site, signed by the entry's contributor, under a posted root, and of a later
    ///         version than the one the entry was last priced from, so an older listing is never replayed. Delisting and
    ///         listing again are `LeanSettlement`'s and change no price.
    ///         Known limit (audit K1-R1): the same newer listing shown instead (`show`, `showAndClaim`) also judges this
    ///         epoch and the last at the lower of its price and the one held, so whoever submits a contributor's cheaper
    ///         newer version, not the contributor, chooses whether it applies now or from the next epoch. Either way it
    ///         is only ever a price the contributor itself signed.
    function relist(Shown calldata x, bytes calldata terms) external {
        Listing calldata l = x.listing;
        bytes32 id = entryIdOf(l.contentId);
        Place storage p = _place[id];
        if (p.rootBlock == 0) revert NotCredited();
        if (l.version <= p.version) revert NotNewer();
        if (settlement.rootBlock(x.root) == 0) revert NotPosted();
        if (x.proof.length > MAX_DEPTH || x.index >> x.proof.length != 0) revert BadProof();
        (address c, bytes32 domainHash,,) = settlement.entry(id);
        address wallet = _signer(x);
        if (wallet != c) revert NotContributor();
        if (_site(l.site) != domainHash) revert NotThisEntry();
        uint256 price = _terms(l, terms);
        p.version = l.version;
        settlement.repriceEntry(id, price, false);
        emit Relisted(id, wallet, l.version, price);
    }

    /// @notice Only Settlement, at a claim of a counting line that uses entry `id` (R4.33): passed, paying at least the
    ///         entry's listed price for the voucher's epoch and at least one unit, and paid by a payer not of the
    ///         contributor's party (`LeanSettlement.controllerOf`). A line of nothing, or one a contributor pays itself,
    ///         starts no clock (external security review round 3, 2026-11-04). Such lines add up their `amount`, and the
    ///         content's window opens, if nothing has opened it, once they reach `CREDIT_OPEN_USDC` whole USDC: a sum the
    ///         copier doesn't set. Returns whether it is open now, so Settlement stops asking.
    function creditPaid(bytes32 id, uint256 amount) external returns (bool) {
        if (msg.sender != address(settlement)) revert NotCredited();
        Place storage p = _place[id];
        if (p.since == 0) {
            uint256 paid = paidUse[id] + amount;
            paidUse[id] = paid;
            if (paid < CREDIT_OPEN_USDC * 10 ** IERC20Metadata(address(settlement.usdc())).decimals()) return false;
            p.since = settlement.epoch() + 1;
        }
        return true;
    }

    /// @notice A first claim: credits the listings shown, then claims the lines (`LeanSettlement.claimBatch`), in one
    ///         transaction. Lines on contents already credited need no listing. `terms` has one entry per listing shown,
    ///         its own terms (`show`), whose price a newly credited entry takes.
    function showAndClaim(
        Shown[] calldata shown,
        bytes[] calldata terms,
        LeanSettlement.Voucher[] calldata vs,
        bytes[] calldata agentSigs,
        LeanSettlement.Line[] calldata lines,
        bytes32[][] calldata proofs
    ) external {
        if (terms.length != shown.length) revert LengthMismatch();
        for (uint256 i; i < shown.length; ++i) {
            _offer(shown[i], terms[i], false);
        }
        settlement.claimBatch(vs, agentSigs, lines, proofs);
    }

    /// @dev Credits `x`'s content to it if it is the earliest shown and the credit isn't final, at the price its terms
    ///      `t` list.
    function _offer(Shown calldata x, bytes calldata t, bool correcting) private {
        Listing calldata l = x.listing;
        bytes32 id = entryIdOf(l.contentId);
        uint64 at = settlement.rootBlock(x.root);
        if (at == 0) revert NotPosted();
        if (x.proof.length > MAX_DEPTH || x.index >> x.proof.length != 0) revert BadProof();
        uint24 leaf = uint24(x.index);
        // Where the credited listing sits; a block of zero is none, which any listing shown outranks.
        Place memory now_ = _place[id];
        uint64 e = settlement.epoch();
        bool earlier = now_.rootBlock == 0
            || ((at < now_.rootBlock || (at == now_.rootBlock && leaf < now_.leaf))
                && (now_.since == 0 || e < now_.since + CREDIT_FINAL_EPOCHS));
        if (!earlier) {
            if (correcting) revert NotEarlier();
            // A newer version of the credited contributor's own listing prices the entry anew (audit K1 F1), so an
            // older, dearer one somebody showed first doesn't keep the bar. Any other later listing changes nothing and
            // is not checked.
            if (l.version > now_.version) _newer(x, t, id);
            return;
        }
        (address previous,,,) = settlement.entry(id);
        if (correcting && previous == address(0)) revert NotCredited();
        address wallet = _signer(x);
        // The window opens once, at a paying claim or the first move; a chain of corrections never renews it.
        uint64 since = now_.since;
        if (since == 0 && now_.rootBlock != 0) since = e + 1;
        // The contributor already holding the entry keeps its price, and the latest version it was priced from: an
        // earlier listing of its own at an older version never takes it back to an older price, and one at a newer
        // version prices it as `_newer` does. Another contributor's listing brings its own (`creditEntry`).
        bool newer = l.version > now_.version;
        _place[id] = Place(at, leaf, since, previous == wallet && !newer ? now_.version : l.version);
        uint256 price = _terms(l, t);
        settlement.creditEntry(id, wallet, _site(l.site), price);
        if (previous == wallet && newer) settlement.repriceEntry(id, price, true);
        emit Credited(id, wallet, x.root, at, leaf, previous);
    }

    /// @dev `x`, a later listing of `id` than the credited one at a newer version than it was priced from, prices the
    ///      entry anew when it is its contributor's own, of its site, under its root, signed and on its own terms
    ///      (`LeanSettlement.repriceEntry`, `lower`): the new price from the next epoch, and the lower of the two for
    ///      this epoch and the last. A listing that is none of these, a copier's say, changes nothing and reverts
    ///      nothing, as a later listing never did.
    function _newer(Shown calldata x, bytes calldata t, bytes32 id) private {
        Listing calldata l = x.listing;
        if (keccak256(t) != l.terms || bytes(l.site).length == 0) return;
        bytes32 d = digest(l);
        if (rootOf(leafOf(d), x.index, x.proof) != x.root) return;
        (address c, bytes32 domainHash,,) = settlement.entry(id);
        address wallet;
        try this.walletOf(l.agentId) returns (address w) {
            wallet = w;
        } catch {
            return;
        }
        // The signature before the site, so a forged listing is turned away quietly whatever site it names: the site's
        // canonical form reverts on a malformed one (audit K1 re-check).
        if (wallet != c || !ListingTerms.signedFor(wallet, d, x.sig) || _site(l.site) != domainHash) return;
        if (wallet.code.length != 0) _pin(wallet, d, x.sig);
        (, uint256 price) = ListingTerms.price(t);
        _place[id].version = l.version;
        settlement.repriceEntry(id, price, true);
        emit Relisted(id, wallet, l.version, price);
    }

    /// @dev The wallet whose listing `x` is, once it is found to name a site, to sit in its root where it says and to be
    ///      signed by that wallet itself.
    function _signer(Shown calldata x) private returns (address wallet) {
        Listing calldata l = x.listing;
        // Every listing names the site its route calls (`skills.none`), whose escrow takes the site share.
        if (bytes(l.site).length == 0) revert NoSite();
        bytes32 d = digest(l);
        if (rootOf(leafOf(d), x.index, x.proof) != x.root) revert BadProof();
        wallet = walletOf(l.agentId);
        // The wallet's own signature, never a key it granted (R2.14, issue #184, `ListingTerms.signedFor`).
        if (!ListingTerms.signedFor(wallet, d, x.sig)) revert BadSignature();
        // A smart account's signature is pinned as it is credited, so a later key rotation can't void it.
        if (wallet.code.length != 0) _pin(wallet, d, x.sig);
    }

    /// @dev The escrow key of the site a listing names: its canonical domain, hashed.
    function _site(string calldata site) private view returns (bytes32) {
        return keccak256(FixedDNSSEC(settlement.dnssec()).canonicalDomain(site));
    }

    /// @notice Where the listing an entry is credited to sits, and whose it is (Settlement's entry). A `rootBlock` of
    ///         zero is none.
    function placeOf(bytes32 entryId) external view returns (address contributor, uint64 rootBlock, uint24 leaf) {
        (contributor,,,) = settlement.entry(entryId);
        Place memory p = _place[entryId];
        return (contributor, p.rootBlock, p.leaf);
    }

    // ─────────────────────────────────────────────────────────────── what a listing is, on chain

    /// @notice The entry id a content id is paid under: receipt lines name it.
    function entryIdOf(string calldata contentId) public pure returns (bytes32) {
        return keccak256(abi.encodePacked("unbrowse/content/", contentId));
    }

    /// @notice The EIP-712 digest a listing's contributor signs, under Settlement's domain.
    function digest(Listing calldata l) public view returns (bytes32) {
        bytes32 separator = keccak256(
            abi.encode(
                DOMAIN_TYPEHASH, keccak256("Unbrowse Settlement"), keccak256("1"), block.chainid, address(settlement)
            )
        );
        bytes32 structHash = keccak256(
            abi.encode(
                LISTING_TYPEHASH,
                keccak256(bytes(l.routeId)),
                keccak256(bytes(l.site)),
                keccak256(bytes(l.contentId)),
                keccak256(bytes(l.agentId)),
                l.version,
                keccak256(bytes(l.supersedes)),
                l.terms
            )
        );
        return keccak256(abi.encodePacked(hex"1901", separator, structHash));
    }

    /// @notice A listing's leaf in a root, from its digest: hashed twice, so no inner node of a tree is a leaf.
    function leafOf(bytes32 digest_) public pure returns (bytes32) {
        return keccak256(abi.encode(keccak256(abi.encode(digest_))));
    }

    /// @notice The root a positional proof climbs to from `leaf` at `index`: at each level the index's low bit says
    ///         whether the node is the left (0) or right (1) one of its pair.
    function rootOf(bytes32 leaf, uint256 index, bytes32[] calldata proof) public pure returns (bytes32 h) {
        h = leaf;
        for (uint256 i; i < proof.length; ++i) {
            bytes32 s = proof[i];
            h = index & 1 == 0 ? keccak256(abi.encodePacked(h, s)) : keccak256(abi.encodePacked(s, h));
            index >>= 1;
        }
    }

    /// @notice The wallet that speaks for an identity: its owner in the ERC-8004 registry, or, on a chain with none,
    ///         the identity itself, written as a wallet address.
    function walletOf(string calldata agentId) public view returns (address wallet) {
        bytes calldata b = bytes(agentId);
        if (address(identity) == address(0)) {
            if (b.length != 42 || b[0] != "0" || b[1] != "x") revert BadIdentity();
            uint160 a;
            for (uint256 i = 2; i < 42; ++i) {
                uint8 c = uint8(b[i]);
                uint8 v;
                if (c >= 48 && c <= 57) v = c - 48;
                else if (c >= 97 && c <= 102) v = c - 87;
                else if (c >= 65 && c <= 70) v = c - 55;
                else revert BadIdentity();
                a = (a << 4) | v;
            }
            wallet = address(a);
        } else {
            // A decimal number in its one written form: digits only, no leading zero.
            if (b.length == 0 || b.length > 77 || (b.length > 1 && b[0] == "0")) revert BadIdentity();
            uint256 id;
            for (uint256 i; i < b.length; ++i) {
                uint8 c = uint8(b[i]);
                if (c < 48 || c > 57) revert BadIdentity();
                id = id * 10 + (c - 48);
            }
            try identity.ownerOf(id) returns (address o) {
                wallet = o;
            } catch {
                revert BadIdentity();
            }
        }
        if (wallet == address(0)) revert BadIdentity();
    }

    // ─────────────────────────────────────────────────────────────── signatures and terms (`ListingTerms`)

    /// @notice Whether `sig` over `digest_` is `wallet`'s own (R2.14): an EOA's, or ERC-1271 for one with code. Never a
    ///         key the wallet granted (issue #184).
    function signedFor(address wallet, bytes32 digest_, bytes calldata sig) public view returns (bool) {
        return ListingTerms.signedFor(wallet, digest_, sig);
    }

    /// @notice The key `pinned` keeps `sig` over `digest_` for `wallet` under.
    function pinKey(address wallet, bytes32 digest_, bytes calldata sig) public pure returns (bytes32) {
        return ListingTerms.pinKey(wallet, digest_, sig);
    }

    /// @notice Records that `sig` over `digest_` speaks for `wallet` now (`signedFor`), so it stays the wallet's whatever
    ///         its key or code does later. Anyone may; every listing credited to a wallet with code is pinned.
    function pin(address wallet, bytes32 digest_, bytes calldata sig) external {
        if (!ListingTerms.signedFor(wallet, digest_, sig)) revert BadSignature();
        _pin(wallet, digest_, sig);
    }

    function _pin(address wallet, bytes32 digest_, bytes calldata sig) private {
        pinned[ListingTerms.pinKey(wallet, digest_, sig)] = true;
        emit Pinned(wallet, digest_);
    }

    /// @notice The price `entryId`'s signed listing `l` lists, read from its terms in full, `terms`: the canonical bytes
    ///         the listing's `terms` hash commits to (`unbrowse-node/app/src/listing.rs`, `SignedListing::terms_hash`).
    ///         The listing must be of the entry's content and signed by the entry's contributor; a copy signed by anyone
    ///         else, or terms that aren't the ones signed, are refused.
    function listedPrice(bytes32 entryId, Listing calldata l, bytes calldata sig, bytes calldata terms)
        external
        view
        returns (uint256)
    {
        if (entryIdOf(l.contentId) != entryId) revert NotThisEntry();
        if (keccak256(terms) != l.terms) revert BadTerms();
        (address c,,,) = settlement.entry(entryId);
        if (c == address(0) || walletOf(l.agentId) != c || !ListingTerms.signedFor(c, digest(l), sig)) {
            revert BadSignature();
        }
        return priceOf(terms);
    }

    /// @dev The price `l`'s terms `t` list: they must be the ones it signed. Terms that name no amount list none: the
    ///      entry's lines are then held to one unit (`LeanSettlement.priceAt`).
    function _terms(Listing calldata l, bytes calldata t) private pure returns (uint256 p) {
        if (keccak256(t) != l.terms) revert BadTerms();
        (, p) = ListingTerms.price(t);
    }

    /// @notice The version of its contributor's listing an entry's price was last read from (`relist`).
    function versionOf(bytes32 entryId) external view returns (uint64) {
        return _place[entryId].version;
    }

    /// @notice The price a listing's terms list, in USDC's smallest unit (`ListingTerms.price`); terms that name no
    ///         amount are refused.
    function priceOf(bytes calldata t) public pure returns (uint256 p) {
        bool ok;
        (ok, p) = ListingTerms.price(t);
        if (!ok) revert BadTerms();
    }
}
