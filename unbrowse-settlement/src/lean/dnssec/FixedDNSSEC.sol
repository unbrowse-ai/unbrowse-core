// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {DNSSECImpl} from "@ensdomains/dnssec-oracle/DNSSECImpl.sol";
import {RSASHA256Algorithm} from "@ensdomains/dnssec-oracle/algorithms/RSASHA256Algorithm.sol";
import {P256SHA256Algorithm} from "@ensdomains/dnssec-oracle/algorithms/P256SHA256Algorithm.sol";
import {SHA256Digest} from "@ensdomains/dnssec-oracle/digests/SHA256Digest.sol";

/// @title The DNSSEC verifier Settlement's domain proofs go to (R4.14)
/// @notice ENS's DNSSEC oracle, `DNSSECImpl`, vendored unchanged in `lib/ens-contracts` (see `UPSTREAM` there), with
///         what it accepts fixed when it is made. Its constructor deploys ENS's RSA/SHA-256 (DNSSEC algorithm 8) and
///         ECDSA P-256/SHA-256 (algorithm 13) verifiers and its SHA-256 DS digest (digest 2), registers them, and then
///         gives up the oracle's owner, so no one can add, swap or remove an algorithm afterwards (R10.3). Settlement
///         makes it in its own constructor, so this code is part of Settlement's own.
/// @dev SHA-1 (algorithms 5 and 7, digest 1) is left out: RFC 8624 retires it, and a chosen-prefix collision could
///      forge a proof through it. A zone signed only with SHA-1 cannot prove a domain here. Algorithm 13 checks
///      signatures with the P-256 precompile at 0x100 (EIP-7951), as ENS's does; on a chain without it every such
///      signature fails, so a zone signed only with algorithm 13 cannot prove a domain there either.
///
///      `anchors` are the root's DS records in wire form (ENS's encoding). Every deployment the node makes uses the IANA
///      root anchors, and a node refuses a live network's Settlement whose verifier has others (`chain::ROOT_ANCHORS`);
///      tests sign their own zone under their own root and deploy with its anchors.
contract FixedDNSSEC is DNSSECImpl {
    bytes private constant RECORD_LABEL = "\x09_unbrowse";
    bytes9 private constant WALLET_KEY = "wallet=0x";
    uint256 private constant TXT_IN = 0x00100001; // a record's type, TXT (16), and class, IN (1)
    /// @dev A DNS label is 1 to 63 bytes, and a name in wire form (each label after its length byte, then the root's
    ///      empty label) at most 255 (RFC 1035 2.3.4). The record proven is `_unbrowse.<name>.`, 12 bytes longer in wire
    ///      form than `name` is as text, so a name past 243 bytes has no record that could prove it.
    uint256 private constant MAX_LABEL = 63;
    uint256 private constant MAX_WIRE = 255;
    uint256 private constant MAX_NAME = MAX_WIRE - 12;

    /// @dev Why a record can't be read: a domain not in its one written form, or a record that isn't the domain's.
    error BadDomain();
    error NotTheDomainsRecord();
    error NoWalletInRecord();
    error TwoWalletsInRecord();

    constructor(bytes memory anchors_) DNSSECImpl(anchors_) {
        setAlgorithm(8, new RSASHA256Algorithm());
        setAlgorithm(13, new P256SHA256Algorithm());
        setDigest(2, new SHA256Digest());
        owner = address(0);
    }

    /// @notice Checks a DNSSEC proof, `abi.encode` of the `RRSetWithSignature[]` `verifyRRSet` takes, and reads the
    ///         wallet the proven record names for `name` (canonical, without the trailing dot), with the inception of
    ///         the record's signature: Settlement's domain proofs (R4.14), here only for room under EIP-170 there. The
    ///         verifier's own reason is passed on when it refuses.
    function walletOf(bytes memory name, bytes calldata proof)
        external
        view
        returns (address wallet, uint32 inception)
    {
        bytes memory rrs;
        (rrs, inception) = verifyRRSet(abi.decode(proof, (RRSetWithSignature[])), block.timestamp);
        bytes32 owner = keccak256(_recordName(name));
        uint256 ownerLen = name.length + 12;
        // Every record in the proven set must be a TXT record of class IN at the domain's own `_unbrowse` name: the
        // verifier has already checked they share one name and one type, signed by the zone above it.
        uint256 o;
        uint256 n = rrs.length;
        while (o < n) {
            if (o + ownerLen + 10 > n || _hash(rrs, o, ownerLen) != owner) revert NotTheDomainsRecord();
            o += ownerLen;
            // type, class, TTL and RDATA length, then the record's character strings, each a length byte and its bytes.
            if (_word(rrs, o) >> 224 != TXT_IN) revert NotTheDomainsRecord();
            uint256 end = o + 10 + (_word(rrs, o + 8) >> 240);
            if (end > n) revert NotTheDomainsRecord();
            for (o += 10; o < end;) {
                uint256 len = _word(rrs, o) >> 248;
                ++o;
                if (o + len > end) revert NotTheDomainsRecord();
                if (len == 49 && bytes9(bytes32(_word(rrs, o))) == WALLET_KEY) {
                    address w = _hexAddress(rrs, o + 9);
                    if (wallet != address(0) && w != wallet) revert TwoWalletsInRecord();
                    wallet = w;
                }
                o += len;
            }
        }
        if (wallet == address(0)) revert NoWalletInRecord();
    }

    /// @dev The DNS wire form of `_unbrowse.<name>.`: each label after its length, ending in the root's empty label.
    function _recordName(bytes memory name) private pure returns (bytes memory w) {
        uint256 n = name.length;
        if (n > MAX_NAME) revert BadDomain();
        w = bytes.concat(RECORD_LABEL, new bytes(1), name, new bytes(1));
        uint256 at = 10; // where the current label's length goes
        for (uint256 i; i <= n; ++i) {
            if (i == n || name[i] == ".") {
                if (10 + i - at > MAX_LABEL) revert BadDomain();
                w[at] = bytes1(uint8(10 + i - at));
                at = 11 + i;
            }
        }
    }

    /// @dev The 32 bytes of `b` from `at` (past its end, whatever memory follows; callers check lengths first).
    function _word(bytes memory b, uint256 at) private pure returns (uint256 v) {
        assembly ("memory-safe") {
            v := mload(add(add(b, 32), at))
        }
    }

    function _hash(bytes memory b, uint256 at, uint256 len) private pure returns (bytes32 h) {
        assembly ("memory-safe") {
            h := keccak256(add(add(b, 32), at), len)
        }
    }

    /// @dev 40 hex digits, either case, as an address; anything else is no wallet.
    function _hexAddress(bytes memory b, uint256 at) private pure returns (address) {
        uint256 v;
        for (uint256 i; i < 40; ++i) {
            uint256 c = _word(b, at + i) >> 248;
            unchecked {
                uint256 d = c - 48; // a digit, or else past 9 (wrapping below '0')
                if (d > 9) {
                    d = (c | 32) - 87; // a letter of either case, a to f as 10 to 15
                    if (d < 10 || d > 15) revert NoWalletInRecord();
                }
                v = v << 4 | d;
            }
        }
        return address(uint160(v));
    }

    /// @notice A domain name in the one form escrow is keyed by: ASCII lowercase, without a
    ///         trailing dot. Names must already be ASCII (an internationalised name in its
    ///         punycode form): letters, digits, '-' and '_' in labels of 1 to 63 bytes between dots,
    ///         and no longer than a name whose `_unbrowse` record DNS can hold (`MAX_NAME`), so every
    ///         name taken here is one a proof could be made for (`_recordName` holds to the same).
    function canonicalDomain(string calldata domain) public pure returns (bytes memory name) {
        bytes calldata d = bytes(domain);
        uint256 n = d.length;
        if (n != 0 && d[n - 1] == ".") --n;
        if (n == 0 || n > MAX_NAME) revert BadDomain();
        name = new bytes(n);
        uint256 label; // the current label's length so far
        for (uint256 i; i < n; ++i) {
            bytes1 c = d[i];
            if (c == ".") {
                if (label == 0) revert BadDomain();
                label = 0;
            } else {
                if (c >= "A" && c <= "Z") c = bytes1(uint8(c) + 32);
                else if (!((c >= "a" && c <= "z") || (c >= "0" && c <= "9") || c == "-" || c == "_")) revert BadDomain();
                if (++label > MAX_LABEL) revert BadDomain();
            }
            name[i] = c;
        }
        if (label == 0) revert BadDomain();
    }
}
