// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

import {SignatureChecker} from "@openzeppelin/contracts/utils/cryptography/SignatureChecker.sol";

/// @title What a signed listing says, read on chain
/// @notice The listing signature check, the key a pinned signature is kept under, and the price parser, moved here
///         unchanged from the retired fraud court (its `signedFor`, `pinKey` and `_price`) so `Listings` keeps them. The
///         digest a listing is signed over stays `Listings.digest`: EIP-712 under Settlement's own domain
///         (`"Unbrowse Settlement"`, `"1"`, the chain id, Settlement's address), byte for byte as the node builds it
///         (`unbrowse-node/app/src/listing.rs`).
library ListingTerms {
    /// @notice Whether `sig` over `digest_` is `wallet`'s own (R2.14): an EOA's, or ERC-1271 for one with code. An
    ///         EOA's signature must have a low `s` and a valid `v` (OpenZeppelin `ECDSA.tryRecover`), so a signature
    ///         has one form. A key the wallet granted (`authorizeAgent`) doesn't speak for it: a grant is a spending
    ///         cap (R1.20). The owner decided this on issue #184.
    function signedFor(address wallet, bytes32 digest_, bytes calldata sig) internal view returns (bool) {
        return SignatureChecker.isValidSignatureNow(wallet, digest_, sig);
    }

    /// @notice The key a signature found valid for `wallet` over `digest_` is pinned under.
    function pinKey(address wallet, bytes32 digest_, bytes calldata sig) internal pure returns (bytes32) {
        return keccak256(abi.encode(wallet, digest_, keccak256(sig)));
    }

    /// @notice The price a listing's terms list, in USDC's smallest unit, and whether they list one. Terms are
    ///         canonical JSON: keys sorted, no space, strings escaped as serde_json writes them. So they start with the
    ///         description, a string, and the price object comes next, its first key `amount`, a decimal string, then
    ///         `currency`, which must be USDC: `{"description":"…","price":{"amount":"1000","currency":"USDC",…},…}`.
    function price(bytes calldata t) internal pure returns (bool, uint256 p) {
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
}
