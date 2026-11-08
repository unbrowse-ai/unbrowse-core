// SPDX-License-Identifier: Apache-2.0
pragma solidity 0.8.28;

/// @title Bond
/// @notice The route pools' arithmetic, as pure functions matching the machine-checked proofs in `formal/UnbPool.lean`:
///         the running sum that pays a route's pool to the stake on it (R6.26), and the stake-independent capacity. A
///         route line's whole contributor share goes to its route's pool (docs/STAKE-ROUTES.md rule 1). There is no
///         bond to fill and nothing is withheld (Lewis, 8 November 2026): the library keeps its name for the proofs that
///         cite it. Amounts are a token's smallest unit; shares are basis points, rounded down.
library Bond {
    uint256 internal constant BPS = 10_000;
    /// @notice The fixed-point scale of a route's running sum (R6.26, `K`). Large enough that a unit of a 6-decimal USDC
    ///         pooled over a billion UNB of stake still moves the sum.
    uint256 internal constant ACC_SCALE = 1e36;

    /// @notice The fees a day a wallet's entries may take: `k0` plus `gamma` (bps) of its clean fees. Stake is not an
    ///         input (proof `capacity`, `capacity_ignores_stake`).
    function capacity(uint256 k0, uint256 gamma, uint256 clean) internal pure returns (uint256) {
        return k0 + clean * gamma / BPS;
    }

    /// @notice What pooling `p` adds to a route's running sum over counted weight `total`: `⌊p·K / total⌋` (R6.26); zero
    ///         when nothing counts, and then the route holds `p` for the first weight that counts (`RoutePool.Route.idle`).
    function accStep(uint256 p, uint256 total) internal pure returns (uint256) {
        if (total == 0) return 0;
        return p * ACC_SCALE / total;
    }

    /// @notice A staker's pool earnings for counted stake `s` while the running sum moved by `delta`:
    ///         `⌊s·delta / K⌋` (`UnbPool.accPay`). Summed over the stakers of a route, never more than was pooled
    ///         (`acc_payouts_within_pool`).
    function accPay(uint256 s, uint256 delta) internal pure returns (uint256) {
        return s * delta / ACC_SCALE;
    }
}
