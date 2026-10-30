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
    constructor(bytes memory anchors_) DNSSECImpl(anchors_) {
        setAlgorithm(8, new RSASHA256Algorithm());
        setAlgorithm(13, new P256SHA256Algorithm());
        setDigest(2, new SHA256Digest());
        owner = address(0);
    }
}
