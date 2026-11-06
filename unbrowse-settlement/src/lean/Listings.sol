// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {LeanSettlement} from "./LeanSettlement.sol";
import {FraudCourt} from "./FraudCourt.sol";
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
///         `0x` and forty hex digits. The signature is checked as an EOA's or, for an owner with code, as ERC-1271.
///
///         A skill is listed the same way (R2.14), naming no site: its entry has no domain hash, and Settlement splits
///         its lines 90 / 5 / 5 to its author, the platform and the burn (R4.9), with nothing to a site's escrow.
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
    ///         index in that root. A `rootBlock` of zero is none: the entry is unknown, or only `listEntry` made it.
    struct Place {
        uint64 rootBlock;
        uint24 leaf;
        // The epoch, plus one, the content's window opened: at the first credit made by a claim paying a line on its
        // entry, or at the first move of its credit to an earlier listing. Zero while neither has happened.
        uint64 since;
    }

    /// @notice Epochs after a content's window opens during which an earlier listing of it may still take the credit
    ///         (R2.18). After them the credit is final, so nobody holding a guessed root can take an entry once its
    ///         builder is established and earning on it. The window opens when a claim that pays a line on the entry
    ///         credits it, or when a contest first moves its credit; a bare `show` opens nothing, so a copier that shows
    ///         a later copy before the original's first claim never makes its credit final by waiting (2026-11-04
    ///         review, finding 7).
    uint64 public constant CREDIT_FINAL_EPOCHS = 7;

    mapping(bytes32 => Place) private _place;

    /// @notice A content's credit was recorded, or moved to an earlier listing from `previous`.
    event Credited(
        bytes32 indexed entryId,
        address indexed contributor,
        bytes32 indexed root,
        uint64 rootBlock,
        uint24 leaf,
        address previous
    );

    error BadSignature();
    error BadProof();
    error NotPosted();
    error BadIdentity();
    error NotEarlier();
    error NotCredited();
    error LengthMismatch();
    error NotRoyalties();

    constructor(LeanSettlement settlement_, IIdentityRegistry identity_) {
        settlement = settlement_;
        identity = identity_;
    }

    // ─────────────────────────────────────────────────────────────── crediting

    /// @notice Shows listings to the chain, and credits each listing's content to it when it is the earliest shown so
    ///         far (R2.18). A listing no earlier than the credited one changes nothing and is not checked, so a claim
    ///         that carries a listing someone already showed costs little and never fails for it.
    function show(Shown[] calldata shown) external {
        for (uint256 i; i < shown.length; ++i) {
            _offer(shown[i], false, false);
        }
    }

    /// @notice Moves a content's credit to an earlier listing of it (R2.18): one in a root posted at a lower block, or
    ///         at a lower index in the same block, within `CREDIT_FINAL_EPOCHS` of the content's window opening. Later
    ///         claims pay its contributor; claims already made stay paid. Anyone may call it. Reverts unless the content
    ///         is credited, the listing shown is earlier and the credit isn't final yet.
    function correctCredit(Shown calldata shown) external {
        _offer(shown, true, false);
    }

    /// @notice A first claim: credits the listings shown, then claims the lines (`LeanSettlement.claimBatch`), in one
    ///         transaction. Lines on contents already credited need no listing. Each listing shown carries its terms in
    ///         full (`terms[i]`, the bytes its `terms` hash commits to), so the claim carries the listed price (R6.29): a
    ///         line on the entry a listing shown is for, paid by another identity at least that price, checks the
    ///         line's route for its payer (R6.27). Empty terms, or terms that aren't the entry's signed listing's or list
    ///         no price (`FraudCourt.listedPrice`), check nothing, and the lines are claimed all the same.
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
            Listing calldata l = shown[i].listing;
            _offer(shown[i], false, _pays(vs, lines, entryIdOf(l.contentId), walletOf(l.agentId)));
        }
        settlement.claimBatch(vs, agentSigs, lines, proofs);
        // The court reads the listed prices and records the checks (`FraudCourt.showChecks`), from this call's own
        // arguments: forwarded as they came, for room under the initcode limit of Settlement, which deploys this.
        (bool ok, bytes memory why) =
            address(settlement.stakes().court()).call(bytes.concat(FraudCourt.showChecks.selector, msg.data[4:]));
        if (!ok) {
            assembly ("memory-safe") {
                revert(add(why, 32), mload(why))
            }
        }
    }

    /// @dev Whether one of a claim's lines is a use of `id` that opens its credit window: passed, paying at least the
    ///      fee of `wallet` (whom the listing shown credits) and more than nothing, and paid by another payer than
    ///      `wallet`, the rule Settlement checks a route by (R6.27). A line the copier pays itself, or one that pays
    ///      nothing, costs it nothing, so it would start the clock that makes a copy's credit final (external security
    ///      review round 3, 2026-11-04). `vs[i]` is line `i`'s voucher, as `claimBatch` reads them.
    function _pays(LeanSettlement.Voucher[] calldata vs, LeanSettlement.Line[] calldata lines, bytes32 id, address wallet)
        private
        view
        returns (bool)
    {
        uint256 fee = settlement.feeOf(wallet);
        for (uint256 i; i < lines.length && i < vs.length; ++i) {
            LeanSettlement.Line calldata l = lines[i];
            if (l.entryId == id && l.passed && l.amount != 0 && l.amount >= fee && vs[i].payer != wallet) return true;
        }
        return false;
    }

    /// @dev Credits `x`'s content to it if it is the earliest shown and the credit isn't final. `paid`: the claim
    ///      showing it pays a line on its entry.
    function _offer(Shown calldata x, bool correcting, bool paid) private {
        Listing calldata l = x.listing;
        bytes32 id = entryIdOf(l.contentId);
        uint64 at = settlement.rootBlock(x.root);
        if (at == 0) revert NotPosted();
        if (x.proof.length > MAX_DEPTH || x.index >> x.proof.length != 0) revert BadProof();
        uint24 leaf = uint24(x.index);
        // Where the credited listing sits; a block of zero is none, or an entry listEntry made, which any listing
        // shown outranks.
        Place memory now_ = _place[id];
        uint64 e = settlement.epoch();
        bool earlier = now_.rootBlock == 0
            || ((at < now_.rootBlock || (at == now_.rootBlock && leaf < now_.leaf))
                && (now_.since == 0 || e < now_.since + CREDIT_FINAL_EPOCHS));
        if (!earlier) {
            if (correcting) revert NotEarlier();
            return;
        }
        (address previous,,,) = settlement.entry(id);
        if (correcting && previous == address(0)) revert NotCredited();
        bytes32 d = digest(l);
        if (rootOf(leafOf(d), x.index, x.proof) != x.root) revert BadProof();
        address wallet = walletOf(l.agentId);
        // The wallet's own signature, or a key it granted, live now (R2.14, `FraudCourt.signedFor`).
        FraudCourt court = settlement.stakes().court();
        if (!court.signedFor(wallet, d, x.sig, true)) revert BadSignature();
        // A smart account's signature is pinned as it is credited, so a later key rotation can't void it as evidence.
        if (wallet.code.length != 0) court.pin(wallet, d, x.sig);
        // The window opens once, at a paying claim's credit or the first move; a chain of corrections never renews it.
        uint64 since = now_.since;
        if (since == 0 && (paid || now_.rootBlock != 0)) since = e + 1;
        _place[id] = Place(at, leaf, since);
        // A listing that names no site is a skill's (R2.14, R4.9): its entry has no domain, no escrow and no route
        // pool, and its lines split to its author, the platform and the burn.
        bytes32 domainHash =
            bytes(l.site).length == 0 ? bytes32(0) : keccak256(FixedDNSSEC(settlement.dnssec()).canonicalDomain(l.site));
        settlement.creditEntry(id, wallet, domainHash, routeKeyOf(l.routeId));
        emit Credited(id, wallet, x.root, at, leaf, previous);
    }

    /// @notice Whether `entryId`'s credit is final: a listing shown opened its window `CREDIT_FINAL_EPOCHS` or more
    ///         epochs ago, so no earlier listing can take the credit (R2.18). An entry no listing was shown for is never
    ///         final. Its royalty units are minted only then (`Royalties`, spec §96 item 3).
    function creditFinal(bytes32 entryId) public view returns (bool) {
        Place memory p = _place[entryId];
        return p.rootBlock != 0 && p.since != 0 && settlement.epoch() >= p.since + CREDIT_FINAL_EPOCHS;
    }

    /// @notice `Royalties` asks, for a claimed line that pays `entryId`'s entry share, whether its credit is final; a
    ///         credited entry whose window never opened (a listing shown with no claim paying it, `show`) opens it now,
    ///         at its first paid line, as a paying claim showing it would have. Without this, anyone could show a
    ///         listing before its first claim and keep its credit, and its royalty units, from ever becoming final.
    function finalOrOpen(bytes32 entryId) external returns (bool) {
        if (msg.sender != address(settlement.royalties())) revert NotRoyalties();
        Place storage p = _place[entryId];
        if (p.rootBlock != 0 && p.since == 0) p.since = settlement.epoch() + 1;
        return creditFinal(entryId);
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

    /// @notice The key a route is staked on and pooled under in Settlement (R6.24, R6.25): the id the node lists and holds
    ///         a route under (`chain::entry_id`), so an entry `listEntry` made for a route and one credited from a
    ///         listing of it feed one pool.
    function routeKeyOf(string calldata routeId) public pure returns (bytes32) {
        return keccak256(abi.encodePacked("unbrowse/entry/", routeId));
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
}
